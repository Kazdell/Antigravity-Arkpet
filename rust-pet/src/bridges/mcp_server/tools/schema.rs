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
            "description": "Run up to 64 sequential steps of ANY tool (workspace, bridge, pet, desktop) in ONE call, chaining outputs via '$0.field', '$last.stdout' or '${0.tasks[0].id}'. Auto-threads desktop envelope into desktop_act/overlay_annotate when omitted (auto_envelope:true), strips duplicate per-step metadata (compact:true), and forwards the final desktop_observe image.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "steps": {
                        "type": "array",
                        "description": "Ordered pipeline steps (1..=64). Each step is { \"tool\": \"<name>\", \"args\": { ... } }. Args values may reference prior step outputs using '$<idx>.path', '$last.path', '$prev.path', or '${<idx>.path}'.",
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
                    },
                    "compact": {
                        "type": "boolean",
                        "default": true,
                        "description": "Strip duplicate per-step envelopes/metadata for ok desktop steps (default true)."
                    },
                    "auto_envelope": {
                        "type": "boolean",
                        "default": true,
                        "description": "Auto-inject latest desktop envelope into desktop_act/overlay_annotate when omitted (default true)."
                    }
                },
                "required": ["steps"],
                "additionalProperties": false
            }
        },
        {
            "name": "mcp_search",
            "description": "Search the Desktop Pet JavaScript SDK (`api.ws.*`, `api.jobs.*`, `api.desktop.*`, `api.pet.*`, `api.bridge.*`, `api.agy.*`) for method signatures, parameters, and examples before calling `mcp_execute`. Scope-filtered to the caller's OAuth permissions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Keyword or method name to search (empty string lists available categories/methods)."
                    },
                    "category": {
                        "type": "string",
                        "enum": ["ws", "jobs", "desktop", "pet", "bridge", "agy"],
                        "description": "Optional namespace filter."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mcp_execute",
            "description": "Execute a sandboxed pure JavaScript (ES2023) script OR a pure-Rust JSON pipeline (`steps[]`, mutually exclusive with `code`) with access ONLY to frozen `api` (`api.ws.*`, `api.jobs.*`, `api.desktop.*`, `api.pet.*`, `api.bridge.*`, `api.agy.*`) and `console.log`/`console.warn`. IMPORTANT: Pure JavaScript (ES2023) ONLY — TypeScript syntax (type annotations, interfaces, `as`) is NOT supported. Use top-level `return <json>;` to return a compact JSON result (<= 32 KB). Hard limits: 64 MB RAM, max 32 api.* calls, timeout 1..=25s (default 20s). If a tool requires manual user approval, fails fast with `APPROVAL_REQUIRED`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "code": {
                        "type": "string",
                        "description": "Pure JavaScript (ES2023) function body (NO TypeScript syntax). Use `return { ... };` to return JSON. Mutually exclusive with `steps`."
                    },
                    "steps": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 32,
                        "description": "Pure-Rust JSON pipeline fallback (mutually exclusive with `code`). Chain prior values via exact string \"$steps.<id>.<field>\".",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string", "description": "Unique step id ([A-Za-z0-9_-]{1,32})." },
                                "call": { "type": "string", "description": "SDK method name, e.g. 'jobs.start', 'jobs.poll', 'ws.read'." },
                                "args": { "type": "object", "description": "Tool arguments object." },
                                "onError": { "type": "string", "enum": ["stop", "continue"], "description": "Error policy (default 'stop')." }
                            },
                            "required": ["id", "call"],
                            "additionalProperties": false
                        }
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 25,
                        "description": "Execution timeout in seconds (1..=25, default 20). Also clamps nested `api.ws.runCommand`, `api.jobs.poll`, and `api.agy.ask`."
                    }
                },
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

#[cfg(test)]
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

/// Code Mode Only `tools/list` schema: exposes ONLY `mcp_search` and `mcp_execute`.
pub fn mcp_code_mode_tools_schema() -> Value {
    let full = mcp_tools_schema_ref();
    let arr = full.as_array().map(Vec::as_slice).unwrap_or_default();
    Value::Array(
        arr.iter()
            .filter(|t| {
                matches!(
                    t.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                    "mcp_search" | "mcp_execute"
                )
            })
            .cloned()
            .collect(),
    )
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
        "ws_stat" => "Stat Workspace Path",
        "ws_glob" => "Glob Workspace Files",
        "ws_read_spill" => "Read Spillover Payload",
        "ws_read_file" => "Read Workspace File",
        "ws_search_text" => "Search Workspace Text",
        "ws_read_batch" => "Batch Read Workspace",
        "ws_write_file" => "Write Workspace File",
        "ws_edit_file" => "Edit Workspace File",
        "ws_write_batch" => "Batch Write/Edit Workspace",
        "ws_run_command" => "Run Workspace Command",
        "ws_job_start" => "Start Background Job",
        "ws_job_poll" => "Poll Background Job",
        "ws_job_cancel" => "Cancel Background Job",
        "ws_job_list" => "List Background Jobs",
        "agy_list_conversations" => "List Antigravity Conversations",
        "agy_ask" => "Ask Antigravity CLI",
        "bridge_post_task" => "Post Bridge Task",
        "bridge_list_tasks" => "List Bridge Tasks",
        "bridge_reply_task" => "Reply Bridge Task",
        "mcp_batch" => "Universal MCP Pipeline Batch",
        "mcp_search" => "Search Code Mode SDK",
        "mcp_execute" => "Execute Sandboxed JS",
        "desktop_sys_health" => "System RAM Health",
        "desktop_observe" => "Observe Desktop",
        "desktop_act" => "Act on Desktop",
        "desktop_click_and_verify" => "Click and Verify Desktop",
        "desktop_wait_for_change" => "Wait for Desktop Change",
        "desktop_start_reflex_session" => "Start Local Reflex Session",
        "desktop_reflex_status" => "Local Reflex Session Status",
        "desktop_stop_reflex_session" => "Stop Local Reflex Session",
        "overlay_annotate" => "Annotate Desktop Overlay",
        "desktop_session" => "Desktop Control Session",
        _ => "Desktop Pet Tool",
    }
}

fn tool_annotations(name: &str) -> Value {
    let read_only = super::is_read_only_tool(name);
    let destructive = matches!(
        name,
        "delete_note"
            | "ws_write_file"
            | "ws_edit_file"
            | "ws_write_batch"
            | "ws_run_command"
            | "ws_job_start"
            | "ws_job_cancel"
            | "mcp_batch"
            | "mcp_execute"
            | "desktop_act"
            | "desktop_click_and_verify"
            | "desktop_start_reflex_session"
    );
    let idempotent = read_only
        || matches!(
            name,
            "delete_note"
                | "complete_reminder"
                | "switch_pet"
                | "ws_write_file"
                | "ws_job_cancel"
                | "bridge_reply_task"
                | "desktop_focus_window"
        );
    let open_world = matches!(
        name,
        "ws_run_command"
            | "ws_job_start"
            | "agy_ask"
            | "mcp_batch"
            | "mcp_execute"
            | "desktop_act"
            | "desktop_click_and_verify"
            | "desktop_wait_for_change"
            | "desktop_start_reflex_session"
            | "desktop_stop_reflex_session"
            | "desktop_open_url"
            | "desktop_focus_window"
    );
    json!({
        "title": tool_title(name),
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        "openWorldHint": open_world,
    })
}
