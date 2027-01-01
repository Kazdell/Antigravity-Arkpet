//! Background Async Job Runner (`ws_job_start`, `ws_job_poll`, `ws_job_cancel`, `ws_job_list`).
//!
//! - Uses `crate::platform::sys::attach_child_kill_on_close` (Windows Job Object) for zero-orphan teardown.
//! - Shares the 12-process concurrency budget (`state.ws_cmd_inflight`) with `ws_run_command`.
//! - Enforces `MAX_CONCURRENT_POLLS = 12` so long-polls never starve the 48-worker MCP thread pool.
//! - Uses a 256 KB ring buffer per job with a monotonic `offset_bytes` cursor for delta polling.

mod process;
mod ring;
mod state;
mod tools;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::core::assistant::new_id;

use super::output_filter::{filter_pipe_buffer, BoundedPipe, OutputFilterOptions};
use super::{build_shell_command, try_acquire_ws_slot};
#[cfg(windows)]
use process::query_pid_creation_time;
use process::{join_thread_bounded, wait_child_bounded};
#[cfg(test)]
use ring::JobOutputRing;
use state::{JobEntry, JobStatus};
pub(super) use tools::{
    tool_ws_job_cancel, tool_ws_job_list, tool_ws_job_poll, tool_ws_job_start,
};
#[cfg(test)]
use tools::{clamp_poll_wait_secs, validate_job_env};

pub(super) const MAX_CONCURRENT_POLLS: usize = 12;
pub(super) const MAX_JOBS_PER_SESSION: usize = 4;
pub(super) const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 180;
const ADAPTIVE_POLL_THRESHOLD: usize = 6;
const ADAPTIVE_POLL_CAP_SECS: u64 = 3;
pub(super) const JOB_RING_BYTES: usize = 256 * 1024;
const JOB_HISTORY_TTL: Duration = Duration::from_secs(15 * 60);
const MAX_JOB_HISTORY: usize = 64;
const MIN_POLL_WAIT_SECS: u64 = 1;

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
            let Some(fin) = entry.terminal_finished_at() else { continue; };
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

    /// Checks per-session active job quota BEFORE acquiring the global concurrency slot (14P5-I4).
    pub(super) fn check_session_capacity(&self, session_id: Option<&str>) -> Result<(), String> {
        self.prune_expired();
        let Some(sid) = session_id.filter(|s| !s.is_empty()) else {
            return Ok(());
        };
        let entries: Vec<Arc<JobEntry>> = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        let active_for_session = entries
            .iter()
            .filter(|e| e.session_id == sid && e.is_running())
            .count();
        if active_for_session >= MAX_JOBS_PER_SESSION {
            return Err(format!(
                "BUSY_RETRY: max {} active background jobs per session reached; cancel or wait for an existing job",
                MAX_JOBS_PER_SESSION
            ));
        }
        Ok(())
    }

    /// Cancels all running background jobs and terminates their entire Windows Job Object trees.
    pub(crate) fn cancel_all(&self) {
        let entries: Vec<Arc<JobEntry>> = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        let mut cancelled = Vec::new();
        for entry in entries {
            if !entry.is_reaped() {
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
            if entry.session_id == sid && entry.is_running() {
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
        self.check_session_capacity(session_id.as_deref())?;

        let mut command = build_shell_command(cmd_str, exec_cwd);
        for (k, v) in extra_env { command.env(k, v); }

        let mut child = command.spawn().map_err(|e| format!("Failed to spawn background job: {}", e))?;
        let pid = child.id();
        #[cfg(windows)]
        let creation_time = query_pid_creation_time(pid);

        #[cfg(windows)]
        let job_guard = crate::platform::sys::attach_child_kill_on_close(&child);
        #[cfg(windows)]
        if job_guard.is_none() {
            crate::core::record_diagnostic("ws_job", "JobObject attach failed for background job");
        }

        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let job_id = new_id("job");
        let sid_owned = session_id.unwrap_or_default();
        let sid_trimmed = sid_owned.trim().to_string();
        let entry = JobEntry::new_now(
            job_id.clone(),
            sid_owned,
            cmd_str.to_string(),
            display_cwd.to_string(),
            pid,
            #[cfg(windows)]
            creation_time,
            idle_timeout_secs,
            #[cfg(windows)]
            job_guard,
        );
        // L5-09: Re-verify per-session capacity and insert atomically under the same lock.
        {
            let mut map = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
            if !sid_trimmed.is_empty() {
                let active_for_session = map.values().filter(|e| e.is_running_in_session(&sid_trimmed)).count();
                if active_for_session >= MAX_JOBS_PER_SESSION {
                    entry.terminate_process_tree();
                    let _ = child.kill();
                    let _ = wait_child_bounded(&mut child, Duration::from_millis(250));
                    entry.drop_job_guard();
                    drop(slot_guard);
                    return Err(format!(
                        "BUSY_RETRY: max {} active background jobs per session reached; cancel or wait for an existing job",
                        MAX_JOBS_PER_SESSION
                    ));
                }
            }
            map.insert(job_id.clone(), Arc::clone(&entry));
        }

        let spawn_reader = |stream: Option<Box<dyn Read + Send>>, is_stderr: bool, e: Arc<JobEntry>| {
            stream.map(|mut r| {
                std::thread::spawn(move || {
                    let mut tmp = [0u8; 4096];
                    while let Ok(n) = r.read(&mut tmp) {
                        if n == 0 { break; }
                        e.push_output(is_stderr, &tmp[..n]);
                    }
                })
            })
        };

        let out_jh = spawn_reader(stdout.map(|s| Box::new(s) as Box<dyn Read + Send>), false, Arc::clone(&entry));
        let err_jh = spawn_reader(stderr.map(|s| Box::new(s) as Box<dyn Read + Send>), true, Arc::clone(&entry));

        // L5-06: Clean up child, slot_guard, and map entry if watcher thread spawn fails.
        let watcher_entry = Arc::clone(&entry);
        let child_slot = std::sync::Arc::new(Mutex::new(Some((child, slot_guard))));
        let child_for_watcher = Arc::clone(&child_slot);
        let spawn_res = std::thread::Builder::new().name(format!("WsJobWatch-{}", job_id)).spawn(move || {
            let Some((mut child, slot_guard)) = child_for_watcher.lock().unwrap_or_else(|e| e.into_inner()).take() else {
                return;
            };
            let exit_status = loop {
                match child.try_wait() {
                    Ok(Some(st)) => break Some(st),
                    Ok(None) => {
                        if watcher_entry.cancel_requested.load(Ordering::Acquire) {
                            watcher_entry.terminate_process_tree();
                            let _ = child.kill();
                            break wait_child_bounded(&mut child, Duration::from_millis(500));
                        }
                        let (idle_out, idle_poll) = watcher_entry.idle_durations_secs();
                        if should_auto_kill_idle(watcher_entry.idle_timeout_secs, idle_out, idle_poll) {
                            watcher_entry.mark_terminal_if_running(JobStatus::AutoKilledIdle, None, false);
                            watcher_entry.terminate_process_tree();
                            let _ = child.kill();
                            break wait_child_bounded(&mut child, Duration::from_millis(500));
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => break None,
                }
            };
            let was_cancelled = watcher_entry.cancel_requested.load(Ordering::Acquire);
            if !was_cancelled {
                if let Some(jh) = out_jh {
                    if !join_thread_bounded(jh, Duration::from_millis(500)) {
                        watcher_entry.drop_job_guard();
                    }
                }
                if let Some(jh) = err_jh {
                    let _ = join_thread_bounded(jh, Duration::from_millis(250));
                }
            }
            watcher_entry.drop_job_guard();
            watcher_entry.finalize_and_notify(exit_status.and_then(|s| s.code()), slot_guard);
        });
        if let Err(e) = spawn_res {
            entry.terminate_process_tree();
            if let Some((mut child, slot_guard)) = child_slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = child.kill();
                let _ = wait_child_bounded(&mut child, Duration::from_millis(250));
                drop(slot_guard);
            }
            entry.drop_job_guard();
            self.jobs.lock().unwrap_or_else(|e| e.into_inner()).remove(&job_id);
            return Err(format!("Failed to spawn background job watcher thread: {e}"));
        }

        Ok(json!({ "ok": true, "jobId": job_id, "pid": pid, "cwd": display_cwd, "status": JobStatus::Running.as_str() }))
    }

    /// M20: Adopt an already-running command from `ws_run_command(auto_background: true)`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn adopt_running_job(
        &self,
        cmd_str: &str,
        display_cwd: &str,
        session_id: Option<String>,
        started_at: Instant,
        child: std::process::Child,
        #[cfg(windows)] job_guard: Option<crate::platform::sys::ChildJobGuard>,
        out_pipe: Option<BoundedPipe>,
        err_pipe: Option<BoundedPipe>,
        slot_guard: super::OwnedWsInflightGuard,
        filter_opts: &OutputFilterOptions,
    ) -> Value {
        self.prune_expired();
        let pid = child.id();
        #[cfg(windows)]
        let creation_time = query_pid_creation_time(pid);
        let job_id = new_id("job");

        let snap_pipe = |p: &Option<BoundedPipe>| -> String {
            let Some((_, buf)) = p else { return String::new(); };
            let cloned = buf.lock().unwrap_or_else(|e| e.into_inner()).clone();
            filter_pipe_buffer(cloned, filter_opts).0
        };
        let initial_stdout = snap_pipe(&out_pipe);
        let initial_stderr = snap_pipe(&err_pipe);

        // L5-08: Preserve real session_id and enforce idle auto-kill on adopted jobs.
        let entry = JobEntry::new(
            job_id.clone(),
            session_id.unwrap_or_default(),
            cmd_str.to_string(),
            display_cwd.to_string(),
            pid,
            #[cfg(windows)]
            creation_time,
            DEFAULT_IDLE_TIMEOUT_SECS,
            started_at,
            #[cfg(windows)]
            job_guard,
        );
        self.jobs.lock().unwrap_or_else(|e| e.into_inner()).insert(job_id.clone(), Arc::clone(&entry));

        let watcher_entry = Arc::clone(&entry);
        let opts_clone = filter_opts.clone();
        let child_slot = std::sync::Arc::new(Mutex::new(Some((child, slot_guard))));
        let child_for_watcher = Arc::clone(&child_slot);
        let spawn_res = std::thread::Builder::new().name(format!("WsJobWatch-{}", job_id)).spawn(move || {
            let Some((mut child, slot_guard)) = child_for_watcher.lock().unwrap_or_else(|e| e.into_inner()).take() else {
                return;
            };
            let exit_status = loop {
                match child.try_wait() {
                    Ok(Some(st)) => break Some(st),
                    Ok(None) => {
                        if watcher_entry.cancel_requested.load(Ordering::Acquire) {
                            watcher_entry.terminate_process_tree();
                            let _ = child.kill();
                            break wait_child_bounded(&mut child, Duration::from_millis(500));
                        }
                        let (idle_out, idle_poll) = watcher_entry.idle_durations_secs();
                        if should_auto_kill_idle(watcher_entry.idle_timeout_secs, idle_out, idle_poll) {
                            watcher_entry.mark_terminal_if_running(JobStatus::AutoKilledIdle, None, false);
                            watcher_entry.terminate_process_tree();
                            let _ = child.kill();
                            break wait_child_bounded(&mut child, Duration::from_millis(500));
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => break None,
                }
            };
            let was_cancelled = watcher_entry.cancel_requested.load(Ordering::Acquire);
            let drain_pipe = |pipe: Option<BoundedPipe>, is_stderr: bool, wait: Duration| {
                if let Some((jh, buf)) = pipe {
                    if !wait.is_zero() && !join_thread_bounded(jh, wait) {
                        watcher_entry.drop_job_guard();
                    }
                    let cloned = buf.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let (text, _) = filter_pipe_buffer(cloned, &opts_clone);
                    if !text.is_empty() {
                        watcher_entry.push_output(is_stderr, text.as_bytes());
                    }
                }
            };
            if was_cancelled {
                drain_pipe(out_pipe, false, Duration::ZERO);
                drain_pipe(err_pipe, true, Duration::ZERO);
            } else {
                drain_pipe(out_pipe, false, Duration::from_millis(500));
                drain_pipe(err_pipe, true, Duration::from_millis(250));
            }
            watcher_entry.drop_job_guard();
            watcher_entry.finalize_and_notify(exit_status.and_then(|s| s.code()), slot_guard);
        });
        if let Err(e) = spawn_res {
            entry.terminate_process_tree();
            if let Some((mut child, slot_guard)) = child_slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = child.kill();
                let _ = wait_child_bounded(&mut child, Duration::from_millis(250));
                drop(slot_guard);
            }
            entry.drop_job_guard();
            self.jobs.lock().unwrap_or_else(|e| e.into_inner()).remove(&job_id);
            return json!({
                "ok": false,
                "error": format!("Failed to spawn adopted job watcher thread: {e}"),
            });
        }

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

    pub(super) fn poll_job(
        &self,
        job_id: &str,
        caller_session_id: Option<&str>,
        wait_secs: u64,
        cursor: Option<u64>,
        tail_lines: usize,
        max_chars: usize,
    ) -> Result<Value, String> {
        let Some(_poll_slot) = try_acquire_ws_slot(&self.active_polls, MAX_CONCURRENT_POLLS) else {
            return Err(format!("BUSY_RETRY: max {} concurrent ws_job_poll calls active; retry shortly", MAX_CONCURRENT_POLLS));
        };
        self.prune_expired();
        let entry = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).get(job_id).cloned()
            .filter(|e| e.is_owned_by(caller_session_id))
            .ok_or_else(|| format!("NOT_FOUND: Job not found: {}", job_id))?;

        let active_now = self.active_polls.load(Ordering::Acquire);
        let eff_wait = adaptive_poll_wait_secs(wait_secs, active_now);
        Ok(entry.poll_wait(eff_wait, cursor, tail_lines, max_chars))
    }

    pub(super) fn cancel_job_for_session(
        &self,
        job_id: &str,
        caller_session_id: Option<&str>,
    ) -> Result<Value, String> {
        let entry = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(job_id)
            .cloned()
            .filter(|e| e.is_owned_by(caller_session_id))
            .ok_or_else(|| format!("NOT_FOUND: Job not found: {}", job_id))?;

        let was_running = entry.mark_cancelled();
        if was_running {
            entry.terminate_process_tree();
            entry.wait_reaped(Duration::from_secs(2));
        }
        Ok(entry.cancel_response_json(was_running))
    }

    #[cfg(test)]
    pub(crate) fn cancel_job(&self, job_id: &str) -> Result<Value, String> {
        self.cancel_job_for_session(job_id, None)
    }

    pub(crate) fn list_jobs(&self) -> Value {
        self.list_jobs_filtered(None)
    }

    /// M1 (`L4-26`): Filter `pet://jobs/active` strictly to the caller's `session_id`.
    pub(crate) fn list_jobs_for_session(&self, session_id: &str) -> Value {
        let sid = session_id.trim();
        if sid.is_empty() {
            return json!({ "ok": true, "count": 0, "jobs": [] });
        }
        self.list_jobs_filtered(Some(sid))
    }

    fn list_jobs_filtered(&self, session_filter: Option<&str>) -> Value {
        self.prune_expired();
        let entries: Vec<Arc<JobEntry>> = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        let mut items: Vec<(f64, Value)> = entries
            .into_iter()
            .filter(|entry| match session_filter {
                Some(sid) => entry.session_id == sid,
                None => true,
            })
            .map(|entry| entry.list_item())
            .collect();
        items.sort_by(|a, b| b.0.total_cmp(&a.0));
        let jobs: Vec<Value> = items.into_iter().map(|(_, v)| v).collect();
        json!({ "ok": true, "count": jobs.len(), "jobs": jobs })
    }

    #[allow(dead_code)]
    pub(crate) fn active_jobs_snapshot(&self) -> Vec<super::super::ActiveJobSnapshot> {
        self.prune_expired();
        let entries: Vec<Arc<JobEntry>> = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        let mut items: Vec<(f64, super::super::ActiveJobSnapshot)> = entries
            .into_iter()
            .filter_map(|entry| entry.active_snapshot())
            .collect();
        items.sort_by(|a, b| b.0.total_cmp(&a.0));
        items.into_iter().map(|(_, s)| s).collect()
    }

    pub(crate) fn request_cancel_job(self: &Arc<Self>, job_id: &str) -> bool {
        let entry = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(job_id)
            .cloned();
        let Some(entry) = entry else { return false; };
        if !entry.mark_cancelled() {
            return false;
        }
        let entry_bg = Arc::clone(&entry);
        let spawned = std::thread::Builder::new()
            .name("mcp-job-cancel".into())
            .spawn(move || {
                entry_bg.terminate_process_tree();
                entry_bg.wait_reaped(Duration::from_secs(2));
            });
        if spawned.is_err() {
            entry.terminate_process_tree();
        }
        true
    }
}
