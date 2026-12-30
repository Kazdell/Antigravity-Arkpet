//! Sandboxed JavaScript (ES2023) execution engine powered by `boa_engine` (pure Rust).
//!
//! Enforces:
//! - B2-#52: Isolated `Function` compilation/execution with `"use strict"` (no raw user code interpolation).
//! - B2-#53: Closure-encapsulated native host callables (never exposed on `globalThis`);
//!   frozen & non-configurable `api` / `console` globals.
//! - B2-#54: `RuntimeLimits` (loop/recursion/stack) + locked JS OOM wrappers + Rust payload caps.
//! - B2-#55: Spill entries tagged with leaf tool's real `required_scope` and moved without `.clone()`.
//! - B2-#60: Take-and-restore `with_active_bridge` with RAII drop guard (zero UB aliasing on re-entry).

use std::cell::Cell;
use std::time::Instant;

use boa_engine::error::{EngineError, TryNativeError};
use boa_engine::{
    Context, JsError, JsNativeError, JsNativeErrorKind, JsString, JsValue, NativeFunction, Source,
};
use serde_json::{json, Map, Value};

use super::bindings::{SandboxBridge, MAX_CONSOLE_LOG_BYTES};
use super::bootstrap::JS_SANDBOX_BOOTSTRAP;
use super::super::McpState;

pub(super) const MAX_RETURN_PAYLOAD_BYTES: usize = 32 * 1024;
const MAX_HOST_CALL_PAYLOAD_BYTES: usize = 2 * 1024 * 1024;
const MAX_HOST_RESULT_BYTES: usize = 4 * 1024 * 1024;
const MAX_CONSOLE_ARG_CHARS: usize = MAX_CONSOLE_LOG_BYTES * 4;
/// L4-03: Tightened runtime limits for in-process `boa_engine 0.20`.
/// Residual risk note: `boa_engine 0.20` lacks preemptive wall-clock interrupts (`boa#3442`)
/// and `regress` lacks a native backtracking counter (`regress#140`), so defense-in-depth
/// combines pre-eval static scanning, `%RegExpPrototype%` patching, disabled `eval`/`Function`,
/// and strict loop/recursion/stack limits.
const LOOP_ITERATION_LIMIT: u64 = 200_000;
const RECURSION_LIMIT: usize = 128;
const STACK_SIZE_LIMIT: usize = 512;
const MAX_SYNTAX_NESTING_DEPTH: usize = 64;
const MAX_REGEX_LITERAL_LEN: usize = 512;
pub(super) const MAX_TEMPLATE_LITERAL_DEPTH: usize = 16;
const MAX_BRACE_STACK_DEPTH: usize = 256;

thread_local! {
    static ACTIVE_BRIDGE: Cell<*mut SandboxBridge<'static>> = const { Cell::new(std::ptr::null_mut()) };
}

struct BridgeScopeGuard {
    prev: *mut SandboxBridge<'static>,
}

impl BridgeScopeGuard {
    fn enter<'a>(bridge: &mut SandboxBridge<'a>) -> Self {
        let ptr = std::ptr::from_mut(bridge).cast::<SandboxBridge<'static>>();
        let prev = ACTIVE_BRIDGE.with(|cell| cell.replace(ptr));
        Self { prev }
    }
}

impl Drop for BridgeScopeGuard {
    fn drop(&mut self) {
        ACTIVE_BRIDGE.with(|cell| cell.set(self.prev));
    }
}

/// B2-#60: RAII guard that restores `ACTIVE_BRIDGE` after a take-and-restore borrow,
/// guaranteeing non-aliasing even on re-entry or panic unwind.
struct BridgeBorrowGuard {
    ptr: *mut SandboxBridge<'static>,
}

impl Drop for BridgeBorrowGuard {
    fn drop(&mut self) {
        ACTIVE_BRIDGE.with(|cell| cell.set(self.ptr));
    }
}

fn with_active_bridge<R>(f: impl FnOnce(&mut SandboxBridge<'_>) -> R) -> Option<R> {
    let ptr = ACTIVE_BRIDGE.with(|cell| cell.replace(std::ptr::null_mut()));
    if ptr.is_null() {
        return None;
    }
    let _restore = BridgeBorrowGuard { ptr };
    // SAFETY: `BridgeScopeGuard` guarantees `ptr` points to a live `SandboxBridge`
    // on the current thread's stack. Taking `ptr` out of `ACTIVE_BRIDGE` (leaving null)
    // prevents any re-entrant call from aliasing `&mut *ptr`, and `BridgeBorrowGuard`
    // unconditionally restores `ptr` on return or unwind.
    let bridge = unsafe { &mut *ptr };
    Some(f(bridge))
}

fn js_arg_to_string_bounded(
    args: &[JsValue],
    idx: usize,
    ctx: &mut Context,
    max_len: usize,
) -> Result<String, JsError> {
    let Some(val) = args.get(idx) else {
        return Ok(String::new());
    };
    let s = val.to_string(ctx)?;
    if s.len() > max_len {
        return Err(JsNativeError::range()
            .with_message(format!(
                "MEMORY_LIMIT_EXCEEDED: host argument exceeds {max_len} byte cap"
            ))
            .into());
    }
    let out = s.to_std_string_escaped();
    if out.len() > max_len {
        return Err(JsNativeError::range()
            .with_message(format!(
                "MEMORY_LIMIT_EXCEEDED: host argument exceeds {max_len} byte cap"
            ))
            .into());
    }
    Ok(out)
}

/// P1-04: Zero-allocation serialized JSON byte-size estimator with early exit past `cap`.
fn estimate_json_bytes_bounded(val: &Value, cap: usize) -> usize {
    fn walk(v: &Value, acc: &mut usize, cap: usize) {
        if *acc > cap { return; }
        match v {
            Value::Null => *acc = acc.saturating_add(4),
            Value::Bool(b) => *acc = acc.saturating_add(if *b { 4 } else { 5 }),
            Value::Number(_) => *acc = acc.saturating_add(16),
            Value::String(s) => *acc = acc.saturating_add(s.len().saturating_add(2)),
            Value::Array(arr) => {
                *acc = acc.saturating_add(2);
                for (i, item) in arr.iter().enumerate() {
                    if i > 0 { *acc = acc.saturating_add(1); }
                    walk(item, acc, cap);
                    if *acc > cap { return; }
                }
            }
            Value::Object(map) => {
                *acc = acc.saturating_add(2);
                for (i, (k, item)) in map.iter().enumerate() {
                    if i > 0 { *acc = acc.saturating_add(1); }
                    *acc = acc.saturating_add(k.len().saturating_add(3));
                    walk(item, acc, cap);
                    if *acc > cap { return; }
                }
            }
        }
    }
    let mut acc = 0usize;
    walk(val, &mut acc, cap);
    acc
}

fn host_call_trampoline(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> Result<JsValue, JsError> {
    let tool = js_arg_to_string_bounded(args, 0, ctx, 128)?;
    let payload_str = js_arg_to_string_bounded(args, 1, ctx, MAX_HOST_CALL_PAYLOAD_BYTES)?;
    let parsed_args: Map<String, Value> = if payload_str.trim().is_empty() {
        Map::new()
    } else {
        match serde_json::from_str::<Value>(&payload_str) {
            Ok(Value::Object(map)) => map,
            Ok(Value::Null) => Map::new(),
            Ok(_) => {
                let hint = super::registry::tool_signature_hint(&tool)
                    .map(|h| format!(". Expected: {h}"))
                    .unwrap_or_default();
                return Err(JsNativeError::typ()
                    .with_message(format!("Tool arguments must be a JSON object{hint}"))
                    .into());
            }
            Err(e) => {
                let hint = super::registry::tool_signature_hint(&tool)
                    .map(|h| format!(". Expected: {h}"))
                    .unwrap_or_default();
                return Err(JsNativeError::syntax()
                    .with_message(format!("Invalid tool arguments JSON: {e}{hint}"))
                    .into());
            }
        }
    };

    let outcome = with_active_bridge(|bridge| bridge.invoke_tool(&tool, parsed_args));
    match outcome {
        None => Err(JsNativeError::error()
            .with_message("SANDBOX_ERROR: host bridge unavailable")
            .into()),
        Some(Ok(val)) => {
            // P1-04: Avoid Rust serde_json::to_string + JS JSON.parse round-trip on every tool call;
            // enforce MAX_HOST_RESULT_BYTES via zero-alloc byte bound before direct Value -> JsValue conversion.
            let est_bytes = estimate_json_bytes_bounded(&val, MAX_HOST_RESULT_BYTES);
            if est_bytes > MAX_HOST_RESULT_BYTES {
                return Err(JsNativeError::range()
                    .with_message(format!(
                        "MEMORY_LIMIT_EXCEEDED: tool '{}' result {} bytes exceeds {} byte sandbox cap",
                        tool, est_bytes, MAX_HOST_RESULT_BYTES
                    ))
                    .into());
            }
            JsValue::from_json(&val, ctx).map_err(|e| {
                JsNativeError::error()
                    .with_message(format!(
                        "SANDBOX_ERROR: failed to convert tool '{}' response to JS value: {e}",
                        tool
                    ))
                    .into()
            })
        }
        Some(Err(msg)) => Err(JsNativeError::error().with_message(msg).into()),
    }
}

fn host_log_trampoline(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> Result<JsValue, JsError> {
    let level = js_arg_to_string_bounded(args, 0, ctx, 16)?;
    let msg = match args.get(1) {
        None => String::new(),
        Some(val) => {
            let s = val.to_string(ctx)?;
            if s.len() > MAX_CONSOLE_ARG_CHARS {
                "[log entry exceeded cap; truncated]".to_string()
            } else {
                s.to_std_string_escaped()
            }
        }
    };
    let _ = with_active_bridge(|bridge| {
        bridge.push_console(&level, &msg);
    });
    Ok(JsValue::undefined())
}

enum BoaEvalOutput {
    Value { val: Value, payload_bytes: usize },
    OversizedSpillable { serialized: String },
    OversizedUnspillable { approx_bytes: usize },
}

fn extract_panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("internal engine panic")
}

pub(super) fn format_sandbox_panic_error(msg: &str) -> (&'static str, String) {
    (
        "JS_ENGINE_ERROR",
        format!(
            "Sandbox JS engine error ({msg}). Retry with simpler ES2023 syntax (avoid complex nested let/const block declarations or use var/helper functions)."
        ),
    )
}

pub(super) fn run_js_sandbox(
    state: &McpState,
    code: &str,
    scopes: &[String],
    session_id: &str,
    timeout_secs: u64,
    outer_precharged: bool,
) -> Value {
    let started = Instant::now();
    let deadline = started + std::time::Duration::from_secs(timeout_secs);
    let mut bridge = SandboxBridge::new(state, scopes, session_id, Some(deadline), outer_precharged);

    let eval_result = {
        let _guard = BridgeScopeGuard::enter(&mut bridge);
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute_in_boa(code))) {
            Ok(res) => res,
            Err(payload) => Err(format_sandbox_panic_error(extract_panic_message(payload.as_ref()))),
        }
    };

    let total_us = started.elapsed().as_micros().min(u32::MAX as u128) as u32;
    let os_tool_us = bridge.os_tool_us.min(total_us as u64) as u32;
    let boa_us = total_us.saturating_sub(os_tool_us);
    super::super::http_transport::set_active_tool_exec("mcp_execute", total_us, boa_us, os_tool_us);
    let elapsed_ms = (total_us / 1000) as u64;

    // Structured abort from `SandboxBridge` takes precedence over generic JS exception wrapping.
    if let Some(out) = bridge.take_abort_json(elapsed_ms) {
        return out;
    }

    match eval_result {
        Ok(BoaEvalOutput::OversizedSpillable { serialized }) => {
            // B2-#55: Use leaf tool's real required_scope and move `serialized` directly without `.clone()`.
            let serialized_len = serialized.len();
            let spill_scope = bridge.required_spill_scope();
            let spill_res = state.spill_store.put(session_id, &spill_scope, serialized);
            let mut out = json!({
                "ok": false,
                "code": "PAYLOAD_TOO_LARGE",
                "error": format!(
                    "Return payload {} bytes exceeds {} byte limit. Filter or summarize inside JS, or read chunks via api.ws.readSpill.",
                    serialized_len,
                    MAX_RETURN_PAYLOAD_BYTES
                ),
                "sizeBytes": serialized_len,
                "totalBytes": serialized_len,
                "maxBytes": MAX_RETURN_PAYLOAD_BYTES,
                "apiCalls": bridge.api_calls,
                "durationMs": elapsed_ms,
                "logs": bridge.console_logs,
            });
            match spill_res {
                Ok(sid) => {
                    out["spillId"] = json!(sid);
                    out["spillTtlSecs"] = json!(super::spill::SPILL_TTL_SECS);
                    out["hint"] = json!(format!("Call api.ws.readSpill({{ id: '{sid}', offset: 0, limit: 24576 }}) within 60s."));
                }
                Err(super::spill::SpillPutError::EmptySessionId) => {
                    out["hint"] = json!("Active MCP session is required to spill oversized payloads; summarize inside JS.");
                }
                Err(super::spill::SpillPutError::PayloadTooLarge { size_bytes, max_bytes }) => {
                    out["hint"] = json!(format!(
                        "Payload ({size_bytes} bytes) also exceeded {max_bytes} byte spill cap; summarize inside JS."
                    ));
                }
            }
            if bridge.console_truncated {
                out["logsTruncated"] = json!(true);
            }
            out
        }
        Ok(BoaEvalOutput::OversizedUnspillable { approx_bytes }) => {
            let mut out = json!({
                "ok": false,
                "code": "PAYLOAD_TOO_LARGE",
                "error": format!(
                    "Return payload {} bytes exceeds {} byte limit (and {} byte spill cap). Filter or summarize inside JS.",
                    approx_bytes,
                    MAX_RETURN_PAYLOAD_BYTES,
                    super::spill::MAX_SPILL_ENTRY_BYTES
                ),
                "sizeBytes": approx_bytes,
                "totalBytes": approx_bytes,
                "maxBytes": MAX_RETURN_PAYLOAD_BYTES,
                "apiCalls": bridge.api_calls,
                "durationMs": elapsed_ms,
                "logs": bridge.console_logs,
            });
            if bridge.console_truncated {
                out["logsTruncated"] = json!(true);
            }
            out
        }
        Ok(BoaEvalOutput::Value { val, payload_bytes }) => {
            let mut out = json!({
                "ok": true,
                "result": val,
                "payloadBytes": payload_bytes,
                "budgetRemaining": MAX_RETURN_PAYLOAD_BYTES.saturating_sub(payload_bytes),
                "apiCalls": bridge.api_calls,
                "durationMs": elapsed_ms,
                "logs": bridge.console_logs,
            });
            if bridge.console_truncated {
                out["logsTruncated"] = json!(true);
            }
            out
        }
        Err((err_code, err_msg)) => {
            let mut out = json!({
                "ok": false,
                "code": err_code,
                "error": err_msg,
                "apiCalls": bridge.api_calls,
                "durationMs": elapsed_ms,
                "logs": bridge.console_logs,
            });
            if err_code == "JS_ENGINE_ERROR" {
                out["fallbackAvailable"] = json!(true);
                out["fallbackHint"] = json!("Retry using pure-Rust pipeline: mcp_execute({ steps: [...] })");
            }
            if bridge.console_truncated {
                out["logsTruncated"] = json!(true);
            }
            out
        }
    }
}

/// L4-03: Pre-eval static source scan rejecting excessive bracket nesting and ReDoS regex literals
/// before `boa_engine` parses or compiles the script.
/// Wave 16C: O(N) template literal ${...} nesting depth scanner with regex & brace-stack cap.
pub(super) fn check_template_literal_depth(code: &str, max_depth: usize) -> Result<(), &'static str> {
    let b = code.as_bytes();
    let mut i = 0usize;
    let mut tpl_depth = 0usize;
    let mut brace_stack: Vec<bool> = Vec::new();
    let mut in_template = false;
    let mut prev_sig: u8 = b';';
    while i < b.len() {
        if in_template {
            match b[i] {
                b'\\' => { i = (i + 2).min(b.len()); }
                0x60 => { in_template = false; prev_sig = b'0'; i += 1; }
                b'$' if i + 1 < b.len() && b[i + 1] == b'{' => {
                    tpl_depth += 1;
                    if tpl_depth > max_depth { return Err("Template literal nesting depth exceeds limit"); }
                    if brace_stack.len() >= MAX_BRACE_STACK_DEPTH { return Err("Brace nesting stack exceeds limit"); }
                    brace_stack.push(true);
                    in_template = false;
                    prev_sig = b'{';
                    i += 2;
                }
                _ => { i += 1; }
            }
            continue;
        }
        let c = b[i];
        if matches!(c, b' ' | b'\t' | b'\r' | b'\n') { i += 1; continue; }
        if c == b'/' && i + 1 < b.len() && b[i + 1] == b'/' {
            i += 2;
            while i < b.len() && b[i] != b'\n' { i += 1; }
            continue;
        }
        if c == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') { i += 1; }
            i = (i + 2).min(b.len());
            continue;
        }
        if c == b'"' || c == b'\'' {
            let q = c;
            i += 1;
            while i < b.len() {
                if b[i] == b'\\' { i = (i + 2).min(b.len()); continue; }
                if b[i] == q { i += 1; break; }
                i += 1;
            }
            prev_sig = b'0';
            continue;
        }
        if c == 0x60 { in_template = true; i += 1; continue; }
        let can_regex = matches!(
            prev_sig,
            b';' | b'(' | b'[' | b'{' | b',' | b'=' | b':' | b'?' | b'!' | b'&' | b'|' | b'^' | b'~' | b'+' | b'-' | b'*' | b'%' | b'<' | b'>'
        ) || ends_with_regex_prefix_keyword(&b[..i]);
        if c == b'/' && can_regex {
            i += 1;
            let mut in_cls = false;
            while i < b.len() {
                if b[i] == b'\\' { i = (i + 2).min(b.len()); continue; }
                if b[i] == b'[' { in_cls = true; }
                else if b[i] == b']' { in_cls = false; }
                else if b[i] == b'/' && !in_cls { i += 1; break; }
                else if b[i] == b'\n' || b[i] == b'\r' { break; }
                i += 1;
            }
            while i < b.len() && b[i].is_ascii_alphabetic() { i += 1; }
            prev_sig = b'0';
            continue;
        }
        if c == b'{' {
            if brace_stack.len() >= MAX_BRACE_STACK_DEPTH { return Err("Brace nesting stack exceeds limit"); }
            brace_stack.push(false);
        } else if c == b'}' {
            if let Some(is_tpl) = brace_stack.pop() {
                if is_tpl {
                    tpl_depth = tpl_depth.saturating_sub(1);
                    in_template = true;
                    i += 1;
                    continue;
                }
            }
        }
        prev_sig = c;
        i += 1;
    }
    Ok(())
}

pub(super) fn scan_js_source_safety(src: &str) -> Result<(), (&'static str, String)> {
    check_template_literal_depth(src, MAX_TEMPLATE_LITERAL_DEPTH)
        .map_err(|msg| ("JS_ENGINE_ERROR", msg.to_string()))?;
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut prev_sig: u8 = b';';
    while i < bytes.len() {
        let b = bytes[i];
        if b == b' ' || b == b'\t' || b == b'\r' || b == b'\n' {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'"' || b == b'\'' || b == b'`' {
            let quote = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            prev_sig = b'0';
            continue;
        }
        let can_start_regex = matches!(
            prev_sig,
            b';' | b'(' | b'[' | b'{' | b',' | b'=' | b':' | b'?' | b'!' | b'&' | b'|' | b'^' | b'~' | b'+' | b'-' | b'*' | b'%' | b'<' | b'>'
        ) || ends_with_regex_prefix_keyword(&bytes[..i]);
        if b == b'/' && can_start_regex {
            let start = i + 1;
            i += 1;
            let mut in_class = false;
            let mut closed = false;
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if c == b'[' {
                    in_class = true;
                } else if c == b']' {
                    in_class = false;
                } else if c == b'/' && !in_class {
                    closed = true;
                    break;
                } else if c == b'\n' || c == b'\r' {
                    break;
                }
                i += 1;
            }
            if closed {
                let pat = &src[start..i];
                validate_regex_pattern_static(pat)?;
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                prev_sig = b'0';
                continue;
            }
        }
        if b == b'(' || b == b'[' || b == b'{' {
            depth += 1;
            if depth > MAX_SYNTAX_NESTING_DEPTH {
                return Err((
                    "SYNTAX_LIMIT_EXCEEDED",
                    format!("Script nesting depth exceeds {MAX_SYNTAX_NESTING_DEPTH} limit"),
                ));
            }
        } else if b == b')' || b == b']' || b == b'}' {
            depth = depth.saturating_sub(1);
        }
        prev_sig = b;
        i += 1;
    }
    Ok(())
}

fn ends_with_regex_prefix_keyword(prefix: &[u8]) -> bool {
    let mut end = prefix.len();
    while end > 0 && matches!(prefix[end - 1], b' ' | b'\t' | b'\r' | b'\n') {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && (prefix[start - 1].is_ascii_alphanumeric() || prefix[start - 1] == b'_' || prefix[start - 1] == b'$') {
        start -= 1;
    }
    if start == end {
        return false;
    }
    matches!(
        &prefix[start..end],
        b"return"
            | b"throw"
            | b"case"
            | b"in"
            | b"of"
            | b"typeof"
            | b"void"
            | b"delete"
            | b"await"
            | b"yield"
            | b"else"
    )
}

fn validate_regex_pattern_static(pat: &str) -> Result<(), (&'static str, String)> {
    if pat.len() > MAX_REGEX_LITERAL_LEN {
        return Err((
            "REGEX_DENIED",
            format!("Regex literal exceeds {MAX_REGEX_LITERAL_LEN} char limit"),
        ));
    }
    let bytes = pat.as_bytes();
    let mut in_class = false;
    let mut escaped = false;
    let mut stack: Vec<(bool, bool)> = Vec::new();
    for (idx, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            continue;
        }
        if b == b'[' && !in_class {
            in_class = true;
            continue;
        }
        if b == b']' && in_class {
            in_class = false;
            continue;
        }
        if in_class {
            continue;
        }
        match b {
            b'(' => {
                if stack.len() >= 12 {
                    return Err(("REGEX_DENIED", "Regex group nesting exceeds limit".into()));
                }
                stack.push((false, false));
            }
            b'|' => {
                if let Some(top) = stack.last_mut() {
                    top.1 = true;
                }
            }
            b')' => {
                if let Some((has_q, has_alt)) = stack.pop() {
                    let next = bytes.get(idx + 1).copied().unwrap_or(0);
                    let outer_q = matches!(next, b'+' | b'*' | b'{');
                    if outer_q && (has_q || has_alt) {
                        return Err((
                            "REGEX_DENIED",
                            "Nested quantifier or quantified alternation in regex literal rejected".into(),
                        ));
                    }
                    if let Some(parent) = stack.last_mut() {
                        if has_q || outer_q {
                            parent.0 = true;
                        }
                    }
                }
            }
            b'+' | b'*' | b'{' => {
                if let Some(top) = stack.last_mut() {
                    top.0 = true;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn execute_in_boa(user_code: &str) -> Result<BoaEvalOutput, (&'static str, String)> {
    scan_js_source_safety(user_code)?;
    let mut ctx = Context::default();
    {
        let limits = ctx.runtime_limits_mut();
        limits.set_loop_iteration_limit(LOOP_ITERATION_LIMIT);
        limits.set_recursion_limit(RECURSION_LIMIT);
        limits.set_stack_size_limit(STACK_SIZE_LIMIT);
    }

    // B2-#53: Pass native host callables strictly as closure arguments, never on `globalThis`.
    let call_fn = NativeFunction::from_copy_closure(host_call_trampoline).to_js_function(ctx.realm());
    let log_fn = NativeFunction::from_copy_closure(host_log_trampoline).to_js_function(ctx.realm());

    static BOOTSTRAP_SRC: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let bootstrap = BOOTSTRAP_SRC
        .get_or_init(|| JS_SANDBOX_BOOTSTRAP.replace("__DESKTOP_METHODS__", super::desktop_sdk::DESKTOP_API_JS));
    let init_val = ctx
        .eval(Source::from_bytes(bootstrap.as_bytes()))
        .map_err(|e| ("SANDBOX_INIT_ERROR", format!("Bootstrap error: {e}")))?;
    let Some(init_fn) = init_val.as_callable() else {
        return Err(("SANDBOX_INIT_ERROR", "Bootstrap did not return initializer function".into()));
    };
    let runner_val = init_fn
        .call(
            &JsValue::undefined(),
            &[JsValue::from(call_fn), JsValue::from(log_fn)],
            &mut ctx,
        )
        .map_err(|e| ("SANDBOX_INIT_ERROR", format!("Bootstrap init error: {e}")))?;
    let Some(runner_fn) = runner_val.as_callable() else {
        return Err(("SANDBOX_INIT_ERROR", "Bootstrap did not return sandbox runner".into()));
    };

    // B2-#52: Pass user_code as a JS string value into the isolated Function-based runner
    // instead of raw string interpolation into an IIFE.
    let user_source = JsValue::from(JsString::from(user_code));
    let js_val = match runner_fn.call(&JsValue::undefined(), &[user_source], &mut ctx) {
        Ok(v) => v,
        Err(err) => return Err(classify_js_error(&err, &mut ctx)),
    };

    if js_val.is_undefined() {
        return Ok(BoaEvalOutput::Value {
            val: Value::Null,
            payload_bytes: 4,
        });
    }

    let js_str = js_val
        .to_string(&mut ctx)
        .map_err(|err| classify_js_error(&err, &mut ctx))?;

    // B2-#54: Enforce Rust-side return payload ceiling before converting/parsing giant strings.
    if js_str.len() > super::spill::MAX_SPILL_ENTRY_BYTES {
        return Ok(BoaEvalOutput::OversizedUnspillable {
            approx_bytes: js_str.len(),
        });
    }

    let json_str = js_str.to_std_string_escaped();
    let payload_bytes = json_str.len();
    if payload_bytes > MAX_RETURN_PAYLOAD_BYTES {
        if payload_bytes > super::spill::MAX_SPILL_ENTRY_BYTES {
            return Ok(BoaEvalOutput::OversizedUnspillable {
                approx_bytes: payload_bytes,
            });
        }
        return Ok(BoaEvalOutput::OversizedSpillable {
            serialized: json_str,
        });
    }

    let val = serde_json::from_str::<Value>(&json_str)
        .map_err(|e| ("JS_ERROR", format!("Return value is not valid JSON: {e}")))?;
    Ok(BoaEvalOutput::Value { val, payload_bytes })
}

/// B2-#62: Classify Boa errors via typed `TryNativeError` / `JsNativeErrorKind` variants.
fn classify_js_error(err: &JsError, ctx: &mut Context) -> (&'static str, String) {
    match err.try_native(ctx) {
        Ok(native) => {
            let nmsg = native.to_string();
            if matches!(native.kind(), JsNativeErrorKind::Range)
                && native.message().starts_with("MEMORY_LIMIT_EXCEEDED")
            {
                return ("MEMORY_LIMIT_EXCEEDED", nmsg);
            }
            if matches!(native.kind(), JsNativeErrorKind::Syntax)
                && native.message().starts_with("REGEX_DENIED")
            {
                return ("REGEX_DENIED", nmsg);
            }
            return ("JS_ERROR", nmsg);
        }
        Err(TryNativeError::EngineError {
            source: EngineError::RuntimeLimit(limit_err),
        }) => {
            return (
                "TIMEOUT",
                format!("TIMEOUT: script hit sandbox execution limit ({limit_err})"),
            );
        }
        Err(_) => {}
    }
    let msg = err.to_string();
    if msg.contains("MEMORY_LIMIT_EXCEEDED") {
        return ("MEMORY_LIMIT_EXCEEDED", msg);
    }
    if msg.contains("REGEX_DENIED") {
        return ("REGEX_DENIED", msg);
    }
    ("JS_ERROR", msg)
}

#[cfg(test)]
mod tests;