// Hardened HTTP/1.1 transport over `std::net::TcpListener` + `httparse` (zero `tokio`).
//
// - True multi-threaded reading: each of the 48 MCP workers reads/parses its own `TcpStream`.
// - Enforces RFC 9112 §6.3 request smuggling guards (rejects CL+TE, conflicting CLs, non-chunked TE).
// - 2-phase body limit by route (`256 KB` public/OAuth, `2 MB` `/mcp`) + `Expect: 100-continue`.
// - Always sends `Connection: close` on non-SSE responses so reverse proxies never pin idle readers.

mod helpers;
pub use self::helpers::*;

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

    pub(super) fn respond(mut self, status: u16, headers: &[(&str, &str)], body: &[u8]) {
        let Some(mut stream) = self.stream.take() else {
            return;
        };
        let is_head = self.method.eq_ignore_ascii_case("HEAD");
        write_http_response(&mut stream, status, headers, body, is_head);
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
) {
    let no_body_status = status == 204 || status == 304 || (100..200).contains(&status);
    let mut head = String::with_capacity(256 + headers.len() * 48);
    head.push_str(&format!("HTTP/1.1 {} {}\r\n", status, reason_phrase(status)));
    if !no_body_status {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("Connection: close\r\n");
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("connection") {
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
    if stream.write_all(head.as_bytes()).is_ok() && !is_head && !no_body_status && !body.is_empty() {
        let _ = stream.write_all(body);
    }
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
}

pub(super) fn send_plain_error(stream: &mut TcpStream, status: u16, msg: &str) {
    let body = serde_json::json!({ "error": msg }).to_string();
    write_http_response(
        stream,
        status,
        &[
            ("Content-Type", "application/json; charset=utf-8"),
            ("Cache-Control", "no-store"),
            ("X-Content-Type-Options", "nosniff"),
        ],
        body.as_bytes(),
        false,
    );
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
    read_request_with_timeout(stream, DEFAULT_READ_TIMEOUT, route_max_body_fn)
}

pub(super) fn read_request_with_timeout(
    mut stream: TcpStream,
    read_timeout: Duration,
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

    let body = if framing.is_chunked {
        let mut reader = BodyReader::new(&mut stream, leftover, deadline);
        match read_chunked_body(&mut reader, max_body) {
            Ok(b) => b,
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
            Ok(()) => out,
            Err(ReadRequestError::Timeout) => {
                send_plain_error(&mut stream, 408, "Request timeout");
                return Err(ReadRequestError::Timeout);
            }
            Err(e) => return Err(e),
        }
    } else {
        Vec::new()
    };

    Ok(HttpRequest {
        method,
        url,
        version_minor,
        headers,
        body,
        stream: Some(stream),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn send_raw_and_read(raw: &[u8], max_body: usize) -> (Result<HttpRequest, ReadRequestError>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let raw_owned = raw.to_vec();
        let client_jh = thread::spawn(move || {
            let mut c = TcpStream::connect(addr).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let _ = c.write_all(&raw_owned);
            let _ = c.flush();
            let mut resp = String::new();
            let _ = c.read_to_string(&mut resp);
            resp
        });
        let (srv_stream, _) = listener.accept().unwrap();
        let res = read_request(srv_stream, |_, _| max_body);
        if let Ok(req) = res {
            let body_copy = req.body().to_vec();
            let hdrs = req.headers().to_vec();
            let method = req.method().to_string();
            let url = req.url().to_string();
            let vm = req.version_minor();
            req.respond(200, &[("Content-Type", "text/plain")], b"ok");
            let resp = client_jh.join().unwrap();
            return (
                Ok(HttpRequest {
                    method,
                    url,
                    version_minor: vm,
                    headers: hdrs,
                    body: body_copy,
                    stream: None,
                }),
                resp,
            );
        }
        let resp = client_jh.join().unwrap();
        (res, resp)
    }

    #[test]
    fn test_get_post_content_length_and_connection_close() {
        let (res, resp) = send_raw_and_read(
            b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:37918\r\nContent-Length: 13\r\n\r\n{\"ping\":true}",
            1024,
        );
        let req = res.unwrap();
        assert_eq!(req.method(), "POST");
        assert_eq!(req.url(), "/mcp");
        assert_eq!(req.body(), b"{\"ping\":true}");
        assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(resp.to_ascii_lowercase().contains("connection: close\r\n"));
    }

    #[test]
    fn test_chunked_encoding_and_413_limit() {
        let (res, resp) = send_raw_and_read(
            b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n",
            64,
        );
        assert_eq!(res.unwrap().body(), b"hello world");
        assert!(resp.starts_with("HTTP/1.1 200 OK"));

        let (err, resp413) = send_raw_and_read(
            b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\n\r\n8\r\n12345678\r\n8\r\n12345678\r\n0\r\n\r\n",
            10,
        );
        assert_eq!(err.err(), Some(ReadRequestError::Responded(413)));
        assert!(resp413.starts_with("HTTP/1.1 413 Payload Too Large"));
    }

    #[test]
    fn test_smuggling_cl_te_and_conflicting_cl_rejected_400() {
        let (err1, r1) = send_raw_and_read(
            b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            1024,
        );
        assert_eq!(err1.err(), Some(ReadRequestError::Responded(400)));
        assert!(r1.starts_with("HTTP/1.1 400 Bad Request"));

        let (err2, r2) = send_raw_and_read(
            b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 5\r\nContent-Length: 10\r\n\r\nhello",
            1024,
        );
        assert_eq!(err2.err(), Some(ReadRequestError::Responded(400)));
        assert!(r2.starts_with("HTTP/1.1 400 Bad Request"));

        let (err3, r3) = send_raw_and_read(
            b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n",
            1024,
        );
        assert_eq!(err3.err(), Some(ReadRequestError::Responded(400)));
        assert!(r3.starts_with("HTTP/1.1 400 Bad Request"));
    }

    #[test]
    fn test_expect_100_continue_handshake() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = thread::spawn(move || {
            let mut c = TcpStream::connect(addr).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            c.write_all(
                b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nExpect: 100-continue\r\nContent-Length: 4\r\n\r\n",
            )
            .unwrap();
            c.flush().unwrap();
            let mut interim = [0u8; 64];
            let n = c.read(&mut interim).unwrap();
            let interim_str = String::from_utf8_lossy(&interim[..n]).to_string();
            assert!(interim_str.starts_with("HTTP/1.1 100 Continue\r\n\r\n"), "got: {interim_str}");
            c.write_all(b"ping").unwrap();
            c.flush().unwrap();
            let mut final_resp = String::new();
            let _ = c.read_to_string(&mut final_resp);
            final_resp
        });

        let (srv_stream, _) = listener.accept().unwrap();
        let req = read_request(srv_stream, |_, _| 1024).unwrap();
        assert_eq!(req.body(), b"ping");
        req.respond(200, &[("Content-Type", "text/plain")], b"pong");
        let final_resp = client.join().unwrap();
        assert!(final_resp.starts_with("HTTP/1.1 200 OK"));
    }

    #[test]
    fn test_slowloris_read_timeout() {
        assert_eq!(DEFAULT_READ_TIMEOUT, Duration::from_secs(15));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = thread::spawn(move || {
            let mut c = TcpStream::connect(addr).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let _ = c.write_all(b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\n");
            let _ = c.flush();
            let mut resp = String::new();
            let _ = c.read_to_string(&mut resp);
            resp
        });
        let (srv_stream, _) = listener.accept().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(read_request_with_timeout(srv_stream, Duration::from_millis(200), |_, _| 1024).err());
        });
        let err = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("read_request_with_timeout hung beyond 2s");
        assert_eq!(err, Some(ReadRequestError::Timeout));
        let resp = client.join().unwrap();
        assert!(resp.starts_with("HTTP/1.1 408 Request Timeout"));
    }

    #[test]
    fn test_large_headers_with_coalesced_body_preserves_full_payload() {
        // ~15 KB of valid headers + 3 KB body sent in one burst (exceeds MAX_HEADER_BYTES combined)
        let mut raw = b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:37918\r\n".to_vec();
        for i in 0..75 {
            let line = format!("X-Proxy-Pad-{i:02}: {}\r\n", "a".repeat(180));
            raw.extend_from_slice(line.as_bytes());
        }
        let body = vec![b'Z'; 3072];
        raw.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
        assert!(raw.len() < MAX_HEADER_BYTES, "header block itself must stay <= 16 KB");
        raw.extend_from_slice(&body);
        assert!(raw.len() > MAX_HEADER_BYTES + 1024, "combined header+body must exceed 16 KB");

        let (res, resp) = send_raw_and_read(&raw, 16 * 1024);
        let req = res.expect("large valid headers with >64 headers and coalesced body must succeed");
        assert_eq!(req.body().len(), 3072);
        assert_eq!(req.body(), body.as_slice());
        assert!(resp.starts_with("HTTP/1.1 200 OK"));
    }

    #[test]
    fn test_duplicate_host_rejected_and_http10_no_100_continue() {
        let (err, r400) = send_raw_and_read(
            b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nHost: evil.example\r\n\r\n",
            1024,
        );
        assert_eq!(err.err(), Some(ReadRequestError::Responded(400)));
        assert!(r400.starts_with("HTTP/1.1 400 Bad Request"));

        let (res, resp) = send_raw_and_read(
            b"POST /mcp HTTP/1.0\r\nHost: 127.0.0.1\r\nExpect: 100-continue\r\nContent-Length: 4\r\n\r\nping",
            1024,
        );
        assert_eq!(res.unwrap().body(), b"ping");
        assert!(
            resp.starts_with("HTTP/1.1 200 OK"),
            "HTTP/1.0 must not receive 100 Continue, got: {resp}"
        );
    }

    #[test]
    fn test_204_no_content_omits_content_length() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = thread::spawn(move || {
            let mut c = TcpStream::connect(addr).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            c.write_all(b"OPTIONS /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
            c.flush().unwrap();
            let mut resp = String::new();
            let _ = c.read_to_string(&mut resp);
            resp
        });
        let (srv_stream, _) = listener.accept().unwrap();
        let req = read_request(srv_stream, |_, _| 1024).unwrap();
        req.respond(204, &[("Content-Type", "text/plain")], b"");
        let resp = client.join().unwrap();
        assert!(resp.starts_with("HTTP/1.1 204 No Content\r\n"), "got: {resp}");
        assert!(
            !resp.to_ascii_lowercase().contains("content-length"),
            "RFC 9110 §8.6 forbids Content-Length on 204 responses, got: {resp}"
        );
        assert!(resp.to_ascii_lowercase().contains("connection: close\r\n"));
    }
}
