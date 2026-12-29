use super::*;
use crate::core::assistant::{new_id, AssistantStore};
use crate::core::desktop_control::{ApprovalPrompter, ControlConfig, OverlaySink, Win32Backend};
use std::sync::mpsc;

struct NoOverlay;
impl OverlaySink for NoOverlay {
    fn show(&self, _: CaptureRect, _: &[OverlayShape], _: u64) {}
    fn clear(&self) {}
    fn set_hidden_for_capture(&self, _: bool) {}
}
struct Pending;
impl ApprovalPrompter for Pending {
    fn request_approval(&self, _: &str, _: &str, _: &str, _: &std::sync::atomic::AtomicBool) -> Result<(), String> {
        Err("APPROVAL_PENDING: waiting for local approval".into())
    }
}

fn test_state_with(remote: bool) -> McpState {
    let dir = std::env::temp_dir().join(format!("rust_pet_desk_test_{}", new_id("m")));
    let _ = std::fs::create_dir_all(&dir);
    let (tx, _rx) = mpsc::channel();
    let state = McpState::new_for_test(Arc::new(AssistantStore::load(&dir)), tx);
    let cfg = ControlConfig { remote_enabled: remote, ..ControlConfig::default() };
    let ctrl = DesktopController::new(Box::new(Win32Backend::default()), Arc::new(NoOverlay), Arc::new(Pending), cfg);
    *super::super::lock_mutex(&state.desktop_ctl) = Some(Arc::new(ctrl));
    state
}

fn test_state() -> McpState {
    test_state_with(false)
}

fn args(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

#[test]
fn test_desktop_session_and_remote_disabled() {
    let state = test_state();
    let r = execute_desktop_tool(&state, "desktop_session", &args(json!({ "op": "status" })), true);
    assert_eq!(r["ok"], true);
    assert_eq!(r["status"]["remoteEnabled"], false);
    assert_eq!(r["status"]["state"], "ready");
    assert!(r["status"]["sessionId"].is_null());
    assert!(r["status"]["pauseReason"].is_null());

    let env = json!({ "sessionId": "s", "generationId": 1, "observationId": 1, "sceneRevision": 1, "seq": 1 });
    let act = args(json!({ "envelope": env, "action": { "type": "move", "x": 0.5, "y": 0.5 } }));
    let r = execute_desktop_tool(&state, "desktop_act", &act, true);
    assert_eq!(r["code"], "REMOTE_DISABLED");

    let ov = args(json!({ "shapes": [{ "type": "label", "x": 0.1, "y": 0.1, "text": "hi" }] }));
    assert_eq!(execute_desktop_tool(&state, "overlay_annotate", &ov, true)["code"], "REMOTE_DISABLED");
    assert_eq!(execute_desktop_tool(&state, "overlay_annotate", &args(json!({ "shapes": [] })), true)["ok"], true);
    for t in ["desktop_observe", "desktop_windows", "desktop_inspect_ui"] {
        assert_eq!(execute_desktop_tool(&state, t, &Map::new(), true)["code"], "REMOTE_DISABLED", "{t}");
    }
    let focus = args(json!({ "query": "notepad" }));
    assert_eq!(execute_desktop_tool(&state, "desktop_focus_window", &focus, true)["code"], "REMOTE_DISABLED");
    let open = args(json!({ "url": "https://example.com" }));
    assert_eq!(execute_desktop_tool(&state, "desktop_open_url", &open, true)["code"], "REMOTE_DISABLED");
    let r = execute_desktop_tool(&state, "desktop_session", &args(json!({ "op": "start", "observe": true })), true);
    assert_eq!(r["code"], "REMOTE_DISABLED");
    assert_eq!(execute_desktop_tool(&state, "desktop_session", &args(json!({ "op": "resume" })), true)["ok"], false);
}

#[test]
fn test_desktop_status_tool() {
    let state = test_state();
    let r = execute_desktop_tool(&state, "desktop_status", &Map::new(), false);
    assert_eq!(r["ok"], true);
    assert_eq!(r["status"]["state"], "ready");
    assert!(r["status"]["sessionId"].is_null());
    assert_eq!(r["status"]["actionsDone"], 0);
}

#[test]
fn test_open_url_blocks_bad_scheme_when_remote_on() {
    let state = test_state_with(true);
    let r = execute_desktop_tool(&state, "desktop_open_url", &args(json!({ "url": "file:///c:/x" })), true);
    assert_eq!(r["code"], "BLOCKED");
    let r = execute_desktop_tool(&state, "desktop_open_url", &Map::new(), true);
    assert_eq!(r["code"], "BAD_ARGS");
}

#[test]
fn test_observe_auto_start_needs_write_scope() {
    let state = test_state_with(true);
    let r = execute_desktop_tool(&state, "desktop_observe", &args(json!({ "auto_start": true })), false);
    assert_eq!(r["code"], "ACCESS_DENIED");
}

#[test]
fn test_resume_approval_pending_code() {
    let state = test_state_with(true);
    let ctrl = state.desktop_ctrl().unwrap();
    ctrl.begin_session("desk_t", 1).unwrap();
    ctrl.pause_with_reason("pointer_moved").unwrap();
    let r = execute_desktop_tool(&state, "desktop_session", &args(json!({ "op": "resume" })), true);
    assert_eq!(r["ok"], false);
    assert_eq!(r["code"], "APPROVAL_PENDING");
    assert_eq!(r["pendingApproval"], true);
    assert_eq!(r["pauseReason"], "pointer_moved");
    assert!(r["hint"].is_string());
}

#[test]
fn test_observe_note_by_state() {
    let mut st = ControlStatus {
        state: SessionState::Paused,
        remote_enabled: true,
        session_id: String::new(),
        generation_id: 0,
        scene_revision: 0,
        observation_id: None,
        last_seq: 0,
        actions_done: 0,
        pause_reason: Some("escape".into()),
    };
    let n = observe_note(&st, true).unwrap();
    assert!(n.contains("escape") && n.contains("resume"));
    st.state = SessionState::Ready;
    assert!(observe_note(&st, true).unwrap().contains("auto_start"));
    st.state = SessionState::Running;
    assert!(observe_note(&st, true).is_none());
}

#[test]
fn test_rich_mcp_content_and_typed_schema() {
    let v = with_rich_content(json!({ "ok": true }), &[1, 2, 3]);
    let c = v["_mcpContent"].as_array().unwrap();
    assert_eq!(c[0]["type"], "image");
    assert_eq!(c[0]["mimeType"], "image/png");
    assert_eq!(c[0]["data"], B64.encode([1u8, 2, 3]));
    assert_eq!(c[1]["type"], "text");

    let schema = desktop_tools_schema();
    let tools = schema.as_array().unwrap();
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(
        names,
        [
            "desktop_status", "desktop_observe", "desktop_windows", "desktop_inspect_ui", "desktop_focus_window",
            "desktop_open_url", "desktop_act", "overlay_annotate", "desktop_session", "desktop_click_and_verify", "desktop_wait_for_change", "desktop_start_reflex_session", "desktop_reflex_status", "desktop_stop_reflex_session", "desktop_sys_health"
        ]
    );
    for t in tools {
        assert!(t["inputSchema"].is_object());
        assert!(t["description"].as_str().unwrap().len() < 400, "descriptions stay concise");
    }
    let act = &tools[6]["inputSchema"]["properties"];
    assert_eq!(act["action"]["oneOf"].as_array().unwrap().len(), 7);
    assert_eq!(act["semantic"]["oneOf"].as_array().unwrap().len(), 6);
    assert_eq!(act["action"]["oneOf"][1]["properties"]["button"]["enum"], json!(["left", "right", "middle"]));
    assert_eq!(tools[7]["inputSchema"]["properties"]["shapes"]["items"]["oneOf"].as_array().unwrap().len(), 4);
}

#[test]
fn test_summarize_desktop_tool_and_bounds() {
    let click = args(json!({ "action": { "type": "click", "x": 0.25, "y": 0.75 } }));
    assert_eq!(summarize_desktop_tool("desktop_act", &click, &json!({})), "click (0.25,0.75)");
    let focus = args(json!({ "query": "Visual Studio Code" }));
    assert_eq!(summarize_desktop_tool("desktop_focus_window", &focus, &json!({})), "focus \"Visual Studio Code\"");
    let obs = summarize_desktop_tool("desktop_observe", &Map::new(), &json!({ "monitor": { "imageWidth": 1280, "imageHeight": 720 } }));
    assert_eq!(obs, "1280x720");
}

#[test]
fn test_parse_action_and_shape_validation() {
    assert!(parse_action(&args(json!({ "type": "move", "x": 0.5, "y": 0.5 }))).is_ok());
    assert!(parse_action(&args(json!({ "type": "scroll", "x": 0.2, "y": 0.3, "delta": -3 }))).is_ok());
    assert!(parse_action(&args(json!({ "type": "click", "x": 0.1, "y": 0.1, "button": "bogus" }))).is_err());
    assert!(parse_shape(&json!({ "type": "circle", "x": 0.5, "y": 0.5, "radiusPx": 24 })).is_ok());
    assert!(parse_shape(&json!({ "type": "triangle", "x": 0.5 })).is_err());

    assert!(parse_semantic(&args(json!({ "type": "click_ui", "query": "Thêm", "role": "button", "exact": true }))).is_ok());
    assert!(parse_semantic(&args(json!({ "type": "wait_ui", "role": "edit", "gone": true, "timeoutMs": 99999 }))).is_ok());
    assert!(parse_semantic(&args(json!({ "type": "fill_ui", "role": "edit", "text": "hello", "submitQuery": "Lưu", "waitSubmitGoneMs": 3000 }))).is_ok());
    assert!(parse_semantic(&args(json!({ "type": "fill_ui", "role": "edit" }))).is_err());
}
