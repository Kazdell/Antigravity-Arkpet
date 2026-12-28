use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use serde_json::{json, Value};

use crate::core::assistant::path_is_hard_denied;

use super::safety::ensure_path_and_parent_safe;
use super::truncate_chars;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static RG_BIN: OnceLock<Option<PathBuf>> = OnceLock::new();

pub(super) enum RgSearchOutcome {
    Done { matches: Vec<Value>, truncated: bool },
    Fallback,
}

fn is_safe_regular_binary(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file() || meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return false;
        }
    }
    true
}

#[cfg(windows)]
fn is_scoop_shim_path(path: &Path) -> bool {
    path.to_string_lossy()
        .to_ascii_lowercase()
        .contains(r"\scoop\shims\")
}

#[cfg(not(windows))]
fn is_scoop_shim_path(_path: &Path) -> bool {
    false
}

fn find_rg_binary() -> Option<PathBuf> {
    #[cfg(windows)]
    let exe_name = "rg.exe";
    #[cfg(not(windows))]
    let exe_name = "rg";

    // 1. Trusted PATH entries (reject symlinks/reparse points and prefer non-shim real binaries).
    let mut shim_fallback: Option<PathBuf> = None;
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join(exe_name);
            if !is_safe_regular_binary(&cand) {
                continue;
            }
            if is_scoop_shim_path(&cand) {
                if shim_fallback.is_none() {
                    shim_fallback = Some(cand);
                }
                continue;
            }
            return Some(cand);
        }
    }

    #[cfg(windows)]
    {
        let mut candidates: Vec<PathBuf> = Vec::new();
        // 2. Program Files (system-wide)
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            let pf = PathBuf::from(pf);
            candidates.push(pf.join("ripgrep").join(exe_name));
            candidates.push(
                pf.join("Microsoft VS Code")
                    .join("resources").join("app").join("node_modules").join("@vscode").join("ripgrep").join("bin")
                    .join(exe_name),
            );
        }
        // 3. IDE bundled ripgrep
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let local = PathBuf::from(local).join("Programs");
            for ide in ["Microsoft VS Code", "cursor", "Antigravity", "Windsurf"] {
                candidates.push(
                    local
                        .join(ide)
                        .join("resources").join("app").join("node_modules").join("@vscode").join("ripgrep").join("bin")
                        .join(exe_name),
                );
            }
        }
        // 4. User-level real binaries (.cargoin, Scoop real app binary instead of shim)
        if let Some(home) = std::env::var_os("USERPROFILE") {
            let home = PathBuf::from(home);
            candidates.push(home.join(".cargo").join("bin").join(exe_name));
            candidates.push(home.join("scoop").join("apps").join("ripgrep").join("current").join(exe_name));
        }
        for cand in candidates {
            if is_safe_regular_binary(&cand) {
                return Some(cand);
            }
        }
    }

    shim_fallback
}

fn cached_rg_binary() -> Option<&'static Path> {
    RG_BIN.get_or_init(find_rg_binary).as_deref()
}

const MAX_RG_GLOBS: usize = 16;
const MAX_RG_CONTEXT_LINES: usize = 5;

pub(super) struct RgSearchOpts<'a> {
    pub(super) case_sensitive: bool,
    pub(super) regex: bool,
    pub(super) globs: &'a [String],
    pub(super) context_lines: usize,
}

pub(super) fn validate_rg_globs(raw: &[String]) -> Result<Vec<String>, String> {
    if raw.len() > MAX_RG_GLOBS {
        return Err(format!("Too many globs (max {MAX_RG_GLOBS})"));
    }
    let mut out = Vec::with_capacity(raw.len());
    for g in raw {
        let t = g.trim();
        if t.is_empty() || t.contains('\0') || t.len() > 256 {
            return Err("Invalid glob pattern (empty, NUL byte, or >256 chars)".to_string());
        }
        if t.starts_with('-') {
            return Err("Invalid glob pattern (cannot start with '-')".to_string());
        }
        out.push(t.to_string());
    }
    Ok(out)
}

/// Builds `rg` arguments. NEVER passes `-P`/`--pcre2` (linear-time Rust regex engine only, P09).
fn build_rg_args(query: &str, opts: &RgSearchOpts<'_>) -> Vec<String> {
    let mut args = vec![
        "--json".to_string(),
        "--no-heading".to_string(),
        "--no-follow".to_string(),
        "--hidden".to_string(),
        "--glob".to_string(),
        "!.git".to_string(),
        "--max-filesize".to_string(),
        "1M".to_string(),
    ];
    if !opts.regex {
        args.push("--fixed-strings".to_string());
    }
    if !opts.case_sensitive {
        args.push("-i".to_string());
    }
    let ctx = opts.context_lines.min(MAX_RG_CONTEXT_LINES);
    if ctx > 0 {
        args.push("-C".to_string());
        args.push(ctx.to_string());
    }
    for g in opts.globs.iter().take(MAX_RG_GLOBS) {
        args.push("--glob".to_string());
        args.push(g.clone());
    }
    args.push("--".to_string());
    args.push(query.to_string());
    args.push(".".to_string());
    args
}

fn is_rg_exit_ok(code: Option<i32>) -> bool {
    matches!(code, Some(0) | Some(1))
}

fn parse_rg_match_line(line: &str, root: &Path) -> Option<Value> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("type").and_then(|t| t.as_str()) != Some("match") {
        return None;
    }
    let data = v.get("data")?;
    let rel_raw = data.get("path")?.get("text")?.as_str()?;
    let rel_norm = rel_raw
        .strip_prefix(".\\")
        .or_else(|| rel_raw.strip_prefix("./"))
        .unwrap_or(rel_raw)
        .replace('\\', "/");
    let abs = root.join(rel_raw);
    if path_is_hard_denied(&abs) || ensure_path_and_parent_safe(&abs).is_err() {
        return None;
    }
    let line_no = data.get("line_number").and_then(|n| n.as_u64()).unwrap_or(0);
    let text_raw = data
        .get("lines")
        .and_then(|l| l.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim_end();
    let (snippet, _) = truncate_chars(text_raw, 240);
    Some(json!({
        "file": rel_norm,
        "line": line_no,
        "text": snippet,
    }))
}

pub(super) fn try_search_with_rg(
    root: &Path,
    query: &str,
    opts: &RgSearchOpts<'_>,
    limit: usize,
    max_duration: Duration,
) -> RgSearchOutcome {
    let Some(rg_bin) = cached_rg_binary() else {
        return RgSearchOutcome::Fallback;
    };
    let mut cmd = Command::new(rg_bin);
    cmd.args(build_rg_args(query, opts))
        .current_dir(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => return RgSearchOutcome::Fallback,
    };
    #[cfg(windows)]
    let job_guard = crate::platform::sys::attach_child_kill_on_close(&child);
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return RgSearchOutcome::Fallback;
    };

    let started = Instant::now();
    let mut matches = Vec::new();
    let mut truncated = false;
    let mut aborted = false;

    let reader = BufReader::new(stdout);
    for line_res in reader.lines() {
        if started.elapsed() >= max_duration {
            truncated = true;
            aborted = true;
            break;
        }
        let Ok(line) = line_res else { break };
        if let Some(hit) = parse_rg_match_line(&line, root) {
            matches.push(hit);
            if matches.len() >= limit {
                truncated = true;
                aborted = true;
                break;
            }
        }
    }

    if aborted {
        #[cfg(windows)]
        if let Some(ref job) = job_guard {
            job.terminate();
        }
        let _ = child.kill();
        let _ = child.wait();
        return RgSearchOutcome::Done { matches, truncated };
    }

    let status = child.wait().ok();
    #[cfg(windows)]
    drop(job_guard);

    if is_rg_exit_ok(status.and_then(|s| s.code())) || !matches.is_empty() {
        RgSearchOutcome::Done { matches, truncated }
    } else {
        RgSearchOutcome::Fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_w9_5_rg_args_exit_and_json_secret_filter() {
        let fixed = RgSearchOpts { case_sensitive: true, regex: false, globs: &[], context_lines: 0 };
        let args = build_rg_args("-D warnings", &fixed);
        assert!(args.iter().any(|a| a == "--fixed-strings"));
        assert!(args.iter().any(|a| a == "--hidden"));
        assert!(args.iter().any(|a| a == "!.git"));
        let sep = args.iter().position(|a| a == "--").unwrap();
        assert_eq!(args.get(sep + 1).map(String::as_str), Some("-D warnings"));
        assert!(is_rg_exit_ok(Some(0)));
        assert!(is_rg_exit_ok(Some(1)));
        assert!(!is_rg_exit_ok(Some(2)));

        let dir = std::env::temp_dir().join(format!("rust_pet_rg_json_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("main.rs"), "fn main() {}\n").unwrap();
        fs::write(dir.join(".env"), "SECRET=1\n").unwrap();

        let ok_line = r#"{"type":"match","data":{"path":{"text":"./main.rs"},"lines":{"text":"fn main() {}\n"},"line_number":1}}"#;
        let sec_line = r#"{"type":"match","data":{"path":{"text":"./.env"},"lines":{"text":"SECRET=1\n"},"line_number":1}}"#;
        let begin_line = r#"{"type":"begin","data":{"path":{"text":"./main.rs"}}}"#;
        assert!(parse_rg_match_line(ok_line, &dir).is_some());
        assert!(parse_rg_match_line(sec_line, &dir).is_none());
        assert!(parse_rg_match_line(begin_line, &dir).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_w9_5_live_rg_if_available() {
        if cached_rg_binary().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("rust_pet_rg_live_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("code.rs"), "let x = (foo[0]); // -D warnings\n").unwrap();
        fs::write(dir.join(".env"), "TOKEN=(foo[0])\n").unwrap();

        let fixed = RgSearchOpts { case_sensitive: true, regex: false, globs: &[], context_lines: 0 };
        match try_search_with_rg(&dir, "(foo[0])", &fixed, 10, Duration::from_secs(5)) {
            RgSearchOutcome::Done { matches, .. } => {
                assert_eq!(matches.len(), 1);
                assert_eq!(matches[0]["file"], "code.rs");
            }
            RgSearchOutcome::Fallback => panic!("expected ripgrep Done outcome"),
        }
        match try_search_with_rg(&dir, "NO_SUCH_TOKEN_XYZ_999", &fixed, 10, Duration::from_secs(5)) {
            RgSearchOutcome::Done { matches, .. } => assert!(matches.is_empty()),
            RgSearchOutcome::Fallback => panic!("exit 1 must not trigger fallback"),
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
