//! MCP Tools Schema, Execution & JSON-RPC 2.0 Dispatch.

use serde_json::{json, Map, Value};

use super::McpState;

mod batch;
mod pet_tools;
mod schema;
#[cfg(test)]
mod tests;

pub use self::schema::mcp_code_mode_tools_schema;
#[cfg(test)]
pub use self::schema::mcp_tools_schema;
#[cfg(test)]
use self::batch::extract_mcp_image;

#[cfg(test)]
pub(super) fn execute_leaf_tool(state: &McpState, name: &str, args: &Map<String, Value>, scopes: &[String]) -> Value {
    execute_leaf_tool_with_session(state, name, args, scopes, "")
}

pub(super) fn execute_leaf_tool_with_session(
    state: &McpState,
    name: &str,
    args: &Map<String, Value>,
    scopes: &[String],
    session_id: &str,
) -> Value {
    let _session_guard = super::workspace_tools::safety::SessionScopeGuard::enter(session_id);
    if name == "mcp_batch" {
        return batch::tool_mcp_batch(state, args, scopes, session_id, execute_single_leaf_tool);
    }
    execute_single_leaf_tool(state, name, args, scopes)
}

pub(super) fn execute_leaf_tool_unlogged_with_session(
    state: &McpState,
    name: &str,
    args: &Map<String, Value>,
    scopes: &[String],
    session_id: &str,
) -> (Value, String, &'static str) {
    let _session_guard = super::workspace_tools::safety::SessionScopeGuard::enter(session_id);
    if name == "mcp_batch" {
        return (
            batch::tool_mcp_batch(state, args, scopes, session_id, execute_single_leaf_tool),
            String::new(),
            "",
        );
    }
    execute_single_leaf_tool_raw(state, name, args, scopes)
}

fn execute_single_leaf_tool(state: &McpState, name: &str, args: &Map<String, Value>, scopes: &[String]) -> Value {
    let (res, target, verdict) = execute_single_leaf_tool_raw(state, name, args, scopes);
    if !verdict.is_empty() {
        state.record_tool_log(name, &target, verdict);
    }
    res
}

fn execute_single_leaf_tool_raw(
    state: &McpState,
    name: &str,
    args: &Map<String, Value>,
    scopes: &[String],
) -> (Value, String, &'static str) {

    match name {
        "ws_project_info"
        | "ws_list_dir"
        | "ws_stat"
        | "ws_glob"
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
        | "ws_approval_status" => super::workspace_tools::execute_workspace_tool_raw(state, name, args),
        "agy_list_conversations"
        | "agy_ask"
        | "bridge_post_task"
        | "bridge_list_tasks"
        | "bridge_reply_task"
        | "bridge_swarm_state" => {
            if name == "bridge_swarm_state"
                && matches!(
                    args.get("op")
                        .or_else(|| args.get("action"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or("read"),
                    "claim" | "update" | "release" | "clear"
                )
                && !scopes.iter().any(|sc| sc == "bridge:write")
            {
                (
                    json!({ "ok": false, "error": "ACCESS_DENIED: bridge_swarm_state write op requires bridge:write" }),
                    String::new(),
                    "denied",
                )
            } else {
                super::bridge_tools::execute_bridge_tool_raw(state, name, args)
            }
        }
        "desktop_session"
            if args.get("op").and_then(|v| v.as_str()) != Some("status")
                && !scopes.iter().any(|s| s == "desktop:write") =>
        {
            (
                json!({ "ok": false, "error": "ACCESS_DENIED: desktop_session start/resume/stop requires desktop:write" }),
                String::new(),
                "denied",
            )
        }
        "desktop_status"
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
        | "desktop_session" => {
            let can_write = scopes.iter().any(|s| s == "desktop:write");
            super::desktop_tools::execute_desktop_tool_raw(state, name, args, can_write)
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
            (res, target.to_string(), verdict)
        }
    }
}

pub(super) fn is_read_only_tool(name: &str) -> bool {
    matches!(
        name,
        "list_pets"
            | "desktop_status"
            | "desktop_sys_health"
            | "desktop_observe"
            | "desktop_windows"
            | "desktop_inspect_ui"
            | "desktop_reflex_status"
            | "get_pet_status"
            | "list_notes"
            | "list_reminders"
            | "ws_project_info"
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
            | "ws_approval_status"
            | "agy_list_conversations"
            | "bridge_list_tasks"
            | "mcp_search"
    )
}

/// OAuth scope matrix aligned 1-1 with `code_mode/registry.rs`:
/// - `pet:write` grants ONLY pet write tools (`notify_pet`, `add_note`, `delete_note`,
///   `set_reminder`, `complete_reminder`, `switch_pet`) and pet read tools — NOT workspace/desktop/bridge/agy.
/// - `pet:read` grants ONLY read-only pet tools (`get_pet_status`, `list_pets`, `list_notes`, `list_reminders`).
/// - `mcp_search` & `mcp_execute` are admitted for any valid non-empty scope (and enforce per-tool scopes inside).
/// - Namespace tools (`ws_*`, `ws_job_*`, `desktop_*`, `bridge_*`, `agy_*`) require their matching
///   `*:read` / `*:write` scope.
pub(super) fn has_tool_scope(name: &str, scopes: &[String]) -> bool {
    let has = |req: &str| scopes.iter().any(|s| s == req);
    match name {
        "get_pet_status" | "list_pets" | "list_notes" | "list_reminders" => {
            has("pet:read") || has("pet:write")
        }
        "notify_pet"
        | "add_note"
        | "delete_note"
        | "set_reminder"
        | "complete_reminder"
        | "switch_pet" => has("pet:write"),
        "mcp_search" | "mcp_execute" | "mcp_batch" => scopes.iter().any(|s| {
            matches!(
                s.as_str(),
                "pet:read"
                    | "pet:write"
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
        | "ws_stat"
        | "ws_glob"
        | "ws_read_spill"
        | "ws_read_file"
        | "ws_search_text"
        | "ws_read_batch"
        | "ws_job_poll"
        | "ws_job_list"
        | "ws_git_inspect"
        | "ws_approval_status" => has("ws:read"),
        "ws_write_file"
        | "ws_edit_file"
        | "ws_write_batch"
        | "ws_patch"
        | "ws_move"
        | "ws_delete"
        | "ws_undo_edit"
        | "ws_run_command"
        | "ws_job_start"
        | "ws_job_cancel" => has("ws:write"),
        "desktop_status" | "desktop_sys_health" | "desktop_observe" | "desktop_inspect_ui" | "desktop_windows" | "desktop_reflex_status" => {
            has("desktop:read")
        }
        "desktop_session"
        | "desktop_act"
        | "desktop_click_and_verify"
        | "desktop_wait_for_change"
        | "desktop_start_reflex_session"
        | "desktop_stop_reflex_session"
        | "desktop_focus_window"
        | "desktop_open_url"
        | "overlay_annotate" => has("desktop:write"),
        "bridge_list_tasks" => has("bridge:read"),
        "bridge_post_task" | "bridge_reply_task" => has("bridge:write"),
        "bridge_swarm_state" => has("bridge:write") || has("bridge:read"),
        "agy_list_conversations" => has("agy:read"),
        "agy_ask" => has("agy:write"),
        _ => false,
    }
}

