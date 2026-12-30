//! MCP Active Sessions & Connection Manager backend (Track C / v0.8.15).
//!
//! - Uses opaque monotonic `session_handle: u64` for Studio UI / `HitCmd` so raw
//!   `Mcp-Session-Id` tokens never leave the server boundary.
//! - Enforces 2-phase lock ordering: mutate `session_security` -> `drop(sec)` ->
//!   batch disk persistence, spill cleanup, job/approval reap, SSE wakeup, and audit log.
//! - Strictly separates `Prune Dead` (does NOT record in `revoked_sessions`, preserving
//!   `M4-3.2b` rehydration for compacted chats) from manual `Revoke` (DOES record in
//!   `revoked_sessions`, blocking rehydration).

use std::sync::atomic::Ordering;

use serde_json::Value;

use crate::core::assistant::{now_epoch_f64, MCP_SESSION_TTL_SEC};

use super::super::{lock_mutex, read_rwlock, write_rwlock, McpState, SessionMeta, SessionSecurityState};
use super::record_revoked_session_at;

pub(crate) const ACTIVE_SESSION_SECS: f64 = 300.0;
pub(crate) const DEAD_SESSION_SECS: f64 = 1800.0;
pub(crate) const FALLBACK_CLIENT_LABEL: &str = "Restored session";
const MAX_CLIENT_LABEL_CHARS: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpSessionStatus {
    Active,
    Idle,
    Dead,
}

#[derive(Debug, Clone)]
pub struct McpSessionSnapshot {
    pub session_handle: u64,
    pub masked_id: String,
    pub client_label: String,
    pub status: McpSessionStatus,
    pub created_at: f64,
    pub last_seen: f64,
    pub call_count: u64,
    pub last_tool: String,
    pub via_funnel: bool,
    pub live_sse_count: usize,
}

pub(in crate::bridges::mcp_server) fn sanitize_client_label(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed.chars().take(MAX_CLIENT_LABEL_CHARS).collect()
}

pub(in crate::bridges::mcp_server) fn mask_session_id(sid: &str) -> String {
    let s = sid.trim();
    if s.is_empty() {
        return "—".to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= 12 {
        return format!("{}…", chars.iter().take(4).collect::<String>());
    }
    let prefix: String = chars.iter().take(8).collect();
    let suffix: String = chars.iter().skip(chars.len() - 4).collect();
    format!("{prefix}…{suffix}")
}

pub(in crate::bridges::mcp_server) fn classify_session_status(
    now: f64,
    last_seen: f64,
    live_sse: usize,
    epoch_ok: bool,
) -> McpSessionStatus {
    if !epoch_ok {
        return McpSessionStatus::Dead;
    }
    let age = (now - last_seen).max(0.0);
    if live_sse == 0 && age > DEAD_SESSION_SECS {
        return McpSessionStatus::Dead;
    }
    if live_sse > 0 || age <= ACTIVE_SESSION_SECS {
        return McpSessionStatus::Active;
    }
    McpSessionStatus::Idle
}

pub fn format_relative_age(delta_secs: i64) -> String {
    let d = delta_secs.max(0);
    if d < 60 {
        format!("{d}s")
    } else if d < 3600 {
        format!("{}m", d / 60)
    } else if d < 86_400 {
        format!("{}h", d / 3600)
    } else {
        format!("{}d", d / 86_400)
    }
}

pub(super) fn extract_init_client_label(body: &Value, user_agent: &str) -> String {
    if let Some(name) = body.pointer("/params/clientInfo/name").and_then(|v| v.as_str()) {
        let s = sanitize_client_label(name);
        if !s.is_empty() {
            return s;
        }
    }
    let ua = sanitize_client_label(user_agent);
    if !ua.is_empty() {
        return ua;
    }
    FALLBACK_CLIENT_LABEL.to_string()
}

pub(in crate::bridges::mcp_server) fn alloc_session_meta_locked(
    sec: &mut SessionSecurityState,
    sid: &str,
    now: f64,
    label: &str,
    via_funnel: bool,
) -> u64 {
    let clean_label = {
        let s = sanitize_client_label(label);
        if s.is_empty() { FALLBACK_CLIENT_LABEL.to_string() } else { s }
    };
    if let Some(meta) = sec.session_meta.get_mut(sid) {
        if meta.client_label.is_empty() || meta.client_label == FALLBACK_CLIENT_LABEL {
            meta.client_label = clean_label;
        }
        meta.last_seen = meta.last_seen.max(now);
        meta.via_funnel |= via_funnel;
        return meta.session_handle;
    }
    let handle = sec.next_session_handle.max(1);
    sec.next_session_handle = handle.saturating_add(1);
    sec.session_meta.insert(
        sid.to_string(),
        SessionMeta {
            session_handle: handle,
            client_label: clean_label,
            created_at: now,
            last_seen: now,
            call_count: 0,
            last_tool: String::new(),
            via_funnel,
            live_sse_count: 0,
        },
    );
    handle
}

pub(super) fn record_session_meta_on_init(
    state: &McpState,
    sid: &str,
    body: &Value,
    user_agent: &str,
    via_funnel: bool,
) {
    if sid.trim().is_empty() {
        return;
    }
    let now = now_epoch_f64();
    let label = extract_init_client_label(body, user_agent);
    {
        let mut sec = write_rwlock(&state.session_security);
        let _ = alloc_session_meta_locked(&mut sec, sid, now, &label, via_funnel);
    }
    state.bump_status_seq_throttled();
}

pub(super) fn touch_session_meta_on_call(
    state: &McpState,
    sid: &str,
    body: &Value,
    user_agent: &str,
    via_funnel: bool,
) {
    let sid_t = sid.trim();
    if sid_t.is_empty() {
        return;
    }
    let now = now_epoch_f64();
    let method = body.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let tool_name = if method == "tools/call" {
        body.pointer("/params/name").and_then(|v| v.as_str()).unwrap_or("")
    } else {
        ""
    };
    let mut ua_label: Option<String> = None;
    {
        let mut sec = write_rwlock(&state.session_security);
        let needs_label = sec
            .session_meta
            .get(sid_t)
            .is_none_or(|m| m.client_label.is_empty() || m.client_label == FALLBACK_CLIENT_LABEL);
        let fallback_label = if needs_label {
            ua_label.get_or_insert_with(|| sanitize_client_label(user_agent)).as_str()
        } else {
            ""
        };
        let _ = alloc_session_meta_locked(&mut sec, sid_t, now, fallback_label, via_funnel);
        if let Some(meta) = sec.session_meta.get_mut(sid_t) {
            meta.last_seen = meta.last_seen.max(now);
            meta.via_funnel |= via_funnel;
            if method == "tools/call" {
                meta.call_count = meta.call_count.saturating_add(1);
                if !tool_name.is_empty() {
                    meta.last_tool = sanitize_client_label(tool_name);
                }
            }
            if !fallback_label.is_empty()
                && (meta.client_label.is_empty() || meta.client_label == FALLBACK_CLIENT_LABEL)
            {
                meta.client_label = fallback_label.to_string();
            }
        }
    }
}

pub(in crate::bridges::mcp_server) fn list_sessions_at(
    state: &McpState,
    now: f64,
    current_epoch: u64,
) -> Vec<McpSessionSnapshot> {
    let sec = read_rwlock(&state.session_security);
    let mut out = Vec::with_capacity(sec.active_sessions.len());
    for (sid, &exp) in &sec.active_sessions {
        let epoch_ok = sec.session_epochs.get(sid).is_none_or(|&ep| ep == current_epoch)
            && exp > now;
        let meta = sec.session_meta.get(sid);
        let (handle, label, created_at, last_seen, call_count, last_tool, via_funnel, live_sse) =
            match meta {
                Some(m) => (
                    m.session_handle,
                    if m.client_label.is_empty() {
                        FALLBACK_CLIENT_LABEL.to_string()
                    } else {
                        m.client_label.clone()
                    },
                    m.created_at,
                    m.last_seen,
                    m.call_count,
                    m.last_tool.clone(),
                    m.via_funnel,
                    m.live_sse_count,
                ),
                None => (
                    0,
                    FALLBACK_CLIENT_LABEL.to_string(),
                    (exp - MCP_SESSION_TTL_SEC).max(0.0),
                    (exp - MCP_SESSION_TTL_SEC).max(0.0),
                    0,
                    String::new(),
                    false,
                    0,
                ),
            };
        out.push(McpSessionSnapshot {
            session_handle: handle,
            masked_id: mask_session_id(sid),
            client_label: label,
            status: classify_session_status(now, last_seen, live_sse, epoch_ok),
            created_at,
            last_seen,
            call_count,
            last_tool,
            via_funnel,
            live_sse_count: live_sse,
        });
    }
    out.sort_by(|a, b| {
        b.created_at
            .total_cmp(&a.created_at)
            .then_with(|| b.session_handle.cmp(&a.session_handle))
    });
    out
}

/// Phase-1/Phase-2 dead session pruning.
/// IMPORTANT: Intentionally does NOT insert into `revoked_sessions` so compacted chats
/// with a valid `authEpoch = 2` Bearer token can seamlessly rehydrate under `M4-3.2b`.
pub(in crate::bridges::mcp_server) fn prune_dead_sessions_at(
    state: &McpState,
    now: f64,
    current_epoch: u64,
) -> usize {
    let dead_sids: Vec<String> = {
        let mut sec = write_rwlock(&state.session_security);
        let candidates: Vec<String> = sec
            .active_sessions
            .iter()
            .filter_map(|(sid, &exp)| {
                let epoch_ok =
                    sec.session_epochs.get(sid).is_none_or(|&ep| ep == current_epoch) && exp > now;
                let (last_seen, live_sse) = sec
                    .session_meta
                    .get(sid)
                    .map(|m| (m.last_seen, m.live_sse_count))
                    .unwrap_or(((exp - MCP_SESSION_TTL_SEC).max(0.0), 0));
                (classify_session_status(now, last_seen, live_sse, epoch_ok)
                    == McpSessionStatus::Dead)
                    .then(|| sid.clone())
            })
            .collect();
        for sid in &candidates {
            sec.active_sessions.remove(sid);
            sec.session_epochs.remove(sid);
            sec.session_principals.remove(sid);
            sec.session_meta.remove(sid);
        }
        candidates
    };
    if dead_sids.is_empty() {
        return 0;
    }
    let count = dead_sids.len();
    state.store.remove_mcp_sessions_batch(&dead_sids);
    for sid in &dead_sids {
        state.spill_store.remove_by_session(sid);
        state.job_manager.reap_session_jobs(sid);
        state.approval_broker.reap_session(sid);
    }
    {
        let _g = lock_mutex(&state.sse_wake_lock);
        state.sse_wake_cv.notify_all();
    }
    state.record_tool_log("session_prune", &format!("{count} dead"), "ok");
    state.bump_status_seq();
    count
}

/// Manual session revocation by opaque `session_handle`.
/// Records the session in `revoked_sessions` to block `M4-3.2b` rehydration,
/// wakes SSE loops immediately, and cleans spill/job/approval state outside the lock.
pub(in crate::bridges::mcp_server) fn revoke_session_by_handle_at(
    state: &McpState,
    handle: u64,
    now: f64,
) -> bool {
    if handle == 0 {
        return false;
    }
    let revoked_sid = {
        let mut sec = write_rwlock(&state.session_security);
        let found = sec
            .session_meta
            .iter()
            .find(|(_, m)| m.session_handle == handle)
            .map(|(sid, _)| sid.clone());
        let Some(sid) = found else {
            return false;
        };
        sec.active_sessions.remove(&sid);
        sec.session_epochs.remove(&sid);
        sec.session_principals.remove(&sid);
        sec.session_meta.remove(&sid);
        record_revoked_session_at(&mut sec.revoked_sessions, &sid, now);
        sid
    };
    state.store.record_revoked_mcp_session(&revoked_sid);
    state.spill_store.remove_by_session(&revoked_sid);
    state.job_manager.reap_session_jobs(&revoked_sid);
    state.approval_broker.reap_session(&revoked_sid);
    {
        let _g = lock_mutex(&state.sse_wake_lock);
        state.sse_wake_cv.notify_all();
    }
    state.record_tool_log("session_revoke", &mask_session_id(&revoked_sid), "ok");
    state.status_seq.fetch_add(1, Ordering::Relaxed);
    true
}

#[cfg(test)]
mod tests {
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

        assert_eq!(classify_session_status(2000.0, 1950.0, 0, true), McpSessionStatus::Active);
        assert_eq!(classify_session_status(2000.0, 100.0, 1, true), McpSessionStatus::Active);
        assert_eq!(classify_session_status(2000.0, 1500.0, 0, true), McpSessionStatus::Idle);
        assert_eq!(classify_session_status(2000.0, 100.0, 0, true), McpSessionStatus::Dead);
        assert_eq!(classify_session_status(2000.0, 1999.0, 1, false), McpSessionStatus::Dead);

        assert_eq!(format_relative_age(12), "12s");
        assert_eq!(format_relative_age(125), "2m");
        assert_eq!(format_relative_age(7200), "2h");
        assert_eq!(format_relative_age(90_000), "1d");
    }

    #[test]
    fn test_prune_dead_preserves_m4_rehydrate_while_revoke_blocks_it() {
        let (state, dir) = mk_state();
        let now = 10_000.0;
        let dead_sid = "pet_dead_session_0001";
        let live_sid = "pet_live_session_0002";

        let live_handle = {
            let mut sec = write_rwlock(&state.session_security);
            sec.active_sessions.insert(dead_sid.into(), now + MCP_SESSION_TTL_SEC);
            sec.session_epochs.insert(dead_sid.into(), CURRENT_AUTH_EPOCH);
            alloc_session_meta_locked(&mut sec, dead_sid, now - 3600.0, "Old Chat", false);

            sec.active_sessions.insert(live_sid.into(), now + MCP_SESSION_TTL_SEC);
            sec.session_epochs.insert(live_sid.into(), CURRENT_AUTH_EPOCH);
            alloc_session_meta_locked(&mut sec, live_sid, now - 10.0, "Active Chat", true)
        };
        state.store.record_mcp_session(dead_sid);
        state.store.record_mcp_session(live_sid);
        let _ = state.spill_store.put_at(dead_sid, "ws:read", "dead-spill".into(), 9000);
        let _ = state.spill_store.put_at(live_sid, "ws:read", "live-spill".into(), 9000);

        let pruned = prune_dead_sessions_at(&state, now, CURRENT_AUTH_EPOCH);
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

        let _ = std::fs::remove_dir_all(&dir);
    }
}
