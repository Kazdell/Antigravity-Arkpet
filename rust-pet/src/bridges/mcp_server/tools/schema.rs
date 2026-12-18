use std::sync::OnceLock;

use serde_json::{json, Value};

pub(super) fn mcp_tools_schema_ref() -> &'static Value {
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
            "description": "Display a short speech bubble message on the user's Desktop Pet with an optional mood animation and subtle chime. Messages are truncated to 240 chars and the bubble auto-hides after about 5.2s.",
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
            "description": "Schedule a local Desktop Pet reminder; the pet alerts the user with a speech bubble and chime when due. Precedence: in_minutes wins over due_iso; if both are omitted the reminder is due in 15 minutes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "What to remind the user about." },
                    "in_minutes": { "type": "number", "description": "Minutes from now (e.g. 15, 30, 60); takes precedence over due_iso. Clamped to 10s..30 days." },
                    "due_iso": { "type": "string", "description": "Optional ISO-8601 timestamp in the user's local Windows time (e.g. 2026-12-11T19:30:00); ignored when in_minutes is given." }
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
            "name": "list_pets",
            "description": "List/search the Desktop Pet character catalog (id, name, series, rarity) to find ids for switch_pet. Read-only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Case-insensitive substring match on id, name or series." },
                    "rarity": { "type": "integer", "minimum": 1, "maximum": 6, "description": "Exact rarity (1..=6)." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Max results (default 30, max 100)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mcp_batch",
            "description": "Run up to 32 sequential steps of ANY tool (workspace, bridge, pet, desktop) in ONE call, chaining outputs via '$0.field', '$last.stdout' or '${0.tasks[0].id}'. Unlike ws_read_batch/ws_write_batch (many files, one tool) this mixes different tools. Images are stripped from batch results. Example: [{\"tool\":\"desktop_session\",\"args\":{\"op\":\"start\",\"observe\":true}},{\"tool\":\"desktop_act\",\"args\":{\"envelope\":\"$0.envelope\",\"action\":{\"type\":\"click\",\"x\":0.5,\"y\":0.5}}}]; for further desktop_act steps copy the envelope and increment \"seq\" by 1 each time.",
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
        if let Some(ws_tools) = super::super::workspace_tools::workspace_tools_schema().as_array() {
            arr.extend(ws_tools.iter().cloned());
        }
        if let Some(bridge_tools) = super::super::bridge_tools::bridge_tools_schema().as_array() {
            arr.extend(bridge_tools.iter().cloned());
        }
        if let Some(desktop) = super::super::desktop_tools::desktop_tools_schema().as_array() {
            arr.extend(desktop.iter().cloned());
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
        "list_pets" => "List Pet Catalog",
        "desktop_status" => "Desktop Control Status",
        "desktop_windows" => "List Desktop Windows",
        "desktop_inspect_ui" => "Inspect Window UI",
        "desktop_focus_window" => "Focus Desktop Window",
        "desktop_open_url" => "Open URL in Browser",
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
        "desktop_observe" => "Observe Desktop",
        "desktop_act" => "Act on Desktop",
        "overlay_annotate" => "Annotate Desktop Overlay",
        "desktop_session" => "Desktop Control Session",
        _ => "Desktop Pet Tool",
    }
}

fn tool_annotations(name: &str) -> Value {
    let read_only = super::is_read_only_tool(name);
    let destructive = matches!(
        name,
        "delete_note" | "ws_write_file" | "ws_edit_file" | "ws_write_batch" | "ws_run_command" | "mcp_batch" | "desktop_act"
    );
    let idempotent = read_only
        || matches!(
            name,
            "delete_note" | "complete_reminder" | "switch_pet" | "ws_write_file" | "bridge_reply_task" | "desktop_focus_window"
        );
    let open_world = matches!(
        name,
        "ws_run_command" | "agy_ask" | "mcp_batch" | "desktop_act" | "desktop_open_url" | "desktop_focus_window"
    );
    json!({
        "title": tool_title(name),
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        "openWorldHint": open_world,
    })
}
