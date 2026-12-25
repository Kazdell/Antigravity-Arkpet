//! MCP Tools Schema, Execution & JSON-RPC 2.0 Dispatch.

use std::sync::atomic::Ordering;

use serde_json::{json, Map, Value};

use crate::core::assistant::now_epoch_f64;

use super::{lock_mutex, McpState, MCP_PROTOCOL_VERSION};

#[derive(Debug, Clone)]
pub enum McpPetCommand {
    Notify { message: String, kind: String },
    SwitchPet { pet_id: String, mode: String },
    RequestApproval {
        payload: Value,
        reply_tx: std::sync::mpsc::Sender<String>,
    },
}

mod batch;
mod pet_tools;
mod schema;
#[cfg(test)]
mod tests;

pub use self::schema::{mcp_code_mode_tools_schema, mcp_tools_schema};
#[cfg(test)]
use self::batch::extract_mcp_image;

#[cfg(test)]
pub(super) fn execute_tool(state: &McpState, name: &str, args: &Map<String, Value>, scopes: &[String]) -> Value {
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
    if name == "mcp_execute" {
        return super::code_mode::tool_mcp_execute(state, args, scopes, session_id);
    }
    execute_tool_inner(state, name, args, scopes)
}

pub(super) fn execute_tool_inner(state: &McpState, name: &str, args: &Map<String, Value>, scopes: &[String]) -> Value {
    if name == "mcp_batch" {
        return batch::tool_mcp_batch(state, args, scopes);
    }
    if name == "mcp_search" {
        return super::code_mode::tool_mcp_search(state, args, scopes);
    }
    if name == "mcp_execute" {
        return super::code_mode::tool_mcp_execute(state, args, scopes, "");
    }

    match name {
        "ws_project_info"
        | "ws_list_dir"
        | "ws_read_file"
        | "ws_search_text"
        | "ws_read_batch"
        | "ws_write_file"
        | "ws_edit_file"
        | "ws_write_batch"
        | "ws_run_command"
        | "ws_job_start"
        | "ws_job_poll"
        | "ws_job_cancel"
        | "ws_job_list" => super::workspace_tools::execute_workspace_tool(state, name, args),
        "agy_list_conversations"
        | "agy_ask"
        | "bridge_post_task"
        | "bridge_list_tasks"
        | "bridge_reply_task" => super::bridge_tools::execute_bridge_tool(state, name, args),
        "desktop_session"
            if args.get("op").and_then(|v| v.as_str()) != Some("status")
                && !scopes.iter().any(|s| s == "pet:write") =>
        {
            json!({ "ok": false, "error": "ACCESS_DENIED: desktop_session start/resume/stop requires pet:write" })
        }
        "desktop_status"
        | "desktop_observe"
        | "desktop_windows"
        | "desktop_inspect_ui"
        | "desktop_focus_window"
        | "desktop_open_url"
        | "desktop_act"
        | "overlay_annotate"
        | "desktop_session" => {
            let can_write = scopes.iter().any(|s| s == "pet:write");
            super::desktop_tools::execute_desktop_tool(state, name, args, can_write)
        }
        _ => {
            let (res, target) = match name {
                "get_pet_status" => (pet_tools::tool_get_pet_status(state), ""),
                "notify_pet" => (
                    pet_tools::tool_notify_pet(state, args),
                    args.get("message").and_then(|v| v.as_str()).unwrap_or(""),
                ),
                "add_note" => (
                    pet_tools::tool_add_note(state, args),
                    args.get("text").and_then(|v| v.as_str()).unwrap_or(""),
                ),
                "list_notes" => (
                    pet_tools::tool_list_notes(state, args),
                    args.get("query").and_then(|v| v.as_str()).unwrap_or(""),
                ),
                "delete_note" => {
                    let nid = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
                    (json!({ "ok": state.store.delete_note(nid), "id": nid }), nid)
                }
                "set_reminder" => (
                    pet_tools::tool_set_reminder(state, args),
                    args.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                ),
                "list_reminders" => (pet_tools::tool_list_reminders(state, args), ""),
                "complete_reminder" => {
                    let rid = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
                    (json!({ "ok": state.store.complete_reminder(rid, true), "id": rid }), rid)
                }
                "switch_pet" => (
                    pet_tools::tool_switch_pet(state, args),
                    args.get("query").and_then(|v| v.as_str()).unwrap_or(""),
                ),
                "list_pets" => (
                    pet_tools::tool_list_pets(state, args),
                    args.get("query").and_then(|v| v.as_str()).unwrap_or(""),
                ),
                _ => (json!({ "ok": false, "error": format!("Unknown tool: {}", name) }), ""),
            };
            let verdict = if res.get("ok") == Some(&Value::Bool(true)) {
                "ok"
            } else {
                "error"
            };
            state.record_tool_log(name, target, verdict);
            res
        }
    }
}

pub(super) fn is_read_only_tool(name: &str) -> bool {
    matches!(
        name,
        "list_pets"
            | "desktop_status"
            | "desktop_observe"
            | "desktop_windows"
            | "desktop_inspect_ui"
            | "get_pet_status"
            | "list_notes"
            | "list_reminders"
            | "ws_project_info"
            | "ws_list_dir"
            | "ws_read_file"
            | "ws_search_text"
            | "ws_read_batch"
            | "ws_job_poll"
            | "ws_job_list"
            | "agy_list_conversations"
            | "bridge_list_tasks"
            | "mcp_search"
    )
}

/// OAuth scope matrix aligned 1-1 with `code_mode/registry.rs`:
/// - `pet:write` grants all tools.
/// - `pet:read` grants ONLY read-only pet tools (`get_pet_status`, `list_pets`, `list_notes`, `list_reminders`).
/// - `mcp_search` & `mcp_execute` are admitted for any valid non-empty scope (and enforce per-tool scopes inside).
/// - Namespace tools (`ws_*`, `ws_job_*`, `desktop_*`, `bridge_*`, `agy_*`) require their matching
///   `*:read` / `*:write` scope or `pet:write`.
pub(super) fn has_tool_scope(name: &str, scopes: &[String]) -> bool {
    let has = |req: &str| scopes.iter().any(|s| s == req);
    if has("pet:write") {
        return true;
    }
    match name {
        "get_pet_status" | "list_pets" | "list_notes" | "list_reminders" => has("pet:read"),
        "mcp_search" | "mcp_execute" => scopes.iter().any(|s| {
            matches!(
                s.as_str(),
                "pet:read"
                    | "ws:read"
                    | "ws:write"
                    | "desktop:read"
                    | "desktop:write"
                    | "bridge:read"
                    | "bridge:write"
                    | "agy:read"
                    | "agy:write"
            )
        }),
        "ws_project_info"
        | "ws_list_dir"
        | "ws_read_file"
        | "ws_search_text"
        | "ws_read_batch"
        | "ws_job_poll"
        | "ws_job_list" => has("ws:read"),
        "ws_write_file"
        | "ws_edit_file"
        | "ws_write_batch"
        | "ws_run_command"
        | "ws_job_start"
        | "ws_job_cancel" => has("ws:write"),
        "desktop_status" | "desktop_observe" | "desktop_inspect_ui" | "desktop_windows" => {
            has("desktop:read")
        }
        "desktop_session"
        | "desktop_act"
        | "desktop_focus_window"
        | "desktop_open_url"
        | "overlay_annotate" => has("desktop:write"),
        "bridge_list_tasks" => has("bridge:read"),
        "bridge_post_task" | "bridge_reply_task" => has("bridge:write"),
        "agy_list_conversations" => has("agy:read"),
        "agy_ask" => has("agy:write"),
        _ => false,
    }
}

#[cfg(test)]
pub(super) fn handle_jsonrpc(state: &McpState, payload: &Value, scopes: &[String]) -> Option<Value> {
    handle_jsonrpc_with_session(state, payload, scopes, "")
}

pub(super) fn handle_jsonrpc_with_session(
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
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "antigravity-pet-assistant", "version": "2.1.0" }
                }
            }))
        }
        "ping" => Some(json!({ "jsonrpc": "2.0", "id": req_id, "result": {} })),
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
            let is_err = !res.get("ok").and_then(|v| v.as_bool()).unwrap_or(true);
            let content = match res.as_object_mut().and_then(|o| o.remove("_mcpContent")) {
                Some(Value::Array(rich)) if !rich.is_empty() => Value::Array(rich),
                _ => {
                    let text = serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into());
                    json!([{ "type": "text", "text": text }])
                }
            };
            Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "content": content,
                    "isError": is_err
                }
            }))
        }
        _ => Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32601, "message": format!("Method not found: {}", method) }
        })),
    }
}
