use super::*;
use crate::core::assistant::{new_id, AssistantStore};
use std::sync::{mpsc, Arc};

fn mk_test_state() -> (McpState, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("rust_pet_sandbox_sec_{}", new_id("sb")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    let (tx, _rx) = mpsc::channel();
    (McpState::new_for_test(store, tx), dir)
}

#[test]
fn test_b2_52_isolated_compilation_blocks_iife_escape_and_strict_bypass() {
    let (state, dir) = mk_test_state();
    let scopes = vec!["pet:read".to_string()];

    // 1. IIFE breakout attempt must fail with SyntaxError (JS_ERROR), never execute escaped code.
    let escape_res = run_js_sandbox(
        &state,
        "return 1; })(); globalThis.pwned = true; (function(){",
        &scopes,
        "sess_52",
        5,
        false,
    );
    assert_eq!(escape_res["ok"], false);
    assert_eq!(escape_res["code"], "JS_ERROR");

    // 2. Strict mode cannot be escaped: assigning undeclared variable throws ReferenceError.
    let strict_res = run_js_sandbox(&state, "undeclaredGlobal = 123; return 1;", &scopes, "sess_52", 5, false);
    assert_eq!(strict_res["ok"], false);
    assert_eq!(strict_res["code"], "JS_ERROR");

    // 3. Declaring `__res` / `__json` or overriding `JSON.stringify` cannot break runner serialization.
    let shadow_res = run_js_sandbox(
        &state,
        r#"
            const __res = "shadow";
            const __json = "shadow";
            globalThis.JSON = { stringify: () => "hijacked", parse: () => ({}) };
            return { ok: true, res: __res, json: __json };
        "#,
        &scopes,
        "sess_52",
        5,
        false,
    );
    assert_eq!(shadow_res["ok"], true, "shadow/JSON tamper broke sandbox: {shadow_res}");
    assert_eq!(shadow_res["result"]["res"], "shadow");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_b2_53_host_hooks_hidden_and_globals_locked() {
    let (state, dir) = mk_test_state();
    let scopes = vec!["pet:read".to_string()];

    let inspect = run_js_sandbox(
        &state,
        r#"
            const names = Object.getOwnPropertyNames(globalThis);
            const apiDesc = Object.getOwnPropertyDescriptor(globalThis, "api");
            const conDesc = Object.getOwnPropertyDescriptor(globalThis, "console");
            let overwriteFailed = false;
            try { globalThis.api = {}; } catch (_) { overwriteFailed = true; }
            return {
                hasCall: "__petHostCall" in globalThis || names.includes("__petHostCall"),
                hasLog: "__petHostLog" in globalThis || names.includes("__petHostLog"),
                apiWritable: apiDesc ? apiDesc.writable : true,
                apiConfigurable: apiDesc ? apiDesc.configurable : true,
                conWritable: conDesc ? conDesc.writable : true,
                conConfigurable: conDesc ? conDesc.configurable : true,
                overwriteFailed
            };
        "#,
        &scopes,
        "sess_53",
        5,
        false,
    );
    assert_eq!(inspect["ok"], true, "inspect failed: {inspect}");
    assert_eq!(inspect["result"]["hasCall"], false);
    assert_eq!(inspect["result"]["hasLog"], false);
    assert_eq!(inspect["result"]["apiWritable"], false);
    assert_eq!(inspect["result"]["apiConfigurable"], false);
    assert_eq!(inspect["result"]["conWritable"], false);
    assert_eq!(inspect["result"]["conConfigurable"], false);
    assert_eq!(inspect["result"]["overwriteFailed"], true);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_b2_54_oom_guards_block_repeat_join_replace_array_from_and_dag_bomb() {
    let (state, dir) = mk_test_state();
    let scopes = vec!["pet:read".to_string()];

    for (label, snippet) in [
        ("repeat_infinity", r#"return "x".repeat(Infinity);"#),
        ("join_large_elems", r#"const b = "a".repeat(1024).repeat(1024); return new Array(20).fill(b).join("");"#),
        ("array_from_huge", r#"return Array.from({ length: 20 * 1024 * 1024 }).length;"#),
        ("replace_all_blowup", r#"return "x".repeat(200).replaceAll("x", "a".repeat(100000)).length;"#),
        ("json_dag_bomb", r#"let a = "x".repeat(4096); for (let i = 0; i < 14; i++) a = [a, a]; return a;"#),
    ] {
        let out = run_js_sandbox(&state, snippet, &scopes, "sess_54", 5, false);
        assert_eq!(out["ok"], false, "{label} should fail: {out}");
        assert_eq!(
            out["code"], "MEMORY_LIMIT_EXCEEDED",
            "{label} expected MEMORY_LIMIT_EXCEEDED, got: {out}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_b2_55_spill_uses_real_leaf_tool_required_scope() {
    let (state, dir) = mk_test_state();
    let desktop_scopes = vec!["desktop:read".to_string()];
    let out = run_js_sandbox(
        &state,
        r#"
            const st = api.desktop.status();
            return { st, pad: "d".repeat(40000) };
        "#,
        &desktop_scopes,
        "sess_55_real",
        5,
        false,
    );
    assert_eq!(out["ok"], false);
    assert_eq!(out["code"], "PAYLOAD_TOO_LARGE");
    let spill_id = out["spillId"].as_str().expect("spillId for desktop:read");

    // ws:read-only token MUST be denied reading a desktop:read spill!
    let denied = state.spill_store.read(
        spill_id,
        "sess_55_real",
        &["ws:read".to_string()],
        0,
        Some(512),
    );
    assert_eq!(denied["ok"], false);
    assert_eq!(denied["code"], "ACCESS_DENIED");

    // desktop:read token in the same session CAN read its spill!
    let allowed = state.spill_store.read(
        spill_id,
        "sess_55_real",
        &desktop_scopes,
        0,
        Some(512),
    );
    assert_eq!(allowed["ok"], true);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_b2_57_sandbox_returns_retry_after_on_first_call_rate_limit() {
    use crate::bridges::mcp_server::rate_limit::MAX_CMDS_PER_CHAT_PER_MIN;

    let (state, dir) = mk_test_state();
    let sid = "sess_57_sandbox";
    assert!(state.check_tool_cmd_rate(sid, MAX_CMDS_PER_CHAT_PER_MIN).is_ok());

    let out = run_js_sandbox(&state, "return api.pet.status();", &["pet:read".to_string()], sid, 5, false);
    assert_eq!(out["ok"], false);
    assert_eq!(out["code"], "RATE_LIMITED");
    let retry = out["retry_after"].as_u64().expect("retry_after field");
    assert_eq!(out["retryAfter"].as_u64(), Some(retry));
    assert!((1..=60).contains(&retry));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_b2_60_with_active_bridge_take_and_restore_prevents_reentrant_aliasing() {
    let (state, dir) = mk_test_state();
    let scopes = vec!["pet:read".to_string()];
    let mut bridge = SandboxBridge::new(&state, &scopes, "sess_60", None, false);

    {
        let _scope = BridgeScopeGuard::enter(&mut bridge);
        // Re-entrant call while bridge is already borrowed MUST return None (no UB aliasing).
        let outer = with_active_bridge(|b| {
            b.push_console("log", "outer");
            let inner = with_active_bridge(|_| 42usize);
            assert!(inner.is_none(), "Re-entrant borrow must return None");
            b.console_logs.len()
        });
        assert_eq!(outer, Some(1));

        // After outer borrow finishes, bridge pointer is restored and usable again.
        let after = with_active_bridge(|b| {
            b.push_console("log", "after");
            b.console_logs.len()
        });
        assert_eq!(after, Some(2));

        // Even if the borrow closure panics, BridgeBorrowGuard restores ACTIVE_BRIDGE.
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = with_active_bridge(|_| {
                panic!("simulated panic");
            });
        }));
        assert!(panicked.is_err());

        let recovered = with_active_bridge(|b| b.console_logs.len());
        assert_eq!(recovered, Some(2));
    }

    // After BridgeScopeGuard drops, ACTIVE_BRIDGE is null again.
    assert!(with_active_bridge(|_| 1usize).is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_b2_61_bigint_and_circular_ref_return_clean_serialization_error() {
    let (state, dir) = mk_test_state();
    let scopes = vec!["pet:read".to_string()];

    let bigint_res = run_js_sandbox(&state, "return { id: 12345678901234567890n };", &scopes, "sess_61", 5, false);
    assert_eq!(bigint_res["ok"], false);
    assert_eq!(bigint_res["code"], "JS_ERROR");
    assert!(
        bigint_res["error"].as_str().unwrap_or("").contains("SERIALIZATION_ERROR"),
        "Expected SERIALIZATION_ERROR for BigInt: {bigint_res}"
    );

    let circ_res = run_js_sandbox(&state, "const a = {}; a.self = a; return a;", &scopes, "sess_61", 5, false);
    assert_eq!(circ_res["ok"], false);
    assert_eq!(circ_res["code"], "JS_ERROR");
    assert!(
        circ_res["error"].as_str().unwrap_or("").contains("SERIALIZATION_ERROR"),
        "Expected SERIALIZATION_ERROR for circular ref: {circ_res}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_b2_62_error_classification_uses_typed_runtime_limit_not_substring() {
    let (state, dir) = mk_test_state();
    let scopes = vec!["pet:read".to_string()];

    // User error mentioning "loop" must remain JS_ERROR (NOT misclassified as TIMEOUT).
    let user_err = run_js_sandbox(
        &state,
        r#"throw new Error("invalid loop variable in parser");"#,
        &scopes,
        "sess_62",
        5,
        false,
    );
    assert_eq!(user_err["ok"], false);
    assert_eq!(user_err["code"], "JS_ERROR", "Misclassified user error: {user_err}");

    // Actual recursion limit must hit JsNativeErrorKind::RuntimeLimit -> TIMEOUT.
    let rec_err = run_js_sandbox(&state, "function f() { return f(); } return f();", &scopes, "sess_62", 5, false);
    assert_eq!(rec_err["ok"], false);
    assert_eq!(rec_err["code"], "TIMEOUT", "Expected TIMEOUT on recursion limit: {rec_err}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_14p5_b8_i7_sandbox_oom_bypass_hardening() {
    let (state, dir) = mk_test_state();
    let scopes = vec!["pet:read".to_string()];

    for (label, snippet) in [
        ("array_proto_ctor_bypass", r#"return new ([].constructor)(20 * 1024 * 1024).length;"#),
        ("uint8_proto_ctor_bypass", r#"return new (new Uint8Array(0).constructor)(70 * 1024 * 1024).byteLength;"#),
        ("array_join_after_64_sampling", r#"const a = new Array(5000).fill(""); a[4999] = "x".repeat(1024).repeat(4096); a[4998] = "y".repeat(1024).repeat(5120); return a.join("");"#),
        ("typed_array_from_infinite_gen", r#"function* g() { while (true) yield 1; } return Uint8Array.from(g()).length;"#),
        ("safe_stringify_huge_keys", r#"const o = {}; const k = "k".repeat(200000); for (let i = 0; i < 25; i++) o[k + i] = 1; return o;"#),
    ] {
        let out = run_js_sandbox(&state, snippet, &scopes, "sess_14p5", 5, false);
        assert_eq!(out["ok"], false, "{label} should fail: {out}");
        assert_eq!(
            out["code"], "MEMORY_LIMIT_EXCEEDED",
            "{label} expected MEMORY_LIMIT_EXCEEDED, got: {out}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_format_sandbox_panic_error_and_bridge_scope_guard_unwind() {
    let (code, msg) = super::format_sandbox_panic_error("must be declarative environment");
    assert_eq!(code, "JS_ENGINE_ERROR");
    assert!(msg.contains("must be declarative environment"));
    assert!(msg.contains("ES2023"));

    let (state, dir) = mk_test_state();
    let scopes = vec!["pet:read".to_string()];
    let mut bridge = super::super::bindings::SandboxBridge::new(&state, &scopes, "sess_unwind", None, false);
    let before = super::ACTIVE_BRIDGE.with(|c| c.get());
    assert!(before.is_null());

    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = super::BridgeScopeGuard::enter(&mut bridge);
        assert!(!super::ACTIVE_BRIDGE.with(|c| c.get()).is_null());
        panic!("simulated boa panic");
    }));
    assert!(res.is_err());
    assert!(super::ACTIVE_BRIDGE.with(|c| c.get()).is_null());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_boa_022_complex_es2023_and_breakout_rejection() {
    let (state, dir) = mk_test_state();
    let scopes = vec!["pet:read".to_string()];

    // Complex nested let/const, closures, destructuring, try/catch, template literals with nested {}, regex
    let complex = r#"
        const items = [{ k: "a", v: 1 }, { k: "b", v: 2 }];
        let total = 0;
        const makeAdder = (base) => ({ v }) => base + v;
        for (const item of items) {
            const { k, v } = item;
            try {
                const add = makeAdder(total);
                if (/^[a-z]+$/.test(k)) {
                    total = add({ v });
                }
            } catch (e) {
                total = -1;
            }
        }
        const label = `sum=${(() => { const inner = total * 2; return inner; })()}`;
        return { total, label };
    "#;
    let ok = run_js_sandbox(&state, complex, &scopes, "sess_022_ok", 5, false);
    assert_eq!(ok["ok"], true, "complex ES2023 failed on boa 0.22: {ok}");
    assert_eq!(ok["result"]["total"], 3);
    assert_eq!(ok["result"]["label"], "sum=6");

    // Unmatched `}` breakout attempts must be rejected
    for (label, bad) in [
        ("unmatched_brace", "return 1; } const a = 2;"),
        ("iife_escape", "return 1; }); (function(){ return 2;"),
    ] {
        let out = run_js_sandbox(&state, bad, &scopes, "sess_022_esc", 5, false);
        assert_eq!(out["ok"], false, "{label} should be rejected: {out}");
    }

    // JS_ENGINE_ERROR code preserved
    let (code, _msg) = super::format_sandbox_panic_error("simulated");
    assert_eq!(code, "JS_ENGINE_ERROR");

    // Loop iteration limit enforced as TIMEOUT
    let loop_out = run_js_sandbox(&state, "while (true) {}", &scopes, "sess_022_loop", 5, false);
    assert_eq!(loop_out["ok"], false);
    assert_eq!(loop_out["code"], "TIMEOUT");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_16c_template_literal_depth_regex_and_brace_cap() {
    let make_nested = |depth: usize| -> String {
        let mut s = String::from("1");
        for _ in 0..depth {
            s = format!("\x60${{{s}}}\x60");
        }
        format!("return {s};")
    };
    assert!(super::check_template_literal_depth(&make_nested(16), super::MAX_TEMPLATE_LITERAL_DEPTH).is_ok());
    assert!(super::check_template_literal_depth(&make_nested(17), super::MAX_TEMPLATE_LITERAL_DEPTH).is_err());
    assert!(super::check_template_literal_depth("return \x60${ { a: { b: 1 } }.a.b }\x60;", 16).is_ok());
    let safe_cases = [
        r#"return "
`
${";"#,
        r#"return '
`
${';"#,
        "// \x60${\nreturn 1;",
        "/* \x60${ */ return 1;",
        r#"return 
`
\
${not_nested}
`
;"#,
        r#"const r1 = /
`
/g; const r2 = /
\
${/g; return [r1, r2];"#,
    ];
    for c in safe_cases {
        assert!(super::check_template_literal_depth(c, 16).is_ok(), "false positive on: {c}");
    }
    let deep_braces = format!("{}{}", "{".repeat(300), "}".repeat(300));
    assert!(super::check_template_literal_depth(&deep_braces, 16).is_err());
}

#[test]
fn test_sandbox_declarative_env_edge_cases_no_panic() {
    let (state, dir) = mk_test_state();
    let scopes = vec!["pet:read".to_string()];
    let cases = [
        ("nested_let_const_blocks", "let x = 1; { const y = x + 2; { let z = y * 3; return z; } }"),
        ("closure_over_block_let", "const fns = []; for (let i = 0; i < 3; i++) { const k = i * 10; fns.push(() => k + i); } return fns.map(f => f());"),
        ("switch_block_let", "let v = 2; switch (v) { case 2: { const r = v + 5; return r; } default: return 0; }"),
        ("try_catch_let", "let a = 1; try { const b = a + 1; throw new Error('e'); } catch (err) { let c = a + 2; return { c, m: err.message }; }"),
    ];
    for (label, code) in cases {
        let out = run_js_sandbox(&state, code, &scopes, "sess_decl_env", 5, false);
        assert!(
            out["ok"] == true || out["code"] == "JS_ENGINE_ERROR",
            "{label} returned unexpected failure without clean handling: {out}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_phase_b_boa_5637_deep_json_and_5654_console_on_2mib_stack() {
    let handle = std::thread::Builder::new()
        .name("boa-2mib-depth-test".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let (state, dir) = mk_test_state();
            let scopes = vec!["pet:read".to_string()];

            for depth in [3_000usize, 1_200usize] {
                let code = format!(
                    "let o = {{}}; let cur = o; for (let i = 0; i < {depth}; i++) {{ cur.n = {{}}; cur = cur.n; }} return JSON.stringify(o);"
                );
                let out = run_js_sandbox(&state, &code, &scopes, "sess_5637_obj", 5, false);
                assert_eq!(out["ok"], false, "depth={depth} must be rejected: {out}");
                assert_eq!(out["code"], "MEMORY_LIMIT_EXCEEDED", "depth={depth} out={out}");
            }

            let to_json_code = "const x = { toJSON() { let o = {}; let c = o; for (let i = 0; i < 1200; i++) { c.a = {}; c = c.a; } return o; } }; return JSON.stringify(x);";
            let out_tojson = run_js_sandbox(&state, to_json_code, &scopes, "sess_5637_tojson", 5, false);
            assert_eq!(out_tojson["code"], "MEMORY_LIMIT_EXCEEDED", "toJSON bypass: {out_tojson}");

            let replacer_code = "return JSON.stringify({ k: 1 }, function(k, v) { if (k === 'k') { let o = {}; let c = o; for (let i = 0; i < 1200; i++) { c.a = {}; c = c.a; } return o; } return v; });";
            let out_rep = run_js_sandbox(&state, replacer_code, &scopes, "sess_5637_rep", 5, false);
            assert_eq!(out_rep["code"], "MEMORY_LIMIT_EXCEEDED", "replacer bypass: {out_rep}");

            let sparse_code = "const a = []; a[1000000000] = 1; const x = { ok: true, sparseLen: a.length }; return x;";
            let out_sparse = run_js_sandbox(&state, sparse_code, &scopes, "sess_5637_sparse", 5, false);
            assert_eq!(out_sparse["ok"], true, "sparse check failed: {out_sparse}");

            let console_code = "let d = {}; let c = d; for (let i = 0; i < 1200; i++) { c.x = {}; c = c.x; } console.log('%o', d); return { hasDir: typeof console.dir };";
            let out_con = run_js_sandbox(&state, console_code, &scopes, "sess_5654", 5, false);
            assert_eq!(out_con["ok"], true, "console regression failed: {out_con}");
            assert_eq!(out_con["result"]["hasDir"], "undefined");

            let ref_out = run_js_sandbox(&state, "return nonexistentGlobalVar;", &scopes, "sess_ref_hint", 5, false);
            assert_eq!(ref_out["ok"], false);
            assert!(
                ref_out["error"].as_str().unwrap_or("").contains("valid globals: api"),
                "ReferenceError must list valid globals: {ref_out}"
            );

            let _ = std::fs::remove_dir_all(&dir);
        })
        .expect("spawn 2 MiB stack thread");
    handle.join().expect("2 MiB stack thread panicked");
}
