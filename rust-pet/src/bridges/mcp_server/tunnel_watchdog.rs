//! Tailscale Funnel Watchdog, Anti-Flap Probe Logic, and Timeout-Safe CLI Runner.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use super::lock_mutex;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(super) const TS_CMD_TIMEOUT_SECS: u64 = 8;
pub(super) const ANTI_FLAP_FAILURE_THRESHOLD: u32 = 3;
pub(super) const WATCHDOG_BASE_INTERVAL_SECS: u64 = 30;
pub(super) const WATCHDOG_MAX_BACKOFF_SECS: u64 = 300;

pub(super) fn new_silent_command(exe: &str) -> Command {
    let mut cmd = Command::new(exe);
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Execute a `tailscale` CLI command with an explicit wall-clock timeout,
/// Windows Job Object orphan guard, and concurrent stdout/stderr pipe draining
/// to avoid anonymous pipe deadlocks on Windows.
pub(super) fn run_ts_with_timeout(exe: &str, args: &[&str], timeout: Duration) -> (i32, String, String) {
    let mut child = match new_silent_command(exe)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return (-1, String::new(), e.to_string()),
    };

    let _job = crate::platform::sys::attach_child_kill_on_close(&child);

    let out_pipe = child.stdout.take();
    let err_pipe = child.stderr.take();

    let out_reader = thread::Builder::new()
        .name("TsOutDrain".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = out_pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
        .ok();

    let err_reader = thread::Builder::new()
        .name("TsErrDrain".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = err_pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
        .ok();

    let started = Instant::now();
    let mut timed_out = false;
    let exit_code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(-1),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break -1;
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break -1;
            }
        }
    };

    let out_bytes = out_reader
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let err_bytes = err_reader
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    let stdout = String::from_utf8_lossy(&out_bytes).into_owned();
    let mut stderr = String::from_utf8_lossy(&err_bytes).into_owned();

    if timed_out {
        let cmd_desc = args.join(" ");
        let msg = format!(
            "tailscale {} timed out after {}s",
            cmd_desc,
            timeout.as_secs()
        );
        crate::core::record_diagnostic("tunnel", &msg);
        if stderr.is_empty() {
            stderr = msg;
        }
    }

    (exit_code, stdout, stderr)
}

pub(super) fn run_ts(exe: &str, args: &[&str]) -> (i32, String, String) {
    run_ts_with_timeout(exe, args, Duration::from_secs(TS_CMD_TIMEOUT_SECS))
}

/// Anti-flap state transition for background Funnel probes:
/// Keeps `last_funnel_active = true` across the first 2 consecutive probe
/// failures so `is_valid_mcp_host` never flaps HTTP 403; drops to `false`
/// on the 3rd consecutive failure.
pub(super) fn apply_probe_outcome(
    prev_active: bool,
    consecutive_failures: &mut u32,
    probe_active: bool,
) -> bool {
    if probe_active {
        *consecutive_failures = 0;
        return true;
    }
    *consecutive_failures = consecutive_failures.saturating_add(1);
    prev_active && *consecutive_failures < ANTI_FLAP_FAILURE_THRESHOLD
}

/// Progressive watchdog backoff: 30s -> 60s -> 120s -> 240s -> cap 300s;
/// resets to 30s whenever a probe succeeds.
pub(super) fn next_backoff_secs(current_secs: u64, probe_ok: bool) -> u64 {
    if probe_ok {
        WATCHDOG_BASE_INTERVAL_SECS
    } else {
        current_secs
            .max(WATCHDOG_BASE_INTERVAL_SECS)
            .saturating_mul(2)
            .min(WATCHDOG_MAX_BACKOFF_SECS)
    }
}

pub(super) type WatchdogTickFn = Arc<dyn Fn(u16) -> bool + Send + Sync>;

pub(super) struct FunnelWatchdog {
    stop_flag: Arc<AtomicBool>,
    wake_lock: Arc<Mutex<()>>,
    wake_cv: Arc<Condvar>,
    active_port: Arc<AtomicU16>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl FunnelWatchdog {
    pub(super) fn new() -> Self {
        Self {
            stop_flag: Arc::new(AtomicBool::new(false)),
            wake_lock: Arc::new(Mutex::new(())),
            wake_cv: Arc::new(Condvar::new()),
            active_port: Arc::new(AtomicU16::new(0)),
            handle: Mutex::new(None),
        }
    }

    pub(super) fn ensure_running(
        &self,
        port: u16,
        user_desired: Arc<AtomicBool>,
        tick_fn: WatchdogTickFn,
    ) {
        self.active_port.store(port, Ordering::SeqCst);
        let mut h_guard = lock_mutex(&self.handle);
        if h_guard.is_some() {
            let _g = lock_mutex(&self.wake_lock);
            self.wake_cv.notify_all();
            return;
        }
        self.stop_flag.store(false, Ordering::SeqCst);
        let stop = Arc::clone(&self.stop_flag);
        let wlock = Arc::clone(&self.wake_lock);
        let wcv = Arc::clone(&self.wake_cv);
        let aport = Arc::clone(&self.active_port);

        let jh = thread::Builder::new()
            .name("TailscaleWatchdog".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let mut interval = WATCHDOG_BASE_INTERVAL_SECS;
                while !stop.load(Ordering::SeqCst) {
                    {
                        let guard = lock_mutex(&wlock);
                        let _ = wcv.wait_timeout(guard, Duration::from_secs(interval));
                    }
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    if !user_desired.load(Ordering::Acquire) {
                        interval = WATCHDOG_BASE_INTERVAL_SECS;
                        continue;
                    }
                    let cur_port = aport.load(Ordering::Relaxed);
                    if cur_port == 0 {
                        continue;
                    }
                    let ok = tick_fn(cur_port);
                    interval = next_backoff_secs(interval, ok);
                }
            })
            .ok();
        *h_guard = jh;
    }

    /// Wake and join the watchdog thread promptly (< 100ms when sleeping on Condvar).
    pub(super) fn shutdown(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        {
            let _g = lock_mutex(&self.wake_lock);
            self.wake_cv.notify_all();
        }
        if let Some(jh) = lock_mutex(&self.handle).take() {
            let _ = jh.join();
        }
    }
}

impl Drop for FunnelWatchdog {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(super) fn query_tailscale_backend(exe: &str) -> (bool, String, String) {
    let (rc, out, _) = run_ts(exe, &["status", "--json"]);
    if rc != 0 || out.trim().is_empty() { return (false, String::new(), String::new()); }
    let Ok(st) = serde_json::from_str::<serde_json::Value>(&out) else { return (false, String::new(), String::new()); };
    let backend_state = st.get("BackendState").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let dns_name = st.get("Self").and_then(|s| s.get("DNSName")).and_then(|v| v.as_str())
        .unwrap_or("").trim().trim_end_matches('.').to_string();
    (backend_state == "Running", backend_state, dns_name)
}

pub(super) fn query_funnel_active(exe: &str, local_port: u16, dns_name: &mut String) -> (bool, String) {
    let (rc, out, _) = run_ts(exe, &["funnel", "status", "--json"]);
    if rc != 0 || out.trim().is_empty() { return (false, String::new()); }
    let Ok(fst) = serde_json::from_str::<serde_json::Value>(&out) else { return (false, String::new()); };
    let has_allow = fst.get("AllowFunnel").and_then(|v| v.as_object())
        .is_some_and(|m| m.values().any(|v| v.as_bool().unwrap_or(false)));
    if !has_allow { return (false, String::new()); }
    let port_needle = format!(":{}", local_port);
    let Some(web_map) = fst.get("Web").and_then(|v| v.as_object()) else { return (false, String::new()); };
    for (host_key, cfg) in web_map {
        let Some(handlers) = cfg.get("Handlers").and_then(|v| v.as_object()) else { continue; };
        for hcfg in handlers.values() {
            let proxy = hcfg.get("Proxy").and_then(|v| v.as_str()).unwrap_or("");
            if proxy.contains(&port_needle) {
                if dns_name.is_empty() {
                    if let Some((hk, _)) = host_key.rsplit_once(':') {
                        *dns_name = hk.trim().trim_end_matches('.').to_string();
                    }
                }
                return (true, proxy.to_string());
            }
        }
    }
    (false, String::new())
}

pub(super) fn extract_enable_funnel_url(combined: &str) -> Option<String> {
    let pos = combined.find("https://login.tailscale.com/")?;
    let url: String = combined[pos..].chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '<' | '>'))
        .collect();
    (!url.is_empty()).then_some(url)
}

use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use serde_json::{json, Value};

pub(super) fn find_in_path_or_candidates(names: &[&str], candidates: &[&str]) -> Option<String> {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let p = dir.join(name);
                if p.is_file() { return Some(p.to_string_lossy().into_owned()); }
            }
        }
    }
    candidates.iter().find(|c| PathBuf::from(c).is_file()).map(|c| (*c).to_string())
}

pub fn find_tailscale_exe() -> Option<String> {
    find_in_path_or_candidates(
        &["tailscale.exe", "tailscale"],
        &[r"C:\Program Files\Tailscale\tailscale.exe", r"C:\Program Files (x86)\Tailscale\tailscale.exe"],
    )
}

pub fn find_cloudflared_exe() -> Option<String> {
    find_in_path_or_candidates(
        &["cloudflared.exe", "cloudflared"],
        &[r"C:\Program Files (x86)\cloudflared\cloudflared.exe", r"C:\Program Files\cloudflared\cloudflared.exe"],
    )
}

pub(super) fn mcp_url_for_origin(origin: &str) -> String {
    if origin.is_empty() { String::new() } else { format!("{}/mcp", origin) }
}

pub(super) struct TailscaleState {
    pub(super) cache_ts: Option<Instant>,
    pub(super) cache_port: u16,
    pub(super) cached: Option<Value>,
    pub(super) cached_exe: Option<String>,
    pub(super) exe_checked_at: Option<Instant>,
    pub(super) last_dns_name: String,
    pub(super) last_funnel_active: bool,
    pub(super) consecutive_failures: u32,
    pub(super) last_error: String,
    pub(super) enable_url: String,
}

impl TailscaleState {
    pub(super) fn new() -> Self {
        Self {
            cache_ts: None, cache_port: 0, cached: None, cached_exe: None, exe_checked_at: None,
            last_dns_name: String::new(), last_funnel_active: false, consecutive_failures: 0,
            last_error: String::new(), enable_url: String::new(),
        }
    }
}

pub(super) fn cached_exe_nonblocking(inner: &Mutex<TailscaleState>) -> Option<String> {
    {
        let g = lock_mutex(inner);
        if g.exe_checked_at.is_some_and(|ts| ts.elapsed() < Duration::from_secs(60)) {
            return g.cached_exe.clone();
        }
    }
    let found = find_tailscale_exe();
    let mut g = lock_mutex(inner);
    g.cached_exe = found.clone();
    g.exe_checked_at = Some(Instant::now());
    found
}

fn cache_status_into(inner: &Mutex<TailscaleState>, status_seq: &AtomicU64, local_port: u16, res: Value) -> Value {
    let mut g = lock_mutex(inner);
    let changed = g.cached.as_ref() != Some(&res);
    g.cached = Some(res.clone());
    g.cache_port = local_port;
    g.cache_ts = Some(Instant::now());
    if changed { status_seq.fetch_add(1, Ordering::Relaxed); }
    res
}

fn resolve_status_fields(
    logged_in: bool, backend_state: &str, dns_name: &str, funnel_active: bool, last_err: String, enable_url: &mut String,
) -> (String, &'static str, String) {
    if funnel_active && !dns_name.is_empty() {
        enable_url.clear();
        return (format!("https://{}", dns_name), "running", String::new());
    }
    if !logged_in {
        let msg = if !last_err.is_empty() {
            last_err
        } else {
            let bs = if backend_state.is_empty() { "Stopped" } else { backend_state };
            format!("Tailscale not connected ({}). Open Tailscale and Sign in.", bs)
        };
        return (String::new(), "needs_login", msg);
    }
    (String::new(), "stopped", last_err)
}

pub(super) fn refresh_status_with(
    inner: &Mutex<TailscaleState>, status_seq: &AtomicU64, local_port: u16, apply_anti_flap: bool,
) -> Value {
    let Some(exe) = cached_exe_nonblocking(inner) else {
        {
            let mut g = lock_mutex(inner);
            g.last_funnel_active = false;
            g.consecutive_failures = 0;
        }
        return cache_status_into(inner, status_seq, local_port, json!({
            "provider": "tailscale", "permanent": true, "installed": false, "loggedIn": false,
            "exePath": "", "dnsName": "", "state": "stopped", "publicOrigin": "",
            "mcpUrl": "", "error": "", "enableFunnelUrl": "",
        }));
    };
    let (mut logged_in, backend_state, mut dns_name) = query_tailscale_backend(&exe);
    let (raw_funnel_active, funnel_target) = if logged_in {
        query_funnel_active(&exe, local_port, &mut dns_name)
    } else {
        (false, String::new())
    };
    let (effective_active, last_err, mut enable_url, prev_dns) = {
        let mut g = lock_mutex(inner);
        if !dns_name.is_empty() { g.last_dns_name = dns_name.clone(); }
        let eff = if apply_anti_flap {
            apply_probe_outcome(g.last_funnel_active, &mut g.consecutive_failures, raw_funnel_active)
        } else {
            g.consecutive_failures = 0;
            raw_funnel_active
        };
        g.last_funnel_active = eff;
        (eff, g.last_error.clone(), g.enable_url.clone(), g.last_dns_name.clone())
    };
    if dns_name.is_empty() && !prev_dns.is_empty() && (logged_in || effective_active) { dns_name = prev_dns; }
    if effective_active && !logged_in { logged_in = true; }
    let (origin, state, err_msg) = resolve_status_fields(
        logged_in, &backend_state, &dns_name, effective_active, last_err, &mut enable_url,
    );
    cache_status_into(inner, status_seq, local_port, json!({
        "provider": "tailscale", "permanent": true, "installed": true, "loggedIn": logged_in,
        "exePath": exe, "dnsName": dns_name, "state": state, "publicOrigin": origin,
        "mcpUrl": mcp_url_for_origin(&origin), "proxyTarget": funnel_target,
        "error": err_msg, "enableFunnelUrl": enable_url,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn test_anti_flap_grace_period_keeps_active_for_two_failures_and_drops_on_third() {
        let mut fails = 0u32;
        assert!(apply_probe_outcome(true, &mut fails, false));
        assert_eq!(fails, 1);
        assert!(apply_probe_outcome(true, &mut fails, false));
        assert_eq!(fails, 2);
        assert!(!apply_probe_outcome(true, &mut fails, false));
        assert_eq!(fails, 3);

        // Recovery resets consecutive failure counter
        assert!(apply_probe_outcome(false, &mut fails, true));
        assert_eq!(fails, 0);
    }

    #[test]
    fn test_backoff_progression_and_reset() {
        assert_eq!(next_backoff_secs(30, false), 60);
        assert_eq!(next_backoff_secs(60, false), 120);
        assert_eq!(next_backoff_secs(120, false), 240);
        assert_eq!(next_backoff_secs(240, false), 300);
        assert_eq!(next_backoff_secs(300, false), 300);
        assert_eq!(next_backoff_secs(300, true), 30);
    }

    #[test]
    fn test_watchdog_condvar_shutdown_under_100ms_and_skips_when_not_desired() {
        let wd = FunnelWatchdog::new();
        let desired = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = Arc::clone(&calls);

        wd.ensure_running(
            37918,
            Arc::clone(&desired),
            Arc::new(move |_| {
                calls_c.fetch_add(1, Ordering::SeqCst);
                true
            }),
        );

        // Wake the condvar once while user_desired == false
        {
            let _g = lock_mutex(&wd.wake_lock);
            wd.wake_cv.notify_all();
        }
        thread::sleep(Duration::from_millis(20));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "watchdog must not auto-heal when user_desired_funnel is false"
        );

        let t0 = Instant::now();
        wd.shutdown();
        assert!(
            t0.elapsed() < Duration::from_millis(100),
            "watchdog shutdown took {:?}, expected < 100ms",
            t0.elapsed()
        );
    }
}
