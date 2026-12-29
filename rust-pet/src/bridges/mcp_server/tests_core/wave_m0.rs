use super::*;

    #[test]
    fn test_14p5_l1_l2_normalize_status_and_strip_verbatim_prefix() {
        assert_eq!(normalize_activity_status("ok"), "ok");
        assert_eq!(normalize_activity_status("allowed"), "ok");
        assert_eq!(normalize_activity_status("auto"), "ok");
        assert_eq!(normalize_activity_status("approved"), "ok");
        assert_eq!(normalize_activity_status("AUTO"), "ok");
        assert_eq!(normalize_activity_status("rate_limited"), "rate_limited");
        assert_eq!(normalize_activity_status("denied"), "denied");
        assert_eq!(normalize_activity_status("approval_required"), "approval_required");
        assert_eq!(normalize_activity_status("error"), "error");

        let dir = std::env::temp_dir().join(format!("rust_pet_l1l2_{}", crate::core::assistant::new_id("al")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(Arc::clone(&store), tx);

        state.record_tool_activity("ws_read_file", r"\\?\D:\DesktopPet\Cargo.toml", "auto", 3, 1, 0);
        state.record_tool_activity("ws_read_file", r"\\?\UNC\srv\share\a.rs", "approved", 2, 1, 0);
        state.record_tool_activity("mcp_execute", "busy", "rate_limited", 0, 1, 0);

        let logs = lock_mutex(&state.tool_logs);
        assert_eq!(logs.len(), 3);
        assert_eq!(logs[0].target, r"D:\DesktopPet\Cargo.toml");
        assert_eq!(logs[0].status, "ok");
        assert_eq!(logs[1].target, r"\\srv\share\a.rs");
        assert_eq!(logs[1].status, "ok");
        assert_eq!(logs[2].status, "rate_limited");
        drop(logs);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_14p5_l3_code_mode_ws_read_logs_single_clean_ok_entry() {
        let base = std::env::temp_dir().join(format!("rust_pet_l3_{}", crate::core::assistant::new_id("cm")));
        let data_dir = base.join("data");
        let ws_dir = base.join("project");
        let _ = std::fs::create_dir_all(&data_dir);
        let _ = std::fs::create_dir_all(&ws_dir);
        let sample = ws_dir.join("hello.txt");
        std::fs::write(&sample, "hello 14p5-l3\n").unwrap();

        let store = Arc::new(AssistantStore::load(&data_dir));
        let ws = store.create_workspace("LogDedup", Some(&ws_dir.to_string_lossy())).unwrap();
        let _ = store.update_workspace_flags(&ws.id, Some(true), Some(true));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(Arc::clone(&store), tx);
        let scopes = vec!["ws:read".into(), "pet:read".into()];

        let resp = handle_jsonrpc(&state, &json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "tools/call",
            "params": {
                "name": "mcp_execute",
                "arguments": {
                    "code": "return api.ws.read({ path: 'hello.txt' });"
                }
            }
        }), &scopes).unwrap();
        assert_eq!(resp["result"]["isError"], false);

        let logs = lock_mutex(&state.tool_logs);
        let read_entries: Vec<_> = logs.iter().filter(|e| e.tool == "ws_read_file").collect();
        assert_eq!(read_entries.len(), 1, "code_mode ws_read_file must produce exactly 1 activity entry");
        assert_eq!(read_entries[0].status, "ok");
        assert!(!read_entries[0].target.starts_with(r"\\?\"), "verbatim prefix must be stripped: {}", read_entries[0].target);
        assert!(read_entries[0].target.contains("rust_pet_l3_") && read_entries[0].target != "code_mode", "target should preserve clean file path: {}", read_entries[0].target);
        assert!(read_entries[0].target.chars().count() <= 64);
        assert_eq!(read_entries[0].api_calls, 1);
        drop(logs);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_m0_l2_06_proxy_port_boundary_matching() {
        use super::tunnels::proxy_matches_local_port;
        assert!(proxy_matches_local_port("http://127.0.0.1:37918", 37918));
        assert!(proxy_matches_local_port("http://127.0.0.1:37918/", 37918));
        assert!(proxy_matches_local_port("https+insecure://[::1]:37918/mcp?x=1", 37918));
        assert!(proxy_matches_local_port(concat!("http", "://localhost:37918/mcp"), 37918));
        assert!(proxy_matches_local_port(concat!("http", "://LOCALHOST:37918"), 37918));
        assert!(proxy_matches_local_port(concat!("http", "://127.0.0.2:37918"), 37918));
        assert!(proxy_matches_local_port(concat!("http", "://user@127.0.0.1:37918/mcp"), 37918));
        assert!(!proxy_matches_local_port(concat!("http", "://0.0.0.0:37918"), 37918));
        assert!(!proxy_matches_local_port(concat!("http", "://localhost.badhost:37918"), 37918));
        assert!(!proxy_matches_local_port(concat!("http", "://192.168.1.10:37918"), 37918));
        assert!(!proxy_matches_local_port(concat!("http", "://10.0.0.5:37918"), 37918));
        assert!(!proxy_matches_local_port("http://127.0.0.1:37918", 3791));
        assert!(!proxy_matches_local_port("http://127.0.0.1:379180", 37918));
        assert!(!proxy_matches_local_port("http://127.0.0.1", 37918));
    }

    #[test]
    fn test_m0_r3_keep_warm_winhttp_reset_dedup_per_net_gen() {
        use super::tunnels::keep_warm::should_reset_winhttp_session;
        assert!(should_reset_winhttp_session(true, false, 5, None));
        assert!(!should_reset_winhttp_session(true, false, 5, Some(5)), "must not repeat reset for same offline net_gen");
        assert!(should_reset_winhttp_session(true, false, 6, Some(5)), "new net_gen must trigger reset");
        assert!(should_reset_winhttp_session(false, true, 5, Some(5)), "fingerprint change must trigger reset");
        assert!(should_reset_winhttp_session(true, false, 5, None), "after offline->online clears last_reset_net_gen to None, same gen resets again");
    }

    #[test]
    fn test_m0_l4_20_12_21_reflex_scopes_and_direct_ws_read_spill() {
        use super::code_mode::{handle_jsonrpc_with_session, tool_required_scope};
        assert_eq!(tool_required_scope("desktop_reflex_status", &[]), "desktop:read");
        assert_eq!(tool_required_scope("desktop_start_reflex_session", &[]), "desktop:write");
        assert_eq!(tool_required_scope("desktop_stop_reflex_session", &[]), "desktop:write");

        let dir = std::env::temp_dir().join(format!("rust_pet_m0_{}", crate::core::assistant::new_id("m0")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(Arc::clone(&store), tx);

        // L4-20: reflex status is recognized by direct JSON-RPC with desktop:read scope.
        let r_reflex = handle_jsonrpc_with_session(
            &state,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "desktop_reflex_status", "arguments": {} }
            }),
            &["desktop:read".into()],
            "sess_m0",
        ).unwrap();
        let reflex_txt = r_reflex["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!reflex_txt.contains("Unknown tool"), "reflex tool must be known: {reflex_txt}");

        // L4-21: ws_read_spill dispatches directly instead of falling through to Unknown tool.
        let r_spill = handle_jsonrpc_with_session(
            &state,
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "ws_read_spill", "arguments": { "id": "missing_id" } }
            }),
            &["ws:read".into()],
            "sess_m0",
        ).unwrap();
        let spill_txt = r_spill["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!spill_txt.contains("Unknown tool"), "ws_read_spill must dispatch: {spill_txt}");

        // L1-07: SSE sequence stays strictly ordered inside queue mutex.
        state.push_sse_event_targeted("notifications/test", json!({ "n": 1 }), Some("sess_m0"));
        state.push_sse_event_targeted("notifications/test", json!({ "n": 2 }), Some("sess_m0"));
        let q = lock_mutex(&state.sse_events);
        assert_eq!(q.len(), 2);
        assert_eq!(q[0].seq, 1);
        assert_eq!(q[1].seq, 2);
        assert_eq!(state.sse_event_seq.load(Ordering::Acquire), 2);
        drop(q);

        // L5-24: parse_compound_action accepts "type" for double_click, type_text, hotkey.
        let dc = super::desktop_tools::parse_compound_action_for_test(
            json!({ "type": "double_click", "x": 100, "y": 200 }).as_object().unwrap(),
        );
        assert!(dc.is_ok(), "double_click must parse: {dc:?}");
        let tt = super::desktop_tools::parse_compound_action_for_test(
            json!({ "type": "type_text", "text": "hello" }).as_object().unwrap(),
        );
        assert!(tt.is_ok(), "type_text must parse: {tt:?}");
        let hk = super::desktop_tools::parse_compound_action_for_test(
            json!({ "type": "hotkey", "chord": ["ctrl", "c"] }).as_object().unwrap(),
        );
        assert!(hk.is_ok(), "hotkey must parse: {hk:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

