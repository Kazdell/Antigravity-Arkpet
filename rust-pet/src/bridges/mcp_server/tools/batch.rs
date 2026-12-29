//! MCP batch execution (`mcp_batch`) with step reference interpolation and image forwarding.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{json, Map, Value};

use super::super::McpState;
use super::has_tool_scope;

const MAX_MCP_BATCH_STEPS: usize = 64;
const MAX_MCP_BATCH_OUTPUT_CHARS: usize = 44_000;
const DEFAULT_MCP_BATCH_TIMEOUT_SECS: u64 = 60;
const MAX_MCP_BATCH_TIMEOUT_SECS: u64 = 120;

fn lookup_step_path<'a>(prev_results: &'a [Value], expr: &str) -> Option<&'a Value> {
    let trimmed = expr.trim();
    if trimmed.is_empty() || prev_results.is_empty() {
        return None;
    }
    let (head, rest) = match trimmed.find(['.', '[']) {
        Some(pos) => (&trimmed[..pos], &trimmed[pos..]),
        None => (trimmed, ""),
    };
    let mut cur = if head == "prev" || head == "last" {
        prev_results.last()?
    } else if let Ok(idx) = head.parse::<usize>() {
        prev_results.get(idx)?
    } else {
        return None;
    };

    let mut rem = rest;
    while !rem.is_empty() {
        if let Some(after_dot) = rem.strip_prefix('.') {
            let end = after_dot.find(['.', '[']).unwrap_or(after_dot.len());
            let key = &after_dot[..end];
            if key.is_empty() {
                return None;
            }
            cur = cur.get(key)?;
            rem = &after_dot[end..];
        } else {
            let after_open = rem.strip_prefix('[')?;
            let close = after_open.find(']')?;
            let idx: usize = after_open[..close].trim().parse().ok()?;
            cur = cur.get(idx)?;
            rem = &after_open[close + 1..];
        }
    }
    Some(cur)
}

fn value_to_inline_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn resolve_string_refs(s: &str, prev_results: &[Value]) -> Value {
    if prev_results.is_empty() || !s.contains('$') {
        return Value::String(s.to_string());
    }
    if let Some(expr) = s.strip_prefix('$') {
        if let Some(inner) = expr.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
            if !inner.contains("${") {
                if let Some(v) = lookup_step_path(prev_results, inner) {
                    return v.clone();
                }
            }
        } else if !expr.contains([' ', '\n', '\t', '$', '{', '}']) {
            if let Some(v) = lookup_step_path(prev_results, expr) {
                return v.clone();
            }
        }
    }
    if !s.contains("${") {
        return Value::String(s.to_string());
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find('}') {
            let expr = &after[..end];
            if let Some(val) = lookup_step_path(prev_results, expr) {
                out.push_str(&value_to_inline_str(val));
            } else {
                out.push_str("${");
                out.push_str(expr);
                out.push('}');
            }
            rest = &after[end + 1..];
        } else {
            out.push_str("${");
            rest = after;
            break;
        }
    }
    out.push_str(rest);
    Value::String(out)
}

fn resolve_json_refs(val: &Value, prev_results: &[Value]) -> Value {
    match val {
        Value::String(s) => resolve_string_refs(s, prev_results),
        Value::Array(arr) => Value::Array(arr.iter().map(|v| resolve_json_refs(v, prev_results)).collect()),
        Value::Object(obj) => Value::Object(
            obj.iter()
                .map(|(k, v)| (k.clone(), resolve_json_refs(v, prev_results)))
                .collect(),
        ),
        _ => val.clone(),
    }
}

fn extract_step_args(step_obj: &Map<String, Value>, prev_results: &[Value]) -> Map<String, Value> {
    let raw_map = if let Some(explicit) = step_obj.get("args").and_then(|v| v.as_object()) {
        explicit.clone()
    } else {
        let mut flat = Map::new();
        for (k, v) in step_obj {
            if k != "tool" {
                flat.insert(k.clone(), v.clone());
            }
        }
        flat
    };
    raw_map
        .into_iter()
        .map(|(k, v)| (k, resolve_json_refs(&v, prev_results)))
        .collect()
}

/// Removes `_mcpContent` from a step result and returns its first image block (if any) so `mcp_batch`
/// can forward the final screenshot while keeping JSON step results lean.
pub(super) fn extract_mcp_image(res: &mut Value) -> Option<Value> {
    let content = res.as_object_mut()?.remove("_mcpContent")?;
    content
        .as_array()?
        .iter()
        .find(|item| item.get("type").and_then(|v| v.as_str()) == Some("image"))
        .cloned()
}

pub(super) fn tool_mcp_batch(
    state: &McpState,
    args: &Map<String, Value>,
    scopes: &[String],
    session_id: &str,
    exec_single: fn(&McpState, &str, &Map<String, Value>, &[String]) -> Value,
) -> Value {
    let Some(steps) = args.get("steps").and_then(|v| v.as_array()) else {
        return json!({ "ok": false, "error": "steps array is required" });
    };
    if steps.is_empty() || steps.len() > MAX_MCP_BATCH_STEPS {
        return json!({
            "ok": false,
            "error": format!("steps must contain 1..={} items", MAX_MCP_BATCH_STEPS)
        });
    }
    // L3-24: Charge rate-limit budget for the exact number of sub-calls inside mcp_batch.
    if let Err((rate_msg, retry_after)) = state.check_tool_cmd_rate(session_id, steps.len()) {
        return json!({
            "ok": false,
            "code": "RATE_LIMITED",
            "error": rate_msg,
            "retryAfter": retry_after
        });
    }
    let stop_on_error = args.get("stop_on_error").and_then(|v| v.as_bool()).unwrap_or(true);
    let compact = args.get("compact").and_then(|v| v.as_bool()).unwrap_or(true);
    let auto_envelope = args.get("auto_envelope").and_then(|v| v.as_bool()).unwrap_or(true);
    let timeout_secs = args
        .get("timeout_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_MCP_BATCH_TIMEOUT_SECS)
        .clamp(1, MAX_MCP_BATCH_TIMEOUT_SECS);
    let max_duration = Duration::from_secs(timeout_secs);
    let started = std::time::Instant::now();

    let mut raw_results: Vec<Value> = Vec::with_capacity(steps.len());
    let mut results = Vec::with_capacity(steps.len());
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut used_chars = 0usize;
    let mut budget_hit = false;
    let mut cancelled = false;
    let mut timed_out = false;
    let mut last_image: Option<Value> = None;
    let mut latest_envelope: Option<Value> = None;

    for (idx, item) in steps.iter().enumerate() {
        // L3-24: Check cancellation/stop flag and wall-clock timeout between steps.
        if state.stop_flag.load(Ordering::Acquire) {
            cancelled = true;
            break;
        }
        if started.elapsed() >= max_duration {
            timed_out = true;
            break;
        }
        let Some(step_obj) = item.as_object() else {
            failed += 1;
            let r = json!({ "ok": false, "error": "Each step must be an object" });
            raw_results.push(r);
            results.push(json!({ "index": idx, "ok": false, "error": "Each step must be an object" }));
            if stop_on_error {
                break;
            }
            continue;
        };
        let step_tool = step_obj.get("tool").and_then(|v| v.as_str()).unwrap_or("").trim();
        let step_res = if step_tool.is_empty() {
            json!({ "ok": false, "error": "step.tool is required" })
        } else if matches!(step_tool, "mcp_batch" | "mcp_execute") {
            json!({ "ok": false, "error": format!("Nested {} calls are not allowed inside mcp_batch", step_tool) })
        } else if !has_tool_scope(step_tool, scopes) {
            state.record_tool_log(step_tool, "", "denied");
            json!({
                "ok": false,
                "error": format!("ACCESS_DENIED: missing required scope for tool '{}'", step_tool)
            })
        } else {
            let mut step_args = extract_step_args(step_obj, &raw_results);
            // L3-24: Strip caller-supplied _sessionId and inject authoritative session_id for ws_job_*.
            step_args.remove("_sessionId");
            if matches!(step_tool, "ws_job_start" | "ws_job_poll" | "ws_job_cancel" | "ws_job_list") {
                step_args.insert("_sessionId".into(), json!(session_id));
            }
            if auto_envelope
                && matches!(step_tool, "desktop_act" | "overlay_annotate")
                && !step_args.contains_key("envelope")
            {
                if let Some(ref env) = latest_envelope {
                    step_args.insert("envelope".into(), env.clone());
                }
            }
            exec_single(state, step_tool, &step_args, scopes)
        };
        let mut step_res = step_res;
        if let Some(img) = extract_mcp_image(&mut step_res) {
            last_image = Some(img);
        }

        let ok = step_res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        if ok {
            succeeded += 1;
            if let Some(env) = step_res.get("envelope").filter(|v| v.is_object()) {
                latest_envelope = Some(env.clone());
            }
        } else {
            failed += 1;
        }
        raw_results.push(step_res.clone());

        let mut entry = Map::new();
        entry.insert("index".into(), json!(idx));
        entry.insert("tool".into(), json!(step_tool));
        entry.insert("ok".into(), json!(ok));

        if ok && compact && step_tool == "desktop_act" {
            let mut tmp = Map::new();
            if let Some(receipt) = step_res.get("receipt").and_then(|v| v.as_object()) {
                if let Some(seq) = receipt.get("seq") {
                    tmp.insert("seq".into(), seq.clone());
                }
                if let Some(detail) = receipt.get("detail") {
                    tmp.insert("detail".into(), detail.clone());
                }
            }
            let compact_len = Value::Object(tmp.clone()).to_string().len();
            if budget_hit || used_chars + compact_len > MAX_MCP_BATCH_OUTPUT_CHARS {
                budget_hit = true;
                entry.insert("note".into(), json!("Output omitted due to 44k batch response budget; step executed."));
            } else {
                entry.extend(tmp);
                used_chars += compact_len;
            }
        } else if ok && compact && matches!(step_tool, "desktop_session" | "desktop_observe") {
            let mut tmp = Map::new();
            if let Some(st) = step_res.get("state").or_else(|| step_res.get("status").and_then(|s| s.get("state"))) {
                tmp.insert("state".into(), st.clone());
            }
            if let Some(aw) = step_res.get("activeWindow").and_then(|v| v.as_object()) {
                let mut lean_aw = Map::new();
                for k in ["hwnd", "exe", "title"] {
                    if let Some(val) = aw.get(k) {
                        lean_aw.insert(k.into(), val.clone());
                    }
                }
                tmp.insert("activeWindow".into(), Value::Object(lean_aw));
            }
            if let Some(note) = step_res.get("note") {
                tmp.insert("note".into(), note.clone());
            }
            let compact_len = Value::Object(tmp.clone()).to_string().len();
            if budget_hit || used_chars + compact_len > MAX_MCP_BATCH_OUTPUT_CHARS {
                budget_hit = true;
                entry.insert("note".into(), json!("Output omitted due to 44k batch response budget; step executed."));
            } else {
                entry.extend(tmp);
                used_chars += compact_len;
            }
        } else {
            let serialized_len = step_res.to_string().len();
            if budget_hit || used_chars + serialized_len > MAX_MCP_BATCH_OUTPUT_CHARS {
                budget_hit = true;
                if let Some(err) = step_res.get("error") {
                    entry.insert("error".into(), err.clone());
                } else {
                    entry.insert(
                        "note".into(),
                        json!("Output omitted due to 44k batch response budget; step executed."),
                    );
                }
            } else if let Some(obj) = step_res.as_object() {
                for (k, v) in obj {
                    if k == "ok" || (ok && compact && matches!(k.as_str(), "envelope" | "note")) {
                        continue;
                    }
                    entry.insert(k.clone(), v.clone());
                }
                used_chars += serialized_len;
            } else {
                entry.insert("result".into(), step_res);
                used_chars += serialized_len;
            }
        }
        results.push(Value::Object(entry));

        if budget_hit || (!ok && stop_on_error) {
            break;
        }
    }

    let skipped = steps.len().saturating_sub(results.len());
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let summary = format!("{succeeded}/{} ok ({failed} err, {skipped} skip) · {elapsed_ms}ms", steps.len());
    state.record_tool_log("mcp_batch", &summary, if failed == 0 && !cancelled && !timed_out { "ok" } else { "error" });

    let mut out = json!({
        "ok": failed == 0 && skipped == 0 && !cancelled && !timed_out,
        "total": steps.len(),
        "executed": results.len(),
        "succeeded": succeeded,
        "failed": failed,
        "skipped": skipped,
        "durationMs": elapsed_ms,
        "truncated": budget_hit,
        "cancelled": cancelled,
        "timedOut": timed_out,
        "results": results,
    });
    if let Some(env) = latest_envelope {
        out["envelope"] = env;
    }
    if let Some(img) = last_image {
        let text = serde_json::to_string_pretty(&out).unwrap_or_else(|_| "{}".into());
        out["_mcpContent"] = json!([img, { "type": "text", "text": text }]);
    }
    out
}
