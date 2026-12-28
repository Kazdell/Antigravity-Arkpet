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

use std::path::PathBuf;
use std::time::Instant;

use serde_json::{json, Map, Value};

use crate::core::assistant::{
    default_workspace_cwd, path_git_write_guard, resolve_safe_path, PathAccessVerdict,
};

use super::super::tools::{execute_leaf_tool, has_tool_scope};
use super::super::workspace_tools::safety::check_command_needs_approval;
use super::super::McpState;

pub(super) const MAX_API_CALLS_PER_SCRIPT: usize = 32;
pub(super) const MAX_SANDBOX_RUN_CMD_SECS: u64 = 15;
pub(super) const MAX_CONSOLE_LOG_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone)]
pub(super) struct SandboxAbort {
    pub(super) code: &'static str,
    pub(super) error: String,
    pub(super) tool: Option<String>,
    pub(super) target: Option<String>,
    pub(super) hint: Option<String>,
}

pub(super) struct SandboxBridge<'a> {
    pub(super) state: &'a McpState,
    pub(super) scopes: &'a [String],
    pub(super) session_id: &'a str,
    pub(super) deadline: Instant,
    pub(super) api_calls: usize,
    pub(super) console_logs: Vec<String>,
    pub(super) console_bytes: usize,
    pub(super) console_truncated: bool,
    abort: Option<SandboxAbort>,
    pub(super) write_lane_guard: Option<super::CodeExecSlotGuard<'a>>,
}

impl<'a> SandboxBridge<'a> {
    pub(super) fn new(
        state: &'a McpState,
        scopes: &'a [String],
        session_id: &'a str,
        deadline: Instant,
    ) -> Self {
        Self {
            state,
            scopes,
            session_id,
            deadline,
            api_calls: 0,
            console_logs: Vec::new(),
            console_bytes: 0,
            console_truncated: false,
            abort: None,
            write_lane_guard: None,
        }
    }

    pub(super) fn take_abort(&mut self) -> Option<SandboxAbort> { self.abort.take() }

    pub(super) fn push_console(&mut self, level: &str, msg: &str) {
        if self.console_truncated {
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
        let now = Instant::now();
        if now >= self.deadline {
            return None;
        }
        let rem = self.deadline.saturating_duration_since(now);
        // Round up sub-second remainder to at least 1s while still strictly bounded by deadline.
        Some(rem.as_secs().max(1))
    }

    pub(super) fn invoke_tool(
        &mut self,
        mapped_tool: &str,
        mut args: Map<String, Value>,
    ) -> Result<Value, String> {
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

        // 2. Rate limiter check (the 1st api.* call is already charged by the HTTP router's
        // tools/call count; only charge subsequent api.* calls so N calls cost max(1, N)).
        if self.api_calls > 1 {
            if let Err((rate_msg, _retry_after)) = self.state.check_tool_cmd_rate(self.session_id, 1) {
                self.state.record_tool_activity(mapped_tool, "code_mode", "rate_limited", call_start.elapsed().as_millis() as u64, call_num, 0);
                let msg = format!("RATE_LIMITED: {}", rate_msg);
                self.set_abort("RATE_LIMITED", msg.clone(), Some(mapped_tool), None, None);
                return Err(msg);
            }
        }

        // 2b. P21 (QA-hardened): Lazily acquire Write/Shell lane slot (cap 12) on first mutating/shell FFI call.
        if !super::super::tools::is_read_only_tool(mapped_tool) && self.write_lane_guard.is_none() {
            match super::CodeExecSlotGuard::try_acquire(
                &self.state.code_exec_write_inflight,
                super::super::MAX_CONCURRENT_WRITE_EXEC,
            ) {
                Some(guard) => self.write_lane_guard = Some(guard),
                None => {
                    let msg = format!(
                        "BUSY: max {} concurrent write/shell mcp_execute calls active; retry shortly",
                        super::super::MAX_CONCURRENT_WRITE_EXEC
                    );
                    self.set_abort("BUSY", msg.clone(), Some(mapped_tool), None, None);
                    return Err(msg);
                }
            }
        }

        // 3. Fail-fast approval preflight (never block 120s inside sandbox)
        if let Some((target, hint)) = preflight_requires_approval(self.state, mapped_tool, &args) {
            self.state.record_tool_activity(mapped_tool, &target, "approval_required", call_start.elapsed().as_millis() as u64, call_num, 0);
            let msg = format!(
                "APPROVAL_REQUIRED: '{}' on '{}' requires manual approval outside mcp_execute",
                mapped_tool, target
            );
            self.set_abort(
                "APPROVAL_REQUIRED",
                msg.clone(),
                Some(mapped_tool),
                Some(target),
                Some(hint),
            );
            return Err(msg);
        }

        // 4. FFI deadline clamping for blocking tools
        clamp_blocking_tool_timeout(mapped_tool, &mut args, rem_secs);

        // 5. Execute underlying tool and capture rich activity telemetry
        if mapped_tool == "ws_job_start" && !self.session_id.is_empty() {
            args.insert("_sessionId".into(), json!(self.session_id));
        }
        let mut res = if mapped_tool == "ws_read_spill" {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let limit = args.get("limit").and_then(|v| v.as_u64()).map(|v| v as usize);
            self.state.spill_store.read(id, self.session_id, self.scopes, offset, limit)
        } else {
            execute_leaf_tool(self.state, mapped_tool, &args, self.scopes)
        };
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
        let dur_ms = call_start.elapsed().as_millis() as u64;
        let ok_flag = res.get("ok").and_then(|v| v.as_bool()).unwrap_or(true);
        let trunc_bytes = res.get("truncatedBytes").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        self.state.record_tool_activity(mapped_tool, "code_mode", if ok_flag { "ok" } else { "error" }, dur_ms, call_num, trunc_bytes);

        // Post-call deadline re-check so a timed-out command surfaces cleanly as TIMEOUT if deadline hit
        if Instant::now() >= self.deadline {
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
        });
    }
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
        _ => {}
    }
}

/// Checks whether invoking `tool` with `args` would trigger an interactive `request_approval`
/// prompt (which blocks up to 120s). Returns `Some((target, hint))` so `mcp_execute` can
/// fail-fast with `APPROVAL_REQUIRED` instead of hanging a worker thread.
fn preflight_requires_approval(
    state: &McpState,
    tool: &str,
    args: &Map<String, Value>,
) -> Option<(String, String)> {
    match tool {
        "ws_list_dir"
        | "ws_stat"
        | "ws_glob"
        | "ws_read_file"
        | "ws_search_text"
        | "ws_git_inspect"
        | "ws_write_file"
        | "ws_edit_file"
        | "ws_patch"
        | "ws_delete" => {
            let is_write = matches!(tool, "ws_write_file" | "ws_edit_file" | "ws_patch" | "ws_delete");
            let allow_default = matches!(tool, "ws_list_dir" | "ws_search_text" | "ws_git_inspect");
            let raw_path = args.get("path").and_then(|v| v.as_str());
            preflight_path_approval(state, tool, raw_path, allow_default, is_write)
        }
        "ws_move" => {
            let from = args.get("from").or_else(|| args.get("src")).and_then(|v| v.as_str());
            let to = args.get("to").or_else(|| args.get("dst")).and_then(|v| v.as_str());
            preflight_path_approval(state, "ws_move", from, false, true)
                .or_else(|| preflight_path_approval(state, "ws_move", to, false, true))
        }
        "ws_undo_edit" => {
            let op = args.get("op").or_else(|| args.get("action")).and_then(|v| v.as_str());
            if op == Some("restore") {
                let target_path = super::super::workspace_tools::lookup_undo_target_path(state, args)?;
                preflight_path_approval(state, "ws_undo_edit", Some(&target_path), false, true)
            } else {
                None
            }
        }
        "ws_read_batch" => {
            let ops = args.get("ops").and_then(|v| v.as_array())?;
            for item in ops {
                let obj = item.as_object()?;
                let op = obj.get("op").and_then(|v| v.as_str()).unwrap_or("");
                let sub_tool = match op {
                    "list_dir" => "ws_list_dir",
                    "read_file" => "ws_read_file",
                    "search_text" => "ws_search_text",
                    _ => continue,
                };
                let allow_default = matches!(op, "list_dir" | "search_text");
                let raw_path = obj.get("path").and_then(|v| v.as_str());
                if let Some(hit) = preflight_path_approval(state, sub_tool, raw_path, allow_default, false) {
                    return Some(hit);
                }
            }
            None
        }
        "ws_write_batch" => {
            let ops = args.get("ops").and_then(|v| v.as_array())?;
            for item in ops {
                let obj = item.as_object()?;
                let op = obj.get("op").and_then(|v| v.as_str()).unwrap_or("");
                let sub_tool = match op {
                    "write" => "ws_write_file",
                    "edit" => "ws_edit_file",
                    _ => continue,
                };
                let raw_path = obj.get("path").and_then(|v| v.as_str());
                if let Some(hit) = preflight_path_approval(state, sub_tool, raw_path, false, true) {
                    return Some(hit);
                }
            }
            None
        }
        "ws_run_command" | "ws_job_start" => preflight_command_approval(state, tool, args),
        _ => None,
    }
}

fn preflight_path_approval(
    state: &McpState,
    tool: &str,
    raw_path: Option<&str>,
    allow_default_root: bool,
    is_write: bool,
) -> Option<(String, String)> {
    let ws = state.store.active_workspace();
    let roots: Vec<PathBuf> = ws
        .as_ref()
        .map(|w| w.roots.iter().map(PathBuf::from).collect())
        .unwrap_or_default();
    let effective_raw = match raw_path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => p.to_string(),
        None if allow_default_root => default_workspace_cwd(&roots)?.to_string_lossy().to_string(),
        None => return None,
    };
    let (resolved, verdict) = resolve_safe_path(&effective_raw, &roots).ok()?;
    if verdict == PathAccessVerdict::HardDenied {
        return None; // Let underlying handler return ACCESS_DENIED directly.
    }
    let git_guard = if is_write { path_git_write_guard(&resolved) } else { None };
    if git_guard == Some("git_hooks") {
        return None; // Hard-denied directly.
    }
    let target_str = resolved.to_string_lossy().to_string();
    let hint = format!("Call '{}' directly outside mcp_execute to approve this action.", tool);
    if git_guard == Some("git_config") {
        return Some((target_str, hint));
    }
    let auto_allowed = match (verdict, ws.as_ref()) {
        (PathAccessVerdict::InsideWorkspace, Some(w)) => !is_write || w.allow_workspace_write,
        _ => false,
    };
    if auto_allowed {
        return None;
    }
    let ws_id = ws.as_ref().map(|w| w.id.as_str()).unwrap_or("");
    if !ws_id.is_empty() && state.store.matches_saved_allow(ws_id, tool, &target_str, "") {
        return None;
    }
    Some((target_str, hint))
}

fn preflight_command_approval(
    state: &McpState,
    tool: &str,
    args: &Map<String, Value>,
) -> Option<(String, String)> {
    let cmd_str = args.get("command").and_then(|v| v.as_str()).unwrap_or("").trim();
    if cmd_str.is_empty() {
        return None;
    }
    let ws = state.store.active_workspace();
    let roots: Vec<PathBuf> = ws
        .as_ref()
        .map(|w| w.roots.iter().map(PathBuf::from).collect())
        .unwrap_or_default();
    let cwd_raw = match args.get("cwd").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => c.to_string(),
        None => default_workspace_cwd(&roots)?.to_string_lossy().to_string(),
    };
    let (resolved_cwd, verdict) = resolve_safe_path(&cwd_raw, &roots).ok()?;
    if verdict == PathAccessVerdict::HardDenied || !resolved_cwd.is_dir() {
        return None;
    }
    let cwd_str = resolved_cwd.to_string_lossy().to_string();
    if !check_command_needs_approval(state, ws.as_ref(), verdict, cmd_str, &cwd_str) {
        return None;
    }
    let hint = format!(
        "Call '{}' directly outside mcp_execute or enable Allow Shell / Always Allow in Studio -> MCP.",
        tool
    );
    Some((cmd_str.to_string(), hint))
}

/// JS bootstrap that constructs the frozen `api` SDK and `console` over hidden host hooks,
/// installs the 64 MB bulk-allocation guard, and deletes the raw host hooks from `globalThis`.
pub(super) const JS_SANDBOX_BOOTSTRAP: &str = r#"
(function() {
  const __call = globalThis.__petHostCall;
  const __log = globalThis.__petHostLog;
  delete globalThis.__petHostCall;
  delete globalThis.__petHostLog;

  const __MEM_CAP = 64 * 1024 * 1024;
  let __memUsed = 0;
  function __chargeMem(bytes) {
    if (!Number.isFinite(bytes) || bytes < 0) return;
    __memUsed += bytes;
    if (__memUsed > __MEM_CAP) {
      throw new RangeError("MEMORY_LIMIT_EXCEEDED: sandbox exceeded 64 MB memory cap");
    }
  }

  const __origRepeat = String.prototype.repeat;
  String.prototype.repeat = function(count) {
    const n = Number(count);
    if (Number.isFinite(n) && n > 0) __chargeMem(this.length * n * 2);
    return __origRepeat.call(this, count);
  };

  const __origJoin = Array.prototype.join;
  Array.prototype.join = function(sep) {
    const s = sep === undefined ? "," : String(sep);
    if (this.length > 1024) __chargeMem(this.length * Math.max(1, s.length) * 2);
    return __origJoin.call(this, sep);
  };

  for (const padFn of ["padStart", "padEnd"]) {
    const origPad = String.prototype[padFn];
    String.prototype[padFn] = function(targetLength, padString) {
      const n = Number(targetLength);
      if (Number.isFinite(n) && n > 0) __chargeMem(n * 2);
      return origPad.call(this, targetLength, padString);
    };
  }

  const __origStrConcat = String.prototype.concat;
  String.prototype.concat = function(...parts) {
    let total = this.length;
    for (const p of parts) total += String(p).length;
    if (total > 1024) __chargeMem(total * 2);
    return __origStrConcat.apply(this, parts);
  };

  const __origArrConcat = Array.prototype.concat;
  Array.prototype.concat = function(...parts) {
    let total = this.length;
    for (const p of parts) total += Array.isArray(p) ? p.length : 1;
    if (total > 1024) __chargeMem(total * 8);
    return __origArrConcat.apply(this, parts);
  };

  const __OrigArray = globalThis.Array;
  globalThis.Array = new Proxy(__OrigArray, {
    construct(target, args, newTarget) {
      if (args.length === 1 && typeof args[0] === "number") __chargeMem(args[0] * 8);
      return Reflect.construct(target, args, newTarget);
    },
    apply(target, thisArg, args) {
      if (args.length === 1 && typeof args[0] === "number") __chargeMem(args[0] * 8);
      return Reflect.apply(target, thisArg, args);
    },
  });

  const __OrigArrayBuffer = globalThis.ArrayBuffer;
  globalThis.ArrayBuffer = function ArrayBuffer(byteLength, opts) {
    __chargeMem(Number(byteLength));
    return opts !== undefined ? new __OrigArrayBuffer(byteLength, opts) : new __OrigArrayBuffer(byteLength);
  };
  globalThis.ArrayBuffer.prototype = __OrigArrayBuffer.prototype;

  for (const [name, bpe] of [
    ["Uint8Array", 1], ["Int8Array", 1], ["Uint8ClampedArray", 1],
    ["Int16Array", 2], ["Uint16Array", 2],
    ["Int32Array", 4], ["Uint32Array", 4], ["Float32Array", 4],
    ["Float64Array", 8], ["BigInt64Array", 8], ["BigUint64Array", 8]
  ]) {
    const Orig = globalThis[name];
    if (typeof Orig === "function") {
      globalThis[name] = function(...args) {
        if (typeof args[0] === "number") __chargeMem(args[0] * bpe);
        return new Orig(...args);
      };
      globalThis[name].prototype = Orig.prototype;
    }
  }

  const __invoke = (tool) => (args) => {
    const payload = args === undefined ? "{}" : JSON.stringify(args);
    const raw = __call(tool, payload);
    return JSON.parse(raw);
  };

  const __fmt = (args) => args.map((v) => {
    if (typeof v === "string") return v;
    try { return JSON.stringify(v); } catch (_) { return String(v); }
  }).join(" ");

  globalThis.console = Object.freeze({
    log: (...args) => __log("log", __fmt(args)),
    warn: (...args) => __log("warn", __fmt(args)),
  });

  globalThis.api = Object.freeze({
    ws: Object.freeze({
      projectInfo: __invoke("ws_project_info"),
      list: __invoke("ws_list_dir"),
      listDir: __invoke("ws_list_dir"),
      stat: __invoke("ws_stat"),
      glob: __invoke("ws_glob"),
      readSpill: __invoke("ws_read_spill"),
      read: __invoke("ws_read_file"),
      readFile: __invoke("ws_read_file"),
      search: __invoke("ws_search_text"),
      searchText: __invoke("ws_search_text"),
      readBatch: __invoke("ws_read_batch"),
      edit: __invoke("ws_edit_file"),
      editFile: __invoke("ws_edit_file"),
      write: __invoke("ws_write_file"),
      writeFile: __invoke("ws_write_file"),
      writeBatch: __invoke("ws_write_batch"),
      patch: __invoke("ws_patch"),
      move: __invoke("ws_move"),
      delete: __invoke("ws_delete"),
      runCommand: __invoke("ws_run_command"),
      gitInspect: __invoke("ws_git_inspect"),
      undo: __invoke("ws_undo_edit"),
      approvalStatus: __invoke("ws_approval_status"),
    }),
    jobs: Object.freeze({
      start: __invoke("ws_job_start"),
      poll: __invoke("ws_job_poll"),
      cancel: __invoke("ws_job_cancel"),
      list: __invoke("ws_job_list"),
    }),
    desktop: Object.freeze({
      status: __invoke("desktop_status"),
      observe: __invoke("desktop_observe"),
      inspectUi: __invoke("desktop_inspect_ui"),
      windows: __invoke("desktop_windows"),
      session: __invoke("desktop_session"),
      act: __invoke("desktop_act"),
      focusWindow: __invoke("desktop_focus_window"),
      openUrl: __invoke("desktop_open_url"),
      annotate: __invoke("overlay_annotate"),
    }),
    pet: Object.freeze({
      status: __invoke("get_pet_status"),
      list: __invoke("list_pets"),
      notes: __invoke("list_notes"),
      addNote: __invoke("add_note"),
      deleteNote: __invoke("delete_note"),
      reminders: __invoke("list_reminders"),
      setReminder: __invoke("set_reminder"),
      completeReminder: __invoke("complete_reminder"),
      switch: __invoke("switch_pet"),
      notify: __invoke("notify_pet"),
    }),
    bridge: Object.freeze({
      listTasks: __invoke("bridge_list_tasks"),
      postTask: __invoke("bridge_post_task"),
      replyTask: __invoke("bridge_reply_task"),
      swarmState: __invoke("bridge_swarm_state"),
    }),
    agy: Object.freeze({
      listConversations: __invoke("agy_list_conversations"),
      ask: __invoke("agy_ask"),
    }),
  });
})();
"#;

#[cfg(test)]
mod tests {
    use super::clamp_blocking_tool_timeout;
    use serde_json::{json, Map};

    #[test]
    fn test_clamp_blocking_tool_timeout_caps_job_poll_and_agy_ask_to_20s() {
        let mut poll_args = Map::new();
        poll_args.insert("wait_secs".into(), json!(60));
        clamp_blocking_tool_timeout("ws_job_poll", &mut poll_args, 25);
        assert_eq!(poll_args["wait_secs"], json!(20));

        let mut poll_default = Map::new();
        clamp_blocking_tool_timeout("ws_job_poll", &mut poll_default, 25);
        assert_eq!(poll_default["wait_secs"], json!(20));

        let mut poll_rem = Map::new();
        poll_rem.insert("wait_secs".into(), json!(18));
        clamp_blocking_tool_timeout("ws_job_poll", &mut poll_rem, 8);
        assert_eq!(poll_rem["wait_secs"], json!(8));

        let mut agy_args = Map::new();
        agy_args.insert("timeout_secs".into(), json!(90));
        clamp_blocking_tool_timeout("agy_ask", &mut agy_args, 25);
        assert_eq!(agy_args["timeout_secs"], json!(20));

        let mut agy_default = Map::new();
        clamp_blocking_tool_timeout("agy_ask", &mut agy_default, 25);
        assert_eq!(agy_default["timeout_secs"], json!(20));

        let mut agy_rem = Map::new();
        agy_rem.insert("timeout_secs".into(), json!(15));
        clamp_blocking_tool_timeout("agy_ask", &mut agy_rem, 7);
        assert_eq!(agy_rem["timeout_secs"], json!(7));

        let mut agy_zero = Map::new();
        agy_zero.insert("timeout_secs".into(), json!(0));
        clamp_blocking_tool_timeout("agy_ask", &mut agy_zero, 10);
        assert_eq!(agy_zero["timeout_secs"], json!(1));
    }

    #[test]
    fn test_w10_4_preflight_approval_required_for_git_outside_and_undo_restore() {
        use super::{execute_leaf_tool, preflight_requires_approval};
        use crate::bridges::mcp_server::McpState;
        use crate::core::assistant::{new_id, AssistantStore};
        use std::fs;
        use std::sync::{mpsc, Arc};

        let base = std::env::temp_dir().join(format!("rust_pet_preflight_{}", new_id("p")));
        let data_dir = base.join("data");
        let ws_dir = base.join("ws");
        let outside_dir = base.join("outside");
        let _ = fs::create_dir_all(&data_dir);
        let _ = fs::create_dir_all(&ws_dir);
        let _ = fs::create_dir_all(&outside_dir);
        let target_file = ws_dir.join("note.txt");
        fs::write(&target_file, "before-edit").unwrap();

        let store = Arc::new(AssistantStore::load(&data_dir));
        let ws = store.create_workspace("PreflightTest", Some(&ws_dir.to_string_lossy())).unwrap();
        let _ = store.update_workspace_flags(&ws.id, Some(true), Some(false));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        // Create a real undo snapshot via ws_write_file while write is allowed, then revoke write.
        let mut write_args = Map::new();
        write_args.insert("path".into(), json!(target_file.to_string_lossy()));
        write_args.insert("content".into(), json!("after-edit"));
        let _ = execute_leaf_tool(&state, "ws_write_file", &write_args, &["ws:write".to_string()]);
        let _ = state.store.update_workspace_flags(&ws.id, Some(false), Some(false));

        // 1. ws_git_inspect outside active workspace must fail-fast APPROVAL_REQUIRED.
        let mut git_out = Map::new();
        git_out.insert("op".into(), json!("status"));
        git_out.insert("path".into(), json!(outside_dir.to_string_lossy()));
        assert!(preflight_requires_approval(&state, "ws_git_inspect", &git_out).is_some());

        // Inside workspace ws_git_inspect is read-only and auto-allowed.
        let mut git_in = Map::new();
        git_in.insert("op".into(), json!("status"));
        git_in.insert("path".into(), json!(ws_dir.to_string_lossy()));
        assert!(preflight_requires_approval(&state, "ws_git_inspect", &git_in).is_none());

        // 2. ws_undo_edit restore when allow_workspace_write = false must fail-fast APPROVAL_REQUIRED.
        let mut undo_restore = Map::new();
        undo_restore.insert("op".into(), json!("restore"));
        undo_restore.insert("path".into(), json!(target_file.to_string_lossy()));
        assert!(preflight_requires_approval(&state, "ws_undo_edit", &undo_restore).is_some());

        // ws_undo_edit list is read-only and never requires approval.
        let mut undo_list = Map::new();
        undo_list.insert("op".into(), json!("list"));
        assert!(preflight_requires_approval(&state, "ws_undo_edit", &undo_list).is_none());

        let _ = fs::remove_dir_all(&base);
    }
}
