//! Dedicated MCP session persistence (`<rt_dir>/mcp_sessions.json`).
//! Isolated from `AssistantStore::save_lock` so session churn never contends with
//! OAuth/settings writes to `assistant.json`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{json, Map, Value};

use super::{lock_mutex, now_epoch_f64, MAX_MCP_SESSIONS, MCP_SESSION_TTL_SEC};

pub(super) struct SessionStore {
    path: PathBuf,
    sessions: Mutex<HashMap<String, f64>>,
    save_lock: Mutex<()>,
}

fn parse_sessions_value(val: &Value, now: f64) -> HashMap<String, f64> {
    let Some(obj) = val.as_object() else {
        return HashMap::new();
    };
    obj.iter()
        .filter_map(|(k, v)| {
            let exp = v.as_f64()?;
            (exp > now).then(|| (k.clone(), exp))
        })
        .collect()
}

pub(super) fn upsert_session_map(map: &mut HashMap<String, f64>, sid: &str, now: f64) {
    map.retain(|_, exp| *exp > now);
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

impl SessionStore {
    pub(super) fn load(rt_dir: &Path, legacy_mcp_sessions: Option<&Value>) -> Self {
        let path = rt_dir.join("mcp_sessions.json");
        let now = now_epoch_f64();
        let initial = match fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        {
            Some(v) => parse_sessions_value(&v, now),
            None => legacy_mcp_sessions
                .map(|v| parse_sessions_value(v, now))
                .unwrap_or_default(),
        };
        Self {
            path,
            sessions: Mutex::new(initial),
            save_lock: Mutex::new(()),
        }
    }

    fn flush_snapshot(&self, snapshot: HashMap<String, f64>) {
        let _io = lock_mutex(&self.save_lock);
        let mut obj = Map::with_capacity(snapshot.len());
        for (k, exp) in snapshot {
            obj.insert(k, json!(exp));
        }
        let _ = crate::core::write_json_atomic(&self.path, &Value::Object(obj), true);
    }

    pub(super) fn load_active(&self) -> HashMap<String, f64> {
        let now = now_epoch_f64();
        let g = lock_mutex(&self.sessions);
        g.iter()
            .filter(|(_, exp)| **exp > now)
            .map(|(k, v)| (k.clone(), *v))
            .collect()
    }

    pub(super) fn record(&self, sid: &str) {
        let sid_t = sid.trim();
        if sid_t.is_empty() {
            return;
        }
        let now = now_epoch_f64();
        let snapshot = {
            let mut g = lock_mutex(&self.sessions);
            upsert_session_map(&mut g, sid_t, now);
            g.clone()
        };
        self.flush_snapshot(snapshot);
    }

    pub(super) fn remove(&self, sid: &str) {
        let sid_t = sid.trim();
        if sid_t.is_empty() {
            return;
        }
        let snapshot = {
            let mut g = lock_mutex(&self.sessions);
            if g.remove(sid_t).is_none() {
                return;
            }
            g.clone()
        };
        self.flush_snapshot(snapshot);
    }

    pub(super) fn clear_all(&self) -> usize {
        let cleared = {
            let mut g = lock_mutex(&self.sessions);
            let n = g.len();
            g.clear();
            n
        };
        self.flush_snapshot(HashMap::new());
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
        assert_eq!(
            before_assistant, after_assistant,
            "record_mcp_session must not rewrite assistant.json"
        );

        // Reloading store picks up persisted session from mcp_sessions.json.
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
}
