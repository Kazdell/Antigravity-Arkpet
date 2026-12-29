//! MCP handlers for Local Reflex Engine (Sub-Plan 14C).
//!
//! QA P1: `desktop_start_reflex_session` uses non-blocking `state.approval_broker.submit_non_blocking`
//! (never blocks worker thread 25s on `ask_local_approval`), returning `APPROVAL_PENDING` + `approvalId`
//! immediately so the caller can poll `api.ws.approvalStatus` and retry once approved.

use serde_json::{json, Map, Value};

use crate::core::assistant::new_id;
use crate::core::desktop_control::reflex_engine::{
    reflex_session_status, start_live_reflex_session, stop_live_reflex_session, ReflexRule,
    ReflexSessionConfig,
};
use crate::core::desktop_control::reflex_policy::{
    enumerate_running_process_exes, is_pid_elevated, select_best_monitor,
    validate_reflex_target_with_snapshot, ReflexSessionBudget,
};
use crate::platform::desktop_ctl::dpi;
use crate::platform::desktop_ctl::reflex_vision::ColorBlobSpec;
use crate::platform::desktop_ctl::windows::{active_window_info, list_visible_windows};
use crate::platform::desktop_ctl::CaptureRect;

use super::parse::err_json;
use super::super::McpState;

fn parse_roi_arg(v: Option<&Value>) -> Option<CaptureRect> {
    let o = v.and_then(|x| x.as_object())?;
    let x = o.get("x").and_then(|v| v.as_i64())? as i32;
    let y = o.get("y").and_then(|v| v.as_i64())? as i32;
    let w = o.get("width").and_then(|v| v.as_u64()).filter(|&n| n > 0)? as u32;
    let h = o.get("height").and_then(|v| v.as_u64()).filter(|&n| n > 0)? as u32;
    Some(CaptureRect::new(x, y, w, h))
}

pub(super) fn parse_reflex_rule(args: &Map<String, Value>) -> Result<ReflexRule, String> {
    let rule = args.get("rule").and_then(|v| v.as_object());
    let kind = rule
        .and_then(|r| r.get("kind"))
        .and_then(|v| v.as_str())
        .unwrap_or("color_blob");
    match kind {
        "diff_trigger" => {
            let threshold = rule
                .and_then(|r| r.get("threshold"))
                .and_then(|v| v.as_u64())
                .unwrap_or(24)
                .min(255) as u8;
            // L5-28: Reject NaN/Inf before clamp (f64::NAN.clamp(...) stays NaN).
            let min_changed_pct = match rule.and_then(|r| r.get("min_changed_pct")) {
                None | Some(Value::Null) => 1.0,
                Some(v) => match v.as_f64() {
                    Some(n) if n.is_finite() => n.clamp(0.05, 100.0),
                    _ => return Err("min_changed_pct must be a finite number".into()),
                },
            };
            Ok(ReflexRule::DiffTrigger { threshold, min_changed_pct })
        }
        "color_blob" => {
            let rgb_arr = rule
                .and_then(|r| r.get("target_rgb"))
                .and_then(|v| v.as_array());
            let target_rgb = if let Some(a) = rgb_arr.filter(|a| a.len() == 3) {
                [
                    a[0].as_u64().unwrap_or(255).min(255) as u8,
                    a[1].as_u64().unwrap_or(64).min(255) as u8,
                    a[2].as_u64().unwrap_or(64).min(255) as u8,
                ]
            } else {
                [255, 64, 64]
            };
            let spec = ColorBlobSpec {
                target_rgb,
                tolerance: rule.and_then(|r| r.get("tolerance")).and_then(|v| v.as_u64()).unwrap_or(36).min(255) as u8,
                stride: rule.and_then(|r| r.get("stride")).and_then(|v| v.as_u64()).unwrap_or(2).clamp(1, 2) as u32,
                // L5-25: Bounds-check u64 BEFORE narrowing cast to u32.
                min_area_px: {
                    let raw = rule.and_then(|r| r.get("min_area_px")).and_then(|v| v.as_u64()).unwrap_or(16);
                    if raw > u32::MAX as u64 {
                        return Err("min_area_px exceeds u32 maximum".into());
                    }
                    raw.max(1) as u32
                },
                max_area_px: {
                    let raw = rule.and_then(|r| r.get("max_area_px")).and_then(|v| v.as_u64()).unwrap_or(200_000);
                    if raw > u32::MAX as u64 {
                        return Err("max_area_px exceeds u32 maximum".into());
                    }
                    raw.max(16) as u32
                },
                sort_by_area: rule.and_then(|r| r.get("sort_by_area")).and_then(|v| v.as_bool()).unwrap_or(false),
            };
            Ok(ReflexRule::ColorBlob(spec))
        }
        "template_match" => {
            // L5-25: Validate u64 bounds BEFORE narrowing to u32 so (1<<32)+4 cannot truncate to 4.
            let raw_tw = rule.and_then(|r| r.get("tw")).and_then(|v| v.as_u64()).unwrap_or(0);
            let raw_th = rule.and_then(|r| r.get("th")).and_then(|v| v.as_u64()).unwrap_or(0);
            if raw_tw == 0 || raw_th == 0 || raw_tw > 48 || raw_th > 48 {
                return Err("template_match requires 1..=48 tw and th".into());
            }
            let tw = raw_tw as u32;
            let th = raw_th as u32;
            let bytes: Vec<u8> = rule
                .and_then(|r| r.get("template_bgra"))
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_u64()).map(|n| n.min(255) as u8).collect())
                .unwrap_or_default();
            let expected = (tw as usize) * (th as usize) * 4;
            if bytes.len() != expected {
                return Err(format!("template_bgra length {} != expected {}", bytes.len(), expected));
            }
            let max_sad = rule.and_then(|r| r.get("max_sad")).and_then(|v| v.as_u64()).unwrap_or(5_000);
            Ok(ReflexRule::TemplateMatch { tpl_bgra: bytes, tw, th, max_sad })
        }
        other => Err(format!("Unsupported reflex rule kind: {other}")),
    }
}

pub(super) fn tool_start_reflex_session(state: &McpState, args: &Map<String, Value>) -> Value {
    let Some(ctrl) = state.desktop_ctrl() else {
        return err_json("UNAVAILABLE", "Desktop control is not initialised");
    };
    if !ctrl.status().remote_enabled {
        return err_json("REMOTE_DISABLED", "Remote desktop control is disabled");
    }

    let visible = list_visible_windows(64);
    let target_win = if let Some(hwnd) = args.get("target_hwnd").and_then(|v| v.as_i64()) {
        visible.iter().find(|w| w.hwnd == hwnd as isize).cloned()
    } else {
        active_window_info()
    };
    let Some(win) = target_win else {
        return err_json("INVALID_TARGET_WINDOW", "target_hwnd not found among visible windows");
    };

    let running_exes: Vec<String> = visible.iter().map(|w| w.exe.clone()).collect();
    let elevated = is_pid_elevated(win.pid);
    if let Err(err) = validate_reflex_target_with_snapshot(
        &win.exe,
        elevated,
        &running_exes,
        enumerate_running_process_exes(),
    ) {
        return err_json(err.code(), &err.to_string());
    }

    let req_roi = parse_roi_arg(args.get("roi"));
    let max_dur = args.get("max_duration_ms").and_then(|v| v.as_u64());
    // L5-25: Bounds-check max_actions_per_sec and max_total_actions BEFORE narrowing to u32.
    let max_aps = match args.get("max_actions_per_sec").and_then(|v| v.as_u64()) {
        Some(n) if n > u32::MAX as u64 => return err_json("BAD_ARGS", "max_actions_per_sec exceeds u32 maximum"),
        other => other.map(|n| n as u32),
    };
    let max_total = match args.get("max_total_actions").and_then(|v| v.as_u64()) {
        Some(n) if n > u32::MAX as u64 => return err_json("BAD_ARGS", "max_total_actions exceeds u32 maximum"),
        other => other.map(|n| n as u32),
    };
    let budget = match ReflexSessionBudget::clamped(win.hwnd, win.bounds, req_roi, max_dur, max_aps, max_total) {
        Ok(b) => b,
        Err(err) => return err_json(err.code(), &err.to_string()),
    };

    let rule = match parse_reflex_rule(args) {
        Ok(r) => r,
        Err(m) => return err_json("BAD_ARGS", &m),
    };
    let dry_run = args.get("dry_run").and_then(|v| v.as_bool()).unwrap_or(false);
    let tick_ms = args.get("tick_ms").and_then(|v| v.as_u64()).unwrap_or(10).clamp(4, 50);

    // QA P1: Non-blocking ApprovalBroker — returns APPROVAL_PENDING + approvalId in <5ms.
    let target_label = format!("{} (hwnd={})", win.exe, win.hwnd);
    let args_digest = format!(
        "hwnd={},roi={}x{}@{},{},dur={},aps={},dry={}",
        win.hwnd, budget.roi.width, budget.roi.height, budget.roi.x, budget.roi.y,
        budget.max_duration_ms, budget.max_actions_per_sec, dry_run
    );
    let summary = format!("Start Local Reflex Session on {}", win.exe);
    let detail = format!(
        "Target: {} ({}) | ROI: {}x{} @ ({},{}) | Max: {}ms, {} act/s | Kill-Switch: ESC",
        win.title, win.exe, budget.roi.width, budget.roi.height, budget.roi.x, budget.roi.y,
        budget.max_duration_ms, budget.max_actions_per_sec
    );
    let caller_sid = crate::bridges::mcp_server::workspace_tools::safety::active_session_id_or_ephemeral();
    let appr = state.approval_broker.submit_non_blocking(
        &state.cmd_tx,
        &caller_sid,
        "desktop_start_reflex_session",
        &target_label,
        &args_digest,
        &detail,
        &summary,
        None,
        None,
    );
    if appr.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return appr;
    }

    let monitors = match dpi::enum_monitors() {
        Ok(m) => m,
        Err(e) => return err_json("CAPTURE_FAILED", &e.to_string()),
    };
    let mon_id = args.get("monitor_id").and_then(|v| v.as_str());
    let Some(monitor) = select_best_monitor(&monitors, mon_id, budget.roi).cloned() else {
        return err_json("MONITOR_NOT_FOUND", "target monitor not found");
    };

    let session_id = new_id("rfx");
    let cfg = ReflexSessionConfig {
        session_id: session_id.clone(),
        budget: budget.clone(),
        rule,
        dry_run,
        tick_ms,
    };
    match start_live_reflex_session(cfg, monitor) {
        Ok(_) => json!({
            "ok": true,
            "sessionId": session_id,
            "approved": true,
            "maxDurationMs": budget.max_duration_ms,
            "maxActionsPerSec": budget.max_actions_per_sec,
            "dryRun": dry_run,
            "killSwitch": "ESC",
        }),
        Err(msg) => err_json("REFLEX_START_FAILED", &msg),
    }
}

pub(super) fn tool_reflex_status(args: &Map<String, Value>) -> Value {
    let sid = args.get("session_id").or_else(|| args.get("sessionId")).and_then(|v| v.as_str());
    match reflex_session_status(sid) {
        Some(st) => json!({ "ok": true, "status": st.to_json() }),
        None => json!({ "ok": true, "status": { "state": "idle" } }),
    }
}

pub(super) fn tool_stop_reflex_session(args: &Map<String, Value>) -> Value {
    let sid = args.get("session_id").or_else(|| args.get("sessionId")).and_then(|v| v.as_str());
    match stop_live_reflex_session(sid) {
        Some(st) => json!({ "ok": true, "stopped": true, "status": st.to_json() }),
        None => json!({ "ok": true, "stopped": false, "status": { "state": "idle" } }),
    }
}
