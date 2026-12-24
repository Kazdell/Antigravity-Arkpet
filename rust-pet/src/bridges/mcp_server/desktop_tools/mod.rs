//! Desktop-control MCP tools: status/observe/windows/inspect_ui (read), focus_window/open_url (standalone),
//! act/overlay_annotate/session (session-fenced).
//!
//! `desktop_observe` returns rich MCP content (image + text) via the `_mcpContent` key, which
//! `handle_jsonrpc` lifts into `result.content` and `mcp_batch` strips.

use std::sync::Arc;
use std::time::Duration;

#[cfg(test)]
use base64::engine::general_purpose::STANDARD as B64;
#[cfg(test)]
use base64::Engine as _;
use serde_json::{json, Map, Value};

use crate::core::assistant::{new_id, now_epoch_f64};
use crate::core::desktop_control::gate::{classify_semantic_safety, url_resolves_to_private_ip, Safety};
use crate::core::desktop_control::semantic::{execute_semantic, SystemPlatform};
#[cfg(test)]
use crate::core::desktop_control::{ControlStatus, OverlayShape};
use crate::core::desktop_control::{ControlError, DesktopController, SceneEnvelope, SemanticAction, SessionState};
#[cfg(test)]
use crate::platform::desktop_ctl::CaptureRect;
use crate::platform::desktop_ctl::dpi;

use super::tools::McpPetCommand;
use super::McpState;

mod observe;
mod parse;
mod schema;
#[cfg(test)]
mod tests;

use self::observe::{observe_flow, require_remote, start_session, tool_inspect_ui, tool_observe, tool_windows};
#[cfg(test)]
use self::observe::observe_note;
use self::parse::{
    approval_pending_json, bool_arg, ctl_err, envelope_json, err_json, parse_action, parse_envelope,
    parse_semantic, parse_shape, state_name, status_json, str_of, u64_of,
};
#[cfg(test)]
use self::parse::with_rich_content;
pub(super) use self::schema::desktop_tools_schema;
use self::schema::MAX_SHAPES;

const STANDALONE_APPROVAL_SECS: u64 = 25;

pub(super) fn execute_desktop_tool(state: &McpState, name: &str, args: &Map<String, Value>, can_write: bool) -> Value {
    let res = match state.desktop_ctrl() {
        None => err_json("UNAVAILABLE", "Desktop control is not initialised"),
        Some(ctrl) => match name {
            "desktop_status" => json!({ "ok": true, "status": status_json(&ctrl.status()) }),
            "desktop_observe" => tool_observe(&ctrl, args, can_write),
            "desktop_windows" => tool_windows(&ctrl, args),
            "desktop_inspect_ui" => tool_inspect_ui(&ctrl, args),
            "desktop_focus_window" => tool_focus_window(&ctrl, args),
            "desktop_open_url" => tool_open_url(state, &ctrl, args),
            "desktop_act" => tool_act(state, &ctrl, args),
            "overlay_annotate" => tool_overlay(&ctrl, args),
            "desktop_session" => tool_session(state, &ctrl, args),
            _ => err_json("UNKNOWN_TOOL", &format!("Unknown tool: {name}")),
        },
    };
    let verdict = if res.get("ok") == Some(&Value::Bool(true)) { "ok" } else { "error" };
    let detail = summarize_desktop_tool(name, args, &res);
    state.record_tool_log(name, &detail, verdict);
    res
}

fn summarize_desktop_tool(name: &str, args: &Map<String, Value>, res: &Value) -> String {
    let trunc = |s: &str, max: usize| -> String {
        let mut out: String = s.chars().take(max).collect();
        if s.chars().count() > max {
            out.push_str("...");
        }
        out
    };
    match name {
        "desktop_observe" => {
            if let Some(m) = res.get("monitor") {
                if let (Some(w), Some(h)) = (m.get("imageWidth").and_then(|v| v.as_u64()), m.get("imageHeight").and_then(|v| v.as_u64())) {
                    return format!("{w}x{h}");
                }
            }
            "metadata".into()
        }
        "desktop_inspect_ui" => args
            .get("query")
            .and_then(|v| v.as_str())
            .map(|q| format!("find \"{}\"", trunc(q, 32)))
            .unwrap_or_default(),
        "desktop_focus_window" => args
            .get("query")
            .and_then(|v| v.as_str())
            .map(|q| format!("focus \"{}\"", trunc(q, 32)))
            .unwrap_or_default(),
        "desktop_open_url" => args
            .get("url")
            .and_then(|v| v.as_str())
            .map(|u| trunc(u, 48))
            .unwrap_or_default(),
        "desktop_session" => args
            .get("op")
            .and_then(|v| v.as_str())
            .map(|op| format!("session:{op}"))
            .unwrap_or_default(),
        "overlay_annotate" => args
            .get("shapes")
            .and_then(|v| v.as_array())
            .map(|a| if a.is_empty() { "clear".into() } else { format!("{} shapes", a.len()) })
            .unwrap_or_default(),
        "desktop_act" => {
            if let Some(a) = args.get("action").and_then(|v| v.as_object()) {
                let kind = a.get("type").and_then(|v| v.as_str()).unwrap_or("act");
                return match kind {
                    "click" | "move" | "scroll" => {
                        let x = a.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                        let y = a.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                        format!("{kind} ({x:.2},{y:.2})")
                    }
                    "drag" => {
                        let x0 = a.get("fromX").and_then(|v| v.as_f64()).unwrap_or(0.0);
                        let y0 = a.get("fromY").and_then(|v| v.as_f64()).unwrap_or(0.0);
                        let x1 = a.get("toX").and_then(|v| v.as_f64()).unwrap_or(0.0);
                        let y1 = a.get("toY").and_then(|v| v.as_f64()).unwrap_or(0.0);
                        format!("drag ({x0:.2},{y0:.2})->({x1:.2},{y1:.2})")
                    }
                    "key" => a
                        .get("chord")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            let keys: Vec<&str> = arr.iter().filter_map(|k| k.as_str()).collect();
                            format!("key {}", keys.join("+"))
                        })
                        .unwrap_or_else(|| "key".into()),
                    "text" => {
                        let n = a.get("text").and_then(|v| v.as_str()).map(|s| s.chars().count()).unwrap_or(0);
                        format!("text ({n} chars)")
                    }
                    _ => kind.into(),
                };
            }
            if let Some(s) = args.get("semantic").and_then(|v| v.as_object()) {
                let kind = s.get("type").and_then(|v| v.as_str()).unwrap_or("semantic");
                return match kind {
                    "click_ui" | "wait_ui" | "fill_ui" => {
                        let q = s.get("query").and_then(|v| v.as_str()).unwrap_or("");
                        if q.is_empty() {
                            format!("sem:{kind}")
                        } else {
                            format!("sem:{kind} \"{}\"", trunc(q, 24))
                        }
                    }
                    _ => format!("sem:{kind}"),
                };
            }
            String::new()
        }
        _ => String::new(),
    }
}

fn tool_focus_window(ctrl: &Arc<DesktopController>, args: &Map<String, Value>) -> Value {
    if let Err(e) = require_remote(ctrl) {
        return e;
    }
    let query = match str_of(args, "query") {
        Ok(q) => q.to_string(),
        Err(m) => return err_json("BAD_ARGS", &m),
    };
    run_standalone_semantic(SemanticAction::FocusWindow { query })
}

fn run_standalone_semantic(action: SemanticAction) -> Value {
    match execute_semantic(&mut SystemPlatform, &action) {
        Ok(detail) => json!({ "ok": true, "detail": detail }),
        Err(e) => ctl_err(&e),
    }
}

/// Asks the local user (Pet approval card) and waits up to `STANDALONE_APPROVAL_SECS`.
fn ask_local_approval(state: &McpState, tool: &str, summary: &str, detail: &str, target: &str) -> Result<(), Value> {
    let (reply_tx, reply_rx) = std::sync::mpsc::channel::<String>();
    let now = now_epoch_f64();
    let payload = json!({
        "id": new_id("mcp_appr"), "tool": tool, "target": target, "detail": detail, "summary": summary,
        "kind": "risky", "source": "mcp", "forcePrompt": true,
        "createdAt": now * 1000.0,
        "expiresAt": (now + STANDALONE_APPROVAL_SECS as f64) * 1000.0,
    });
    if state.cmd_tx.send(McpPetCommand::RequestApproval { payload, reply_tx }).is_err() {
        return Err(err_json("APPROVAL_DENIED", "Approval channel unavailable"));
    }
    match reply_rx.recv_timeout(Duration::from_secs(STANDALONE_APPROVAL_SECS)) {
        Ok(d) if d == "allow" || d == "allow_always" || d == "allow_folder" => Ok(()),
        Ok(_) => Err(err_json("APPROVAL_DENIED", "user denied the request")),
        Err(_) => Err(approval_pending_json("approval timed out; waiting for local approval on Desktop Pet", None)),
    }
}

fn tool_open_url(state: &McpState, ctrl: &Arc<DesktopController>, args: &Map<String, Value>) -> Value {
    if let Err(e) = require_remote(ctrl) {
        return e;
    }
    let url = match str_of(args, "url") {
        Ok(u) => u.to_string(),
        Err(m) => return err_json("BAD_ARGS", &m),
    };
    let action = SemanticAction::OpenUrl { url: url.clone() };
    match classify_semantic_safety(&action) {
        Safety::Block(m) => return err_json("BLOCKED", &m),
        Safety::RequireApproval { summary, detail, target } => {
            if let Err(e) = ask_local_approval(state, "desktop_open_url", &summary, &detail, &target) {
                return e;
            }
        }
        Safety::Allow if url_resolves_to_private_ip(&url) => {
            if let Err(e) = ask_local_approval(
                state,
                "desktop_open_url",
                "Open local/private-network URL (DNS resolved)",
                &url,
                "browser",
            ) {
                return e;
            }
        }
        Safety::Allow => {}
    }
    run_standalone_semantic(action)
}

fn push_state(state: &McpState, ctrl: &DesktopController) {
    state.push_sse_event("notifications/desktop_state", status_json(&ctrl.status()));
}

fn tool_act(state: &McpState, ctrl: &Arc<DesktopController>, args: &Map<String, Value>) -> Value {
    let env = match args.get("envelope").ok_or_else(|| "envelope is required".to_string()).and_then(parse_envelope) {
        Ok(e) => e,
        Err(m) => return err_json("BAD_ARGS", &m),
    };
    let action = args.get("action").and_then(|v| v.as_object());
    let semantic = args.get("semantic").and_then(|v| v.as_object());
    if action.is_some() == semantic.is_some() {
        return err_json("BAD_ARGS", "Provide exactly one of 'action' or 'semantic'");
    }
    let st = ctrl.status();
    if !st.remote_enabled {
        return ctl_err(&ControlError::RemoteDisabled);
    }
    if env.observation_id.is_none() || env.observation_id != st.observation_id {
        return ctl_err(&ControlError::StaleScene("observationId missing or not the latest observation".into()));
    }
    let mon_id = env.monitor_id.clone();
    let mon_bounds = env.monitor_bounds;
    let result = match (action, semantic) {
        (Some(a), _) => match parse_action(a) {
            Ok(act) => ctrl.execute(env, act),
            Err(m) => return err_json("BAD_ARGS", &m),
        },
        (_, Some(s)) => match parse_semantic(s) {
            Ok(act) => {
                if let SemanticAction::OpenUrl { ref url } = act {
                    if matches!(classify_semantic_safety(&act), Safety::Allow) && url_resolves_to_private_ip(url) {
                        if let Err(e) = ask_local_approval(
                            state,
                            "desktop_act",
                            "Open local/private-network URL (DNS resolved)",
                            url,
                            "browser",
                        ) {
                            return e;
                        }
                    }
                }
                ctrl.execute_semantic(env, act)
            }
            Err(m) => return err_json("BAD_ARGS", &m),
        },
        _ => unreachable!("exactly one of action/semantic is present"),
    };
    push_state(state, ctrl);
    match result {
        Ok(r) => {
            let st_after = ctrl.status();
            let bounds_after = ctrl.last_observed_bounds().unwrap_or(mon_bounds);
            let hwnd_after = ctrl.expected_hwnd();
            json!({
                "ok": true,
                "receipt": { "seq": r.seq, "detail": r.detail, "state": state_name(r.state) },
                "envelope": envelope_json(&st_after, &mon_id, bounds_after, hwnd_after),
            })
        }
        Err(e) => ctl_err(&e),
    }
}

fn implicit_envelope(ctrl: &DesktopController, monitor_id: Option<&str>) -> Result<SceneEnvelope, String> {
    let monitors = dpi::enum_monitors().map_err(|e| e.to_string())?;
    let mon = dpi::select_monitor(&monitors, monitor_id).ok_or("monitor not found")?;
    let st = ctrl.status();
    Ok(SceneEnvelope {
        session_id: st.session_id,
        generation_id: st.generation_id,
        observation_id: st.observation_id,
        scene_revision: st.scene_revision,
        seq: st.last_seq,
        monitor_id: mon.id.clone(),
        monitor_bounds: mon.bounds,
        expected_hwnd: None,
    })
}

fn tool_overlay(ctrl: &Arc<DesktopController>, args: &Map<String, Value>) -> Value {
    let Some(raw) = args.get("shapes").and_then(|v| v.as_array()) else {
        return err_json("BAD_ARGS", "'shapes' must be an array");
    };
    if raw.is_empty() {
        ctrl.clear_overlay();
        return json!({ "ok": true, "cleared": true });
    }
    if raw.len() > MAX_SHAPES {
        return err_json("BAD_ARGS", &format!("at most {MAX_SHAPES} shapes"));
    }
    let shapes: Result<Vec<_>, String> = raw.iter().map(parse_shape).collect();
    let shapes = match shapes {
        Ok(s) => s,
        Err(m) => return err_json("BAD_ARGS", &m),
    };
    let st = ctrl.status();
    if !st.remote_enabled {
        return ctl_err(&ControlError::RemoteDisabled);
    }
    if st.state != SessionState::Running {
        return ctl_err(&ControlError::BadState(st.state));
    }
    let env = match args.get("envelope") {
        Some(e) => parse_envelope(e),
        None => implicit_envelope(ctrl, args.get("monitor_id").and_then(|v| v.as_str())),
    };
    let env = match env {
        Ok(e) => e,
        Err(m) => return err_json("BAD_ARGS", &m),
    };
    let ttl = u64_of(args, "ttl_ms").unwrap_or(4500).clamp(100, 60_000);
    match ctrl.show_overlay(&env, &shapes, ttl) {
        Ok(()) => json!({ "ok": true, "shapes": shapes.len(), "ttlMs": ttl }),
        Err(e) => ctl_err(&e),
    }
}

fn tool_session(state: &McpState, ctrl: &Arc<DesktopController>, args: &Map<String, Value>) -> Value {
    let op = args.get("op").and_then(|v| v.as_str()).unwrap_or("");
    let result = match op {
        "status" => return json!({ "ok": true, "status": status_json(&ctrl.status()) }),
        // Takeover pauses are only lifted after local user approval; Stopped is never resumable remotely.
        "resume" => ctrl.resume_with_approval(),
        "start" => start_session(ctrl),
        "stop" => ctrl.stop(),
        _ => return err_json("BAD_ARGS", "op must be start|resume|stop|status"),
    };
    push_state(state, ctrl);
    match result {
        Ok(()) if op == "start" && bool_arg(args, "observe", false) => {
            let mut obs_args = Map::new();
            for k in ["monitor_id", "max_size", "include_image", "include_windows"] {
                if let Some(v) = args.get(k) {
                    obs_args.insert(k.into(), v.clone());
                }
            }
            match observe_flow(ctrl, &obs_args, true) {
                Ok(mut meta) => {
                    meta["status"] = status_json(&ctrl.status());
                    let mut shown = meta.clone();
                    if let Some(o) = shown.as_object_mut() {
                        o.remove("_mcpContent");
                    }
                    let text = serde_json::to_string_pretty(&shown).unwrap_or_default();
                    if let Some(item) = meta.get_mut("_mcpContent").and_then(|c| c.get_mut(1)) {
                        item["text"] = json!(text);
                    }
                    meta
                }
                Err(mut e) => {
                    e["status"] = status_json(&ctrl.status());
                    e["note"] = json!("session started but observe failed; call desktop_observe");
                    e
                }
            }
        }
        Ok(()) => json!({ "ok": true, "status": status_json(&ctrl.status()) }),
        Err(ControlError::ApprovalDenied(m)) if m.contains("APPROVAL_PENDING") => {
            approval_pending_json(&m, ctrl.status().pause_reason)
        }
        Err(e) => ctl_err(&e),
    }
}

