//! Wave 16D (SP-2 rev 1.3): Dev Mode (Admin) elevation, Task Scheduler XML v1.2,
//! and lossless Elevate <-> De-elevate hot-switch helpers.

use std::path::Path;
use std::sync::OnceLock;

pub const ELEVATED_TASK_NAME: &str = "AntigravityArkPetDevAdmin";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffMode {
    None,
    Elevated,
    Deelevated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandoffArgs {
    pub mode: HandoffMode,
    pub wait_pid: Option<u32>,
}

/// Parses `--elevated-handoff`, `--deelevated-handoff`, and `--wait-pid <pid>`.
pub fn parse_handoff_args(args: &[String]) -> HandoffArgs {
    let mut mode = HandoffMode::None;
    let mut wait_pid = None;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--elevated-handoff" => mode = HandoffMode::Elevated,
            "--deelevated-handoff" => mode = HandoffMode::Deelevated,
            "--wait-pid" => {
                if let Some(next) = args.get(i + 1) {
                    if let Ok(pid) = next.trim().parse::<u32>() {
                        if pid > 0 {
                            wait_pid = Some(pid);
                        }
                    }
                    i += 1;
                }
            }
            other => {
                if let Some(rest) = other.strip_prefix("--wait-pid=") {
                    if let Ok(pid) = rest.trim().parse::<u32>() {
                        if pid > 0 {
                            wait_pid = Some(pid);
                        }
                    }
                }
            }
        }
        i += 1;
    }
    HandoffArgs { mode, wait_pid }
}

/// Escapes XML special characters for Task Scheduler `<Command>` / `<WorkingDirectory>`.
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// Builds a Windows Task Scheduler XML v1.2 definition for elevated logon startup.
pub fn build_scheduled_task_xml_v12(exe_path: &Path, work_dir: &Path) -> String {
    let cmd = xml_escape(&exe_path.to_string_lossy());
    let dir = xml_escape(&work_dir.to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\r\n  <Triggers>\r\n    <LogonTrigger>\r\n      <Enabled>true</Enabled>\r\n    </LogonTrigger>\r\n  </Triggers>\r\n  <Principals>\r\n    <Principal id=\"Author\">\r\n      <LogonType>InteractiveToken</LogonType>\r\n      <RunLevel>HighestAvailable</RunLevel>\r\n    </Principal>\r\n  </Principals>\r\n  <Settings>\r\n    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\r\n    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\r\n    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\r\n    <AllowHardTerminate>false</AllowHardTerminate>\r\n    <StartWhenAvailable>false</StartWhenAvailable>\r\n    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>\r\n    <AllowStartOnDemand>true</AllowStartOnDemand>\r\n    <Enabled>true</Enabled>\r\n    <Hidden>false</Hidden>\r\n    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\r\n    <Priority>7</Priority>\r\n  </Settings>\r\n  <Actions Context=\"Author\">\r\n    <Exec>\r\n      <Command>{cmd}</Command>\r\n      <WorkingDirectory>{dir}</WorkingDirectory>\r\n    </Exec>\r\n  </Actions>\r\n</Task>\r\n"
    )
}

/// Encodes a UTF-8 Rust string as UTF-16LE with BOM (`0xFF 0xFE`) for `schtasks /XML`.
pub fn encode_utf16le_bom(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + s.len() * 2);
    out.push(0xFF);
    out.push(0xFE);
    for u in s.encode_utf16() {
        let [lo, hi] = u.to_le_bytes();
        out.push(lo);
        out.push(hi);
    }
    out
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::c_void;
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, BOOL, ERROR_CANCELLED, ERROR_NOT_ALL_ASSIGNED, HANDLE,
        LUID, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::{
        AdjustTokenPrivileges, DuplicateTokenEx, GetTokenInformation, LookupPrivilegeValueW,
        SecurityImpersonation, TokenElevation, TokenElevationType, TokenPrimary,
        LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_DUPLICATE,
        TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_ELEVATION,
        TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, WaitForSingleObject,
        PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, STARTUPINFOW,
    };
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetShellWindow, GetWindowThreadProcessId, SW_SHOWNORMAL,
    };

    use crate::platform::gfx::wide_null;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const DEELEVATE_DUP_ACCESS: u32 = TOKEN_ASSIGN_PRIMARY
        | TOKEN_DUPLICATE
        | TOKEN_QUERY
        | TOKEN_ADJUST_DEFAULT
        | TOKEN_ADJUST_SESSIONID;
    const TOKEN_ELEVATION_TYPE_FULL: u32 = 2;
    const TOKEN_ELEVATION_TYPE_LIMITED: u32 = 3;

    #[link(name = "advapi32")]
    extern "system" {
        fn CreateProcessWithTokenW(
            htoken: HANDLE,
            dwlogonflags: u32,
            lpapplicationname: *const u16,
            lpcommandline: *mut u16,
            dwcreationflags: u32,
            lpenvironment: *const c_void,
            lpcurrentdirectory: *const u16,
            lpstartupinfo: *const STARTUPINFOW,
            lpprocessinformation: *mut PROCESS_INFORMATION,
        ) -> BOOL;
    }

    struct WinHandleGuard(HANDLE);

    impl WinHandleGuard {
        fn new(h: HANDLE) -> Option<Self> {
            if h.is_null() {
                None
            } else {
                Some(Self(h))
            }
        }
        fn raw(&self) -> HANDLE {
            self.0
        }
    }

    impl Drop for WinHandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    static IS_ELEVATED_CACHE: OnceLock<bool> = OnceLock::new();

    fn query_token_elevated(tok: HANDLE) -> Option<bool> {
        let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut ret_len: u32 = 0;
        let ok = unsafe {
            GetTokenInformation(
                tok,
                TokenElevation,
                (&mut elev as *mut TOKEN_ELEVATION).cast::<c_void>(),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut ret_len,
            )
        };
        if ok != 0 {
            Some(elev.TokenIsElevated != 0)
        } else {
            None
        }
    }

    pub fn is_elevated() -> bool {
        *IS_ELEVATED_CACHE.get_or_init(|| {
            let mut tok: HANDLE = std::ptr::null_mut();
            let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) };
            if ok == 0 {
                return false;
            }
            let Some(guard) = WinHandleGuard::new(tok) else {
                return false;
            };
            query_token_elevated(guard.raw()).unwrap_or(false)
        })
    }

    pub fn can_elevate_account() -> bool {
        let mut tok: HANDLE = std::ptr::null_mut();
        let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) };
        if ok == 0 {
            return false;
        }
        let Some(guard) = WinHandleGuard::new(tok) else {
            return false;
        };
        let mut elev_type: u32 = 0;
        let mut ret_len: u32 = 0;
        let got = unsafe {
            GetTokenInformation(
                guard.raw(),
                TokenElevationType,
                (&mut elev_type as *mut u32).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
                &mut ret_len,
            )
        };
        if got == 0 {
            return is_elevated();
        }
        elev_type == TOKEN_ELEVATION_TYPE_FULL || elev_type == TOKEN_ELEVATION_TYPE_LIMITED
    }

    /// Waits up to `timeout_ms` for `pid` to exit. Returns `false` if `WAIT_TIMEOUT` occurred.
    pub fn wait_for_pid_exit(pid: u32, timeout_ms: u32) -> bool {
        if pid == 0 || pid == std::process::id() {
            return true;
        }
        let h = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
        let Some(guard) = WinHandleGuard::new(h) else {
            return true;
        };
        let wait_res = unsafe { WaitForSingleObject(guard.raw(), timeout_ms) };
        wait_res != WAIT_TIMEOUT
    }

    pub fn sync_elevated_scheduled_task(enable: bool, rt_dir: &Path) -> Result<(), String> {
        if !enable {
            let out = Command::new("schtasks.exe")
                .args(["/Delete", "/TN", ELEVATED_TASK_NAME, "/F"])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output()
                .map_err(|e| format!("schtasks delete spawn failed: {e}"))?;
            if out.status.success() {
                return Ok(());
            }
            let err = String::from_utf8_lossy(&out.stderr);
            if err.contains("cannot find") || err.contains("does not exist") || out.status.code() == Some(1) {
                return Ok(());
            }
            return Err(format!("schtasks delete failed: {}", err.trim()));
        }

        let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
        let work_dir = exe.parent().unwrap_or(rt_dir);
        let xml = build_scheduled_task_xml_v12(&exe, work_dir);
        let bytes = encode_utf16le_bom(&xml);
        let _ = std::fs::create_dir_all(rt_dir);
        let mut nonce_bytes = [0u8; 8];
        let _ = getrandom::getrandom(&mut nonce_bytes);
        let nonce = u64::from_le_bytes(nonce_bytes);
        let xml_path = rt_dir.join(format!("task_dev_admin_{}_{nonce:016x}.xml", std::process::id()));
        let _ = std::fs::remove_file(&xml_path);
        {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&xml_path)
                .map_err(|e| format!("create task xml failed: {e}"))?;
            f.write_all(&bytes)
                .map_err(|e| format!("write task xml failed: {e}"))?;
        }
        let xml_arg = xml_path.to_string_lossy().to_string();
        let out = Command::new("schtasks.exe")
            .args(["/Create", "/TN", ELEVATED_TASK_NAME, "/XML", &xml_arg, "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output();
        let _ = std::fs::remove_file(&xml_path);
        let out = out.map_err(|e| format!("schtasks create spawn failed: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            Err(format!("schtasks create failed: {}", err.trim()))
        }
    }

    pub fn relaunch_elevated(extra_args: &[&str]) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
        let exe_dir = exe
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let mut params = format!("--elevated-handoff --wait-pid {}", std::process::id());
        for a in extra_args {
            params.push(' ');
            params.push_str(a);
        }
        let verb = wide_null("runas");
        let file = wide_null(&exe.to_string_lossy());
        let wparams = wide_null(&params);
        let wdir = wide_null(&exe_dir);
        let ret = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                wparams.as_ptr(),
                if exe_dir.is_empty() { std::ptr::null() } else { wdir.as_ptr() },
                SW_SHOWNORMAL,
            ) as isize
        };
        if ret <= 32 {
            let err = unsafe { GetLastError() };
            if err == ERROR_CANCELLED {
                return Err("UAC_CANCELLED".to_string());
            }
            return Err(format!("ShellExecuteW runas failed: ret={ret}, winerr={err}"));
        }
        Ok(())
    }

    pub fn relaunch_deelevated(extra_args: &[&str]) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
        let exe_dir = exe
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        // 1. Enable SeIncreaseQuotaPrivilege + SeImpersonatePrivilege on current elevated token.
        let mut cur_tok_raw: HANDLE = std::ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut cur_tok_raw) } == 0 {
            return Err(format!("OpenProcessToken(cur) failed: {}", unsafe { GetLastError() }));
        }
        let cur_tok = WinHandleGuard::new(cur_tok_raw)
            .ok_or_else(|| "OpenProcessToken(cur) returned null".to_string())?;

        for priv_str in ["SeIncreaseQuotaPrivilege", "SeImpersonatePrivilege"] {
            let priv_name = wide_null(priv_str);
            let mut luid = LUID { LowPart: 0, HighPart: 0 };
            if unsafe { LookupPrivilegeValueW(std::ptr::null(), priv_name.as_ptr(), &mut luid) } == 0 {
                return Err(format!("LookupPrivilegeValueW({priv_str}) failed: {}", unsafe { GetLastError() }));
            }
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            if unsafe {
                AdjustTokenPrivileges(
                    cur_tok.raw(),
                    0,
                    &tp,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            } == 0
            {
                return Err(format!("AdjustTokenPrivileges({priv_str}) failed: {}", unsafe { GetLastError() }));
            }
            if unsafe { GetLastError() } == ERROR_NOT_ALL_ASSIGNED {
                return Err(format!("AdjustTokenPrivileges({priv_str}): ERROR_NOT_ALL_ASSIGNED"));
            }
        }

        // 2. Locate desktop shell (explorer.exe) and verify it is NOT elevated.
        let shell_hwnd = unsafe { GetShellWindow() };
        if shell_hwnd.is_null() {
            return Err("GetShellWindow returned null (no desktop shell)".to_string());
        }
        let mut shell_pid: u32 = 0;
        unsafe {
            GetWindowThreadProcessId(shell_hwnd, &mut shell_pid);
        }
        if shell_pid == 0 {
            return Err("GetWindowThreadProcessId returned 0".to_string());
        }
        let shell_proc_raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, shell_pid) };
        let shell_proc = WinHandleGuard::new(shell_proc_raw)
            .ok_or_else(|| format!("OpenProcess(shell) failed: {}", unsafe { GetLastError() }))?;

        let mut shell_tok_raw: HANDLE = std::ptr::null_mut();
        if unsafe {
            OpenProcessToken(
                shell_proc.raw(),
                TOKEN_DUPLICATE | TOKEN_QUERY,
                &mut shell_tok_raw,
            )
        } == 0
        {
            return Err(format!("OpenProcessToken(shell) failed: {}", unsafe { GetLastError() }));
        }
        let shell_tok = WinHandleGuard::new(shell_tok_raw)
            .ok_or_else(|| "OpenProcessToken(shell) returned null".to_string())?;

        if query_token_elevated(shell_tok.raw()).unwrap_or(true) {
            return Err("Desktop shell token is already elevated; cannot de-elevate".to_string());
        }

        // 3. Duplicate primary token from shell and launch with dwLogonFlags = 0, dwCreationFlags = 0.
        let mut primary_tok_raw: HANDLE = std::ptr::null_mut();
        if unsafe {
            DuplicateTokenEx(
                shell_tok.raw(),
                DEELEVATE_DUP_ACCESS,
                std::ptr::null(),
                SecurityImpersonation,
                TokenPrimary,
                &mut primary_tok_raw,
            )
        } == 0
        {
            return Err(format!("DuplicateTokenEx failed: {}", unsafe { GetLastError() }));
        }
        let primary_tok = WinHandleGuard::new(primary_tok_raw)
            .ok_or_else(|| "DuplicateTokenEx returned null".to_string())?;

        let mut cmdline = format!(
            "\"{}\" --deelevated-handoff --wait-pid {}",
            exe.to_string_lossy(),
            std::process::id()
        );
        for a in extra_args {
            cmdline.push(' ');
            cmdline.push_str(a);
        }
        let mut wcmd = wide_null(&cmdline);
        let wdir = wide_null(&exe_dir);
        let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

        let ok = unsafe {
            CreateProcessWithTokenW(
                primary_tok.raw(),
                0,
                std::ptr::null(),
                wcmd.as_mut_ptr(),
                0,
                std::ptr::null(),
                if exe_dir.is_empty() { std::ptr::null() } else { wdir.as_ptr() },
                &si,
                &mut pi,
            )
        };
        if ok == 0 {
            return Err(format!("CreateProcessWithTokenW failed: {}", unsafe { GetLastError() }));
        }
        let _proc_guard = WinHandleGuard::new(pi.hProcess);
        let _thread_guard = WinHandleGuard::new(pi.hThread);
        Ok(())
    }
}

#[cfg(not(windows))]
mod win_impl {
    use super::*;

    pub fn is_elevated() -> bool {
        false
    }
    pub fn can_elevate_account() -> bool {
        false
    }
    pub fn wait_for_pid_exit(_pid: u32, _timeout_ms: u32) -> bool {
        true
    }
    pub fn sync_elevated_scheduled_task(_enable: bool, _rt_dir: &Path) -> Result<(), String> {
        Ok(())
    }
    pub fn relaunch_elevated(_extra_args: &[&str]) -> Result<(), String> {
        Err("elevation unsupported on non-Windows".to_string())
    }
    pub fn relaunch_deelevated(_extra_args: &[&str]) -> Result<(), String> {
        Err("de-elevation unsupported on non-Windows".to_string())
    }
}

pub use win_impl::{
    can_elevate_account, is_elevated, relaunch_deelevated, relaunch_elevated,
    sync_elevated_scheduled_task, wait_for_pid_exit,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_16d_handoff_args_parse() {
        let none = parse_handoff_args(&["rust-pet.exe".into()]);
        assert_eq!(none, HandoffArgs { mode: HandoffMode::None, wait_pid: None });

        let elev = parse_handoff_args(&[
            "rust-pet.exe".into(),
            "--elevated-handoff".into(),
            "--wait-pid".into(),
            "4242".into(),
        ]);
        assert_eq!(elev, HandoffArgs { mode: HandoffMode::Elevated, wait_pid: Some(4242) });

        let deelev = parse_handoff_args(&[
            "rust-pet.exe".into(),
            "--deelevated-handoff".into(),
            "--wait-pid=9999".into(),
        ]);
        assert_eq!(deelev, HandoffArgs { mode: HandoffMode::Deelevated, wait_pid: Some(9999) });
    }

    #[test]
    fn test_16d_scheduled_task_xml_v12_escape_and_utf16le_bom() {
        let exe = PathBuf::from(r"C:\Users\A&B <Dev>\rust-pet.exe");
        let dir = PathBuf::from(r"C:\Users\A&B <Dev>");
        let xml = build_scheduled_task_xml_v12(&exe, &dir);
        assert!(xml.contains("version=\"1.2\""));
        assert!(xml.contains("<LogonType>InteractiveToken</LogonType>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"));
        assert!(xml.contains("A&amp;B &lt;Dev&gt;"));

        let bom = encode_utf16le_bom(&xml);
        assert!(bom.len() >= 4);
        assert_eq!(&bom[..2], &[0xFF, 0xFE]);
        // First UTF-16LE char is '<' (0x3C, 0x00)
        assert_eq!(&bom[2..4], &[0x3C, 0x00]);
    }
}
