//! Wave 16A (SP-1): Open-Closed Network Context Provider & Profile Hook.
//! Strict 1-way DAG: `net_watch <- net_context <- heal_policy <- keep_warm <- tunnels::mod`.

use std::net::UdpSocket;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct NetworkSnapshot {
    pub ipv4: Option<String>,
    pub ipv6: Option<String>,
    pub tailscale_ip: Option<String>,
    pub vpn_active: bool,
    pub dual_homed: bool,
    pub active_profile_hint: Option<String>,
}

impl NetworkSnapshot {
    pub(crate) fn is_offline(&self) -> bool {
        self.ipv4.is_none() && self.ipv6.is_none()
    }

    /// Preserves legacy `v4=...|v6=...|ts=...` format (omits `None` fields).
    pub(crate) fn fingerprint_string(&self) -> String {
        let mut parts = Vec::with_capacity(3);
        if let Some(ref ip) = self.ipv4 {
            parts.push(format!("v4={ip}"));
        }
        if let Some(ref ip) = self.ipv6 {
            parts.push(format!("v6={ip}"));
        }
        if let Some(ref ip) = self.tailscale_ip {
            parts.push(format!("ts={ip}"));
        }
        parts.join("|")
    }
}

/// Classifies Cloudflare WARP / WireGuard VPN prefixes while excluding ISP CGNAT (`100.64.*`).
pub(crate) fn is_vpn_route_ip(ipv4: Option<&str>, ipv6: Option<&str>) -> bool {
    let v4_vpn = ipv4.is_some_and(|ip| ip.starts_with("172.16.0."));
    let v6_vpn = ipv6.is_some_and(|ip| ip.to_ascii_lowercase().starts_with("2606:4700:"));
    v4_vpn || v6_vpn
}

pub(crate) trait NetworkContextProvider: Send {
    fn snapshot(&mut self) -> NetworkSnapshot;
}

#[allow(dead_code)]
pub(crate) trait NetworkProfileHook: Send {
    fn on_network_event(&mut self, _ev_mask: u32, _snap: &NetworkSnapshot) {}
    fn active_profile_name(&self) -> Option<String> {
        None
    }
}

#[derive(Default)]
pub(crate) struct BasicRouteContextProvider;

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

// Invariant (tailscale#23165): Uses lightweight UDP route probes only;
// never holds global locks or enumerates Wintun interfaces synchronously.
impl NetworkContextProvider for BasicRouteContextProvider {
    fn snapshot(&mut self) -> NetworkSnapshot {
        let ipv4 = probe_route_local_ip("0.0.0.0:0", "1.1.1.1:80");
        let ipv6 = probe_route_local_ip("[::]:0", "[2606:4700:4700::1111]:80");
        let tailscale_ip = probe_route_local_ip("0.0.0.0:0", "100.100.100.100:80");
        let vpn_active = is_vpn_route_ip(ipv4.as_deref(), ipv6.as_deref());
        let dual_homed = ipv4.is_some() && ipv6.is_some();
        NetworkSnapshot {
            ipv4,
            ipv6,
            tailscale_ip,
            vpn_active,
            dual_homed,
            active_profile_hint: None,
        }
    }
}

#[derive(Default)]
#[allow(dead_code)]
pub(crate) struct NoopProfileHook;

impl NetworkProfileHook for NoopProfileHook {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_16a_vpn_prefix_excludes_isp_cgnat_and_fingerprint_compat() {
        assert!(is_vpn_route_ip(Some("172.16.0.2"), None));
        assert!(is_vpn_route_ip(Some("172.16.0.99"), None));
        assert!(is_vpn_route_ip(None, Some("2606:4700::1")));
        assert!(!is_vpn_route_ip(Some("100.64.1.5"), None));
        assert!(!is_vpn_route_ip(Some("192.168.1.42"), None));

        let snap = NetworkSnapshot {
            ipv4: Some("192.168.1.42".into()),
            ipv6: None,
            tailscale_ip: Some("100.100.1.2".into()),
            vpn_active: false,
            dual_homed: false,
            active_profile_hint: None,
        };
        assert_eq!(snap.fingerprint_string(), "v4=192.168.1.42|ts=100.100.1.2");
        assert!(!snap.is_offline());
        assert!(NetworkSnapshot::default().is_offline());
    }
}
