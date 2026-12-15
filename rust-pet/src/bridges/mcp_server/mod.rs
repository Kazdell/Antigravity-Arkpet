//! Secure Local Pet MCP Server (Streamable HTTP JSON-RPC 2.0) + OAuth 2.1 + Tunnel Manager.
//! - Strictly bound to `127.0.0.1:<port>` (never `0.0.0.0`).
//! - Multi-threaded worker pool so requests or CLI tunnel probes never block other requests.
//! - Host header validation, strict CORS Origin allowlist, 256 KB pre/post-gzip body cap.
//! - Full OAuth 2.1 + PKCE S256 (RFC 9728, RFC 8414, RFC 7591) + 9 safe assistant tools.

mod bridge_tools;
mod http_router;
mod oauth;
mod rate_limit;
mod sse;
mod tools;
mod tunnels;
mod workspace_tools;

pub(super) use http_router::{extract_hostname, read_bounded_body_from_reader};
#[cfg(test)]
use http_router::{handle_post_mcp_body, is_valid_mcp_host, resolve_allowed_origin, MAX_BODY_BYTES};
use http_router::{get_header, handle_http_request, is_valid_cf_host, public_origin, send_json, send_oauth_redirect, send_response};
#[cfg(test)]
use oauth::{is_allowed_oauth_redirect_uri, pkce_s256};
use rate_limit::{ToolRateLimiter, MAX_CMDS_PER_CHAT_PER_MIN, MAX_CONCURRENT_CHATS, MAX_GLOBAL_CMDS_PER_MIN};
pub use tools::{mcp_tools_schema_ref, McpPetCommand};

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{json, Value};
use tiny_http::{Request, Server};

use crate::core::assistant::{
    format_epoch_hm_dm, now_epoch_f64, random_urlsafe_token, AssistantStore, DEFAULT_MCP_PORT,
};

use oauth::parse_query_params;
#[cfg(test)]
use tools::handle_jsonrpc;
use tunnels::PublicTunnelManager;

const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
const OAUTH_CSRF_TTL_SEC: f64 = 600.0;
const WORKER_POOL_SIZE: usize = 32;

pub(crate) fn lock_mutex<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------- Core Server State ----------

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolActivityEntry {
    pub ts: String,
    pub tool: String,
    pub target: String,
    pub verdict: String,
}

pub(super) struct McpState {
    pub(super) store: Arc<AssistantStore>,
    pub(super) cmd_tx: mpsc::Sender<McpPetCommand>,
    pub(super) pet_status: Mutex<Value>,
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
    access_logs: Mutex<VecDeque<String>>,
    tool_logs: Mutex<VecDeque<ToolActivityEntry>>,
    bound_port: AtomicU16,
    running: AtomicBool,
    pub(super) status_seq: Arc<AtomicU64>,
    pub(super) call_count: AtomicU64,
    pub(super) agy_ask_inflight: AtomicUsize,
    pub(super) ws_cmd_inflight: AtomicUsize,
    pub(super) ws_search_inflight: AtomicUsize,
    pub(super) last_tool_name: Mutex<String>,
    pub(super) last_call_at: Mutex<f64>,
    server_ref: Mutex<Option<Arc<Server>>>,
    stop_flag: AtomicBool,
    threads: Mutex<Vec<JoinHandle<()>>>,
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

    fn extract_query_key(query_str: &str) -> Option<String> {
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

    pub(super) fn verify_request_token(&self, req: &Request, query_str: &str) -> Option<Vec<String>> {
        let mut cand = String::new();
        for h in req.headers() {
            if h.field.equiv("Authorization") {
                let val = h.value.as_str().trim();
                if val.len() > 7 && val[..7].eq_ignore_ascii_case("bearer ") {
                    cand = val[7..].trim().to_string();
                    break;
                }
            } else if h.field.equiv("X-API-Key") && cand.is_empty() {
                cand = h.value.as_str().trim().to_string();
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
        };
        let mut g = lock_mutex(&self.tool_logs);
        if g.len() >= 40 {
            g.pop_front();
        }
        g.push_back(entry);
        self.bump_status_seq();
    }

    #[cfg(test)]
    pub(super) fn new_for_test(store: Arc<AssistantStore>, cmd_tx: mpsc::Sender<McpPetCommand>) -> Self {
        let status_seq = Arc::new(AtomicU64::new(1));
        Self {
            tunnel: PublicTunnelManager::new(Arc::clone(&store), Arc::clone(&status_seq)),
            store,
            cmd_tx,
            pet_status: Mutex::new(json!({ "petId": "amiya" })),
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
            access_logs: Mutex::new(VecDeque::with_capacity(40)),
            tool_logs: Mutex::new(VecDeque::with_capacity(40)),
            bound_port: AtomicU16::new(DEFAULT_MCP_PORT),
            running: AtomicBool::new(false),
            status_seq,
            call_count: AtomicU64::new(0),
            agy_ask_inflight: AtomicUsize::new(0),
            ws_cmd_inflight: AtomicUsize::new(0),
            ws_search_inflight: AtomicUsize::new(0),
            last_tool_name: Mutex::new(String::new()),
            last_call_at: Mutex::new(0.0),
            server_ref: Mutex::new(None),
            stop_flag: AtomicBool::new(false),
            threads: Mutex::new(Vec::new()),
        }
    }
}

// ---------- Public Handle ----------

pub struct McpServerHandle {
    state: Arc<McpState>,
}

impl McpServerHandle {
    pub fn start(
        store: Arc<AssistantStore>, _rt_dir: PathBuf, cmd_tx: mpsc::Sender<McpPetCommand>, initial_pet_status: Value,
    ) -> Self {
        let status_seq = Arc::new(AtomicU64::new(1));
        let tunnel = PublicTunnelManager::new(Arc::clone(&store), Arc::clone(&status_seq));
        let persisted_sessions = store.load_mcp_sessions();
        let state = Arc::new(McpState {
            store, cmd_tx, pet_status: Mutex::new(initial_pet_status), tunnel,
            csrf_nonces: Mutex::new(HashMap::new()),
            active_sessions: Mutex::new(persisted_sessions),
            auth_fail_state: Mutex::new((0, 0.0)),
            register_timestamps: Mutex::new(VecDeque::new()),
            authorize_timestamps: Mutex::new(VecDeque::new()),
            token_timestamps: Mutex::new(VecDeque::new()),
            tool_rate_limiter: Mutex::new(ToolRateLimiter::default()),
            sse_streams: AtomicUsize::new(0),
            sse_wake_lock: Mutex::new(()),
            sse_wake_cv: Condvar::new(),
            access_logs: Mutex::new(VecDeque::with_capacity(40)),
            tool_logs: Mutex::new(VecDeque::with_capacity(40)),
            bound_port: AtomicU16::new(0),
            running: AtomicBool::new(false), status_seq, call_count: AtomicU64::new(0),
            agy_ask_inflight: AtomicUsize::new(0),
            ws_cmd_inflight: AtomicUsize::new(0),
            ws_search_inflight: AtomicUsize::new(0),
            last_tool_name: Mutex::new(String::new()), last_call_at: Mutex::new(0.0),
            server_ref: Mutex::new(None), stop_flag: AtomicBool::new(false), threads: Mutex::new(Vec::new()),
        });
        let handle = Self { state };
        handle.spawn_listener();
        handle
    }

    fn spawn_mcp_worker(
        idx: usize,
        rx_w: Arc<Mutex<mpsc::Receiver<Request>>>,
        st_w: Arc<McpState>,
    ) -> Option<JoinHandle<()>> {
        thread::Builder::new()
            .name(format!("PetMcpWorker-{}", idx))
            .spawn(move || loop {
                let Some(req) = lock_mutex(&rx_w).recv().ok() else { break };
                if st_w.stop_flag.load(Ordering::Relaxed) { break; }
                handle_http_request(req, &st_w);
            })
            .ok()
    }

    fn spawn_mcp_acceptor(
        srv_arc: Arc<Server>,
        tx: mpsc::SyncSender<Request>,
        st_acc: Arc<McpState>,
    ) -> Option<JoinHandle<()>> {
        thread::Builder::new()
            .name("PetMcpAcceptor".into())
            .spawn(move || {
                for req in srv_arc.incoming_requests() {
                    if st_acc.stop_flag.load(Ordering::Relaxed) || tx.send(req).is_err() { break; }
                }
                st_acc.running.store(false, Ordering::SeqCst);
            })
            .ok()
    }

    fn spawn_listener(&self) -> bool {
        let cfg = self.state.store.get_mcp_config();
        let pref_port = cfg.get("port").and_then(|v| v.as_u64()).unwrap_or(DEFAULT_MCP_PORT as u64) as u16;
        let mut bound = None;
        for attempt in 0..4 {
            if let Ok(srv) = Server::http(("127.0.0.1", pref_port)) {
                bound = Some(srv);
                break;
            }
            if attempt < 3 {
                thread::sleep(Duration::from_millis(60));
            }
        }
        let Some(srv) = bound.or_else(|| Server::http(("127.0.0.1", 0)).ok()) else {
            self.state.running.store(false, Ordering::SeqCst);
            return false;
        };
        let actual_port = srv.server_addr().to_ip().map(|a| a.port()).unwrap_or(pref_port);
        let srv_arc = Arc::new(srv);

        self.state.stop_flag.store(false, Ordering::SeqCst);
        self.state.bound_port.store(actual_port, Ordering::SeqCst);
        self.state.running.store(true, Ordering::SeqCst);
        *lock_mutex(&self.state.server_ref) = Some(Arc::clone(&srv_arc));

        let (tx, rx) = mpsc::sync_channel::<Request>(512);
        let rx_arc = Arc::new(Mutex::new(rx));
        let mut handles = Vec::with_capacity(WORKER_POOL_SIZE + 1);
        for i in 0..WORKER_POOL_SIZE {
            if let Some(jh) = Self::spawn_mcp_worker(i, Arc::clone(&rx_arc), Arc::clone(&self.state)) {
                handles.push(jh);
            }
        }
        if let Some(jh) = Self::spawn_mcp_acceptor(srv_arc, tx, Arc::clone(&self.state)) {
            handles.push(jh);
        }
        *lock_mutex(&self.state.threads) = handles;
        self.state.bump_status_seq();
        self.state.tunnel.warmup(actual_port);
        true
    }

    pub fn set_pet_status(&self, status: Value) { *lock_mutex(&self.state.pet_status) = status; }

    pub fn status_seq(&self) -> u64 { self.state.status_seq.load(Ordering::Relaxed) }

    pub fn start_tunnel(&self, provider: Option<&str>) -> Value {
        let port = self.state.bound_port.load(Ordering::Relaxed);
        let res = self.state.tunnel.start(if port > 0 { port } else { DEFAULT_MCP_PORT }, provider);
        self.state.bump_status_seq();
        res
    }

    pub fn stop_tunnel(&self, provider: Option<&str>) -> Value {
        let port = self.state.bound_port.load(Ordering::Relaxed);
        let res = self.state.tunnel.stop(if port > 0 { port } else { DEFAULT_MCP_PORT }, provider, false);
        self.state.bump_status_seq();
        res
    }

    pub fn set_tunnel_provider(&self, provider: &str) {
        self.state.store.update_mcp_config(&json!({ "tunnelProvider": provider }));
        self.state.bump_status_seq();
    }

    pub fn rotate_token(&self) -> String {
        let tok = self.state.store.update_mcp_config(&json!({ "rotateToken": true }))
            .get("token").and_then(|v| v.as_str()).unwrap_or("").to_string();
        self.state.bump_status_seq();
        tok
    }

    pub fn set_url_key_enabled(&self, enabled: bool) {
        self.state.store.update_mcp_config(&json!({ "urlKeyEnabled": enabled }));
        self.state.bump_status_seq();
    }

    pub fn rotate_url_token(&self) -> String {
        let tok = self.state.store.update_mcp_config(&json!({ "rotateUrlToken": true }))
            .get("urlToken").and_then(|v| v.as_str()).unwrap_or("").to_string();
        self.state.bump_status_seq();
        tok
    }

    pub fn access_logs(&self) -> Vec<String> {
        lock_mutex(&self.state.access_logs).iter().cloned().collect()
    }

    pub fn tool_logs(&self) -> Vec<ToolActivityEntry> {
        lock_mutex(&self.state.tool_logs).iter().cloned().collect()
    }

    pub fn revoke_oauth(&self) -> usize {
        let n = self.state.store.revoke_all_oauth();
        self.state.bump_status_seq();
        n
    }

    pub fn is_running(&self) -> bool { self.state.running.load(Ordering::SeqCst) }

    pub fn status_json(&self) -> Value {
        let cfg = self.state.store.get_mcp_config();
        let running = self.is_running();
        let port = if running {
            self.state.bound_port.load(Ordering::Relaxed)
        } else {
            cfg.get("port").and_then(|v| v.as_u64()).unwrap_or(DEFAULT_MCP_PORT as u64) as u16
        };
        static TOOLS_SUMMARY: OnceLock<Vec<Value>> = OnceLock::new();
        let tools_summary: &Vec<Value> = TOOLS_SUMMARY.get_or_init(|| {
            mcp_tools_schema_ref()
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .map(|t| json!({
                            "name": t.get("name").cloned().unwrap_or(Value::Null),
                            "description": t.get("description").cloned().unwrap_or(Value::Null),
                        }))
                        .collect()
                })
                .unwrap_or_default()
        });

        let active_ws = self.state.store.active_workspace().map(|w| {
            json!({
                "id": w.id,
                "name": w.name,
                "rootCount": w.roots.len(),
            })
        });

        json!({
            "enabled": cfg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
            "running": running, "port": port, "localUrl": format!("http://127.0.0.1:{}/mcp", port),
            "token": cfg.get("token").and_then(|v| v.as_str()).unwrap_or(""),
            "urlToken": cfg.get("urlToken").and_then(|v| v.as_str()).unwrap_or(""),
            "urlKeyEnabled": cfg.get("urlKeyEnabled").and_then(|v| v.as_bool()).unwrap_or(false),
            "passcodeConfigured": cfg.get("passcodeConfigured").and_then(|v| v.as_bool()).unwrap_or(false),
            "oauthClientId": cfg.get("oauthClientId").and_then(|v| v.as_str()).unwrap_or("antigravity-pet-mcp"),
            "oauthConnectedCount": cfg.get("oauthConnectedCount").and_then(|v| v.as_u64()).unwrap_or(0),
            "callCount": self.state.call_count.load(Ordering::Relaxed),
            "lastTool": *lock_mutex(&self.state.last_tool_name),
            "lastCallAt": *lock_mutex(&self.state.last_call_at),
            "maxConcurrentChats": MAX_CONCURRENT_CHATS,
            "maxCmdsPerChatPerMin": MAX_CMDS_PER_CHAT_PER_MIN,
            "maxGlobalCmdsPerMin": MAX_GLOBAL_CMDS_PER_MIN,
            "activeSseStreams": self.state.sse_streams.load(Ordering::Relaxed),
            "toolCount": tools_summary.len(), "tools": tools_summary,
            "accessLogs": self.access_logs(),
            "toolLogs": self.tool_logs(),
            "diagnostics": crate::core::diagnostic_logs(),
            "activeWorkspace": active_ws,
            "tunnel": self.state.tunnel.status(port),
        })
    }

    fn shutdown_listener(&self) {
        self.state.stop_flag.store(true, Ordering::SeqCst);
        self.state.running.store(false, Ordering::SeqCst);
        self.state.sse_wake_cv.notify_all();
        if let Some(srv) = lock_mutex(&self.state.server_ref).take() { srv.unblock(); }
        let handles: Vec<JoinHandle<()>> = lock_mutex(&self.state.threads).drain(..).collect();
        for h in handles { let _ = h.join(); }
        self.state.bound_port.store(0, Ordering::SeqCst);
        self.state.bump_status_seq();
    }

    pub fn restart_listener(&self) -> bool { self.shutdown_listener(); self.spawn_listener() }

    pub fn stop(&self) {
        let port = self.state.bound_port.load(Ordering::Relaxed);
        self.state.tunnel.stop(port, None, true);
        self.shutdown_listener();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;

    #[test]
    fn test_pkce_s256_rfc7636_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(pkce_s256(verifier), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn test_host_and_origin_validation() {
        assert!(is_valid_mcp_host("127.0.0.1:37918", false, &[]));
        assert!(is_valid_mcp_host("localhost:37918", false, &[]));
        assert!(is_valid_mcp_host("[::1]:37918", false, &[]));
        assert!(!is_valid_mcp_host("", false, &[]));
        assert!(!is_valid_mcp_host("evil.com", false, &[]));
        assert!(!is_valid_mcp_host("mybox.tailnet.ts.net", false, &[]));
        assert!(!is_valid_mcp_host("mybox.tailnet.ts.net", true, &[]));
        assert!(is_valid_mcp_host("mybox.tailnet.ts.net", true, &["mybox.tailnet.ts.net".into()]));
        assert!(!is_valid_mcp_host("abc-123.trycloudflare.com", true, &[]));
        assert!(is_valid_mcp_host("abc-123.trycloudflare.com", true, &["abc-123.trycloudflare.com".into()]));
        assert!(!is_valid_mcp_host("bad.sub.trycloudflare.com", true, &[]));

        assert!(resolve_allowed_origin("https://gemini.google.com", &[]).is_some());
        assert!(resolve_allowed_origin("https://aistudio.google.com", &[]).is_some());
        assert!(resolve_allowed_origin("https://claude.ai", &[]).is_some());
        assert!(resolve_allowed_origin("https://chatgpt.com", &[]).is_some());
        assert!(resolve_allowed_origin("http://127.0.0.1:37917", &[]).is_some());
        assert!(resolve_allowed_origin("https://evil.example.com", &[]).is_none());
        assert!(resolve_allowed_origin("https://attacker.trycloudflare.com", &[]).is_none());
        assert!(resolve_allowed_origin("*", &[]).is_none());

        assert!(is_allowed_oauth_redirect_uri("http://127.0.0.1:8080/cb"));
        assert!(is_allowed_oauth_redirect_uri("https://gemini.google.com/oauth"));
        assert!(is_allowed_oauth_redirect_uri("https://claude.ai/api/mcp/auth_callback"));
        assert!(is_allowed_oauth_redirect_uri("https://chatgpt.com/connector_platform_oauth_redirect"));
        assert!(!is_allowed_oauth_redirect_uri("https://evil.com/cb"));
        assert!(!is_allowed_oauth_redirect_uri("http://gemini.google.com/oauth"));
        assert!(!is_allowed_oauth_redirect_uri("http://claude.ai/api/mcp/auth_callback"));
    }

    #[test]
    fn test_bounded_body_and_gzip_bomb_protection() {
        let small = b"{\"hello\":\"world\"}";
        assert_eq!(read_bounded_body_from_reader(&small[..], "").unwrap(), small);

        let oversized = vec![b'a'; MAX_BODY_BYTES + 1];
        assert_eq!(read_bounded_body_from_reader(&oversized[..], "").unwrap_err().0, 413);

        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&vec![b'x'; MAX_BODY_BYTES + 1024]).unwrap();
        let compressed = enc.finish().unwrap();
        assert!(compressed.len() < MAX_BODY_BYTES);
        assert_eq!(read_bounded_body_from_reader(&compressed[..], "gzip").unwrap_err().0, 413);
    }

    #[test]
    fn test_jsonrpc_tools_list_has_9_tools() {
        let dir = std::env::temp_dir().join(format!("rust_pet_mcp_test_{}", crate::core::assistant::new_id("m")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        let scopes = vec!["pet:read".to_string(), "pet:write".to_string()];
        let resp = handle_jsonrpc(&state, &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }), &scopes).unwrap();
        let tools = resp["result"]["tools"].as_array().unwrap();
        assert!(tools.len() >= 16, "Expected >= 16 tools, got {}", tools.len());
        let names: Vec<&str> = tools.iter().filter_map(|t| t.get("name").and_then(|v| v.as_str())).collect();
        for expected in [
            "get_pet_status", "notify_pet", "add_note", "list_notes", "delete_note",
            "set_reminder", "list_reminders", "complete_reminder", "switch_pet",
            "ws_project_info", "ws_list_dir", "ws_read_file", "ws_search_text",
            "ws_write_file", "ws_edit_file", "ws_run_command",
        ] {
            assert!(names.contains(&expected), "Missing tool {}", expected);
        }
        for tool in tools {
            let name = tool.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let ann = &tool["annotations"];
            assert!(ann.is_object(), "Missing annotations on {}", name);
            if matches!(name, "get_pet_status" | "ws_read_file" | "ws_search_text" | "ws_list_dir") {
                assert_eq!(ann["readOnlyHint"], true, "{} must be readOnlyHint", name);
                assert_eq!(ann["destructiveHint"], false, "{} must not be destructive", name);
            } else if matches!(name, "ws_write_file" | "ws_run_command") {
                assert_eq!(ann["readOnlyHint"], false, "{} must not be readOnlyHint", name);
                assert_eq!(ann["destructiveHint"], true, "{} must be destructiveHint", name);
            }
        }
        assert!(handle_jsonrpc(&state, &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }), &scopes).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_url_key_auth_enabled_vs_disabled() {
        let dir = std::env::temp_dir().join(format!("rust_pet_key_test_{}", crate::core::assistant::new_id("k")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let tok = store.get_url_token();
        assert!(!tok.is_empty());
        assert!(!store.is_url_key_enabled());

        let qs = format!("foo=1&key={}", tok);
        let extracted = McpState::extract_query_key(&qs).unwrap();
        assert!(!store.verify_url_key(&extracted));

        store.update_mcp_config(&json!({ "urlKeyEnabled": true }));
        assert!(store.is_url_key_enabled());
        assert!(store.verify_url_key(&extracted));
        assert!(!store.verify_url_key("wrong_token"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_stale_mcp_session_returns_404() {
        let dir = std::env::temp_dir().join(format!("rust_pet_sess_test_{}", crate::core::assistant::new_id("s")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        let scopes = vec!["pet:read".to_string(), "pet:write".to_string()];
        let (st_init, _resp_init, sess_opt) = handle_post_mcp_body(
            &state,
            "",
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            &scopes,
        );
        assert_eq!(st_init, 200);
        let sid = sess_opt.expect("initialize must return Mcp-Session-Id");

        let (st_ok, _, _) = handle_post_mcp_body(
            &state,
            &sid,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
            &scopes,
        );
        assert_eq!(st_ok, 200);

        let (st_stale, resp_stale, _) = handle_post_mcp_body(
            &state,
            "pet_stale_session",
            &json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }),
            &scopes,
        );
        assert_eq!(st_stale, 404);
        let err_json = resp_stale.unwrap();
        assert_eq!(err_json["error"]["code"], -32001);
        assert_eq!(err_json["id"], 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_record_access_log_masks_key() {
        let dir = std::env::temp_dir().join(format!("rust_pet_log_test_{}", crate::core::assistant::new_id("l")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        state.record_access_log("POST", "/mcp?foo=bar&key=super_secret_123&baz=1", 200);
        let logs = lock_mutex(&state.access_logs);
        assert_eq!(logs.len(), 1);
        assert!(logs[0].contains("key=***"));
        assert!(!logs[0].contains("super_secret_123"));
        drop(logs);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_tool_logs_records_tool_and_verdict() {
        let dir = std::env::temp_dir().join(format!("rust_pet_tlog_test_{}", crate::core::assistant::new_id("tl")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        let scopes = vec!["pet:read".to_string(), "pet:write".to_string()];
        let _ = handle_jsonrpc(&state, &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "get_pet_status", "arguments": {} }
        }), &scopes);
        let _ = handle_jsonrpc(&state, &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "delete_note", "arguments": { "id": "missing_id" } }
        }), &scopes);

        let logs = lock_mutex(&state.tool_logs);
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[0].tool, "get_pet_status");
        assert_eq!(logs[0].verdict, "ok");
        assert_eq!(logs[1].tool, "delete_note");
        assert_eq!(logs[1].target, "missing_id");
        assert_eq!(logs[1].verdict, "error");
        drop(logs);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_read_only_scope_blocks_write_tools() {
        let dir = std::env::temp_dir().join(format!("rust_pet_scope_test_{}", crate::core::assistant::new_id("sc")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        let read_scopes = vec!["pet:read".to_string()];
        let ok_resp = handle_jsonrpc(&state, &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "get_pet_status", "arguments": {} }
        }), &read_scopes).unwrap();
        assert_eq!(ok_resp["result"]["isError"], false);

        for write_tool in ["ws_write_file", "ws_run_command", "add_note", "agy_ask"] {
            let denied = handle_jsonrpc(&state, &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": write_tool, "arguments": {} }
            }), &read_scopes).unwrap();
            assert_eq!(denied["result"]["isError"], true, "Expected {} to be denied for pet:read", write_tool);
            assert!(denied["result"]["content"][0]["text"].as_str().unwrap().contains("ACCESS_DENIED"));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_batch_initialize_issues_session_and_persists() {
        let dir = std::env::temp_dir().join(format!("rust_pet_batch_test_{}", crate::core::assistant::new_id("b")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(Arc::clone(&store), tx);
        let scopes = vec!["pet:read".into(), "pet:write".into()];

        let batch = json!([{ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }]);
        let (st, resp, sid_opt) = handle_post_mcp_body(&state, "", &batch, &scopes);
        assert_eq!(st, 200);
        assert!(resp.unwrap().is_array());
        let sid = sid_opt.expect("batch initialize must return Mcp-Session-Id");
        assert!(store.load_mcp_sessions().contains_key(&sid));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_oauth_cimd_and_independent_rate_buckets() {
        let dir = std::env::temp_dir().join(format!("rust_pet_cimd_test_{}", crate::core::assistant::new_id("c")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(Arc::clone(&store), tx);

        assert!(oauth::verify_oauth_client(store.as_ref(), "https://www.gstatic.com/gemini/mcp.json", ""));
        assert!(!oauth::verify_oauth_client(store.as_ref(), "https://www.gstatic.com/gemini/mcp.json", "secret"));
        assert!(!oauth::verify_oauth_client(store.as_ref(), "random_unregistered", ""));

        for _ in 0..30 {
            assert!(state.check_register_rate());
        }
        assert!(!state.check_register_rate());
        assert!(state.check_authorize_rate());
        assert!(state.check_token_rate());

        for i in 0..55 {
            let rec = json!({
                "client_id": format!("cli_{i}"),
                "redirect_uris": ["https://gemini.google.com/oauth"],
                "createdAt": i as f64,
            });
            store.register_oauth_client(rec).unwrap();
        }
        assert!(store.find_oauth_client("cli_54").is_some());
        assert!(store.find_oauth_client("cli_0").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_http_get_mcp_sse_and_405_without_accept() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::{TcpListener, TcpStream};

        let free_port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let dir = std::env::temp_dir().join(format!("rust_pet_sse_test_{}", crate::core::assistant::new_id("se")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        store.update_mcp_config(&json!({ "enabled": true, "port": free_port }));
        let tok = store.get_mcp_config()["token"].as_str().unwrap().to_string();
        let (tx, _rx) = mpsc::channel();

        let srv = McpServerHandle::start(store, dir.clone(), tx, json!({ "petId": "amiya" }));
        let port = srv.state.bound_port.load(Ordering::Relaxed);

        let mut s405 = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s405.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        write!(
            s405,
            "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        ).unwrap();
        let mut r405 = String::new();
        std::io::Read::read_to_string(&mut s405, &mut r405).unwrap();
        assert!(r405.starts_with("HTTP/1.1 405"), "Expected 405, got: {r405}");

        let mut sse = TcpStream::connect(("127.0.0.1", port)).unwrap();
        sse.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        write!(
            sse,
            "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nAccept: text/event-stream\r\n\r\n"
        ).unwrap();
        let mut br = BufReader::new(sse);
        let mut status_line = String::new();
        br.read_line(&mut status_line).unwrap();
        assert!(status_line.starts_with("HTTP/1.1 200"), "Expected 200 SSE, got: {status_line}");
        let mut saw_ct = false;
        let mut saw_connected = false;
        for _ in 0..16 {
            let mut line = String::new();
            if br.read_line(&mut line).unwrap_or(0) == 0 { break; }
            if line.to_ascii_lowercase().contains("text/event-stream") { saw_ct = true; }
            if line.contains(": connected") { saw_connected = true; break; }
        }
        assert!(saw_ct && saw_connected, "Expected text/event-stream & ': connected' comment");
        drop(br);

        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_5_chats_rate_limits_per_chat_and_global() {
        let dir = std::env::temp_dir().join(format!("rust_pet_rate_test_{}", crate::core::assistant::new_id("rt")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(Arc::clone(&store), tx);

        for _ in 0..MAX_CMDS_PER_CHAT_PER_MIN {
            assert!(state.check_tool_cmd_rate("solo_chat", 1).is_ok());
        }
        assert!(state.check_tool_cmd_rate("solo_chat", 1).is_err());

        let state_global = McpState::new_for_test(store, mpsc::channel().0);
        let per_chat_even = MAX_GLOBAL_CMDS_PER_MIN / MAX_CONCURRENT_CHATS;
        for c in 0..MAX_CONCURRENT_CHATS {
            let sid = format!("chat_{c}");
            for _ in 0..per_chat_even {
                assert!(state_global.check_tool_cmd_rate(&sid, 1).is_ok());
            }
        }
        assert!(state_global.check_tool_cmd_rate("chat_0", 1).is_err());

        let state_anon = McpState::new_for_test(AssistantStore::load(&dir).into(), mpsc::channel().0);
        for _ in 0..MAX_CMDS_PER_CHAT_PER_MIN {
            assert!(state_anon.check_tool_cmd_rate("", 1).is_ok());
        }
        assert!(state_anon.check_tool_cmd_rate("   ", 1).is_err());

        let seq_before = state_anon.status_seq.load(Ordering::Relaxed);
        state_anon.record_tool_log("get_pet_status", "", "ok");
        assert!(state_anon.status_seq.load(Ordering::Relaxed) > seq_before);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
