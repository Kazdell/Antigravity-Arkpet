//! Wave M3 deterministic unit tests: protocol, telemetry, schema & edge-case hardening.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};

use serde_json::{json, Map, Value};

use crate::core::assistant::{new_id, AssistantStore};
use crate::core::desktop_control::DesktopController;

use super::super::code_mode::handle_jsonrpc_with_session;
use super::super::code_mode::resources::redact_command_preview;
use super::super::desktop_tools::observe::OverlayHiddenGuard;
use super::super::http_router::handle_post_mcp_body;
use super::super::http_transport::{
    classify_route, classify_route_for_method, merge_http_headers, validate_framing,
};
use super::super::tools::execute_leaf_tool_with_session;
use super::super::workspace_tools::git_tools::{push_secret_pathspecs, strip_prefix_normalized};
use super::super::workspace_tools::output_filter::truncate_utf8_for_json;
use super::super::workspace_tools::patch_tool::apply_unified_diff;
use super::super::{normalize_activity_status, McpState};

fn make_state(tag: &str) -> (Arc<McpState>, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("rust_pet_wave_m3_{tag}_{}", new_id("m3")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    let (tx, _rx) = mpsc::channel();
    let state = Arc::new(McpState::new_for_test(store, tx));
    (state, dir)
}

#[test]
fn test_m4_l1_16_jsonrpc_batch_always_rejected_400() {
    let (state, dir) = make_state("l1_16");
    let scopes = vec!["pet:read".to_string()];

    // M4-1.3: empty batch, invalid items, and notification-only batches are all rejected with 400 / -32600.
    for batch in [
        json!([]),
        json!([1, "bad"]),
        json!([{ "jsonrpc": "2.0", "method": "notifications/initialized" }]),
    ] {
        let (st, resp, _) = handle_post_mcp_body(&state, "", &batch, &scopes);
        assert_eq!(st, 400);
        assert_eq!(
            resp.as_ref()
                .and_then(|v| v.pointer("/error/code"))
                .and_then(|v| v.as_i64()),
            Some(-32600)
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m3_l1_18_multi_value_headers_and_duplicate_single_value_rejection() {
    // Reject duplicate single-value security headers.
    for hdr in ["Authorization", "Host", "Origin", "Mcp-Session-Id"] {
        let dup = vec![
            (hdr.to_string(), "val1".to_string()),
            (hdr.to_ascii_lowercase(), "val2".to_string()),
        ];
        assert!(
            validate_framing(&dup).is_err(),
            "duplicate {hdr} must be rejected"
        );
    }

    // Reject conflicting Content-Length and CL+TE.
    assert!(validate_framing(&[
        ("Content-Length".into(), "10".into()),
        ("Content-Length".into(), "20".into()),
    ])
    .is_err());
    assert!(validate_framing(&[
        ("Content-Length".into(), "10".into()),
        ("Transfer-Encoding".into(), "chunked".into()),
    ])
    .is_err());

    // Valid multi-value Cookie joins with `; `, other headers join with `, `.
    let raw = vec![
        ("Host".into(), "127.0.0.1:37918".into()),
        ("Cookie".into(), "a=1".into()),
        ("cookie".into(), "b=2".into()),
        ("Accept".into(), "application/json".into()),
        ("Accept".into(), "text/event-stream".into()),
        ("Content-Length".into(), "42".into()),
        ("Content-Length".into(), "42".into()),
    ];
    assert!(validate_framing(&raw).is_ok());
    let merged = merge_http_headers(raw);
    let get = |k: &str| {
        merged
            .iter()
            .find(|(hk, _)| hk.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(get("Cookie"), Some("a=1; b=2"));
    assert_eq!(get("Accept"), Some("application/json, text/event-stream"));
    assert_eq!(get("Content-Length"), Some("42"));
}

#[test]
fn test_m3_l1_27_classify_route_root_by_method() {
    assert_eq!(classify_route("/"), "/health");
    assert_eq!(classify_route_for_method("GET", "/"), "/health");
    assert_eq!(classify_route_for_method("POST", "/"), "/mcp");
    assert_eq!(classify_route_for_method("POST", "/mcp"), "/mcp");
}

#[test]
fn test_m3_l4_22_pre_execution_cancellation_and_l4_27_redaction() {
    let (state, dir) = make_state("l4_22");
    let scopes = vec!["pet:read".to_string()];

    // Pre-mark request ID as cancelled BEFORE tools/call runs.
    state.mark_request_cancelled("req-pre-cancel-1");
    let req = json!({
        "jsonrpc": "2.0",
        "id": "req-pre-cancel-1",
        "method": "tools/call",
        "params": { "name": "get_pet_status", "arguments": {} }
    });
    let resp = handle_jsonrpc_with_session(&state, &req, &scopes, "sess_cancel")
        .expect("jsonrpc response");
    assert_eq!(resp.pointer("/result/isError"), Some(&Value::Bool(true)));
    assert_eq!(
        resp.pointer("/result/structuredContent/code")
            .and_then(|v| v.as_str()),
        Some("CANCELLED")
    );

    // L4-27: redact_command_preview masks --password, Bearer, and URL user:pass@.
    let scheme = "https";
    let url_with_creds = format!("{scheme}://alice:p4ssw0rd@localhost/api");
    let cmd = format!(
        "curl -H 'Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.secret' --password superSecret123 {url_with_creds}"
    );
    let redacted = redact_command_preview(&cmd);
    assert!(!redacted.contains("eyJhbGciOiJIUzI1NiJ9.secret"));
    assert!(!redacted.contains("superSecret123"));
    assert!(!redacted.contains("p4ssw0rd"));
    assert!(redacted.contains(&format!("{scheme}://[REDACTED]@localhost/api")));
    assert!(redacted.contains("Bearer [REDACTED]"));
    assert!(redacted.contains("--password [REDACTED]"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m3_l3_24_mcp_batch_rate_limit_and_stop_cancellation() {
    let (state, dir) = make_state("l3_24");
    let scopes = vec!["pet:read".to_string()];

    // Cancelled via stop_flag before step execution.
    state.stop_flag.store(true, Ordering::Release);
    let mut args = Map::new();
    args.insert(
        "steps".into(),
        json!([
            { "tool": "get_pet_status" },
            { "tool": "get_pet_status" }
        ]),
    );
    let res = execute_leaf_tool_with_session(&state, "mcp_batch", &args, &scopes, "sess_b1");
    assert_eq!(res["ok"], json!(false));
    assert_eq!(res["cancelled"], json!(true));
    assert_eq!(res["executed"], json!(0));

    // Rate-limit: anonymous limit is 240/min; 3 batches of 64 = 192 ok, 4th batch (+64 = 256 > 240) must hit RATE_LIMITED.
    state.stop_flag.store(false, Ordering::Release);
    let many_steps: Vec<Value> = (0..64).map(|_| json!({ "tool": "get_pet_status" })).collect();
    let mut rate_args = Map::new();
    rate_args.insert("steps".into(), Value::Array(many_steps));
    for _ in 0..3 {
        let ok_res = execute_leaf_tool_with_session(&state, "mcp_batch", &rate_args, &scopes, "");
        assert_eq!(ok_res["ok"], json!(true));
    }
    let rate_res = execute_leaf_tool_with_session(&state, "mcp_batch", &rate_args, &scopes, "");
    assert_eq!(rate_res["ok"], json!(false));
    assert_eq!(rate_res["code"], json!("RATE_LIMITED"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m3_l5_20_git_secret_excludes_and_windows_strip_prefix() {
    let mut args = Vec::new();
    push_secret_pathspecs(&mut args, Some("src/main.rs"));
    assert_eq!(args[0], "--");
    assert_eq!(args[1], "src/main.rs");
    assert!(args.iter().any(|a| a.contains(".env")));
    assert!(args.iter().any(|a| a.contains(".pem")));

    #[cfg(windows)]
    {
        let rel = strip_prefix_normalized(
            Path::new(r"d:\DesktopPet\rust-pet\src\main.rs"),
            Path::new(r"D:\DesktopPet\rust-pet"),
        );
        assert_eq!(rel.as_deref(), Some("src/main.rs"));
    }
    #[cfg(not(windows))]
    {
        let rel = strip_prefix_normalized(Path::new("/repo/src/main.rs"), Path::new("/repo"));
        assert_eq!(rel.as_deref(), Some("src/main.rs"));
    }
}

#[test]
fn test_m3_l5_21_patch_tool_no_newline_delete_all_and_insert_empty() {
    // Delete all lines: @@ -1,2 +0,0 @@ -> completely empty string (no stray `\n`).
    let (deleted, h1) = apply_unified_diff(
        "alpha\nbeta\n",
        "@@ -1,2 +0,0 @@\n-alpha\n-beta\n",
    )
    .expect("delete all");
    assert_eq!(h1, 1);
    assert_eq!(deleted, "");

    // Insert into empty file with `\ No newline at end of file` -> not counted in hunk count, no trailing `\n`.
    let (inserted, h2) = apply_unified_diff(
        "",
        "@@ -0,0 +1,2 @@\n+first\n+second\n\\ No newline at end of file\n",
    )
    .expect("insert empty no newline");
    assert_eq!(h2, 1);
    assert_eq!(inserted, "first\nsecond");

    // Preserve CRLF on Windows.
    let (crlf_out, h3) = apply_unified_diff(
        "one\r\ntwo\r\n",
        "@@ -1,2 +1,2 @@\n one\n-two\n+TWO\n",
    )
    .expect("crlf");
    assert_eq!(h3, 1);
    assert_eq!(crlf_out, "one\r\nTWO\r\n");
}

#[test]
fn test_m3_l5_23_output_filter_utf8_vietnamese_json_safe() {
    let vn = "Tiếng Việt có dấu \"trích dẫn\" \\ đường dẫn — kiểm tra cắt biên UTF-8 an toàn";
    for cap in 1..=vn.len() {
        let (cut, _) = truncate_utf8_for_json(vn, cap);
        assert!(cut.len() <= cap);
        let encoded = serde_json::to_string(&cut).expect("must serialize valid JSON string");
        let decoded: String = serde_json::from_str(&encoded).expect("must round-trip JSON");
        assert_eq!(decoded, cut);
    }
}

#[test]
fn test_m3_overlay_hidden_guard_refcount_and_approval_required_verdict() {
    use crate::core::desktop_control::{
        ApprovalPrompter, ControlConfig, OverlayShape, OverlaySink, Win32Backend,
    };
    use crate::platform::desktop_ctl::CaptureRect;
    use super::super::desktop_tools::observe::overlay_hide_refcount;

    struct NoOverlay;
    impl OverlaySink for NoOverlay {
        fn show(&self, _: CaptureRect, _: &[OverlayShape], _: u64) {}
        fn clear(&self) {}
        fn set_hidden_for_capture(&self, _: bool) {}
    }
    struct NoPrompt;
    impl ApprovalPrompter for NoPrompt {
        fn request_approval(&self, _: &str, _: &str, _: &str, _: &std::sync::atomic::AtomicBool) -> Result<(), String> {
            Err("APPROVAL_PENDING".into())
        }
    }

    let ctrl = DesktopController::new(
        Box::new(Win32Backend::default()),
        Arc::new(NoOverlay),
        Arc::new(NoPrompt),
        ControlConfig::default(),
    );
    let base_ref = overlay_hide_refcount();
    assert_eq!(ctrl.overlay_hide_depth(), 0);
    {
        let _g1 = OverlayHiddenGuard::new(&ctrl);
        assert_eq!(overlay_hide_refcount(), base_ref + 1);
        assert_eq!(ctrl.overlay_hide_depth(), 1);
        {
            let _g2 = OverlayHiddenGuard::new(&ctrl);
            assert_eq!(overlay_hide_refcount(), base_ref + 2);
            assert_eq!(ctrl.overlay_hide_depth(), 1);
        }
        // Still hidden while outer guard is alive.
        assert_eq!(overlay_hide_refcount(), base_ref + 1);
        assert_eq!(ctrl.overlay_hide_depth(), 1);
    }
    // Restored only after last guard drops.
    assert_eq!(overlay_hide_refcount(), base_ref);
    assert_eq!(ctrl.overlay_hide_depth(), 0);

    // Verdict `approval_required` preserved cleanly.
    assert_eq!(normalize_activity_status("approval_required"), "approval_required");
}

#[test]
fn test_m3_sleep_resume_clock_jump_and_public_probe_invalidation() {
    use super::super::tunnels::keep_warm::detect_sleep_resume_jump;
    use super::super::McpServerHandle;

    assert!(!detect_sleep_resume_jump(0, 1000, 30));
    assert!(!detect_sleep_resume_jump(1000, 1005, 30));
    assert!(!detect_sleep_resume_jump(1000, 1029, 30));
    assert!(detect_sleep_resume_jump(1000, 1030, 30));
    assert!(detect_sleep_resume_jump(1000, 1300, 30)); // 5-minute sleep

    let dir = std::env::temp_dir().join(format!("rust_pet_resume_{}", new_id("rs")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    let (tx, _rx) = mpsc::channel();
    let handle = McpServerHandle::start_with_enabled(store, dir.clone(), tx, json!({}), false);
    handle.state.running.store(true, Ordering::Release);
    handle.state.last_public_probe_ok.store(true, Ordering::Release);
    handle.state.consecutive_public_fails.store(3, Ordering::Release);
    let gen_before = handle.state.fast_probe_gen.load(Ordering::Acquire);

    handle.on_system_resume();

    assert!(!handle.state.last_public_probe_ok.load(Ordering::Acquire));
    assert_eq!(handle.state.consecutive_public_fails.load(Ordering::Acquire), 0);
    assert!(handle.state.fast_probe_gen.load(Ordering::Acquire) > gen_before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m3_keep_alive_midchain_hardening_and_status_seq_throttle() {
    use super::super::http_transport::{
        DEFAULT_WRITE_TIMEOUT, KEEP_ALIVE_IDLE_TIMEOUT, KEEP_ALIVE_MAX_REQUESTS,
    };
    use super::super::should_bump_log_seq;

    const {
        assert!(KEEP_ALIVE_MAX_REQUESTS >= 512);
        assert!(KEEP_ALIVE_IDLE_TIMEOUT.as_secs() >= 120);
        assert!(DEFAULT_WRITE_TIMEOUT.as_secs() >= 30);
    }

    // Pure throttle predicate
    assert!(should_bump_log_seq(0, 0, 250));
    assert!(!should_bump_log_seq(100, 200, 250));
    assert!(!should_bump_log_seq(100, 349, 250));
    assert!(should_bump_log_seq(100, 350, 250));

    // Burst of 50 access logs within < 250ms bumps status_seq at most once (prevents Studio repaint storm)
    let (state, dir) = make_state("seq_throttle");
    let seq_before = state.status_seq.load(Ordering::Relaxed);
    for i in 0..50 {
        state.record_access_log_with_ms("POST", &format!("/mcp?i={i}"), 200, Some(1));
    }
    let seq_after = state.status_seq.load(Ordering::Relaxed);
    assert!(
        seq_after.saturating_sub(seq_before) <= 2,
        "Expected throttled status_seq bump, got delta={}",
        seq_after.saturating_sub(seq_before)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_sprint1_3_rpc_latency_ring_sse_exclusion_and_tool_activity_serde() {
    use super::super::http_transport::classify_mcp_latency_bucket;
    use super::super::{ToolActivityEntry, MAX_RPC_LATENCY_SAMPLES};

    assert_eq!(classify_mcp_latency_bucket("POST", "/mcp"), Some("rpc_post"));
    assert_eq!(classify_mcp_latency_bucket("POST", "/"), Some("rpc_post"));
    assert_eq!(classify_mcp_latency_bucket("GET", "/mcp"), Some("sse_stream"));
    assert_eq!(classify_mcp_latency_bucket("GET", "/health"), None);

    let (state, dir) = make_state("rpc_lat");
    for i in 1..=20u64 {
        state.record_rpc_latency_ms(i * 10);
    }
    let samples = state.recent_rpc_latencies_ms();
    assert_eq!(samples.len(), MAX_RPC_LATENCY_SAMPLES);
    assert_eq!(samples.first().copied(), Some(90));
    assert_eq!(samples.last().copied(), Some(200));

    // Backward-compat ToolActivityEntry deserialization without durationMs
    let legacy: ToolActivityEntry =
        serde_json::from_str(r#"{"ts":"12:00","tool":"mcp_execute","target":"ok","verdict":"ok","status":"ok"}"#)
            .expect("legacy ToolActivityEntry");
    assert_eq!(legacy.duration_ms, 0);
    assert_eq!(legacy.tool, "mcp_execute");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_sprint3_2_wait_for_ui_element_fail_fast_on_invalid_hwnd() {
    use crate::core::desktop_control::compound::{wait_for_ui_element, UiSelector};
    use crate::core::desktop_control::{ApprovalPrompter, ControlConfig, OverlayShape, OverlaySink, Win32Backend};
    use crate::platform::desktop_ctl::CaptureRect;

    struct NoOverlay;
    impl OverlaySink for NoOverlay {
        fn show(&self, _: CaptureRect, _: &[OverlayShape], _: u64) {}
        fn clear(&self) {}
        fn set_hidden_for_capture(&self, _: bool) {}
    }
    struct NoPrompt;
    impl ApprovalPrompter for NoPrompt {
        fn request_approval(&self, _: &str, _: &str, _: &str, _: &std::sync::atomic::AtomicBool) -> Result<(), String> {
            Ok(())
        }
    }

    let ctrl = DesktopController::new(
        Box::new(Win32Backend::default()),
        Arc::new(NoOverlay),
        Arc::new(NoPrompt),
        ControlConfig::default(),
    );
    let res = wait_for_ui_element(
        &ctrl,
        0,
        CaptureRect::new(0, 0, 1920, 1080),
        &UiSelector::default(),
        5_000,
        None,
        None,
    );
    assert!(!res.found);
    assert_eq!(res.aborted_reason.as_deref(), Some("target_missing"));
    assert!(res.elapsed_ms < 1_000);
}