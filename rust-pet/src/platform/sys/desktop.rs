use super::*;

pub(crate) fn force_focus_hwnd(hwnd: HWND) {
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

pub(super) struct FocusEnumCtx {
    own_pid: u32,
    matches: Vec<(i32, HWND)>,
}

pub(super) unsafe fn classify_antigravity_window(hwnd: HWND, own_pid: u32) -> Option<(i32, HWND)> {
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

pub(super) unsafe extern "system" fn enum_antigravity_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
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

pub(crate) unsafe fn classify_gemini_window(hwnd: HWND, own_pid: u32) -> Option<(i32, HWND)> {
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

pub(super) unsafe extern "system" fn enum_gemini_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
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

#[allow(dead_code)]
pub fn handoff_prompt_to_gemini(prompt: &str) -> (bool, String) {
    handoff_prompt_to_gemini_opts(prompt, false, false)
}

/// Clipboard + focus Gemini; with `auto_paste` the verified-focus semantic path pastes (and may press Enter).
/// A result detail starting with `NOT_PASTED` means the prompt stayed on the clipboard only.
pub fn handoff_prompt_to_gemini_opts(prompt: &str, auto_paste: bool, auto_enter: bool) -> (bool, String) {
    let body = prompt.trim();
    if auto_paste && !body.is_empty() {
        use crate::core::desktop_control::semantic::{execute_semantic, SystemPlatform};
        use crate::core::desktop_control::state::SemanticAction;
        let action = SemanticAction::GeminiHandoff { prompt: body.to_string(), auto_paste, auto_enter };
        return match execute_semantic(&mut SystemPlatform, &action) {
            Ok(msg) => (true, msg),
            Err(e) => (false, e.to_string()),
        };
    }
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

pub(super) unsafe extern "system" fn browse_folder_cb(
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

pub(super) unsafe fn pidl_to_path(pidl: *mut ITEMIDLIST) -> Option<String> {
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

pub(super) unsafe fn run_pick_folder_dialog(init: &str, ttl: &str) -> Option<String> {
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

/// Queries `(exe_name, window_title)` for an arbitrary top-level HWND.
pub fn query_window_identity(hwnd: HWND) -> (String, String) {
    if hwnd.is_null() {
        return (String::new(), String::new());
    }
    unsafe {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let exe = if pid != 0 { get_process_exe_name(pid) } else { String::new() };
        let len = GetWindowTextLengthW(hwnd);
        let title = if len > 0 {
            let mut buf = vec![0u16; (len + 1) as usize];
            GetWindowTextW(hwnd, buf.as_mut_ptr(), len + 1);
            wide_to_string_lossy(&buf).trim().to_string()
        } else {
            String::new()
        };
        (exe, title)
    }
}

/// Returns `true` if `hwnd` matches any exe name or title substring in `blacklist`.
pub fn is_hwnd_blacklisted(hwnd: HWND, blacklist: &[String]) -> bool {
    if blacklist.is_empty() {
        return false;
    }
    let (exe, title) = query_window_identity(hwnd);
    crate::engine::physics::is_window_blacklisted(&exe, &title, blacklist)
}

