//! MCP Tools Schema, Execution & JSON-RPC 2.0 Dispatch.

use std::sync::atomic::Ordering;
use std::sync::OnceLock;

use serde_json::{json, Map, Value};

use crate::core::assistant::{format_epoch_hm_dm, format_epoch_ymd_hm, now_epoch_f64, parse_iso_timestamp};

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

pub fn mcp_tools_schema_ref() -> &'static Value {
    static SCHEMA: OnceLock<Value> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        let mut arr = json!([
        {
            "name": "get_pet_status",
            "description": "Get the current Desktop Pet status (active character, mood/activity, Antigravity IDE open state, pending reminders & saved notes count).",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "notify_pet",
            "description": "Display a short speech bubble message on the user's Desktop Pet with an optional mood animation and subtle chime.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "message": { "type": "string", "description": "Short message to show in the pet speech bubble (max 240 chars)." },
                    "mood": { "type": "string", "enum": ["happy", "alert", "work", "sleep"], "description": "Optional animation mood for the pet." },
                    "chime": { "type": "boolean", "description": "Play a subtle desktop chime sound (default false)." }
                },
                "required": ["message"],
                "additionalProperties": false
            }
        },
        {
            "name": "add_note",
            "description": "Save a personal note to the user's local Desktop Pet assistant store.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "Content of the note." },
                    "tag": { "type": "string", "description": "Optional short tag (e.g. work, idea, personal)." },
                    "pinned": { "type": "boolean", "description": "Pin this note to the top." }
                },
                "required": ["text"],
                "additionalProperties": false
            }
        },
        {
            "name": "list_notes",
            "description": "List or search the user's saved personal notes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional search text." },
                    "tag": { "type": "string", "description": "Optional exact tag filter." },
                    "limit": { "type": "integer", "description": "Maximum number of notes to return (default 20)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "delete_note",
            "description": "Delete a saved personal note by its id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The note id (e.g. note_xxxx)." }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        },
        {
            "name": "set_reminder",
            "description": "Schedule a local Desktop Pet reminder. The pet will alert the user on screen with a speech bubble and chime when due.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "What to remind the user about." },
                    "in_minutes": { "type": "number", "description": "Minutes from now (e.g. 15, 30, 60)." },
                    "due_iso": { "type": "string", "description": "Optional ISO-8601 local timestamp (e.g. 2026-12-11T19:30:00)." }
                },
                "required": ["title"],
                "additionalProperties": false
            }
        },
        {
            "name": "list_reminders",
            "description": "List scheduled personal reminders.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_done": { "type": "boolean", "description": "Include completed reminders (default false)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "complete_reminder",
            "description": "Mark a reminder as done by its id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The reminder id (e.g. rem_xxxx)." }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        },
        {
            "name": "switch_pet",
            "description": "Switch the active Desktop Pet character by searching its name (e.g. 'Amiya', 'Cerber', 'Texas').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Character name or id to switch to." }
                },
                "required": ["query"],
                "additionalProperties": false
            }
        }
    ])
    .as_array()
    .cloned()
    .unwrap_or_default();
        if let Some(ws_tools) = super::workspace_tools::workspace_tools_schema().as_array() {
            arr.extend(ws_tools.iter().cloned());
        }
        if let Some(bridge_tools) = super::bridge_tools::bridge_tools_schema().as_array() {
            arr.extend(bridge_tools.iter().cloned());
        }
        for tool in &mut arr {
            if let Some(obj) = tool.as_object_mut() {
                let name = obj.get("name").and_then(|v| v.as_str()).unwrap_or("");
                obj.insert("annotations".into(), tool_annotations(name));
            }
        }
        Value::Array(arr)
    })
}

fn tool_annotations(name: &str) -> Value {
    let read_only = is_read_only_tool(name);
    let destructive = matches!(
        name,
        "delete_note" | "ws_write_file" | "ws_edit_file" | "ws_run_command"
    );
    let idempotent = read_only
        || matches!(
            name,
            "delete_note" | "complete_reminder" | "switch_pet" | "ws_write_file" | "bridge_reply_task"
        );
    let open_world = matches!(name, "ws_run_command" | "agy_ask");
    json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        "openWorldHint": open_world,
    })
}

pub(super) fn execute_tool(state: &McpState, name: &str, args: &Map<String, Value>) -> Value {
    state.call_count.fetch_add(1, Ordering::Relaxed);
    *lock_mutex(&state.last_tool_name) = name.to_string();
    *lock_mutex(&state.last_call_at) = now_epoch_f64();

    match name {
        "ws_project_info"
        | "ws_list_dir"
        | "ws_read_file"
        | "ws_search_text"
        | "ws_write_file"
        | "ws_edit_file"
        | "ws_run_command" => super::workspace_tools::execute_workspace_tool(state, name, args),
        "agy_list_conversations"
        | "agy_ask"
        | "bridge_post_task"
        | "bridge_list_tasks"
        | "bridge_reply_task" => super::bridge_tools::execute_bridge_tool(state, name, args),
        _ => {
            let (res, target) = match name {
                "get_pet_status" => (tool_get_pet_status(state), ""),
                "notify_pet" => (
                    tool_notify_pet(state, args),
                    args.get("message").and_then(|v| v.as_str()).unwrap_or(""),
                ),
                "add_note" => (
                    tool_add_note(state, args),
                    args.get("text").and_then(|v| v.as_str()).unwrap_or(""),
                ),
                "list_notes" => (
                    tool_list_notes(state, args),
                    args.get("query").and_then(|v| v.as_str()).unwrap_or(""),
                ),
                "delete_note" => {
                    let nid = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
                    (json!({ "ok": state.store.delete_note(nid), "id": nid }), nid)
                }
                "set_reminder" => (
                    tool_set_reminder(state, args),
                    args.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                ),
                "list_reminders" => (tool_list_reminders(state, args), ""),
                "complete_reminder" => {
                    let rid = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
                    (json!({ "ok": state.store.complete_reminder(rid, true), "id": rid }), rid)
                }
                "switch_pet" => (
                    tool_switch_pet(state, args),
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

fn tool_get_pet_status(state: &McpState) -> Value {
    let mut st = lock_mutex(&state.pet_status).clone();
    if let Some(obj) = st.as_object_mut() {
        obj.insert("pendingReminders".into(), json!(state.store.pending_count()));
        obj.insert("notesCount".into(), json!(state.store.list_notes(200).len()));
    }
    json!({ "ok": true, "status": st })
}

fn tool_notify_pet(state: &McpState, args: &Map<String, Value>) -> Value {
    let msg: String = args
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .chars()
        .take(240)
        .collect();
    if msg.is_empty() {
        return json!({ "ok": false, "error": "message is required" });
    }
    let mood_raw = args
        .get("mood")
        .and_then(|v| v.as_str())
        .unwrap_or("happy")
        .to_ascii_lowercase();
    let mood = match mood_raw.as_str() {
        "happy" | "alert" | "work" | "sleep" => mood_raw,
        _ => "happy".to_string(),
    };
    let _ = state.cmd_tx.send(McpPetCommand::Notify {
        message: msg.clone(),
        kind: mood.clone(),
    });
    json!({ "ok": true, "displayed": msg, "mood": mood })
}

fn tool_add_note(state: &McpState, args: &Map<String, Value>) -> Value {
    let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("").trim();
    if text.is_empty() {
        return json!({ "ok": false, "error": "text is required" });
    }
    let tag = args.get("tag").and_then(|v| v.as_str()).unwrap_or("general");
    let pinned = args.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false);
    match state.store.add_note_with_options(text, tag, pinned) {
        Ok(note) => {
            let preview: String = text.chars().take(48).collect();
            let _ = state.cmd_tx.send(McpPetCommand::Notify {
                message: format!("Saved note: {}", preview),
                kind: "happy".to_string(),
            });
            json!({ "ok": true, "note": note })
        }
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

fn tool_list_notes(state: &McpState, args: &Map<String, Value>) -> Value {
    let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let tag = args.get("tag").and_then(|v| v.as_str()).unwrap_or("");
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
    let notes = state.store.list_notes_filtered(query, tag, limit);
    json!({ "ok": true, "count": notes.len(), "notes": notes })
}

fn tool_set_reminder(state: &McpState, args: &Map<String, Value>) -> Value {
    let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("").trim();
    if title.is_empty() {
        return json!({ "ok": false, "error": "title is required" });
    }
    let now = now_epoch_f64();
    let due_at = if let Some(mins) = args.get("in_minutes").and_then(|v| v.as_f64()) {
        let safe_mins = if mins.is_finite() { mins } else { 15.0 };
        now + (safe_mins * 60.0).clamp(10.0, 30.0 * 86400.0)
    } else if let Some(iso) = args.get("due_iso").and_then(|v| v.as_str()) {
        match parse_iso_timestamp(iso) {
            Some(ts) => ts,
            None => return json!({ "ok": false, "error": "Invalid due_iso format" }),
        }
    } else {
        now + 15.0 * 60.0
    };
    match state.store.add_reminder(title, due_at) {
        Ok(rem) => {
            let due_lbl = format_epoch_hm_dm(due_at);
            let preview: String = title.chars().take(44).collect();
            let _ = state.cmd_tx.send(McpPetCommand::Notify {
                message: format!("Reminder ({}): {}", due_lbl, preview),
                kind: "happy".to_string(),
            });
            json!({ "ok": true, "reminder": rem, "dueFormatted": due_lbl })
        }
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

fn tool_list_reminders(state: &McpState, args: &Map<String, Value>) -> Value {
    let include_done = args.get("include_done").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut rems = state.store.list_reminders(include_done, 200);
    for r in &mut rems {
        let due = r.get("dueAt").and_then(|v| v.as_f64()).unwrap_or(0.0);
        r["dueFormatted"] = Value::String(format_epoch_ymd_hm(due));
    }
    json!({ "ok": true, "count": rems.len(), "reminders": rems })
}

fn tool_switch_pet(state: &McpState, args: &Map<String, Value>) -> Value {
    let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("").trim();
    if query.is_empty() {
        return json!({ "ok": false, "error": "query is required" });
    }
    let _ = state.cmd_tx.send(McpPetCommand::SwitchPet {
        pet_id: query.to_string(),
        mode: "switch".to_string(),
    });
    json!({ "ok": true, "query": query })
}

fn is_read_only_tool(name: &str) -> bool {
    matches!(
        name,
        "get_pet_status"
            | "list_notes"
            | "list_reminders"
            | "ws_project_info"
            | "ws_list_dir"
            | "ws_read_file"
            | "ws_search_text"
            | "agy_list_conversations"
            | "bridge_list_tasks"
    )
}

fn has_tool_scope(name: &str, scopes: &[String]) -> bool {
    if is_read_only_tool(name) {
        scopes.iter().any(|s| s == "pet:read" || s == "pet:write")
    } else {
        scopes.iter().any(|s| s == "pet:write")
    }
}

pub(super) fn handle_jsonrpc(state: &McpState, payload: &Value, scopes: &[String]) -> Option<Value> {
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
            "result": { "tools": mcp_tools_schema_ref() }
        })),
        "tools/call" => {
            let tname = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let targs = params
                .get("arguments")
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            let res = if !has_tool_scope(tname, scopes) {
                state.record_tool_log(tname, "", "denied");
                json!({
                    "ok": false,
                    "error": format!("ACCESS_DENIED: missing required scope for tool '{}'", tname)
                })
            } else {
                execute_tool(state, tname, &targs)
            };
            let is_err = !res.get("ok").and_then(|v| v.as_bool()).unwrap_or(true);
            let text = serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into());
            Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "content": [{ "type": "text", "text": text }],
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
