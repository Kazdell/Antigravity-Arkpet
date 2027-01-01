//! Always-Warm watchdog for MCP server + public tunnel (Tailscale Funnel / Cloudflared).
//! Wave 16A (SP-1 rev 1.3): Uses OCP `ConnectivitySignal`, `BasicRouteContextProvider`,
//! and `WinHttpHeadHealthProbe` (`heal_policy.rs`) for <= 5-10s VPN/route/S0ix recovery.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::core::assistant::now_epoch_f64;

use super::super::{lock_mutex, McpState};
use super::external_probe::EXTERNAL_TS_MIN_TIMEOUT_MS;
#[cfg(test)]
use super::external_probe::PublicProbeFailure;
use super::heal_policy::{
    debounce_ms_for_transition, detect_sleep_resume_jump_mono, should_coalesce_power_display_ms,
    should_hold_system_awake, should_skip_heal_for_probe_failure,
    should_trigger_watchdog_heal_with_min, AutoHealBackoff, ReachabilityProbe,
    WinHttpHeadHealthProbe, FAST_PROBE_TIMEOUT_MS, NORMAL_PROBE_TIMEOUT_MS,
    SLEEP_RESUME_CLOCK_JUMP_SECS,
};
pub(super) use super::heal_policy::{probe_public_health_detailed, probe_public_health_path_detailed};
#[cfg(test)]
pub(crate) use super::heal_policy::{is_http_success_status, should_trigger_watchdog_heal};
use super::net_context::{BasicRouteContextProvider, NetworkContextProvider};
use super::net_watch::{
    EV_CLOCK_JUMP, EV_DISPLAY_WAKE, EV_POWER_RESUME, EV_ROUTE_TABLE,
};
use super::watchdog::probe_local_health;

#[allow(dead_code)]
#[cfg(test)]
pub(crate) const MCP_WARM_WINDOW_SECS: u64 = 30 * 60;
const WARM_PROBE_INTERVAL_SECS: u64 = 45;
pub(crate) const FAST_PROBE_SCHEDULE_SECS: &[u64] = &[5, 15, 45];
const FAST_POLL_STEP_SECS: u64 = 2;
const WARM_POLL_STEP_SECS: u64 = 5;

const ES_CONTINUOUS: u32 = 0x8000_0000;
const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;

#[link(name = "kernel32")]
extern "system" {
    fn SetThreadExecutionState(es_flags: u32) -> u32;
}

pub(crate) fn probe_interval_secs_for_step(fast_step: u8) -> u64 {
    FAST_PROBE_SCHEDULE_SECS
        .get(fast_step as usize)
        .copied()
        .unwrap_or(WARM_PROBE_INTERVAL_SECS)
}

pub(crate) fn is_probe_due(elapsed_secs: u64, fast_step: u8) -> bool {
    elapsed_secs >= probe_interval_secs_for_step(fast_step)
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
        let prev = unsafe { SetThreadExecutionState(flags) };
        if prev != 0 {
            self.active = awake;
        }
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
        let host = trimmed.split(':').next().unwrap_or("").trim_end_matches('.');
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

#[allow(dead_code)]
pub(in crate::bridges::mcp_server) fn should_reset_winhttp_session(
    debounced_fire: bool,
    fp_changed: bool,
    raw_net_gen: u64,
    last_reset_net_gen: Option<u64>,
) -> bool {
    fp_changed || (debounced_fire && last_reset_net_gen != Some(raw_net_gen))
}

#[allow(dead_code)]
pub(in crate::bridges::mcp_server) fn detect_sleep_resume_jump(
    last_wall_secs: u64,
    now_wall_secs: u64,
    threshold_secs: u64,
) -> bool {
    last_wall_secs > 0 && now_wall_secs.saturating_sub(last_wall_secs) >= threshold_secs
}

pub(crate) fn spawn_keep_warm_watchdog(
    state: Arc<McpState>,
    on_self_heal: fn(Arc<McpState>, u16) -> bool,
    on_auto_prune: fn(&McpState),
) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name("PetMcpKeepWarm".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let mut awake_guard = SystemAwakeGuard::new();
            let mut ctx_provider = BasicRouteContextProvider;
            let mut probe = WinHttpHeadHealthProbe::new();
            let mut last_probe: Option<Instant> = None;
            let mut consecutive_public_fails: u32 = 0;
            let mut seen_fast_gen = state.fast_probe_gen.load(Ordering::Acquire);
            let mut fast_step: u8 = 0;

            let sig = state.connectivity_signal.clone();
            let _ip_watcher = super::net_watch::register_ip_interface_watcher(sig.clone());
            let _route_watcher = super::net_watch::register_route_change_watcher(sig.clone());

            let mut seen_sig_gen: u64 = 0;
            let mut pending_ev_mask: u32 = 0;
            let mut pending_ev_since: Option<Instant> = None;
            let mut last_fast_heal_at: Option<Instant> = None;
            let mut fast_heal_armed = false;
            let mut heal_backoff = AutoHealBackoff::new();

            let mut prev_snap = ctx_provider.snapshot();
            let mut resume_burst = PostResumeBurst::new();
            resume_burst.trigger();
            let mut burst_probe_due = false;
            let mut fast_confirm_due = false;
            let mut last_fail_local_ok = false;
            let mut watchdog_cb = WatchdogCircuitBreaker::new();

            const AUTO_PRUNE_DEAD_INTERVAL_SECS: u64 = 900;
            let mut last_wall_secs: u64 = now_epoch_f64().max(0.0) as u64;
            let mut last_mono_instant = Instant::now();
            let mut last_auto_prune = Instant::now();
            let mut poll_tick: u64 = 0;

            loop {
                if state.stop_flag.load(Ordering::Acquire) {
                    break;
                }
                state.spill_store.prune_expired();
                if last_auto_prune.elapsed().as_secs() >= AUTO_PRUNE_DEAD_INTERVAL_SECS {
                    last_auto_prune = Instant::now();
                    on_auto_prune(&state);
                }
                if poll_tick.is_multiple_of(6) {
                    let _ = crate::platform::desktop_ctl::dxgi_capture::evict_idle_dxgi_cache(90);
                }

                // 1. Collect OS connectivity/power/display events from ConnectivitySignal.
                let (cur_sig_gen, new_mask) = sig.take_events();
                if cur_sig_gen != seen_sig_gen {
                    seen_sig_gen = cur_sig_gen;
                }
                if new_mask != 0 {
                    pending_ev_mask |= new_mask;
                    pending_ev_since = Some(Instant::now());
                }

                // 2. Detect S0ix / sleep clock jump by subtracting monotonic elapsed seconds.
                let now_secs = now_epoch_f64().max(0.0) as u64;
                let wall_delta = now_secs.saturating_sub(last_wall_secs);
                let mono_delta = last_mono_instant.elapsed().as_secs();
                if last_wall_secs > 0
                    && detect_sleep_resume_jump_mono(wall_delta, mono_delta, SLEEP_RESUME_CLOCK_JUMP_SECS)
                {
                    crate::core::record_diagnostic(
                        "mcp",
                        &format!("keep_warm: clock jump detected (wall={wall_delta}s, mono={mono_delta}s); arming fast heal"),
                    );
                    pending_ev_mask |= EV_CLOCK_JUMP;
                    pending_ev_since = Some(Instant::now());
                    state.note_mcp_activity();
                }

                // 3. Snapshot current network context & evaluate adaptive debounce.
                let curr_snap = ctx_provider.snapshot();
                let fp_changed = super::net_watch::has_network_fingerprint_changed(
                    &prev_snap.fingerprint_string(),
                    &curr_snap.fingerprint_string(),
                );
                if fp_changed && pending_ev_since.is_none() {
                    pending_ev_mask |= EV_ROUTE_TABLE;
                    pending_ev_since = Some(Instant::now());
                }

                let is_power_wake = (pending_ev_mask & (EV_POWER_RESUME | EV_CLOCK_JUMP | EV_DISPLAY_WAKE)) != 0;
                let req_debounce_ms = if is_power_wake {
                    if curr_snap.is_offline() { 1_300 } else { 300 }
                } else {
                    debounce_ms_for_transition(&prev_snap, &curr_snap)
                };

                let debounced_fire = pending_ev_since
                    .is_some_and(|t| t.elapsed().as_millis() as u64 >= req_debounce_ms);

                if debounced_fire {
                    let ev_mask = pending_ev_mask;
                    pending_ev_mask = 0;
                    pending_ev_since = None;
                    let coalesced = should_coalesce_power_display_ms(
                        last_fast_heal_at.map(|t| t.elapsed().as_millis() as u64),
                        ev_mask,
                    );
                    if !coalesced {
                        fast_heal_armed = true;
                        probe.reset_transport();
                        last_probe = None;
                        resume_burst.trigger();
                        state.last_public_probe_ok.store(false, Ordering::Release);
                        if !curr_snap.is_offline() {
                            last_fast_heal_at = Some(Instant::now());
                            crate::core::record_diagnostic(
                                "mcp",
                                &format!(
                                    "keep_warm: connectivity event 0x{ev_mask:x} ({}); fast-path armed",
                                    curr_snap.fingerprint_string()
                                ),
                            );
                            state.tunnel.wake_watchdog();
                        }
                    }
                }
                if !curr_snap.is_offline() || !prev_snap.is_offline() {
                    prev_snap = curr_snap.clone();
                }

                // 4. External fast_probe_gen bump (P0-2: NEVER call watchdog_cb.on_probe_healthy here).
                let cur_fast_gen = state.fast_probe_gen.load(Ordering::Acquire);
                if cur_fast_gen != seen_fast_gen {
                    seen_fast_gen = cur_fast_gen;
                    fast_step = 0;
                    last_probe = None;
                    consecutive_public_fails = 0;
                    state.consecutive_public_fails.store(0, Ordering::Release);
                    probe.reset_transport();
                    resume_burst.trigger();
                }

                // 5. SystemAwakeGuard (P0-6: warmWindowMins=0 holds awake ONLY when tunnel_desired).
                let now_mono = state.started_at.elapsed().as_secs().saturating_add(1);
                let last_act_mono = state.last_activity_mono_secs.load(Ordering::Acquire);
                let window_secs = state.store.warm_window_mins().saturating_mul(60);
                let tunnel_desired = state.store.get_tunnel_desired();
                let warm = is_within_warm_window(last_act_mono, now_mono, window_secs);
                awake_guard.set_awake(should_hold_system_awake(warm, window_secs, tunnel_desired));

                // Snapshot wall & mono right before probe/heal (P1-11).
                last_wall_secs = now_epoch_f64().max(0.0) as u64;
                last_mono_instant = Instant::now();

                let probe_active = super::net_watch::should_probe_public_always_on(
                    warm,
                    tunnel_desired,
                    burst_probe_due || fast_heal_armed || resume_burst.is_active(),
                );

                if probe_active {
                    let due = last_probe.is_none_or(|t| {
                        is_probe_due_with_burst(
                            t.elapsed().as_secs(),
                            fast_step,
                            burst_probe_due || fast_confirm_due || fast_heal_armed || resume_burst.is_active(),
                        )
                    });
                    if due {
                        burst_probe_due = false;
                        fast_confirm_due = false;
                        let was_initial = last_probe.is_none();
                        last_probe = Some(Instant::now());
                        let port = state.bound_port.load(Ordering::Relaxed);
                        if port > 0 {
                            if let Some((host, probe_path)) = state.tunnel.public_probe_target(port) {
                                let timeout_ms = if fast_heal_armed {
                                    FAST_PROBE_TIMEOUT_MS
                                } else {
                                    NORMAL_PROBE_TIMEOUT_MS
                                };
                                let t0 = Instant::now();
                                let probe_res = probe.probe_public_path_detailed(&host, &probe_path, timeout_ms);
                                let ok = probe_res.is_ok();
                                let elapsed_ms = t0.elapsed().as_millis().min(u64::MAX as u128) as u64;
                                let prev_ok = state.last_public_probe_ok.swap(ok, Ordering::Release);
                                state.last_public_probe_ms.store(elapsed_ms, Ordering::Release);
                                let eff_timeout = if host.ends_with(".ts.net") {
                                    timeout_ms.max(EXTERNAL_TS_MIN_TIMEOUT_MS)
                                } else {
                                    timeout_ms
                                };
                                let slow_threshold = (eff_timeout.max(1) as u64).saturating_mul(2);
                                if elapsed_ms > slow_threshold {
                                    crate::core::record_diagnostic(
                                        "tunnel",
                                        &format!(
                                            "keep_warm: slow public probe {host}/health took {elapsed_ms}ms (> 2x timeout {eff_timeout}ms, ok={ok})"
                                        ),
                                    );
                                }
                                match probe_res {
                                    Ok(outcome) => {
                                        fast_heal_armed = false;
                                        consecutive_public_fails = 0;
                                        last_fail_local_ok = false;
                                        state.consecutive_public_fails.store(0, Ordering::Release);
                                        if let Some(ip) = outcome.resolved_ip {
                                            *lock_mutex(&state.last_public_probe_ip) = ip;
                                        }
                                        let had_err = {
                                            let mut g = lock_mutex(&state.last_public_probe_error);
                                            let was = !g.is_empty();
                                            g.clear();
                                            was
                                        };
                                        if !prev_ok || had_err {
                                            state.bump_status_seq();
                                        }
                                        heal_backoff.on_probe_healthy();
                                        watchdog_cb.on_probe_healthy();
                                        resume_burst.reset();
                                        fast_step = 2;
                                    }
                                    Err(failure) => {
                                        consecutive_public_fails = consecutive_public_fails.saturating_add(1);
                                        state.consecutive_public_fails.store(consecutive_public_fails, Ordering::Release);
                                        if let Some(ip) = failure.resolved_ip.as_ref() {
                                            *lock_mutex(&state.last_public_probe_ip) = ip.clone();
                                        }
                                        let skip_offline = should_skip_heal_for_probe_failure(&failure, curr_snap.is_offline());
                                        if consecutive_public_fails >= 2 || fast_heal_armed || skip_offline {
                                            let mut err_g = lock_mutex(&state.last_public_probe_error);
                                            if *err_g != failure.reason {
                                                *err_g = failure.reason.clone();
                                                drop(err_g);
                                                state.bump_status_seq();
                                            }
                                        }
                                        let local_ok = probe_local_health(port);
                                        last_fail_local_ok = local_ok;
                                        if consecutive_public_fails == 1 && local_ok && !fast_heal_armed && !skip_offline {
                                            probe.reset_transport();
                                        }
                                        let min_fails = if fast_heal_armed { 1 } else { 2 };
                                        if skip_offline {
                                            if consecutive_public_fails == 1 || consecutive_public_fails.is_multiple_of(5) {
                                                crate::core::record_diagnostic(
                                                    "tunnel",
                                                    &format!(
                                                        "keep_warm: skipping funnel heal (offline/DoH unreachable, fails={consecutive_public_fails}, reason={})",
                                                        failure.reason
                                                    ),
                                                );
                                            }
                                            fast_heal_armed = false;
                                            fast_step = fast_step.saturating_add(1).min(2);
                                        } else if should_trigger_watchdog_heal_with_min(&host, consecutive_public_fails, local_ok, min_fails) {
                                            let heal_now = now_epoch_f64().max(0.0) as u64;
                                            if heal_backoff.can_heal(heal_now, curr_snap.is_offline()) {
                                                crate::core::record_diagnostic(
                                                    "tunnel",
                                                    &format!(
                                                        "keep_warm: public probe {host}/health failed {consecutive_public_fails}x ({}, {elapsed_ms}ms, fast={fast_heal_armed}); waking heal",
                                                        failure.reason
                                                    ),
                                                );
                                                let (should_wake, next_fails) = decide_watchdog_heal(&mut watchdog_cb, heal_now, consecutive_public_fails);
                                                if should_wake {
                                                    last_fail_local_ok = false;
                                                    if on_self_heal(Arc::clone(&state), port) {
                                                        heal_backoff.record_heal(heal_now);
                                                    } else {
                                                        state.tunnel.wake_watchdog();
                                                    }
                                                } else {
                                                    crate::core::record_diagnostic("tunnel", "keep_warm: watchdog circuit breaker open (3 resets/10m)");
                                                }
                                                consecutive_public_fails = next_fails;
                                                state.consecutive_public_fails.store(consecutive_public_fails, Ordering::Release);
                                            }
                                            fast_heal_armed = false;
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
                    fast_heal_armed = false;
                    consecutive_public_fails = 0;
                    last_fail_local_ok = false;
                    fast_confirm_due = false;
                    state.consecutive_public_fails.store(0, Ordering::Release);
                }

                let base_wait_ms = if warm && fast_step < 2 {
                    FAST_POLL_STEP_SECS * 1000
                } else {
                    WARM_POLL_STEP_SECS * 1000
                };
                let wait_ms = if let Some(t) = pending_ev_since {
                    req_debounce_ms.saturating_sub(t.elapsed().as_millis() as u64).max(50)
                } else if let Some(fc_ms) = super::net_watch::fast_confirm_delay_ms(consecutive_public_fails, last_fail_local_ok) {
                    fast_confirm_due = true;
                    fc_ms
                } else if let Some(ms) = resume_burst.next_delay_ms() {
                    burst_probe_due = true;
                    ms
                } else {
                    apply_jitter_15pct_ms(base_wait_ms, poll_tick)
                };
                poll_tick = poll_tick.wrapping_add(1);
                sig.wait_timeout_if_unchanged(seen_sig_gen, &state.stop_flag, Duration::from_millis(wait_ms));
            }
        })
        .ok()
}

// ---------- Sub-Plan 13A: Deterministic Jitter, Post-Resume Burst & Circuit Breaker ----------

pub(crate) const POST_RESUME_BURST_DELAYS_MS: &[u64] = &[1_500, 3_000, 6_000];
pub(crate) const WATCHDOG_CB_MAX_RESETS: usize = 3;
pub(crate) const WATCHDOG_CB_WINDOW_SECS: u64 = 600;

pub(crate) fn apply_jitter_15pct_ms(base_ms: u64, tick: u64) -> u64 {
    let mixed = tick
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .rotate_left(17)
        .wrapping_add(0xBF58_476D_1CE4_E5B9);
    let pct_delta = (mixed % 31) as i64 - 15;
    let factor = (100 + pct_delta) as u64;
    base_ms.saturating_mul(factor).div_ceil(100).max(100)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PostResumeBurst {
    step: u8,
    active: bool,
}

impl PostResumeBurst {
    pub(crate) fn new() -> Self { Self::default() }
    pub(crate) fn trigger(&mut self) { self.step = 0; self.active = true; }
    pub(crate) fn is_active(&self) -> bool { self.active }
    pub(crate) fn reset(&mut self) { self.step = 0; self.active = false; }
    pub(crate) fn next_delay_ms(&mut self) -> Option<u64> {
        if !self.active { return None; }
        match POST_RESUME_BURST_DELAYS_MS.get(self.step as usize).copied() {
            Some(ms) => {
                self.step = self.step.saturating_add(1);
                if (self.step as usize) >= POST_RESUME_BURST_DELAYS_MS.len() { self.active = false; }
                Some(ms)
            }
            None => { self.reset(); None }
        }
    }
}

pub(crate) fn is_probe_due_with_burst(elapsed_secs: u64, fast_step: u8, burst_active: bool) -> bool {
    burst_active || is_probe_due(elapsed_secs, fast_step)
}

pub(crate) fn decide_watchdog_heal(
    cb: &mut WatchdogCircuitBreaker,
    now_secs: u64,
    consecutive_fails: u32,
) -> (bool, u32) {
    if cb.allow_reset(now_secs) {
        cb.record_reset(now_secs);
        (true, 0)
    } else {
        (false, consecutive_fails)
    }
}

/// Pure step simulator for auto-heal policy (unit-tested without network or sleeps).
#[cfg(test)]
pub(crate) struct HealSimState {
    pub(crate) fails: u32,
    pub(crate) backoff: AutoHealBackoff,
    pub(crate) cb: WatchdogCircuitBreaker,
}

#[cfg(test)]
pub(crate) fn evaluate_probe_failure_heal(
    host: &str,
    failure: &PublicProbeFailure,
    sim: &mut HealSimState,
    local_ok: bool,
    offline: bool,
    now_secs: u64,
) -> bool {
    sim.fails = sim.fails.saturating_add(1);
    if should_skip_heal_for_probe_failure(failure, offline) {
        return false;
    }
    if should_trigger_watchdog_heal_with_min(host, sim.fails, local_ok, 2)
        && sim.backoff.can_heal(now_secs, offline)
    {
        let (should_wake, next_fails) = decide_watchdog_heal(&mut sim.cb, now_secs, sim.fails);
        sim.fails = next_fails;
        if should_wake {
            sim.backoff.record_heal(now_secs);
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, Default)]
pub(crate) struct WatchdogCircuitBreaker {
    reset_timestamps_secs: Vec<u64>,
}

impl WatchdogCircuitBreaker {
    pub(crate) fn new() -> Self { Self::default() }
    fn prune(&mut self, now_secs: u64) {
        self.reset_timestamps_secs
            .retain(|&ts| now_secs.saturating_sub(ts) < WATCHDOG_CB_WINDOW_SECS);
    }
    pub(crate) fn allow_reset(&mut self, now_secs: u64) -> bool {
        self.prune(now_secs);
        self.reset_timestamps_secs.len() < WATCHDOG_CB_MAX_RESETS
    }
    pub(crate) fn record_reset(&mut self, now_secs: u64) {
        self.prune(now_secs);
        self.reset_timestamps_secs.push(now_secs);
    }
    pub(crate) fn on_probe_healthy(&mut self) { self.reset_timestamps_secs.clear(); }
    #[cfg(test)]
    pub(crate) fn recent_count(&mut self, now_secs: u64) -> usize {
        self.prune(now_secs);
        self.reset_timestamps_secs.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_14p1_post_resume_burst_bypasses_5s_probe_floor() {
        assert!(!is_probe_due_with_burst(1, 0, false));
        assert!(!is_probe_due_with_burst(3, 0, false));
        assert!(is_probe_due_with_burst(1, 0, true));
        assert!(is_probe_due_with_burst(3, 2, true));
        let mut burst = PostResumeBurst::new();
        burst.trigger();
        assert!(burst.is_active());
        assert_eq!(burst.next_delay_ms(), Some(1_500));
        assert_eq!(burst.next_delay_ms(), Some(3_000));
        assert_eq!(burst.next_delay_ms(), Some(6_000));
        assert!(!burst.is_active());
    }

    #[test]
    fn test_14p1_circuit_breaker_open_preserves_consecutive_fails() {
        let mut cb = WatchdogCircuitBreaker::new();
        assert_eq!(decide_watchdog_heal(&mut cb, 100, 2), (true, 0));
        assert_eq!(decide_watchdog_heal(&mut cb, 120, 2), (true, 0));
        assert_eq!(decide_watchdog_heal(&mut cb, 140, 2), (true, 0));
        assert_eq!(decide_watchdog_heal(&mut cb, 160, 5), (false, 5));
    }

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
        assert!(is_within_warm_window(T0 + 10, T0, MCP_WARM_WINDOW_SECS));
        assert_eq!(warm_remaining_secs(T0 + 10, T0, MCP_WARM_WINDOW_SECS), 1800);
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
        assert_eq!(select_public_probe_host(&hosts).as_deref(), Some("laptop-1.tailbb7641.ts.net"));
        assert_eq!(select_public_probe_host(&["127.0.0.1".to_string(), "evil.example.com".to_string()]), None);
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
    fn should_trigger_watchdog_heal_requires_two_fails_local_ok_and_tunnel_host() {
        assert!(!should_trigger_watchdog_heal("box.tailnet.ts.net", 0, true));
        assert!(!should_trigger_watchdog_heal("box.tailnet.ts.net", 1, true));
        assert!(should_trigger_watchdog_heal("box.tailnet.ts.net", 2, true));
        assert!(should_trigger_watchdog_heal("box.tailnet.ts.net", 3, true));
        assert!(!should_trigger_watchdog_heal("box.tailnet.ts.net", 2, false));
        assert!(!should_trigger_watchdog_heal("demo.trycloudflare.com", 1, true));
        assert!(should_trigger_watchdog_heal("demo.trycloudflare.com", 2, true));
        assert!(should_trigger_watchdog_heal("demo.trycloudflare.com", 5, true));
        assert!(!should_trigger_watchdog_heal("demo.trycloudflare.com", 2, false));
        assert!(!should_trigger_watchdog_heal("evil.example.com", 5, true));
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

    #[test]
    fn test_13a_jitter_stays_within_plus_minus_15_pct() {
        for tick in 0..200u64 {
            let j = apply_jitter_15pct_ms(5_000, tick);
            assert!((4_250..=5_750).contains(&j), "out of bounds: {j}");
        }
    }

    #[test]
    fn test_13a_post_resume_burst_sequence_1500_3000_6000() {
        let mut burst = PostResumeBurst::new();
        assert_eq!(burst.next_delay_ms(), None);
        burst.trigger();
        assert_eq!(burst.next_delay_ms(), Some(1_500));
        assert_eq!(burst.next_delay_ms(), Some(3_000));
        assert_eq!(burst.next_delay_ms(), Some(6_000));
        assert_eq!(burst.next_delay_ms(), None);
        burst.trigger();
        assert_eq!(burst.next_delay_ms(), Some(1_500));
        burst.reset();
        assert_eq!(burst.next_delay_ms(), None);
    }

    #[test]
    fn test_13a_watchdog_circuit_breaker_3_per_10m_and_green_reset() {
        let mut cb = WatchdogCircuitBreaker::new();
        const T0: u64 = 1_750_000_000;
        assert!(cb.allow_reset(T0));
        cb.record_reset(T0);
        cb.record_reset(T0 + 60);
        cb.record_reset(T0 + 120);
        assert!(!cb.allow_reset(T0 + 180));
        assert_eq!(cb.recent_count(T0 + 180), 3);
        assert!(cb.allow_reset(T0 + 600));
        cb.on_probe_healthy();
        assert_eq!(cb.recent_count(T0 + 200), 0);
        assert!(cb.allow_reset(T0 + 200));
    }

    #[test]
    fn external_probe_failure_triggers_single_heal_with_backoff_and_skips_offline() {
        use super::super::external_probe::PublicProbeErrorKind;

        let mk_fail = |kind| PublicProbeFailure {
            kind,
            status_code: 0,
            win_err: 0,
            resolved_ip: None,
            reason: "sim".into(),
        };
        let host = "laptop-1.tailbb7641.ts.net";
        let mut sim = HealSimState {
            fails: 0,
            backoff: AutoHealBackoff::new(),
            cb: WatchdogCircuitBreaker::new(),
        };

        // 1st failure does NOT trigger heal.
        assert!(!evaluate_probe_failure_heal(
            host, &mk_fail(PublicProbeErrorKind::ConnectOrTlsFailed), &mut sim, true, false, 100
        ));
        assert_eq!(sim.fails, 1);

        // 2nd consecutive failure triggers EXACTLY 1 reset/re-bind.
        assert!(evaluate_probe_failure_heal(
            host, &mk_fail(PublicProbeErrorKind::ConnectOrTlsFailed), &mut sim, true, false, 105
        ));
        assert_eq!(sim.fails, 0);
        assert_eq!(sim.backoff.consecutive_heals(), 1);

        // Subsequent failures inside the 15s backoff window do NOT spam reset.
        assert!(!evaluate_probe_failure_heal(
            host, &mk_fail(PublicProbeErrorKind::ConnectOrTlsFailed), &mut sim, true, false, 110
        ));
        assert!(!evaluate_probe_failure_heal(
            host, &mk_fail(PublicProbeErrorKind::ConnectOrTlsFailed), &mut sim, true, false, 119
        ));
        // After 15s cooldown (105 + 15 = 120), 1 more heal is allowed (backoff becomes 30s).
        assert!(evaluate_probe_failure_heal(
            host, &mk_fail(PublicProbeErrorKind::ConnectOrTlsFailed), &mut sim, true, false, 120
        ));
        assert_eq!(sim.backoff.required_cooldown_secs(), 30);

        // True Internet outage (DohUnreachable) triggers 0 heals.
        let mut off_sim = HealSimState {
            fails: 0,
            backoff: AutoHealBackoff::new(),
            cb: WatchdogCircuitBreaker::new(),
        };
        for step in 0..5u64 {
            assert!(!evaluate_probe_failure_heal(
                host, &mk_fail(PublicProbeErrorKind::DohUnreachable), &mut off_sim, true, false, 200 + step * 60
            ));
        }
        assert_eq!(off_sim.backoff.consecutive_heals(), 0);
    }
}
