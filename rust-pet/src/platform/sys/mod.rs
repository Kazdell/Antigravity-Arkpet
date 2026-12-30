use std::collections::BTreeMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::platform::gfx::wide_null;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, GlobalFree, BOOL, ERROR_ALREADY_EXISTS, HANDLE, HWND,
    INVALID_HANDLE_VALUE, LPARAM, LRESULT, MAX_PATH, POINT, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HDC, HMONITOR,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows_sys::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, RegisterHotKey, UnregisterHotKey, LASTINPUTINFO, MOD_ALT, MOD_CONTROL,
    MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};
use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
use windows_sys::Win32::UI::Shell::{
    SHBrowseForFolderW, SHGetPathFromIDListW, SHQueryUserNotificationState, ShellExecuteW,
    BFFM_INITIALIZED, BFFM_SETSELECTIONW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CallWindowProcW, DefWindowProcW, EnumWindows, GetClassNameW,
    GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindowLongPtrW, GetWindowLongW,
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, SendMessageW, SetForegroundWindow, SetWindowLongPtrW,
    ShowWindow, GWLP_USERDATA, GWLP_WNDPROC, GWL_STYLE, SW_RESTORE, SW_SHOW, WNDPROC, WS_CAPTION,
    WS_THICKFRAME,
};

#[link(name = "user32")]
extern "system" {
    fn AttachThreadInput(idAttach: u32, idAttachTo: u32, fAttach: i32) -> i32;
    fn MessageBeep(uType: u32) -> i32;
    fn SetProcessDPIAware() -> i32;
}

const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn OpenProcess(
        dwDesiredAccess: u32,
        bInheritHandle: i32,
        dwProcessId: u32,
    ) -> windows_sys::Win32::Foundation::HANDLE;
    fn QueryFullProcessImageNameW(
        hProcess: windows_sys::Win32::Foundation::HANDLE,
        dwFlags: u32,
        lpExeName: *mut u16,
        lpdwSize: *mut u32,
    ) -> i32;
}

const CF_UNICODETEXT: u32 = 13;
const MB_ICONASTERISK: u32 = 0x0000_0040;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

const GEMINI_WEB_URL: &str = "https://gemini.google.com/app";

pub const BUILTIN_SLASH_COMMANDS: &[(&str, &str)] = &[
    ("gemini", "Ask Gemini Windows App directly"),
    ("note", "Save a local personal note: /note <text>"),
    ("notes", "Show your saved personal notes"),
    ("remind", "Set a Desktop Pet reminder: /remind 15m <title>"),
    ("reminders", "List upcoming personal reminders"),
    ("timer", "Local focus timer: /timer 25 [label]"),
    ("compact", "Summarize & compact current context window"),
    ("plan", "Step-by-step architecture plan before coding"),
    ("goal", "Thorough long-running autonomous execution"),
    ("grill-me", "Interactive interview to resolve design decisions"),
    ("boost", "Deep reasoning, multi-angle review & verification"),
    ("handover", "Pack session handover summary & next prompt"),
    ("learn", "Persist corrections or setup as reusable rules"),
    ("schedule", "Create one-shot timer or recurring cron job"),
];

pub(crate) fn wide_to_string_lossy(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn parse_hotkey_mod(part: &str) -> Option<u32> {
    match part {
        "alt" | "menu" => Some(MOD_ALT),
        "ctrl" | "control" => Some(MOD_CONTROL),
        "shift" => Some(MOD_SHIFT),
        "win" | "super" | "meta" => Some(MOD_WIN),
        _ => None,
    }
}

fn parse_hotkey_vk(part: &str) -> Option<u32> {
    const NAMED_VKS: &[(&str, u32)] = &[
        ("space", 0x20),
        ("enter", 0x0D),
        ("return", 0x0D),
        ("tab", 0x09),
        ("esc", 0x1B),
        ("escape", 0x1B),
        ("backspace", 0x08),
        ("back", 0x08),
        ("delete", 0x2E),
        ("del", 0x2E),
        ("insert", 0x2D),
        ("ins", 0x2D),
        ("home", 0x24),
        ("end", 0x23),
        ("up", 0x26),
        ("down", 0x28),
        ("left", 0x25),
        ("right", 0x27),
    ];
    if let Some(&(_, vk)) = NAMED_VKS.iter().find(|&&(k, _)| k == part) {
        return Some(vk);
    }
    if let Some(n) = part.strip_prefix('f').and_then(|s| s.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + (n - 1));
        }
    }
    if part.len() == 1 {
        let ch = part.as_bytes()[0];
        return match ch {
            b'a'..=b'z' => Some((ch - b'a' + b'A') as u32),
            b'0'..=b'9' => Some(ch as u32),
            _ => None,
        };
    }
    None
}

/// Parses a hotkey specification such as "Alt+Space", "Ctrl+Shift+G", or "Ctrl+Alt+Space".
/// Returns `(modifiers_with_MOD_NOREPEAT, vk)`, or `(0, 0)` if disabled/invalid.
pub fn parse_hotkey_spec(spec: &str) -> (u32, u32) {
    let trimmed = spec.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("off") || trimmed.eq_ignore_ascii_case("none") {
        return (0, 0);
    }

    let mut mods: u32 = 0;
    let mut vk: u32 = 0;

    for raw_part in trimmed.split('+') {
        let part = raw_part.trim().to_ascii_lowercase();
        if part.is_empty() {
            continue;
        }
        if let Some(m) = parse_hotkey_mod(&part) {
            mods |= m;
        } else if let Some(k) = parse_hotkey_vk(&part) {
            vk = k;
        }
    }

    if vk == 0 {
        return (0, 0);
    }
    (mods | MOD_NOREPEAT, vk)
}

pub fn register_global_hotkey(hwnd: HWND, id: i32, spec: &str) -> bool {
    let (mods, vk) = parse_hotkey_spec(spec);
    if vk == 0 {
        return false;
    }
    unsafe { RegisterHotKey(hwnd, id, mods, vk) != 0 }
}

pub fn unregister_global_hotkey(hwnd: HWND, id: i32) {
    unsafe {
        UnregisterHotKey(hwnd, id);
    }
}

/// Returns the primary monitor work-area rectangle (above taskbar).
pub fn primary_monitor_work_rect() -> RECT {
    let mut mi: MONITORINFO = unsafe { std::mem::zeroed() };
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
            return mi.rcWork;
        }
    }
    RECT { left: 0, top: 0, right: 1920, bottom: 1040 }
}

/// Enumerates all display monitor work-area rectangles sorted left-to-right, then top-to-bottom.
pub fn enumerate_monitor_work_rects() -> Vec<RECT> {
    unsafe extern "system" fn cb(hmon: HMONITOR, _hdc: HDC, _rc: *mut RECT, lparam: LPARAM) -> BOOL {
        let out = &mut *(lparam as *mut Vec<RECT>);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(hmon, &mut mi) != 0 {
            out.push(mi.rcWork);
        }
        1
    }
    let mut rects: Vec<RECT> = Vec::new();
    unsafe {
        EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(cb), &mut rects as *mut Vec<RECT> as LPARAM);
    }
    rects.sort_by_key(|r| (r.left, r.top));
    rects
}

pub fn read_clipboard_text() -> Option<String> {
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let mut result = None;
        let handle = GetClipboardData(CF_UNICODETEXT);
        if !handle.is_null() {
            let byte_len = GlobalSize(handle as _);
            let max_u16 = (byte_len / std::mem::size_of::<u16>()).min(4 * 1024 * 1024);
            let ptr = GlobalLock(handle as _) as *const u16;
            if !ptr.is_null() {
                if max_u16 > 0 {
                    let raw = std::slice::from_raw_parts(ptr, max_u16);
                    let len = raw.iter().position(|&c| c == 0).unwrap_or(max_u16);
                    result = Some(String::from_utf16_lossy(&raw[..len]));
                }
                GlobalUnlock(handle as _);
            }
        }
        CloseClipboard();
        result
    }
}

pub fn write_clipboard_text(text: &str) -> bool {
    let wide = wide_null(text);
    let byte_len = wide.len() * std::mem::size_of::<u16>();
    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            return false;
        }
        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            GlobalFree(hmem);
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        GlobalUnlock(hmem);

        if OpenClipboard(std::ptr::null_mut()) == 0 {
            GlobalFree(hmem);
            return false;
        }
        EmptyClipboard();
        let set_res = SetClipboardData(CF_UNICODETEXT, hmem as _);
        CloseClipboard();
        if set_res.is_null() {
            GlobalFree(hmem);
            return false;
        }
        true
    }
}

pub unsafe fn call_orig_wnd_proc(
    orig: WNDPROC,
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if orig.is_some() {
        CallWindowProcW(orig, hwnd, msg, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

pub unsafe fn restore_and_drop_edit_subclass<T>(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    ptr: *mut T,
    orig: WNDPROC,
) -> LRESULT {
    SetWindowLongPtrW(
        hwnd,
        GWLP_WNDPROC,
        orig.map(|f| f as usize as isize).unwrap_or(0),
    );
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    drop(Box::from_raw(ptr));
    call_orig_wnd_proc(orig, hwnd, msg, wparam, lparam)
}

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const STARTUP_APPROVED_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const STARTUP_VALUE_NAME: &str = "AntigravityPetCompanion";

pub(crate) fn parse_startup_exe_path(raw: &str) -> Option<PathBuf> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix('"') {
        let exe = rest.split('"').next().unwrap_or("").trim();
        return (!exe.is_empty()).then(|| PathBuf::from(exe));
    }
    let lower = s.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find(".exe") {
        let end = search_from + rel + 4;
        if s[end..].is_empty()
            || s[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_whitespace())
        {
            return Some(PathBuf::from(s[..end].trim()));
        }
        search_from = end;
    }
    let first = s.split_whitespace().next().unwrap_or("");
    (!first.is_empty()).then(|| PathBuf::from(first))
}

pub(crate) fn paths_match(a: &Path, b: &Path) -> bool {
    if let (Ok(ca), Ok(cb)) = (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        return ca == cb;
    }
    let norm = |p: &Path| -> String {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

fn read_run_registry_cmd() -> Option<String> {
    unsafe {
        let sub = wide_null(RUN_SUBKEY);
        let val = wide_null(STARTUP_VALUE_NAME);
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }
        let mut buf = [0u16; 512];
        let mut sz = (buf.len() * 2) as u32;
        let rc = RegQueryValueExW(
            hkey,
            val.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut u8,
            &mut sz,
        );
        RegCloseKey(hkey);
        if rc != 0 {
            return None;
        }
        let chars = (sz as usize / 2).min(buf.len());
        let len = buf[..chars].iter().position(|&c| c == 0).unwrap_or(chars);
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

fn is_startup_disabled_in_task_manager() -> bool {
    unsafe {
        let sub = wide_null(STARTUP_APPROVED_SUBKEY);
        let val = wide_null(STARTUP_VALUE_NAME);
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }
        let mut buf = [0u8; 32];
        let mut sz = buf.len() as u32;
        let rc = RegQueryValueExW(
            hkey,
            val.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            &mut sz,
        );
        RegCloseKey(hkey);
        rc == 0 && sz >= 1 && (buf[0] & 1) == 1
    }
}

fn clear_startup_approved_override() {
    unsafe {
        let sub = wide_null(STARTUP_APPROVED_SUBKEY);
        let val = wide_null(STARTUP_VALUE_NAME);
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_WRITE, &mut hkey) == 0 {
            RegDeleteValueW(hkey, val.as_ptr());
            RegCloseKey(hkey);
        }
    }
}

pub fn is_windows_startup_pointing_here() -> bool {
    let Some(raw) = read_run_registry_cmd() else {
        return false;
    };
    let Some(reg_exe) = parse_startup_exe_path(&raw) else {
        return false;
    };
    if !reg_exe.is_file() || is_startup_disabled_in_task_manager() {
        return false;
    }
    std::env::current_exe().is_ok_and(|cur| paths_match(&reg_exe, &cur))
}

pub fn set_windows_startup(enabled: bool) {
    unsafe {
        let sub = wide_null(RUN_SUBKEY);
        let val = wide_null(STARTUP_VALUE_NAME);
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_WRITE, &mut hkey) != 0 {
            return;
        }
        if !enabled {
            RegDeleteValueW(hkey, val.as_ptr());
        } else if let Ok(exe) = std::env::current_exe() {
            let cmd = format!("\"{}\"", exe.display());
            let wcmd = wide_null(&cmd);
            RegSetValueExW(
                hkey,
                val.as_ptr(),
                0,
                REG_SZ,
                wcmd.as_ptr() as *const u8,
                (wcmd.len() * 2) as u32,
            );
            clear_startup_approved_override();
        }
        RegCloseKey(hkey);
    }
}

/// Repairs stale or missing `HKCU\...\Run` entry on release launch when Startup is enabled.
/// Pure helper: resolves mutually exclusive startup targets (hkcu_run, elevated_task).
pub fn compute_startup_actions(windows_startup: bool, dev_admin_enabled: bool) -> (bool, bool) {
    match (windows_startup, dev_admin_enabled) {
        (true, true) => (false, true),
        (true, false) => (true, false),
        (false, _) => (false, false),
    }
}

/// Applies an explicit user-initiated Startup / Dev Admin toggle immediately.
pub fn apply_windows_startup_setting(windows_startup: bool, dev_admin_enabled: bool, rt_dir: &Path) -> Result<(), String> {
    let (want_hkcu, want_task) = compute_startup_actions(windows_startup, dev_admin_enabled);
    set_windows_startup(want_hkcu);
    if elevation::is_elevated() {
        elevation::sync_elevated_scheduled_task(want_task, rt_dir)?;
    }
    Ok(())
}

pub fn sync_windows_startup_on_launch(windows_startup: bool, dev_admin_enabled: bool, rt_dir: &Path) -> Result<(), String> {
    let (want_hkcu, want_task) = compute_startup_actions(windows_startup, dev_admin_enabled);
    #[cfg(not(debug_assertions))]
    {
        if want_hkcu {
            if !is_startup_disabled_in_task_manager() && !is_windows_startup_pointing_here() {
                set_windows_startup(true);
            }
        } else if is_windows_startup_pointing_here() {
            set_windows_startup(false);
        }
        if elevation::is_elevated() {
            elevation::sync_elevated_scheduled_task(want_task, rt_dir)?;
        }
    }
    #[cfg(debug_assertions)]
    let _ = (want_hkcu, want_task, rt_dir);
    Ok(())
}

#[cfg(test)]
mod startup_16d_tests {
    use super::compute_startup_actions;
    #[test]
    fn test_16d_startup_actions_mutually_exclusive() {
        assert_eq!(compute_startup_actions(false, false), (false, false));
        assert_eq!(compute_startup_actions(false, true), (false, false));
        assert_eq!(compute_startup_actions(true, false), (true, false));
        assert_eq!(compute_startup_actions(true, true), (false, true));
    }
}

pub unsafe fn install_edit_subclass<T>(
    eh: HWND,
    hook_proc: WNDPROC,
    build_state: impl FnOnce(WNDPROC) -> T,
) {
    if eh.is_null() || GetWindowLongPtrW(eh, GWLP_USERDATA) != 0 {
        return;
    }
    let orig_raw = GetWindowLongPtrW(eh, GWLP_WNDPROC);
    let orig: WNDPROC = std::mem::transmute(orig_raw);
    let boxed = Box::into_raw(Box::new(build_state(orig)));
    SetWindowLongPtrW(eh, GWLP_USERDATA, boxed as isize);
    SetWindowLongPtrW(
        eh,
        GWLP_WNDPROC,
        hook_proc.map(|f| f as usize as isize).unwrap_or(0),
    );
}

/// Returns seconds elapsed since the last OS keyboard or mouse input event.
pub fn os_idle_secs() -> f32 {
    unsafe {
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if GetLastInputInfo(&mut lii) == 0 {
            return 0.0;
        }
        let now = GetTickCount();
        now.wrapping_sub(lii.dwTime) as f32 / 1000.0
    }
}


pub mod audio_voice;
pub mod cleanup;
pub mod elevation;
pub mod memory;
pub mod activity;
pub mod proc_cache;
pub mod ram_worker;
mod desktop;
pub mod audio_wasapi;
pub mod media_gsmtc;
mod process;
mod shell;
#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub use self::desktop::*;
#[allow(unused_imports)]
pub use self::process::*;
#[allow(unused_imports)]
pub use self::shell::*;
