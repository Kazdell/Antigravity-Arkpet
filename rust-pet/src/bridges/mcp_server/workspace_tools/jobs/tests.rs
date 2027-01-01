use super::*;
use crate::bridges::mcp_server::workspace_tools::execute_workspace_tool;
use crate::bridges::mcp_server::McpState;
use crate::core::assistant::AssistantStore;
use serde_json::Map;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc;

#[test]
fn clamp_poll_wait_secs_enforces_w9_7_bounds() {
    assert_eq!(clamp_poll_wait_secs(None), 12);
    assert_eq!(clamp_poll_wait_secs(Some(0)), 1);
    assert_eq!(clamp_poll_wait_secs(Some(1)), 1);
    assert_eq!(clamp_poll_wait_secs(Some(15)), 15);
    assert_eq!(clamp_poll_wait_secs(Some(20)), 20);
    assert_eq!(clamp_poll_wait_secs(Some(25)), 20);
}

fn setup_job_test() -> (PathBuf, PathBuf, McpState) {
    let base = std::env::temp_dir().join(format!("rust_pet_job_test_{}", new_id("j")));
    let (data_dir, ws_dir) = (base.join("data"), base.join("project"));
    let _ = fs::create_dir_all(&data_dir);
    let _ = fs::create_dir_all(&ws_dir);
    let store = Arc::new(AssistantStore::load(&data_dir));
    let ws = store
        .create_workspace("JobTest", Some(&ws_dir.to_string_lossy()))
        .unwrap();
    let _ = store.update_workspace_flags(&ws.id, Some(true), Some(true));
    let (tx, _rx) = mpsc::channel();
    (base, ws_dir, McpState::new_for_test(store, tx))
}

#[test]
fn test_jobs_env_whitelist_blocks_dangerous_vars() {
    let mut ok_args = Map::new();
    ok_args.insert(
        "env".into(),
        json!({ "RUST_LOG": "debug", "NO_COLOR": "1", "CARGO_TERM_COLOR": "never" }),
    );
    assert_eq!(validate_job_env(&ok_args, &[]).unwrap().len(), 3);

    for bad in [
        "PATH",
        "RUSTC_WRAPPER",
        "NODE_OPTIONS",
        "PSModulePath",
        "COMSPEC",
        "COR_PROFILER",
        "ARBITRARY_VAR",
    ] {
        let mut bad_args = Map::new();
        bad_args.insert("env".into(), json!({ bad: "evil" }));
        let err = validate_job_env(&bad_args, &[]).unwrap_err();
        assert_eq!(err.1, "denied");
        assert!(
            err.0.contains("ACCESS_DENIED"),
            "expected ACCESS_DENIED for {bad}, got: {}",
            err.0
        );
    }
}

#[test]
fn test_jobs_start_poll_cursor_delta_and_list() {
    let (base, _ws_dir, state) = setup_job_test();
    let mut start_args = Map::new();
    start_args.insert(
        "command".into(),
        json!("Write-Output 'alpha'; Start-Sleep -Milliseconds 300; Write-Output 'beta'"),
    );
    start_args.insert("env".into(), json!({ "NO_COLOR": "1" }));
    let started = execute_workspace_tool(&state, "ws_job_start", &start_args);
    assert_eq!(started["ok"], true, "start failed: {started}");
    let job_id = started["jobId"].as_str().unwrap().to_string();
    assert_eq!(started["status"], "running");

    let mut poll_args = Map::new();
    poll_args.insert("job_id".into(), json!(job_id));
    poll_args.insert("wait_secs".into(), json!(10));
    let mut cursor = 0u64;
    let mut combined_out = String::new();
    let mut final_polled = json!({});
    for _ in 0..8 {
        poll_args.insert("cursor".into(), json!(cursor));
        let p = execute_workspace_tool(&state, "ws_job_poll", &poll_args);
        assert_eq!(p["ok"], true, "poll failed: {p}");
        combined_out.push_str(p["stdoutDelta"].as_str().unwrap_or(""));
        cursor = p["nextCursor"].as_u64().unwrap_or(cursor);
        let st = p["status"].as_str().unwrap_or("").to_string();
        final_polled = p;
        if st == "exited" {
            break;
        }
    }
    assert_eq!(final_polled["status"], "exited", "final: {final_polled}");
    assert_eq!(final_polled["exitCode"], 0);
    assert!(combined_out.contains("alpha") && combined_out.contains("beta"), "got: {combined_out}");
    let next_cursor = cursor;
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
        assert!(
            exe.is_empty(),
            "nested grandchild PID {cpid} must be terminated, still found: {exe}"
        );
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

fn insert_synthetic_job_with_session(
    mgr: &JobManager,
    id: &str,
    session_id: &str,
    cmd: &str,
) -> Arc<JobEntry> {
    let entry = JobEntry::new_now(
        id.to_string(),
        session_id.to_string(),
        cmd.to_string(),
        ".".to_string(),
        0,
        #[cfg(windows)]
        None,
        DEFAULT_IDLE_TIMEOUT_SECS,
        #[cfg(windows)]
        None,
    );
    mgr.jobs
        .lock()
        .unwrap()
        .insert(id.to_string(), Arc::clone(&entry));
    entry
}

fn insert_synthetic_job(mgr: &JobManager, id: &str, cmd: &str) -> Arc<JobEntry> {
    insert_synthetic_job_with_session(mgr, id, "", cmd)
}



#[test]
fn test_active_jobs_snapshot_excludes_terminal_jobs_while_list_retains_history() {
    let mgr = JobManager::new();
    let _running = insert_synthetic_job(&mgr, "job_running", "cargo test");
    let exited = insert_synthetic_job(&mgr, "job_exited", "cargo check");
    let failed = insert_synthetic_job(&mgr, "job_failed", "cargo clippy");
    let cancelled = insert_synthetic_job(&mgr, "job_cancelled", "cargo build");
    let idle = insert_synthetic_job(&mgr, "job_idle", "cargo doc");

    exited.mark_terminal_if_running(JobStatus::Exited, Some(0), true);
    failed.mark_terminal_if_running(JobStatus::Failed, Some(1), true);
    assert!(cancelled.mark_cancelled());
    cancelled.mark_reaped();
    idle.mark_terminal_if_running(JobStatus::AutoKilledIdle, None, true);

    let active = mgr.active_jobs_snapshot();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].job_id, "job_running");
    assert_eq!(active[0].status, "running");

    let listed = mgr.list_jobs();
    assert_eq!(listed["ok"], true);
    assert_eq!(listed["count"], 5);
}

#[test]
fn test_cancel_job_marks_cancelled_immediately_and_wakes_poll() {
    let mgr = Arc::new(JobManager::new());
    let entry = insert_synthetic_job(&mgr, "job_wake", "cargo clippy --all-targets");

    let watcher_entry = Arc::clone(&entry);
    let watcher_jh = std::thread::spawn(move || {
        watcher_entry.wait_until_cancelled_then_reap();
    });

    let barrier = Arc::new(std::sync::Barrier::new(2));
    let mgr_poll = Arc::clone(&mgr);
    let bar_poll = Arc::clone(&barrier);
    let poll_jh = std::thread::spawn(move || {
        bar_poll.wait();
        mgr_poll.poll_job("job_wake", None, 10, Some(0), 50, 4096)
    });

    barrier.wait();
    while mgr.active_polls.load(Ordering::Acquire) == 0 {
        std::thread::yield_now();
    }

    let cancelled = mgr.cancel_job("job_wake").unwrap();
    assert_eq!(cancelled["ok"], true);
    assert_eq!(cancelled["status"], "cancelled");
    assert_eq!(cancelled["wasRunning"], true);
    assert!(mgr.active_jobs_snapshot().is_empty());

    let poll_res = poll_jh.join().unwrap().unwrap();
    assert_eq!(poll_res["ok"], true);
    assert_eq!(poll_res["status"], "cancelled");
    watcher_jh.join().unwrap();
}

#[test]
fn test_request_cancel_job_removes_from_active_snapshot_immediately() {
    let mgr = Arc::new(JobManager::new());
    let entry = insert_synthetic_job(&mgr, "job_ui", "cargo clippy");
    entry.mark_reaped();

    assert_eq!(mgr.active_jobs_snapshot().len(), 1);
    assert!(mgr.request_cancel_job("job_ui"));
    assert!(mgr.active_jobs_snapshot().is_empty());
    assert!(!mgr.request_cancel_job("job_ui"));
    assert!(!mgr.request_cancel_job("job_missing"));

    let listed = mgr.list_jobs();
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["jobs"][0]["status"], "cancelled");
}

#[test]
fn test_14p5_b5_b6_i2_i4_session_ownership_target_dir_and_cancelling_state() {
    let (base, ws_dir, state) = setup_job_test();
    let entry = insert_synthetic_job_with_session(&state.job_manager, "job_s1", "sess_a", "echo hi");

    // B5: session B cannot poll or cancel session A's job (returns NOT_FOUND).
    let mut poll_b = Map::new();
    poll_b.insert("job_id".into(), json!("job_s1"));
    poll_b.insert("_sessionId".into(), json!("sess_b"));
    poll_b.insert("wait_secs".into(), json!(1));
    let r_poll = execute_workspace_tool(&state, "ws_job_poll", &poll_b);
    assert_eq!(r_poll["ok"], false);
    assert_eq!(r_poll["code"], "NOT_FOUND");

    let mut cancel_b = Map::new();
    cancel_b.insert("job_id".into(), json!("job_s1"));
    cancel_b.insert("_sessionId".into(), json!("sess_b"));
    let r_cancel = execute_workspace_tool(&state, "ws_job_cancel", &cancel_b);
    assert_eq!(r_cancel["ok"], false);
    assert_eq!(r_cancel["code"], "NOT_FOUND");

    // I2: mark_cancelled on un-reaped job transitions to Cancelling (not Cancelled) until reaped.
    assert!(entry.mark_cancelled());
    assert_eq!(entry.status(), JobStatus::Cancelling);
    entry.mark_reaped();
    assert_eq!(entry.status(), JobStatus::Cancelled);

    // B6: CARGO_TARGET_DIR blocks UNC, traversal, and paths outside workspace root; allows inside root.
    let roots = vec![ws_dir.clone()];
    for evil in [r"\\attacker\share", "//attacker/share", r"C:\Windows\Temp", r"..\escape"] {
        let mut args = Map::new();
        args.insert("env".into(), json!({ "CARGO_TARGET_DIR": evil }));
        let err = validate_job_env(&args, &roots).unwrap_err();
        assert_eq!(err.1, "denied", "expected denied for {evil}");
    }
    let mut ok_td = Map::new();
    ok_td.insert("env".into(), json!({ "CARGO_TARGET_DIR": "target-local" }));
    assert!(validate_job_env(&ok_td, &roots).is_ok());

    // I4: MAX_JOBS_PER_SESSION returns BUSY_RETRY before touching global ws_cmd_inflight.
    for i in 0..MAX_JOBS_PER_SESSION {
        insert_synthetic_job_with_session(&state.job_manager, &format!("job_cap_{i}"), "sess_full", "echo");
    }
    let mut start_args = Map::new();
    start_args.insert("command".into(), json!("echo hi"));
    start_args.insert("_sessionId".into(), json!("sess_full"));
    let busy = execute_workspace_tool(&state, "ws_job_start", &start_args);
    assert_eq!(busy["ok"], false);
    assert_eq!(busy["code"], "BUSY_RETRY");
    assert!(busy["retry_after_ms"].as_u64().unwrap_or(0) > 0);
    assert_eq!(state.ws_cmd_inflight.load(Ordering::Acquire), 0);

    // I1: push_output wakes poll_wait immediately when output_len > cursor.
    let entry2 = insert_synthetic_job_with_session(&state.job_manager, "job_out", "sess_a", "echo");
    entry2.push_output(false, b"hello\n");
    let polled = state.job_manager.poll_job("job_out", Some("sess_a"), 10, Some(0), 50, 4096).unwrap();
    assert_eq!(polled["stdoutDelta"], "hello\n");

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_ws_job_poll_busy_retry_and_not_found_verdicts() {
    let (base, _ws_dir, state) = setup_job_test();
    let mut nf_args = Map::new();
    nf_args.insert("job_id".into(), json!("job_missing_5c"));
    nf_args.insert("_sessionId".into(), json!("sess_5c"));
    let (nf_val, _tgt, nf_verdict) = super::tool_ws_job_poll(&state, &nf_args);
    assert_eq!(nf_val["ok"], false);
    assert_eq!(nf_val["code"], "NOT_FOUND");
    assert_eq!(nf_verdict, "not_found");

    state.job_manager.active_polls.store(MAX_CONCURRENT_POLLS, Ordering::Release);
    let _e = insert_synthetic_job_with_session(&state.job_manager, "job_busy_5c", "sess_5c", "echo hi");
    let mut busy_args = Map::new();
    busy_args.insert("job_id".into(), json!("job_busy_5c"));
    busy_args.insert("_sessionId".into(), json!("sess_5c"));
    let (busy_val, _tgt2, busy_verdict) = super::tool_ws_job_poll(&state, &busy_args);
    state.job_manager.active_polls.store(0, Ordering::Release);
    assert_eq!(busy_val["ok"], false);
    assert_eq!(busy_val["code"], "BUSY_RETRY");
    assert_eq!(busy_verdict, "busy_retry");
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_l4_26_poll_and_list_jobs_strict_session_isolation_preserved() {
    let (base, _ws_dir, state) = setup_job_test();
    let _e = insert_synthetic_job_with_session(&state.job_manager, "job_l4_a", "sess_owner_a", "echo a");
    let err = state.job_manager.poll_job("job_l4_a", Some("sess_other_b"), 1, Some(0), 20, 1024).unwrap_err();
    assert!(err.starts_with("NOT_FOUND:"));
    let listed_b = state.job_manager.list_jobs_for_session("sess_other_b");
    assert_eq!(listed_b["count"], 0);
    let listed_a = state.job_manager.list_jobs_for_session("sess_owner_a");
    assert_eq!(listed_a["count"], 1);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_job_history_retains_up_to_64_finished_jobs() {
    let mgr = JobManager::new();
    for i in 0..64 {
        let e = insert_synthetic_job(&mgr, &format!("job_hist_{i}"), "echo ok");
        e.mark_terminal_if_running(JobStatus::Exited, Some(0), true);
    }
    let listed = mgr.list_jobs();
    assert_eq!(listed["count"], 64);
}
