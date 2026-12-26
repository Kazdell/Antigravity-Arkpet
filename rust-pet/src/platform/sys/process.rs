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
    let out = unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return String::new();
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut exe = String::new();
        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                if pe.th32ProcessID == target_pid {
                    let len = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
                    exe = String::from_utf16_lossy(&pe.szExeFile[..len]).to_ascii_lowercase();
                    break;
                }
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        exe
    };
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

