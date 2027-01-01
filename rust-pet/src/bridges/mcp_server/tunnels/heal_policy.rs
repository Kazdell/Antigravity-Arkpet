//! Wave 16A (SP-1): Proxy-safe WinHTTP ReachabilityProbe & Fast-Path HealPolicy.
//! Strict 1-way DAG: `net_watch <- net_context <- heal_policy <- keep_warm <- tunnels::mod`.

use std::ptr;

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpGetIEProxyConfigForCurrentUser, WinHttpOpen,
    WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY,
    WINHTTP_CURRENT_USER_IE_PROXY_CONFIG, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE,
};
use windows_sys::Win32::Foundation::GlobalFree;

use super::external_probe::{
    ExternalTsProbe, PublicProbeErrorKind, PublicProbeFailure, PublicProbeOutcome,
};
pub(crate) use super::external_probe::remaining_wall_clock_ms;
use super::net_context::NetworkSnapshot;
use super::net_watch::{EV_DISPLAY_WAKE, EV_POWER_RESUME};

pub(crate) const DEBOUNCE_NORMAL_MS: u64 = 600;
pub(crate) const DEBOUNCE_VPN_MS: u64 = 1_000;
pub(crate) const FAST_PROBE_TIMEOUT_MS: i32 = 1_500;
pub(crate) const NORMAL_PROBE_TIMEOUT_MS: i32 = 3_000;
#[cfg(test)]
pub(crate) const MIN_SELF_HEAL_COOLDOWN_SECS: u64 = 15;
pub(crate) const AUTO_HEAL_BACKOFF_SECS: &[u64] = &[15, 30, 60, 120, 300];
pub(crate) const DISPLAY_POWER_COALESCE_MS: u64 = 3_000;
pub(crate) const SLEEP_RESUME_CLOCK_JUMP_SECS: u64 = 10;

/// Exponential backoff guard preventing `tailscale funnel reset` spam during prolonged outages.
#[derive(Debug, Clone, Default)]
pub(crate) struct AutoHealBackoff {
    last_heal_secs: Option<u64>,
    consecutive_heals: u32,
}

impl AutoHealBackoff {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn required_cooldown_secs(&self) -> u64 {
        if self.consecutive_heals == 0 {
            return 0;
        }
        let idx = (self.consecutive_heals.saturating_sub(1)) as usize;
        AUTO_HEAL_BACKOFF_SECS.get(idx).copied().unwrap_or(300)
    }

    pub(crate) fn can_heal(&self, now_secs: u64, offline: bool) -> bool {
        if offline {
            return false;
        }
        match self.last_heal_secs {
            Some(prev) => now_secs.saturating_sub(prev) >= self.required_cooldown_secs(),
            None => true,
        }
    }

    pub(crate) fn record_heal(&mut self, now_secs: u64) {
        self.last_heal_secs = Some(now_secs);
        self.consecutive_heals = self.consecutive_heals.saturating_add(1);
    }

    pub(crate) fn on_probe_healthy(&mut self) {
        self.last_heal_secs = None;
        self.consecutive_heals = 0;
    }

    #[cfg(test)]
    pub(crate) fn consecutive_heals(&self) -> u32 {
        self.consecutive_heals
    }
}

pub(crate) fn should_skip_heal_for_probe_failure(
    failure: &PublicProbeFailure,
    offline: bool,
) -> bool {
    offline || failure.should_skip_heal_as_offline()
}

pub(crate) trait ReachabilityProbe: Send {
    fn reset_transport(&mut self);
    fn probe_public_path_detailed(
        &mut self,
        host: &str,
        path: &str,
        timeout_ms: i32,
    ) -> Result<PublicProbeOutcome, PublicProbeFailure>;
}

pub(crate) fn is_http_success_status(status_code: u32) -> bool {
    (200..300).contains(&status_code)
}

pub(crate) fn should_trigger_watchdog_heal_with_min(
    host: &str,
    consecutive_public_fails: u32,
    local_health_ok: bool,
    min_fails: u32,
) -> bool {
    consecutive_public_fails >= min_fails.max(1)
        && local_health_ok
        && (host.ends_with(".ts.net") || host.ends_with(".trycloudflare.com"))
}

#[cfg(test)]
pub(crate) fn should_trigger_watchdog_heal(
    host: &str,
    consecutive_public_fails: u32,
    local_health_ok: bool,
) -> bool {
    should_trigger_watchdog_heal_with_min(host, consecutive_public_fails, local_health_ok, 2)
}

pub(crate) fn debounce_ms_for_transition(prev: &NetworkSnapshot, curr: &NetworkSnapshot) -> u64 {
    if prev.vpn_active || curr.vpn_active {
        DEBOUNCE_VPN_MS
    } else {
        DEBOUNCE_NORMAL_MS
    }
}

/// Bidirectional <= 3s coalesce between `EV_DISPLAY_WAKE` and `EV_POWER_RESUME`.
pub(crate) fn should_coalesce_power_display_ms(
    last_fast_heal_elapsed_ms: Option<u64>,
    ev_mask: u32,
) -> bool {
    let is_power_or_display = (ev_mask & (EV_DISPLAY_WAKE | EV_POWER_RESUME)) != 0;
    is_power_or_display
        && last_fast_heal_elapsed_ms.is_some_and(|ms| ms <= DISPLAY_POWER_COALESCE_MS)
}

/// Detects Modern Standby (S0ix) / sleep clock jump by subtracting monotonic elapsed seconds.
pub(crate) fn detect_sleep_resume_jump_mono(
    wall_delta_secs: u64,
    mono_delta_secs: u64,
    threshold_secs: u64,
) -> bool {
    wall_delta_secs.saturating_sub(mono_delta_secs) >= threshold_secs
}

pub(crate) fn should_hold_system_awake(warm: bool, window_secs: u64, tunnel_desired: bool) -> bool {
    warm && (window_secs > 0 || tunnel_desired)
}

#[cfg(test)]
pub(crate) fn is_warm_always_on(window_secs: u64, tunnel_desired: bool) -> bool {
    window_secs == 0 && tunnel_desired
}

#[cfg(test)]
pub(crate) fn can_run_self_heal_with_cooldown(
    last_heal_secs: Option<u64>,
    now_secs: u64,
    offline: bool,
) -> bool {
    if offline {
        return false;
    }
    match last_heal_secs {
        Some(prev) => now_secs.saturating_sub(prev) >= MIN_SELF_HEAL_COOLDOWN_SECS,
        None => true,
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// RAII guard ensuring all 3 LPWSTR pointers allocated by `WinHttpGetIEProxyConfigForCurrentUser`
/// are unconditionally released with `GlobalFree` (SP-1 rev 1.3).
struct IeProxyConfigGuard(WINHTTP_CURRENT_USER_IE_PROXY_CONFIG);

impl Drop for IeProxyConfigGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.0.lpszAutoConfigUrl.is_null() {
                GlobalFree(self.0.lpszAutoConfigUrl.cast());
            }
            if !self.0.lpszProxy.is_null() {
                GlobalFree(self.0.lpszProxy.cast());
            }
            if !self.0.lpszProxyBypass.is_null() {
                GlobalFree(self.0.lpszProxyBypass.cast());
            }
        }
    }
}

fn select_winhttp_access_type() -> u32 {
    let mut cfg = IeProxyConfigGuard(WINHTTP_CURRENT_USER_IE_PROXY_CONFIG {
        fAutoDetect: 0,
        lpszAutoConfigUrl: ptr::null_mut(),
        lpszProxy: ptr::null_mut(),
        lpszProxyBypass: ptr::null_mut(),
    });
    let ok = unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut cfg.0) } != 0;
    if ok
        && cfg.0.fAutoDetect == 0
        && cfg.0.lpszAutoConfigUrl.is_null()
        && cfg.0.lpszProxy.is_null()
    {
        WINHTTP_ACCESS_TYPE_NO_PROXY
    } else {
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
    }
}

pub(crate) struct WinHttpSessionGuard(*mut std::ffi::c_void);

// SAFETY: Handle is owned exclusively by the keep-warm thread.
unsafe impl Send for WinHttpSessionGuard {}

impl WinHttpSessionGuard {
    pub(crate) fn open() -> Self {
        let ua = to_wide_null("AntigravityPetMcpKeepWarm/1.0");
        let access_type = select_winhttp_access_type();
        let h = unsafe { WinHttpOpen(ua.as_ptr(), access_type, ptr::null(), ptr::null(), 0) };
        if !h.is_null() {
            unsafe {
                WinHttpSetTimeouts(
                    h,
                    NORMAL_PROBE_TIMEOUT_MS,
                    NORMAL_PROBE_TIMEOUT_MS,
                    NORMAL_PROBE_TIMEOUT_MS,
                    NORMAL_PROBE_TIMEOUT_MS,
                );
            }
        }
        Self(h)
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::open();
    }

    fn ensure_open(&mut self) -> Result<*mut std::ffi::c_void, (u32, u32)> {
        if self.0.is_null() {
            *self = Self::open();
        }
        if self.0.is_null() {
            Err((0, unsafe { GetLastError() }))
        } else {
            Ok(self.0)
        }
    }
}

impl Drop for WinHttpSessionGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

pub(crate) struct WinHttpHeadHealthProbe {
    session: WinHttpSessionGuard,
    ts_probe: ExternalTsProbe,
}

impl WinHttpHeadHealthProbe {
    pub(crate) fn new() -> Self {
        Self {
            session: WinHttpSessionGuard::open(),
            ts_probe: ExternalTsProbe::new(),
        }
    }
}

impl ReachabilityProbe for WinHttpHeadHealthProbe {
    fn reset_transport(&mut self) {
        self.session.reset();
        self.ts_probe.reset();
    }

    fn probe_public_path_detailed(
        &mut self,
        host: &str,
        path: &str,
        timeout_ms: i32,
    ) -> Result<PublicProbeOutcome, PublicProbeFailure> {
        let session = self.session.ensure_open().map_err(|(sc, we)| PublicProbeFailure {
            kind: PublicProbeErrorKind::ConnectOrTlsFailed,
            status_code: sc,
            win_err: we,
            resolved_ip: None,
            reason: format!("WinHTTP init failed ({we})"),
        })?;
        // Bypass Windows MagicDNS/NRPT completely for Tailscale Funnel hosts.
        if host.ends_with(".ts.net") {
            return self.ts_probe.probe_ts_host(session, host, timeout_ms);
        }
        let host_w = to_wide_null(host);
        let verb_w = to_wide_null("HEAD");
        let path_w = to_wide_null(if path.is_empty() { "/health" } else { path });
        unsafe {
            let conn = WinHttpConnect(session, host_w.as_ptr(), 443, 0);
            if conn.is_null() {
                let we = GetLastError();
                return Err(PublicProbeFailure {
                    kind: PublicProbeErrorKind::ConnectOrTlsFailed,
                    status_code: 0,
                    win_err: we,
                    resolved_ip: None,
                    reason: format!("WinHTTP connect failed ({we})"),
                });
            }
            let req = WinHttpOpenRequest(
                conn,
                verb_w.as_ptr(),
                path_w.as_ptr(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                WINHTTP_FLAG_SECURE,
            );
            let res = if !req.is_null() {
                let phase_t0 = std::time::Instant::now();
                let mut sent = false;
                if let Some(rem1) = remaining_wall_clock_ms(timeout_ms, 0) {
                    WinHttpSetTimeouts(req, rem1, rem1, rem1, rem1);
                    sent = WinHttpSendRequest(req, ptr::null(), 0, ptr::null(), 0, 0, 0) != 0;
                }
                let recvd = if sent {
                    let elapsed = phase_t0.elapsed().as_millis().min(u64::MAX as u128) as u64;
                    if let Some(rem2) = remaining_wall_clock_ms(timeout_ms, elapsed) {
                        WinHttpSetTimeouts(req, rem2, rem2, rem2, rem2);
                        WinHttpReceiveResponse(req, ptr::null_mut()) != 0
                    } else {
                        false
                    }
                } else {
                    false
                };
                let r = if recvd {
                    let mut status_code: u32 = 0;
                    let mut status_size: u32 = std::mem::size_of::<u32>() as u32;
                    let queried = WinHttpQueryHeaders(
                        req,
                        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                        ptr::null(),
                        (&mut status_code as *mut u32).cast(),
                        &mut status_size,
                        ptr::null_mut(),
                    ) != 0;
                    if queried && is_http_success_status(status_code) {
                        Ok(PublicProbeOutcome {
                            status_code,
                            resolved_ip: None,
                        })
                    } else {
                        let we = if queried { 0 } else { GetLastError() };
                        Err(PublicProbeFailure {
                            kind: if queried {
                                PublicProbeErrorKind::InvalidHttpStatus
                            } else {
                                PublicProbeErrorKind::ConnectOrTlsFailed
                            },
                            status_code,
                            win_err: we,
                            resolved_ip: None,
                            reason: if queried {
                                format!("HTTP {status_code}")
                            } else {
                                format!("WinHTTP query failed ({we})")
                            },
                        })
                    }
                } else {
                    let we = GetLastError();
                    Err(PublicProbeFailure {
                        kind: PublicProbeErrorKind::ConnectOrTlsFailed,
                        status_code: 0,
                        win_err: we,
                        resolved_ip: None,
                        reason: format!("WinHTTP request failed ({we})"),
                    })
                };
                WinHttpCloseHandle(req);
                r
            } else {
                let we = GetLastError();
                Err(PublicProbeFailure {
                    kind: PublicProbeErrorKind::ConnectOrTlsFailed,
                    status_code: 0,
                    win_err: we,
                    resolved_ip: None,
                    reason: format!("WinHTTP open request failed ({we})"),
                })
            };
            WinHttpCloseHandle(conn);
            res
        }
    }
}

pub(super) fn probe_public_health_path_detailed(
    host: &str,
    path: &str,
) -> Result<PublicProbeOutcome, PublicProbeFailure> {
    let mut probe = WinHttpHeadHealthProbe::new();
    probe.probe_public_path_detailed(host, path, NORMAL_PROBE_TIMEOUT_MS)
}

pub(super) fn probe_public_health_detailed(
    host: &str,
) -> Result<PublicProbeOutcome, PublicProbeFailure> {
    probe_public_health_path_detailed(host, "/health")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_16a_detect_sleep_resume_jump_subtracts_monotonic() {
        assert!(!detect_sleep_resume_jump_mono(15, 14, SLEEP_RESUME_CLOCK_JUMP_SECS));
        assert!(detect_sleep_resume_jump_mono(15, 2, SLEEP_RESUME_CLOCK_JUMP_SECS));
        assert!(!detect_sleep_resume_jump_mono(9, 0, SLEEP_RESUME_CLOCK_JUMP_SECS));
    }

    #[test]
    fn test_16a_awake_guard_policy_p0_6() {
        assert!(!should_hold_system_awake(true, 0, false));
        assert!(should_hold_system_awake(true, 0, true));
        assert!(should_hold_system_awake(true, 1800, false));
        assert!(should_hold_system_awake(true, 1800, true));
        assert!(!should_hold_system_awake(false, 1800, true));

        assert!(is_warm_always_on(0, true));
        assert!(!is_warm_always_on(0, false));
        assert!(!is_warm_always_on(1800, true));
    }

    #[test]
    fn test_16a_fast_path_dynamic_min_fails_cooldown_and_no_cb_reset() {
        // Dynamic min_fails: 1 when fast_heal_armed, 2 in normal mode.
        assert!(should_trigger_watchdog_heal_with_min("box.tailnet.ts.net", 1, true, 1));
        assert!(!should_trigger_watchdog_heal_with_min("box.tailnet.ts.net", 1, true, 2));
        assert!(should_trigger_watchdog_heal_with_min("box.tailnet.ts.net", 2, true, 2));
        assert!(!should_trigger_watchdog_heal_with_min("evil.example.com", 1, true, 1));

        // Offline guard skips heal; cooldown 15s only blocks when last_heal_secs is Some.
        assert!(!can_run_self_heal_with_cooldown(None, 100, true));
        assert!(can_run_self_heal_with_cooldown(None, 100, false));
        assert!(!can_run_self_heal_with_cooldown(Some(100), 114, false));
        assert!(can_run_self_heal_with_cooldown(Some(100), 115, false));
    }

    #[test]
    fn test_16a_display_wake_bidirectional_coalesce_3s() {
        assert!(should_coalesce_power_display_ms(Some(200), EV_DISPLAY_WAKE));
        assert!(should_coalesce_power_display_ms(Some(200), EV_POWER_RESUME));
        assert!(should_coalesce_power_display_ms(Some(3_000), EV_DISPLAY_WAKE));
        assert!(!should_coalesce_power_display_ms(Some(3_001), EV_DISPLAY_WAKE));
        assert!(!should_coalesce_power_display_ms(Some(3_001), EV_POWER_RESUME));
        assert!(!should_coalesce_power_display_ms(None, EV_POWER_RESUME));
    }

    #[test]
    fn test_phase_b_remaining_wall_clock_ms_never_returns_zero() {
        assert_eq!(remaining_wall_clock_ms(0, 0), None);
        assert_eq!(remaining_wall_clock_ms(-1, 0), None);
        assert_eq!(remaining_wall_clock_ms(1_500, 0), Some(1_500));
        assert_eq!(remaining_wall_clock_ms(1_500, 1_499), Some(1));
        assert_eq!(remaining_wall_clock_ms(1_500, 1_500), None);
        assert_eq!(remaining_wall_clock_ms(1_500, 9_999), None);
    }

    #[test]
    fn auto_heal_backoff_escalates_and_resets_on_healthy() {
        let mut bo = AutoHealBackoff::new();
        assert_eq!(bo.required_cooldown_secs(), 0);
        assert!(!bo.can_heal(100, true));
        assert!(bo.can_heal(100, false));

        bo.record_heal(100);
        assert_eq!(bo.required_cooldown_secs(), 15);
        assert!(!bo.can_heal(114, false));
        assert!(bo.can_heal(115, false));

        bo.record_heal(115);
        assert_eq!(bo.required_cooldown_secs(), 30);
        assert!(!bo.can_heal(144, false));
        assert!(bo.can_heal(145, false));

        bo.record_heal(145);
        assert_eq!(bo.required_cooldown_secs(), 60);
        bo.record_heal(205);
        assert_eq!(bo.required_cooldown_secs(), 120);
        bo.record_heal(325);
        assert_eq!(bo.required_cooldown_secs(), 300);
        bo.record_heal(625);
        assert_eq!(bo.required_cooldown_secs(), 300);
        assert_eq!(bo.consecutive_heals(), 6);

        bo.on_probe_healthy();
        assert_eq!(bo.consecutive_heals(), 0);
        assert_eq!(bo.required_cooldown_secs(), 0);
        assert!(bo.can_heal(626, false));
    }

    #[test]
    fn should_skip_heal_for_probe_failure_guards_offline_only() {
        let mk = |kind| PublicProbeFailure {
            kind,
            status_code: 0,
            win_err: 0,
            resolved_ip: None,
            reason: "test".into(),
        };
        assert!(should_skip_heal_for_probe_failure(&mk(PublicProbeErrorKind::DohUnreachable), false));
        assert!(should_skip_heal_for_probe_failure(&mk(PublicProbeErrorKind::ConnectOrTlsFailed), true));
        assert!(!should_skip_heal_for_probe_failure(&mk(PublicProbeErrorKind::NoPublicDnsRecord), false));
        assert!(!should_skip_heal_for_probe_failure(&mk(PublicProbeErrorKind::ConnectOrTlsFailed), false));
        assert!(!should_skip_heal_for_probe_failure(&mk(PublicProbeErrorKind::InvalidHttpStatus), false));
    }
}
