//! Win32 window inspection, browser/Gemini window matching & verified foreground activation.

use std::mem::size_of;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
};

use crate::platform::sys::{
    classify_gemini_window, force_focus_hwnd, get_process_exe_name, wide_to_string_lossy,
};

use super::dpi::rect_to_capture_rect;
use super::{CaptureRect, WindowInfo};

fn is_browser_exe(exe: &str) -> bool {
    matches!(
        exe,
        "chrome.exe" | "msedge.exe" | "firefox.exe" | "brave.exe" | "opera.exe" | "vivaldi.exe"
    )
}

unsafe fn read_hwnd_bounds(hwnd: HWND) -> CaptureRect {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    let hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS as u32,
        (&raw mut rc).cast(),
        size_of::<RECT>() as u32,
    );
    if hr != 0 && GetWindowRect(hwnd, &mut rc) == 0 {
        return CaptureRect::default();
    }
    rect_to_capture_rect(rc)
}

/// Strict title match: bare "gemini"/"google gemini" or `Gemini - ...` prefix only (never a substring).
pub(crate) fn is_gemini_browser_title(title: &str) -> bool {
    let t = title.trim().to_ascii_lowercase();
    matches!(t.as_str(), "gemini" | "google gemini") || t.starts_with("gemini -") || t.starts_with("google gemini -")
}

unsafe fn is_gemini_window(hwnd: HWND, own_pid: u32, exe: &str, is_browser: bool, title: &str) -> bool {
    if exe == "gemini.exe" {
        return true;
    }
    if classify_gemini_window(hwnd, own_pid).is_some() {
        return true;
    }
    is_browser && IsWindowVisible(hwnd) != 0 && is_gemini_browser_title(title)
}

unsafe fn inspect_hwnd(hwnd: HWND, own_pid: u32) -> Option<WindowInfo> {
    if hwnd.is_null() || IsWindow(hwnd) == 0 {
        return None;
    }
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == 0 {
        return None;
    }
    let len = GetWindowTextLengthW(hwnd);
    let title = if len > 0 {
        let mut buf = vec![0u16; (len + 1) as usize];
        GetWindowTextW(hwnd, buf.as_mut_ptr(), len + 1);
        wide_to_string_lossy(&buf).trim().to_string()
    } else {
        String::new()
    };
    let exe = get_process_exe_name(pid);
    let is_browser = is_browser_exe(&exe);
    let is_gemini = pid != own_pid && is_gemini_window(hwnd, own_pid, &exe, is_browser, &title);
    Some(WindowInfo {
        hwnd: hwnd as isize,
        pid,
        exe,
        title,
        bounds: read_hwnd_bounds(hwnd),
        is_browser,
        is_gemini,
    })
}

/// Returns metadata for the current foreground Win32 window.
pub fn active_window_info() -> Option<WindowInfo> {
    let _dpi = super::dpi::PhysicalPixels::enter().ok();
    let fg = unsafe { GetForegroundWindow() };
    unsafe { inspect_hwnd(fg, std::process::id()) }
}

struct EnumQueryCtx {
    own_pid: u32,
    query_lc: String,
    matches: Vec<WindowInfo>,
}

unsafe extern "system" fn enum_query_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
    if IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    let ctx = &mut *(lparam as *mut EnumQueryCtx);
    // Allow minimized matches only for targeted queries (e.g. desktop_focus_window restoring a minimized app).
    if ctx.query_lc.is_empty() && IsIconic(hwnd) != 0 {
        return 1;
    }
    let Some(info) = inspect_hwnd(hwnd, ctx.own_pid) else {
        return 1;
    };
    if info.pid == ctx.own_pid || info.title.is_empty() {
        return 1;
    }
    if ctx.query_lc.is_empty()
        || info.title.to_ascii_lowercase().contains(&ctx.query_lc)
        || info.exe.to_ascii_lowercase().contains(&ctx.query_lc)
    {
        ctx.matches.push(info);
    }
    1
}

/// Lists visible top-level windows matching `query` by title or exe name (minimized included for non-empty query).
pub fn find_windows_by_query(query: &str) -> Vec<WindowInfo> {
    let _dpi = super::dpi::PhysicalPixels::enter().ok();
    let mut ctx = EnumQueryCtx {
        own_pid: std::process::id(),
        query_lc: query.trim().to_ascii_lowercase(),
        matches: Vec::new(),
    };
    unsafe {
        EnumWindows(Some(enum_query_cb), (&raw mut ctx) as LPARAM);
    }
    ctx.matches
}

struct EnumListCtx {
    own_pid: u32,
    limit: usize,
    out: Vec<WindowInfo>,
}

unsafe extern "system" fn enum_list_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
    let ctx = &mut *(lparam as *mut EnumListCtx);
    if ctx.out.len() >= ctx.limit {
        return 0;
    }
    if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
        return 1;
    }
    if let Some(info) = inspect_hwnd(hwnd, ctx.own_pid) {
        if info.pid != ctx.own_pid && !info.title.is_empty() {
            ctx.out.push(info);
        }
    }
    1
}

/// Up to `limit` visible, non-minimized, non-self, titled top-level windows in z-order (top first).
pub fn list_visible_windows(limit: usize) -> Vec<WindowInfo> {
    if limit == 0 {
        return Vec::new();
    }
    let _dpi = super::dpi::PhysicalPixels::enter().ok();
    let mut ctx = EnumListCtx { own_pid: std::process::id(), limit, out: Vec::new() };
    unsafe {
        EnumWindows(Some(enum_list_cb), (&raw mut ctx) as LPARAM);
    }
    ctx.out
}

/// Normalizes `bounds` into `win` space as [x, y, w, h], each clamped to [0, 1].
pub fn rect_to_norm(bounds: CaptureRect, win: CaptureRect) -> [f64; 4] {
    let (ww, wh) = (f64::from(win.width.max(1)), f64::from(win.height.max(1)));
    let n = |v: f64| v.clamp(0.0, 1.0);
    [
        n(f64::from(bounds.x - win.x) / ww),
        n(f64::from(bounds.y - win.y) / wh),
        n(f64::from(bounds.width) / ww),
        n(f64::from(bounds.height) / wh),
    ]
}

/// Locates the highest-priority open Gemini app or Gemini browser window without focusing it yet.
pub fn find_gemini_window() -> Option<WindowInfo> {
    let own_pid = std::process::id();
    let wins = find_windows_by_query("");
    wins.into_iter()
        .filter(|w| w.is_gemini && w.pid != own_pid)
        .min_by_key(|w| if w.exe == "gemini.exe" { 0 } else { 1 })
}

/// Focuses `hwnd_raw` and polls up to `timeout_ms` verifying Windows actually switched foreground.
pub fn focus_hwnd_verified(hwnd_raw: isize, timeout_ms: u64) -> bool {
    let hwnd = hwnd_raw as HWND;
    if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0 {
        return false;
    }
    force_focus_hwnd(hwnd);
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(40));
    while Instant::now() < deadline {
        if unsafe { IsIconic(hwnd) == 0 && GetForegroundWindow() == hwnd } {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    unsafe { IsIconic(hwnd) == 0 && GetForegroundWindow() == hwnd }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_browser_exe_classification() {
        assert!(is_browser_exe("chrome.exe"));
        assert!(is_browser_exe("msedge.exe"));
        assert!(is_browser_exe("brave.exe"));
        assert!(!is_browser_exe("rust-pet.exe"));
    }

    #[test]
    fn test_strict_gemini_browser_title() {
        assert!(is_gemini_browser_title(" Gemini "));
        assert!(is_gemini_browser_title("Google Gemini"));
        assert!(is_gemini_browser_title("Gemini - Chat about X"));
        assert!(is_gemini_browser_title("Google Gemini - Home"));
        assert!(!is_gemini_browser_title("Evil gemini phishing page"));
        assert!(!is_gemini_browser_title("Gemini Giveaway"));
        assert!(!is_gemini_browser_title("geminis - x"));
    }

    #[test]
    fn test_rect_to_norm_clamps() {
        let win = CaptureRect::new(100, 100, 200, 100);
        assert_eq!(rect_to_norm(CaptureRect::new(150, 150, 100, 50), win), [0.25, 0.5, 0.5, 0.5]);
        assert_eq!(rect_to_norm(CaptureRect::new(0, 500, 1000, 1000), win), [0.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn test_list_visible_windows_respects_limit() {
        assert!(list_visible_windows(0).is_empty());
        assert!(list_visible_windows(3).len() <= 3);
    }

    #[test]
    fn test_focus_null_hwnd_returns_false() {
        assert!(!focus_hwnd_verified(0, 50));
    }
}
