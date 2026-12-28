//! 30-minute Always-Warm watchdog for MCP server + public tunnel (Tailscale Funnel / Cloudflared).
//!
//! - Tracks `last_activity_secs` on `McpState` (refreshed on authenticated `/mcp` & SSE traffic).
//! - While within `MCP_WARM_WINDOW_SECS` (30 minutes):
//!   1. Holds Windows `ES_CONTINUOUS | ES_SYSTEM_REQUIRED` (keeps CPU/network awake while letting
//!      the display turn off normally), and releases back to `ES_CONTINUOUS` as soon as the window
//!      expires or the server stops.
//!   2. Sends a lightweight `HEAD https://<public_host>/health` probe every 45s via WinHTTP to
//!      keep Tailscale Funnel, NAT mappings, and TLS sessions warm.

use std::ptr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE,
};

use crate::core::assistant::now_epoch_f64;

use super::super::{lock_mutex, McpState};
use super::watchdog::probe_local_health;

pub(crate) const MCP_WARM_WINDOW_SECS: u64 = 30 * 60;
const WARM_PROBE_INTERVAL_SECS: u64 = 45;
pub(crate) const FAST_PROBE_SCHEDULE_SECS: &[u64] = &[5, 15, 45];
const FAST_POLL_STEP_SECS: u64 = 2;

pub(crate) fn probe_interval_secs_for_step(fast_step: u8) -> u64 {
    FAST_PROBE_SCHEDULE_SECS
        .get(fast_step as usize)
        .copied()
        .unwrap_or(WARM_PROBE_INTERVAL_SECS)
}

pub(crate) fn is_probe_due(elapsed_secs: u64, fast_step: u8) -> bool {
    elapsed_secs >= probe_interval_secs_for_step(fast_step)
}
const WARM_POLL_STEP_SECS: u64 = 5;
const PROBE_TIMEOUT_MS: i32 = 3_000;

const ES_CONTINUOUS: u32 = 0x8000_0000;
const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;

#[link(name = "kernel32")]
extern "system" {
    fn SetThreadExecutionState(es_flags: u32) -> u32;
}

struct SystemAwakeGuard {
    active: bool,
}

impl SystemAwakeGuard {
    fn new() -> Self {
        Self { active: false }
    }

    fn set_awake(&mut self, awake: bool) {
        if self.active == awake {
            return;
        }
        let flags = if awake {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        unsafe {
            SetThreadExecutionState(flags);
        }
        self.active = awake;
    }
}

impl Drop for SystemAwakeGuard {
    fn drop(&mut self) {
        self.set_awake(false);
    }
}

pub(crate) fn is_within_warm_window(last_activity_secs: u64, now_secs: u64, window_secs: u64) -> bool {
    if window_secs == 0 {
        return true;
    }
    last_activity_secs > 0 && now_secs.saturating_sub(last_activity_secs) < window_secs
}

pub(crate) fn warm_remaining_secs(last_activity_secs: u64, now_secs: u64, window_secs: u64) -> u64 {
    if last_activity_secs == 0 {
        return 0;
    }
    window_secs.saturating_sub(now_secs.saturating_sub(last_activity_secs))
}

pub(super) fn select_public_probe_host(hosts: &[String]) -> Option<String> {
    hosts.iter().find_map(|raw| {
        let trimmed = raw.trim().to_ascii_lowercase();
        let host = trimmed.split(':').next().unwrap_or("");
        if host.is_empty() || host == "127.0.0.1" || host == "localhost" || host == "::1" {
            return None;
        }
        if host.ends_with(".ts.net") || host.ends_with(".trycloudflare.com") {
            Some(host.to_string())
        } else {
            None
        }
    })
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) fn is_http_success_status(status_code: u32) -> bool {
    (200..300).contains(&status_code)
}

pub(crate) fn should_trigger_watchdog_heal(
    host: &str,
    consecutive_public_fails: u32,
    local_health_ok: bool,
) -> bool {
    consecutive_public_fails >= 2 && local_health_ok && host.ends_with(".ts.net")
}

pub(super) fn probe_public_health_https(host: &str) -> Result<u32, (u32, u32)> {
    let ua = to_wide_null("AntigravityPetMcpKeepWarm/1.0");
    let host_w = to_wide_null(host);
    let verb_w = to_wide_null("HEAD");
    let path_w = to_wide_null("/health");
    unsafe {
        let session = WinHttpOpen(
            ua.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            ptr::null(),
            ptr::null(),
            0,
        );
        if session.is_null() {
            return Err((0, GetLastError()));
        }
        WinHttpSetTimeouts(
            session,
            PROBE_TIMEOUT_MS,
            PROBE_TIMEOUT_MS,
            PROBE_TIMEOUT_MS,
            PROBE_TIMEOUT_MS,
        );
        let conn = WinHttpConnect(session, host_w.as_ptr(), 443, 0);
        if conn.is_null() {
            let err = GetLastError();
            WinHttpCloseHandle(session);
            return Err((0, err));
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
        WinHttpCloseHandle(session);
        res
    }
}

pub(crate) fn spawn_keep_warm_watchdog(state: Arc<McpState>) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name("PetMcpKeepWarm".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let mut awake_guard = SystemAwakeGuard::new();
            let mut last_probe: Option<Instant> = None;
            let mut consecutive_public_fails: u32 = 0;
            let mut seen_fast_gen = state.fast_probe_gen.load(Ordering::Acquire);
            let mut fast_step: u8 = 0;
            let net_event_gen = Arc::new(std::sync::atomic::AtomicU64::new(0));
            let wake_state = Arc::clone(&state);
            let _net_watcher = super::net_watch::register_ip_interface_watcher(
                Arc::clone(&net_event_gen),
                Box::new(move || {
                    let _g = lock_mutex(&wake_state.sse_wake_lock);
                    wake_state.sse_wake_cv.notify_all();
                }),
            );
            let mut seen_net_gen: u64 = 0;
            let mut handled_net_gen: u64 = 0;
            let mut last_net_event_at: Option<Instant> = None;
            let mut last_net_fp = super::net_watch::detect_active_ipv4_fingerprint();
            loop {
                if state.stop_flag.load(Ordering::Acquire) {
                    break;
                }
                // P22a (QA-hardened): NotifyIpInterfaceChange with 1800ms debounce + IPv4 fingerprint check.
                let raw_net_gen = net_event_gen.load(Ordering::Acquire);
                if raw_net_gen != seen_net_gen {
                    seen_net_gen = raw_net_gen;
                    last_net_event_at = Some(Instant::now());
                }
                let debounced_fire = last_net_event_at.is_some_and(|t| {
                    super::net_watch::should_fire_network_change_debounced(
                        raw_net_gen,
                        handled_net_gen,
                        t.elapsed().as_millis() as u64,
                    )
                });
                let cur_net_fp = super::net_watch::detect_active_ipv4_fingerprint();
                let fp_changed = super::net_watch::has_network_fingerprint_changed(&last_net_fp, &cur_net_fp);
                if debounced_fire || fp_changed {
                    handled_net_gen = raw_net_gen;
                    if !cur_net_fp.is_empty() {
                        crate::core::record_diagnostic(
                            "mcp",
                            &format!("MCP Ready: network interface updated ({cur_net_fp}); waking tunnel"),
                        );
                        state.note_mcp_activity();
                        state.fast_probe_gen.fetch_add(1, Ordering::AcqRel);
                        state.tunnel.wake_watchdog();
                    }
                }
                if !cur_net_fp.is_empty() || !last_net_fp.is_empty() {
                    last_net_fp = cur_net_fp;
                }
                let cur_fast_gen = state.fast_probe_gen.load(Ordering::Acquire);
                if cur_fast_gen != seen_fast_gen {
                    seen_fast_gen = cur_fast_gen;
                    fast_step = 0;
                    last_probe = None;
                    consecutive_public_fails = 0;
                    state.consecutive_public_fails.store(0, Ordering::Release);
                }
                let now_secs = now_epoch_f64().max(0.0) as u64;
                let last_act = state.last_activity_secs.load(Ordering::Acquire);
                let window_secs = state.store.warm_window_mins().saturating_mul(60);
                let warm = is_within_warm_window(last_act, now_secs, window_secs);
                awake_guard.set_awake(warm);

                if warm {
                    let due = last_probe.is_none_or(|t| is_probe_due(t.elapsed().as_secs(), fast_step));
                    if due {
                        let was_initial = last_probe.is_none();
                        last_probe = Some(Instant::now());
                        let port = state.bound_port.load(Ordering::Relaxed);
                        if port > 0 {
                            let hosts = state.allowed_public_hosts(port);
                            if let Some(host) = select_public_probe_host(&hosts) {
                                let t0 = Instant::now();
                                let probe_res = probe_public_health_https(&host);
                                let ok = probe_res.is_ok();
                                let elapsed_ms = t0.elapsed().as_millis().min(u64::MAX as u128) as u64;
                                state.last_public_probe_ok.store(ok, Ordering::Release);
                                state.last_public_probe_ms.store(elapsed_ms, Ordering::Release);
                                match probe_res {
                                    Ok(_) => {
                                        consecutive_public_fails = 0;
                                        state.consecutive_public_fails.store(0, Ordering::Release);
                                        fast_step = 2;
                                    }
                                    Err((status_code, win_err)) => {
                                        consecutive_public_fails = consecutive_public_fails.saturating_add(1);
                                        state
                                            .consecutive_public_fails
                                            .store(consecutive_public_fails, Ordering::Release);
                                        let local_ok = probe_local_health(port);
                                        if should_trigger_watchdog_heal(&host, consecutive_public_fails, local_ok) {
                                            crate::core::record_diagnostic(
                                                "tunnel",
                                                &format!(
                                                    "keep_warm: public probe {host}/health failed {consecutive_public_fails}x (status={status_code}, winerr={win_err}, {elapsed_ms}ms) while local 127.0.0.1:{port} is healthy; waking FunnelWatchdog"
                                                ),
                                            );
                                            state.tunnel.wake_watchdog();
                                            consecutive_public_fails = 0;
                                            state.consecutive_public_fails.store(0, Ordering::Release);
                                            fast_step = fast_step.saturating_add(1).min(2);
                                        } else if !was_initial {
                                            fast_step = fast_step.saturating_add(1).min(2);
                                        }
                                    }
                                }
                            } else {
                                let _ = probe_local_health(port);
                                fast_step = 2;
                            }
                        }
                    }
                } else {
                    last_probe = None;
                    fast_step = 2;
                    consecutive_public_fails = 0;
                    state.consecutive_public_fails.store(0, Ordering::Release);
                }

                let poll_step = if warm && fast_step < 2 {
                    FAST_POLL_STEP_SECS
                } else {
                    WARM_POLL_STEP_SECS
                };
                let guard = lock_mutex(&state.sse_wake_lock);
                if state.stop_flag.load(Ordering::Acquire) {
                    break;
                }
                let _ = state
                    .sse_wake_cv
                    .wait_timeout(guard, Duration::from_secs(poll_step));
            }
        })
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_window_30min_boundaries_are_deterministic() {
        const T0: u64 = 1_750_000_000;
        assert!(!is_within_warm_window(0, T0, MCP_WARM_WINDOW_SECS));
        assert_eq!(warm_remaining_secs(0, T0, MCP_WARM_WINDOW_SECS), 0);

        assert!(is_within_warm_window(T0, T0, MCP_WARM_WINDOW_SECS));
        assert_eq!(warm_remaining_secs(T0, T0, MCP_WARM_WINDOW_SECS), 1800);

        assert!(is_within_warm_window(T0, T0 + 1799, MCP_WARM_WINDOW_SECS));
        assert_eq!(warm_remaining_secs(T0, T0 + 1799, MCP_WARM_WINDOW_SECS), 1);

        assert!(!is_within_warm_window(T0, T0 + 1800, MCP_WARM_WINDOW_SECS));
        assert_eq!(warm_remaining_secs(T0, T0 + 1800, MCP_WARM_WINDOW_SECS), 0);

        // Clock moving slightly backwards stays warm via saturating_sub.
        assert!(is_within_warm_window(T0 + 10, T0, MCP_WARM_WINDOW_SECS));
        assert_eq!(warm_remaining_secs(T0 + 10, T0, MCP_WARM_WINDOW_SECS), 1800);

        // M11: window_secs == 0 means always-on.
        assert!(is_within_warm_window(0, T0 + 999_999, 0));
        assert!(is_within_warm_window(T0, T0 + 999_999, 0));
    }

    #[test]
    fn select_public_probe_host_filters_loopback_and_picks_tunnel() {
        let hosts = vec![
            "127.0.0.1:37918".to_string(),
            "localhost".to_string(),
            "Laptop-1.tailbb7641.ts.net:443".to_string(),
        ];
        assert_eq!(
            select_public_probe_host(&hosts).as_deref(),
            Some("laptop-1.tailbb7641.ts.net")
        );
        assert_eq!(
            select_public_probe_host(&["127.0.0.1".to_string(), "evil.example.com".to_string()]),
            None
        );
    }

    #[test]
    fn is_http_success_status_rejects_502_503_504_and_non_2xx() {
        assert!(is_http_success_status(200));
        assert!(is_http_success_status(204));
        assert!(is_http_success_status(299));
        assert!(!is_http_success_status(0));
        assert!(!is_http_success_status(199));
        assert!(!is_http_success_status(300));
        assert!(!is_http_success_status(404));
        assert!(!is_http_success_status(502));
        assert!(!is_http_success_status(503));
        assert!(!is_http_success_status(504));
    }

    #[test]
    fn should_trigger_watchdog_heal_requires_two_fails_local_ok_and_ts_net() {
        assert!(!should_trigger_watchdog_heal("box.tailnet.ts.net", 0, true));
        assert!(!should_trigger_watchdog_heal("box.tailnet.ts.net", 1, true));
        assert!(should_trigger_watchdog_heal("box.tailnet.ts.net", 2, true));
        assert!(should_trigger_watchdog_heal("box.tailnet.ts.net", 3, true));
        assert!(!should_trigger_watchdog_heal("box.tailnet.ts.net", 2, false));
        assert!(!should_trigger_watchdog_heal("demo.trycloudflare.com", 2, true));
        assert!(!should_trigger_watchdog_heal("demo.trycloudflare.com", 5, true));
    }

    #[test]
    fn fast_startup_resume_probe_schedule_ramps_5s_15s_45s() {
        assert_eq!(probe_interval_secs_for_step(0), 5);
        assert_eq!(probe_interval_secs_for_step(1), 15);
        assert_eq!(probe_interval_secs_for_step(2), 45);
        assert_eq!(probe_interval_secs_for_step(99), 45);

        assert!(!is_probe_due(4, 0));
        assert!(is_probe_due(5, 0));
        assert!(!is_probe_due(14, 1));
        assert!(is_probe_due(15, 1));
        assert!(!is_probe_due(44, 2));
        assert!(is_probe_due(45, 2));
    }
}
