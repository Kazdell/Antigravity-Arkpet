//! OAuth 2.1 + PKCE S256 (RFC 9728, RFC 8414, RFC 7591) Endpoints & HTML Consent.

mod auth_ops;
use std::collections::HashMap;
use std::net::TcpStream;

use base64::engine::general_purpose::{STANDARD as BASE64_STD, URL_SAFE_NO_PAD};
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::core::assistant::{constant_time_eq_str, now_epoch_f64, random_urlsafe_token, RefreshTokenLookup};
pub use crate::core::assistant::is_allowed_oauth_redirect_uri;

pub(super) mod epoch;

use super::http_transport::{
    get_header, parse_query_params, public_origin, read_bounded_body_from_reader,
    send_json, send_oauth_redirect, send_response, url_decode_component, HttpRequest,
};
use super::{mcp_code_mode_tools_schema, McpState};

pub fn pkce_s256(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}


fn oauth_err(
    req: HttpRequest, status: u16, err: &str, desc: Option<&str>, origin_hdr: &str, extra_origins: &[String],
) -> Option<TcpStream> {
    let body = match desc {
        Some(d) => json!({ "error": err, "error_description": d }),
        None => json!({ "error": err }),
    };
    send_json(req, status, &body, origin_hdr, extra_origins, &[])
}

pub(super) fn handle_oauth_protected_resource(
    req: HttpRequest,
    state: &McpState,
    port: u16,
    origin_hdr: &str,
    extra_origins: &[String],
) -> Option<TcpStream> {
    let origin = public_origin(&req, state, port);
    let meta = json!({
        "resource": format!("{}/mcp", origin),
        "authorization_servers": [origin],
        "bearer_methods_supported": ["header"],
        "scopes_supported": [
            "pet:read", "pet:write",
            "ws:read", "ws:write",
            "desktop:read", "desktop:write",
            "bridge:read", "bridge:write",
            "agy:read", "agy:write"
        ],
        "resource_name": "Antigravity Desktop Pet",
    });
    send_json(req, 200, &meta, origin_hdr, extra_origins, &[])
}

pub(super) fn handle_oauth_auth_server_metadata(
    req: HttpRequest,
    state: &McpState,
    port: u16,
    origin_hdr: &str,
    extra_origins: &[String],
) -> Option<TcpStream> {
    let origin = public_origin(&req, state, port);
    let meta = json!({
        "issuer": origin,
        "authorization_endpoint": format!("{}/oauth/authorize", origin),
        "token_endpoint": format!("{}/oauth/token", origin),
        "revocation_endpoint": format!("{}/oauth/revoke", origin),
        "registration_endpoint": format!("{}/oauth/register", origin),
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_methods_supported": ["none", "client_secret_post", "client_secret_basic"],
        "code_challenge_methods_supported": ["S256"],
        "scopes_supported": [
            "pet:read", "pet:write",
            "ws:read", "ws:write",
            "desktop:read", "desktop:write",
            "bridge:read", "bridge:write",
            "agy:read", "agy:write"
        ],
        "client_id_metadata_document_supported": false,
    });
    send_json(req, 200, &meta, origin_hdr, extra_origins, &[])
}

fn default_oauth_client_id(store: &crate::core::assistant::AssistantStore) -> String {
    store
        .get_mcp_config()
        .get("oauthClientId")
        .and_then(|v| v.as_str())
        .unwrap_or("antigravity-pet-mcp")
        .to_string()
}

/// M1 (`L3-01`): Fail-closed redirect_uri binding check.
/// Rejects empty or unregistered `client_id` (except configured default `cfg_cid` with allowlisted URI).
fn validate_client_redirect_uri(state: &McpState, client_id: &str, redirect_uri: &str) -> bool {
    let cid = client_id.trim();
    if cid.is_empty() {
        return false;
    }
    if let Some(client_rec) = state.store.find_oauth_client(cid) {
        return client_rec
            .get("redirect_uris")
            .and_then(|v| v.as_array())
            .is_some_and(|uris| uris.iter().any(|u| u.as_str() == Some(redirect_uri)));
    }
    cid == default_oauth_client_id(state.store.as_ref())
        && is_allowed_oauth_redirect_uri(redirect_uri)
}

pub(super) fn handle_oauth_authorize_get(
    req: HttpRequest,
    state: &McpState,
    port: u16,
    query_str: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> Option<TcpStream> {
    if !state.check_authorize_rate() {
        return oauth_err(req, 429, "too_many_requests", Some("Authorization rate limit exceeded"), origin_hdr, extra_origins);
    }
    let params = parse_query_params(query_str);
    if params.get("response_type").map(|s| s.as_str()) != Some("code") {
        return oauth_err(req, 400, "unsupported_response_type", None, origin_hdr, extra_origins);
    }
    let redirect_uri = params.get("redirect_uri").map(|s| s.as_str()).unwrap_or("");
    if !is_allowed_oauth_redirect_uri(redirect_uri) {
        return oauth_err(req, 400, "invalid_request", Some("Disallowed redirect_uri"), origin_hdr, extra_origins);
    }
    let client_id = params.get("client_id").map(|s| s.as_str()).unwrap_or("");
    if !validate_client_redirect_uri(state, client_id, redirect_uri) {
        return oauth_err(req, 400, "invalid_request", Some("redirect_uri does not match registered client"), origin_hdr, extra_origins);
    }
    let cc = params.get("code_challenge").map(|s| s.trim()).unwrap_or("");
    let ccm = params.get("code_challenge_method").map(|s| s.as_str()).unwrap_or("");
    if cc.is_empty() || ccm != "S256" {
        let st_val = params.get("state").map(|s| s.as_str()).unwrap_or("");
        let mut qp = vec![
            ("error", "invalid_request"),
            ("error_description", "PKCE S256 code_challenge required"),
        ];
        if !st_val.is_empty() {
            qp.push(("state", st_val));
        }
        return send_oauth_redirect(req, redirect_uri, &qp, origin_hdr, extra_origins);
    }
    let origin = public_origin(&req, state, port);
    let html = render_oauth_consent_html(state, &params, &origin, "");
    send_response(
        req,
        200,
        html,
        "text/html; charset=utf-8",
        origin_hdr,
        extra_origins,
        CONSENT_HTML_HEADERS,
    )
}

pub(super) fn handle_oauth_register_post(
    req: HttpRequest,
    state: &McpState,
    content_encoding: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> (u16, Option<TcpStream>) {
    if !origin_hdr.trim().is_empty()
        && super::http_transport::resolve_allowed_origin(origin_hdr, extra_origins).is_none()
    {
        return (403, oauth_err(req, 403, "access_denied", Some("Disallowed Origin"), origin_hdr, extra_origins));
    }
    if !state.check_register_rate() {
        return (429, oauth_err(req, 429, "too_many_requests", Some("Client registration rate limit exceeded"), origin_hdr, extra_origins));
    }
    let raw = match read_bounded_body_from_reader(req.body(), content_encoding) {
        Ok(b) => b,
        Err((st, msg)) => {
            return (st, send_json(req, st, &json!({ "error": msg }), origin_hdr, extra_origins, &[]));
        }
    };
    let Ok(Value::Object(data)) = serde_json::from_slice::<Value>(&raw) else {
        return (400, oauth_err(req, 400, "invalid_client_metadata", None, origin_hdr, extra_origins));
    };
    let Some(uris_val) = data.get("redirect_uris").and_then(|v| v.as_array()) else {
        return (400, oauth_err(req, 400, "invalid_redirect_uri", Some("redirect_uris list is required"), origin_hdr, extra_origins));
    };
    let clean_uris: Vec<String> = uris_val
        .iter()
        .filter_map(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if clean_uris.is_empty() || !clean_uris.iter().all(|u| is_allowed_oauth_redirect_uri(u)) {
        return (400, oauth_err(req, 400, "invalid_redirect_uri", Some("Only Google OAuth or localhost redirect URIs are allowed"), origin_hdr, extra_origins));
    }
    let auth_method = match data
        .get("token_endpoint_auth_method")
        .and_then(|v| v.as_str())
        .unwrap_or("none")
        .trim()
    {
        m @ ("none" | "client_secret_post" | "client_secret_basic") => m,
        _ => "none",
    };
    let client_id = format!("pet_cli_{}", random_urlsafe_token(12));
    let client_secret = if auth_method == "none" {
        String::new()
    } else {
        random_urlsafe_token(24)
    };
    let now = now_epoch_f64();
    let client_name: String = data
        .get("client_name")
        .and_then(|v| v.as_str())
        .unwrap_or("Gemini MCP Client")
        .chars()
        .take(120)
        .collect();
    let mut rec = json!({
        "client_id": client_id,
        "client_name": client_name,
        "redirect_uris": clean_uris,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": auth_method,
        "client_id_issued_at": now as i64,
        "createdAt": now,
    });
    if !client_secret.is_empty() {
        rec["client_secret"] = Value::String(client_secret);
        rec["client_secret_expires_at"] = json!(0);
    }
    if let Err(msg) = state.store.register_oauth_client(rec.clone()) {
        return (429, oauth_err(req, 429, "too_many_requests", Some(&msg), origin_hdr, extra_origins));
    }
    if let Some(obj) = rec.as_object_mut() {
        obj.remove("createdAt");
    }
    (201, send_json(req, 201, &rec, origin_hdr, extra_origins, &[]))
}

pub(super) fn handle_oauth_authorize_post(
    req: HttpRequest,
    state: &McpState,
    port: u16,
    content_encoding: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> (u16, Option<TcpStream>) {
    if !state.check_authorize_rate() {
        return (429, oauth_err(req, 429, "too_many_requests", Some("Authorization rate limit exceeded"), origin_hdr, extra_origins));
    }
    let raw = match read_bounded_body_from_reader(req.body(), content_encoding) {
        Ok(b) => b,
        Err((st, msg)) => {
            return (st, send_json(req, st, &json!({ "error": msg }), origin_hdr, extra_origins, &[]));
        }
    };
    let form = parse_query_params(&String::from_utf8_lossy(&raw));
    let redirect_uri = form.get("redirect_uri").map(|s| s.as_str()).unwrap_or("");
    if !is_allowed_oauth_redirect_uri(redirect_uri) {
        return (400, send_json(
            req,
            400,
            &json!({ "error": "invalid_request", "error_description": "Disallowed redirect_uri" }),
            origin_hdr,
            extra_origins,
            &[],
        ));
    }
    let client_id = form.get("client_id").map(|s| s.as_str()).unwrap_or("");
    if !validate_client_redirect_uri(state, client_id, redirect_uri) {
        return (400, send_json(
            req,
            400,
            &json!({ "error": "invalid_request", "error_description": "redirect_uri does not match registered client" }),
            origin_hdr,
            extra_origins,
            &[],
        ));
    }
    let cc = form.get("code_challenge").map(|s| s.trim()).unwrap_or("");
    let ccm = form.get("code_challenge_method").map(|s| s.as_str()).unwrap_or("");
    if cc.is_empty() || ccm != "S256" {
        return (400, send_json(
            req,
            400,
            &json!({ "error": "invalid_request", "error_description": "PKCE S256 code_challenge required" }),
            origin_hdr,
            extra_origins,
            &[],
        ));
    }
    let origin = public_origin(&req, state, port);
    let csrf_valid = form
        .get("csrf")
        .map(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .is_some_and(|tok| state.consume_csrf(tok));
    if !csrf_valid {
        let html = render_oauth_consent_html(state, &form, &origin, "Authorization session expired. Please retry.");
        return (400, send_response(req, 400, html, "text/html; charset=utf-8", origin_hdr, extra_origins, CONSENT_HTML_HEADERS));
    }
    let state_param = form.get("state").map(|s| s.as_str()).unwrap_or("");
    if form.get("decision").map(|s| s.as_str()) != Some("approve") {
        let mut qp = vec![
            ("error", "access_denied"),
            ("error_description", "User denied access"),
        ];
        if !state_param.is_empty() {
            qp.push(("state", state_param));
        }
        return (303, send_oauth_redirect(req, redirect_uri, &qp, origin_hdr, extra_origins));
    }
    let src_key = state.client_source_key(&req);
    if !state.check_passcode_rate_limit_for(&src_key) {
        let html = render_oauth_consent_html(state, &form, &origin, "Too many failed attempts. Please wait 60 seconds.");
        return (429, send_response(req, 429, html, "text/html; charset=utf-8", origin_hdr, extra_origins, CONSENT_HTML_HEADERS));
    }
    let passcode_valid = form
        .get("passcode")
        .map(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .is_some_and(|p| state.store.verify_passcode(p));
    state.record_passcode_result_for(&src_key, passcode_valid);
    if !passcode_valid {
        let html = render_oauth_consent_html(state, &form, &origin, "Invalid Access Token / Passcode.");
        return (403, send_response(req, 403, html, "text/html; charset=utf-8", origin_hdr, extra_origins, CONSENT_HTML_HEADERS));
    }
    let code = state.store.create_auth_code(
        form.get("client_id").map(|s| s.as_str()).unwrap_or(""),
        redirect_uri,
        form.get("scope").map(|s| s.as_str()).filter(|s| !s.trim().is_empty()).unwrap_or(crate::core::assistant::AssistantStore::full_mcp_oauth_scope()),
        form.get("code_challenge").map(|s| s.as_str()).unwrap_or(""),
        form.get("code_challenge_method").map(|s| s.as_str()).unwrap_or(""),
        form.get("resource").map(|s| s.as_str()).unwrap_or(""),
    );
    let mut qp = vec![("code", code.as_str())];
    if !state_param.is_empty() {
        qp.push(("state", state_param));
    }
    (303, send_oauth_redirect(req, redirect_uri, &qp, origin_hdr, extra_origins))
}

fn extract_basic_client_creds(
    auth_hdr: &str,
    client_id: &mut String,
    client_secret: &mut String,
) -> bool {
    if auth_hdr.len() <= 6 || !auth_hdr[..6].eq_ignore_ascii_case("basic ") {
        return true;
    }
    let Ok(decoded) = BASE64_STD.decode(auth_hdr[6..].trim()) else {
        return false;
    };
    let s = String::from_utf8_lossy(&decoded);
    if let Some((bid, bsec)) = s.split_once(':') {
        if client_id.is_empty() {
            *client_id = url_decode_component(bid);
        }
        if client_secret.is_empty() {
            *client_secret = url_decode_component(bsec);
        }
    }
    true
}

fn handle_auth_code_grant(
    req: HttpRequest,
    state: &McpState,
    params: &HashMap<String, String>,
    client_id: &str,
    client_secret: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> (u16, Option<TcpStream>) {
    let code = params.get("code").map(|s| s.as_str()).unwrap_or("");
    let Some(rec) = state.store.consume_auth_code(code) else {
        return (400, send_json(
            req,
            400,
            &json!({ "error": "invalid_grant", "error_description": "Invalid or expired authorization code" }),
            origin_hdr,
            extra_origins,
            &[],
        ));
    };
    let rec_cid = rec.get("client_id").and_then(|v| v.as_str()).unwrap_or("");
    if rec_cid.is_empty() || client_id.is_empty() || rec_cid != client_id {
        return (400, send_json(
            req,
            400,
            &json!({ "error": "invalid_grant", "error_description": "client_id mismatch" }),
            origin_hdr,
            extra_origins,
            &[],
        ));
    }
    let rec_ruri = rec.get("redirect_uri").and_then(|v| v.as_str()).unwrap_or("");
    let ruri_ok = match params.get("redirect_uri").map(|s| s.as_str()) {
        Some(param_ruri) => !rec_ruri.is_empty() && param_ruri == rec_ruri,
        None => {
            // OAuth 2.1: omitting redirect_uri is only valid if client has a single bound redirect_uri.
            state.store.find_oauth_client(rec_cid)
                .and_then(|c| c.get("redirect_uris").and_then(|v| v.as_array()).map(|a| a.len() == 1))
                .unwrap_or(false)
        }
    };
    if !ruri_ok {
        return (400, send_json(
            req,
            400,
            &json!({ "error": "invalid_grant", "error_description": "redirect_uri mismatch" }),
            origin_hdr,
            extra_origins,
            &[],
        ));
    }
    let eff_cid = rec_cid;

    let challenge = rec.get("code_challenge").and_then(|v| v.as_str()).unwrap_or("");
    let ccm = rec.get("code_challenge_method").and_then(|v| v.as_str()).unwrap_or("");
    let verifier = params.get("code_verifier").map(|s| s.trim()).unwrap_or("");
    let pkce_s256_ok = ccm == "S256"
        && !challenge.is_empty()
        && !verifier.is_empty()
        && constant_time_eq_str(&pkce_s256(verifier), challenge);
    if !pkce_s256_ok {
        return (400, send_json(
            req,
            400,
            &json!({ "error": "invalid_grant", "error_description": "PKCE verification failed" }),
            origin_hdr,
            extra_origins,
            &[],
        ));
    }

    let src_key = state.client_source_key(&req);
    if !verify_oauth_client_checked(state, &src_key, eff_cid, client_secret, true) {
        return (401, send_json(req, 401, &json!({ "error": "invalid_client" }), origin_hdr, extra_origins, &[]));
    }

    let scope = rec
        .get("scope")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(crate::core::assistant::AssistantStore::full_mcp_oauth_scope());
    let tok_resp = state.store.create_token_pair(eff_cid, scope);
    (200, send_json(req, 200, &tok_resp, origin_hdr, extra_origins, &[]))
}

pub(super) fn handle_oauth_token_post(
    req: HttpRequest,
    state: &McpState,
    content_encoding: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> (u16, Option<TcpStream>) {
    let ctype = get_header(&req, "Content-Type").to_ascii_lowercase();
    let auth_hdr = get_header(&req, "Authorization");
    if !state.check_token_rate() {
        return (429, oauth_err(req, 429, "too_many_requests", Some("Token request rate limit exceeded"), origin_hdr, extra_origins));
    }
    let raw = match read_bounded_body_from_reader(req.body(), content_encoding) {
        Ok(b) => b,
        Err((st, msg)) => {
            return (st, send_json(req, st, &json!({ "error": msg }), origin_hdr, extra_origins, &[]));
        }
    };
    let params: HashMap<String, String> = if ctype.contains("application/json") {
        let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&raw) else {
            return (400, send_json(req, 400, &json!({ "error": "invalid_request" }), origin_hdr, extra_origins, &[]));
        };
        obj.into_iter()
            .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string())))
            .collect()
    } else {
        parse_query_params(&String::from_utf8_lossy(&raw))
    };

    let mut client_id = params.get("client_id").map(|s| s.trim().to_string()).unwrap_or_default();
    let mut client_secret = params.get("client_secret").map(|s| s.trim().to_string()).unwrap_or_default();
    if !extract_basic_client_creds(&auth_hdr, &mut client_id, &mut client_secret) {
        return (401, send_json(req, 401, &json!({ "error": "invalid_client" }), origin_hdr, extra_origins, &[]));
    }

    let grant_type = params.get("grant_type").map(|s| s.trim()).unwrap_or("");
    match grant_type {
        "authorization_code" => {
            handle_auth_code_grant(req, state, &params, &client_id, &client_secret, origin_hdr, extra_origins)
        }
        "refresh_token" => {
            let ref_tok = params.get("refresh_token").map(|s| s.trim()).unwrap_or("");
            if ref_tok.is_empty() {
                return (400, send_json(req, 400, &json!({ "error": "invalid_request" }), origin_hdr, extra_origins, &[]));
            }
            let stored_cid = match state.store.lookup_refresh_token_client(ref_tok) {
                RefreshTokenLookup::Valid(cid) => cid,
                RefreshTokenLookup::StaleEpoch => {
                    return (400, epoch::send_refresh_epoch_expired(req, origin_hdr, extra_origins));
                }
                RefreshTokenLookup::NotFound => {
                    return (400, send_json(
                        req,
                        400,
                        &json!({ "error": "invalid_grant", "error_description": "Invalid refresh token" }),
                        origin_hdr,
                        extra_origins,
                        &[],
                    ));
                }
            };
            let src_key = state.client_source_key(&req);
            if stored_cid.is_empty() || client_id.is_empty() || client_id != stored_cid {
                return (401, send_json(req, 401, &json!({ "error": "invalid_client" }), origin_hdr, extra_origins, &[]));
            }
            if !verify_oauth_client_checked(state, &src_key, &stored_cid, &client_secret, true) {
                return (401, send_json(req, 401, &json!({ "error": "invalid_client" }), origin_hdr, extra_origins, &[]));
            }
            let eff_cid = stored_cid.as_str();
            match state.store.refresh_access_token(ref_tok, eff_cid) {
                Some(tok_resp) => (200, send_json(req, 200, &tok_resp, origin_hdr, extra_origins, &[])),
                None => (400, send_json(
                    req,
                    400,
                    &json!({ "error": "invalid_grant", "error_description": "Invalid refresh token" }),
                    origin_hdr,
                    extra_origins,
                    &[],
                )),
            }
        }
        _ => (400, send_json(
            req,
            400,
            &json!({ "error": "unsupported_grant_type" }),
            origin_hdr,
            extra_origins,
            &[],
        )),
    }
}

/// P04 (RFC 7009): OAuth 2.0 Token Revocation endpoint (`POST /oauth/revoke`).
/// Always returns 200 OK per RFC 7009 even when token is unknown or already revoked.
pub(super) fn handle_oauth_revoke_post(
    req: HttpRequest,
    state: &McpState,
    content_encoding: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> (u16, Option<TcpStream>) {
    let ctype = get_header(&req, "Content-Type").to_ascii_lowercase();
    if !state.check_token_rate() {
        return (
            429,
            oauth_err(req, 429, "too_many_requests", Some("Revoke request rate limit exceeded"), origin_hdr, extra_origins),
        );
    }
    let raw = match read_bounded_body_from_reader(req.body(), content_encoding) {
        Ok(b) => b,
        Err((st, msg)) => {
            return (st, send_json(req, st, &json!({ "error": msg }), origin_hdr, extra_origins, &[]));
        }
    };
    let params: HashMap<String, String> = if ctype.contains("application/json") {
        serde_json::from_slice::<Value>(&raw)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .map(|obj| obj.into_iter().filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string()))).collect())
            .unwrap_or_default()
    } else {
        parse_query_params(&String::from_utf8_lossy(&raw))
    };
    let auth_hdr = get_header(&req, "Authorization");
    let mut client_id = params.get("client_id").map(|s| s.trim().to_string()).unwrap_or_default();
    let mut client_secret = params.get("client_secret").map(|s| s.trim().to_string()).unwrap_or_default();
    let bearer_authed = auth_hdr.len() > 7
        && auth_hdr[..7].eq_ignore_ascii_case("bearer ")
        && state.store.verify_bearer_token(auth_hdr[7..].trim()).is_some();
    if !bearer_authed {
        if !extract_basic_client_creds(&auth_hdr, &mut client_id, &mut client_secret) {
            return (401, send_json(req, 401, &json!({ "error": "invalid_client" }), origin_hdr, extra_origins, &[]));
        }
        let src_key = state.client_source_key(&req);
        if client_id.is_empty()
            || !verify_oauth_client_checked(state, &src_key, &client_id, &client_secret, false)
        {
            return (401, send_json(req, 401, &json!({ "error": "invalid_client" }), origin_hdr, extra_origins, &[]));
        }
    }
    let token = params.get("token").map(|s| s.trim()).unwrap_or("");
    if !token.is_empty() && state.store.revoke_oauth_token(token) {
        state.bump_status_seq();
    }
    (200, send_json(req, 200, &json!({ "ok": true, "revoked": true }), origin_hdr, extra_origins, &[]))
}


/// M1 (`L3-04` & `L3-14`): Fail-closed OAuth 2.1 client authentication.
/// - Confidential DCR client (non-empty stored `client_secret`): MUST present matching secret.
/// - Public DCR client (empty stored `client_secret`): allowed when secret is empty.
/// - Default `cfg_cid`: empty secret allowed ONLY when `pkce_s256_verified == true`;
///   non-empty secret is verified through `passcode_rate_limit`.
pub(super) fn verify_oauth_client_checked(
    state: &McpState,
    source_key: &str,
    client_id: &str,
    client_secret: &str,
    pkce_s256_verified: bool,
) -> bool {
    let cid = client_id.trim();
    if cid.is_empty() {
        return false;
    }
    if let Some(dcr) = state.store.find_oauth_client(cid) {
        let stored_sec = dcr.get("client_secret").and_then(|v| v.as_str()).unwrap_or("");
        if stored_sec.is_empty() {
            return client_secret.is_empty();
        }
        return !client_secret.is_empty() && constant_time_eq_str(client_secret, stored_sec);
    }
    let cfg_cid = default_oauth_client_id(state.store.as_ref());
    if cid != cfg_cid {
        return false;
    }
    if client_secret.is_empty() {
        return pkce_s256_verified;
    }
    if !state.check_passcode_rate_limit_for(source_key) {
        return false;
    }
    let ok = state.store.verify_passcode(client_secret);
    state.record_passcode_result_for(source_key, ok);
    ok
}

#[cfg(test)]
pub(super) fn verify_oauth_client(
    store: &crate::core::assistant::AssistantStore,
    client_id: &str,
    client_secret: &str,
) -> bool {
    let cid = client_id.trim();
    if cid.is_empty() {
        return false;
    }
    if let Some(dcr) = store.find_oauth_client(cid) {
        let stored_sec = dcr.get("client_secret").and_then(|v| v.as_str()).unwrap_or("");
        if stored_sec.is_empty() {
            return client_secret.is_empty();
        }
        return !client_secret.is_empty() && constant_time_eq_str(client_secret, stored_sec);
    }
    cid == default_oauth_client_id(store)
        && !client_secret.is_empty()
        && store.verify_passcode(client_secret)
}

mod html;
use self::html::*;
