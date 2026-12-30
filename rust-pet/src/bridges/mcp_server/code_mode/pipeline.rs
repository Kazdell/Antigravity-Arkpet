//! Pure-Rust JSON batch/pipeline fallback for `mcp_execute({ steps: [...] })`.
//!
//! - Zero JS VM involvement (`0` `boa_engine` panics, sub-millisecond Rust dispatch).
//! - Shares 100% of `SandboxBridge` security checks (OAuth scope, rate limiter,
//!   fail-fast `APPROVAL_REQUIRED`, `_`-prefix key stripping, deadline clamping,
//!   Write/Shell lane limit, `spill_store` > 32 KB, activity logging).
//! - Parity-tested against every `__invoke("...")` in `JS_SANDBOX_BOOTSTRAP` and
//!   `DESKTOP_API_JS` so SDK names never drift.

use std::collections::HashMap;
use std::time::Instant;

use serde_json::{json, Map, Value};

use super::super::McpState;
use super::bindings::{SandboxBridge, MAX_API_CALLS_PER_SCRIPT};
use super::guard::MAX_SCRIPT_SOURCE_BYTES;
use super::sandbox::MAX_RETURN_PAYLOAD_BYTES;

const MAX_STEP_ID_LEN: usize = 32;
const MAX_REF_DEPTH: usize = 4;

/// Canonical SSOT mapping from SDK call name (`ws.read`, `jobs.start`, etc.) to leaf MCP tool.
pub(super) fn resolve_sdk_call(call: &str) -> Option<&'static str> {
    let name = call.trim();
    if matches!(name, "mcp_execute" | "mcp_batch" | "mcp_search") {
        return None;
    }
    Some(match name {
        // ws
        "ws.projectInfo" => "ws_project_info",
        "ws.list" | "ws.listDir" => "ws_list_dir",
        "ws.stat" => "ws_stat",
        "ws.glob" => "ws_glob",
        "ws.readSpill" => "ws_read_spill",
        "ws.read" | "ws.readFile" => "ws_read_file",
        "ws.search" | "ws.searchText" => "ws_search_text",
        "ws.readBatch" => "ws_read_batch",
        "ws.edit" | "ws.editFile" => "ws_edit_file",
        "ws.write" | "ws.writeFile" => "ws_write_file",
        "ws.writeBatch" => "ws_write_batch",
        "ws.patch" => "ws_patch",
        "ws.move" => "ws_move",
        "ws.delete" => "ws_delete",
        "ws.runCommand" => "ws_run_command",
        "ws.gitInspect" => "ws_git_inspect",
        "ws.undo" => "ws_undo_edit",
        "ws.approvalStatus" => "ws_approval_status",
        // jobs
        "jobs.start" => "ws_job_start",
        "jobs.poll" => "ws_job_poll",
        "jobs.cancel" => "ws_job_cancel",
        "jobs.list" => "ws_job_list",
        // desktop
        "desktop.status" => "desktop_status",
        "desktop.sysHealth" => "desktop_sys_health",
        "desktop.observe" => "desktop_observe",
        "desktop.inspectUi" => "desktop_inspect_ui",
        "desktop.windows" => "desktop_windows",
        "desktop.session" => "desktop_session",
        "desktop.act" => "desktop_act",
        "desktop.clickAndVerify" => "desktop_click_and_verify",
        "desktop.waitForChange" => "desktop_wait_for_change",
        "desktop.focusWindow" => "desktop_focus_window",
        "desktop.openUrl" => "desktop_open_url",
        "desktop.startReflexSession" => "desktop_start_reflex_session",
        "desktop.reflexStatus" => "desktop_reflex_status",
        "desktop.stopReflexSession" => "desktop_stop_reflex_session",
        "desktop.annotate" => "overlay_annotate",
        // pet
        "pet.status" => "get_pet_status",
        "pet.list" => "list_pets",
        "pet.notes" => "list_notes",
        "pet.addNote" => "add_note",
        "pet.deleteNote" => "delete_note",
        "pet.reminders" => "list_reminders",
        "pet.setReminder" => "set_reminder",
        "pet.completeReminder" => "complete_reminder",
        "pet.switch" => "switch_pet",
        "pet.notify" => "notify_pet",
        // bridge
        "bridge.listTasks" => "bridge_list_tasks",
        "bridge.postTask" => "bridge_post_task",
        "bridge.replyTask" => "bridge_reply_task",
        "bridge.swarmState" => "bridge_swarm_state",
        // agy
        "agy.listConversations" => "agy_list_conversations",
        "agy.ask" => "agy_ask",
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OnError {
    Stop,
    Continue,
}

struct ParsedStep {
    id: String,
    leaf_tool: &'static str,
    call_name: String,
    args: Map<String, Value>,
    on_error: OnError,
}

fn is_valid_step_id(id: &str) -> bool {
    let b = id.as_bytes();
    (1..=MAX_STEP_ID_LEN).contains(&b.len())
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-')
}

fn is_forbidden_ref_segment(seg: &str) -> bool {
    matches!(seg, "__proto__" | "constructor" | "prototype")
}

/// Parses a full-string reference `"$steps.<id>.<field>[.<field>...]"`.
/// Returns `Ok(None)` for ordinary strings, `Err(...)` for malformed/unsafe `$steps.` refs.
fn parse_step_ref(s: &str) -> Result<Option<(&str, Vec<&str>)>, String> {
    let Some(rest) = s.strip_prefix("$steps.") else {
        return Ok(None);
    };
    let mut parts = rest.split('.');
    let Some(step_id) = parts.next().filter(|p| !p.is_empty()) else {
        return Err(format!("Invalid step reference '{s}': missing step id"));
    };
    if !is_valid_step_id(step_id) {
        return Err(format!("Invalid step reference '{s}': invalid step id '{step_id}'"));
    }
    let fields: Vec<&str> = parts.collect();
    if fields.is_empty() || fields.iter().any(|f| f.is_empty()) {
        return Err(format!("Invalid step reference '{s}': missing field path"));
    }
    if fields.len() > MAX_REF_DEPTH {
        return Err(format!(
            "Invalid step reference '{s}': field depth exceeds max {MAX_REF_DEPTH}"
        ));
    }
    for f in &fields {
        if is_forbidden_ref_segment(f) {
            return Err(format!("Forbidden segment '{f}' in step reference '{s}'"));
        }
    }
    Ok(Some((step_id, fields)))
}

fn validate_value_refs(val: &Value, seen_ids: &[String], step_id: &str) -> Result<(), String> {
    match val {
        Value::String(s) => {
            if let Some((ref_id, _)) = parse_step_ref(s)? {
                if !seen_ids.iter().any(|id| id == ref_id) {
                    return Err(format!(
                        "Step '{step_id}' references unknown or later step '{ref_id}' in '{s}'"
                    ));
                }
            }
            Ok(())
        }
        Value::Array(arr) => {
            for item in arr {
                validate_value_refs(item, seen_ids, step_id)?;
            }
            Ok(())
        }
        Value::Object(obj) => {
            for v in obj.values() {
                validate_value_refs(v, seen_ids, step_id)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn parse_and_validate_steps(steps_val: &Value) -> Result<Vec<ParsedStep>, Value> {
    let invalid = |msg: String| json!({ "ok": false, "code": "INVALID_ARGS", "error": msg });
    let Some(arr) = steps_val.as_array() else {
        return Err(invalid("steps must be a JSON array".into()));
    };
    if arr.is_empty() || arr.len() > MAX_API_CALLS_PER_SCRIPT {
        return Err(invalid(format!(
            "steps must contain between 1 and {MAX_API_CALLS_PER_SCRIPT} items"
        )));
    }
    let raw_len = serde_json::to_string(steps_val).map(|s| s.len()).unwrap_or(usize::MAX);
    if raw_len > MAX_SCRIPT_SOURCE_BYTES {
        return Err(invalid(format!(
            "steps payload exceeds max {MAX_SCRIPT_SOURCE_BYTES} bytes"
        )));
    }

    let mut seen_ids: Vec<String> = Vec::with_capacity(arr.len());
    let mut parsed: Vec<ParsedStep> = Vec::with_capacity(arr.len());

    for (idx, item) in arr.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            return Err(invalid(format!("steps[{idx}] must be an object")));
        };
        let id = obj
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if !is_valid_step_id(id) {
            return Err(invalid(format!(
                "steps[{idx}].id must match [A-Za-z0-9_-]{{1,{MAX_STEP_ID_LEN}}}"
            )));
        }
        if seen_ids.iter().any(|existing| existing == id) {
            return Err(invalid(format!("Duplicate step id '{id}'")));
        }

        let call_name = obj
            .get("call")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if call_name.is_empty() {
            return Err(invalid(format!("steps[{idx}].call is required")));
        }
        if matches!(call_name, "mcp_execute" | "mcp_batch" | "mcp_search") {
            return Err(json!({
                "ok": false,
                "code": "REENTRANCY_DENIED",
                "error": format!("REENTRANCY_DENIED: cannot call '{call_name}' inside mcp_execute steps")
            }));
        }
        let Some(leaf_tool) = resolve_sdk_call(call_name) else {
            return Err(invalid(format!("Unknown SDK call '{call_name}' in step '{id}'")));
        };

        let args = match obj.get("args") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(m)) => m.clone(),
            Some(_) => return Err(invalid(format!("steps[{idx}].args must be an object"))),
        };
        let on_error = match obj.get("onError").and_then(|v| v.as_str()) {
            None | Some("stop") => OnError::Stop,
            Some("continue") => OnError::Continue,
            Some(other) => {
                return Err(invalid(format!(
                    "steps[{idx}].onError must be 'stop' or 'continue', got '{other}'"
                )));
            }
        };

        for v in args.values() {
            validate_value_refs(v, &seen_ids, id).map_err(invalid)?;
        }

        seen_ids.push(id.to_string());
        parsed.push(ParsedStep {
            id: id.to_string(),
            leaf_tool,
            call_name: call_name.to_string(),
            args,
            on_error,
        });
    }

    Ok(parsed)
}

fn resolve_value_refs(val: &Value, outputs: &HashMap<String, Value>) -> Result<Value, String> {
    match val {
        Value::String(s) => {
            let Some((step_id, fields)) = parse_step_ref(s)? else {
                return Ok(Value::String(s.clone()));
            };
            let mut cur = outputs
                .get(step_id)
                .ok_or_else(|| format!("Step reference '{s}': step '{step_id}' has no result"))?;
            for field in fields {
                cur = cur
                    .get(field)
                    .ok_or_else(|| format!("Step reference '{s}': missing field '{field}'"))?;
            }
            Ok(cur.clone())
        }
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(resolve_value_refs(item, outputs)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(obj) => {
            let mut out = Map::with_capacity(obj.len());
            for (k, v) in obj {
                out.insert(k.clone(), resolve_value_refs(v, outputs)?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    }
}

fn resolve_step_args(args: &Map<String, Value>, outputs: &HashMap<String, Value>) -> Result<Map<String, Value>, String> {
    let mut out = Map::with_capacity(args.len());
    for (k, v) in args {
        out.insert(k.clone(), resolve_value_refs(v, outputs)?);
    }
    Ok(out)
}

pub(super) fn run_pipeline(
    state: &McpState,
    steps_val: &Value,
    scopes: &[String],
    session_id: &str,
    timeout_secs: u64,
    outer_precharged: bool,
) -> Value {
    let started = Instant::now();
    let steps = match parse_and_validate_steps(steps_val) {
        Ok(s) => s,
        Err(err_val) => return err_val,
    };

    let deadline = started + std::time::Duration::from_secs(timeout_secs);
    let mut bridge = SandboxBridge::new(state, scopes, session_id, Some(deadline), outer_precharged);
    let mut outputs: HashMap<String, Value> = HashMap::with_capacity(steps.len());
    let mut step_records: Vec<Value> = Vec::with_capacity(steps.len());
    let mut last_result = Value::Null;
    let mut all_ok = true;
    let mut last_err_msg = String::new();

    for step in &steps {
        let resolved_args = match resolve_step_args(&step.args, &outputs) {
            Ok(a) => a,
            Err(err_msg) => {
                all_ok = false;
                last_err_msg = err_msg.clone();
                step_records.push(json!({
                    "id": step.id,
                    "call": step.call_name,
                    "ok": false,
                    "code": "INVALID_ARGS",
                    "error": err_msg,
                }));
                if step.on_error == OnError::Stop {
                    break;
                }
                continue;
            }
        };

        match bridge.invoke_tool(step.leaf_tool, resolved_args) {
            Ok(val) => {
                let step_ok = val.get("ok").and_then(|v| v.as_bool()).unwrap_or(true);
                if !step_ok {
                    all_ok = false;
                    if let Some(e) = val.get("error").and_then(|v| v.as_str()) {
                        last_err_msg = e.to_string();
                    }
                }
                outputs.insert(step.id.clone(), val.clone());
                last_result = val.clone();
                step_records.push(json!({
                    "id": step.id,
                    "call": step.call_name,
                    "ok": step_ok,
                    "result": val,
                }));
                if !step_ok && step.on_error == OnError::Stop {
                    break;
                }
            }
            Err(err_msg) => {
                let elapsed_ms = started.elapsed().as_millis() as u64;
                if let Some(mut abort_json) = bridge.take_abort_json(elapsed_ms) {
                    if let Some(obj) = abort_json.as_object_mut() {
                        obj.insert("steps".into(), Value::Array(step_records));
                        obj.insert("mode".into(), json!("pipeline"));
                    }
                    return abort_json;
                }
                all_ok = false;
                last_err_msg = err_msg.clone();
                step_records.push(json!({
                    "id": step.id,
                    "call": step.call_name,
                    "ok": false,
                    "error": err_msg,
                }));
                if step.on_error == OnError::Stop {
                    break;
                }
            }
        }
    }

    let elapsed_ms = started.elapsed().as_millis() as u64;
    let payload = json!({
        "ok": all_ok,
        "mode": "pipeline",
        "steps": step_records,
        "result": last_result,
        "apiCalls": bridge.api_calls,
        "durationMs": elapsed_ms,
        "logs": bridge.console_logs,
    });
    let serialized = serde_json::to_string(&payload).unwrap_or_default();
    let payload_bytes = serialized.len();

    if payload_bytes > MAX_RETURN_PAYLOAD_BYTES {
        let spill_scope = bridge.required_spill_scope();
        let spill_res = state.spill_store.put(session_id, &spill_scope, serialized);
        let mut out = json!({
            "ok": false,
            "mode": "pipeline",
            "code": "PAYLOAD_TOO_LARGE",
            "error": format!(
                "Pipeline payload {payload_bytes} bytes exceeds {MAX_RETURN_PAYLOAD_BYTES} byte limit."
            ),
            "sizeBytes": payload_bytes,
            "totalBytes": payload_bytes,
            "maxBytes": MAX_RETURN_PAYLOAD_BYTES,
            "apiCalls": bridge.api_calls,
            "durationMs": elapsed_ms,
        });
        if let Ok(sid) = spill_res {
            out["spillId"] = json!(sid);
            out["spillTtlSecs"] = json!(super::spill::SPILL_TTL_SECS);
            out["hint"] = json!(format!("Call api.ws.readSpill({{ id: '{sid}', offset: 0, limit: 24576 }}) within 60s."));
        }
        return out;
    }

    let mut out = payload;
    if let Some(obj) = out.as_object_mut() {
        obj.insert("payloadBytes".into(), json!(payload_bytes));
        obj.insert(
            "budgetRemaining".into(),
            json!(MAX_RETURN_PAYLOAD_BYTES.saturating_sub(payload_bytes)),
        );
        if !all_ok && !last_err_msg.is_empty() {
            obj.insert("error".into(), json!(last_err_msg));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::assistant::{new_id, AssistantStore};
    use std::collections::HashSet;
    use std::sync::{mpsc, Arc};

    fn mk_test_state(allow_write: bool, allow_shell: bool) -> (McpState, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("rust_pet_pipeline_{}", new_id("pl")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let ws_root = dir.join("ws");
        let _ = std::fs::create_dir_all(&ws_root);
        let ws = store
            .create_workspace("PipeWS", Some(&ws_root.to_string_lossy()))
            .expect("workspace");
        store.update_workspace_flags(&ws.id, Some(allow_write), Some(allow_shell));
        let (tx, _rx) = mpsc::channel();
        (McpState::new_for_test(store, tx), dir)
    }

    fn full_scopes() -> Vec<String> {
        AssistantStore::full_mcp_oauth_scope()
            .split_whitespace()
            .map(str::to_string)
            .collect()
    }

    /// Parity guard: every `__invoke("<tool>")` declared in `JS_SANDBOX_BOOTSTRAP`
    /// and `DESKTOP_API_JS` must resolve through `resolve_sdk_call` without drift.
    #[test]
    fn test_pipeline_sdk_parity_with_bootstrap_and_desktop_sdk() {
        let combined = super::super::bootstrap::JS_SANDBOX_BOOTSTRAP
            .replace("__DESKTOP_METHODS__", super::super::desktop_sdk::DESKTOP_API_JS);

        let mut ns = String::new();
        let mut invoked_tools = HashSet::new();
        let mut mapped_tools = HashSet::new();
        for line in combined.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_suffix(": __ObjectFreeze({") {
                if !matches!(rest, "console" | "api") {
                    ns = rest.trim().to_string();
                }
                continue;
            }
            if let Some(pos) = t.find(": __invoke(\"") {
                let method = t[..pos].trim();
                let after = &t[pos + ": __invoke(\"".len()..];
                if let Some(end) = after.find("\")") {
                    let tool = &after[..end];
                    invoked_tools.insert(tool.to_string());
                    let call_name = format!("{ns}.{method}");
                    let resolved = resolve_sdk_call(&call_name);
                    assert_eq!(
                        resolved,
                        Some(tool),
                        "Parity drift for SDK call '{call_name}': expected '{tool}', got {resolved:?}"
                    );
                    mapped_tools.insert(tool.to_string());
                }
            }
        }
        assert!(!invoked_tools.is_empty(), "Must parse at least one __invoke entry");
        assert_eq!(invoked_tools, mapped_tools);
    }

    #[test]
    fn test_pipeline_chaining_typed_values_and_validation() {
        let (state, dir) = mk_test_state(true, true);
        let ws_root = dir.join("ws");
        std::fs::write(ws_root.join("hello.txt"), "line1\nline2\n").expect("write fixture");
        let scopes = full_scopes();

        let steps = json!([
            { "id": "s1", "call": "ws.list", "args": {} },
            { "id": "s2", "call": "ws.stat", "args": { "path": "hello.txt" } },
            { "id": "s3", "call": "ws.read", "args": { "path": "hello.txt", "start_line": 1, "end_line": 2 } }
        ]);
        let res = run_pipeline(&state, &steps, &scopes, "sess_pl_ok", 10, false);
        assert_eq!(res["ok"], true, "pipeline failed: {res}");
        assert_eq!(res["mode"], "pipeline");
        assert_eq!(res["apiCalls"], 3);
        assert!(res["result"]["content"].as_str().unwrap_or("").contains("line1"));

        // Re-entrancy blocked
        let bad_reent = json!([{ "id": "r1", "call": "mcp_execute", "args": {} }]);
        let out_reent = run_pipeline(&state, &bad_reent, &scopes, "sess_pl_r", 10, false);
        assert_eq!(out_reent["ok"], false);
        assert_eq!(out_reent["code"], "REENTRANCY_DENIED");

        // Forward ref, duplicate id, __proto__, empty, > 32 steps
        for (label, bad) in [
            ("empty", json!([])),
            ("dup_id", json!([{ "id": "a", "call": "pet.status" }, { "id": "a", "call": "pet.list" }])),
            ("forward_ref", json!([{ "id": "a", "call": "ws.read", "args": { "path": "$steps.b.path" } }, { "id": "b", "call": "ws.list" }])),
            ("proto_ref", json!([{ "id": "a", "call": "ws.list" }, { "id": "b", "call": "ws.read", "args": { "path": "$steps.a.__proto__.x" } }])),
            ("unknown_call", json!([{ "id": "a", "call": "ws.doesNotExist" }])),
        ] {
            let r = run_pipeline(&state, &bad, &scopes, "sess_pl_bad", 10, false);
            assert_eq!(r["ok"], false, "{label} should fail: {r}");
            assert_eq!(r["code"], "INVALID_ARGS", "{label} wrong code: {r}");
        }

        let too_many: Vec<Value> = (0..=MAX_API_CALLS_PER_SCRIPT)
            .map(|i| json!({ "id": format!("s{i}"), "call": "pet.status" }))
            .collect();
        let r_many = run_pipeline(&state, &Value::Array(too_many), &scopes, "sess_pl_many", 10, false);
        assert_eq!(r_many["code"], "INVALID_ARGS");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_pipeline_security_parity_scope_approval_and_on_error() {
        let (state, dir) = mk_test_state(false, false);
        let ws_root = dir.join("ws");
        std::fs::write(ws_root.join("a.txt"), "hi").expect("write");

        // Missing scope -> ACCESS_DENIED
        let ro_pet = vec!["pet:read".to_string()];
        let steps_scope = json!([{ "id": "s1", "call": "ws.list" }]);
        let r_scope = run_pipeline(&state, &steps_scope, &ro_pet, "sess_pl_s", 10, false);
        assert_eq!(r_scope["ok"], false);
        assert_eq!(r_scope["code"], "ACCESS_DENIED");

        // Write without allow_workspace_write -> APPROVAL_REQUIRED
        let scopes = full_scopes();
        let steps_appr = json!([{ "id": "s1", "call": "ws.write", "args": { "path": "b.txt", "content": "x" } }]);
        let r_appr = run_pipeline(&state, &steps_appr, &scopes, "sess_pl_a", 10, false);
        assert_eq!(r_appr["ok"], false);
        assert_eq!(r_appr["code"], "APPROVAL_REQUIRED");

        // onError: continue vs stop
        let cont = json!([
            { "id": "s1", "call": "ws.read", "args": { "path": "missing.txt" }, "onError": "continue" },
            { "id": "s2", "call": "ws.read", "args": { "path": "a.txt" } }
        ]);
        let r_cont = run_pipeline(&state, &cont, &scopes, "sess_pl_c", 10, false);
        assert_eq!(r_cont["steps"].as_array().map(|a| a.len()), Some(2));
        assert_eq!(r_cont["steps"][0]["ok"], false);
        assert_eq!(r_cont["steps"][1]["ok"], true);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
