//! Pure WinHTTP native WebSocket client (`0` new crates; uses `windows-sys` `Win32_Networking_WinHttp`).
//! Handles handle lifetimes via `Arc<WsHandleSet>` so `WinHttpCloseHandle` only runs after all threads drop.

use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
    WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts, WinHttpWebSocketCompleteUpgrade,
    WinHttpWebSocketReceive, WinHttpWebSocketSend, WinHttpWebSocketShutdown,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_FLAG_SECURE,
    WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    WINHTTP_WEB_SOCKET_BINARY_FRAGMENT_BUFFER_TYPE,
    WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE, WINHTTP_WEB_SOCKET_BUFFER_TYPE,
    WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE, WINHTTP_WEB_SOCKET_SUCCESS_CLOSE_STATUS,
    WINHTTP_WEB_SOCKET_UTF8_FRAGMENT_BUFFER_TYPE, WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE,
};

use super::relay_proto::RELAY_MAX_FRAME_BYTES;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedWsUrl {
    pub(crate) secure: bool,
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) path_and_query: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WsFrame {
    Binary(Vec<u8>),
    Text(String),
}

pub(crate) fn parse_wss_url(raw: &str) -> Result<ParsedWsUrl, String> {
    let url = raw.trim();
    if url.is_empty() || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("invalid WebSocket URL".into());
    }
    let (secure, default_port, rest) = if let Some(r) = url.strip_prefix("wss://") {
        (true, 443u16, r)
    } else if cfg!(test) {
        if let Some(r) = url.strip_prefix("ws://") {
            (false, 80u16, r)
        } else {
            return Err("WebSocket URL must use wss://".into());
        }
    } else {
        return Err("WebSocket URL must use wss://".into());
    };
    let (authority, path_and_query) = if let Some(i) = rest.find('/') {
        (&rest[..i], rest[i..].to_string())
    } else if let Some(i) = rest.find('?') {
        (&rest[..i], format!("/{}", &rest[i..]))
    } else {
        (rest, "/".to_string())
    };
    if authority.is_empty() || authority.contains('@') {
        return Err("invalid WebSocket host authority".into());
    }
    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p.parse::<u16>().map_err(|_| "invalid WebSocket port".to_string())?;
        if port == 0 || h.is_empty() {
            return Err("invalid WebSocket host:port".into());
        }
        (h.to_ascii_lowercase(), port)
    } else {
        (authority.to_ascii_lowercase(), default_port)
    };
    if !secure && host != "127.0.0.1" && host != "localhost" {
        return Err("insecure ws:// is restricted to loopback tests".into());
    }
    Ok(ParsedWsUrl {
        secure,
        host,
        port,
        path_and_query,
    })
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct HInternetGuard(*mut c_void);

impl Drop for HInternetGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

struct WsHandleSet {
    ws: *mut c_void,
    _conn: HInternetGuard,
    _session: HInternetGuard,
}

// SAFETY: WinHTTP handles are thread-safe for concurrent WebSocket send/receive and are closed
// strictly once in Drop after every Arc<WsHandleSet> clone (reader, pinger, writers) is dropped.
unsafe impl Send for WsHandleSet {}
unsafe impl Sync for WsHandleSet {}

impl Drop for WsHandleSet {
    fn drop(&mut self) {
        if !self.ws.is_null() {
            unsafe {
                WinHttpCloseHandle(self.ws);
            }
            self.ws = ptr::null_mut();
        }
    }
}

#[derive(Clone)]
pub(crate) struct WinHttpWsClient {
    handles: Arc<WsHandleSet>,
    send_lock: Arc<Mutex<()>>,
    closed: Arc<AtomicBool>,
}

impl WinHttpWsClient {
    pub(crate) fn connect(
        wss_url: &str,
        bearer_secret: &str,
        connect_timeout_ms: i32,
    ) -> Result<Self, String> {
        let parsed = parse_wss_url(wss_url)?;
        let ua = to_wide_null("ArkPetRelayClient/1.0");
        let host_w = to_wide_null(&parsed.host);
        let verb_w = to_wide_null("GET");
        let path_w = to_wide_null(&parsed.path_and_query);
        let flags = if parsed.secure { WINHTTP_FLAG_SECURE } else { 0 };
        let timeout = connect_timeout_ms.clamp(2_000, 15_000);

        unsafe {
            let session = HInternetGuard(WinHttpOpen(
                ua.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                ptr::null(),
                ptr::null(),
                0,
            ));
            if session.0.is_null() {
                return Err(format!("WinHttpOpen failed ({})", GetLastError()));
            }
            let _ = WinHttpSetTimeouts(session.0, timeout, timeout, timeout, 0);

            let conn = HInternetGuard(WinHttpConnect(session.0, host_w.as_ptr(), parsed.port, 0));
            if conn.0.is_null() {
                return Err(format!("WinHttpConnect failed ({})", GetLastError()));
            }

            let req = HInternetGuard(WinHttpOpenRequest(
                conn.0,
                verb_w.as_ptr(),
                path_w.as_ptr(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                flags,
            ));
            if req.0.is_null() {
                return Err(format!("WinHttpOpenRequest failed ({})", GetLastError()));
            }

            if WinHttpSetOption(req.0, WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, ptr::null(), 0) == 0 {
                return Err(format!("WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET failed ({})", GetLastError()));
            }
            let auth_hdr = to_wide_null(&format!("Authorization: Bearer {bearer_secret}\r\n"));
            let _ = WinHttpAddRequestHeaders(
                req.0,
                auth_hdr.as_ptr(),
                u32::MAX,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            );
            if WinHttpSendRequest(req.0, ptr::null(), 0, ptr::null(), 0, 0, 0) == 0 {
                return Err(format!("WinHttpSendRequest failed ({})", GetLastError()));
            }
            if WinHttpReceiveResponse(req.0, ptr::null_mut()) == 0 {
                return Err(format!("WinHttpReceiveResponse failed ({})", GetLastError()));
            }

            let mut status_code: u32 = 0;
            let mut status_size: u32 = std::mem::size_of::<u32>() as u32;
            if WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                ptr::null(),
                (&mut status_code as *mut u32).cast(),
                &mut status_size,
                ptr::null_mut(),
            ) == 0
            {
                return Err(format!("WinHttpQueryHeaders failed ({})", GetLastError()));
            }
            if status_code != 101 {
                return Err(format!("WebSocket upgrade rejected (HTTP {status_code})"));
            }

            let ws = WinHttpWebSocketCompleteUpgrade(req.0, 0);
            if ws.is_null() {
                return Err(format!("WinHttpWebSocketCompleteUpgrade failed ({})", GetLastError()));
            }
            // `req` drops here automatically; `ws` stays alive inside `WsHandleSet`.
            Ok(Self {
                handles: Arc::new(WsHandleSet {
                    ws,
                    _conn: conn,
                    _session: session,
                }),
                send_lock: Arc::new(Mutex::new(())),
                closed: Arc::new(AtomicBool::new(false)),
            })
        }
    }

    pub(crate) fn send_binary(&self, data: &[u8]) -> Result<(), String> {
        self.send_raw(WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE, data)
    }

    pub(crate) fn send_text(&self, text: &str) -> Result<(), String> {
        self.send_raw(WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE, text.as_bytes())
    }

    fn send_raw(&self, buf_type: WINHTTP_WEB_SOCKET_BUFFER_TYPE, data: &[u8]) -> Result<(), String> {
        if self.closed.load(Ordering::Acquire) {
            return Err("WebSocket closed".into());
        }
        let len = u32::try_from(data.len()).map_err(|_| "send buffer too large".to_string())?;
        let _g = self.send_lock.lock().unwrap_or_else(|e| e.into_inner());
        let ptr = if data.is_empty() { ptr::null() } else { data.as_ptr().cast() };
        // WinHttpWebSocketSend returns Win32 error code (`0 == ERROR_SUCCESS`), NOT BOOL.
        let err = unsafe { WinHttpWebSocketSend(self.handles.ws, buf_type, ptr, len) };
        if err != 0 {
            return Err(format!("WinHttpWebSocketSend error {err}"));
        }
        Ok(())
    }

    pub(crate) fn recv_frame_into(&self, scratch: &mut Vec<u8>) -> Result<Option<WsFrame>, String> {
        if scratch.len() < 32 * 1024 {
            scratch.resize(32 * 1024, 0);
        }
        let mut acc = Vec::new();
        let mut is_text = false;

        loop {
            if self.closed.load(Ordering::Acquire) {
                return Ok(None);
            }
            let mut bytes_read: u32 = 0;
            let mut buf_type: WINHTTP_WEB_SOCKET_BUFFER_TYPE = 0;
            // WinHttpWebSocketReceive returns Win32 error code (`0 == ERROR_SUCCESS`), NOT BOOL.
            let err = unsafe {
                WinHttpWebSocketReceive(
                    self.handles.ws,
                    scratch.as_mut_ptr().cast(),
                    scratch.len() as u32,
                    &mut bytes_read,
                    &mut buf_type,
                )
            };
            if err != 0 {
                if self.closed.load(Ordering::Acquire) {
                    return Ok(None);
                }
                return Err(format!("WinHttpWebSocketReceive error {err}"));
            }
            if buf_type == WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE {
                return Ok(None);
            }
            let n = bytes_read as usize;
            if acc.len().saturating_add(n) > RELAY_MAX_FRAME_BYTES {
                return Err("incoming WebSocket frame exceeds max limit".into());
            }
            acc.extend_from_slice(&scratch[..n]);

            if buf_type == WINHTTP_WEB_SOCKET_UTF8_FRAGMENT_BUFFER_TYPE {
                is_text = true;
            } else if buf_type == WINHTTP_WEB_SOCKET_BINARY_FRAGMENT_BUFFER_TYPE {
                is_text = false;
            } else if buf_type == WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE {
                let s = String::from_utf8(acc).map_err(|_| "invalid UTF-8 WS frame".to_string())?;
                return Ok(Some(WsFrame::Text(s)));
            } else if buf_type == WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE {
                return Ok(Some(WsFrame::Binary(acc)));
            } else if is_text {
                let s = String::from_utf8(acc).map_err(|_| "invalid UTF-8 WS frame".to_string())?;
                return Ok(Some(WsFrame::Text(s)));
            } else {
                return Ok(Some(WsFrame::Binary(acc)));
            }
        }
    }

    pub(crate) fn close_async(self) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let ws = self.clone();
        if std::thread::Builder::new()
            .name("ArkPetRelayClose".into())
            .stack_size(128 * 1024)
            .spawn(move || ws.close())
            .is_err()
        {
            self.close();
        }
    }

    pub(crate) fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        // `WinHttpWebSocketShutdown` sends a Close frame without blocking indefinitely waiting for peer reply.
        let err = unsafe {
            WinHttpWebSocketShutdown(
                self.handles.ws,
                WINHTTP_WEB_SOCKET_SUCCESS_CLOSE_STATUS as u16,
                ptr::null(),
                0,
            )
        };
        if err != 0 {
            // Socket may already be reset by remote peer; handles still drop cleanly via Arc.
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_wss_url_valid_and_invalid() {
        let p = parse_wss_url("wss://arkpet-relay.example.workers.dev/agent/abc12345").expect("valid wss");
        assert!(p.secure);
        assert_eq!(p.host, "arkpet-relay.example.workers.dev");
        assert_eq!(p.port, 443);
        assert_eq!(p.path_and_query, "/agent/abc12345");

        let p2 = parse_wss_url("ws://127.0.0.1:8787/agent/test1234").expect("loopback ws allowed in tests");
        assert!(!p2.secure);
        assert_eq!(p2.port, 8787);

        assert!(parse_wss_url("http://example.com/agent/x").is_err());
        assert!(parse_wss_url("ws://evil.com/agent/x").is_err());
        assert!(parse_wss_url("wss://user:pass@example.com/agent/x").is_err());
        assert!(parse_wss_url("wss://").is_err());
        assert!(parse_wss_url("").is_err());
    }
}
