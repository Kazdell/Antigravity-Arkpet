//! MCP tool handlers (`ws_job_start`, `ws_job_poll`, `ws_job_cancel`, `ws_job_list`) and job env validation.

use std::path::{Component, Path, PathBuf};

use serde_json::{json, Map, Value};

use super::super::super::McpState;
use super::super::safety::{authorize_command, resolve_command_cwd};
use super::super::{active_workspace_and_roots, try_acquire_owned_ws_slot, MAX_HEAVY_CMD_INFLIGHT};
use super::{DEFAULT_IDLE_TIMEOUT_SECS, MIN_POLL_WAIT_SECS};

const DEFAULT_POLL_WAIT_SECS: u64 = 12;
const MAX_POLL_WAIT_SECS: u64 = 20;
const DEFAULT_POLL_MAX_CHARS: usize = 16_000;
const DEFAULT_TAIL_LINES: usize = 100;
const JOB_BUSY_RETRY_AFTER_MS: u64 = 1_000;

const ALLOWED_JOB_ENV_VARS: &[&str] = &[
    "RUST_LOG",
    "RUST_BACKTRACE",
    "NO_COLOR",
    "CI",
    "FORCE_COLOR",
    "CARGO_TERM_COLOR",
    "CARGO_TARGET_DIR",
    "NODE_ENV",
    "PYTHONUTF8",
    "PYTHONIOENCODING",
];

const BLOCKED_JOB_ENV_VARS: &[&str] = &[
    "PATH",
    "RUSTC_WRAPPER",
    "NODE_OPTIONS",
    "PSMODULEPATH",
    "COMSPEC",
    "COR_PROFILER",
    "LD_PRELOAD",
    "DYLD_INSERT_LIBRARIES",
    "PYTHONPATH",
    "PERL5OPT",
    "RUBYOPT",
    "JAVA_TOOL_OPTIONS",
    "PATHEXT",
    "CARGO_BUILD_RUSTC_WRAPPER",
    "RUSTFLAGS",
];

fn canonicalize_deepest(path: &Path) -> Option<PathBuf> {
    let mut cur = path.to_path_buf();
    let mut suffix = Vec::new();
    while !cur.exists() {
        let name = cur.file_name()?.to_os_string();
        suffix.push(name);
        if !cur.pop() {
            return None;
        }
    }
    let mut base = std::fs::canonicalize(&cur).ok()?;
    for seg in suffix.into_iter().rev() {
        base.push(seg);
    }
    Some(base)
}

/// Validates `CARGO_TARGET_DIR` against UNC/NTLM leaks, `..` traversal, and workspace-root escape (14P5-B6).
pub(super) fn validate_cargo_target_dir(
    raw: &str,
    roots: &[PathBuf],
) -> Result<String, (String, &'static str)> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with(r"\\")
        || trimmed.starts_with("//")
        || trimmed.starts_with(r"\??\")
    {
        return Err((
            "ACCESS_DENIED: CARGO_TARGET_DIR cannot be empty or a UNC/device path".into(),
            "denied",
        ));
    }
    let p = Path::new(trimmed);
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err((
            "ACCESS_DENIED: CARGO_TARGET_DIR cannot contain '..' path traversal".into(),
            "denied",
        ));
    }
    let Some(first_root) = roots.first() else {
        return Err((
            "ACCESS_DENIED: CARGO_TARGET_DIR requires an active workspace root".into(),
            "denied",
        ));
    };
    let candidate = if p.is_absolute() {
        p.to_path_buf()
    } else {
        first_root.join(p)
    };
    let Some(canon_target) = canonicalize_deepest(&candidate) else {
        return Err((
            "ACCESS_DENIED: CARGO_TARGET_DIR cannot be resolved within workspace".into(),
            "denied",
        ));
    };
    let inside_any_root = roots.iter().any(|r| {
        std::fs::canonicalize(r)
            .ok()
            .is_some_and(|cr| canon_target.starts_with(&cr))
    });
    if !inside_any_root {
        return Err((
            "ACCESS_DENIED: CARGO_TARGET_DIR must reside inside the active workspace root".into(),
            "denied",
        ));
    }
    let clean = canon_target.to_string_lossy();
    Ok(clean.strip_prefix(r"\\?\").unwrap_or(&clean).to_string())
}

pub(super) fn validate_job_env(
    args: &Map<String, Value>,
    roots: &[PathBuf],
) -> Result<Vec<(String, String)>, (String, &'static str)> {
    let Some(env_val) = args.get("env") else {
        return Ok(Vec::new());
    };
    if env_val.is_null() {
        return Ok(Vec::new());
    }
    let Some(env_map) = env_val.as_object() else {
        return Err((
            "env must be a JSON object mapping string names to string values".into(),
            "error",
        ));
    };
    let mut validated = Vec::with_capacity(env_map.len());
    for (raw_key, val) in env_map {
        let key = raw_key.trim();
        if key.is_empty() || key.contains('=') || key.contains('\0') {
            return Err((
                format!("Invalid environment variable name: '{}'", raw_key),
                "error",
            ));
        }
        let Some(val_str) = val.as_str() else {
            return Err((
                format!("Environment variable '{}' value must be a string", key),
                "error",
            ));
        };
        if val_str.contains('\0') {
            return Err((
                format!("Environment variable '{}' value contains NUL byte", key),
                "error",
            ));
        }
        let upper = key.to_ascii_uppercase();
        if BLOCKED_JOB_ENV_VARS.contains(&upper.as_str()) {
            return Err((
                format!(
                    "ACCESS_DENIED: environment variable '{}' is blocked for security reasons",
                    key
                ),
                "denied",
            ));
        }
        if !ALLOWED_JOB_ENV_VARS.contains(&upper.as_str()) {
            return Err((
                format!(
                    "ACCESS_DENIED: environment variable '{}' is not permitted (allowed: {})",
                    key,
                    ALLOWED_JOB_ENV_VARS.join(", ")
                ),
                "denied",
            ));
        }
        if upper == "CARGO_TARGET_DIR" {
            let safe_dir = validate_cargo_target_dir(val_str, roots)?;
            validated.push((upper, safe_dir));
        } else {
            validated.push((upper, val_str.to_string()));
        }
    }
    Ok(validated)
}

fn caller_session_id(args: &Map<String, Value>) -> Option<&str> {
    args.get("_sessionId")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(in crate::bridges::mcp_server::workspace_tools) fn tool_ws_job_start(
    state: &McpState,
    args: &Map<String, Value>,
) -> (Value, String, &'static str) {
    let cmd_str = args
        .get("command")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if cmd_str.is_empty() {
        return (
            json!({ "ok": false, "error": "command is required" }),
            String::new(),
            "error",
        );
    }
    let log_target = cmd_str.to_string();
    let (ws, roots) = active_workspace_and_roots(state);
    let extra_env = match validate_job_env(args, &roots) {
        Ok(env) => env,
        Err((msg, v)) => return (json!({ "ok": false, "error": msg }), log_target, v),
    };

    let (resolved_cwd, verdict) = match resolve_command_cwd(args, &roots) {
        Ok(res) => res,
        Err((msg, v)) => return (json!({ "ok": false, "error": msg }), log_target, v),
    };
    let cwd_str = resolved_cwd.to_string_lossy().to_string();
    let auth_verdict = match authorize_command(state, ws.as_ref(), verdict, cmd_str, &cwd_str) {
        Ok(v) => v,
        Err((msg, v)) => return (json!({ "ok": false, "error": msg }), log_target, v),
    };

    // 14P5-I4: Check per-session capacity BEFORE occupying the global concurrency slot.
    let session_id = caller_session_id(args).map(str::to_string);
    if let Err(msg) = state.job_manager.check_session_capacity(session_id.as_deref()) {
        return (
            json!({
                "ok": false,
                "code": "BUSY_RETRY",
                "retry_after_ms": JOB_BUSY_RETRY_AFTER_MS,
                "error": msg,
            }),
            log_target,
            "error",
        );
    }

    let Some(slot_guard) =
        try_acquire_owned_ws_slot(&state.ws_cmd_inflight, MAX_HEAVY_CMD_INFLIGHT)
    else {
        return (
            json!({
                "ok": false,
                "code": "BUSY_RETRY",
                "retry_after_ms": JOB_BUSY_RETRY_AFTER_MS,
                "error": format!("BUSY_RETRY: max {} concurrent workspace commands/jobs active; retry shortly", MAX_HEAVY_CMD_INFLIGHT),
            }),
            log_target,
            "error",
        );
    };

    let exec_cwd = match cwd_str.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => resolved_cwd,
    };
    let display_cwd = exec_cwd.to_string_lossy().to_string();
    let idle_timeout_secs = args
        .get("idleTimeoutSecs")
        .or_else(|| args.get("idle_timeout_secs"))
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_IDLE_TIMEOUT_SECS)
        .clamp(30, 3600);
    match state.job_manager.start_job(
        cmd_str,
        &exec_cwd,
        &display_cwd,
        &extra_env,
        session_id,
        idle_timeout_secs,
        slot_guard,
    ) {
        Ok(val) => (val, log_target, auth_verdict),
        Err(msg) => {
            let code = if msg.starts_with("BUSY_RETRY:") { "BUSY_RETRY" } else { "ERROR" };
            (json!({ "ok": false, "code": code, "retry_after_ms": JOB_BUSY_RETRY_AFTER_MS, "error": msg }), log_target, "error")
        }
    }
}

pub(in crate::bridges::mcp_server::workspace_tools) fn tool_ws_job_poll(
    state: &McpState,
    args: &Map<String, Value>,
) -> (Value, String, &'static str) {
    let job_id = args
        .get("job_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if job_id.is_empty() {
        return (
            json!({ "ok": false, "error": "job_id is required" }),
            String::new(),
            "error",
        );
    }
    let wait_secs = clamp_poll_wait_secs(args.get("wait_secs").and_then(|v| v.as_u64()));
    let cursor = args.get("cursor").and_then(|v| v.as_u64());
    let tail_lines = args
        .get("tail_lines")
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_TAIL_LINES as u64)
        .clamp(1, 2000) as usize;
    let max_chars = args
        .get("max_chars")
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_POLL_MAX_CHARS as u64)
        .clamp(256, 32_000) as usize;

    match state.job_manager.poll_job(
        job_id,
        caller_session_id(args),
        wait_secs,
        cursor,
        tail_lines,
        max_chars,
    ) {
        Ok(val) => (val, job_id.to_string(), "auto"),
        Err(msg) => {
            let (code, verdict) = if msg.starts_with("NOT_FOUND:") {
                ("NOT_FOUND", "not_found")
            } else if msg.starts_with("BUSY_RETRY:") {
                ("BUSY_RETRY", "busy_retry")
            } else {
                ("ERROR", "error")
            };
            (json!({ "ok": false, "code": code, "error": msg }), job_id.to_string(), verdict)
        }
    }
}

pub(in crate::bridges::mcp_server::workspace_tools) fn tool_ws_job_cancel(
    state: &McpState,
    args: &Map<String, Value>,
) -> (Value, String, &'static str) {
    let job_id = args
        .get("job_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if job_id.is_empty() {
        return (
            json!({ "ok": false, "error": "job_id is required" }),
            String::new(),
            "error",
        );
    }
    match state
        .job_manager
        .cancel_job_for_session(job_id, caller_session_id(args))
    {
        Ok(val) => (val, job_id.to_string(), "auto"),
        Err(msg) => {
            let code = if msg.starts_with("NOT_FOUND:") { "NOT_FOUND" } else { "ERROR" };
            (json!({ "ok": false, "code": code, "error": msg }), job_id.to_string(), "error")
        }
    }
}

pub(in crate::bridges::mcp_server::workspace_tools) fn tool_ws_job_list(
    state: &McpState,
) -> (Value, String, &'static str) {
    (state.job_manager.list_jobs(), String::new(), "auto")
}

pub(super) fn clamp_poll_wait_secs(raw: Option<u64>) -> u64 {
    raw.unwrap_or(DEFAULT_POLL_WAIT_SECS)
        .clamp(MIN_POLL_WAIT_SECS, MAX_POLL_WAIT_SECS)
}
