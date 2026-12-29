//! Observation, window enumeration, and UIA inspection tools for desktop-control MCP.

use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::core::assistant::new_id;
use crate::core::desktop_control::{ControlError, ControlStatus, DesktopController, SessionState};
use crate::platform::desktop_ctl::{capture, dpi, dxgi_capture, uia, wic_jpeg, windows, CaptureRect, MonitorInfo};

use super::parse::{
    bool_arg, ctl_err, envelope_json_with_seq, err_json, monitor_json, rect_json, state_name,
    u64_of, window_json, with_rich_content_mime,
};
use super::schema::MAX_UI_ELEMENTS;

const MAX_WINDOWS_IN_OBSERVE: usize = 12;
const MAX_CAPTURE_WIDTH: u64 = 1920;
const MAX_CAPTURE_HEIGHT: u64 = 1080;

/// L5-29: Refcounted overlay hide guard using `fetch_update` + `checked_sub(1)` to prevent underflow;
/// restores overlay visibility only when the last overlapping capture drops (`prev == 1`).
static OVERLAY_HIDE_REFCOUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub(in crate::bridges::mcp_server) struct OverlayHiddenGuard<'a>(&'a DesktopController);

impl<'a> OverlayHiddenGuard<'a> {
    pub(in crate::bridges::mcp_server) fn new(ctrl: &'a DesktopController) -> Self {
        let prev = OVERLAY_HIDE_REFCOUNT.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if prev == 0 {
            ctrl.set_overlay_hidden_for_capture(true);
        }
        Self(ctrl)
    }
}

impl Drop for OverlayHiddenGuard<'_> {
    fn drop(&mut self) {
        if let Ok(prev) = OVERLAY_HIDE_REFCOUNT.try_update(
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
            |c| c.checked_sub(1),
        ) {
            if prev == 1 {
                self.0.set_overlay_hidden_for_capture(false);
            }
        }
    }
}

#[cfg(test)]
pub(in crate::bridges::mcp_server) fn overlay_hide_refcount() -> usize {
    OVERLAY_HIDE_REFCOUNT.load(std::sync::atomic::Ordering::Acquire)
}

pub(super) fn require_remote(ctrl: &DesktopController) -> Result<(), Value> {
    if ctrl.status().remote_enabled {
        Ok(())
    } else {
        Err(ctl_err(&ControlError::RemoteDisabled))
    }
}

pub(super) fn pick_monitor(monitor_id: Option<&str>) -> Result<MonitorInfo, Value> {
    let monitors = dpi::enum_monitors().map_err(|e| err_json("CAPTURE_FAILED", &e.to_string()))?;
    dpi::select_monitor(&monitors, monitor_id)
        .cloned()
        .ok_or_else(|| err_json("CAPTURE_FAILED", "monitor not found"))
}

/// Resets Ready|Stopped and begins a fresh session atomically (needs remote control).
pub(super) fn start_session(ctrl: &DesktopController) -> Result<(), ControlError> {
    ctrl.begin_next_session(&new_id("desk")).map(|_| ())
}

pub(super) fn observe_note(st: &ControlStatus, can_write: bool) -> Option<String> {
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
            Some("Read-only scope: no envelope issued. desktop_act needs desktop:write.".into())
        }
        SessionState::Running => None,
    }
}

/// Shared observe flow. `Err` carries a ready-to-return error JSON.
pub(super) fn observe_flow(
    ctrl: &Arc<DesktopController>,
    args: &Map<String, Value>,
    can_write: bool,
) -> Result<Value, Value> {
    require_remote(ctrl)?;
    if bool_arg(args, "auto_start", false) {
        if !can_write {
            return Err(err_json("ACCESS_DENIED", "auto_start requires desktop:write"));
        }
        let s = ctrl.status().state;
        if matches!(s, SessionState::Ready | SessionState::Stopped) {
            start_session(ctrl).map_err(|e| ctl_err(&e))?;
        }
    }
    let monitor_id = args.get("monitor_id").and_then(|v| v.as_str());
    let max_size = match args.get("max_size") {
        None => None,
        Some(v) => {
            let Some(a) = v.as_array().filter(|a| a.len() == 2) else {
                return Err(err_json("INVALID_ARGS", "max_size must be [width, height]"));
            };
            let (Some(w), Some(h)) = (a[0].as_u64(), a[1].as_u64()) else {
                return Err(err_json("INVALID_ARGS", "max_size elements must be positive integers"));
            };
            if w == 0 || h == 0 {
                return Err(err_json("INVALID_ARGS", "max_size elements must be >= 1"));
            }
            Some([w.min(MAX_CAPTURE_WIDTH) as u32, h.min(MAX_CAPTURE_HEIGHT) as u32])
        }
    };
    let include_image = bool_arg(args, "include_image", true);
    let include_windows = bool_arg(args, "include_windows", true);
    let roi = match args.get("roi") {
        None => None,
        Some(v) => {
            let Some(o) = v.as_object() else {
                return Err(err_json("INVALID_ARGS", "roi must be an object {x,y,width,height}"));
            };
            let (Some(x), Some(y), Some(w), Some(h)) = (
                o.get("x").and_then(|v| v.as_i64()),
                o.get("y").and_then(|v| v.as_i64()),
                o.get("width").and_then(|v| v.as_u64()),
                o.get("height").and_then(|v| v.as_u64()),
            ) else {
                return Err(err_json("INVALID_ARGS", "roi requires integer x, y, width, height"));
            };
            if w == 0 || h == 0 {
                return Err(err_json("INVALID_ARGS", "roi width and height must be >= 1"));
            }
            Some(CaptureRect::new(
                x.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
                y.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
                w.min(16_384) as u32,
                h.min(16_384) as u32,
            ))
        }
    };
    let format = match args.get("format") {
        None => capture::ImageFormat::Png,
        Some(v) => match v.as_str().map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("png") => capture::ImageFormat::Png,
            Some("jpeg" | "jpg") => capture::ImageFormat::Jpeg,
            _ => return Err(err_json("INVALID_ARGS", "format must be 'png' or 'jpeg'")),
        },
    };
    let jpeg_quality = match args.get("quality") {
        None => wic_jpeg::DEFAULT_JPEG_QUALITY,
        Some(v) => {
            let Some(q) = v.as_u64() else {
                return Err(err_json("INVALID_ARGS", "quality must be an integer 50..=95"));
            };
            wic_jpeg::clamp_jpeg_quality(q.min(100) as u8)
        }
    };

    let (cap_out, monitor, active) = if include_image {
        let opts = capture::CaptureOptions {
            roi,
            format,
            jpeg_quality,
            max_size: max_size.unwrap_or(capture::DEFAULT_MAX_CAPTURE_SIZE),
        };
        let captured = {
            let _hidden = OverlayHiddenGuard::new(ctrl);
            capture::capture_monitor(monitor_id, opts)
        };
        let active = windows::active_window_info();
        let out = captured.map_err(|e| err_json("CAPTURE_FAILED", &e.to_string()))?;
        let mon = out.monitor.clone();
        (Some(out), mon, active)
    } else {
        (None, pick_monitor(monitor_id)?, windows::active_window_info())
    };

    let hwnd = active.as_ref().map(|w| w.hwnd);
    let mut st = ctrl.status();
    if st.state == SessionState::Running && can_write {
        st = ctrl.next_scene_ctx(monitor.bounds, hwnd);
    }
    let mut mon_json = monitor_json(&monitor);
    if let Some(ref c) = cap_out {
        mon_json["imageWidth"] = json!(c.width);
        mon_json["imageHeight"] = json!(c.height);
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
        let seq = ctrl.alloc_seq();
        meta["envelope"] = envelope_json_with_seq(&st, seq, &monitor.id, monitor.bounds, hwnd);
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
    if let Some(ref c) = cap_out {
        meta["capture"] = json!({
            "backend": c.backend,
            "format": c.format.as_str(),
            "unchanged": c.unchanged,
            "dirtyRects": c.dirty_rect_count,
            "rect": rect_json(c.captured_rect),
            "uipiNote": dxgi_capture::UIPI_USER_MODE_NOTE,
        });
    }
    Ok(match cap_out {
        Some(c) => with_rich_content_mime(meta, &c.bytes, c.format.mime_type()),
        None => meta,
    })
}

pub(super) fn tool_observe(ctrl: &Arc<DesktopController>, args: &Map<String, Value>, can_write: bool) -> Value {
    observe_flow(ctrl, args, can_write).unwrap_or_else(|e| e)
}

pub(super) fn tool_windows(ctrl: &Arc<DesktopController>, args: &Map<String, Value>) -> Value {
    if let Err(e) = require_remote(ctrl) {
        return e;
    }
    let limit = u64_of(args, "limit").unwrap_or(20).clamp(1, 50) as usize;
    let query = args
        .get("query")
        .and_then(|v| v.as_str())
        .map(|q| q.trim().to_lowercase())
        .filter(|q| !q.is_empty());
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

pub(super) fn tool_inspect_ui(ctrl: &Arc<DesktopController>, args: &Map<String, Value>) -> Value {
    if let Err(e) = require_remote(ctrl) {
        return e;
    }
    let max = u64_of(args, "max_elements").unwrap_or(50).clamp(1, MAX_UI_ELEMENTS as u64) as usize;
    let query = args.get("query").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let role = args.get("role").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let exact = bool_arg(args, "exact", false);
    let only_enabled = bool_arg(args, "only_enabled", false);
    let compact = bool_arg(args, "compact", true);
    let fetch_cap = if query.is_some() || role.is_some() || only_enabled { 512 } else { max };
    let target = match args.get("hwnd").and_then(|v| v.as_i64()) {
        Some(h) => {
            if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(h as _) } == 0 {
                None
            } else {
                windows::list_visible_windows(200).into_iter().find(|w| w.hwnd == h as isize)
            }
        }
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
    let items = uia::filter_ui_elements_ex(
        uia::inspect_window_ui_typed(win.hwnd, monitor.bounds, role, only_enabled, fetch_cap, true),
        query,
        role,
        exact,
        only_enabled,
        max,
    );
    if compact {
        let lines: Vec<String> = items.iter().map(uia::format_ui_element_compact).collect();
        return json!({
            "ok": true,
            "hwnd": win.hwnd,
            "exe": win.exe,
            "title": win.title,
            "monitorId": monitor.id,
            "count": lines.len(),
            "lines": lines,
        });
    }
    let elements: Vec<Value> = items
        .into_iter()
        .map(|e| {
            json!({
                "role": e.role, "name": e.name, "enabled": e.is_enabled,
                "bounds": rect_json(e.bounds),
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
