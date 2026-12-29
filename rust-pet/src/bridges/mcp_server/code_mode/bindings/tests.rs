use super::{
clamp_blocking_tool_timeout, parse_read_spill_args, strip_internal_keys,
tool_required_scope, SandboxBridge, MAX_CONSOLE_LOG_LINES,
};
use serde_json::{json, Map};

#[test]
fn test_clamp_blocking_tool_timeout_caps_job_poll_and_agy_ask_to_20s() {
let mut poll_args = Map::new();
poll_args.insert("wait_secs".into(), json!(60));
clamp_blocking_tool_timeout("ws_job_poll", &mut poll_args, 25);
assert_eq!(poll_args["wait_secs"], json!(20));

let mut poll_default = Map::new();
clamp_blocking_tool_timeout("ws_job_poll", &mut poll_default, 25);
assert_eq!(poll_default["wait_secs"], json!(20));

let mut poll_rem = Map::new();
poll_rem.insert("wait_secs".into(), json!(18));
clamp_blocking_tool_timeout("ws_job_poll", &mut poll_rem, 8);
assert_eq!(poll_rem["wait_secs"], json!(8));

let mut agy_args = Map::new();
agy_args.insert("timeout_secs".into(), json!(90));
clamp_blocking_tool_timeout("agy_ask", &mut agy_args, 25);
assert_eq!(agy_args["timeout_secs"], json!(20));

let mut agy_default = Map::new();
clamp_blocking_tool_timeout("agy_ask", &mut agy_default, 25);
assert_eq!(agy_default["timeout_secs"], json!(20));

let mut agy_rem = Map::new();
agy_rem.insert("timeout_secs".into(), json!(15));
clamp_blocking_tool_timeout("agy_ask", &mut agy_rem, 7);
assert_eq!(agy_rem["timeout_secs"], json!(7));

let mut agy_zero = Map::new();
agy_zero.insert("timeout_secs".into(), json!(0));
clamp_blocking_tool_timeout("agy_ask", &mut agy_zero, 10);
assert_eq!(agy_zero["timeout_secs"], json!(1));
}

#[test]
fn test_w10_4_preflight_approval_required_for_git_outside_and_undo_restore() {
use super::{execute_leaf_tool, preflight_requires_approval};
use crate::bridges::mcp_server::McpState;
use crate::core::assistant::{new_id, AssistantStore};
use std::fs;
use std::sync::{mpsc, Arc};

let base = std::env::temp_dir().join(format!("rust_pet_preflight_{}", new_id("p")));
let data_dir = base.join("data");
let ws_dir = base.join("ws");
let outside_dir = base.join("outside");
let _ = fs::create_dir_all(&data_dir);
let _ = fs::create_dir_all(&ws_dir);
let _ = fs::create_dir_all(&outside_dir);
let target_file = ws_dir.join("note.txt");
fs::write(&target_file, "before-edit").unwrap();

let store = Arc::new(AssistantStore::load(&data_dir));
let ws = store.create_workspace("PreflightTest", Some(&ws_dir.to_string_lossy())).unwrap();
let _ = store.update_workspace_flags(&ws.id, Some(true), Some(false));
let (tx, _rx) = mpsc::channel();
let state = McpState::new_for_test(store, tx);

// Create a real undo snapshot via ws_write_file while write is allowed, then revoke write.
let mut write_args = Map::new();
write_args.insert("path".into(), json!(target_file.to_string_lossy()));
write_args.insert("content".into(), json!("after-edit"));
let _ = execute_leaf_tool(&state, "ws_write_file", &write_args, &["ws:write".to_string()]);
let _ = state.store.update_workspace_flags(&ws.id, Some(false), Some(false));

// 1. ws_git_inspect outside active workspace must fail-fast APPROVAL_REQUIRED.
let mut git_out = Map::new();
git_out.insert("op".into(), json!("status"));
git_out.insert("path".into(), json!(outside_dir.to_string_lossy()));
assert!(matches!(preflight_requires_approval(&state, "ws_git_inspect", &git_out), super::PreflightVerdict::RequireApproval { .. }));

// Inside workspace ws_git_inspect is read-only and auto-allowed.
let mut git_in = Map::new();
git_in.insert("op".into(), json!("status"));
git_in.insert("path".into(), json!(ws_dir.to_string_lossy()));
assert_eq!(preflight_requires_approval(&state, "ws_git_inspect", &git_in), super::PreflightVerdict::Allow);

// 2. ws_undo_edit restore when allow_workspace_write = false must fail-fast APPROVAL_REQUIRED.
let mut undo_restore = Map::new();
undo_restore.insert("op".into(), json!("restore"));
undo_restore.insert("path".into(), json!(target_file.to_string_lossy()));
assert!(matches!(preflight_requires_approval(&state, "ws_undo_edit", &undo_restore), super::PreflightVerdict::RequireApproval { .. }));

// ws_undo_edit list is read-only and never requires approval.
let mut undo_list = Map::new();
undo_list.insert("op".into(), json!("list"));
assert_eq!(preflight_requires_approval(&state, "ws_undo_edit", &undo_list), super::PreflightVerdict::Allow);

// 3. 14P5-B9: Fail-closed on malformed batch item + unknown op + reflex + agy_ask.
let mut bad_batch = Map::new();
bad_batch.insert("ops".into(), json!([123, { "op": "write", "path": target_file.to_string_lossy(), "content": "x" }]));
assert!(matches!(preflight_requires_approval(&state, "ws_write_batch", &bad_batch), super::PreflightVerdict::Deny { .. }));
let mut unknown_op = Map::new();
unknown_op.insert("ops".into(), json!([{ "op": "evil_op", "path": target_file.to_string_lossy() }]));
assert!(matches!(preflight_requires_approval(&state, "ws_write_batch", &unknown_op), super::PreflightVerdict::Deny { .. }));
assert!(matches!(preflight_requires_approval(&state, "desktop_start_reflex_session", &Map::new()), super::PreflightVerdict::RequireApproval { .. }));
let mut agy = Map::new();
agy.insert("prompt".into(), json!("hello"));
assert!(matches!(preflight_requires_approval(&state, "agy_ask", &agy), super::PreflightVerdict::RequireApproval { .. }));

let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_b2_56_strip_internal_underscore_keys() {
let mut args = Map::new();
args.insert("_sessionId".into(), json!("spoofed_sess"));
args.insert("_trusted".into(), json!(true));
args.insert("_".into(), json!("single"));
args.insert("path".into(), json!("src/main.rs"));
args.insert("start_line".into(), json!(10));

strip_internal_keys(&mut args);
assert!(!args.contains_key("_sessionId"));
assert!(!args.contains_key("_trusted"));
assert!(!args.contains_key("_"));
assert_eq!(args.get("path"), Some(&json!("src/main.rs")));
assert_eq!(args.get("start_line"), Some(&json!(10)));
}

#[test]
fn test_b2_55_tool_required_scope_and_bridge_escalation() {
use crate::bridges::mcp_server::McpState;
use crate::core::assistant::{new_id, AssistantStore};
use std::sync::{mpsc, Arc};

assert_eq!(tool_required_scope("get_pet_status", &[]), "pet:read");
assert_eq!(tool_required_scope("ws_read_file", &[]), "ws:read");
assert_eq!(tool_required_scope("ws_write_file", &[]), "ws:write");
assert_eq!(tool_required_scope("desktop_observe", &[]), "desktop:read");
assert_eq!(tool_required_scope("desktop_act", &[]), "desktop:write");
assert_eq!(tool_required_scope("bridge_list_tasks", &[]), "bridge:read");
assert_eq!(tool_required_scope("agy_ask", &[]), "agy:write");
assert_eq!(tool_required_scope("unknown_tool", &[]), "pet:write");

let dir = std::env::temp_dir().join(format!("rust_pet_b2_55_scope_{}", new_id("s")));
let _ = std::fs::create_dir_all(&dir);
let store = Arc::new(AssistantStore::load(&dir));
let (tx, _rx) = mpsc::channel();
let state = McpState::new_for_test(store, tx);
let scopes: Vec<String> = crate::core::assistant::AssistantStore::full_mcp_oauth_scope().split_whitespace().map(str::to_string).collect();

let mut bridge = SandboxBridge::new(&state, &scopes, "sess_55", None, false);
let _ = bridge.invoke_tool("desktop_status", Map::new());
assert_eq!(bridge.required_spill_scope(), "desktop:read");

// L4-17: Cross-namespace read-only calls require the union of both scopes (not spurious pet:write)
let _ = bridge.invoke_tool("get_pet_status", Map::new());
assert_eq!(bridge.required_spill_scope(), "desktop:read pet:read");

let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_b2_57_rate_limit_enforced_from_first_call_with_retry_after() {
use crate::bridges::mcp_server::rate_limit::MAX_CMDS_PER_CHAT_PER_MIN;
use crate::bridges::mcp_server::McpState;
use crate::core::assistant::{new_id, AssistantStore};
use std::sync::{mpsc, Arc};

let dir = std::env::temp_dir().join(format!("rust_pet_b2_57_rate_{}", new_id("r")));
let _ = std::fs::create_dir_all(&dir);
let store = Arc::new(AssistantStore::load(&dir));
let (tx, _rx) = mpsc::channel();
let state = McpState::new_for_test(store, tx);
let sid = "sess_b2_57_call1";

// Saturate session quota before the 1st sandbox call.
assert!(state.check_tool_cmd_rate(sid, MAX_CMDS_PER_CHAT_PER_MIN).is_ok());

let scopes = vec!["pet:read".to_string()];
let mut bridge = SandboxBridge::new(&state, &scopes, sid, None, false);
let err = bridge.invoke_tool("get_pet_status", Map::new()).unwrap_err();
assert!(err.contains("RATE_LIMITED"), "Expected RATE_LIMITED on call #1, got: {err}");
let abort = bridge.take_abort_json(0).expect("rate limit abort");
assert_eq!(abort["code"], "RATE_LIMITED");
let retry = abort["retry_after"].as_u64().expect("retry_after must be populated");
assert_eq!(abort["retryAfter"].as_u64(), Some(retry));
assert!((1..=60).contains(&retry), "retry_after out of bounds: {retry}");

let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_b2_64_write_lane_busy_retry_and_scoped_permit_release() {
use crate::bridges::mcp_server::{McpState, MAX_CONCURRENT_WRITE_EXEC};
use crate::core::assistant::{new_id, AssistantStore};
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};

let dir = std::env::temp_dir().join(format!("rust_pet_b2_64_busy_{}", new_id("b")));
let _ = std::fs::create_dir_all(&dir);
let store = Arc::new(AssistantStore::load(&dir));
let (tx, _rx) = mpsc::channel();
let state = McpState::new_for_test(store, tx);
let scopes = vec!["pet:write".to_string()];

// Saturate write lane -> mutating call returns standardized BUSY_RETRY + retry_after_ms
state.code_exec_write_inflight.store(MAX_CONCURRENT_WRITE_EXEC, Ordering::Release);
let mut bridge = SandboxBridge::new(&state, &scopes, "sess_64", None, false);
let mut add_args = Map::new();
add_args.insert("text".into(), json!("hello"));
let err = bridge.invoke_tool("add_note", add_args.clone()).unwrap_err();
assert!(err.contains("BUSY_RETRY"));
let abort = bridge.take_abort_json(0).expect("busy abort");
assert_eq!(abort["code"], "BUSY_RETRY");
assert_eq!(abort["error_code"], "BUSY_RETRY");
assert_eq!(abort["retry_after_ms"], 500);

// When slot is free, write permit is released immediately after invoke_tool returns
state.code_exec_write_inflight.store(0, Ordering::Release);
let mut bridge2 = SandboxBridge::new(&state, &scopes, "sess_64b", None, false);
assert!(bridge2.invoke_tool("add_note", add_args).is_ok());
assert_eq!(state.code_exec_write_inflight.load(Ordering::Acquire), 0);

let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_b2_66_parse_read_spill_args_strict_validation() {
let mut ok = Map::new();
ok.insert("id".into(), json!("spill_1"));
ok.insert("offset".into(), json!(10));
ok.insert("limit".into(), json!(64));
assert_eq!(parse_read_spill_args(&ok).unwrap(), ("spill_1", 10, Some(64)));

for bad in [
    json!({ "id": "" }),
    json!({ "id": "spill_1", "offset": -1 }),
    json!({ "id": "spill_1", "offset": "10" }),
    json!({ "id": "spill_1", "limit": 0 }),
    json!({ "id": "spill_1", "limit": -5 }),
    json!({ "id": "spill_1", "limit": "64" }),
] {
    let map = bad.as_object().unwrap();
    let err = parse_read_spill_args(map).unwrap_err();
    assert_eq!(err["ok"], false);
    assert_eq!(err["code"], "INVALID_ARGS", "Expected INVALID_ARGS for {bad}");
}
}

#[test]
fn test_b2_67_push_console_enforces_max_line_cap() {
use crate::bridges::mcp_server::McpState;
use crate::core::assistant::{new_id, AssistantStore};
use std::sync::{mpsc, Arc};

let dir = std::env::temp_dir().join(format!("rust_pet_b2_67_log_{}", new_id("l")));
let _ = std::fs::create_dir_all(&dir);
let store = Arc::new(AssistantStore::load(&dir));
let (tx, _rx) = mpsc::channel();
let state = McpState::new_for_test(store, tx);
let scopes = vec!["pet:read".to_string()];
let mut bridge = SandboxBridge::new(&state, &scopes, "sess_67", None, false);

for _ in 0..(MAX_CONSOLE_LOG_LINES + 20) {
    bridge.push_console("log", "x");
}
assert_eq!(bridge.console_logs.len(), MAX_CONSOLE_LOG_LINES);
assert!(bridge.console_truncated);

let _ = std::fs::remove_dir_all(&dir);
}

