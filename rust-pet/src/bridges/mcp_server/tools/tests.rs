use std::sync::{mpsc, Arc};

use serde_json::{json, Map};

use super::super::{lock_mutex, McpState};
use super::schema::mcp_tools_schema_ref;
use super::{execute_leaf_tool as execute_tool, has_tool_scope, mcp_tools_schema};
use crate::core::assistant::{new_id, AssistantStore};

fn mk_state() -> McpState {
    let dir = std::env::temp_dir().join(format!("rust_pet_tools_test_{}", new_id("t")));
    let _ = std::fs::create_dir_all(&dir);
    let (tx, _rx) = mpsc::channel();
    McpState::new_for_test(Arc::new(AssistantStore::load(&dir)), tx)
}

#[test]
fn test_compact_schema_returns_three_core_tools() {
    let full = mcp_tools_schema_ref().as_array().unwrap().len();
    assert!(full >= 24);
    let thin = mcp_tools_schema(true);
    let names: Vec<&str> = thin
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(names, ["mcp_batch", "ws_read_batch", "bridge_list_tasks"]);
}

#[test]
fn test_mcp_batch_chaining_and_guards() {
    let state = mk_state();
    let scopes: Vec<String> = crate::core::assistant::AssistantStore::full_mcp_oauth_scope().split_whitespace().map(str::to_string).collect();
    let mut args = Map::new();
    args.insert(
        "steps".into(),
        json!([
            { "tool": "add_note", "args": { "text": "hello batch", "tag": "test" } },
            { "tool": "list_notes", "args": { "query": "$0.note.text" } },
            { "tool": "delete_note", "args": { "id": "${0.note.id}" } }
        ]),
    );
    let out = execute_tool(&state, "mcp_batch", &args, &scopes);
    assert_eq!(out["ok"], true);
    assert_eq!(out["succeeded"], 3);
    assert_eq!(out["results"][1]["count"], 1);
    assert_eq!(out["results"][2]["ok"], true);

    // Nested mcp_batch is rejected and stop_on_error halts execution cleanly
    let mut nested = Map::new();
    nested.insert(
        "steps".into(),
        json!([
            { "tool": "mcp_batch", "args": { "steps": [] } },
            { "tool": "get_pet_status" }
        ]),
    );
    let out2 = execute_tool(&state, "mcp_batch", &nested, &scopes);
    assert_eq!(out2["ok"], false);
    assert_eq!(out2["executed"], 1);
    assert_eq!(out2["skipped"], 1);

    // Read scope cannot run mutating steps inside mcp_batch
    let ro = vec!["pet:read".to_string()];
    let mut denied_batch = Map::new();
    denied_batch.insert("steps".into(), json!([{ "tool": "add_note", "args": { "text": "x" } }]));
    let out3 = execute_tool(&state, "mcp_batch", &denied_batch, &ro);
    assert_eq!(out3["ok"], false);
    assert!(out3["results"][0]["error"].as_str().unwrap_or("").contains("ACCESS_DENIED"));
    assert!(!lock_mutex(&state.tool_logs).is_empty());
}

#[test]
fn test_has_tool_scope_classification() {
    let ro = vec!["pet:read".to_string()];
    let rw: Vec<String> = crate::core::assistant::AssistantStore::full_mcp_oauth_scope().split_whitespace().map(str::to_string).collect();
    let ws_ro = vec!["ws:read".to_string()];
    let ws_rw = vec!["ws:write".to_string()];
    let dt_ro = vec!["desktop:read".to_string()];
    let dt_rw = vec!["desktop:write".to_string()];

    // pet:read only allows pet read tools + Code Mode entrypoints (which enforce per-tool scopes inside)
    assert!(has_tool_scope("get_pet_status", &ro));
    assert!(has_tool_scope("list_pets", &ro));
    assert!(has_tool_scope("mcp_search", &ro));
    assert!(has_tool_scope("mcp_execute", &ro));
    assert!(!has_tool_scope("desktop_observe", &ro));
    assert!(!has_tool_scope("desktop_session", &ro));
    assert!(!has_tool_scope("desktop_act", &ro));
    assert!(!has_tool_scope("ws_read_file", &ro));
    assert!(!has_tool_scope("ws_job_poll", &ro));
    assert!(!has_tool_scope("ws_job_list", &ro));
    assert!(!has_tool_scope("ws_job_start", &ro));
    assert!(!has_tool_scope("ws_job_cancel", &ro));
    assert!(!has_tool_scope("bridge_list_tasks", &ro));
    assert!(!has_tool_scope("agy_list_conversations", &ro));

    // Namespace-scoped tokens match registry.rs 1-1
    assert!(has_tool_scope("ws_read_file", &ws_ro));
    assert!(has_tool_scope("ws_job_poll", &ws_ro));
    assert!(has_tool_scope("ws_job_list", &ws_ro));
    assert!(!has_tool_scope("ws_write_file", &ws_ro));
    assert!(has_tool_scope("ws_write_file", &ws_rw));
    assert!(has_tool_scope("ws_job_start", &ws_rw));
    assert!(has_tool_scope("ws_job_cancel", &ws_rw));
    assert!(has_tool_scope("desktop_observe", &dt_ro));
    assert!(!has_tool_scope("desktop_act", &dt_ro));
    assert!(has_tool_scope("desktop_act", &dt_rw));
    assert!(has_tool_scope("desktop_session", &dt_rw));

    // pet:write grants pet + non-privileged desktop/ws tools per registry scope matrix
    assert!(has_tool_scope("desktop_act", &rw));
    assert!(has_tool_scope("ws_job_start", &rw));
    assert!(has_tool_scope("ws_job_cancel", &rw));
}

#[test]
fn test_extract_mcp_image_lifts_image_and_strips_content() {
    let mut step = json!({
        "ok": true,
        "_mcpContent": [
            { "type": "image", "data": "QUJD", "mimeType": "image/png" },
            { "type": "text", "text": "{}" }
        ]
    });
    let img = super::extract_mcp_image(&mut step).expect("image block extracted");
    assert_eq!(img["type"], "image");
    assert_eq!(img["data"], "QUJD");
    assert!(step.get("_mcpContent").is_none());
}

#[test]
fn test_mcp_batch_auto_envelope_and_compact_output() {
    use crate::core::desktop_control::{ApprovalPrompter, ControlConfig, DesktopController, OverlaySink, Win32Backend};
    use crate::platform::desktop_ctl::CaptureRect;
    use std::sync::atomic::AtomicBool;

    struct NoOverlay;
    impl OverlaySink for NoOverlay {
        fn show(&self, _: CaptureRect, _: &[crate::core::desktop_control::OverlayShape], _: u64) {}
        fn clear(&self) {}
        fn set_hidden_for_capture(&self, _: bool) {}
    }
    struct AllowAll;
    impl ApprovalPrompter for AllowAll {
        fn request_approval(&self, _: &str, _: &str, _: &str, _: &AtomicBool) -> Result<(), String> {
            Ok(())
        }
    }

    let state = mk_state();
    let cfg = ControlConfig { remote_enabled: true, ..ControlConfig::default() };
    let ctrl = DesktopController::new(Box::new(Win32Backend::default()), Arc::new(NoOverlay), Arc::new(AllowAll), cfg);
    *lock_mutex(&state.desktop_ctl) = Some(Arc::new(ctrl));

    let scopes: Vec<String> = crate::core::assistant::AssistantStore::full_mcp_oauth_scope().split_whitespace().map(str::to_string).collect();
    let mut args = Map::new();
    args.insert(
        "steps".into(),
        json!([
            { "tool": "desktop_session", "args": { "op": "start", "observe": true, "include_image": false, "include_windows": false } },
            { "tool": "desktop_act", "args": { "action": { "type": "wait", "ms": 1 } } },
            { "tool": "desktop_act", "args": { "action": { "type": "wait", "ms": 1 } } },
            { "tool": "desktop_session", "args": { "op": "stop" } }
        ]),
    );
    let out = execute_tool(&state, "mcp_batch", &args, &scopes);
    assert_eq!(out["ok"], true, "batch failed: {out}");
    assert_eq!(out["succeeded"], 4);
    assert!(out["envelope"].is_object(), "top-level envelope must be present");
    assert_eq!(out["results"][1]["seq"], 1);
    assert_eq!(out["results"][2]["seq"], 2);
    assert!(out["results"][1].get("envelope").is_none(), "compact mode omits per-step envelope");
}

#[test]
fn test_desktop_sys_health_scope_and_read_only_without_desktop_ctrl() {
    assert!(super::is_read_only_tool("desktop_sys_health"));
    assert!(has_tool_scope("desktop_sys_health", &["desktop:read".into()]));
    assert!(!has_tool_scope("desktop_sys_health", &["pet:write".into()]));
    assert!(has_tool_scope("desktop_sys_health", &["desktop:read".into()]));
    assert!(!has_tool_scope("desktop_sys_health", &["pet:read".into()]));
    assert!(!has_tool_scope("desktop_sys_health", &["ws:read".into()]));

    let state = mk_state();
    // desktop_ctl is None by default in mk_state()
    let mut a = Map::new();
    a.insert("limit".into(), json!(5));
    let out = execute_tool(&state, "desktop_sys_health", &a, &["desktop:read".into()]);
    assert_eq!(out["ok"], true, "sys_health should work when desktop_ctrl is None: {out}");
    assert!(out["ram"]["totalMb"].as_u64().unwrap_or(0) > 0);
    assert!(out["topGroups"].is_array());
    assert!(out["startupEntries"].is_array());
}

#[test]
fn test_13c_no_privileged_ram_cleanup_startup_tools_in_mcp() {
    let forbidden = [
        "flush_ram", "ram_flush", "kill_process", "terminate_process",
        "toggle_startup", "startup_toggle", "clean_temp", "clean_cache", "shutdown_wsl",
    ];
    for name in forbidden {
        assert!(
            !super::is_read_only_tool(name),
            "forbidden privileged tool leaked into read-only list: {name}"
        );
        let state = mk_state();
        let res = execute_tool(&state, name, &Map::new(), &["pet:write".into()]);
        assert_eq!(res["ok"], false, "forbidden privileged tool must not execute: {name}");
    }
    assert!(super::is_read_only_tool("desktop_sys_health"));
    assert!(has_tool_scope("desktop_sys_health", &["desktop:read".into()]));
    assert!(!has_tool_scope("desktop_sys_health", &["pet:read".into()]));
}
