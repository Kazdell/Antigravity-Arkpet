//! Tunnel Managers: Tailscale Funnel & PublicTunnelManager (delegates Cloudflare to `tunnel_cf.rs`).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use crate::core::assistant::AssistantStore;

mod cf;
pub(crate) mod heal_policy;
pub(crate) mod keep_warm;
pub(crate) mod net_context;
pub(crate) mod net_watch;
pub(crate) mod reconnect;
mod watchdog;
#[cfg(test)]
pub(super) use self::watchdog::proxy_matches_local_port;

use super::lock_mutex;
use self::cf::CloudflaredTunnelManager;
use self::watchdog::find_tailscale_exe;
use self::watchdog::{
    cached_exe_nonblocking, extract_enable_funnel_url, mcp_url_for_origin, probe_local_health,
    query_tailscale_backend, refresh_status_with, run_ts, BackendProbe, FunnelWatchdog,
    ProbeResult, TailscaleState, WatchdogAction, WatchdogHealState, WatchdogTickFn,
    WatchdogTickOutcome,
};

fn with_ok_true(mut st: Value) -> Value {
    if let Some(obj) = st.as_object_mut() {
        obj.insert("ok".into(), Value::Bool(true));
    }
    st
}

struct TailscaleFunnelManager {
    store: Arc<AssistantStore>,
    inner: Arc<Mutex<TailscaleState>>,
    refresh_lock: Arc<Mutex<()>>,
    funnel_op_lock: Arc<Mutex<()>>,
    user_desired_funnel: Arc<AtomicBool>,
    refreshing: Arc<AtomicBool>,
    status_seq: Arc<AtomicU64>,
    public_probe_ok: Arc<AtomicBool>,
    watchdog: FunnelWatchdog,
}

impl TailscaleFunnelManager {
    fn new(store: Arc<AssistantStore>, status_seq: Arc<AtomicU64>, public_probe_ok: Arc<AtomicBool>) -> Self {
        let persisted_desired = store.get_tunnel_desired();
        let persisted_dns = store.get_last_tailscale_dns();
        Self {
            store,
            inner: Arc::new(Mutex::new(TailscaleState::new_with_persisted(
                persisted_desired,
                persisted_dns,
            ))),
            refresh_lock: Arc::new(Mutex::new(())),
            funnel_op_lock: Arc::new(Mutex::new(())),
            user_desired_funnel: Arc::new(AtomicBool::new(persisted_desired)),
            refreshing: Arc::new(AtomicBool::new(false)),
            status_seq,
            public_probe_ok: Arc::clone(&public_probe_ok),
            watchdog: FunnelWatchdog::new(public_probe_ok),
        }
    }

    fn invalidate_cache(&self) {
        lock_mutex(&self.inner).cache_ts = None;
    }

    /// Stops watchdog healing in RAM only (used on `on_app_exit = true`); NEVER writes `tunnelDesired = false` to disk.
    fn clear_intent_in_memory(&self) {
        self.user_desired_funnel.store(false, Ordering::SeqCst);
    }

    /// Re-hydrates RAM intent from persisted `assistant.json` (used when listener restarts in the same session).
    fn sync_intent_from_store(&self) {
        let desired = self.store.get_tunnel_desired();
        self.user_desired_funnel.store(desired, Ordering::SeqCst);
    }

    /// Updates both RAM flag and persisted `assistant.json` `tunnelDesired` (used on explicit user actions).
    fn set_desired_persisted(&self, desired: bool) {
        self.user_desired_funnel.store(desired, Ordering::SeqCst);
        self.store.set_tunnel_desired(desired);
    }

    fn shutdown_watchdog(&self) {
        self.watchdog.shutdown();
    }

    fn wake_watchdog(&self) {
        self.watchdog.wake_now();
    }

    fn make_watchdog_tick(&self) -> WatchdogTickFn {
        let store = Arc::clone(&self.store);
        let inner = Arc::clone(&self.inner);
        let refresh_lock = Arc::clone(&self.refresh_lock);
        let op_lock = Arc::clone(&self.funnel_op_lock);
        let desired = Arc::clone(&self.user_desired_funnel);
        let status_seq = Arc::clone(&self.status_seq);
        let public_probe_ok = Arc::clone(&self.public_probe_ok);
        let heal_state = Arc::new(Mutex::new(WatchdogHealState::default()));

        Arc::new(move |port: u16| {
            let _st = {
                let _rg = lock_mutex(&refresh_lock);
                refresh_status_with(&inner, &status_seq, Some(store.as_ref()), port, true)
            };
            let (raw_active, probe_res, logged_in, needs_enable_or_login, dns_name) = {
                let g = lock_mutex(&inner);
                (
                    g.raw_funnel_active,
                    g.last_probe_result,
                    g.raw_logged_in,
                    g.raw_needs_login
                        || !g.enable_url.is_empty()
                        || g.last_error.contains("NeedsLogin"),
                    g.last_dns_name.clone(),
                )
            };
            let local_health_ok = probe_local_health(port);

            let public_broken = raw_active
                && local_health_ok
                && !dns_name.is_empty()
                && !public_probe_ok.load(Ordering::Acquire)
                && keep_warm::probe_public_health_https(&dns_name).is_err();
            let effective_probe = if public_broken {
                ProbeResult::MissingHandler
            } else if raw_active {
                ProbeResult::Active
            } else {
                probe_res
            };
            let (mut action, login_recovered) = lock_mutex(&heal_state).decide(
                logged_in,
                needs_enable_or_login,
                effective_probe,
                local_health_ok,
            );
            // When local funnel config says active but public HTTPS fails (e.g. post-sleep zombie edge),
            // `--bg` alone is a no-op; escalate immediately to `off + --bg`.
            if public_broken && action == WatchdogAction::HealBgOnly {
                action = WatchdogAction::HealResetAndBg;
            }

            match action {
                WatchdogAction::Healthy => WatchdogTickOutcome { ok: true, login_recovered },
                WatchdogAction::SkipNotLoggedIn | WatchdogAction::SkipCliTimeout => {
                    WatchdogTickOutcome { ok: false, login_recovered }
                }
                WatchdogAction::SkipHealthUnhealthy { log_diagnostic } => {
                    if log_diagnostic {
                        crate::core::record_diagnostic(
                            "tunnel",
                            &format!(
                                "watchdog: local 127.0.0.1:{port}/health failed consecutively; skipping funnel off"
                            ),
                        );
                    }
                    WatchdogTickOutcome { ok: false, login_recovered }
                }
                WatchdogAction::HealBgOnly | WatchdogAction::HealResetAndBg => {
                    let _op = lock_mutex(&op_lock);
                    if !desired.load(Ordering::Acquire) {
                        return WatchdogTickOutcome { ok: true, login_recovered };
                    }
                    let Some(exe) = cached_exe_nonblocking(&inner) else {
                        return WatchdogTickOutcome { ok: false, login_recovered };
                    };
                    if action == WatchdogAction::HealResetAndBg {
                        crate::core::record_diagnostic(
                            "tunnel",
                            "watchdog escalating after 2x MissingHandler: funnel off + --bg",
                        );
                        let (off_rc, _, _) = run_ts(&exe, &["funnel", "--https=443", "off"]);
                        if off_rc != 0 {
                            let _ = run_ts(&exe, &["funnel", "reset"]);
                        }
                    }
                    let (rc, out, err) = run_ts(&exe, &["funnel", "--bg", &port.to_string()]);
                    let combined = format!("{out}\n{err}");
                    if let Some(url) = extract_enable_funnel_url(&combined) {
                        let mut g = lock_mutex(&inner);
                        g.enable_url = url;
                        g.last_error = "Tailscale Funnel is not enabled on this tailnet.".to_string();
                        return WatchdogTickOutcome { ok: false, login_recovered };
                    }
                    if rc != 0 {
                        crate::core::record_diagnostic("tunnel", &format!("watchdog funnel heal rc={rc}"));
                        return WatchdogTickOutcome { ok: false, login_recovered };
                    }
                    lock_mutex(&inner).cache_ts = None;
                    {
                        let _rg = lock_mutex(&refresh_lock);
                        let _ = refresh_status_with(&inner, &status_seq, Some(store.as_ref()), port, true);
                    }
                    let healed = lock_mutex(&inner).raw_funnel_active;
                    if healed {
                        lock_mutex(&heal_state).consecutive_missing_handler = 0;
                        if !dns_name.is_empty() && keep_warm::probe_public_health_https(&dns_name).is_ok() {
                            public_probe_ok.store(true, Ordering::Release);
                        }
                    }
                    WatchdogTickOutcome { ok: healed, login_recovered }
                }
            }
        })
    }

    fn ensure_watchdog(&self, local_port: u16) {
        self.watchdog.ensure_running(
            local_port,
            Arc::clone(&self.user_desired_funnel),
            self.make_watchdog_tick(),
        );
    }

    fn sync_port_async_if_desired(&self, local_port: u16) {
        if !self.user_desired_funnel.load(Ordering::Acquire) {
            return;
        }
        let store = Arc::clone(&self.store);
        let inner = Arc::clone(&self.inner);
        let refresh_lock = Arc::clone(&self.refresh_lock);
        let op_lock = Arc::clone(&self.funnel_op_lock);
        let desired = Arc::clone(&self.user_desired_funnel);
        let status_seq = Arc::clone(&self.status_seq);
        let _ = thread::Builder::new()
            .name("TailscalePortSync".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let _op = lock_mutex(&op_lock);
                if !desired.load(Ordering::Acquire) {
                    return;
                }
                let Some(exe) = cached_exe_nonblocking(&inner) else { return; };
                let (rc, _, err) = run_ts(&exe, &["funnel", "--bg", &local_port.to_string()]);
                if rc != 0 {
                    crate::core::record_diagnostic("tunnel", &format!("port-fallback funnel sync rc={rc}: {err}"));
                }
                lock_mutex(&inner).cache_ts = None;
                let _rg = lock_mutex(&refresh_lock);
                let _ = refresh_status_with(&inner, &status_seq, Some(store.as_ref()), local_port, true);
            });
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
        let store = Arc::clone(&self.store);
        let inner = Arc::clone(&self.inner);
        let refresh_lock = Arc::clone(&self.refresh_lock);
        let refreshing = Arc::clone(&self.refreshing);
        let status_seq = Arc::clone(&self.status_seq);
        struct RefreshFlagGuard(Arc<AtomicBool>);
        impl Drop for RefreshFlagGuard {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        if thread::Builder::new()
            .name("TailscaleProbe".into())
            .spawn(move || {
                let _reset = RefreshFlagGuard(refreshing);
                let _guard = lock_mutex(&refresh_lock);
                let _ = refresh_status_with(&inner, &status_seq, Some(store.as_ref()), local_port, true);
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
            if !g.last_dns_name.is_empty() {
                return Some(g.last_dns_name.clone());
            }
        }
        self.status_nonblocking(local_port)
            .get("dnsName")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    fn is_active_fast(&self, local_port: u16) -> bool {
        if self.user_desired_funnel.load(Ordering::Acquire) {
            let g = lock_mutex(&self.inner);
            if !g.last_dns_name.is_empty() {
                return true;
            }
        }
        {
            let g = lock_mutex(&self.inner);
            if g.cache_port == local_port && g.cache_ts.is_some_and(|ts| ts.elapsed() < Duration::from_secs(30)) {
                return g.cached.as_ref()
                    .and_then(|c| c.get("state"))
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| s == "running" || s == "starting");
            }
            if g.cached.is_none() && g.last_funnel_active && !g.last_dns_name.is_empty() {
                return true;
            }
        }
        let st = self.status_nonblocking(local_port);
        matches!(st.get("state").and_then(|v| v.as_str()), Some("starting" | "running"))
    }

    fn status_with_mode(&self, local_port: u16, force: bool, apply_anti_flap: bool) -> Value {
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
        refresh_status_with(
            &self.inner,
            &self.status_seq,
            Some(self.store.as_ref()),
            local_port,
            apply_anti_flap,
        )
    }

    fn bounce_and_start(&self, local_port: u16) -> Value {
        let _op_guard = lock_mutex(&self.funnel_op_lock);
        if let Some(exe) = find_tailscale_exe() {
            let _ = run_ts(&exe, &["funnel", "--https=443", "off"]);
        }
        self.invalidate_cache();
        self.start_locked(local_port)
    }

    fn start(&self, local_port: u16) -> Value {
        let _op_guard = lock_mutex(&self.funnel_op_lock);
        self.start_locked(local_port)
    }

    fn start_locked(&self, local_port: u16) -> Value {
        let Some(exe) = find_tailscale_exe() else {
            return json!({ "ok": false, "error": "Tailscale is not installed." });
        };
        match query_tailscale_backend(&exe) {
            BackendProbe::CliTimeout => {
                return json!({ "ok": false, "error": "Tailscale CLI timed out while checking login state." });
            }
            BackendProbe::NotLoggedIn { backend_state, .. } => {
                let bs = if backend_state.is_empty() { "Stopped" } else { backend_state.as_str() };
                return json!({
                    "ok": false,
                    "error": format!("Tailscale not connected ({bs}). Open Tailscale and Sign in.")
                });
            }
            BackendProbe::Running { dns_name } => {
                if !dns_name.is_empty() {
                    lock_mutex(&self.inner).last_dns_name = dns_name;
                }
            }
        }
        self.set_desired_persisted(true);
        {
            let mut g = lock_mutex(&self.inner);
            g.last_error.clear();
            g.enable_url.clear();
            g.last_funnel_active = false;
            g.raw_funnel_active = false;
            g.consecutive_failures = 0;
        }
        let (rc, out, err) = run_ts(&exe, &["funnel", "--bg", &local_port.to_string()]);
        let combined = format!("{}\n{}", out, err);
        if let Some(url) = extract_enable_funnel_url(&combined) {
            let err_msg = "Tailscale Funnel is not enabled on this tailnet. Open the enable link and try again.";
            {
                let mut g = lock_mutex(&self.inner);
                g.enable_url = url.clone();
                g.last_error = err_msg.to_string();
            }
            let mut after = self.status_with_mode(local_port, true, false);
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
            let mut after = self.status_with_mode(local_port, true, false);
            if let Some(obj) = after.as_object_mut() {
                obj.insert("ok".into(), Value::Bool(false));
                obj.insert("error".into(), Value::String(msg));
            }
            return after;
        }
        let mut after = self.status_with_mode(local_port, true, false);
        for _ in 0..3 {
            if after.get("state").and_then(|v| v.as_str()) == Some("running") {
                break;
            }
            thread::sleep(Duration::from_millis(250));
            after = self.status_with_mode(local_port, true, false);
        }
        let is_running = after.get("state").and_then(|v| v.as_str()) == Some("running");
        self.ensure_watchdog(local_port);
        if let Some(obj) = after.as_object_mut() {
            obj.insert("ok".into(), Value::Bool(is_running));
        }
        after
    }

    fn reset_state_on_stop(&self) {
        self.set_desired_persisted(false);
        let mut g = lock_mutex(&self.inner);
        g.last_error.clear();
        g.enable_url.clear();
        g.last_funnel_active = false;
        g.raw_funnel_active = false;
        g.consecutive_failures = 0;
        g.cache_ts = None;
    }

    fn stop(&self, local_port: u16) -> Value {
        self.set_desired_persisted(false);
        let _op_guard = lock_mutex(&self.funnel_op_lock);
        self.reset_state_on_stop();
        if let Some(exe) = find_tailscale_exe() {
            let (rc, _, _) = run_ts(&exe, &["funnel", "--https=443", "off"]);
            self.invalidate_cache();
            if rc != 0 {
                let _ = run_ts(&exe, &["funnel", "reset"]);
                self.invalidate_cache();
            }
        }
        with_ok_true(self.status_with_mode(local_port, true, false))
    }
}

pub(super) struct PublicTunnelManager {
    store: Arc<AssistantStore>,
    tailscale: TailscaleFunnelManager,
    cloudflared: CloudflaredTunnelManager,
    tunnel_op_inflight: AtomicBool,
}

impl PublicTunnelManager {
    pub(super) fn new(store: Arc<AssistantStore>, status_seq: Arc<AtomicU64>, public_probe_ok: Arc<AtomicBool>) -> Self {
        Self {
            tailscale: TailscaleFunnelManager::new(Arc::clone(&store), Arc::clone(&status_seq), public_probe_ok),
            cloudflared: CloudflaredTunnelManager::new(status_seq),
            store,
            tunnel_op_inflight: AtomicBool::new(false),
        }
    }

    pub(super) fn try_acquire_op(&self) -> bool {
        self.tunnel_op_inflight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub(super) fn release_op(&self) {
        self.tunnel_op_inflight.store(false, Ordering::Release);
    }

    fn active_provider(&self) -> String {
        let prov = self.store.get_mcp_config().get("tunnelProvider")
            .and_then(|v| v.as_str()).unwrap_or("tailscale").to_ascii_lowercase();
        if prov == "cloudflared" { "cloudflared".into() } else { "tailscale".into() }
    }

    pub(super) fn clear_tailscale_intent_persisted(&self) {
        self.tailscale.set_desired_persisted(false);
    }

    pub(super) fn shutdown_watchdog(&self) {
        self.tailscale.shutdown_watchdog();
    }

    pub(crate) fn wake_watchdog(&self) {
        self.tailscale.wake_watchdog();
    }


    pub(crate) fn force_reconnect(&self, local_port: u16) -> Value {
        if self.active_provider() == "cloudflared" {
            let _ = self.cloudflared.stop();
            self.cloudflared.start(local_port)
        } else {
            self.tailscale.invalidate_cache();
            // Zero-downtime hot re-apply first; only bounce `funnel off` if public edge stays unhealthy.
            let hot_res = self.tailscale.start(local_port);
            if hot_res.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                let dns = hot_res.get("dnsName").and_then(|v| v.as_str()).unwrap_or("");
                if dns.is_empty() || keep_warm::probe_public_health_https(dns).is_ok() {
                    return hot_res;
                }
            }
            let res = self.tailscale.bounce_and_start(local_port);
            if res.get("ok").and_then(|v| v.as_bool()) != Some(true) {
                self.tailscale.wake_watchdog();
            }
            res
        }
    }

    pub(super) fn warmup(&self, local_port: u16, port_fell_back: bool) {
        self.tailscale.sync_intent_from_store();
        self.tailscale.ensure_watchdog(local_port);
        if port_fell_back {
            self.tailscale.sync_port_async_if_desired(local_port);
        }
        if self.tailscale.user_desired_funnel.load(Ordering::Acquire) {
            self.tailscale.wake_watchdog();
        } else {
            self.tailscale.spawn_async_refresh(local_port);
        }
    }

    pub(super) fn status(&self, local_port: u16) -> Value {
        let pref = self.active_provider();
        let (ts, cf) = (self.tailscale.status_nonblocking(local_port), self.cloudflared.status());
        let active = |v: &Value| {
            matches!(
                v.get("state").and_then(|s| s.as_str()),
                Some("running" | "starting" | "reconnecting")
            )
        };
        let mut chosen = if pref == "tailscale" {
            if !active(&ts) && active(&cf) { cf.clone() } else { ts.clone() }
        } else if !active(&cf) && active(&ts) {
            ts.clone()
        } else {
            cf.clone()
        };
        if let Some(obj) = chosen.as_object_mut() {
            obj.insert("preferredProvider".into(), Value::String(pref));
            obj.insert("opInflight".into(), Value::Bool(self.tunnel_op_inflight.load(Ordering::Acquire)));
            obj.insert("tunnelDesired".into(), Value::Bool(self.store.get_tunnel_desired()));
            obj.insert("providers".into(), json!({ "tailscale": ts, "cloudflared": cf }));
        }
        chosen
    }

    pub(super) fn allowed_public_hosts(&self, local_port: u16) -> Vec<String> {
        let mut hosts = Vec::with_capacity(2);
        if let Some(dns) = self.tailscale.dns_name_fast(local_port) { hosts.push(dns); }
        if let Some(host) = self.cloudflared.public_host_fast() { hosts.push(host); }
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
            if self.cloudflared.is_desired_or_active() {
                self.cloudflared.stop();
            }
            self.tailscale.start(local_port)
        } else {
            self.tailscale.set_desired_persisted(false);
            self.cloudflared.start(local_port)
        }
    }

    pub(super) fn stop(&self, local_port: u16, provider: Option<&str>, on_app_exit: bool) -> Value {
        if on_app_exit {
            // Preserve persisted `tunnelDesired` across app restarts / deploy-release.ps1
            self.tailscale.clear_intent_in_memory();
            self.tailscale.shutdown_watchdog();
            return self.cloudflared.stop();
        }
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
    use crate::bridges::mcp_server::http_transport::is_valid_mcp_host;

    fn mk_store(tag: &str) -> (std::path::PathBuf, Arc<AssistantStore>) {
        let dir = std::env::temp_dir().join(format!(
            "rust_pet_tunnel_test_{tag}_{}",
            crate::core::assistant::new_id("t")
        ));
        let _ = std::fs::create_dir_all(&dir);
        (dir.clone(), Arc::new(AssistantStore::load(&dir)))
    }

    #[test]
    fn test_tailscale_stale_cache_preserves_active_state_during_refresh() {
        let (dir, store) = mk_store("stale");
        let mgr = TailscaleFunnelManager::new(store, Arc::new(AtomicU64::new(1)), Arc::new(AtomicBool::new(false)));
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
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_tailscale_stop_clears_intent_and_active_immediately() {
        let (dir, store) = mk_store("stop");
        store.set_tunnel_desired(true);
        let mgr = TailscaleFunnelManager::new(Arc::clone(&store), Arc::new(AtomicU64::new(1)), Arc::new(AtomicBool::new(false)));
        assert!(mgr.user_desired_funnel.load(Ordering::Acquire));
        {
            let mut g = lock_mutex(&mgr.inner);
            g.last_dns_name = "mybox.tailnet.ts.net".to_string();
            g.last_funnel_active = true;
            g.consecutive_failures = 2;
        }
        mgr.reset_state_on_stop();
        assert!(!mgr.user_desired_funnel.load(Ordering::Acquire));
        assert!(!store.get_tunnel_desired());
        assert!(!lock_mutex(&mgr.inner).last_funnel_active);
        assert_eq!(lock_mutex(&mgr.inner).consecutive_failures, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_on_app_exit_preserves_tunnel_desired_while_user_stop_clears_it() {
        let (dir, store) = mk_store("persist_exit");
        store.set_tunnel_desired(true);
        store.set_last_tailscale_dns("mybox.tailnet.ts.net");
        let tunnel = PublicTunnelManager::new(Arc::clone(&store), Arc::new(AtomicU64::new(1)), Arc::new(AtomicBool::new(false)));
        assert!(tunnel.tailscale.user_desired_funnel.load(Ordering::Acquire));

        // App exit clears RAM intent only; assistant.json keeps tunnelDesired = true
        let _ = tunnel.stop(37918, None, true);
        assert!(!tunnel.tailscale.user_desired_funnel.load(Ordering::Acquire));
        assert!(store.get_tunnel_desired(), "on_app_exit must preserve tunnelDesired=true in store");
        let reloaded = AssistantStore::load(&dir);
        assert!(reloaded.get_tunnel_desired(), "on_app_exit must preserve tunnelDesired=true on disk");

        // Explicit user stop clears persisted intent
        let tunnel2 = PublicTunnelManager::new(Arc::clone(&store), Arc::new(AtomicU64::new(1)), Arc::new(AtomicBool::new(false)));
        tunnel2.tailscale.reset_state_on_stop();
        assert!(!store.get_tunnel_desired());
        let reloaded2 = AssistantStore::load(&dir);
        assert!(!reloaded2.get_tunnel_desired());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_cold_start_403_prevented_when_tunnel_desired_and_dns_persisted() {
        let (dir, store) = mk_store("cold_403");
        store.set_tunnel_desired(true);
        store.set_last_tailscale_dns("mybox.tailnet.ts.net");
        let tunnel = PublicTunnelManager::new(Arc::clone(&store), Arc::new(AtomicU64::new(1)), Arc::new(AtomicBool::new(false)));
        // cached is None on cold-start
        assert!(lock_mutex(&tunnel.tailscale.inner).cached.is_none());

        let allow = tunnel.is_any_tunnel_allowed(37918);
        let hosts = tunnel.allowed_public_hosts(37918);
        assert!(allow, "is_any_tunnel_allowed must be true on cold-start");
        assert!(
            is_valid_mcp_host("mybox.tailnet.ts.net", allow, &hosts),
            "Host validation must pass on cold-start without 403"
        );
        assert!(!is_valid_mcp_host("evil.example.com", allow, &hosts));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_warmup_restores_tunnel_desired_after_stop_restart_in_same_session() {
        let (dir, store) = mk_store("warmup_restore");
        store.set_tunnel_desired(true);
        let tunnel = PublicTunnelManager::new(Arc::clone(&store), Arc::new(AtomicU64::new(1)), Arc::new(AtomicBool::new(false)));
        assert!(tunnel.tailscale.user_desired_funnel.load(Ordering::Acquire));

        // Toggling MCP server OFF clears RAM intent via on_app_exit=true
        let _ = tunnel.stop(37918, None, true);
        assert!(!tunnel.tailscale.user_desired_funnel.load(Ordering::Acquire));
        assert!(store.get_tunnel_desired());

        // Toggling MCP server back ON calls warmup(), which must restore RAM intent from store
        tunnel.tailscale.sync_intent_from_store();
        assert!(
            tunnel.tailscale.user_desired_funnel.load(Ordering::Acquire),
            "warmup must restore user_desired_funnel from persisted store"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
