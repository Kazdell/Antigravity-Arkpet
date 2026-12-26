use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::core::assistant::{now_epoch_f64, random_urlsafe_token};

use super::http_transport::{
    get_header, is_valid_mcp_host, read_bounded_body_with_limit,
    send_err, send_json, send_response, send_unauthorized, HttpRequest,
    MAX_BODY_BYTES, MAX_MCP_AUTH_BODY_BYTES,
};
use super::oauth::{
    handle_oauth_auth_server_metadata, handle_oauth_authorize_get,
    handle_oauth_authorize_post, handle_oauth_protected_resource, handle_oauth_register_post,
    handle_oauth_token_post,
};
use super::sse::{spawn_mcp_sse_stream, SseSlotGuard};
use super::code_mode::handle_jsonrpc_with_session;
use super::{lock_mutex, McpState};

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
    req: HttpRequest,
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
        if req.method().eq_ignore_ascii_case("GET") && accepts_sse {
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

fn is_valid_session_id(sid: &str) -> bool {
    (1..=128).contains(&sid.len())
        && sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn rehydrate_or_init_session(state: &McpState, sid: &str) {
    let now = now_epoch_f64();
    let mut active_sessions = lock_mutex(&state.active_sessions);
    let prev = active_sessions.get(sid).copied();
    prune_and_insert_session(&mut active_sessions, sid, now);
    drop(active_sessions);
    if prev.is_none_or(|t| now - t > 300.0) {
        state.store.record_mcp_session(sid);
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
        let mut rehydrated_sid = None;
        if !has_init && !sess_trimmed.is_empty() && !lock_mutex(&state.active_sessions).contains_key(sess_trimmed) {
            if state.store.mcp_stateless_fallback() {
                if !is_valid_session_id(sess_trimmed) {
                    let err = json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32600, "message": "Invalid Mcp-Session-Id" }
                    });
                    return (400, Some(err), None);
                }
                rehydrate_or_init_session(state, sess_trimmed);
                rehydrated_sid = Some(sess_trimmed.to_string());
            } else {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32001, "message": "Session not found or expired" }
                });
                return (404, Some(err), None);
            }
        }
        let init_sid = if has_init {
            let sid = if sess_trimmed.is_empty() {
                format!("pet_{}", random_urlsafe_token(8))
            } else {
                sess_trimmed.to_string()
            };
            rehydrate_or_init_session(state, &sid);
            Some(sid)
        } else {
            None
        };
        let out_sid = init_sid.or(rehydrated_sid);
        let eff_sess = out_sid.as_deref().unwrap_or(sess_trimmed);
        let responses: Vec<Value> = arr
            .iter()
            .filter(|i| i.is_object())
            .filter_map(|i| handle_jsonrpc_with_session(state, i, scopes, eff_sess))
            .collect();
        if responses.is_empty() {
            return (202, None, out_sid);
        }
        return (200, Some(Value::Array(responses)), out_sid);
    }
    if !body.is_object() {
        let err = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32600, "message": "Invalid Request" } });
        return (400, Some(err), None);
    }
    let is_init = body.get("method").and_then(|v| v.as_str()) == Some("initialize");
    let mut rehydrated_sid = None;
    if !is_init && !sess_trimmed.is_empty() && !lock_mutex(&state.active_sessions).contains_key(sess_trimmed) {
        let req_id = body.get("id").cloned().unwrap_or(Value::Null);
        if state.store.mcp_stateless_fallback() {
            if !is_valid_session_id(sess_trimmed) {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32600, "message": "Invalid Mcp-Session-Id" }
                });
                return (400, Some(err), None);
            }
            rehydrate_or_init_session(state, sess_trimmed);
            rehydrated_sid = Some(sess_trimmed.to_string());
        } else {
            let err = json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32001, "message": "Session not found or expired" }
            });
            return (404, Some(err), None);
        }
    }
    let sess_id = if is_init {
        let sid = if sess_trimmed.is_empty() {
            format!("pet_{}", random_urlsafe_token(8))
        } else {
            sess_trimmed.to_string()
        };
        rehydrate_or_init_session(state, &sid);
        sid
    } else {
        sess_trimmed.to_string()
    };
    let out_sid = if is_init {
        Some(sess_id.clone())
    } else {
        rehydrated_sid
    };
    match handle_jsonrpc_with_session(state, body, scopes, &sess_id) {
        None => (202, None, out_sid),
        Some(resp) => (200, Some(resp), out_sid),
    }
}

fn prune_and_insert_session(
    sessions: &mut std::collections::HashMap<String, f64>,
    sid: &str,
    now: f64,
) {
    const MAX_RAM_SESSIONS: usize = 128;
    const RAM_SESSION_TTL_SEC: f64 = 86_400.0;
    sessions.retain(|_, ts| now - *ts <= RAM_SESSION_TTL_SEC);
    if !sessions.contains_key(sid) && sessions.len() >= MAX_RAM_SESSIONS {
        if let Some(oldest_k) = sessions
            .iter()
            .min_by(|a, b| a.1.total_cmp(b.1))
            .map(|(k, _)| k.clone())
        {
            sessions.remove(&oldest_k);
        }
    }
    sessions.insert(sid.to_string(), now);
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
    req: HttpRequest,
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
    let raw = match read_bounded_body_with_limit(req.body(), content_encoding, MAX_MCP_AUTH_BODY_BYTES) {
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

pub(super) fn route_max_body_bytes(method: &str, url: &str) -> usize {
    if method.eq_ignore_ascii_case("POST") {
        let path = url.split_once('?').map(|(p, _)| p).unwrap_or(url);
        if matches!(path, "/mcp" | "/mcp/" | "/") {
            return MAX_MCP_AUTH_BODY_BYTES;
        }
    }
    MAX_BODY_BYTES
}

pub(super) fn handle_http_request(req: HttpRequest, state: &Arc<McpState>) {
    let origin_hdr = get_header(&req, "Origin");
    let host_hdr = get_header(&req, "Host");
    let extra_origins = extra_allowed_origins(state, &origin_hdr);
    let port = state.bound_port.load(Ordering::Relaxed);
    let allow_tun = state.tunnel.is_any_tunnel_allowed(port);
    let extra_hosts = state.tunnel.allowed_public_hosts(port);

    if !is_valid_mcp_host(&host_hdr, allow_tun, &extra_hosts) {
        let safe_host: String = host_hdr.chars().take(64).collect();
        state.record_access_log(
            req.method(),
            &format!("{} [Host:{}]", req.url(), safe_host),
            403,
        );
        return send_err(req, 403, "Forbidden: invalid Host header", &origin_hdr, &extra_origins);
    }

    let url = req.url().to_string();
    let method_str = req.method().to_ascii_uppercase();
    let (path_str, query_str) = url.split_once('?').unwrap_or((&url, ""));
    let path = path_str.to_string();
    let query = query_str.to_string();

    let status = match method_str.as_str() {
        "OPTIONS" => {
            send_response(req, 204, Vec::new(), "text/plain", &origin_hdr, &extra_origins, &[]);
            204
        }
        "GET" | "HEAD" => handle_get_head(req, state, port, &path, &query, &origin_hdr, &extra_origins),
        "DELETE" => {
            if is_mcp_path(&path) && state.verify_request_token(&req, &query).is_none() {
                send_unauthorized(req, state, port, &origin_hdr, &extra_origins);
                401
            } else if is_mcp_path(&path) {
                let sess = get_header(&req, "Mcp-Session-Id");
                if !sess.trim().is_empty() {
                    lock_mutex(&state.active_sessions).remove(sess.trim());
                    state.store.remove_mcp_session(sess.trim());
                    let _g = lock_mutex(&state.sse_wake_lock);
                    state.sse_wake_cv.notify_all();
                }
                send_response(req, 204, Vec::new(), "text/plain", &origin_hdr, &extra_origins, &[]);
                204
            } else {
                send_response(req, 404, Vec::new(), "text/plain", &origin_hdr, &extra_origins, &[]);
                404
            }
        }
        "POST" => {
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
