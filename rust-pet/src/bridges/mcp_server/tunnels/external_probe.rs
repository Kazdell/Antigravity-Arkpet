//! External Tailscale Funnel Probe via DoH (Google / Cloudflare) + CGNAT filter + pinned public IP.
//! Bypasses Windows MagicDNS/NRPT (`100.64.0.0/10`) so healthchecks reflect real Internet reachability.

use std::ffi::c_void;
use std::net::Ipv4Addr;
use std::path::Path;
use std::ptr;
use std::time::{Duration, Instant};

use serde_json::Value;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

use super::watchdog::run_cmd_checked;

/// Remaining WinHTTP wall-clock budget clamp: strictly `Some(ms >= 1)` or `None` (never `Some(0)`).
pub(crate) fn remaining_wall_clock_ms(budget_ms: i32, elapsed_ms: u64) -> Option<i32> {
    if budget_ms <= 0 {
        return None;
    }
    let rem = (budget_ms as u64).saturating_sub(elapsed_ms);
    if rem == 0 {
        None
    } else {
        Some(rem.min(i32::MAX as u64) as i32)
    }
}

pub(crate) const EXTERNAL_TS_MIN_TIMEOUT_MS: i32 = 4_000;
const DOH_CACHE_TTL_SECS: u64 = 120;
const MAX_DOH_BODY_BYTES: usize = 64 * 1024;
const MAX_IPS_TO_TRY: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PublicProbeErrorKind {
    DohUnreachable,
    NoPublicDnsRecord,
    ConnectOrTlsFailed,
    InvalidHttpStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PublicProbeOutcome {
    pub(crate) status_code: u32,
    pub(crate) resolved_ip: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PublicProbeFailure {
    pub(crate) kind: PublicProbeErrorKind,
    pub(crate) status_code: u32,
    pub(crate) win_err: u32,
    pub(crate) resolved_ip: Option<String>,
    pub(crate) reason: String,
}

impl PublicProbeFailure {
    pub(crate) fn should_skip_heal_as_offline(&self) -> bool {
        self.kind == PublicProbeErrorKind::DohUnreachable
    }
}

/// Returns `true` only for globally routable public IPv4 addresses suitable for Funnel ingress.
/// Explicitly rejects Tailscale/CGNAT `100.64.0.0/10`, loopback, RFC1918, link-local, and reserved blocks.
pub(crate) fn is_public_funnel_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    let is_cgnat = o[0] == 100 && (o[1] & 0xC0) == 64;
    let is_ietf_protocol = o[0] == 192 && o[1] == 0 && o[2] == 0;
    let is_benchmark = o[0] == 198 && (o[1] == 18 || o[1] == 19);
    let is_reserved = o[0] >= 240;
    !is_cgnat
        && o[0] != 0
        && !ip.is_loopback()
        && !ip.is_private()
        && !ip.is_link_local()
        && !ip.is_multicast()
        && !ip.is_broadcast()
        && !ip.is_documentation()
        && !is_benchmark
        && !is_ietf_protocol
        && !is_reserved
}

/// HTTP codes proving an external request reached the live MCP server behind Funnel.
pub(crate) fn is_public_funnel_http_reachable(status_code: u32) -> bool {
    (200..300).contains(&status_code) || status_code == 401 || status_code == 405
}

pub(crate) fn is_valid_probe_hostname(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    if host.starts_with('.') || host.ends_with('.') || !host.contains('.') {
        return false;
    }
    host.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
}

#[cfg(test)]
pub(crate) fn filter_public_funnel_ips(raw_ips: &[&str]) -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    for raw in raw_ips {
        if let Ok(ip) = raw.trim().parse::<Ipv4Addr>() {
            if is_public_funnel_ipv4(ip) && !out.contains(&ip) {
                out.push(ip);
            }
        }
    }
    out
}

/// Parses DNS-over-HTTPS JSON (Google / Cloudflare format) and returns deduplicated public IPv4 A records.
pub(crate) fn parse_doh_a_records(json_body: &str) -> Vec<Ipv4Addr> {
    let Ok(val) = serde_json::from_str::<Value>(json_body) else {
        return Vec::new();
    };
    if val.get("Status").and_then(|v| v.as_u64()) != Some(0) {
        return Vec::new();
    }
    let Some(answers) = val.get("Answer").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ans in answers {
        if ans.get("type").and_then(|v| v.as_u64()) != Some(1) {
            continue;
        }
        if let Some(data) = ans.get("data").and_then(|v| v.as_str()) {
            if let Ok(ip) = data.trim().parse::<Ipv4Addr>() {
                if is_public_funnel_ipv4(ip) && !out.contains(&ip) {
                    out.push(ip);
                }
            }
        }
    }
    out
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct WinHttpSubHandle(*mut c_void);

impl Drop for WinHttpSubHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

fn winhttp_get_json(
    session: *mut c_void,
    doh_host: &str,
    path: &str,
    accept_header: Option<&str>,
    timeout_ms: i32,
) -> Result<(u32, String), u32> {
    if session.is_null() {
        return Err(0);
    }
    let host_w = to_wide_null(doh_host);
    let verb_w = to_wide_null("GET");
    let path_w = to_wide_null(path);
    unsafe {
        let conn = WinHttpSubHandle(WinHttpConnect(session, host_w.as_ptr(), 443, 0));
        if conn.0.is_null() {
            return Err(GetLastError());
        }
        let req = WinHttpSubHandle(WinHttpOpenRequest(
            conn.0,
            verb_w.as_ptr(),
            path_w.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if req.0.is_null() {
            return Err(GetLastError());
        }
        if let Some(hdr) = accept_header {
            let hdr_w = to_wide_null(hdr);
            let _ = WinHttpAddRequestHeaders(
                req.0,
                hdr_w.as_ptr(),
                u32::MAX,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            );
        }
        let phase_t0 = Instant::now();
        let Some(rem1) = remaining_wall_clock_ms(timeout_ms, 0) else {
            return Err(0);
        };
        WinHttpSetTimeouts(req.0, rem1, rem1, rem1, rem1);
        if WinHttpSendRequest(req.0, ptr::null(), 0, ptr::null(), 0, 0, 0) == 0 {
            return Err(GetLastError());
        }
        let elapsed = phase_t0.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let Some(rem2) = remaining_wall_clock_ms(timeout_ms, elapsed) else {
            return Err(0);
        };
        WinHttpSetTimeouts(req.0, rem2, rem2, rem2, rem2);
        if WinHttpReceiveResponse(req.0, ptr::null_mut()) == 0 {
            return Err(GetLastError());
        }
        let mut status_code: u32 = 0;
        let mut status_size: u32 = std::mem::size_of::<u32>() as u32;
        if WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            (&mut status_code as *mut u32).cast(),
            &mut status_size,
            ptr::null_mut(),
        ) == 0
        {
            return Err(GetLastError());
        }
        let mut body = Vec::new();
        while body.len() < MAX_DOH_BODY_BYTES {
            let elapsed_r = phase_t0.elapsed().as_millis().min(u64::MAX as u128) as u64;
            let Some(rem_r) = remaining_wall_clock_ms(timeout_ms, elapsed_r) else {
                break;
            };
            WinHttpSetTimeouts(req.0, rem_r, rem_r, rem_r, rem_r);
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(req.0, &mut avail) == 0 || avail == 0 {
                break;
            }
            let to_read = (avail as usize).min(MAX_DOH_BODY_BYTES - body.len());
            let mut chunk = vec![0u8; to_read];
            let mut read_n: u32 = 0;
            if WinHttpReadData(req.0, chunk.as_mut_ptr().cast(), to_read as u32, &mut read_n) == 0
                || read_n == 0
            {
                break;
            }
            body.extend_from_slice(&chunk[..read_n as usize]);
        }
        Ok((status_code, String::from_utf8_lossy(&body).into_owned()))
    }
}

fn find_system32_curl() -> Option<String> {
    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let path = format!(r"{sys_root}\System32\curl.exe");
    Path::new(&path).is_file().then_some(path)
}

struct DohCacheEntry {
    host: String,
    ips: Vec<Ipv4Addr>,
    fetched_at: Instant,
}

#[derive(Default)]
pub(crate) struct ExternalTsProbe {
    cache: Option<DohCacheEntry>,
    rr_cursor: usize,
}

impl ExternalTsProbe {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn reset(&mut self) {
        self.cache = None;
    }

    pub(crate) fn resolve_public_ips(
        &mut self,
        session: *mut c_void,
        host: &str,
        timeout_ms: i32,
    ) -> Result<Vec<Ipv4Addr>, PublicProbeFailure> {
        if !is_valid_probe_hostname(host) {
            return Err(PublicProbeFailure {
                kind: PublicProbeErrorKind::NoPublicDnsRecord,
                status_code: 0,
                win_err: 0,
                resolved_ip: None,
                reason: "Invalid probe hostname".into(),
            });
        }
        if let Some(entry) = self.cache.as_ref() {
            if entry.host == host
                && !entry.ips.is_empty()
                && entry.fetched_at.elapsed() < Duration::from_secs(DOH_CACHE_TTL_SECS)
            {
                return Ok(entry.ips.clone());
            }
        }
        let doh_timeout = timeout_ms.clamp(1_500, 3_000);
        let endpoints: [(&str, String, Option<&str>); 2] = [
            ("dns.google", format!("/resolve?name={host}&type=A"), None),
            (
                "cloudflare-dns.com",
                format!("/dns-query?name={host}&type=A"),
                Some("Accept: application/dns-json\r\n"),
            ),
        ];
        let mut any_doh_http_200 = false;
        let mut last_win_err = 0u32;
        for (doh_host, path, accept) in &endpoints {
            match winhttp_get_json(session, doh_host, path, *accept, doh_timeout) {
                Ok((200, body)) => {
                    any_doh_http_200 = true;
                    let ips = parse_doh_a_records(&body);
                    if !ips.is_empty() {
                        self.cache = Some(DohCacheEntry {
                            host: host.to_string(),
                            ips: ips.clone(),
                            fetched_at: Instant::now(),
                        });
                        return Ok(ips);
                    }
                }
                Ok((_code, _)) => {}
                Err(e) => {
                    last_win_err = e;
                }
            }
        }
        if any_doh_http_200 {
            Err(PublicProbeFailure {
                kind: PublicProbeErrorKind::NoPublicDnsRecord,
                status_code: 0,
                win_err: 0,
                resolved_ip: None,
                reason: "DoH: no public IPv4 (stale Funnel or CGNAT-only)".into(),
            })
        } else {
            Err(PublicProbeFailure {
                kind: PublicProbeErrorKind::DohUnreachable,
                status_code: 0,
                win_err: last_win_err,
                resolved_ip: None,
                reason: "DoH unreachable (Internet offline)".into(),
            })
        }
    }

    pub(crate) fn probe_ts_host(
        &mut self,
        session: *mut c_void,
        host: &str,
        timeout_ms: i32,
    ) -> Result<PublicProbeOutcome, PublicProbeFailure> {
        let eff_timeout_ms = timeout_ms.max(EXTERNAL_TS_MIN_TIMEOUT_MS) as u64;
        let t0 = Instant::now();
        let ips = self.resolve_public_ips(session, host, timeout_ms)?;
        let Some(curl_exe) = find_system32_curl() else {
            return Err(PublicProbeFailure {
                kind: PublicProbeErrorKind::ConnectOrTlsFailed,
                status_code: 0,
                win_err: 0,
                resolved_ip: None,
                reason: r"System32\curl.exe missing".into(),
            });
        };
        let start = self.rr_cursor % ips.len();
        self.rr_cursor = self.rr_cursor.wrapping_add(1);
        let url = format!("https://{host}/health");
        let max_attempts = ips.len().min(MAX_IPS_TO_TRY);
        let mut last_failure = PublicProbeFailure {
            kind: PublicProbeErrorKind::ConnectOrTlsFailed,
            status_code: 0,
            win_err: 0,
            resolved_ip: None,
            reason: "No probe attempt executed".into(),
        };

        for offset in 0..max_attempts {
            let elapsed = t0.elapsed().as_millis().min(u64::MAX as u128) as u64;
            let rem_ms = eff_timeout_ms.saturating_sub(elapsed);
            if offset > 0 && rem_ms < 1_500 {
                break;
            }
            let budget_ms = rem_ms.max(1_500);
            let ip = ips[(start + offset) % ips.len()];
            let ip_str = ip.to_string();
            let resolve_arg = format!("{host}:443:{ip_str}");
            let connect_secs = (budget_ms / 1000).clamp(2, 3).to_string();
            let max_secs = budget_ms.div_ceil(1000).clamp(3, 6).to_string();
            let args = [
                "-sS",
                "-4",
                "-I",
                "-o",
                "NUL",
                "-w",
                "%{http_code}",
                "--resolve",
                &resolve_arg,
                "--connect-timeout",
                &connect_secs,
                "--max-time",
                &max_secs,
                &url,
            ];
            let (rc, timed_out, out, err) =
                run_cmd_checked(&curl_exe, &args, Duration::from_millis(budget_ms + 1_500), None);
            let code: u32 = out.trim().parse().unwrap_or(0);
            if !timed_out && rc == 0 && is_public_funnel_http_reachable(code) {
                return Ok(PublicProbeOutcome {
                    status_code: code,
                    resolved_ip: Some(ip_str),
                });
            }
            last_failure = if code > 0 && !is_public_funnel_http_reachable(code) {
                PublicProbeFailure {
                    kind: PublicProbeErrorKind::InvalidHttpStatus,
                    status_code: code,
                    win_err: 0,
                    resolved_ip: Some(ip_str.clone()),
                    reason: format!("HTTP {code} via {ip_str}"),
                }
            } else {
                let detail: String = if timed_out {
                    "timeout".to_string()
                } else {
                    err.lines()
                        .find(|l| !l.trim().is_empty())
                        .unwrap_or("connect/TLS failed")
                        .chars()
                        .take(96)
                        .collect()
                };
                PublicProbeFailure {
                    kind: PublicProbeErrorKind::ConnectOrTlsFailed,
                    status_code: code,
                    win_err: 0,
                    resolved_ip: Some(ip_str.clone()),
                    reason: format!("{ip_str}: {detail}"),
                }
            };
        }
        Err(last_failure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_public_funnel_ipv4_rejects_cgnat_private_and_reserved() {
        let rejected = [
            "100.92.13.16",
            "100.64.0.1",
            "100.127.255.254",
            "127.0.0.1",
            "10.0.0.1",
            "172.16.5.4",
            "192.168.100.90",
            "169.254.1.1",
            "0.0.0.0",
            "192.0.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
        ];
        for raw in rejected {
            let ip: Ipv4Addr = raw.parse().expect("valid test IPv4");
            assert!(!is_public_funnel_ipv4(ip), "must reject {raw}");
        }
        let accepted = ["103.84.155.80", "103.84.155.217", "100.63.255.254", "100.128.0.1", "1.1.1.1"];
        for raw in accepted {
            let ip: Ipv4Addr = raw.parse().expect("valid test IPv4");
            assert!(is_public_funnel_ipv4(ip), "must accept {raw}");
        }
    }

    #[test]
    fn filter_and_parse_doh_a_records_strip_cgnat_and_dedupe() {
        let filtered = filter_public_funnel_ips(&[
            "100.92.13.16",
            "103.84.155.217",
            "103.84.155.80",
            "103.84.155.217",
            "not-an-ip",
            "192.168.1.1",
        ]);
        assert_eq!(
            filtered,
            vec![
                "103.84.155.217".parse::<Ipv4Addr>().expect("ip"),
                "103.84.155.80".parse::<Ipv4Addr>().expect("ip"),
            ]
        );

        let mixed = r#"{"Status":0,"Answer":[
            {"name":"a.ts.net.","type":5,"data":"edge.ts.net."},
            {"name":"a.ts.net.","type":28,"data":"2403:2500:400:20::173"},
            {"name":"a.ts.net.","type":1,"data":"100.92.13.16"},
            {"name":"a.ts.net.","type":1,"data":"103.84.155.217"},
            {"name":"a.ts.net.","type":1,"data":"103.84.155.153"},
            {"name":"a.ts.net.","type":1,"data":"103.84.155.217"}
        ]}"#;
        let parsed = parse_doh_a_records(mixed);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].to_string(), "103.84.155.217");
        assert_eq!(parsed[1].to_string(), "103.84.155.153");

        let cgnat_only = r#"{"Status":0,"Answer":[{"name":"a.ts.net","type":1,"data":"100.92.13.16"}]}"#;
        assert!(parse_doh_a_records(cgnat_only).is_empty());

        let nxdomain = r#"{"Status":3,"Answer":[{"name":"a.ts.net","type":1,"data":"103.84.155.217"}]}"#;
        assert!(parse_doh_a_records(nxdomain).is_empty());
    }

    #[test]
    fn http_reachable_and_hostname_validation() {
        for code in [200, 204, 299, 401, 405] {
            assert!(is_public_funnel_http_reachable(code), "must accept {code}");
        }
        for code in [0, 301, 302, 400, 403, 404, 500, 502, 503, 504] {
            assert!(!is_public_funnel_http_reachable(code), "must reject {code}");
        }
        assert!(is_valid_probe_hostname("laptop-1.tailbb7641.ts.net"));
        assert!(!is_valid_probe_hostname(""));
        assert!(!is_valid_probe_hostname(".ts.net"));
        assert!(!is_valid_probe_hostname("bad host.ts.net"));
        assert!(!is_valid_probe_hostname("a.ts.net;whoami"));
    }
}
