//! Tailscale Funnel Watchdog, Anti-Flap Probe Logic, and Timeout-Safe CLI Runner.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::core::assistant::AssistantStore;

use super::super::lock_mutex;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(super) const TS_CMD_TIMEOUT_SECS: u64 = 8;
pub(super) const ANTI_FLAP_FAILURE_THRESHOLD: u32 = 3;
pub(super) const WATCHDOG_FAST_RETRY_SECS: u64 = 5;
pub(super) const WATCHDOG_BASE_INTERVAL_SECS: u64 = 30;
pub(super) const WATCHDOG_HEALTHY_RELAXED_SECS: u64 = 120;
pub(super) const WATCHDOG_RECOVERY_RESET_SECS: u64 = 15;
pub(super) const WATCHDOG_MAX_BACKOFF_SECS: u64 = 120;

/// M14: When both watchdog tick and keep_warm public probe are green, relax CLI poll to 120s.
pub(super) fn effective_watchdog_interval_secs(
    base_interval: u64,
    outcome_ok: bool,
    public_probe_ok: bool,
) -> u64 {
    if outcome_ok && public_probe_ok {
        WATCHDOG_HEALTHY_RELAXED_SECS
    } else {
        base_interval
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BackendProbe {
    Running { dns_name: String },
    NotLoggedIn { backend_state: String, dns_name: String },
    CliTimeout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProbeResult {
    Active,
    MissingHandler,
    CliTimeout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WatchdogTickOutcome {
    pub(super) ok: bool,
    pub(super) login_recovered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WatchdogAction {
    Healthy,
    SkipNotLoggedIn,
    SkipHealthUnhealthy { log_diagnostic: bool },
    SkipCliTimeout,
    HealBgOnly,
    HealResetAndBg,
}

#[derive(Default)]
pub(super) struct WatchdogHealState {
    pub(super) consecutive_missing_handler: u32,
    pub(super) consecutive_health_failures: u32,
    pub(super) prev_logged_in: Option<bool>,
}

impl WatchdogHealState {
    pub(super) fn decide(
        &mut self,
        logged_in: bool,
        needs_enable_or_login: bool,
        probe: ProbeResult,
        local_health_ok: bool,
    ) -> (WatchdogAction, bool) {
        let login_recovered = self.prev_logged_in == Some(false) && logged_in;
        self.prev_logged_in = Some(logged_in);

        if !local_health_ok {
            self.consecutive_health_failures = self.consecutive_health_failures.saturating_add(1);
            let log_diagnostic = self.consecutive_health_failures >= 2;
            return (WatchdogAction::SkipHealthUnhealthy { log_diagnostic }, login_recovered);
        }
        self.consecutive_health_failures = 0;

        if probe == ProbeResult::Active {
            self.consecutive_missing_handler = 0;
            return (WatchdogAction::Healthy, login_recovered);
        }
        if !logged_in || needs_enable_or_login {
            self.consecutive_missing_handler = 0;
            return (WatchdogAction::SkipNotLoggedIn, login_recovered);
        }
        if probe == ProbeResult::CliTimeout {
            return (WatchdogAction::SkipCliTimeout, login_recovered);
        }

        // ProbeResult::MissingHandler && logged_in && local_health_ok
        self.consecutive_missing_handler = self.consecutive_missing_handler.saturating_add(1);
        let action = if self.consecutive_missing_handler >= 2 {
            WatchdogAction::HealResetAndBg
        } else {
            WatchdogAction::HealBgOnly
        };
        (action, login_recovered)
    }
}

/// Probes `http://127.0.0.1:<port>/health` with a strict 1s timeout.
pub(super) fn probe_local_health(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(1)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
    let req = format!("GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(req.as_bytes()).is_err() || stream.flush().is_err() {
        return false;
    }
    let mut buf = [0u8; 64];
    let Ok(n) = stream.read(&mut buf) else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200")
}

pub(super) fn new_silent_command(exe: &str) -> Command {
    let mut cmd = Command::new(exe);
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Execute a subprocess with an explicit wall-clock timeout, Windows Job Object orphan guard,
/// and concurrent stdout/stderr pipe draining to avoid anonymous pipe deadlocks on Windows.
pub(super) fn run_cmd_checked(
    exe: &str,
    args: &[&str],
    timeout: Duration,
    diag_label: Option<&str>,
) -> (i32, bool, String, String) {
    let mut child = match new_silent_command(exe)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return (-1, false, String::new(), e.to_string()),
    };

    let _job = crate::platform::sys::attach_child_kill_on_close(&child);

    let out_pipe = child.stdout.take();
    let err_pipe = child.stderr.take();

    const MAX_TS_PIPE_BYTES: usize = 512 * 1024;
    fn read_bounded<R: Read>(mut r: R, cap: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut tmp = [0u8; 4096];
        while let Ok(n) = r.read(&mut tmp) {
            if n == 0 {
                break;
            }
            if out.len() < cap {
                let take = n.min(cap - out.len());
                out.extend_from_slice(&tmp[..take]);
            }
        }
        out
    }

    let (out_tx, out_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
    let _out_reader = thread::Builder::new()
        .name("TsOutDrain".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let buf = out_pipe.map(|p| read_bounded(p, MAX_TS_PIPE_BYTES)).unwrap_or_default();
            let _ = out_tx.send(buf);
        })
        .ok();

    let (err_tx, err_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
    let _err_reader = thread::Builder::new()
        .name("TsErrDrain".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let buf = err_pipe.map(|p| read_bounded(p, MAX_TS_PIPE_BYTES)).unwrap_or_default();
            let _ = err_tx.send(buf);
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
    drop(_job);

    let drain_wait = if timed_out { Duration::from_millis(250) } else { Duration::from_secs(2) };
    let out_bytes = out_rx.recv_timeout(drain_wait).unwrap_or_default();
    let err_bytes = err_rx.recv_timeout(drain_wait).unwrap_or_default();

    let stdout = String::from_utf8_lossy(&out_bytes).into_owned();
    let mut stderr = String::from_utf8_lossy(&err_bytes).into_owned();

    if timed_out {
        if let Some(label) = diag_label {
            let cmd_desc = args.join(" ");
            let msg = format!("{label} {cmd_desc} timed out after {}s", timeout.as_secs());
            crate::core::record_diagnostic("tunnel", &msg);
            if stderr.is_empty() {
                stderr = msg;
            }
        }
    }

    (exit_code, timed_out, stdout, stderr)
}

fn run_ts_checked(exe: &str, args: &[&str], timeout: Duration) -> (i32, bool, String, String) {
    run_cmd_checked(exe, args, timeout, Some("tailscale"))
}

pub(super) fn run_ts(exe: &str, args: &[&str]) -> (i32, String, String) {
    let (rc, _, out, err) = run_ts_checked(exe, args, Duration::from_secs(TS_CMD_TIMEOUT_SECS));
    (rc, out, err)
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

/// Progressive watchdog backoff: 5s -> 10s -> 20s -> 40s -> 80s -> cap 120s
/// on failures from boot/wake/healthy; resets to 30s on success, or 15s immediately
/// when `loggedIn` recovers `false -> true`.
pub(super) fn next_backoff_secs(current_secs: u64, outcome: WatchdogTickOutcome) -> u64 {
    if outcome.ok {
        WATCHDOG_BASE_INTERVAL_SECS
    } else if outcome.login_recovered {
        WATCHDOG_RECOVERY_RESET_SECS
    } else if current_secs == 0 {
        WATCHDOG_FAST_RETRY_SECS
    } else {
        current_secs
            .max(WATCHDOG_FAST_RETRY_SECS)
            .saturating_mul(2)
            .min(WATCHDOG_MAX_BACKOFF_SECS)
    }
}

pub(super) type WatchdogTickFn = Arc<dyn Fn(u16) -> WatchdogTickOutcome + Send + Sync>;

pub(super) struct FunnelWatchdog {
    stop_flag: Arc<AtomicBool>,
    wake_requested: Arc<AtomicBool>,
    public_probe_ok: Arc<AtomicBool>,
    wake_lock: Arc<Mutex<()>>,
    wake_cv: Arc<Condvar>,
    active_port: Arc<AtomicU16>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl FunnelWatchdog {
    pub(super) fn new(public_probe_ok: Arc<AtomicBool>) -> Self {
        Self {
            stop_flag: Arc::new(AtomicBool::new(false)),
            wake_requested: Arc::new(AtomicBool::new(false)),
            public_probe_ok,
            wake_lock: Arc::new(Mutex::new(())),
            wake_cv: Arc::new(Condvar::new()),
            active_port: Arc::new(AtomicU16::new(0)),
            handle: Mutex::new(None),
        }
    }

    /// Wakes the watchdog promptly without losing a wakeup if a tick is currently running.
    pub(super) fn wake_now(&self) {
        let _g = lock_mutex(&self.wake_lock);
        self.wake_requested.store(true, Ordering::Release);
        self.wake_cv.notify_all();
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
            self.wake_now();
            return;
        }
        self.stop_flag.store(false, Ordering::SeqCst);
        let stop = Arc::clone(&self.stop_flag);
        let wreq = Arc::clone(&self.wake_requested);
        let wlock = Arc::clone(&self.wake_lock);
        let wcv = Arc::clone(&self.wake_cv);
        let aport = Arc::clone(&self.active_port);
        let pub_ok = Arc::clone(&self.public_probe_ok);

        let jh = thread::Builder::new()
            .name("TailscaleWatchdog".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let mut interval = 0u64;
                let mut sleep_secs = WATCHDOG_BASE_INTERVAL_SECS;
                let mut last_ok = true;
                while !stop.load(Ordering::SeqCst) {
                    let mut woke_by_signal = wreq.swap(false, Ordering::AcqRel);
                    if !woke_by_signal {
                        let guard = lock_mutex(&wlock);
                        if !stop.load(Ordering::SeqCst) {
                            woke_by_signal = wreq.swap(false, Ordering::AcqRel);
                            if !woke_by_signal {
                                let _ = wcv.wait_timeout(guard, Duration::from_secs(sleep_secs));
                                woke_by_signal = wreq.swap(false, Ordering::AcqRel);
                            }
                        }
                    }
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    if !user_desired.load(Ordering::Acquire) {
                        interval = 0;
                        sleep_secs = WATCHDOG_BASE_INTERVAL_SECS;
                        last_ok = true;
                        continue;
                    }
                    let cur_port = aport.load(Ordering::Relaxed);
                    if cur_port == 0 {
                        continue;
                    }
                    if woke_by_signal {
                        interval = 0;
                    }
                    let outcome = tick_fn(cur_port);
                    if last_ok && !outcome.ok {
                        interval = 0;
                    }
                    last_ok = outcome.ok;
                    interval = next_backoff_secs(interval, outcome);
                    sleep_secs = effective_watchdog_interval_secs(
                        interval,
                        outcome.ok,
                        pub_ok.load(Ordering::Acquire),
                    );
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

pub(super) fn query_tailscale_backend(exe: &str) -> BackendProbe {
    let (rc, timed_out, out, _) =
        run_ts_checked(exe, &["status", "--json"], Duration::from_secs(TS_CMD_TIMEOUT_SECS));
    if timed_out || rc < 0 {
        return BackendProbe::CliTimeout;
    }
    if rc != 0 || out.trim().is_empty() {
        return BackendProbe::NotLoggedIn {
            backend_state: String::new(),
            dns_name: String::new(),
        };
    }
    let Ok(st) = serde_json::from_str::<serde_json::Value>(&out) else {
        return BackendProbe::CliTimeout;
    };
    let backend_state = st.get("BackendState").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let dns_name = st.get("Self").and_then(|s| s.get("DNSName")).and_then(|v| v.as_str())
        .unwrap_or("").trim().trim_end_matches('.').to_string();
    if backend_state == "Running" {
        BackendProbe::Running { dns_name }
    } else {
        BackendProbe::NotLoggedIn { backend_state, dns_name }
    }
}

pub(in crate::bridges::mcp_server) fn proxy_matches_local_port(proxy: &str, local_port: u16) -> bool {
    let trimmed = proxy.trim();
    let without_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, hp)| hp)
        .unwrap_or(authority);
    let (host, port_str) = if let Some(rest) = host_port.strip_prefix('[') {
        let Some((ip_part, p)) = rest.split_once("]:") else {
            return false;
        };
        (ip_part, p)
    } else {
        let Some((h, p)) = host_port.split_once(':') else {
            return false;
        };
        if p.contains(':') {
            return false;
        }
        (h, p)
    };
    let is_loopback = host.eq_ignore_ascii_case("localhost")
        || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
    is_loopback && port_str.parse::<u16>().ok().is_some_and(|p| p == local_port)
}

pub(super) fn query_funnel_active(exe: &str, local_port: u16, dns_name: &mut String) -> (ProbeResult, String) {
    let (rc, out, _) = run_ts(exe, &["funnel", "status", "--json"]);
    if rc != 0 || out.trim().is_empty() {
        return (ProbeResult::CliTimeout, String::new());
    }
    let Ok(fst) = serde_json::from_str::<serde_json::Value>(&out) else {
        return (ProbeResult::CliTimeout, String::new());
    };
    let has_allow = fst.get("AllowFunnel").and_then(|v| v.as_object())
        .is_some_and(|m| m.values().any(|v| v.as_bool().unwrap_or(false)));
    if !has_allow {
        return (ProbeResult::MissingHandler, String::new());
    }
    let Some(web_map) = fst.get("Web").and_then(|v| v.as_object()) else {
        return (ProbeResult::MissingHandler, String::new());
    };
    for (host_key, cfg) in web_map {
        let Some(handlers) = cfg.get("Handlers").and_then(|v| v.as_object()) else { continue; };
        for hcfg in handlers.values() {
            let proxy = hcfg.get("Proxy").and_then(|v| v.as_str()).unwrap_or("");
            if proxy_matches_local_port(proxy, local_port) {
                if dns_name.is_empty() {
                    if let Some((hk, _)) = host_key.rsplit_once(':') {
                        *dns_name = hk.trim().trim_end_matches('.').to_string();
                    }
                }
                return (ProbeResult::Active, proxy.to_string());
            }
        }
    }
    (ProbeResult::MissingHandler, String::new())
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
    if let Some(c) = candidates.iter().find(|c| PathBuf::from(c).is_file()) {
        return Some((*c).to_string());
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let p = dir.join(name);
                if p.is_file() { return Some(p.to_string_lossy().into_owned()); }
            }
        }
    }
    None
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
    pub(super) raw_funnel_active: bool,
    pub(super) raw_logged_in: bool,
    pub(super) raw_needs_login: bool,
    pub(super) last_probe_result: ProbeResult,
    pub(super) consecutive_failures: u32,
    pub(super) last_error: String,
    pub(super) enable_url: String,
}

impl TailscaleState {
    pub(super) fn new_with_persisted(tunnel_desired: bool, last_dns_name: String) -> Self {
        let cold_active = tunnel_desired && !last_dns_name.trim().is_empty();
        Self {
            cache_ts: None,
            cache_port: 0,
            cached: None,
            cached_exe: None,
            exe_checked_at: None,
            last_dns_name: last_dns_name.trim().to_string(),
            last_funnel_active: cold_active,
            raw_funnel_active: cold_active,
            raw_logged_in: cold_active,
            raw_needs_login: false,
            last_probe_result: if cold_active {
                ProbeResult::Active
            } else {
                ProbeResult::MissingHandler
            },
            consecutive_failures: 0,
            last_error: String::new(),
            enable_url: String::new(),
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

pub(super) fn apply_refresh_probe(
    g: &mut TailscaleState,
    backend: BackendProbe,
    funnel_probe: Option<(ProbeResult, String)>,
    apply_anti_flap: bool,
) -> (bool, bool, String, String, String) {
    let (backend_state, mut dns_name, probe_result, funnel_target) = match backend {
        BackendProbe::CliTimeout => (String::new(), String::new(), ProbeResult::CliTimeout, String::new()),
        BackendProbe::NotLoggedIn { backend_state, dns_name } => {
            g.raw_logged_in = false;
            g.raw_needs_login = true;
            (backend_state, dns_name, ProbeResult::MissingHandler, String::new())
        }
        BackendProbe::Running { dns_name } => {
            g.raw_logged_in = true;
            g.raw_needs_login = false;
            let (pr, target) = funnel_probe.unwrap_or((ProbeResult::MissingHandler, String::new()));
            ("Running".to_string(), dns_name, pr, target)
        }
    };
    let raw_funnel_active = probe_result == ProbeResult::Active;
    if !dns_name.is_empty() {
        g.last_dns_name = dns_name.clone();
    }
    g.raw_funnel_active = raw_funnel_active;
    g.last_probe_result = probe_result;
    let eff = if apply_anti_flap {
        apply_probe_outcome(g.last_funnel_active, &mut g.consecutive_failures, raw_funnel_active)
    } else {
        g.consecutive_failures = 0;
        raw_funnel_active
    };
    g.last_funnel_active = eff;
    let display_logged_in = g.raw_logged_in || eff;
    if dns_name.is_empty() && !g.last_dns_name.is_empty() && display_logged_in {
        dns_name = g.last_dns_name.clone();
    }
    (eff, display_logged_in, backend_state, dns_name, funnel_target)
}

pub(super) fn refresh_status_with(
    inner: &Mutex<TailscaleState>,
    status_seq: &AtomicU64,
    store: Option<&AssistantStore>,
    local_port: u16,
    apply_anti_flap: bool,
) -> Value {
    let Some(exe) = cached_exe_nonblocking(inner) else {
        {
            let mut g = lock_mutex(inner);
            g.last_funnel_active = false;
            g.raw_funnel_active = false;
            g.raw_logged_in = false;
            g.raw_needs_login = false;
            g.last_probe_result = ProbeResult::MissingHandler;
            g.consecutive_failures = 0;
        }
        return cache_status_into(inner, status_seq, local_port, json!({
            "provider": "tailscale", "permanent": true, "installed": false, "loggedIn": false,
            "exePath": "", "dnsName": "", "state": "stopped", "publicOrigin": "",
            "mcpUrl": "", "error": "", "enableFunnelUrl": "",
        }));
    };
    let mut backend = query_tailscale_backend(&exe);
    let funnel_probe = match &mut backend {
        BackendProbe::Running { dns_name } => Some(query_funnel_active(&exe, local_port, dns_name)),
        _ => None,
    };
    let (effective_active, logged_in, backend_state, dns_name, funnel_target, last_err, mut enable_url) = {
        let mut g = lock_mutex(inner);
        let (eff, disp_in, bstate, dns, target) =
            apply_refresh_probe(&mut g, backend, funnel_probe, apply_anti_flap);
        (eff, disp_in, bstate, dns, target, g.last_error.clone(), g.enable_url.clone())
    };
    if !dns_name.is_empty() {
        if let Some(st) = store {
            st.set_last_tailscale_dns(&dns_name);
        }
    }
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
#[path = "watchdog_tests.rs"]
mod watchdog_tests;
