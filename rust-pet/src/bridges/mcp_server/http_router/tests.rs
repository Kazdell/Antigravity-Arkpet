use super::*;
use std::collections::HashMap;

#[test]
fn startup_hydration_preserves_lru_eviction_order_by_expires_at() {
    const NOW: f64 = 1_700_000_000.0;
    // Simulate persisted_sessions hydrated from assistant.json (stored as expires_at = t + 7d).
    let mut sessions: HashMap<String, f64> = HashMap::new();
    sessions.insert("persisted_oldest".to_string(), NOW + 100.0);
    sessions.insert("persisted_mid".to_string(), NOW + 3_600.0);
    for i in 0..(MAX_MCP_SESSIONS - 2) {
        sessions.insert(format!("persisted_{i}"), NOW + 10_000.0 + (i as f64) * 10.0);
    }
    assert_eq!(sessions.len(), MAX_MCP_SESSIONS);

    // Inserting a brand-new session must evict persisted_oldest (smallest exp), not a newer one.
    prune_and_insert_session(&mut sessions, "fresh_session", NOW);
    assert_eq!(sessions.len(), MAX_MCP_SESSIONS);
    assert!(!sessions.contains_key("persisted_oldest"));
    assert!(sessions.contains_key("persisted_mid"));
    assert_eq!(sessions.get("fresh_session").copied(), Some(NOW + MCP_SESSION_TTL_SEC));

    // A second insert must evict persisted_mid next, keeping fresh_session.
    prune_and_insert_session(&mut sessions, "fresh_session_2", NOW + 1.0);
    assert!(!sessions.contains_key("persisted_mid"));
    assert!(sessions.contains_key("fresh_session"));
    assert!(sessions.contains_key("fresh_session_2"));
}

#[test]
fn prune_drops_expired_entries_and_throttle_matches_expires_at() {
    const NOW: f64 = 1_700_000_000.0;
    let mut sessions: HashMap<String, f64> = HashMap::new();
    sessions.insert("expired".to_string(), NOW - 1.0);
    sessions.insert("boundary_expired".to_string(), NOW);
    sessions.insert("alive".to_string(), NOW + 60.0);

    prune_and_insert_session(&mut sessions, "new_sid", NOW);
    assert!(!sessions.contains_key("expired"));
    assert!(!sessions.contains_key("boundary_expired"));
    assert!(sessions.contains_key("alive"));
    assert_eq!(sessions.get("new_sid").copied(), Some(NOW + MCP_SESSION_TTL_SEC));

    let new_exp = NOW + MCP_SESSION_TTL_SEC;
    assert!(should_persist_session_refresh(None, new_exp));
    assert!(!should_persist_session_refresh(Some(new_exp - 299.0), new_exp));
    assert!(!should_persist_session_refresh(Some(new_exp - 300.0), new_exp));
    assert!(should_persist_session_refresh(Some(new_exp - 301.0), new_exp));
}

#[test]
fn get_mcp_sse_rejects_stale_and_allows_empty_or_active_session() {
    use std::sync::mpsc;
    use crate::core::assistant::{new_id, AssistantStore};

    let dir = std::env::temp_dir().join(format!("rust_pet_get_mcp_fb_{}", new_id("fb")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    let (tx, _rx) = mpsc::channel();
    let state = McpState::new_for_test(Arc::clone(&store), tx);

    // 1. Empty Mcp-Session-Id -> always allowed (preserves headerless SSE).
    assert_eq!(resolve_get_mcp_sse_session(&state, ""), Ok(()));

    // 2. Active current-epoch session -> allowed.
    init_session(&state, "active_sid_00001");
    assert_eq!(resolve_get_mcp_sse_session(&state, "active_sid_00001"), Ok(()));

    // 3. Valid-format evicted/unknown session IDs rehydrate seamlessly (M4 Option B).
    for sid in ["stale_session_01", "stale_session_02"] {
        assert_eq!(resolve_get_mcp_sse_session(&state, sid), Ok(()));
        assert!(is_session_active(&state, sid));
    }

    // 4. Malformed (<16 chars or invalid chars) or explicitly revoked session IDs still return 404.
    for bad_sid in ["bad sid/!@#", "short", "short_15_chars_"] {
        assert_eq!(
            resolve_get_mcp_sse_session(&state, bad_sid),
            Err((404, "Session not found or expired"))
        );
    }
    record_revoked_session_at(
        &mut super::super::write_rwlock(&state.session_security).revoked_sessions,
        "revoked_sse_s_01",
        now_epoch_f64(),
    );
    assert_eq!(
        resolve_get_mcp_sse_session(&state, "revoked_sse_s_01"),
        Err((404, "Session not found or expired"))
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m4_protocol_version_validation_defaults_and_rejects_legacy() {
    assert_eq!(validate_mcp_protocol_version(""), Ok("2025-06-18"));
    assert_eq!(validate_mcp_protocol_version("   "), Ok("2025-06-18"));
    assert_eq!(validate_mcp_protocol_version("2025-11-25"), Ok("2025-11-25"));
    assert_eq!(validate_mcp_protocol_version("2025-06-18"), Ok("2025-06-18"));
    for v in ["2025-03-26", "2024-11-05", "2020-01-01"] {
        assert!(validate_mcp_protocol_version(v).is_err(), "{v} must be rejected");
    }
}

#[test]
fn test_m18_revoked_sessions_ring_blocks_for_60s_and_caps_at_64() {
    let mut ring = std::collections::HashMap::new();
    const T0: f64 = 1_700_000_000.0;
    record_revoked_session_at(&mut ring, "del_sid", T0);
    assert!(is_session_revoked_at(&mut ring, "del_sid", T0 + 1.0));
    assert!(is_session_revoked_at(&mut ring, "del_sid", T0 + REVOKED_SESSION_TTL_SEC - 0.1));
    assert!(!is_session_revoked_at(&mut ring, "del_sid", T0 + REVOKED_SESSION_TTL_SEC));

    // Cap at MAX_REVOKED_SESSIONS (512) evicting earliest expiration via f64::total_cmp.
    for i in 0..540 {
        record_revoked_session_at(&mut ring, &format!("s_{i}"), T0 + 4000.0 + (i as f64));
    }
    assert_eq!(ring.len(), MAX_REVOKED_SESSIONS);
    assert!(!is_session_revoked_at(&mut ring, "s_0", T0 + 4600.0));
    assert!(is_session_revoked_at(&mut ring, "s_539", T0 + 4600.0));
}

#[test]
fn test_m4_rehydrates_evicted_session_but_blocks_revoked_and_malformed() {
    let dir = std::env::temp_dir().join(format!("rust_pet_13a_rehyd_{}", crate::core::assistant::new_id("s")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(crate::core::assistant::AssistantStore::load(&dir));
    let (tx, _rx) = std::sync::mpsc::channel();
    let state = McpState::new_for_test(store, tx);
    let sid = "sess_retry_after_drop_01";
    assert!(!is_session_active(&state, sid));

    // Valid-format evicted/unknown session rehydrates cleanly to 200 (Option B).
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    let scopes = vec!["pet:read".to_string()];
    let (status, _resp, new_sid) = handle_post_mcp_body(&state, sid, &body, &scopes);
    assert_eq!(status, 200);
    assert!(new_sid.is_none());
    assert!(is_session_active(&state, sid));

    // Malformed session ID returns 404.
    let (bad_status, _, _) = handle_post_mcp_body(&state, "bad/sid", &body, &scopes);
    assert_eq!(bad_status, 404);

    // Explicitly revoked session still returns 404.
    {
        let mut sec = super::super::write_rwlock(&state.session_security);
        sec.active_sessions.remove(sid);
        record_revoked_session_at(&mut sec.revoked_sessions, sid, now_epoch_f64());
    }
    let (rev_status, _rev_resp, _rev_sid) = handle_post_mcp_body(&state, sid, &body, &scopes);
    assert_eq!(rev_status, 404);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m4_jsonrpc_batch_always_rejected_400() {
    let dir = std::env::temp_dir().join(format!("rust_pet_b2_35_batch_{}", crate::core::assistant::new_id("b")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(crate::core::assistant::AssistantStore::load(&dir));
    let (tx, _rx) = std::sync::mpsc::channel();
    let state = McpState::new_for_test(store, tx);
    let scopes = vec!["pet:read".to_string()];

    for n in [1usize, 33usize] {
        let batch: Vec<Value> = (0..n)
            .map(|i| json!({"jsonrpc": "2.0", "id": i, "method": "ping"}))
            .collect();
        let (st, resp, _) = handle_post_mcp_body(&state, "", &Value::Array(batch), &scopes);
        assert_eq!(st, 400);
        assert_eq!(resp.as_ref().and_then(|v| v.pointer("/error/code")).and_then(|v| v.as_i64()), Some(-32600));
    }
    let _ = std::fs::remove_dir_all(&dir);
}