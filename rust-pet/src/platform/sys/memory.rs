//! Two-tier Windows RAM telemetry, elevated Standby List flush CLI, and WSL shutdown (Wave 10A).

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, OnceLock};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, BOOL, ERROR_CANCELLED, ERROR_NOT_ALL_ASSIGNED, HANDLE, LUID,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
    TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Memory::SetProcessWorkingSetSizeEx;
use windows_sys::Win32::System::ProcessStatus::{K32GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcessToken, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::platform::gfx::wide_null;

const MIB: u64 = 1024 * 1024;
const SYSTEM_MEMORY_LIST_INFORMATION: u32 = 80;
const CMD_FLUSH_MODIFIED_LIST: i32 = 3;
const CMD_PURGE_STANDBY_LIST: i32 = 4;
const CMD_PURGE_LOW_PRIORITY_STANDBY_LIST: i32 = 5;
const FLUSH_WAIT_TIMEOUT_MS: u32 = 15_000;
static FLUSH_SEQ: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
struct SystemMemoryListInformation {
    zero_page_count: usize,
    free_page_count: usize,
    modified_page_count: usize,
    modified_no_write_page_count: usize,
    bad_page_count: usize,
    page_count_by_priority: [usize; 8],
    repurposed_pages_by_priority: [usize; 8],
    modified_page_count_page_file: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlushMode {
    P0,
    Standby,
    Deep,
}

impl FlushMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::P0 => "p0",
            Self::Standby => "standby",
            Self::Deep => "deep",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "p0" => Some(Self::P0),
            "standby" => Some(Self::Standby),
            "deep" => Some(Self::Deep),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RamSnapshot {
    pub total_mb: u64,
    pub in_use_mb: u64,
    pub avail_mb: u64,
    pub standby_mb: Option<u64>,
    pub standby_p0_mb: Option<u64>,
    pub free_mb: Option<u64>,
    pub modified_mb: Option<u64>,
    pub system_cache_mb: u64,
    pub kernel_paged_mb: u64,
    pub kernel_nonpaged_mb: u64,
    pub commit_used_mb: u64,
    pub commit_limit_mb: u64,
    pub load_pct: u8,
    pub standby_exact: bool,
    pub wsl_running: bool,
    pub wsl_mb: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FlushReport {
    pub ok: bool,
    pub mode: String,
    pub cancelled: bool,
    pub before_avail_mb: u64,
    pub after_avail_mb: u64,
    pub before_standby_mb: Option<u64>,
    pub after_standby_mb: Option<u64>,
    pub error: Option<String>,
}

/// Pure math helper for `RamSnapshot` construction (deterministic unit-test surface).
#[allow(clippy::too_many_arguments)]
pub fn build_ram_snapshot(
    total_bytes: u64,
    avail_bytes: u64,
    load_pct_hint: u32,
    page_size: u64,
    perf_cache_pages: u64,
    perf_paged_pages: u64,
    perf_nonpaged_pages: u64,
    perf_commit_used_pages: u64,
    perf_commit_limit_pages: u64,
    exact_lists: Option<(u64, u64, u64, u64)>,
) -> RamSnapshot {
    let total_mb = total_bytes / MIB;
    let avail_mb = (avail_bytes / MIB).min(total_mb);
    let in_use_mb = total_mb.saturating_sub(avail_mb);
    let computed_pct = if total_bytes > 0 {
        (((total_bytes.saturating_sub(avail_bytes)) as f64 / total_bytes as f64) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u8
    } else {
        load_pct_hint.min(100) as u8
    };
    let load_pct = if load_pct_hint > 0 && load_pct_hint <= 100 {
        load_pct_hint as u8
    } else {
        computed_pct
    };
    let pages_to_mb = |p: u64| p.saturating_mul(page_size) / MIB;
    let (standby_mb, standby_p0_mb, free_mb, modified_mb, standby_exact) = match exact_lists {
        Some((sb, p0, free, modi)) => (
            Some(pages_to_mb(sb)),
            Some(pages_to_mb(p0)),
            Some(pages_to_mb(free)),
            Some(pages_to_mb(modi)),
            true,
        ),
        None => (None, None, None, None, false),
    };
    RamSnapshot {
        total_mb,
        in_use_mb,
        avail_mb,
        standby_mb,
        standby_p0_mb,
        free_mb,
        modified_mb,
        system_cache_mb: pages_to_mb(perf_cache_pages),
        kernel_paged_mb: pages_to_mb(perf_paged_pages),
        kernel_nonpaged_mb: pages_to_mb(perf_nonpaged_pages),
        commit_used_mb: pages_to_mb(perf_commit_used_pages),
        commit_limit_mb: pages_to_mb(perf_commit_limit_pages),
        load_pct,
        standby_exact,
        wsl_running: false,
        wsl_mb: 0,
    }
}

type NtQueryFn = unsafe extern "system" fn(u32, *mut core::ffi::c_void, u32, *mut u32) -> i32;
type NtSetFn = unsafe extern "system" fn(u32, *const core::ffi::c_void, u32) -> i32;

fn nt_query_sys_info_fn() -> Option<NtQueryFn> {
    static FN: OnceLock<Option<usize>> = OnceLock::new();
    let addr = (*FN.get_or_init(|| unsafe {
        let ntdll = GetModuleHandleW(wide_null("ntdll.dll").as_ptr());
        if ntdll.is_null() { return None; }
        GetProcAddress(ntdll, c"NtQuerySystemInformation".as_ptr().cast()).map(|p| p as usize)
    }))?;
    unsafe { Some(std::mem::transmute::<usize, NtQueryFn>(addr)) }
}

fn nt_set_sys_info_fn() -> Option<NtSetFn> {
    static FN: OnceLock<Option<usize>> = OnceLock::new();
    let addr = (*FN.get_or_init(|| unsafe {
        let ntdll = GetModuleHandleW(wide_null("ntdll.dll").as_ptr());
        if ntdll.is_null() { return None; }
        GetProcAddress(ntdll, c"NtSetSystemInformation".as_ptr().cast()).map(|p| p as usize)
    }))?;
    unsafe { Some(std::mem::transmute::<usize, NtSetFn>(addr)) }
}

fn query_nt_memory_lists() -> Option<(u64, u64, u64, u64)> {
    let func = nt_query_sys_info_fn()?;
    unsafe {
        let mut info: SystemMemoryListInformation = std::mem::zeroed();
        let mut ret_len: u32 = 0;
        let need = std::mem::size_of::<SystemMemoryListInformation>();
        let status = func(
            SYSTEM_MEMORY_LIST_INFORMATION,
            (&mut info as *mut SystemMemoryListInformation).cast(),
            need as u32,
            &mut ret_len,
        );
        if status != 0 || (ret_len as usize) < need {
            return None;
        }
        let standby: u64 = info
            .page_count_by_priority
            .iter()
            .fold(0u64, |acc, &p| acc.saturating_add(p as u64));
        let p0 = info.page_count_by_priority[0] as u64;
        let free = (info.zero_page_count as u64).saturating_add(info.free_page_count as u64);
        let modified = (info.modified_page_count as u64)
            .saturating_add(info.modified_no_write_page_count as u64);
        Some((standby, p0, free, modified))
    }
}

/// Reads current Windows RAM snapshot using 2-tier query (Tier 1 NtQuerySystemInformation(80),
/// Tier 2 GlobalMemoryStatusEx + GetPerformanceInfo).
pub fn read_ram_snapshot() -> RamSnapshot {
    unsafe {
        let mut ms: MEMORYSTATUSEX = std::mem::zeroed();
        ms.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        let ms_ok = GlobalMemoryStatusEx(&mut ms) != 0;

        let mut pi: PERFORMANCE_INFORMATION = std::mem::zeroed();
        pi.cb = std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32;
        let pi_ok = K32GetPerformanceInfo(&mut pi, pi.cb) != 0;

        let page_size = if pi_ok && pi.PageSize > 0 {
            pi.PageSize as u64
        } else {
            4096
        };
        let total_bytes = if ms_ok {
            ms.ullTotalPhys
        } else if pi_ok {
            (pi.PhysicalTotal as u64).saturating_mul(page_size)
        } else {
            0
        };
        let avail_bytes = if ms_ok {
            ms.ullAvailPhys
        } else if pi_ok {
            (pi.PhysicalAvailable as u64).saturating_mul(page_size)
        } else {
            0
        };
        let exact_lists = query_nt_memory_lists();
        build_ram_snapshot(
            total_bytes,
            avail_bytes,
            if ms_ok { ms.dwMemoryLoad } else { 0 },
            page_size,
            if pi_ok { pi.SystemCache as u64 } else { 0 },
            if pi_ok { pi.KernelPaged as u64 } else { 0 },
            if pi_ok { pi.KernelNonpaged as u64 } else { 0 },
            if pi_ok { pi.CommitTotal as u64 } else { 0 },
            if pi_ok { pi.CommitLimit as u64 } else { 0 },
            exact_lists,
        )
    }
}

/// Parses `--flush-ram <mode> --out <path>` strictly.
/// Returns `None` if `--flush-ram` is not present in `args`.
pub fn parse_flush_ram_args(args: &[String]) -> Option<Result<(FlushMode, PathBuf), String>> {
    let pos = args.iter().position(|a| a == "--flush-ram")?;
    let Some(mode_raw) = args.get(pos + 1) else {
        return Some(Err("missing mode after --flush-ram".into()));
    };
    let Some(mode) = FlushMode::parse(mode_raw) else {
        return Some(Err(format!("unsupported flush mode: {mode_raw}")));
    };
    let mut out_path: Option<PathBuf> = None;
    let mut i = 1usize;
    while i < args.len() {
        if i == pos {
            i += 2;
            continue;
        }
        if args[i] == "--out" {
            let Some(p) = args.get(i + 1) else {
                return Some(Err("missing path after --out".into()));
            };
            out_path = Some(PathBuf::from(p));
            i += 2;
            continue;
        }
        return Some(Err(format!("unexpected argument with --flush-ram: {}", args[i])));
    }
    let Some(path) = out_path else {
        return Some(Err("--out <path> is required with --flush-ram".into()));
    };
    Some(Ok((mode, path)))
}

/// QA P1-1 guard: validates `--out` path before elevated write.
/// Canonical parent MUST equal `expected_temp_dir.canonicalize()`, file name must be a single
/// component starting with `rust-pet-flush-` and ending with `.json` with no separators or `..`.
pub fn validate_flush_out_path(path: &Path, expected_temp_dir: &Path) -> Result<PathBuf, String> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("path traversal (..) is forbidden in --out".into());
    }
    let Some(fname_os) = path.file_name() else {
        return Err("missing filename in --out".into());
    };
    let Some(fname) = fname_os.to_str() else {
        return Err("non-UTF8 filename in --out".into());
    };
    if fname.contains('/') || fname.contains('\\') || fname.contains("..") {
        return Err("invalid characters in --out filename".into());
    }
    if !fname.starts_with("rust-pet-flush-") || !fname.ends_with(".json") {
        return Err("--out filename must match rust-pet-flush-*.json".into());
    }
    let Some(parent) = path.parent() else {
        return Err("missing parent directory in --out".into());
    };
    let canon_parent = std::fs::canonicalize(parent)
        .map_err(|e| format!("failed to canonicalize --out parent: {e}"))?;
    let canon_temp = std::fs::canonicalize(expected_temp_dir)
        .map_err(|e| format!("failed to canonicalize temp_dir: {e}"))?;
    if canon_parent != canon_temp {
        return Err("--out parent directory must match system temp_dir".into());
    }
    Ok(canon_parent.join(fname))
}

/// Writes `FlushReport` exclusively via `create_new(true)` (never overwrites or follows symlinks).
pub fn write_flush_report_exclusive(path: &Path, report: &FlushReport) -> Result<(), String> {
    let payload = serde_json::to_vec(report).map_err(|e| format!("serialize error: {e}"))?;
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("exclusive create failed: {e}"))?;
    f.write_all(&payload)
        .map_err(|e| format!("write failed: {e}"))
}

fn enable_profile_single_process_privilege() -> Result<(), String> {
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        ) == 0
        {
            return Err(format!("OpenProcessToken failed: {}", GetLastError()));
        }
        struct HandleGuard(HANDLE);
        impl Drop for HandleGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { CloseHandle(self.0) };
                }
            }
        }
        let _guard = HandleGuard(token);

        let mut luid = LUID { LowPart: 0, HighPart: 0 };
        let priv_name = wide_null("SeProfileSingleProcessPrivilege");
        if LookupPrivilegeValueW(std::ptr::null(), priv_name.as_ptr(), &mut luid) == 0 {
            return Err(format!("LookupPrivilegeValueW failed: {}", GetLastError()));
        }
        let mut tp: TOKEN_PRIVILEGES = std::mem::zeroed();
        tp.PrivilegeCount = 1;
        tp.Privileges[0].Luid = luid;
        tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;

        let ok = AdjustTokenPrivileges(
            token,
            0,
            &tp,
            std::mem::size_of::<TOKEN_PRIVILEGES>() as u32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        let gle = GetLastError();
        if ok == 0 {
            return Err(format!("AdjustTokenPrivileges failed: {gle}"));
        }
        if gle == ERROR_NOT_ALL_ASSIGNED {
            return Err("SeProfileSingleProcessPrivilege not assigned (ERROR_NOT_ALL_ASSIGNED)".into());
        }
        Ok(())
    }
}

fn nt_set_memory_list_cmd(cmd: i32) -> Result<(), String> {
    let Some(func) = nt_set_sys_info_fn() else {
        return Err("NtSetSystemInformation not found".into());
    };
    unsafe {
        let mut val = cmd;
        let status = func(
            SYSTEM_MEMORY_LIST_INFORMATION,
            (&mut val as *mut i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        if status != 0 {
            return Err(format!("NtSetSystemInformation({cmd}) failed: 0x{:08X}", status as u32));
        }
        Ok(())
    }
}

/// Entry point for elevated child process (`--flush-ram <mode> --out <path>`).
/// Must be invoked at the very start of `fn main()` before `find_rig_data_root()` / `SingleInstanceGuard`.
pub fn try_run_elevated_flush_cli(args: &[String]) -> Option<i32> {
    let parsed = parse_flush_ram_args(args)?;
    let (mode, raw_out) = match parsed {
        Ok(v) => v,
        Err(_) => return Some(2),
    };
    let Ok(safe_out) = validate_flush_out_path(&raw_out, &std::env::temp_dir()) else {
        return Some(3);
    };

    let before = read_ram_snapshot();
    let exec_res = enable_profile_single_process_privilege().and_then(|()| match mode {
        FlushMode::P0 => nt_set_memory_list_cmd(CMD_PURGE_LOW_PRIORITY_STANDBY_LIST),
        FlushMode::Standby => nt_set_memory_list_cmd(CMD_PURGE_STANDBY_LIST),
        FlushMode::Deep => {
            nt_set_memory_list_cmd(CMD_FLUSH_MODIFIED_LIST)?;
            nt_set_memory_list_cmd(CMD_PURGE_STANDBY_LIST)
                .map_err(|e| format!("partial (modified flushed, standby failed): {e}"))
        }
    });
    let after = read_ram_snapshot();

    let report = FlushReport {
        ok: exec_res.is_ok(),
        mode: mode.as_str().to_string(),
        cancelled: false,
        before_avail_mb: before.avail_mb,
        after_avail_mb: after.avail_mb,
        before_standby_mb: before.standby_mb,
        after_standby_mb: after.standby_mb,
        error: exec_res.err(),
    };
    let _ = write_flush_report_exclusive(&safe_out, &report);
    Some(if report.ok { 0 } else { 1 })
}

struct TempFileCleanup(PathBuf);
impl Drop for TempFileCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct ProcessHandleGuard(HANDLE);
impl Drop for ProcessHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// Requests a one-shot UAC-elevated Standby List flush on a background thread (QA P1-3).
pub fn request_elevated_flush_async(mode: FlushMode) -> mpsc::Receiver<FlushReport> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let rep = run_elevated_flush_via_uac(mode);
        let _ = tx.send(rep);
    });
    rx
}

/// Generates a 128-bit random lowercase hex token using OS entropy (`getrandom`).
pub(super) fn generate_flush_token_hex() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|e| format!("CSPRNG error: {e}"))?;
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

/// Maps `WaitForSingleObject` return code to `Ok(())` only on `WAIT_OBJECT_0`.
pub(super) fn classify_flush_wait(wait_rc: u32, last_err: u32) -> Result<(), String> {
    if wait_rc == WAIT_OBJECT_0 {
        Ok(())
    } else if wait_rc == WAIT_TIMEOUT {
        Err("elevated flush process timed out".into())
    } else {
        Err(format!("WaitForSingleObject failed (rc={wait_rc}, gle={last_err})"))
    }
}

fn run_elevated_flush_via_uac(mode: FlushMode) -> FlushReport {
    let make_err = |cancelled: bool, msg: String| FlushReport {
        ok: false,
        mode: mode.as_str().to_string(),
        cancelled,
        before_avail_mb: 0,
        after_avail_mb: 0,
        before_standby_mb: None,
        after_standby_mb: None,
        error: Some(msg),
    };
    let Ok(exe) = std::env::current_exe() else {
        return make_err(false, "cannot locate current_exe".into());
    };
    let seq = FLUSH_SEQ.fetch_add(1, Ordering::Relaxed);
    let token = match generate_flush_token_hex() {
        Ok(t) => t,
        Err(e) => return make_err(false, e),
    };
    let out_path = std::env::temp_dir().join(format!(
        "rust-pet-flush-{}-{seq}-{token}.json",
        std::process::id()
    ));
    let _cleanup = TempFileCleanup(out_path.clone());

    let verb = wide_null("runas");
    let file = wide_null(&exe.to_string_lossy());
    let params_str = format!("--flush-ram {} --out \"{}\"", mode.as_str(), out_path.display());
    let params = wide_null(&params_str);

    let mut sei: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    sei.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI;
    sei.lpVerb = verb.as_ptr();
    sei.lpFile = file.as_ptr();
    sei.lpParameters = params.as_ptr();
    sei.nShow = SW_HIDE;

    let ok: BOOL = unsafe { ShellExecuteExW(&mut sei) };
    if ok == 0 {
        let gle = unsafe { GetLastError() };
        if gle == ERROR_CANCELLED {
            return make_err(true, "UAC cancelled by user".into());
        }
        return make_err(false, format!("ShellExecuteExW failed: {gle}"));
    }
    let _proc_guard = ProcessHandleGuard(sei.hProcess);
    if !sei.hProcess.is_null() {
        let wait_rc = unsafe { WaitForSingleObject(sei.hProcess, FLUSH_WAIT_TIMEOUT_MS) };
        let gle = if wait_rc != WAIT_OBJECT_0 && wait_rc != WAIT_TIMEOUT {
            unsafe { GetLastError() }
        } else {
            0
        };
        if let Err(msg) = classify_flush_wait(wait_rc, gle) {
            return make_err(false, msg);
        }
    }
    match std::fs::read(&out_path) {
        Ok(bytes) => serde_json::from_slice::<FlushReport>(&bytes)
            .unwrap_or_else(|e| make_err(false, format!("invalid flush report: {e}"))),
        Err(e) => make_err(false, format!("missing flush report: {e}")),
    }
}

/// Debounced WorkingSet trim scheduler (Wave 10C M4).
/// Pure state machine driven by monotonic `now_secs` so unit tests stay deterministic.
#[derive(Debug, Default)]
pub struct WorkingSetTrimGate {
    pending_close_at_secs: Option<u64>,
    last_activity_secs: u64,
    last_trim_secs: Option<u64>,
}

impl WorkingSetTrimGate {
    pub const CLOSE_DEBOUNCE_SECS: u64 = 3;
    pub const IDLE_THRESHOLD_SECS: u64 = 60;
    pub const IDLE_RETRIM_COOLDOWN_SECS: u64 = 300;

    pub fn new(now_secs: u64) -> Self {
        Self {
            pending_close_at_secs: None,
            last_activity_secs: now_secs,
            last_trim_secs: None,
        }
    }

    pub fn on_studio_closed(&mut self, now_secs: u64) {
        if self.pending_close_at_secs.is_none() {
            self.pending_close_at_secs = Some(now_secs.saturating_add(Self::CLOSE_DEBOUNCE_SECS));
        }
    }

    pub fn should_trim(&mut self, now_secs: u64, studio_open: bool, quick_chat_open: bool) -> bool {
        if studio_open || quick_chat_open {
            self.last_activity_secs = now_secs;
            self.pending_close_at_secs = None;
            return false;
        }
        if let Some(due) = self.pending_close_at_secs {
            if now_secs >= due {
                self.pending_close_at_secs = None;
                self.last_trim_secs = Some(now_secs);
                return true;
            }
            return false;
        }
        if now_secs.saturating_sub(self.last_activity_secs) >= Self::IDLE_THRESHOLD_SECS {
            let cooled = self
                .last_trim_secs
                .is_none_or(|prev| now_secs.saturating_sub(prev) >= Self::IDLE_RETRIM_COOLDOWN_SECS);
            if cooled {
                self.last_trim_secs = Some(now_secs);
                return true;
            }
        }
        false
    }
}

/// Hints Windows to trim excess WorkingSet pages of the current process.
/// Note (QA P2-3): reduces WorkingSet MB only, not Private Bytes MB.
pub fn trim_process_working_set() -> bool {
    unsafe { SetProcessWorkingSetSizeEx(GetCurrentProcess(), usize::MAX, usize::MAX, 0) != 0 }
}
