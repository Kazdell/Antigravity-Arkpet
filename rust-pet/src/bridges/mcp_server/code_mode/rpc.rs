use std::sync::atomic::Ordering;

use serde_json::{json, Map, Value};

use crate::core::assistant::now_epoch_f64;

use super::super::tools::{execute_leaf_tool, has_tool_scope, mcp_code_mode_tools_schema};
use super::super::{lock_mutex, McpState, MCP_PROTOCOL_VERSION};
use super::{tool_mcp_execute, tool_mcp_search};

#[cfg(test)]
#[allow(dead_code)]
pub(in crate::bridges::mcp_server) fn execute_tool(
    state: &McpState,
    name: &str,
    args: &Map<String, Value>,
    scopes: &[String],
) -> Value {
    execute_tool_with_session(state, name, args, scopes, "")
}

pub(super) fn execute_tool_with_session(
    state: &McpState,
    name: &str,
    args: &Map<String, Value>,
    scopes: &[String],
    session_id: &str,
) -> Value {
    state.call_count.fetch_add(1, Ordering::Relaxed);
    *lock_mutex(&state.last_tool_name) = name.to_string();
    *lock_mutex(&state.last_call_at) = now_epoch_f64();
    if name == "mcp_search" {
        return tool_mcp_search(state, args, scopes);
    }
    if name == "mcp_execute" {
        return tool_mcp_execute(state, args, scopes, session_id);
    }
    execute_leaf_tool(state, name, args, scopes)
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
                "2025-11-25" | "2025-06-18" | "2025-03-26" | "2024-11-05" => req_ver,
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
            match super::resources::read_resource(state, uri, scopes) {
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
            let mut res = if !has_tool_scope(tname, scopes) {
                state.record_tool_log(tname, "", "denied");
                json!({
                    "ok": false,
                    "error": format!("ACCESS_DENIED: missing required scope for tool '{}'", tname)
                })
            } else {
                execute_tool_with_session(state, tname, &targs, scopes, session_id)
            };
            let req_id_str = req_id.as_str().map(str::to_string).unwrap_or_else(|| req_id.to_string());
            if state.is_request_cancelled(&req_id_str) {
                res = json!({ "ok": false, "code": "CANCELLED", "error": "Request was cancelled by client" });
            }
            if let Some(pt) = params.get("_meta").and_then(|m| m.get("progressToken")).cloned() {
                state.push_sse_event(
                    "notifications/progress",
                    json!({ "progressToken": pt, "progress": 1, "total": 1 }),
                );
            }
            let is_err = !res.get("ok").and_then(|v| v.as_bool()).unwrap_or(true);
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
}
