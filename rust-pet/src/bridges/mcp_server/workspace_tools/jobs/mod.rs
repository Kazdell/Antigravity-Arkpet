//! Background Async Job Runner (`ws_job_start`, `ws_job_poll`, `ws_job_cancel`, `ws_job_list`).
//!
//! - Uses `crate::platform::sys::attach_child_kill_on_close` (Windows Job Object) for zero-orphan teardown.
//! - Shares the 12-process concurrency budget (`state.ws_cmd_inflight`) with `ws_run_command`.
//! - Enforces `MAX_CONCURRENT_POLLS = 12` so long-polls never starve the 48-worker MCP thread pool.
//! - Uses a 256 KB ring buffer per job with a monotonic `offset_bytes` cursor for delta polling.

mod ring;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::core::assistant::{new_id, now_epoch_f64};

use super::super::McpState;
use super::output_filter::{filter_pipe_buffer, BoundedPipe, OutputFilterOptions};
use super::safety::{authorize_command, resolve_command_cwd};
use super::{
    active_workspace_and_roots, build_shell_command, truncate_chars, try_acquire_owned_ws_slot,
    try_acquire_ws_slot, MAX_HEAVY_CMD_INFLIGHT,
};
use ring::JobOutputRing;

pub(super) const MAX_CONCURRENT_POLLS: usize = 12;
pub(super) const MAX_JOBS_PER_SESSION: usize = 4;
pub(super) const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 180;
const ADAPTIVE_POLL_THRESHOLD: usize = 6;
const ADAPTIVE_POLL_CAP_SECS: u64 = 3;
pub(super) const JOB_RING_BYTES: usize = 256 * 1024;
const JOB_HISTORY_TTL: Duration = Duration::from_secs(15 * 60);
const MAX_JOB_HISTORY: usize = 32;
const DEFAULT_POLL_WAIT_SECS: u64 = 12;
const MIN_POLL_WAIT_SECS: u64 = 1;
const MAX_POLL_WAIT_SECS: u64 = 20;
const DEFAULT_POLL_MAX_CHARS: usize = 16_000;
const DEFAULT_TAIL_LINES: usize = 100;

const ALLOWED_JOB_ENV_VARS: &[&str] = &[
    "RUST_LOG",
    "RUST_BACKTRACE",
    "NO_COLOR",
    "CI",
    "FORCE_COLOR",
    "CARGO_TERM_COLOR",
    "CARGO_TARGET_DIR",
    "NODE_ENV",
    "PYTHONUTF8",
    "PYTHONIOENCODING",
];

/// Pure helper for P21 adaptive poll shrinking: when >6 polls are active, clamp wait_secs to 3s.
pub(super) fn adaptive_poll_wait_secs(requested: u64, active_polls: usize) -> u64 {
    if active_polls > ADAPTIVE_POLL_THRESHOLD {
        requested.clamp(MIN_POLL_WAIT_SECS, ADAPTIVE_POLL_CAP_SECS)
    } else {
        requested
    }
}

/// Pure helper for P14 Activity-based Idle Watchdog.
pub(super) fn should_auto_kill_idle(
    idle_timeout_secs: u64,
    since_last_output_secs: u64,
    since_last_poll_secs: u64,
) -> bool {
    idle_timeout_secs > 0
        && since_last_output_secs >= idle_timeout_secs
        && since_last_poll_secs >= idle_timeout_secs
}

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
    AutoKilledIdle,
}

impl JobStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Exited => "exited",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::AutoKilledIdle => "auto_killed_idle",
        }
    }

    fn is_terminal(self) -> bool {
        !matches!(self, Self::Running)
    }
}

struct JobInner {
    status: JobStatus,
    exit_code: Option<i32>,
    finished_at: Option<Instant>,
    last_output_at: Instant,
    last_polled_at: Instant,
    reaped: bool,
    output: JobOutputRing,
}

struct JobEntry {
    id: String,
    session_id: String,
    command: String,
    cwd: String,
    pid: u32,
    idle_timeout_secs: u64,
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

    pub(crate) fn reap_session_jobs(&self, session_id: &str) {
        let sid = session_id.trim();
        if sid.is_empty() { return; }
        let entries: Vec<Arc<JobEntry>> = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        for entry in entries {
            if entry.session_id == sid
                && entry.inner.lock().unwrap_or_else(|e| e.into_inner()).status == JobStatus::Running
            {
                entry.terminate_process_tree();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn start_job(
        &self,
        cmd_str: &str,
        exec_cwd: &Path,
        display_cwd: &str,
        extra_env: &[(String, String)],
        session_id: Option<String>,
        idle_timeout_secs: u64,
        slot_guard: super::OwnedWsInflightGuard,
    ) -> Result<Value, String> {
        self.prune_expired();
        if let Some(ref sid) = session_id {
            let active_for_session = self
                .jobs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .values()
                .filter(|e| {
                    e.session_id == sid.as_str()
                        && e.inner.lock().unwrap_or_else(|err| err.into_inner()).status == JobStatus::Running
                })
                .count();
            if active_for_session >= MAX_JOBS_PER_SESSION {
                return Err(format!(
                    "BUSY: max {} active background jobs per session reached; cancel or wait for an existing job",
                    MAX_JOBS_PER_SESSION
                ));
            }
        }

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
        let now = Instant::now();
        let entry = Arc::new(JobEntry {
            id: job_id.clone(),
            command: cmd_str.to_string(),
            cwd: display_cwd.to_string(),
            pid,
            started_at: now,
            started_epoch: now_epoch_f64(),
            session_id: session_id.unwrap_or_default(),
            idle_timeout_secs,
            cancel_requested: AtomicBool::new(false),
            #[cfg(windows)]
            job_guard: Mutex::new(job_guard),
            inner: Mutex::new(JobInner {
                status: JobStatus::Running,
                exit_code: None,
                finished_at: None,
                reaped: false,
                last_output_at: now,
                last_polled_at: now,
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
                        let mut inner = e.inner.lock().unwrap_or_else(|err| err.into_inner());
                        inner.last_output_at = Instant::now();
                        inner.output.push(is_stderr, &tmp[..n]);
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
                        let (idle_out, idle_poll) = {
                            let inner = watcher_entry.inner.lock().unwrap_or_else(|e| e.into_inner());
                            let now_t = Instant::now();
                            (
                                now_t.saturating_duration_since(inner.last_output_at).as_secs(),
                                now_t.saturating_duration_since(inner.last_polled_at).as_secs(),
                            )
                        };
                        if should_auto_kill_idle(watcher_entry.idle_timeout_secs, idle_out, idle_poll) {
                            {
                                let mut inner = watcher_entry.inner.lock().unwrap_or_else(|e| e.into_inner());
                                if inner.status == JobStatus::Running {
                                    inner.status = JobStatus::AutoKilledIdle;
                                    inner.finished_at = Some(Instant::now());
                                }
                            }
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

    /// M20: Adopt an already-running command from `ws_run_command(auto_background: true)`.
    /// Takes ownership of `slot_guard`, `child`, `job_guard`, and both pipe readers without
    /// dropping `job_guard` prior to handoff (so Windows Job Object never kills the child).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn adopt_running_job(
        &self,
        cmd_str: &str,
        display_cwd: &str,
        started_at: Instant,
        mut child: std::process::Child,
        #[cfg(windows)] job_guard: Option<crate::platform::sys::ChildJobGuard>,
        out_pipe: Option<BoundedPipe>,
        err_pipe: Option<BoundedPipe>,
        slot_guard: super::OwnedWsInflightGuard,
        filter_opts: &OutputFilterOptions,
    ) -> Value {
        self.prune_expired();
        let pid = child.id();
        let job_id = new_id("job");

        let snap_pipe = |p: &Option<BoundedPipe>| -> String {
            let Some((_, buf)) = p else { return String::new(); };
            let cloned = buf.lock().unwrap_or_else(|e| e.into_inner()).clone();
            filter_pipe_buffer(cloned, filter_opts).0
        };
        let initial_stdout = snap_pipe(&out_pipe);
        let initial_stderr = snap_pipe(&err_pipe);

        let entry = Arc::new(JobEntry {
            id: job_id.clone(),
            command: cmd_str.to_string(),
            cwd: display_cwd.to_string(),
            pid,
            started_at,
            started_epoch: now_epoch_f64(),
            session_id: String::new(),
            idle_timeout_secs: DEFAULT_IDLE_TIMEOUT_SECS,
            cancel_requested: AtomicBool::new(false),
            #[cfg(windows)]
            job_guard: Mutex::new(job_guard),
            inner: Mutex::new(JobInner {
                status: JobStatus::Running,
                exit_code: None,
                finished_at: None,
                reaped: false,
                last_output_at: started_at,
                last_polled_at: started_at,
                output: JobOutputRing::new(JOB_RING_BYTES),
            }),
            cv: Condvar::new(),
        });
        self.jobs.lock().unwrap_or_else(|e| e.into_inner()).insert(job_id.clone(), Arc::clone(&entry));

        let watcher_entry = Arc::clone(&entry);
        let opts_clone = filter_opts.clone();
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
            let drain_pipe = |pipe: Option<BoundedPipe>, is_stderr: bool| {
                if let Some((jh, buf)) = pipe {
                    let _ = jh.join();
                    let cloned = buf.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let (text, _) = filter_pipe_buffer(cloned, &opts_clone);
                    if !text.is_empty() {
                        watcher_entry
                            .inner
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .output
                            .push(is_stderr, text.as_bytes());
                    }
                }
            };
            drain_pipe(out_pipe, false);
            drain_pipe(err_pipe, true);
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

        json!({
            "ok": true,
            "backgrounded": true,
            "jobId": job_id,
            "pid": pid,
            "cwd": display_cwd,
            "status": JobStatus::Running.as_str(),
            "stdout": initial_stdout,
            "stderr": initial_stderr,
        })
    }

    pub(super) fn poll_job(&self, job_id: &str, wait_secs: u64, cursor: Option<u64>, tail_lines: usize, max_chars: usize) -> Result<Value, String> {
        let Some(_poll_slot) = try_acquire_ws_slot(&self.active_polls, MAX_CONCURRENT_POLLS) else {
            return Err(format!("BUSY: max {} concurrent ws_job_poll calls active; retry shortly", MAX_CONCURRENT_POLLS));
        };
        self.prune_expired();
        let entry = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).get(job_id).cloned()
            .ok_or_else(|| format!("Job not found: {}", job_id))?;

        let active_now = self.active_polls.load(Ordering::Acquire);
        let eff_wait = adaptive_poll_wait_secs(wait_secs, active_now);
        let deadline = Instant::now() + Duration::from_secs(eff_wait);
        let mut inner = entry.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.last_polled_at = Instant::now();
        while inner.status == JobStatus::Running && eff_wait > 0 {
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
    let session_id = args.get("_sessionId").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let idle_timeout_secs = args
        .get("idleTimeoutSecs")
        .or_else(|| args.get("idle_timeout_secs"))
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_IDLE_TIMEOUT_SECS)
        .clamp(30, 3600);
    match state.job_manager.start_job(cmd_str, &exec_cwd, &display_cwd, &extra_env, session_id, idle_timeout_secs, slot_guard) {
        Ok(val) => (val, log_target, auth_verdict),
        Err(msg) => (json!({ "ok": false, "error": msg }), log_target, "error"),
    }
}

pub(super) fn tool_ws_job_poll(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let job_id = args.get("job_id").and_then(|v| v.as_str()).unwrap_or("").trim();
    if job_id.is_empty() {
        return (json!({ "ok": false, "error": "job_id is required" }), String::new(), "error");
    }
    let wait_secs = clamp_poll_wait_secs(args.get("wait_secs").and_then(|v| v.as_u64()));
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

fn clamp_poll_wait_secs(raw: Option<u64>) -> u64 {
    raw.unwrap_or(DEFAULT_POLL_WAIT_SECS)
        .clamp(MIN_POLL_WAIT_SECS, MAX_POLL_WAIT_SECS)
}
