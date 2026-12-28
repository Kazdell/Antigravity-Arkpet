// Hardened HTTP/1.1 transport over `std::net::TcpListener` + `httparse` (zero `tokio`).
//
// - True multi-threaded reading: each of the 24 MCP workers reads/parses its own `TcpStream`.
// - Enforces RFC 9112 §6.3 request smuggling guards (rejects CL+TE, conflicting CLs, non-chunked TE).
// - 2-phase body limit by route (`256 KB` public/OAuth, `2 MB` `/mcp`) + `Expect: 100-continue`.
// - Bounded HTTP/1.1 Keep-Alive support (non-SSE currently uses `Connection: close` for Go ReverseProxy).

mod helpers;
mod telemetry;
#[cfg(test)]
mod tests;
pub use self::helpers::*;
pub use self::telemetry::*;

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::{Duration, Instant};

pub(super) const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const DEFAULT_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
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
        let mut hdrs: Vec<(&str, &str)> = Vec::with_capacity(headers.len() + 1);
        hdrs.extend_from_slice(headers);
        if !self.req_id.is_empty()
            && !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("x-request-id"))
        {
            hdrs.push(("X-Request-Id", self.req_id.as_str()));
        }
        let ok = write_http_response(&mut stream, status, &hdrs, body, is_head, keep_alive);
        if keep_alive && ok {
            Some(stream)
        } else {
            let _ = stream.shutdown(Shutdown::Write);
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
        head.push_str("Connection: keep-alive\r\nKeep-Alive: timeout=5, max=32\r\n");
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
    let _ = write_http_response(
        stream,
        status,
        &hdrs,
        body.as_bytes(),
        false,
        false,
    );
    let _ = stream.shutdown(Shutdown::Write);
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
}

fn set_remaining_read_timeout(stream: &TcpStream, deadline: Instant) -> Result<(), ReadRequestError> {
    let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
        return Err(ReadRequestError::Timeout);
    };
    let clamped = rem.max(Duration::from_millis(1));
    let _ = stream.set_read_timeout(Some(clamped));
    Ok(())
}

struct BodyReader<'a> {
    stream: &'a mut TcpStream,
    buf: Vec<u8>,
    pos: usize,
    deadline: Instant,
}

impl<'a> BodyReader<'a> {
    fn new(stream: &'a mut TcpStream, leftover: Vec<u8>, deadline: Instant) -> Self {
        Self {
            stream,
            buf: leftover,
            pos: 0,
            deadline,
        }
    }

    fn has_leftover(&self) -> bool {
        self.pos < self.buf.len()
    }

    fn fill(&mut self) -> Result<usize, ReadRequestError> {
        set_remaining_read_timeout(self.stream, self.deadline)?;
        let mut tmp = [0u8; 8192];
        match self.stream.read(&mut tmp) {
            Ok(0) => Ok(0),
            Ok(n) => {
                if self.pos > 0 {
                    self.buf.drain(..self.pos);
                    self.pos = 0;
                }
                self.buf.extend_from_slice(&tmp[..n]);
                Ok(n)
            }
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                Err(ReadRequestError::Timeout)
            }
            Err(_) => Err(ReadRequestError::Closed),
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

struct FramingInfo {
    content_length: Option<usize>,
    is_chunked: bool,
    expect_100_continue: bool,
}

/// Validates RFC 9112 §6.3 framing rules and rejects smuggling vectors.
fn validate_framing(headers: &[(String, String)]) -> Result<FramingInfo, &'static str> {
    let mut content_length: Option<usize> = None;
    let mut te_count = 0usize;
    let mut host_count = 0usize;
    let mut is_chunked = false;
    let mut expect_100_continue = false;

    for (name, val) in headers {
        if name.eq_ignore_ascii_case("host") {
            host_count += 1;
            if host_count > 1 {
                return Err("Duplicate Host header");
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
    mut stream: TcpStream,
    read_timeout: Duration,
    is_keep_alive_reuse: bool,
    route_max_body_fn: impl FnOnce(&str, &str) -> usize,
) -> Result<HttpRequest, ReadRequestError> {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(read_timeout));
    let _ = stream.set_write_timeout(Some(DEFAULT_WRITE_TIMEOUT));

    let deadline = Instant::now() + read_timeout;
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
        if let Err(err) = set_remaining_read_timeout(&stream, deadline) {
            if is_keep_alive_reuse && buf.is_empty() {
                return Err(ReadRequestError::Closed);
            }
            send_plain_error(&mut stream, 408, "Request timeout");
            return Err(err);
        }
        match stream.read(&mut tmp) {
            Ok(0) => return Err(ReadRequestError::Closed),
            Ok(n) => {
                // Never discard bytes read past MAX_HEADER_BYTES: body bytes may coalesce into the
                // same TCP read as the end of a large (13-16 KB) header block.
                buf.extend_from_slice(&tmp[..n]);
            }
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                if is_keep_alive_reuse && buf.is_empty() {
                    return Err(ReadRequestError::Closed);
                }
                send_plain_error(&mut stream, 408, "Request timeout");
                return Err(ReadRequestError::Timeout);
            }
            Err(_) => return Err(ReadRequestError::Closed),
        }
    };

    if header_end > MAX_HEADER_BYTES {
        send_plain_error(&mut stream, 431, "Request headers too large");
        return Err(ReadRequestError::Responded(431));
    }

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

    let max_body = route_max_body_fn(&method, &url);
    if let Some(cl) = framing.content_length {
        if cl > max_body {
            send_plain_error(&mut stream, 413, "Payload too large");
            return Err(ReadRequestError::Responded(413));
        }
    }

    let leftover = buf[parsed_len..].to_vec();
    if framing.expect_100_continue
        && version_minor >= 1
        && leftover.is_empty()
        && (stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").is_err() || stream.flush().is_err())
    {
        return Err(ReadRequestError::Closed);
    }

    let (body, has_leftover) = if framing.is_chunked {
        let mut reader = BodyReader::new(&mut stream, leftover, deadline);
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
        let mut reader = BodyReader::new(&mut stream, leftover, deadline);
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
    })
}
