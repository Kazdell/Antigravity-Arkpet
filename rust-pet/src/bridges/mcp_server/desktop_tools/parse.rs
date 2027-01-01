//! JSON argument helpers, response formatters, and payload parsers for desktop-control MCP tools.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde_json::{json, Map, Value};

use crate::core::desktop_control::{
    ControlError, ControlStatus, DesktopAction, OverlayShape, SceneEnvelope, SemanticAction,
    SessionState,
};
use crate::platform::desktop_ctl::{windows, CaptureRect, MonitorInfo, MouseBtn, WindowInfo};

use super::schema::MAX_TEXT_CHARS;

const MAX_LABEL_CHARS: usize = 80;

pub(super) fn err_json(code: &str, msg: &str) -> Value {
    json!({ "ok": false, "code": code, "error": msg })
}

/// Classifies desktop tool failures into explicit `tool_err_kind` tags (Sprint 3.2).
pub(super) fn classify_desktop_err_kind(code: &str, msg: &str) -> Option<&'static str> {
    let lower = msg.to_ascii_lowercase();
    if code == "RATE_LIMITED" || code == "BUSY" || lower.contains("rate limit") || lower.contains("busy") {
        Some("busy_rate_limited")
    } else if matches!(code, "REMOTE_DISABLED" | "BLOCKED" | "APPROVAL_REQUIRED" | "APPROVAL_PENDING" | "FORBIDDEN")
        || lower.contains("permission")
        || lower.contains("access denied")
        || lower.contains("uipi")
    {
        Some("permission_denied")
    } else if matches!(code, "MONITOR_NOT_FOUND" | "WINDOW_NOT_FOUND" | "STALE_SCENE")
        || lower.contains("target_missing")
        || lower.contains("no target window")
        || lower.contains("window not found")
        || lower.contains("no matching window")
    {
        Some("target_missing")
    } else if lower.contains("not found") || lower.contains("timeout") || lower.contains("timed out") {
        Some("ui_timeout")
    } else {
        None
    }
}

pub(super) fn ctl_err(e: &ControlError) -> Value {
    let code = e.code();
    let msg = e.to_string();
    let mut out = json!({ "ok": false, "code": code, "error": msg });
    if let Some(kind) = classify_desktop_err_kind(code, &msg) {
        out["toolErrKind"] = json!(kind);
    }
    out
}

pub(super) fn state_name(s: SessionState) -> String {
    format!("{s:?}").to_lowercase()
}

pub(super) fn status_json(st: &ControlStatus) -> Value {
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

pub(super) fn rect_json(r: CaptureRect) -> Value {
    json!({ "x": r.x, "y": r.y, "width": r.width, "height": r.height })
}

pub(super) fn window_json(w: &WindowInfo, mon: CaptureRect) -> Value {
    json!({
        "hwnd": w.hwnd, "pid": w.pid, "exe": w.exe, "title": w.title,
        "bounds": rect_json(w.bounds), "norm": windows::rect_to_norm(mon, w.bounds),
        "isBrowser": w.is_browser, "isGemini": w.is_gemini
    })
}

pub(super) fn envelope_json(
    st: &ControlStatus,
    monitor_id: &str,
    bounds: CaptureRect,
    hwnd: Option<isize>,
) -> Value {
    envelope_json_with_seq(st, st.last_seq.saturating_add(1), monitor_id, bounds, hwnd)
}

pub(super) fn envelope_json_with_seq(
    st: &ControlStatus,
    seq: u64,
    monitor_id: &str,
    bounds: CaptureRect,
    hwnd: Option<isize>,
) -> Value {
    json!({
        "sessionId": st.session_id,
        "generationId": st.generation_id,
        "observationId": st.observation_id,
        "sceneRevision": st.scene_revision,
        "seq": seq,
        "monitorId": monitor_id,
        "monitorBounds": rect_json(bounds),
        "expectedHwnd": hwnd,
    })
}

pub(super) fn monitor_json(m: &MonitorInfo) -> Value {
    json!({ "id": m.id, "bounds": rect_json(m.bounds), "scaleFactor": m.scale_factor, "primary": m.primary })
}

/// Builds `{ ok, ..meta, _mcpContent: [image, text] }` (PNG default).
#[cfg(test)]
pub(super) fn with_rich_content(meta: Value, png: &[u8]) -> Value {
    with_rich_content_mime(meta, png, "image/png")
}

/// Builds `{ ok, ..meta, _mcpContent: [image, text] }` with explicit MIME type.
pub(super) fn with_rich_content_mime(meta: Value, img: &[u8], mime_type: &str) -> Value {
    let text = serde_json::to_string_pretty(&meta).unwrap_or_else(|_| "{}".into());
    let mut out = meta;
    out["_mcpContent"] = json!([
        { "type": "image", "data": B64.encode(img), "mimeType": mime_type },
        { "type": "text", "text": text }
    ]);
    out
}

pub(super) fn approval_pending_json(error: &str, pause_reason: Option<String>) -> Value {
    json!({
        "ok": false,
        "code": "APPROVAL_PENDING",
        "pendingApproval": true,
        "pauseReason": pause_reason,
        "error": error,
        "hint": "Waiting for the user to click Allow on the Desktop Pet approval card (or Resume in tray/Studio). Poll desktop_status, then retry.",
    })
}

pub(super) fn bool_arg(args: &Map<String, Value>, k: &str, default: bool) -> bool {
    args.get(k).and_then(|v| v.as_bool()).unwrap_or(default)
}

pub(super) fn u64_of(o: &Map<String, Value>, k: &str) -> Option<u64> {
    o.get(k).and_then(|v| v.as_u64())
}

pub(super) fn f64_of(o: &Map<String, Value>, k: &str) -> Result<f64, String> {
    o.get(k).and_then(|v| v.as_f64()).ok_or_else(|| format!("'{k}' must be a number"))
}

pub(super) fn str_of<'a>(o: &'a Map<String, Value>, k: &str) -> Result<&'a str, String> {
    o.get(k).and_then(|v| v.as_str()).ok_or_else(|| format!("'{k}' must be a string"))
}

fn clip_label(s: &str) -> String {
    s.chars().take(MAX_LABEL_CHARS).collect()
}

pub(super) fn parse_envelope(v: &Value) -> Result<SceneEnvelope, String> {
    let o = v.as_object().ok_or("envelope must be an object")?;
    // Bounds/hwnd from the client are advisory only: the controller overrides them from its last observation.
    let bi = |k: &str| o.get("monitorBounds").and_then(|b| b.get(k)).and_then(|v| v.as_i64()).unwrap_or(0);
    let bounds = CaptureRect::new(
        bi("x") as i32,
        bi("y") as i32,
        bi("width").max(0) as u32,
        bi("height").max(0) as u32,
    );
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

pub(super) fn parse_action(o: &Map<String, Value>) -> Result<DesktopAction, String> {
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
            delta: o
                .get("delta")
                .and_then(|v| v.as_i64())
                .ok_or("'delta' must be an integer")?
                .clamp(-10_000, 10_000) as i32,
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

pub(super) fn parse_semantic(o: &Map<String, Value>) -> Result<SemanticAction, String> {
    let opt_str = |k: &str| {
        o.get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Ok(match str_of(o, "type")? {
        "open_url" => SemanticAction::OpenUrl { url: str_of(o, "url")?.to_string() },
        "focus_window" => SemanticAction::FocusWindow { query: str_of(o, "query")?.to_string() },
        "clipboard_paste" => SemanticAction::ClipboardPaste {
            text: o.get("text").and_then(|v| v.as_str()).map(str::to_string),
            press_enter: o.get("pressEnter").and_then(|v| v.as_bool()).unwrap_or(false),
        },
        "click_ui" => {
            let button = match o.get("button").and_then(|v| v.as_str()).unwrap_or("left") {
                "left" => MouseBtn::Left,
                "right" => MouseBtn::Right,
                "middle" => MouseBtn::Middle,
                other => return Err(format!("unknown button '{other}'")),
            };
            let count = u64_of(o, "count").unwrap_or(1).clamp(1, 3) as u8;
            SemanticAction::ClickUi {
                query: o.get("query").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                role: opt_str("role"),
                exact: bool_arg(o, "exact", false),
                must_be_enabled: bool_arg(o, "mustBeEnabled", true),
                button,
                count,
                timeout_ms: u64_of(o, "timeoutMs").unwrap_or(3_000).min(15_000),
            }
        }
        "wait_ui" => SemanticAction::WaitUi {
            query: o.get("query").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            role: opt_str("role"),
            exact: bool_arg(o, "exact", false),
            must_be_enabled: bool_arg(o, "mustBeEnabled", false),
            gone: bool_arg(o, "gone", false),
            timeout_ms: u64_of(o, "timeoutMs").unwrap_or(5_000).min(15_000),
        },
        "fill_ui" => {
            let text = str_of(o, "text")?;
            if text.chars().count() > MAX_TEXT_CHARS {
                return Err(format!("'text' exceeds {MAX_TEXT_CHARS} chars"));
            }
            SemanticAction::FillUi {
                query: o.get("query").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                role: opt_str("role"),
                exact: bool_arg(o, "exact", false),
                text: text.to_string(),
                clear: bool_arg(o, "clear", false),
                press_enter: bool_arg(o, "pressEnter", false),
                submit_query: opt_str("submitQuery"),
                submit_role: opt_str("submitRole"),
                submit_exact: bool_arg(o, "submitExact", true),
                wait_submit_gone_ms: u64_of(o, "waitSubmitGoneMs").unwrap_or(0).min(15_000),
                timeout_ms: u64_of(o, "timeoutMs").unwrap_or(3_000).min(15_000),
            }
        }
        other => return Err(format!("unknown semantic type '{other}'")),
    })
}

pub(super) fn parse_shape(v: &Value) -> Result<OverlayShape, String> {
    let o = v.as_object().ok_or("each shape must be an object")?;
    let label = || clip_label(o.get("label").and_then(|l| l.as_str()).unwrap_or(""));
    Ok(match str_of(o, "type")? {
        "box" => OverlayShape::Box {
            x: f64_of(o, "x")?,
            y: f64_of(o, "y")?,
            w: f64_of(o, "w")?,
            h: f64_of(o, "h")?,
            label: label(),
        },
        "circle" => OverlayShape::Circle {
            x: f64_of(o, "x")?,
            y: f64_of(o, "y")?,
            radius_px: f64_of(o, "radiusPx")?,
            label: label(),
        },
        "arrow" => OverlayShape::Arrow {
            from_x: f64_of(o, "fromX")?,
            from_y: f64_of(o, "fromY")?,
            to_x: f64_of(o, "toX")?,
            to_y: f64_of(o, "toY")?,
        },
        "label" => OverlayShape::Label {
            x: f64_of(o, "x")?,
            y: f64_of(o, "y")?,
            text: clip_label(str_of(o, "text")?),
        },
        other => return Err(format!("unknown shape type '{other}'")),
    })
}
