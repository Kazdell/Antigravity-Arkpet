//! Cloudflare Quick Tunnel Manager with `generation` + `Condvar` auto-reconnect.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::watchdog::{find_cloudflared_exe, mcp_url_for_origin, new_silent_command};
use super::super::http_transport::{extract_hostname, is_valid_cf_host};
use super::super::lock_mutex;

const CF_RECONNECT_BACKOFFS: [Duration; 5] = [
    Duration::from_secs(3),
    Duration::from_secs(10),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
];

pub(super) fn cf_reconnect_backoff_for_attempt(attempt: usize) -> Duration {
    CF_RECONNECT_BACKOFFS
        .get(attempt)
        .copied()
        .unwrap_or(Duration::from_secs(120))
}

fn with_ok_true(mut st: Value) -> Value {
    if let Some(obj) = st.as_object_mut() {
        obj.insert("ok".into(), Value::Bool(true));
    }
    st
}

struct CloudflaredInner {
    child: Option<Child>,
    child_job: Option<crate::platform::sys::ChildJobGuard>,
    public_origin: String,
    state: String,
    error: String,
    reconnect_attempt: usize,
    cached_exe: Option<String>,
    exe_checked_at: Option<Instant>,
}

pub(super) struct CloudflaredTunnelManager {
    inner: Arc<Mutex<CloudflaredInner>>,
    status_seq: Arc<AtomicU64>,
    user_desired_cf: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    wake_lock: Arc<Mutex<()>>,
    wake_cv: Arc<Condvar>,
}

/// Sleeps for `delay` on `wake_cv`, returning `false` immediately if `user_desired_cf` turns
/// `false` or `generation` changes (e.g. due to `stop()` or a newer `start()`).
pub(super) fn wait_reconnect_backoff(
    user_desired_cf: &AtomicBool,
    generation: &AtomicU64,
    expected_gen: u64,
    wake_lock: &Mutex<()>,
    wake_cv: &Condvar,
    delay: Duration,
) -> bool {
    wait_reconnect_backoff_inner(user_desired_cf, generation, expected_gen, wake_lock, wake_cv, delay, None)
}

fn wait_reconnect_backoff_inner(
    user_desired_cf: &AtomicBool,
    generation: &AtomicU64,
    expected_gen: u64,
    wake_lock: &Mutex<()>,
    wake_cv: &Condvar,
    delay: Duration,
    entered_tx: Option<std::sync::mpsc::Sender<()>>,
) -> bool {
    let deadline = Instant::now() + delay;
    let mut guard = lock_mutex(wake_lock);
    if let Some(tx) = entered_tx {
        let _ = tx.send(());
    }
    loop {
        if !user_desired_cf.load(Ordering::Acquire)
            || generation.load(Ordering::Acquire) != expected_gen
        {
            return false;
        }
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            return true;
        };
        let (g, res) = wake_cv.wait_timeout(guard, rem).unwrap_or_else(|e| e.into_inner());
        guard = g;
        if res.timed_out() {
            return user_desired_cf.load(Ordering::Acquire)
                && generation.load(Ordering::Acquire) == expected_gen;
        }
    }
}

impl CloudflaredTunnelManager {
    pub(super) fn new(status_seq: Arc<AtomicU64>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(CloudflaredInner {
                child: None,
                child_job: None,
                public_origin: String::new(),
                state: "stopped".to_string(),
                error: String::new(),
                reconnect_attempt: 0,
                cached_exe: None,
                exe_checked_at: None,
            })),
            status_seq,
            user_desired_cf: Arc::new(AtomicBool::new(false)),
            generation: Arc::new(AtomicU64::new(0)),
            wake_lock: Arc::new(Mutex::new(())),
            wake_cv: Arc::new(Condvar::new()),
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

    pub(super) fn is_desired_or_active(&self) -> bool {
        self.user_desired_cf.load(Ordering::Acquire) || self.is_active_fast()
    }

    pub(super) fn is_active_fast(&self) -> bool {
        let mut g = lock_mutex(&self.inner);
        let alive = Self::is_child_alive(&mut g.child);
        if !alive && (g.state == "starting" || g.state == "running") {
            g.state = "stopped".to_string();
            g.public_origin.clear();
        }
        alive && (g.state == "starting" || g.state == "running")
    }

    pub(super) fn public_host_fast(&self) -> Option<String> {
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

    pub(super) fn status(&self) -> Value {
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
            "reconnecting": g.state == "reconnecting",
            "reconnectAttempt": g.reconnect_attempt,
            "maxReconnectAttempts": CF_RECONNECT_BACKOFFS.len(),
            "publicOrigin": origin, "mcpUrl": mcp_url_for_origin(&origin), "error": g.error,
        })
    }

    fn read_pipe_for_origin<R: std::io::Read>(
        pipe: R,
        inner: &Arc<Mutex<CloudflaredInner>>,
        status_seq: &AtomicU64,
        generation: &AtomicU64,
        my_gen: u64,
        mut recent: Option<&mut VecDeque<String>>,
    ) -> bool {
        let mut assigned = false;
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            if generation.load(Ordering::Acquire) != my_gen {
                break;
            }
            if let Some(buf) = recent.as_deref_mut() {
                let trimmed = line.trim().to_string();
                if !trimmed.is_empty() {
                    if buf.len() == 8 {
                        buf.pop_front();
                    }
                    buf.push_back(trimmed);
                }
            }
            if let Some(origin) = extract_trycloudflare_url(&line) {
                let mut g = lock_mutex(inner);
                if generation.load(Ordering::Acquire) != my_gen {
                    break;
                }
                g.public_origin = origin;
                g.state = "running".to_string();
                g.error.clear();
                g.reconnect_attempt = 0;
                status_seq.fetch_add(1, Ordering::Relaxed);
                assigned = true;
            }
        }
        assigned
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_watcher(
        inner: Arc<Mutex<CloudflaredInner>>,
        status_seq: Arc<AtomicU64>,
        user_desired_cf: Arc<AtomicBool>,
        generation: Arc<AtomicU64>,
        wake_lock: Arc<Mutex<()>>,
        wake_cv: Arc<Condvar>,
        exe: String,
        local_port: u16,
        my_gen: u64,
        attempt: usize,
        mut child: Child,
    ) -> Child {
        let (stderr, stdout) = (child.stderr.take(), child.stdout.take());
        thread::Builder::new()
            .name("CloudflaredWatch".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let started_at = Instant::now();
                let mut recent: VecDeque<String> = VecDeque::with_capacity(8);
                let stdout_handle = stdout.and_then(|p| {
                    let inner_s = Arc::clone(&inner);
                    let seq_s = Arc::clone(&status_seq);
                    let gen_s = Arc::clone(&generation);
                    thread::Builder::new()
                        .name("CloudflaredStdout".into())
                        .stack_size(256 * 1024)
                        .spawn(move || Self::read_pipe_for_origin(p, &inner_s, &seq_s, &gen_s, my_gen, None))
                        .ok()
                });
                let mut got_url = false;
                if let Some(p) = stderr {
                    got_url |= Self::read_pipe_for_origin(
                        p,
                        &inner,
                        &status_seq,
                        &generation,
                        my_gen,
                        Some(&mut recent),
                    );
                }
                if let Some(h) = stdout_handle {
                    got_url |= h.join().unwrap_or(false);
                }
                {
                    let mut g = lock_mutex(&inner);
                    if generation.load(Ordering::Acquire) != my_gen {
                        return;
                    }
                    if g.state == "starting" {
                        g.state = "error".to_string();
                        let err_msg = recent
                            .back()
                            .map(|s| {
                                let preview: String = s.chars().take(180).collect();
                                format!("Tunnel exited early: {preview}")
                            })
                            .unwrap_or_else(|| "Tunnel exited before URL was assigned".to_string());
                        crate::core::record_diagnostic("tunnel", &format!("cloudflared: {err_msg}"));
                        g.error = err_msg;
                    } else if g.state == "running" {
                        g.state = "stopped".to_string();
                    }
                    g.child_job = None;
                    g.public_origin.clear();
                    status_seq.fetch_add(1, Ordering::Relaxed);
                }

                // M13: Capped infinite backoff (3s -> 10s -> 30s -> 60s -> 120s cap) while user_desired_cf == true.
                let next_attempt = if got_url && started_at.elapsed() >= Duration::from_secs(60) {
                    0
                } else {
                    attempt
                };
                if !user_desired_cf.load(Ordering::Acquire)
                    || generation.load(Ordering::Acquire) != my_gen
                {
                    return;
                }
                let delay = cf_reconnect_backoff_for_attempt(next_attempt);
                {
                    let mut g = lock_mutex(&inner);
                    if generation.load(Ordering::Acquire) != my_gen {
                        return;
                    }
                    g.state = "reconnecting".to_string();
                    g.reconnect_attempt = next_attempt.saturating_add(1);
                    status_seq.fetch_add(1, Ordering::Relaxed);
                }
                crate::core::record_diagnostic(
                    "tunnel",
                    &format!(
                        "cloudflared exited unexpectedly; auto-restarting in {}s (attempt {})",
                        delay.as_secs(),
                        next_attempt.saturating_add(1)
                    ),
                );
                if !wait_reconnect_backoff(
                    &user_desired_cf,
                    &generation,
                    my_gen,
                    &wake_lock,
                    &wake_cv,
                    delay,
                ) {
                    return;
                }
                let mut g = lock_mutex(&inner);
                if !user_desired_cf.load(Ordering::Acquire)
                    || generation.load(Ordering::Acquire) != my_gen
                    || Self::is_child_alive(&mut g.child)
                {
                    return;
                }
                g.public_origin.clear();
                g.error.clear();
                g.state = "starting".to_string();
                let url_arg = format!("http://127.0.0.1:{}", local_port);
                match new_silent_command(&exe)
                    .args(["tunnel", "--url", &url_arg, "--retries", "8", "--no-autoupdate"])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                {
                    Ok(new_child) => {
                        g.child_job = crate::platform::sys::attach_child_kill_on_close(&new_child);
                        g.child = Some(Self::spawn_watcher(
                            Arc::clone(&inner),
                            Arc::clone(&status_seq),
                            Arc::clone(&user_desired_cf),
                            Arc::clone(&generation),
                            Arc::clone(&wake_lock),
                            Arc::clone(&wake_cv),
                            exe,
                            local_port,
                            my_gen,
                            next_attempt + 1,
                            new_child,
                        ));
                        status_seq.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(e) => {
                        g.state = "error".to_string();
                        g.error = e.to_string();
                        g.child = None;
                        g.child_job = None;
                        crate::core::record_diagnostic(
                            "tunnel",
                            &format!("cloudflared auto-restart spawn failed: {e}"),
                        );
                        status_seq.fetch_add(1, Ordering::Relaxed);
                    }
                }
            })
            .ok();
        child
    }

    pub(super) fn start(&self, local_port: u16) -> Value {
        let Some(exe) = find_cloudflared_exe() else {
            return json!({ "ok": false, "error": "cloudflared.exe not installed" });
        };
        {
            let mut g = lock_mutex(&self.inner);
            if Self::is_child_alive(&mut g.child) {
                drop(g);
                return with_ok_true(self.status());
            }
            self.user_desired_cf.store(true, Ordering::SeqCst);
            let my_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
            {
                let _wg = lock_mutex(&self.wake_lock);
                self.wake_cv.notify_all();
            }
            g.public_origin.clear();
            g.error.clear();
            g.reconnect_attempt = 0;
            g.state = "starting".to_string();
            let url_arg = format!("http://127.0.0.1:{}", local_port);
            match new_silent_command(&exe)
                .args(["tunnel", "--url", &url_arg, "--retries", "8", "--no-autoupdate"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
            {
                Ok(child) => {
                    g.child_job = crate::platform::sys::attach_child_kill_on_close(&child);
                    g.child = Some(Self::spawn_watcher(
                        Arc::clone(&self.inner),
                        Arc::clone(&self.status_seq),
                        Arc::clone(&self.user_desired_cf),
                        Arc::clone(&self.generation),
                        Arc::clone(&self.wake_lock),
                        Arc::clone(&self.wake_cv),
                        exe,
                        local_port,
                        my_gen,
                        0,
                        child,
                    ));
                    self.status_seq.fetch_add(1, Ordering::Relaxed);
                }
                Err(e) => {
                    self.user_desired_cf.store(false, Ordering::SeqCst);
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

    pub(super) fn stop(&self) -> Value {
        self.user_desired_cf.store(false, Ordering::SeqCst);
        self.generation.fetch_add(1, Ordering::SeqCst);
        {
            let _wg = lock_mutex(&self.wake_lock);
            self.wake_cv.notify_all();
        }
        let (child, _job) = {
            let mut g = lock_mutex(&self.inner);
            g.public_origin.clear();
            g.state = "stopped".to_string();
            g.error.clear();
            g.reconnect_attempt = 0;
            (g.child.take(), g.child_job.take())
        };
        if let Some(mut c) = child {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.status_seq.fetch_add(1, Ordering::Relaxed);
        with_ok_true(self.status())
    }
}

pub(super) fn extract_trycloudflare_url(line: &str) -> Option<String> {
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
    fn test_cloudflared_stop_aborts_backoff_under_50ms_and_prevents_respawn() {
        let mgr = CloudflaredTunnelManager::new(Arc::new(AtomicU64::new(1)));
        mgr.user_desired_cf.store(true, Ordering::SeqCst);
        let my_gen = mgr.generation.fetch_add(1, Ordering::SeqCst) + 1;
        // During backoff sleep (no live child yet), is_desired_or_active must be true so switching
        // providers to Tailscale always stops the pending reconnect watcher.
        assert!(mgr.is_desired_or_active());

        let desired = Arc::clone(&mgr.user_desired_cf);
        let gen_arc = Arc::clone(&mgr.generation);
        let wlock = Arc::clone(&mgr.wake_lock);
        let wcv = Arc::clone(&mgr.wake_cv);

        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let waiter = thread::spawn(move || {
            wait_reconnect_backoff_inner(
                &desired,
                &gen_arc,
                my_gen,
                &wlock,
                &wcv,
                Duration::from_secs(30),
                Some(entered_tx),
            )
        });

        entered_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("waiter did not enter backoff wait");
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let _ = mgr.stop();
            let _ = done_tx.send(waiter.join().unwrap());
        });
        let should_respawn = done_rx
            .recv_timeout(Duration::from_millis(50))
            .expect("stop() took >= 50ms to interrupt backoff");
        assert!(!should_respawn, "stop() must prevent respawn after generation bump");
    }

    #[test]
    fn test_cloudflared_status_preserves_reconnecting_state_without_live_child() {
        let mgr = CloudflaredTunnelManager::new(Arc::new(AtomicU64::new(1)));
        {
            let mut g = lock_mutex(&mgr.inner);
            g.state = "reconnecting".to_string();
            g.reconnect_attempt = 2;
        }
        let st = mgr.status();
        assert_eq!(st["state"], "reconnecting");
        assert_eq!(st["reconnecting"], true);
        assert_eq!(st["reconnectAttempt"], 2);
        assert_eq!(st["maxReconnectAttempts"], CF_RECONNECT_BACKOFFS.len());

        let _ = mgr.stop();
        let st2 = mgr.status();
        assert_eq!(st2["state"], "stopped");
        assert_eq!(st2["reconnecting"], false);
        assert_eq!(st2["reconnectAttempt"], 0);
    }

    #[test]
    fn test_m13_cf_reconnect_backoff_ramps_and_caps_at_120s_indefinitely() {
        assert_eq!(cf_reconnect_backoff_for_attempt(0), Duration::from_secs(3));
        assert_eq!(cf_reconnect_backoff_for_attempt(1), Duration::from_secs(10));
        assert_eq!(cf_reconnect_backoff_for_attempt(2), Duration::from_secs(30));
        assert_eq!(cf_reconnect_backoff_for_attempt(3), Duration::from_secs(60));
        assert_eq!(cf_reconnect_backoff_for_attempt(4), Duration::from_secs(120));
        assert_eq!(cf_reconnect_backoff_for_attempt(5), Duration::from_secs(120));
        assert_eq!(cf_reconnect_backoff_for_attempt(100), Duration::from_secs(120));
    }
}
