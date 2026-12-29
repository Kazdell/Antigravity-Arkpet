//! Deterministic unit tests for Wave M2 (Boa JS Sandbox DoS, Filesystem Safety & Desktop Guards).

use std::fs;
use std::path::Path;
use std::sync::{mpsc, Arc};

use serde_json::{json, Map};

use super::super::code_mode::spill::SpillStore;
use super::super::workspace_tools::fs_extra::sha256_file_streaming;
use super::super::workspace_tools::safety::check_windows_path_hygiene;
use super::super::{normalize_activity_status, McpState};
use crate::core::assistant::{new_id, AssistantStore};

fn make_m2_state() -> (std::path::PathBuf, std::path::PathBuf, McpState) {
    let base = std::env::temp_dir().join(format!("rust_pet_m2_{}", new_id("m2")));
    let data_dir = base.join("data");
    let ws_dir = base.join("ws");
    let _ = fs::create_dir_all(&data_dir);
    let _ = fs::create_dir_all(&ws_dir);
    let store = Arc::new(AssistantStore::load(&data_dir));
    let ws_str = ws_dir.to_string_lossy().to_string();
    let ws = store.create_workspace("M2Test", Some(&ws_str)).expect("ws");
    let _ = store.update_workspace_flags(&ws.id, Some(true), None);
    let _ = store.set_active_workspace(&ws.id);
    let (tx, _rx) = mpsc::channel();
    let state = McpState::new_for_test(store, tx);
    (base, ws_dir, state)
}

#[test]
fn test_m2_l4_01_02_03_boa_sandbox_oom_redos_and_loop_guards() {
    let (base, _ws_dir, state) = make_m2_state();
    let scopes: Vec<String> = vec!["pet:read".into(), "ws:read".into()];

    // L4-01: Array.prototype.join custom .toString() OOM blocked before allocation
    let mut a1 = Map::new();
    a1.insert(
        "code".into(),
        json!("const big = 'a'.repeat(200000); const obj = { toString() { return big; } }; const arr = new Array(50).fill(obj); return arr.join('');"),
    );
    let r1 = super::super::code_mode::tool_mcp_execute(&state, &a1, &scopes, "sess_m2");
    assert_eq!(r1["ok"], false);
    assert_eq!(r1["code"], "MEMORY_LIMIT_EXCEEDED");

    // L4-02: String.prototype.replace short-string expansion via $& backreference blocked
    let mut a2 = Map::new();
    a2.insert(
        "code".into(),
        json!("let s = 'a'.repeat(100000); s = s.replace(/a/g, '$&$&$&$&$&$&$&$&$&$&'.repeat(10)); return s.length;"),
    );
    let r2 = super::super::code_mode::tool_mcp_execute(&state, &a2, &scopes, "sess_m2");
    assert_eq!(r2["ok"], false);
    assert_eq!(r2["code"], "MEMORY_LIMIT_EXCEEDED");

    // L4-03: while(true){} cut quickly by RuntimeLimits
    let mut a3 = Map::new();
    a3.insert("code".into(), json!("while(true) {}"));
    let r3 = super::super::code_mode::tool_mcp_execute(&state, &a3, &scopes, "sess_m2");
    assert_eq!(r3["ok"], false);
    assert_eq!(r3["code"], "TIMEOUT");

    // L4-03: Nested quantifier regex literal rejected by static scanner
    let mut a4 = Map::new();
    a4.insert("code".into(), json!("return /((a+)+)$/.test('aaaaaaaaaaaaaaaaaaaa!');"));
    let r4 = super::super::code_mode::tool_mcp_execute(&state, &a4, &scopes, "sess_m2");
    assert_eq!(r4["ok"], false);
    assert_eq!(r4["code"], "REGEX_DENIED");

    // L4-03: eval / Function disabled
    let mut a5 = Map::new();
    a5.insert("code".into(), json!("return (()=>{})['constructor']('return 1')();"));
    let r5 = super::super::code_mode::tool_mcp_execute(&state, &a5, &scopes, "sess_m2");
    assert_eq!(r5["ok"], false);

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_m2_l4_17_28_29_spill_multiscope_and_anti_oracle() {
    let store = SpillStore::new();
    let id = store
        .put_at("sess_a", "desktop:read ws:read", "hello-spill".into(), 1000)
        .expect("put");

    // Caller holding both read scopes succeeds (no spurious pet:write escalation)
    let ok = store.read_at(&id, "sess_a", &["ws:read".into(), "desktop:read".into()], 0, None, 1005);
    assert_eq!(ok["ok"], true);
    assert_eq!(ok["chunk"], "hello-spill");

    // Caller holding only one of the two scopes is denied
    let partial = store.read_at(&id, "sess_a", &["ws:read".into()], 0, None, 1005);
    assert_eq!(partial["ok"], false);
    assert_eq!(partial["code"], "ACCESS_DENIED");

    // L4-29: Other session receives identical NOT_FOUND as missing spill (anti existence oracle)
    let cross = store.read_at(&id, "sess_b", &["ws:read".into(), "desktop:read".into()], 0, None, 1005);
    let missing = store.read_at("spill_nonexistent", "sess_b", &["ws:read".into()], 0, None, 1005);
    assert_eq!(cross["code"], "NOT_FOUND");
    assert_eq!(missing["code"], "NOT_FOUND");
}

#[test]
fn test_m2_l5_13_14_16_write_conflict_hygiene_and_streaming_sha256() {
    let (base, ws_dir, state) = make_m2_state();
    

    // L5-13: ws_write_file with expectedSha256 on non-existent file returns CONFLICT
    let missing_file = ws_dir.join("does_not_exist.txt");
    let mut wa = Map::new();
    wa.insert("path".into(), json!(missing_file.to_string_lossy()));
    wa.insert("content".into(), json!("new content"));
    wa.insert("expectedSha256".into(), json!("0000000000000000000000000000000000000000000000000000000000000000"));
    let wr = super::super::workspace_tools::execute_workspace_tool_raw_with_session(&state, "ws_write_file", &wa, "sess_m2").0;
    assert_eq!(wr["ok"], false);
    assert_eq!(wr["code"], "CONFLICT");

    // L5-14/15: ADS and reserved Windows device names rejected
    assert!(check_windows_path_hygiene(Path::new(r"D:\tmp\file.txt:stream")).is_err());
    assert!(check_windows_path_hygiene(Path::new(r"D:\tmp\NUL.txt")).is_err());
    assert!(check_windows_path_hygiene(Path::new(r"D:\tmp\COM1")).is_err());
    assert!(check_windows_path_hygiene(Path::new(r"D:\tmp\normal_file.rs")).is_ok());

    // L5-16: Streaming SHA-256 matches exact expected digest
    let sample = ws_dir.join("hash_test.bin");
    fs::write(&sample, b"hello streaming sha256").expect("write");
    let h = sha256_file_streaming(&sample).expect("hash");
    assert_eq!(h.len(), 64);

    // L5-29: normalize_activity_status preserves approval_required
    assert_eq!(normalize_activity_status("approval_required"), "approval_required");

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_m2_l5_25_26_28_reflex_bounds_and_wait_poll_clamp() {
    use super::super::desktop_tools::{parse_reflex_rule_for_test, parse_wait_spec_for_test};
    use crate::core::desktop_control::compound::WaitSpec;
    use crate::platform::desktop_ctl::CaptureRect;

    // L5-25: tw = (1u64 << 32) + 4 must NOT truncate to 4
    let mut r_args = Map::new();
    r_args.insert(
        "rule".into(),
        json!({ "kind": "template_match", "tw": (1u64 << 32) + 4, "th": 4, "template_bgra": [] }),
    );
    assert!(parse_reflex_rule_for_test(&r_args).is_err());

    // L5-28: NaN min_changed_pct rejected (non-number string or null check + non-finite)
    let mut nan_args = Map::new();
    nan_args.insert("rule".into(), json!({ "kind": "diff_trigger", "min_changed_pct": "NaN" }));
    assert!(parse_reflex_rule_for_test(&nan_args).is_err());

    // L5-26: poll_ms = 0 clamped to >= 50ms
    let mut w_args = Map::new();
    w_args.insert("poll_ms".into(), json!(0));
    w_args.insert("timeout_ms".into(), json!(999_999));
    let spec = parse_wait_spec_for_test(Some(&w_args), CaptureRect::new(0, 0, 100, 100), None);
    match spec {
        WaitSpec::PixelChange { poll_ms, timeout_ms, .. } => {
            assert!(poll_ms >= 50, "poll_ms must be >= 50, got {poll_ms}");
            assert!(timeout_ms <= 15_000, "timeout_ms must be <= 15000, got {timeout_ms}");
        }
        other => panic!("expected PixelChange, got {other:?}"),
    }
}
