//! Dedicated MCP session persistence (`<rt_dir>/mcp_sessions.json`).
//! Isolated from `AssistantStore::save_lock` so session churn never contends with
//! OAuth/settings writes to `assistant.json`.
//! Wave 16B: Dual-format v2 schema (`{ version: 2, sessions, revoked }`) with SSOT TTL.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{json, Map, Value};

use super::{lock_mutex, now_epoch_f64, MAX_MCP_SESSIONS, MCP_SESSION_TTL_SEC};

pub const REVOKED_SESSION_TTL_SEC: f64 = 7.0 * 86_400.0;
pub const MAX_REVOKED_SESSIONS: usize = 512;
pub const MAX_ALLOWED_SESSION_TTL_SEC: f64 = 30.0 * 86_400.0;

pub(super) struct SessionStore {
    path: PathBuf,
    sessions: Mutex<HashMap<String, f64>>,
    revoked: Mutex<HashMap<String, f64>>,
    save_lock: Mutex<()>,
}

fn parse_sessions_value(val: &Value, now: f64, cap: Option<usize>) -> HashMap<String, f64> {
    let Some(obj) = val.as_object() else {
        return HashMap::new();
    };
    let max_exp = now + MAX_ALLOWED_SESSION_TTL_SEC;
    let mut map: HashMap<String, f64> = obj
        .iter()
        .filter_map(|(k, v)| {
            let exp = v.as_f64()?;
            (exp.is_finite() && exp > now && exp <= max_exp).then(|| (k.clone(), exp))
        })
        .collect();
    if let Some(limit) = cap {
        if map.len() > limit {
            let mut by_exp: Vec<(f64, String)> = map.iter().map(|(k, v)| (*v, k.clone())).collect();
            by_exp.sort_by(|a, b| a.0.total_cmp(&b.0));
            let need = map.len() - limit;
            for (_, old_k) in by_exp.into_iter().take(need) {
                map.remove(&old_k);
            }
        }
    }
    map
}

pub(crate) fn parse_store_value(val: &Value, now: f64) -> (HashMap<String, f64>, HashMap<String, f64>) {
    if let Some(sess_val) = val.get("sessions").filter(|v| v.is_object()) {
        let sessions = parse_sessions_value(sess_val, now, Some(MAX_MCP_SESSIONS));
        let revoked = val
            .get("revoked")
            .map(|rv| parse_sessions_value(rv, now, Some(MAX_REVOKED_SESSIONS)))
            .unwrap_or_default();
        (sessions, revoked)
    } else {
        (parse_sessions_value(val, now, Some(MAX_MCP_SESSIONS)), HashMap::new())
    }
}

pub(super) fn upsert_session_map(map: &mut HashMap<String, f64>, sid: &str, now: f64) {
    map.retain(|_, exp| exp.is_finite() && *exp > now);
    if !map.contains_key(sid) && map.len() >= MAX_MCP_SESSIONS {
        let mut by_exp: Vec<(f64, String)> = map.iter().map(|(k, v)| (*v, k.clone())).collect();
        by_exp.sort_by(|a, b| a.0.total_cmp(&b.0));
        let need = map.len() - MAX_MCP_SESSIONS + 1;
        for (_, old_k) in by_exp.into_iter().take(need) {
            map.remove(&old_k);
        }
    }
    map.insert(sid.to_string(), now + MCP_SESSION_TTL_SEC);
}

pub(crate) fn upsert_revoked_map(map: &mut HashMap<String, f64>, sid: &str, now: f64) {
    map.retain(|_, exp| exp.is_finite() && *exp > now);
    if !map.contains_key(sid) && map.len() >= MAX_REVOKED_SESSIONS {
        let mut by_exp: Vec<(f64, String)> = map.iter().map(|(k, v)| (*v, k.clone())).collect();
        by_exp.sort_by(|a, b| a.0.total_cmp(&b.0));
        let need = map.len() - MAX_REVOKED_SESSIONS + 1;
        for (_, old_k) in by_exp.into_iter().take(need) {
            map.remove(&old_k);
        }
    }
    map.insert(sid.to_string(), now + REVOKED_SESSION_TTL_SEC);
}

impl SessionStore {
    pub(super) fn load(rt_dir: &Path, legacy_mcp_sessions: Option<&Value>) -> Self {
        let path = rt_dir.join("mcp_sessions.json");
        let now = now_epoch_f64();
        let (initial, revoked) = match fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<Value>(&raw) {
                Ok(v) => parse_store_value(&v, now),
                Err(_) => {
                    crate::core::record_diagnostic("mcp", "mcp_sessions.json corrupt; starting empty");
                    (HashMap::new(), HashMap::new())
                }
            },
            Err(_) => legacy_mcp_sessions
                .map(|v| parse_store_value(v, now))
                .unwrap_or_default(),
        };
        Self {
            path,
            sessions: Mutex::new(initial),
            revoked: Mutex::new(revoked),
            save_lock: Mutex::new(()),
        }
    }

    fn flush_snapshots(&self, sessions_snap: HashMap<String, f64>, revoked_snap: HashMap<String, f64>) {
        let _io = lock_mutex(&self.save_lock);
        let mut s_obj = Map::with_capacity(sessions_snap.len());
        for (k, exp) in sessions_snap {
            if exp.is_finite() {
                s_obj.insert(k, json!(exp));
            }
        }
        let mut r_obj = Map::with_capacity(revoked_snap.len());
        for (k, exp) in revoked_snap {
            if exp.is_finite() {
                r_obj.insert(k, json!(exp));
            }
        }
        let root = json!({
            "version": 2,
            "sessions": Value::Object(s_obj),
            "revoked": Value::Object(r_obj),
        });
        let _ = crate::core::write_json_atomic(&self.path, &root, true);
    }

    pub(super) fn load_active(&self) -> HashMap<String, f64> {
        let now = now_epoch_f64();
        let g = lock_mutex(&self.sessions);
        g.iter()
            .filter(|(_, exp)| exp.is_finite() && **exp > now)
            .map(|(k, v)| (k.clone(), *v))
            .collect()
    }

    pub(super) fn load_revoked(&self) -> HashMap<String, f64> {
        let now = now_epoch_f64();
        let g = lock_mutex(&self.revoked);
        g.iter()
            .filter(|(_, exp)| exp.is_finite() && **exp > now)
            .map(|(k, v)| (k.clone(), *v))
            .collect()
    }

    pub(super) fn record(&self, sid: &str) {
        let sid_t = sid.trim();
        if sid_t.is_empty() {
            return;
        }
        let now = now_epoch_f64();
        let s_snap = {
            let mut g = lock_mutex(&self.sessions);
            upsert_session_map(&mut g, sid_t, now);
            g.clone()
        };
        let r_snap = lock_mutex(&self.revoked).clone();
        self.flush_snapshots(s_snap, r_snap);
    }

    #[cfg(test)]
    pub(super) fn remove(&self, sid: &str) {
        let sid_t = sid.trim();
        if sid_t.is_empty() {
            return;
        }
        let s_snap = {
            let mut g = lock_mutex(&self.sessions);
            if g.remove(sid_t).is_none() {
                return;
            }
            g.clone()
        };
        let r_snap = lock_mutex(&self.revoked).clone();
        self.flush_snapshots(s_snap, r_snap);
    }

    pub(super) fn record_revoked(&self, sid: &str) {
        let sid_t = sid.trim();
        if sid_t.is_empty() {
            return;
        }
        let now = now_epoch_f64();
        let s_snap = {
            let mut g = lock_mutex(&self.sessions);
            g.remove(sid_t);
            g.clone()
        };
        let r_snap = {
            let mut g = lock_mutex(&self.revoked);
            upsert_revoked_map(&mut g, sid_t, now);
            g.clone()
        };
        self.flush_snapshots(s_snap, r_snap);
    }

    pub(super) fn remove_batch(&self, sids: &[String]) -> usize {
        if sids.is_empty() {
            return 0;
        }
        let (removed, s_snap) = {
            let mut g = lock_mutex(&self.sessions);
            let mut count = 0usize;
            for sid in sids {
                let sid_t = sid.trim();
                if !sid_t.is_empty() && g.remove(sid_t).is_some() {
                    count += 1;
                }
            }
            if count == 0 {
                return 0;
            }
            (count, g.clone())
        };
        // M4-3.2b: Prune Dead NEVER writes to `revoked`.
        let r_snap = lock_mutex(&self.revoked).clone();
        self.flush_snapshots(s_snap, r_snap);
        removed
    }

    pub(super) fn flush_all(&self) {
        let s_snap = lock_mutex(&self.sessions).clone();
        let r_snap = lock_mutex(&self.revoked).clone();
        self.flush_snapshots(s_snap, r_snap);
    }

    pub(super) fn clear_all(&self) -> usize {
        let cleared = {
            let mut g = lock_mutex(&self.sessions);
            let n = g.len();
            g.clear();
            n
        };
        let r_snap = lock_mutex(&self.revoked).clone();
        self.flush_snapshots(HashMap::new(), r_snap);
        cleared
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::assistant::{new_id, AssistantStore};

    #[test]
    fn test_m16_sessions_persisted_in_dedicated_file_without_touching_assistant_json() {
        let dir = std::env::temp_dir().join(format!("rust_pet_m16_sess_{}", new_id("s")));
        let _ = fs::create_dir_all(&dir);
        let store = AssistantStore::load(&dir);
        let assistant_path = dir.join("assistant.json");
        let sessions_path = dir.join("mcp_sessions.json");
        let before_assistant = fs::read_to_string(&assistant_path).unwrap_or_default();

        store.record_mcp_session("sid_m16_alpha");
        assert!(sessions_path.exists(), "mcp_sessions.json must be written");
        let after_assistant = fs::read_to_string(&assistant_path).unwrap_or_default();
        assert_eq!(before_assistant, after_assistant);

        let reloaded = AssistantStore::load(&dir);
        assert!(reloaded.load_mcp_sessions().contains_key("sid_m16_alpha"));
        reloaded.remove_mcp_session("sid_m16_alpha");
        assert!(!reloaded.load_mcp_sessions().contains_key("sid_m16_alpha"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_m16_upsert_session_map_enforces_cap_deterministically() {
        let mut map = HashMap::new();
        const NOW: f64 = 1_700_000_000.0;
        map.insert("expired".to_string(), NOW - 10.0);
        for i in 0..MAX_MCP_SESSIONS {
            map.insert(format!("s_{i}"), NOW + 100.0 + (i as f64));
        }
        upsert_session_map(&mut map, "fresh_sid", NOW);
        assert_eq!(map.len(), MAX_MCP_SESSIONS);
        assert!(!map.contains_key("expired"));
        assert!(!map.contains_key("s_0"));
        assert!(map.contains_key("fresh_sid"));
    }

    #[test]
    fn test_remove_batch_flushes_once_and_preserves_remaining() {
        let dir = std::env::temp_dir().join(format!("rust_pet_sess_batch_{}", new_id("b")));
        let _ = fs::create_dir_all(&dir);
        let store = AssistantStore::load(&dir);
        store.record_mcp_session("sid_keep");
        store.record_mcp_session("sid_dead_1");
        store.record_mcp_session("sid_dead_2");

        let removed = store.remove_mcp_sessions_batch(&[
            "sid_dead_1".into(),
            "  sid_dead_2  ".into(),
            "sid_missing".into(),
        ]);
        assert_eq!(removed, 2);

        let reloaded = AssistantStore::load(&dir);
        let active = reloaded.load_mcp_sessions();
        assert!(active.contains_key("sid_keep"));
        assert!(!active.contains_key("sid_dead_1"));
        assert!(!active.contains_key("sid_dead_2"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_16b_sessions_dual_format_legacy_flat_map_and_collision_guard() {
        const NOW: f64 = 1_700_000_000.0;
        // Legacy flat map containing a session literally named "version" must NOT trigger v2 branch.
        let legacy = json!({
            "version": NOW + 3600.0,
            "sid_legacy_01": NOW + 7200.0
        });
        let (sess, rev) = parse_store_value(&legacy, NOW);
        assert_eq!(sess.len(), 2);
        assert!(sess.contains_key("version"));
        assert!(sess.contains_key("sid_legacy_01"));
        assert!(rev.is_empty());

        // v2 wrapper parses both sessions and revoked cleanly.
        let v2 = json!({
            "version": 2,
            "sessions": { "sid_live": NOW + 1000.0 },
            "revoked": { "sid_rev": NOW + 5000.0 }
        });
        let (s2, r2) = parse_store_value(&v2, NOW);
        assert!(s2.contains_key("sid_live"));
        assert!(r2.contains_key("sid_rev"));
    }

    #[test]
    fn test_16b_revoked_tombstone_ssot_exp_nan_guard_and_cap_512() {
        const NOW: f64 = 1_700_000_000.0;
        let mut rev = HashMap::new();
        for i in 0..520 {
            upsert_revoked_map(&mut rev, &format!("r_{i}"), NOW + (i as f64));
        }
        assert_eq!(rev.len(), MAX_REVOKED_SESSIONS);
        assert!(!rev.contains_key("r_0"));
        assert!(rev.contains_key("r_519"));
        let exp_last = rev["r_519"];
        assert!((exp_last - (NOW + 519.0 + REVOKED_SESSION_TTL_SEC)).abs() < 1e-6);

        // Reject absurd future exp (> 30d) and non-finite values.
        let raw = json!({
            "version": 2,
            "sessions": { "ok": NOW + 100.0, "too_far": NOW + MAX_ALLOWED_SESSION_TTL_SEC + 10.0 },
            "revoked": { "rev_ok": NOW + 100.0, "rev_far": NOW + MAX_ALLOWED_SESSION_TTL_SEC + 10.0 }
        });
        let (s, r) = parse_store_value(&raw, NOW);
        assert!(s.contains_key("ok") && !s.contains_key("too_far"));
        assert!(r.contains_key("rev_ok") && !r.contains_key("rev_far"));
    }

    #[test]
    fn test_16b_prune_dead_never_writes_revoked() {
        let dir = std::env::temp_dir().join(format!("rust_pet_16b_prune_{}", new_id("p")));
        let _ = fs::create_dir_all(&dir);
        let store = AssistantStore::load(&dir);
        store.record_mcp_session("sid_dead_prune");
        assert_eq!(store.remove_mcp_sessions_batch(&["sid_dead_prune".into()]), 1);
        assert!(store.load_revoked_mcp_sessions().is_empty());
        let reloaded = AssistantStore::load(&dir);
        assert!(reloaded.load_revoked_mcp_sessions().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
