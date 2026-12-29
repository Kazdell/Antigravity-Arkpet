//! Fail-fast approval preflight for `mcp_execute` FFI calls.
//!
//! Returns an explicit fail-closed `PreflightVerdict` so malformed batch payloads,
//! unknown batch ops, or high-privilege tools (`desktop_start_reflex_session`, `agy_ask`)
//! can never silently fail-open (Sub-Plan 14P5-B9).

use std::path::PathBuf;

use serde_json::{Map, Value};

use crate::core::assistant::{
    default_workspace_cwd, path_git_write_guard, resolve_safe_path, PathAccessVerdict,
};

use super::super::workspace_tools::safety::check_command_needs_approval;
use super::super::McpState;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PreflightVerdict {
    Allow,
    RequireApproval { target: String, hint: String },
    Deny { reason: String },
}

fn res_to_verdict(res: Result<Option<(String, String)>, String>) -> PreflightVerdict {
    match res {
        Ok(Some((target, hint))) => PreflightVerdict::RequireApproval { target, hint },
        Ok(None) => PreflightVerdict::Allow,
        Err(reason) => PreflightVerdict::Deny { reason },
    }
}

pub(super) fn preflight_requires_approval(
    state: &McpState,
    tool: &str,
    args: &Map<String, Value>,
) -> PreflightVerdict {
    match tool {
        "ws_list_dir"
        | "ws_stat"
        | "ws_glob"
        | "ws_read_file"
        | "ws_search_text"
        | "ws_git_inspect"
        | "ws_write_file"
        | "ws_edit_file"
        | "ws_patch"
        | "ws_delete" => {
            let is_write = matches!(tool, "ws_write_file" | "ws_edit_file" | "ws_patch" | "ws_delete");
            let allow_default = matches!(tool, "ws_list_dir" | "ws_search_text" | "ws_git_inspect");
            let raw_path = args.get("path").and_then(|v| v.as_str());
            res_to_verdict(preflight_path_approval(state, tool, raw_path, allow_default, is_write))
        }
        "ws_move" => {
            let from = args.get("from").or_else(|| args.get("src")).and_then(|v| v.as_str());
            let to = args.get("to").or_else(|| args.get("dst")).and_then(|v| v.as_str());
            match preflight_path_approval(state, "ws_move", from, false, true) {
                Ok(None) => res_to_verdict(preflight_path_approval(state, "ws_move", to, false, true)),
                other => res_to_verdict(other),
            }
        }
        "ws_undo_edit" => {
            let op = args.get("op").or_else(|| args.get("action")).and_then(|v| v.as_str());
            if op == Some("restore") {
                let Some(target_path) = super::super::workspace_tools::lookup_undo_target_path(state, args) else {
                    return PreflightVerdict::Deny {
                        reason: "ws_undo_edit restore target could not be resolved".into(),
                    };
                };
                res_to_verdict(preflight_path_approval(state, "ws_undo_edit", Some(&target_path), false, true))
            } else {
                PreflightVerdict::Allow
            }
        }
        "ws_read_batch" => {
            let Some(ops) = args.get("ops").and_then(|v| v.as_array()) else {
                return PreflightVerdict::Deny {
                    reason: "ws_read_batch requires an 'ops' array".into(),
                };
            };
            for (idx, item) in ops.iter().enumerate() {
                let Some(obj) = item.as_object() else {
                    return PreflightVerdict::Deny {
                        reason: format!("ws_read_batch ops[{idx}] must be a JSON object"),
                    };
                };
                let op = obj.get("op").and_then(|v| v.as_str()).unwrap_or("");
                let sub_tool = match op {
                    "list_dir" => "ws_list_dir",
                    "read_file" => "ws_read_file",
                    "search_text" => "ws_search_text",
                    other => {
                        return PreflightVerdict::Deny {
                            reason: format!("ws_read_batch unsupported op '{other}' at ops[{idx}]"),
                        };
                    }
                };
                let allow_default = matches!(op, "list_dir" | "search_text");
                let raw_path = obj.get("path").and_then(|v| v.as_str());
                match preflight_path_approval(state, sub_tool, raw_path, allow_default, false) {
                    Ok(Some((target, hint))) => return PreflightVerdict::RequireApproval { target, hint },
                    Err(reason) => return PreflightVerdict::Deny { reason },
                    Ok(None) => {}
                }
            }
            PreflightVerdict::Allow
        }
        "ws_write_batch" => {
            let Some(ops) = args.get("ops").and_then(|v| v.as_array()) else {
                return PreflightVerdict::Deny {
                    reason: "ws_write_batch requires an 'ops' array".into(),
                };
            };
            for (idx, item) in ops.iter().enumerate() {
                let Some(obj) = item.as_object() else {
                    return PreflightVerdict::Deny {
                        reason: format!("ws_write_batch ops[{idx}] must be a JSON object"),
                    };
                };
                let op = obj.get("op").and_then(|v| v.as_str()).unwrap_or("");
                let sub_tool = match op {
                    "write" => "ws_write_file",
                    "edit" => "ws_edit_file",
                    other => {
                        return PreflightVerdict::Deny {
                            reason: format!("ws_write_batch unsupported op '{other}' at ops[{idx}]"),
                        };
                    }
                };
                let raw_path = obj.get("path").and_then(|v| v.as_str());
                match preflight_path_approval(state, sub_tool, raw_path, false, true) {
                    Ok(Some((target, hint))) => return PreflightVerdict::RequireApproval { target, hint },
                    Err(reason) => return PreflightVerdict::Deny { reason },
                    Ok(None) => {}
                }
            }
            PreflightVerdict::Allow
        }
        "ws_run_command" | "ws_job_start" => res_to_verdict(preflight_command_approval(state, tool, args)),
        "desktop_start_reflex_session" => {
            // Non-blocking ApprovalBroker handles live approval inside reflex_tools;
            // preflight explicitly recognizes it rather than falling through to `_` (14P5-B9).
            let target = args
                .get("target_hwnd")
                .and_then(|v| v.as_i64())
                .map(|h| format!("hwnd={h}"))
                .unwrap_or_else(|| "active_window".into());
            PreflightVerdict::RequireApproval {
                target,
                hint: "Local reflex sessions require explicit user approval; confirm the pending approval in Studio before retrying.".into(),
            }
        }
        "agy_ask" => {
            let target = args
                .get("conversation_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("agy_ask")
                .to_string();
            let prompt_ok = args
                .get("prompt")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.trim().is_empty());
            if !prompt_ok {
                PreflightVerdict::Deny {
                    reason: "agy_ask requires a non-empty 'prompt' string".into(),
                }
            } else {
                PreflightVerdict::RequireApproval {
                    target,
                    hint: "agy_ask delegates to an external Antigravity IDE agent and requires explicit approval.".into(),
                }
            }
        }
        _ => PreflightVerdict::Allow,
    }
}

fn preflight_path_approval(
    state: &McpState,
    tool: &str,
    raw_path: Option<&str>,
    allow_default_root: bool,
    is_write: bool,
) -> Result<Option<(String, String)>, String> {
    let ws = state.store.active_workspace();
    let roots: Vec<PathBuf> = ws
        .as_ref()
        .map(|w| w.roots.iter().map(PathBuf::from).collect())
        .unwrap_or_default();
    let effective_raw = match raw_path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => p.to_string(),
        None if allow_default_root => match default_workspace_cwd(&roots) {
            Some(p) => p.to_string_lossy().to_string(),
            None => return Err(format!("{tool}: no active workspace root configured")),
        },
        None => return Ok(None),
    };
    // L4-13: Fail-closed when resolve_safe_path returns Err instead of swallowing with .ok()?.
    let (resolved, verdict) = resolve_safe_path(&effective_raw, &roots)
        .map_err(|e| format!("{tool}: path resolution failed: {e}"))?;
    if verdict == PathAccessVerdict::HardDenied {
        return Err(format!("{tool}: path is outside permitted boundaries"));
    }
    let git_guard = if is_write { path_git_write_guard(&resolved) } else { None };
    if git_guard == Some("git_hooks") {
        return Err(format!("{tool}: writing to .git/hooks is prohibited"));
    }
    let target_str = resolved.to_string_lossy().to_string();
    let hint = format!("Call '{}' directly outside mcp_execute to approve this action.", tool);
    if git_guard == Some("git_config") {
        return Ok(Some((target_str, hint)));
    }
    let auto_allowed = match (verdict, ws.as_ref()) {
        (PathAccessVerdict::InsideWorkspace, Some(w)) => !is_write || w.allow_workspace_write,
        _ => false,
    };
    if auto_allowed {
        return Ok(None);
    }
    let ws_id = ws.as_ref().map(|w| w.id.as_str()).unwrap_or("");
    if !ws_id.is_empty() && state.store.matches_saved_allow(ws_id, tool, &target_str, "") {
        return Ok(None);
    }
    Ok(Some((target_str, hint)))
}

fn preflight_command_approval(
    state: &McpState,
    tool: &str,
    args: &Map<String, Value>,
) -> Result<Option<(String, String)>, String> {
    let cmd_str = args.get("command").and_then(|v| v.as_str()).unwrap_or("").trim();
    if cmd_str.is_empty() {
        return Ok(None);
    }
    let ws = state.store.active_workspace();
    let roots: Vec<PathBuf> = ws
        .as_ref()
        .map(|w| w.roots.iter().map(PathBuf::from).collect())
        .unwrap_or_default();
    let cwd_raw = match args.get("cwd").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => c.to_string(),
        None => match default_workspace_cwd(&roots) {
            Some(p) => p.to_string_lossy().to_string(),
            None => return Err(format!("{tool}: no active workspace root configured for cwd")),
        },
    };
    // L4-13/14: Fail-closed when cwd cannot be resolved, is HardDenied, or is not an existing directory.
    let (resolved_cwd, verdict) = resolve_safe_path(&cwd_raw, &roots)
        .map_err(|e| format!("{tool}: cwd resolution failed: {e}"))?;
    if verdict == PathAccessVerdict::HardDenied {
        return Err(format!("{tool}: cwd is outside permitted boundaries"));
    }
    if !resolved_cwd.is_dir() {
        return Err(format!("{tool}: cwd does not exist or is not a directory"));
    }
    let cwd_str = resolved_cwd.to_string_lossy().to_string();
    if !check_command_needs_approval(state, ws.as_ref(), verdict, cmd_str, &cwd_str) {
        return Ok(None);
    }
    let hint = format!(
        "Call '{}' directly outside mcp_execute or enable Allow Shell / Always Allow in Studio -> MCP.",
        tool
    );
    Ok(Some((cmd_str.to_string(), hint)))
}
