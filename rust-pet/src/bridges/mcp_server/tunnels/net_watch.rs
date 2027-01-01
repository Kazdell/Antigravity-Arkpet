//! Network-Ready Boot & Wi-Fi Switch detector for MCP Tunnel (P22a — QA-hardened).
//!
//! - Uses Windows `NotifyIpInterfaceChange` (`iphlpapi.dll`) whose callback ONLY bumps an
//!   `AtomicU64` and notifies the keep-warm `Condvar` (zero blocking in OS callback).
//! - Applies a 1800ms debounce window to collapse 4–6 burst DHCP/IPv6 events on Wi-Fi switch.
//! - Calls `CancelMibChangeNotify2` in `Drop` when the keep-warm thread exits on app shutdown.
//! - Also retains zero-packet IPv4 routing fingerprint detection as belt-and-suspenders.
//! - NEVER checks AC/battery power state.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub(crate) const EV_IP_INTERFACE: u32 = 1 << 0;
pub(crate) const EV_ROUTE_TABLE: u32 = 1 << 1;
pub(crate) const EV_POWER_RESUME: u32 = 1 << 2;
pub(crate) const EV_DISPLAY_WAKE: u32 = 1 << 3;
pub(crate) const EV_CLOCK_JUMP: u32 = 1 << 4;
#[allow(dead_code)]
pub(crate) const EV_EXTERNAL_PROFILE: u32 = 1 << 5;

/// Wave 16A (SP-1 rev 1.3): Burst-coalescing connectivity signal with dedicated keep-warm Condvar.
#[derive(Clone)]
pub(crate) struct ConnectivitySignal {
    gen: Arc<AtomicU64>,
    mask: Arc<AtomicU32>,
    wake_pending: Arc<AtomicBool>,
    wake: Arc<(Mutex<()>, Condvar)>,
}

impl ConnectivitySignal {
    pub(crate) fn new() -> Self {
        Self {
            gen: Arc::new(AtomicU64::new(0)),
            mask: Arc::new(AtomicU32::new(0)),
            wake_pending: Arc::new(AtomicBool::new(false)),
            wake: Arc::new((Mutex::new(()), Condvar::new())),
        }
    }

    pub(crate) fn emit(&self, flag: u32) {
        self.mask.fetch_or(flag, Ordering::AcqRel);
        self.gen.fetch_add(1, Ordering::AcqRel);
        if !self.wake_pending.swap(true, Ordering::AcqRel) {
            let _g = self.wake.0.lock().unwrap_or_else(|e| e.into_inner());
            self.wake.1.notify_all();
        }
    }

    pub(crate) fn wake_only(&self) {
        let _g = self.wake.0.lock().unwrap_or_else(|e| e.into_inner());
        self.wake.1.notify_all();
    }

    pub(crate) fn take_events(&self) -> (u64, u32) {
        let g = self.gen.load(Ordering::Acquire);
        let m = self.mask.swap(0, Ordering::AcqRel);
        (g, m)
    }

    /// SA1-P1-1: Locks `wake.0` first, checks gen & stop_flag, clears `wake_pending` INSIDE lock.
    pub(crate) fn wait_timeout_if_unchanged(
        &self,
        seen_gen: u64,
        stop_flag: &AtomicBool,
        dur: Duration,
    ) {
        let guard = self.wake.0.lock().unwrap_or_else(|e| e.into_inner());
        if stop_flag.load(Ordering::Acquire) || self.gen.load(Ordering::Acquire) != seen_gen {
            self.wake_pending.store(false, Ordering::Release);
            return;
        }
        self.wake_pending.store(false, Ordering::Release);
        let _ = self.wake.1.wait_timeout(guard, dur);
    }

    #[cfg(test)]
    pub(crate) fn is_wake_pending(&self) -> bool {
        self.wake_pending.load(Ordering::Acquire)
    }
}

#[cfg(test)]
pub(super) const NET_CHANGE_DEBOUNCE_MS: u64 = 1800;

/// Pure helper: returns true once `NET_CHANGE_DEBOUNCE_MS` (1.8s) has elapsed since the last
/// raw OS interface event (collapses DHCP/IPv6 bursts into a single tunnel wakeup).
#[cfg(test)]
pub(super) fn should_fire_network_change_debounced(
    pending_gen: u64,
    handled_gen: u64,
    elapsed_since_last_event_ms: u64,
) -> bool {
    pending_gen > handled_gen && elapsed_since_last_event_ms >= NET_CHANGE_DEBOUNCE_MS
}

/// Pure helper: returns true when network transitioned from offline->online or switched IPv4.
pub(super) fn has_network_fingerprint_changed(prev: &str, curr: &str) -> bool {
    !curr.is_empty() && prev != curr
}

#[cfg(windows)]
mod win_notify {
    use super::*;
    use std::ffi::c_void;

    const AF_UNSPEC: u16 = 0;

    type IpInterfaceCallback = unsafe extern "system" fn(
        caller_context: *mut c_void,
        row: *mut c_void,
        notification_type: u32,
    );

    type IpRouteCallback = unsafe extern "system" fn(
        caller_context: *mut c_void,
        row: *mut c_void,
        notification_type: u32,
    );

    #[link(name = "iphlpapi")]
    extern "system" {
        fn NotifyIpInterfaceChange(
            family: u16,
            callback: IpInterfaceCallback,
            caller_context: *mut c_void,
            initial_notification: u8,
            notification_handle: *mut *mut c_void,
        ) -> u32;
        fn NotifyRouteChange2(
            family: u16,
            callback: IpRouteCallback,
            caller_context: *mut c_void,
            initial_notification: u8,
            notification_handle: *mut *mut c_void,
        ) -> u32;
        fn CancelMibChangeNotify2(notification_handle: *mut c_void) -> u32;
    }

    // Invariant (tailscale#23165): Callback only bumps AtomicU64 + Condvar inside catch_unwind;
    // never acquires global locks or enumerates Wintun adapters from the IP Helper callback thread.
    unsafe extern "system" fn on_route_change(
        caller_context: *mut c_void,
        _row: *mut c_void,
        _notification_type: u32,
    ) {
        if caller_context.is_null() {
            return;
        }
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let sig = unsafe { &*(caller_context as *const ConnectivitySignal) };
            sig.emit(EV_ROUTE_TABLE);
        }));
    }

    pub(super) struct RouteChangeWatcher {
        handle: *mut c_void,
        ctx_ptr: *mut ConnectivitySignal,
    }

    unsafe impl Send for RouteChangeWatcher {}

    impl RouteChangeWatcher {
        pub(super) fn register(signal: ConnectivitySignal) -> Option<Self> {
            let ctx_ptr = Box::into_raw(Box::new(signal));
            let mut handle: *mut c_void = std::ptr::null_mut();
            let status = unsafe {
                NotifyRouteChange2(AF_UNSPEC, on_route_change, ctx_ptr as *mut c_void, 0, &mut handle)
            };
            if status == 0 && !handle.is_null() {
                Some(Self { handle, ctx_ptr })
            } else {
                unsafe { drop(Box::from_raw(ctx_ptr)); }
                None
            }
        }
    }

    impl Drop for RouteChangeWatcher {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                unsafe { let _ = CancelMibChangeNotify2(self.handle); }
                self.handle = std::ptr::null_mut();
            }
            if !self.ctx_ptr.is_null() {
                unsafe { drop(Box::from_raw(self.ctx_ptr)); }
                self.ctx_ptr = std::ptr::null_mut();
            }
        }
    }

    unsafe extern "system" fn on_ip_interface_change(
        caller_context: *mut c_void,
        row: *mut c_void,
        _notification_type: u32,
    ) {
        // L2-21: Never unwind across an extern "system" FFI boundary (UB -> process abort).
        let _row_present = !row.is_null();
        if caller_context.is_null() {
            return;
        }
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: `caller_context` points to a boxed `ConnectivitySignal` kept alive until
            // after `CancelMibChangeNotify2` completes in `IpInterfaceWatcher::drop`.
            let sig = unsafe { &*(caller_context as *const ConnectivitySignal) };
            sig.emit(EV_IP_INTERFACE);
        }));
    }

    pub(super) struct IpInterfaceWatcher {
        handle: *mut c_void,
        ctx_ptr: *mut ConnectivitySignal,
    }

    // SAFETY: `handle` and `ctx_ptr` are owned exclusively by this guard and cancelled in Drop.
    unsafe impl Send for IpInterfaceWatcher {}

    impl IpInterfaceWatcher {
        pub(super) fn register(signal: ConnectivitySignal) -> Option<Self> {
            let ctx_ptr = Box::into_raw(Box::new(signal));
            let mut handle: *mut c_void = std::ptr::null_mut();
            // SAFETY: Valid FFI arguments; `ctx_ptr` stays valid until after `CancelMibChangeNotify2`.
            let status = unsafe {
                NotifyIpInterfaceChange(
                    AF_UNSPEC,
                    on_ip_interface_change,
                    ctx_ptr as *mut c_void,
                    0,
                    &mut handle,
                )
            };
            if status == 0 && !handle.is_null() {
                Some(Self { handle, ctx_ptr })
            } else {
                // SAFETY: Registration failed so callback will never fire; reclaim box.
                unsafe {
                    drop(Box::from_raw(ctx_ptr));
                }
                None
            }
        }
    }

    impl Drop for IpInterfaceWatcher {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                // SAFETY: `CancelMibChangeNotify2` waits for any in-flight callback to finish before returning.
                unsafe {
                    let _ = CancelMibChangeNotify2(self.handle);
                }
                self.handle = std::ptr::null_mut();
            }
            if !self.ctx_ptr.is_null() {
                // SAFETY: Safe to free after `CancelMibChangeNotify2` has completed.
                unsafe {
                    drop(Box::from_raw(self.ctx_ptr));
                }
                self.ctx_ptr = std::ptr::null_mut();
            }
        }
    }
}

#[cfg(windows)]
pub(super) fn register_ip_interface_watcher(signal: ConnectivitySignal) -> Option<impl Drop> {
    win_notify::IpInterfaceWatcher::register(signal)
}

#[cfg(not(windows))]
pub(super) fn register_ip_interface_watcher(_signal: ConnectivitySignal) -> Option<()> {
    None
}

#[cfg(windows)]
pub(super) fn register_route_change_watcher(signal: ConnectivitySignal) -> Option<impl Drop> {
    win_notify::RouteChangeWatcher::register(signal)
}

#[cfg(not(windows))]
pub(super) fn register_route_change_watcher(_signal: ConnectivitySignal) -> Option<()> {
    None
}

pub(super) const FAST_CONFIRM_DELAY_MS: u64 = 2_000;

#[cfg(test)]
pub(super) fn pending_net_debounce_wait_ms(
    raw_net_gen: u64,
    handled_net_gen: u64,
    elapsed_ms: u64,
) -> Option<u64> {
    if raw_net_gen > handled_net_gen {
        Some(NET_CHANGE_DEBOUNCE_MS.saturating_sub(elapsed_ms).max(50))
    } else {
        None
    }
}

/// P1-26: Keep public HTTPS health probes running whenever `tunnel_desired` is enabled
/// (independent of `SystemAwakeGuard`'s warm window), or during warm/burst windows.
pub(super) fn should_probe_public_always_on(
    warm: bool,
    tunnel_desired: bool,
    burst_active: bool,
) -> bool {
    tunnel_desired || warm || burst_active
}

/// P1-26: Re-probe after 2s on the first public failure while local listener is healthy.
pub(super) fn fast_confirm_delay_ms(
    consecutive_public_fails: u32,
    local_health_ok: bool,
) -> Option<u64> {
    (consecutive_public_fails == 1 && local_health_ok).then_some(FAST_CONFIRM_DELAY_MS)
}

#[cfg(test)]
mod tests {
    use super::{
        has_network_fingerprint_changed, should_fire_network_change_debounced,
        NET_CHANGE_DEBOUNCE_MS,
    };

    #[test]
    fn test_p22a_network_fingerprint_change_detection() {
        assert!(!has_network_fingerprint_changed("", ""));
        assert!(has_network_fingerprint_changed("", "192.168.1.42"));
        assert!(!has_network_fingerprint_changed("192.168.1.42", "192.168.1.42"));
        assert!(has_network_fingerprint_changed("10.0.0.15", "192.168.1.42"));
        assert!(!has_network_fingerprint_changed("192.168.1.42", ""));
    }

    #[test]
    fn test_p22a_notify_ip_interface_debounce_collapses_wifi_burst() {
        // No new events -> false
        assert!(!should_fire_network_change_debounced(0, 0, 5000));
        assert!(!should_fire_network_change_debounced(4, 4, 5000));
        // Burst still settling (< 1800ms) -> wait
        assert!(!should_fire_network_change_debounced(4, 0, NET_CHANGE_DEBOUNCE_MS - 1));
        // Settled >= 1800ms -> fire once
        assert!(should_fire_network_change_debounced(4, 0, NET_CHANGE_DEBOUNCE_MS));
    }

    #[test]
    fn test_pending_net_debounce_wait_ms_clamps_sleep() {
        assert_eq!(super::pending_net_debounce_wait_ms(0, 0, 100), None);
        assert_eq!(super::pending_net_debounce_wait_ms(3, 3, 100), None);
        assert_eq!(super::pending_net_debounce_wait_ms(4, 3, 200), Some(1_600));
        assert_eq!(super::pending_net_debounce_wait_ms(4, 3, 1_790), Some(50));
        assert_eq!(super::pending_net_debounce_wait_ms(4, 3, 5_000), Some(50));
    }

    #[test]
    fn p1_26_should_probe_public_always_on() {
        assert!(!super::should_probe_public_always_on(false, false, false));
        assert!(super::should_probe_public_always_on(true, false, false));
        assert!(super::should_probe_public_always_on(false, true, false));
        assert!(super::should_probe_public_always_on(false, false, true));
        assert!(super::should_probe_public_always_on(true, true, true));
    }

    #[test]
    fn p1_26_fast_confirm_delay_only_on_first_fail_with_local_ok() {
        assert_eq!(super::fast_confirm_delay_ms(0, true), None);
        assert_eq!(
            super::fast_confirm_delay_ms(1, true),
            Some(super::FAST_CONFIRM_DELAY_MS)
        );
        assert_eq!(super::fast_confirm_delay_ms(1, false), None);
        assert_eq!(super::fast_confirm_delay_ms(2, true), None);
    }

    #[test]
    fn test_16a_route_burst_wake_pending_coalesce_inside_lock() {
        let sig = super::ConnectivitySignal::new();
        for _ in 0..50 {
            sig.emit(super::EV_ROUTE_TABLE);
        }
        assert!(sig.is_wake_pending());
        let (g, mask) = sig.take_events();
        assert_eq!(g, 50);
        assert_eq!(mask, super::EV_ROUTE_TABLE);
        // Consumer sees changed gen -> returns immediately and clears wake_pending inside lock.
        let stop = std::sync::atomic::AtomicBool::new(false);
        sig.wait_timeout_if_unchanged(0, &stop, std::time::Duration::from_millis(1));
        assert!(!sig.is_wake_pending());
    }
}
