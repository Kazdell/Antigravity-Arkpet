use std::collections::VecDeque;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::core::assistant::path_is_hard_denied;

use super::super::McpState;
use super::safety::{authorize_path_tool, ensure_path_and_parent_safe, is_reparse_or_symlink};
use super::{
    auth_err_verdict, is_skipped_dir_name, truncate_chars, try_acquire_ws_slot,
    MAX_READ_FILE_BYTES,
};

const MAX_SEARCH_FILE_BYTES: u64 = 1024 * 1024;
const MAX_SEARCH_FILES: usize = 2_000;
const MAX_SEARCH_DURATION: Duration = Duration::from_secs(8);
const MAX_READ_LINES: usize = 400;
const MAX_READ_CHARS: usize = 24_000;
const MAX_WS_SEARCH_INFLIGHT: usize = 16;
const MAX_READ_BATCH_OPS: usize = 12;
const MAX_READ_BATCH_CHARS: usize = 36_000;

pub(super) fn tool_ws_project_info(state: &McpState) -> Value {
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

pub(super) fn tool_ws_list_dir(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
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

pub(super) fn tool_ws_read_file(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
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

    // P1-09: Stream file via BufReader + incremental SHA-256 without buffering full file or Vec<&str>.
    use sha2::{Digest, Sha256};
    use std::io::{BufRead, BufReader};
    let file = match fs::File::open(&path) {
        Ok(f) => f,
        Err(e) => return (json!({ "ok": false, "error": format!("Failed to read UTF-8 file: {}", e) }), path_str, "error"),
    };
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let tail_lines = args
        .get("tail_lines")
        .or_else(|| args.get("tailLines"))
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(1, MAX_READ_LINES));
    let req_start = args
        .get("start_line")
        .or_else(|| args.get("startLine"))
        .and_then(|v| v.as_u64())
        .unwrap_or(1)
        .max(1) as usize;
    let req_end_cap = args
        .get("end_line")
        .or_else(|| args.get("endLine"))
        .and_then(|v| v.as_u64())
        .map(|e| e as usize)
        .unwrap_or(req_start.saturating_add(MAX_READ_LINES - 1))
        .min(req_start.saturating_add(MAX_READ_LINES - 1));

    let mut hasher = Sha256::new();
    let mut line_buf = Vec::<u8>::with_capacity(512);
    let mut total_lines = 0usize;
    let mut slice = String::new();
    let mut tail_ring: VecDeque<String> = VecDeque::new();

    loop {
        line_buf.clear();
        let n = match reader.read_until(b'\n', &mut line_buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => return (json!({ "ok": false, "error": format!("Failed to read UTF-8 file: {}", e) }), path_str, "error"),
        };
        hasher.update(&line_buf[..n]);
        let line_str = match std::str::from_utf8(&line_buf[..n]) {
            Ok(s) => s,
            Err(e) => return (json!({ "ok": false, "error": format!("Failed to read UTF-8 file: {}", e) }), path_str, "error"),
        };
        total_lines += 1;
        let trimmed = line_str.strip_suffix('\n').unwrap_or(line_str);
        let trimmed = trimmed.strip_suffix('\r').unwrap_or(trimmed);
        if let Some(tail) = tail_lines {
            if tail_ring.len() == tail {
                tail_ring.pop_front();
            }
            tail_ring.push_back(trimmed.to_string());
        } else if total_lines >= req_start && total_lines <= req_end_cap {
            if !slice.is_empty() {
                slice.push('\n');
            }
            slice.push_str(trimmed);
        }
    }

    let (start_line, end_line) = if let Some(tail) = tail_lines {
        let start = total_lines.saturating_sub(tail).saturating_add(1);
        for (i, line) in tail_ring.into_iter().enumerate() {
            if i > 0 {
                slice.push('\n');
            }
            slice.push_str(&line);
        }
        (start, total_lines)
    } else {
        (req_start, req_end_cap.min(total_lines))
    };

    let (bounded, chars_truncated) = truncate_chars(&slice, MAX_READ_CHARS);
    // P10: Always hash full file bytes on disk (never the sliced window).
    let digest = hasher.finalize();
    let mut sha256 = String::with_capacity(64);
    for b in digest {
        let _ = std::fmt::Write::write_fmt(&mut sha256, format_args!("{b:02x}"));
    }

    (
        json!({
            "ok": true,
            "path": path_str,
            "sha256": sha256,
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

#[inline]
fn contains_ascii_ci(haystack: &[u8], needle_lower: &[u8]) -> bool {
    let nlen = needle_lower.len();
    if nlen == 0 {
        return true;
    }
    if haystack.len() < nlen {
        return false;
    }
    let first = needle_lower[0];
    let last_start = haystack.len() - nlen;
    let mut i = 0usize;
    while i <= last_start {
        if haystack[i].to_ascii_lowercase() == first
            && haystack[i..i + nlen].eq_ignore_ascii_case(needle_lower)
        {
            return true;
        }
        i += 1;
    }
    false
}

struct SearchQuery<'a> {
    base_root: &'a Path,
    query: &'a str,
    query_lower: &'a str,
    case_sensitive: bool,
    limit: usize,
}

fn search_in_file(
    file_path: &Path,
    sq: &SearchQuery<'_>,
    matches: &mut Vec<Value>,
    buf: &mut Vec<u8>,
) {
    let Ok(mut f) = fs::File::open(file_path) else { return };
    let Ok(meta) = f.metadata() else { return };
    if !meta.is_file() || meta.len() > MAX_SEARCH_FILE_BYTES {
        return;
    }
    buf.clear();
    if f.read_to_end(buf).is_err() {
        return;
    }
    let probe_len = buf.len().min(512);
    if buf[..probe_len].contains(&0) {
        return;
    }
    let Ok(text) = std::str::from_utf8(buf) else { return };
    let mut rel_cached: Option<String> = None;
    let q_bytes = sq.query_lower.as_bytes();

    for (idx, line) in text.lines().enumerate() {
        let hit = if sq.case_sensitive {
            line.contains(sq.query)
        } else {
            contains_ascii_ci(line.as_bytes(), q_bytes)
        };
        if hit {
            let rel = rel_cached.get_or_insert_with(|| {
                file_path
                    .strip_prefix(sq.base_root)
                    .unwrap_or(file_path)
                    .to_string_lossy()
                    .replace('\\', "/")
            });
            let (snippet, _) = truncate_chars(line.trim_end(), 240);
            matches.push(json!({
                "file": rel.as_str(),
                "line": idx + 1,
                "text": snippet,
            }));
            if matches.len() >= sq.limit {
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
    buf: &mut Vec<u8>,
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
            search_in_file(&fpath, &SearchQuery { base_root: ctx.root, query: ctx.query, query_lower: ctx.query_lower, case_sensitive: ctx.case_sensitive, limit: ctx.limit }, matches, buf);
            if matches.len() >= ctx.limit {
                return false;
            }
        }
    }
    false
}

pub(super) fn search_dir_bounded(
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
    let mut buf = Vec::with_capacity(64 * 1024);
    queue.push_back(root.to_path_buf());

    while let Some(dir) = queue.pop_front() {
        if ctx.started.elapsed() >= ctx.max_duration || files_scanned >= ctx.max_files {
            budget_exhausted = true;
            break;
        }
        if scan_dir_entries(&dir, &ctx, &mut files_scanned, &mut matches, &mut queue, &mut buf) {
            budget_exhausted = true;
            break;
        }
        if matches.len() >= limit {
            break;
        }
    }

    (matches, files_scanned, budget_exhausted)
}

pub(super) fn tool_ws_search_text(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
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
    let regex = args.get("regex").and_then(|v| v.as_bool()).unwrap_or(false);
    let context_lines = args
        .get("contextLines")
        .or_else(|| args.get("context_lines"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        .min(5) as usize;
    let mut raw_globs: Vec<String> = Vec::new();
    if let Some(g) = args.get("glob").and_then(|v| v.as_str()) {
        if !g.trim().is_empty() {
            raw_globs.push(g.to_string());
        }
    }
    if let Some(arr) = args.get("globs").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(s) = item.as_str() {
                raw_globs.push(s.to_string());
            }
        }
    }
    let globs = match super::search_rg::validate_rg_globs(&raw_globs) {
        Ok(v) => v,
        Err(e) => return (json!({ "ok": false, "error": e }), log_target, "error"),
    };
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(50).clamp(1, 200) as usize;
    let query_lower = query.to_ascii_lowercase();

    let (matches, files_scanned, budget_exhausted, engine) = if root.is_file() {
        let mut m = Vec::new();
        let mut buf = Vec::with_capacity(64 * 1024);
        let base = root.parent().unwrap_or(&root);
        search_in_file(&root, &SearchQuery { base_root: base, query, query_lower: &query_lower, case_sensitive, limit }, &mut m, &mut buf);
        (m, 1usize, false, "walker")
    } else if root.is_dir() {
        let rg_opts = super::search_rg::RgSearchOpts {
            case_sensitive,
            regex,
            globs: &globs,
            context_lines,
        };
        match super::search_rg::try_search_with_rg(
            &root,
            query,
            &rg_opts,
            limit,
            MAX_SEARCH_DURATION,
        ) {
            super::search_rg::RgSearchOutcome::Done { matches, truncated } => {
                (matches, 0usize, truncated, "ripgrep")
            }
            super::search_rg::RgSearchOutcome::Fallback => {
                let (m, scanned, exhausted) = search_dir_bounded(
                    &root,
                    query,
                    &query_lower,
                    case_sensitive,
                    limit,
                    MAX_SEARCH_FILES,
                    MAX_SEARCH_DURATION,
                );
                (m, scanned, exhausted, "walker")
            }
        }
    } else {
        return (
            json!({ "ok": false, "error": format!("Path not found: {}", root.display()) }),
            root.to_string_lossy().to_string(),
            "error",
        );
    };

    let mut body = json!({
        "ok": true,
        "engine": engine,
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

    (body, root.to_string_lossy().to_string(), auth_verdict)
}

pub(super) fn tool_ws_read_batch(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let Some(ops) = args.get("ops").and_then(|v| v.as_array()) else {
        return (json!({ "ok": false, "error": "ops array is required" }), String::new(), "error");
    };
    if ops.is_empty() || ops.len() > MAX_READ_BATCH_OPS {
        return (
            json!({ "ok": false, "error": format!("ops must contain 1..={} items", MAX_READ_BATCH_OPS) }),
            String::new(),
            "error",
        );
    }

    let mut results = Vec::with_capacity(ops.len());
    let mut used_chars = 0usize;
    let mut budget_hit = false;
    let mut succeeded = 0usize;
    let mut any_denied = false;

    for (idx, item) in ops.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            results.push(json!({ "index": idx, "ok": false, "error": "Each op must be an object" }));
            continue;
        };
        let op = obj.get("op").and_then(|v| v.as_str()).unwrap_or("").trim();
        if budget_hit {
            results.push(json!({
                "index": idx,
                "op": op,
                "ok": false,
                "error": "Batch output budget reached (36k chars); split remaining reads into another call."
            }));
            continue;
        }
        let (res, _tgt, verdict) = match op {
            "project_info" => {
                let r = tool_ws_project_info(state);
                let v = if r.get("ok") == Some(&Value::Bool(true)) { "auto" } else { "error" };
                (r, String::new(), v)
            }
            "list_dir" => tool_ws_list_dir(state, obj),
            "read_file" => tool_ws_read_file(state, obj),
            "search_text" => tool_ws_search_text(state, obj),
            _ => (
                json!({ "ok": false, "error": format!("Unsupported read batch op '{}'; use project_info, list_dir, read_file, or search_text", op) }),
                String::new(),
                "error",
            ),
        };
        if verdict == "denied" {
            any_denied = true;
        }
        if res.get("ok") == Some(&Value::Bool(true)) {
            succeeded += 1;
        }
        let item_len = res.to_string().len();
        used_chars += item_len;
        if used_chars >= MAX_READ_BATCH_CHARS {
            budget_hit = true;
        }
        let mut entry = res.as_object().cloned().unwrap_or_default();
        entry.insert("index".into(), json!(idx));
        entry.insert("op".into(), json!(op));
        results.push(Value::Object(entry));
    }

    let final_verdict = if any_denied {
        "denied"
    } else if succeeded > 0 {
        "auto"
    } else {
        "error"
    };
    let target_label = format!("{} ops ({} ok)", ops.len(), succeeded);
    (
        json!({
            "ok": succeeded > 0,
            "total": results.len(),
            "succeeded": succeeded,
            "truncated": budget_hit,
            "results": results,
        }),
        target_label,
        final_verdict,
    )
}
