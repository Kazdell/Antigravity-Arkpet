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

pub use lifecycle::{active_jobs, request_cancel_job, McpServerHandle};
use http_transport::{parse_query_params, HttpRequest};
use rate_limit::ToolRateLimiter;
use tools::mcp_code_mode_tools_schema;
use tunnels::PublicTunnelManager;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use serde_json::{json, Value};

#[cfg(test)]
use crate::core::assistant::DEFAULT_MCP_PORT;
use crate::core::assistant::{format_epoch_hm_dm, now_epoch_f64, random_urlsafe_token, AssistantStore};

const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
const OAUTH_CSRF_TTL_SEC: f64 = 600.0;
const WORKER_POOL_SIZE: usize = 48;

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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveJobSnapshot {
    pub job_id: String,
    pub command_preview: String,
    pub elapsed_secs: u64,
    pub status: String,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolActivityEntry {
    pub ts: String,
    pub tool: String,
    pub target: String,
    pub verdict: String,
    pub duration_ms: u64,
    pub api_calls: u32,
    pub truncated_bytes: usize,
    pub status: String,
}

pub(super) struct McpState {
    pub(super) store: Arc<AssistantStore>,
    pub(super) cmd_tx: mpsc::Sender<McpPetCommand>,
    pub(super) pet_status: Mutex<Value>,
    /// Compact `[{id,name,series,rarity}]` list pushed by the app; read by `list_pets`.
    pub(super) pet_catalog: Mutex<Value>,
    tunnel: PublicTunnelManager,
    csrf_nonces: Mutex<HashMap<String, f64>>,
    active_sessions: Mutex<HashMap<String, f64>>,
    auth_fail_state: Mutex<(u32, f64)>,
    register_timestamps: Mutex<VecDeque<f64>>,
    authorize_timestamps: Mutex<VecDeque<f64>>,
    token_timestamps: Mutex<VecDeque<f64>>,
    tool_rate_limiter: Mutex<ToolRateLimiter>,
    sse_streams: AtomicUsize,
    sse_wake_lock: Mutex<()>,
    sse_wake_cv: Condvar,
    sse_events: Mutex<VecDeque<(u64, String)>>,
    sse_event_seq: AtomicU64,
    desktop_ctl: Mutex<Option<Arc<crate::core::desktop_control::DesktopController>>>,
    access_logs: Mutex<VecDeque<String>>,
    tool_logs: Mutex<VecDeque<ToolActivityEntry>>,
    bound_port: AtomicU16,
    running: AtomicBool,
    pub(super) status_seq: Arc<AtomicU64>,
    pub(super) call_count: AtomicU64,
    pub(super) agy_ask_inflight: AtomicUsize,
    pub(super) ws_cmd_inflight: Arc<AtomicUsize>,
    pub(super) code_exec_inflight: Arc<AtomicUsize>,
    pub(super) job_manager: Arc<workspace_tools::JobManager>,
    pub(super) ws_search_inflight: AtomicUsize,
    pub(super) last_tool_name: Mutex<String>,
    pub(super) last_call_at: Mutex<f64>,
    bound_addr: Mutex<Option<std::net::SocketAddr>>,
    acceptor_thread: Mutex<Option<JoinHandle<()>>>,
    stop_flag: AtomicBool,
    threads: Mutex<Vec<JoinHandle<()>>>,
}


fn normalize_activity_status(verdict: &str) -> &'static str {
    match verdict.trim().to_ascii_lowercase().as_str() {
        "ok" | "allowed" => "ok",
        "approval_required" => "approval_required",
        "denied" | "blocked" => "denied",
        _ => "error",
    }
}

impl McpState {
    pub(super) fn issue_csrf(&self) -> String {
        let now = now_epoch_f64();
        let nonce = random_urlsafe_token(20);
        let mut g = lock_mutex(&self.csrf_nonces);
        g.retain(|_, exp| *exp > now);
        g.insert(nonce.clone(), now + OAUTH_CSRF_TTL_SEC);
        nonce
    }

    pub(super) fn consume_csrf(&self, nonce: &str) -> bool {
        let now = now_epoch_f64();
        lock_mutex(&self.csrf_nonces).remove(nonce.trim()).is_some_and(|exp| exp > now)
    }

    pub(super) fn extract_query_key(query_str: &str) -> Option<String> {
        if query_str.is_empty() {
            return None;
        }
        parse_query_params(query_str)
            .remove("key")
            .filter(|k| !k.trim().is_empty())
    }

    pub(super) fn bump_status_seq(&self) {
        self.status_seq.fetch_add(1, Ordering::Relaxed);
    }

    fn verify_request_token(&self, req: &HttpRequest, query_str: &str) -> Option<Vec<String>> {
        let mut cand = String::new();
        for (k, v) in req.headers() {
            if k.eq_ignore_ascii_case("Authorization") {
                let val = v.trim();
                if val.len() > 7 && val[..7].eq_ignore_ascii_case("bearer ") {
                    cand = val[7..].trim().to_string();
                    break;
                }
            } else if k.eq_ignore_ascii_case("X-API-Key") && cand.is_empty() {
                cand = v.trim().to_string();
            }
        }
        if !cand.is_empty() {
            if let Some(scopes) = self.store.verify_bearer_token(&cand) {
                return Some(scopes);
            }
        }
        if let Some(k) = Self::extract_query_key(query_str) {
            if self.store.verify_url_key(&k) {
                return Some(vec!["pet:read".into(), "pet:write".into()]);
            }
        }
        None
    }

    pub(super) fn record_access_log(&self, method: &str, raw_url: &str, status: u16) {
        let masked = match raw_url.split_once('?') {
            Some((path, qs)) => {
                let masked_qs: Vec<String> = qs
                    .split('&')
                    .map(|part| {
                        if part.starts_with("key=") {
                            "key=***".to_string()
                        } else {
                            part.to_string()
                        }
                    })
                    .collect();
                format!("{}?{}", path, masked_qs.join("&"))
            }
            None => raw_url.to_string(),
        };
        let ts = format_epoch_hm_dm(now_epoch_f64());
        let line = format!("[{}] {} {} -> {}", ts, method, masked, status);
        let mut g = lock_mutex(&self.access_logs);
        if g.len() >= 40 {
            g.pop_front();
        }
        g.push_back(line);
        self.bump_status_seq();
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
        let clean_target = target.trim();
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
        self.bump_status_seq();
    }

    /// Queue a JSON-RPC notification for all connected SSE streams (cap 64) and wake them.
    pub(super) fn push_sse_event(&self, event_name: &str, payload: Value) {
        let frame = json!({ "jsonrpc": "2.0", "method": event_name, "params": payload });
        let seq = self.sse_event_seq.fetch_add(1, Ordering::AcqRel) + 1;
        {
            let mut q = lock_mutex(&self.sse_events);
            while q.len() >= 64 {
                q.pop_front();
            }
            q.push_back((seq, frame.to_string()));
        }
        let _g = lock_mutex(&self.sse_wake_lock);
        self.sse_wake_cv.notify_all();
    }

    pub(super) fn allowed_public_hosts(&self, port: u16) -> Vec<String> {
        self.tunnel.allowed_public_hosts(port)
    }

    pub(super) fn desktop_ctrl(&self) -> Option<Arc<crate::core::desktop_control::DesktopController>> {
        lock_mutex(&self.desktop_ctl).clone()
    }

    #[cfg(test)]
    pub(super) fn new_for_test(store: Arc<AssistantStore>, cmd_tx: mpsc::Sender<McpPetCommand>) -> Self {
        let status_seq = Arc::new(AtomicU64::new(1));
        Self {
            tunnel: PublicTunnelManager::new(Arc::clone(&store), Arc::clone(&status_seq)),
            store,
            cmd_tx,
            pet_status: Mutex::new(json!({ "petId": "amiya" })),
            pet_catalog: Mutex::new(json!([])),
            csrf_nonces: Mutex::new(HashMap::new()),
            active_sessions: Mutex::new(HashMap::new()),
            auth_fail_state: Mutex::new((0, 0.0)),
            register_timestamps: Mutex::new(VecDeque::new()),
            authorize_timestamps: Mutex::new(VecDeque::new()),
            token_timestamps: Mutex::new(VecDeque::new()),
            tool_rate_limiter: Mutex::new(ToolRateLimiter::default()),
            sse_streams: AtomicUsize::new(0),
            sse_wake_lock: Mutex::new(()),
            sse_wake_cv: Condvar::new(),
            sse_events: Mutex::new(VecDeque::new()),
            sse_event_seq: AtomicU64::new(0),
            desktop_ctl: Mutex::new(None),
            access_logs: Mutex::new(VecDeque::with_capacity(40)),
            tool_logs: Mutex::new(VecDeque::with_capacity(40)),
            bound_port: AtomicU16::new(DEFAULT_MCP_PORT),
            running: AtomicBool::new(false),
            status_seq,
            call_count: AtomicU64::new(0),
            agy_ask_inflight: AtomicUsize::new(0),
            ws_cmd_inflight: Arc::new(AtomicUsize::new(0)),
            code_exec_inflight: Arc::new(AtomicUsize::new(0)),
            ws_search_inflight: AtomicUsize::new(0),
            job_manager: Arc::new(workspace_tools::JobManager::new()),
            last_tool_name: Mutex::new(String::new()),
            last_call_at: Mutex::new(0.0),
            bound_addr: Mutex::new(None),
            acceptor_thread: Mutex::new(None),
            stop_flag: AtomicBool::new(false),
            threads: Mutex::new(Vec::new()),
        }
    }
}

// ---------- Public Handle ----------

