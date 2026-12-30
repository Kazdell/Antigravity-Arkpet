use std::borrow::Cow;
use std::io::{BufRead, BufReader, Read};
use std::sync::OnceLock;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::Duration;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::platform::sys::find_agy_executable;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_BLOCKING_REPLY_BYTES: usize = 16_384;
const MAX_STREAM_LINE_BYTES: usize = 2 * 1024 * 1024;
const CANCEL_WATCH_POLL_MS: u64 = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgyBlockingResult {
    pub conversation_id: String,
    pub reply: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AgyInvokeOptions<'a> {
    pub conversation_id: &'a str,
    pub cwd: &'a str,
    pub model: &'a str,
    pub effort: &'a str,
    pub mode: &'a str,
}

pub fn validate_agy_model(model: &str) -> Result<&str, String> {
    let m = model.trim();
    if m.is_empty() {
        return Ok("");
    }
    if m.len() > 64
        || m.starts_with('-')
        || !m
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(
            "INVALID_ARG: model must contain only [A-Za-z0-9._-] (max 64 chars)".to_string(),
        );
    }
    Ok(m)
}

pub fn validate_agy_effort(effort: &str) -> Result<&'static str, String> {
    match effort.trim().to_ascii_lowercase().as_str() {
        "" => Ok(""),
        "none" => Ok("none"),
        "low" => Ok("low"),
        "medium" => Ok("medium"),
        "high" => Ok("high"),
        "xhigh" => Ok("xhigh"),
        "max" => Ok("max"),
        _ => Err(
            "INVALID_ARG: effort must be one of none, low, medium, high, xhigh, max".to_string(),
        ),
    }
}

pub fn validate_agy_mode(mode: &str) -> Result<&'static str, String> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "" => Ok(""),
        "plan" => Ok("plan"),
        "accept-edits" => Ok("accept-edits"),
        "auto" => Ok("auto"),
        _ => Err("INVALID_ARG: mode must be one of plan, accept-edits, auto".to_string()),
    }
}

/// Truncate `s` to at most `max_bytes` along a valid UTF-8 character boundary.
pub fn cap_reply_utf8(s: &str, max_bytes: usize) -> (String, bool) {
    if s.len() <= max_bytes {
        return (s.to_string(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    (s[..end].to_string(), true)
}

#[derive(Debug, Clone)]
pub enum AgyStreamEvent {
    Chunk(String),
    Tool(String),
    #[allow(dead_code)]
    Status(String),
    Done(bool, String),
}

pub fn extract_stream_text(v: &serde_json::Value) -> Option<String> {
    let obj = v.as_object()?;
    for key in ["delta", "text", "result", "content", "message"] {
        let Some(val) = obj.get(key) else {
            continue;
        };
        if let Some(s) = val.as_str().filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
        let Some(inner) = val.as_object() else {
            continue;
        };
        if let Some(s) = inner
            .get("text")
            .or_else(|| inner.get("content"))
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
        {
            return Some(s.to_string());
        }
        if let Some(arr) = inner.get("content").and_then(|x| x.as_array()) {
            let joined: String = arr
                .iter()
                .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                .collect();
            if !joined.is_empty() {
                return Some(joined);
            }
        }
    }
    None
}

fn send_and_notify(
    tx: &mpsc::Sender<AgyStreamEvent>,
    notify_ptr: usize,
    notify_msg: u32,
    ev: AgyStreamEvent,
) {
    let _ = tx.send(ev);
    if notify_ptr != 0 {
        unsafe {
            PostMessageW(notify_ptr as HWND, notify_msg, 0, 0);
        }
    }
}

pub fn build_agy_args(prompt: &str, opts: AgyInvokeOptions<'_>) -> Vec<String> {
    let mut args = Vec::new();
    if !opts.conversation_id.trim().is_empty() {
        args.push("--conversation".to_string());
        args.push(opts.conversation_id.trim().to_string());
    }
    if !opts.model.trim().is_empty() {
        args.push("--model".to_string());
        args.push(opts.model.trim().to_string());
    }
    if !opts.effort.trim().is_empty() {
        args.push("--effort".to_string());
        args.push(opts.effort.trim().to_string());
    }
    if !opts.mode.trim().is_empty() {
        args.push("--mode".to_string());
        args.push(opts.mode.trim().to_string());
    }
    args.push("-p".to_string());
    args.push(prompt.to_string());
    args.push("--output-format".to_string());
    args.push("stream-json".to_string());
    args
}

fn build_agy_command(agy_exe: &Path, prompt: &str, opts: AgyInvokeOptions<'_>) -> Command {
    let args = build_agy_args(prompt, opts);

    let mut cmd = Command::new(agy_exe);
    cmd.args(&args)
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    let cwd = opts.cwd.trim();
    if !cwd.is_empty() && Path::new(cwd).is_dir() {
        cmd.current_dir(cwd);
    }
    cmd
}

/// P3-17: Minimal borrowed deserialization structs avoiding `serde_json::Value` DOM alloc per chunk.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum StreamContentPart<'a> {
    Obj {
        #[serde(borrow)]
        text: Option<Cow<'a, str>>,
    },
    Other(serde::de::IgnoredAny),
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum StreamInnerContent<'a> {
    Str(#[serde(borrow)] Cow<'a, str>),
    Arr(#[serde(borrow)] Vec<StreamContentPart<'a>>),
    Other(serde::de::IgnoredAny),
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum StreamCandidate<'a> {
    Str(#[serde(borrow)] Cow<'a, str>),
    Obj {
        #[serde(borrow)]
        text: Option<Cow<'a, str>>,
        #[serde(borrow)]
        content: Option<StreamInnerContent<'a>>,
    },
    Other(serde::de::IgnoredAny),
}

#[derive(serde::Deserialize)]
struct StreamLineTyped<'a> {
    #[serde(rename = "type", borrow)]
    ev_type: Option<Cow<'a, str>>,
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
    #[serde(borrow)]
    delta: Option<StreamCandidate<'a>>,
    #[serde(borrow)]
    text: Option<StreamCandidate<'a>>,
    #[serde(borrow)]
    result: Option<StreamCandidate<'a>>,
    #[serde(borrow)]
    content: Option<StreamCandidate<'a>>,
    #[serde(borrow)]
    message: Option<StreamCandidate<'a>>,
}

impl<'a> StreamCandidate<'a> {
    fn into_text(self) -> Option<String> {
        match self {
            Self::Str(s) if !s.is_empty() => Some(s.into_owned()),
            Self::Obj { text, content } => {
                if let Some(s) = text.filter(|s| !s.is_empty()) {
                    return Some(s.into_owned());
                }
                match content {
                    Some(StreamInnerContent::Str(s)) if !s.is_empty() => Some(s.into_owned()),
                    Some(StreamInnerContent::Arr(arr)) => {
                        let mut joined = String::new();
                        for part in arr {
                            if let StreamContentPart::Obj { text: Some(t) } = part {
                                joined.push_str(&t);
                            }
                        }
                        (!joined.is_empty()).then_some(joined)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

pub(crate) fn extract_stream_line_typed(trimmed: &str) -> Result<Option<AgyStreamEvent>, ()> {
    let parsed: StreamLineTyped<'_> = serde_json::from_str(trimmed).map_err(|_| ())?;
    if parsed
        .ev_type
        .as_deref()
        .is_some_and(|t| t.to_ascii_lowercase().contains("tool"))
    {
        if let Some(name) = parsed.name {
            return Ok(Some(AgyStreamEvent::Tool(name.into_owned())));
        }
    }
    for cand in [
        parsed.delta,
        parsed.text,
        parsed.result,
        parsed.content,
        parsed.message,
    ] {
        if let Some(txt) = cand.and_then(StreamCandidate::into_text) {
            return Ok(Some(AgyStreamEvent::Chunk(txt)));
        }
    }
    Ok(None)
}

fn handle_stream_line(
    trimmed: &str,
    last_chunk: &mut String,
    tx: &mpsc::Sender<AgyStreamEvent>,
    notify_ptr: usize,
    notify_msg: u32,
) {
    let txt = match extract_stream_line_typed(trimmed) {
        Err(()) => {
            let _ = tx.send(AgyStreamEvent::Chunk(format!("{trimmed}\n")));
            return;
        }
        Ok(Some(AgyStreamEvent::Tool(name))) => {
            send_and_notify(tx, notify_ptr, notify_msg, AgyStreamEvent::Tool(name));
            return;
        }
        Ok(Some(AgyStreamEvent::Chunk(t))) => t,
        Ok(_) => return,
    };
    if txt == *last_chunk {
        return;
    }
    let delta = if !last_chunk.is_empty() && txt.starts_with(last_chunk.as_str()) {
        txt[last_chunk.len()..].to_string()
    } else {
        txt.clone()
    };
    *last_chunk = txt;
    send_and_notify(tx, notify_ptr, notify_msg, AgyStreamEvent::Chunk(delta));
}

fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let limit = (max_bytes as u64).saturating_add(1);
    let n = reader.take(limit).read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes && !buf.ends_with(b"\n") {
        buf.truncate(max_bytes);
        loop {
            let avail = reader.fill_buf()?;
            if avail.is_empty() {
                break;
            }
            if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
                reader.consume(pos + 1);
                break;
            }
            let len = avail.len();
            reader.consume(len);
        }
    }
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

fn pump_child_stdout(
    stdout: ChildStdout,
    child_slot: &Arc<Mutex<Option<Child>>>,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<AgyStreamEvent>,
    notify_ptr: usize,
    notify_msg: u32,
) -> bool {
    let mut reader = BufReader::new(stdout);
    let mut last_chunk = String::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            if let Ok(mut g) = child_slot.lock() {
                if let Some(ref mut c) = *g {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            }
            send_and_notify(tx, notify_ptr, notify_msg, AgyStreamEvent::Done(false, "Cancelled".to_string()));
            return true;
        }
        let Ok(Some(line)) = read_bounded_line(&mut reader, MAX_STREAM_LINE_BYTES) else {
            break;
        };
        if cancel.load(Ordering::Relaxed) {
            if let Ok(mut g) = child_slot.lock() {
                if let Some(ref mut c) = *g {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            }
            send_and_notify(tx, notify_ptr, notify_msg, AgyStreamEvent::Done(false, "Cancelled".to_string()));
            return true;
        }
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            handle_stream_line(trimmed, &mut last_chunk, tx, notify_ptr, notify_msg);
        }
    }
    if cancel.load(Ordering::Relaxed) {
        send_and_notify(tx, notify_ptr, notify_msg, AgyStreamEvent::Done(false, "Cancelled".to_string()));
        return true;
    }
    false
}

/// P3-18: Shared single-thread cancel watcher for all active `agy` streams (0 threads/session,
/// sleeps completely idle on `Condvar::wait` when no streams are active).
struct CancelWatchEntry {
    id: u64,
    child: Arc<Mutex<Option<Child>>>,
    cancel: Arc<AtomicBool>,
}

struct SharedCancelWatchHub {
    entries: Mutex<Vec<CancelWatchEntry>>,
    cvar: Condvar,
    next_id: std::sync::atomic::AtomicU64,
}

fn shared_cancel_hub() -> &'static Arc<SharedCancelWatchHub> {
    static HUB: OnceLock<Arc<SharedCancelWatchHub>> = OnceLock::new();
    HUB.get_or_init(|| {
        let hub = Arc::new(SharedCancelWatchHub {
            entries: Mutex::new(Vec::new()),
            cvar: Condvar::new(),
            next_id: std::sync::atomic::AtomicU64::new(1),
        });
        let bg = Arc::clone(&hub);
        let _ = std::thread::Builder::new()
            .name("agy-cancel-hub".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let Ok(mut list) = bg.entries.lock() else {
                    return;
                };
                loop {
                    while list.is_empty() {
                        let Ok(g) = bg.cvar.wait(list) else {
                            return;
                        };
                        list = g;
                    }
                    list.retain(|e| {
                        if e.cancel.load(Ordering::Relaxed) {
                            if let Ok(mut cg) = e.child.lock() {
                                if let Some(ref mut c) = *cg {
                                    let _ = c.kill();
                                }
                            }
                            return false;
                        }
                        true
                    });
                    if !list.is_empty() {
                        let Ok((g, _)) = bg
                            .cvar
                            .wait_timeout(list, Duration::from_millis(CANCEL_WATCH_POLL_MS))
                        else {
                            return;
                        };
                        list = g;
                    }
                }
            });
        hub
    })
}

struct SharedCancelWatchGuard(u64);

impl SharedCancelWatchGuard {
    fn register(child: Arc<Mutex<Option<Child>>>, cancel: Arc<AtomicBool>) -> Self {
        let hub = shared_cancel_hub();
        let id = hub.next_id.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut list) = hub.entries.lock() {
            list.push(CancelWatchEntry { id, child, cancel });
            hub.cvar.notify_one();
        }
        Self(id)
    }
}

impl Drop for SharedCancelWatchGuard {
    fn drop(&mut self) {
        let hub = shared_cancel_hub();
        if let Ok(mut list) = hub.entries.lock() {
            list.retain(|e| e.id != self.0);
        }
    }
}

/// Spawns `agy.exe [--conversation <id>] -p <prompt> --output-format stream-json` asynchronously
/// and streams parsed text/tool/completion events back over `tx`.
pub fn spawn_agy_stream(
    prompt: String,
    conversation_id: String,
    cwd: String,
    tx: mpsc::Sender<AgyStreamEvent>,
    notify_hwnd: HWND,
    notify_msg: u32,
) -> Option<Arc<AtomicBool>> {
    let agy_exe = find_agy_executable()?;
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_cl = Arc::clone(&cancel);
    let notify_ptr = notify_hwnd as usize;

    std::thread::spawn(move || {
        let opts = AgyInvokeOptions {
            conversation_id: &conversation_id,
            cwd: &cwd,
            ..Default::default()
        };
        let mut cmd = build_agy_command(&agy_exe, &prompt, opts);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                send_and_notify(&tx, notify_ptr, notify_msg, AgyStreamEvent::Done(false, format!("Spawn failed: {e}")));
                return;
            }
        };
        let _job = crate::platform::sys::attach_child_kill_on_close(&child);
        let stdout = child.stdout.take();
        let child_slot = Arc::new(Mutex::new(Some(child)));
        // P3-18: Register with the single shared cancel-watcher hub instead of spawning a thread per session.
        let _cancel_reg = SharedCancelWatchGuard::register(Arc::clone(&child_slot), Arc::clone(&cancel_cl));

        let cancelled = if let Some(stdout) = stdout {
            pump_child_stdout(stdout, &child_slot, &cancel_cl, &tx, notify_ptr, notify_msg)
        } else {
            false
        };

        if cancelled {
            return;
        }

        let ok = child_slot
            .lock()
            .ok()
            .and_then(|mut g| g.as_mut().and_then(|c| c.wait().ok()))
            .map(|s| s.success())
            .unwrap_or(false);
        let msg = if ok { "Done" } else { "agy exited with error" }.to_string();
        send_and_notify(&tx, notify_ptr, notify_msg, AgyStreamEvent::Done(ok, msg));
    });

    Some(cancel)
}

fn process_stream_line(
    trimmed: &str,
    tx: &mpsc::Sender<String>,
    last_chunk: &mut String,
    out_conv_id: &mut String,
) -> bool {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return tx.send(format!("{trimmed}\n")).is_ok();
    };
    if out_conv_id.is_empty() {
        if let Some(cid) = val
            .get("conversationId")
            .or_else(|| val.get("conversation_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            *out_conv_id = cid.to_string();
        }
    }
    let ev_type = val.get("type").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
    if ev_type.contains("tool") && val.get("name").and_then(|x| x.as_str()).is_some() {
        return true;
    }
    let Some(txt) = extract_stream_text(&val) else {
        return true;
    };
    if txt == *last_chunk {
        return true;
    }
    let delta = if !last_chunk.is_empty() && txt.starts_with(last_chunk.as_str()) {
        txt[last_chunk.len()..].to_string()
    } else {
        txt.clone()
    };
    *last_chunk = txt;
    delta.is_empty() || tx.send(delta).is_ok()
}

fn collect_child_output(mut child: Child, timeout: std::time::Duration) -> Result<(String, String, bool), String> {
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Failed to capture agy stdout".to_string());
    };

    let timed_out = Arc::new(AtomicBool::new(false));
    let timed_out_reader = Arc::clone(&timed_out);
    let (tx, rx) = mpsc::channel::<String>();

    let reader_handle = std::thread::spawn(move || {
        let mut last_chunk = String::new();
        let mut out_conv_id = String::new();
        let mut reader = BufReader::new(stdout);
        while let Ok(Some(line)) = read_bounded_line(&mut reader, MAX_STREAM_LINE_BYTES) {
            if timed_out_reader.load(Ordering::Relaxed) {
                break;
            }
            let trimmed = line.trim();
            if !trimmed.is_empty() && !process_stream_line(trimmed, &tx, &mut last_chunk, &mut out_conv_id) {
                break;
            }
        }
        out_conv_id
    });

    let deadline = std::time::Instant::now() + timeout;
    let mut collected = String::new();
    loop {
        let rem = deadline.checked_duration_since(std::time::Instant::now());
        let recv = rem.map(|r| rx.recv_timeout(r));
        match recv {
            Some(Ok(chunk)) => {
                if collected.len() < MAX_BLOCKING_REPLY_BYTES {
                    collected.push_str(&chunk);
                }
            }
            Some(Err(mpsc::RecvTimeoutError::Disconnected)) => break,
            None | Some(Err(mpsc::RecvTimeoutError::Timeout)) => {
                timed_out.store(true, Ordering::Relaxed);
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader_handle.join();
                return Err(format!("agy timed out after {}s", timeout.as_secs()));
            }
        }
    }

    let out_conv_id = reader_handle.join().unwrap_or_default();
    let status = child
        .wait()
        .map_err(|e| format!("Failed waiting for agy: {e}"))?;
    let (reply, truncated) = cap_reply_utf8(&collected, MAX_BLOCKING_REPLY_BYTES);
    if !status.success() && reply.trim().is_empty() {
        return Err(format!("agy exited with status {status}"));
    }
    Ok((out_conv_id, reply, truncated))
}

/// Runs `agy.exe` synchronously with validated options, a bounded timeout, and UTF-8 output cap.
pub fn run_agy_prompt_blocking_with_opts(
    prompt: &str,
    opts: AgyInvokeOptions<'_>,
    timeout_secs: u64,
) -> Result<AgyBlockingResult, String> {
    let model = validate_agy_model(opts.model)?;
    let effort = validate_agy_effort(opts.effort)?;
    let mode = validate_agy_mode(opts.mode)?;
    let clean_opts = AgyInvokeOptions {
        conversation_id: opts.conversation_id.trim(),
        cwd: opts.cwd.trim(),
        model,
        effort,
        mode,
    };
    let agy_exe = find_agy_executable().ok_or_else(|| "agy.exe executable not found".to_string())?;
    let mut cmd = build_agy_command(&agy_exe, prompt, clean_opts);
    let child = cmd.spawn().map_err(|e| format!("Failed to spawn agy: {e}"))?;
    let _job = crate::platform::sys::attach_child_kill_on_close(&child);
    let timeout = std::time::Duration::from_secs(timeout_secs.clamp(10, 90));
    let (out_conv_id, reply, truncated) = collect_child_output(child, timeout)?;
    let final_conv = if out_conv_id.is_empty() {
        clean_opts.conversation_id.to_string()
    } else {
        out_conv_id
    };
    Ok(AgyBlockingResult {
        conversation_id: final_conv,
        reply,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_stream_text_variants() {
        let v1 = serde_json::json!({"delta": "hello "});
        assert_eq!(extract_stream_text(&v1).as_deref(), Some("hello "));

        let v2 = serde_json::json!({"message": {"content": [{"text": "a"}, {"text": "b"}]}});
        assert_eq!(extract_stream_text(&v2).as_deref(), Some("ab"));
    }

    #[test]
    fn test_cap_reply_utf8_boundary() {
        assert_eq!(cap_reply_utf8("hello", 10), ("hello".to_string(), false));
        assert_eq!(cap_reply_utf8("hello", 5), ("hello".to_string(), false));
        assert_eq!(cap_reply_utf8("hello world", 5), ("hello".to_string(), true));

        // '🦀' is 4 bytes; capping at 5 bytes after "ab" (2 bytes) should keep "ab" (2 bytes)
        let s = "ab🦀cd";
        let (capped, truncated) = cap_reply_utf8(s, 5);
        assert!(truncated);
        assert_eq!(capped, "ab");
    }

    #[test]
    fn test_collect_child_output_timeout_cancels_child() {
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 10"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        let child = cmd.spawn().expect("spawn powershell sleep");
        let err = collect_child_output(child, std::time::Duration::from_millis(120)).unwrap_err();
        assert!(err.contains("timed out"), "unexpected err: {err}");
    }

    #[test]
    fn test_validate_agy_model() {
        assert_eq!(validate_agy_model("").unwrap(), "");
        assert_eq!(validate_agy_model("   ").unwrap(), "");
        assert_eq!(validate_agy_model(" gemini-2.5_pro.1 ").unwrap(), "gemini-2.5_pro.1");
        assert!(validate_agy_model("-bad").is_err());
        assert!(validate_agy_model("bad model").is_err());
        assert!(validate_agy_model("bad;rm").is_err());
        let long = "a".repeat(65);
        assert!(validate_agy_model(&long).is_err());
    }

    #[test]
    fn test_validate_agy_effort() {
        assert_eq!(validate_agy_effort("").unwrap(), "");
        assert_eq!(validate_agy_effort(" NONE ").unwrap(), "none");
        assert_eq!(validate_agy_effort("Low").unwrap(), "low");
        assert_eq!(validate_agy_effort("medium").unwrap(), "medium");
        assert_eq!(validate_agy_effort("high").unwrap(), "high");
        assert_eq!(validate_agy_effort("xhigh").unwrap(), "xhigh");
        assert_eq!(validate_agy_effort("MAX").unwrap(), "max");
        assert!(validate_agy_effort("ultra").is_err());
    }

    #[test]
    fn test_validate_agy_mode() {
        assert_eq!(validate_agy_mode("").unwrap(), "");
        assert_eq!(validate_agy_mode(" PLAN ").unwrap(), "plan");
        assert_eq!(validate_agy_mode("Accept-Edits").unwrap(), "accept-edits");
        assert_eq!(validate_agy_mode("auto").unwrap(), "auto");
        assert!(validate_agy_mode("yolo").is_err());
    }

    #[test]
    fn test_build_agy_args() {
        let default_args = build_agy_args("hi", AgyInvokeOptions::default());
        assert_eq!(default_args, vec!["-p", "hi", "--output-format", "stream-json"]);

        let full_args = build_agy_args(
            "hi",
            AgyInvokeOptions {
                conversation_id: " conv-1 ",
                cwd: "D:\\DesktopPet",
                model: " gemini-2.5-pro ",
                effort: " high ",
                mode: " plan ",
            },
        );
        assert_eq!(
            full_args,
            vec![
                "--conversation",
                "conv-1",
                "--model",
                "gemini-2.5-pro",
                "--effort",
                "high",
                "--mode",
                "plan",
                "-p",
                "hi",
                "--output-format",
                "stream-json",
            ]
        );
    }
}