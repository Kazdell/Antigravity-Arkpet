use super::*;
use crate::core::assistant::{new_id, AssistantStore, CURRENT_AUTH_EPOCH};
use std::sync::{mpsc, Arc};

fn mk_state() -> (McpState, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("rust_pet_sess_mgr_{}", new_id("sm")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    let (tx, _rx) = mpsc::channel();
    (McpState::new_for_test(store, tx), dir)
}

#[test]
fn test_pure_session_helpers() {
    assert_eq!(sanitize_client_label("  Gemini\n\r\tWeb  "), "Gemini Web");
    assert_eq!(sanitize_client_label(&"a".repeat(80)).len(), MAX_CLIENT_LABEL_CHARS);
    assert_eq!(mask_session_id("pet_1234567890abcdef"), "pet_1234…cdef");
    assert_eq!(mask_session_id("short"), "shor…");
    assert_eq!(mask_session_id(""), "—");

    assert_eq!(classify_session_status(30_000.0, 29_950.0, 0, true, 0), McpSessionStatus::Active);
    assert_eq!(classify_session_status(30_000.0, 100.0, 1, true, 0), McpSessionStatus::Active);
    // 45 minutes idle with >=1 call remains Idle under 6h DEAD_SESSION_SECS; 0 calls > 15m becomes Dead.
    assert_eq!(classify_session_status(30_000.0, 27_300.0, 0, true, 1), McpSessionStatus::Idle);
    assert_eq!(classify_session_status(30_000.0, 29_000.0, 0, true, 0), McpSessionStatus::Dead);
    assert_eq!(classify_session_status(30_000.0, 8_000.0, 0, true, 2), McpSessionStatus::Dead);
    assert_eq!(classify_session_status(30_000.0, 29_999.0, 1, false, 5), McpSessionStatus::Dead);

    assert_eq!(format_relative_age(12), "12s");
    assert_eq!(format_relative_age(125), "2m");
    assert_eq!(format_relative_age(7200), "2h");
    assert_eq!(format_relative_age(90_000), "1d");
}

#[test]
fn test_prune_dead_preserves_m4_rehydrate_while_revoke_blocks_it() {
    let (state, dir) = mk_state();
    let now = 50_000.0;
    let dead_sid = "pet_dead_session_0001";
    let live_sid = "pet_live_session_0002";

    let live_handle = {
        let mut sec = write_rwlock(&state.session_security);
        sec.active_sessions.insert(dead_sid.into(), now + MCP_SESSION_TTL_SEC);
        sec.session_epochs.insert(dead_sid.into(), CURRENT_AUTH_EPOCH);
        alloc_session_meta_locked(&mut sec, dead_sid, now - 22_000.0, "Old Chat", false, false);

        sec.active_sessions.insert(live_sid.into(), now + MCP_SESSION_TTL_SEC);
        sec.session_epochs.insert(live_sid.into(), CURRENT_AUTH_EPOCH);
        alloc_session_meta_locked(&mut sec, live_sid, now - 10.0, "Active Chat", true, false)
    };
    state.store.record_mcp_session(dead_sid);
    state.store.record_mcp_session(live_sid);
    let _ = state.spill_store.put_at(dead_sid, "ws:read", "dead-spill".into(), 9000);
    let _ = state.spill_store.put_at(live_sid, "ws:read", "live-spill".into(), 9000);

    let pruned = prune_dead_sessions_at(&state, now, CURRENT_AUTH_EPOCH, true);
    assert_eq!(pruned, 1);

    // Dead session is NOT in revoked_sessions (preserves M4-3.2b rehydration).
    {
        let sec = read_rwlock(&state.session_security);
        assert!(!sec.active_sessions.contains_key(dead_sid));
        assert!(!sec.session_meta.contains_key(dead_sid));
        assert!(!sec.revoked_sessions.contains_key(dead_sid));
        assert!(sec.active_sessions.contains_key(live_sid));
    }

    // Manual revoke DOES record in revoked_sessions and cleans spill.
    assert!(revoke_session_by_handle_at(&state, live_handle, now));
    assert!(!revoke_session_by_handle_at(&state, live_handle, now));
    {
        let sec = read_rwlock(&state.session_security);
        assert!(!sec.active_sessions.contains_key(live_sid));
        assert!(!sec.session_meta.contains_key(live_sid));
        assert!(sec.revoked_sessions.contains_key(live_sid));
    }
    assert_eq!(state.spill_store.total_bytes(), 0);

    // Unrevoke by handle removes from both RAM & disk and allows rehydration.
    let rh = revoke_handle_for_sid(live_sid);
    assert!(unrevoke_session_by_handle(&state, rh));
    assert_eq!(revoked_sessions_count(&state), 0);
    assert!(super::super::ensure_active_or_rehydrate_session(&state, live_sid));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_restart_fallback_last_seen_protects_both_list_and_prune() {
    let (state, dir) = mk_state();
    let now = 1_700_000_000.0;
    let restored_sid = "pet_restored_after_restart";
    {
        let mut sec = write_rwlock(&state.session_security);
        // Session created 2 days ago (exp still valid for 5 more days) with no session_meta yet.
        sec.active_sessions.insert(restored_sid.into(), now + 5.0 * 86_400.0);
        sec.session_epochs.insert(restored_sid.into(), CURRENT_AUTH_EPOCH);
    }
    let snaps = list_sessions_at(&state, now, CURRENT_AUTH_EPOCH);
    assert_eq!(snaps.len(), 1);
    assert!(snaps[0].session_handle >= 1, "restored session must get handle >= 1");
    assert_ne!(snaps[0].status, McpSessionStatus::Dead);

    let pruned = prune_dead_sessions_at(&state, now, CURRENT_AUTH_EPOCH, false);
    assert_eq!(pruned, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_auto_prune_record_ui_log_false_preserves_m4_32b() {
    let (state, dir) = mk_state();
    let now = 50_000.0;
    let sid = "pet_auto_prune_dead";
    {
        let mut sec = write_rwlock(&state.session_security);
        sec.active_sessions.insert(sid.into(), now + MCP_SESSION_TTL_SEC);
        sec.session_epochs.insert(sid.into(), CURRENT_AUTH_EPOCH);
        alloc_session_meta_locked(&mut sec, sid, now - 22_000.0, "Idle Old", false, false);
    }
    let pruned = prune_dead_sessions_at(&state, now, CURRENT_AUTH_EPOCH, false);
    assert_eq!(pruned, 1);
    assert_eq!(revoked_sessions_count(&state), 0);
    assert!(lock_mutex(&state.tool_logs).is_empty(), "auto-prune must not spam UI tool_logs");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_build_session_display_name_formats_client_route_and_workspace() {
    assert_eq!(build_session_display_name(14, "Google", true, false, "Full Access", "vi"), "#14 · Gemini (Funnel) · Full Access");
    assert_eq!(build_session_display_name(15, "Google", false, true, "Full Access", "vi"), "#15 · Gemini (Relay) · Full Access");
    assert_eq!(build_session_display_name(2, "OpenAuth", false, true, "", "en"), "#2 · Gemini (Relay)");
    assert_eq!(build_session_display_name(3, "Restored session", false, false, "RustPet\n\tProj", "vi"), "#3 · Phiên khôi phục (Local) · RustPet Proj");
    assert_eq!(build_session_display_name(4, "Restored session", false, false, "", "en"), "#4 · Restored session (Local)");
    assert_eq!(build_session_display_name(6, "Restored session", false, false, "", "zh"), "#6 · 已恢复会话 (Local)");
    let long_ws = "W".repeat(40);
    let formatted = build_session_display_name(5, "Claude", false, false, &long_ws, "en");
    assert!(formatted.ends_with(&"W".repeat(MAX_WORKSPACE_LABEL_CHARS)));
}

#[test]
fn test_zero_call_15m_auto_prune_keeps_active_call_sessions_idle() {
    let (state, dir) = mk_state();
    let now = 50_000.0;
    {
        let mut sec = write_rwlock(&state.session_security);
        for (sid, age, calls, via_relay) in [
            ("sid_zero_stale", 960.0, 0, true),
            ("sid_called_idle", 960.0, 2, true),
        ] {
            sec.active_sessions.insert(sid.into(), now + MCP_SESSION_TTL_SEC);
            sec.session_epochs.insert(sid.into(), CURRENT_AUTH_EPOCH);
            alloc_session_meta_locked(&mut sec, sid, now - age, "Google", false, via_relay);
            if let Some(m) = sec.session_meta.get_mut(sid) { m.call_count = calls; }
        }
    }
    assert_eq!(prune_dead_sessions_at(&state, now, CURRENT_AUTH_EPOCH, false), 1);
    assert_eq!(revoked_sessions_count(&state), 0, "M4-3.2b: auto-prune must not revoke");
    let snaps = list_sessions_at(&state, now, CURRENT_AUTH_EPOCH);
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0].status, McpSessionStatus::Idle);
    assert!(snaps[0].via_relay);
    assert_eq!(build_session_display_name(snaps[0].session_handle, &snaps[0].client_label, snaps[0].via_funnel, snaps[0].via_relay, "", "vi"), "#2 · Gemini (Relay)");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_list_sessions_sorts_active_before_idle_before_dead() {
    let (state, dir) = mk_state();
    let now = 50_000.0;
    {
        let mut sec = write_rwlock(&state.session_security);
        for (sid, age, calls, label) in [
            ("sid_dead", 25_000.0, 1, "Dead"),
            ("sid_idle_old", 5_000.0, 1, "IdleOld"),
            ("sid_active_old", 100.0, 0, "ActiveOld"),
            ("sid_idle_new", 1_000.0, 1, "IdleNew"),
            ("sid_active_new", 10.0, 0, "ActiveNew"),
        ] {
            sec.active_sessions.insert(sid.into(), now + MCP_SESSION_TTL_SEC);
            sec.session_epochs.insert(sid.into(), CURRENT_AUTH_EPOCH);
            alloc_session_meta_locked(&mut sec, sid, now - age, label, false, false);
            if let Some(m) = sec.session_meta.get_mut(sid) { m.call_count = calls; }
        }
    }
    let snaps = list_sessions_at(&state, now, CURRENT_AUTH_EPOCH);
    let labels: Vec<&str> = snaps.iter().map(|s| s.client_label.as_str()).collect();
    assert_eq!(labels, vec!["ActiveNew", "ActiveOld", "IdleNew", "IdleOld", "Dead"]);
    let _ = std::fs::remove_dir_all(&dir);
}
