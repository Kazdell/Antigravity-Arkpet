//! Interactive-control inspection of a window:
//! 1) Bounded Windows UI Automation (`IUIAutomation`) via `native/uia_bridge.c` (works on Chromium/Electron).
//! 2) Fallback to lightweight Win32 `EnumChildWindows` when UIA yields no elements.

use std::ffi::{CStr, CString};

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetClassNameW, GetWindowRect, GetWindowTextW, IsWindowVisible,
};

use super::CaptureRect;

/// Hard cap on visited children so inspection stays within a few ms on huge trees.
const MAX_VISITED: usize = 600;

#[repr(C)]
#[derive(Clone, Copy)]
struct UiaNativeElem {
    control_type: i32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    is_enabled: i32,
    name: [u8; 160],
}

extern "C" {
    fn uia_inspect_window_typed_c(
        hwnd_raw: isize,
        control_type: i32,
        only_enabled: u8,
        out_buf: *mut UiaNativeElem,
        max_out: i32,
        retry_cold: u8,
    ) -> i32;
    fn uia_find_exact_c(
        hwnd_raw: isize,
        control_type: i32,
        name_utf8: *const i8,
        only_enabled: u8,
        out_elem: *mut UiaNativeElem,
    ) -> i32;
}

pub(crate) fn role_for_uia_control_type(control_type: i32) -> Option<&'static str> {
    Some(match control_type {
        50000 => "button",
        50002 => "checkbox",
        50003 => "combobox",
        50004 => "edit",
        50005 => "link",
        50007 => "listitem",
        50011 => "menuitem",
        50013 => "radio",
        50015 => "slider",
        50019 => "tab",
        50024 => "treeitem",
        _ => return None,
    })
}

pub fn control_type_for_role(role: &str) -> Option<i32> {
    Some(match role.trim().to_ascii_lowercase().as_str() {
        "button" => 50000,
        "checkbox" => 50002,
        "combobox" => 50003,
        "edit" => 50004,
        "link" => 50005,
        "listitem" => 50007,
        "menuitem" => 50011,
        "radio" => 50013,
        "slider" => 50015,
        "tab" => 50019,
        "treeitem" => 50024,
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct UiElementInfo {
    pub role: String,
    pub name: String,
    pub bounds: CaptureRect,
    /// Center in normalized `[0..1]` coordinates relative to `monitor_bounds`.
    pub center_x: f64,
    pub center_y: f64,
    pub is_enabled: bool,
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
    ctx.out.push(UiElementInfo {
        role: role.to_string(),
        name,
        bounds,
        center_x,
        center_y,
        is_enabled: true,
    });
    1
}

/// Lists up to `max_items` visible interactive controls of `hwnd`, with centers normalized to
/// `monitor_bounds`. Tries Windows UI Automation (`IUIAutomation`) first (Chromium/Electron/native),
/// then falls back to `EnumChildWindows`.
#[cfg(test)]
pub fn inspect_window_ui(hwnd: isize, monitor_bounds: CaptureRect, max_items: usize) -> Vec<UiElementInfo> {
    inspect_window_ui_typed(hwnd, monitor_bounds, None, false, max_items, true)
}

pub fn inspect_window_ui_typed(
    hwnd: isize,
    monitor_bounds: CaptureRect,
    role: Option<&str>,
    only_enabled: bool,
    max_items: usize,
    retry_cold: bool,
) -> Vec<UiElementInfo> {
    if hwnd == 0 || max_items == 0 {
        return Vec::new();
    }
    let _dpi = super::dpi::PhysicalPixels::enter().ok();
    let ct = role.and_then(control_type_for_role).unwrap_or(0);
    let uia_items = inspect_via_uia_typed(hwnd, monitor_bounds, ct, only_enabled, max_items, retry_cold);
    if !uia_items.is_empty() || ct != 0 {
        return uia_items;
    }
    let mut ctx = Ctx { mon: monitor_bounds, max_items, visited: 0, out: Vec::new() };
    unsafe {
        EnumChildWindows(hwnd as HWND, Some(child_cb), (&raw mut ctx) as LPARAM);
    }
    ctx.out
}

pub fn find_window_ui_element(
    hwnd: isize,
    monitor_bounds: CaptureRect,
    query: &str,
    role: Option<&str>,
    exact: bool,
    only_enabled: bool,
) -> Option<UiElementInfo> {
    if hwnd == 0 {
        return None;
    }
    let _dpi = super::dpi::PhysicalPixels::enter().ok();
    let q_trim = query.trim();
    let role_trim = role.map(str::trim).filter(|s| !s.is_empty());
    let ct = role_trim.and_then(control_type_for_role).unwrap_or(0);

    // Fast path: targeted FindFirstBuildCache for exact-name lookups (~10-25ms).
    if exact && !q_trim.is_empty() {
        if let Ok(cname) = CString::new(q_trim) {
            let mut raw = UiaNativeElem {
                control_type: 0,
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
                is_enabled: 1,
                name: [0; 160],
            };
            let hit = unsafe { uia_find_exact_c(hwnd, ct, cname.as_ptr(), u8::from(only_enabled), &mut raw) };
            if hit > 0 {
                if let Some(info) = convert_native_elem(&raw, monitor_bounds) {
                    return Some(info);
                }
            }
        }
    }

    // Fallback path: handles substring queries and Unicode/Vietnamese case-folding.
    let mut items = inspect_via_uia_typed(hwnd, monitor_bounds, ct, only_enabled, 256, false);
    if items.is_empty() && ct == 0 {
        let mut ctx = Ctx { mon: monitor_bounds, max_items: 256, visited: 0, out: Vec::new() };
        unsafe {
            EnumChildWindows(hwnd as HWND, Some(child_cb), (&raw mut ctx) as LPARAM);
        }
        items = ctx.out;
    }
    filter_ui_elements_ex(items, Some(q_trim), role_trim, exact, only_enabled, 1)
        .into_iter()
        .next()
}

fn convert_native_elem(item: &UiaNativeElem, monitor_bounds: CaptureRect) -> Option<UiElementInfo> {
    let role = role_for_uia_control_type(item.control_type)?;
    let bounds = CaptureRect::new(
        item.left,
        item.top,
        (item.right - item.left).max(0) as u32,
        (item.bottom - item.top).max(0) as u32,
    );
    let (center_x, center_y) = element_center(bounds, monitor_bounds)?;
    let name = CStr::from_bytes_until_nul(&item.name)
        .ok()
        .and_then(|c| c.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_string();
    Some(UiElementInfo {
        role: role.to_string(),
        name,
        bounds,
        center_x,
        center_y,
        is_enabled: item.is_enabled != 0,
    })
}

fn inspect_via_uia_typed(
    hwnd: isize,
    monitor_bounds: CaptureRect,
    control_type: i32,
    only_enabled: bool,
    max_items: usize,
    retry_cold: bool,
) -> Vec<UiElementInfo> {
    let cap = max_items.min(512);
    let mut raw = vec![
        UiaNativeElem {
            control_type: 0,
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
            is_enabled: 1,
            name: [0; 160],
        };
        cap
    ];
    let n = unsafe {
        uia_inspect_window_typed_c(
            hwnd,
            control_type,
            u8::from(only_enabled),
            raw.as_mut_ptr(),
            cap as i32,
            u8::from(retry_cold),
        )
    };
    if n <= 0 {
        return Vec::new();
    }
    raw.iter()
        .take((n as usize).min(cap))
        .filter_map(|item| convert_native_elem(item, monitor_bounds))
        .collect()
}

/// Filters inspected UI elements by optional case-insensitive substring on `name` or `role`.
#[cfg(test)]
pub fn filter_ui_elements(items: Vec<UiElementInfo>, query: Option<&str>, limit: usize) -> Vec<UiElementInfo> {
    filter_ui_elements_ex(items, query, None, false, false, limit)
}

/// Extended filter supporting optional `query` (exact or substring), `role`, and `only_enabled`.
pub fn filter_ui_elements_ex(
    items: Vec<UiElementInfo>,
    query: Option<&str>,
    role: Option<&str>,
    exact: bool,
    only_enabled: bool,
    limit: usize,
) -> Vec<UiElementInfo> {
    let q = query.map(str::trim).filter(|s| !s.is_empty()).map(str::to_lowercase);
    let r = role.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase);
    items
        .into_iter()
        .filter(|e| {
            if only_enabled && !e.is_enabled {
                return false;
            }
            if let Some(ref want_role) = r {
                if e.role.to_ascii_lowercase() != *want_role {
                    return false;
                }
            }
            if let Some(ref needle) = q {
                if exact {
                    e.name.to_lowercase() == *needle
                } else {
                    e.name.to_lowercase().contains(needle) || e.role.to_ascii_lowercase().contains(needle)
                }
            } else {
                true
            }
        })
        .take(limit)
        .collect()
}

/// Formats one UI element into a compact single-line string for low-token MCP output.
pub fn format_ui_element_compact(e: &UiElementInfo) -> String {
    let suffix = if e.is_enabled { "" } else { " [disabled]" };
    format!("{} \"{}\" ({:.3},{:.3}){suffix}", e.role, e.name, e.center_x, e.center_y)
}

/// Fast UIA filter (Sub-Plan 14B) keeping traversal < 20ms and JSON payload < 8 KB.
#[derive(Debug, Clone, Default)]
pub struct UiaFastFilter {
    pub control_type: Option<String>,
    pub name_contains: Option<String>,
    pub automation_id: Option<String>,
    pub max_depth: usize,
    pub only_enabled: bool,
    pub max_items: usize,
}

impl UiaFastFilter {
    pub fn effective_max_depth(&self) -> usize {
        if self.max_depth == 0 { 8 } else { self.max_depth.clamp(1, 16) }
    }

    pub fn effective_max_items(&self) -> usize {
        if self.max_items == 0 { 48 } else { self.max_items.clamp(1, 64) }
    }
}

/// Compact UIA element match with physical pixel center coordinates for direct click/verify.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiElementMatch {
    pub x: i32,
    pub y: i32,
    pub rect: CaptureRect,
    pub name: String,
    pub role: String,
    pub is_enabled: bool,
}

impl UiElementMatch {
    pub fn from_info(e: &UiElementInfo) -> Self {
        let cx = e.bounds.x.saturating_add((e.bounds.width / 2) as i32);
        let cy = e.bounds.y.saturating_add((e.bounds.height / 2) as i32);
        Self {
            x: cx,
            y: cy,
            rect: e.bounds,
            name: e.name.clone(),
            role: e.role.clone(),
            is_enabled: e.is_enabled,
        }
    }
}

/// Pure deterministic fast filter on UIA elements (by control_type, name_contains, automation_id).
pub fn filter_ui_elements_fast(items: Vec<UiElementInfo>, filter: &UiaFastFilter) -> Vec<UiElementMatch> {
    let want_role = filter
        .control_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let want_name = filter
        .name_contains
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let want_auto = filter
        .automation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let limit = filter.effective_max_items();

    items
        .into_iter()
        .filter(|e| {
            if filter.only_enabled && !e.is_enabled {
                return false;
            }
            if let Some(ref role) = want_role {
                if e.role.to_ascii_lowercase() != *role {
                    return false;
                }
            }
            if let Some(ref needle) = want_name {
                if !e.name.to_lowercase().contains(needle) {
                    return false;
                }
            }
            if let Some(ref auto_id) = want_auto {
                if !e.name.to_lowercase().contains(auto_id) {
                    return false;
                }
            }
            true
        })
        .take(limit)
        .map(|e| UiElementMatch::from_info(&e))
        .collect()
}

/// Fast UIA inspection capped by `UiaFastFilter` (no cold retry, bounded items -> < 20ms, < 8 KB).
pub fn inspect_window_ui_fast(
    hwnd: isize,
    monitor_bounds: CaptureRect,
    filter: &UiaFastFilter,
) -> Vec<UiElementMatch> {
    let depth_cap = filter.effective_max_depth().saturating_mul(16).min(128);
    let fetch_cap = filter.effective_max_items().max(depth_cap);
    let items = inspect_window_ui_typed(
        hwnd,
        monitor_bounds,
        filter.control_type.as_deref(),
        filter.only_enabled,
        fetch_cap,
        false,
    );
    filter_ui_elements_fast(items, filter)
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

    #[test]
    fn uia_control_type_mapping_covers_interactive() {
        assert_eq!(role_for_uia_control_type(50000), Some("button"));
        assert_eq!(role_for_uia_control_type(50004), Some("edit"));
        assert_eq!(role_for_uia_control_type(50005), Some("link"));
        assert_eq!(role_for_uia_control_type(50019), Some("tab"));
        assert_eq!(role_for_uia_control_type(50026), None);
    }

    #[test]
    fn filter_ui_elements_matches_name_or_role_and_caps() {
        let mk = |role: &str, name: &str, is_enabled: bool| UiElementInfo {
            role: role.into(),
            name: name.into(),
            bounds: CaptureRect::new(0, 0, 10, 10),
            center_x: 0.5,
            center_y: 0.5,
            is_enabled,
        };
        let items = vec![
            mk("button", "Submit", true),
            mk("button", "Cancel", false),
            mk("edit", "Add details", true),
            mk("button", "Submit again", true),
            mk("link", "Tìm hiểu thêm", true),
            mk("button", "Thêm", true),
        ];
        let by_name = filter_ui_elements(items.clone(), Some("submit"), 1);
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].name, "Submit");
        assert_eq!(filter_ui_elements(items.clone(), Some("edit"), 10).len(), 1);
        assert_eq!(filter_ui_elements(items.clone(), Some("   "), 2).len(), 2);
        assert_eq!(filter_ui_elements(items.clone(), None, 10).len(), 6);

        let exact = filter_ui_elements_ex(items.clone(), Some("thêm"), Some("button"), true, true, 10);
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].name, "Thêm");

        let disabled_skipped = filter_ui_elements_ex(items.clone(), Some("cancel"), None, false, true, 10);
        assert!(disabled_skipped.is_empty());

        assert_eq!(control_type_for_role("Button"), Some(50000));
        assert_eq!(control_type_for_role("edit"), Some(50004));
        assert_eq!(control_type_for_role("unknown"), None);

        assert_eq!(format_ui_element_compact(&items[5]), "button \"Thêm\" (0.500,0.500)");
        assert_eq!(format_ui_element_compact(&items[1]), "button \"Cancel\" (0.500,0.500) [disabled]");
    }
}
