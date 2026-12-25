use std::io::Read;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use flate2::read::GzDecoder;
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, StatusCode};

use crate::core::assistant::{now_epoch_f64, random_urlsafe_token};

use super::oauth::{
    encode_query_params, handle_oauth_auth_server_metadata, handle_oauth_authorize_get,
    handle_oauth_authorize_post, handle_oauth_protected_resource, handle_oauth_register_post,
    handle_oauth_token_post,
};
use super::sse::{spawn_mcp_sse_stream, SseSlotGuard};
use super::tools::handle_jsonrpc_with_session;
use super::{lock_mutex, McpState};

pub const MAX_BODY_BYTES: usize = 262_144; // 256 KB (OAuth & public routes)
pub const MAX_MCP_AUTH_BODY_BYTES: usize = 2 * 1024 * 1024; // 2 MB (authenticated /mcp)

// ---------- Security & Validation Helpers ----------

fn is_valid_label(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub(super) fn is_valid_cf_host(hostname: &str) -> bool {
    hostname.strip_suffix(".trycloudflare.com").is_some_and(is_valid_label)
}

pub fn extract_hostname(host_header: &str) -> String {
    let h = host_header.trim().to_ascii_lowercase();
    if h.starts_with('[') {
        if let Some(end) = h.find(']') {
            return h[..=end].to_string();
        }
    }
    if let Some((hostname, port)) = h.rsplit_once(':') {
        if port.bytes().all(|b| b.is_ascii_digit()) {
            return hostname.to_string();
        }
    }
    h
}

fn split_host_and_validate_port(host: &str) -> Option<&str> {
    if host.starts_with('[') {
        let end = host.find(']')?;
        let after = &host[end + 1..];
        if !after.is_empty() {
            let port = after.strip_prefix(':')?;
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
        }
        return Some(&host[..=end]);
    }
    if let Some((h, port)) = host.rsplit_once(':') {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        return Some(h);
    }
    Some(host)
}

pub fn is_valid_mcp_host(host_header: &str, allow_tunnel: bool, extra_hosts: &[String]) -> bool {
    let host = host_header.trim().to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    let Some(hostname) = split_host_and_validate_port(&host) else {
        return false;
    };
    if matches!(hostname, "127.0.0.1" | "localhost" | "[::1]") {
        return true;
    }
    allow_tunnel
        && extra_hosts
            .iter()
            .any(|eh| !eh.is_empty() && hostname == eh.trim().to_ascii_lowercase())
}

fn is_allowed_http_origin(lower: &str) -> bool {
    let Some(rest) = lower.strip_prefix("http://").filter(|r| !r.contains('/') && !r.contains('@')) else {
        return false;
    };
    matches!(extract_hostname(rest).as_str(), "127.0.0.1" | "localhost" | "[::1]")
}

pub fn resolve_allowed_origin(origin_header: &str, extra_origins: &[String]) -> Option<String> {
    let origin = origin_header.trim();
    if origin.is_empty() {
        return None;
    }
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
    extra_origins
        .iter()
        .any(|eo| !eo.is_empty() && lower == eo.trim().to_ascii_lowercase())
        .then(|| origin.to_string())
}

pub fn read_bounded_body_from_reader<R: Read>(
    reader: R,
    content_encoding: &str,
) -> Result<Vec<u8>, (u16, &'static str)> {
    read_bounded_body_with_limit(reader, content_encoding, MAX_BODY_BYTES)
}

pub fn read_bounded_body_with_limit<R: Read>(
    reader: R,
    content_encoding: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, (u16, &'static str)> {
    let mut raw = Vec::new();
    reader
        .take((max_bytes + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|_| (400, "Failed to read request body"))?;
    if raw.len() > max_bytes {
        return Err((413, "Payload too large"));
    }

    if content_encoding.trim().eq_ignore_ascii_case("gzip") {
        let mut out = Vec::new();
        GzDecoder::new(&raw[..])
            .take((max_bytes + 1) as u64)
            .read_to_end(&mut out)
            .map_err(|_| (400, "Invalid gzip body"))?;
        if out.len() > max_bytes {
            return Err((413, "Decompressed payload too large"));
        }
        return Ok(out);
    }
    Ok(raw)
}

// ---------- HTTP Response & Request Routing Helpers ----------

pub(super) fn get_header(req: &Request, name: &str) -> String {
    req.headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_string())
        .unwrap_or_default()
}

pub(super) fn public_origin(req: &Request, state: &McpState, bound_port: u16) -> String {
    let mut host_hdr = get_header(req, "Host").trim().to_string();
    let hostname = extract_hostname(&host_hdr);
    let extra_hosts = state.tunnel.allowed_public_hosts(bound_port);
    let behind_matched_tunnel = !hostname.is_empty()
        && extra_hosts
            .iter()
            .any(|eh| !eh.is_empty() && hostname == eh.trim().to_ascii_lowercase());
    let scheme = if behind_matched_tunnel {
        let xf_proto = get_header(req, "X-Forwarded-Proto")
            .split(',')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if xf_proto == "http" || xf_proto == "https" {
            xf_proto
        } else if hostname.ends_with(".ts.net") || hostname.ends_with(".trycloudflare.com") {
            "https".into()
        } else {
            "http".into()
        }
    } else {
        "http".into()
    };
    if !host_hdr.is_empty() {
        if scheme == "https" && host_hdr.ends_with(":443") {
            host_hdr.truncate(host_hdr.len() - 4);
        }
        format!("{}://{}", scheme, host_hdr)
    } else {
        format!("http://127.0.0.1:{}", bound_port)
    }
}

pub(super) fn send_response(
    req: Request,
    status: u16,
    body: Vec<u8>,
    ctype: &str,
    origin_hdr: &str,
    extra_origins: &[String],
    extra_headers: &[(&str, &str)],
) {
    let payload = if *req.method() == Method::Head { Vec::new() } else { body };
    let mut resp = Response::from_data(payload).with_status_code(StatusCode(status));
    let mut add_hdr = |k: &str, v: &str| {
        if let Ok(h) = Header::from_bytes(k, v) {
            resp.add_header(h);
        }
    };
    add_hdr("Content-Type", ctype);
    add_hdr("Cache-Control", "no-store");
    add_hdr("X-Content-Type-Options", "nosniff");
    if let Some(allowed) = resolve_allowed_origin(origin_hdr, extra_origins) {
        add_hdr("Access-Control-Allow-Origin", &allowed);
        add_hdr("Vary", "Origin");
    }
    add_hdr("Access-Control-Allow-Methods", "GET, HEAD, POST, DELETE, OPTIONS");
    add_hdr(
        "Access-Control-Allow-Headers",
        "Authorization, Content-Type, Accept, Mcp-Session-Id, MCP-Protocol-Version, Last-Event-ID, X-API-Key",
    );
    add_hdr("Access-Control-Expose-Headers", "WWW-Authenticate, Mcp-Session-Id");
    for (k, v) in extra_headers {
        add_hdr(k, v);
    }
    let _ = req.respond(resp);
}

pub(super) fn send_json(
    req: Request,
    status: u16,
    val: &Value,
    origin_hdr: &str,
    extra_origins: &[String],
    extra_headers: &[(&str, &str)],
) {
    let bytes = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
    send_response(
        req,
        status,
        bytes,
        "application/json; charset=utf-8",
        origin_hdr,
        extra_origins,
        extra_headers,
    );
}

fn send_err(req: Request, status: u16, msg: &str, origin_hdr: &str, extra_origins: &[String]) {
    send_json(req, status, &json!({ "error": msg }), origin_hdr, extra_origins, &[]);
}

fn send_unauthorized(
    req: Request,
    state: &McpState,
    bound_port: u16,
    origin_hdr: &str,
    extra_origins: &[String],
) {
    let www_auth = format!(
        "Bearer realm=\"antigravity-pet\", resource_metadata=\"{}/.well-known/oauth-protected-resource\"",
        public_origin(&req, state, bound_port)
    );
    let body = json!({ "error": "invalid_token", "error_description": "OAuth Bearer token required" });
    send_json(
        req,
        401,
        &body,
        origin_hdr,
        extra_origins,
        &[("WWW-Authenticate", &www_auth)],
    );
}

pub(super) fn send_oauth_redirect(
    req: Request,
    redirect_uri: &str,
    params: &[(&str, &str)],
    origin_hdr: &str,
    extra_origins: &[String],
) {
    let sep = if redirect_uri.contains('?') { '&' } else { '?' };
    let loc = format!("{}{}{}", redirect_uri, sep, encode_query_params(params));
    send_response(
        req,
        303,
        Vec::new(),
        "text/plain",
        origin_hdr,
        extra_origins,
        &[("Location", &loc)],
    );
}

fn extra_allowed_origins(state: &McpState, origin_hdr: &str) -> Vec<String> {
    if origin_hdr.trim().is_empty() {
        return Vec::new();
    }
    state.store.allowed_origins()
}

fn is_mcp_path(path: &str) -> bool {
    path == "/mcp" || path == "/mcp/"
}

fn handle_get_head(
    req: Request,
    state: &Arc<McpState>,
    port: u16,
    path: &str,
    query_str: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> u16 {
    if path == "/" || path == "/health" {
        send_json(
            req,
            200,
            &json!({ "ok": true, "server": "antigravity-pet-assistant" }),
            origin_hdr,
            extra_origins,
            &[],
        );
        200
    } else if path == "/.well-known/oauth-protected-resource"
        || path.starts_with("/.well-known/oauth-protected-resource/")
    {
        handle_oauth_protected_resource(req, state, port, origin_hdr, extra_origins);
        200
    } else if path == "/.well-known/oauth-authorization-server"
        || path.starts_with("/.well-known/oauth-authorization-server/")
        || path == "/.well-known/openid-configuration"
        || path.starts_with("/.well-known/openid-configuration/")
    {
        handle_oauth_auth_server_metadata(req, state, port, origin_hdr, extra_origins);
        200
    } else if path == "/oauth/authorize" {
        handle_oauth_authorize_get(req, state, port, query_str, origin_hdr, extra_origins);
        200
    } else if is_mcp_path(path) {
        if state.verify_request_token(&req, query_str).is_none() {
            send_unauthorized(req, state, port, origin_hdr, extra_origins);
            return 401;
        }
        let accepts_sse = get_header(&req, "Accept")
            .to_ascii_lowercase()
            .contains("text/event-stream");
        if *req.method() == Method::Get && accepts_sse {
            let sess = get_header(&req, "Mcp-Session-Id").trim().to_string();
            if !sess.is_empty() && !lock_mutex(&state.active_sessions).contains_key(&sess) {
                send_err(req, 404, "Session not found or expired", origin_hdr, extra_origins);
                return 404;
            }
            let Some(guard) = SseSlotGuard::try_acquire(state) else {
                send_err(req, 429, "Too many concurrent SSE streams", origin_hdr, extra_origins);
                return 429;
            };
            spawn_mcp_sse_stream(
                req,
                Arc::clone(state),
                sess,
                guard,
                origin_hdr.to_string(),
                extra_origins.to_vec(),
            );
            200
        } else {
            send_err(req, 405, "Use POST /mcp for JSON-RPC requests", origin_hdr, extra_origins);
            405
        }
    } else {
        send_err(req, 404, "Not found", origin_hdr, extra_origins);
        404
    }
}

pub(super) fn handle_post_mcp_body(
    state: &McpState,
    session_hdr: &str,
    body: &Value,
    scopes: &[String],
) -> (u16, Option<Value>, Option<String>) {
    let sess_trimmed = session_hdr.trim();
    if let Some(arr) = body.as_array() {
        let has_init = arr
            .iter()
            .any(|i| i.get("method").and_then(|v| v.as_str()) == Some("initialize"));
        if !has_init && !sess_trimmed.is_empty() && !lock_mutex(&state.active_sessions).contains_key(sess_trimmed) {
            let err = json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32001, "message": "Session not found or expired" }
            });
            return (404, Some(err), None);
        }
        let init_sid = if has_init {
            let sid = if sess_trimmed.is_empty() {
                format!("pet_{}", random_urlsafe_token(8))
            } else {
                sess_trimmed.to_string()
            };
            let now = now_epoch_f64();
            let prev = lock_mutex(&state.active_sessions).insert(sid.clone(), now);
            if prev.is_none_or(|t| now - t > 300.0) {
                state.store.record_mcp_session(&sid);
            }
            Some(sid)
        } else {
            None
        };
        let eff_sess = init_sid.as_deref().unwrap_or(sess_trimmed);
        let responses: Vec<Value> = arr
            .iter()
            .filter(|i| i.is_object())
            .filter_map(|i| handle_jsonrpc_with_session(state, i, scopes, eff_sess))
            .collect();
        if responses.is_empty() {
            return (202, None, init_sid);
        }
        return (200, Some(Value::Array(responses)), init_sid);
    }
    if !body.is_object() {
        let err = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32600, "message": "Invalid Request" } });
        return (400, Some(err), None);
    }
    let is_init = body.get("method").and_then(|v| v.as_str()) == Some("initialize");
    if !is_init && !sess_trimmed.is_empty() && !lock_mutex(&state.active_sessions).contains_key(sess_trimmed) {
        let req_id = body.get("id").cloned().unwrap_or(Value::Null);
        let err = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32001, "message": "Session not found or expired" }
        });
        return (404, Some(err), None);
    }
    let sess_id = if sess_trimmed.is_empty() {
        format!("pet_{}", random_urlsafe_token(8))
    } else {
        sess_trimmed.to_string()
    };
    if is_init {
        let now = now_epoch_f64();
        let prev = lock_mutex(&state.active_sessions).insert(sess_id.clone(), now);
        if prev.is_none_or(|t| now - t > 300.0) {
            state.store.record_mcp_session(&sess_id);
        }
    }
    match handle_jsonrpc_with_session(state, body, scopes, &sess_id) {
        None => (202, None, None),
        Some(resp) if is_init => (200, Some(resp), Some(sess_id)),
        Some(resp) => (200, Some(resp), None),
    }
}

fn count_tool_calls(body: &Value) -> usize {
    if let Some(arr) = body.as_array() {
        arr.iter()
            .filter(|i| i.get("method").and_then(|v| v.as_str()) == Some("tools/call"))
            .count()
    } else if body.get("method").and_then(|v| v.as_str()) == Some("tools/call") {
        1
    } else {
        0
    }
}

fn handle_post_mcp(
    mut req: Request,
    state: &McpState,
    port: u16,
    query_str: &str,
    content_encoding: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> u16 {
    let Some(scopes) = state.verify_request_token(&req, query_str) else {
        send_unauthorized(req, state, port, origin_hdr, extra_origins);
        return 401;
    };
    let session_hdr = get_header(&req, "Mcp-Session-Id");
    let raw = match read_bounded_body_with_limit(req.as_reader(), content_encoding, MAX_MCP_AUTH_BODY_BYTES) {
        Ok(b) => b,
        Err((st, msg)) => {
            send_err(req, st, msg, origin_hdr, extra_origins);
            return st;
        }
    };
    let Ok(body) = serde_json::from_slice::<Value>(&raw) else {
        let err = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } });
        send_json(req, 400, &err, origin_hdr, extra_origins, &[]);
        return 400;
    };
    if let Err((rate_msg, retry_after)) = state.check_tool_cmd_rate(&session_hdr, count_tool_calls(&body)) {
        let req_id = body.get("id").cloned().unwrap_or(Value::Null);
        let err = json!({ "jsonrpc": "2.0", "id": req_id, "error": { "code": -32029, "message": rate_msg } });
        let retry_hdr = retry_after.to_string();
        send_json(req, 429, &err, origin_hdr, extra_origins, &[("Retry-After", retry_hdr.as_str())]);
        return 429;
    }
    let (status, resp_opt, new_sess) = handle_post_mcp_body(state, &session_hdr, &body, &scopes);
    match (resp_opt, new_sess) {
        (None, _) => send_response(req, status, Vec::new(), "text/plain", origin_hdr, extra_origins, &[]),
        (Some(resp), Some(sid)) => {
            send_json(req, status, &resp, origin_hdr, extra_origins, &[("Mcp-Session-Id", &sid)]);
        }
        (Some(resp), None) => send_json(req, status, &resp, origin_hdr, extra_origins, &[]),
    }
    status
}

pub(super) fn handle_http_request(req: Request, state: &Arc<McpState>) {
    let origin_hdr = get_header(&req, "Origin");
    let host_hdr = get_header(&req, "Host");
    let extra_origins = extra_allowed_origins(state, &origin_hdr);
    let port = state.bound_port.load(Ordering::Relaxed);
    let allow_tun = state.tunnel.is_any_tunnel_allowed(port);
    let extra_hosts = state.tunnel.allowed_public_hosts(port);

    if !is_valid_mcp_host(&host_hdr, allow_tun, &extra_hosts) {
        let safe_host: String = host_hdr.chars().take(64).collect();
        state.record_access_log(
            req.method().as_str(),
            &format!("{} [Host:{}]", req.url(), safe_host),
            403,
        );
        return send_err(req, 403, "Forbidden: invalid Host header", &origin_hdr, &extra_origins);
    }

    let url = req.url().to_string();
    let method_str = req.method().as_str().to_string();
    let (path_str, query_str) = url.split_once('?').unwrap_or((&url, ""));
    let path = path_str.to_string();
    let query = query_str.to_string();

    let status = match req.method() {
        Method::Options => {
            send_response(req, 204, Vec::new(), "text/plain", &origin_hdr, &extra_origins, &[]);
            204
        }
        Method::Get | Method::Head => handle_get_head(req, state, port, &path, &query, &origin_hdr, &extra_origins),
        Method::Delete => {
            if is_mcp_path(&path) && state.verify_request_token(&req, &query).is_none() {
                send_unauthorized(req, state, port, &origin_hdr, &extra_origins);
                401
            } else if is_mcp_path(&path) {
                let sess = get_header(&req, "Mcp-Session-Id");
                if !sess.trim().is_empty() {
                    lock_mutex(&state.active_sessions).remove(sess.trim());
                    state.store.remove_mcp_session(sess.trim());
                    state.sse_wake_cv.notify_all();
                }
                send_response(req, 204, Vec::new(), "text/plain", &origin_hdr, &extra_origins, &[]);
                204
            } else {
                send_response(req, 404, Vec::new(), "text/plain", &origin_hdr, &extra_origins, &[]);
                404
            }
        }
        Method::Post => {
            let enc = get_header(&req, "Content-Encoding");
            match path.as_str() {
                "/oauth/register" => handle_oauth_register_post(req, state, &enc, &origin_hdr, &extra_origins),
                "/oauth/authorize" => handle_oauth_authorize_post(req, state, port, &enc, &origin_hdr, &extra_origins),
                "/oauth/token" => handle_oauth_token_post(req, state, &enc, &origin_hdr, &extra_origins),
                "/mcp" | "/mcp/" | "/" => handle_post_mcp(req, state, port, &query, &enc, &origin_hdr, &extra_origins),
                _ => {
                    send_err(req, 404, "Not found", &origin_hdr, &extra_origins);
                    404
                }
            }
        }
        _ => {
            send_err(req, 405, "Method not allowed", &origin_hdr, &extra_origins);
            405
        }
    };

    if is_mcp_path(&path) || path == "/" || path.starts_with("/oauth/") || path.starts_with("/.well-known/") {
        state.record_access_log(&method_str, &url, status);
    }
}
