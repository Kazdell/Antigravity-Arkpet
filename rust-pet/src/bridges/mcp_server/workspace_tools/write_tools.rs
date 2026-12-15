use std::fs;

use serde_json::{json, Map, Value};

use super::super::McpState;
use super::safety::{authorize_path_tool, ensure_path_and_parent_safe};
use super::{auth_err_verdict, MAX_READ_FILE_BYTES};

pub(super) fn tool_ws_write_file(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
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

pub(super) fn tool_ws_edit_file(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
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
