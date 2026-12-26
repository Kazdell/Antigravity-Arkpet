use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Writes `bytes` to a sibling temp file then renames it over `path`, so an interrupted write never truncates the target.
pub(super) fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".arkpet_tmp_{}_{}", std::process::id(), seq));
    let result = (|| {
        let mut f = fs::File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

#[cfg(windows)]
use std::os::windows::fs::MetadataExt;

use serde_json::{json, Map, Value};

use crate::core::assistant::{
    default_workspace_cwd, new_id, now_epoch_f64, path_git_write_guard, resolve_safe_path,
    tool_supports_folder_rule, PathAccessVerdict, WorkspaceProject,
};

use super::super::{McpPetCommand, McpState};
use super::{active_workspace_and_roots, auth_err_verdict, truncate_chars};

fn is_meta_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    if meta.file_attributes() & 0x0400 != 0 {
        return true;
    }
    false
}

pub(super) fn is_reparse_or_symlink(entry: &fs::DirEntry, ft: &fs::FileType) -> bool {
    if ft.is_symlink() {
        return true;
    }
    #[cfg(windows)]
    if let Ok(meta) = fs::symlink_metadata(entry.path()) {
        return is_meta_reparse_or_symlink(&meta);
    }
    false
}

fn ensure_not_symlink_or_reparse(p: &Path) -> Result<(), String> {
    if let Ok(meta) = fs::symlink_metadata(p) {
        if is_meta_reparse_or_symlink(&meta) {
            return Err(format!(
                "ACCESS_DENIED: symlink or reparse point is not allowed: {}",
                p.display()
            ));
        }
    }
    Ok(())
}

pub(super) fn ensure_path_and_parent_safe(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        ensure_not_symlink_or_reparse(parent)?;
    }
    ensure_not_symlink_or_reparse(path)
}

#[allow(clippy::too_many_arguments)]
fn request_approval(
    state: &McpState,
    ws_id: &str,
    tool: &str,
    target: &str,
    cwd: &str,
    detail: &str,
    summary: &str,
    persist_rules: bool,
) -> Result<(), String> {
    let (reply_tx, reply_rx) = std::sync::mpsc::channel::<String>();
    let now = now_epoch_f64();
    let payload = json!({
        "id": new_id("mcp_appr"),
        "tool": tool,
        "target": target,
        "detail": detail,
        "summary": summary,
        "kind": "risky",
        "source": "mcp",
        "forcePrompt": true,
        "createdAt": now * 1000.0,
        "expiresAt": (now + 115.0) * 1000.0,
    });
    if state
        .cmd_tx
        .send(McpPetCommand::RequestApproval { payload, reply_tx })
        .is_err()
    {
        return Err("Approval channel unavailable".to_string());
    }
    match reply_rx.recv_timeout(Duration::from_secs(120)) {
        Ok(dec) if dec == "allow" => Ok(()),
        Ok(dec) if dec == "allow_always" => {
            if persist_rules && !ws_id.is_empty() {
                let _ = state.store.add_saved_allow_rule(ws_id, tool, target, cwd);
            }
            Ok(())
        }
        Ok(dec) if dec == "allow_folder" => {
            if persist_rules && !ws_id.is_empty() {
                let rule_target = if tool_supports_folder_rule(tool) {
                    let p = Path::new(target);
                    let folder_str = if p.is_dir() {
                        target.to_string()
                    } else {
                        p.parent()
                            .map(|parent| parent.to_string_lossy().to_string())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| target.to_string())
                    };
                    let trimmed = folder_str.trim_end_matches(['\\', '/']);
                    if trimmed.len() <= 2 && trimmed.ends_with(':') {
                        target.to_string()
                    } else {
                        format!("{trimmed}\\*")
                    }
                } else {
                    target.to_string()
                };
                let _ = state.store.add_saved_allow_rule(ws_id, tool, &rule_target, cwd);
            }
            Ok(())
        }
        Ok(_) => Err("ACCESS_DENIED: user denied the request".to_string()),
        Err(_) => Err("ACCESS_DENIED: approval timed out".to_string()),
    }
}

fn resolve_effective_raw_path(
    raw_path: Option<&str>,
    roots: &[PathBuf],
    allow_default_root: bool,
) -> Result<String, String> {
    if let Some(p) = raw_path.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(p.to_string());
    }
    if !allow_default_root {
        return Err("path is required".to_string());
    }
    default_workspace_cwd(roots)
        .map(|r| r.to_string_lossy().to_string())
        .ok_or_else(|| {
            "No active workspace root configured. Provide an explicit path or select a Project in Studio -> Workspaces."
                .to_string()
        })
}

fn is_path_auto_allowed(verdict: PathAccessVerdict, ws: Option<&WorkspaceProject>, is_write: bool) -> bool {
    match (verdict, ws) {
        (PathAccessVerdict::InsideWorkspace, Some(w)) => !is_write || w.allow_workspace_write,
        _ => false,
    }
}

pub(super) fn authorize_path_tool(
    state: &McpState,
    tool: &str,
    raw_path: Option<&str>,
    allow_default_root: bool,
    is_write: bool,
) -> Result<(PathBuf, &'static str), String> {
    let (ws, roots) = active_workspace_and_roots(state);
    let effective_raw = resolve_effective_raw_path(raw_path, &roots, allow_default_root)?;

    let (resolved, verdict) = resolve_safe_path(&effective_raw, &roots)?;
    if verdict == PathAccessVerdict::HardDenied {
        return Err("ACCESS_DENIED: protected sensitive path".to_string());
    }
    let git_guard = if is_write { path_git_write_guard(&resolved) } else { None };
    if git_guard == Some("git_hooks") {
        return Err("ACCESS_DENIED: writing to .git/hooks is blocked".to_string());
    }
    let target_str = resolved.to_string_lossy().to_string();
    let ws_id = ws.as_ref().map(|w| w.id.as_str()).unwrap_or("");
    if git_guard == Some("git_config") {
        let summary = format!("MCP {} -> {}", tool, target_str);
        let detail = format!("HIGH RISK: Modifying .git/config requires explicit approval: {target_str}");
        request_approval(state, ws_id, tool, &target_str, "", &detail, &summary, false)?;
        return Ok((resolved, "approved"));
    }
    if is_path_auto_allowed(verdict, ws.as_ref(), is_write) {
        return Ok((resolved, "auto"));
    }

    if !ws_id.is_empty() && state.store.matches_saved_allow(ws_id, tool, &target_str, "") {
        return Ok((resolved, "auto"));
    }

    let summary = format!("MCP {} -> {}", tool, target_str);
    let detail = if verdict == PathAccessVerdict::OutsideWorkspace {
        format!("Path outside active workspace: {}", target_str)
    } else {
        format!("Workspace write requires approval: {}", target_str)
    };
    request_approval(state, ws_id, tool, &target_str, "", &detail, &summary, true)?;
    Ok((resolved, "approved"))
}

pub(super) fn resolve_command_cwd(
    args: &Map<String, Value>,
    roots: &[PathBuf],
) -> Result<(PathBuf, PathAccessVerdict), (String, &'static str)> {
    let cwd_raw = match args.get("cwd").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => c.to_string(),
        None => default_workspace_cwd(roots)
            .map(|r| r.to_string_lossy().to_string())
            .ok_or_else(|| {
                (
                    "No active workspace cwd. Provide explicit cwd or configure a Project in Studio -> Workspaces."
                        .to_string(),
                    "error",
                )
            })?,
    };
    let (resolved_cwd, verdict) = resolve_safe_path(&cwd_raw, roots).map_err(|e| (e, "error"))?;
    if verdict == PathAccessVerdict::HardDenied {
        return Err(("ACCESS_DENIED: protected sensitive path".to_string(), "denied"));
    }
    if !resolved_cwd.is_dir() {
        return Err((format!("cwd is not a directory: {}", resolved_cwd.display()), "error"));
    }
    Ok((resolved_cwd, verdict))
}

/// Single source of truth for whether executing `cmd_str` in `cwd_str` requires manual approval.
/// Evaluates `allow_workspace_shell` and `matches_saved_allow`.
pub(crate) fn check_command_needs_approval(
    state: &McpState,
    ws: Option<&WorkspaceProject>,
    verdict: PathAccessVerdict,
    cmd_str: &str,
    cwd_str: &str,
) -> bool {
    let auto_allowed = verdict == PathAccessVerdict::InsideWorkspace
        && ws.is_some_and(|w| w.allow_workspace_shell);
    let ws_id = ws.map(|w| w.id.as_str()).unwrap_or("");
    let saved_allowed = !ws_id.is_empty()
        && state
            .store
            .matches_saved_allow(ws_id, "ws_run_command", cmd_str, cwd_str);
    !(auto_allowed || saved_allowed)
}

pub(super) fn authorize_command(
    state: &McpState,
    ws: Option<&WorkspaceProject>,
    verdict: PathAccessVerdict,
    cmd_str: &str,
    cwd_str: &str,
) -> Result<&'static str, (String, &'static str)> {
    if !check_command_needs_approval(state, ws, verdict, cmd_str, cwd_str) {
        return Ok("auto");
    }
    let ws_id = ws.map(|w| w.id.as_str()).unwrap_or("");
    let (cmd_preview, _) = truncate_chars(cmd_str, 80);
    let summary = format!("MCP shell in {}: {}", cwd_str, cmd_preview);
    let detail = format!("cwd: {}\ncommand: {}", cwd_str, cmd_str);
    request_approval(state, ws_id, "ws_run_command", cmd_str, cwd_str, &detail, &summary, true)
        .map(|()| "approved")
        .map_err(|e| {
            let v = auth_err_verdict(&e);
            (e, v)
        })
}
