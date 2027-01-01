// Hardened HTTP/1.1 transport over `std::net::TcpListener` + `httparse` (zero `tokio`).
//
// - True multi-threaded reading: each of the 24 MCP workers reads/parses its own `TcpStream`.
// - Enforces RFC 9112 §6.3 request smuggling guards (rejects CL+TE, conflicting CLs, non-chunked TE).
// - 2-phase body limit by route (`256 KB` public/OAuth, `2 MB` `/mcp`) + `Expect: 100-continue`.
// - Bounded HTTP/1.1 Keep-Alive support (105s idle timeout aligned above Go ReverseProxy 90s).

mod helpers;
mod telemetry;
pub(crate) mod worker_pool;
#[cfg(test)]
mod tests;
pub use self::helpers::*;
pub use self::telemetry::*;

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(super) const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const DEFAULT_WRITE_TIMEOUT: Duration = Duration::from_secs(30);

/// Phase B: Pure monotonic header deadline helper (milliseconds) for unit tests.
#[cfg(test)]
pub(super) fn clamp_header_deadline_ms(
    first_byte_ms: u64,
    overall_deadline_ms: u64,
    header_budget_ms: u64,
) -> u64 {
    first_byte_ms.saturating_add(header_budget_ms).min(overall_deadline_ms)
}
pub(super) const KEEP_ALIVE_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
pub(super) const KEEP_ALIVE_MAX_REQUESTS: usize = 512;
const READ_SLICE_TIMEOUT: Duration = Duration::from_secs(1);
pub(super) const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_CHUNK_LINE_BYTES: usize = 64;
const MAX_TRAILER_BYTES: usize = 4 * 1024;

pub(super) struct HttpRequest {
    method: String,
    url: String,
    version_minor: u8,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    stream: Option<TcpStream>,
    keep_alive_eligible: bool,
    server_allows_keep_alive: bool,
    req_id: String,
    started_at: Option<Instant>,
}

impl HttpRequest {
    pub(super) fn method(&self) -> &str {
        &self.method
    }

    pub(super) fn url(&self) -> &str {
        &self.url
    }

    pub(super) fn version_minor(&self) -> u8 {
        self.version_minor
    }

    pub(super) fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    pub(super) fn header(&self, name: &str) -> String {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }

    pub(super) fn body(&self) -> &[u8] {
        &self.body
    }

    pub(super) fn peer_ip(&self) -> Option<std::net::IpAddr> {
        self.stream.as_ref().and_then(|s| s.peer_addr().ok()).map(|a| a.ip())
    }

    pub(super) fn into_stream(mut self) -> Option<TcpStream> {
        self.stream.take()
    }

    #[cfg(test)]
    pub(super) fn keep_alive_eligible(&self) -> bool {
        self.keep_alive_eligible
    }

    pub(super) fn set_server_allows_keep_alive(&mut self, allow: bool) {
        self.server_allows_keep_alive = allow;
    }

    pub(super) fn set_req_id(&mut self, req_id: String) {
        self.req_id = req_id;
    }

    pub(super) fn set_started_at(&mut self, started_at: Instant) {
        self.started_at = Some(started_at);
    }

    pub(super) fn respond(
        mut self,
        status: u16,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Option<TcpStream> {
        let mut stream = self.stream.take()?;
        let is_head = self.method.eq_ignore_ascii_case("HEAD");
        let keep_alive = should_keep_alive_response(
            self.keep_alive_eligible,
            self.server_allows_keep_alive,
            status,
        );
        let dur_us_str = self.started_at.map(|t| t.elapsed().as_micros().min(u32::MAX as u128).to_string());
        let mut hdrs: Vec<(&str, &str)> = Vec::with_capacity(headers.len() + 3);
        hdrs.extend_from_slice(headers);
        if !self.req_id.is_empty() {
            if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("x-request-id")) {
                hdrs.push(("X-Request-Id", self.req_id.as_str()));
            }
            if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("x-arkpet-req-id")) {
                hdrs.push(("X-ArkPet-Req-Id", self.req_id.as_str()));
            }
        }
        if let Some(ref dur_s) = dur_us_str {
            if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("x-arkpet-dur-us")) {
                hdrs.push(("X-ArkPet-Dur-Us", dur_s.as_str()));
            }
        }
        let _ = stream.set_write_timeout(Some(DEFAULT_WRITE_TIMEOUT));
        let write_t0 = Instant::now();
        let ok = write_http_response(&mut stream, status, &hdrs, body, is_head, keep_alive);
        let write_us = write_t0.elapsed().as_micros().min(u32::MAX as u128) as u32;
        telemetry::set_active_write_result(write_us, if ok { None } else { Some("write_broken_pipe") });
        if keep_alive && ok {
            Some(stream)
        } else {
            graceful_close_stream(&mut stream);
            None
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReadRequestError {
    Closed,
    Timeout,
    Responded(u16),
}

pub(super) fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        303 => "See Other",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    headers: &[(&str, &str)],
    body: &[u8],
    is_head: bool,
    keep_alive: bool,
) -> bool {
    let no_body_status = status == 204 || status == 304 || (100..200).contains(&status);
    let mut head = String::with_capacity(256 + headers.len() * 48);
    head.push_str(&format!("HTTP/1.1 {} {}\r\n", status, reason_phrase(status)));
    if !no_body_status {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    if keep_alive {
        head.push_str("Connection: keep-alive\r\nKeep-Alive: timeout=120, max=512\r\n");
    } else {
        head.push_str("Connection: close\r\n");
    }
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("content-length")
            || k.eq_ignore_ascii_case("connection")
            || k.eq_ignore_ascii_case("keep-alive")
        {
            continue;
        }
        // Strip CR/LF defensively against header injection
        if k.contains(['\r', '\n']) || v.contains(['\r', '\n']) {
            continue;
        }
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    let _ = stream.set_nodelay(true);
    let mut ok = stream.write_all(head.as_bytes()).is_ok();
    if ok && !is_head && !no_body_status && !body.is_empty() {
        ok = stream.write_all(body).is_ok();
    }
    if ok {
        ok = stream.flush().is_ok();
    }
    ok
}

/// Drain bounded unread bytes from SO_RCVBUF and send FIN before drop so Winsock emits FIN instead of RST.
pub(super) fn graceful_close_stream(stream: &mut TcpStream) {
    const MAX_DRAIN_BYTES: usize = 16 * 1024;
    let _ = stream.set_nonblocking(true);
    let mut scratch = [0u8; 1024];
    let mut drained = 0usize;
    while drained < MAX_DRAIN_BYTES {
        match stream.read(&mut scratch) {
            Ok(0) | Err(_) => break,
            Ok(n) => drained = drained.saturating_add(n),
        }
    }
    let _ = stream.set_nonblocking(false);
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(15)));
    while drained < MAX_DRAIN_BYTES {
        match stream.read(&mut scratch) {
            Ok(0) | Err(_) => break,
            Ok(n) => drained = drained.saturating_add(n),
        }
    }
}

pub(super) fn send_busy_503_with_trace(
    stream: &mut TcpStream,
    state: &super::McpState,
    msg: &str,
    err_kind: &'static str,
) {
    send_busy_503_inner(stream, state, msg, err_kind, false);
}

/// Non-blocking 503 rejection for the acceptor thread so it never stalls the listen backlog.
pub(super) fn send_busy_503_fast(
    stream: &mut TcpStream,
    state: &super::McpState,
    msg: &str,
    err_kind: &'static str,
) {
    send_busy_503_inner(stream, state, msg, err_kind, true);
}

fn send_busy_503_inner(
    stream: &mut TcpStream,
    state: &super::McpState,
    msg: &str,
    err_kind: &'static str,
    nonblocking: bool,
) {
    let req_id = next_request_id(state.req_id_seq.fetch_add(1, Ordering::Relaxed) + 1);
    let body = serde_json::json!({ "error": msg }).to_string();
    let hdrs = [
        ("Content-Type", "application/json; charset=utf-8"),
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
        ("Retry-After", "1"),
        ("X-Request-Id", req_id.as_str()),
        ("X-ArkPet-Req-Id", req_id.as_str()),
    ];
    if nonblocking {
        let _ = stream.set_nonblocking(true);
        let _ = write_http_response(stream, 503, &hdrs, body.as_bytes(), false, false);
        let _ = stream.shutdown(Shutdown::Write);
    } else {
        let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
        let _ = write_http_response(stream, 503, &hdrs, body.as_bytes(), false, false);
        graceful_close_stream(stream);
    }
    state.record_trace_span(RequestTraceSpan {
        req_id,
        route: "/mcp",
        status_code: 503,
        transport_err: Some(err_kind),
        ..RequestTraceSpan::default()
    });
}

pub(super) fn send_plain_error(stream: &mut TcpStream, status: u16, msg: &str) {
    let body = serde_json::json!({ "error": msg }).to_string();
    let mut hdrs: Vec<(&str, &str)> = vec![
        ("Content-Type", "application/json; charset=utf-8"),
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
    ];
    if status == 503 || status == 429 {
        hdrs.push(("Retry-After", "2"));
    }
    let _ = stream.set_write_timeout(Some(DEFAULT_WRITE_TIMEOUT));
    let _ = write_http_response(
        stream,
        status,
        &hdrs,
        body.as_bytes(),
        false,
        false,
    );
    graceful_close_stream(stream);
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
}

fn set_remaining_read_timeout(
    stream: &TcpStream,
    deadline: Instant,
    stop_flag: Option<&AtomicBool>,
) -> Result<(), ReadRequestError> {
    if stop_flag.is_some_and(|f| f.load(Ordering::Acquire)) {
        return Err(ReadRequestError::Closed);
    }
    let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
        return Err(ReadRequestError::Timeout);
    };
    let clamped = rem.min(READ_SLICE_TIMEOUT).max(Duration::from_millis(1));
    let _ = stream.set_read_timeout(Some(clamped));
    Ok(())
}

struct BodyReader<'a> {
    stream: &'a mut TcpStream,
    buf: Vec<u8>,
    pos: usize,
    deadline: Instant,
    stop_flag: Option<&'a AtomicBool>,
}

impl<'a> BodyReader<'a> {
    fn new(
        stream: &'a mut TcpStream,
        leftover: Vec<u8>,
        deadline: Instant,
        stop_flag: Option<&'a AtomicBool>,
    ) -> Self {
        Self {
            stream,
            buf: leftover,
            pos: 0,
            deadline,
            stop_flag,
        }
    }

    fn has_leftover(&self) -> bool {
        self.pos < self.buf.len()
    }

    fn fill(&mut self) -> Result<usize, ReadRequestError> {
        let mut tmp = [0u8; 8192];
        loop {
            set_remaining_read_timeout(self.stream, self.deadline, self.stop_flag)?;
            match self.stream.read(&mut tmp) {
                Ok(0) => return Ok(0),
                Ok(n) => {
                    if self.pos > 0 {
                        self.buf.drain(..self.pos);
                        self.pos = 0;
                    }
                    self.buf.extend_from_slice(&tmp[..n]);
                    return Ok(n);
                }
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    if self.stop_flag.is_some_and(|f| f.load(Ordering::Acquire)) {
                        return Err(ReadRequestError::Closed);
                    }
                    if Instant::now() >= self.deadline {
                        return Err(ReadRequestError::Timeout);
                    }
                    continue;
                }
                Err(_) => return Err(ReadRequestError::Closed),
            }
        }
    }

    fn read_exact_into(&mut self, out: &mut Vec<u8>, mut needed: usize) -> Result<(), ReadRequestError> {
        while needed > 0 {
            let avail = self.buf.len().saturating_sub(self.pos);
            if avail > 0 {
                let take = avail.min(needed);
                out.extend_from_slice(&self.buf[self.pos..self.pos + take]);
                self.pos += take;
                needed -= take;
                continue;
            }
            if self.fill()? == 0 {
                return Err(ReadRequestError::Closed);
            }
        }
        Ok(())
    }

    fn read_crlf_line(&mut self, max_len: usize) -> Result<Vec<u8>, ReadRequestError> {
        loop {
            let slice = &self.buf[self.pos..];
            if let Some(idx) = slice.windows(2).position(|w| w == b"\r\n") {
                if idx > max_len {
                    return Err(ReadRequestError::Responded(400));
                }
                let line = slice[..idx].to_vec();
                self.pos += idx + 2;
                return Ok(line);
            }
            if slice.len() >= max_len + 2 {
                return Err(ReadRequestError::Responded(400));
            }
            if self.fill()? == 0 {
                return Err(ReadRequestError::Closed);
            }
        }
    }
}


fn read_chunked_body(reader: &mut BodyReader<'_>, max_body: usize) -> Result<Vec<u8>, ReadRequestError> {
    let mut body = Vec::new();
    loop {
        let line_bytes = reader.read_crlf_line(MAX_CHUNK_LINE_BYTES)?;
        let line = std::str::from_utf8(&line_bytes).map_err(|_| ReadRequestError::Responded(400))?;
        let hex_part = line.split(';').next().unwrap_or("").trim_end_matches([' ', '\t']);
        if hex_part.is_empty() || !hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ReadRequestError::Responded(400));
        }
        let chunk_size =
            usize::from_str_radix(hex_part, 16).map_err(|_| ReadRequestError::Responded(400))?;
        if chunk_size == 0 {
            let mut trailer_bytes = 0usize;
            loop {
                let tline = reader.read_crlf_line(MAX_TRAILER_BYTES)?;
                if tline.is_empty() {
                    break;
                }
                trailer_bytes = trailer_bytes.saturating_add(tline.len() + 2);
                if trailer_bytes > MAX_TRAILER_BYTES {
                    return Err(ReadRequestError::Responded(400));
                }
            }
            break;
        }
        let Some(new_total) = body.len().checked_add(chunk_size) else {
            return Err(ReadRequestError::Responded(413));
        };
        if new_total > max_body {
            return Err(ReadRequestError::Responded(413));
        }
        reader.read_exact_into(&mut body, chunk_size)?;
        let mut crlf = Vec::with_capacity(2);
        reader.read_exact_into(&mut crlf, 2)?;
        if crlf != b"\r\n" {
            return Err(ReadRequestError::Responded(400));
        }
    }
    Ok(body)
}

pub(super) fn read_request(
    stream: TcpStream,
    route_max_body_fn: impl FnOnce(&str, &str) -> usize,
) -> Result<HttpRequest, ReadRequestError> {
    read_request_keep_alive(stream, DEFAULT_READ_TIMEOUT, false, route_max_body_fn)
}

#[cfg(test)]
pub(super) fn read_request_with_timeout(
    stream: TcpStream,
    read_timeout: Duration,
    route_max_body_fn: impl FnOnce(&str, &str) -> usize,
) -> Result<HttpRequest, ReadRequestError> {
    read_request_keep_alive(stream, read_timeout, false, route_max_body_fn)
}

pub(super) fn read_request_keep_alive(
    stream: TcpStream,
    read_timeout: Duration,
    is_keep_alive_reuse: bool,
    route_max_body_fn: impl FnOnce(&str, &str) -> usize,
) -> Result<HttpRequest, ReadRequestError> {
    read_request_keep_alive_cancellable(stream, read_timeout, is_keep_alive_reuse, None, route_max_body_fn)
}

pub(super) fn read_request_keep_alive_cancellable(
    mut stream: TcpStream,
    read_timeout: Duration,
    is_keep_alive_reuse: bool,
    stop_flag: Option<&AtomicBool>,
    route_max_body_fn: impl FnOnce(&str, &str) -> usize,
) -> Result<HttpRequest, ReadRequestError> {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(read_timeout.min(READ_SLICE_TIMEOUT).max(Duration::from_millis(1))));
    let _ = stream.set_write_timeout(Some(DEFAULT_WRITE_TIMEOUT));

    let read_started = Instant::now();
    let mut deadline = read_started + read_timeout;
    // Phase B: Monotonic header completion deadline (anti-slowloris 1 byte/s); never extended after first byte.
    let mut header_deadline: Option<Instant> = if is_keep_alive_reuse {
        None
    } else {
        Some((read_started + HEADER_READ_TIMEOUT).min(deadline))
    };
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 4096];

    let header_end = loop {
        if let Some(end) = find_header_end(&buf) {
            break end;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            send_plain_error(&mut stream, 431, "Request headers too large");
            return Err(ReadRequestError::Responded(431));
        }
        let active_deadline = header_deadline.map_or(deadline, |hd| hd.min(deadline));
        match set_remaining_read_timeout(&stream, active_deadline, stop_flag) {
            Ok(()) => {}
            Err(ReadRequestError::Closed) => {
                if is_keep_alive_reuse {
                    graceful_close_stream(&mut stream);
                }
                return Err(ReadRequestError::Closed);
            }
            Err(err) => {
                if is_keep_alive_reuse && buf.is_empty() {
                    graceful_close_stream(&mut stream);
                    return Err(ReadRequestError::Closed);
                }
                telemetry::set_active_transport_err("header_read_timeout");
                send_plain_error(&mut stream, 408, "Request header timeout");
                return Err(err);
            }
        }
        match stream.read(&mut tmp) {
            Ok(0) => {
                if buf.is_empty() && !is_keep_alive_reuse {
                    telemetry::set_active_transport_err("eof_before_headers");
                }
                return Err(ReadRequestError::Closed);
            }
            Ok(n) => {
                if buf.is_empty() {
                    let first_byte_at = Instant::now();
                    if is_keep_alive_reuse {
                        deadline = first_byte_at + DEFAULT_READ_TIMEOUT;
                    }
                    header_deadline.get_or_insert((first_byte_at + HEADER_READ_TIMEOUT).min(deadline));
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                if stop_flag.is_some_and(|f| f.load(Ordering::Acquire)) {
                    if is_keep_alive_reuse {
                        graceful_close_stream(&mut stream);
                    }
                    return Err(ReadRequestError::Closed);
                }
                if Instant::now() < active_deadline {
                    continue;
                }
                if is_keep_alive_reuse && buf.is_empty() {
                    graceful_close_stream(&mut stream);
                    return Err(ReadRequestError::Closed);
                }
                telemetry::set_active_transport_err("header_read_timeout");
                send_plain_error(&mut stream, 408, "Request header timeout");
                return Err(ReadRequestError::Timeout);
            }
            Err(e) => {
                if buf.is_empty() && !is_keep_alive_reuse && matches!(e.kind(), ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset) {
                    telemetry::set_active_transport_err("eof_before_headers");
                }
                return Err(ReadRequestError::Closed);
            }
        }
    };

    if header_end > MAX_HEADER_BYTES {
        send_plain_error(&mut stream, 431, "Request headers too large");
        return Err(ReadRequestError::Responded(431));
    }

    let header_read_us = read_started.elapsed().as_micros().min(u32::MAX as u128) as u32;
    let parse_started = Instant::now();
    let (method, url, version_minor, headers, parsed_len) = {
        let mut raw_headers = [httparse::EMPTY_HEADER; 128];
        let mut req = httparse::Request::new(&mut raw_headers);
        match req.parse(&buf[..header_end]) {
            Ok(httparse::Status::Complete(len)) => {
                let m = req.method.unwrap_or("").to_string();
                let u = req.path.unwrap_or("").to_string();
                let v = req.version.unwrap_or(1);
                if m.is_empty() || u.is_empty() {
                    send_plain_error(&mut stream, 400, "Invalid HTTP request line");
                    return Err(ReadRequestError::Responded(400));
                }
                let mut hdrs = Vec::with_capacity(req.headers.len());
                for h in req.headers.iter() {
                    let val = String::from_utf8_lossy(h.value).trim().to_string();
                    hdrs.push((h.name.to_string(), val));
                }
                (m, u, v, hdrs, len)
            }
            _ => {
                send_plain_error(&mut stream, 400, "Malformed HTTP request");
                return Err(ReadRequestError::Responded(400));
            }
        }
    };

    let framing = match validate_framing(&headers) {
        Ok(f) => f,
        Err(msg) => {
            send_plain_error(&mut stream, 400, msg);
            return Err(ReadRequestError::Responded(400));
        }
    };
    let headers = merge_http_headers(headers);

    // L1-04/05/06: Enforce HTTP/1.1 Host presence BEFORE 100-Continue or body reads.
    let has_host = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("host") && !v.trim().is_empty());
    if version_minor >= 1 && !has_host {
        send_plain_error(&mut stream, 400, "Missing Host header");
        return Err(ReadRequestError::Responded(400));
    }

    let max_body = route_max_body_fn(&method, &url);
    if let Some(cl) = framing.content_length {
        if cl > max_body {
            telemetry::set_active_transport_err("body_too_large");
            send_plain_error(&mut stream, 413, "Payload too large");
            return Err(ReadRequestError::Responded(413));
        }
    }

    // L1-04: Do not send 100-Continue or read large (>64 KB) unauthenticated bodies on /mcp.
    let is_mcp_route = url == "/mcp" || url.starts_with("/mcp?");
    let has_basic_auth = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("authorization") && !v.trim().is_empty());
    if is_mcp_route && !has_basic_auth && framing.content_length.unwrap_or(0) > 64 * 1024 {
        send_plain_error(&mut stream, 401, "Authorization required for large /mcp payload");
        return Err(ReadRequestError::Responded(401));
    }

    let leftover = buf[parsed_len..].to_vec();
    let allow_100_continue = !is_mcp_route || has_basic_auth;
    if framing.expect_100_continue
        && allow_100_continue
        && version_minor >= 1
        && leftover.is_empty()
        && (stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").is_err() || stream.flush().is_err())
    {
        return Err(ReadRequestError::Closed);
    }

    let (body, has_leftover) = if framing.is_chunked {
        let mut reader = BodyReader::new(&mut stream, leftover, deadline, stop_flag);
        match read_chunked_body(&mut reader, max_body) {
            Ok(b) => (b, reader.has_leftover()),
            Err(ReadRequestError::Responded(code)) => {
                let msg = if code == 413 { "Payload too large" } else { "Malformed chunked body" };
                send_plain_error(&mut stream, code, msg);
                return Err(ReadRequestError::Responded(code));
            }
            Err(ReadRequestError::Timeout) => {
                send_plain_error(&mut stream, 408, "Request timeout");
                return Err(ReadRequestError::Timeout);
            }
            Err(e) => return Err(e),
        }
    } else if let Some(cl) = framing.content_length {
        let mut reader = BodyReader::new(&mut stream, leftover, deadline, stop_flag);
        let mut out = Vec::with_capacity(cl.min(64 * 1024));
        match reader.read_exact_into(&mut out, cl) {
            Ok(()) => (out, reader.has_leftover()),
            Err(ReadRequestError::Timeout) => {
                send_plain_error(&mut stream, 408, "Request timeout");
                return Err(ReadRequestError::Timeout);
            }
            Err(e) => return Err(e),
        }
    } else {
        let has_extra = !leftover.is_empty();
        (Vec::new(), has_extra)
    };

    let parse_us = parse_started.elapsed().as_micros().min(u32::MAX as u128) as u32;
    let total_read_us = read_started.elapsed().as_micros().min(u32::MAX as u128) as u32;
    telemetry::set_active_read_parse(total_read_us.saturating_sub(parse_us).max(header_read_us.min(total_read_us)), parse_us);
    let keep_alive_eligible = compute_keep_alive_eligible(version_minor, &headers, has_leftover);

    Ok(HttpRequest {
        method,
        url,
        version_minor,
        headers,
        body,
        stream: Some(stream),
        keep_alive_eligible,
        server_allows_keep_alive: false,
        req_id: String::new(),
        started_at: None,
    })
}
