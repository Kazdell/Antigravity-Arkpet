//! Workspace & Shell MCP Tools with Project-Scoped Policy & Approval Gate.

use std::collections::VecDeque;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::fs::MetadataExt;
#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
#[cfg(windows)]
use std::os::windows::process::CommandExt;

use serde_json::{json, Map, Value};

use crate::core::assistant::{
    default_workspace_cwd, new_id, now_epoch_f64, path_is_hard_denied, resolve_safe_path,
    PathAccessVerdict, WorkspaceProject,
};

use super::{McpPetCommand, McpState};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", "dist", "build"];
const MAX_READ_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SEARCH_FILE_BYTES: u64 = 1024 * 1024;
const MAX_SEARCH_FILES: usize = 2_000;
const MAX_SEARCH_DURATION: Duration = Duration::from_secs(8);
const MAX_READ_LINES: usize = 400;
const MAX_READ_CHARS: usize = 24_000;
const MAX_CMD_OUTPUT_CHARS: usize = 16_000;
const MAX_CMD_PIPE_BYTES: usize = 32_768;
const MAX_WS_CMD_INFLIGHT: usize = 3;
const MAX_WS_SEARCH_INFLIGHT: usize = 4;

struct WsInflightGuard<'a>(&'a AtomicUsize);

impl Drop for WsInflightGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_ws_slot(counter: &AtomicUsize, limit: usize) -> Option<WsInflightGuard<'_>> {
    counter
        .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
            (cur < limit).then_some(cur + 1)
        })
        .ok()
        .map(|_| WsInflightGuard(counter))
}

pub(super) fn workspace_tools_schema() -> Value {
    json!([
        {
            "name": "ws_project_info",
            "description": "Get the active Desktop Pet Workspace Project info (name, id, roots, permissions, saved allow rules).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "ws_list_dir",
            "description": "List files and directories inside a workspace folder (skips .git, node_modules, target, dist, build).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory path (defaults to active workspace first root)." },
                    "max_depth": { "type": "integer", "description": "Max recursion depth 1..=5 (default 2)." },
                    "limit": { "type": "integer", "description": "Max entries to return 1..=500 (default 200)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "ws_read_file",
            "description": "Read a UTF-8 text file with optional 1-based line range (capped at 400 lines / 24k chars).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path to read." },
                    "start_line": { "type": "integer", "description": "1-based start line (default 1)." },
                    "end_line": { "type": "integer", "description": "1-based inclusive end line." }
                },
                "required": ["path"],
                "additionalProperties": false
            }
        },
        {
            "name": "ws_search_text",
            "description": "Search for a text substring across files in a directory (skips .git, node_modules, target, dist, build).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Text substring to search for." },
                    "path": { "type": "string", "description": "Root directory or file to search (defaults to active workspace first root)." },
                    "case_sensitive": { "type": "boolean", "description": "Case-sensitive match (default false)." },
                    "limit": { "type": "integer", "description": "Max matching lines 1..=200 (default 50)." }
                },
                "required": ["query"],
                "additionalProperties": false
            }
        },
        {
            "name": "ws_write_file",
            "description": "Create or overwrite a UTF-8 file (creates parent directories if needed).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Target file path." },
                    "content": { "type": "string", "description": "Full UTF-8 content to write." }
                },
                "required": ["path", "content"],
                "additionalProperties": false
            }
        },
        {
            "name": "ws_edit_file",
            "description": "Replace exact target text with replacement in a file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Target file path." },
                    "target": { "type": "string", "description": "Exact existing text to replace." },
                    "replacement": { "type": "string", "description": "Replacement text." },
                    "replace_all": { "type": "boolean", "description": "Replace all occurrences instead of requiring a unique match (default false)." }
                },
                "required": ["path", "target", "replacement"],
                "additionalProperties": false
            }
        },
        {
            "name": "ws_run_command",
            "description": "Execute a PowerShell command in a working directory (timeout <= 30s, output <= 16 KB).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "PowerShell command to execute." },
                    "cwd": { "type": "string", "description": "Working directory (defaults to active workspace first root)." },
                    "timeout_secs": { "type": "integer", "description": "Timeout in seconds 1..=30 (default 15)." }
                },
                "required": ["command"],
                "additionalProperties": false
            }
        }
    ])
}

pub(super) fn execute_workspace_tool(state: &McpState, name: &str, args: &Map<String, Value>) -> Value {
    let (res, target, verdict) = match name {
        "ws_project_info" => {
            let r = tool_ws_project_info(state);
            let v = if r.get("ok") == Some(&Value::Bool(true)) { "auto" } else { "error" };
            (r, String::new(), v)
        }
        "ws_list_dir" => tool_ws_list_dir(state, args),
        "ws_read_file" => tool_ws_read_file(state, args),
        "ws_search_text" => tool_ws_search_text(state, args),
        "ws_write_file" => tool_ws_write_file(state, args),
        "ws_edit_file" => tool_ws_edit_file(state, args),
        "ws_run_command" => tool_ws_run_command(state, args),
        _ => (
            json!({ "ok": false, "error": format!("Unknown workspace tool: {}", name) }),
            String::new(),
            "error",
        ),
    };
    state.record_tool_log(name, &target, verdict);
    res
}

fn truncate_chars(s: &str, max_chars: usize) -> (String, bool) {
    if let Some((idx, _)) = s.char_indices().nth(max_chars) {
        (s[..idx].to_string(), true)
    } else {
        (s.to_string(), false)
    }
}

fn is_skipped_dir_name(name: &str) -> bool {
    SKIP_DIRS.iter().any(|d| name.eq_ignore_ascii_case(d))
}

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

fn is_reparse_or_symlink(entry: &fs::DirEntry, ft: &fs::FileType) -> bool {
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
            return Err(format!("ACCESS_DENIED: symlink or reparse point is not allowed: {}", p.display()));
        }
    }
    Ok(())
}

fn ensure_path_and_parent_safe(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        ensure_not_symlink_or_reparse(parent)?;
    }
    ensure_not_symlink_or_reparse(path)
}

fn active_workspace_and_roots(state: &McpState) -> (Option<WorkspaceProject>, Vec<PathBuf>) {
    let ws = state.store.active_workspace();
    let roots = ws
        .as_ref()
        .map(|w| w.roots.iter().map(PathBuf::from).collect())
        .unwrap_or_default();
    (ws, roots)
}

fn auth_err_verdict(err: &str) -> &'static str {
    if err.starts_with("ACCESS_DENIED:") {
        "denied"
    } else {
        "error"
    }
}

fn request_approval(
    state: &McpState,
    ws_id: &str,
    tool: &str,
    target: &str,
    cwd: &str,
    detail: &str,
    summary: &str,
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
            if !ws_id.is_empty() {
                let _ = state.store.add_saved_allow_rule(ws_id, tool, target, cwd);
            }
            Ok(())
        }
        Ok(dec) if dec == "allow_folder" => {
            if !ws_id.is_empty() {
                let rule_target = if matches!(tool, "ws_list_dir" | "ws_read_file" | "ws_search_text") {
                    let p = Path::new(target);
                    let folder_str = if p.is_dir() {
                        target.to_string()
                    } else {
                        p.parent()
                            .map(|parent| parent.to_string_lossy().to_string())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| target.to_string())
                    };
                    format!("{}\\*", folder_str.trim_end_matches(['\\', '/']))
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

fn authorize_path_tool(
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
    if is_path_auto_allowed(verdict, ws.as_ref(), is_write) {
        return Ok((resolved, "auto"));
    }

    let ws_id = ws.as_ref().map(|w| w.id.as_str()).unwrap_or("");
    let target_str = resolved.to_string_lossy().to_string();
    if !ws_id.is_empty() && state.store.matches_saved_allow(ws_id, tool, &target_str, "") {
        return Ok((resolved, "auto"));
    }

    let summary = format!("MCP {} -> {}", tool, target_str);
    let detail = if verdict == PathAccessVerdict::OutsideWorkspace {
        format!("Path outside active workspace: {}", target_str)
    } else {
        format!("Workspace write requires approval: {}", target_str)
    };
    request_approval(state, ws_id, tool, &target_str, "", &detail, &summary)?;
    Ok((resolved, "approved"))
}

fn tool_ws_project_info(state: &McpState) -> Value {
    match state.store.active_workspace() {
        Some(ws) => json!({
            "ok": true,
            "hasActiveWorkspace": true,
            "workspace": ws,
        }),
        None => json!({
            "ok": true,
            "hasActiveWorkspace": false,
            "message": "No active Workspace Project configured. Please open Desktop Pet Studio -> Workspaces to create or select a Project.",
        }),
    }
}

fn collect_dir_children(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    limit: usize,
    root: &Path,
    entries: &mut Vec<Value>,
    queue: &mut VecDeque<(PathBuf, usize)>,
) -> bool {
    let Ok(rd) = fs::read_dir(dir) else { return false };
    let mut children: Vec<_> = rd.filter_map(Result::ok).collect();
    children.sort_by_key(|e| e.file_name());

    for entry in children {
        let fpath = entry.path();
        if path_is_hard_denied(&fpath) {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        if is_reparse_or_symlink(&entry, &ft) {
            continue;
        }
        let is_dir = ft.is_dir();
        if is_dir && is_skipped_dir_name(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let rel = fpath.strip_prefix(root).unwrap_or(&fpath).to_string_lossy().replace('\\', "/");
        let size = if is_dir { 0 } else { entry.metadata().map(|m| m.len()).unwrap_or(0) };
        entries.push(json!({ "path": rel, "kind": if is_dir { "dir" } else { "file" }, "size": size }));
        if entries.len() >= limit {
            return true;
        }
        if is_dir && depth + 1 < max_depth {
            queue.push_back((fpath, depth + 1));
        }
    }
    false
}

fn tool_ws_list_dir(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let raw_path = args.get("path").and_then(|v| v.as_str());
    let log_target = raw_path.unwrap_or("").to_string();
    let (root, auth_verdict) = match authorize_path_tool(state, "ws_list_dir", raw_path, true, false) {
        Ok(res) => res,
        Err(e) => return (json!({ "ok": false, "error": e }), log_target, auth_err_verdict(&e)),
    };
    if !root.is_dir() {
        return (
            json!({ "ok": false, "error": format!("Not a directory: {}", root.display()) }),
            root.to_string_lossy().to_string(),
            "error",
        );
    }

    let max_depth = args.get("max_depth").and_then(|v| v.as_u64()).unwrap_or(2).clamp(1, 5) as usize;
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(200).clamp(1, 500) as usize;

    let mut entries = Vec::new();
    let mut queue = VecDeque::new();
    queue.push_back((root.clone(), 0usize));
    let mut truncated = false;

    while let Some((dir, depth)) = queue.pop_front() {
        if collect_dir_children(&dir, depth, max_depth, limit, &root, &mut entries, &mut queue) {
            truncated = true;
            break;
        }
    }

    (
        json!({
            "ok": true,
            "root": root.to_string_lossy(),
            "count": entries.len(),
            "truncated": truncated,
            "entries": entries,
        }),
        root.to_string_lossy().to_string(),
        auth_verdict,
    )
}

fn tool_ws_read_file(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let raw_path = args.get("path").and_then(|v| v.as_str());
    let log_target = raw_path.unwrap_or("").to_string();
    let (path, auth_verdict) = match authorize_path_tool(state, "ws_read_file", raw_path, false, false) {
        Ok(res) => res,
        Err(e) => return (json!({ "ok": false, "error": e }), log_target, auth_err_verdict(&e)),
    };
    let path_str = path.to_string_lossy().to_string();
    let Ok(meta) = fs::metadata(&path) else {
        return (json!({ "ok": false, "error": format!("File not found: {}", path.display()) }), path_str, "error");
    };
    if !meta.is_file() {
        return (json!({ "ok": false, "error": format!("Not a file: {}", path.display()) }), path_str, "error");
    }
    if meta.len() > MAX_READ_FILE_BYTES {
        return (
            json!({
                "ok": false,
                "error": format!("File too large ({} bytes > {} byte limit); use ws_search_text.", meta.len(), MAX_READ_FILE_BYTES),
            }),
            path_str,
            "error",
        );
    }

    if let Err(e) = ensure_path_and_parent_safe(&path) {
        return (json!({ "ok": false, "error": e }), path_str, "denied");
    }
    let content = match fs::read_to_string(&path) {
        Ok(c) => c,
        Err(e) => return (json!({ "ok": false, "error": format!("Failed to read UTF-8 file: {}", e) }), path_str, "error"),
    };

    let all_lines: Vec<&str> = content.lines().collect();
    let total_lines = all_lines.len();
    let start_line = args.get("start_line").and_then(|v| v.as_u64()).unwrap_or(1).max(1) as usize;
    let req_end = args
        .get("end_line")
        .and_then(|v| v.as_u64())
        .map(|e| e as usize)
        .unwrap_or(start_line.saturating_add(MAX_READ_LINES - 1));
    let end_line = req_end.min(start_line.saturating_add(MAX_READ_LINES - 1)).min(total_lines);

    let slice = if start_line <= total_lines && start_line <= end_line {
        all_lines[start_line - 1..end_line].join("\n")
    } else {
        String::new()
    };
    let (bounded, chars_truncated) = truncate_chars(&slice, MAX_READ_CHARS);

    (
        json!({
            "ok": true,
            "path": path_str,
            "startLine": start_line,
            "endLine": end_line,
            "totalLines": total_lines,
            "truncated": chars_truncated || (end_line < total_lines && args.get("end_line").is_none()),
            "content": bounded,
        }),
        path.to_string_lossy().to_string(),
        auth_verdict,
    )
}

fn search_in_file(
    file_path: &Path,
    base_root: &Path,
    query: &str,
    query_lower: &str,
    case_sensitive: bool,
    limit: usize,
    matches: &mut Vec<Value>,
) {
    let Ok(meta) = fs::metadata(file_path) else { return };
    if !meta.is_file() || meta.len() > MAX_SEARCH_FILE_BYTES {
        return;
    }
    let Ok(mut f) = fs::File::open(file_path) else { return };
    let mut probe = [0u8; 512];
    let Ok(n) = f.read(&mut probe) else { return };
    if probe[..n].contains(&0) {
        return;
    }
    let Ok(text) = fs::read_to_string(file_path) else { return };
    let rel = file_path
        .strip_prefix(base_root)
        .unwrap_or(file_path)
        .to_string_lossy()
        .replace('\\', "/");

    for (idx, line) in text.lines().enumerate() {
        let hit = if case_sensitive {
            line.contains(query)
        } else {
            line.to_ascii_lowercase().contains(query_lower)
        };
        if hit {
            let (snippet, _) = truncate_chars(line.trim_end(), 240);
            matches.push(json!({
                "file": rel,
                "line": idx + 1,
                "text": snippet,
            }));
            if matches.len() >= limit {
                return;
            }
        }
    }
}

struct SearchCtx<'a> {
    root: &'a Path,
    query: &'a str,
    query_lower: &'a str,
    case_sensitive: bool,
    limit: usize,
    max_files: usize,
    max_duration: Duration,
    started: Instant,
}

fn scan_dir_entries(
    dir: &Path,
    ctx: &SearchCtx<'_>,
    files_scanned: &mut usize,
    matches: &mut Vec<Value>,
    queue: &mut VecDeque<PathBuf>,
) -> bool {
    let Ok(rd) = fs::read_dir(dir) else { return false };
    let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if ctx.started.elapsed() >= ctx.max_duration || *files_scanned >= ctx.max_files {
            return true;
        }
        let fpath = entry.path();
        if path_is_hard_denied(&fpath) {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        if is_reparse_or_symlink(&entry, &ft) {
            continue;
        }
        if ft.is_dir() {
            if !is_skipped_dir_name(&entry.file_name().to_string_lossy()) {
                queue.push_back(fpath);
            }
        } else {
            *files_scanned += 1;
            search_in_file(&fpath, ctx.root, ctx.query, ctx.query_lower, ctx.case_sensitive, ctx.limit, matches);
            if matches.len() >= ctx.limit {
                return false;
            }
        }
    }
    false
}

fn search_dir_bounded(
    root: &Path,
    query: &str,
    query_lower: &str,
    case_sensitive: bool,
    limit: usize,
    max_files: usize,
    max_duration: Duration,
) -> (Vec<Value>, usize, bool) {
    let mut matches = Vec::new();
    let mut files_scanned = 0usize;
    let mut budget_exhausted = false;
    let ctx = SearchCtx {
        root,
        query,
        query_lower,
        case_sensitive,
        limit,
        max_files,
        max_duration,
        started: Instant::now(),
    };
    let mut queue = VecDeque::new();
    queue.push_back(root.to_path_buf());

    while let Some(dir) = queue.pop_front() {
        if ctx.started.elapsed() >= ctx.max_duration || files_scanned >= ctx.max_files {
            budget_exhausted = true;
            break;
        }
        if scan_dir_entries(&dir, &ctx, &mut files_scanned, &mut matches, &mut queue) {
            budget_exhausted = true;
            break;
        }
        if matches.len() >= limit {
            break;
        }
    }

    (matches, files_scanned, budget_exhausted)
}

fn tool_ws_search_text(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let Some(_slot) = try_acquire_ws_slot(&state.ws_search_inflight, MAX_WS_SEARCH_INFLIGHT) else {
        return (
            json!({ "ok": false, "error": "BUSY: too many concurrent workspace searches; retry shortly" }),
            String::new(),
            "error",
        );
    };
    let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
    if query.is_empty() {
        return (json!({ "ok": false, "error": "query is required" }), String::new(), "error");
    }
    let raw_path = args.get("path").and_then(|v| v.as_str());
    let log_target = raw_path.filter(|s| !s.trim().is_empty()).unwrap_or(query).to_string();
    let (root, auth_verdict) = match authorize_path_tool(state, "ws_search_text", raw_path, true, false) {
        Ok(res) => res,
        Err(e) => return (json!({ "ok": false, "error": e }), log_target, auth_err_verdict(&e)),
    };
    let case_sensitive = args.get("case_sensitive").and_then(|v| v.as_bool()).unwrap_or(false);
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(50).clamp(1, 200) as usize;
    let query_lower = query.to_ascii_lowercase();

    let (matches, files_scanned, budget_exhausted) = if root.is_file() {
        let mut m = Vec::new();
        let base = root.parent().unwrap_or(&root);
        search_in_file(&root, base, query, &query_lower, case_sensitive, limit, &mut m);
        (m, 1usize, false)
    } else if root.is_dir() {
        search_dir_bounded(
            &root,
            query,
            &query_lower,
            case_sensitive,
            limit,
            MAX_SEARCH_FILES,
            MAX_SEARCH_DURATION,
        )
    } else {
        return (
            json!({ "ok": false, "error": format!("Path not found: {}", root.display()) }),
            root.to_string_lossy().to_string(),
            "error",
        );
    };

    let mut body = json!({
        "ok": true,
        "root": root.to_string_lossy(),
        "count": matches.len(),
        "filesScanned": files_scanned,
        "truncated": matches.len() >= limit || budget_exhausted,
        "matches": matches,
    });
    if budget_exhausted {
        if let Some(obj) = body.as_object_mut() {
            obj.insert(
                "note".into(),
                json!("Search budget reached; pass a narrower 'path' subfolder to search deeper."),
            );
        }
    }

    (
        body,
        root.to_string_lossy().to_string(),
        auth_verdict,
    )
}

fn tool_ws_write_file(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let raw_path = args.get("path").and_then(|v| v.as_str());
    let log_target = raw_path.unwrap_or("").to_string();
    let Some(content) = args.get("content").and_then(|v| v.as_str()) else {
        return (json!({ "ok": false, "error": "content is required" }), log_target, "error");
    };
    let (path, auth_verdict) = match authorize_path_tool(state, "ws_write_file", raw_path, false, true) {
        Ok(res) => res,
        Err(e) => return (json!({ "ok": false, "error": e }), log_target, auth_err_verdict(&e)),
    };
    let path_str = path.to_string_lossy().to_string();
    if let Err(e) = ensure_path_and_parent_safe(&path) {
        return (json!({ "ok": false, "error": e }), path_str, "denied");
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(e) = fs::create_dir_all(parent) {
                return (
                    json!({ "ok": false, "error": format!("Failed to create parent dirs: {}", e) }),
                    path_str,
                    "error",
                );
            }
        }
    }
    if let Err(e) = ensure_path_and_parent_safe(&path) {
        return (json!({ "ok": false, "error": e }), path_str, "denied");
    }
    match fs::write(&path, content.as_bytes()) {
        Ok(()) => (
            json!({ "ok": true, "path": path_str, "bytesWritten": content.len() }),
            path.to_string_lossy().to_string(),
            auth_verdict,
        ),
        Err(e) => (
            json!({ "ok": false, "error": format!("Failed to write file: {}", e) }),
            path_str,
            "error",
        ),
    }
}

fn tool_ws_edit_file(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let raw_path = args.get("path").and_then(|v| v.as_str());
    let log_target = raw_path.unwrap_or("").to_string();
    let target = args.get("target").and_then(|v| v.as_str()).unwrap_or("");
    if target.is_empty() {
        return (json!({ "ok": false, "error": "target is required" }), log_target, "error");
    }
    let Some(replacement) = args.get("replacement").and_then(|v| v.as_str()) else {
        return (json!({ "ok": false, "error": "replacement is required" }), log_target, "error");
    };
    let replace_all = args.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false);

    let (path, auth_verdict) = match authorize_path_tool(state, "ws_edit_file", raw_path, false, true) {
        Ok(res) => res,
        Err(e) => return (json!({ "ok": false, "error": e }), log_target, auth_err_verdict(&e)),
    };
    let path_str = path.to_string_lossy().to_string();
    let Ok(meta) = fs::metadata(&path) else {
        return (json!({ "ok": false, "error": format!("File not found: {}", path.display()) }), path_str, "error");
    };
    if meta.len() > MAX_READ_FILE_BYTES {
        return (json!({ "ok": false, "error": "File too large to edit (> 2 MB)" }), path_str, "error");
    }
    if let Err(e) = ensure_path_and_parent_safe(&path) {
        return (json!({ "ok": false, "error": e }), path_str, "denied");
    }
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => return (json!({ "ok": false, "error": format!("Failed to read file: {}", e) }), path_str, "error"),
    };
    let count = text.matches(target).count();
    if count == 0 {
        return (json!({ "ok": false, "error": "Target text not found in file" }), path_str, "error");
    }
    if count > 1 && !replace_all {
        return (
            json!({
                "ok": false,
                "error": format!("Target matched {} times; provide more context or set replace_all: true", count),
            }),
            path_str,
            "error",
        );
    }
    let updated = if replace_all {
        text.replace(target, replacement)
    } else {
        text.replacen(target, replacement, 1)
    };
    if let Err(e) = ensure_path_and_parent_safe(&path) {
        return (json!({ "ok": false, "error": e }), path_str, "denied");
    }
    match fs::write(&path, updated.as_bytes()) {
        Ok(()) => (
            json!({ "ok": true, "path": path_str, "replacements": if replace_all { count } else { 1 } }),
            path.to_string_lossy().to_string(),
            auth_verdict,
        ),
        Err(e) => (
            json!({ "ok": false, "error": format!("Failed to write file: {}", e) }),
            path_str,
            "error",
        ),
    }
}

type BoundedPipe = (std::thread::JoinHandle<()>, Arc<Mutex<Vec<u8>>>);

/// Drains `reader` until EOF while capping stored bytes at `MAX_CMD_PIPE_BYTES`
/// so large child outputs never trigger premature broken-pipe failures.
fn spawn_bounded_pipe_reader<R: Read + Send + 'static>(mut reader: R) -> BoundedPipe {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let buf_w = Arc::clone(&buf);
    let jh = std::thread::spawn(move || {
        let mut tmp = [0u8; 4096];
        let mut captured = 0usize;
        loop {
            match reader.read(&mut tmp) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if captured < MAX_CMD_PIPE_BYTES {
                        let take = n.min(MAX_CMD_PIPE_BYTES - captured);
                        let mut g = buf_w.lock().unwrap_or_else(|e| e.into_inner());
                        g.extend_from_slice(&tmp[..take]);
                        captured += take;
                    }
                }
            }
        }
    });
    (jh, buf)
}

#[cfg(windows)]
struct ChildJobGuard {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl ChildJobGuard {
    /// Creates a Windows Job Object configured to kill all descendant processes on close.
    fn attach(child: &std::process::Child) -> Option<Self> {
        use std::mem::size_of;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok_info = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            let proc_handle = child.as_raw_handle() as windows_sys::Win32::Foundation::HANDLE;
            if ok_info == 0 || AssignProcessToJobObject(job, proc_handle) == 0 {
                CloseHandle(job);
                return None;
            }
            Some(Self { handle: job })
        }
    }

    fn terminate(&self) {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        unsafe {
            let _ = TerminateJobObject(self.handle, 1);
        }
    }
}

#[cfg(windows)]
impl Drop for ChildJobGuard {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

fn resolve_command_cwd(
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

fn authorize_command(
    state: &McpState,
    ws: Option<&WorkspaceProject>,
    verdict: PathAccessVerdict,
    cmd_str: &str,
    cwd_str: &str,
) -> Result<&'static str, (String, &'static str)> {
    let auto_allowed = verdict == PathAccessVerdict::InsideWorkspace
        && ws.is_some_and(|w| w.allow_workspace_shell);
    let ws_id = ws.map(|w| w.id.as_str()).unwrap_or("");
    if auto_allowed || (!ws_id.is_empty() && state.store.matches_saved_allow(ws_id, "ws_run_command", cmd_str, cwd_str)) {
        return Ok("auto");
    }
    let (cmd_preview, _) = truncate_chars(cmd_str, 80);
    let summary = format!("MCP shell in {}: {}", cwd_str, cmd_preview);
    let detail = format!("cwd: {}\ncommand: {}", cwd_str, cmd_str);
    request_approval(state, ws_id, "ws_run_command", cmd_str, cwd_str, &detail, &summary)
        .map(|()| "approved")
        .map_err(|e| {
            let v = auth_err_verdict(&e);
            (e, v)
        })
}

fn run_powershell_bounded(
    cmd_str: &str,
    exec_cwd: &Path,
    cwd_str: &str,
    timeout_secs: u64,
    auth_verdict: &'static str,
) -> (Value, &'static str) {
    let mut command = Command::new("powershell");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", cmd_str])
        .current_dir(exec_cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);

    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => return (json!({ "ok": false, "error": format!("Failed to spawn powershell: {}", e) }), "error"),
    };

    #[cfg(windows)]
    let job_guard = ChildJobGuard::attach(&child);

    let out_pipe = child.stdout.take().map(spawn_bounded_pipe_reader);
    let err_pipe = child.stderr.take().map(spawn_bounded_pipe_reader);

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    #[cfg(windows)]
                    if let Some(ref job) = job_guard {
                        job.terminate();
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => break None,
        }
    };
    #[cfg(windows)]
    drop(job_guard);

    let take_pipe = |pipe: Option<BoundedPipe>| -> String {
        let Some((jh, buf)) = pipe else { return String::new() };
        let _ = jh.join();
        let g = buf.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&g).into_owned()
    };

    let (stdout, out_trunc) = truncate_chars(&take_pipe(out_pipe), MAX_CMD_OUTPUT_CHARS);
    let (stderr, err_trunc) = truncate_chars(&take_pipe(err_pipe), MAX_CMD_OUTPUT_CHARS);

    if timed_out {
        return (
            json!({
                "ok": false,
                "error": format!("Command timed out after {}s", timeout_secs),
                "cwd": cwd_str,
                "stdout": stdout,
                "stderr": stderr,
            }),
            "error",
        );
    }

    let exit_code = status.and_then(|s| s.code()).unwrap_or(-1);
    let ok = exit_code == 0;
    (
        json!({
            "ok": ok,
            "exitCode": exit_code,
            "cwd": cwd_str,
            "truncated": out_trunc || err_trunc,
            "stdout": stdout,
            "stderr": stderr,
        }),
        if ok { auth_verdict } else { "error" },
    )
}

fn tool_ws_run_command(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let Some(_slot) = try_acquire_ws_slot(&state.ws_cmd_inflight, MAX_WS_CMD_INFLIGHT) else {
        return (
            json!({ "ok": false, "error": "BUSY: max 3 concurrent workspace commands active; retry shortly" }),
            String::new(),
            "error",
        );
    };
    let cmd_str = args.get("command").and_then(|v| v.as_str()).unwrap_or("").trim();
    if cmd_str.is_empty() {
        return (json!({ "ok": false, "error": "command is required" }), String::new(), "error");
    }
    let log_target = cmd_str.to_string();
    let timeout_secs = args.get("timeout_secs").and_then(|v| v.as_u64()).unwrap_or(15).clamp(1, 30);

    let (ws, roots) = active_workspace_and_roots(state);
    let (resolved_cwd, verdict) = match resolve_command_cwd(args, &roots) {
        Ok(res) => res,
        Err((msg, v)) => return (json!({ "ok": false, "error": msg }), log_target, v),
    };

    let cwd_str = resolved_cwd.to_string_lossy().to_string();
    let auth_verdict = match authorize_command(state, ws.as_ref(), verdict, cmd_str, &cwd_str) {
        Ok(v) => v,
        Err((msg, v)) => return (json!({ "ok": false, "error": msg }), log_target, v),
    };

    let exec_cwd = match cwd_str.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => resolved_cwd,
    };
    let (res, final_verdict) = run_powershell_bounded(cmd_str, &exec_cwd, &cwd_str, timeout_secs, auth_verdict);
    (res, log_target, final_verdict)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::assistant::{new_id, AssistantStore};
    use std::sync::{mpsc, Arc};

    fn setup_ws_test() -> (PathBuf, PathBuf, Arc<AssistantStore>, McpState, mpsc::Receiver<McpPetCommand>) {
        let base = std::env::temp_dir().join(format!("rust_pet_ws_test_{}", new_id("w")));
        let data_dir = base.join("data");
        let ws_dir = base.join("project");
        let _ = fs::create_dir_all(&data_dir);
        let _ = fs::create_dir_all(&ws_dir);
        let store = Arc::new(AssistantStore::load(&data_dir));
        let ws = store.create_workspace("TestProj", Some(&ws_dir.to_string_lossy())).unwrap();
        let _ = store.update_workspace_flags(&ws.id, Some(true), Some(true));
        let (tx, rx) = mpsc::channel();
        let state = McpState::new_for_test(Arc::clone(&store), tx);
        (base, ws_dir, store, state, rx)
    }

    #[test]
    fn test_workspace_file_tools_and_hard_deny() {
        let (base, ws_dir, _store, state, _rx) = setup_ws_test();

        let info = execute_workspace_tool(&state, "ws_project_info", &Map::new());
        assert_eq!(info["ok"], true);
        assert_eq!(info["hasActiveWorkspace"], true);

        let file_path = ws_dir.join("hello.txt");
        let mut wargs = Map::new();
        wargs.insert("path".into(), json!(file_path.to_string_lossy()));
        wargs.insert("content".into(), json!("line1\nhello world\nline3\n"));
        let wres = execute_workspace_tool(&state, "ws_write_file", &wargs);
        assert_eq!(wres["ok"], true);

        let mut eargs = Map::new();
        eargs.insert("path".into(), json!(file_path.to_string_lossy()));
        eargs.insert("target".into(), json!("hello world"));
        eargs.insert("replacement".into(), json!("rust pet"));
        let eres = execute_workspace_tool(&state, "ws_edit_file", &eargs);
        assert_eq!(eres["ok"], true);

        let mut rargs = Map::new();
        rargs.insert("path".into(), json!(file_path.to_string_lossy()));
        let rres = execute_workspace_tool(&state, "ws_read_file", &rargs);
        assert_eq!(rres["ok"], true);
        assert!(rres["content"].as_str().unwrap().contains("rust pet"));

        let mut sargs = Map::new();
        sargs.insert("query".into(), json!("rust pet"));
        let sres = execute_workspace_tool(&state, "ws_search_text", &sargs);
        assert_eq!(sres["ok"], true);
        assert_eq!(sres["count"], 1);

        let lres = execute_workspace_tool(&state, "ws_list_dir", &Map::new());
        assert_eq!(lres["ok"], true);
        assert!(lres["count"].as_u64().unwrap() >= 1);

        let env_path = ws_dir.join(".env");
        fs::write(&env_path, b"SECRET_TOKEN=top_secret_xyz").unwrap();

        let lres_with_env = execute_workspace_tool(&state, "ws_list_dir", &Map::new());
        assert_eq!(lres_with_env["ok"], true);
        let listed_paths: Vec<&str> = lres_with_env["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e.get("path").and_then(|v| v.as_str()))
            .collect();
        assert!(!listed_paths.contains(&".env"));

        let mut env_search = Map::new();
        env_search.insert("query".into(), json!("top_secret_xyz"));
        let env_sres = execute_workspace_tool(&state, "ws_search_text", &env_search);
        assert_eq!(env_sres["ok"], true);
        assert_eq!(env_sres["count"], 0);

        let mut deny_args = Map::new();
        deny_args.insert("path".into(), json!(env_path.to_string_lossy()));
        let deny_res = execute_workspace_tool(&state, "ws_read_file", &deny_args);
        assert_eq!(deny_res["ok"], false);
        assert!(deny_res["error"].as_str().unwrap().contains("ACCESS_DENIED"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_ws_search_dir_bounded_stops_at_max_files() {
        let base = std::env::temp_dir().join(format!("rust_pet_ws_budget_{}", new_id("b")));
        let _ = fs::create_dir_all(&base);
        for i in 0..6 {
            fs::write(base.join(format!("f{i}.txt")), "needle line\n").unwrap();
        }
        let (matches, scanned, exhausted) =
            search_dir_bounded(&base, "needle", "needle", false, 50, 3, Duration::from_secs(10));
        assert_eq!(scanned, 3);
        assert!(exhausted);
        assert_eq!(matches.len(), 3);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_spawn_bounded_pipe_reader_drains_past_cap_without_breaking_writer() {
        use std::io::Write;
        let (reader, mut writer) = std::io::pipe().unwrap();
        let (jh, buf) = spawn_bounded_pipe_reader(reader);
        let total = MAX_CMD_PIPE_BYTES + 16_384;
        let writer_jh = std::thread::spawn(move || {
            let payload = vec![b'A'; total];
            writer.write_all(&payload).unwrap();
        });
        writer_jh.join().unwrap();
        jh.join().unwrap();
        let g = buf.lock().unwrap();
        assert_eq!(g.len(), MAX_CMD_PIPE_BYTES);
    }

    #[test]
    fn test_run_powershell_bounded_timeout_returns_error() {
        let cwd = std::env::temp_dir();
        let (res, verdict) = run_powershell_bounded(
            "Start-Sleep -Seconds 5",
            &cwd,
            &cwd.to_string_lossy(),
            1,
            "auto",
        );
        assert_eq!(res["ok"], false);
        assert_eq!(verdict, "error");
        assert!(res["error"].as_str().unwrap_or("").contains("timed out"));
    }
}
