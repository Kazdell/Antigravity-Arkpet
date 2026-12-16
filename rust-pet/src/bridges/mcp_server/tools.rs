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
        },
        {
            "name": "mcp_batch",
            "description": "Cloudflare-style universal batch executor: run up to 32 sequential tool steps across Workspace (read/list/search/write/edit/command), Bridge (list/post/reply), and Pet (status/notify/notes/reminders) in ONE single MCP call. Supports variable chaining between steps via '$0.field', '$last.stdout', or '${0.tasks[0].id}'.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "steps": {
                        "type": "array",
                        "description": "Ordered pipeline steps (1..=32). Each step is { \"tool\": \"<name>\", \"args\": { ... } }. Args values may reference prior step outputs using '$<idx>.path', '$last.path', '$prev.path', or '${<idx>.path}'.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "tool": { "type": "string", "description": "Any MCP tool name except mcp_batch." },
                                "args": { "type": "object", "description": "Tool arguments object (optional)." }
                            },
                            "required": ["tool"]
                        }
                    },
                    "stop_on_error": {
                        "type": "boolean",
                        "description": "Stop immediately if any step fails or is denied (default true)."
                    }
                },
                "required": ["steps"],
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

pub fn mcp_tools_schema(compact: bool) -> Value {
    let full = mcp_tools_schema_ref();
    if !compact {
        return full.clone();
    }
    let filtered: Vec<Value> = full
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter(|t| {
                    matches!(
                        t.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                        "ws_read_batch" | "mcp_batch" | "bridge_list_tasks"
                    )
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    Value::Array(filtered)
}

fn tool_title(name: &str) -> &'static str {
    match name {
        "get_pet_status" => "Get Pet Status",
        "notify_pet" => "Notify Pet",
        "add_note" => "Add Note",
        "list_notes" => "List Notes",
        "delete_note" => "Delete Note",
        "set_reminder" => "Set Reminder",
        "list_reminders" => "List Reminders",
        "complete_reminder" => "Complete Reminder",
        "switch_pet" => "Switch Pet",
        "ws_project_info" => "Workspace Project Info",
        "ws_list_dir" => "List Workspace Directory",
        "ws_read_file" => "Read Workspace File",
        "ws_search_text" => "Search Workspace Text",
        "ws_read_batch" => "Batch Read Workspace",
        "ws_write_file" => "Write Workspace File",
        "ws_edit_file" => "Edit Workspace File",
        "ws_write_batch" => "Batch Write/Edit Workspace",
        "ws_run_command" => "Run Workspace Command",
        "agy_list_conversations" => "List Antigravity Conversations",
        "agy_ask" => "Ask Antigravity CLI",
        "bridge_post_task" => "Post Bridge Task",
        "bridge_list_tasks" => "List Bridge Tasks",
        "bridge_reply_task" => "Reply Bridge Task",
        "mcp_batch" => "Universal MCP Pipeline Batch",
        _ => "Desktop Pet Tool",
    }
}

fn tool_annotations(name: &str) -> Value {
    let read_only = is_read_only_tool(name);
    let destructive = matches!(
        name,
        "delete_note" | "ws_write_file" | "ws_edit_file" | "ws_write_batch" | "ws_run_command" | "mcp_batch"
    );
    let idempotent = read_only
        || matches!(
            name,
            "delete_note" | "complete_reminder" | "switch_pet" | "ws_write_file" | "bridge_reply_task"
        );
    let open_world = matches!(name, "ws_run_command" | "agy_ask" | "mcp_batch");
    json!({
        "title": tool_title(name),
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        "openWorldHint": open_world,
    })
}

const MAX_MCP_BATCH_STEPS: usize = 32;
const MAX_MCP_BATCH_OUTPUT_CHARS: usize = 44_000;

fn lookup_step_path<'a>(prev_results: &'a [Value], expr: &str) -> Option<&'a Value> {
    let trimmed = expr.trim();
    if trimmed.is_empty() || prev_results.is_empty() {
        return None;
    }
    let (head, rest) = match trimmed.find(['.', '[']) {
        Some(pos) => (&trimmed[..pos], &trimmed[pos..]),
        None => (trimmed, ""),
    };
    let mut cur = if head == "prev" || head == "last" {
        prev_results.last()?
    } else if let Ok(idx) = head.parse::<usize>() {
        prev_results.get(idx)?
    } else {
        return None;
    };

    let mut rem = rest;
    while !rem.is_empty() {
        if let Some(after_dot) = rem.strip_prefix('.') {
            let end = after_dot.find(['.', '[']).unwrap_or(after_dot.len());
            let key = &after_dot[..end];
            if key.is_empty() {
                return None;
            }
            cur = cur.get(key)?;
            rem = &after_dot[end..];
        } else {
            let after_open = rem.strip_prefix('[')?;
            let close = after_open.find(']')?;
            let idx: usize = after_open[..close].trim().parse().ok()?;
            cur = cur.get(idx)?;
            rem = &after_open[close + 1..];
        }
    }
    Some(cur)
}

fn value_to_inline_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn resolve_string_refs(s: &str, prev_results: &[Value]) -> Value {
    if prev_results.is_empty() || !s.contains('$') {
        return Value::String(s.to_string());
    }
    if let Some(expr) = s.strip_prefix('$') {
        if let Some(inner) = expr.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
            if !inner.contains("${") {
                if let Some(v) = lookup_step_path(prev_results, inner) {
                    return v.clone();
                }
            }
        } else if !expr.contains([' ', '\n', '\t', '$', '{', '}']) {
            if let Some(v) = lookup_step_path(prev_results, expr) {
                return v.clone();
            }
        }
    }
    if !s.contains("${") {
        return Value::String(s.to_string());
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find('}') {
            let expr = &after[..end];
            if let Some(val) = lookup_step_path(prev_results, expr) {
                out.push_str(&value_to_inline_str(val));
            } else {
                out.push_str("${");
                out.push_str(expr);
                out.push('}');
            }
            rest = &after[end + 1..];
        } else {
            out.push_str("${");
            rest = after;
            break;
        }
    }
    out.push_str(rest);
    Value::String(out)
}

fn resolve_json_refs(val: &Value, prev_results: &[Value]) -> Value {
    match val {
        Value::String(s) => resolve_string_refs(s, prev_results),
        Value::Array(arr) => Value::Array(arr.iter().map(|v| resolve_json_refs(v, prev_results)).collect()),
        Value::Object(obj) => Value::Object(
            obj.iter()
                .map(|(k, v)| (k.clone(), resolve_json_refs(v, prev_results)))
                .collect(),
        ),
        _ => val.clone(),
    }
}

fn extract_step_args(step_obj: &Map<String, Value>, prev_results: &[Value]) -> Map<String, Value> {
    let raw_map = if let Some(explicit) = step_obj.get("args").and_then(|v| v.as_object()) {
        explicit.clone()
    } else {
        let mut flat = Map::new();
        for (k, v) in step_obj {
            if k != "tool" {
                flat.insert(k.clone(), v.clone());
            }
        }
        flat
    };
    raw_map
        .into_iter()
        .map(|(k, v)| (k, resolve_json_refs(&v, prev_results)))
        .collect()
}

fn tool_mcp_batch(state: &McpState, args: &Map<String, Value>, scopes: &[String]) -> Value {
    let Some(steps) = args.get("steps").and_then(|v| v.as_array()) else {
        return json!({ "ok": false, "error": "steps array is required" });
    };
    if steps.is_empty() || steps.len() > MAX_MCP_BATCH_STEPS {
        return json!({
            "ok": false,
            "error": format!("steps must contain 1..={} items", MAX_MCP_BATCH_STEPS)
        });
    }
    let stop_on_error = args.get("stop_on_error").and_then(|v| v.as_bool()).unwrap_or(true);
    let started = std::time::Instant::now();

    let mut raw_results: Vec<Value> = Vec::with_capacity(steps.len());
    let mut results = Vec::with_capacity(steps.len());
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut used_chars = 0usize;
    let mut budget_hit = false;

    for (idx, item) in steps.iter().enumerate() {
        let Some(step_obj) = item.as_object() else {
            failed += 1;
            let r = json!({ "ok": false, "error": "Each step must be an object" });
            raw_results.push(r);
            results.push(json!({ "index": idx, "ok": false, "error": "Each step must be an object" }));
            if stop_on_error {
                break;
            }
            continue;
        };
        let step_tool = step_obj.get("tool").and_then(|v| v.as_str()).unwrap_or("").trim();
        let step_res = if step_tool.is_empty() {
            json!({ "ok": false, "error": "step.tool is required" })
        } else if step_tool == "mcp_batch" {
            json!({ "ok": false, "error": "Nested mcp_batch calls are not allowed" })
        } else if !has_tool_scope(step_tool, scopes) {
            state.record_tool_log(step_tool, "", "denied");
            json!({
                "ok": false,
                "error": format!("ACCESS_DENIED: missing required scope for tool '{}'", step_tool)
            })
        } else {
            let step_args = extract_step_args(step_obj, &raw_results);
            execute_tool_inner(state, step_tool, &step_args, scopes)
        };

        let ok = step_res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        if ok {
            succeeded += 1;
        } else {
            failed += 1;
        }
        raw_results.push(step_res.clone());

        let mut entry = Map::new();
        entry.insert("index".into(), json!(idx));
        entry.insert("tool".into(), json!(step_tool));
        entry.insert("ok".into(), json!(ok));

        let serialized_len = step_res.to_string().len();
        if budget_hit || used_chars + serialized_len > MAX_MCP_BATCH_OUTPUT_CHARS {
            budget_hit = true;
            if let Some(err) = step_res.get("error") {
                entry.insert("error".into(), err.clone());
            } else {
                entry.insert(
                    "note".into(),
                    json!("Output omitted due to 44k batch response budget; step executed."),
                );
            }
        } else if let Some(obj) = step_res.as_object() {
            for (k, v) in obj {
                if k != "ok" {
                    entry.insert(k.clone(), v.clone());
                }
            }
            used_chars += serialized_len;
        } else {
            entry.insert("result".into(), step_res);
            used_chars += serialized_len;
        }
        results.push(Value::Object(entry));

        if !ok && stop_on_error {
            break;
        }
    }

    let skipped = steps.len().saturating_sub(results.len());
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let summary = format!("{succeeded}/{} ok ({failed} err, {skipped} skip) · {elapsed_ms}ms", steps.len());
    state.record_tool_log("mcp_batch", &summary, if failed == 0 { "ok" } else { "error" });

    json!({
        "ok": failed == 0 && skipped == 0,
        "total": steps.len(),
        "executed": results.len(),
        "succeeded": succeeded,
        "failed": failed,
        "skipped": skipped,
        "durationMs": elapsed_ms,
        "truncated": budget_hit,
        "results": results,
    })
}

pub(super) fn execute_tool(state: &McpState, name: &str, args: &Map<String, Value>, scopes: &[String]) -> Value {
    state.call_count.fetch_add(1, Ordering::Relaxed);
    *lock_mutex(&state.last_tool_name) = name.to_string();
    *lock_mutex(&state.last_call_at) = now_epoch_f64();
    execute_tool_inner(state, name, args, scopes)
}

fn execute_tool_inner(state: &McpState, name: &str, args: &Map<String, Value>, scopes: &[String]) -> Value {
    if name == "mcp_batch" {
        return tool_mcp_batch(state, args, scopes);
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
            | "ws_read_batch"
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
            "result": { "tools": mcp_tools_schema(state.store.is_compact_mcp_tools()) }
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
                execute_tool(state, tname, &targs, scopes)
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
