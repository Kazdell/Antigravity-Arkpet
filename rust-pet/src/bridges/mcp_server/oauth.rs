//! OAuth 2.1 + PKCE S256 (RFC 9728, RFC 8414, RFC 7591) Endpoints & HTML Consent.

use std::collections::HashMap;

use base64::engine::general_purpose::{STANDARD as BASE64_STD, URL_SAFE_NO_PAD};
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tiny_http::Request;

use crate::core::assistant::{constant_time_eq_str, now_epoch_f64, random_urlsafe_token};

use super::{
    extract_hostname, get_header, mcp_tools_schema, public_origin, read_bounded_body_from_reader,
    send_json, send_oauth_redirect, send_response, McpState,
};

pub fn pkce_s256(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

pub fn is_allowed_oauth_redirect_uri(uri: &str) -> bool {
    let raw = uri.trim();
    if raw.is_empty() || raw.len() > 2048 {
        return false;
    }
    let Some((scheme_raw, after_scheme)) = raw.split_once("://") else {
        return false;
    };
    let scheme = scheme_raw.to_ascii_lowercase();
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = extract_hostname(authority);
    if host.is_empty() {
        return false;
    }
    if (scheme == "http" || scheme == "https")
        && matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]")
    {
        return true;
    }
    if scheme != "https" {
        return false;
    }
    host == "googleusercontent.com"
        || host.ends_with(".googleusercontent.com")
        || host == "google.com"
        || host.ends_with(".google.com")
        || matches!(host.as_str(), "claude.ai" | "chatgpt.com" | "chat.openai.com")
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(c),
        }
    }
    out
}

fn url_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn url_decode_component(s: &str) -> String {
    let mut bytes = Vec::with_capacity(s.len());
    let raw = s.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            b'+' => {
                bytes.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < raw.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(raw[i + 1]), hex_val(raw[i + 2])) {
                    bytes.push((hi << 4) | lo);
                    i += 3;
                } else {
                    bytes.push(b'%');
                    i += 1;
                }
            }
            b => {
                bytes.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(super) fn parse_query_params(qs: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in qs.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(url_decode_component(k), url_decode_component(v));
    }
    map
}

pub(super) fn encode_query_params(params: &[(&str, &str)]) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", url_encode_component(k), url_encode_component(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn oauth_err(
    req: Request, status: u16, err: &str, desc: Option<&str>, origin_hdr: &str, extra_origins: &[String],
) {
    let body = match desc {
        Some(d) => json!({ "error": err, "error_description": d }),
        None => json!({ "error": err }),
    };
    send_json(req, status, &body, origin_hdr, extra_origins, &[]);
}

pub(super) fn render_oauth_consent_html(
    state: &McpState,
    params: &HashMap<String, String>,
    origin: &str,
    error_msg: &str,
) -> Vec<u8> {
    let csrf = state.issue_csrf();
    let raw_client_id = params
        .get("client_id")
        .filter(|s| !s.is_empty())
        .map(|s| s.as_str())
        .unwrap_or("Gemini App");
    let client_name = state
        .store
        .find_oauth_client(raw_client_id)
        .and_then(|c| c.get("client_name").and_then(|v| v.as_str()).map(str::to_string))
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| raw_client_id.to_string());
    let client_disp = if client_name != raw_client_id {
        format!("{} ({})", client_name, raw_client_id)
    } else {
        raw_client_id.to_string()
    };
    let passcode_configured = state
        .store
        .get_mcp_config()
        .get("passcodeConfigured")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let passcode_hint = if passcode_configured {
        "Enter the MCP Passcode configured in Pet Studio."
    } else {
        "Tip: Paste the Bearer Token from Pet Studio -> Trợ Lý & MCP -> Copy Token."
    };
    let redirect_uri = params.get("redirect_uri").map(|s| s.as_str()).unwrap_or("");
    let scope = params
        .get("scope")
        .filter(|s| !s.is_empty())
        .map(|s| s.as_str())
        .unwrap_or("pet:read pet:write");
    let host_disp = redirect_uri
        .split_once("://")
        .map(|(_, r)| r.split(['/', '?', '#']).next().unwrap_or(redirect_uri))
        .unwrap_or(redirect_uri);
    let err_block = if error_msg.is_empty() {
        String::new()
    } else {
        format!("<div class=\"err\">{}</div>", html_escape(error_msg))
    };

    let hidden_pairs = [
        ("csrf", csrf.as_str()),
        ("client_id", params.get("client_id").map(|s| s.as_str()).unwrap_or("")),
        ("redirect_uri", redirect_uri),
        ("state", params.get("state").map(|s| s.as_str()).unwrap_or("")),
        ("scope", scope),
        ("code_challenge", params.get("code_challenge").map(|s| s.as_str()).unwrap_or("")),
        ("code_challenge_method", params.get("code_challenge_method").map(|s| s.as_str()).unwrap_or("")),
        ("resource", params.get("resource").map(|s| s.as_str()).unwrap_or("")),
    ];
    let hidden_fields: String = hidden_pairs
        .iter()
        .map(|(k, v)| {
            format!(
                "<input type=\"hidden\" name=\"{}\" value=\"{}\" />",
                html_escape(k),
                html_escape(v)
            )
        })
        .collect();

    let tools = mcp_tools_schema(state.store.is_compact_mcp_tools());
    let tools_arr = tools.as_array();
    let tools_count = tools_arr.map(|a| a.len()).unwrap_or(0);
    let tools_html: String = tools_arr
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("name").and_then(|v| v.as_str()))
                .map(|n| format!("<span class=\"chip\">{}</span>", html_escape(n)))
                .collect()
        })
        .unwrap_or_default();

    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\" />\
        <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\" />\
        <title>Antigravity Pet — MCP OAuth</title>\
        <style>:root{{color-scheme:dark;}}body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
        background:#0b1020;color:#e6ecff;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;padding:20px;}}\
        .card{{width:100%;max-width:460px;background:#141b30;border:1px solid #283457;border-radius:16px;padding:24px;box-shadow:0 20px 50px rgba(0,0,0,.45);}}\
        h1{{margin:0 0 6px;font-size:19px;color:#fff;}}.sub{{margin:0 0 16px;font-size:13px;color:#9fb0d6;line-height:1.5;}}\
        .meta{{background:#0e1426;border:1px solid #222e4f;border-radius:10px;padding:12px;font-size:12.5px;margin-bottom:14px;}}\
        .meta div{{margin:4px 0;word-break:break-all;}}.chips{{display:flex;flex-wrap:wrap;gap:6px;margin:10px 0 16px;}}\
        .chip{{background:#1b2646;border:1px solid #2f4070;color:#9ec5ff;font-size:11px;padding:3px 8px;border-radius:999px;}}\
        label{{display:block;font-size:12.5px;color:#cdd9f8;margin-bottom:6px;font-weight:600;}}\
        .hint{{margin:6px 0 0;font-size:11.5px;color:#8fa4d4;line-height:1.4;}}\
        input[type=password]{{width:100%;box-sizing:border-box;background:#0b1020;color:#fff;border:1px solid #354777;border-radius:10px;padding:10px 12px;font-size:14px;}}\
        .err{{background:#3d1620;border:1px solid #8a2a40;color:#ffb4c4;border-radius:10px;padding:10px 12px;font-size:12.5px;margin-bottom:14px;}}\
        .actions{{display:flex;gap:10px;margin-top:18px;}}button{{flex:1;border:none;border-radius:10px;padding:11px 14px;font-size:13.5px;font-weight:600;cursor:pointer;}}\
        .btn-ok{{background:#3b82f6;color:#fff;}}.btn-deny{{background:#202b47;color:#c8d5f2;}}</style></head>\
        <body><div class=\"card\"><h1>Authorize Pet MCP</h1>\
        <p class=\"sub\">Application <strong>{}</strong> requests access to {} Desktop Pet &amp; Workspace tools.</p>{}\
        <div class=\"meta\"><div><strong>Client:</strong> {}</div><div><strong>MCP Server:</strong> {}/mcp</div><div><strong>Scope:</strong> {}</div></div>\
        <div class=\"chips\">{}</div>\
        <form method=\"POST\" action=\"/oauth/authorize\">{}\
        <label for=\"passcode\">Pet Access Token / Passcode</label>\
        <input id=\"passcode\" name=\"passcode\" type=\"password\" required autofocus />\
        <p class=\"hint\">{}</p>\
        <div class=\"actions\"><button class=\"btn-deny\" type=\"submit\" name=\"decision\" value=\"deny\" formnovalidate>Deny</button>\
        <button class=\"btn-ok\" type=\"submit\" name=\"decision\" value=\"approve\">Approve</button></div></form></div></body></html>",
        html_escape(host_disp),
        tools_count,
        err_block,
        html_escape(&client_disp),
        html_escape(origin),
        html_escape(scope),
        tools_html,
        hidden_fields,
        html_escape(passcode_hint)
    )
    .into_bytes()
}

pub(super) fn handle_oauth_protected_resource(
    req: Request,
    state: &McpState,
    port: u16,
    origin_hdr: &str,
    extra_origins: &[String],
) {
    let origin = public_origin(&req, state, port);
    let meta = json!({
        "resource": format!("{}/mcp", origin),
        "authorization_servers": [origin],
        "bearer_methods_supported": ["header"],
        "scopes_supported": ["pet:read", "pet:write"],
        "resource_name": "Antigravity Desktop Pet",
    });
    send_json(req, 200, &meta, origin_hdr, extra_origins, &[]);
}

pub(super) fn handle_oauth_auth_server_metadata(
    req: Request,
    state: &McpState,
    port: u16,
    origin_hdr: &str,
    extra_origins: &[String],
) {
    let origin = public_origin(&req, state, port);
    let meta = json!({
        "issuer": origin,
        "authorization_endpoint": format!("{}/oauth/authorize", origin),
        "token_endpoint": format!("{}/oauth/token", origin),
        "registration_endpoint": format!("{}/oauth/register", origin),
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_methods_supported": ["none", "client_secret_post", "client_secret_basic"],
        "code_challenge_methods_supported": ["S256"],
        "scopes_supported": ["pet:read", "pet:write"],
        "client_id_metadata_document_supported": true,
    });
    send_json(req, 200, &meta, origin_hdr, extra_origins, &[]);
}

fn validate_client_redirect_uri(state: &McpState, client_id: &str, redirect_uri: &str) -> bool {
    let cid = client_id.trim();
    if cid.is_empty() {
        return true;
    }
    let Some(client_rec) = state.store.find_oauth_client(cid) else {
        return true;
    };
    client_rec
        .get("redirect_uris")
        .and_then(|v| v.as_array())
        .is_some_and(|uris| uris.iter().any(|u| u.as_str() == Some(redirect_uri)))
}

pub(super) fn handle_oauth_authorize_get(
    req: Request,
    state: &McpState,
    port: u16,
    query_str: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) {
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
        send_oauth_redirect(req, redirect_uri, &qp, origin_hdr, extra_origins);
        return;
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
        &[
            ("X-Frame-Options", "DENY"),
            ("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'"),
        ],
    );
}

pub(super) fn handle_oauth_register_post(
    mut req: Request,
    state: &McpState,
    content_encoding: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> u16 {
    if !state.check_register_rate() {
        oauth_err(req, 429, "too_many_requests", Some("Client registration rate limit exceeded"), origin_hdr, extra_origins);
        return 429;
    }
    let raw = match read_bounded_body_from_reader(req.as_reader(), content_encoding) {
        Ok(b) => b,
        Err((st, msg)) => {
            send_json(req, st, &json!({ "error": msg }), origin_hdr, extra_origins, &[]);
            return st;
        }
    };
    let Ok(Value::Object(data)) = serde_json::from_slice::<Value>(&raw) else {
        oauth_err(req, 400, "invalid_client_metadata", None, origin_hdr, extra_origins);
        return 400;
    };
    let Some(uris_val) = data.get("redirect_uris").and_then(|v| v.as_array()) else {
        oauth_err(req, 400, "invalid_redirect_uri", Some("redirect_uris list is required"), origin_hdr, extra_origins);
        return 400;
    };
    let clean_uris: Vec<String> = uris_val
        .iter()
        .filter_map(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if clean_uris.is_empty() || !clean_uris.iter().all(|u| is_allowed_oauth_redirect_uri(u)) {
        oauth_err(req, 400, "invalid_redirect_uri", Some("Only Google OAuth or localhost redirect URIs are allowed"), origin_hdr, extra_origins);
        return 400;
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
        oauth_err(req, 429, "too_many_requests", Some(&msg), origin_hdr, extra_origins);
        return 429;
    }
    if let Some(obj) = rec.as_object_mut() {
        obj.remove("createdAt");
    }
    send_json(req, 201, &rec, origin_hdr, extra_origins, &[]);
    201
}

const CONSENT_HTML_HEADERS: &[(&str, &str)] = &[
    ("X-Frame-Options", "DENY"),
    ("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'"),
];

pub(super) fn handle_oauth_authorize_post(
    mut req: Request,
    state: &McpState,
    port: u16,
    content_encoding: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> u16 {
    if !state.check_authorize_rate() {
        oauth_err(req, 429, "too_many_requests", Some("Authorization rate limit exceeded"), origin_hdr, extra_origins);
        return 429;
    }
    let raw = match read_bounded_body_from_reader(req.as_reader(), content_encoding) {
        Ok(b) => b,
        Err((st, msg)) => {
            send_json(req, st, &json!({ "error": msg }), origin_hdr, extra_origins, &[]);
            return st;
        }
    };
    let form = parse_query_params(&String::from_utf8_lossy(&raw));
    let redirect_uri = form.get("redirect_uri").map(|s| s.as_str()).unwrap_or("");
    if !is_allowed_oauth_redirect_uri(redirect_uri) {
        send_json(
            req,
            400,
            &json!({ "error": "invalid_request", "error_description": "Disallowed redirect_uri" }),
            origin_hdr,
            extra_origins,
            &[],
        );
        return 400;
    }
    let client_id = form.get("client_id").map(|s| s.as_str()).unwrap_or("");
    if !validate_client_redirect_uri(state, client_id, redirect_uri) {
        send_json(
            req,
            400,
            &json!({ "error": "invalid_request", "error_description": "redirect_uri does not match registered client" }),
            origin_hdr,
            extra_origins,
            &[],
        );
        return 400;
    }
    let cc = form.get("code_challenge").map(|s| s.trim()).unwrap_or("");
    let ccm = form.get("code_challenge_method").map(|s| s.as_str()).unwrap_or("");
    if cc.is_empty() || ccm != "S256" {
        send_json(
            req,
            400,
            &json!({ "error": "invalid_request", "error_description": "PKCE S256 code_challenge required" }),
            origin_hdr,
            extra_origins,
            &[],
        );
        return 400;
    }
    let origin = public_origin(&req, state, port);
    let csrf_valid = form
        .get("csrf")
        .map(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .is_some_and(|tok| state.consume_csrf(tok));
    if !csrf_valid {
        let html = render_oauth_consent_html(state, &form, &origin, "Authorization session expired. Please retry.");
        send_response(req, 400, html, "text/html; charset=utf-8", origin_hdr, extra_origins, CONSENT_HTML_HEADERS);
        return 400;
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
        send_oauth_redirect(req, redirect_uri, &qp, origin_hdr, extra_origins);
        return 303;
    }
    if !state.check_passcode_rate_limit() {
        let html = render_oauth_consent_html(state, &form, &origin, "Too many failed attempts. Please wait 60 seconds.");
        send_response(req, 429, html, "text/html; charset=utf-8", origin_hdr, extra_origins, CONSENT_HTML_HEADERS);
        return 429;
    }
    let passcode_valid = form
        .get("passcode")
        .map(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .is_some_and(|p| state.store.verify_passcode(p));
    state.record_passcode_result(passcode_valid);
    if !passcode_valid {
        let html = render_oauth_consent_html(state, &form, &origin, "Invalid Access Token / Passcode.");
        send_response(req, 403, html, "text/html; charset=utf-8", origin_hdr, extra_origins, CONSENT_HTML_HEADERS);
        return 403;
    }
    let code = state.store.create_auth_code(
        form.get("client_id").map(|s| s.as_str()).unwrap_or(""),
        redirect_uri,
        form.get("scope").map(|s| s.as_str()).unwrap_or("pet:read pet:write"),
        form.get("code_challenge").map(|s| s.as_str()).unwrap_or(""),
        form.get("code_challenge_method").map(|s| s.as_str()).unwrap_or(""),
        form.get("resource").map(|s| s.as_str()).unwrap_or(""),
    );
    let mut qp = vec![("code", code.as_str())];
    if !state_param.is_empty() {
        qp.push(("state", state_param));
    }
    send_oauth_redirect(req, redirect_uri, &qp, origin_hdr, extra_origins);
    303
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
    req: Request,
    state: &McpState,
    params: &HashMap<String, String>,
    client_id: &str,
    client_secret: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> u16 {
    let code = params.get("code").map(|s| s.as_str()).unwrap_or("");
    let Some(rec) = state.store.consume_auth_code(code) else {
        send_json(
            req,
            400,
            &json!({ "error": "invalid_grant", "error_description": "Invalid or expired authorization code" }),
            origin_hdr,
            extra_origins,
            &[],
        );
        return 400;
    };
    let rec_ruri = rec.get("redirect_uri").and_then(|v| v.as_str()).unwrap_or("");
    let param_ruri = params.get("redirect_uri").map(|s| s.as_str()).unwrap_or("");
    if !rec_ruri.is_empty() && !param_ruri.is_empty() && rec_ruri != param_ruri {
        send_json(
            req,
            400,
            &json!({ "error": "invalid_grant", "error_description": "redirect_uri mismatch" }),
            origin_hdr,
            extra_origins,
            &[],
        );
        return 400;
    }
    let rec_cid = rec.get("client_id").and_then(|v| v.as_str()).unwrap_or("");
    if !rec_cid.is_empty() && !client_id.is_empty() && rec_cid != client_id {
        send_json(
            req,
            400,
            &json!({ "error": "invalid_grant", "error_description": "client_id mismatch" }),
            origin_hdr,
            extra_origins,
            &[],
        );
        return 400;
    }
    let eff_cid = if client_id.is_empty() { rec_cid } else { client_id };

    let challenge = rec.get("code_challenge").and_then(|v| v.as_str()).unwrap_or("");
    let verifier = params.get("code_verifier").map(|s| s.trim()).unwrap_or("");
    if challenge.is_empty() || verifier.is_empty() || !constant_time_eq_str(&pkce_s256(verifier), challenge) {
        send_json(
            req,
            400,
            &json!({ "error": "invalid_grant", "error_description": "PKCE verification failed" }),
            origin_hdr,
            extra_origins,
            &[],
        );
        return 400;
    }

    if !verify_oauth_client(state.store.as_ref(), eff_cid, client_secret) {
        send_json(req, 401, &json!({ "error": "invalid_client" }), origin_hdr, extra_origins, &[]);
        return 401;
    }

    let scope = rec.get("scope").and_then(|v| v.as_str()).unwrap_or("pet:read pet:write");
    let tok_resp = state.store.create_token_pair(eff_cid, scope);
    send_json(req, 200, &tok_resp, origin_hdr, extra_origins, &[]);
    200
}

pub(super) fn handle_oauth_token_post(
    mut req: Request,
    state: &McpState,
    content_encoding: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> u16 {
    let ctype = get_header(&req, "Content-Type").to_ascii_lowercase();
    let auth_hdr = get_header(&req, "Authorization");
    if !state.check_token_rate() {
        oauth_err(req, 429, "too_many_requests", Some("Token request rate limit exceeded"), origin_hdr, extra_origins);
        return 429;
    }
    let raw = match read_bounded_body_from_reader(req.as_reader(), content_encoding) {
        Ok(b) => b,
        Err((st, msg)) => {
            send_json(req, st, &json!({ "error": msg }), origin_hdr, extra_origins, &[]);
            return st;
        }
    };
    let params: HashMap<String, String> = if ctype.contains("application/json") {
        let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&raw) else {
            send_json(req, 400, &json!({ "error": "invalid_request" }), origin_hdr, extra_origins, &[]);
            return 400;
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
        send_json(req, 401, &json!({ "error": "invalid_client" }), origin_hdr, extra_origins, &[]);
        return 401;
    }

    let grant_type = params.get("grant_type").map(|s| s.trim()).unwrap_or("");
    match grant_type {
        "authorization_code" => {
            handle_auth_code_grant(req, state, &params, &client_id, &client_secret, origin_hdr, extra_origins)
        }
        "refresh_token" => {
            let ref_tok = params.get("refresh_token").map(|s| s.trim()).unwrap_or("");
            if ref_tok.is_empty() {
                send_json(req, 400, &json!({ "error": "invalid_request" }), origin_hdr, extra_origins, &[]);
                return 400;
            }
            let Some(stored_cid) = state.store.find_refresh_token_client_id(ref_tok) else {
                send_json(
                    req,
                    400,
                    &json!({ "error": "invalid_grant", "error_description": "Invalid refresh token" }),
                    origin_hdr,
                    extra_origins,
                    &[],
                );
                return 400;
            };
            if !stored_cid.is_empty() {
                if (!client_id.is_empty() && client_id != stored_cid)
                    || !verify_oauth_client(state.store.as_ref(), &stored_cid, &client_secret)
                {
                    send_json(req, 401, &json!({ "error": "invalid_client" }), origin_hdr, extra_origins, &[]);
                    return 401;
                }
            } else if !client_id.is_empty()
                && !verify_oauth_client(state.store.as_ref(), &client_id, &client_secret)
            {
                send_json(req, 401, &json!({ "error": "invalid_client" }), origin_hdr, extra_origins, &[]);
                return 401;
            }
            let eff_cid = if client_id.is_empty() { stored_cid.as_str() } else { client_id.as_str() };
            match state.store.refresh_access_token(ref_tok, eff_cid) {
                Some(tok_resp) => {
                    send_json(req, 200, &tok_resp, origin_hdr, extra_origins, &[]);
                    200
                }
                None => {
                    send_json(
                        req,
                        400,
                        &json!({ "error": "invalid_grant", "error_description": "Invalid refresh token" }),
                        origin_hdr,
                        extra_origins,
                        &[],
                    );
                    400
                }
            }
        }
        _ => {
            send_json(
                req,
                400,
                &json!({ "error": "unsupported_grant_type" }),
                origin_hdr,
                extra_origins,
                &[],
            );
            400
        }
    }
}

pub(super) fn is_valid_cimd_client_id(client_id: &str) -> bool {
    let raw = client_id.trim();
    if raw.len() > 512 || raw.chars().any(char::is_whitespace) {
        return false;
    }
    let Some(after) = raw.strip_prefix("https://") else {
        return false;
    };
    let authority = after.split(['/', '?', '#']).next().unwrap_or("");
    !authority.is_empty() && !authority.contains('@') && !extract_hostname(authority).is_empty()
}

pub(super) fn verify_oauth_client(store: &crate::core::assistant::AssistantStore, client_id: &str, client_secret: &str) -> bool {
    if let Some(dcr) = store.find_oauth_client(client_id) {
        let stored_sec = dcr.get("client_secret").and_then(|v| v.as_str()).unwrap_or("");
        return stored_sec.is_empty() || (!client_secret.is_empty() && constant_time_eq_str(client_secret, stored_sec));
    }
    if client_secret.is_empty() && is_valid_cimd_client_id(client_id) {
        return true;
    }
    let cfg_cid = store
        .get_mcp_config()
        .get("oauthClientId")
        .and_then(|v| v.as_str())
        .unwrap_or("antigravity-pet-mcp")
        .to_string();
    client_id == cfg_cid && (client_secret.is_empty() || store.verify_passcode(client_secret))
}
