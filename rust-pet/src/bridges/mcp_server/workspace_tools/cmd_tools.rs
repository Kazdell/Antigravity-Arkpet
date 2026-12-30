use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use super::super::McpState;
use super::output_filter::{
    filter_pipe_buffer, spawn_bounded_pipe_reader, BoundedPipe, HeadTailPipeBuffer,
    OutputFilterOptions, OutputMode, DEFAULT_GREP_CONTEXT_LINES,
};
use super::safety::{authorize_command, resolve_command_cwd};
use super::{active_workspace_and_roots, build_shell_command, MAX_HEAVY_CMD_INFLIGHT};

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

#[allow(clippy::too_many_arguments)]
pub(super) fn run_powershell_bounded(
    cmd_str: &str,
    exec_cwd: &Path,
    cwd_str: &str,
    timeout_secs: u64,
    auth_verdict: &'static str,
    filter_opts: &OutputFilterOptions,
    auto_bg: Option<(&super::JobManager, super::OwnedWsInflightGuard)>,
) -> (Value, &'static str) {
    let mut command = build_shell_command(cmd_str, exec_cwd);
    let started_at = Instant::now();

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

    let deadline = started_at + Duration::from_secs(timeout_secs);
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    if let Some((job_mgr, slot_guard)) = auto_bg {
                        let adopted = job_mgr.adopt_running_job(
                            cmd_str,
                            cwd_str,
                            super::safety::active_session_id_opt(),
                            started_at,
                            child,
                            #[cfg(windows)]
                            job_guard,
                            out_pipe,
                            err_pipe,
                            slot_guard,
                            filter_opts,
                        );
                        return (adopted, auth_verdict);
                    }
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
            "timeout",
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
        if ok { auth_verdict } else { "exit_nonzero" },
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
    let timeout_secs = clamp_cmd_timeout_secs(args.get("timeout_secs").and_then(|v| v.as_u64()));
    let auto_background = args.get("auto_background").and_then(|v| v.as_bool()).unwrap_or(false);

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

    let Some(slot_guard) = super::try_acquire_owned_ws_slot(&state.ws_cmd_inflight, MAX_HEAVY_CMD_INFLIGHT) else {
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
    let (auto_bg_arg, _sync_slot) = if auto_background {
        (Some((state.job_manager.as_ref(), slot_guard)), None)
    } else {
        (None, Some(slot_guard))
    };
    let (res, final_verdict) = run_powershell_bounded(
        cmd_str,
        &exec_cwd,
        &display_cwd,
        timeout_secs,
        auth_verdict,
        &filter_opts,
        auto_bg_arg,
    );
    (res, log_target, final_verdict)
}

pub(super) const DEFAULT_CMD_TIMEOUT_SECS: u64 = 15;
pub(super) const MIN_CMD_TIMEOUT_SECS: u64 = 1;
pub(super) const MAX_CMD_TIMEOUT_SECS: u64 = 20;

pub(super) fn clamp_cmd_timeout_secs(raw: Option<u64>) -> u64 {
    raw.unwrap_or(DEFAULT_CMD_TIMEOUT_SECS)
        .clamp(MIN_CMD_TIMEOUT_SECS, MAX_CMD_TIMEOUT_SECS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_cmd_timeout_secs_enforces_w9_7_bounds() {
        assert_eq!(clamp_cmd_timeout_secs(None), 15);
        assert_eq!(clamp_cmd_timeout_secs(Some(0)), 1);
        assert_eq!(clamp_cmd_timeout_secs(Some(1)), 1);
        assert_eq!(clamp_cmd_timeout_secs(Some(12)), 12);
        assert_eq!(clamp_cmd_timeout_secs(Some(20)), 20);
        assert_eq!(clamp_cmd_timeout_secs(Some(90)), 20);
    }
}
