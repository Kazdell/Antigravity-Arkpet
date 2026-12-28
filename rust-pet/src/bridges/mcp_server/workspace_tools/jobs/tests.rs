use super::*;
use crate::bridges::mcp_server::workspace_tools::execute_workspace_tool;
use crate::core::assistant::AssistantStore;
use std::fs;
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
    assert_eq!(validate_job_env(&ok_args).unwrap().len(), 3);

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
        let err = validate_job_env(&bad_args).unwrap_err();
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
