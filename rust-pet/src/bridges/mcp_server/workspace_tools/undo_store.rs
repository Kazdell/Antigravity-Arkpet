use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::core::assistant::{new_id, now_epoch_f64, resolve_safe_path};

use super::super::McpState;
use super::safety::{atomic_write_bytes, authorize_path_tool, ensure_path_and_parent_safe};
use super::{active_workspace_and_roots, auth_err_verdict};

const MAX_UNDO_ENTRIES: usize = 200;
const MAX_UNDO_FILE_BYTES: u64 = 5 * 1024 * 1024;
const BINARY_PROBE_BYTES: usize = 8192;

static UNDO_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize)]
struct UndoEntry {
    id: String,
    workspace_id: String,
    path: String,
    operation: String,
    bytes: usize,
    timestamp: f64,
    snapshot_file: String,
}

fn default_undo_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let trimmed = local.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("AntigravityPet").join("undo");
        }
    }
    std::env::temp_dir().join("AntigravityPet").join("undo")
}

fn strip_win_verbatim_str(s: &str) -> &str {
    s.strip_prefix(r"\\?\")
        .filter(|rest| !rest.to_ascii_uppercase().starts_with("UNC\\"))
        .unwrap_or(s)
}

fn normalize_undo_path_key(s: &str) -> String {
    strip_win_verbatim_str(s.trim())
        .replace('/', "\\")
        .to_ascii_lowercase()
}

fn resolve_path_match_key(raw: &str, roots: &[PathBuf]) -> String {
    if let Ok((resolved, _)) = resolve_safe_path(raw, roots) {
        return normalize_undo_path_key(&resolved.to_string_lossy());
    }
    normalize_undo_path_key(raw)
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x0400 != 0 {
            return true;
        }
    }
    false
}

fn load_index(dir: &Path) -> Vec<UndoEntry> {
    let idx_path = dir.join("index.json");
    let Ok(raw) = fs::read_to_string(&idx_path) else {
        return Vec::new();
    };
    match serde_json::from_str::<Vec<UndoEntry>>(&raw) {
        Ok(entries) => entries,
        Err(err) => {
            // L5-17: Preserve corrupt index.json as .corrupt instead of silently wiping history.
            if !raw.trim().is_empty() {
                let backup = dir.join("index.json.corrupt");
                let _ = fs::copy(&idx_path, &backup);
                crate::core::record_diagnostic(
                    "undo_store",
                    &format!("Corrupt undo index.json backed up to index.json.corrupt: {err}"),
                );
            }
            Vec::new()
        }
    }
}

fn save_index(dir: &Path, entries: &[UndoEntry]) {
    if let Ok(bytes) = serde_json::to_vec(entries) {
        let _ = atomic_write_bytes(&dir.join("index.json"), &bytes);
    }
}

fn capture_in_dir(dir: &Path, ws_id: &str, target_path: &Path, operation: &str) -> Option<String> {
    let meta = fs::symlink_metadata(target_path).ok()?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() || meta.len() > MAX_UNDO_FILE_BYTES {
        return None;
    }
    let bytes = fs::read(target_path).ok()?;
    let probe_len = bytes.len().min(BINARY_PROBE_BYTES);
    if bytes[..probe_len].contains(&0) {
        return None;
    }

    // P1-01: Write the .bak snapshot file outside UNDO_LOCK; keep load_index -> push -> save_index atomic under lock.
    fs::create_dir_all(dir).ok()?;
    let id = new_id("undo");
    let snap_name = format!("{id}.bak");
    atomic_write_bytes(&dir.join(&snap_name), &bytes).ok()?;

    let mut evicted_files = Vec::new();
    {
        let _guard = UNDO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut entries = load_index(dir);
        entries.push(UndoEntry {
            id: id.clone(),
            workspace_id: ws_id.to_string(),
            path: strip_win_verbatim_str(&target_path.to_string_lossy()).to_string(),
            operation: operation.to_string(),
            bytes: bytes.len(),
            timestamp: now_epoch_f64(),
            snapshot_file: snap_name,
        });
        while entries.len() > MAX_UNDO_ENTRIES {
            let evicted = entries.remove(0);
            evicted_files.push(evicted.snapshot_file);
        }
        save_index(dir, &entries);
    }
    for old_snap in evicted_files {
        let _ = fs::remove_file(dir.join(old_snap));
    }
    Some(id)
}

pub(super) fn capture_before_write(ws_id: &str, target_path: &Path, operation: &str) -> Option<String> {
    capture_in_dir(&default_undo_dir(), ws_id, target_path, operation)
}

fn find_entry_for_restore<'a>(
    entries: &'a [UndoEntry],
    ws_id: &str,
    id_opt: Option<&str>,
    path_key: Option<&str>,
) -> Option<&'a UndoEntry> {
    entries.iter().rev().find(|e| {
        if e.workspace_id != ws_id {
            return false;
        }
        if let Some(id) = id_opt {
            return e.id == id;
        }
        if let Some(key) = path_key {
            return normalize_undo_path_key(&e.path) == key;
        }
        true
    })
}

fn lookup_target_in_dir(dir: &Path, ws_id: &str, roots: &[PathBuf], args: &Map<String, Value>) -> Option<String> {
    let _guard = UNDO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let entries = load_index(dir);
    let id_opt = args.get("id").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let path_opt = args.get("path").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let path_key = path_opt.map(|p| resolve_path_match_key(p, roots));
    find_entry_for_restore(&entries, ws_id, id_opt, path_key.as_deref())
        .map(|e| strip_win_verbatim_str(&e.path).to_string())
}

pub(crate) fn lookup_undo_target_path(state: &McpState, args: &Map<String, Value>) -> Option<String> {
    let (ws, roots) = active_workspace_and_roots(state);
    let ws_id = ws.as_ref().map(|w| w.id.as_str()).unwrap_or("");
    lookup_target_in_dir(&default_undo_dir(), ws_id, &roots, args)
}

pub(super) fn tool_ws_undo_edit(
    state: &McpState,
    args: &Map<String, Value>,
) -> (Value, String, &'static str) {
    let op = args
        .get("op")
        .or_else(|| args.get("action"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("list");
    let (ws, roots) = active_workspace_and_roots(state);
    let ws_id = ws.as_ref().map(|w| w.id.as_str()).unwrap_or("");
    let dir = default_undo_dir();

    match op {
        "list" => {
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20).clamp(1, MAX_UNDO_ENTRIES as u64) as usize;
            let path_key = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|p| resolve_path_match_key(p, &roots));
            let entries: Vec<Value> = {
                let _guard = UNDO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                load_index(&dir)
                    .into_iter()
                    .rev()
                    .filter(|e| {
                        e.workspace_id == ws_id
                            && path_key
                                .as_deref()
                                .is_none_or(|k| normalize_undo_path_key(&e.path) == k)
                    })
                    .take(limit)
                    .map(|e| {
                        json!({
                            "id": e.id,
                            "path": e.path,
                            "operation": e.operation,
                            "bytes": e.bytes,
                            "timestamp": e.timestamp,
                        })
                    })
                    .collect()
            };
            (
                json!({ "ok": true, "count": entries.len(), "entries": entries }),
                "list".to_string(),
                "auto",
            )
        }
        "restore" => {
            let id_opt = args.get("id").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let path_opt = args.get("path").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let path_key = path_opt.map(|p| resolve_path_match_key(p, &roots));
            let (entry, bytes) = {
                let _guard = UNDO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let entries = load_index(&dir);
                let Some(found) = find_entry_for_restore(&entries, ws_id, id_opt, path_key.as_deref()).cloned() else {
                    return (
                        json!({ "ok": false, "error": "Undo snapshot not found for active workspace" }),
                        id_opt.or(path_opt).unwrap_or("").to_string(),
                        "error",
                    );
                };
                let Ok(data) = fs::read(dir.join(&found.snapshot_file)) else {
                    return (
                        json!({ "ok": false, "error": "Undo snapshot file is missing" }),
                        found.id,
                        "error",
                    );
                };
                (found, data)
            };

            let target_path_str = strip_win_verbatim_str(&entry.path).to_string();
            if let Err(e) = ensure_path_and_parent_safe(Path::new(&target_path_str)) {
                return (
                    json!({ "ok": false, "error": e }),
                    target_path_str,
                    "denied",
                );
            }

            let (resolved, auth_verdict) =
                match authorize_path_tool(state, "ws_undo_edit", Some(&target_path_str), false, true) {
                    Ok(res) => res,
                    Err(e) => {
                        return (
                            json!({ "ok": false, "error": e }),
                            target_path_str,
                            auth_err_verdict(&e),
                        );
                    }
                };
            if let Err(e) = ensure_path_and_parent_safe(&resolved) {
                return (
                    json!({ "ok": false, "error": e }),
                    resolved.to_string_lossy().to_string(),
                    "denied",
                );
            }
            if let Some(parent) = resolved.parent().filter(|p| !p.as_os_str().is_empty()) {
                let _ = fs::create_dir_all(parent);
            }
            match atomic_write_bytes(&resolved, &bytes) {
                Ok(()) => (
                    json!({
                        "ok": true,
                        "id": entry.id,
                        "path": resolved.to_string_lossy(),
                        "bytesRestored": bytes.len(),
                    }),
                    resolved.to_string_lossy().to_string(),
                    auth_verdict,
                ),
                Err(e) => (
                    json!({ "ok": false, "error": format!("Failed to restore file: {e}") }),
                    resolved.to_string_lossy().to_string(),
                    "error",
                ),
            }
        }
        other => (
            json!({ "ok": false, "error": format!("Unsupported undo op '{other}'; use list or restore") }),
            other.to_string(),
            "error",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_w9_4_rolling_cap_skips_and_workspace_isolation() {
        let dir = std::env::temp_dir().join(format!("rust_pet_undo_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store_dir = dir.join("store");
        let work_dir = dir.join("work");
        fs::create_dir_all(&work_dir).unwrap();

        // Missing file -> None
        assert!(capture_in_dir(&store_dir, "ws_a", &work_dir.join("missing.txt"), "write_file").is_none());

        // Binary file -> None
        let bin = work_dir.join("bin.dat");
        fs::write(&bin, [1u8, 2, 0, 3, 4]).unwrap();
        assert!(capture_in_dir(&store_dir, "ws_a", &bin, "write_file").is_none());

        // Oversized file -> None
        let big = work_dir.join("big.txt");
        fs::write(&big, vec![b'a'; (MAX_UNDO_FILE_BYTES as usize) + 1]).unwrap();
        assert!(capture_in_dir(&store_dir, "ws_a", &big, "write_file").is_none());

        // Rolling cap MAX_UNDO_ENTRIES (200)
        let f = work_dir.join("note.txt");
        for i in 0..(MAX_UNDO_ENTRIES + 5) {
            fs::write(&f, format!("version-{i}")).unwrap();
            assert!(capture_in_dir(&store_dir, "ws_a", &f, "edit_file").is_some());
        }
        let entries = load_index(&store_dir);
        assert_eq!(entries.len(), MAX_UNDO_ENTRIES);
        assert!(lookup_target_in_dir(&store_dir, "ws_b", &[], &Map::new()).is_none());
        assert!(lookup_target_in_dir(&store_dir, "ws_a", &[], &Map::new()).is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_w9_4_concurrent_capture_and_undo_dir_not_denied() {
        let dir = std::env::temp_dir().join(format!("rust_pet_undo_conc_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store_dir = dir.join("store");
        let work_dir = dir.join("work");
        fs::create_dir_all(&work_dir).unwrap();

        let files: Vec<PathBuf> = (0..5)
            .map(|i| {
                let p = work_dir.join(format!("f{i}.txt"));
                fs::write(&p, format!("content-{i}")).unwrap();
                p
            })
            .collect();

        std::thread::scope(|s| {
            for p in &files {
                let sd = &store_dir;
                s.spawn(move || {
                    assert!(capture_in_dir(sd, "ws_conc", p, "write_file").is_some());
                });
            }
        });
        assert_eq!(load_index(&store_dir).len(), 5);
        assert!(default_undo_dir().ends_with(Path::new("AntigravityPet").join("undo")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_w10_4_restore_blocks_reparse_point_via_junction_and_optional_symlink() {
        use crate::bridges::mcp_server::McpState;
        use crate::core::assistant::{new_id, AssistantStore};
        use std::process::Command;
        use std::sync::{mpsc, Arc};

        let base = std::env::temp_dir().join(format!("rust_pet_undo_reparse_{}", new_id("u")));
        let _ = fs::remove_dir_all(&base);
        let data_dir = base.join("data");
        let ws_dir = base.join("ws");
        let sub_dir = ws_dir.join("sub");
        let outside_dir = base.join("outside");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&sub_dir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();

        let real_file = sub_dir.join("target.txt");
        fs::write(&real_file, "original-content").unwrap();

        let store = Arc::new(AssistantStore::load(&data_dir));
        let ws = store.create_workspace("UndoReparseTest", Some(&ws_dir.to_string_lossy())).unwrap();
        let _ = store.update_workspace_flags(&ws.id, Some(true), Some(false));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        let snap_id = capture_before_write(&ws.id, &real_file, "ws_edit_file").unwrap();

        // Replace parent directory `ws/sub` with a Windows directory junction (`mklink /J`) to `outside`.
        fs::remove_dir_all(&sub_dir).unwrap();
        let junction_ok = Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &sub_dir.to_string_lossy(),
                &outside_dir.to_string_lossy(),
            ])
            .output()
            .is_ok_and(|o| o.status.success());
        assert!(junction_ok, "mklink /J must succeed without Admin privileges on Windows");

        let mut restore_args = Map::new();
        restore_args.insert("op".into(), json!("restore"));
        restore_args.insert("id".into(), json!(snap_id));
        let (res, _, verdict) = tool_ws_undo_edit(&state, &restore_args);
        assert_eq!(res["ok"], json!(false));
        assert_eq!(verdict, "denied");
        assert!(!outside_dir.join("target.txt").exists());

        // Remove junction cleanly without touching outside_dir contents.
        let _ = fs::remove_dir(&sub_dir);

        // Optional file symlink case: run only when OS does not return ERROR_PRIVILEGE_NOT_HELD (1314).
        #[cfg(windows)]
        {
            fs::create_dir_all(&sub_dir).unwrap();
            let outside_file = outside_dir.join("victim.txt");
            fs::write(&outside_file, "do-not-overwrite").unwrap();
            match std::os::windows::fs::symlink_file(&outside_file, &real_file) {
                Ok(()) => {
                    let (sym_res, _, sym_verdict) = tool_ws_undo_edit(&state, &restore_args);
                    assert_eq!(sym_res["ok"], json!(false));
                    assert_eq!(sym_verdict, "denied");
                    assert_eq!(fs::read_to_string(&outside_file).unwrap(), "do-not-overwrite");
                }
                Err(e) if e.raw_os_error() == Some(1314) => {}
                Err(e) => panic!("unexpected symlink_file error: {e}"),
            }
        }

        let _ = fs::remove_dir_all(&base);
    }
}
