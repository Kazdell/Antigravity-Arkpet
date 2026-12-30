//! P22b: Shared Swarm State Board (`swarm_state.json`) for multi-agent coordination.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::now_epoch_f64;

const SWARM_STATE_FILE: &str = "swarm_state.json";
const SWARM_ENTRY_TTL_SECS: f64 = 30.0 * 60.0;
const MAX_SWARM_ENTRIES: usize = 64;
const MAX_FILES_PER_ENTRY: usize = 32;
const RENAME_RETRY_BACKOFFS_MS: &[u64] = &[20, 50, 100];

fn is_retryable_rename_err(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        return true;
    }
    matches!(err.raw_os_error(), Some(5) | Some(32))
}

fn rename_with_retry(src: &Path, dst: &Path) -> std::io::Result<()> {
    let mut attempt = 0usize;
    loop {
        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(e) if attempt < RENAME_RETRY_BACKOFFS_MS.len() && is_retryable_rename_err(&e) => {
                std::thread::sleep(std::time::Duration::from_millis(RENAME_RETRY_BACKOFFS_MS[attempt]));
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmAgentEntry {
    pub agent: String,
    pub task: String,
    #[serde(default)]
    pub files: Vec<String>,
    pub status: String,
    #[serde(default)]
    pub note: String,
    pub updated_at: f64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwarmBoardFile {
    #[serde(default)]
    entries: HashMap<String, SwarmAgentEntry>,
    #[serde(skip)]
    revision: u64,
}

pub struct SwarmStateBoard {
    path: PathBuf,
    inner: Mutex<SwarmBoardFile>,
    /// P1-02: Serializes disk writes outside `inner` lock with monotonic `revision` guard.
    persist_rev: Mutex<u64>,
}

impl SwarmStateBoard {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(SWARM_STATE_FILE);
        let board = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<SwarmBoardFile>(&raw).ok())
            .unwrap_or_default();
        Self {
            path,
            inner: Mutex::new(board),
            persist_rev: Mutex::new(0),
        }
    }

    fn persist_snapshot(&self, rev: u64, bytes: Option<Vec<u8>>) {
        let Some(bytes) = bytes else { return };
        let mut last_rev = self.persist_rev.lock().unwrap_or_else(|e| e.into_inner());
        if rev <= *last_rev {
            return;
        }
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let tmp = self.path.with_extension("json.tmp");
        if fs::write(&tmp, &bytes).is_ok() {
            if rename_with_retry(&tmp, &self.path).is_ok() {
                *last_rev = rev;
            } else {
                let _ = fs::remove_file(&tmp);
            }
        }
    }

    fn prune_locked(board: &mut SwarmBoardFile, now: f64) {
        board
            .entries
            .retain(|_, e| now - e.updated_at <= SWARM_ENTRY_TTL_SECS);
        while board.entries.len() > MAX_SWARM_ENTRIES {
            if let Some(oldest) = board
                .entries
                .iter()
                .min_by(|a, b| a.1.updated_at.total_cmp(&b.1.updated_at))
                .map(|(k, _)| k.clone())
            {
                board.entries.remove(&oldest);
            } else {
                break;
            }
        }
    }

    pub fn snapshot_json_at(&self, now: f64) -> Value {
        let mut board = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune_locked(&mut board, now);
        let mut entries: Vec<&SwarmAgentEntry> = board.entries.values().collect();
        entries.sort_by(|a, b| b.updated_at.total_cmp(&a.updated_at));
        let mut claimed_files: HashMap<String, String> = HashMap::new();
        for e in &entries {
            if e.status != "done" && e.status != "released" {
                for f in &e.files {
                    claimed_files.entry(f.clone()).or_insert_with(|| e.agent.clone());
                }
            }
        }
        json!({
            "ok": true,
            "count": entries.len(),
            "entries": entries,
            "claimedFiles": claimed_files,
        })
    }

    pub fn snapshot_json(&self) -> Value {
        self.snapshot_json_at(now_epoch_f64())
    }

    pub fn upsert(
        &self,
        agent: &str,
        task: &str,
        files: Vec<String>,
        status: &str,
        note: &str,
    ) -> Value {
        let now = now_epoch_f64();
        let entry = SwarmAgentEntry {
            agent: agent.to_string(),
            task: task.chars().take(240).collect(),
            files: files
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .take(MAX_FILES_PER_ENTRY)
                .collect(),
            status: status.to_string(),
            note: note.chars().take(400).collect(),
            updated_at: now,
        };
        let (rev, bytes, count) = {
            let mut board = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            Self::prune_locked(&mut board, now);
            board.entries.insert(agent.to_string(), entry.clone());
            Self::prune_locked(&mut board, now);
            board.revision = board.revision.wrapping_add(1);
            (board.revision, serde_json::to_vec(&*board).ok(), board.entries.len())
        };
        self.persist_snapshot(rev, bytes);
        json!({ "ok": true, "entry": entry, "count": count })
    }

    pub fn release(&self, agent: &str) -> Value {
        let (rev, bytes, removed, count) = {
            let mut board = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let removed = board.entries.remove(agent).is_some();
            board.revision = board.revision.wrapping_add(1);
            (board.revision, serde_json::to_vec(&*board).ok(), removed, board.entries.len())
        };
        self.persist_snapshot(rev, bytes);
        json!({ "ok": true, "agent": agent, "removed": removed, "count": count })
    }

    pub fn clear(&self) -> Value {
        let (rev, bytes, cleared) = {
            let mut board = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let cleared = board.entries.len();
            board.entries.clear();
            board.revision = board.revision.wrapping_add(1);
            (board.revision, serde_json::to_vec(&*board).ok(), cleared)
        };
        self.persist_snapshot(rev, bytes);
        json!({ "ok": true, "cleared": cleared })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_p22b_swarm_state_board_claim_conflict_map_and_ttl_prune() {
        let dir = std::env::temp_dir().join(format!("rust_pet_swarm_board_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let board = SwarmStateBoard::load(&dir);

        let r1 = board.upsert("n3", "implement P22b", vec!["src/a.rs".into()], "working", "in progress");
        assert_eq!(r1["ok"], true);
        let snap = board.snapshot_json();
        assert_eq!(snap["count"], 1);
        assert_eq!(snap["claimedFiles"]["src/a.rs"], "n3");

        // Reload from disk verifies atomic persistence
        let board2 = SwarmStateBoard::load(&dir);
        let snap2 = board2.snapshot_json();
        assert_eq!(snap2["count"], 1);

        // Future timestamp past 30min TTL prunes stale entry deterministically
        let future = now_epoch_f64() + SWARM_ENTRY_TTL_SECS + 10.0;
        let snap_expired = board2.snapshot_json_at(future);
        assert_eq!(snap_expired["count"], 0);

        let _ = fs::remove_dir_all(&dir);
    }
}
