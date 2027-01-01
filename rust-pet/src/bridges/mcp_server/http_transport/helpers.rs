use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpStream;

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde_json::{json, Value};

use super::HttpRequest;
use super::super::McpState;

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

pub fn url_decode_component(s: &str) -> String {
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

pub fn parse_query_params(qs: &str) -> HashMap<String, String> {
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

pub fn encode_query_params(params: &[(&str, &str)]) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", url_encode_component(k), url_encode_component(v)))
        .collect::<Vec<_>>()
        .join("&")
}

pub const MAX_BODY_BYTES: usize = 262_144; // 256 KB (OAuth & public routes)
pub const MAX_MCP_AUTH_BODY_BYTES: usize = 2 * 1024 * 1024; // 2 MB (authenticated /mcp)

// ---------- Security & Validation Helpers ----------

fn is_valid_label(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub fn is_valid_cf_host(hostname: &str) -> bool {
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

pub fn get_header(req: &HttpRequest, name: &str) -> String {
    req.header(name)
}

pub fn public_origin(req: &HttpRequest, state: &McpState, bound_port: u16) -> String {
    let mut host_hdr = get_header(req, "Host").trim().to_string();
    let hostname = extract_hostname(&host_hdr);
    let extra_hosts = state.allowed_public_hosts(bound_port);
    let behind_matched_tunnel = !hostname.is_empty()
        && extra_hosts
            .iter()
            .any(|eh| !eh.is_empty() && hostname == eh.trim().to_ascii_lowercase());
    let via_relay = get_header(req, "X-ArkPet-Relay").trim() == "1";
    let relay_dev = if via_relay && behind_matched_tunnel {
        state.active_relay_device_id()
    } else {
        None
    };
    let scheme = if relay_dev.is_some() {
        "https".into()
    } else if behind_matched_tunnel {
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
        // Anti-spoof: derive `/u/<device_id>` from internal relay state, never raw `X-Relay-Prefix`.
        if let Some(dev_id) = relay_dev {
            format!("{scheme}://{host_hdr}/u/{dev_id}")
        } else {
            format!("{scheme}://{host_hdr}")
        }
    } else {
        format!("http://127.0.0.1:{}", bound_port)
    }
}

fn accepts_gzip(accept_encoding: &str) -> bool {
    for part in accept_encoding.split(',') {
        let mut segments = part.trim().split(';');
        let Some(token) = segments.next().map(str::trim) else {
            continue;
        };
        if !token.eq_ignore_ascii_case("gzip") {
            continue;
        }
        let mut q = 1.0_f32;
        for param in segments {
            let p = param.trim();
            if let Some((k, v)) = p.split_once('=') {
                if k.trim().eq_ignore_ascii_case("q") {
                    q = v.trim().parse::<f32>().unwrap_or(0.0);
                }
            }
        }
        if q > 0.0 {
            return true;
        }
    }
    false
}

fn maybe_gzip_body(body: &[u8]) -> Option<Vec<u8>> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(body).ok()?;
    let gz = enc.finish().ok()?;
    (gz.len() < body.len()).then_some(gz)
}

pub(super) fn compute_keep_alive_eligible(
    version_minor: u8,
    headers: &[(String, String)],
    has_leftover: bool,
) -> bool {
    if version_minor < 1 || has_leftover {
        return false;
    }
    let client_wants_close = headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("connection")
            && v.split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("close"))
    });
    !client_wants_close
}

pub(super) fn should_keep_alive_response(
    keep_alive_eligible: bool,
    allow_keep_alive: bool,
    status: u16,
) -> bool {
    keep_alive_eligible
        && allow_keep_alive
        && status < 500
        && !matches!(status, 400 | 408 | 413 | 431)
}

pub fn send_response(
    req: HttpRequest,
    status: u16,
    body: Vec<u8>,
    ctype: &str,
    origin_hdr: &str,
    extra_origins: &[String],
    extra_headers: &[(&str, &str)],
) -> Option<TcpStream> {
    let allowed_origin = resolve_allowed_origin(origin_hdr, extra_origins);
    let accept_enc = super::get_header(&req, "Accept-Encoding");
    let has_ce = extra_headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("Content-Encoding"));
    let has_vary = extra_headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("Vary"));
    let gzip_eligible = !req.method().eq_ignore_ascii_case("HEAD")
        && status != 204
        && status != 304
        && !has_ce
        && body.len() > 1024;
    let gz_body = if gzip_eligible && accepts_gzip(&accept_enc) {
        maybe_gzip_body(&body)
    } else {
        None
    };
    let compressed = gz_body.is_some();
    let final_body = gz_body.unwrap_or(body);

    let mut hdrs: Vec<(&str, &str)> = Vec::with_capacity(11 + extra_headers.len());
    hdrs.push(("Content-Type", ctype));
    hdrs.push(("Cache-Control", "no-store"));
    hdrs.push(("X-Content-Type-Options", "nosniff"));
    if let Some(ref allowed) = allowed_origin {
        hdrs.push(("Access-Control-Allow-Origin", allowed.as_str()));
    }
    if !has_vary {
        match (allowed_origin.is_some(), gzip_eligible) {
            (true, true) => hdrs.push(("Vary", "Origin, Accept-Encoding")),
            (true, false) => hdrs.push(("Vary", "Origin")),
            (false, true) => hdrs.push(("Vary", "Accept-Encoding")),
            (false, false) => {}
        }
    }
    if compressed {
        hdrs.push(("Content-Encoding", "gzip"));
    }
    hdrs.push(("Access-Control-Allow-Methods", "GET, HEAD, POST, DELETE, OPTIONS"));
    hdrs.push((
        "Access-Control-Allow-Headers",
        "Authorization, Content-Type, Accept, Mcp-Session-Id, MCP-Protocol-Version, Last-Event-ID, X-API-Key",
    ));
    hdrs.push((
        "Access-Control-Expose-Headers",
        "WWW-Authenticate, Mcp-Session-Id, MCP-Protocol-Version, X-ArkPet-Auth-Epoch, X-ArkPet-Reconnect, X-ArkPet-Min-Protocol",
    ));
    for &(k, v) in extra_headers {
        hdrs.push((k, v));
    }
    req.respond(status, &hdrs, &final_body)
}

pub(crate) struct FramingInfo {
    pub(crate) content_length: Option<usize>,
    pub(crate) is_chunked: bool,
    pub(crate) expect_100_continue: bool,
}

/// Validates RFC 9110 / RFC 9112 §6.3 framing & single-value header rules (L1-18).
pub(crate) fn validate_framing(headers: &[(String, String)]) -> Result<FramingInfo, &'static str> {
    let mut content_length: Option<usize> = None;
    let mut te_count = 0usize;
    let mut host_count = 0usize;
    let mut auth_count = 0usize;
    let mut origin_count = 0usize;
    let mut session_count = 0usize;
    let mut is_chunked = false;
    let mut expect_100_continue = false;

    for (name, val) in headers {
        if name.eq_ignore_ascii_case("host") {
            host_count += 1;
            if host_count > 1 {
                return Err("Duplicate Host header");
            }
        } else if name.eq_ignore_ascii_case("authorization") {
            auth_count += 1;
            if auth_count > 1 {
                return Err("Duplicate Authorization header");
            }
        } else if name.eq_ignore_ascii_case("origin") {
            origin_count += 1;
            if origin_count > 1 {
                return Err("Duplicate Origin header");
            }
        } else if name.eq_ignore_ascii_case("mcp-session-id") {
            session_count += 1;
            if session_count > 1 {
                return Err("Duplicate Mcp-Session-Id header");
            }
        } else if name.eq_ignore_ascii_case("content-length") {
            let trimmed = val.trim();
            if trimmed.is_empty() {
                return Err("Invalid Content-Length header");
            }
            for part in trimmed.split(',') {
                let p = part.trim();
                if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                    return Err("Invalid Content-Length header");
                }
                let parsed = p.parse::<usize>().map_err(|_| "Content-Length overflow")?;
                if let Some(prev) = content_length {
                    if prev != parsed {
                        return Err("Conflicting Content-Length headers");
                    }
                } else {
                    content_length = Some(parsed);
                }
            }
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            te_count += 1;
            if te_count > 1 || !val.trim().eq_ignore_ascii_case("chunked") {
                return Err("Unsupported or duplicate Transfer-Encoding header");
            }
            is_chunked = true;
        } else if name.eq_ignore_ascii_case("expect")
            && val.trim().eq_ignore_ascii_case("100-continue")
        {
            expect_100_continue = true;
        }
    }

    if is_chunked && content_length.is_some() {
        return Err("Both Content-Length and Transfer-Encoding present");
    }

    Ok(FramingInfo {
        content_length,
        is_chunked,
        expect_100_continue,
    })
}

/// RFC 9110 §5.3 multi-value header normalization after `validate_framing` passes:
/// - `Cookie` headers are joined with `"; "`
/// - Duplicate identical `Content-Length` headers collapse to a single value
/// - Other multi-value headers are joined with `", "`
pub(crate) fn merge_http_headers(raw: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut merged: Vec<(String, String)> = Vec::with_capacity(raw.len());
    for (name, val) in raw {
        if let Some((_, existing)) = merged
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(&name))
        {
            if name.eq_ignore_ascii_case("content-length") {
                continue;
            }
            let sep = if name.eq_ignore_ascii_case("cookie") {
                "; "
            } else {
                ", "
            };
            if !existing.is_empty() && !val.is_empty() {
                existing.push_str(sep);
                existing.push_str(&val);
            } else if existing.is_empty() {
                *existing = val;
            }
        } else {
            merged.push((name, val));
        }
    }
    merged
}

pub fn send_json(
    req: HttpRequest,
    status: u16,
    val: &Value,
    origin_hdr: &str,
    extra_origins: &[String],
    extra_headers: &[(&str, &str)],
) -> Option<TcpStream> {
    let bytes = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
    send_response(
        req,
        status,
        bytes,
        "application/json; charset=utf-8",
        origin_hdr,
        extra_origins,
        extra_headers,
    )
}

pub fn send_err(
    req: HttpRequest,
    status: u16,
    msg: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> Option<TcpStream> {
    send_json(req, status, &json!({ "error": msg }), origin_hdr, extra_origins, &[])
}

pub fn send_oauth_redirect(
    req: HttpRequest,
    redirect_uri: &str,
    params: &[(&str, &str)],
    origin_hdr: &str,
    extra_origins: &[String],
) -> Option<TcpStream> {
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
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_w9_1_accepts_gzip_q_parsing() {
        assert!(accepts_gzip("gzip, deflate, br"));
        assert!(accepts_gzip("br, GZIP;q=0.5"));
        assert!(accepts_gzip("gzip; q=1.0"));
        assert!(!accepts_gzip("gzip; q=0"));
        assert!(!accepts_gzip("gzip;q=0.000"));
        assert!(!accepts_gzip("gzip;q=invalid"));
        assert!(!accepts_gzip("deflate, br"));
        assert!(!accepts_gzip(""));
    }

    #[test]
    fn test_w9_1_maybe_gzip_round_trip() {
        let large = "{\"ok\":true,\"data\":\"".to_string() + &"a".repeat(2048) + "\"}";
        let gz = maybe_gzip_body(large.as_bytes()).expect("should compress");
        assert!(gz.len() < large.len());
        let mut out = String::new();
        GzDecoder::new(&gz[..]).read_to_string(&mut out).unwrap();
        assert_eq!(out, large);
    }
}

