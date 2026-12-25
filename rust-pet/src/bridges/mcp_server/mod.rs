//! Secure Local Pet MCP Server (Streamable HTTP JSON-RPC 2.0) + OAuth 2.1 + Tunnel Manager.
//! - Strictly bound to `127.0.0.1:<port>` (never `0.0.0.0`).
//! - Multi-threaded worker pool so requests or CLI tunnel probes never block other requests.
//! - Host header validation, strict CORS Origin allowlist, 256 KB pre/post-gzip body cap.
//! - Full OAuth 2.1 + PKCE S256 (RFC 9728, RFC 8414, RFC 7591) + 9 safe assistant tools.

mod bridge_tools;
mod code_mode;
mod desktop_tools;
mod http_router;
mod lifecycle;
mod oauth;
mod rate_limit;
mod sse;
mod tools;
mod tunnel_watchdog;
mod tunnels;
mod workspace_tools;

pub(super) use http_router::{extract_hostname, read_bounded_body_from_reader};
#[cfg(test)]
use http_router::{handle_post_mcp_body, is_valid_mcp_host, resolve_allowed_origin, MAX_BODY_BYTES};
use http_router::{get_header, is_valid_cf_host, public_origin, send_json, send_oauth_redirect, send_response};
pub use lifecycle::{active_jobs, request_cancel_job, McpServerHandle};
#[cfg(test)]
use oauth::{is_allowed_oauth_redirect_uri, pkce_s256};
#[cfg(test)]
use rate_limit::{
    MAX_ANON_CMDS_PER_MIN, MAX_CMDS_PER_CHAT_PER_MIN, MAX_CONCURRENT_CHATS,
    MAX_GLOBAL_CMDS_PER_MIN,
};
use rate_limit::ToolRateLimiter;
pub use tools::McpPetCommand;
use tools::mcp_tools_schema;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize};
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

#[cfg(test)]
use serde_json::json;
use serde_json::Value;
use tiny_http::Server;

use crate::core::assistant::AssistantStore;

#[cfg(test)]
use tools::handle_jsonrpc;
use tunnels::PublicTunnelManager;

const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
const OAUTH_CSRF_TTL_SEC: f64 = 600.0;
const WORKER_POOL_SIZE: usize = 48;

pub(crate) fn lock_mutex<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------- Core Server State ----------

pub const MAX_RECENT_LOGS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveJobSnapshot {
    pub job_id: String,
    pub command_preview: String,
    pub elapsed_secs: u64,
    pub status: String,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolActivityEntry {
    pub ts: String,
    pub tool: String,
    pub target: String,
    pub verdict: String,
    pub duration_ms: u64,
    pub api_calls: u32,
    pub truncated_bytes: usize,
    pub status: String,
}

pub(super) struct McpState {
    pub(super) store: Arc<AssistantStore>,
    pub(super) cmd_tx: mpsc::Sender<McpPetCommand>,
    pub(super) pet_status: Mutex<Value>,
    /// Compact `[{id,name,series,rarity}]` list pushed by the app; read by `list_pets`.
    pub(super) pet_catalog: Mutex<Value>,
    tunnel: PublicTunnelManager,
    csrf_nonces: Mutex<HashMap<String, f64>>,
    active_sessions: Mutex<HashMap<String, f64>>,
    auth_fail_state: Mutex<(u32, f64)>,
    register_timestamps: Mutex<VecDeque<f64>>,
    authorize_timestamps: Mutex<VecDeque<f64>>,
    token_timestamps: Mutex<VecDeque<f64>>,
    tool_rate_limiter: Mutex<ToolRateLimiter>,
    sse_streams: AtomicUsize,
    sse_wake_lock: Mutex<()>,
    sse_wake_cv: Condvar,
    sse_events: Mutex<VecDeque<(u64, String)>>,
    sse_event_seq: AtomicU64,
    desktop_ctl: Mutex<Option<Arc<crate::core::desktop_control::DesktopController>>>,
    access_logs: Mutex<VecDeque<String>>,
    tool_logs: Mutex<VecDeque<ToolActivityEntry>>,
    bound_port: AtomicU16,
    running: AtomicBool,
    pub(super) status_seq: Arc<AtomicU64>,
    pub(super) call_count: AtomicU64,
    pub(super) agy_ask_inflight: AtomicUsize,
    pub(super) ws_cmd_inflight: Arc<AtomicUsize>,
    pub(super) code_exec_inflight: Arc<AtomicUsize>,
    pub(super) job_manager: Arc<workspace_tools::JobManager>,
    pub(super) ws_search_inflight: AtomicUsize,
    pub(super) last_tool_name: Mutex<String>,
    pub(super) last_call_at: Mutex<f64>,
    server_ref: Mutex<Option<Arc<Server>>>,
    stop_flag: AtomicBool,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;

    #[test]
    fn test_pkce_s256_rfc7636_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(pkce_s256(verifier), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn test_host_and_origin_validation() {
        assert!(is_valid_mcp_host("127.0.0.1:37918", false, &[]));
        assert!(is_valid_mcp_host("localhost:37918", false, &[]));
        assert!(is_valid_mcp_host("[::1]:37918", false, &[]));
        assert!(!is_valid_mcp_host("", false, &[]));
        assert!(!is_valid_mcp_host("evil.com", false, &[]));
        assert!(!is_valid_mcp_host("mybox.tailnet.ts.net", false, &[]));
        assert!(!is_valid_mcp_host("mybox.tailnet.ts.net", true, &[]));
        assert!(is_valid_mcp_host("mybox.tailnet.ts.net", true, &["mybox.tailnet.ts.net".into()]));
        assert!(!is_valid_mcp_host("abc-123.trycloudflare.com", true, &[]));
        assert!(is_valid_mcp_host("abc-123.trycloudflare.com", true, &["abc-123.trycloudflare.com".into()]));
        assert!(!is_valid_mcp_host("bad.sub.trycloudflare.com", true, &[]));

        assert!(resolve_allowed_origin("https://gemini.google.com", &[]).is_some());
        assert!(resolve_allowed_origin("https://aistudio.google.com", &[]).is_some());
        assert!(resolve_allowed_origin("https://claude.ai", &[]).is_some());
        assert!(resolve_allowed_origin("https://chatgpt.com", &[]).is_some());
        assert!(resolve_allowed_origin("http://127.0.0.1:37917", &[]).is_some());
        assert!(resolve_allowed_origin("https://evil.example.com", &[]).is_none());
        assert!(resolve_allowed_origin("https://attacker.trycloudflare.com", &[]).is_none());
        assert!(resolve_allowed_origin("*", &[]).is_none());

        assert!(is_allowed_oauth_redirect_uri("http://127.0.0.1:8080/cb"));
        assert!(is_allowed_oauth_redirect_uri("https://gemini.google.com/oauth"));
        assert!(is_allowed_oauth_redirect_uri("https://claude.ai/api/mcp/auth_callback"));
        assert!(is_allowed_oauth_redirect_uri("https://chatgpt.com/connector_platform_oauth_redirect"));
        assert!(!is_allowed_oauth_redirect_uri("https://evil.com/cb"));
        assert!(!is_allowed_oauth_redirect_uri("http://gemini.google.com/oauth"));
        assert!(!is_allowed_oauth_redirect_uri("http://claude.ai/api/mcp/auth_callback"));
    }

    #[test]
    fn test_list_pets_scopes_and_desktop_annotations() {
        let dir = std::env::temp_dir().join(format!("rust_pet_mcp_test_{}", crate::core::assistant::new_id("m")));
        let _ = std::fs::create_dir_all(&dir);
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(Arc::new(AssistantStore::load(&dir)), tx);
        let read = vec!["pet:read".to_string()];
        let call = |name: &str, args: Value, scopes: &[String]| {
            let req = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": args } });
            let resp = handle_jsonrpc(&state, &req, scopes).unwrap();
            let text = resp["result"]["content"][0]["text"].as_str().unwrap_or("{}").to_string();
            serde_json::from_str::<Value>(&text).unwrap_or(Value::Null)
        };

        assert_eq!(call("list_pets", json!({}), &read)["total"], 0);
        *lock_mutex(&state.pet_catalog) = json!([
            { "id": "amiya", "name": "Amiya", "series": "Arknights", "rarity": 5 },
            { "id": "texas", "name": "Texas", "series": "Arknights", "rarity": 5 },
            { "id": "castle3", "name": "Castle-3", "series": "Arknights", "rarity": 1 },
            { "id": "other", "name": "Other", "series": "Misc", "rarity": 6 }
        ]);
        assert_eq!(call("list_pets", json!({ "query": "ARK" }), &read)["total"], 3);
        assert_eq!(call("list_pets", json!({ "query": "ark", "rarity": 5, "limit": 1 }), &read)["count"], 1);
        assert_eq!(call("list_pets", json!({ "rarity": 7 }), &read)["ok"], false);

        assert!(tools::has_tool_scope("list_pets", &read), "list_pets must be pet:read");
        assert_eq!(tools::mcp_tools_schema(false).as_array().unwrap().iter().find(|t| t["name"] == "list_pets").unwrap()["annotations"]["readOnlyHint"], true);
        let desktop_read = vec!["desktop:read".to_string()];
        let desktop_write = vec!["desktop:write".to_string()];
        for ro in ["desktop_status", "desktop_observe", "desktop_windows", "desktop_inspect_ui"] {
            assert!(!tools::has_tool_scope(ro, &read), "{ro} must NOT be admitted on pet:read alone");
            assert!(tools::has_tool_scope(ro, &desktop_read), "{ro} must be desktop:read");
            assert_eq!(tools::mcp_tools_schema(false).as_array().unwrap().iter().find(|t| t["name"] == ro).unwrap()["annotations"]["readOnlyHint"], true);
        }
        assert!(!tools::has_tool_scope("desktop_session", &read));
        assert!(tools::has_tool_scope("desktop_session", &desktop_write));
        for w in ["desktop_act", "desktop_open_url", "desktop_focus_window", "overlay_annotate"] {
            assert!(!tools::has_tool_scope(w, &read), "{w} needs desktop:write or pet:write");
            assert!(!tools::has_tool_scope(w, &desktop_read), "{w} needs desktop:write or pet:write");
            assert!(tools::has_tool_scope(w, &desktop_write), "{w} must be desktop:write");
        }
        let denied = call("desktop_session", json!({ "op": "start" }), &read);
        assert!(denied["error"].as_str().unwrap().contains("ACCESS_DENIED"));
        let schema = tools::mcp_tools_schema(false);
        let ann = |n: &str| schema.as_array().unwrap().iter().find(|t| t["name"] == n).unwrap()["annotations"].clone();
        for n in ["desktop_open_url", "desktop_focus_window", "desktop_act"] {
            assert_eq!(ann(n)["openWorldHint"], true, "{n}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_bounded_body_and_gzip_bomb_protection() {
        let small = b"{\"hello\":\"world\"}";
        assert_eq!(read_bounded_body_from_reader(&small[..], "").unwrap(), small);

        let oversized = vec![b'a'; MAX_BODY_BYTES + 1];
        assert_eq!(read_bounded_body_from_reader(&oversized[..], "").unwrap_err().0, 413);

        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&vec![b'x'; MAX_BODY_BYTES + 1024]).unwrap();
        let compressed = enc.finish().unwrap();
        assert!(compressed.len() < MAX_BODY_BYTES);
        assert_eq!(read_bounded_body_from_reader(&compressed[..], "gzip").unwrap_err().0, 413);
    }

    #[test]
    fn test_authenticated_mcp_body_limit_is_2mb() {
        use super::http_router::{read_bounded_body_with_limit, MAX_MCP_AUTH_BODY_BYTES};
        let mid = vec![b'a'; 512 * 1024];
        assert_eq!(read_bounded_body_from_reader(&mid[..], "").unwrap_err().0, 413);
        assert_eq!(read_bounded_body_with_limit(&mid[..], "", MAX_MCP_AUTH_BODY_BYTES).unwrap().len(), mid.len());

        let over = vec![b'a'; MAX_MCP_AUTH_BODY_BYTES + 1];
        assert_eq!(read_bounded_body_with_limit(&over[..], "", MAX_MCP_AUTH_BODY_BYTES).unwrap_err().0, 413);

        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&vec![b'x'; MAX_MCP_AUTH_BODY_BYTES + 1024]).unwrap();
        let compressed = enc.finish().unwrap();
        assert!(compressed.len() < MAX_MCP_AUTH_BODY_BYTES);
        assert_eq!(read_bounded_body_with_limit(&compressed[..], "gzip", MAX_MCP_AUTH_BODY_BYTES).unwrap_err().0, 413);
    }

    #[test]
    fn test_jsonrpc_tools_list_has_9_tools() {
        let dir = std::env::temp_dir().join(format!("rust_pet_mcp_test_{}", crate::core::assistant::new_id("m")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        let scopes = vec!["pet:read".to_string(), "pet:write".to_string()];
        let resp = handle_jsonrpc(&state, &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }), &scopes).unwrap();
        let tools = resp["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().filter_map(|t| t.get("name").and_then(|v| v.as_str())).collect();
        assert_eq!(names, ["mcp_search", "mcp_execute"], "Code Mode Only tools/list must expose only mcp_search and mcp_execute");
        for tool in tools {
            let name = tool.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let ann = &tool["annotations"];
            assert!(ann.is_object(), "Missing annotations on {}", name);
            assert!(ann["title"].is_string(), "Missing annotations.title on {}", name);
        }
        let full = tools::mcp_tools_schema(false);
        let full_arr = full.as_array().unwrap();
        assert!(full_arr.len() >= 19, "Expected >= 19 underlying tools, got {}", full_arr.len());
        for tool in full_arr {
            let name = tool.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let ann = &tool["annotations"];
            assert!(ann.is_object(), "Missing annotations on {}", name);
            assert!(ann["title"].is_string(), "Missing annotations.title on {}", name);
            if matches!(name, "get_pet_status" | "ws_read_file" | "ws_search_text" | "ws_list_dir" | "ws_read_batch" | "mcp_search") {
                assert_eq!(ann["readOnlyHint"], true, "{} must be readOnlyHint", name);
                assert_eq!(ann["destructiveHint"], false, "{} must not be destructive", name);
            } else if matches!(name, "ws_write_file" | "ws_write_batch" | "ws_run_command" | "mcp_batch" | "mcp_execute") {
                assert_eq!(ann["readOnlyHint"], false, "{} must not be readOnlyHint", name);
                assert_eq!(ann["destructiveHint"], true, "{} must be destructiveHint", name);
            }
        }
        assert!(handle_jsonrpc(&state, &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }), &scopes).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_url_key_auth_enabled_vs_disabled() {
        let dir = std::env::temp_dir().join(format!("rust_pet_key_test_{}", crate::core::assistant::new_id("k")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let tok = store.get_url_token();
        assert!(!tok.is_empty());
        assert!(!store.is_url_key_enabled());

        let qs = format!("foo=1&key={}", tok);
        let extracted = McpState::extract_query_key(&qs).unwrap();
        assert!(!store.verify_url_key(&extracted));

        store.update_mcp_config(&json!({ "urlKeyEnabled": true }));
        assert!(store.is_url_key_enabled());
        assert!(store.verify_url_key(&extracted));
        assert!(!store.verify_url_key("wrong_token"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_stale_mcp_session_returns_404() {
        let dir = std::env::temp_dir().join(format!("rust_pet_sess_test_{}", crate::core::assistant::new_id("s")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        let scopes = vec!["pet:read".to_string(), "pet:write".to_string()];
        let (st_init, _resp_init, sess_opt) = handle_post_mcp_body(
            &state,
            "",
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            &scopes,
        );
        assert_eq!(st_init, 200);
        let sid = sess_opt.expect("initialize must return Mcp-Session-Id");

        let (st_ok, _, _) = handle_post_mcp_body(
            &state,
            &sid,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
            &scopes,
        );
        assert_eq!(st_ok, 200);

        let (st_stale, resp_stale, _) = handle_post_mcp_body(
            &state,
            "pet_stale_session",
            &json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }),
            &scopes,
        );
        assert_eq!(st_stale, 404);
        let err_json = resp_stale.unwrap();
        assert_eq!(err_json["error"]["code"], -32001);
        assert_eq!(err_json["id"], 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_record_access_log_masks_key() {
        let dir = std::env::temp_dir().join(format!("rust_pet_log_test_{}", crate::core::assistant::new_id("l")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        state.record_access_log("POST", "/mcp?foo=bar&key=super_secret_123&baz=1", 200);
        let logs = lock_mutex(&state.access_logs);
        assert_eq!(logs.len(), 1);
        assert!(logs[0].contains("key=***"));
        assert!(!logs[0].contains("super_secret_123"));
        drop(logs);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_tool_logs_records_tool_and_verdict() {
        let dir = std::env::temp_dir().join(format!("rust_pet_tlog_test_{}", crate::core::assistant::new_id("tl")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        let scopes = vec!["pet:read".to_string(), "pet:write".to_string()];
        let _ = handle_jsonrpc(&state, &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "get_pet_status", "arguments": {} }
        }), &scopes);
        let _ = handle_jsonrpc(&state, &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "delete_note", "arguments": { "id": "missing_id" } }
        }), &scopes);

        let logs = lock_mutex(&state.tool_logs);
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[0].tool, "get_pet_status");
        assert_eq!(logs[0].verdict, "ok");
        assert_eq!(logs[1].tool, "delete_note");
        assert_eq!(logs[1].target, "missing_id");
        assert_eq!(logs[1].verdict, "error");
        drop(logs);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_read_only_scope_blocks_write_tools() {
        let dir = std::env::temp_dir().join(format!("rust_pet_scope_test_{}", crate::core::assistant::new_id("sc")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        let read_scopes = vec!["pet:read".to_string()];
        let ok_resp = handle_jsonrpc(&state, &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "get_pet_status", "arguments": {} }
        }), &read_scopes).unwrap();
        assert_eq!(ok_resp["result"]["isError"], false);

        for write_tool in ["ws_write_file", "ws_write_batch", "ws_run_command", "add_note", "agy_ask", "mcp_batch"] {
            let denied = handle_jsonrpc(&state, &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": write_tool, "arguments": {} }
            }), &read_scopes).unwrap();
            assert_eq!(denied["result"]["isError"], true, "Expected {} to be denied for pet:read", write_tool);
            assert!(denied["result"]["content"][0]["text"].as_str().unwrap().contains("ACCESS_DENIED"));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_batch_initialize_issues_session_and_persists() {
        let dir = std::env::temp_dir().join(format!("rust_pet_batch_test_{}", crate::core::assistant::new_id("b")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(Arc::clone(&store), tx);
        let scopes = vec!["pet:read".into(), "pet:write".into()];

        let batch = json!([{ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }]);
        let (st, resp, sid_opt) = handle_post_mcp_body(&state, "", &batch, &scopes);
        assert_eq!(st, 200);
        assert!(resp.unwrap().is_array());
        let sid = sid_opt.expect("batch initialize must return Mcp-Session-Id");
        assert!(store.load_mcp_sessions().contains_key(&sid));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_oauth_cimd_and_independent_rate_buckets() {
        let dir = std::env::temp_dir().join(format!("rust_pet_cimd_test_{}", crate::core::assistant::new_id("c")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(Arc::clone(&store), tx);

        assert!(oauth::verify_oauth_client(store.as_ref(), "https://www.gstatic.com/gemini/mcp.json", ""));
        assert!(!oauth::verify_oauth_client(store.as_ref(), "https://www.gstatic.com/gemini/mcp.json", "secret"));
        assert!(!oauth::verify_oauth_client(store.as_ref(), "random_unregistered", ""));

        for _ in 0..60 {
            assert!(state.check_register_rate());
        }
        assert!(!state.check_register_rate());
        assert!(state.check_authorize_rate());
        assert!(state.check_token_rate());

        for i in 0..55 {
            let rec = json!({
                "client_id": format!("cli_{i}"),
                "redirect_uris": ["https://gemini.google.com/oauth"],
                "createdAt": i as f64,
            });
            store.register_oauth_client(rec).unwrap();
        }
        assert!(store.find_oauth_client("cli_54").is_some());
        assert!(store.find_oauth_client("cli_0").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_5_chats_rate_limits_per_chat_and_global() {
        let dir = std::env::temp_dir().join(format!("rust_pet_rate_test_{}", crate::core::assistant::new_id("rt")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(Arc::clone(&store), tx);

        for _ in 0..MAX_CMDS_PER_CHAT_PER_MIN {
            assert!(state.check_tool_cmd_rate("solo_chat", 1).is_ok());
        }
        assert!(state.check_tool_cmd_rate("solo_chat", 1).is_err());

        let state_global = McpState::new_for_test(store, mpsc::channel().0);
        let per_chat_even = MAX_GLOBAL_CMDS_PER_MIN / MAX_CONCURRENT_CHATS;
        for c in 0..MAX_CONCURRENT_CHATS {
            let sid = format!("chat_{c}");
            for _ in 0..per_chat_even {
                assert!(state_global.check_tool_cmd_rate(&sid, 1).is_ok());
            }
        }
        assert!(state_global.check_tool_cmd_rate("chat_0", 1).is_err());

        let state_anon = McpState::new_for_test(AssistantStore::load(&dir).into(), mpsc::channel().0);
        for _ in 0..MAX_ANON_CMDS_PER_MIN {
            assert!(state_anon.check_tool_cmd_rate("", 1).is_ok());
        }
        assert!(state_anon.check_tool_cmd_rate("   ", 1).is_err());

        let seq_before = state_anon.status_seq.load(Ordering::Relaxed);
        state_anon.record_tool_log("get_pet_status", "", "ok");
        assert!(state_anon.status_seq.load(Ordering::Relaxed) > seq_before);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_mcp_batch_pipeline_stop_on_error_and_scope_guard() {
        let dir = std::env::temp_dir().join(format!("rust_pet_mcp_batch_{}", crate::core::assistant::new_id("mb")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(Arc::clone(&store), tx);
        let scopes = vec!["pet:read".into(), "pet:write".into()];

        let ok_resp = handle_jsonrpc(&state, &json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "mcp_batch",
                "arguments": {
                    "steps": [
                        { "tool": "get_pet_status", "args": {} },
                        { "tool": "add_note", "args": { "text": "Batch pipeline note", "tag": "test" } },
                        { "tool": "list_notes", "query": "Batch pipeline" },
                        { "tool": "bridge_post_task", "args": { "to": "antigravity", "title": "Done", "body": "Note ${1.note.id}" } },
                        { "tool": "bridge_list_tasks", "args": { "to": "antigravity" } },
                        { "tool": "bridge_reply_task", "args": { "id": "$4.tasks[0].id", "reply": "Chained ${last.count} task(s)" } }
                    ]
                }
            }
        }), &scopes).unwrap();
        assert_eq!(ok_resp["result"]["isError"], false);
        let body: Value = serde_json::from_str(ok_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["succeeded"], 6);
        assert_eq!(body["results"][2]["count"], 1);
        assert!(body["results"][3]["task"]["body"].as_str().unwrap().starts_with("Note note_"));
        assert_eq!(body["results"][5]["task"]["reply"], "Chained 1 task(s)");

        store.update_mcp_config(&json!({ "mcpCompactTools": true }));
        let compact_resp = handle_jsonrpc(&state, &json!({
            "jsonrpc": "2.0", "id": 12, "method": "tools/list"
        }), &scopes).unwrap();
        let compact_names: Vec<&str> = compact_resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t.get("name").and_then(|v| v.as_str()))
            .collect();
        assert_eq!(compact_names, vec!["mcp_search", "mcp_execute"]);

        let err_resp = handle_jsonrpc(&state, &json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "mcp_batch",
                "arguments": {
                    "steps": [
                        { "tool": "mcp_batch", "args": {} },
                        { "tool": "get_pet_status", "args": {} }
                    ]
                }
            }
        }), &scopes).unwrap();
        assert_eq!(err_resp["result"]["isError"], true);
        let err_body: Value = serde_json::from_str(err_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(err_body["failed"], 1);
        assert_eq!(err_body["skipped"], 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
