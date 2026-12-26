//! Background Async Job Runner (`ws_job_start`, `ws_job_poll`, `ws_job_cancel`, `ws_job_list`).
//!
//! - Uses `crate::platform::sys::attach_child_kill_on_close` (Windows Job Object) for zero-orphan teardown.
//! - Shares the 16-process concurrency budget (`state.ws_cmd_inflight`) with `ws_run_command`.
//! - Enforces `MAX_CONCURRENT_POLLS = 10` so long-polls never starve the 48-worker MCP thread pool.
//! - Uses a 256 KB ring buffer per job with a monotonic `offset_bytes` cursor for delta polling.

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::core::assistant::{new_id, now_epoch_f64};

use super::super::McpState;
use super::cmd_tools::{build_shell_command, MAX_HEAVY_CMD_INFLIGHT};
use super::output_filter::{align_tail_utf8_start, strip_ansi, trim_trailing_incomplete_utf8};
use super::safety::{authorize_command, resolve_command_cwd};
use super::{active_workspace_and_roots, truncate_chars, try_acquire_owned_ws_slot, try_acquire_ws_slot};

pub(super) const MAX_CONCURRENT_POLLS: usize = 10;
pub(super) const JOB_RING_BYTES: usize = 256 * 1024;
const JOB_HISTORY_TTL: Duration = Duration::from_secs(15 * 60);
const MAX_JOB_HISTORY: usize = 32;
const DEFAULT_POLL_WAIT_SECS: u64 = 15;
const MIN_POLL_WAIT_SECS: u64 = 1;
const MAX_POLL_WAIT_SECS: u64 = 25;
const DEFAULT_POLL_MAX_CHARS: usize = 16_000;
const DEFAULT_TAIL_LINES: usize = 100;

const ALLOWED_JOB_ENV_VARS: &[&str] = &[
    "RUST_LOG",
    "RUST_BACKTRACE",
    "NO_COLOR",
    "CI",
    "FORCE_COLOR",
    "CARGO_TERM_COLOR",
];

const BLOCKED_JOB_ENV_VARS: &[&str] = &[
    "PATH",
    "RUSTC_WRAPPER",
    "NODE_OPTIONS",
    "PSMODULEPATH",
    "COMSPEC",
    "COR_PROFILER",
    "LD_PRELOAD",
    "DYLD_INSERT_LIBRARIES",
    "PYTHONPATH",
    "PERL5OPT",
    "RUBYOPT",
    "JAVA_TOOL_OPTIONS",
    "PATHEXT",
    "CARGO_BUILD_RUSTC_WRAPPER",
    "RUSTFLAGS",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum JobStatus {
    Running,
    Exited,
    Failed,
    Cancelled,
}

impl JobStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Exited => "exited",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    fn is_terminal(self) -> bool {
        !matches!(self, Self::Running)
    }
}

struct OutputChunk {
    is_stderr: bool,
    start_offset: u64,
    data: Vec<u8>,
}

struct JobOutputRing {
    chunks: VecDeque<OutputChunk>,
    stored_bytes: usize,
    base_offset: u64,
    total_bytes: u64,
    cap_bytes: usize,
}

impl JobOutputRing {
    fn new(cap_bytes: usize) -> Self {
        Self {
            chunks: VecDeque::new(),
            stored_bytes: 0,
            base_offset: 0,
            total_bytes: 0,
            cap_bytes,
        }
    }

    fn push(&mut self, is_stderr: bool, bytes: &[u8]) {
        if bytes.is_empty() || self.cap_bytes == 0 {
            return;
        }
        if bytes.len() >= self.cap_bytes {
            let keep = &bytes[bytes.len() - self.cap_bytes..];
            let new_total = self.total_bytes.saturating_add(bytes.len() as u64);
            let new_base = new_total.saturating_sub(keep.len() as u64);
            self.chunks.clear();
            self.chunks.push_back(OutputChunk { is_stderr, start_offset: new_base, data: keep.to_vec() });
            self.stored_bytes = keep.len();
            self.base_offset = new_base;
            self.total_bytes = new_total;
            return;
        }

        let start_offset = self.total_bytes;
        self.chunks.push_back(OutputChunk { is_stderr, start_offset, data: bytes.to_vec() });
        self.stored_bytes += bytes.len();
        self.total_bytes = self.total_bytes.saturating_add(bytes.len() as u64);

        while self.stored_bytes > self.cap_bytes {
            let excess = self.stored_bytes - self.cap_bytes;
            let drop_whole = self.chunks.front().is_some_and(|c| c.data.len() <= excess);
            if drop_whole {
                if let Some(dropped) = self.chunks.pop_front() {
                    self.stored_bytes -= dropped.data.len();
                    self.base_offset = self.base_offset.saturating_add(dropped.data.len() as u64);
                }
            } else if let Some(front) = self.chunks.front_mut() {
                front.data.drain(..excess);
                front.start_offset = front.start_offset.saturating_add(excess as u64);
                self.stored_bytes -= excess;
                self.base_offset = self.base_offset.saturating_add(excess as u64);
            } else {
                break;
            }
        }
    }

    fn read_delta(&self, cursor: u64, max_chars: usize) -> (String, String, u64, bool) {
        let evicted = cursor < self.base_offset;
        let eff_cursor = cursor.max(self.base_offset);
        let (mut out_bytes, mut err_bytes) = (Vec::new(), Vec::new());

        for chunk in &self.chunks {
            let chunk_end = chunk.start_offset.saturating_add(chunk.data.len() as u64);
            if chunk_end <= eff_cursor {
                continue;
            }
            let slice_start = eff_cursor.saturating_sub(chunk.start_offset) as usize;
            let slice = &chunk.data[slice_start..];
            if chunk.is_stderr { err_bytes.extend_from_slice(slice); } else { out_bytes.extend_from_slice(slice); }
        }

        let decode = |raw: &[u8]| -> (String, bool, usize) {
            let aligned = if eff_cursor > 0 { align_tail_utf8_start(raw, false) } else { raw };
            let trimmed = trim_trailing_incomplete_utf8(aligned);
            let trailing = aligned.len().saturating_sub(trimmed.len());
            let (s, trunc) = truncate_chars(&strip_ansi(&String::from_utf8_lossy(trimmed)), max_chars);
            (s, trunc, trailing)
        };
        let (stdout, out_trunc, out_rem) = decode(&out_bytes);
        let (stderr, err_trunc, err_rem) = decode(&err_bytes);
        let tail_rem = match self.chunks.back() {
            Some(last) if last.is_stderr => err_rem,
            Some(_) => out_rem,
            None => 0,
        };
        let next_cursor = self.total_bytes.saturating_sub(tail_rem as u64).max(eff_cursor);
        (stdout, stderr, next_cursor, evicted || out_trunc || err_trunc)
    }

    fn read_tail_lines(&self, tail_lines: usize, max_chars: usize) -> (String, String, u64, bool) {
        let want_bytes = max_chars.saturating_mul(6).max(4096);
        let take_tail = |is_stderr: bool| -> (String, bool) {
            let mut picked: Vec<&[u8]> = Vec::new();
            let (mut bytes, mut newlines, mut skipped) = (0usize, 0usize, false);
            for chunk in self.chunks.iter().rev().filter(|c| c.is_stderr == is_stderr) {
                if newlines > tail_lines && bytes >= want_bytes { skipped = true; break; }
                newlines += chunk.data.iter().filter(|&&b| b == b'\n').count();
                bytes += chunk.data.len();
                picked.push(&chunk.data);
            }
            let mut raw = Vec::with_capacity(bytes);
            for part in picked.iter().rev() { raw.extend_from_slice(part); }
            let aligned = if self.base_offset > 0 || skipped { align_tail_utf8_start(&raw, true) } else { &raw[..] };
            let clean = strip_ansi(&String::from_utf8_lossy(aligned));
            let lines: Vec<&str> = clean.lines().collect();
            let line_trunc = lines.len() > tail_lines;
            let sliced = if line_trunc { lines[lines.len() - tail_lines..].join("\n") } else { clean };
            let (capped, char_trunc) = truncate_chars(&sliced, max_chars);
            (capped, skipped || line_trunc || char_trunc)
        };
        let (stdout, out_trunc) = take_tail(false);
        let (stderr, err_trunc) = take_tail(true);
        (stdout, stderr, self.total_bytes, self.base_offset > 0 || out_trunc || err_trunc)
    }
}

struct JobInner {
    status: JobStatus,
    exit_code: Option<i32>,
    finished_at: Option<Instant>,
    reaped: bool,
    output: JobOutputRing,
}

struct JobEntry {
    id: String,
    command: String,
    cwd: String,
    pid: u32,
    started_at: Instant,
    started_epoch: f64,
    cancel_requested: AtomicBool,
    #[cfg(windows)]
    job_guard: Mutex<Option<crate::platform::sys::ChildJobGuard>>,
    inner: Mutex<JobInner>,
    cv: Condvar,
}

impl JobEntry {
    fn terminate_process_tree(&self) {
        self.cancel_requested.store(true, Ordering::SeqCst);
        #[cfg(windows)]
        if let Some(ref job) = *self.job_guard.lock().unwrap_or_else(|e| e.into_inner()) {
            job.terminate();
        }
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.status == JobStatus::Running {
            inner.status = JobStatus::Cancelled;
            inner.finished_at = Some(Instant::now());
        }
        self.cv.notify_all();
    }

    fn wait_reaped(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        while !inner.reaped {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else { break; };
            let (guard, res) = self.cv.wait_timeout(inner, rem).unwrap_or_else(|e| e.into_inner());
            inner = guard;
            if res.timed_out() { break; }
        }
    }

    fn elapsed_ms(&self, finished_at: Option<Instant>) -> u64 {
        finished_at.unwrap_or_else(Instant::now).saturating_duration_since(self.started_at).as_millis() as u64
    }
}

pub(crate) struct JobManager {
    jobs: Mutex<HashMap<String, Arc<JobEntry>>>,
    active_polls: AtomicUsize,
}

impl JobManager {
    pub(crate) fn new() -> Self {
        Self { jobs: Mutex::new(HashMap::new()), active_polls: AtomicUsize::new(0) }
    }

    fn prune_expired(&self) {
        let now = Instant::now();
        let snapshot: Vec<(String, Arc<JobEntry>)> = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(id, entry)| (id.clone(), Arc::clone(entry)))
            .collect();
        let (mut expired, mut terminal_jobs) = (Vec::new(), Vec::new());

        for (id, entry) in snapshot {
            let inner = entry.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !inner.status.is_terminal() { continue; }
            let Some(fin) = inner.finished_at else { continue; };
            drop(inner);
            if now.saturating_duration_since(fin) >= JOB_HISTORY_TTL {
                expired.push((id, entry));
            } else {
                terminal_jobs.push((id, entry, fin));
            }
        }
        if terminal_jobs.len() > MAX_JOB_HISTORY {
            terminal_jobs.sort_by_key(|(_, _, fin)| *fin);
            let excess = terminal_jobs.len() - MAX_JOB_HISTORY;
            expired.extend(terminal_jobs.into_iter().take(excess).map(|(id, entry, _)| (id, entry)));
        }
        if expired.is_empty() { return; }
        let mut map = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        for (id, entry) in expired {
            if map.get(&id).is_some_and(|cur| Arc::ptr_eq(cur, &entry)) {
                map.remove(&id);
            }
        }
    }

    /// Cancels all running background jobs and terminates their entire Windows Job Object trees.
    pub(crate) fn cancel_all(&self) {
        let entries: Vec<Arc<JobEntry>> = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        let mut cancelled = Vec::new();
        for entry in entries {
            if !entry.inner.lock().unwrap_or_else(|e| e.into_inner()).reaped {
                entry.terminate_process_tree();
                cancelled.push(entry);
            }
        }
        let deadline = Instant::now() + Duration::from_millis(1500);
        for entry in cancelled {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else { break; };
            entry.wait_reaped(rem);
        }
    }

    fn start_job(
        &self,
        cmd_str: &str,
        exec_cwd: &Path,
        display_cwd: &str,
        extra_env: &[(String, String)],
        slot_guard: super::OwnedWsInflightGuard,
    ) -> Result<Value, String> {
        self.prune_expired();

        let mut command = build_shell_command(cmd_str, exec_cwd);
        for (k, v) in extra_env { command.env(k, v); }

        let mut child = command.spawn().map_err(|e| format!("Failed to spawn background job: {}", e))?;
        let pid = child.id();

        #[cfg(windows)]
        let job_guard = crate::platform::sys::attach_child_kill_on_close(&child);
        #[cfg(windows)]
        if job_guard.is_none() {
            crate::core::record_diagnostic("ws_job", "JobObject attach failed for background job");
        }

        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let job_id = new_id("job");
        let entry = Arc::new(JobEntry {
            id: job_id.clone(),
            command: cmd_str.to_string(),
            cwd: display_cwd.to_string(),
            pid,
            started_at: Instant::now(),
            started_epoch: now_epoch_f64(),
            cancel_requested: AtomicBool::new(false),
            #[cfg(windows)]
            job_guard: Mutex::new(job_guard),
            inner: Mutex::new(JobInner {
                status: JobStatus::Running,
                exit_code: None,
                finished_at: None,
                reaped: false,
                output: JobOutputRing::new(JOB_RING_BYTES),
            }),
            cv: Condvar::new(),
        });
        self.jobs.lock().unwrap_or_else(|e| e.into_inner()).insert(job_id.clone(), Arc::clone(&entry));

        let spawn_reader = |stream: Option<Box<dyn Read + Send>>, is_stderr: bool, e: Arc<JobEntry>| {
            stream.map(|mut r| {
                std::thread::spawn(move || {
                    let mut tmp = [0u8; 4096];
                    while let Ok(n) = r.read(&mut tmp) {
                        if n == 0 { break; }
                        e.inner.lock().unwrap_or_else(|err| err.into_inner()).output.push(is_stderr, &tmp[..n]);
                    }
                })
            })
        };

        let out_jh = spawn_reader(stdout.map(|s| Box::new(s) as Box<dyn Read + Send>), false, Arc::clone(&entry));
        let err_jh = spawn_reader(stderr.map(|s| Box::new(s) as Box<dyn Read + Send>), true, Arc::clone(&entry));

        let watcher_entry = Arc::clone(&entry);
        let _ = std::thread::Builder::new().name(format!("WsJobWatch-{}", job_id)).spawn(move || {
            let _slot = slot_guard;
            let exit_status = loop {
                match child.try_wait() {
                    Ok(Some(st)) => break Some(st),
                    Ok(None) => {
                        if watcher_entry.cancel_requested.load(Ordering::Acquire) {
                            let _ = child.kill();
                            break child.wait().ok();
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => break None,
                }
            };
            if let Some(jh) = out_jh { let _ = jh.join(); }
            if let Some(jh) = err_jh { let _ = jh.join(); }
            #[cfg(windows)]
            { watcher_entry.job_guard.lock().unwrap_or_else(|e| e.into_inner()).take(); }

            let code = exit_status.and_then(|s| s.code());
            let mut inner = watcher_entry.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.status == JobStatus::Running {
                inner.status = if code == Some(0) { JobStatus::Exited } else { JobStatus::Failed };
                inner.finished_at = Some(Instant::now());
            }
            inner.exit_code = code;
            inner.reaped = true;
            watcher_entry.cv.notify_all();
        });

        Ok(json!({ "ok": true, "jobId": job_id, "pid": pid, "cwd": display_cwd, "status": JobStatus::Running.as_str() }))
    }

    fn poll_job(&self, job_id: &str, wait_secs: u64, cursor: Option<u64>, tail_lines: usize, max_chars: usize) -> Result<Value, String> {
        let Some(_poll_slot) = try_acquire_ws_slot(&self.active_polls, MAX_CONCURRENT_POLLS) else {
            return Err(format!("BUSY: max {} concurrent ws_job_poll calls active; retry shortly", MAX_CONCURRENT_POLLS));
        };
        self.prune_expired();
        let entry = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).get(job_id).cloned()
            .ok_or_else(|| format!("Job not found: {}", job_id))?;

        let deadline = Instant::now() + Duration::from_secs(wait_secs);
        let mut inner = entry.inner.lock().unwrap_or_else(|e| e.into_inner());
        while inner.status == JobStatus::Running && wait_secs > 0 {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else { break; };
            let (guard, timeout_res) = entry.cv.wait_timeout(inner, rem).unwrap_or_else(|e| e.into_inner());
            inner = guard;
            if timeout_res.timed_out() { break; }
        }

        let (stdout_delta, stderr_delta, next_cursor, truncated) = match cursor {
            Some(c) => inner.output.read_delta(c, max_chars),
            None => inner.output.read_tail_lines(tail_lines, max_chars),
        };
        let mut resp = json!({
            "ok": true, "jobId": entry.id, "pid": entry.pid, "status": inner.status.as_str(),
            "elapsedMs": entry.elapsed_ms(inner.finished_at), "nextCursor": next_cursor,
            "stdoutDelta": stdout_delta, "stderrDelta": stderr_delta, "truncated": truncated,
        });
        if let Some(code) = inner.exit_code { resp["exitCode"] = json!(code); }
        Ok(resp)
    }

    pub(crate) fn cancel_job(&self, job_id: &str) -> Result<Value, String> {
        let entry = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).get(job_id).cloned()
            .ok_or_else(|| format!("Job not found: {}", job_id))?;

        let was_running = entry.inner.lock().unwrap_or_else(|e| e.into_inner()).status == JobStatus::Running;
        if was_running {
            entry.terminate_process_tree();
            entry.wait_reaped(Duration::from_secs(2));
        }
        let inner = entry.inner.lock().unwrap_or_else(|e| e.into_inner());
        Ok(json!({
            "ok": true, "jobId": entry.id, "pid": entry.pid, "status": inner.status.as_str(),
            "wasRunning": was_running, "elapsedMs": entry.elapsed_ms(inner.finished_at),
        }))
    }

    pub(crate) fn list_jobs(&self) -> Value {
        self.prune_expired();
        let entries: Vec<Arc<JobEntry>> = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        let mut items: Vec<(f64, Value)> = entries.into_iter().map(|entry| {
            let inner = entry.inner.lock().unwrap_or_else(|e| e.into_inner());
            let (cmd_preview, _) = truncate_chars(&entry.command, 120);
            let mut item = json!({
                "jobId": entry.id, "pid": entry.pid, "command": cmd_preview, "cwd": entry.cwd,
                "status": inner.status.as_str(), "elapsedMs": entry.elapsed_ms(inner.finished_at),
                "cursor": inner.output.total_bytes,
            });
            if let Some(code) = inner.exit_code { item["exitCode"] = json!(code); }
            (entry.started_epoch, item)
        }).collect();
        items.sort_by(|a, b| b.0.total_cmp(&a.0));
        let jobs: Vec<Value> = items.into_iter().map(|(_, v)| v).collect();
        json!({ "ok": true, "count": jobs.len(), "jobs": jobs })
    }

    pub(crate) fn active_jobs_snapshot(&self) -> Vec<super::super::ActiveJobSnapshot> {
        self.prune_expired();
        let entries: Vec<Arc<JobEntry>> = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        let mut items: Vec<(f64, super::super::ActiveJobSnapshot)> = entries.into_iter().map(|entry| {
            let inner = entry.inner.lock().unwrap_or_else(|e| e.into_inner());
            let (cmd_preview, _) = truncate_chars(&entry.command, 80);
            (entry.started_epoch, super::super::ActiveJobSnapshot {
                job_id: entry.id.clone(),
                command_preview: cmd_preview,
                elapsed_secs: entry.elapsed_ms(inner.finished_at) / 1000,
                status: inner.status.as_str().to_string(),
            })
        }).collect();
        items.sort_by(|a, b| b.0.total_cmp(&a.0));
        items.into_iter().map(|(_, s)| s).collect()
    }

    pub(crate) fn request_cancel_job(self: &Arc<Self>, job_id: &str) -> bool {
        let exists = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).contains_key(job_id);
        if !exists { return false; }
        let mgr = Arc::clone(self);
        let jid = job_id.to_string();
        let _ = std::thread::Builder::new().name("mcp-job-cancel".into()).spawn(move || {
            let _ = mgr.cancel_job(&jid);
        });
        true
    }
}

pub(super) fn validate_job_env(args: &Map<String, Value>) -> Result<Vec<(String, String)>, (String, &'static str)> {
    let Some(env_val) = args.get("env") else { return Ok(Vec::new()); };
    if env_val.is_null() { return Ok(Vec::new()); }
    let Some(env_map) = env_val.as_object() else {
        return Err(("env must be a JSON object mapping string names to string values".into(), "error"));
    };
    let mut validated = Vec::with_capacity(env_map.len());
    for (raw_key, val) in env_map {
        let key = raw_key.trim();
        if key.is_empty() || key.contains('=') || key.contains('\0') {
            return Err((format!("Invalid environment variable name: '{}'", raw_key), "error"));
        }
        let Some(val_str) = val.as_str() else {
            return Err((format!("Environment variable '{}' value must be a string", key), "error"));
        };
        if val_str.contains('\0') {
            return Err((format!("Environment variable '{}' value contains NUL byte", key), "error"));
        }
        let upper = key.to_ascii_uppercase();
        if BLOCKED_JOB_ENV_VARS.contains(&upper.as_str()) {
            return Err((format!("ACCESS_DENIED: environment variable '{}' is blocked for security reasons", key), "denied"));
        }
        if !ALLOWED_JOB_ENV_VARS.contains(&upper.as_str()) {
            return Err((
                format!("ACCESS_DENIED: environment variable '{}' is not permitted (allowed: {})", key, ALLOWED_JOB_ENV_VARS.join(", ")),
                "denied",
            ));
        }
        validated.push((upper, val_str.to_string()));
    }
    Ok(validated)
}

pub(super) fn tool_ws_job_start(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let cmd_str = args.get("command").and_then(|v| v.as_str()).unwrap_or("").trim();
    if cmd_str.is_empty() {
        return (json!({ "ok": false, "error": "command is required" }), String::new(), "error");
    }
    let log_target = cmd_str.to_string();
    let extra_env = match validate_job_env(args) {
        Ok(env) => env,
        Err((msg, v)) => return (json!({ "ok": false, "error": msg }), log_target, v),
    };

    let (ws, roots) = active_workspace_and_roots(state);
    let (resolved_cwd, verdict) = match resolve_command_cwd(args, &roots) {
        Ok(res) => res,
        Err((msg, v)) => return (json!({ "ok": false, "error": msg }), log_target, v),
    };
    let cwd_str = resolved_cwd.to_string_lossy().to_string();
    let auth_verdict = match authorize_command(state, ws.as_ref(), verdict, cmd_str, &cwd_str) {
        Ok(v) => v,
        Err((msg, v)) => return (json!({ "ok": false, "error": msg }), log_target, v),
    };

    let Some(slot_guard) = try_acquire_owned_ws_slot(&state.ws_cmd_inflight, MAX_HEAVY_CMD_INFLIGHT) else {
        return (
            json!({ "ok": false, "error": format!("BUSY: max {} concurrent workspace commands/jobs active; retry shortly", MAX_HEAVY_CMD_INFLIGHT) }),
            log_target,
            "error",
        );
    };

    let exec_cwd = match cwd_str.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => resolved_cwd,
    };
    let display_cwd = exec_cwd.to_string_lossy().to_string();
    match state.job_manager.start_job(cmd_str, &exec_cwd, &display_cwd, &extra_env, slot_guard) {
        Ok(val) => (val, log_target, auth_verdict),
        Err(msg) => (json!({ "ok": false, "error": msg }), log_target, "error"),
    }
}

pub(super) fn tool_ws_job_poll(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let job_id = args.get("job_id").and_then(|v| v.as_str()).unwrap_or("").trim();
    if job_id.is_empty() {
        return (json!({ "ok": false, "error": "job_id is required" }), String::new(), "error");
    }
    let wait_secs = args.get("wait_secs").and_then(|v| v.as_u64()).unwrap_or(DEFAULT_POLL_WAIT_SECS).clamp(MIN_POLL_WAIT_SECS, MAX_POLL_WAIT_SECS);
    let cursor = args.get("cursor").and_then(|v| v.as_u64());
    let tail_lines = args.get("tail_lines").and_then(|v| v.as_u64()).unwrap_or(DEFAULT_TAIL_LINES as u64).clamp(1, 2000) as usize;
    let max_chars = args.get("max_chars").and_then(|v| v.as_u64()).unwrap_or(DEFAULT_POLL_MAX_CHARS as u64).clamp(256, 32_000) as usize;

    match state.job_manager.poll_job(job_id, wait_secs, cursor, tail_lines, max_chars) {
        Ok(val) => (val, job_id.to_string(), "auto"),
        Err(msg) => (json!({ "ok": false, "error": msg }), job_id.to_string(), "error"),
    }
}

pub(super) fn tool_ws_job_cancel(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let job_id = args.get("job_id").and_then(|v| v.as_str()).unwrap_or("").trim();
    if job_id.is_empty() {
        return (json!({ "ok": false, "error": "job_id is required" }), String::new(), "error");
    }
    match state.job_manager.cancel_job(job_id) {
        Ok(val) => (val, job_id.to_string(), "auto"),
        Err(msg) => (json!({ "ok": false, "error": msg }), job_id.to_string(), "error"),
    }
}

pub(super) fn tool_ws_job_list(state: &McpState) -> (Value, String, &'static str) {
    (state.job_manager.list_jobs(), String::new(), "auto")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridges::mcp_server::workspace_tools::execute_workspace_tool;
    use crate::core::assistant::AssistantStore;
    use std::fs;
    use std::sync::mpsc;

    fn setup_job_test() -> (PathBuf, PathBuf, McpState) {
        let base = std::env::temp_dir().join(format!("rust_pet_job_test_{}", new_id("j")));
        let (data_dir, ws_dir) = (base.join("data"), base.join("project"));
        let _ = fs::create_dir_all(&data_dir);
        let _ = fs::create_dir_all(&ws_dir);
        let store = Arc::new(AssistantStore::load(&data_dir));
        let ws = store.create_workspace("JobTest", Some(&ws_dir.to_string_lossy())).unwrap();
        let _ = store.update_workspace_flags(&ws.id, Some(true), Some(true));
        let (tx, _rx) = mpsc::channel();
        (base, ws_dir, McpState::new_for_test(store, tx))
    }

    #[test]
    fn test_jobs_env_whitelist_blocks_dangerous_vars() {
        let mut ok_args = Map::new();
        ok_args.insert("env".into(), json!({ "RUST_LOG": "debug", "NO_COLOR": "1", "CARGO_TERM_COLOR": "never" }));
        assert_eq!(validate_job_env(&ok_args).unwrap().len(), 3);

        for bad in ["PATH", "RUSTC_WRAPPER", "NODE_OPTIONS", "PSModulePath", "COMSPEC", "COR_PROFILER", "ARBITRARY_VAR"] {
            let mut bad_args = Map::new();
            bad_args.insert("env".into(), json!({ bad: "evil" }));
            let err = validate_job_env(&bad_args).unwrap_err();
            assert_eq!(err.1, "denied");
            assert!(err.0.contains("ACCESS_DENIED"), "expected ACCESS_DENIED for {bad}, got: {}", err.0);
        }
    }

    #[test]
    fn test_jobs_start_poll_cursor_delta_and_list() {
        let (base, _ws_dir, state) = setup_job_test();
        let mut start_args = Map::new();
        start_args.insert("command".into(), json!("Write-Output 'alpha'; Start-Sleep -Milliseconds 300; Write-Output 'beta'"));
        start_args.insert("env".into(), json!({ "NO_COLOR": "1" }));
        let started = execute_workspace_tool(&state, "ws_job_start", &start_args);
        assert_eq!(started["ok"], true, "start failed: {started}");
        let job_id = started["jobId"].as_str().unwrap().to_string();
        assert_eq!(started["status"], "running");

        let mut poll_args = Map::new();
        poll_args.insert("job_id".into(), json!(job_id));
        poll_args.insert("wait_secs".into(), json!(10));
        poll_args.insert("cursor".into(), json!(0));
        let polled = execute_workspace_tool(&state, "ws_job_poll", &poll_args);
        assert_eq!(polled["ok"], true, "poll failed: {polled}");
        assert_eq!(polled["status"], "exited");
        assert_eq!(polled["exitCode"], 0);
        let out = polled["stdoutDelta"].as_str().unwrap();
        assert!(out.contains("alpha") && out.contains("beta"), "got: {out}");
        let next_cursor = polled["nextCursor"].as_u64().unwrap();
        assert!(next_cursor > 0);

        poll_args.insert("cursor".into(), json!(next_cursor));
        let polled2 = execute_workspace_tool(&state, "ws_job_poll", &poll_args);
        assert_eq!(polled2["ok"], true);
        assert_eq!(polled2["stdoutDelta"].as_str().unwrap(), "");
        assert_eq!(polled2["nextCursor"].as_u64().unwrap(), next_cursor);

        let listed = execute_workspace_tool(&state, "ws_job_list", &Map::new());
        assert_eq!(listed["ok"], true);
        assert_eq!(listed["count"], 1);
        assert_eq!(listed["jobs"][0]["jobId"], job_id);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_jobs_cancel_and_cancel_all_reap_nested_children() {
        let (base, _ws_dir, state) = setup_job_test();
        let nested_cmd = "$p = Start-Process -FilePath 'powershell' -ArgumentList '-NoProfile','-Command','Start-Sleep -Seconds 30' -PassThru -WindowStyle Hidden; Write-Output \"CHILD_PID=$($p.Id)\"; Start-Sleep -Seconds 30";
        let mut start_args = Map::new();
        start_args.insert("command".into(), json!(nested_cmd));
        let s1 = execute_workspace_tool(&state, "ws_job_start", &start_args);
        assert_eq!(s1["ok"], true, "start1 failed: {s1}");
        let j1 = s1["jobId"].as_str().unwrap().to_string();

        let mut poll_args = Map::new();
        poll_args.insert("job_id".into(), json!(j1));
        poll_args.insert("wait_secs".into(), json!(2));
        poll_args.insert("cursor".into(), json!(0));
        let p1 = execute_workspace_tool(&state, "ws_job_poll", &poll_args);
        let child_pid: Option<u32> = p1["stdoutDelta"]
            .as_str()
            .unwrap_or("")
            .lines()
            .find_map(|l| l.trim().strip_prefix("CHILD_PID=")?.parse().ok());

        let mut cancel_args = Map::new();
        cancel_args.insert("job_id".into(), json!(j1));
        let c1 = execute_workspace_tool(&state, "ws_job_cancel", &cancel_args);
        assert_eq!(c1["ok"], true);
        assert_eq!(c1["status"], "cancelled");

        #[cfg(windows)]
        if let Some(cpid) = child_pid {
            assert!(
                crate::platform::sys::wait_pid_exit(cpid, 1500),
                "nested grandchild PID {cpid} did not exit within 1500ms"
            );
            let exe = crate::platform::sys::get_process_exe_name(cpid);
            assert!(exe.is_empty(), "nested grandchild PID {cpid} must be terminated, still found: {exe}");
        }

        let mut s2_args = Map::new();
        s2_args.insert("command".into(), json!("Start-Sleep -Seconds 30"));
        let s2 = execute_workspace_tool(&state, "ws_job_start", &s2_args);
        assert_eq!(s2["ok"], true);
        let j2 = s2["jobId"].as_str().unwrap().to_string();
        state.job_manager.cancel_all();

        let mut poll2 = Map::new();
        poll2.insert("job_id".into(), json!(j2));
        poll2.insert("wait_secs".into(), json!(1));
        let p2 = execute_workspace_tool(&state, "ws_job_poll", &poll2);
        assert_eq!(p2["ok"], true);
        assert_eq!(p2["status"], "cancelled");
        assert_eq!(state.ws_cmd_inflight.load(Ordering::Acquire), 0);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_jobs_ring_buffer_cursor_eviction() {
        let mut ring = JobOutputRing::new(16);
        ring.push(false, b"0123456789");
        ring.push(false, b"abcdefghij");
        assert_eq!(ring.base_offset, 4);
        assert_eq!(ring.total_bytes, 20);

        let (out1, _, cur1, trunc1) = ring.read_delta(0, 100);
        assert!(trunc1);
        assert_eq!(out1, "456789abcdefghij");
        assert_eq!(cur1, 20);

        let (out2, _, cur2, trunc2) = ring.read_delta(14, 100);
        assert!(!trunc2);
        assert_eq!(out2, "efghij");
        assert_eq!(cur2, 20);
    }
}
