//! Global rescue hotkeys (4 Win32 RegisterHotKey IDs) and Ctrl+Scroll debounced resize.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;
use windows_sys::Win32::Foundation::{HWND, RECT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState;

use crate::app::{AppState, HOTKEY_ID_QUICK_CHAT};
use crate::core::settings::{clamp_desktop_size, PetSettings};
use crate::engine::physics::query_screen_metrics;
use crate::platform::sys::{
    enumerate_monitor_work_rects, primary_monitor_work_rect, register_global_hotkey,
    unregister_global_hotkey,
};

pub(crate) const HOTKEY_TOGGLE_GHOST: i32 = HOTKEY_ID_QUICK_CHAT;
pub(crate) const HOTKEY_GATHER_ALL: i32 = 2;
pub(crate) const HOTKEY_NEXT_MONITOR: i32 = 3;
pub(crate) const HOTKEY_HIDE_SHOW_ALL: i32 = 4;

const MK_CONTROL_FLAG: usize = 0x0008;
const CTRL_WHEEL_STEP_PX: i32 = 12;
const ALT_WHEEL_STEP_PX: i32 = 8;
const RESIZE_SAVE_DEBOUNCE_MS: u64 = 400;

static PENDING_SIZE_SAVE: OnceLock<Mutex<Option<(i32, Instant)>>> = OnceLock::new();

fn is_hotkey_disabled(spec: &str) -> bool {
    let t = spec.trim();
    t.is_empty() || t.eq_ignore_ascii_case("off") || t.eq_ignore_ascii_case("none")
}

fn register_one(hwnd: HWND, id: i32, label: &str, spec: &str) -> bool {
    if is_hotkey_disabled(spec) {
        return true;
    }
    let ok = register_global_hotkey(hwnd, id, spec);
    if !ok {
        crate::core::record_diagnostic(
            "hotkey",
            &format!("register_global_hotkey failed for {label} '{spec}' (id={id})"),
        );
    }
    ok
}

/// Registers all 4 global hotkeys from `PetSettings`. Conflicts are logged and never crash.
pub(crate) fn register_all_hotkeys(hwnd: HWND, settings: &PetSettings) -> bool {
    let primary_ok = register_one(hwnd, HOTKEY_TOGGLE_GHOST, "global_hotkey", &settings.global_hotkey);
    let _ = register_one(hwnd, HOTKEY_GATHER_ALL, "hotkey_gather_all", &settings.hotkey_gather_all);
    let _ = register_one(hwnd, HOTKEY_NEXT_MONITOR, "hotkey_next_monitor", &settings.hotkey_next_monitor);
    let _ = register_one(hwnd, HOTKEY_HIDE_SHOW_ALL, "hotkey_hide_show_all", &settings.hotkey_hide_show_all);
    crate::core::set_hotkey_registered_ok(primary_ok);
    primary_ok
}

pub(crate) fn unregister_all_hotkeys(hwnd: HWND) {
    for id in [HOTKEY_TOGGLE_GHOST, HOTKEY_GATHER_ALL, HOTKEY_NEXT_MONITOR, HOTKEY_HIDE_SHOW_ALL] {
        unregister_global_hotkey(hwnd, id);
    }
}

/// Maps `(cur_x, cur_y)` proportionally from its current monitor work rect to the next monitor.
pub(crate) fn map_pos_to_next_monitor(
    cur_x: f32,
    cur_y: f32,
    win_w: i32,
    win_h: i32,
    monitors: &[RECT],
) -> Option<(f32, f32, RECT)> {
    if monitors.len() < 2 {
        return None;
    }
    let cx = cur_x + (win_w as f32) * 0.5;
    let cy = cur_y + (win_h as f32) * 0.5;
    let cur_idx = monitors
        .iter()
        .position(|r| cx >= r.left as f32 && cx <= r.right as f32 && cy >= r.top as f32 && cy <= r.bottom as f32)
        .unwrap_or(0);
    let src = monitors[cur_idx];
    let dst = monitors[(cur_idx + 1) % monitors.len()];

    let src_span_x = ((src.right - src.left - win_w).max(1)) as f32;
    let src_span_y = ((src.bottom - src.top - win_h).max(1)) as f32;
    let rx = ((cur_x - src.left as f32) / src_span_x).clamp(0.0, 1.0);
    let ry = ((cur_y - src.top as f32) / src_span_y).clamp(0.0, 1.0);

    let dst_span_x = ((dst.right - dst.left - win_w).max(0)) as f32;
    let dst_span_y = ((dst.bottom - dst.top - win_h).max(0)) as f32;
    let nx = (dst.left as f32 + rx * dst_span_x).clamp(dst.left as f32, (dst.right - win_w).max(dst.left) as f32);
    let ny = (dst.top as f32 + ry * dst_span_y).clamp(dst.top as f32, (dst.bottom - win_h).max(dst.top) as f32);
    Some((nx, ny, dst))
}

/// Computes the next clamped desktop size (`96..=240`) from a wheel delta and step size.
pub(crate) fn compute_wheel_resized_px(cur_size: i32, delta: i32, step_px: i32) -> Option<i32> {
    let notches = if delta.abs() >= 120 {
        delta / 120
    } else if delta > 0 {
        1
    } else if delta < 0 {
        -1
    } else {
        0
    };
    if notches == 0 {
        return None;
    }
    let next = clamp_desktop_size(cur_size + notches * step_px).clamp(96, 240);
    (next != cur_size).then_some(next)
}

fn gather_all_to_primary(app: &mut AppState) {
    let prim = primary_monitor_work_rect();
    let cx = (prim.left + prim.right) / 2;
    let cy = (prim.top + prim.bottom) / 2;
    app.scr = query_screen_metrics(cx, cy, app.settings.multi_monitor);
    app.dragging = false;
    app.drag_moved = false;
    app.phys.is_grabbed = false;
    app.phys.airborne = false;
    app.phys.altitude = 0.0;
    app.phys.vx = 0.0;
    app.phys.vy = 0.0;
    app.phys.standing_hwnd = 0;
    app.phys.standing_bar = None;
    app.phys.x = (cx - app.win_w / 2).clamp(prim.left, (prim.right - app.win_w).max(prim.left)) as f32;
    app.phys.y = app.compute_floor_win_y() as f32;
    let main_cx = app.phys.x + (app.win_w as f32) * 0.5;
    app.companions
        .gather_near(main_cx, None, &app.scr, &app.catalog, &app.personas);
    if !app.user_visible {
        app.set_visible(true);
    } else {
        app.bring_to_front();
    }
}

fn move_all_to_next_monitor(app: &mut AppState) {
    let monitors = enumerate_monitor_work_rects();
    let Some((nx, ny, dst)) =
        map_pos_to_next_monitor(app.phys.x, app.phys.y, app.win_w, app.win_h, &monitors)
    else {
        return;
    };
    let cx = (dst.left + dst.right) / 2;
    let cy = (dst.top + dst.bottom) / 2;
    app.scr = query_screen_metrics(cx, cy, app.settings.multi_monitor);
    app.dragging = false;
    app.drag_moved = false;
    app.phys.is_grabbed = false;
    app.phys.standing_hwnd = 0;
    app.phys.standing_bar = None;
    app.phys.x = nx;
    app.phys.y = if !app.phys.airborne {
        app.compute_floor_win_y() as f32
    } else {
        ny
    };
    let main_cx = app.phys.x + (app.win_w as f32) * 0.5;
    app.companions
        .gather_near(main_cx, None, &app.scr, &app.catalog, &app.personas);
}

pub(crate) fn handle_hotkey(app: &mut AppState, hotkey_id: i32) {
    match hotkey_id {
        HOTKEY_TOGGLE_GHOST => app.open_quick_chat(None),
        HOTKEY_GATHER_ALL => gather_all_to_primary(app),
        HOTKEY_NEXT_MONITOR => move_all_to_next_monitor(app),
        HOTKEY_HIDE_SHOW_ALL => {
            let next_vis = !app.user_visible;
            if !next_vis {
                app.hover_dock.hide();
            }
            app.set_visible(next_vis);
        }
        _ => {}
    }
}

/// Handles `Ctrl+Wheel` (`±12px`, clamped `96..=240`) and legacy `Alt+Wheel` (`±8px`) with 400ms debounced save.
pub(crate) fn handle_mouse_wheel(app: &mut AppState, wparam: WPARAM) {
    let ctrl_down = (wparam & MK_CONTROL_FLAG) != 0;
    let alt_down = unsafe { GetKeyState(0x12) < 0 };
    if !ctrl_down && !alt_down {
        return;
    }
    let delta = ((wparam >> 16) as u16) as i16 as i32;
    let step_px = if ctrl_down { CTRL_WHEEL_STEP_PX } else { ALT_WHEEL_STEP_PX };
    if let Some(next) = compute_wheel_resized_px(app.settings.desktop_size, delta, step_px) {
        app.apply_size(next, false);
        if let Ok(mut g) = PENDING_SIZE_SAVE.get_or_init(|| Mutex::new(None)).lock() {
            *g = Some((next, Instant::now()));
        }
    }
}

/// Persists debounced wheel resize to `settings.json` once 400ms have elapsed since the last notch.
pub(crate) fn flush_debounced_size_save(app: &AppState) {
    let due = PENDING_SIZE_SAVE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .ok()
        .and_then(|mut g| {
            let ready = g
                .as_ref()
                .is_some_and(|(_, t)| t.elapsed() >= Duration::from_millis(RESIZE_SAVE_DEBOUNCE_MS));
            if ready { g.take().map(|(sz, _)| sz) } else { None }
        });
    if let Some(sz) = due {
        app.patch_setting("desktopSize", Value::from(sz));
    }
}

#[cfg(test)]
mod tests {
    use super::{compute_wheel_resized_px, is_hotkey_disabled, map_pos_to_next_monitor};
    use crate::platform::sys::parse_hotkey_spec;
    use windows_sys::Win32::Foundation::RECT;

    #[test]
    fn test_parse_all_four_rescue_hotkeys() {
        for spec in ["Alt+Space", "Ctrl+Alt+G", "Ctrl+Alt+M", "Ctrl+Alt+H"] {
            let (mods, vk) = parse_hotkey_spec(spec);
            assert!(mods != 0 && vk != 0, "expected valid parse for {spec}");
            assert!(!is_hotkey_disabled(spec));
        }
        assert!(is_hotkey_disabled(""));
        assert!(is_hotkey_disabled("off"));
        assert!(is_hotkey_disabled("None"));
    }

    #[test]
    fn test_map_pos_to_next_monitor_preserves_relative_ratio_and_wraps() {
        let m0 = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        let m1 = RECT { left: 1920, top: 0, right: 4480, bottom: 1400 };
        assert!(map_pos_to_next_monitor(100.0, 100.0, 380, 320, &[m0]).is_none());

        // Midpoint of m0 -> midpoint of m1
        let mid_x = (1920 - 380) as f32 * 0.5;
        let mid_y = (1040 - 320) as f32 * 0.5;
        let (nx, ny, dst) = map_pos_to_next_monitor(mid_x, mid_y, 380, 320, &[m0, m1]).unwrap();
        assert_eq!(dst.left, 1920);
        let exp_x = 1920.0 + (2560 - 380) as f32 * 0.5;
        let exp_y = (1400 - 320) as f32 * 0.5;
        assert!((nx - exp_x).abs() < 1.0, "nx={nx} exp={exp_x}");
        assert!((ny - exp_y).abs() < 1.0, "ny={ny} exp={exp_y}");

        // Wrap from m1 back to m0
        let (wx, _, dst0) = map_pos_to_next_monitor(nx, ny, 380, 320, &[m0, m1]).unwrap();
        assert_eq!(dst0.left, 0);
        assert!((wx - mid_x).abs() < 1.0);
    }

    #[test]
    fn test_ctrl_wheel_resize_step_and_clamp() {
        assert_eq!(compute_wheel_resized_px(144, 120, 12), Some(156));
        assert_eq!(compute_wheel_resized_px(144, -120, 12), Some(132));
        assert_eq!(compute_wheel_resized_px(236, 120, 12), Some(240));
        assert_eq!(compute_wheel_resized_px(240, 120, 12), None);
        assert_eq!(compute_wheel_resized_px(100, -120, 12), Some(96));
        assert_eq!(compute_wheel_resized_px(96, -120, 12), None);
    }
}
