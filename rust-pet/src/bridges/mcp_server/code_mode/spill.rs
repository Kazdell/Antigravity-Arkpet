//! RAM spillover buffer for oversized `mcp_execute` return payloads (> 32 KB, P06).
//!
//! - TTL: 60 seconds; max 8 entries; hard cap `MAX_SPILL_ENTRY_BYTES = 1 MiB` (max 8 MiB total).
//! - Every entry is bound to `(session_id, required_scope)` so `api.ws.readSpill` cannot leak
//!   payloads across sessions or unauthorized OAuth tokens.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::core::assistant::{new_id, now_epoch_f64};

pub(crate) const SPILL_TTL_SECS: u64 = 60;
pub(crate) const MAX_SPILL_ENTRIES: usize = 8;
pub(crate) const MAX_SPILL_ENTRY_BYTES: usize = 1024 * 1024;
const DEFAULT_READ_SPILL_BYTES: usize = 24 * 1024;
const MAX_READ_SPILL_BYTES: usize = 28 * 1024;

struct SpillEntry {
    id: String,
    session_id: String,
    required_scope: String,
    payload: String,
    created_at_secs: u64,
}

#[derive(Default)]
pub(crate) struct SpillStore {
    entries: Mutex<VecDeque<SpillEntry>>,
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
    ) -> Option<String> {
        let now = now_epoch_f64().max(0.0) as u64;
        self.put_at(session_id, required_scope, payload, now)
    }

    pub(crate) fn put_at(
        &self,
        session_id: &str,
        required_scope: &str,
        payload: String,
        now_secs: u64,
    ) -> Option<String> {
        if payload.len() > MAX_SPILL_ENTRY_BYTES {
            return None;
        }
        let id = new_id("spill");
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        prune_expired_locked(&mut guard, now_secs);
        while guard.len() >= MAX_SPILL_ENTRIES {
            guard.pop_front();
        }
        guard.push_back(SpillEntry {
            id: id.clone(),
            session_id: session_id.trim().to_string(),
            required_scope: required_scope.to_string(),
            payload,
            created_at_secs: now_secs,
        });
        Some(id)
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
            return json!({ "ok": false, "error": "id is required" });
        }
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        prune_expired_locked(&mut guard, now_secs);

        let Some(entry) = guard.iter().find(|e| e.id == id_trimmed) else {
            return json!({
                "ok": false,
                "code": "NOT_FOUND",
                "error": format!("Spill entry '{id_trimmed}' not found or expired (TTL {SPILL_TTL_SECS}s)")
            });
        };

        if entry.session_id != session_id.trim() {
            return json!({
                "ok": false,
                "code": "ACCESS_DENIED",
                "error": "Spill entry belongs to a different MCP session"
            });
        }
        let has_scope = scopes
            .iter()
            .any(|s| s == "pet:write" || *s == entry.required_scope);
        if !has_scope {
            return json!({
                "ok": false,
                "code": "ACCESS_DENIED",
                "error": format!("Missing required scope '{}' to read spill entry", entry.required_scope)
            });
        }

        let total_bytes = entry.payload.len();
        let req_limit = limit
            .unwrap_or(DEFAULT_READ_SPILL_BYTES)
            .clamp(256, MAX_READ_SPILL_BYTES);

        if offset >= total_bytes {
            return json!({
                "ok": true,
                "id": id_trimmed,
                "offset": total_bytes,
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
        let chunk = &entry.payload[start..end];
        json!({
            "ok": true,
            "id": id_trimmed,
            "offset": start,
            "nextOffset": end,
            "totalBytes": total_bytes,
            "eof": end >= total_bytes,
            "chunk": chunk
        })
    }
}

fn prune_expired_locked(entries: &mut VecDeque<SpillEntry>, now_secs: u64) {
    entries.retain(|e| now_secs.saturating_sub(e.created_at_secs) < SPILL_TTL_SECS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_p06_spill_session_isolation_ttl_and_size_cap() {
        let store = SpillStore::new();
        let scopes = vec!["ws:read".to_string()];

        // Rejects > 1 MiB
        let too_big = "x".repeat(MAX_SPILL_ENTRY_BYTES + 1);
        assert!(store.put_at("sess_a", "ws:read", too_big, 1000).is_none());

        // Stores valid payload and enforces session_id + scope match
        let id = store
            .put_at("sess_a", "ws:read", "abcdefghij".repeat(50), 1000)
            .expect("spill id");
        let denied_sess = store.read_at(&id, "sess_b", &scopes, 0, Some(256), 1010);
        assert_eq!(denied_sess["ok"], false);
        assert_eq!(denied_sess["code"], "ACCESS_DENIED");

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
}
