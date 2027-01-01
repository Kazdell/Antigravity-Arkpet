use super::*;

pub struct SingleInstanceGuard(HANDLE);

impl SingleInstanceGuard {
    pub fn acquire(name: &str) -> Result<Self, bool> {
        let wide = wide_null(name);
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, wide.as_ptr());
            if h.is_null() {
                return Err(false);
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(h);
                return Err(true);
            }
            Ok(Self(h))
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

pub struct ChildJobGuard(HANDLE);

unsafe impl Send for ChildJobGuard {}
unsafe impl Sync for ChildJobGuard {}

impl ChildJobGuard {
    /// Force-terminates every process assigned to this Job Object.
    pub fn terminate(&self) {
        if !self.0.is_null() {
            unsafe {
                let _ = TerminateJobObject(self.0, 1);
            }
        }
    }
}

impl Drop for ChildJobGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

pub fn attach_child_kill_on_close(child: &std::process::Child) -> Option<ChildJobGuard> {
    use std::os::windows::io::AsRawHandle;
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return None;
        }
        let guard = ChildJobGuard(job);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok_set = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok_set == 0 {
            return None;
        }
        let proc_handle = child.as_raw_handle() as HANDLE;
        if AssignProcessToJobObject(job, proc_handle) == 0 {
            return None;
        }
        Some(guard)
    }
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

pub(crate) fn get_process_exe_name(pid: u32) -> String {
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

pub(super) static LAST_FG_EXE: std::sync::Mutex<(u32, String)> = std::sync::Mutex::new((0, String::new()));

pub(super) fn process_exe_name_by_pid(target_pid: u32) -> String {
    if target_pid == 0 {
        return String::new();
    }
    if let Ok(g) = LAST_FG_EXE.lock() {
        if g.0 == target_pid {
            return g.1.clone();
        }
    }
    // P2-01 + P2-07: O(1) QueryFullProcessImageNameW fast path; fallback to SP-1 cached snapshot.
    crate::platform::sys::proc_cache::global_process_cache().invalidate_if_fg_changed(target_pid);
    let mut out = get_process_exe_name(target_pid);
    if out.is_empty() {
        let snap = crate::platform::sys::proc_cache::global_process_cache().snapshot();
        if let Some(entry) = snap.iter().find(|e| e.pid == target_pid) {
            out = entry.exe_lower.to_string();
        }
    }
    if let Ok(mut g) = LAST_FG_EXE.lock() {
        *g = (target_pid, out.clone());
    }
    out
}

pub(super) unsafe fn is_ignored_window_class(fg: HWND) -> bool {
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

pub(super) fn is_ignored_fullscreen_exe(pid: u32) -> bool {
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

pub(super) unsafe fn window_covers_monitor(fg: HWND) -> bool {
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
/// Cooldown window (ms) for caching fullscreen detection results (Sprint 1.8 M-UI-02).
pub const FULLSCREEN_CACHE_COOLDOWN_MS: u64 = 1_500;

static FULLSCREEN_STATE_CACHE: std::sync::Mutex<Option<(std::time::Instant, usize, bool)>> =
    std::sync::Mutex::new(None);

/// Pure classification helper for fullscreen detection (testable without Win32 handles).
///
/// - `QUNS_RUNNING_D3D_FULL_SCREEN` (3) or `QUNS_PRESENTATION_MODE` (4) -> hide immediately.
/// - `QUNS_BUSY` (2) -> hide only when the foreground window covers the full monitor rect.
/// - Otherwise, normal maximized windows with `WS_CAPTION` or `WS_THICKFRAME` stay visible;
///   borderless windows covering the full monitor rect hide the pet.
#[inline]
pub(crate) fn classify_fullscreen_state(
    quns_ok: bool,
    quns: i32,
    has_window_chrome: bool,
    covers_monitor: bool,
) -> bool {
    if quns_ok && (quns == 3 || quns == 4) {
        return true;
    }
    if quns_ok && quns == 2 {
        return covers_monitor;
    }
    if has_window_chrome {
        return false;
    }
    covers_monitor
}

#[inline]
pub(crate) fn should_reuse_fullscreen_cache(
    elapsed_ms: u128,
    cached_hwnd: usize,
    req_hwnd: usize,
) -> bool {
    cached_hwnd == req_hwnd && elapsed_ms < u128::from(FULLSCREEN_CACHE_COOLDOWN_MS)
}

/// Clears the cached fullscreen detection result so the next query probes Win32 immediately.
pub fn invalidate_fullscreen_cache() {
    if let Ok(mut guard) = FULLSCREEN_STATE_CACHE.lock() {
        *guard = None;
    }
}

/// Cached wrapper around `is_fullscreen_app_active` with a 1.5s cooldown window.
pub fn cached_fullscreen_app_active(self_hwnd: HWND) -> bool {
    let key = self_hwnd as usize;
    let now = std::time::Instant::now();
    if let Ok(guard) = FULLSCREEN_STATE_CACHE.lock() {
        if let Some((ts, cached_key, active)) = *guard {
            if should_reuse_fullscreen_cache(now.duration_since(ts).as_millis(), cached_key, key) {
                return active;
            }
        }
    }
    let active = is_fullscreen_app_active(self_hwnd);
    if let Ok(mut guard) = FULLSCREEN_STATE_CACHE.lock() {
        *guard = Some((now, key, active));
    }
    active
}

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

        let mut quns: i32 = 0;
        let quns_ok = SHQueryUserNotificationState(&mut quns) == 0;
        if quns_ok && (quns == 3 || quns == 4) {
            return true;
        }

        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        let has_chrome = (style & WS_CAPTION) == WS_CAPTION || (style & WS_THICKFRAME) != 0;
        if !(quns_ok && quns == 2) && has_chrome {
            return false;
        }

        let covers = window_covers_monitor(fg);
        classify_fullscreen_state(quns_ok, quns, has_chrome, covers)
    }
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

/// Waits up to `timeout_ms` for process `pid` to exit.
/// Returns `true` if the process already exited or signaled before the timeout.
#[cfg(all(windows, test))]
pub fn wait_pid_exit(pid: u32, timeout_ms: u32) -> bool {
    const PROCESS_SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_OBJECT_0: u32 = 0;
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return true;
        }
        let res = windows_sys::Win32::System::Threading::WaitForSingleObject(handle, timeout_ms);
        CloseHandle(handle);
        res == WAIT_OBJECT_0
    }
}

#[cfg(test)]
mod fullscreen_tests {
    use super::*;

    #[test]
    fn quns_d3d_and_presentation_always_trigger_fullscreen() {
        assert!(classify_fullscreen_state(true, 3, true, false));
        assert!(classify_fullscreen_state(true, 4, true, false));
    }

    #[test]
    fn quns_busy_requires_monitor_coverage() {
        assert!(classify_fullscreen_state(true, 2, true, true));
        assert!(!classify_fullscreen_state(true, 2, false, false));
    }

    #[test]
    fn normal_maximized_window_with_chrome_never_hides_pet() {
        assert!(!classify_fullscreen_state(true, 5, true, true));
        assert!(!classify_fullscreen_state(false, 0, true, true));
    }

    #[test]
    fn borderless_fullscreen_without_chrome_triggers_when_covering_monitor() {
        assert!(classify_fullscreen_state(true, 5, false, true));
        assert!(!classify_fullscreen_state(true, 5, false, false));
    }

    #[test]
    fn fullscreen_cache_cooldown_respects_hwnd_and_1500ms_window() {
        assert!(should_reuse_fullscreen_cache(0, 42, 42));
        assert!(should_reuse_fullscreen_cache(1_499, 42, 42));
        assert!(!should_reuse_fullscreen_cache(1_500, 42, 42));
        assert!(!should_reuse_fullscreen_cache(100, 42, 99));
    }
}
