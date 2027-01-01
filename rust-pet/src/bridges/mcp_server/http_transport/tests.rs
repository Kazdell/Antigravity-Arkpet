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
        let ka = req.keep_alive_eligible();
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
                keep_alive_eligible: ka,
                server_allows_keep_alive: false,
                req_id: String::new(),
                started_at: None,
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
            b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer test\r\nExpect: 100-continue\r\nContent-Length: 4\r\n\r\n",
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
    assert_eq!(DEFAULT_READ_TIMEOUT, Duration::from_secs(30));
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

#[test]
fn test_keep_alive_eligibility_and_response_policy_rules() {
    let hdrs_default = vec![("Host".to_string(), "127.0.0.1:37918".to_string())];
    let hdrs_close = vec![
        ("Host".to_string(), "127.0.0.1:37918".to_string()),
        ("Connection".to_string(), "keep-alive, Close".to_string()),
    ];

    assert!(compute_keep_alive_eligible(1, &hdrs_default, false));
    assert!(!compute_keep_alive_eligible(0, &hdrs_default, false));
    assert!(!compute_keep_alive_eligible(1, &hdrs_close, false));
    assert!(!compute_keep_alive_eligible(1, &hdrs_default, true));

    assert!(should_keep_alive_response(true, true, 200));
    assert!(should_keep_alive_response(true, true, 202));
    assert!(should_keep_alive_response(true, true, 404));
    assert!(!should_keep_alive_response(true, true, 400));
    assert!(!should_keep_alive_response(true, true, 408));
    assert!(!should_keep_alive_response(true, true, 413));
    assert!(!should_keep_alive_response(true, true, 431));
    assert!(!should_keep_alive_response(true, true, 500));
    assert!(!should_keep_alive_response(true, true, 503));
    assert!(!should_keep_alive_response(true, false, 200));
    assert!(!should_keep_alive_response(false, true, 200));
}

fn read_single_http_response(stream: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        let n = stream.read(&mut tmp).unwrap();
        assert!(n > 0, "unexpected EOF before HTTP headers");
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let cl = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    while buf.len() < header_end + cl {
        let n = stream.read(&mut tmp).unwrap();
        assert!(n > 0, "unexpected EOF before HTTP body");
        buf.extend_from_slice(&tmp[..n]);
    }
    String::from_utf8_lossy(&buf[..header_end + cl]).to_string()
}

#[test]
fn test_keep_alive_reuses_single_tcp_stream_across_three_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let server_jh = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        for idx in 0..3usize {
            let mut req = read_request_keep_alive(
                stream,
                Duration::from_secs(2),
                idx > 0,
                |_, _| 1024,
            )
            .unwrap();
            let allow_ka = idx < 2;
            req.set_server_allows_keep_alive(allow_ka);
            let body = format!("resp-{idx}");
            let next = req.respond(200, &[("Content-Type", "text/plain")], body.as_bytes());
            if allow_ka {
                stream = next.expect("keep-alive must return Some(TcpStream)");
            } else {
                assert!(next.is_none(), "final request must close stream");
                return;
            }
        }
    });

    let mut client = TcpStream::connect(addr).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    for idx in 0..3usize {
        client
            .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        client.flush().unwrap();
        let resp = read_single_http_response(&mut client);
        assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"), "got: {resp}");
        assert!(resp.ends_with(&format!("resp-{idx}")), "got: {resp}");
        let lower = resp.to_ascii_lowercase();
        if idx < 2 {
            assert!(lower.contains("connection: keep-alive\r\n"), "got: {resp}");
            assert!(lower.contains("keep-alive: timeout=120, max=512\r\n"), "got: {resp}");
        } else {
            assert!(lower.contains("connection: close\r\n"), "got: {resp}");
        }
    }
    server_jh.join().unwrap();
}

#[test]
fn test_keep_alive_idle_reuse_closes_silently_without_408() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let client = thread::spawn(move || {
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        // Send nothing on an idle keep-alive socket; expect clean EOF (0 bytes), NEVER 408.
        let mut resp = String::new();
        let _ = c.read_to_string(&mut resp);
        resp
    });

    let (srv_stream, _) = listener.accept().unwrap();
    let res = read_request_keep_alive(srv_stream, Duration::from_millis(120), true, |_, _| 1024);
    assert_eq!(res.err(), Some(ReadRequestError::Closed));
    let resp = client.join().unwrap();
    assert!(
        resp.is_empty(),
        "idle keep-alive reuse must close silently without 408, got: {resp:?}"
    );
}

#[test]
fn test_keep_alive_forces_close_on_client_close_leftover_and_400_or_500() {
    // 1. Client Connection: close
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let c1 = thread::spawn(move || {
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        c.write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut resp = String::new();
        let _ = c.read_to_string(&mut resp);
        resp
    });
    let (s1, _) = listener.accept().unwrap();
    let mut r1 = read_request(s1, |_, _| 1024).unwrap();
    r1.set_server_allows_keep_alive(true);
    assert!(r1.respond(200, &[], b"ok").is_none());
    assert!(c1.join().unwrap().to_ascii_lowercase().contains("connection: close\r\n"));

    // 2. Pipelined leftover bytes -> must force Connection: close
    let c2 = thread::spawn(move || {
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        c.write_all(
            b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\n\r\nokGET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        )
        .unwrap();
        let mut resp = String::new();
        let _ = c.read_to_string(&mut resp);
        resp
    });
    let (s2, _) = listener.accept().unwrap();
    let mut r2 = read_request(s2, |_, _| 1024).unwrap();
    assert!(!r2.keep_alive_eligible());
    r2.set_server_allows_keep_alive(true);
    assert!(r2.respond(200, &[], b"ok").is_none());
    assert!(c2.join().unwrap().to_ascii_lowercase().contains("connection: close\r\n"));

    // 3. Status 400 and 500 -> must force Connection: close even if client is eligible
    for status in [400u16, 500u16] {
        let c3 = thread::spawn(move || {
            let mut c = TcpStream::connect(addr).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            c.write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
            let mut resp = String::new();
            let _ = c.read_to_string(&mut resp);
            resp
        });
        let (s3, _) = listener.accept().unwrap();
        let mut r3 = read_request(s3, |_, _| 1024).unwrap();
        assert!(r3.keep_alive_eligible());
        r3.set_server_allows_keep_alive(true);
        assert!(r3.respond(status, &[], b"err").is_none());
        assert!(c3.join().unwrap().to_ascii_lowercase().contains("connection: close\r\n"));
    }
}

#[test]
fn test_phase_b_monotonic_header_deadline_clamps_slowloris() {
    assert_eq!(clamp_header_deadline_ms(0, 30_000, 10_000), 10_000);
    assert_eq!(clamp_header_deadline_ms(50_000, 80_000, 10_000), 60_000);
    assert_eq!(clamp_header_deadline_ms(1_000, 5_000, 10_000), 5_000);
}

#[test]
fn test_m5_send_plain_error_attaches_retry_after_only_for_503_and_429() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    for (status, expect_retry) in [(503u16, true), (429u16, true), (400u16, false), (408u16, false), (413u16, false)] {
        let client = thread::spawn(move || {
            let mut c = TcpStream::connect(addr).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut resp = String::new();
            let _ = c.read_to_string(&mut resp);
            resp
        });
        let (mut srv, _) = listener.accept().unwrap();
        send_plain_error(&mut srv, status, "err");
        let resp = client.join().unwrap().to_ascii_lowercase();
        assert_eq!(
            resp.contains("retry-after: 2\r\n"),
            expect_retry,
            "status {status} unexpected Retry-After in: {resp}"
        );
    }
}
