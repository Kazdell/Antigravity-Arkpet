//! P08b: Unified diff patcher (`ws_patch`) with CRLF/LF preservation, multi-hunk rollback, and Undo.

use std::fs;

use serde_json::{json, Map, Value};

use super::super::McpState;
use super::fs_extra::sha256_hex;
use super::safety::{atomic_write_bytes, authorize_path_tool, ensure_path_and_parent_safe};
use super::undo_store::capture_before_write;
use super::{active_workspace_and_roots, auth_err_verdict, MAX_READ_FILE_BYTES};

#[derive(Debug)]
struct Hunk {
    old_start: usize,
    old_count: usize,
    new_count: usize,
    lines: Vec<(char, String)>,
    new_no_trailing_newline: bool,
}

fn parse_range_pair(part: &str, header: &str) -> Result<(usize, usize), String> {
    if let Some((start_s, count_s)) = part.split_once(',') {
        let start = start_s
            .parse::<usize>()
            .map_err(|_| format!("Invalid hunk start line: '{start_s}' in {header}"))?;
        let count = count_s
            .parse::<usize>()
            .map_err(|_| format!("Invalid hunk line count: '{count_s}' in {header}"))?;
        Ok((start, count))
    } else {
        let start = part
            .parse::<usize>()
            .map_err(|_| format!("Invalid hunk start line: '{part}' in {header}"))?;
        Ok((start, 1))
    }
}

fn parse_hunk_header(header: &str) -> Result<(usize, usize, usize), String> {
    let rest = header
        .strip_prefix("@@ -")
        .ok_or_else(|| format!("Invalid hunk header: {header}"))?;
    let end_idx = rest
        .find(" @@")
        .ok_or_else(|| format!("Unterminated hunk header: {header}"))?;
    let spec = &rest[..end_idx];
    let mut parts = spec.split_whitespace();
    let old_part = parts
        .next()
        .ok_or_else(|| format!("Missing old range in hunk header: {header}"))?;
    let new_part = parts
        .next()
        .and_then(|p| p.strip_prefix('+'))
        .ok_or_else(|| format!("Missing new range in hunk header: {header}"))?;
    let (old_start, old_count) = parse_range_pair(old_part, header)?;
    let (_new_start, new_count) = parse_range_pair(new_part, header)?;
    Ok((old_start, old_count, new_count))
}

fn parse_unified_diff(diff: &str) -> Result<Vec<Hunk>, String> {
    let mut hunks = Vec::new();
    let mut current: Option<Hunk> = None;
    let mut last_op: Option<char> = None;

    for raw_line in diff.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if current.is_none()
            && (line.starts_with("--- ") || line.starts_with("+++ ") || line.starts_with("diff --git") || line.starts_with("index "))
        {
            continue;
        }
        if line.starts_with("@@ ") {
            if let Some(h) = current.take() {
                hunks.push(h);
            }
            let (old_start, old_count, new_count) = parse_hunk_header(line)?;
            current = Some(Hunk {
                old_start,
                old_count,
                new_count,
                lines: Vec::new(),
                new_no_trailing_newline: false,
            });
            last_op = None;
            continue;
        }
        // L5-21: Do NOT count `\ No newline at end of file` into old_count/new_count.
        if line.starts_with("\\ No newline at end of file") {
            if let Some(ref mut h) = current {
                if matches!(last_op, Some('+') | Some(' ')) {
                    h.new_no_trailing_newline = true;
                }
            }
            continue;
        }
        if let Some(ref mut h) = current {
            let mut chars = line.chars();
            let Some(prefix) = chars.next() else {
                h.lines.push((' ', String::new()));
                last_op = Some(' ');
                continue;
            };
            match prefix {
                ' ' | '+' | '-' => {
                    h.lines.push((prefix, chars.as_str().to_string()));
                    last_op = Some(prefix);
                }
                _ => {
                    return Err(format!("Unexpected line in diff hunk: '{line}'"));
                }
            }
        }
    }
    if let Some(h) = current {
        hunks.push(h);
    }
    if hunks.is_empty() {
        return Err("No valid @@ unified diff hunks found".to_string());
    }
    for (idx, h) in hunks.iter().enumerate() {
        let actual_old = h.lines.iter().filter(|(op, _)| matches!(op, ' ' | '-')).count();
        let actual_new = h.lines.iter().filter(|(op, _)| matches!(op, ' ' | '+')).count();
        if actual_old != h.old_count || actual_new != h.new_count {
            return Err(format!(
                "Hunk #{} line count mismatch: header says -{} +{}, got -{} +{}",
                idx + 1,
                h.old_count,
                h.new_count,
                actual_old,
                actual_new
            ));
        }
    }
    Ok(hunks)
}

/// Applies all hunks atomically in memory. Preserves CRLF vs LF and trailing newline.
/// Handles `@@ -1,N +0,0 @@` (full deletion) and `@@ -0,0 +1,N @@` (empty file insertion) cleanly.
/// If ANY hunk fails context/removal verification, returns Err without modifying anything.
pub(in crate::bridges::mcp_server) fn apply_unified_diff(
    original: &str,
    diff: &str,
) -> Result<(String, usize), String> {
    let hunks = parse_unified_diff(diff)?;
    let uses_crlf = original.contains("\r\n");
    let had_trailing_nl = original.ends_with('\n');
    let sep = if uses_crlf { "\r\n" } else { "\n" };

    let orig_lines: Vec<String> = if original.is_empty() {
        Vec::new()
    } else {
        original
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
            .collect()
    };
    let orig_lines = if had_trailing_nl && orig_lines.last().is_some_and(|s| s.is_empty()) {
        &orig_lines[..orig_lines.len() - 1]
    } else {
        &orig_lines[..]
    };

    let mut out: Vec<String> = Vec::with_capacity(orig_lines.len());
    let mut cursor: usize = 0;

    for (h_idx, hunk) in hunks.iter().enumerate() {
        let target_idx = if hunk.old_start == 0 && hunk.old_count == 0 {
            0
        } else {
            hunk.old_start.saturating_sub(1)
        };
        if target_idx < cursor {
            return Err(format!(
                "Hunk #{} overlaps previous hunk (old_start={}, cursor={})",
                h_idx + 1,
                hunk.old_start,
                cursor + 1
            ));
        }
        if target_idx > orig_lines.len() {
            return Err(format!(
                "Hunk #{} start line {} exceeds file length ({})",
                h_idx + 1,
                hunk.old_start,
                orig_lines.len()
            ));
        }
        out.extend_from_slice(&orig_lines[cursor..target_idx]);
        cursor = target_idx;

        for (op, expected) in &hunk.lines {
            match *op {
                ' ' => {
                    let Some(actual) = orig_lines.get(cursor) else {
                        return Err(format!("Hunk #{} context past EOF: '{expected}'", h_idx + 1));
                    };
                    if actual != expected {
                        return Err(format!(
                            "Hunk #{} context mismatch at line {}: expected '{expected}', got '{actual}'",
                            h_idx + 1,
                            cursor + 1
                        ));
                    }
                    out.push(actual.clone());
                    cursor += 1;
                }
                '-' => {
                    let Some(actual) = orig_lines.get(cursor) else {
                        return Err(format!("Hunk #{} removal past EOF: '{expected}'", h_idx + 1));
                    };
                    if actual != expected {
                        return Err(format!(
                            "Hunk #{} removal mismatch at line {}: expected '{expected}', got '{actual}'",
                            h_idx + 1,
                            cursor + 1
                        ));
                    }
                    cursor += 1;
                }
                '+' => {
                    out.push(expected.clone());
                }
                _ => {}
            }
        }
    }
    let last_hunk_touched_eof = cursor >= orig_lines.len();
    out.extend_from_slice(&orig_lines[cursor..]);

    if out.is_empty() {
        return Ok((String::new(), hunks.len()));
    }
    let last_no_nl = last_hunk_touched_eof
        && hunks.last().is_some_and(|h| h.new_no_trailing_newline);
    let want_trailing_nl = if last_no_nl {
        false
    } else if original.is_empty() {
        // Empty file populated via @@ -0,0 +1,N @@ without "\ No newline at end of file" gets a single trailing newline.
        true
    } else {
        had_trailing_nl
    };
    let mut patched = out.join(sep);
    if want_trailing_nl {
        patched.push_str(sep);
    }
    Ok((patched, hunks.len()))
}

pub(super) fn tool_ws_patch(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let raw_path = args.get("path").and_then(|v| v.as_str());
    let log_target = raw_path.unwrap_or("").to_string();
    let diff = args.get("diff").and_then(|v| v.as_str()).unwrap_or("");
    if diff.trim().is_empty() {
        return (json!({ "ok": false, "error": "diff is required" }), log_target, "error");
    }

    let (path, auth_verdict) = match authorize_path_tool(state, "ws_patch", raw_path, false, true) {
        Ok(res) => res,
        Err(e) => return (json!({ "ok": false, "error": e }), log_target, auth_err_verdict(&e)),
    };
    let path_str = path.to_string_lossy().to_string();
    if let Err(e) = ensure_path_and_parent_safe(&path) {
        return (json!({ "ok": false, "error": e }), path_str, "denied");
    }
    let original = match fs::read_to_string(&path) {
        Ok(c) => c,
        Err(e) => return (json!({ "ok": false, "error": format!("Failed to read file: {e}") }), path_str, "error"),
    };

    if let Some(expected) = args
        .get("expectedSha256")
        .or_else(|| args.get("expected_sha256"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let actual = sha256_hex(original.as_bytes());
        if !actual.eq_ignore_ascii_case(expected) {
            return (
                json!({
                    "ok": false,
                    "code": "CONFLICT",
                    "error": "File modified since last read (SHA-256 mismatch)",
                    "actualSha256": actual,
                }),
                path_str,
                "error",
            );
        }
    }

    let (patched, hunks_applied) = match apply_unified_diff(&original, diff) {
        Ok(res) => res,
        Err(e) => return (json!({ "ok": false, "code": "PATCH_FAILED", "error": e }), path_str, "error"),
    };
    if patched.len() as u64 > MAX_READ_FILE_BYTES {
        return (
            json!({ "ok": false, "error": format!("Patched content too large ({} > {} bytes)", patched.len(), MAX_READ_FILE_BYTES) }),
            path_str,
            "error",
        );
    }

    let (ws, _) = active_workspace_and_roots(state);
    let ws_id = ws.as_ref().map(|w| w.id.as_str()).unwrap_or("");
    let undo_id = capture_before_write(ws_id, &path, "ws_patch");
    match atomic_write_bytes(&path, patched.as_bytes()) {
        Ok(()) => (
            json!({
                "ok": true,
                "path": path_str,
                "hunksApplied": hunks_applied,
                "bytesWritten": patched.len(),
                "sha256": sha256_hex(patched.as_bytes()),
                "undoId": undo_id,
            }),
            path_str,
            auth_verdict,
        ),
        Err(e) => (json!({ "ok": false, "error": format!("Failed to write patched file: {e}") }), path_str, "error"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_p08b_unified_diff_multi_hunk_preserves_crlf_and_rolls_back_on_mismatch() {
        let orig = "line1\r\nline2\r\nline3\r\nline4\r\nline5\r\n";
        let diff = "--- a/f.txt\n+++ b/f.txt\n@@ -1,2 +1,2 @@\n-line1\n+LINE_ONE\n line2\n@@ -4,2 +4,3 @@\n line4\n-line5\n+LINE_FIVE\n+LINE_SIX\n";
        let (patched, count) = apply_unified_diff(orig, diff).unwrap();
        assert_eq!(count, 2);
        assert_eq!(patched, "LINE_ONE\r\nline2\r\nline3\r\nline4\r\nLINE_FIVE\r\nLINE_SIX\r\n");

        // Second hunk mismatches -> entire patch must fail with Err (zero partial write)
        let bad_diff = "@@ -1,1 +1,1 @@\n-line1\n+OK\n@@ -4,2 +4,2 @@\n line4\n-WRONG_LINE\n+NOPE\n";
        assert!(apply_unified_diff(orig, bad_diff).is_err());
    }
}
