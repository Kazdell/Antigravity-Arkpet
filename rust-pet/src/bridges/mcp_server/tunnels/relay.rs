//! ArkPet Relay Manager: outbound WinHTTP WebSocket -> Cloudflare Worker/DO -> `127.0.0.1:<port>`.
//! Zero-trust proxy: injects `X-ArkPet-Relay: 1`, `X-Forwarded-Proto: https`, strips hop-by-hop headers,
//! streams `64 KiB` binary chunks, and cancels local `TcpStream` immediately on `req_cancel`.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::core::assistant::AssistantStore;

use super::super::lock_mutex;
use super::relay_proto::{
    decode_binary_frame, decode_text_frame, encode_res_chunk, encode_res_err, encode_res_head,
    RelayInboundFrame, RELAY_CHUNK_BYTES, RELAY_MAX_BODY_BYTES, RELAY_PING_INTERVAL_SECS,
};
use super::relay_ws::{WinHttpWsClient, WsFrame};

const RELAY_BACKOFFS_SECS: [u64; 5] = [1, 3, 8, 20, 30];
const DEFAULT_RELAY_CONNECT_TIMEOUT_MS: i32 = 5_000;
const MAX_RELAY_INFLIGHT: usize = 32;
const MAX_PENDING_BODIES: usize = MAX_RELAY_INFLIGHT * 2;
const PENDING_BODY_TTL: Duration = Duration::from_secs(30);
const MAX_RESP_HEADER_BYTES: usize = 64 * 1024;

fn relay_backoff_secs(attempt: usize) -> u64 {
    RELAY_BACKOFFS_SECS.get(attempt).copied().unwrap_or(30)
}

/// Jittered reconnect backoff in milliseconds (+0..=25% deterministic jitter from `jitter_seed`).
fn relay_backoff_ms_with_jitter(attempt: usize, jitter_seed: u64) -> u64 {
    let base_ms = relay_backoff_secs(attempt).saturating_mul(1_000);
    let max_jitter = (base_ms / 4).max(1);
    base_ms.saturating_add(jitter_seed % (max_jitter + 1))
}

/// Deduplicates consecutive identical offline/connect errors in DIAG; resets on reconnect.
#[derive(Default)]
struct RelayDiagDedup {
    last_error: Option<String>,
    suppressed_dupes: u32,
}

impl RelayDiagDedup {
    fn should_emit(&mut self, err: &str) -> bool {
        if self.last_error.as_deref() == Some(err) {
            self.suppressed_dupes = self.suppressed_dupes.saturating_add(1);
            false
        } else {
            self.last_error = Some(err.to_string());
            self.suppressed_dupes = 0;
            true
        }
    }

    fn reset(&mut self) {
        self.last_error = None;
        self.suppressed_dupes = 0;
    }
}

fn extract_https_host(base_url: &str) -> Option<String> {
    let rest = base_url.trim().trim_end_matches('/').strip_prefix("https://")?;
    let host = rest.split('/').next().unwrap_or("").trim().to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

fn is_stripped_req_header(lower_name: &str) -> bool {
    matches!(
        lower_name,
        "transfer-encoding"
            | "connection"
            | "keep-alive"
            | "upgrade"
            | "te"
            | "trailer"
            | "proxy-connection"
            | "host"
            | "content-length"
            | "accept-encoding"
            | "x-arkpet-relay"
            | "x-forwarded-proto"
    )
}

fn is_stripped_resp_header(lower_name: &str) -> bool {
    matches!(lower_name, "transfer-encoding" | "connection" | "keep-alive" | "upgrade")
}

const MAX_CHUNK_LINE_BYTES: usize = 8192;

struct ChunkedDecoder { buf: Vec<u8>, cursor: usize, remaining: usize, expect_crlf: bool, done: bool }

impl ChunkedDecoder {
    fn new() -> Self {
        Self { buf: Vec::new(), cursor: 0, remaining: 0, expect_crlf: false, done: false }
    }

    fn consume(&mut self, n: usize) {
        self.cursor = (self.cursor + n).min(self.buf.len());
        if self.cursor >= 4096 && self.cursor * 2 >= self.buf.len() {
            self.buf.drain(..self.cursor);
            self.cursor = 0;
        }
    }

    fn finish(&mut self) {
        self.done = true;
        self.buf.clear();
        self.cursor = 0;
    }

    fn push(&mut self, input: &[u8]) -> Result<(Vec<u8>, bool), &'static str> {
        if self.done { return Ok((Vec::new(), true)); }
        self.buf.extend_from_slice(input);
        let mut out = Vec::new();
        loop {
            if self.remaining > 0 {
                let take = self.remaining.min(self.buf.len() - self.cursor);
                if take == 0 { break; }
                out.extend_from_slice(&self.buf[self.cursor..self.cursor + take]);
                self.consume(take);
                self.remaining -= take;
                if self.remaining == 0 { self.expect_crlf = true; }
                continue;
            }
            if self.expect_crlf {
                let rem = &self.buf[self.cursor..];
                if rem.starts_with(b"\r\n") { self.consume(2); self.expect_crlf = false; }
                else if rem.starts_with(b"\n") { self.consume(1); self.expect_crlf = false; }
                else if rem.is_empty() || rem == b"\r" { break; }
                else { self.finish(); return Err("invalid chunk terminator"); }
                continue;
            }
            let Some(nl) = self.buf[self.cursor..].iter().position(|&b| b == b'\n') else {
                if self.buf.len() - self.cursor > MAX_CHUNK_LINE_BYTES {
                    self.finish();
                    return Err("chunk size line too long");
                }
                break;
            };
            let Ok(raw) = std::str::from_utf8(&self.buf[self.cursor..self.cursor + nl]) else {
                self.finish();
                return Err("invalid chunk size encoding");
            };
            let hex = raw.trim().split(';').next().unwrap_or("").trim();
            let Ok(sz) = usize::from_str_radix(hex, 16) else {
                self.finish();
                return Err("invalid chunk size");
            };
            self.consume(nl + 1);
            if sz == 0 { self.finish(); return Ok((out, true)); }
            self.remaining = sz;
        }
        Ok((out, false))
    }
}

struct ActiveStreamGuard {
    map: Arc<Mutex<HashMap<String, TcpStream>>>,
    id: String,
    inflight: Arc<AtomicUsize>,
}

impl Drop for ActiveStreamGuard {
    fn drop(&mut self) {
        lock_mutex(&self.map).remove(&self.id);
        self.inflight.fetch_sub(1, Ordering::AcqRel);
    }
}

struct PendingReq {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn build_local_http_request(req: &PendingReq, relay_host: &str) -> Vec<u8> {
    let target = if req.query.is_empty() {
        req.path.clone()
    } else {
        format!("{}?{}", req.path, req.query)
    };
    let mut out = format!("{} {} HTTP/1.1\r\n", req.method, target).into_bytes();
    let mut has_xff = false;
    let mut cf_ip = String::new();
    for (k, v) in &req.headers {
        let lower = k.to_ascii_lowercase();
        if is_stripped_req_header(&lower) {
            continue;
        }
        if lower == "x-forwarded-for" {
            has_xff = true;
        } else if lower == "cf-connecting-ip" {
            cf_ip = v.trim().to_string();
        }
        out.extend_from_slice(k.as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(v.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    if !has_xff {
        let ip = if cf_ip.is_empty() { "0.0.0.0" } else { cf_ip.as_str() };
        out.extend_from_slice(format!("X-Forwarded-For: {ip}\r\n").as_bytes());
    }
    out.extend_from_slice(format!("Host: {relay_host}\r\n").as_bytes());
    out.extend_from_slice(b"X-Forwarded-Proto: https\r\n");
    out.extend_from_slice(b"X-ArkPet-Relay: 1\r\n");
    out.extend_from_slice(format!("Content-Length: {}\r\n", req.body.len()).as_bytes());
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    out.extend_from_slice(&req.body);
    out
}

fn forward_to_local_mcp<F>(
    id: &str,
    req: PendingReq,
    local_port: u16,
    relay_host: &str,
    active_streams: &Arc<Mutex<HashMap<String, TcpStream>>>,
    inflight: &Arc<AtomicUsize>,
    mut emit_frame: F,
) where
    F: FnMut(Result<Vec<u8>, String>),
{
    let _guard = ActiveStreamGuard {
        map: Arc::clone(active_streams),
        id: id.to_string(),
        inflight: Arc::clone(inflight),
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], local_port));
    let mut stream = match TcpStream::connect_timeout(&addr, Duration::from_secs(3)) {
        Ok(s) => s,
        Err(e) => {
            emit_frame(Err(encode_res_err(id, 502, &format!("local MCP connect failed: {e}"))));
            return;
        }
    };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    if let Ok(cloned) = stream.try_clone() {
        lock_mutex(active_streams).insert(id.to_string(), cloned);
    }

    let raw_req = build_local_http_request(&req, relay_host);
    if let Err(e) = stream.write_all(&raw_req).and_then(|_| stream.flush()) {
        emit_frame(Err(encode_res_err(id, 502, &format!("local MCP write failed: {e}"))));
        return;
    }

    let mut hdr_buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let (status, resp_headers, is_chunked, header_end) = loop {
        match stream.read(&mut tmp) {
            Ok(0) => {
                emit_frame(Err(encode_res_err(id, 502, "local MCP closed before headers")));
                return;
            }
            Ok(n) => {
                hdr_buf.extend_from_slice(&tmp[..n]);
                if hdr_buf.len() > MAX_RESP_HEADER_BYTES {
                    emit_frame(Err(encode_res_err(id, 502, "local MCP response headers too large")));
                    return;
                }
                let mut parsed_hdrs = [httparse::EMPTY_HEADER; 64];
                let mut resp = httparse::Response::new(&mut parsed_hdrs);
                match resp.parse(&hdr_buf) {
                    Ok(httparse::Status::Complete(end)) => {
                        let code = resp.code.unwrap_or(502);
                        let mut out_h = Vec::new();
                        let mut chunked = false;
                        for h in resp.headers.iter() {
                            let lower = h.name.to_ascii_lowercase();
                            let val = String::from_utf8_lossy(h.value).into_owned();
                            if lower == "transfer-encoding" && val.to_ascii_lowercase().contains("chunked") {
                                chunked = true;
                            }
                            if is_stripped_resp_header(&lower) {
                                continue;
                            }
                            out_h.push((h.name.to_string(), val));
                        }
                        break (code, out_h, chunked, end);
                    }
                    Ok(httparse::Status::Partial) => continue,
                    Err(e) => {
                        emit_frame(Err(encode_res_err(id, 502, &format!("bad local HTTP response: {e}"))));
                        return;
                    }
                }
            }
            Err(e) => {
                emit_frame(Err(encode_res_err(id, 502, &format!("local MCP read failed: {e}"))));
                return;
            }
        }
    };

    let is_sse = resp_headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("content-type") && v.to_ascii_lowercase().contains("text/event-stream")
    });
    match encode_res_head(id, status, &resp_headers, is_sse) {
        Ok(head_frame) => emit_frame(Ok(head_frame)),
        Err(_) => {
            emit_frame(Err(encode_res_err(id, 502, "Response head encode failed")));
            return;
        }
    }

    let mut decoder = ChunkedDecoder::new();
    let emit_slice = |data: &[u8], emit: &mut F| {
        for chunk in data.chunks(RELAY_CHUNK_BYTES) {
            if let Ok(f) = encode_res_chunk(id, false, chunk) {
                emit(Ok(f));
            }
        }
    };

    let leftover = &hdr_buf[header_end..];
    if is_chunked {
        match decoder.push(leftover) {
            Ok((decoded, finished)) => {
                emit_slice(&decoded, &mut emit_frame);
                if finished {
                    if let Ok(f) = encode_res_chunk(id, true, &[]) { emit_frame(Ok(f)); }
                    return;
                }
            }
            Err(msg) => { emit_frame(Err(encode_res_err(id, 502, msg))); return; }
        }
    } else {
        emit_slice(leftover, &mut emit_frame);
    }

    let mut body_buf = vec![0u8; RELAY_CHUNK_BYTES];
    loop {
        match stream.read(&mut body_buf) {
            Ok(0) => {
                if is_chunked && !decoder.done {
                    emit_frame(Err(encode_res_err(id, 502, "local MCP premature EOF")));
                } else if let Ok(f) = encode_res_chunk(id, true, &[]) {
                    emit_frame(Ok(f));
                }
                break;
            }
            Ok(n) => {
                if is_chunked {
                    match decoder.push(&body_buf[..n]) {
                        Ok((decoded, finished)) => {
                            emit_slice(&decoded, &mut emit_frame);
                            if finished {
                                if let Ok(f) = encode_res_chunk(id, true, &[]) { emit_frame(Ok(f)); }
                                break;
                            }
                        }
                        Err(msg) => { emit_frame(Err(encode_res_err(id, 502, msg))); break; }
                    }
                } else {
                    emit_slice(&body_buf[..n], &mut emit_frame);
                }
            }
            Err(e) => {
                emit_frame(Err(encode_res_err(id, 502, &format!("local MCP read failed: {e}"))));
                break;
            }
        }
    }
}

struct RelayInner {
    state: String,
    relay_host: String,
    device_id: String,
    error: String,
    reconnect_attempt: usize,
    active_ws: Option<WinHttpWsClient>,
}

pub(super) struct ArkPetRelayManager {
    store: Arc<AssistantStore>,
    status_seq: Arc<AtomicU64>,
    generation: Arc<AtomicU64>,
    desired: Arc<AtomicBool>,
    wake_lock: Arc<Mutex<()>>,
    wake_cv: Arc<Condvar>,
    inner: Arc<Mutex<RelayInner>>,
}

impl ArkPetRelayManager {
    pub(super) fn new(store: Arc<AssistantStore>, status_seq: Arc<AtomicU64>) -> Self {
        Self {
            store,
            status_seq,
            generation: Arc::new(AtomicU64::new(0)),
            desired: Arc::new(AtomicBool::new(false)),
            wake_lock: Arc::new(Mutex::new(())),
            wake_cv: Arc::new(Condvar::new()),
            inner: Arc::new(Mutex::new(RelayInner {
                state: "stopped".into(),
                relay_host: String::new(),
                device_id: String::new(),
                error: String::new(),
                reconnect_attempt: 0,
                active_ws: None,
            })),
        }
    }

    fn bump(&self) {
        self.status_seq.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn is_active_fast(&self) -> bool {
        let g = lock_mutex(&self.inner);
        self.desired.load(Ordering::Acquire) && !g.relay_host.is_empty()
    }

    pub(super) fn is_desired_or_active(&self) -> bool {
        self.desired.load(Ordering::Acquire)
            || matches!(
                lock_mutex(&self.inner).state.as_str(),
                "starting" | "running" | "reconnecting"
            )
    }

    pub(super) fn public_host_fast(&self) -> Option<String> {
        let g = lock_mutex(&self.inner);
        (!g.relay_host.is_empty()).then(|| g.relay_host.clone())
    }

    pub(super) fn active_device_id_fast(&self) -> Option<String> {
        let g = lock_mutex(&self.inner);
        (self.desired.load(Ordering::Acquire) && !g.device_id.is_empty())
            .then(|| g.device_id.clone())
    }

    pub(super) fn public_health_probe_target(&self) -> Option<(String, String)> {
        let g = lock_mutex(&self.inner);
        if self.desired.load(Ordering::Acquire) && !g.relay_host.is_empty() && !g.device_id.is_empty() {
            Some((g.relay_host.clone(), format!("/u/{}/health", g.device_id)))
        } else {
            None
        }
    }

    pub(super) fn wake_now(&self) {
        let _g = lock_mutex(&self.wake_lock);
        self.wake_cv.notify_all();
    }

    pub(super) fn status(&self) -> Value {
        let relay_url = self.store.get_relay_url();
        let g = lock_mutex(&self.inner);
        let configured = !relay_url.is_empty();
        let public_origin = if g.state == "running" && !g.relay_host.is_empty() && !g.device_id.is_empty() {
            format!("https://{}/u/{}", g.relay_host, g.device_id)
        } else {
            String::new()
        };
        let mcp_url = if public_origin.is_empty() {
            String::new()
        } else {
            format!("{public_origin}/mcp")
        };
        json!({
            "provider": "relay",
            "permanent": true,
            "installed": configured,
            "loggedIn": configured,
            "relayUrl": relay_url,
            "deviceId": g.device_id,
            "state": g.state,
            "publicOrigin": public_origin,
            "publicUrl": public_origin,
            "mcpUrl": mcp_url,
            "error": g.error,
            "reconnectAttempt": g.reconnect_attempt,
            "maxReconnectAttempts": RELAY_BACKOFFS_SECS.len(),
        })
    }

    pub(super) fn start(&self, local_port: u16) -> Value {
        let relay_url = self.store.get_relay_url();
        let Some(relay_host) = extract_https_host(&relay_url) else {
            let msg = "Chưa cấu hình ArkPet Relay URL (deploy relay-worker hoặc dán URL Worker trong ? Hướng dẫn).".to_string();
            {
                let mut g = lock_mutex(&self.inner);
                g.state = "error".into();
                g.error = msg.clone();
            }
            self.bump();
            return json!({ "ok": false, "error": msg });
        };
        let (device_id, device_secret) = match self.store.ensure_relay_credentials() {
            Ok(pair) => pair,
            Err(e) => {
                let mut g = lock_mutex(&self.inner);
                g.state = "error".into();
                g.error = e.clone();
                drop(g);
                self.bump();
                return json!({ "ok": false, "error": e });
            }
        };

        let my_gen = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.desired.store(true, Ordering::Release);
        let old_ws = {
            let mut g = lock_mutex(&self.inner);
            let old = g.active_ws.take();
            g.state = "starting".into();
            g.relay_host = relay_host.clone();
            g.device_id = device_id.clone();
            g.error.clear();
            g.reconnect_attempt = 0;
            old
        };
        if let Some(ws) = old_ws { ws.close_async(); }
        self.bump();
        self.wake_now();

        let generation = Arc::clone(&self.generation);
        let desired = Arc::clone(&self.desired);
        let inner = Arc::clone(&self.inner);
        let status_seq = Arc::clone(&self.status_seq);
        let wake_lock = Arc::clone(&self.wake_lock);
        let wake_cv = Arc::clone(&self.wake_cv);

        let spawned = thread::Builder::new()
            .name("ArkPetRelayLoop".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let wss_url = format!("wss://{relay_host}/agent/{device_id}");
                let mut attempt = 0usize;
                let mut diag_dedup = RelayDiagDedup::default();
                while generation.load(Ordering::Acquire) == my_gen && desired.load(Ordering::Acquire) {
                    let ws = match WinHttpWsClient::connect(
                        &wss_url,
                        &device_secret,
                        DEFAULT_RELAY_CONNECT_TIMEOUT_MS,
                    ) {
                        Ok(c) => c,
                        Err(e) => {
                            if generation.load(Ordering::Acquire) != my_gen {
                                break;
                            }
                            let next_attempt = attempt.saturating_add(1);
                            if diag_dedup.should_emit(&e) {
                                crate::core::record_diagnostic(
                                    "arkpet_relay",
                                    &format!(
                                        "connect failed host={relay_host} attempt={next_attempt} timeout_ms={DEFAULT_RELAY_CONNECT_TIMEOUT_MS}: {e}"
                                    ),
                                );
                            }
                            {
                                let mut g = lock_mutex(&inner);
                                g.state = "reconnecting".into();
                                g.error = e;
                                g.reconnect_attempt = next_attempt;
                            }
                            status_seq.fetch_add(1, Ordering::Relaxed);
                            let seed = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.subsec_nanos() as u64)
                                .unwrap_or(next_attempt as u64);
                            let wait = Duration::from_millis(relay_backoff_ms_with_jitter(attempt, seed));
                            attempt = next_attempt;
                            let guard = lock_mutex(&wake_lock);
                            if generation.load(Ordering::Acquire) == my_gen && desired.load(Ordering::Acquire) {
                                let _ = wake_cv.wait_timeout(guard, wait);
                            }
                            continue;
                        }
                    };

                    let connected_at = Instant::now();
                    diag_dedup.reset();
                    {
                        let mut g = lock_mutex(&inner);
                        g.state = "running".into();
                        g.error.clear();
                        g.reconnect_attempt = 0;
                        g.active_ws = Some(ws.clone());
                    }
                    status_seq.fetch_add(1, Ordering::Relaxed);

                    let conn_alive = Arc::new(AtomicBool::new(true));
                    let ping_alive = Arc::clone(&conn_alive);
                    let ping_ws = ws.clone();
                    let ping_thread = thread::Builder::new()
                        .name("ArkPetRelayPing".into())
                        .stack_size(256 * 1024)
                        .spawn(move || {
                            let mut ticks = 0u64;
                            while ping_alive.load(Ordering::Acquire) {
                                thread::sleep(Duration::from_millis(500));
                                ticks += 1;
                                if ticks >= RELAY_PING_INTERVAL_SECS * 2 {
                                    ticks = 0;
                                    if ping_ws.send_text("ping").is_err() {
                                        break;
                                    }
                                }
                            }
                        })
                        .ok();

                    let active_streams: Arc<Mutex<HashMap<String, TcpStream>>> = Arc::new(Mutex::new(HashMap::new()));
                    let inflight = Arc::new(AtomicUsize::new(0));
                    let mut pending_bodies: HashMap<String, (PendingReq, Instant)> = HashMap::new();
                    let mut ws_scratch = vec![0u8; 32 * 1024];

                    while generation.load(Ordering::Acquire) == my_gen && desired.load(Ordering::Acquire) {
                        match ws.recv_frame_into(&mut ws_scratch) {
                            Ok(Some(WsFrame::Text(txt))) => {
                                if let Ok(Some(RelayInboundFrame::Cancel { id })) = decode_text_frame(&txt) {
                                    pending_bodies.remove(&id);
                                    if let Some(s) = lock_mutex(&active_streams).remove(&id) {
                                        let _ = s.shutdown(Shutdown::Both);
                                    }
                                }
                            }
                            Ok(Some(WsFrame::Binary(bin))) => {
                                let Ok(frame) = decode_binary_frame(&bin) else { continue; };
                                match frame {
                                    RelayInboundFrame::Head { id, method, path, query, headers, has_body, initial_chunk } => {
                                        pending_bodies.retain(|_, (_, ts)| ts.elapsed() < PENDING_BODY_TTL);
                                        if initial_chunk.len() > RELAY_MAX_BODY_BYTES {
                                            let _ = ws.send_text(&encode_res_err(&id, 413, "Payload too large"));
                                            continue;
                                        }
                                        let req = PendingReq { method, path, query, headers, body: initial_chunk };
                                        if has_body {
                                            if pending_bodies.len() >= MAX_PENDING_BODIES && !pending_bodies.contains_key(&id) {
                                                let _ = ws.send_text(&encode_res_err(&id, 503, "Relay pending queue full"));
                                                continue;
                                            }
                                            pending_bodies.insert(id, (req, Instant::now()));
                                        } else {
                                            spawn_forward(id, req, local_port, &relay_host, &ws, &active_streams, &inflight);
                                        }
                                    }
                                    RelayInboundFrame::Chunk { id, done, data } => {
                                        if let Some((req, _)) = pending_bodies.get_mut(&id) {
                                            if req.body.len().saturating_add(data.len()) > RELAY_MAX_BODY_BYTES {
                                                pending_bodies.remove(&id);
                                                let _ = ws.send_text(&encode_res_err(&id, 413, "Payload too large"));
                                                continue;
                                            }
                                            req.body.extend_from_slice(&data);
                                        }
                                        if done {
                                            if let Some((req, _)) = pending_bodies.remove(&id) {
                                                spawn_forward(id, req, local_port, &relay_host, &ws, &active_streams, &inflight);
                                            }
                                        }
                                    }
                                    RelayInboundFrame::Cancel { id } => {
                                        pending_bodies.remove(&id);
                                        if let Some(s) = lock_mutex(&active_streams).remove(&id) {
                                            let _ = s.shutdown(Shutdown::Both);
                                        }
                                    }
                                }
                            }
                            Ok(None) | Err(_) => break,
                        }
                    }

                    conn_alive.store(false, Ordering::Release);
                    ws.close();
                    for (_, s) in lock_mutex(&active_streams).drain() {
                        let _ = s.shutdown(Shutdown::Both);
                    }
                    if let Some(ph) = ping_thread {
                        let _ = ph.join();
                    }
                    let still_desired = generation.load(Ordering::Acquire) == my_gen && desired.load(Ordering::Acquire);
                    {
                        let mut g = lock_mutex(&inner);
                        if generation.load(Ordering::Acquire) == my_gen {
                            g.active_ws = None;
                        }
                        if still_desired {
                            g.state = "reconnecting".into();
                        }
                    }
                    status_seq.fetch_add(1, Ordering::Relaxed);
                    if connected_at.elapsed() >= Duration::from_secs(5) {
                        attempt = 0;
                    } else if still_desired {
                        attempt = attempt.saturating_add(1);
                        let wait = Duration::from_secs(relay_backoff_secs(attempt));
                        let guard = lock_mutex(&wake_lock);
                        if generation.load(Ordering::Acquire) == my_gen && desired.load(Ordering::Acquire) {
                            let _ = wake_cv.wait_timeout(guard, wait);
                        }
                    }
                }
            });

        if spawned.is_err() {
            self.desired.store(false, Ordering::Release);
            let mut g = lock_mutex(&self.inner);
            g.state = "error".into();
            g.error = "Failed to spawn ArkPet Relay thread".into();
            drop(g);
            self.bump();
            return json!({ "ok": false, "error": "Failed to spawn ArkPet Relay thread" });
        }

        let mut st = self.status();
        if let Some(obj) = st.as_object_mut() {
            obj.insert("ok".into(), Value::Bool(true));
        }
        st
    }

    pub(super) fn stop(&self) -> Value {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.desired.store(false, Ordering::Release);
        let old_ws = {
            let mut g = lock_mutex(&self.inner);
            let old = g.active_ws.take();
            g.state = "stopped".into();
            g.error.clear();
            g.reconnect_attempt = 0;
            old
        };
        if let Some(ws) = old_ws { ws.close_async(); }
        self.wake_now();
        self.bump();
        let mut st = self.status();
        if let Some(obj) = st.as_object_mut() {
            obj.insert("ok".into(), Value::Bool(true));
        }
        st
    }
}

fn spawn_forward(
    id: String,
    req: PendingReq,
    local_port: u16,
    relay_host: &str,
    ws: &WinHttpWsClient,
    active_streams: &Arc<Mutex<HashMap<String, TcpStream>>>,
    inflight: &Arc<AtomicUsize>,
) {
    if inflight.fetch_add(1, Ordering::AcqRel) >= MAX_RELAY_INFLIGHT {
        inflight.fetch_sub(1, Ordering::AcqRel);
        let _ = ws.send_text(&encode_res_err(&id, 503, "Relay busy"));
        return;
    }
    let id_c = id.clone();
    let ws_c = ws.clone();
    let host_c = relay_host.to_string();
    let streams_c = Arc::clone(active_streams);
    let inflight_c = Arc::clone(inflight);
    if thread::Builder::new()
        .name("ArkPetRelayFwd".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            forward_to_local_mcp(&id_c, req, local_port, &host_c, &streams_c, &inflight_c, |res| {
                match res {
                    Ok(bin) => { let _ = ws_c.send_binary(&bin); }
                    Err(txt) => { let _ = ws_c.send_text(&txt); }
                }
            });
        })
        .is_err()
    {
        inflight.fetch_sub(1, Ordering::AcqRel);
        let _ = ws.send_text(&encode_res_err(&id, 503, "Relay worker spawn failed"));
    }
}

#[cfg(test)]
#[path = "relay_tests.rs"]
mod tests;
