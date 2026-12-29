use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use serde_json::{json, Map, Value};

use crate::core::assistant::{path_is_hard_denied, resolve_safe_path, PathAccessVerdict};

use super::super::McpState;
use super::MAX_HEAVY_CMD_INFLIGHT;
use super::output_filter::{
    filter_pipe_buffer, spawn_bounded_pipe_reader, BoundedPipe, HeadTailPipeBuffer,
    OutputFilterOptions,
};
use super::safety::{authorize_path_tool, ensure_path_and_parent_safe};
use super::{active_workspace_and_roots, auth_err_verdict, try_acquire_ws_slot};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const GIT_TIMEOUT_SECS: u64 = 15;
const SECRET_EXCLUDES: &[&str] = &[
    ":(glob,exclude)**/.env*",
    ":(glob,exclude)**/*.env",
    ":(glob,exclude)**/*.pem",
    ":(glob,exclude)**/*.key",
    ":(glob,exclude)**/*.p12",
    ":(glob,exclude)**/*.pfx",
    ":(glob,exclude)**/id_rsa",
    ":(glob,exclude)**/id_ed25519",
    ":(glob,exclude)**/id_ecdsa",
];

fn is_safe_git_rev(rev: &str) -> bool {
    !rev.is_empty()
        && !rev.starts_with('-')
        && rev.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'.' | b'_' | b'/' | b'^' | b'~' | b'@' | b'{' | b'}' | b'-')
        })
}

pub(in crate::bridges::mcp_server) fn push_secret_pathspecs(args: &mut Vec<String>, rel_file: Option<&str>) {
    args.push("--".to_string());
    if let Some(f) = rel_file {
        args.push(f.to_string());
    } else {
        args.push(".".to_string());
    }
    // L5-20: Always append SECRET_EXCLUDES even when caller passes a specific rel_file/glob.
    for pat in SECRET_EXCLUDES {
        args.push((*pat).to_string());
    }
}

fn build_git_args(
    action: &str,
    staged: bool,
    stat_only: bool,
    limit: u64,
    rev: Option<&str>,
    rel_file: Option<&str>,
) -> Result<Vec<String>, String> {
    let mut args = vec![
        "-c".to_string(),
        "core.fsmonitor=false".to_string(),
        "-c".to_string(),
        "core.pager=cat".to_string(),
        "-c".to_string(),
        "diff.external=".to_string(),
        "-c".to_string(),
        "credential.helper=".to_string(),
    ];
    match action {
        "status" => {
            args.extend(["status", "--short", "--branch"].map(String::from));
        }
        "branch" => {
            args.extend(["branch", "-a", "--no-color"].map(String::from));
        }
        "log" => {
            let n = limit.clamp(1, 100).to_string();
            args.extend(["log", "-n", &n, "--oneline", "--decorate", "--no-color"].map(String::from));
            if let Some(r) = rev {
                args.push(r.to_string());
            }
            if let Some(f) = rel_file {
                args.push("--".to_string());
                args.push(f.to_string());
            }
        }
        "diff" => {
            args.extend(["diff", "--no-color", "--no-ext-diff", "--no-textconv"].map(String::from));
            if staged {
                args.push("--cached".to_string());
            }
            if stat_only {
                args.push("--stat".to_string());
            }
            if let Some(r) = rev {
                args.push(r.to_string());
            }
            push_secret_pathspecs(&mut args, rel_file);
        }
        "show" => {
            args.extend(["show", "--no-color", "--no-ext-diff", "--no-textconv"].map(String::from));
            if stat_only {
                args.push("--stat".to_string());
            }
            args.push(rev.unwrap_or("HEAD").to_string());
            push_secret_pathspecs(&mut args, rel_file);
        }
        other => {
            return Err(format!(
                "Unsupported git_inspect action '{other}'; use status, diff, log, branch, or show"
            ));
        }
    }
    Ok(args)
}

/// L5-20: Case-insensitive `strip_prefix` helper on Windows (handles `D:\` vs `d:\` or mixed casing).
pub(in crate::bridges::mcp_server) fn strip_prefix_normalized(path: &Path, base: &Path) -> Option<String> {
    if let Ok(rel) = path.strip_prefix(base) {
        return Some(rel.to_string_lossy().replace('\\', "/"));
    }
    #[cfg(windows)]
    {
        let norm_p = path.to_string_lossy().replace('\\', "/");
        let norm_b = base.to_string_lossy().replace('\\', "/");
        let base_trimmed = norm_b.trim_end_matches('/');
        let p_low = norm_p.to_ascii_lowercase();
        let b_low = base_trimmed.to_ascii_lowercase();
        if p_low == b_low {
            return Some(String::new());
        }
        if p_low.starts_with(&b_low) && norm_p.as_bytes().get(base_trimmed.len()) == Some(&b'/') {
            return Some(norm_p[base_trimmed.len() + 1..].to_string());
        }
    }
    None
}

fn resolve_git_rel_file(
    repo_dir: &Path,
    roots: &[PathBuf],
    raw_file: &str,
) -> Result<String, (String, &'static str)> {
    let joined = repo_dir.join(raw_file.trim());
    let (resolved, verdict) =
        resolve_safe_path(&joined.to_string_lossy(), roots).map_err(|e| (e, "error"))?;
    if verdict == PathAccessVerdict::HardDenied || path_is_hard_denied(&resolved) {
        return Err(("ACCESS_DENIED: protected sensitive file".to_string(), "denied"));
    }
    if verdict == PathAccessVerdict::OutsideWorkspace {
        return Err(("ACCESS_DENIED: file outside active workspace".to_string(), "denied"));
    }
    ensure_path_and_parent_safe(&resolved).map_err(|e| (e, "denied"))?;
    strip_prefix_normalized(&resolved, repo_dir)
        .ok_or_else(|| ("file must be inside repository path".to_string(), "denied"))
}

fn finish_git_pipe(pipe: Option<BoundedPipe>) -> (String, bool) {
    let Some((jh, buf)) = pipe else {
        return (String::new(), false);
    };
    let _ = jh.join();
    let owned = {
        let mut g = buf.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::replace(&mut *g, HeadTailPipeBuffer::with_caps(0, 0))
    };
    filter_pipe_buffer(owned, &OutputFilterOptions::default())
}

pub(super) fn tool_ws_git_inspect(
    state: &McpState,
    args: &Map<String, Value>,
) -> (Value, String, &'static str) {
    let Some(_slot) = try_acquire_ws_slot(&state.ws_cmd_inflight, MAX_HEAVY_CMD_INFLIGHT) else {
        return (
            json!({ "ok": false, "error": "BUSY: too many concurrent commands; retry shortly" }),
            String::new(),
            "error",
        );
    };
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("status");
    let raw_path = args.get("path").and_then(|v| v.as_str());
    let log_target = raw_path.unwrap_or(action).to_string();
    let (repo_dir, auth_verdict) =
        match authorize_path_tool(state, "ws_git_inspect", raw_path, true, false) {
            Ok(res) => res,
            Err(e) => return (json!({ "ok": false, "error": e }), log_target, auth_err_verdict(&e)),
        };
    if !repo_dir.is_dir() {
        return (
            json!({ "ok": false, "error": format!("Not a directory: {}", repo_dir.display()) }),
            repo_dir.to_string_lossy().to_string(),
            "error",
        );
    }

    let rev = match args.get("rev").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        Some(r) if !is_safe_git_rev(r) => {
            return (
                json!({ "ok": false, "error": format!("Invalid git revision: '{r}'") }),
                repo_dir.to_string_lossy().to_string(),
                "error",
            );
        }
        other => other,
    };

    let (_ws, roots) = active_workspace_and_roots(state);
    let rel_file = match args.get("file").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        Some(f) => match resolve_git_rel_file(&repo_dir, &roots, f) {
            Ok(r) => Some(r),
            Err((e, v)) => {
                return (
                    json!({ "ok": false, "error": e }),
                    repo_dir.to_string_lossy().to_string(),
                    v,
                );
            }
        },
        None => None,
    };

    let staged = args.get("staged").and_then(|v| v.as_bool()).unwrap_or(false);
    let stat_only = args.get("stat_only").and_then(|v| v.as_bool()).unwrap_or(false);
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20);
    let git_args = match build_git_args(action, staged, stat_only, limit, rev, rel_file.as_deref()) {
        Ok(a) => a,
        Err(e) => return (json!({ "ok": false, "error": e }), action.to_string(), "error"),
    };

    let mut cmd = Command::new("git");
    cmd.args(&git_args)
        .current_dir(&repo_dir)
        .env("NO_COLOR", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return (
                json!({ "ok": false, "error": format!("Failed to spawn git: {e}") }),
                repo_dir.to_string_lossy().to_string(),
                "error",
            );
        }
    };
    #[cfg(windows)]
    let job_guard = crate::platform::sys::attach_child_kill_on_close(&child);
    let out_pipe = child.stdout.take().map(spawn_bounded_pipe_reader);
    let err_pipe = child.stderr.take().map(spawn_bounded_pipe_reader);

    let deadline = Instant::now() + Duration::from_secs(GIT_TIMEOUT_SECS);
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if Instant::now() >= deadline => {
                timed_out = true;
                #[cfg(windows)]
                if let Some(ref job) = job_guard {
                    job.terminate();
                }
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => break None,
        }
    };
    #[cfg(windows)]
    drop(job_guard);

    let (stdout, out_trunc) = finish_git_pipe(out_pipe);
    let (stderr, err_trunc) = finish_git_pipe(err_pipe);
    if timed_out {
        return (
            json!({
                "ok": false,
                "action": action,
                "error": format!("git timed out after {GIT_TIMEOUT_SECS}s"),
                "cwd": repo_dir.to_string_lossy(),
                "truncated": out_trunc || err_trunc,
                "stdout": stdout,
                "stderr": stderr,
            }),
            repo_dir.to_string_lossy().to_string(),
            "error",
        );
    }
    let exit_code = status.and_then(|s| s.code()).unwrap_or(-1);
    let ok = exit_code == 0;
    (
        json!({
            "ok": ok,
            "action": action,
            "exitCode": exit_code,
            "cwd": repo_dir.to_string_lossy(),
            "truncated": out_trunc || err_trunc,
            "stdout": stdout,
            "stderr": stderr,
        }),
        format!("{action} {}", repo_dir.to_string_lossy()),
        if ok { auth_verdict } else { "error" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_w9_3_rev_validation_and_arg_hardening() {
        assert!(!is_safe_git_rev("--exec=calc"));
        assert!(!is_safe_git_rev("-n"));
        assert!(!is_safe_git_rev(""));
        assert!(is_safe_git_rev("HEAD~1"));
        assert!(is_safe_git_rev("main..HEAD"));

        let diff_args = build_git_args("diff", false, false, 20, Some("HEAD"), None).unwrap();
        assert!(diff_args.windows(2).any(|w| w == ["-c", "core.fsmonitor=false"]));
        assert!(diff_args.windows(2).any(|w| w == ["-c", "credential.helper="]));
        assert!(diff_args.iter().any(|a| a == "--no-ext-diff"));
        assert!(diff_args.iter().any(|a| a == "--no-textconv"));
        let sep = diff_args.iter().position(|a| a == "--").unwrap();
        assert_eq!(diff_args.get(sep + 1).map(String::as_str), Some("."));
        assert!(diff_args.iter().any(|a| a == ":(glob,exclude)**/.env*"));
    }

    #[test]
    fn test_w9_3_real_git_diff_and_show_exclude_secrets() {
        let (base, ws_dir, _store, state, _rx) = super::super::tests::setup_ws_test();
        let sub = ws_dir.join("subdir");
        fs::create_dir_all(&sub).unwrap();
        let run_git = |args: &[&str]| {
            let mut c = Command::new("git");
            c.args(args).current_dir(&ws_dir);
            #[cfg(windows)]
            c.creation_flags(CREATE_NO_WINDOW);
            let out = c.output().expect("git must be installed");
            assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
        };
        run_git(&["init"]);
        run_git(&["config", "user.email", "t@example.com"]);
        run_git(&["config", "user.name", "Test"]);
        fs::write(ws_dir.join("app.txt"), "hello v1\n").unwrap();
        fs::write(sub.join(".env"), "API_KEY=TOP_SECRET_ENV_1\n").unwrap();
        fs::write(ws_dir.join("cert.pem"), "PEM_SECRET_1\n").unwrap();
        fs::write(ws_dir.join("priv.key"), "KEY_SECRET_1\n").unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "init"]);

        fs::write(ws_dir.join("app.txt"), "hello v2\n").unwrap();
        fs::write(sub.join(".env"), "API_KEY=TOP_SECRET_ENV_2\n").unwrap();
        fs::write(ws_dir.join("cert.pem"), "PEM_SECRET_2\n").unwrap();
        fs::write(ws_dir.join("priv.key"), "KEY_SECRET_2\n").unwrap();

        let mut d_args = Map::new();
        d_args.insert("action".into(), json!("diff"));
        let (d_res, _, _) = tool_ws_git_inspect(&state, &d_args);
        assert_eq!(d_res["ok"], true, "diff failed: {d_res}");
        let d_out = d_res["stdout"].as_str().unwrap_or("");
        assert!(d_out.contains("hello v2"));
        assert!(!d_out.contains("TOP_SECRET_ENV"));
        assert!(!d_out.contains("PEM_SECRET"));
        assert!(!d_out.contains("KEY_SECRET"));

        let mut s_args = Map::new();
        s_args.insert("action".into(), json!("show"));
        s_args.insert("rev".into(), json!("HEAD"));
        let (s_res, _, _) = tool_ws_git_inspect(&state, &s_args);
        assert_eq!(s_res["ok"], true, "show failed: {s_res}");
        let s_out = s_res["stdout"].as_str().unwrap_or("");
        assert!(s_out.contains("hello v1"));
        assert!(!s_out.contains("TOP_SECRET_ENV"));
        assert!(!s_out.contains("PEM_SECRET"));
        assert!(!s_out.contains("KEY_SECRET"));

        let _ = fs::remove_dir_all(&base);
    }
}
