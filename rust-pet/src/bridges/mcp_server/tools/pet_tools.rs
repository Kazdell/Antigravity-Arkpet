//! Pet, notes, and reminders MCP tool handlers.

use serde_json::{json, Map, Value};

use crate::core::assistant::{format_epoch_hm_dm, format_epoch_ymd_hm, now_epoch_f64, parse_iso_timestamp};

use super::super::{lock_mutex, McpState};
use crate::bridges::mcp_server::McpPetCommand;

pub(super) fn tool_get_pet_status(state: &McpState) -> Value {
    let mut st = lock_mutex(&state.pet_status).clone();
    if let Some(obj) = st.as_object_mut() {
        obj.insert("pendingReminders".into(), json!(state.store.pending_count()));
        obj.insert("notesCount".into(), json!(state.store.list_notes(200).len()));
    }
    json!({ "ok": true, "status": st })
}

pub(super) fn tool_notify_pet(state: &McpState, args: &Map<String, Value>) -> Value {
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

pub(super) fn tool_add_note(state: &McpState, args: &Map<String, Value>) -> Value {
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

pub(super) fn tool_list_notes(state: &McpState, args: &Map<String, Value>) -> Value {
    let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let tag = args.get("tag").and_then(|v| v.as_str()).unwrap_or("");
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
    let notes = state.store.list_notes_filtered(query, tag, limit);
    json!({ "ok": true, "count": notes.len(), "notes": notes })
}

pub(super) fn tool_set_reminder(state: &McpState, args: &Map<String, Value>) -> Value {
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

pub(super) fn tool_list_reminders(state: &McpState, args: &Map<String, Value>) -> Value {
    let include_done = args.get("include_done").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut rems = state.store.list_reminders(include_done, 200);
    for r in &mut rems {
        let due = r.get("dueAt").and_then(|v| v.as_f64()).unwrap_or(0.0);
        r["dueFormatted"] = Value::String(format_epoch_ymd_hm(due));
    }
    json!({ "ok": true, "count": rems.len(), "reminders": rems })
}

pub(super) fn tool_switch_pet(state: &McpState, args: &Map<String, Value>) -> Value {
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

pub(super) fn tool_list_pets(state: &McpState, args: &Map<String, Value>) -> Value {
    let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("").trim().to_lowercase();
    let rarity = args.get("rarity").and_then(|v| v.as_u64());
    if rarity.is_some_and(|r| !(1..=6).contains(&r)) {
        return json!({ "ok": false, "error": "rarity must be 1..=6" });
    }
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(30).clamp(1, 100) as usize;
    let catalog = std::sync::Arc::clone(&*lock_mutex(&state.pet_catalog));
    let all = catalog.as_array().map(Vec::as_slice).unwrap_or_default();
    let text_of = |p: &Value, k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
    let matched: Vec<&Value> = all
        .iter()
        .filter(|p| rarity.is_none_or(|r| p.get("rarity").and_then(|v| v.as_u64()) == Some(r)))
        .filter(|p| {
            query.is_empty()
                || ["id", "name", "series"].iter().any(|k| text_of(p, k).contains(&query))
        })
        .collect();
    let total = matched.len();
    let pets: Vec<&Value> = matched.into_iter().take(limit).collect();
    json!({ "ok": true, "total": total, "count": pets.len(), "catalogSize": all.len(), "pets": pets })
}
