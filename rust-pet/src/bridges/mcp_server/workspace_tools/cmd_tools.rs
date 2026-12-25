use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use serde_json::{json, Map, Value};

use super::super::McpState;
use super::output_filter::{
    filter_pipe_buffer, spawn_bounded_pipe_reader, BoundedPipe, HeadTailPipeBuffer,
    OutputFilterOptions, OutputMode, DEFAULT_GREP_CONTEXT_LINES,
};
use super::safety::{authorize_command, resolve_command_cwd};
use super::{active_workspace_and_roots, try_acquire_ws_slot};

#[cfg(windows)]
pub(super) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Shared concurrency budget for synchronous (`ws_run_command`) + background (`ws_job_start`) processes.
pub(super) const MAX_HEAVY_CMD_INFLIGHT: usize = 12;

const PS5_UTF8_PREFIX: &str = "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; ";

pub(super) fn has_pwsh_in_path() -> bool {
    static HAS_PWSH: OnceLock<bool> = OnceLock::new();
    *HAS_PWSH.get_or_init(|| {
        let Some(path_var) = std::env::var_os("PATH") else {
            return false;
        };
        #[cfg(windows)]
        let exe_name = "pwsh.exe";
        #[cfg(not(windows))]
        let exe_name = "pwsh";

        std::env::split_paths(&path_var).any(|dir| dir.join(exe_name).is_file())
    })
}

/// Builds a PowerShell `Command` with UTF-8 / no-color hygiene.
/// IMPORTANT: Call this ONLY AFTER `authorize_command` has approved the raw `cmd_str`,
/// because the PowerShell 5.1 fallback prepends a `;`-delimited encoding preamble.
pub(super) fn build_shell_command(cmd_str: &str, exec_cwd: &Path) -> Command {
    let use_pwsh = has_pwsh_in_path();
    let (shell_bin, effective_cmd) = if use_pwsh {
        ("pwsh", cmd_str.to_string())
    } else {
        ("powershell", format!("{PS5_UTF8_PREFIX}{cmd_str}"))
    };

    let mut command = Command::new(shell_bin);
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", &effective_cmd])
        .current_dir(exec_cwd)
        .env("NO_COLOR", "1")
        .env("CARGO_TERM_COLOR", "never")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

fn finish_pipe(pipe: Option<BoundedPipe>, opts: &OutputFilterOptions) -> (String, bool) {
    let Some((jh, buf)) = pipe else {
        return (String::new(), false);
    };
    let _ = jh.join();
    let owned = {
        let mut g = buf.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::replace(&mut *g, HeadTailPipeBuffer::with_caps(0, 0))
    };
    filter_pipe_buffer(owned, opts)
}

pub(super) fn run_powershell_bounded(
    cmd_str: &str,
    exec_cwd: &Path,
    cwd_str: &str,
    timeout_secs: u64,
    auth_verdict: &'static str,
    filter_opts: &OutputFilterOptions,
) -> (Value, &'static str) {
    let mut command = build_shell_command(cmd_str, exec_cwd);

    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            return (
                json!({ "ok": false, "error": format!("Failed to spawn PowerShell: {}", e) }),
                "error",
            );
        }
    };

    #[cfg(windows)]
    let job_guard = crate::platform::sys::attach_child_kill_on_close(&child);
    #[cfg(windows)]
    if job_guard.is_none() {
        crate::core::record_diagnostic("ws_cmd", "JobObject attach failed");
    }

    let out_pipe = child.stdout.take().map(spawn_bounded_pipe_reader);
    let err_pipe = child.stderr.take().map(spawn_bounded_pipe_reader);

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    #[cfg(windows)]
                    if let Some(ref job) = job_guard {
                        job.terminate();
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => break None,
        }
    };
    #[cfg(windows)]
    drop(job_guard);

    let (stdout, out_trunc) = finish_pipe(out_pipe, filter_opts);
    let (stderr, err_trunc) = finish_pipe(err_pipe, filter_opts);

    if timed_out {
        return (
            json!({
                "ok": false,
                "error": format!("Command timed out after {}s", timeout_secs),
                "cwd": cwd_str,
                "truncated": out_trunc || err_trunc,
                "stdout": stdout,
                "stderr": stderr,
            }),
            "error",
        );
    }

    let exit_code = status.and_then(|s| s.code()).unwrap_or(-1);
    let ok = exit_code == 0;
    (
        json!({
            "ok": ok,
            "exitCode": exit_code,
            "cwd": cwd_str,
            "truncated": out_trunc || err_trunc,
            "stdout": stdout,
            "stderr": stderr,
        }),
        if ok { auth_verdict } else { "error" },
    )
}

pub(super) fn parse_output_filter_options(
    args: &Map<String, Value>,
) -> Result<OutputFilterOptions, String> {
    let mode = OutputMode::parse(args.get("output_mode").and_then(|v| v.as_str()))?;
    let pattern = args
        .get("pattern")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if mode == OutputMode::Grep && pattern.is_none() {
        return Err("pattern is required when output_mode is 'grep'".to_string());
    }
    let context_lines = args
        .get("context_lines")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(0, 20) as usize)
        .unwrap_or(DEFAULT_GREP_CONTEXT_LINES);
    let strip_ansi = args
        .get("strip_ansi")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    Ok(OutputFilterOptions {
        mode,
        pattern,
        context_lines,
        strip_ansi,
        ..OutputFilterOptions::default()
    })
}

pub(super) fn tool_ws_run_command(
    state: &McpState,
    args: &Map<String, Value>,
) -> (Value, String, &'static str) {
    let cmd_str = args.get("command").and_then(|v| v.as_str()).unwrap_or("").trim();
    if cmd_str.is_empty() {
        return (
            json!({ "ok": false, "error": "command is required" }),
            String::new(),
            "error",
        );
    }
    let log_target = cmd_str.to_string();
    let filter_opts = match parse_output_filter_options(args) {
        Ok(o) => o,
        Err(msg) => return (json!({ "ok": false, "error": msg }), log_target, "error"),
    };
    let timeout_secs = args
        .get("timeout_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(25)
        .clamp(1, 90);

    let (ws, roots) = active_workspace_and_roots(state);
    let (resolved_cwd, verdict) = match resolve_command_cwd(args, &roots) {
        Ok(res) => res,
        Err((msg, v)) => return (json!({ "ok": false, "error": msg }), log_target, v),
    };

    let cwd_str = resolved_cwd.to_string_lossy().to_string();
    let auth_verdict = match authorize_command(state, ws.as_ref(), verdict, cmd_str, &cwd_str) {
        Ok(v) => v,
        Err((msg, v)) => return (json!({ "ok": false, "error": msg }), log_target, v),
    };

    let Some(_slot) = try_acquire_ws_slot(&state.ws_cmd_inflight, MAX_HEAVY_CMD_INFLIGHT) else {
        return (
            json!({
                "ok": false,
                "error": format!(
                    "BUSY: max {} concurrent workspace commands/jobs active; retry shortly",
                    MAX_HEAVY_CMD_INFLIGHT
                )
            }),
            log_target,
            "error",
        );
    };

    let exec_cwd = match cwd_str.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => resolved_cwd,
    };
    // `authorize_command` above saw the canonical path; the JSON reports the clean (non-`\\?\`) one.
    let display_cwd = exec_cwd.to_string_lossy().to_string();
    let (res, final_verdict) = run_powershell_bounded(
        cmd_str,
        &exec_cwd,
        &display_cwd,
        timeout_secs,
        auth_verdict,
        &filter_opts,
    );
    (res, log_target, final_verdict)
}
