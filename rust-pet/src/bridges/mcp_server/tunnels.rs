//! Tunnel Managers: Tailscale Funnel & Cloudflare Quick Tunnel.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use serde_json::{json, Value};

use crate::core::assistant::AssistantStore;

use super::{extract_hostname, is_valid_cf_host, lock_mutex};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn new_silent_command(exe: &str) -> Command {
    let mut cmd = Command::new(exe);
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

fn find_in_path_or_candidates(names: &[&str], candidates: &[&str]) -> Option<String> {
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

fn mcp_url_for_origin(origin: &str) -> String {
    if origin.is_empty() { String::new() } else { format!("{}/mcp", origin) }
}

fn with_ok_true(mut st: Value) -> Value {
    if let Some(obj) = st.as_object_mut() { obj.insert("ok".into(), Value::Bool(true)); }
    st
}

struct TailscaleState {
    cache_ts: Option<Instant>,
    cache_port: u16,
    cached: Option<Value>,
    cached_exe: Option<String>,
    exe_checked_at: Option<Instant>,
    last_dns_name: String,
    last_funnel_active: bool,
    last_error: String,
    enable_url: String,
}

struct TailscaleFunnelManager {
    inner: Arc<Mutex<TailscaleState>>,
    refresh_lock: Arc<Mutex<()>>,
    refreshing: Arc<AtomicBool>,
    status_seq: Arc<AtomicU64>,
}

impl TailscaleFunnelManager {
    fn new(status_seq: Arc<AtomicU64>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(TailscaleState {
                cache_ts: None,
                cache_port: 0,
                cached: None,
                cached_exe: None,
                exe_checked_at: None,
                last_dns_name: String::new(),
                last_funnel_active: false,
                last_error: String::new(),
                enable_url: String::new(),
            })),
            refresh_lock: Arc::new(Mutex::new(())),
            refreshing: Arc::new(AtomicBool::new(false)),
            status_seq,
        }
    }

    fn cached_exe_nonblocking(inner: &Mutex<TailscaleState>) -> Option<String> {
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

    fn run_ts(exe: &str, args: &[&str]) -> (i32, String, String) {
        match new_silent_command(exe).args(args).output() {
            Ok(out) => (
                out.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&out.stdout).into_owned(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ),
            Err(e) => (-1, String::new(), e.to_string()),
        }
    }

    fn invalidate_cache(&self) { lock_mutex(&self.inner).cache_ts = None; }

    fn cache_status_into(
        inner: &Mutex<TailscaleState>,
        status_seq: &AtomicU64,
        local_port: u16,
        res: Value,
    ) -> Value {
        let mut g = lock_mutex(inner);
        let changed = g.cached.as_ref() != Some(&res);
        g.cached = Some(res.clone());
        g.cache_port = local_port;
        g.cache_ts = Some(Instant::now());
        if changed {
            status_seq.fetch_add(1, Ordering::Relaxed);
        }
        res
    }

    fn query_tailscale_backend(exe: &str) -> (bool, String, String) {
        let (rc, out, _) = Self::run_ts(exe, &["status", "--json"]);
        if rc != 0 || out.trim().is_empty() { return (false, String::new(), String::new()); }
        let Ok(st) = serde_json::from_str::<Value>(&out) else { return (false, String::new(), String::new()); };
        let backend_state = st.get("BackendState").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let dns_name = st.get("Self").and_then(|s| s.get("DNSName")).and_then(|v| v.as_str())
            .unwrap_or("").trim().trim_end_matches('.').to_string();
        (backend_state == "Running", backend_state, dns_name)
    }

    fn find_funnel_proxy_in_cfg(cfg: &Value, port_needle: &str) -> Option<String> {
        let handlers = cfg.get("Handlers").and_then(|v| v.as_object())?;
        for hcfg in handlers.values() {
            let proxy = hcfg.get("Proxy").and_then(|v| v.as_str()).unwrap_or("");
            if proxy.contains(port_needle) {
                return Some(proxy.to_string());
            }
        }
        None
    }

    fn update_dns_from_host_key(dns_name: &mut String, host_key: &str) {
        if !dns_name.is_empty() { return; }
        if let Some((hk, _)) = host_key.rsplit_once(':') {
            *dns_name = hk.trim().trim_end_matches('.').to_string();
        }
    }

    fn query_funnel_active(exe: &str, local_port: u16, dns_name: &mut String) -> (bool, String) {
        let (rc, out, _) = Self::run_ts(exe, &["funnel", "status", "--json"]);
        if rc != 0 || out.trim().is_empty() { return (false, String::new()); }
        let Ok(fst) = serde_json::from_str::<Value>(&out) else { return (false, String::new()); };
        let has_allow = fst.get("AllowFunnel").and_then(|v| v.as_object())
            .is_some_and(|m| m.values().any(|v| v.as_bool().unwrap_or(false)));
        if !has_allow { return (false, String::new()); }
        let port_needle = format!(":{}", local_port);
        let Some(web_map) = fst.get("Web").and_then(|v| v.as_object()) else { return (false, String::new()); };
        for (host_key, cfg) in web_map {
            if let Some(proxy) = Self::find_funnel_proxy_in_cfg(cfg, &port_needle) {
                Self::update_dns_from_host_key(dns_name, host_key);
                return (true, proxy);
            }
        }
        (false, String::new())
    }

    fn cached_status(&self, local_port: u16) -> Option<Value> {
        let g = lock_mutex(&self.inner);
        if g.cache_port != local_port { return None; }
        let (Some(ts), Some(cached)) = (g.cache_ts, g.cached.as_ref()) else { return None; };
        (ts.elapsed() < Duration::from_secs(30)).then(|| cached.clone())
    }

    fn stale_or_empty(&self, local_port: u16) -> Option<Value> {
        let g = lock_mutex(&self.inner);
        if g.cache_port == local_port {
            if let Some(cached) = g.cached.as_ref() {
                return Some(cached.clone());
            }
        }
        if !g.last_dns_name.is_empty() {
            let state = if g.last_funnel_active { "running" } else { "stopped" };
            let origin = if g.last_funnel_active {
                format!("https://{}", g.last_dns_name)
            } else {
                String::new()
            };
            return Some(json!({
                "provider": "tailscale", "permanent": true, "installed": true, "loggedIn": true,
                "exePath": "", "dnsName": g.last_dns_name, "state": state,
                "publicOrigin": origin, "mcpUrl": mcp_url_for_origin(&origin),
                "error": g.last_error, "enableFunnelUrl": g.enable_url,
            }));
        }
        None
    }

    fn spawn_async_refresh(&self, local_port: u16) {
        if self
            .refreshing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let inner = Arc::clone(&self.inner);
        let refresh_lock = Arc::clone(&self.refresh_lock);
        let refreshing = Arc::clone(&self.refreshing);
        let status_seq = Arc::clone(&self.status_seq);
        if thread::Builder::new()
            .name("TailscaleProbe".into())
            .spawn(move || {
                let _guard = lock_mutex(&refresh_lock);
                let _ = Self::refresh_status_with(&inner, &status_seq, local_port);
                refreshing.store(false, Ordering::Release);
            })
            .is_err()
        {
            self.refreshing.store(false, Ordering::Release);
        }
    }

    fn status_nonblocking(&self, local_port: u16) -> Value {
        if let Some(cached) = self.cached_status(local_port) {
            return cached;
        }
        self.spawn_async_refresh(local_port);
        self.stale_or_empty(local_port).unwrap_or_else(|| json!({
            "provider": "tailscale", "permanent": true, "installed": false, "loggedIn": false,
            "exePath": "", "dnsName": "", "state": "stopped", "publicOrigin": "",
            "mcpUrl": "", "error": "", "enableFunnelUrl": "",
        }))
    }

    fn dns_name_fast(&self, local_port: u16) -> Option<String> {
        {
            let g = lock_mutex(&self.inner);
            if g.cache_port == local_port && g.cache_ts.is_some_and(|ts| ts.elapsed() < Duration::from_secs(30)) {
                return g.cached.as_ref()
                    .and_then(|c| c.get("dnsName"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
        }
        self.status_nonblocking(local_port)
            .get("dnsName")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    fn is_active_fast(&self, local_port: u16) -> bool {
        {
            let g = lock_mutex(&self.inner);
            if g.cache_port == local_port && g.cache_ts.is_some_and(|ts| ts.elapsed() < Duration::from_secs(30)) {
                return g.cached.as_ref()
                    .and_then(|c| c.get("state"))
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| s == "running" || s == "starting");
            }
        }
        let st = self.status_nonblocking(local_port);
        matches!(st.get("state").and_then(|v| v.as_str()), Some("starting" | "running"))
    }

    fn resolve_status_fields(
        logged_in: bool,
        backend_state: &str,
        dns_name: &str,
        funnel_active: bool,
        last_err: String,
        enable_url: &mut String,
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

    fn status(&self, local_port: u16, force: bool) -> Value {
        if !force {
            if let Some(cached) = self.cached_status(local_port) {
                return cached;
            }
        }
        let _refresh_guard = lock_mutex(&self.refresh_lock);
        if !force {
            if let Some(cached) = self.cached_status(local_port) {
                return cached;
            }
        }
        self.refresh_status_locked(local_port)
    }

    fn refresh_status_with(
        inner: &Mutex<TailscaleState>,
        status_seq: &AtomicU64,
        local_port: u16,
    ) -> Value {
        let Some(exe) = Self::cached_exe_nonblocking(inner) else {
            {
                let mut g = lock_mutex(inner);
                g.last_funnel_active = false;
            }
            return Self::cache_status_into(inner, status_seq, local_port, json!({
                "provider": "tailscale", "permanent": true, "installed": false, "loggedIn": false,
                "exePath": "", "dnsName": "", "state": "stopped", "publicOrigin": "",
                "mcpUrl": "", "error": "", "enableFunnelUrl": "",
            }));
        };
        let (logged_in, backend_state, mut dns_name) = Self::query_tailscale_backend(&exe);
        let (funnel_active, funnel_target) = if logged_in {
            Self::query_funnel_active(&exe, local_port, &mut dns_name)
        } else {
            (false, String::new())
        };
        let (last_err, mut enable_url, prev_dns) = {
            let mut g = lock_mutex(inner);
            if !dns_name.is_empty() {
                g.last_dns_name = dns_name.clone();
            }
            g.last_funnel_active = funnel_active;
            (g.last_error.clone(), g.enable_url.clone(), g.last_dns_name.clone())
        };
        if dns_name.is_empty() && !prev_dns.is_empty() && logged_in {
            dns_name = prev_dns;
        }
        let (origin, state, err_msg) = Self::resolve_status_fields(
            logged_in, &backend_state, &dns_name, funnel_active, last_err, &mut enable_url,
        );
        Self::cache_status_into(inner, status_seq, local_port, json!({
            "provider": "tailscale", "permanent": true, "installed": true, "loggedIn": logged_in,
            "exePath": exe, "dnsName": dns_name, "state": state, "publicOrigin": origin,
            "mcpUrl": mcp_url_for_origin(&origin), "proxyTarget": funnel_target,
            "error": err_msg, "enableFunnelUrl": enable_url,
        }))
    }

    fn refresh_status_locked(&self, local_port: u16) -> Value {
        Self::refresh_status_with(&self.inner, &self.status_seq, local_port)
    }

    fn start(&self, local_port: u16) -> Value {
        let Some(exe) = find_tailscale_exe() else {
            return json!({ "ok": false, "error": "Tailscale is not installed." });
        };
        let st_pre = self.status(local_port, true);
        if !st_pre.get("loggedIn").and_then(|v| v.as_bool()).unwrap_or(false) {
            let err = st_pre.get("error").and_then(|v| v.as_str()).unwrap_or("Tailscale not logged in");
            return json!({ "ok": false, "error": err });
        }
        {
            let mut g = lock_mutex(&self.inner);
            g.last_error.clear();
            g.enable_url.clear();
            g.last_funnel_active = false;
        }
        let (rc, out, err) = Self::run_ts(&exe, &["funnel", "--bg", &local_port.to_string()]);
        let combined = format!("{}\n{}", out, err);
        if let Some(pos) = combined.find("https://login.tailscale.com/") {
            let url: String = combined[pos..].chars()
                .take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '<' | '>')).collect();
            let err_msg = "Tailscale Funnel is not enabled on this tailnet. Open the enable link and try again.";
            {
                let mut g = lock_mutex(&self.inner);
                g.enable_url = url.clone();
                g.last_error = err_msg.to_string();
            }
            let mut after = self.status(local_port, true);
            if let Some(obj) = after.as_object_mut() {
                obj.insert("ok".into(), Value::Bool(false));
                obj.insert("error".into(), Value::String(err_msg.into()));
                obj.insert("enableFunnelUrl".into(), Value::String(url));
            }
            return after;
        }
        if rc != 0 {
            let msg: String = combined.lines().rev().find(|l| !l.trim().is_empty())
                .unwrap_or("tailscale funnel failed").chars().take(240).collect();
            crate::core::record_diagnostic("tunnel", &format!("tailscale funnel rc={rc}: {msg}"));
            lock_mutex(&self.inner).last_error = msg.clone();
            let mut after = self.status(local_port, true);
            if let Some(obj) = after.as_object_mut() {
                obj.insert("ok".into(), Value::Bool(false));
                obj.insert("error".into(), Value::String(msg));
            }
            return after;
        }
        let mut after = self.status(local_port, true);
        for _ in 0..3 {
            if after.get("state").and_then(|v| v.as_str()) == Some("running") {
                break;
            }
            thread::sleep(Duration::from_millis(250));
            after = self.status(local_port, true);
        }
        let is_running = after.get("state").and_then(|v| v.as_str()) == Some("running");
        if let Some(obj) = after.as_object_mut() { obj.insert("ok".into(), Value::Bool(is_running)); }
        after
    }

    fn stop(&self, local_port: u16) -> Value {
        {
            let mut g = lock_mutex(&self.inner);
            g.last_error.clear();
            g.enable_url.clear();
            g.last_funnel_active = false;
        }
        if let Some(exe) = find_tailscale_exe() {
            let (rc, _, _) = Self::run_ts(&exe, &["funnel", "--https=443", "off"]);
            self.invalidate_cache();
            if rc != 0 {
                let _ = Self::run_ts(&exe, &["funnel", "reset"]);
                self.invalidate_cache();
            }
        }
        with_ok_true(self.status(local_port, true))
    }
}

struct CloudflaredInner {
    child: Option<Child>,
    child_job: Option<crate::platform::sys::ChildJobGuard>,
    public_origin: String,
    state: String,
    error: String,
    cached_exe: Option<String>,
    exe_checked_at: Option<Instant>,
}

struct CloudflaredTunnelManager {
    inner: Arc<Mutex<CloudflaredInner>>,
    status_seq: Arc<AtomicU64>,
}

impl CloudflaredTunnelManager {
    fn new(status_seq: Arc<AtomicU64>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(CloudflaredInner {
                child: None, child_job: None, public_origin: String::new(),
                state: "stopped".to_string(), error: String::new(),
                cached_exe: None, exe_checked_at: None,
            })),
            status_seq,
        }
    }

    fn cached_exe_locked(g: &mut CloudflaredInner) -> Option<String> {
        if let Some(ts) = g.exe_checked_at {
            if ts.elapsed() < Duration::from_secs(60) {
                return g.cached_exe.clone();
            }
        }
        let found = find_cloudflared_exe();
        g.cached_exe = found.clone();
        g.exe_checked_at = Some(Instant::now());
        found
    }

    fn is_active_fast(&self) -> bool {
        let mut g = lock_mutex(&self.inner);
        let alive = Self::is_child_alive(&mut g.child);
        if !alive && (g.state == "starting" || g.state == "running") {
            g.state = "stopped".to_string();
            g.public_origin.clear();
        }
        alive && (g.state == "starting" || g.state == "running")
    }

    fn public_host_fast(&self) -> Option<String> {
        let mut g = lock_mutex(&self.inner);
        if !Self::is_child_alive(&mut g.child) {
            return None;
        }
        g.public_origin
            .strip_prefix("https://")
            .filter(|h| !h.is_empty())
            .map(extract_hostname)
    }

    fn is_child_alive(child: &mut Option<Child>) -> bool {
        child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    fn status(&self) -> Value {
        let mut g = lock_mutex(&self.inner);
        let exe = Self::cached_exe_locked(&mut g);
        let alive = Self::is_child_alive(&mut g.child);
        if !alive && (g.state == "starting" || g.state == "running") {
            g.state = "stopped".to_string();
            g.public_origin.clear();
        }
        let origin = if alive { g.public_origin.clone() } else { String::new() };
        json!({
            "provider": "cloudflared", "permanent": false, "installed": exe.is_some(),
            "exePath": exe.unwrap_or_default(), "state": g.state,
            "publicOrigin": origin, "mcpUrl": mcp_url_for_origin(&origin), "error": g.error,
        })
    }

    fn read_pipe_for_origin<R: std::io::Read>(
        pipe: R,
        inner: &Arc<Mutex<CloudflaredInner>>,
        status_seq: &AtomicU64,
        mut recent: Option<&mut VecDeque<String>>,
    ) {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            if let Some(buf) = recent.as_deref_mut() {
                let trimmed = line.trim().to_string();
                if !trimmed.is_empty() {
                    if buf.len() == 8 { buf.pop_front(); }
                    buf.push_back(trimmed);
                }
            }
            if let Some(origin) = extract_trycloudflare_url(&line) {
                let mut g = lock_mutex(inner);
                g.public_origin = origin;
                g.state = "running".to_string();
                g.error.clear();
                status_seq.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn spawn_watcher(
        inner: Arc<Mutex<CloudflaredInner>>,
        status_seq: Arc<AtomicU64>,
        mut child: Child,
    ) -> Child {
        let (stderr, stdout) = (child.stderr.take(), child.stdout.take());
        thread::Builder::new().name("CloudflaredWatch".into()).spawn(move || {
            let mut recent: VecDeque<String> = VecDeque::with_capacity(8);
            if let Some(p) = stderr { Self::read_pipe_for_origin(p, &inner, &status_seq, Some(&mut recent)); }
            if let Some(p) = stdout { Self::read_pipe_for_origin(p, &inner, &status_seq, None); }
            let mut g = lock_mutex(&inner);
            if g.state == "starting" {
                g.state = "error".to_string();
                let err_msg = recent.back()
                    .map(|s| format!("Tunnel exited early: {}", &s[..s.len().min(180)]))
                    .unwrap_or_else(|| "Tunnel exited before URL was assigned".to_string());
                crate::core::record_diagnostic("tunnel", &format!("cloudflared: {err_msg}"));
                g.error = err_msg;
            } else if g.state == "running" {
                g.state = "stopped".to_string();
            }
            g.child_job = None;
            g.public_origin.clear();
            status_seq.fetch_add(1, Ordering::Relaxed);
        }).ok();
        child
    }

    fn start(&self, local_port: u16) -> Value {
        let Some(exe) = find_cloudflared_exe() else {
            return json!({ "ok": false, "error": "cloudflared.exe not installed" });
        };
        {
            let mut g = lock_mutex(&self.inner);
            if Self::is_child_alive(&mut g.child) {
                drop(g);
                return with_ok_true(self.status());
            }
            g.public_origin.clear();
            g.error.clear();
            g.state = "starting".to_string();

            let url_arg = format!("http://127.0.0.1:{}", local_port);
            match new_silent_command(&exe)
                .args(["tunnel", "--url", &url_arg, "--retries", "8", "--no-autoupdate"])
                .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
            {
                Ok(child) => {
                    g.child_job = crate::platform::sys::attach_child_kill_on_close(&child);
                    g.child = Some(Self::spawn_watcher(
                        Arc::clone(&self.inner),
                        Arc::clone(&self.status_seq),
                        child,
                    ));
                    self.status_seq.fetch_add(1, Ordering::Relaxed);
                }
                Err(e) => {
                    g.state = "error".to_string();
                    g.error = e.to_string();
                    g.child = None;
                    g.child_job = None;
                    crate::core::record_diagnostic("tunnel", &format!("cloudflared spawn failed: {e}"));
                    self.status_seq.fetch_add(1, Ordering::Relaxed);
                    return json!({ "ok": false, "error": g.error });
                }
            }
        }
        with_ok_true(self.status())
    }

    fn stop(&self) -> Value {
        let (child, _job) = {
            let mut g = lock_mutex(&self.inner);
            g.public_origin.clear();
            g.state = "stopped".to_string();
            g.error.clear();
            (g.child.take(), g.child_job.take())
        };
        if let Some(mut c) = child { let _ = c.kill(); let _ = c.wait(); }
        self.status_seq.fetch_add(1, Ordering::Relaxed);
        with_ok_true(self.status())
    }
}

fn extract_trycloudflare_url(line: &str) -> Option<String> {
    let mut rest = line;
    while let Some(pos) = rest.find("https://") {
        let cand: String = rest[pos..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '-'))
            .collect();
        let clean = cand.trim_end_matches('/');
        if let Some(host) = clean.strip_prefix("https://") {
            let hostname = extract_hostname(host);
            if is_valid_cf_host(&hostname) {
                return Some(format!("https://{}", hostname));
            }
        }
        rest = &rest[pos + 8..];
    }
    None
}

pub(super) struct PublicTunnelManager {
    store: Arc<AssistantStore>,
    tailscale: TailscaleFunnelManager,
    cloudflared: CloudflaredTunnelManager,
}

impl PublicTunnelManager {
    pub(super) fn new(store: Arc<AssistantStore>, status_seq: Arc<AtomicU64>) -> Self {
        Self {
            store,
            tailscale: TailscaleFunnelManager::new(Arc::clone(&status_seq)),
            cloudflared: CloudflaredTunnelManager::new(status_seq),
        }
    }

    fn active_provider(&self) -> String {
        let prov = self.store.get_mcp_config().get("tunnelProvider")
            .and_then(|v| v.as_str()).unwrap_or("tailscale").to_ascii_lowercase();
        if prov == "cloudflared" { "cloudflared".into() } else { "tailscale".into() }
    }

    pub(super) fn warmup(&self, local_port: u16) {
        self.tailscale.spawn_async_refresh(local_port);
    }

    pub(super) fn status(&self, local_port: u16) -> Value {
        let pref = self.active_provider();
        let (ts, cf) = (self.tailscale.status_nonblocking(local_port), self.cloudflared.status());
        let active = |v: &Value| matches!(v.get("state").and_then(|s| s.as_str()), Some("running" | "starting"));
        let mut chosen = if pref == "tailscale" {
            if !active(&ts) && active(&cf) { cf.clone() } else { ts.clone() }
        } else if !active(&cf) && active(&ts) {
            ts.clone()
        } else {
            cf.clone()
        };
        if let Some(obj) = chosen.as_object_mut() {
            obj.insert("preferredProvider".into(), Value::String(pref));
            obj.insert("providers".into(), json!({ "tailscale": ts, "cloudflared": cf }));
        }
        chosen
    }

    pub(super) fn allowed_public_hosts(&self, local_port: u16) -> Vec<String> {
        let mut hosts = Vec::with_capacity(2);
        if let Some(dns) = self.tailscale.dns_name_fast(local_port) {
            hosts.push(dns);
        }
        if let Some(host) = self.cloudflared.public_host_fast() {
            hosts.push(host);
        }
        hosts
    }

    pub(super) fn is_any_tunnel_allowed(&self, local_port: u16) -> bool {
        self.cloudflared.is_active_fast() || self.tailscale.is_active_fast(local_port)
    }

    pub(super) fn start(&self, local_port: u16, provider: Option<&str>) -> Value {
        let prov = provider.map(|p| p.trim().to_ascii_lowercase())
            .filter(|p| p == "tailscale" || p == "cloudflared")
            .unwrap_or_else(|| self.active_provider());
        self.store.update_mcp_config(&json!({ "tunnelProvider": prov }));
        if prov == "tailscale" {
            let cf_state = self.cloudflared.status();
            if matches!(cf_state.get("state").and_then(|v| v.as_str()), Some("starting" | "running")) {
                self.cloudflared.stop();
            }
            self.tailscale.start(local_port)
        } else {
            self.cloudflared.start(local_port)
        }
    }

    pub(super) fn stop(&self, local_port: u16, provider: Option<&str>, on_app_exit: bool) -> Value {
        if on_app_exit { return self.cloudflared.stop(); }
        let prov = provider.map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty())
            .unwrap_or_else(|| {
                self.status(local_port).get("provider").and_then(|v| v.as_str()).unwrap_or("tailscale").to_string()
            });
        if prov == "tailscale" { self.tailscale.stop(local_port) } else { self.cloudflared.stop() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_trycloudflare_url_handles_slash_and_table_pipes() {
        assert_eq!(
            extract_trycloudflare_url("2026-12-14 INF |  https://demo-pet-123.trycloudflare.com  |"),
            Some("https://demo-pet-123.trycloudflare.com".to_string())
        );
        assert_eq!(
            extract_trycloudflare_url("Forwarding https://abc-99.trycloudflare.com/ -> localhost"),
            Some("https://abc-99.trycloudflare.com".to_string())
        );
        assert_eq!(
            extract_trycloudflare_url("See https://example.com and https://ok-1.trycloudflare.com"),
            Some("https://ok-1.trycloudflare.com".to_string())
        );
        assert_eq!(extract_trycloudflare_url("https://bad.sub.trycloudflare.com"), None);
    }

    #[test]
    fn test_tailscale_stale_cache_preserves_active_state_during_refresh() {
        let mgr = TailscaleFunnelManager::new(Arc::new(AtomicU64::new(1)));
        {
            let mut g = lock_mutex(&mgr.inner);
            g.cache_port = 37918;
            g.last_dns_name = "mybox.tailnet.ts.net".to_string();
            g.last_funnel_active = true;
            g.cached = None;
        }
        let st = mgr.stale_or_empty(37918).unwrap();
        assert_eq!(st["state"], "running");
        assert_eq!(st["dnsName"], "mybox.tailnet.ts.net");
        assert_eq!(st["publicOrigin"], "https://mybox.tailnet.ts.net");

        {
            let mut g = lock_mutex(&mgr.inner);
            g.last_funnel_active = false;
        }
        let st2 = mgr.stale_or_empty(37918).unwrap();
        assert_eq!(st2["state"], "stopped");
    }
}
