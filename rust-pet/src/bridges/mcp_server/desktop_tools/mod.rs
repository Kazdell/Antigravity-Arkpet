//! Desktop-control MCP tools: status/observe/windows/inspect_ui (read), focus_window/open_url (standalone),
//! act/overlay_annotate/session (session-fenced).
//!
//! `desktop_observe` returns rich MCP content (image + text) via the `_mcpContent` key, which
//! `handle_jsonrpc` lifts into `result.content` and `mcp_batch` strips.

use std::sync::Arc;

#[cfg(test)]
use base64::engine::general_purpose::STANDARD as B64;
#[cfg(test)]
use base64::Engine as _;
use serde_json::{json, Map, Value};

use crate::core::desktop_control::gate::{classify_semantic_safety, url_resolves_to_private_ip, Safety};
use crate::core::desktop_control::semantic::{execute_semantic, SystemPlatform};
#[cfg(test)]
use crate::core::desktop_control::{ControlStatus, OverlayShape};
use crate::core::desktop_control::{ControlError, DesktopController, SceneEnvelope, SemanticAction, SessionState};
use crate::platform::desktop_ctl::CaptureRect;
use crate::platform::desktop_ctl::dpi;

use super::McpState;

pub(super) mod observe;
mod parse;
mod reflex_tools;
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


#[cfg(test)]
pub(super) fn execute_desktop_tool(state: &McpState, name: &str, args: &Map<String, Value>, can_write: bool) -> Value {
    let (res, detail, verdict) = execute_desktop_tool_raw(state, name, args, can_write);
    state.record_tool_log(name, &detail, verdict);
    res
}

pub(super) fn execute_desktop_tool_raw(
    state: &McpState,
    name: &str,
    args: &Map<String, Value>,
    can_write: bool,
) -> (Value, String, &'static str) {
    let res = if name == "desktop_sys_health" {
        tool_sys_health(args)
    } else {
        match state.desktop_ctrl() {
        None => err_json("UNAVAILABLE", "Desktop control is not initialised"),
        Some(ctrl) => match name {
            "desktop_status" => json!({ "ok": true, "status": status_json(&ctrl.status()) }),
            "desktop_observe" => tool_observe(&ctrl, args, can_write),
            "desktop_windows" => tool_windows(&ctrl, args),
            "desktop_inspect_ui" => tool_inspect_ui(&ctrl, args),
            "desktop_focus_window" => tool_focus_window(&ctrl, args),
            "desktop_open_url" => tool_open_url(state, &ctrl, args),
            "desktop_act" => tool_act(state, &ctrl, args),
            "desktop_click_and_verify" => tool_click_and_verify(state, &ctrl, args),
            "desktop_wait_for_change" => tool_wait_for_change(&ctrl, args),
            "desktop_start_reflex_session" => reflex_tools::tool_start_reflex_session(state, args),
            "desktop_reflex_status" => reflex_tools::tool_reflex_status(args),
            "desktop_stop_reflex_session" => reflex_tools::tool_stop_reflex_session(args),
            "overlay_annotate" => tool_overlay(&ctrl, args),
            "desktop_session" => tool_session(state, &ctrl, args),
            _ => err_json("UNKNOWN_TOOL", &format!("Unknown tool: {name}")),
        },
        }
    };
    // L5-29: Record "approval_required" verdict instead of false "error" when awaiting user approval.
    let verdict = if res.get("ok") == Some(&Value::Bool(true)) {
        "ok"
    } else if matches!(
        res.get("code").and_then(|v| v.as_str()),
        Some("APPROVAL_PENDING" | "APPROVAL_REQUIRED" | "USER_AWAY_APPROVAL_DEFERRED")
    ) {
        "approval_required"
    } else {
        "error"
    };
    let detail = summarize_desktop_tool(name, args, &res);
    (res, detail, verdict)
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
        "desktop_sys_health" => {
            if let Some(pct) = res.get("ram").and_then(|r| r.get("loadPct")).and_then(|v| v.as_u64()) {
                return format!("ram {pct}%");
            }
            "sys_health".into()
        }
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
        "desktop_click_and_verify" => format!("changed={}", res.get("changed").and_then(|v| v.as_bool()).unwrap_or(false)),
        "desktop_wait_for_change" => format!("changed={}", res.get("changed").and_then(|v| v.as_bool()).unwrap_or(false)),
        "desktop_start_reflex_session" | "desktop_reflex_status" | "desktop_stop_reflex_session" => {
            res.get("sessionId").and_then(|v| v.as_str()).unwrap_or("reflex").to_string()
        }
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

/// L5-26: Non-blocking fail-fast local approval via `ApprovalBroker` — never blocks worker 25s,
/// short-circuits compound/script execution immediately with unified `APPROVAL_REQUIRED` payload.
fn ask_local_approval(state: &McpState, tool: &str, summary: &str, detail: &str, target: &str) -> Result<(), Value> {
    let caller_sid = crate::bridges::mcp_server::workspace_tools::safety::active_session_id_or_ephemeral();
    let res = state.approval_broker.submit_non_blocking(
        &state.cmd_tx,
        &caller_sid,
        tool,
        target,
        "",
        detail,
        summary,
        None,
        None,
    );
    if res.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        return Ok(());
    }
    let approval_id = res.get("approvalId").and_then(|v| v.as_str()).map(str::to_string);
    let err_msg = res
        .get("error")
        .and_then(|v| v.as_str())
        .unwrap_or("Waiting for local user approval on Desktop Pet");
    Err(json!({
        "ok": false,
        "code": "APPROVAL_REQUIRED",
        "pendingApproval": true,
        "approvalId": approval_id,
        "error": err_msg,
        "hint": approval_id
            .as_deref()
            .map(|id| format!("Approve on Desktop Pet, poll api.ws.approvalStatus({{ approvalId: \"{id}\" }}), then retry."))
            .unwrap_or_else(|| "Approve on Desktop Pet, then retry.".into()),
    }))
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
    if let Some(sid) = super::workspace_tools::safety::active_session_id_opt() {
        if !sid.trim().is_empty() {
            state.push_sse_event_targeted(
                "notifications/desktop_state",
                status_json(&ctrl.status()),
                Some(sid.as_str()),
            );
        }
    }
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


fn parse_opt_roi(v: Option<&Value>) -> Option<CaptureRect> {
    let o = v.and_then(|x| x.as_object())?;
    let x = o.get("x").and_then(|v| v.as_i64())? as i32;
    let y = o.get("y").and_then(|v| v.as_i64())? as i32;
    let w = o.get("width").and_then(|v| v.as_u64()).filter(|&n| n > 0)? as u32;
    let h = o.get("height").and_then(|v| v.as_u64()).filter(|&n| n > 0)? as u32;
    Some(CaptureRect::new(x, y, w, h))
}

#[cfg(test)]
pub(super) fn parse_compound_action_for_test(a: &Map<String, Value>) -> Result<crate::core::desktop_control::DesktopAction, String> {
    parse_compound_action(a)
}

#[cfg(test)]
pub(in crate::bridges::mcp_server) fn parse_reflex_rule_for_test(args: &Map<String, Value>) -> Result<crate::core::desktop_control::reflex_engine::ReflexRule, String> {
    reflex_tools::parse_reflex_rule(args)
}

#[cfg(test)]
pub(in crate::bridges::mcp_server) fn parse_wait_spec_for_test(w: Option<&Map<String, Value>>, mon_bounds: CaptureRect, default_hwnd: Option<isize>) -> crate::core::desktop_control::compound::WaitSpec {
    parse_wait_spec(w, mon_bounds, default_hwnd)
}

fn parse_compound_action(a: &Map<String, Value>) -> Result<crate::core::desktop_control::DesktopAction, String> {
    if let Some(kind) = a.get("type").or_else(|| a.get("kind")).and_then(|v| v.as_str()) {
        let mut norm = a.clone();
        match kind {
            "double_click" => {
                norm.insert("type".into(), json!("click"));
                norm.insert("count".into(), json!(2));
                return parse_action(&norm);
            }
            "type_text" => {
                norm.insert("type".into(), json!("text"));
                return parse_action(&norm);
            }
            "hotkey" => {
                norm.insert("type".into(), json!("key"));
                return parse_action(&norm);
            }
            _ => {}
        }
    }
    parse_action(a)
}

fn parse_wait_spec(w: Option<&Map<String, Value>>, mon_bounds: CaptureRect, default_hwnd: Option<isize>) -> crate::core::desktop_control::compound::WaitSpec {
    use crate::core::desktop_control::compound::{UiSelector, WaitSpec, DEFAULT_PIXEL_POLL_MS};
    let kind = w.and_then(|o| o.get("kind")).and_then(|v| v.as_str()).unwrap_or("pixel_change");
    // L5-26: Clamp timeout_ms (50..=15_000) and poll_ms (>= 50ms) to prevent busy-loop CPU starvation.
    let timeout_ms = w
        .and_then(|o| o.get("timeout_ms"))
        .and_then(|v| v.as_u64())
        .unwrap_or(2_000)
        .clamp(50, 15_000);
    if kind == "ui_element" {
        let hwnd = w.and_then(|o| o.get("hwnd")).and_then(|v| v.as_i64()).map(|n| n as isize).or(default_hwnd).unwrap_or(0);
        let selector = UiSelector {
            name: w.and_then(|o| o.get("name")).and_then(|v| v.as_str()).map(str::to_string),
            automation_id: w.and_then(|o| o.get("automation_id")).and_then(|v| v.as_str()).map(str::to_string),
            control_type: w.and_then(|o| o.get("control_type")).and_then(|v| v.as_str()).map(str::to_string),
            max_depth: w.and_then(|o| o.get("max_depth")).and_then(|v| v.as_u64()).map(|n| n as usize),
        };
        return WaitSpec::UiElement { hwnd, selector, timeout_ms };
    }
    let roi = parse_opt_roi(w.and_then(|o| o.get("roi"))).unwrap_or(mon_bounds);
    let min_changed_pct = w
        .and_then(|o| o.get("min_changed_pct"))
        .and_then(|v| v.as_f64())
        .filter(|n| n.is_finite())
        .unwrap_or(0.5)
        .clamp(0.05, 100.0);
    let poll_ms = w
        .and_then(|o| o.get("poll_ms"))
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_PIXEL_POLL_MS)
        .clamp(50, 1_000);
    WaitSpec::PixelChange { roi, min_changed_pct, timeout_ms, poll_ms }
}

fn tool_click_and_verify(state: &McpState, ctrl: &Arc<DesktopController>, args: &Map<String, Value>) -> Value {
    use crate::core::desktop_control::compound::{click_and_verify, VerifySpec};
    use crate::platform::desktop_ctl::wic_jpeg::DEFAULT_JPEG_QUALITY;
    let env = match args.get("envelope").ok_or_else(|| "envelope is required".to_string()).and_then(parse_envelope) {
        Ok(e) => e,
        Err(m) => return err_json("BAD_ARGS", &m),
    };
    let Some(act_obj) = args.get("action").and_then(|v| v.as_object()) else {
        return err_json("BAD_ARGS", "'action' object is required");
    };
    let action = match parse_compound_action(act_obj) {
        Ok(a) => a,
        Err(m) => return err_json("BAD_ARGS", &m),
    };
    let monitors = match dpi::enum_monitors() {
        Ok(m) => m,
        Err(e) => return err_json("CAPTURE_FAILED", &e.to_string()),
    };
    let Some(mon) = dpi::select_monitor(&monitors, Some(&env.monitor_id)) else {
        return err_json("MONITOR_NOT_FOUND", "target monitor not found");
    };
    let wait_spec = parse_wait_spec(args.get("wait").and_then(|v| v.as_object()), mon.bounds, env.expected_hwnd);
    let v_obj = args.get("verify").and_then(|v| v.as_object());
    let verify_spec = VerifySpec {
        include_image: v_obj.and_then(|o| o.get("include_image")).and_then(|v| v.as_bool()).unwrap_or(false),
        jpeg_quality: v_obj.and_then(|o| o.get("quality")).and_then(|v| v.as_u64()).map(|n| n as u8).unwrap_or(DEFAULT_JPEG_QUALITY),
        roi: parse_opt_roi(v_obj.and_then(|o| o.get("roi"))),
    };
    let rem_ms = args.get("remaining_deadline_ms").and_then(|v| v.as_u64());
    let mon_id = env.monitor_id.clone();
    let res = click_and_verify(ctrl, env, mon, action, wait_spec, verify_spec, rem_ms, None);
    push_state(state, ctrl);
    let st_after = ctrl.status();
    let bounds_after = ctrl.last_observed_bounds().unwrap_or(mon.bounds);
    let hwnd_after = ctrl.expected_hwnd();
    let mut out = json!({
        "ok": res.ok,
        "changed": res.changed,
        "elapsedMs": res.elapsed_ms,
        "receiptSeq": res.receipt_seq,
        "uipiNote": res.uipi_note,
        "envelope": envelope_json(&st_after, &mon_id, bounds_after, hwnd_after),
    });
    if let Some(delta) = res.ui_delta { out["uiDelta"] = delta; }
    if let Some(img) = res.snapshot_jpeg_base64 { out["snapshotJpegBase64"] = json!(img); }
    if let Some(err) = res.error { out["error"] = json!(err); }
    out
}

fn tool_wait_for_change(ctrl: &Arc<DesktopController>, args: &Map<String, Value>) -> Value {
    use crate::core::desktop_control::compound::{wait_for_pixel_change, wait_for_ui_element, WaitSpec};
    let monitors = match dpi::enum_monitors() {
        Ok(m) => m,
        Err(e) => return err_json("CAPTURE_FAILED", &e.to_string()),
    };
    let mon_id = args.get("monitor_id").and_then(|v| v.as_str());
    let Some(mon) = dpi::select_monitor(&monitors, mon_id) else {
        return err_json("MONITOR_NOT_FOUND", "target monitor not found");
    };
    let rem_ms = args.get("remaining_deadline_ms").and_then(|v| v.as_u64());
    match parse_wait_spec(Some(args), mon.bounds, ctrl.expected_hwnd()) {
        WaitSpec::PixelChange { roi, min_changed_pct, timeout_ms, poll_ms } => {
            let r = wait_for_pixel_change(ctrl, mon, roi, min_changed_pct, timeout_ms, poll_ms, rem_ms, None);
            json!({
                "ok": r.aborted_reason.is_none(),
                "changed": r.changed,
                "changedPct": (r.changed_pct * 100.0).round() / 100.0,
                "elapsedMs": r.elapsed_ms,
                "abortedReason": r.aborted_reason,
            })
        }
        WaitSpec::UiElement { hwnd, selector, timeout_ms } => {
            let r = wait_for_ui_element(ctrl, hwnd, mon.bounds, &selector, timeout_ms, rem_ms, None);
            let elem = r.element.map(|el| json!({
                "x": el.x, "y": el.y, "name": el.name, "role": el.role,
                "rect": { "x": el.rect.x, "y": el.rect.y, "width": el.rect.width, "height": el.rect.height }
            }));
            let tool_err_kind = if r.aborted_reason.as_deref() == Some("target_missing") {
                Some("target_missing")
            } else if !r.found && r.aborted_reason.is_none() {
                Some("ui_timeout")
            } else {
                None
            };
            let mut out = json!({
                "ok": r.aborted_reason.is_none(),
                "changed": r.found,
                "element": elem,
                "elapsedMs": r.elapsed_ms,
                "abortedReason": r.aborted_reason,
            });
            if let Some(kind) = tool_err_kind {
                out["toolErrKind"] = json!(kind);
            }
            out
        }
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

fn tool_sys_health(args: &Map<String, Value>) -> Value {
    let limit = u64_of(args, "limit").unwrap_or(10).clamp(1, 20) as usize;
    let mut ram = crate::platform::sys::memory::read_ram_snapshot();
    let scan = crate::platform::sys::cleanup::scan_top_process_groups(limit);
    ram.wsl_running = scan.wsl_running;
    ram.wsl_mb = scan.wsl_mb;
    let top_groups: Vec<Value> = scan
        .groups
        .iter()
        .map(|g| {
            json!({
                "exeName": g.exe_name,
                "count": g.count,
                "workingSetMb": g.working_set_mb,
                "privateMb": g.private_mb,
                "userKillable": g.user_killable,
            })
        })
        .collect();
    let startup_entries = crate::platform::sys::cleanup::list_hkcu_startup_entries();
    json!({
        "ok": true,
        "ram": ram,
        "topGroups": top_groups,
        "startupEntries": startup_entries,
        "wslRunning": scan.wsl_running,
        "wslMb": scan.wsl_mb,
        "note": "Read-only snapshot; RAM flush, process termination, and startup toggles require local user action in Desktop Pet Studio or Tray."
    })
}

