//! MCP Tools Schema, Execution & JSON-RPC 2.0 Dispatch.

use std::sync::atomic::Ordering;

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

mod schema;
#[cfg(test)]
mod tests;

pub use self::schema::{mcp_code_mode_tools_schema, mcp_tools_schema};

const MAX_MCP_BATCH_STEPS: usize = 64;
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
    let compact = args.get("compact").and_then(|v| v.as_bool()).unwrap_or(true);
    let auto_envelope = args.get("auto_envelope").and_then(|v| v.as_bool()).unwrap_or(true);
    let started = std::time::Instant::now();

    let mut raw_results: Vec<Value> = Vec::with_capacity(steps.len());
    let mut results = Vec::with_capacity(steps.len());
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut used_chars = 0usize;
    let mut budget_hit = false;
    let mut last_image: Option<Value> = None;
    let mut latest_envelope: Option<Value> = None;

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
        } else if matches!(step_tool, "mcp_batch" | "mcp_execute") {
            json!({ "ok": false, "error": format!("Nested {} calls are not allowed inside mcp_batch", step_tool) })
        } else if !has_tool_scope(step_tool, scopes) {
            state.record_tool_log(step_tool, "", "denied");
            json!({
                "ok": false,
                "error": format!("ACCESS_DENIED: missing required scope for tool '{}'", step_tool)
            })
        } else {
            let mut step_args = extract_step_args(step_obj, &raw_results);
            if auto_envelope
                && matches!(step_tool, "desktop_act" | "overlay_annotate")
                && !step_args.contains_key("envelope")
            {
                if let Some(ref env) = latest_envelope {
                    step_args.insert("envelope".into(), env.clone());
                }
            }
            execute_tool_inner(state, step_tool, &step_args, scopes)
        };
        let mut step_res = step_res;
        if let Some(img) = extract_mcp_image(&mut step_res) {
            last_image = Some(img);
        }

        let ok = step_res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        if ok {
            succeeded += 1;
            if let Some(env) = step_res.get("envelope").filter(|v| v.is_object()) {
                latest_envelope = Some(env.clone());
            }
        } else {
            failed += 1;
        }
        raw_results.push(step_res.clone());

        let mut entry = Map::new();
        entry.insert("index".into(), json!(idx));
        entry.insert("tool".into(), json!(step_tool));
        entry.insert("ok".into(), json!(ok));

        if ok && compact && step_tool == "desktop_act" {
            let mut tmp = Map::new();
            if let Some(receipt) = step_res.get("receipt").and_then(|v| v.as_object()) {
                if let Some(seq) = receipt.get("seq") {
                    tmp.insert("seq".into(), seq.clone());
                }
                if let Some(detail) = receipt.get("detail") {
                    tmp.insert("detail".into(), detail.clone());
                }
            }
            let compact_len = Value::Object(tmp.clone()).to_string().len();
            if budget_hit || used_chars + compact_len > MAX_MCP_BATCH_OUTPUT_CHARS {
                budget_hit = true;
                entry.insert("note".into(), json!("Output omitted due to 44k batch response budget; step executed."));
            } else {
                entry.extend(tmp);
                used_chars += compact_len;
            }
        } else if ok && compact && matches!(step_tool, "desktop_session" | "desktop_observe") {
            let mut tmp = Map::new();
            if let Some(st) = step_res.get("state").or_else(|| step_res.get("status").and_then(|s| s.get("state"))) {
                tmp.insert("state".into(), st.clone());
            }
            if let Some(aw) = step_res.get("activeWindow").and_then(|v| v.as_object()) {
                let mut lean_aw = Map::new();
                for k in ["hwnd", "exe", "title"] {
                    if let Some(val) = aw.get(k) {
                        lean_aw.insert(k.into(), val.clone());
                    }
                }
                tmp.insert("activeWindow".into(), Value::Object(lean_aw));
            }
            if let Some(note) = step_res.get("note") {
                tmp.insert("note".into(), note.clone());
            }
            let compact_len = Value::Object(tmp.clone()).to_string().len();
            if budget_hit || used_chars + compact_len > MAX_MCP_BATCH_OUTPUT_CHARS {
                budget_hit = true;
                entry.insert("note".into(), json!("Output omitted due to 44k batch response budget; step executed."));
            } else {
                entry.extend(tmp);
                used_chars += compact_len;
            }
        } else {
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
                    if k == "ok" || (ok && compact && matches!(k.as_str(), "envelope" | "note")) {
                        continue;
                    }
                    entry.insert(k.clone(), v.clone());
                }
                used_chars += serialized_len;
            } else {
                entry.insert("result".into(), step_res);
                used_chars += serialized_len;
            }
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

    let mut out = json!({
        "ok": failed == 0 && skipped == 0,
        "total": steps.len(),
        "executed": results.len(),
        "succeeded": succeeded,
        "failed": failed,
        "skipped": skipped,
        "durationMs": elapsed_ms,
        "truncated": budget_hit,
        "results": results,
    });
    if let Some(env) = latest_envelope {
        out["envelope"] = env;
    }
    if let Some(img) = last_image {
        let text = serde_json::to_string_pretty(&out).unwrap_or_else(|_| "{}".into());
        out["_mcpContent"] = json!([img, { "type": "text", "text": text }]);
    }
    out
}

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
        return tool_mcp_batch(state, args, scopes);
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
                "list_pets" => (
                    tool_list_pets(state, args),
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

fn tool_list_pets(state: &McpState, args: &Map<String, Value>) -> Value {
    let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("").trim().to_lowercase();
    let rarity = args.get("rarity").and_then(|v| v.as_u64());
    if rarity.is_some_and(|r| !(1..=6).contains(&r)) {
        return json!({ "ok": false, "error": "rarity must be 1..=6" });
    }
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(30).clamp(1, 100) as usize;
    let catalog = lock_mutex(&state.pet_catalog).clone();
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

/// Removes `_mcpContent` from a step result and returns its first image block (if any) so `mcp_batch`
/// can forward the final screenshot while keeping JSON step results lean.
fn extract_mcp_image(res: &mut Value) -> Option<Value> {
    let content = res.as_object_mut()?.remove("_mcpContent")?;
    content
        .as_array()?
        .iter()
        .find(|item| item.get("type").and_then(|v| v.as_str()) == Some("image"))
        .cloned()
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
