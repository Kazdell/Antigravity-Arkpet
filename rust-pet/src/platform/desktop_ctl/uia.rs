//! Lightweight interactive-control inspection of a window via Win32 child-window enumeration.
//! No COM: windows-sys is C-only, and Chromium/UWP content is opaque here (callers fall back to vision).

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetClassNameW, GetWindowRect, GetWindowTextW, IsWindowVisible,
};

use super::CaptureRect;

/// Hard cap on visited children so inspection stays within a few ms on huge trees.
const MAX_VISITED: usize = 600;

#[derive(Debug, Clone, PartialEq)]
pub struct UiElementInfo {
    pub role: String,
    pub name: String,
    pub bounds: CaptureRect,
    /// Center in normalized `[0..1]` coordinates relative to `monitor_bounds`.
    pub center_x: f64,
    pub center_y: f64,
}

/// Maps a Win32 window class to an accessibility-style role (interactive controls only).
pub(crate) fn role_for_class(class: &str) -> Option<&'static str> {
    let c = class.to_ascii_lowercase();
    Some(match c.as_str() {
        "button" => "button",
        "edit" | "richedit20w" | "richedit50w" | "richeditd2dpt" => "edit",
        "combobox" | "comboboxex32" => "combobox",
        "listbox" | "syslistview32" => "list",
        "systreeview32" => "tree",
        "systabcontrol32" => "tab",
        "msctls_trackbar32" => "slider",
        "msctls_updown32" => "spinner",
        "scrollbar" => "scrollbar",
        "toolbarwindow32" => "toolbar",
        "syslink" => "link",
        _ => return None,
    })
}

/// Clips and normalizes a rect into monitor space; `None` when empty or fully off-monitor.
pub(crate) fn element_center(bounds: CaptureRect, mon: CaptureRect) -> Option<(f64, f64)> {
    if bounds.width == 0 || bounds.height == 0 || mon.width == 0 || mon.height == 0 {
        return None;
    }
    let cx = f64::from(bounds.x) + f64::from(bounds.width) / 2.0;
    let cy = f64::from(bounds.y) + f64::from(bounds.height) / 2.0;
    let nx = (cx - f64::from(mon.x)) / f64::from(mon.width);
    let ny = (cy - f64::from(mon.y)) / f64::from(mon.height);
    ((0.0..=1.0).contains(&nx) && (0.0..=1.0).contains(&ny)).then_some((nx, ny))
}

struct Ctx {
    mon: CaptureRect,
    max_items: usize,
    visited: usize,
    out: Vec<UiElementInfo>,
}

unsafe extern "system" fn child_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
    let ctx = &mut *(lparam as *mut Ctx);
    ctx.visited += 1;
    if ctx.out.len() >= ctx.max_items || ctx.visited > MAX_VISITED {
        return 0;
    }
    if IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    let mut cls = [0u16; 64];
    let n = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
    if n <= 0 {
        return 1;
    }
    let class = String::from_utf16_lossy(&cls[..n as usize]);
    let Some(role) = role_for_class(&class) else {
        return 1;
    };
    let mut rc: RECT = std::mem::zeroed();
    if GetWindowRect(hwnd, &mut rc) == 0 {
        return 1;
    }
    let bounds = CaptureRect::new(
        rc.left,
        rc.top,
        (rc.right - rc.left).max(0) as u32,
        (rc.bottom - rc.top).max(0) as u32,
    );
    let Some((center_x, center_y)) = element_center(bounds, ctx.mon) else {
        return 1;
    };
    let mut buf = [0u16; 128];
    let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
    let name = String::from_utf16_lossy(&buf[..len]).trim().to_string();
    ctx.out.push(UiElementInfo { role: role.to_string(), name, bounds, center_x, center_y });
    1
}

/// Lists up to `max_items` visible interactive child controls of `hwnd` (z-order), with centers
/// normalized to `monitor_bounds`. Empty for windows without native child controls.
pub fn inspect_window_ui(hwnd: isize, monitor_bounds: CaptureRect, max_items: usize) -> Vec<UiElementInfo> {
    if hwnd == 0 || max_items == 0 {
        return Vec::new();
    }
    let _dpi = super::dpi::PhysicalPixels::enter().ok();
    let mut ctx = Ctx { mon: monitor_bounds, max_items, visited: 0, out: Vec::new() };
    unsafe {
        EnumChildWindows(hwnd as HWND, Some(child_cb), (&raw mut ctx) as LPARAM);
    }
    ctx.out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_mapping_only_interactive() {
        assert_eq!(role_for_class("Button"), Some("button"));
        assert_eq!(role_for_class("EDIT"), Some("edit"));
        assert_eq!(role_for_class("Static"), None);
        assert_eq!(role_for_class("Chrome_RenderWidgetHostHWND"), None);
    }

    #[test]
    fn center_normalizes_and_rejects_offscreen() {
        let mon = CaptureRect::new(0, 0, 1000, 500);
        assert_eq!(element_center(CaptureRect::new(400, 200, 200, 100), mon), Some((0.5, 0.5)));
        assert_eq!(element_center(CaptureRect::new(2000, 0, 10, 10), mon), None);
        assert_eq!(element_center(CaptureRect::new(0, 0, 0, 10), mon), None);
    }

    #[test]
    fn inspect_invalid_hwnd_is_empty() {
        let mon = CaptureRect::new(0, 0, 100, 100);
        assert!(inspect_window_ui(0, mon, 10).is_empty());
        assert!(inspect_window_ui(1, mon, 0).is_empty());
    }
}
