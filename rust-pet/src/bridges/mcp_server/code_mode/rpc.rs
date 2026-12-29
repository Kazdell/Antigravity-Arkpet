use std::sync::atomic::Ordering;

use serde_json::{json, Map, Value};

use crate::core::assistant::now_epoch_f64;

use super::super::tools::{execute_leaf_tool_with_session, has_tool_scope, mcp_code_mode_tools_schema};
use super::super::{lock_mutex, McpState, MCP_PROTOCOL_VERSION};
use super::{tool_mcp_execute_with_rate_mode, tool_mcp_search};

pub(in crate::bridges::mcp_server) fn is_known_tool(name: &str) -> bool {
    matches!(
        name,
        "mcp_search"
            | "mcp_execute"
            | "mcp_batch"
            | "ws_project_info"
            | "ws_list_dir"
            | "ws_stat"
            | "ws_glob"
            | "ws_read_spill"
            | "ws_read_file"
            | "ws_search_text"
            | "ws_read_batch"
            | "ws_write_file"
            | "ws_edit_file"
            | "ws_write_batch"
            | "ws_patch"
            | "ws_move"
            | "ws_delete"
            | "ws_run_command"
            | "ws_job_start"
            | "ws_job_poll"
            | "ws_job_cancel"
            | "ws_job_list"
            | "ws_git_inspect"
            | "ws_undo_edit"
            | "ws_approval_status"
            | "agy_list_conversations"
            | "agy_ask"
            | "bridge_post_task"
            | "bridge_list_tasks"
            | "bridge_reply_task"
            | "bridge_swarm_state"
            | "desktop_status"
            | "desktop_sys_health"
            | "desktop_observe"
            | "desktop_windows"
            | "desktop_inspect_ui"
            | "desktop_focus_window"
            | "desktop_open_url"
            | "desktop_act"
            | "desktop_click_and_verify"
            | "desktop_wait_for_change"
            | "desktop_start_reflex_session"
            | "desktop_reflex_status"
            | "desktop_stop_reflex_session"
            | "overlay_annotate"
            | "desktop_session"
            | "get_pet_status"
            | "notify_pet"
            | "add_note"
            | "list_notes"
            | "delete_note"
            | "set_reminder"
            | "list_reminders"
            | "complete_reminder"
            | "switch_pet"
            | "list_pets"
    )
}

pub(super) fn execute_tool_with_session(
    state: &McpState,
    name: &str,
    args: &Map<String, Value>,
    scopes: &[String],
    session_id: &str,
) -> Value {
    // B2-#71: Validate tool name & OAuth scope before mutating call_count / last_tool_name / last_call_at.
    if !is_known_tool(name) {
        return json!({ "ok": false, "error": format!("Unknown tool: {}", name) });
    }
    if !has_tool_scope(name, scopes) {
        state.record_tool_log(name, "", "denied");
        return json!({
            "ok": false,
            "error": format!("ACCESS_DENIED: missing required scope for tool '{}'", name)
        });
    }
    state.call_count.fetch_add(1, Ordering::Relaxed);
    *lock_mutex(&state.last_tool_name) = name.to_string();
    *lock_mutex(&state.last_call_at) = now_epoch_f64();
    if name == "mcp_search" {
        return tool_mcp_search(state, args, scopes);
    }
    if name == "mcp_execute" {
        return tool_mcp_execute_with_rate_mode(state, args, scopes, session_id, true);
    }
    if name == "ws_read_spill" {
        let res = match super::bindings::parse_read_spill_args(args) {
            Ok((id, offset, limit)) => state.spill_store.read(id, session_id, scopes, offset, limit),
            Err(invalid) => invalid,
        };
        let verdict = if res.get("ok") == Some(&Value::Bool(true)) { "ok" } else { "error" };
        state.record_tool_log(name, "spill", verdict);
        return res;
    }
    if matches!(name, "ws_job_start" | "ws_job_poll" | "ws_job_cancel") {
        let mut clean = args.clone();
        super::bindings::strip_internal_keys(&mut clean);
        if !session_id.is_empty() {
            clean.insert("_sessionId".into(), json!(session_id));
        }
        return execute_leaf_tool_with_session(state, name, &clean, scopes, session_id);
    }
    execute_leaf_tool_with_session(state, name, args, scopes, session_id)
}

#[cfg(test)]
pub(in crate::bridges::mcp_server) fn handle_jsonrpc(state: &McpState, payload: &Value, scopes: &[String]) -> Option<Value> {
    handle_jsonrpc_with_session(state, payload, scopes, "")
}

pub(in crate::bridges::mcp_server) fn handle_jsonrpc_with_session(
    state: &McpState,
    payload: &Value,
    scopes: &[String],
    session_id: &str,
) -> Option<Value> {
    let req_id = payload.get("id").cloned().unwrap_or(Value::Null);
    let method = payload.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let params = payload
        .get("params")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();

    if method == "notifications/cancelled" {
        if let Some(cid) = params.get("requestId") {
            let id_str = cid
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| cid.to_string());
            state.mark_request_cancelled(&id_str);
        }
        return None;
    }
    if method == "notifications/initialized"
        || (payload.get("id").is_none() && method.starts_with("notifications/"))
    {
        return None;
    }

    match method {
        "initialize" => {
            let req_ver = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let neg_ver = match req_ver {
                "2025-11-25" => "2025-11-25",
                "2025-06-18" => "2025-06-18",
                "2025-03-26" => {
                    crate::core::record_diagnostic(
                        "mcp",
                        "WARN: initialize requested legacy 2025-03-26; forcing upgrade to 2025-06-18",
                    );
                    MCP_PROTOCOL_VERSION
                }
                _ => MCP_PROTOCOL_VERSION,
            };
            Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": neg_ver,
                    "capabilities": { "tools": { "listChanged": false }, "resources": { "subscribe": false, "listChanged": false } },
                    "serverInfo": { "name": "antigravity-pet-assistant", "version": "2.1.0" }
                }
            }))
        }
        "ping" => Some(json!({ "jsonrpc": "2.0", "id": req_id, "result": {} })),
        "resources/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": super::resources::list_resources_json()
        })),
        "resources/read" => {
            let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("").trim();
            match super::resources::read_resource(state, uri, scopes, session_id) {
                Ok(res) => Some(json!({ "jsonrpc": "2.0", "id": req_id, "result": res })),
                Err((code, message)) => Some(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": code, "message": message }
                })),
            }
        }
        "tools/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": { "tools": mcp_code_mode_tools_schema() }
        })),
        "tools/call" => {
            let tname = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let targs = params
                .get("arguments")
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            let req_id_str = req_id.as_str().map(str::to_string).unwrap_or_else(|| req_id.to_string());
            let mut res = if state.is_request_cancelled(&req_id_str) {
                json!({ "ok": false, "code": "CANCELLED", "error": "Request was cancelled by client" })
            } else {
                let r = execute_tool_with_session(state, tname, &targs, scopes, session_id);
                if state.is_request_cancelled(&req_id_str) {
                    json!({ "ok": false, "code": "CANCELLED", "error": "Request was cancelled by client" })
                } else {
                    r
                }
            };
            if let Some(pt) = params.get("_meta").and_then(|m| m.get("progressToken")).cloned() {
                let target_sess = if session_id.trim().is_empty() { None } else { Some(session_id) };
                state.push_sse_event_targeted(
                    "notifications/progress",
                    json!({ "progressToken": pt, "progress": 1, "total": 1 }),
                    target_sess,
                );
            }
            if res.get("error_code").and_then(|v| v.as_str()) == Some(super::guard::BUSY_RETRY_ERROR_CODE) {
                return Some(super::guard::busy_retry_jsonrpc(req_id));
            }
            let is_err = !res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
            let had_rich = res.get("_mcpContent").is_some();
            let content = match res.as_object_mut().and_then(|o| o.remove("_mcpContent")) {
                Some(Value::Array(rich)) if !rich.is_empty() => Value::Array(rich),
                _ => {
                    let text = serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into());
                    json!([{ "type": "text", "text": text }])
                }
            };
            let mut result_obj = json!({
                "content": content,
                "isError": is_err
            });
            if !had_rich && res.is_object() {
                result_obj["structuredContent"] = res;
            }
            Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": result_obj
            }))
        }
        _ => Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32601, "message": format!("Method not found: {}", method) }
        })),
    }
}

#[cfg(test)]
mod rpc_tests {
    use super::*;
    use std::sync::Arc;
    use crate::core::assistant::AssistantStore;

    fn mk_state() -> McpState {
        let dir = std::env::temp_dir().join(format!("rust_pet_rpc_test_{}", crate::core::assistant::new_id("t")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = std::sync::mpsc::channel();
        McpState::new_for_test(store, tx)
    }

/// Code Mode Only: `tools/list` always returns ONLY `[mcp_search, mcp_execute]`, while
/// `tools/call` still permits direct underlying tool calls for 1-step manual approval.
#[test]
fn test_code_mode_only_tools_list_and_direct_call_passthrough() {
    let state = mk_state();
    let scopes = vec!["pet:read".to_string(), "pet:write".to_string()];

    // 1. tools/list returns ONLY [mcp_search, mcp_execute]
    let list_resp = handle_jsonrpc(
        &state,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        &scopes,
    )
    .unwrap();
    let list_arr = list_resp["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = list_arr.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(names, ["mcp_search", "mcp_execute"]);

    let exec_desc = list_arr
        .iter()
        .find(|t| t["name"] == "mcp_execute")
        .and_then(|t| t["description"].as_str())
        .unwrap_or("");
    assert!(exec_desc.contains("ES2023") && exec_desc.contains("TypeScript"));

    // 2. Direct underlying tool call still works (1-step manual approval after APPROVAL_REQUIRED)
    let resp = handle_jsonrpc(
        &state,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "get_pet_status", "arguments": {} }
        }),
        &scopes,
    )
    .unwrap();
    assert_eq!(resp["result"]["isError"], false);
}

#[test]
fn test_b2_71_unknown_or_denied_tool_does_not_mutate_call_metrics() {
    let state = mk_state();
    let full = vec!["pet:write".to_string()];
    let read_only = vec!["pet:read".to_string()];

    // 1. Unknown tool even under pet:write must NOT increment call_count or overwrite last_tool_name
    let unknown = handle_jsonrpc(
        &state,
        &json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": "nonexistent_evil_tool", "arguments": {} }
        }),
        &full,
    )
    .unwrap();
    assert_eq!(unknown["result"]["isError"], true);
    assert_eq!(state.call_count.load(Ordering::Relaxed), 0);
    assert!(lock_mutex(&state.last_tool_name).is_empty());

    // 2. Scope-denied valid tool must NOT increment call_count or overwrite last_tool_name
    let denied = handle_jsonrpc(
        &state,
        &json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": { "name": "ws_write_file", "arguments": {} }
        }),
        &read_only,
    )
    .unwrap();
    assert_eq!(denied["result"]["isError"], true);
    assert_eq!(state.call_count.load(Ordering::Relaxed), 0);
    assert!(lock_mutex(&state.last_tool_name).is_empty());

    // 3. Valid authorized tool increments call_count and sets last_tool_name
    let ok = handle_jsonrpc(
        &state,
        &json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": { "name": "get_pet_status", "arguments": {} }
        }),
        &read_only,
    )
    .unwrap();
    assert_eq!(ok["result"]["isError"], false);
    assert_eq!(state.call_count.load(Ordering::Relaxed), 1);
    assert_eq!(*lock_mutex(&state.last_tool_name), "get_pet_status");
}
}
