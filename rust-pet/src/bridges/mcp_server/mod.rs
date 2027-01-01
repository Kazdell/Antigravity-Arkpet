//! Secure Local Pet MCP Server (Streamable HTTP JSON-RPC 2.0) + OAuth 2.1 + Tunnel Manager.
//! - Strictly bound to `127.0.0.1:<port>` (never `0.0.0.0`).
//! - Multi-threaded worker pool so requests or CLI tunnel probes never block other requests.
//! - Host header validation, strict CORS Origin allowlist, 256 KB pre/post-gzip body cap.
//! - Full OAuth 2.1 + PKCE S256 (RFC 9728, RFC 8414, RFC 7591) + 9 safe assistant tools.

mod bridge_tools;
mod code_mode;
mod desktop_tools;
mod http_router;
mod http_transport;
mod lifecycle;
mod oauth;
mod rate_limit;
mod sse;
#[cfg(test)]
mod tests_core;
#[cfg(test)]
mod tests_stress;
mod tools;
mod tunnels;
mod workspace_tools;

pub use http_router::sessions::{
    build_session_display_name, format_relative_age, McpSessionSnapshot, McpSessionStatus,
};
#[allow(unused_imports)] // Exported for Wave B FE (tab_mcp/dive_and_logs.rs)
pub(crate) use code_mode::registry::{is_read_only_tool, tool_required_scope};
pub use lifecycle::{request_cancel_job, McpServerHandle};
use rate_limit::ToolRateLimiter;
use tools::mcp_code_mode_tools_schema;
use tunnels::PublicTunnelManager;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread::JoinHandle;

use serde_json::{json, Value};

use crate::core::assistant::{format_epoch_hm_dm, now_epoch_f64, AssistantStore};

const MCP_PROTOCOL_VERSION: &str = "2025-06-18";

pub(in crate::bridges::mcp_server) enum RequestAuth {
    Authorized(Vec<String>),
    MissingToken,
    InvalidToken,
}

pub(super) fn is_pure_loopback_request(
    peer_ip: Option<std::net::IpAddr>,
    xff: &str,
    forwarded: &str,
    cf_ip: &str,
    funnel_hdr: &str,
    relay_hdr: &str,
) -> bool {
    peer_ip.is_some_and(|ip| ip.is_loopback())
        && xff.trim().is_empty()
        && forwarded.trim().is_empty()
        && cf_ip.trim().is_empty()
        && funnel_hdr.trim().is_empty()
        && relay_hdr.trim().is_empty()
}
const OAUTH_CSRF_TTL_SEC: f64 = 600.0;
const WORKER_POOL_SIZE: usize = 48;
const MAX_CONCURRENT_READ_EXEC: usize = 24;
const MAX_CONCURRENT_WRITE_EXEC: usize = 12;

#[derive(Debug, Clone)]
pub enum McpPetCommand {
    Notify { message: String, kind: String },
    SwitchPet { pet_id: String, mode: String },
    RequestApproval {
        payload: Value,
        reply_tx: std::sync::mpsc::Sender<String>,
    },
}

pub(crate) fn lock_mutex<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------- Core Server State ----------

pub const MAX_RECENT_LOGS: usize = 64;
pub const MAX_RPC_LATENCY_SAMPLES: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct ActiveJobSnapshot {
    pub job_id: String,
    pub command_preview: String,
    pub elapsed_secs: u64,
    pub status: String,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolActivityEntry {
    pub ts: String,
    pub tool: String,
    pub target: String,
    pub verdict: String,
    #[serde(default)]
    pub duration_ms: u64,
    pub api_calls: u32,
    pub truncated_bytes: usize,
    pub status: String,
}

#[derive(Debug, Clone)]
pub(super) struct SseEventEntry {
    pub(super) seq: u64,
    pub(super) data: String,
    pub(super) target_session: Option<String>,
}

type HttpWorkerPool = Arc<
    http_transport::worker_pool::DynamicWorkerPool<(std::net::TcpStream, std::time::Instant)>,
>;

pub(super) fn monotonic_origin() -> std::time::Instant {
    std::time::Instant::now()
}

/// Metadata tracked per active MCP session for Studio Session Manager (v0.8.15).
pub(super) struct SessionMeta {
    pub(super) session_handle: u64,
    pub(super) client_label: String,
    pub(super) workspace_label: String,
    pub(super) created_at: f64,
    pub(super) last_seen: f64,
    pub(super) call_count: u64,
    pub(super) last_tool: String,
    pub(super) via_funnel: bool,
    pub(super) via_relay: bool,
    pub(super) live_sse_count: usize,
}

/// P1-07: Consolidated session security state under a single `RwLock` (replaces 4 sequential mutexes).
pub(super) struct SessionSecurityState {
    pub(super) active_sessions: HashMap<String, f64>,
    pub(super) session_epochs: HashMap<String, u64>,
    pub(super) revoked_sessions: HashMap<String, f64>,
    pub(super) session_principals: HashMap<String, String>,
    pub(super) next_session_handle: u64,
    pub(super) session_meta: HashMap<String, SessionMeta>,
}

impl SessionSecurityState {
    pub(super) fn new(
        active_sessions: HashMap<String, f64>,
        session_epochs: HashMap<String, u64>,
    ) -> Self {
        let mut next_handle = 1u64;
        let mut session_meta = HashMap::with_capacity(active_sessions.len());
        for (sid, &exp) in &active_sessions {
            let approx_ts = (exp - crate::core::assistant::MCP_SESSION_TTL_SEC).max(0.0);
            session_meta.insert(
                sid.clone(),
                SessionMeta {
                    session_handle: next_handle,
                    client_label: http_router::sessions::FALLBACK_CLIENT_LABEL.to_string(),
                    workspace_label: String::new(),
                    created_at: approx_ts,
                    last_seen: approx_ts,
                    call_count: 0,
                    last_tool: String::new(),
                    via_funnel: false,
                    via_relay: false,
                    live_sse_count: 0,
                },
            );
            next_handle = next_handle.saturating_add(1);
        }
        Self {
            active_sessions,
            session_epochs,
            revoked_sessions: HashMap::with_capacity(crate::core::assistant::MAX_REVOKED_SESSIONS),
            session_principals: HashMap::new(),
            next_session_handle: next_handle,
            session_meta,
        }
    }

    pub(super) fn ensure_meta_entry(&mut self, sid: &str, now: f64) {
        if self.session_meta.contains_key(sid) {
            return;
        }
        let handle = self.next_session_handle.max(1);
        self.next_session_handle = handle.saturating_add(1);
        self.session_meta.insert(
            sid.to_string(),
            SessionMeta {
                session_handle: handle,
                client_label: http_router::sessions::FALLBACK_CLIENT_LABEL.to_string(),
                workspace_label: String::new(),
                created_at: now,
                last_seen: now,
                call_count: 0,
                last_tool: String::new(),
                via_funnel: false,
                via_relay: false,
                live_sse_count: 0,
            },
        );
    }
}

pub(super) fn read_rwlock<T>(l: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn write_rwlock<T>(l: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(|e| e.into_inner())
}

pub(super) struct McpState {
    pub(super) store: Arc<AssistantStore>,
    pub(super) cmd_tx: mpsc::Sender<McpPetCommand>,
    pub(super) pet_status: Mutex<Value>,
    /// Compact `[{id,name,series,rarity}]` list pushed by the app; read by `list_pets` (O(1) Arc clone).
    pub(super) pet_catalog: Mutex<Arc<Value>>,
    tunnel: PublicTunnelManager,
    csrf_nonces: Mutex<HashMap<String, f64>>,
    pub(super) session_security: RwLock<SessionSecurityState>,
    auth_fail_state: Mutex<HashMap<String, (u32, f64)>>,
    register_timestamps: Mutex<VecDeque<f64>>,
    authorize_timestamps: Mutex<VecDeque<f64>>,
    token_timestamps: Mutex<VecDeque<f64>>,
    tool_rate_limiter: Mutex<ToolRateLimiter>,
    pub(super) session_inflight: Mutex<HashMap<String, usize>>,
    sse_streams: AtomicUsize,
    sse_wake_lock: Mutex<()>,
    sse_wake_cv: Condvar,
    pub(super) connectivity_signal: tunnels::net_watch::ConnectivitySignal,
    sse_events: Mutex<VecDeque<SseEventEntry>>,
    sse_event_seq: AtomicU64,
    desktop_ctl: Mutex<Option<Arc<crate::core::desktop_control::DesktopController>>>,
    access_logs: Mutex<VecDeque<String>>,
    tool_logs: Mutex<VecDeque<ToolActivityEntry>>,
    pub(crate) rpc_latency_ms: Mutex<VecDeque<u64>>,
    bound_port: AtomicU16,
    running: AtomicBool,
    pub(super) status_seq: Arc<AtomicU64>,
    pub(super) last_log_seq_bump_ms: AtomicU64,
    pub(super) call_count: AtomicU64,
    pub(super) agy_ask_inflight: AtomicUsize,
    pub(super) ws_cmd_inflight: Arc<AtomicUsize>,
    pub(super) code_exec_inflight: Arc<AtomicUsize>,
    pub(super) code_exec_write_inflight: Arc<AtomicUsize>,
    pub(super) rejected_busy_total: AtomicU64,
    pub(super) spill_store: code_mode::spill::SpillStore,
    pub(super) job_manager: Arc<workspace_tools::JobManager>,
    pub(super) approval_broker: Arc<workspace_tools::approval_broker::ApprovalBroker>,
    pub(super) cancelled_requests: Mutex<VecDeque<String>>,
    pub(super) ws_search_inflight: AtomicUsize,
    pub(super) last_tool_name: Mutex<String>,
    pub(super) last_call_at: Mutex<f64>,
    pub(super) last_activity_secs: AtomicU64,
    pub(super) started_at: std::time::Instant,
    pub(super) last_activity_mono_secs: AtomicU64,
    pub(super) last_public_probe_ok: Arc<AtomicBool>,
    pub(super) last_public_probe_ms: AtomicU64,
    pub(super) consecutive_public_fails: AtomicU32,
    pub(super) last_public_probe_error: Mutex<String>,
    pub(super) last_public_probe_ip: Mutex<String>,
    pub(super) fast_probe_gen: AtomicU64,
    pub(super) req_id_seq: AtomicU64,
    pub(super) structured_logs: Mutex<VecDeque<http_transport::StructuredRequestLog>>,
    pub(super) trace_ring: Mutex<http_transport::TraceRing>,
    pub(super) last_self_test: Mutex<String>,
    pub(super) self_test_inflight: AtomicBool,
    bound_addr: Mutex<Option<std::net::SocketAddr>>,
    worker_pool: Mutex<Option<HttpWorkerPool>>,
    acceptor_thread: Mutex<Option<JoinHandle<()>>>,
    stop_flag: AtomicBool,
    threads: Mutex<Vec<JoinHandle<()>>>,
}


pub(super) fn should_bump_log_seq(last_ms: u64, now_ms: u64, min_interval_ms: u64) -> bool {
    last_ms == 0 || now_ms.saturating_sub(last_ms) >= min_interval_ms
}

pub(super) fn normalize_activity_status(verdict: &str) -> &'static str {
    match verdict.trim().to_ascii_lowercase().as_str() {
        "ok" | "allowed" | "auto" | "approved" => "ok",
        "approval_required" => "approval_required",
        "denied" | "blocked" => "denied",
        "rate_limited" => "rate_limited",
        "timeout" | "timed_out" => "timeout",
        "exit_nonzero" | "non_zero" => "exit_nonzero",
        _ => "error",
    }
}


fn strip_verbatim_prefix(raw: &str) -> std::borrow::Cow<'_, str> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        if rest.len() >= 4 && rest.as_bytes()[..4].eq_ignore_ascii_case(b"UNC\\") {
            std::borrow::Cow::Owned(format!(r"\\{}", &rest[4..]))
        } else {
            std::borrow::Cow::Borrowed(rest)
        }
    } else {
        std::borrow::Cow::Borrowed(trimmed)
    }
}



impl McpState {
    pub(super) fn mark_request_cancelled(&self, req_id: &str) {
        let id = req_id.trim();
        if id.is_empty() { return; }
        let mut g = lock_mutex(&self.cancelled_requests);
        if g.len() >= 128 { g.pop_front(); }
        g.push_back(id.to_string());
    }

    pub(super) fn is_request_cancelled(&self, req_id: &str) -> bool {
        let id = req_id.trim();
        !id.is_empty() && lock_mutex(&self.cancelled_requests).iter().any(|x| x == id)
    }

    pub(super) fn bump_status_seq(&self) {
        self.status_seq.fetch_add(1, Ordering::Relaxed);
    }

    /// Throttle UI `status_seq` bumps for high-frequency access/tool logs (250ms window)
    /// so benchmark bursts or swarm traffic never cause a Studio repaint storm / tab freeze.
    pub(super) fn bump_status_seq_throttled(&self) {
        const MIN_LOG_BUMP_INTERVAL_MS: u64 = 250;
        let now_ms = self.started_at.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let prev = self.last_log_seq_bump_ms.load(Ordering::Relaxed);
        if should_bump_log_seq(prev, now_ms, MIN_LOG_BUMP_INTERVAL_MS)
            && self
                .last_log_seq_bump_ms
                .compare_exchange(prev, now_ms.max(1), Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        {
            self.bump_status_seq();
        }
    }

    pub(super) fn record_structured_log(&self, entry: http_transport::StructuredRequestLog) {
        let mut g = lock_mutex(&self.structured_logs);
        http_transport::push_structured_log(&mut g, entry);
    }

    pub(super) fn structured_logs_snapshot(&self) -> Vec<http_transport::StructuredRequestLog> {
        lock_mutex(&self.structured_logs).iter().cloned().collect()
    }

    pub(super) fn record_trace_span(&self, span: http_transport::RequestTraceSpan) {
        lock_mutex(&self.trace_ring).push(span);
    }

    pub(super) fn trace_summary_json(&self) -> Value {
        lock_mutex(&self.trace_ring).summary_json()
    }

    pub(super) fn trace_health_metrics(&self) -> (u32, u64) {
        let g = lock_mutex(&self.trace_ring);
        (g.last_req_us(), g.eof_drops())
    }

    pub(super) fn worker_pool_stats(&self) -> Option<http_transport::worker_pool::WorkerPoolStats> {
        lock_mutex(&self.worker_pool).as_ref().map(|p| p.stats())
    }

    pub(super) fn recent_structured_logs(&self, max_n: usize) -> Vec<http_transport::StructuredRequestLog> {
        let g = lock_mutex(&self.structured_logs);
        let skip = g.len().saturating_sub(max_n);
        g.iter().skip(skip).cloned().collect()
    }

    pub(super) fn wake_keep_warm(&self) {
        self.connectivity_signal.wake_only();
    }

    pub(super) fn note_mcp_activity(&self) {
        let now = now_epoch_f64().max(0.0) as u64;
        self.last_activity_secs.store(now, Ordering::Release);
        let mono = self.started_at.elapsed().as_secs().saturating_add(1);
        self.last_activity_mono_secs.store(mono, Ordering::Release);
    }

    pub(super) fn warm_remaining_secs(&self) -> u64 {
        let now_mono = self.started_at.elapsed().as_secs().saturating_add(1);
        let last_mono = self.last_activity_mono_secs.load(Ordering::Acquire);
        let window_secs = self.store.warm_window_mins().saturating_mul(60);
        tunnels::keep_warm::warm_remaining_secs(last_mono, now_mono, window_secs)
    }

    #[cfg(test)]
    pub(super) fn record_access_log(&self, method: &str, raw_url: &str, status: u16) {
        self.record_access_log_with_ms(method, raw_url, status, None);
    }

    pub(super) fn record_access_log_with_ms(
        &self,
        method: &str,
        raw_url: &str,
        status: u16,
        duration_ms: Option<u64>,
    ) {
        const SENSITIVE_KEYS: &[&str] = &[
            "key",
            "code",
            "token",
            "client_secret",
            "access_token",
            "refresh_token",
            "code_verifier",
            "passcode",
        ];
        let (url_part, host_suffix) = match raw_url.find(" [Host:") {
            Some(idx) => (&raw_url[..idx], &raw_url[idx..]),
            None => (raw_url, ""),
        };
        let masked_url = match url_part.split_once('?') {
            Some((path, qs)) => {
                let masked_qs: Vec<String> = qs
                    .split('&')
                    .map(|part| match part.split_once('=') {
                        Some((k, _))
                            if SENSITIVE_KEYS.iter().any(|s| k.eq_ignore_ascii_case(s)) =>
                        {
                            format!("{k}=***")
                        }
                        _ => part.to_string(),
                    })
                    .collect();
                format!("{}?{}", path, masked_qs.join("&"))
            }
            None => url_part.to_string(),
        };
        let masked = format!("{masked_url}{host_suffix}");
        let ts = format_epoch_hm_dm(now_epoch_f64());
        let line = match duration_ms {
            Some(ms) => format!("[{}] {} {} -> {} ({}ms)", ts, method, masked, status, ms),
            None => format!("[{}] {} {} -> {}", ts, method, masked, status),
        };
        let mut g = lock_mutex(&self.access_logs);
        if g.len() >= 40 {
            g.pop_front();
        }
        g.push_back(line);
        self.bump_status_seq_throttled();
    }

    pub(crate) fn record_rpc_latency_ms(&self, ms: u64) {
        let mut q = lock_mutex(&self.rpc_latency_ms);
        if q.len() >= MAX_RPC_LATENCY_SAMPLES {
            q.pop_front();
        }
        q.push_back(ms);
    }

    pub(crate) fn recent_rpc_latencies_ms(&self) -> Vec<u64> {
        lock_mutex(&self.rpc_latency_ms).iter().copied().collect()
    }

    pub(super) fn record_tool_log(&self, tool: &str, target: &str, verdict: &str) {
        self.record_tool_activity(tool, target, verdict, 0, 1, 0);
    }

    pub(super) fn record_tool_activity(
        &self,
        tool: &str,
        target: &str,
        verdict: &str,
        duration_ms: u64,
        api_calls: u32,
        truncated_bytes: usize,
    ) {
        let ts = format_epoch_hm_dm(now_epoch_f64());
        let clean_target = strip_verbatim_prefix(target);
        let truncated_target = if let Some((idx, _)) = clean_target.char_indices().nth(64) {
            let cut = clean_target
                .char_indices()
                .nth(61)
                .map(|(i, _)| i)
                .unwrap_or(idx);
            format!("{}...", &clean_target[..cut])
        } else {
            clean_target.to_string()
        };
        let entry = ToolActivityEntry {
            ts,
            tool: tool.to_string(),
            target: truncated_target,
            verdict: verdict.to_string(),
            duration_ms,
            api_calls,
            truncated_bytes,
            status: normalize_activity_status(verdict).to_string(),
        };
        let mut g = lock_mutex(&self.tool_logs);
        while g.len() >= MAX_RECENT_LOGS {
            g.pop_front();
        }
        g.push_back(entry);
        self.bump_status_seq_throttled();
    }

    /// Queue a JSON-RPC notification for all connected SSE streams (cap 64) and wake them.
    pub(super) fn push_sse_event(&self, event_name: &str, payload: Value) {
        self.push_sse_event_targeted(event_name, payload, None);
    }

    /// Queue a JSON-RPC notification optionally scoped to a single `Mcp-Session-Id`.
    pub(super) fn push_sse_event_targeted(
        &self,
        event_name: &str,
        payload: Value,
        target_session: Option<&str>,
    ) {
        let frame = json!({ "jsonrpc": "2.0", "method": event_name, "params": payload });
        let target = target_session
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        {
            let mut q = lock_mutex(&self.sse_events);
            let seq = self.sse_event_seq.fetch_add(1, Ordering::AcqRel) + 1;
            while q.len() >= 64 {
                q.pop_front();
            }
            q.push_back(SseEventEntry {
                seq,
                data: frame.to_string(),
                target_session: target,
            });
        }
        let _g = lock_mutex(&self.sse_wake_lock);
        self.sse_wake_cv.notify_all();
    }

    pub(super) fn allowed_public_hosts(&self, port: u16) -> Vec<String> {
        self.tunnel.allowed_public_hosts(port)
    }

    pub(super) fn active_relay_device_id(&self) -> Option<String> {
        self.tunnel.active_relay_device_id()
    }

    pub(super) fn desktop_ctrl(&self) -> Option<Arc<crate::core::desktop_control::DesktopController>> {
        lock_mutex(&self.desktop_ctl).clone()
    }

}

pub(super) const SESSION_DISK_REFRESH_THROTTLE_SECS: f64 = 300.0;

/// Atomically verifies `sid` is still active (`*exp > now`), evicts it if expired,
/// and bumps `*exp` + persists to disk ONLY when `new_exp - *exp > 300s`.
/// Never resurrects a session that was deleted via `DELETE /mcp`.
pub(super) fn touch_session_if_active_at(state: &McpState, sid: &str, now: f64) -> bool {
    let new_exp = now + crate::core::assistant::MCP_SESSION_TTL_SEC;
    let (alive, should_persist) = {
        let mut sec_guard = write_rwlock(&state.session_security);
        let sec = &mut *sec_guard;
        match sec.active_sessions.get_mut(sid) {
            None => (false, false),
            Some(exp) if *exp <= now => {
                sec.active_sessions.remove(sid);
                sec.session_epochs.remove(sid);
                sec.session_principals.remove(sid);
                sec.session_meta.remove(sid);
                (false, false)
            }
            Some(exp) => {
                let persist = if new_exp - *exp > SESSION_DISK_REFRESH_THROTTLE_SECS {
                    *exp = new_exp;
                    true
                } else {
                    false
                };
                if let Some(meta) = sec.session_meta.get_mut(sid) {
                    meta.last_seen = meta.last_seen.max(now);
                }
                (true, persist)
            }
        }
    };
    if should_persist {
        state.store.record_mcp_session(sid);
    }
    alive
}

pub(super) fn touch_session_if_active(state: &McpState, sid: &str) -> bool {
    touch_session_if_active_at(state, sid, now_epoch_f64())
}

// ---------- Public Handle ----------
