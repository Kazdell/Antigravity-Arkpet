//! Sandboxed JavaScript (ES2023) execution engine powered by `boa_engine` (pure Rust).
//!
//! Enforces:
//! - Bulk-allocation (`64 MB`) + loop-iteration (`400_000`) & recursion (`256`) guard
//!   (practical DoS/OOM guard on `boa_engine`, rather than a byte-exact GC heap tracker),
//!   plus wall-clock deadline checks on every FFI call.
//! - Frozen `api` & `console` globals only; raw host hooks deleted before user code runs.
//! - 32 KB JSON return payload cap (`PAYLOAD_TOO_LARGE`).

use std::cell::Cell;
use std::time::Instant;

use boa_engine::{js_string, Context, JsError, JsNativeError, JsValue, NativeFunction, Source};
use serde_json::{json, Map, Value};

use super::bindings::{SandboxBridge, JS_SANDBOX_BOOTSTRAP};
use super::super::McpState;

pub(super) const MAX_RETURN_PAYLOAD_BYTES: usize = 32 * 1024;
/// Bulk-allocation + loop-iteration guard cap: cuts infinite/runaway JS loops quickly
/// while leaving ample headroom for multi-file workspace loops.
const LOOP_ITERATION_LIMIT: u64 = 400_000;
const RECURSION_LIMIT: usize = 256;
const STACK_SIZE_LIMIT: usize = 1024;

thread_local! {
    static ACTIVE_BRIDGE: Cell<*mut SandboxBridge<'static>> = const { Cell::new(std::ptr::null_mut()) };
}

struct BridgeScopeGuard {
    prev: *mut SandboxBridge<'static>,
}

impl BridgeScopeGuard {
    fn enter<'a>(bridge: &mut SandboxBridge<'a>) -> Self {
        let ptr = std::ptr::from_mut(bridge).cast::<SandboxBridge<'static>>();
        let prev = ACTIVE_BRIDGE.with(|cell| {
            let old = cell.get();
            cell.set(ptr);
            old
        });
        Self { prev }
    }
}

impl Drop for BridgeScopeGuard {
    fn drop(&mut self) {
        ACTIVE_BRIDGE.with(|cell| cell.set(self.prev));
    }
}

fn with_active_bridge<R>(f: impl FnOnce(&mut SandboxBridge<'_>) -> R) -> Option<R> {
    ACTIVE_BRIDGE.with(|cell| {
        let ptr = cell.get();
        if ptr.is_null() {
            None
        } else {
            // SAFETY: `BridgeScopeGuard` guarantees `ptr` points to a live `SandboxBridge`
            // on the current thread's stack and restores the previous pointer on drop/unwind.
            let bridge = unsafe { &mut *ptr };
            Some(f(bridge))
        }
    })
}

fn js_arg_to_string(args: &[JsValue], idx: usize, ctx: &mut Context) -> Result<String, JsError> {
    let Some(val) = args.get(idx) else {
        return Ok(String::new());
    };
    let s = val.to_string(ctx)?;
    Ok(s.to_std_string_escaped())
}

fn host_call_trampoline(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> Result<JsValue, JsError> {
    let tool = js_arg_to_string(args, 0, ctx)?;
    let payload_str = js_arg_to_string(args, 1, ctx)?;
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
            let serialized = serde_json::to_string(&val).unwrap_or_else(|_| "{}".into());
            Ok(JsValue::from(js_string!(serialized)))
        }
        Some(Err(msg)) => Err(JsNativeError::error().with_message(msg).into()),
    }
}

fn host_log_trampoline(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> Result<JsValue, JsError> {
    let level = js_arg_to_string(args, 0, ctx)?;
    let msg = js_arg_to_string(args, 1, ctx)?;
    let _ = with_active_bridge(|bridge| {
        bridge.push_console(&level, &msg);
    });
    Ok(JsValue::undefined())
}

pub(super) fn run_js_sandbox(
    state: &McpState,
    code: &str,
    scopes: &[String],
    session_id: &str,
    timeout_secs: u64,
) -> Value {
    let started = Instant::now();
    let deadline = started + std::time::Duration::from_secs(timeout_secs);
    let mut bridge = SandboxBridge::new(state, scopes, session_id, deadline);

    let eval_result = {
        let _guard = BridgeScopeGuard::enter(&mut bridge);
        execute_in_boa(code)
    };

    let elapsed_ms = started.elapsed().as_millis() as u64;

    // Structured abort from `SandboxBridge` takes precedence over generic JS exception wrapping.
    if let Some(abort) = bridge.take_abort() {
        let mut out = json!({
            "ok": false,
            "code": abort.code,
            "error": abort.error,
            "apiCalls": bridge.api_calls,
            "durationMs": elapsed_ms,
            "logs": bridge.console_logs,
        });
        if let Some(tool) = abort.tool {
            out["tool"] = json!(tool);
        }
        if let Some(target) = abort.target {
            out["target"] = json!(target);
        }
        if let Some(hint) = abort.hint {
            out["hint"] = json!(hint);
        }
        if bridge.console_truncated {
            out["logsTruncated"] = json!(true);
        }
        return out;
    }

    match eval_result {
        Ok(val) => {
            let serialized = serde_json::to_string(&val).unwrap_or_else(|_| "null".into());
            if serialized.len() > MAX_RETURN_PAYLOAD_BYTES {
                let spill_id = state.spill_store.put(session_id, "ws:read", serialized.clone());
                let mut out = json!({
                    "ok": false,
                    "code": "PAYLOAD_TOO_LARGE",
                    "error": format!(
                        "Return payload {} bytes exceeds {} byte limit. Filter or summarize inside JS, or read chunks via api.ws.readSpill.",
                        serialized.len(),
                        MAX_RETURN_PAYLOAD_BYTES
                    ),
                    "sizeBytes": serialized.len(),
                    "totalBytes": serialized.len(),
                    "maxBytes": MAX_RETURN_PAYLOAD_BYTES,
                    "apiCalls": bridge.api_calls,
                    "durationMs": elapsed_ms,
                    "logs": bridge.console_logs,
                });
                if let Some(sid) = spill_id {
                    out["spillId"] = json!(sid);
                    out["spillTtlSecs"] = json!(super::spill::SPILL_TTL_SECS);
                    out["hint"] = json!(format!("Call api.ws.readSpill({{ id: '{sid}', offset: 0, limit: 24576 }}) within 60s."));
                }
                return out;
            }
            let mut out = json!({
                "ok": true,
                "result": val,
                "payloadBytes": serialized.len(),
                "budgetRemaining": MAX_RETURN_PAYLOAD_BYTES.saturating_sub(serialized.len()),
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
            if bridge.console_truncated {
                out["logsTruncated"] = json!(true);
            }
            out
        }
    }
}

fn execute_in_boa(user_code: &str) -> Result<Value, (&'static str, String)> {
    let mut ctx = Context::default();
    {
        let limits = ctx.runtime_limits_mut();
        limits.set_loop_iteration_limit(LOOP_ITERATION_LIMIT);
        limits.set_recursion_limit(RECURSION_LIMIT);
        limits.set_stack_size_limit(STACK_SIZE_LIMIT);
    }

    let call_fn = NativeFunction::from_copy_closure(host_call_trampoline);
    let log_fn = NativeFunction::from_copy_closure(host_log_trampoline);

    ctx.register_global_builtin_callable(js_string!("__petHostCall"), 2, call_fn)
        .map_err(|e| ("SANDBOX_INIT_ERROR", format!("Failed to register host call: {e}")))?;
    ctx.register_global_builtin_callable(js_string!("__petHostLog"), 2, log_fn)
        .map_err(|e| ("SANDBOX_INIT_ERROR", format!("Failed to register host log: {e}")))?;

    let _ = ctx.global_object().set(
        js_string!("__petSandboxVersion"),
        JsValue::from(js_string!("1")),
        false,
        &mut ctx,
    );

    ctx.eval(Source::from_bytes(JS_SANDBOX_BOOTSTRAP))
        .map_err(|e| ("SANDBOX_INIT_ERROR", format!("Bootstrap error: {e}")))?;

    let wrapped = format!(
        "(function() {{\n  const __res = (function() {{\n\"use strict\";\n{user_code}\n  }})();\n  if (__res === undefined) return \"null\";\n  const __json = JSON.stringify(__res);\n  return __json === undefined ? \"null\" : __json;\n}})()"
    );
    let js_val = match ctx.eval(Source::from_bytes(&wrapped)) {
        Ok(v) => v,
        Err(err) => return Err(classify_js_error(&err, &mut ctx)),
    };

    if js_val.is_undefined() {
        return Ok(Value::Null);
    }

    let json_str = js_val
        .to_string(&mut ctx)
        .map_err(|err| classify_js_error(&err, &mut ctx))?
        .to_std_string_escaped();

    serde_json::from_str::<Value>(&json_str)
        .map_err(|e| ("JS_ERROR", format!("Return value is not valid JSON: {e}")))
}

fn classify_js_error(err: &JsError, ctx: &mut Context) -> (&'static str, String) {
    let msg = err.to_string();
    if msg.contains("MEMORY_LIMIT_EXCEEDED") {
        return ("MEMORY_LIMIT_EXCEEDED", msg);
    }
    if msg.contains("RuntimeLimit")
        || msg.contains("loop iteration")
        || msg.contains("Maximum loop")
        || msg.contains("recursion limit")
        || msg.contains("stack size")
    {
        return (
            "TIMEOUT",
            format!("TIMEOUT: script hit sandbox execution limit ({msg})"),
        );
    }
    if let Ok(native) = err.try_native(ctx) {
        let nmsg = native.to_string();
        if nmsg.contains("MEMORY_LIMIT_EXCEEDED") {
            return ("MEMORY_LIMIT_EXCEEDED", nmsg);
        }
        if nmsg.contains("RuntimeLimit") || nmsg.contains("loop") {
            return (
                "TIMEOUT",
                format!("TIMEOUT: script hit sandbox execution limit ({nmsg})"),
            );
        }
        return ("JS_ERROR", nmsg);
    }
    ("JS_ERROR", msg)
}
