//! Secure Local Pet MCP Server (Streamable HTTP JSON-RPC 2.0) + OAuth 2.1 + Tunnel Manager.
//! - Strictly bound to `127.0.0.1:<port>` (never `0.0.0.0`).
//! - Multi-threaded worker pool so requests or CLI tunnel probes never block other requests.
//! - Host header validation, strict CORS Origin allowlist, 256 KB pre/post-gzip body cap.
//! - Full OAuth 2.1 + PKCE S256 (RFC 9728, RFC 8414, RFC 7591) + 9 safe assistant tools.

mod oauth;
mod tools;
mod tunnels;

#[cfg(test)]
use oauth::{is_allowed_oauth_redirect_uri, pkce_s256};
pub use tools::{mcp_tools_schema, McpPetCommand};

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

use flate2::read::GzDecoder;
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use crate::core::assistant::{now_epoch_f64, random_urlsafe_token, AssistantStore, DEFAULT_MCP_PORT};

use oauth::{
    encode_query_params, handle_oauth_auth_server_metadata, handle_oauth_authorize_get,
    handle_oauth_authorize_post, handle_oauth_protected_resource, handle_oauth_register_post,
    handle_oauth_token_post,
};
use tools::handle_jsonrpc;
use tunnels::PublicTunnelManager;

const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
pub const MAX_BODY_BYTES: usize = 262_144; // 256 KB
const OAUTH_CSRF_TTL_SEC: f64 = 600.0;
const WORKER_POOL_SIZE: usize = 6;

pub(crate) fn lock_mutex<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------- Security & Validation Helpers ----------

fn is_valid_label(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn is_valid_ts_host(hostname: &str) -> bool {
    let Some(prefix) = hostname.strip_suffix(".ts.net") else { return false; };
    if prefix.is_empty() { return false; }
    let labels: Vec<&str> = prefix.split('.').collect();
    labels.len() >= 2 && labels.iter().all(|l| is_valid_label(l))
}

pub(super) fn is_valid_cf_host(hostname: &str) -> bool {
    hostname.strip_suffix(".trycloudflare.com").is_some_and(is_valid_label)
}

pub fn extract_hostname(host_header: &str) -> String {
    let h = host_header.trim().to_ascii_lowercase();
    if h.starts_with('[') {
        if let Some(end) = h.find(']') { return h[..=end].to_string(); }
    }
    if let Some((hostname, port)) = h.rsplit_once(':') {
        if port.bytes().all(|b| b.is_ascii_digit()) { return hostname.to_string(); }
    }
    h
}

fn split_host_and_validate_port(host: &str) -> Option<&str> {
    if host.starts_with('[') {
        let end = host.find(']')?;
        let after = &host[end + 1..];
        if !after.is_empty() {
            let port = after.strip_prefix(':')?;
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) { return None; }
        }
        return Some(&host[..=end]);
    }
    if let Some((h, port)) = host.rsplit_once(':') {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) { return None; }
        return Some(h);
    }
    Some(host)
}

pub fn is_valid_mcp_host(host_header: &str, allow_tunnel: bool, extra_hosts: &[String]) -> bool {
    let host = host_header.trim().to_ascii_lowercase();
    if host.is_empty() { return false; }
    let Some(hostname) = split_host_and_validate_port(&host) else { return false; };
    if matches!(hostname, "127.0.0.1" | "localhost" | "[::1]") { return true; }
    if extra_hosts.iter().any(|eh| !eh.is_empty() && hostname == eh.trim().to_ascii_lowercase()) {
        return true;
    }
    allow_tunnel && (is_valid_cf_host(hostname) || is_valid_ts_host(hostname))
}

fn is_allowed_http_origin(lower: &str) -> bool {
    let Some(rest) = lower.strip_prefix("http://").filter(|r| !r.contains('/') && !r.contains('@')) else {
        return false;
    };
    matches!(extract_hostname(rest).as_str(), "127.0.0.1" | "localhost" | "[::1]")
}

pub fn resolve_allowed_origin(origin_header: &str, extra_origins: &[String]) -> Option<String> {
    let origin = origin_header.trim();
    if origin.is_empty() { return None; }
    let lower = origin.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "https://gemini.google.com"
            | "https://aistudio.google.com"
            | "https://claude.ai"
            | "https://chatgpt.com"
            | "https://chat.openai.com"
    ) || is_allowed_http_origin(&lower)
    {
        return Some(origin.to_string());
    }
    extra_origins.iter().any(|eo| !eo.is_empty() && lower == eo.trim().to_ascii_lowercase())
        .then(|| origin.to_string())
}

pub fn read_bounded_body_from_reader<R: Read>(
    reader: R, content_encoding: &str,
) -> Result<Vec<u8>, (u16, &'static str)> {
    let mut raw = Vec::new();
    reader.take((MAX_BODY_BYTES + 1) as u64).read_to_end(&mut raw)
        .map_err(|_| (400, "Failed to read request body"))?;
    if raw.len() > MAX_BODY_BYTES { return Err((413, "Payload too large")); }

    if content_encoding.trim().eq_ignore_ascii_case("gzip") {
        let mut out = Vec::new();
        GzDecoder::new(&raw[..]).take((MAX_BODY_BYTES + 1) as u64).read_to_end(&mut out)
            .map_err(|_| (400, "Invalid gzip body"))?;
        if out.len() > MAX_BODY_BYTES { return Err((413, "Decompressed payload too large")); }
        return Ok(out);
    }
    Ok(raw)
}

// ---------- Core Server State & HTTP Helpers ----------

pub(super) struct McpState {
    pub(super) store: Arc<AssistantStore>,
    pub(super) cmd_tx: mpsc::Sender<McpPetCommand>,
    pub(super) pet_status: Mutex<Value>,
    tunnel: PublicTunnelManager,
    csrf_nonces: Mutex<HashMap<String, f64>>,
    bound_port: AtomicU16,
    running: AtomicBool,
    pub(super) call_count: AtomicU64,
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

    fn verify_request_token(&self, req: &Request) -> bool {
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
        !cand.is_empty() && self.store.verify_bearer_token(&cand).is_some()
    }
}

pub(super) fn get_header(req: &Request, name: &str) -> String {
    req.headers().iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_string())
        .unwrap_or_default()
}

pub(super) fn public_origin(req: &Request, bound_port: u16) -> String {
    let mut host_hdr = get_header(req, "Host").trim().to_string();
    let hostname = extract_hostname(&host_hdr);
    let xf_proto = get_header(req, "X-Forwarded-Proto")
        .split(',').next().unwrap_or("").trim().to_ascii_lowercase();
    let scheme = if xf_proto == "http" || xf_proto == "https" { xf_proto }
        else if hostname.ends_with(".ts.net") || hostname.ends_with(".trycloudflare.com") { "https".into() }
        else { "http".into() };
    if !host_hdr.is_empty() {
        if scheme == "https" && host_hdr.ends_with(":443") { host_hdr.truncate(host_hdr.len() - 4); }
        format!("{}://{}", scheme, host_hdr)
    } else {
        format!("http://127.0.0.1:{}", bound_port)
    }
}

pub(super) fn send_response(
    req: Request, status: u16, body: Vec<u8>, ctype: &str,
    origin_hdr: &str, extra_origins: &[String], extra_headers: &[(&str, &str)],
) {
    let payload = if *req.method() == Method::Head { Vec::new() } else { body };
    let mut resp = Response::from_data(payload).with_status_code(StatusCode(status));
    let mut add_hdr = |k: &str, v: &str| {
        if let Ok(h) = Header::from_bytes(k, v) { resp.add_header(h); }
    };
    add_hdr("Content-Type", ctype);
    add_hdr("Cache-Control", "no-store");
    add_hdr("X-Content-Type-Options", "nosniff");
    if let Some(allowed) = resolve_allowed_origin(origin_hdr, extra_origins) {
        add_hdr("Access-Control-Allow-Origin", &allowed);
        add_hdr("Vary", "Origin");
    }
    add_hdr("Access-Control-Allow-Methods", "GET, HEAD, POST, DELETE, OPTIONS");
    add_hdr("Access-Control-Allow-Headers", "Authorization, Content-Type, Accept, Mcp-Session-Id, MCP-Protocol-Version, X-API-Key");
    add_hdr("Access-Control-Expose-Headers", "WWW-Authenticate, Mcp-Session-Id");
    for (k, v) in extra_headers { add_hdr(k, v); }
    let _ = req.respond(resp);
}

pub(super) fn send_json(
    req: Request, status: u16, val: &Value,
    origin_hdr: &str, extra_origins: &[String], extra_headers: &[(&str, &str)],
) {
    let bytes = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
    send_response(req, status, bytes, "application/json; charset=utf-8", origin_hdr, extra_origins, extra_headers);
}

fn send_err(req: Request, status: u16, msg: &str, origin_hdr: &str, extra_origins: &[String]) {
    send_json(req, status, &json!({ "error": msg }), origin_hdr, extra_origins, &[]);
}

fn send_unauthorized(req: Request, bound_port: u16, origin_hdr: &str, extra_origins: &[String]) {
    let www_auth = format!(
        "Bearer realm=\"antigravity-pet\", resource_metadata=\"{}/.well-known/oauth-protected-resource\"",
        public_origin(&req, bound_port)
    );
    let body = json!({ "error": "invalid_token", "error_description": "OAuth Bearer token required" });
    send_json(req, 401, &body, origin_hdr, extra_origins, &[("WWW-Authenticate", &www_auth)]);
}

pub(super) fn send_oauth_redirect(
    req: Request, redirect_uri: &str, params: &[(&str, &str)], origin_hdr: &str, extra_origins: &[String],
) {
    let sep = if redirect_uri.contains('?') { '&' } else { '?' };
    let loc = format!("{}{}{}", redirect_uri, sep, encode_query_params(params));
    send_response(req, 303, Vec::new(), "text/plain", origin_hdr, extra_origins, &[("Location", &loc)]);
}

fn extra_allowed_origins(state: &McpState) -> Vec<String> {
    state.store.get_mcp_config().get("allowedOrigins").and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn handle_get_head(
    req: Request, state: &McpState, port: u16, path: &str, query_str: &str,
    origin_hdr: &str, extra_origins: &[String],
) {
    if path == "/" || path == "/health" {
        send_json(req, 200, &json!({ "ok": true, "server": "antigravity-pet-assistant" }), origin_hdr, extra_origins, &[]);
    } else if path == "/.well-known/oauth-protected-resource" || path.starts_with("/.well-known/oauth-protected-resource/") {
        handle_oauth_protected_resource(req, port, origin_hdr, extra_origins);
    } else if path == "/.well-known/oauth-authorization-server"
        || path.starts_with("/.well-known/oauth-authorization-server/")
        || path == "/.well-known/openid-configuration"
    {
        handle_oauth_auth_server_metadata(req, port, origin_hdr, extra_origins);
    } else if path == "/oauth/authorize" {
        handle_oauth_authorize_get(req, state, port, query_str, origin_hdr, extra_origins);
    } else if path == "/mcp" {
        if !state.verify_request_token(&req) {
            send_unauthorized(req, port, origin_hdr, extra_origins);
        } else {
            send_err(req, 405, "Use POST /mcp for JSON-RPC requests", origin_hdr, extra_origins);
        }
    } else {
        send_err(req, 404, "Not found", origin_hdr, extra_origins);
    }
}

fn handle_post_mcp(
    mut req: Request, state: &McpState, port: u16, content_encoding: &str,
    origin_hdr: &str, extra_origins: &[String],
) {
    if !state.verify_request_token(&req) {
        return send_unauthorized(req, port, origin_hdr, extra_origins);
    }
    let session_hdr = get_header(&req, "Mcp-Session-Id");
    let raw = match read_bounded_body_from_reader(req.as_reader(), content_encoding) {
        Ok(b) => b,
        Err((st, msg)) => return send_err(req, st, msg, origin_hdr, extra_origins),
    };
    let Ok(body) = serde_json::from_slice::<Value>(&raw) else {
        let err = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } });
        return send_json(req, 400, &err, origin_hdr, extra_origins, &[]);
    };
    if let Some(arr) = body.as_array() {
        let responses: Vec<Value> = arr.iter().filter(|i| i.is_object()).filter_map(|i| handle_jsonrpc(state, i)).collect();
        if responses.is_empty() {
            return send_response(req, 202, Vec::new(), "text/plain", origin_hdr, extra_origins, &[]);
        }
        return send_json(req, 200, &Value::Array(responses), origin_hdr, extra_origins, &[]);
    }
    if !body.is_object() {
        let err = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32600, "message": "Invalid Request" } });
        return send_json(req, 400, &err, origin_hdr, extra_origins, &[]);
    }
    let is_init = body.get("method").and_then(|v| v.as_str()) == Some("initialize");
    let sess_id = if session_hdr.is_empty() { format!("pet_{}", random_urlsafe_token(8)) } else { session_hdr };
    match handle_jsonrpc(state, &body) {
        None => send_response(req, 202, Vec::new(), "text/plain", origin_hdr, extra_origins, &[]),
        Some(resp) if is_init => send_json(req, 200, &resp, origin_hdr, extra_origins, &[("Mcp-Session-Id", &sess_id)]),
        Some(resp) => send_json(req, 200, &resp, origin_hdr, extra_origins, &[]),
    }
}

fn handle_http_request(req: Request, state: &McpState) {
    let origin_hdr = get_header(&req, "Origin");
    let host_hdr = get_header(&req, "Host");
    let extra_origins = extra_allowed_origins(state);
    let port = state.bound_port.load(Ordering::Relaxed);
    let allow_tun = state.tunnel.is_any_tunnel_allowed(port);
    let extra_hosts = state.tunnel.allowed_public_hosts(port);

    if !is_valid_mcp_host(&host_hdr, allow_tun, &extra_hosts) {
        return send_err(req, 403, "Forbidden: invalid Host header", &origin_hdr, &extra_origins);
    }

    let url = req.url().to_string();
    let (path, query_str) = url.split_once('?').unwrap_or((&url, ""));

    match req.method() {
        Method::Options => send_response(req, 204, Vec::new(), "text/plain", &origin_hdr, &extra_origins, &[]),
        Method::Get | Method::Head => handle_get_head(req, state, port, path, query_str, &origin_hdr, &extra_origins),
        Method::Delete => {
            if path == "/mcp" && !state.verify_request_token(&req) {
                send_unauthorized(req, port, &origin_hdr, &extra_origins);
            } else {
                send_response(req, if path == "/mcp" { 204 } else { 404 }, Vec::new(), "text/plain", &origin_hdr, &extra_origins, &[]);
            }
        }
        Method::Post => {
            let enc = get_header(&req, "Content-Encoding");
            match path {
                "/oauth/register" => handle_oauth_register_post(req, state, &enc, &origin_hdr, &extra_origins),
                "/oauth/authorize" => handle_oauth_authorize_post(req, state, port, &enc, &origin_hdr, &extra_origins),
                "/oauth/token" => handle_oauth_token_post(req, state, &enc, &origin_hdr, &extra_origins),
                "/mcp" => handle_post_mcp(req, state, port, &enc, &origin_hdr, &extra_origins),
                _ => send_err(req, 404, "Not found", &origin_hdr, &extra_origins),
            }
        }
        _ => send_err(req, 405, "Method not allowed", &origin_hdr, &extra_origins),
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
        let tunnel = PublicTunnelManager::new(Arc::clone(&store));
        let state = Arc::new(McpState {
            store, cmd_tx, pet_status: Mutex::new(initial_pet_status), tunnel,
            csrf_nonces: Mutex::new(HashMap::new()), bound_port: AtomicU16::new(0),
            running: AtomicBool::new(false), call_count: AtomicU64::new(0),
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
        let Ok(srv) = Server::http(("127.0.0.1", pref_port)).or_else(|_| Server::http(("127.0.0.1", 0))) else {
            self.state.running.store(false, Ordering::SeqCst);
            return false;
        };
        let actual_port = srv.server_addr().to_ip().map(|a| a.port()).unwrap_or(pref_port);
        let srv_arc = Arc::new(srv);

        self.state.stop_flag.store(false, Ordering::SeqCst);
        self.state.bound_port.store(actual_port, Ordering::SeqCst);
        self.state.running.store(true, Ordering::SeqCst);
        *lock_mutex(&self.state.server_ref) = Some(Arc::clone(&srv_arc));

        let (tx, rx) = mpsc::sync_channel::<Request>(128);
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
        true
    }

    pub fn set_pet_status(&self, status: Value) { *lock_mutex(&self.state.pet_status) = status; }

    pub fn start_tunnel(&self, provider: Option<&str>) -> Value {
        let port = self.state.bound_port.load(Ordering::Relaxed);
        self.state.tunnel.start(if port > 0 { port } else { DEFAULT_MCP_PORT }, provider)
    }

    pub fn stop_tunnel(&self, provider: Option<&str>) -> Value {
        let port = self.state.bound_port.load(Ordering::Relaxed);
        self.state.tunnel.stop(if port > 0 { port } else { DEFAULT_MCP_PORT }, provider, false)
    }

    pub fn set_tunnel_provider(&self, provider: &str) {
        self.state.store.update_mcp_config(&json!({ "tunnelProvider": provider }));
    }

    pub fn rotate_token(&self) -> String {
        self.state.store.update_mcp_config(&json!({ "rotateToken": true }))
            .get("token").and_then(|v| v.as_str()).unwrap_or("").to_string()
    }

    pub fn revoke_oauth(&self) -> usize {
        self.state.store.revoke_all_oauth()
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
        let tools_summary: Vec<Value> = mcp_tools_schema().as_array().map(|arr| {
            arr.iter().map(|t| json!({
                "name": t.get("name").cloned().unwrap_or(Value::Null),
                "description": t.get("description").cloned().unwrap_or(Value::Null),
            })).collect()
        }).unwrap_or_default();

        json!({
            "enabled": cfg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
            "running": running, "port": port, "localUrl": format!("http://127.0.0.1:{}/mcp", port),
            "token": cfg.get("token").and_then(|v| v.as_str()).unwrap_or(""),
            "passcodeConfigured": cfg.get("passcodeConfigured").and_then(|v| v.as_bool()).unwrap_or(false),
            "oauthClientId": cfg.get("oauthClientId").and_then(|v| v.as_str()).unwrap_or("antigravity-pet-mcp"),
            "oauthConnectedCount": cfg.get("oauthConnectedCount").and_then(|v| v.as_u64()).unwrap_or(0),
            "callCount": self.state.call_count.load(Ordering::Relaxed),
            "lastTool": *lock_mutex(&self.state.last_tool_name),
            "lastCallAt": *lock_mutex(&self.state.last_call_at),
            "toolCount": tools_summary.len(), "tools": tools_summary,
            "tunnel": self.state.tunnel.status(port),
        })
    }

    fn shutdown_listener(&self) {
        self.state.stop_flag.store(true, Ordering::SeqCst);
        self.state.running.store(false, Ordering::SeqCst);
        if let Some(srv) = lock_mutex(&self.state.server_ref).take() { srv.unblock(); }
        let handles: Vec<JoinHandle<()>> = lock_mutex(&self.state.threads).drain(..).collect();
        for h in handles { let _ = h.join(); }
        self.state.bound_port.store(0, Ordering::SeqCst);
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
        assert!(is_valid_mcp_host("mybox.tailnet.ts.net", true, &[]));
        assert!(is_valid_mcp_host("abc-123.trycloudflare.com", true, &[]));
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
        let state = McpState {
            store, cmd_tx: tx, pet_status: Mutex::new(json!({ "petId": "amiya" })),
            tunnel: PublicTunnelManager::new(Arc::new(AssistantStore::load(&dir))),
            csrf_nonces: Mutex::new(HashMap::new()), bound_port: AtomicU16::new(DEFAULT_MCP_PORT),
            running: AtomicBool::new(false), call_count: AtomicU64::new(0),
            last_tool_name: Mutex::new(String::new()), last_call_at: Mutex::new(0.0),
            server_ref: Mutex::new(None), stop_flag: AtomicBool::new(false), threads: Mutex::new(Vec::new()),
        };

        let resp = handle_jsonrpc(&state, &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).unwrap();
        let tools = resp["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 9);
        let names: Vec<&str> = tools.iter().filter_map(|t| t.get("name").and_then(|v| v.as_str())).collect();
        for expected in [
            "get_pet_status", "notify_pet", "add_note", "list_notes", "delete_note",
            "set_reminder", "list_reminders", "complete_reminder", "switch_pet",
        ] {
            assert!(names.contains(&expected), "Missing tool {}", expected);
        }
        assert!(handle_jsonrpc(&state, &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
