//! Antigravity & Core-Bridge MCP Tools (`agy_list_conversations`, `agy_ask`, `bridge_*`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::bridges::agy_stream::{
    AgyInvokeOptions, run_agy_prompt_blocking_with_opts, validate_agy_effort, validate_agy_mode,
    validate_agy_model,
};
use crate::core::assistant::{new_id, now_epoch_f64, resolve_safe_path, PathAccessVerdict};

use super::{lock_mutex, McpPetCommand, McpState};

const MAX_AGY_ASK_INFLIGHT: usize = 10;

struct InflightGuard<'a>(&'a AtomicUsize);

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(super) fn bridge_tools_schema() -> Value {
    json!([
        {
            "name": "agy_list_conversations",
            "description": "List recent Antigravity IDE conversations cached in the Desktop Pet status.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "agy_ask",
            "description": "Ask Antigravity CLI (`agy.exe`) a prompt synchronously with optional model, effort, and mode (requires Desktop Pet user approval).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": { "type": "string", "description": "Prompt to send to Antigravity." },
                    "conversation_id": { "type": "string", "description": "Optional conversation ID to continue." },
                    "cwd": { "type": "string", "description": "Optional working directory inside active workspace roots." },
                    "model": { "type": "string", "description": "Optional CLI model ID (e.g. gemini-4-hydrogen-low)." },
                    "effort": { "type": "string", "enum": ["none", "low", "medium", "high", "xhigh", "max"], "description": "Optional reasoning effort level." },
                    "mode": { "type": "string", "enum": ["plan", "accept-edits", "auto"], "description": "Optional execution mode for non-interactive CLI subagent runs." },
                    "timeout_secs": { "type": "integer", "description": "Timeout in seconds (clamped 10..=90, default 60)." }
                },
                "required": ["prompt"],
                "additionalProperties": false
            }
        },
        {
            "name": "bridge_post_task",
            "description": "Post a cross-agent bridge task to the Desktop Pet assistant store.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "to": { "type": "string", "description": "Target agent identifier (e.g. antigravity)." },
                    "title": { "type": "string", "description": "Short task title." },
                    "body": { "type": "string", "description": "Full task instructions or payload." },
                    "conv_id": { "type": "string", "description": "Optional related conversation ID." },
                    "cwd": { "type": "string", "description": "Optional related working directory." }
                },
                "required": ["to", "title", "body"],
                "additionalProperties": false
            }
        },
        {
            "name": "bridge_list_tasks",
            "description": "List cross-agent bridge tasks filtered by recipient or status.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "to": { "type": "string", "description": "Optional recipient filter." },
                    "status": { "type": "string", "description": "Optional status filter (e.g. open, replied)." },
                    "limit": { "type": "integer", "description": "Max tasks to return (1..=100, default 20)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "bridge_reply_task",
            "description": "Set the reply of an existing cross-agent bridge task. Idempotent: a new reply OVERWRITES the previous one (no history is kept).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Bridge task ID." },
                    "reply": { "type": "string", "description": "Reply text." }
                },
                "required": ["id", "reply"],
                "additionalProperties": false
            }
        }
    ])
}

fn format_agy_approval_detail(
    cwd: &str,
    model: &str,
    effort: &str,
    mode: &str,
    preview: &str,
) -> String {
    let mut tags = Vec::new();
    if !cwd.is_empty() {
        tags.push(format!("cwd: {cwd}"));
    }
    if !model.is_empty() {
        tags.push(format!("model: {model}"));
    }
    if !effort.is_empty() {
        tags.push(format!("effort: {effort}"));
    }
    if !mode.is_empty() {
        tags.push(format!("mode: {mode}"));
    }
    if tags.is_empty() {
        preview.to_string()
    } else {
        format!("[{}] {preview}", tags.join(", "))
    }
}

fn request_agy_approval(
    state: &McpState,
    target: &str,
    cwd: &str,
    model: &str,
    effort: &str,
    mode: &str,
    preview: &str,
) -> Result<(), String> {
    let (reply_tx, reply_rx) = std::sync::mpsc::channel::<String>();
    let now = now_epoch_f64();
    let detail = format_agy_approval_detail(cwd, model, effort, mode, preview);
    let payload = json!({
        "id": new_id("mcp_appr"),
        "tool": "agy_ask",
        "target": target,
        "detail": detail,
        "summary": format!("Ask Antigravity: {preview}"),
        "kind": "risky",
        "source": "mcp",
        "forcePrompt": true,
        "createdAt": now * 1000.0,
        "expiresAt": (now + 120.0) * 1000.0,
    });
    if state
        .cmd_tx
        .send(McpPetCommand::RequestApproval { payload, reply_tx })
        .is_err()
    {
        return Err("Approval channel unavailable".to_string());
    }
    match reply_rx.recv_timeout(Duration::from_secs(120)) {
        Ok(dec) if matches!(dec.as_str(), "allow" | "allow_always" | "allow_folder") => Ok(()),
        Ok(_) => Err("ACCESS_DENIED: user denied the request".to_string()),
        Err(_) => Err("ACCESS_DENIED: approval timed out".to_string()),
    }
}

fn tool_agy_list_conversations(state: &McpState) -> Value {
    let conversations = {
        let st = lock_mutex(&state.pet_status);
        st.get("recentConversations")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
    };
    let note = if conversations.is_empty() {
        "No recent Antigravity conversations cached yet."
    } else {
        "Recent Antigravity conversations from Desktop Pet status."
    };
    json!({ "ok": true, "conversations": conversations, "note": note })
}

fn tool_agy_ask(state: &McpState, args: &Map<String, Value>) -> (Value, String) {
    let acquired = state.agy_ask_inflight.try_update(
        Ordering::AcqRel,
        Ordering::Acquire,
        |cur| if cur < MAX_AGY_ASK_INFLIGHT { Some(cur + 1) } else { None },
    );
    if acquired.is_err() {
        return (
            json!({ "ok": false, "error": format!("BUSY: max {MAX_AGY_ASK_INFLIGHT} concurrent agy_ask requests active") }),
            String::new(),
        );
    }
    let _inflight = InflightGuard(&state.agy_ask_inflight);

    let prompt = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("").trim();
    if prompt.is_empty() {
        return (json!({ "ok": false, "error": "prompt is required" }), String::new());
    }

    let conv_id = args.get("conversation_id").and_then(|v| v.as_str()).unwrap_or("").trim();
    let raw_cwd = args.get("cwd").and_then(|v| v.as_str()).unwrap_or("").trim();
    let raw_model = args.get("model").and_then(|v| v.as_str()).unwrap_or("");
    let raw_effort = args.get("effort").and_then(|v| v.as_str()).unwrap_or("");
    let raw_mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("");
    let timeout = args.get("timeout_secs").and_then(|v| v.as_u64()).unwrap_or(60);
    let target_label = if conv_id.is_empty() { "new" } else { conv_id }.to_string();

    let model = match validate_agy_model(raw_model) {
        Ok(v) => v,
        Err(err) => return (json!({ "ok": false, "error": err }), target_label),
    };
    let effort = match validate_agy_effort(raw_effort) {
        Ok(v) => v,
        Err(err) => return (json!({ "ok": false, "error": err }), target_label),
    };
    let mode = match validate_agy_mode(raw_mode) {
        Ok(v) => v,
        Err(err) => return (json!({ "ok": false, "error": err }), target_label),
    };

    let resolved_cwd = if raw_cwd.is_empty() {
        String::new()
    } else {
        let roots: Vec<PathBuf> = state
            .store
            .active_workspace()
            .map(|w| w.roots.iter().map(PathBuf::from).collect())
            .unwrap_or_default();
        if roots.is_empty() {
            return (
                json!({ "ok": false, "error": "ACCESS_DENIED: no active workspace roots configured for cwd" }),
                target_label,
            );
        }
        match resolve_safe_path(raw_cwd, &roots) {
            Ok((path, PathAccessVerdict::InsideWorkspace)) => path.to_string_lossy().to_string(),
            Ok((_, PathAccessVerdict::HardDenied)) => {
                return (
                    json!({ "ok": false, "error": "ACCESS_DENIED: cwd is in a hard-denied path" }),
                    target_label,
                );
            }
            Ok((_, PathAccessVerdict::OutsideWorkspace)) => {
                return (
                    json!({ "ok": false, "error": "ACCESS_DENIED: cwd is outside active workspace roots" }),
                    target_label,
                );
            }
            Err(e) => {
                return (
                    json!({ "ok": false, "error": format!("ACCESS_DENIED: invalid cwd: {e}") }),
                    target_label,
                );
            }
        }
    };

    let preview: String = prompt.chars().take(80).collect();
    if let Err(err) =
        request_agy_approval(state, &target_label, &resolved_cwd, model, effort, mode, &preview)
    {
        return (json!({ "ok": false, "error": err }), target_label);
    }

    let res = match run_agy_prompt_blocking_with_opts(
        prompt,
        AgyInvokeOptions {
            conversation_id: conv_id,
            cwd: &resolved_cwd,
            model,
            effort,
            mode,
        },
        timeout,
    ) {
        Ok(r) => json!({
            "ok": true,
            "conversationId": r.conversation_id,
            "reply": r.reply,
            "truncated": r.truncated,
            "model": model,
            "effort": effort,
            "mode": mode,
        }),
        Err(e) => json!({ "ok": false, "error": e }),
    };
    (res, target_label)
}

fn tool_bridge_post_task(state: &McpState, args: &Map<String, Value>) -> (Value, String) {
    let to = args.get("to").and_then(|v| v.as_str()).unwrap_or("").trim();
    let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("").trim();
    let body = args.get("body").and_then(|v| v.as_str()).unwrap_or("").trim();
    if to.is_empty() || title.is_empty() || body.is_empty() {
        return (
            json!({ "ok": false, "error": "to, title, and body are required" }),
            to.to_string(),
        );
    }
    let conv_id = args.get("conv_id").and_then(|v| v.as_str()).unwrap_or("").trim();
    let cwd = args.get("cwd").and_then(|v| v.as_str()).unwrap_or("").trim();

    match state
        .store
        .create_bridge_task("gemini_web", to, title, body, cwd, conv_id)
    {
        Ok(task) => {
            let _ = state.cmd_tx.send(McpPetCommand::Notify {
                message: format!("Bridge task for {to}: {title}"),
                kind: "alert".to_string(),
            });
            let target_sess = super::workspace_tools::safety::active_session_id_opt();
            state.push_sse_event_targeted(
                "notifications/bridge_updated",
                json!({ "action": "post_task", "to": to, "title": title }),
                target_sess.as_deref(),
            );
            (json!({ "ok": true, "task": task }), to.to_string())
        }
        Err(e) => (json!({ "ok": false, "error": e }), to.to_string()),
    }
}

fn tool_bridge_list_tasks(state: &McpState, args: &Map<String, Value>) -> (Value, String) {
    let to = args
        .get("to")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let status = args
        .get("status")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let limit = args
        .get("limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(20)
        .clamp(1, 100) as usize;
    let tasks = state.store.list_bridge_tasks(to, status, limit);
    (
        json!({ "ok": true, "count": tasks.len(), "tasks": tasks }),
        to.unwrap_or("").to_string(),
    )
}

fn tool_bridge_reply_task(state: &McpState, args: &Map<String, Value>) -> (Value, String) {
    let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
    let reply = args.get("reply").and_then(|v| v.as_str()).unwrap_or("").trim();
    if id.is_empty() || reply.is_empty() {
        return (
            json!({ "ok": false, "error": "id and reply are required" }),
            id.to_string(),
        );
    }
    match state.store.reply_bridge_task(id, reply) {
        Ok(task) => {
            let _ = state.cmd_tx.send(McpPetCommand::Notify {
                message: format!("Bridge reply posted for {id}"),
                kind: "happy".to_string(),
            });
            state.push_sse_event(
                "notifications/bridge_updated",
                json!({ "action": "reply_task", "id": id }),
            );
            (json!({ "ok": true, "task": task }), id.to_string())
        }
        Err(e) => (json!({ "ok": false, "error": e }), id.to_string()),
    }
}

fn tool_bridge_swarm_state(state: &McpState, args: &Map<String, Value>) -> (Value, String) {
    let op = args
        .get("op")
        .or_else(|| args.get("action"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("read");
    match op {
        "read" | "list" => (state.store.swarm_snapshot_json(), "read".to_string()),
        "claim" | "update" => {
            let agent = args.get("agent").and_then(|v| v.as_str()).unwrap_or("").trim();
            if agent.is_empty() {
                return (json!({ "ok": false, "error": "agent is required for claim/update" }), String::new());
            }
            let task = args.get("task").and_then(|v| v.as_str()).unwrap_or("").trim();
            let status = args.get("status").and_then(|v| v.as_str()).unwrap_or("working").trim();
            let note = args.get("note").and_then(|v| v.as_str()).unwrap_or("").trim();
            let files: Vec<String> = args
                .get("files")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            (state.store.swarm_upsert(agent, task, files, status, note), agent.to_string())
        }
        "release" => {
            let agent = args.get("agent").and_then(|v| v.as_str()).unwrap_or("").trim();
            if agent.is_empty() {
                return (json!({ "ok": false, "error": "agent is required for release" }), String::new());
            }
            (state.store.swarm_release(agent), agent.to_string())
        }
        "clear" => (state.store.swarm_clear(), "clear".to_string()),
        other => (
            json!({ "ok": false, "error": format!("Unsupported swarmState op '{other}'; use read, claim, update, release, or clear") }),
            other.to_string(),
        ),
    }
}

#[cfg(test)]
pub(super) fn execute_bridge_tool(state: &McpState, name: &str, args: &Map<String, Value>) -> Value {
    let (res, target, verdict) = execute_bridge_tool_raw(state, name, args);
    state.record_tool_log(name, &target, verdict);
    res
}

pub(super) fn execute_bridge_tool_raw(
    state: &McpState,
    name: &str,
    args: &Map<String, Value>,
) -> (Value, String, &'static str) {
    let (res, target) = match name {
        "agy_list_conversations" => (tool_agy_list_conversations(state), String::new()),
        "agy_ask" => tool_agy_ask(state, args),
        "bridge_post_task" => tool_bridge_post_task(state, args),
        "bridge_list_tasks" => tool_bridge_list_tasks(state, args),
        "bridge_reply_task" => tool_bridge_reply_task(state, args),
        "bridge_swarm_state" => tool_bridge_swarm_state(state, args),
        _ => (
            json!({ "ok": false, "error": format!("Unknown bridge tool: {name}") }),
            String::new(),
        ),
    };
    let verdict = if res.get("ok") == Some(&Value::Bool(true)) {
        "ok"
    } else if res
        .get("error")
        .and_then(|v| v.as_str())
        .is_some_and(|e| e.starts_with("ACCESS_DENIED:"))
    {
        "denied"
    } else {
        "error"
    };
    (res, target, verdict)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::assistant::AssistantStore;
    use std::sync::{mpsc, Arc};

    fn make_test_state(prefix: &str) -> (PathBuf, McpState) {
        let dir = std::env::temp_dir().join(format!("rust_pet_{prefix}_{}", new_id("t")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        (dir, McpState::new_for_test(store, tx))
    }

    #[test]
    fn test_bridge_task_post_list_reply_flow() {
        let (dir, state) = make_test_state("bridge_flow");

        let mut post_args = Map::new();
        post_args.insert("to".into(), json!("antigravity"));
        post_args.insert("title".into(), json!("Inspect build"));
        post_args.insert("body".into(), json!("Check latest clippy status"));
        let post_res = execute_bridge_tool(&state, "bridge_post_task", &post_args);
        assert_eq!(post_res["ok"], json!(true));
        let task_id = post_res["task"]["id"].as_str().unwrap().to_string();

        let mut list_args = Map::new();
        list_args.insert("to".into(), json!("antigravity"));
        let list_res = execute_bridge_tool(&state, "bridge_list_tasks", &list_args);
        assert_eq!(list_res["ok"], json!(true));
        assert_eq!(list_res["count"], json!(1));
        assert_eq!(list_res["tasks"][0]["id"], json!(task_id));

        let mut reply_args = Map::new();
        reply_args.insert("id".into(), json!(task_id));
        reply_args.insert("reply".into(), json!("All green"));
        let reply_res = execute_bridge_tool(&state, "bridge_reply_task", &reply_args);
        assert_eq!(reply_res["ok"], json!(true));
        assert_eq!(reply_res["task"]["reply"], json!("All green"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_agy_list_conversations_empty() {
        let (dir, state) = make_test_state("agy_conv_empty");
        let res = execute_bridge_tool(&state, "agy_list_conversations", &Map::new());
        assert_eq!(res["ok"], json!(true));
        assert_eq!(res["conversations"], json!([]));
        assert!(!res["note"].as_str().unwrap_or("").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_agy_ask_busy_when_inflight_at_limit() {
        let (dir, state) = make_test_state("agy_busy");
        state.agy_ask_inflight.store(MAX_AGY_ASK_INFLIGHT, Ordering::SeqCst);

        let mut args = Map::new();
        args.insert("prompt".into(), json!("hello"));
        let res = execute_bridge_tool(&state, "agy_ask", &args);
        assert_eq!(res["ok"], json!(false));
        assert!(res["error"].as_str().unwrap_or("").contains("BUSY"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_bridge_tools_schema_exposes_agy_ask_opts() {
        let schema = bridge_tools_schema();
        let tools = schema.as_array().expect("schema array");
        let agy_ask = tools
            .iter()
            .find(|t| t["name"] == "agy_ask")
            .expect("agy_ask tool");
        let props = &agy_ask["inputSchema"]["properties"];
        assert!(props.get("model").is_some());
        assert!(props.get("effort").is_some());
        assert!(props.get("mode").is_some());
    }

    #[test]
    fn test_agy_ask_rejects_invalid_args_before_approval() {
        let (dir, state) = make_test_state("agy_invalid_args");

        for (key, bad_val) in [("model", "--bad"), ("effort", "ultra"), ("mode", "yolo")] {
            let mut args = Map::new();
            args.insert("prompt".into(), json!("hello"));
            args.insert(key.into(), json!(bad_val));
            let res = execute_bridge_tool(&state, "agy_ask", &args);
            assert_eq!(res["ok"], json!(false));
            assert!(
                res["error"].as_str().unwrap_or("").contains("INVALID_ARG"),
                "expected INVALID_ARG for {key}={bad_val}, got {:?}",
                res
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_format_agy_approval_detail() {
        assert_eq!(
            format_agy_approval_detail(
                "D:\\DesktopPet",
                "gemini-4-hydrogen-low",
                "high",
                "plan",
                "check status"
            ),
            "[cwd: D:\\DesktopPet, model: gemini-4-hydrogen-low, effort: high, mode: plan] check status"
        );
        assert_eq!(
            format_agy_approval_detail("", "", "", "", "check status"),
            "check status"
        );
    }
}
