//! Network-Ready Boot & Wi-Fi Switch detector for MCP Tunnel (P22a — QA-hardened).
//!
//! - Uses Windows `NotifyIpInterfaceChange` (`iphlpapi.dll`) whose callback ONLY bumps an
//!   `AtomicU64` and notifies the keep-warm `Condvar` (zero blocking in OS callback).
//! - Applies a 1800ms debounce window to collapse 4–6 burst DHCP/IPv6 events on Wi-Fi switch.
//! - Calls `CancelMibChangeNotify2` in `Drop` when the keep-warm thread exits on app shutdown.
//! - Also retains zero-packet IPv4 routing fingerprint detection as belt-and-suspenders.
//! - NEVER checks AC/battery power state.

use std::net::UdpSocket;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub(super) const NET_CHANGE_DEBOUNCE_MS: u64 = 1800;

/// Pure helper: returns true once `NET_CHANGE_DEBOUNCE_MS` (1.8s) has elapsed since the last
/// raw OS interface event (collapses DHCP/IPv6 bursts into a single tunnel wakeup).
pub(super) fn should_fire_network_change_debounced(
    pending_gen: u64,
    handled_gen: u64,
    elapsed_since_last_event_ms: u64,
) -> bool {
    pending_gen > handled_gen && elapsed_since_last_event_ms >= NET_CHANGE_DEBOUNCE_MS
}

fn probe_route_local_ip(bind_addr: &str, remote_addr: &str) -> Option<String> {
    let sock = UdpSocket::bind(bind_addr).ok()?;
    sock.connect(remote_addr).ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_unspecified() || ip.is_loopback() {
        None
    } else {
        Some(ip.to_string())
    }
}

/// Returns a composite active network fingerprint across IPv4, IPv6, and Tailscale routes
/// (empty string when offline across all probed families).
pub(super) fn detect_active_ipv4_fingerprint() -> String {
    let v4 = probe_route_local_ip("0.0.0.0:0", "1.1.1.1:80");
    let v6 = probe_route_local_ip("[::]:0", "[2606:4700:4700::1111]:80");
    let ts = probe_route_local_ip("0.0.0.0:0", "100.100.100.100:80");
    let mut parts = Vec::with_capacity(3);
    if let Some(ip) = v4 {
        parts.push(format!("v4={ip}"));
    }
    if let Some(ip) = v6 {
        parts.push(format!("v6={ip}"));
    }
    if let Some(ip) = ts {
        parts.push(format!("ts={ip}"));
    }
    parts.join("|")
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

    #[link(name = "iphlpapi")]
    extern "system" {
        fn NotifyIpInterfaceChange(
            family: u16,
            callback: IpInterfaceCallback,
            caller_context: *mut c_void,
            initial_notification: u8,
            notification_handle: *mut *mut c_void,
        ) -> u32;
        fn CancelMibChangeNotify2(notification_handle: *mut c_void) -> u32;
    }

    struct CallbackCtx {
        gen: Arc<AtomicU64>,
        wake_fn: Box<dyn Fn() + Send + Sync>,
    }

    unsafe extern "system" fn on_ip_interface_change(
        caller_context: *mut c_void,
        row: *mut c_void,
        _notification_type: u32,
    ) {
        // L2-21: Never unwind across an extern "system" FFI boundary (UB -> process abort).
        // `row` (PMIB_IPINTERFACE_ROW) is OPTIONAL and may be NULL (e.g. InitialNotification == TRUE);
        // we never dereference it when null.
        let _row_present = !row.is_null();
        if caller_context.is_null() {
            return;
        }
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: `caller_context` points to a boxed `CallbackCtx` kept alive until
            // after `CancelMibChangeNotify2` completes in `IpInterfaceWatcher::drop`.
            let ctx = unsafe { &*(caller_context as *const CallbackCtx) };
            ctx.gen.fetch_add(1, Ordering::Release);
            (ctx.wake_fn)();
        }));
    }

    pub(super) struct IpInterfaceWatcher {
        handle: *mut c_void,
        ctx_ptr: *mut CallbackCtx,
    }

    // SAFETY: `handle` and `ctx_ptr` are owned exclusively by this guard and cancelled in Drop.
    unsafe impl Send for IpInterfaceWatcher {}

    impl IpInterfaceWatcher {
        pub(super) fn register(
            gen: Arc<AtomicU64>,
            wake_fn: Box<dyn Fn() + Send + Sync>,
        ) -> Option<Self> {
            let ctx = Box::new(CallbackCtx { gen, wake_fn });
            let ctx_ptr = Box::into_raw(ctx);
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
pub(super) fn register_ip_interface_watcher(
    gen: Arc<AtomicU64>,
    wake_fn: Box<dyn Fn() + Send + Sync>,
) -> Option<impl Drop> {
    win_notify::IpInterfaceWatcher::register(gen, wake_fn)
}

#[cfg(not(windows))]
pub(super) fn register_ip_interface_watcher(
    _gen: Arc<AtomicU64>,
    _wake_fn: Box<dyn Fn() + Send + Sync>,
) -> Option<()> {
    None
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
}
