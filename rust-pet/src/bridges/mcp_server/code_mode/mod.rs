//! Cloudflare Code Mode MCP (`mcp_search` + `mcp_execute`, Code Mode Only).
//!
//! - `registry.rs` (owned by N4): static JS SDK catalog & scope-aware `mcp_search_docs`.
//! - `bindings.rs`: security-enforced FFI bridge (`has_tool_scope`, rate limit, fail-fast approval, FFI deadline).
//! - `sandbox.rs`: pure-Rust `boa_engine` ES2023 sandbox.

mod bindings;
pub(super) mod registry;
mod resources;
mod rpc;
pub(super) use self::rpc::handle_jsonrpc_with_session;
#[cfg(test)]
pub(super) use self::rpc::handle_jsonrpc;
mod sandbox;
pub(crate) mod spill;

use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{json, Map, Value};

use super::{McpState, MAX_CONCURRENT_READ_EXEC};

const DEFAULT_CODE_EXEC_TIMEOUT_SECS: u64 = 20;
const MAX_CODE_EXEC_TIMEOUT_SECS: u64 = 25;
const MAX_CODE_INPUT_BYTES: usize = 64 * 1024;

pub(super) struct CodeExecSlotGuard<'a>(&'a AtomicUsize);

impl<'a> CodeExecSlotGuard<'a> {
    pub(super) fn try_acquire(counter: &'a AtomicUsize, limit: usize) -> Option<Self> {
        let mut cur = counter.load(Ordering::Acquire);
        loop {
            if cur >= limit {
                return None;
            }
            match counter.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self(counter)),
                Err(actual) => cur = actual,
            }
        }
    }
}

impl Drop for CodeExecSlotGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

pub(super) fn tool_mcp_search(state: &McpState, args: &Map<String, Value>, scopes: &[String]) -> Value {
    let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let category = args.get("category").and_then(|v| v.as_str());
    let res = registry::mcp_search_docs(query, category, scopes);
    state.record_tool_log("mcp_search", query, "ok");
    res
}

pub(super) fn tool_mcp_execute(
    state: &McpState,
    args: &Map<String, Value>,
    scopes: &[String],
    session_id: &str,
) -> Value {
    let code = args.get("code").and_then(|v| v.as_str()).unwrap_or("");
    if code.trim().is_empty() {
        return json!({ "ok": false, "code": "INVALID_ARGS", "error": "code is required" });
    }
    if code.len() > MAX_CODE_INPUT_BYTES {
        return json!({
            "ok": false,
            "code": "INVALID_ARGS",
            "error": format!("code exceeds max {} bytes", MAX_CODE_INPUT_BYTES)
        });
    }

    let timeout_secs = args
        .get("timeout_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_CODE_EXEC_TIMEOUT_SECS)
        .clamp(1, MAX_CODE_EXEC_TIMEOUT_SECS);

    // P21 (QA-hardened): Acquire Read-lane slot (24) first; Write/Shell lane (12) is acquired lazily in bindings.rs.
    let Some(_slot) = CodeExecSlotGuard::try_acquire(&state.code_exec_inflight, MAX_CONCURRENT_READ_EXEC) else {
        state.record_tool_log("mcp_execute", "busy", "rate_limited");
        return json!({
            "ok": false,
            "code": "BUSY",
            "error": format!("MAX_CONCURRENT_READ_EXEC ({MAX_CONCURRENT_READ_EXEC}) reached; retry shortly")
        });
    };

    let res = sandbox::run_js_sandbox(state, code, scopes, session_id, timeout_secs);
    let verdict = if res.get("ok") == Some(&Value::Bool(true)) {
        "ok"
    } else if res.get("code").and_then(|v| v.as_str()) == Some("APPROVAL_REQUIRED") {
        "approval_required"
    } else {
        "error"
    };
    let calls = res.get("apiCalls").and_then(|v| v.as_u64()).unwrap_or(0);
    let dur = res.get("durationMs").and_then(|v| v.as_u64()).unwrap_or(0);
    state.record_tool_log("mcp_execute", &format!("{calls} calls · {dur}ms"), verdict);
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::assistant::{new_id, AssistantStore};
    use std::sync::{mpsc, Arc};

    fn mk_state_with_workspace(
        allow_write: bool,
        allow_shell: bool,
    ) -> (McpState, std::path::PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("rust_pet_code_mode_{}", new_id("cm")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let ws_root = dir.join("ws");
        let _ = std::fs::create_dir_all(&ws_root);
        let root_str = ws_root.to_string_lossy().to_string();
        let ws = store.create_workspace("TestWS", Some(&root_str)).unwrap();
        store.update_workspace_flags(&ws.id, Some(allow_write), Some(allow_shell));
        let (tx, _rx) = mpsc::channel();
        (McpState::new_for_test(store, tx), dir, ws.id)
    }

    /// AC4: Single-turn JS loop inspecting multiple workspace files and returning compact JSON (< 2 KB).
    #[test]
    fn test_ac4_single_turn_js_loop_returns_compact_json() {
        let (state, dir, _) = mk_state_with_workspace(true, false);
        let ws_root = dir.join("ws");
        for i in 0..5 {
            std::fs::write(
                ws_root.join(format!("file_{i}.rs")),
                format!("// file {i}\nfn f{i}() {{ let _x = {i}; }}\n"),
            )
            .unwrap();
        }
        let scopes = vec!["pet:read".to_string(), "pet:write".to_string()];
        let code = r#"
            const listing = api.ws.list({});
            const files = (listing.entries || []).filter(e => !e.isDir);
            const summary = [];
            for (const f of files) {
                const content = api.ws.read({ path: f.path });
                summary.push({ name: f.name, lines: (content.content || "").split("\n").length });
            }
            console.log("scanned", summary.length, "files");
            return { count: summary.length, files: summary };
        "#;
        let mut args = Map::new();
        args.insert("code".into(), json!(code));
        let out = tool_mcp_execute(&state, &args, &scopes, "sess_ac4");
        assert_eq!(out["ok"], true, "AC4 failed: {out}");
        assert_eq!(out["result"]["count"], 5);
        assert!(out["apiCalls"].as_u64().unwrap_or(0) >= 6);
        assert!(serde_json::to_string(&out).unwrap().len() < 2048);
        assert!(out["logs"][0].as_str().unwrap_or("").contains("scanned 5 files"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC5a: Infinite loop JS is cut cleanly without hanging or panicking.
    #[test]
    fn test_ac5_infinite_loop_timeout() {
        let (state, dir, _) = mk_state_with_workspace(false, false);
        let scopes = vec!["pet:read".to_string()];
        let mut args = Map::new();
        args.insert("code".into(), json!("while (true) {}"));
        args.insert("timeout_secs".into(), json!(5));
        let out = tool_mcp_execute(&state, &args, &scopes, "sess_ac5a");
        assert_eq!(out["ok"], false);
        assert_eq!(out["code"], "TIMEOUT", "Expected TIMEOUT, got: {out}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC5b: FFI deadline clamps `api.ws.runCommand("Start-Sleep -Seconds 30")` inside a 4s sandbox.
    #[test]
    fn test_ac5_ffi_deadline_clamps_long_command() {
        let (state, dir, _) = mk_state_with_workspace(false, true);
        let scopes = vec!["pet:read".to_string(), "pet:write".to_string()];
        let mut args = Map::new();
        args.insert(
            "code".into(),
            json!(r#"return api.ws.runCommand({ command: "Start-Sleep -Seconds 30", timeout_secs: 60 });"#),
        );
        args.insert("timeout_secs".into(), json!(4));
        let out = std::thread::scope(|s| {
            let (tx, rx) = std::sync::mpsc::channel();
            s.spawn(move || {
                let res = tool_mcp_execute(&state, &args, &scopes, "sess_ac5b");
                let _ = tx.send(res);
            });
            rx.recv_timeout(std::time::Duration::from_secs(12))
                .expect("FFI deadline did not clamp Start-Sleep 30 within 12s")
        });
        assert!(
            out["durationMs"].as_u64().unwrap_or(0) < 12_000,
            "FFI deadline did not clamp Start-Sleep 30: out={out}"
        );
        let cmd_timed_out = out["result"]["error"]
            .as_str()
            .unwrap_or("")
            .to_ascii_lowercase()
            .contains("timed out");
        assert!(
            out["ok"] == false || cmd_timed_out,
            "Expected timeout/failure, got: {out}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC5c: Allocating > 64 MB triggers clean `MEMORY_LIMIT_EXCEEDED` without crashing.
    #[test]
    fn test_ac5_memory_cap_64mb() {
        let (state, dir, _) = mk_state_with_workspace(false, false);
        let scopes = vec!["pet:read".to_string()];
        let mut args = Map::new();
        args.insert(
            "code".into(),
            json!(r#"const buf = new Uint8Array(80 * 1024 * 1024); return buf.length;"#),
        );
        let out = tool_mcp_execute(&state, &args, &scopes, "sess_ac5c");
        assert_eq!(out["ok"], false);
        assert_eq!(out["code"], "MEMORY_LIMIT_EXCEEDED", "Expected MEMORY_LIMIT_EXCEEDED, got: {out}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC5c2: Large `new Array(n)` / `padStart(n)` are charged against the 64 MB cap.
    #[test]
    fn test_ac5_array_and_pad_growth_capped() {
        let (state, dir, _) = mk_state_with_workspace(false, false);
        let scopes = vec!["pet:read".to_string()];
        for code in [
            r#"const a = new Array(20 * 1024 * 1024); return a.length;"#,
            r#"return "x".padStart(40 * 1024 * 1024, "y").length;"#,
        ] {
            let mut args = Map::new();
            args.insert("code".into(), json!(code));
            let out = tool_mcp_execute(&state, &args, &scopes, "sess_ac5c2");
            assert_eq!(out["code"], "MEMORY_LIMIT_EXCEEDED", "code={code} out={out}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC5d: Hitting an unapproved write/command inside sandbox fails fast with `APPROVAL_REQUIRED`.
    #[test]
    fn test_ac5_approval_required_fail_fast() {
        let (state, dir, _) = mk_state_with_workspace(false, false);
        let scopes = vec!["pet:read".to_string(), "pet:write".to_string()];
        let target = dir.join("ws").join("needs_approval.txt");
        let mut args = Map::new();
        args.insert(
            "code".into(),
            json!(format!(
                r#"return api.ws.writeFile({{ path: {:?}, content: "hi" }});"#,
                target.to_string_lossy()
            )),
        );
        let out = std::thread::scope(|s| {
            let (tx, rx) = std::sync::mpsc::channel();
            s.spawn(move || {
                let res = tool_mcp_execute(&state, &args, &scopes, "sess_ac5d");
                let _ = tx.send(res);
            });
            rx.recv_timeout(std::time::Duration::from_secs(5))
                .expect("Must fail-fast instead of waiting 120s")
        });
        assert_eq!(out["ok"], false);
        assert_eq!(out["code"], "APPROVAL_REQUIRED", "Expected APPROVAL_REQUIRED, got: {out}");
        assert_eq!(out["tool"], "ws_write_file");
        assert!(out["hint"].as_str().unwrap_or("").contains("ws_write_file"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC6 + P1 #1: `pet:read`-only token is blocked from `api.ws.*` (both read and write) and
    /// `api.desktop.*` inside `mcp_execute`, matching `mcp_search` 1-1.
    #[test]
    fn test_ac6_scope_enforcement_inside_sandbox_and_search() {
        let (state, dir, _) = mk_state_with_workspace(true, true);
        let read_only = vec!["pet:read".to_string()];

        // 1. pet:read calling api.ws.writeFile -> ACCESS_DENIED
        let target = dir.join("ws").join("blocked.txt");
        let mut exec_args = Map::new();
        exec_args.insert(
            "code".into(),
            json!(format!(
                r#"return api.ws.writeFile({{ path: {:?}, content: "pwn" }});"#,
                target.to_string_lossy()
            )),
        );
        let out = tool_mcp_execute(&state, &exec_args, &read_only, "sess_ac6_w");
        assert_eq!(out["ok"], false);
        assert_eq!(out["code"], "ACCESS_DENIED", "Expected ACCESS_DENIED, got: {out}");
        assert!(!target.exists(), "File must not be created under pet:read");

        // 2. pet:read calling api.ws.list or api.desktop.status -> ACCESS_DENIED (1-1 with registry.rs)
        for snippet in ["return api.ws.list({});", "return api.desktop.status();"] {
            let mut a = Map::new();
            a.insert("code".into(), json!(snippet));
            let res = tool_mcp_execute(&state, &a, &read_only, "sess_ac6_r");
            assert_eq!(res["ok"], false);
            assert_eq!(res["code"], "ACCESS_DENIED", "{snippet} must be denied on pet:read: {res}");
        }

        // 3. pet:read calling api.pet.status() -> allowed!
        let mut ok_args = Map::new();
        ok_args.insert("code".into(), json!("return api.pet.status();"));
        let ok_res = tool_mcp_execute(&state, &ok_args, &read_only, "sess_ac6_pet");
        assert_eq!(ok_res["ok"], true, "api.pet.status must work on pet:read: {ok_res}");

        // 4. mcp_search with pet:read hides `ws` write methods from dts/namespaces
        let mut search_args = Map::new();
        search_args.insert("query".into(), json!("write"));
        let s_out = tool_mcp_search(&state, &search_args, &read_only);
        assert_eq!(s_out["ok"], true);
        let dts = s_out["dts"].as_str().unwrap_or("");
        assert!(!dts.contains("write("), "mcp_search leaked ws.write to pet:read: {s_out}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
