//! RAM spillover buffer for oversized `mcp_execute` return payloads (> 32 KB, P06).
//!
//! - TTL: 60 seconds; max 8 entries; hard cap `MAX_SPILL_ENTRY_BYTES = 1 MiB` (max 8 MiB total).
//! - 14P2 #16: Per-session soft quota (max 4 entries / 4 MiB per session when >= 2 sessions
//!   are active) prevents one noisy session from evicting another session's spill entries.
//! - B2-#59: Fail-closed when `session_id.trim().is_empty()`.
//! - B2-#68: Returns `actualOffset` / `actualLen` and honors small valid `limit` (`1..=28 KiB`).
//! - B2-#69: Returns typed `SpillPutError` and avoids unnecessary `shrink_to_fit()` on 8-slot deque.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::core::assistant::{new_id, now_epoch_f64};

pub(crate) const SPILL_TTL_SECS: u64 = 60;
pub(crate) const MAX_SPILL_ENTRIES: usize = 8;
pub(crate) const MAX_SPILL_ENTRY_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_SPILL_BYTES_TOTAL: usize = 8 * 1024 * 1024;
pub(crate) const MAX_SPILL_ENTRIES_PER_SESSION_SHARED: usize = 4;
pub(crate) const MAX_SPILL_BYTES_PER_SESSION_SHARED: usize = 4 * 1024 * 1024;
const DEFAULT_READ_SPILL_BYTES: usize = 24 * 1024;
pub(super) const MAX_READ_SPILL_BYTES: usize = 28 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpillPutError {
    EmptySessionId,
    PayloadTooLarge { size_bytes: usize, max_bytes: usize },
}

struct SpillEntry {
    id: String,
    session_id: String,
    required_scope: String,
    payload: String,
    created_at_secs: u64,
}

#[derive(Default)]
struct SpillState {
    entries: VecDeque<SpillEntry>,
    total_bytes: usize,
}

#[derive(Default)]
pub(crate) struct SpillStore {
    inner: Mutex<SpillState>,
}

impl SpillStore {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn put(
        &self,
        session_id: &str,
        required_scope: &str,
        payload: String,
    ) -> Result<String, SpillPutError> {
        let now = now_epoch_f64().max(0.0) as u64;
        self.put_at(session_id, required_scope, payload, now)
    }

    pub(crate) fn put_at(
        &self,
        session_id: &str,
        required_scope: &str,
        payload: String,
        now_secs: u64,
    ) -> Result<String, SpillPutError> {
        // B2-#59: Fail-closed when session_id is empty/whitespace so anonymous callers cannot share spill entries.
        let sid = session_id.trim();
        if sid.is_empty() {
            return Err(SpillPutError::EmptySessionId);
        }
        let payload_len = payload.len();
        if payload_len > MAX_SPILL_ENTRY_BYTES {
            return Err(SpillPutError::PayloadTooLarge {
                size_bytes: payload_len,
                max_bytes: MAX_SPILL_ENTRY_BYTES,
            });
        }
        let id = new_id("spill");
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        prune_expired_locked(&mut guard, now_secs);

        // 14P2 #16: When >= 2 sessions are active, enforce per-session soft quota (4 entries / 4 MiB)
        // by evicting this session's own oldest entries before touching other sessions.
        let has_other_session = guard.entries.iter().any(|e| e.session_id != sid);
        if has_other_session {
            while session_entry_count(&guard, sid) >= MAX_SPILL_ENTRIES_PER_SESSION_SHARED
                || session_bytes(&guard, sid).saturating_add(payload_len)
                    > MAX_SPILL_BYTES_PER_SESSION_SHARED
            {
                if !evict_oldest_for_session_locked(&mut guard, sid) {
                    break;
                }
            }
        }

        while guard.entries.len() >= MAX_SPILL_ENTRIES
            || guard.total_bytes.saturating_add(payload_len) > MAX_SPILL_BYTES_TOTAL
        {
            let evicted_fair = if has_other_session {
                evict_heaviest_session_oldest_locked(&mut guard, sid)
            } else {
                false
            };
            if !evicted_fair {
                let Some(evicted) = guard.entries.pop_front() else {
                    break;
                };
                guard.total_bytes = guard.total_bytes.saturating_sub(evicted.payload.len());
            }
        }

        guard.total_bytes = guard.total_bytes.saturating_add(payload_len);
        guard.entries.push_back(SpillEntry {
            id: id.clone(),
            session_id: sid.to_string(),
            required_scope: required_scope.to_string(),
            payload,
            created_at_secs: now_secs,
        });
        Ok(id)
    }

    pub(crate) fn read(
        &self,
        id: &str,
        session_id: &str,
        scopes: &[String],
        offset: usize,
        limit: Option<usize>,
    ) -> Value {
        let now = now_epoch_f64().max(0.0) as u64;
        self.read_at(id, session_id, scopes, offset, limit, now)
    }

    pub(crate) fn read_at(
        &self,
        id: &str,
        session_id: &str,
        scopes: &[String],
        offset: usize,
        limit: Option<usize>,
        now_secs: u64,
    ) -> Value {
        let id_trimmed = id.trim();
        if id_trimmed.is_empty() {
            return json!({ "ok": false, "code": "INVALID_ARGS", "error": "id is required" });
        }
        // B2-#59: Fail-closed when session_id is empty/whitespace to block anonymous cross-session reads.
        let sid_trimmed = session_id.trim();
        if sid_trimmed.is_empty() {
            return json!({
                "ok": false,
                "code": "ACCESS_DENIED",
                "error": "Active MCP session is required to read spill entries"
            });
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        prune_expired_locked(&mut guard, now_secs);

        let Some(entry) = guard.entries.iter().find(|e| e.id == id_trimmed) else {
            return json!({
                "ok": false,
                "code": "NOT_FOUND",
                "error": format!("Spill entry '{id_trimmed}' not found or expired (TTL {SPILL_TTL_SECS}s)")
            });
        };

        // L4-29: Return identical NOT_FOUND for other-session spills (anti existence oracle).
        if entry.session_id.is_empty() || entry.session_id != sid_trimmed {
            return json!({
                "ok": false,
                "code": "NOT_FOUND",
                "error": format!("Spill entry '{id_trimmed}' not found or expired (TTL {SPILL_TTL_SECS}s)")
            });
        }
        // L4-17: Support space-delimited multi-namespace required scopes.
        let has_scope = entry
            .required_scope
            .split_whitespace()
            .all(|req| scopes.iter().any(|s| s == req));
        if !has_scope {
            return json!({
                "ok": false,
                "code": "ACCESS_DENIED",
                "error": format!("Missing required scope '{}' to read spill entry", entry.required_scope)
            });
        }

        let total_bytes = entry.payload.len();
        // B2-#68: Honor small valid limits (>= 1) up to MAX_READ_SPILL_BYTES instead of inflating to 256.
        let req_limit = limit
            .unwrap_or(DEFAULT_READ_SPILL_BYTES)
            .clamp(1, MAX_READ_SPILL_BYTES);

        if offset >= total_bytes {
            return json!({
                "ok": true,
                "id": id_trimmed,
                "offset": total_bytes,
                "actualOffset": total_bytes,
                "actualLen": 0,
                "nextOffset": total_bytes,
                "totalBytes": total_bytes,
                "eof": true,
                "chunk": ""
            });
        }

        let mut start = offset;
        while start < total_bytes && !entry.payload.is_char_boundary(start) {
            start += 1;
        }
        let mut end = start.saturating_add(req_limit).min(total_bytes);
        while end > start && !entry.payload.is_char_boundary(end) {
            end -= 1;
        }
        // If a tiny limit fell strictly inside a single multi-byte UTF-8 scalar, advance to complete that scalar.
        if end == start && start < total_bytes {
            end = start + 1;
            while end < total_bytes && !entry.payload.is_char_boundary(end) {
                end += 1;
            }
        }
        let chunk = &entry.payload[start..end];
        json!({
            "ok": true,
            "id": id_trimmed,
            "offset": start,
            "actualOffset": start,
            "actualLen": chunk.len(),
            "nextOffset": end,
            "totalBytes": total_bytes,
            "eof": end >= total_bytes,
            "chunk": chunk
        })
    }

    pub(crate) fn prune_expired(&self) -> usize {
        let now = now_epoch_f64().max(0.0) as u64;
        self.prune_expired_at(now)
    }

    pub(crate) fn prune_expired_at(&self, now_secs: u64) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        prune_expired_locked(&mut guard, now_secs)
    }

    pub(crate) fn remove_by_session(&self, session_id: &str) -> usize {
        let sid = session_id.trim();
        if sid.is_empty() {
            return 0;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let before = guard.entries.len();
        let mut freed = 0usize;
        guard.entries.retain(|e| {
            let remove = e.session_id == sid;
            if remove {
                freed = freed.saturating_add(e.payload.len());
            }
            !remove
        });
        guard.total_bytes = guard.total_bytes.saturating_sub(freed);
        if guard.entries.is_empty() {
            guard.total_bytes = 0;
        }
        before.saturating_sub(guard.entries.len())
    }

    pub(crate) fn total_bytes(&self) -> usize {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).total_bytes
    }
}

fn session_entry_count(state: &SpillState, sid: &str) -> usize {
    state.entries.iter().filter(|e| e.session_id == sid).count()
}

fn session_bytes(state: &SpillState, sid: &str) -> usize {
    state
        .entries
        .iter()
        .filter(|e| e.session_id == sid)
        .map(|e| e.payload.len())
        .sum()
}

/// L4-28: Evict the oldest entry from the session currently consuming the most slots/bytes
/// (breaking ties toward `sid` first so a noisy caller evicts itself before quieter sessions).
fn evict_heaviest_session_oldest_locked(state: &mut SpillState, sid: &str) -> bool {
    let mut best_sid: Option<String> = None;
    let mut best_count: usize = 0;
    let mut best_bytes: usize = 0;
    for e in &state.entries {
        let c = session_entry_count(state, &e.session_id);
        let b = session_bytes(state, &e.session_id);
        let better = c > best_count
            || (c == best_count && b > best_bytes)
            || (c == best_count && b == best_bytes && e.session_id == sid);
        if better {
            best_count = c;
            best_bytes = b;
            best_sid = Some(e.session_id.clone());
        }
    }
    if let Some(target) = best_sid {
        return evict_oldest_for_session_locked(state, &target);
    }
    false
}

fn evict_oldest_for_session_locked(state: &mut SpillState, sid: &str) -> bool {
    let Some(idx) = state.entries.iter().position(|e| e.session_id == sid) else {
        return false;
    };
    if let Some(evicted) = state.entries.remove(idx) {
        state.total_bytes = state.total_bytes.saturating_sub(evicted.payload.len());
        return true;
    }
    false
}

fn prune_expired_locked(state: &mut SpillState, now_secs: u64) -> usize {
    let before = state.entries.len();
    state.entries.retain(|e| {
        let keep = now_secs.saturating_sub(e.created_at_secs) < SPILL_TTL_SECS;
        if !keep {
            state.total_bytes = state.total_bytes.saturating_sub(e.payload.len());
        }
        keep
    });
    let removed = before.saturating_sub(state.entries.len());
    // B2-#69: Keep deque backing capacity on the tiny 8-slot queue (no unnecessary shrink_to_fit churn).
    if state.entries.is_empty() {
        state.total_bytes = 0;
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_p06_spill_session_isolation_ttl_and_size_cap() {
        let store = SpillStore::new();
        let scopes = vec!["ws:read".to_string()];

        // B2-#69: Rejects > 1 MiB with typed SpillPutError::PayloadTooLarge
        let too_big = "x".repeat(MAX_SPILL_ENTRY_BYTES + 1);
        assert_eq!(
            store.put_at("sess_a", "ws:read", too_big, 1000),
            Err(SpillPutError::PayloadTooLarge {
                size_bytes: MAX_SPILL_ENTRY_BYTES + 1,
                max_bytes: MAX_SPILL_ENTRY_BYTES,
            })
        );

        // Stores valid payload and enforces session_id + scope match
        let id = store
            .put_at("sess_a", "ws:read", "abcdefghij".repeat(50), 1000)
            .expect("spill id");
        let denied_sess = store.read_at(&id, "sess_b", &scopes, 0, Some(256), 1010);
        assert_eq!(denied_sess["ok"], false);
        assert_eq!(denied_sess["code"], "NOT_FOUND");

        let denied_scope = store.read_at(&id, "sess_a", &["pet:read".to_string()], 0, Some(256), 1010);
        assert_eq!(denied_scope["ok"], false);
        assert_eq!(denied_scope["code"], "ACCESS_DENIED");

        let ok1 = store.read_at(&id, "sess_a", &scopes, 0, Some(256), 1010);
        assert_eq!(ok1["ok"], true);
        assert_eq!(ok1["eof"], false);
        assert_eq!(ok1["nextOffset"], 256);

        let ok2 = store.read_at(&id, "sess_a", &scopes, 256, Some(256), 1010);
        assert_eq!(ok2["ok"], true);
        assert_eq!(ok2["eof"], true);

        // Expires deterministically after 60s
        let expired = store.read_at(&id, "sess_a", &scopes, 0, Some(256), 1060);
        assert_eq!(expired["ok"], false);
        assert_eq!(expired["code"], "NOT_FOUND");
    }

    #[test]
    fn test_p06_spill_evicts_oldest_beyond_8_entries() {
        let store = SpillStore::new();
        let scopes = vec!["ws:read".to_string()];
        let mut ids = Vec::new();
        for i in 0..10 {
            ids.push(
                store
                    .put_at("sess_1", "ws:read", format!("payload-{i}"), 2000 + i as u64)
                    .expect("id"),
            );
        }
        assert_eq!(store.read_at(&ids[0], "sess_1", &scopes, 0, None, 2015)["code"], "NOT_FOUND");
        assert_eq!(store.read_at(&ids[1], "sess_1", &scopes, 0, None, 2015)["code"], "NOT_FOUND");
        assert_eq!(store.read_at(&ids[2], "sess_1", &scopes, 0, None, 2015)["ok"], true);
        assert_eq!(store.read_at(&ids[9], "sess_1", &scopes, 0, None, 2015)["ok"], true);
    }

    #[test]
    fn test_12d_spill_prune_expired_reclaims_buffer_when_empty() {
        let store = SpillStore::new();
        let scopes = vec!["ws:read".to_string()];
        let id1 = store
            .put_at("sess_1", "ws:read", "a".repeat(4096), 1000)
            .expect("id1");
        let id2 = store
            .put_at("sess_1", "ws:read", "b".repeat(4096), 1020)
            .expect("id2");

        assert_eq!(store.prune_expired_at(1059), 0);
        assert_eq!(store.prune_expired_at(1060), 1);
        assert_eq!(store.read_at(&id1, "sess_1", &scopes, 0, None, 1060)["code"], "NOT_FOUND");
        assert_eq!(store.read_at(&id2, "sess_1", &scopes, 0, None, 1060)["ok"], true);

        assert_eq!(store.prune_expired_at(1080), 1);
        assert_eq!(store.prune_expired_at(1081), 0);
        assert_eq!(store.read_at(&id2, "sess_1", &scopes, 0, None, 1081)["code"], "NOT_FOUND");
        assert_eq!(store.total_bytes(), 0);
    }

    #[test]
    fn test_13c_spill_store_enforces_total_bytes_cap_and_evicts_oldest() {
        let store = SpillStore::new();
        let scopes = vec!["ws:read".to_string()];
        let chunk = "z".repeat(MAX_SPILL_ENTRY_BYTES);
        let mut ids = Vec::new();
        for i in 0..9u64 {
            ids.push(store.put_at("s", "ws:read", chunk.clone(), 3000 + i).expect("id"));
            assert!(store.total_bytes() <= MAX_SPILL_BYTES_TOTAL);
        }
        assert_eq!(store.total_bytes(), MAX_SPILL_BYTES_TOTAL);
        assert_eq!(store.read_at(&ids[0], "s", &scopes, 0, None, 3010)["code"], "NOT_FOUND");
        assert_eq!(store.read_at(&ids[8], "s", &scopes, 0, None, 3010)["ok"], true);
    }

    #[test]
    fn test_b2_59_spill_fail_closed_on_empty_or_whitespace_session_id() {
        let store = SpillStore::new();
        let scopes = vec!["pet:write".to_string()];

        assert_eq!(
            store.put_at("", "ws:read", "secret".into(), 1000),
            Err(SpillPutError::EmptySessionId)
        );
        assert_eq!(
            store.put_at("   \t\n ", "ws:read", "secret".into(), 1000),
            Err(SpillPutError::EmptySessionId)
        );
        assert_eq!(store.total_bytes(), 0);

        let id = store
            .put_at("sess_valid", "ws:read", "secret-payload".into(), 1000)
            .expect("valid spill id");
        let denied_empty = store.read_at(&id, "", &scopes, 0, Some(256), 1005);
        assert_eq!(denied_empty["ok"], false);
        assert_eq!(denied_empty["code"], "ACCESS_DENIED");

        let denied_ws = store.read_at(&id, "   ", &scopes, 0, Some(256), 1005);
        assert_eq!(denied_ws["ok"], false);
        assert_eq!(denied_ws["code"], "ACCESS_DENIED");
    }

    #[test]
    fn test_14p2_16_per_session_soft_quota_protects_other_active_sessions() {
        let store = SpillStore::new();
        let scopes = vec!["ws:read".to_string()];

        let a1 = store.put_at("sess_a", "ws:read", "A1".repeat(512), 4000).expect("a1");
        let a2 = store.put_at("sess_a", "ws:read", "A2".repeat(512), 4001).expect("a2");

        // Noisy session B writes 6 entries; soft quota (4) must evict B's oldest entries, NOT A's!
        let mut b_ids = Vec::new();
        for i in 0..6u64 {
            b_ids.push(
                store
                    .put_at("sess_b", "ws:read", format!("B-{i}"), 4002 + i)
                    .expect("b"),
            );
        }

        assert_eq!(store.read_at(&a1, "sess_a", &scopes, 0, None, 4010)["ok"], true);
        assert_eq!(store.read_at(&a2, "sess_a", &scopes, 0, None, 4010)["ok"], true);
        assert_eq!(store.read_at(&b_ids[0], "sess_b", &scopes, 0, None, 4010)["code"], "NOT_FOUND");
        assert_eq!(store.read_at(&b_ids[1], "sess_b", &scopes, 0, None, 4010)["code"], "NOT_FOUND");
        assert_eq!(store.read_at(&b_ids[2], "sess_b", &scopes, 0, None, 4010)["ok"], true);
        assert_eq!(store.read_at(&b_ids[5], "sess_b", &scopes, 0, None, 4010)["ok"], true);
    }

    #[test]
    fn test_b2_68_honors_small_valid_limit_and_reports_actual_offset_len() {
        let store = SpillStore::new();
        let scopes = vec!["ws:read".to_string()];
        // Multi-byte UTF-8: 'é' is 2 bytes (0..2), followed by ASCII "abcdef" (2..8)
        let id = store
            .put_at("sess_utf8", "ws:read", "éabcdef".to_string(), 5000)
            .expect("utf8 spill");

        // Request offset=1 (mid-character) with small limit=3 -> actualOffset advances to 2, actualLen=3 ("abc")
        let res = store.read_at(&id, "sess_utf8", &scopes, 1, Some(3), 5005);
        assert_eq!(res["ok"], true);
        assert_eq!(res["actualOffset"], 2);
        assert_eq!(res["actualLen"], 3);
        assert_eq!(res["chunk"], "abc");
        assert_eq!(res["nextOffset"], 5);
        assert_eq!(res["eof"], false);
    }

    #[test]
    fn test_remove_by_session_updates_total_bytes_cleanly() {
        let store = SpillStore::new();
        let scopes = vec!["ws:read".to_string()];
        let a1 = store.put_at("sess_a", "ws:read", "A".repeat(100), 6000).expect("a1");
        let b1 = store.put_at("sess_b", "ws:read", "B".repeat(250), 6001).expect("b1");
        let a2 = store.put_at("sess_a", "ws:read", "C".repeat(150), 6002).expect("a2");
        assert_eq!(store.total_bytes(), 500);

        assert_eq!(store.remove_by_session("  sess_a "), 2);
        assert_eq!(store.total_bytes(), 250);
        assert_eq!(store.remove_by_session("sess_a"), 0);
        assert_eq!(store.remove_by_session(""), 0);
        assert_eq!(store.read_at(&a1, "sess_a", &scopes, 0, None, 6005)["code"], "NOT_FOUND");
        assert_eq!(store.read_at(&a2, "sess_a", &scopes, 0, None, 6005)["code"], "NOT_FOUND");
        assert_eq!(store.read_at(&b1, "sess_b", &scopes, 0, None, 6005)["ok"], true);
    }
}
