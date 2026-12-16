use std::collections::BTreeMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::platform::gfx::wide_null;

use windows_sys::Win32::Foundation::{
    CloseHandle, GlobalFree, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, MAX_PATH, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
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
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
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
    IsWindowVisible, PostMessageW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW,
    ShowWindow, GWLP_USERDATA, GWLP_WNDPROC, GWL_STYLE, SW_RESTORE, SW_SHOW, WNDPROC, WS_CAPTION,
    WS_THICKFRAME,
};

#[link(name = "user32")]
extern "system" {
    fn AttachThreadInput(idAttach: u32, idAttachTo: u32, fAttach: i32) -> i32;
    fn MessageBeep(uType: u32) -> i32;
    fn SetProcessDPIAware() -> i32;
}

/// Opt into Per-Monitor v2 DPI awareness so multi-monitor coordinates never jump across scaling factors.
pub fn enable_per_monitor_dpi() {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: isize = -4;
    unsafe {
        let u32_mod = GetModuleHandleW(wide_null("user32.dll").as_ptr());
        if !u32_mod.is_null() {
            if let Some(proc_fn) = GetProcAddress(u32_mod, c"SetProcessDpiAwarenessContext".as_ptr().cast()) {
                let func: unsafe extern "system" fn(isize) -> i32 = std::mem::transmute(proc_fn);
                if func(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) != 0 {
                    return;
                }
            }
        }
        SetProcessDPIAware();
    }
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

fn wide_to_string_lossy(buf: &[u16]) -> String {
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

pub fn read_clipboard_text() -> Option<String> {
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let mut result = None;
        let handle = GetClipboardData(CF_UNICODETEXT);
        if !handle.is_null() {
            let ptr = GlobalLock(handle as _) as *const u16;
            if !ptr.is_null() {
                let mut len = 0usize;
                while *ptr.add(len) != 0 && len < 4 * 1024 * 1024 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                result = Some(String::from_utf16_lossy(slice));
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

fn get_process_exe_name(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    unsafe {
        let hproc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if hproc.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 512];
        let mut sz = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(hproc, 0, buf.as_mut_ptr(), &mut sz);
        CloseHandle(hproc);
        if ok == 0 {
            return String::new();
        }
        let full = String::from_utf16_lossy(&buf[..sz as usize]);
        Path::new(&full)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
    }
}

fn force_focus_hwnd(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        } else if IsWindowVisible(hwnd) == 0 {
            ShowWindow(hwnd, SW_SHOW);
        }
        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !fg.is_null() {
            GetWindowThreadProcessId(fg, std::ptr::null_mut())
        } else {
            0
        };
        let mut attached = false;
        if fg_tid != 0 && fg_tid != cur_tid {
            attached = AttachThreadInput(cur_tid, fg_tid, 1) != 0;
        }
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        if attached {
            AttachThreadInput(cur_tid, fg_tid, 0);
        }
    }
}

pub fn find_antigravity_exe() -> Option<PathBuf> {
    let local_app = std::env::var("LOCALAPPDATA").ok().or_else(|| {
        std::env::var("USERPROFILE")
            .ok()
            .map(|p| format!(r"{p}\AppData\Local"))
    })?;
    let base = PathBuf::from(local_app);
    let candidates = [
        base.join("Programs").join("antigravity").join("Antigravity.exe"),
        base.join("Programs").join("Antigravity").join("Antigravity.exe"),
        base.join("antigravity").join("Antigravity.exe"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

#[allow(dead_code)]
pub fn is_antigravity_open() -> bool {
    struct Ctx {
        own_pid: u32,
        found: bool,
    }
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
        let ctx = &mut *(lparam as *mut Ctx);
        if IsWindowVisible(hwnd) == 0 || GetWindowTextLengthW(hwnd) <= 0 {
            return 1;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || pid == ctx.own_pid {
            return 1;
        }
        if get_process_exe_name(pid) == "antigravity.exe" {
            ctx.found = true;
            return 0;
        }
        1
    }
    let mut ctx = Ctx {
        own_pid: std::process::id(),
        found: false,
    };
    unsafe {
        EnumWindows(Some(enum_cb), &mut ctx as *mut Ctx as LPARAM);
    }
    ctx.found
}

struct FocusEnumCtx {
    own_pid: u32,
    matches: Vec<(i32, HWND)>,
}

unsafe fn classify_antigravity_window(hwnd: HWND, own_pid: u32) -> Option<(i32, HWND)> {
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == 0 || pid == own_pid {
        return None;
    }
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return None;
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    GetWindowTextW(hwnd, buf.as_mut_ptr(), len + 1);
    let title = wide_to_string_lossy(&buf).trim().to_string();
    if title.is_empty() {
        return None;
    }
    let exe = get_process_exe_name(pid);
    if matches!(
        exe.as_str(),
        "chrome.exe" | "msedge.exe" | "firefox.exe" | "brave.exe" | "opera.exe" | "python.exe" | "pythonw.exe"
    ) {
        return None;
    }
    let visible = IsWindowVisible(hwnd) != 0;
    if exe.contains("antigravity") {
        return Some((if visible { 0 } else { 1 }, hwnd));
    }
    if visible && title.to_ascii_lowercase().contains("antigravity") {
        return Some((2, hwnd));
    }
    None
}

unsafe extern "system" fn enum_antigravity_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
    let ctx = &mut *(lparam as *mut FocusEnumCtx);
    if let Some(item) = classify_antigravity_window(hwnd, ctx.own_pid) {
        ctx.matches.push(item);
    }
    1
}

pub fn focus_antigravity_window() -> bool {
    let mut ctx = FocusEnumCtx {
        own_pid: std::process::id(),
        matches: Vec::new(),
    };
    unsafe {
        EnumWindows(Some(enum_antigravity_cb), &mut ctx as *mut FocusEnumCtx as LPARAM);
    }
    if ctx.matches.is_empty() {
        return false;
    }
    ctx.matches.sort_by_key(|m| m.0);
    force_focus_hwnd(ctx.matches[0].1);
    true
}

pub fn wake_or_focus_antigravity() -> bool {
    if focus_antigravity_window() {
        return true;
    }
    let Some(exe) = find_antigravity_exe() else {
        return false;
    };
    let parent = exe.parent().unwrap_or_else(|| Path::new("."));
    Command::new(&exe)
        .current_dir(parent)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .is_ok()
}

pub fn find_gemini_app_exe() -> Option<PathBuf> {
    let local_app = std::env::var("LOCALAPPDATA").ok().or_else(|| {
        std::env::var("USERPROFILE")
            .ok()
            .map(|p| format!(r"{p}\AppData\Local"))
    })?;
    let base = PathBuf::from(local_app);
    let candidates = [
        base.join("Google").join("Gemini").join("Gemini.exe"),
        base.join("Programs").join("Gemini").join("Gemini.exe"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

unsafe fn classify_gemini_window(hwnd: HWND, own_pid: u32) -> Option<(i32, HWND)> {
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == 0 || pid == own_pid {
        return None;
    }
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return None;
    }
    let exe = get_process_exe_name(pid);
    let visible = IsWindowVisible(hwnd) != 0;
    if exe == "gemini.exe" {
        return Some((if visible { 0 } else { 1 }, hwnd));
    }
    if !visible || (exe != "msedge.exe" && exe != "chrome.exe") {
        return None;
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    GetWindowTextW(hwnd, buf.as_mut_ptr(), len + 1);
    let t_low = wide_to_string_lossy(&buf).trim().to_ascii_lowercase();
    if t_low == "gemini" || t_low == "google gemini" || t_low.starts_with("gemini -") {
        return Some((2, hwnd));
    }
    None
}

unsafe extern "system" fn enum_gemini_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
    let ctx = &mut *(lparam as *mut FocusEnumCtx);
    if let Some(item) = classify_gemini_window(hwnd, ctx.own_pid) {
        ctx.matches.push(item);
    }
    1
}

pub fn focus_gemini_window() -> bool {
    let mut ctx = FocusEnumCtx {
        own_pid: std::process::id(),
        matches: Vec::new(),
    };
    unsafe {
        EnumWindows(Some(enum_gemini_cb), &mut ctx as *mut FocusEnumCtx as LPARAM);
    }
    if ctx.matches.is_empty() {
        return false;
    }
    ctx.matches.sort_by_key(|m| m.0);
    force_focus_hwnd(ctx.matches[0].1);
    true
}

pub fn open_external_url(url: &str) -> bool {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return false;
    }
    let op = wide_null("open");
    let wurl = wide_null(trimmed);
    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            wurl.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOW,
        )
    };
    (rc as isize) > 32
}

pub fn open_or_focus_gemini_app() -> (bool, String) {
    if focus_gemini_window() {
        return (true, "focused".to_string());
    }
    if let Some(exe) = find_gemini_app_exe() {
        let parent = exe.parent().unwrap_or_else(|| Path::new("."));
        if Command::new(&exe)
            .current_dir(parent)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .spawn()
            .is_ok()
        {
            return (true, "launched".to_string());
        }
    }
    if open_external_url(GEMINI_WEB_URL) {
        (true, "browser".to_string())
    } else {
        (false, "failed".to_string())
    }
}

pub fn handoff_prompt_to_gemini(prompt: &str) -> (bool, String) {
    let body = prompt.trim();
    if !body.is_empty() {
        write_clipboard_text(body);
    }
    open_or_focus_gemini_app()
}

pub fn play_subtle_chime() {
    std::thread::spawn(|| unsafe {
        MessageBeep(MB_ICONASTERISK);
    });
}

unsafe extern "system" fn browse_folder_cb(
    hwnd: HWND,
    msg: u32,
    _lparam: LPARAM,
    data: LPARAM,
) -> i32 {
    if msg == BFFM_INITIALIZED && data != 0 {
        SendMessageW(hwnd, BFFM_SETSELECTIONW, 1 as WPARAM, data);
    }
    0
}

unsafe fn pidl_to_path(pidl: *mut ITEMIDLIST) -> Option<String> {
    if pidl.is_null() {
        return None;
    }
    let mut path_buf = [0u16; 1024];
    let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr());
    CoTaskMemFree(pidl as _);
    if ok == 0 {
        return None;
    }
    let s = wide_to_string_lossy(&path_buf);
    (!s.is_empty()).then_some(s)
}

unsafe fn run_pick_folder_dialog(init: &str, ttl: &str) -> Option<String> {
    let hr = CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED as u32);
    let init_w = (!init.is_empty()).then(|| wide_null(init));
    let title_w = wide_null(if ttl.is_empty() { "Select Folder" } else { ttl });

    let mut display = [0u16; MAX_PATH as usize];
    let mut bi: BROWSEINFOW = std::mem::zeroed();
    bi.pszDisplayName = display.as_mut_ptr();
    bi.lpszTitle = title_w.as_ptr();
    bi.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
    if let Some(ref iw) = init_w {
        bi.lpfn = Some(browse_folder_cb);
        bi.lParam = iw.as_ptr() as LPARAM;
    }

    let pidl: *mut ITEMIDLIST = SHBrowseForFolderW(&bi);
    let out = pidl_to_path(pidl);
    if hr >= 0 {
        CoUninitialize();
    }
    out
}

pub fn pick_folder_dialog(initial_dir: &str, title: &str) -> Option<String> {
    let init = initial_dir.trim().to_string();
    let ttl = title.trim().to_string();
    std::thread::spawn(move || unsafe { run_pick_folder_dialog(&init, &ttl) })
        .join()
        .ok()
        .flatten()
}

fn find_agy_in_local_app() -> Option<PathBuf> {
    let local_app = std::env::var("LOCALAPPDATA").ok().or_else(|| {
        std::env::var("USERPROFILE")
            .ok()
            .map(|p| format!(r"{p}\AppData\Local"))
    })?;
    let cand = PathBuf::from(local_app).join("agy").join("bin").join("agy.exe");
    cand.is_file().then_some(cand)
}

fn find_agy_in_path() -> Option<PathBuf> {
    let path_var = std::env::var("PATH").ok()?;
    for dir in std::env::split_paths(&path_var) {
        for name in ["agy.exe", "agy.cmd"] {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

pub fn find_agy_executable() -> Option<PathBuf> {
    find_agy_in_local_app().or_else(find_agy_in_path)
}

fn extract_frontmatter_block(head: &str) -> Option<&str> {
    let after_start = head.strip_prefix("---")?;
    let rest = after_start.trim_start_matches(['\r', '\n']);
    let end_idx = rest.find("\n---")?;
    Some(&rest[..end_idx])
}

fn strip_yaml_quotes(val: &str) -> Option<String> {
    let clean = val.trim().trim_matches(|c| c == '\'' || c == '"');
    (!clean.is_empty()).then(|| clean.to_string())
}

fn parse_skill_frontmatter(skill_md: &Path) -> (String, String) {
    let fallback_name = skill_md
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("skill")
        .to_string();
    let Ok(raw) = std::fs::read_to_string(skill_md) else {
        return (fallback_name, String::new());
    };
    let head: String = raw.chars().take(1800).collect();
    let mut name = fallback_name;
    let mut desc = String::new();

    if let Some(block) = extract_frontmatter_block(&head) {
        for line in block.lines() {
            let l = line.trim();
            if let Some(v) = l.strip_prefix("name:") {
                name = strip_yaml_quotes(v).unwrap_or(name);
            } else if let Some(v) = l.strip_prefix("description:") {
                desc = strip_yaml_quotes(v).unwrap_or(desc);
            }
        }
    }

    if desc.chars().count() > 54 {
        let truncated: String = desc.chars().take(53).collect();
        desc = format!("{truncated}…");
    }
    (name, desc)
}

fn collect_skill_roots(cwd: &str) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if !cwd.trim().is_empty() {
        roots.push(Path::new(cwd).join(".agents").join("skills"));
    }
    let Ok(profile) = std::env::var("USERPROFILE") else {
        return roots;
    };
    let home = PathBuf::from(profile);
    roots.push(home.join(".gemini").join("antigravity").join("builtin").join("skills"));
    let plugins_dir = home.join(".gemini").join("config").join("plugins");
    if let Ok(rd) = std::fs::read_dir(plugins_dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                roots.push(p.join("skills"));
            }
        }
    }
    roots
}

fn scan_skill_root(
    root: &Path,
    seen_keys: &std::collections::HashSet<String>,
    disk: &mut BTreeMap<String, String>,
) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        let md = p.join("SKILL.md");
        if !p.is_dir() || !md.is_file() {
            continue;
        }
        let (name, desc) = parse_skill_frontmatter(&md);
        let key = name.to_ascii_lowercase();
        if !seen_keys.contains(&key) && !disk.contains_key(&key) {
            disk.insert(name, desc);
        }
    }
}

pub fn discover_skills(cwd: &str) -> Vec<(String, String)> {
    let mut builtins: Vec<(String, String)> = Vec::new();
    let mut seen_keys = std::collections::HashSet::new();
    for (cmd, desc) in BUILTIN_SLASH_COMMANDS {
        builtins.push(((*cmd).to_string(), (*desc).to_string()));
        seen_keys.insert(cmd.to_ascii_lowercase());
    }

    let mut disk: BTreeMap<String, String> = BTreeMap::new();
    for root in collect_skill_roots(cwd) {
        scan_skill_root(&root, &seen_keys, &mut disk);
    }

    let mut rest: Vec<(String, String)> = disk.into_iter().collect();
    rest.sort_by_key(|a| a.0.to_ascii_lowercase());
    builtins.extend(rest);
    builtins.truncate(30);
    builtins
}

/// Open an existing local directory in Windows Explorer without invoking a shell.
pub fn open_folder_in_explorer(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return false;
    }
    let p = Path::new(trimmed);
    if !p.exists() {
        return false;
    }
    Command::new("explorer.exe").arg(p).spawn().is_ok()
}

fn process_exe_name_by_pid(target_pid: u32) -> String {
    if target_pid == 0 {
        return String::new();
    }
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return String::new();
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut out = String::new();
        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                if pe.th32ProcessID == target_pid {
                    let len = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
                    out = String::from_utf16_lossy(&pe.szExeFile[..len]).to_ascii_lowercase();
                    break;
                }
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        out
    }
}

unsafe fn is_ignored_window_class(fg: HWND) -> bool {
    let mut cls = [0u16; 128];
    let clen = GetClassNameW(fg, cls.as_mut_ptr(), 128);
    if clen <= 0 {
        return false;
    }
    let cname = String::from_utf16_lossy(&cls[..clen as usize]);
    matches!(
        cname.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TaskListThumbnailWnd"
            | "MultitaskingViewFrame"
            | "ForegroundStaging"
            | "Windows.UI.Core.CoreWindow"
    )
}

fn is_ignored_fullscreen_exe(pid: u32) -> bool {
    let exe = process_exe_name_by_pid(pid);
    matches!(
        exe.as_str(),
        "antigravity.exe"
            | "code.exe"
            | "explorer.exe"
            | "shellexperiencehost.exe"
            | "startmenuexperiencehost.exe"
            | "searchhost.exe"
            | "searchapp.exe"
            | "textinputhost.exe"
            | "lockapp.exe"
            | "wallpaper32.exe"
            | "wallpaper64.exe"
            | "lively.exe"
            | "rainmeter.exe"
            | "rust-pet.exe"
            | "msedgewebview2.exe"
            | "python.exe"
            | "pythonw.exe"
    )
}

unsafe fn window_covers_monitor(fg: HWND) -> bool {
    let mut rc: RECT = std::mem::zeroed();
    let hr = DwmGetWindowAttribute(
        fg,
        DWMWA_EXTENDED_FRAME_BOUNDS as u32,
        &mut rc as *mut _ as *mut _,
        std::mem::size_of::<RECT>() as u32,
    );
    if hr != 0 && GetWindowRect(fg, &mut rc) == 0 {
        return false;
    }
    let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
    if hmon.is_null() {
        return false;
    }
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(hmon, &mut mi) == 0 {
        return false;
    }
    let m = mi.rcMonitor;
    rc.left <= m.left && rc.top <= m.top && rc.right >= m.right && rc.bottom >= m.bottom
}

/// Detects true fullscreen video/games/presentations while NEVER hiding on
/// Antigravity, VS Code, Explorer desktop, or normal maximized windows
/// (including when Windows Auto-Hide Taskbar expands work area to full monitor).
pub fn is_fullscreen_app_active(self_hwnd: HWND) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null()
            || fg == self_hwnd
            || fg == GetDesktopWindow()
            || fg == GetShellWindow()
            || IsWindowVisible(fg) == 0
            || IsIconic(fg) != 0
        {
            return false;
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(fg, &mut pid);
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        if is_ignored_window_class(fg) || is_ignored_fullscreen_exe(pid) {
            return false;
        }

        // True exclusive D3D fullscreen game (3) or Windows Presentation Mode (4)
        let mut quns: i32 = 0;
        if SHQueryUserNotificationState(&mut quns) == 0 && (quns == 3 || quns == 4) {
            return true;
        }

        // Normal maximized desktop windows (Edge, Chrome, Discord, Terminal...) keep
        // WS_CAPTION or WS_THICKFRAME even with Taskbar Auto-Hide enabled; true fullscreen strips them.
        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        if (style & WS_CAPTION) == WS_CAPTION || (style & WS_THICKFRAME) != 0 {
            return false;
        }

        window_covers_monitor(fg)
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct WakeSender<T> {
    tx: std::sync::mpsc::Sender<T>,
    hwnd: usize,
    msg_id: u32,
}

#[allow(dead_code)]
impl<T> WakeSender<T> {
    pub fn new(tx: std::sync::mpsc::Sender<T>, hwnd: usize, msg_id: u32) -> Self {
        Self { tx, hwnd, msg_id }
    }

    pub fn send(&self, val: T) -> bool {
        if self.tx.send(val).is_err() {
            return false;
        }
        if self.hwnd != 0 {
            unsafe {
                PostMessageW(self.hwnd as HWND, self.msg_id, 0, 0);
            }
        }
        true
    }
}

#[allow(dead_code)]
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

#[allow(dead_code)]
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

pub fn is_antigravity_running() -> bool {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return false;
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                let len = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
                let name = String::from_utf16_lossy(&pe.szExeFile[..len]).to_ascii_lowercase();
                if name == "antigravity.exe" {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const STARTUP_VALUE_NAME: &str = "AntigravityPetCompanion";

pub fn is_windows_startup_pointing_here() -> bool {
    unsafe {
        let sub = wide_null(RUN_SUBKEY);
        let val = wide_null(STARTUP_VALUE_NAME);
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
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
            return false;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        let s = String::from_utf16_lossy(&buf[..len]).to_ascii_lowercase();
        s.contains("rust-pet.exe")
    }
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
        }
        RegCloseKey(hkey);
    }
}

#[allow(dead_code)]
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
#[allow(dead_code)]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fullscreen_ignores_null_self_safely() {
        // Should never panic when called even if foreground is null/shell
        let _ = is_fullscreen_app_active(std::ptr::null_mut());
    }

    #[test]
    fn test_parse_hotkey_spec() {
        assert_eq!(parse_hotkey_spec("Alt+Space"), (MOD_ALT | MOD_NOREPEAT, 0x20));
        assert_eq!(
            parse_hotkey_spec("Ctrl+Shift+G"),
            (MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, b'G' as u32)
        );
        assert_eq!(
            parse_hotkey_spec("Ctrl+Alt+Space"),
            (MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 0x20)
        );
        assert_eq!(parse_hotkey_spec("Win+F12"), (MOD_WIN | MOD_NOREPEAT, 0x7B));
        assert_eq!(parse_hotkey_spec("off"), (0, 0));
        assert_eq!(parse_hotkey_spec(""), (0, 0));
    }

    #[test]
    fn test_discover_skills_includes_builtins_and_caps_at_30() {
        let skills = discover_skills("");
        assert!(!skills.is_empty());
        assert!(skills.len() <= 30);
        assert!(skills.iter().any(|(n, _)| n == "compact"));
        assert!(skills.iter().any(|(n, _)| n == "plan"));
    }
}
