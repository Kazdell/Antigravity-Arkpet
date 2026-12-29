use std::fs;
use std::io::Write;
use std::cell::RefCell;
use std::path::{Path, PathBuf};

thread_local! {
    static ACTIVE_CALLER_SESSION: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// M1 (`L5-01`): RAII scope guard binding the real caller `session_id` on the current worker thread.
pub(in crate::bridges::mcp_server) struct SessionScopeGuard {
    prev: Option<String>,
}

impl SessionScopeGuard {
    pub(in crate::bridges::mcp_server) fn enter(session_id: &str) -> Self {
        let trimmed = session_id.trim();
        let next = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        };
        let prev = ACTIVE_CALLER_SESSION.with(|cell| cell.replace(next));
        Self { prev }
    }
}

impl Drop for SessionScopeGuard {
    fn drop(&mut self) {
        let prev = self.prev.take();
        ACTIVE_CALLER_SESSION.with(|cell| {
            let _ = cell.replace(prev);
        });
    }
}

/// Returns the active caller `session_id`, or mints an ephemeral per-call key (NEVER `"default"`).
pub(in crate::bridges::mcp_server) fn active_session_id_or_ephemeral() -> String {
    ACTIVE_CALLER_SESSION.with(|cell| {
        if let Some(sid) = cell.borrow().as_ref() {
            return sid.clone();
        }
        format!("ephem_{}", crate::core::assistant::random_urlsafe_token(10))
    })
}

pub(in crate::bridges::mcp_server) fn active_session_id_opt() -> Option<String> {
    ACTIVE_CALLER_SESSION.with(|cell| cell.borrow().clone())
}
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

const RENAME_RETRY_BACKOFFS_MS: &[u64] = &[20, 50, 100];

/// Returns true when a Windows/OS `fs::rename` failure is transient (AV/IDE lock: PermissionDenied, OS 5, OS 32) (P16).
pub(super) fn is_retryable_rename_err(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        return true;
    }
    matches!(err.raw_os_error(), Some(5) | Some(32))
}

pub(super) fn rename_with_retry(src: &Path, dst: &Path) -> std::io::Result<()> {
    let mut attempt = 0usize;
    loop {
        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(e) if attempt < RENAME_RETRY_BACKOFFS_MS.len() && is_retryable_rename_err(&e) => {
                std::thread::sleep(Duration::from_millis(RENAME_RETRY_BACKOFFS_MS[attempt]));
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Writes `bytes` to a sibling temp file then renames it over `path`, so an interrupted write never truncates the target.
pub(super) fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".arkpet_tmp_{}_{}", std::process::id(), seq));
    let result = (|| {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // L5-14/15/16: FILE_FLAG_OPEN_REPARSE_POINT prevents following a planted symlink/junction.
            opts.custom_flags(0x0020_0000);
        }
        let mut f = opts.open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        rename_with_retry(&tmp_path, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

#[cfg(windows)]
use std::os::windows::fs::MetadataExt;

use serde_json::{Map, Value};

use crate::core::assistant::{
    default_workspace_cwd, path_git_write_guard, resolve_safe_path,
    PathAccessVerdict, WorkspaceProject,
};

use super::super::McpState;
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

/// L5-14/15/16: Reject Windows ADS (`:` in component) and reserved device names (`CON`, `NUL`, `PRN`, `AUX`, `COM1..9`, `LPT1..9`).
pub(in crate::bridges::mcp_server) fn check_windows_path_hygiene(path: &Path) -> Result<(), String> {
    for comp in path.components() {
        if let std::path::Component::Normal(os_name) = comp {
            let name = os_name.to_string_lossy();
            if name.contains(':') {
                return Err(format!("ACCESS_DENIED: NTFS Alternate Data Stream path is not allowed: {}", path.display()));
            }
            let stem = name.split('.').next().unwrap_or("").trim_end_matches([' ', '.']).to_ascii_uppercase();
            let is_reserved = matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL"
                    | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
                    | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
            );
            if is_reserved {
                return Err(format!("ACCESS_DENIED: reserved Windows device name is not allowed: {}", path.display()));
            }
        }
    }
    Ok(())
}

pub(super) fn ensure_path_and_parent_safe(path: &Path) -> Result<(), String> {
    check_windows_path_hygiene(path)?;
    // L5-14/15/16: Walk every existing ancestor recursively to catch nested NTFS Junctions/reparse points.
    for anc in path.ancestors() {
        if anc.as_os_str().is_empty() {
            break;
        }
        ensure_not_symlink_or_reparse(anc)?;
    }
    Ok(())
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
    // P15: Non-blocking ApprovalBroker — returns APPROVAL_PENDING / USER_AWAY_APPROVAL_DEFERRED in <5ms
    // instead of pinning an MCP worker thread for 120s.
    let persist_ctx = if persist_rules && !ws_id.is_empty() {
        Some((std::sync::Arc::clone(&state.store), ws_id.to_string(), cwd.to_string()))
    } else {
        None
    };
    let approval_session_id = active_session_id_or_ephemeral();
    let res = state.approval_broker.submit_non_blocking(
        &state.cmd_tx,
        &approval_session_id,
        tool,
        target,
        cwd,
        detail,
        summary,
        persist_ctx,
        None,
    );
    if res.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        return Ok(());
    }
    let code = res.get("code").and_then(|v| v.as_str()).unwrap_or("APPROVAL_PENDING");
    if let Some(id) = res.get("approvalId").and_then(|v| v.as_str()) {
        Err(format!("{code}: poll api.ws.approvalStatus({{ approvalId: \"{id}\" }}) then retry"))
    } else {
        let err = res.get("error").and_then(|v| v.as_str()).unwrap_or("approval required");
        Err(format!("{code}: {err}"))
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
