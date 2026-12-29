use std::fs;

use serde_json::{json, Map, Value};

use super::super::McpState;
use super::safety::{atomic_write_bytes, authorize_path_tool, ensure_path_and_parent_safe};
use super::{active_workspace_and_roots, auth_err_verdict, MAX_READ_FILE_BYTES};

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
    if let Some(expected) = args
        .get("expectedSha256")
        .or_else(|| args.get("expected_sha256"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        // L5-13: When caller explicitly passes expectedSha256, any fs::read error (including NotFound) MUST return CONFLICT.
        match fs::read(&path) {
            Ok(existing_bytes) => {
                let actual = super::fs_extra::sha256_hex(&existing_bytes);
                if !actual.eq_ignore_ascii_case(expected) {
                    return (
                        json!({
                            "ok": false,
                            "code": "CONFLICT",
                            "error": format!("File modified concurrently (expectedSha256 mismatch for {})", path_str),
                            "expectedSha256": expected,
                            "actualSha256": actual,
                        }),
                        path_str,
                        "error",
                    );
                }
            }
            Err(e) => {
                return (
                    json!({
                        "ok": false,
                        "code": "CONFLICT",
                        "error": format!("Cannot verify expectedSha256 for {} ({})", path_str, e),
                        "expectedSha256": expected,
                    }),
                    path_str,
                    "error",
                );
            }
        }
    }
    let (ws, _) = active_workspace_and_roots(state);
    let ws_id = ws.as_ref().map(|w| w.id.as_str()).unwrap_or("");
    let undo_id = super::undo_store::capture_before_write(ws_id, &path, "write_file");
    match atomic_write_bytes(&path, content.as_bytes()) {
        Ok(()) => {
            let mut body = json!({ "ok": true, "path": path_str, "bytesWritten": content.len() });
            if let Some(uid) = undo_id {
                body["undoId"] = json!(uid);
            }
            (body, path.to_string_lossy().to_string(), auth_verdict)
        }
        Err(e) => (
            json!({ "ok": false, "error": format!("Failed to write file: {}", e) }),
            path_str,
            "error",
        ),
    }
}

const MAX_EDIT_OPS_PER_FILE: usize = 20;
const MAX_WRITE_BATCH_OPS: usize = 12;

fn parse_edit_specs(args: &Map<String, Value>) -> Result<Vec<(String, String, bool)>, String> {
    if let Some(edits_val) = args.get("edits") {
        let arr = edits_val
            .as_array()
            .ok_or_else(|| "edits must be an array of {target, replacement}".to_string())?;
        if arr.is_empty() || arr.len() > MAX_EDIT_OPS_PER_FILE {
            return Err(format!("edits must contain 1..={} items", MAX_EDIT_OPS_PER_FILE));
        }
        let mut specs = Vec::with_capacity(arr.len());
        for (idx, item) in arr.iter().enumerate() {
            let obj = item
                .as_object()
                .ok_or_else(|| format!("edits[{}] must be an object", idx))?;
            let target = obj.get("target").and_then(|v| v.as_str()).unwrap_or("");
            if target.is_empty() {
                return Err(format!("edits[{}].target is required", idx));
            }
            let replacement = obj
                .get("replacement")
                .and_then(|v| v.as_str())
                .ok_or_else(|| format!("edits[{}].replacement is required", idx))?;
            let replace_all = obj.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false);
            specs.push((target.to_string(), replacement.to_string(), replace_all));
        }
        return Ok(specs);
    }

    let target = args.get("target").and_then(|v| v.as_str()).unwrap_or("");
    if target.is_empty() {
        return Err("target or edits is required".to_string());
    }
    let Some(replacement) = args.get("replacement").and_then(|v| v.as_str()) else {
        return Err("replacement is required".to_string());
    };
    let replace_all = args.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false);
    Ok(vec![(target.to_string(), replacement.to_string(), replace_all)])
}

pub(super) fn tool_ws_edit_file(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let raw_path = args.get("path").and_then(|v| v.as_str());
    let log_target = raw_path.unwrap_or("").to_string();
    let specs = match parse_edit_specs(args) {
        Ok(s) => s,
        Err(e) => return (json!({ "ok": false, "error": e }), log_target, "error"),
    };

    let (path, auth_verdict) = match authorize_path_tool(state, "ws_edit_file", raw_path, false, true) {
        Ok(res) => res,
        Err(e) => return (json!({ "ok": false, "error": e }), log_target, auth_err_verdict(&e)),
    };
    let path_str = path.to_string_lossy().to_string();
    // L5-12: Check symlink/reparse safety BEFORE metadata and use symlink_metadata (no follow).
    if let Err(e) = ensure_path_and_parent_safe(&path) {
        return (json!({ "ok": false, "error": e }), path_str, "denied");
    }
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return (json!({ "ok": false, "error": format!("File not found: {}", path.display()) }), path_str, "error");
    };
    if meta.len() > MAX_READ_FILE_BYTES {
        return (json!({ "ok": false, "error": "File too large to edit (> 2 MB)" }), path_str, "error");
    }
    let mut updated = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => return (json!({ "ok": false, "error": format!("Failed to read file: {}", e) }), path_str, "error"),
    };
    if let Some(expected) = args
        .get("expectedSha256")
        .or_else(|| args.get("expected_sha256"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let actual = super::fs_extra::sha256_hex(updated.as_bytes());
        if !actual.eq_ignore_ascii_case(expected) {
            return (
                json!({
                    "ok": false,
                    "code": "CONFLICT",
                    "error": format!("File modified concurrently (expectedSha256 mismatch for {})", path_str),
                    "expectedSha256": expected,
                    "actualSha256": actual,
                }),
                path_str,
                "error",
            );
        }
    }

    let mut total_replacements = 0usize;
    for (idx, (target, replacement, replace_all)) in specs.iter().enumerate() {
        let count = updated.matches(target).count();
        if count == 0 {
            return (
                json!({ "ok": false, "error": format!("Target text not found in file (edit #{})", idx) }),
                path_str,
                "error",
            );
        }
        if count > 1 && !*replace_all {
            return (
                json!({
                    "ok": false,
                    "error": format!("Target #{} matched {} times; provide more context or set replace_all: true", idx, count),
                }),
                path_str,
                "error",
            );
        }
        if *replace_all {
            updated = updated.replace(target, replacement);
            total_replacements += count;
        } else {
            updated = updated.replacen(target, replacement, 1);
            total_replacements += 1;
        }
    }

    if let Err(e) = ensure_path_and_parent_safe(&path) {
        return (json!({ "ok": false, "error": e }), path_str, "denied");
    }
    let (ws, _) = active_workspace_and_roots(state);
    let ws_id = ws.as_ref().map(|w| w.id.as_str()).unwrap_or("");
    let undo_id = super::undo_store::capture_before_write(ws_id, &path, "edit_file");
    match atomic_write_bytes(&path, updated.as_bytes()) {
        Ok(()) => {
            let mut body = json!({
                "ok": true,
                "path": path_str,
                "replacements": total_replacements,
                "editsApplied": specs.len(),
            });
            if let Some(uid) = undo_id {
                body["undoId"] = json!(uid);
            }
            (body, path.to_string_lossy().to_string(), auth_verdict)
        }
        Err(e) => (
            json!({ "ok": false, "error": format!("Failed to write file: {}", e) }),
            path_str,
            "error",
        ),
    }
}

pub(super) fn tool_ws_write_batch(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let Some(ops) = args.get("ops").and_then(|v| v.as_array()) else {
        return (json!({ "ok": false, "error": "ops array is required" }), String::new(), "error");
    };
    if ops.is_empty() || ops.len() > MAX_WRITE_BATCH_OPS {
        return (
            json!({ "ok": false, "error": format!("ops must contain 1..={} items", MAX_WRITE_BATCH_OPS) }),
            String::new(),
            "error",
        );
    }

    let mut results = Vec::with_capacity(ops.len());
    let mut succeeded = 0usize;
    let mut any_denied = false;

    for (idx, item) in ops.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            results.push(json!({ "index": idx, "ok": false, "error": "Each op must be an object" }));
            continue;
        };
        let op = obj.get("op").and_then(|v| v.as_str()).unwrap_or("").trim();
        let (res, _tgt, verdict) = match op {
            "write" | "write_file" => tool_ws_write_file(state, obj),
            "edit" | "edit_file" => tool_ws_edit_file(state, obj),
            _ => (
                json!({ "ok": false, "error": format!("Unsupported write batch op '{}'; use write or edit", op) }),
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
        let mut entry = res.as_object().cloned().unwrap_or_default();
        entry.insert("index".into(), json!(idx));
        entry.insert("op".into(), json!(op));
        results.push(Value::Object(entry));
    }

    let failed = results.len().saturating_sub(succeeded);
    let final_verdict = if any_denied {
        "denied"
    } else if succeeded > 0 {
        "auto"
    } else {
        "error"
    };
    let target_label = format!("{} ops ({} ok, {} failed)", ops.len(), succeeded, failed);
    (
        json!({
            "ok": failed == 0,
            "total": results.len(),
            "succeeded": succeeded,
            "failed": failed,
            "results": results,
        }),
        target_label,
        final_verdict,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_atomic_write_bytes_overwrites_and_leaves_no_temp_files() {
        let dir = std::env::temp_dir().join(format!("rust_pet_atomic_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("note.txt");

        atomic_write_bytes(&target, b"first").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first");
        atomic_write_bytes(&target, b"second-longer").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second-longer");

        let leftovers = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".arkpet_tmp_"))
            .count();
        assert_eq!(leftovers, 0);

        // Missing parent dir -> error and still no temp artifact.
        let bad = dir.join("missing_dir").join("x.txt");
        assert!(atomic_write_bytes(&bad, b"x").is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
