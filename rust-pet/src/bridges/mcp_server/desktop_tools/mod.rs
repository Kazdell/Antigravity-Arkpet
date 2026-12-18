//! Desktop-control MCP tools: status/observe/windows/inspect_ui (read), focus_window/open_url (standalone),
//! act/overlay_annotate/session (session-fenced).
//!
//! `desktop_observe` returns rich MCP content (image + text) via the `_mcpContent` key, which
//! `handle_jsonrpc` lifts into `result.content` and `mcp_batch` strips.

use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde_json::{json, Map, Value};

use crate::core::assistant::{new_id, now_epoch_f64};
use crate::core::desktop_control::gate::{classify_semantic_safety, url_resolves_to_private_ip, Safety};
use crate::core::desktop_control::semantic::{execute_semantic, SystemPlatform};
use crate::core::desktop_control::{
    ControlError, ControlStatus, DesktopAction, DesktopController, OverlayShape, SceneEnvelope, SemanticAction,
    SessionState,
};
use crate::platform::desktop_ctl::{capture, dpi, uia, windows, CaptureRect, MonitorInfo, MouseBtn, WindowInfo};

use super::tools::McpPetCommand;
use super::McpState;

mod schema;
#[cfg(test)]
mod tests;

pub(super) use self::schema::desktop_tools_schema;
use self::schema::{MAX_SHAPES, MAX_TEXT_CHARS, MAX_UI_ELEMENTS};
const STANDALONE_APPROVAL_SECS: u64 = 25;
const MAX_WINDOWS_IN_OBSERVE: usize = 12;
const MAX_CAPTURE_WIDTH: u64 = 1920;
const MAX_CAPTURE_HEIGHT: u64 = 1080;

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
                return format!("sem:{kind}");
            }
            String::new()
        }
        _ => String::new(),
    }
}

fn err_json(code: &str, msg: &str) -> Value {
    json!({ "ok": false, "code": code, "error": msg })
}

fn ctl_err(e: &ControlError) -> Value {
    json!({ "ok": false, "code": e.code(), "error": e.to_string() })
}

fn state_name(s: SessionState) -> String {
    format!("{s:?}").to_lowercase()
}

fn status_json(st: &ControlStatus) -> Value {
    json!({
        "state": state_name(st.state),
        "pauseReason": st.pause_reason,
        "remoteEnabled": st.remote_enabled,
        "sessionId": (!st.session_id.is_empty()).then(|| st.session_id.clone()),
        "generationId": st.generation_id,
        "sceneRevision": st.scene_revision,
        "observationId": st.observation_id,
        "lastSeq": st.last_seq,
        "actionsDone": st.actions_done,
    })
}

fn rect_json(r: CaptureRect) -> Value {
    json!({ "x": r.x, "y": r.y, "width": r.width, "height": r.height })
}

fn window_json(w: &WindowInfo, mon: CaptureRect) -> Value {
    json!({
        "hwnd": w.hwnd, "pid": w.pid, "exe": w.exe, "title": w.title,
        "bounds": rect_json(w.bounds), "norm": windows::rect_to_norm(mon, w.bounds),
        "isBrowser": w.is_browser, "isGemini": w.is_gemini
    })
}

fn envelope_json(st: &ControlStatus, monitor_id: &str, bounds: CaptureRect, hwnd: Option<isize>) -> Value {
    json!({
        "sessionId": st.session_id,
        "generationId": st.generation_id,
        "observationId": st.observation_id,
        "sceneRevision": st.scene_revision,
        "seq": st.last_seq + 1,
        "monitorId": monitor_id,
        "monitorBounds": rect_json(bounds),
        "expectedHwnd": hwnd,
    })
}

fn monitor_json(m: &MonitorInfo) -> Value {
    json!({ "id": m.id, "bounds": rect_json(m.bounds), "scaleFactor": m.scale_factor, "primary": m.primary })
}

/// Builds `{ ok, ..meta, _mcpContent: [image, text] }`.
fn with_rich_content(meta: Value, png: &[u8]) -> Value {
    let text = serde_json::to_string_pretty(&meta).unwrap_or_else(|_| "{}".into());
    let mut out = meta;
    out["_mcpContent"] = json!([
        { "type": "image", "data": B64.encode(png), "mimeType": "image/png" },
        { "type": "text", "text": text }
    ]);
    out
}

/// Restores overlay visibility on every exit path (including panics).
struct OverlayHiddenGuard<'a>(&'a DesktopController);

impl<'a> OverlayHiddenGuard<'a> {
    fn new(ctrl: &'a DesktopController) -> Self {
        ctrl.set_overlay_hidden_for_capture(true);
        Self(ctrl)
    }
}

impl Drop for OverlayHiddenGuard<'_> {
    fn drop(&mut self) {
        self.0.set_overlay_hidden_for_capture(false);
    }
}

fn require_remote(ctrl: &DesktopController) -> Result<(), Value> {
    if ctrl.status().remote_enabled {
        Ok(())
    } else {
        Err(ctl_err(&ControlError::RemoteDisabled))
    }
}

fn bool_arg(args: &Map<String, Value>, k: &str, default: bool) -> bool {
    args.get(k).and_then(|v| v.as_bool()).unwrap_or(default)
}

fn pick_monitor(monitor_id: Option<&str>) -> Result<MonitorInfo, Value> {
    let monitors = dpi::enum_monitors().map_err(|e| err_json("CAPTURE_FAILED", &e.to_string()))?;
    dpi::select_monitor(&monitors, monitor_id)
        .cloned()
        .ok_or_else(|| err_json("CAPTURE_FAILED", "monitor not found"))
}

/// Resets Ready|Stopped and begins a fresh session (needs remote control).
fn start_session(ctrl: &DesktopController) -> Result<(), ControlError> {
    let st = ctrl.status();
    if !st.remote_enabled {
        return Err(ControlError::RemoteDisabled);
    }
    match st.state {
        SessionState::Ready => Ok(()),
        SessionState::Stopped => ctrl.reset(),
        other => Err(ControlError::BadState(other)),
    }
    .and_then(|()| ctrl.begin_session(&new_id("desk"), st.generation_id + 1))
}

fn observe_note(st: &ControlStatus, can_write: bool) -> Option<String> {
    match st.state {
        SessionState::Paused => Some(format!(
            "Session paused (reason: {}). Ask the user to resume, or call desktop_session {{op:'resume'}} (needs local approval).",
            st.pause_reason.as_deref().unwrap_or("unknown")
        )),
        SessionState::Ready | SessionState::Stopped => Some(
            "No active session: screenshot only. Pass auto_start:true or call desktop_session {op:'start'} before desktop_act.".into(),
        ),
        SessionState::Reviewing => Some("A pending action awaits local user approval.".into()),
        SessionState::Running if !can_write => {
            Some("Read-only scope: no envelope issued. desktop_act needs pet:write.".into())
        }
        SessionState::Running => None,
    }
}

/// Shared observe flow. `Err` carries a ready-to-return error JSON.
fn observe_flow(ctrl: &Arc<DesktopController>, args: &Map<String, Value>, can_write: bool) -> Result<Value, Value> {
    require_remote(ctrl)?;
    if bool_arg(args, "auto_start", false) {
        if !can_write {
            return Err(err_json("ACCESS_DENIED", "auto_start requires pet:write"));
        }
        let s = ctrl.status().state;
        if matches!(s, SessionState::Ready | SessionState::Stopped) {
            start_session(ctrl).map_err(|e| ctl_err(&e))?;
        }
    }
    let monitor_id = args.get("monitor_id").and_then(|v| v.as_str());
    let max_size = args.get("max_size").and_then(|v| v.as_array()).and_then(|a| {
        let w = a.first()?.as_u64()?.clamp(1, MAX_CAPTURE_WIDTH) as u32;
        let h = a.get(1)?.as_u64()?.clamp(1, MAX_CAPTURE_HEIGHT) as u32;
        Some([w, h])
    });
    let include_image = bool_arg(args, "include_image", true);
    let include_windows = bool_arg(args, "include_windows", true);

    let (png, dims, monitor, active) = if include_image {
        let (captured, active) = {
            let _hidden = OverlayHiddenGuard::new(ctrl);
            (capture::capture_monitor_png(monitor_id, max_size), windows::active_window_info())
        };
        let (png, w, h, mon) = captured.map_err(|e| err_json("CAPTURE_FAILED", &e.to_string()))?;
        (Some(png), Some((w, h)), mon, active)
    } else {
        (None, None, pick_monitor(monitor_id)?, windows::active_window_info())
    };

    let hwnd = active.as_ref().map(|w| w.hwnd);
    let mut st = ctrl.status();
    if st.state == SessionState::Running && can_write {
        ctrl.advance_scene_ctx(st.scene_revision + 1, st.observation_id.unwrap_or(0) + 1, monitor.bounds, hwnd);
        st = ctrl.status();
    }
    let mut mon_json = monitor_json(&monitor);
    if let Some((w, h)) = dims {
        mon_json["imageWidth"] = json!(w);
        mon_json["imageHeight"] = json!(h);
    }
    let mut meta = json!({
        "ok": true,
        "remoteEnabled": st.remote_enabled,
        "state": state_name(st.state),
        "pauseReason": st.pause_reason,
        "sessionId": (!st.session_id.is_empty()).then(|| st.session_id.clone()),
        "monitor": mon_json,
        "activeWindow": active.as_ref().map(|w| window_json(w, monitor.bounds)),
    });
    if st.state == SessionState::Running && can_write {
        meta["envelope"] = envelope_json(&st, &monitor.id, monitor.bounds, hwnd);
    }
    if include_windows {
        let list: Vec<Value> = windows::list_visible_windows(MAX_WINDOWS_IN_OBSERVE)
            .iter()
            .map(|w| window_json(w, monitor.bounds))
            .collect();
        meta["windows"] = Value::Array(list);
    }
    if let Some(note) = observe_note(&st, can_write) {
        meta["note"] = json!(note);
    }
    Ok(match png {
        Some(p) => with_rich_content(meta, &p),
        None => meta,
    })
}

fn tool_observe(ctrl: &Arc<DesktopController>, args: &Map<String, Value>, can_write: bool) -> Value {
    observe_flow(ctrl, args, can_write).unwrap_or_else(|e| e)
}

fn tool_windows(ctrl: &Arc<DesktopController>, args: &Map<String, Value>) -> Value {
    if let Err(e) = require_remote(ctrl) {
        return e;
    }
    let limit = u64_of(args, "limit").unwrap_or(20).clamp(1, 50) as usize;
    let query = args.get("query").and_then(|v| v.as_str()).map(|q| q.trim().to_lowercase()).filter(|q| !q.is_empty());
    let monitor = match pick_monitor(None) {
        Ok(m) => m,
        Err(e) => return e,
    };
    let list: Vec<Value> = windows::list_visible_windows(100)
        .iter()
        .filter(|w| {
            query
                .as_deref()
                .is_none_or(|q| w.title.to_lowercase().contains(q) || w.exe.to_lowercase().contains(q))
        })
        .take(limit)
        .map(|w| window_json(w, monitor.bounds))
        .collect();
    json!({
        "ok": true,
        "activeWindow": windows::active_window_info().map(|w| window_json(&w, monitor.bounds)),
        "monitor": monitor_json(&monitor),
        "windows": list,
    })
}

fn tool_inspect_ui(ctrl: &Arc<DesktopController>, args: &Map<String, Value>) -> Value {
    if let Err(e) = require_remote(ctrl) {
        return e;
    }
    let max = u64_of(args, "max_elements").unwrap_or(50).clamp(1, MAX_UI_ELEMENTS as u64) as usize;
    let target = match args.get("hwnd").and_then(|v| v.as_i64()) {
        Some(h) => windows::list_visible_windows(200).into_iter().find(|w| w.hwnd == h as isize),
        None => windows::active_window_info(),
    };
    let Some(win) = target else {
        return err_json("NOT_FOUND", "window not found");
    };
    let monitors = dpi::enum_monitors().unwrap_or_default();
    let (cx, cy) = (win.bounds.x + (win.bounds.width / 2) as i32, win.bounds.y + (win.bounds.height / 2) as i32);
    let contains = |m: &&MonitorInfo| {
        let b = m.bounds;
        cx >= b.x && cy >= b.y && cx < b.x + b.width as i32 && cy < b.y + b.height as i32
    };
    let Some(monitor) = monitors.iter().find(contains).or_else(|| monitors.iter().find(|m| m.primary)).cloned() else {
        return err_json("CAPTURE_FAILED", "monitor not found");
    };
    let elements: Vec<Value> = uia::inspect_window_ui(win.hwnd, monitor.bounds, max)
        .into_iter()
        .map(|e| {
            json!({
                "role": e.role, "name": e.name, "bounds": rect_json(e.bounds),
                "center": { "x": e.center_x, "y": e.center_y }
            })
        })
        .collect();
    json!({
        "ok": true,
        "window": window_json(&win, monitor.bounds),
        "monitor": monitor_json(&monitor),
        "count": elements.len(),
        "elements": elements,
        "note": "center x/y are normalized 0..1 on `monitor`; pass them to desktop_act after desktop_observe on the same monitor.",
    })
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

fn approval_pending_json(error: &str, pause_reason: Option<String>) -> Value {
    json!({
        "ok": false,
        "code": "APPROVAL_PENDING",
        "pendingApproval": true,
        "pauseReason": pause_reason,
        "error": error,
        "hint": "Waiting for the user to click Allow on the Desktop Pet approval card (or Resume in tray/Studio). Poll desktop_status, then retry.",
    })
}

fn u64_of(o: &Map<String, Value>, k: &str) -> Option<u64> {
    o.get(k).and_then(|v| v.as_u64())
}

fn f64_of(o: &Map<String, Value>, k: &str) -> Result<f64, String> {
    o.get(k).and_then(|v| v.as_f64()).ok_or_else(|| format!("'{k}' must be a number"))
}

fn str_of<'a>(o: &'a Map<String, Value>, k: &str) -> Result<&'a str, String> {
    o.get(k).and_then(|v| v.as_str()).ok_or_else(|| format!("'{k}' must be a string"))
}

fn parse_envelope(v: &Value) -> Result<SceneEnvelope, String> {
    let o = v.as_object().ok_or("envelope must be an object")?;
    // Bounds/hwnd from the client are advisory only: the controller overrides them from its last observation.
    let bi = |k: &str| o.get("monitorBounds").and_then(|b| b.get(k)).and_then(|v| v.as_i64()).unwrap_or(0);
    let bounds = CaptureRect::new(bi("x") as i32, bi("y") as i32, bi("width").max(0) as u32, bi("height").max(0) as u32);
    Ok(SceneEnvelope {
        session_id: str_of(o, "sessionId")?.to_string(),
        generation_id: u64_of(o, "generationId").ok_or("envelope.generationId missing")?,
        observation_id: u64_of(o, "observationId"),
        scene_revision: u64_of(o, "sceneRevision").ok_or("envelope.sceneRevision missing")?,
        seq: u64_of(o, "seq").ok_or("envelope.seq missing")?,
        monitor_id: o.get("monitorId").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        monitor_bounds: bounds,
        expected_hwnd: o.get("expectedHwnd").and_then(|v| v.as_i64()).map(|h| h as isize),
    })
}

const MAX_LABEL_CHARS: usize = 80;

fn clip_label(s: &str) -> String {
    s.chars().take(MAX_LABEL_CHARS).collect()
}

fn parse_action(o: &Map<String, Value>) -> Result<DesktopAction, String> {
    Ok(match str_of(o, "type")? {
        "move" => DesktopAction::Move { x: f64_of(o, "x")?, y: f64_of(o, "y")? },
        "click" => {
            let button = match o.get("button").and_then(|v| v.as_str()).unwrap_or("left") {
                "left" => MouseBtn::Left,
                "right" => MouseBtn::Right,
                "middle" => MouseBtn::Middle,
                other => return Err(format!("unknown button '{other}'")),
            };
            let count = u64_of(o, "count").unwrap_or(1).clamp(1, 3) as u8;
            DesktopAction::Click { x: f64_of(o, "x")?, y: f64_of(o, "y")?, button, count }
        }
        "drag" => DesktopAction::Drag {
            from_x: f64_of(o, "fromX")?,
            from_y: f64_of(o, "fromY")?,
            to_x: f64_of(o, "toX")?,
            to_y: f64_of(o, "toY")?,
        },
        "scroll" => DesktopAction::Scroll {
            x: f64_of(o, "x")?,
            y: f64_of(o, "y")?,
            delta: o.get("delta").and_then(|v| v.as_i64()).ok_or("'delta' must be an integer")?.clamp(-10_000, 10_000) as i32,
        },
        "key" => {
            let chord: Vec<String> = o
                .get("chord")
                .and_then(|v| v.as_array())
                .ok_or("'chord' must be an array of strings")?
                .iter()
                .filter_map(|k| k.as_str().map(str::to_string))
                .collect();
            if chord.is_empty() {
                return Err("'chord' must not be empty".into());
            }
            DesktopAction::Key { chord }
        }
        "text" => {
            let text = str_of(o, "text")?;
            if text.chars().count() > MAX_TEXT_CHARS {
                return Err(format!("'text' exceeds {MAX_TEXT_CHARS} chars"));
            }
            DesktopAction::Text { text: text.to_string() }
        }
        "wait" => DesktopAction::Wait { ms: u64_of(o, "ms").ok_or("'ms' must be an integer")?.min(5_000) },
        other => return Err(format!("unknown action type '{other}'")),
    })
}

fn parse_semantic(o: &Map<String, Value>) -> Result<SemanticAction, String> {
    Ok(match str_of(o, "type")? {
        "open_url" => SemanticAction::OpenUrl { url: str_of(o, "url")?.to_string() },
        "focus_window" => SemanticAction::FocusWindow { query: str_of(o, "query")?.to_string() },
        "clipboard_paste" => SemanticAction::ClipboardPaste {
            text: o.get("text").and_then(|v| v.as_str()).map(str::to_string),
            press_enter: o.get("pressEnter").and_then(|v| v.as_bool()).unwrap_or(false),
        },
        other => return Err(format!("unknown semantic type '{other}'")),
    })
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
        Ok(r) => json!({
            "ok": true,
            "receipt": { "seq": r.seq, "detail": r.detail, "state": state_name(r.state) }
        }),
        Err(e) => ctl_err(&e),
    }
}

fn parse_shape(v: &Value) -> Result<OverlayShape, String> {
    let o = v.as_object().ok_or("each shape must be an object")?;
    let label = || clip_label(o.get("label").and_then(|l| l.as_str()).unwrap_or(""));
    Ok(match str_of(o, "type")? {
        "box" => OverlayShape::Box { x: f64_of(o, "x")?, y: f64_of(o, "y")?, w: f64_of(o, "w")?, h: f64_of(o, "h")?, label: label() },
        "circle" => OverlayShape::Circle { x: f64_of(o, "x")?, y: f64_of(o, "y")?, radius_px: f64_of(o, "radiusPx")?, label: label() },
        "arrow" => OverlayShape::Arrow {
            from_x: f64_of(o, "fromX")?,
            from_y: f64_of(o, "fromY")?,
            to_x: f64_of(o, "toX")?,
            to_y: f64_of(o, "toY")?,
        },
        "label" => OverlayShape::Label { x: f64_of(o, "x")?, y: f64_of(o, "y")?, text: clip_label(str_of(o, "text")?) },
        other => return Err(format!("unknown shape type '{other}'")),
    })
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
    let shapes: Result<Vec<OverlayShape>, String> = raw.iter().map(parse_shape).collect();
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
            for k in ["monitor_id", "max_size"] {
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

