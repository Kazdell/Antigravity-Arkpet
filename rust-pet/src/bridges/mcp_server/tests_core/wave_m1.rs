use super::*;

#[test]
fn test_m1_oauth_redirect_uri_strict_rfc8252_and_fail_closed_client() {
    assert!(oauth::is_allowed_oauth_redirect_uri(concat!("http", "://", "127.0.0.1:43210/cb")));
    assert!(oauth::is_allowed_oauth_redirect_uri(concat!("http", "://", "[::1]:54321/cb")));
    assert!(oauth::is_allowed_oauth_redirect_uri(concat!("http", "://", "localhost:8080/oauth")));
    assert!(oauth::is_allowed_oauth_redirect_uri(concat!("https", "://", "gemini.", "google", ".com/cb")));
    assert!(oauth::is_allowed_oauth_redirect_uri(concat!("https", "://", "oauth-redirect.", "googleusercontent", ".com/r/user_bound_custom_mcp")));
    assert!(oauth::is_allowed_oauth_redirect_uri(concat!("https", "://", "oauth-redirect-sandbox.", "googleusercontent", ".com/r/user_bound_custom_mcp")));
    assert!(oauth::is_allowed_oauth_redirect_uri(concat!("https", "://", "oauth-redirect-test.", "googleusercontent", ".com/r/test")));
    assert!(oauth::is_allowed_oauth_redirect_uri(concat!("https", "://", "vertexaisearch.cloud.", "google", ".com/oauth-redirect")));
    assert!(oauth::is_allowed_oauth_redirect_uri(concat!("https", "://", "claude", ".ai/api/mcp/auth_callback")));
    assert!(!oauth::is_allowed_oauth_redirect_uri(concat!("https", "://", "sub.", "googleusercontent", ".com/cb")));
    assert!(!oauth::is_allowed_oauth_redirect_uri(concat!("https", "://", "gemini.", "google", ".com/cb#frag")));
    assert!(!oauth::is_allowed_oauth_redirect_uri(concat!("https", "://", "user@gemini.", "google", ".com/cb")));
    assert!(!oauth::is_allowed_oauth_redirect_uri(concat!("http", "://", "127.0.0.1:0/cb")));
    assert!(!oauth::is_allowed_oauth_redirect_uri(concat!("http", "://", "gemini.", "google", ".com/cb")));

    let dir = std::env::temp_dir().join(format!("rust_pet_m1_oauth_{}", crate::core::assistant::new_id("o")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    let (tx, _rx) = mpsc::channel();
    let state = McpState::new_for_test(Arc::clone(&store), tx);

    let dcr_rec = json!({
        "client_id": "pet_cli_conf",
        "client_secret": "super_secret_xyz",
        "redirect_uris": [concat!("http", "://", "127.0.0.1:9999/cb")],
    });
    assert!(store.register_oauth_client(dcr_rec).is_ok());
    assert!(!oauth::verify_oauth_client_checked(&state, "local:127.0.0.1", "pet_cli_conf", "", true));
    assert!(oauth::verify_oauth_client_checked(&state, "local:127.0.0.1", "pet_cli_conf", "super_secret_xyz", false));

    assert!(!oauth::verify_oauth_client_checked(&state, "local:127.0.0.1", "antigravity-pet-mcp", "", false));
    assert!(oauth::verify_oauth_client_checked(&state, "local:127.0.0.1", "antigravity-pet-mcp", "", true));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m1_l3_15_16_17_18_scope_matrix_and_legacy_migration() {
    let pet_write = vec!["pet:write".to_string()];
    assert!(tools::has_tool_scope("notify_pet", &pet_write));
    assert!(tools::has_tool_scope("get_pet_status", &pet_write));
    assert!(!tools::has_tool_scope("ws_write_file", &pet_write));
    assert!(!tools::has_tool_scope("desktop_act", &pet_write));
    assert!(!tools::has_tool_scope("bridge_post_task", &pet_write));
    assert!(!tools::has_tool_scope("agy_ask", &pet_write));
    assert!(tools::has_tool_scope("mcp_batch", &["pet:read".to_string()]));
    assert!(!tools::has_tool_scope("mcp_batch", &[]));

    let dir = std::env::temp_dir().join(format!("rust_pet_m1_scope_{}", crate::core::assistant::new_id("s")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    let (tx, _rx) = mpsc::channel();
    let state = McpState::new_for_test(Arc::clone(&store), tx);
    let br_read = vec!["bridge:read".to_string()];
    for op in ["claim", "update", "release", "clear"] {
        let mut args = serde_json::Map::new();
        args.insert("op".into(), json!(op));
        args.insert("agent".into(), json!("n3"));
        let res = tools::execute_leaf_tool_with_session(&state, "bridge_swarm_state", &args, &br_read, "s1");
        assert_eq!(res["ok"], false, "bridge:read must be denied on op={op}");
        assert!(res["error"].as_str().unwrap_or("").contains("bridge:write"));
    }

    let pair = store.create_token_pair("cli_legacy", "pet:read pet:write");
    let at = pair["access_token"].as_str().unwrap().to_string();
    assert!(store.verify_bearer_token(&at).is_some());
    // M4-2: authEpoch bump wipes stale tokens & sessions cleanly and is idempotent.
    let wiped = store.ensure_current_auth_epoch();
    assert_eq!(wiped, 1);
    assert!(store.verify_bearer_token(&at).is_none());
    assert_eq!(store.ensure_current_auth_epoch(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m1_l1_24_rate_limit_source_key_and_per_ip_isolation() {
    let loopback: std::net::IpAddr = "127.0.0.1".parse().unwrap();
    let remote: std::net::IpAddr = "10.0.0.5".parse().unwrap();
    assert_eq!(
        McpState::extract_client_source_key(Some(loopback), "1.1.1.1, 203.0.113.9", "?1", true),
        "funnel:203.0.113.9"
    );
    assert_eq!(
        McpState::extract_client_source_key(Some(loopback), "203.0.113.9", "", true),
        "local:127.0.0.1"
    );
    assert_eq!(
        McpState::extract_client_source_key(Some(remote), "203.0.113.9", "?1", true),
        "local:10.0.0.5"
    );

    let dir = std::env::temp_dir().join(format!("rust_pet_m1_rl_{}", crate::core::assistant::new_id("r")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    let (tx, _rx) = mpsc::channel();
    let state = McpState::new_for_test(Arc::clone(&store), tx);
    for _ in 0..5 {
        state.record_passcode_result_for("funnel:203.0.113.1", false);
    }
    assert!(!state.check_passcode_rate_limit_for("funnel:203.0.113.1"));
    assert!(state.check_passcode_rate_limit_for("funnel:203.0.113.2"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m1_session_isolation_anti_fixation_principal_and_idor() {
    let dir = std::env::temp_dir().join(format!("rust_pet_m1_sess_{}", crate::core::assistant::new_id("x")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    let (tx, _rx_keep) = mpsc::channel();
    let state = McpState::new_for_test(Arc::clone(&store), tx);
    let full: Vec<String> = AssistantStore::full_mcp_oauth_scope().split_whitespace().map(str::to_string).collect();

    let (st, _, issued) = handle_post_mcp_body(
        &state,
        "pet_attacker_fixed_id",
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        &full,
    );
    assert_eq!(st, 200);
    let new_sid = issued.expect("fresh server-issued sid");
    assert_ne!(new_sid, "pet_attacker_fixed_id");
    assert!(new_sid.starts_with("pet_"));

    assert!(state.verify_or_bind_session_principal("sess_A", "principal_1"));
    assert!(state.verify_or_bind_session_principal("sess_A", "principal_1"));
    assert!(!state.verify_or_bind_session_principal("sess_A", "principal_2"));

    let sub = state.approval_broker.submit_non_blocking(
        &state.cmd_tx,
        "sess_A",
        "ws_write_file",
        "D:\\tmp\\a.txt",
        "D:\\tmp",
        "detail",
        "summary",
        None,
        Some(false),
    );
    let app_id = sub["approvalId"].as_str().expect("approvalId");
    let ok_own = state.approval_broker.get_status_for_session(app_id, "sess_A");
    assert_eq!(ok_own["ok"], true);
    let err_other = state.approval_broker.get_status_for_session(app_id, "sess_B");
    assert_eq!(err_other["ok"], false);
    assert_eq!(err_other["code"], "ACCESS_DENIED");

    let jobs_a = state.job_manager.list_jobs_for_session("sess_A");
    assert_eq!(jobs_a["count"], 0);
    drop(_rx_keep);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_oauth_refresh_preserves_session_principal() {
    let dir = std::env::temp_dir().join(format!("rust_pet_oauth_prin_{}", crate::core::assistant::new_id("op")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    let full = AssistantStore::full_mcp_oauth_scope();

    let pair1 = store.create_token_pair("client_gemini_a", full);
    let acc1 = pair1["access_token"].as_str().expect("access_token 1");
    let ref1 = pair1["refresh_token"].as_str().expect("refresh_token 1");
    let p1 = store.resolve_bearer_principal(acc1).expect("principal 1");
    assert_eq!(p1, "oauth:client_gemini_a");

    let pair2 = store
        .refresh_access_token(ref1, "client_gemini_a")
        .expect("refresh ok");
    let acc2 = pair2["access_token"].as_str().expect("access_token 2");
    assert_ne!(acc1, acc2);
    let p2 = store.resolve_bearer_principal(acc2).expect("principal 2");
    assert_eq!(p1, p2);

    let other = store.create_token_pair("client_gemini_b", full);
    let acc_b = other["access_token"].as_str().expect("access_token b");
    let p_b = store.resolve_bearer_principal(acc_b).expect("principal b");
    assert_ne!(p1, p_b);

    let (tx, _rx) = mpsc::channel();
    let state = Arc::new(McpState::new_for_test(Arc::clone(&store), tx));
    assert!(state.verify_or_bind_session_principal("sess_refresh", &p1));
    assert!(state.verify_or_bind_session_principal("sess_refresh", &p2));
    assert!(!state.verify_or_bind_session_principal("sess_refresh", &p_b));

    let _ = std::fs::remove_dir_all(&dir);
}
