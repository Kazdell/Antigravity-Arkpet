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

use super::net_context::NetworkSnapshot;
use super::net_watch::{EV_DISPLAY_WAKE, EV_POWER_RESUME};

pub(crate) const DEBOUNCE_NORMAL_MS: u64 = 600;
pub(crate) const DEBOUNCE_VPN_MS: u64 = 1_000;
pub(crate) const FAST_PROBE_TIMEOUT_MS: i32 = 1_500;
pub(crate) const NORMAL_PROBE_TIMEOUT_MS: i32 = 3_000;
pub(crate) const MIN_SELF_HEAL_COOLDOWN_SECS: u64 = 15;
pub(crate) const DISPLAY_POWER_COALESCE_MS: u64 = 3_000;
pub(crate) const SLEEP_RESUME_CLOCK_JUMP_SECS: u64 = 10;

pub(crate) trait ReachabilityProbe: Send {
    fn reset_transport(&mut self);
    fn probe_public(&mut self, host: &str, timeout_ms: i32) -> Result<u32, (u32, u32)>;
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
}

impl WinHttpHeadHealthProbe {
    pub(crate) fn new() -> Self {
        Self {
            session: WinHttpSessionGuard::open(),
        }
    }
}

impl ReachabilityProbe for WinHttpHeadHealthProbe {
    fn reset_transport(&mut self) {
        self.session.reset();
    }

    fn probe_public(&mut self, host: &str, timeout_ms: i32) -> Result<u32, (u32, u32)> {
        let session = self.session.ensure_open()?;
        let host_w = to_wide_null(host);
        let verb_w = to_wide_null("HEAD");
        let path_w = to_wide_null("/health");
        unsafe {
            let conn = WinHttpConnect(session, host_w.as_ptr(), 443, 0);
            if conn.is_null() {
                return Err((0, GetLastError()));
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
                // P0-4: Isolate per-request timeout on `req` so fast 1.5s never leaks to 3s probes.
                WinHttpSetTimeouts(req, timeout_ms, timeout_ms, timeout_ms, timeout_ms);
                let sent = WinHttpSendRequest(req, ptr::null(), 0, ptr::null(), 0, 0, 0) != 0;
                let recvd = sent && WinHttpReceiveResponse(req, ptr::null_mut()) != 0;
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
                        Ok(status_code)
                    } else {
                        Err((status_code, if queried { 0 } else { GetLastError() }))
                    }
                } else {
                    Err((0, GetLastError()))
                };
                WinHttpCloseHandle(req);
                r
            } else {
                Err((0, GetLastError()))
            };
            WinHttpCloseHandle(conn);
            res
        }
    }
}

pub(super) fn probe_public_health_https(host: &str) -> Result<u32, (u32, u32)> {
    let mut probe = WinHttpHeadHealthProbe::new();
    probe.probe_public(host, NORMAL_PROBE_TIMEOUT_MS)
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
}
