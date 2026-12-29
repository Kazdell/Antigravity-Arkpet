//! Security-enforced FFI bindings bridging `mcp_execute` JS `api.*` calls to MCP tools.
//!
//! Every `api.*` call passes through:
//! 1. Call-count cap (`<= 32` calls per script) & sandbox deadline check.
//! 2. Re-entrancy guard (blocks `mcp_execute` / `mcp_batch` / `mcp_search`).
//! 3. OAuth scope check (`has_tool_scope`).
//! 4. Rate limiter (`state.check_tool_cmd_rate`).
//! 5. Fail-fast approval preflight (`APPROVAL_REQUIRED` instead of blocking 120s).
//! 6. FFI deadline clamping (`ws_run_command <= min(15s, remaining)`, `ws_job_poll <= min(20s, remaining)`, `agy_ask <= min(20s, remaining)`).
//! 7. Audit logging (`state.record_tool_log`).

use std::time::Instant;

use serde_json::{json, Map, Value};

use super::preflight::{preflight_requires_approval, PreflightVerdict};
#[cfg(test)]
use super::super::tools::execute_leaf_tool;
use super::super::tools::{execute_leaf_tool_unlogged_with_session, has_tool_scope};
use super::super::McpState;

pub(super) const MAX_API_CALLS_PER_SCRIPT: usize = 32;
pub(super) const MAX_SANDBOX_RUN_CMD_SECS: u64 = 15;
pub(super) const MAX_CONSOLE_LOG_BYTES: usize = 8 * 1024;
pub(super) const MAX_CONSOLE_LOG_LINES: usize = 128;

#[derive(Debug, Clone)]
struct SandboxAbort {
code: &'static str,
error: String,
tool: Option<String>,
target: Option<String>,
hint: Option<String>,
retry_after: Option<u64>,
retry_after_ms: Option<u64>,
}

pub(super) struct SandboxBridge<'a> {
state: &'a McpState,
scopes: &'a [String],
session_id: &'a str,
deadline: Option<Instant>,
pub(super) api_calls: usize,
pub(super) os_tool_us: u64,
pub(super) console_logs: Vec<String>,
console_bytes: usize,
pub(super) console_truncated: bool,
spill_scopes: Vec<&'static str>,
outer_precharged: bool,
abort: Option<SandboxAbort>,
}

impl<'a> SandboxBridge<'a> {
pub(super) fn new(
    state: &'a McpState,
    scopes: &'a [String],
    session_id: &'a str,
    deadline: Option<Instant>,
    outer_precharged: bool,
) -> Self {
    Self {
        state,
        scopes,
        session_id,
        deadline,
        api_calls: 0,
        os_tool_us: 0,
        console_logs: Vec::new(),
        console_bytes: 0,
        console_truncated: false,
        spill_scopes: Vec::new(),
        outer_precharged,
        abort: None,
    }
}

pub(super) fn take_abort_json(&mut self, elapsed_ms: u64) -> Option<Value> {
    let abort = self.abort.take()?;
    let mut out = json!({
        "ok": false,
        "code": abort.code,
        "error": abort.error,
        "apiCalls": self.api_calls,
        "durationMs": elapsed_ms,
        "logs": self.console_logs,
    });
    if abort.code == super::guard::BUSY_RETRY_ERROR_CODE {
        out["error_code"] = json!(super::guard::BUSY_RETRY_ERROR_CODE);
    }
    if let Some(tool) = abort.tool {
        out["tool"] = json!(tool);
    }
    if let Some(target) = abort.target {
        out["target"] = json!(target);
    }
    if let Some(hint) = abort.hint {
        out["hint"] = json!(hint);
    }
    if let Some(retry_after) = abort.retry_after {
        out["retryAfter"] = json!(retry_after);
        out["retry_after"] = json!(retry_after);
    }
    if let Some(retry_after_ms) = abort.retry_after_ms {
        out["retry_after_ms"] = json!(retry_after_ms);
    }
    if self.console_truncated {
        out["logsTruncated"] = json!(true);
    }
    Some(out)
}

/// B2-#55: Returns the least-privilege OAuth scope required to read any spilled payload
/// produced during this script execution (never hardcoded to `"ws:read"`).
pub(super) fn required_spill_scope(&self) -> String {
    if !self.spill_scopes.is_empty() {
        return self.spill_scopes.join(" ");
    }
    if self.scopes.iter().any(|s| s == "pet:read") {
        return "pet:read".to_string();
    }
    self.scopes
        .first()
        .cloned()
        .unwrap_or_else(|| "pet:write".to_string())
}

fn record_spill_scope(&mut self, mapped_tool: &str) {
    let tool_scope = tool_required_scope(mapped_tool, self.scopes);
    merge_spill_scope_set(&mut self.spill_scopes, tool_scope);
}

pub(super) fn push_console(&mut self, level: &str, msg: &str) {
    if self.console_truncated {
        return;
    }
    // B2-#67: Enforce line-count cap in addition to byte cap so empty/tiny log spam cannot bloat JSON arrays.
    if self.console_logs.len() >= MAX_CONSOLE_LOG_LINES {
        self.console_truncated = true;
        return;
    }
    let line = if level == "warn" {
        format!("[warn] {msg}")
    } else {
        msg.to_string()
    };
    let needed = line.len() + 1;
    if self.console_bytes + needed > MAX_CONSOLE_LOG_BYTES {
        let rem = MAX_CONSOLE_LOG_BYTES.saturating_sub(self.console_bytes);
        if rem > 16 {
            let mut end = rem.min(line.len());
            while end > 0 && !line.is_char_boundary(end) {
                end -= 1;
            }
            self.console_logs.push(format!("{}...", &line[..end]));
        }
        self.console_truncated = true;
        return;
    }
    self.console_bytes += needed;
    self.console_logs.push(line);
}

pub(super) fn remaining_secs(&self) -> Option<u64> {
    let Some(deadline) = self.deadline else {
        return Some(20);
    };
    // B2-#65: Treat zero remaining duration as expired timeout immediately.
    let rem = deadline.saturating_duration_since(Instant::now());
    if rem.is_zero() {
        return None;
    }
    // Round up sub-second remainder to at least 1s while still strictly bounded by deadline.
    Some(rem.as_secs().max(1))
}

pub(super) fn invoke_tool(
    &mut self,
    mapped_tool: &str,
    mut args: Map<String, Value>,
) -> Result<Value, String> {
    // B2-#56: Strip all `_`-prefixed keys from untrusted JS input before preflight or host metadata injection.
    strip_internal_keys(&mut args);

    if let Some(ref ab) = self.abort {
        return Err(ab.error.clone());
    }

    if matches!(mapped_tool, "mcp_execute" | "mcp_batch" | "mcp_search") {
        let msg = format!("REENTRANCY_DENIED: cannot call '{}' inside mcp_execute", mapped_tool);
        self.set_abort("REENTRANCY_DENIED", msg.clone(), Some(mapped_tool), None, None);
        return Err(msg);
    }

    let Some(rem_secs) = self.remaining_secs() else {
        let msg = "TIMEOUT: mcp_execute deadline exceeded".to_string();
        self.set_abort("TIMEOUT", msg.clone(), Some(mapped_tool), None, None);
        return Err(msg);
    };

    if self.api_calls >= MAX_API_CALLS_PER_SCRIPT {
        let msg = format!(
            "CALL_LIMIT_EXCEEDED: max {} api.* calls per mcp_execute script",
            MAX_API_CALLS_PER_SCRIPT
        );
        self.set_abort("CALL_LIMIT_EXCEEDED", msg.clone(), Some(mapped_tool), None, None);
        return Err(msg);
    }
    self.api_calls += 1;
    let call_start = Instant::now();
    let call_num = self.api_calls as u32;

    // 1. OAuth scope check (1-1 with registry.rs)
    if !has_tool_scope(mapped_tool, self.scopes) {
        self.state.record_tool_activity(mapped_tool, "code_mode", "denied", call_start.elapsed().as_millis() as u64, call_num, 0);
        let msg = format!("ACCESS_DENIED: missing required scope for tool '{}'", mapped_tool);
        self.set_abort("ACCESS_DENIED", msg.clone(), Some(mapped_tool), None, None);
        return Err(msg);
    }

    // 2. B2-#57: Enforce rate limiter from call #1 (`api_calls >= 1`) when not already
    // pre-charged by the HTTP router's outer `tools/call` budget (keeping 0-api=1, 5-api=5),
    // and always propagate `retry_after` to caller.
    let rate_check = if !self.outer_precharged || self.api_calls > 1 {
        self.state.check_tool_cmd_rate(self.session_id, 1)
    } else {
        Ok(())
    };
    if let Err((rate_msg, retry_after)) = rate_check {
        self.state.record_tool_activity(mapped_tool, "code_mode", "rate_limited", call_start.elapsed().as_millis() as u64, call_num, 0);
        let msg = format!("RATE_LIMITED: {} (retry after {}s)", rate_msg, retry_after);
        let hint = format!("Wait {}s before retrying.", retry_after);
        self.abort = Some(SandboxAbort {
            code: "RATE_LIMITED",
            error: msg.clone(),
            tool: Some(mapped_tool.to_string()),
            target: None,
            hint: Some(hint),
            retry_after: Some(retry_after),
            retry_after_ms: None,
        });
        return Err(msg);
    }

    // 3. Fail-fast approval preflight (never block 120s inside sandbox; fail-closed on Deny)
    match preflight_requires_approval(self.state, mapped_tool, &args) {
        PreflightVerdict::Allow => {}
        PreflightVerdict::RequireApproval { target, hint } => {
            self.state.record_tool_activity(mapped_tool, &target, "approval_required", call_start.elapsed().as_millis() as u64, call_num, 0);
            let msg = format!(
                "APPROVAL_REQUIRED: '{}' on '{}' requires manual approval outside mcp_execute",
                mapped_tool, target
            );
            self.set_abort("APPROVAL_REQUIRED", msg.clone(), Some(mapped_tool), Some(target), Some(hint));
            return Err(msg);
        }
        PreflightVerdict::Deny { reason } => {
            self.state.record_tool_activity(mapped_tool, "preflight_denied", "denied", call_start.elapsed().as_millis() as u64, call_num, 0);
            let msg = format!("PREFLIGHT_DENIED: {reason}");
            self.set_abort("PREFLIGHT_DENIED", msg.clone(), Some(mapped_tool), None, None);
            return Err(msg);
        }
    }

    // 4. B2-#64: Acquire Write/Shell lane slot strictly around the mutating/shell tool call
    // (released immediately on return) and emit standardized `BUSY_RETRY` + `retry_after_ms`.
    let write_lane_guard = if !super::super::tools::is_read_only_tool(mapped_tool) {
        match super::ScriptExecutionPermit::try_acquire(
            &self.state.code_exec_write_inflight,
            super::super::MAX_CONCURRENT_WRITE_EXEC,
        ) {
            Some(guard) => Some(guard),
            None => {
                let msg = format!(
                    "BUSY_RETRY: max {} concurrent write/shell mcp_execute calls active; retry shortly",
                    super::super::MAX_CONCURRENT_WRITE_EXEC
                );
                self.abort = Some(SandboxAbort {
                    code: super::guard::BUSY_RETRY_ERROR_CODE,
                    error: msg.clone(),
                    tool: Some(mapped_tool.to_string()),
                    target: None,
                    hint: Some(format!("Retry after {}ms.", super::guard::BUSY_RETRY_AFTER_MS)),
                    retry_after: None,
                    retry_after_ms: Some(super::guard::BUSY_RETRY_AFTER_MS),
                });
                return Err(msg);
            }
        }
    } else {
        None
    };

    // 5. FFI deadline clamping for blocking tools & spill scope tracking
    clamp_blocking_tool_timeout(mapped_tool, &mut args, rem_secs);
    self.record_spill_scope(mapped_tool);

    // 6. Execute underlying tool and capture rich activity telemetry
    if matches!(mapped_tool, "ws_job_start" | "ws_job_poll" | "ws_job_cancel") && !self.session_id.is_empty() {
        args.insert("_sessionId".into(), json!(self.session_id));
    }
    let (mut res, raw_target, raw_verdict) = if mapped_tool == "ws_read_spill" {
        let v = match parse_read_spill_args(&args) {
            Ok((id, offset, limit)) => {
                self.state.spill_store.read(id, self.session_id, self.scopes, offset, limit)
            }
            Err(invalid) => invalid,
        };
        (v, "spill".to_string(), "")
    } else {
        execute_leaf_tool_unlogged_with_session(self.state, mapped_tool, &args, self.scopes, self.session_id)
    };
    drop(write_lane_guard);
    // P05: Attach concise signature hint on missing/invalid argument errors.
    if res.get("ok") == Some(&Value::Bool(false)) {
        let err_txt = res.get("error").and_then(|v| v.as_str()).unwrap_or("");
        if err_txt.contains("is required") || err_txt.contains("must be") {
            if let Some(hint) = super::registry::tool_signature_hint(mapped_tool) {
                if let Some(obj) = res.as_object_mut() {
                    obj.insert("signatureHint".into(), json!(hint));
                }
            }
        }
    }
    let call_us = call_start.elapsed().as_micros().min(u32::MAX as u128) as u64;
    self.os_tool_us = self.os_tool_us.saturating_add(call_us);
    let dur_ms = call_us / 1000;
    let ok_flag = res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    let trunc_bytes = res.get("truncatedBytes").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let log_target = if raw_target.trim().is_empty() { "code_mode" } else { raw_target.as_str() };
    let log_verdict = if !raw_verdict.is_empty() { raw_verdict } else if ok_flag { "ok" } else { "error" };
    self.state.record_tool_activity(mapped_tool, log_target, log_verdict, dur_ms, call_num, trunc_bytes);

    // Post-call deadline re-check so a timed-out command surfaces cleanly as TIMEOUT if deadline hit
    if self.deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        let msg = "TIMEOUT: mcp_execute deadline exceeded during tool execution".to_string();
        self.set_abort("TIMEOUT", msg.clone(), Some(mapped_tool), None, None);
        return Err(msg);
    }

    Ok(res)
}

fn set_abort(
    &mut self,
    code: &'static str,
    error: String,
    tool: Option<&str>,
    target: Option<String>,
    hint: Option<String>,
) {
    self.abort = Some(SandboxAbort {
        code,
        error,
        tool: tool.map(str::to_string),
        target,
        hint,
        retry_after: None,
        retry_after_ms: None,
    });
}
}

/// B2-#66: Strictly validate `ws_read_spill` `id`, `offset`, and `limit` arguments.
pub(super) fn parse_read_spill_args(args: &Map<String, Value>) -> Result<(&str, usize, Option<usize>), Value> {
let id = match args.get("id").and_then(|v| v.as_str()).map(str::trim) {
    Some(s) if !s.is_empty() => s,
    _ => {
        return Err(json!({
            "ok": false,
            "code": "INVALID_ARGS",
            "error": "id is required and must be a non-empty string"
        }));
    }
};
let offset = match args.get("offset") {
    None | Some(Value::Null) => 0usize,
    Some(v) => match v.as_u64().and_then(|n| usize::try_from(n).ok()) {
        Some(n) => n,
        None => {
            return Err(json!({
                "ok": false,
                "code": "INVALID_ARGS",
                "error": "offset must be a non-negative integer"
            }));
        }
    },
};
let limit = match args.get("limit") {
    None | Some(Value::Null) => None,
    Some(v) => match v.as_u64().and_then(|n| usize::try_from(n).ok()) {
        Some(n) if n >= 1 => Some(n),
        _ => {
            return Err(json!({
                "ok": false,
                "code": "INVALID_ARGS",
                "error": format!(
                    "limit must be a positive integer (>= 1, max {})",
                    super::spill::MAX_READ_SPILL_BYTES
                )
            }));
        }
    },
};
Ok((id, offset, limit))
}

pub(super) fn strip_internal_keys(args: &mut Map<String, Value>) {
args.retain(|k, _| !k.starts_with('_'));
}

/// Maps every leaf tool to its real least-privilege OAuth scope (aligned 1-1 with `tools::has_tool_scope`).
pub(in crate::bridges::mcp_server) fn tool_required_scope(tool: &str, caller_scopes: &[String]) -> &'static str {
match tool {
    "get_pet_status" | "list_pets" | "list_notes" | "list_reminders" => "pet:read",
    "ws_project_info"
    | "ws_list_dir"
    | "ws_stat"
    | "ws_glob"
    | "ws_read_spill"
    | "ws_read_file"
    | "ws_search_text"
    | "ws_read_batch"
    | "ws_job_poll"
    | "ws_job_list"
    | "ws_git_inspect"
    | "ws_approval_status" => "ws:read",
    "ws_write_file"
    | "ws_edit_file"
    | "ws_write_batch"
    | "ws_patch"
    | "ws_move"
    | "ws_delete"
    | "ws_undo_edit"
    | "ws_run_command"
    | "ws_job_start"
    | "ws_job_cancel" => "ws:write",
    "desktop_status"
    | "desktop_sys_health"
    | "desktop_observe"
    | "desktop_inspect_ui"
    | "desktop_windows"
    | "desktop_reflex_status" => "desktop:read",
    "desktop_session"
    | "desktop_act"
    | "desktop_click_and_verify"
    | "desktop_wait_for_change"
    | "desktop_start_reflex_session"
    | "desktop_stop_reflex_session"
    | "desktop_focus_window"
    | "desktop_open_url"
    | "overlay_annotate" => "desktop:write",
    "bridge_list_tasks" => "bridge:read",
    "bridge_post_task" | "bridge_reply_task" => "bridge:write",
    "bridge_swarm_state" => {
        if caller_scopes.iter().any(|s| s == "bridge:read") {
            "bridge:read"
        } else {
            "bridge:write"
        }
    }
    "agy_list_conversations" => "agy:read",
    "agy_ask" => "agy:write",
    _ => "pet:write",
}
}

/// L4-17: Track the union of required scopes across namespaces instead of escalating
/// two read-only namespaces (e.g. `ws:read` + `desktop:read`) to `pet:write`.
pub(super) fn merge_spill_scope_set(scopes: &mut Vec<&'static str>, next: &'static str) {
    if scopes.contains(&next) {
        return;
    }
    let subsumed_read = match next {
        "ws:write" => Some("ws:read"),
        "desktop:write" => Some("desktop:read"),
        "bridge:write" => Some("bridge:read"),
        "agy:write" => Some("agy:read"),
        "pet:write" => Some("pet:read"),
        _ => None,
    };
    if let Some(r) = subsumed_read {
        scopes.retain(|s| *s != r);
    }
    let already_subsumed_by = match next {
        "ws:read" => Some("ws:write"),
        "desktop:read" => Some("desktop:write"),
        "bridge:read" => Some("bridge:write"),
        "agy:read" => Some("agy:write"),
        "pet:read" => Some("pet:write"),
        _ => None,
    };
    if let Some(w) = already_subsumed_by {
        if scopes.contains(&w) {
            return;
        }
    }
    scopes.push(next);
    scopes.sort_unstable();
}

fn clamp_blocking_tool_timeout(tool: &str, args: &mut Map<String, Value>, rem_secs: u64) {
match tool {
    "ws_run_command" => {
        let cap = MAX_SANDBOX_RUN_CMD_SECS.min(rem_secs).max(1);
        let req = args
            .get("timeout_secs")
            .and_then(|v| v.as_u64())
            .unwrap_or(cap);
        args.insert("timeout_secs".into(), json!(req.min(cap).max(1)));
    }
    "ws_job_poll" => {
        let cap = rem_secs.clamp(1, 20);
        let req = args.get("wait_secs").and_then(|v| v.as_u64()).unwrap_or(cap);
        args.insert("wait_secs".into(), json!(req.min(cap).max(1)));
    }
    "agy_ask" => {
        let cap = rem_secs.clamp(1, 20);
        let req = args
            .get("timeout_secs")
            .and_then(|v| v.as_u64())
            .unwrap_or(cap);
        args.insert("timeout_secs".into(), json!(req.min(cap).max(1)));
    }
    _ => {
        let _ = super::desktop_sdk::clamp_desktop_blocking_timeout(tool, args, rem_secs);
    }
}
}

#[cfg(test)]
mod tests;
