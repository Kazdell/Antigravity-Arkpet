//! Desktop namespace SDK descriptors, JS bindings, and timeout clamping for Code Mode.
//!
//! Pure leaf module (zero imports from `registry.rs`) to prevent module cycles while keeping
//! `registry.rs` and `bindings.rs` well under 770 LOC.

use serde_json::{json, Map, Value};

#[derive(Clone, Copy)]
pub(super) struct DesktopMethodSpec {
    pub(super) name: &'static str,
    pub(super) sig: &'static str,
    pub(super) keywords: &'static str,
    pub(super) scope_extra: &'static str,
}

pub(super) const DESKTOP_METHODS: &[DesktopMethodSpec] = &[
    DesktopMethodSpec {
        name: "status",
        sig: "status(): {state:string,remoteEnabled:boolean};",
        keywords: "screen remote control session desktop status",
        scope_extra: "desktop:read",
    },
    DesktopMethodSpec {
        name: "observe",
        sig: "observe(a?:{include_image?:boolean,auto_start?:boolean,roi?:any,format?:\"png\"|\"jpeg\",quality?:number}): {envelope:any,windows:any[]};",
        keywords: "screenshot capture screen observe desktop roi jpeg dxgi",
        scope_extra: "desktop:read",
    },
    DesktopMethodSpec {
        name: "inspectUi",
        sig: "inspectUi(a?:{query?:string,role?:string}): {elements:any[]};",
        keywords: "uia dom button element inspect ui",
        scope_extra: "desktop:read",
    },
    DesktopMethodSpec {
        name: "windows",
        sig: "windows(a?:{query?:string}): {windows:any[]};",
        keywords: "hwnd list window desktop",
        scope_extra: "desktop:read",
    },
    DesktopMethodSpec {
        name: "session",
        sig: "session(a:{op:\"start\"|\"resume\"|\"stop\"|\"status\",observe?:boolean}): any;",
        keywords: "control start stop resume session desktop",
        scope_extra: "desktop:write",
    },
    DesktopMethodSpec {
        name: "act",
        sig: "act(a:{envelope:any,action?:any,semantic?:any}): any;",
        keywords: "click type key scroll drag desktop act",
        scope_extra: "desktop:write",
    },
    DesktopMethodSpec {
        name: "clickAndVerify",
        sig: "clickAndVerify(a:{envelope:any,action:any,wait?:any,verify?:any}): {ok:boolean,changed:boolean,elapsedMs:number,uiDelta?:any,snapshotJpegBase64?:string};",
        keywords: "click double_click type_text hotkey wait verify compound uia pixel desktop",
        scope_extra: "desktop:write",
    },
    DesktopMethodSpec {
        name: "waitForChange",
        sig: "waitForChange(a:{kind?:\"pixel_change\"|\"ui_element\",roi?:any,min_changed_pct?:number,timeout_ms?:number,poll_ms?:number,hwnd?:number,name?:string,control_type?:string}): {ok:boolean,changed:boolean,elapsedMs:number};",
        keywords: "wait pixel change dirty uia element poll desktop",
        scope_extra: "desktop:write",
    },
    DesktopMethodSpec {
        name: "focusWindow",
        sig: "focusWindow(a:{query:string}): {ok:boolean};",
        keywords: "foreground activate focus window",
        scope_extra: "desktop:write",
    },
    DesktopMethodSpec {
        name: "openUrl",
        sig: "openUrl(a:{url:string}): {ok:boolean};",
        keywords: "browser launch open url",
        scope_extra: "desktop:write",
    },
    DesktopMethodSpec {
        name: "sysHealth",
        sig: "sysHealth(a?:{limit?:number}): {ok:boolean,ram:any,topProcesses:any[]};",
        keywords: "ram memory standby wsl process health desktop",
        scope_extra: "desktop:read",
    },
    DesktopMethodSpec {
        name: "startReflexSession",
        sig: "startReflexSession(a:{target_hwnd?:number,roi?:any,rule?:any,max_duration_ms?:number,max_actions_per_sec?:number,dry_run?:boolean}): {ok:boolean,sessionId?:string,approvalId?:string};",
        keywords: "reflex local loop fast capture killswitch start desktop",
        scope_extra: "desktop:write",
    },
    DesktopMethodSpec {
        name: "reflexStatus",
        sig: "reflexStatus(a?:{session_id?:string}): {ok:boolean,status:any};",
        keywords: "reflex telemetry status fps latency desktop",
        scope_extra: "desktop:read",
    },
    DesktopMethodSpec {
        name: "stopReflexSession",
        sig: "stopReflexSession(a?:{session_id?:string}): {ok:boolean,stopped:boolean};",
        keywords: "reflex stop cancel abort killswitch desktop",
        scope_extra: "desktop:write",
    },
    DesktopMethodSpec {
        name: "annotate",
        sig: "annotate(a:{shapes:any[],ttl_ms?:number}): {ok:boolean};",
        keywords: "overlay highlight box draw annotate",
        scope_extra: "desktop:write",
    },
];

pub(super) fn desktop_tool_to_method(tool_name: &str) -> Option<&'static str> {
    Some(match tool_name {
        "desktop_status" => "status",
        "desktop_sys_health" => "sysHealth",
        "desktop_observe" => "observe",
        "desktop_inspect_ui" => "inspectUi",
        "desktop_windows" => "windows",
        "desktop_session" => "session",
        "desktop_act" => "act",
        "desktop_click_and_verify" => "clickAndVerify",
        "desktop_wait_for_change" => "waitForChange",
        "desktop_focus_window" => "focusWindow",
        "desktop_open_url" => "openUrl",
        "desktop_start_reflex_session" => "startReflexSession",
        "desktop_reflex_status" => "reflexStatus",
        "desktop_stop_reflex_session" => "stopReflexSession",
        "overlay_annotate" => "annotate",
        _ => return None,
    })
}

pub(super) const DESKTOP_API_JS: &str = r#"      status: __invoke("desktop_status"),
      sysHealth: __invoke("desktop_sys_health"),
      observe: __invoke("desktop_observe"),
      inspectUi: __invoke("desktop_inspect_ui"),
      windows: __invoke("desktop_windows"),
      session: __invoke("desktop_session"),
      act: __invoke("desktop_act"),
      clickAndVerify: __invoke("desktop_click_and_verify"),
      waitForChange: __invoke("desktop_wait_for_change"),
      focusWindow: __invoke("desktop_focus_window"),
      openUrl: __invoke("desktop_open_url"),
      startReflexSession: __invoke("desktop_start_reflex_session"),
      reflexStatus: __invoke("desktop_reflex_status"),
      stopReflexSession: __invoke("desktop_stop_reflex_session"),
      annotate: __invoke("overlay_annotate"),"#;

/// Clamps compound desktop wait timeouts to `min(timeout_ms, remaining_request_deadline, 10_000)`.
pub(super) fn clamp_desktop_blocking_timeout(tool: &str, args: &mut Map<String, Value>, rem_secs: u64) -> bool {
    let cap_ms = rem_secs.saturating_mul(1_000).clamp(16, 10_000);
    match tool {
        "desktop_wait_for_change" => {
            let req = args.get("timeout_ms").and_then(|v| v.as_u64()).unwrap_or(2_000);
            args.insert("timeout_ms".into(), json!(req.min(cap_ms).max(16)));
            args.insert("remaining_deadline_ms".into(), json!(cap_ms));
            true
        }
        "desktop_click_and_verify" => {
            args.insert("remaining_deadline_ms".into(), json!(cap_ms));
            if let Some(wait) = args.get_mut("wait").and_then(|v| v.as_object_mut()) {
                let req = wait.get("timeout_ms").and_then(|v| v.as_u64()).unwrap_or(2_000);
                wait.insert("timeout_ms".into(), json!(req.min(cap_ms).max(16)));
            }
            true
        }
        "desktop_observe" => {
            args.insert("remaining_deadline_ms".into(), json!(cap_ms));
            if let Some(req) = args.get("timeout_ms").and_then(|v| v.as_u64()) {
                args.insert("timeout_ms".into(), json!(req.min(cap_ms).max(16)));
            }
            true
        }
        "desktop_start_reflex_session" => {
            args.insert("remaining_deadline_ms".into(), json!(cap_ms));
            let req = args.get("max_duration_ms").and_then(|v| v.as_u64()).unwrap_or(cap_ms);
            args.insert("max_duration_ms".into(), json!(req.min(cap_ms).max(100)));
            true
        }
        _ => false,
    }
}
