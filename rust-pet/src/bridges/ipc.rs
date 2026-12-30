use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{json, Value};
use subtle::ConstantTimeEq;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::core::constants::{IPC_FILE_NAME, PID_FILE_NAME};

const MAX_NDJSON_LINE_BYTES: usize = 1024 * 1024; // 1 MB
const APPROVAL_TIMEOUT_SECS: u64 = 65;
const APPROVAL_POLL_MS: u64 = 200;
const MAX_CONCURRENT_IPC_CLIENTS: usize = 32;

struct ActiveClientGuard(Arc<AtomicUsize>);

impl Drop for ActiveClientGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub enum IpcEvent {
    SnapshotPush(Value),
    HookEvent(Value),
    ApprovalRequest {
        payload: Value,
        reply_tx: mpsc::Sender<String>,
    },
    Command {
        cmd: String,
        args: Value,
    },
    BridgeQuery {
        cmd: String,
        args: Value,
        reply_tx: mpsc::Sender<Value>,
    },
}

pub struct LocalIpcHandle {
    pub port: u16,
    rt_dir: PathBuf,
    pid: u32,
    stop_flag: Arc<AtomicBool>,
    accept_thread: Mutex<Option<JoinHandle<()>>>,
}

impl LocalIpcHandle {
    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);

        // Wake the blocking accept() call if the listener is still waiting.
        if self.port > 0 {
            let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
            let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(120));
        }

        if let Some(handle) = self.accept_thread.lock().ok().and_then(|mut g| g.take()) {
            let _ = handle.join();
        }

        cleanup_runtime_files_if_owned(&self.rt_dir, self.pid);
    }
}

impl Drop for LocalIpcHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn generate_hex_token(num_bytes: usize) -> Result<String, String> {
    let mut buf = vec![0u8; num_bytes];
    getrandom::getrandom(&mut buf).map_err(|e| format!("getrandom failed: {e}"))?;
    let mut out = String::with_capacity(num_bytes * 2);
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    crate::core::write_bytes_atomic(path, bytes)
}

fn cleanup_runtime_files_if_owned(rt_dir: &Path, pid: u32) {
    let ipc_path = rt_dir.join(IPC_FILE_NAME);
    let owns_ipc = std::fs::read_to_string(&ipc_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.get("pid").and_then(|p| p.as_u64()))
        == Some(pid as u64);
    if owns_ipc {
        let _ = std::fs::remove_file(&ipc_path);
    }

    let pid_path = rt_dir.join(PID_FILE_NAME);
    let owns_pid = std::fs::read_to_string(&pid_path)
        .ok()
        .and_then(|raw| raw.trim().parse::<u32>().ok())
        == Some(pid);
    if owns_pid {
        let _ = std::fs::remove_file(&pid_path);
    }
}

fn constant_time_token_eq(provided: &str, expected: &str) -> bool {
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

fn read_bounded_ndjson_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> Result<Option<Vec<u8>>, String> {
    let mut buf = Vec::with_capacity(256);
    loop {
        let avail = match reader.fill_buf() {
            Ok([]) => {
                if buf.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(buf));
            }
            Ok(chunk) => chunk,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("read error: {e}")),
        };
        if let Some(nl) = avail.iter().position(|&b| b == b'\n') {
            if buf.len().saturating_add(nl) > max_bytes {
                return Err("NDJSON line exceeds 1 MB limit".to_string());
            }
            buf.extend_from_slice(&avail[..nl]);
            reader.consume(nl + 1);
            return Ok(Some(buf));
        }
        if buf.len().saturating_add(avail.len()) > max_bytes {
            return Err("NDJSON line exceeds 1 MB limit".to_string());
        }
        buf.extend_from_slice(avail);
        let n = avail.len();
        reader.consume(n);
    }
}

fn parse_authenticated_ndjson(raw_line: &[u8], expected_token: &str) -> Result<Value, String> {
    let text = std::str::from_utf8(raw_line)
        .map_err(|_| "invalid UTF-8".to_string())?
        .trim();
    if text.is_empty() {
        return Err("empty line".to_string());
    }
    let val: Value = serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    let provided = val
        .get("token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing token".to_string())?;
    if !constant_time_token_eq(provided, expected_token) {
        return Err("unauthorized token".to_string());
    }
    Ok(val)
}

fn send_ndjson_line(stream: &mut TcpStream, payload: &Value) {
    if let Ok(mut s) = serde_json::to_string(payload) {
        s.push('\n');
        let _ = stream.write_all(s.as_bytes());
        let _ = stream.flush();
    }
}

fn wake_window(hwnd_raw: isize, wake_msg: u32) {
    if hwnd_raw != 0 {
        unsafe {
            PostMessageW(hwnd_raw as HWND, wake_msg, 0, 0);
        }
    }
}

fn handle_approval_request(
    stream: &mut TcpStream,
    msg: &Value,
    event_tx: &mpsc::Sender<IpcEvent>,
    hwnd_raw: isize,
    wake_msg: u32,
    stop_flag: &AtomicBool,
) {
    let payload = msg.get("req").cloned().unwrap_or_else(|| msg.clone());
    let req_id = payload
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if req_id.is_empty() {
        send_ndjson_line(
            stream,
            &json!({
                "ok": false,
                "decision": "ask",
                "reason": "Malformed approval request."
            }),
        );
        return;
    }

    let (reply_tx, reply_rx) = mpsc::channel::<String>();
    if event_tx
        .send(IpcEvent::ApprovalRequest { payload, reply_tx })
        .is_err()
    {
        send_ndjson_line(
            stream,
            &json!({
                "ok": false,
                "id": req_id,
                "decision": "ask",
                "reason": "IPC receiver closed."
            }),
        );
        return;
    }
    wake_window(hwnd_raw, wake_msg);

    let max_polls = (APPROVAL_TIMEOUT_SECS * 1000) / APPROVAL_POLL_MS;
    for _ in 0..max_polls {
        if stop_flag.load(Ordering::Relaxed) {
            send_ndjson_line(
                stream,
                &json!({
                    "ok": false,
                    "id": req_id,
                    "decision": "ask",
                    "reason": "IPC server shutting down."
                }),
            );
            return;
        }
        match reply_rx.recv_timeout(Duration::from_millis(APPROVAL_POLL_MS)) {
            Ok(decision) => {
                send_ndjson_line(
                    stream,
                    &json!({
                        "ok": true,
                        "id": req_id,
                        "decision": decision
                    }),
                );
                return;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    send_ndjson_line(
        stream,
        &json!({
            "ok": false,
            "id": req_id,
            "decision": "ask",
            "reason": "Approval timed out."
        }),
    );
}

fn dispatch_ipc_message(
    stream: &mut TcpStream,
    msg: &Value,
    pid: u32,
    event_tx: &mpsc::Sender<IpcEvent>,
    hwnd_raw: isize,
    wake_msg: u32,
    stop_flag: &AtomicBool,
) {
    let mtype = msg.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match mtype {
        "ping" => {
            send_ndjson_line(stream, &json!({ "ok": true, "pid": pid }));
        }
        "snapshot_push" => {
            let snap = msg.get("snapshot").cloned().unwrap_or_else(|| msg.clone());
            let _ = event_tx.send(IpcEvent::SnapshotPush(snap));
            wake_window(hwnd_raw, wake_msg);
            send_ndjson_line(stream, &json!({ "ok": true }));
        }
        "hook_event" => {
            let hook = msg.get("hook").cloned().unwrap_or_else(|| msg.clone());
            let _ = event_tx.send(IpcEvent::HookEvent(hook));
            wake_window(hwnd_raw, wake_msg);
            send_ndjson_line(stream, &json!({ "ok": true }));
        }
        "command" => {
            let cmd = msg
                .get("cmd")
                .or_else(|| msg.get("action"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let args = msg.get("args").cloned().unwrap_or(Value::Null);
            if !cmd.is_empty() {
                let _ = event_tx.send(IpcEvent::Command {
                    cmd: cmd.clone(),
                    args,
                });
                wake_window(hwnd_raw, wake_msg);
            }
            send_ndjson_line(stream, &json!({ "ok": true, "cmd": cmd }));
        }
        "approval_request" => {
            handle_approval_request(stream, msg, event_tx, hwnd_raw, wake_msg, stop_flag);
        }
        "bridge_list" | "bridge_send" | "bridge_query" => {
            handle_bridge_query(stream, mtype, msg, event_tx, hwnd_raw, wake_msg);
        }
        _ => {
            send_ndjson_line(stream, &json!({ "ok": false, "error": "unknown_type" }));
        }
    }
}

fn handle_bridge_query(
    stream: &mut TcpStream,
    mtype: &str,
    msg: &Value,
    event_tx: &mpsc::Sender<IpcEvent>,
    hwnd_raw: isize,
    wake_msg: u32,
) {
    let cmd = if mtype == "bridge_query" {
        msg.get("cmd")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    } else {
        mtype.to_string()
    };
    if cmd.is_empty() {
        send_ndjson_line(stream, &json!({ "ok": false, "error": "Missing bridge cmd" }));
        return;
    }

    let args = msg.get("args").cloned().unwrap_or_else(|| msg.clone());
    let (reply_tx, reply_rx) = mpsc::channel::<Value>();
    if event_tx
        .send(IpcEvent::BridgeQuery {
            cmd,
            args,
            reply_tx,
        })
        .is_err()
    {
        send_ndjson_line(stream, &json!({ "ok": false, "error": "IPC receiver closed." }));
        return;
    }
    wake_window(hwnd_raw, wake_msg);

    match reply_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(resp) => send_ndjson_line(stream, &resp),
        Err(_) => send_ndjson_line(
            stream,
            &json!({ "ok": false, "error": "Bridge query timed out" }),
        ),
    }
}

fn handle_client(
    mut stream: TcpStream,
    expected_token: String,
    pid: u32,
    event_tx: mpsc::Sender<IpcEvent>,
    hwnd_raw: isize,
    wake_msg: u32,
    stop_flag: &AtomicBool,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let reader_stream = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let mut reader = BufReader::with_capacity(16 * 1024, reader_stream);

    while let Ok(Some(line)) = read_bounded_ndjson_line(&mut reader, MAX_NDJSON_LINE_BYTES) {
        if line.iter().all(|b| b.is_ascii_whitespace()) {
            continue;
        }
        let msg = match parse_authenticated_ndjson(&line, &expected_token) {
            Ok(v) => v,
            Err(_) => break,
        };
        dispatch_ipc_message(&mut stream, &msg, pid, &event_tx, hwnd_raw, wake_msg, stop_flag);
        break;
    }
}

pub fn start_ipc_server(
    rt_dir: PathBuf,
    notify_hwnd: HWND,
    wake_msg: u32,
) -> Result<(LocalIpcHandle, mpsc::Receiver<IpcEvent>), String> {
    let listener =
        TcpListener::bind("127.0.0.1:0").map_err(|e| format!("bind 127.0.0.1:0 failed: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("local_addr failed: {e}"))?
        .port();
    let token = generate_hex_token(16)?;
    let pid = std::process::id();
    let started_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let info_json = serde_json::to_vec(&json!({
        "host": "127.0.0.1",
        "port": port,
        "token": token,
        "pid": pid,
        "startedAt": started_at,
    }))
    .map_err(|e| format!("serialize ipc.json failed: {e}"))?;

    write_file_atomic(&rt_dir.join(IPC_FILE_NAME), &info_json)?;
    write_file_atomic(&rt_dir.join(PID_FILE_NAME), pid.to_string().as_bytes())?;

    let (event_tx, event_rx) = mpsc::channel::<IpcEvent>();
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop_flag);
    let token_clone = token.clone();
    let hwnd_raw = notify_hwnd as isize;

    let active_clients = Arc::new(AtomicUsize::new(0));
    let accept_thread = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_clone.load(Ordering::SeqCst) {
                break;
            }
            match incoming {
                Ok(stream) => {
                    let acquired = active_clients
                        .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                            (n < MAX_CONCURRENT_IPC_CLIENTS).then_some(n + 1)
                        })
                        .is_ok();
                    if !acquired {
                        continue;
                    }
                    let guard = ActiveClientGuard(Arc::clone(&active_clients));
                    let tok = token_clone.clone();
                    let tx = event_tx.clone();
                    let stop_ref = Arc::clone(&stop_clone);
                    std::thread::spawn(move || {
                        let _guard = guard;
                        handle_client(stream, tok, pid, tx, hwnd_raw, wake_msg, &stop_ref);
                    });
                }
                Err(_) if stop_clone.load(Ordering::SeqCst) => break,
                Err(_) => {}
            }
        }
    });

    Ok((
        LocalIpcHandle {
            port,
            rt_dir,
            pid,
            stop_flag,
            accept_thread: Mutex::new(Some(accept_thread)),
        },
        event_rx,
    ))
}

pub fn try_send_existing_instance(rt_dir: &Path, cmd: &str) -> bool {
    let Ok(raw) = std::fs::read_to_string(rt_dir.join("ipc.json")) else {
        return false;
    };
    let Ok(info) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    let port = info.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
    let token = info.get("token").and_then(|v| v.as_str()).unwrap_or("");
    if port == 0 || token.is_empty() {
        return false;
    }

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let timeout = Duration::from_millis(500);
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let payload = json!({
        "token": token,
        "type": "command",
        "cmd": cmd,
    });
    let Ok(mut line) = serde_json::to_string(&payload) else {
        return false;
    };
    line.push('\n');
    if stream.write_all(line.as_bytes()).is_err() || stream.flush().is_err() {
        return false;
    }

    #[derive(Deserialize)]
    struct IpcAck {
        ok: Option<bool>,
    }

    let mut reader = BufReader::new(stream);
    let Ok(Some(raw)) = read_bounded_ndjson_line(&mut reader, MAX_NDJSON_LINE_BYTES) else {
        return false;
    };
    let Ok(text) = std::str::from_utf8(&raw) else {
        return false;
    };
    serde_json::from_str::<IpcAck>(text.trim())
        .ok()
        .and_then(|ack| ack.ok)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn test_constant_time_token_eq() {
        assert!(constant_time_token_eq("0123456789abcdef", "0123456789abcdef"));
        assert!(!constant_time_token_eq("0123456789abcdef", "0123456789abcdee"));
        assert!(!constant_time_token_eq("short", "0123456789abcdef"));
        assert!(!constant_time_token_eq("", "a"));
    }

    #[test]
    fn test_read_bounded_ndjson_line_respects_limit() {
        let mut ok_cur = Cursor::new(b"{\"type\":\"ping\"}\nrest".to_vec());
        let line = read_bounded_ndjson_line(&mut ok_cur, 1024).unwrap().unwrap();
        assert_eq!(line, b"{\"type\":\"ping\"}");

        let oversized = vec![b'a'; 64];
        let mut bad_cur = Cursor::new(oversized);
        let err = read_bounded_ndjson_line(&mut bad_cur, 32).unwrap_err();
        assert!(err.contains("exceeds 1 MB limit"));

        let mut large_payload = vec![b'x'; 24 * 1024];
        large_payload.push(b'\n');
        let mut large_cur = BufReader::with_capacity(16 * 1024, Cursor::new(large_payload));
        let large_line = read_bounded_ndjson_line(&mut large_cur, 32 * 1024).unwrap().unwrap();
        assert_eq!(large_line.len(), 24 * 1024);
    }

    #[test]
    fn test_parse_authenticated_ndjson() {
        let tok = "deadbeefcafebabe";
        let ok_line = br#"{"token":"deadbeefcafebabe","type":"ping"}"#;
        let parsed = parse_authenticated_ndjson(ok_line, tok).unwrap();
        assert_eq!(parsed["type"], "ping");

        let wrong_tok = br#"{"token":"deadbeefcafebabf","type":"ping"}"#;
        assert!(parse_authenticated_ndjson(wrong_tok, tok).is_err());

        let missing_tok = br#"{"type":"ping"}"#;
        assert!(parse_authenticated_ndjson(missing_tok, tok).is_err());

        let bad_json = br#"{"token":"deadbeefcafebabe""#;
        assert!(parse_authenticated_ndjson(bad_json, tok).is_err());
    }

    #[test]
    fn test_try_send_existing_instance_missing_dir() {
        let tmp = std::env::temp_dir().join("rust_pet_ipc_missing_test_dir");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(!try_send_existing_instance(&tmp, "show"));
    }

    #[test]
    fn test_16d_ipc_cleanup_pid_guard_does_not_delete_new_instance_files() {
        let dir = std::env::temp_dir().join(format!("rust_pet_ipc_16d_pid_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ipc_path = dir.join(IPC_FILE_NAME);
        let pid_path = dir.join(PID_FILE_NAME);
        std::fs::write(&ipc_path, br#"{"port":12345,"token":"abc","pid":99999}"#).unwrap();
        std::fs::write(&pid_path, b"99999").unwrap();

        // Old instance (pid=11111) must NOT delete files owned by new instance (pid=99999).
        cleanup_runtime_files_if_owned(&dir, 11111);
        assert!(ipc_path.exists());
        assert!(pid_path.exists());

        // Owning instance (pid=99999) cleans up its own files.
        cleanup_runtime_files_if_owned(&dir, 99999);
        assert!(!ipc_path.exists());
        assert!(!pid_path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_dispatch_bridge_list_and_send() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        for (mtype, payload, expected_ok) in [
            ("bridge_list", json!({ "type": "bridge_list", "limit": 5 }), true),
            (
                "bridge_send",
                json!({ "type": "bridge_send", "title": "Check", "body": "Run tests" }),
                true,
            ),
        ] {
            let (tx, rx) = mpsc::channel::<IpcEvent>();
            let client = TcpStream::connect(addr).unwrap();
            let (mut server_stream, _) = listener.accept().unwrap();

            let worker = std::thread::spawn(move || {
                match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
                    IpcEvent::BridgeQuery { cmd, args, reply_tx } => {
                        assert_eq!(cmd, mtype);
                        assert_eq!(args["type"], mtype);
                        let _ = reply_tx.send(json!({ "ok": expected_ok, "cmd": cmd }));
                    }
                    _ => panic!("expected BridgeQuery"),
                }
            });

            let stop_flag = AtomicBool::new(false);
            dispatch_ipc_message(&mut server_stream, &payload, 1, &tx, 0, 0, &stop_flag);
            drop(server_stream);
            worker.join().unwrap();

            let mut client_reader = BufReader::new(client);
            let line = read_bounded_ndjson_line(&mut client_reader, 4096).unwrap().unwrap();
            let resp: Value = serde_json::from_slice(&line).unwrap();
            assert_eq!(resp["ok"], expected_ok);
            assert_eq!(resp["cmd"], mtype);
        }
    }

    #[test]
    fn test_write_file_atomic_sequential_and_concurrent() {
        let dir = std::env::temp_dir().join(format!("rust_pet_ipc_atomic_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let p = dir.join("ipc.json");
        write_file_atomic(&p, b"first").unwrap();
        write_file_atomic(&p, b"second").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"second");

        let mut workers = Vec::new();
        for tid in 0..4 {
            let d = dir.clone();
            workers.push(std::thread::spawn(move || {
                let target = d.join(format!("worker_{tid}.json"));
                for iter in 0..5 {
                    let body = format!("{{\"t\":{tid},\"i\":{iter}}}");
                    write_file_atomic(&target, body.as_bytes()).unwrap();
                }
            }));
        }
        for w in workers {
            w.join().unwrap();
        }
        for tid in 0..4 {
            let body = std::fs::read_to_string(dir.join(format!("worker_{tid}.json"))).unwrap();
            assert_eq!(body, format!("{{\"t\":{tid},\"i\":4}}"));
        }
        let leftover_tmp = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().ends_with(".tmp"));
        assert!(!leftover_tmp, "no .tmp files should remain");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
