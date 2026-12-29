//! Reflex Safety Gate, Anti-Cheat Guard & Session Budget (Sub-Plan 14D).
//!
//! Enforces non-bypassable hard limits for all high-frequency local reflex sessions:
//! - Hard denylist for system/sensitive processes and kernel Anti-Cheat / online competitive games.
//! - UIPI elevation detection (`TARGET_ELEVATED_UIPI`) for Administrator target windows.
//! - Mandatory `ReflexSessionBudget` ceilings (`<= 60s`, `<= 60 actions/s`, `<= 1500 total`)
//!   and strict ROI containment inside target window client bounds.

use std::fmt;

use crate::platform::desktop_ctl::dpi;
use crate::platform::desktop_ctl::dxgi_capture::clamp_roi_to_monitor;
use crate::platform::desktop_ctl::{CaptureRect, MonitorInfo};

pub const DEFAULT_REFLEX_DURATION_MS: u64 = 15_000;
pub const MAX_REFLEX_DURATION_MS: u64 = 60_000;
pub const DEFAULT_ACTIONS_PER_SEC: u32 = 20;
pub const MAX_ACTIONS_PER_SEC: u32 = 60;
pub const DEFAULT_MAX_TOTAL_ACTIONS: u32 = 300;
pub const MAX_TOTAL_ACTIONS: u32 = 1_500;

/// Hard-blocked system, security, and sensitive host processes (cannot be bypassed).
const FORBIDDEN_SYSTEM_EXES: &[&str] = &[
    "explorer.exe",
    "taskmgr.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "rust-pet.exe",
    "mmc.exe",
    "regedit.exe",
    "lsass.exe",
    "csrss.exe",
    "winlogon.exe",
    "consent.exe",
    "keepass.exe",
    "keepassxc.exe",
    "1password.exe",
    "bitwarden.exe",
];

/// Hard-blocked kernel Anti-Cheat services and online competitive game clients.
const FORBIDDEN_ANTICHEAT_EXES: &[&str] = &[
    "vgc.exe",
    "vgtray.exe",
    "beservice.exe",
    "valorant-win64-shipping.exe",
    "cs2.exe",
    "r5apex.exe",
    "league of legends.exe",
    "leagueclientux.exe",
    "fortniteclient-win64-shipping.exe",
    "cod.exe",
    "tslgame.exe",
    "overwatch.exe",
    "dota2.exe",
];

const FORBIDDEN_ANTICHEAT_PREFIXES: &[&str] = &[
    "easyanticheat",
    "faceit",
    "battleye",
    "beclient",
    "vgc",
    "vgk",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReflexPolicyError {
    ForbiddenTargetProcess(String),
    AntiCheatDetected(String),
    TargetElevatedUipi,
    InvalidTargetWindow,
    RoiOutsideTargetWindow,
    ProcessSnapshotFailed(String),
}

impl ReflexPolicyError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::ForbiddenTargetProcess(_) => "FORBIDDEN_TARGET_PROCESS",
            Self::AntiCheatDetected(_) => "ANTICHEAT_GUARD_BLOCKED",
            Self::TargetElevatedUipi => "TARGET_ELEVATED_UIPI",
            Self::InvalidTargetWindow => "INVALID_TARGET_WINDOW",
            Self::RoiOutsideTargetWindow => "ROI_OUTSIDE_TARGET_WINDOW",
            Self::ProcessSnapshotFailed(_) => "PROCESS_SNAPSHOT_FAILED",
        }
    }
}

impl fmt::Display for ReflexPolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ForbiddenTargetProcess(exe) => write!(f, "{}: target process '{exe}' is blocked by safety denylist", self.code()),
            Self::AntiCheatDetected(exe) => write!(f, "{}: anti-cheat or online competitive game '{exe}' detected", self.code()),
            Self::TargetElevatedUipi => write!(f, "{}: target window runs elevated (Admin); user-mode SendInput is blocked by UIPI", self.code()),
            Self::InvalidTargetWindow => write!(f, "{}: target_hwnd is invalid or has empty bounds", self.code()),
            Self::RoiOutsideTargetWindow => write!(f, "{}: requested roi does not intersect target window bounds", self.code()),
            Self::ProcessSnapshotFailed(msg) => write!(f, "{}: failed to enumerate OS processes (fail-closed): {msg}", self.code()),
        }
    }
}

/// Extracts lowercase executable basename from a full Windows/POSIX path or raw exe name.
pub fn basename_exe(path_or_name: &str) -> String {
    let trimmed = path_or_name.trim().trim_matches('"');
    let base = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed);
    base.to_ascii_lowercase()
}

/// Returns `Some(code)` if `exe_or_path` matches the system or Anti-Cheat denylist.
pub fn classify_forbidden_exe(exe_or_path: &str) -> Option<ReflexPolicyError> {
    let base = basename_exe(exe_or_path);
    if base.is_empty() {
        return None;
    }
    if FORBIDDEN_SYSTEM_EXES.iter().any(|&x| x == base) {
        return Some(ReflexPolicyError::ForbiddenTargetProcess(base));
    }
    if FORBIDDEN_ANTICHEAT_EXES.iter().any(|&x| x == base)
        || FORBIDDEN_ANTICHEAT_PREFIXES.iter().any(|p| base.starts_with(p))
    {
        return Some(ReflexPolicyError::AntiCheatDetected(base));
    }
    None
}

/// Checks whether any currently running process is a known Anti-Cheat service/driver companion.
pub fn detect_running_anticheat(running_exes: &[String]) -> Option<String> {
    for raw in running_exes {
        let base = basename_exe(raw);
        let is_ac = matches!(base.as_str(), "vgc.exe" | "vgtray.exe" | "beservice.exe")
            || FORBIDDEN_ANTICHEAT_PREFIXES.iter().any(|p| base.starts_with(p));
        if is_ac {
            return Some(base);
        }
    }
    None
}

/// Enumerates all running Windows process executable basenames via ToolHelp32 snapshot.
/// Returns `Err` on OS failure so callers fail-closed rather than bypassing the Anti-Cheat guard.
pub fn enumerate_running_process_exes() -> Result<Vec<String>, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return Err("CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS) returned INVALID_HANDLE_VALUE".into());
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut out = Vec::with_capacity(128);
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let end = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                if !name.is_empty() {
                    out.push(name);
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        Ok(out)
    }
}

/// Fail-closed target validation merging OS process snapshot with visible window exes.
pub fn validate_reflex_target_with_snapshot(
    target_exe: &str,
    target_elevated: bool,
    visible_exes: &[String],
    snapshot_res: Result<Vec<String>, String>,
) -> Result<(), ReflexPolicyError> {
    let mut all_exes = snapshot_res.map_err(ReflexPolicyError::ProcessSnapshotFailed)?;
    all_exes.extend(visible_exes.iter().cloned());
    validate_reflex_target(target_exe, target_elevated, &all_exes)
}

/// Picks the monitor with the largest intersection area with `target_rect` when `requested_id` is omitted.
pub fn select_best_monitor<'a>(
    monitors: &'a [MonitorInfo],
    requested_id: Option<&str>,
    target_rect: CaptureRect,
) -> Option<&'a MonitorInfo> {
    if let Some(id) = requested_id.filter(|s| !s.trim().is_empty()) {
        return dpi::select_monitor(monitors, Some(id));
    }
    monitors
        .iter()
        .filter_map(|m| {
            let inter = clamp_roi_to_monitor(target_rect, m.bounds)?;
            let area = u64::from(inter.width).saturating_mul(u64::from(inter.height));
            (area > 0).then_some((area, m))
        })
        .max_by_key(|(area, _)| *area)
        .map(|(_, m)| m)
        .or_else(|| dpi::select_monitor(monitors, None))
}

/// Full target validation: denylist + running Anti-Cheat guard + UIPI elevation check.
pub fn validate_reflex_target(
    target_exe: &str,
    target_elevated: bool,
    running_exes: &[String],
) -> Result<(), ReflexPolicyError> {
    if let Some(err) = classify_forbidden_exe(target_exe) {
        return Err(err);
    }
    if let Some(ac) = detect_running_anticheat(running_exes) {
        return Err(ReflexPolicyError::AntiCheatDetected(ac));
    }
    if target_elevated {
        return Err(ReflexPolicyError::TargetElevatedUipi);
    }
    Ok(())
}

/// Hard-clamped safety budget governing every local reflex session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflexSessionBudget {
    pub target_hwnd: isize,
    pub target_bounds: CaptureRect,
    pub roi: CaptureRect,
    pub max_duration_ms: u64,
    pub max_actions_per_sec: u32,
    pub min_action_interval_ms: u64,
    pub max_total_actions: u32,
}

impl ReflexSessionBudget {
    pub fn clamped(
        target_hwnd: isize,
        target_bounds: CaptureRect,
        requested_roi: Option<CaptureRect>,
        max_duration_ms: Option<u64>,
        max_actions_per_sec: Option<u32>,
        max_total_actions: Option<u32>,
    ) -> Result<Self, ReflexPolicyError> {
        if target_hwnd == 0 || target_bounds.width == 0 || target_bounds.height == 0 {
            return Err(ReflexPolicyError::InvalidTargetWindow);
        }
        let roi = match requested_roi {
            None => target_bounds,
            Some(r) => clamp_roi_to_monitor(r, target_bounds)
                .ok_or(ReflexPolicyError::RoiOutsideTargetWindow)?,
        };
        let dur = max_duration_ms
            .unwrap_or(DEFAULT_REFLEX_DURATION_MS)
            .clamp(500, MAX_REFLEX_DURATION_MS);
        let aps = max_actions_per_sec
            .unwrap_or(DEFAULT_ACTIONS_PER_SEC)
            .clamp(1, MAX_ACTIONS_PER_SEC);
        let min_interval = (1_000u64 / u64::from(aps)).max(16);
        let total = max_total_actions
            .unwrap_or(DEFAULT_MAX_TOTAL_ACTIONS)
            .clamp(1, MAX_TOTAL_ACTIONS);
        Ok(Self {
            target_hwnd,
            target_bounds,
            roi,
            max_duration_ms: dur,
            max_actions_per_sec: aps,
            min_action_interval_ms: min_interval,
            max_total_actions: total,
        })
    }

    /// Clamps a physical coordinate strictly inside the approved ROI.
    pub fn clamp_point_in_roi(&self, x: i32, y: i32) -> (i32, i32) {
        let max_x = self.roi.x.saturating_add(self.roi.width.saturating_sub(1) as i32);
        let max_y = self.roi.y.saturating_add(self.roi.height.saturating_sub(1) as i32);
        (x.clamp(self.roi.x, max_x), y.clamp(self.roi.y, max_y))
    }
}

/// Terminal stop reason recorded when a reflex session ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    KillSwitch,
    FocusLost,
    DurationExceeded,
    ActionBudgetExceeded,
    ManualStop,
    CaptureError(String),
}

impl StopReason {
    pub fn as_str(&self) -> &str {
        match self {
            Self::KillSwitch => "kill_switch",
            Self::FocusLost => "focus_lost",
            Self::DurationExceeded => "duration_exceeded",
            Self::ActionBudgetExceeded => "action_budget_exceeded",
            Self::ManualStop => "manual_stop",
            Self::CaptureError(_) => "capture_error",
        }
    }
}

/// Pure deterministic gate evaluated at the top of every reflex tick.
pub fn evaluate_tick_gate(
    budget: &ReflexSessionBudget,
    kill_switch_tripped: bool,
    manual_stop: bool,
    foreground_hwnd: Option<isize>,
    elapsed_ms: u64,
    actions_sent: u32,
) -> Option<StopReason> {
    if kill_switch_tripped {
        return Some(StopReason::KillSwitch);
    }
    if manual_stop {
        return Some(StopReason::ManualStop);
    }
    if foreground_hwnd != Some(budget.target_hwnd) {
        return Some(StopReason::FocusLost);
    }
    if elapsed_ms >= budget.max_duration_ms {
        return Some(StopReason::DurationExceeded);
    }
    if actions_sent >= budget.max_total_actions {
        return Some(StopReason::ActionBudgetExceeded);
    }
    None
}

/// Checks whether a Win32 process (by PID) is running elevated (Admin token -> UIPI blocks SendInput).
pub fn is_pid_elevated(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid == 0 {
        return false;
    }
    unsafe {
        let proc_h: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc_h.is_null() {
            // Access denied on OpenProcess for a foreign PID strongly indicates elevated/protected process.
            return true;
        }
        let mut token: HANDLE = std::ptr::null_mut();
        let ok_tok = OpenProcessToken(proc_h, TOKEN_QUERY, &mut token);
        if ok_tok == 0 || token.is_null() {
            let _ = CloseHandle(proc_h);
            return true;
        }
        let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut ret_len = 0u32;
        let ok_info = GetTokenInformation(
            token,
            TokenElevation,
            (&raw mut elev).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        );
        let _ = CloseHandle(token);
        let _ = CloseHandle(proc_h);
        ok_info != 0 && elev.TokenIsElevated != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_14d_denylist_blocks_system_and_anticheat_case_insensitive() {
        assert!(matches!(
            classify_forbidden_exe(r"C:\Windows\System32\TaskMgr.EXE"),
            Some(ReflexPolicyError::ForbiddenTargetProcess(_))
        ));
        assert!(matches!(
            classify_forbidden_exe(r"C:\Program Files\Riot Vanguard\VGC.exe"),
            Some(ReflexPolicyError::AntiCheatDetected(_))
        ));
        assert!(matches!(
            classify_forbidden_exe("EasyAntiCheat_EOS.exe"),
            Some(ReflexPolicyError::AntiCheatDetected(_))
        ));
        assert!(matches!(
            classify_forbidden_exe("VALORANT-Win64-Shipping.exe"),
            Some(ReflexPolicyError::AntiCheatDetected(_))
        ));
        assert_eq!(classify_forbidden_exe("AimLab_tb.exe"), None);

        let running = vec!["notepad.exe".into(), "BEService.exe".into()];
        assert!(matches!(
            validate_reflex_target("AimLab_tb.exe", false, &running),
            Err(ReflexPolicyError::AntiCheatDetected(_))
        ));
        assert_eq!(
            validate_reflex_target("AimLab_tb.exe", true, &[]),
            Err(ReflexPolicyError::TargetElevatedUipi)
        );
        assert!(validate_reflex_target("AimLab_tb.exe", false, &["notepad.exe".into()]).is_ok());
    }

    #[test]
    fn test_14p5_b2_b4_snapshot_anticheat_fail_closed_and_multimonitor_selection() {
        let visible = vec!["notepad.exe".into()];
        for ac in ["vgc.exe", "BEService.exe", "EasyAntiCheat_EOS.exe"] {
            let res = validate_reflex_target_with_snapshot(
                "AimLab_tb.exe",
                false,
                &visible,
                Ok(vec!["svchost.exe".into(), ac.into()]),
            );
            assert!(matches!(res, Err(ReflexPolicyError::AntiCheatDetected(_))), "expected block for {ac}");
        }
        let fail_closed = validate_reflex_target_with_snapshot(
            "AimLab_tb.exe",
            false,
            &visible,
            Err("snapshot denied".into()),
        );
        assert!(matches!(fail_closed, Err(ReflexPolicyError::ProcessSnapshotFailed(_))));

        let monitors = vec![
            MonitorInfo {
                id: "mon_left".into(),
                primary: false,
                bounds: CaptureRect::new(-1920, 0, 1920, 1080),
                scale_factor: 1.0,
            },
            MonitorInfo {
                id: "mon_main".into(),
                primary: true,
                bounds: CaptureRect::new(0, 0, 1920, 1080),
                scale_factor: 1.0,
            },
        ];
        let neg_roi = CaptureRect::new(-1200, 100, 400, 300);
        let chosen = select_best_monitor(&monitors, None, neg_roi).expect("left monitor");
        assert_eq!(chosen.id, "mon_left");
    }

    #[test]
    fn test_14d_budget_clamping_roi_and_tick_gate() {
        let win = CaptureRect::new(100, 50, 800, 600);
        let b = ReflexSessionBudget::clamped(
            77,
            win,
            Some(CaptureRect::new(800, 600, 300, 300)),
            Some(999_999),
            Some(500),
            Some(99_999),
        )
        .expect("clamped budget");
        assert_eq!(b.max_duration_ms, MAX_REFLEX_DURATION_MS);
        assert_eq!(b.max_actions_per_sec, MAX_ACTIONS_PER_SEC);
        assert_eq!(b.max_total_actions, MAX_TOTAL_ACTIONS);
        assert_eq!(b.roi, CaptureRect::new(800, 600, 100, 50));
        assert_eq!(b.clamp_point_in_roi(9999, 0), (899, 600));

        assert_eq!(
            ReflexSessionBudget::clamped(77, win, Some(CaptureRect::new(2000, 2000, 50, 50)), None, None, None),
            Err(ReflexPolicyError::RoiOutsideTargetWindow)
        );
        assert_eq!(evaluate_tick_gate(&b, true, false, Some(77), 10, 0), Some(StopReason::KillSwitch));
        assert_eq!(evaluate_tick_gate(&b, false, false, Some(99), 10, 0), Some(StopReason::FocusLost));
        assert_eq!(evaluate_tick_gate(&b, false, false, Some(77), MAX_REFLEX_DURATION_MS, 0), Some(StopReason::DurationExceeded));
        assert_eq!(evaluate_tick_gate(&b, false, false, Some(77), 10, MAX_TOTAL_ACTIONS), Some(StopReason::ActionBudgetExceeded));
        assert_eq!(evaluate_tick_gate(&b, false, false, Some(77), 10, 0), None);
    }
}
