pub mod approval_queue;
pub mod assistant;
pub mod i18n;
pub mod settings;
pub mod spine_import;
pub mod thumb_io;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
static DIAG_LOGS: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
const MAX_DIAG_LOGS: usize = 40;

pub fn record_diagnostic(area: &str, msg: &str) {
    let logs = DIAG_LOGS.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_DIAG_LOGS)));
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let clean: String = msg.trim().chars().take(200).collect();
    let entry = format!("[{secs}] [{area}] {clean}");
    let mut g = logs.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= MAX_DIAG_LOGS {
        g.pop_front();
    }
    g.push_back(entry);
}

pub fn diagnostic_logs() -> Vec<String> {
    let Some(logs) = DIAG_LOGS.get() else {
        return Vec::new();
    };
    logs.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
}

pub fn safe_ark_key(key: &str) -> String {
    let cleaned: String = key
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." || cleaned.contains("..") {
        cleaned.replace('.', "_")
    } else {
        cleaned
    }
}

pub fn read_json_value(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}

pub fn write_json_atomic(path: &Path, data: &Value, pretty: bool) -> bool {
    if let Some(parent) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            record_diagnostic("persist", &format!("create_dir_all {} failed: {e}", parent.display()));
        }
    }
    let res = if pretty {
        serde_json::to_string_pretty(data)
    } else {
        serde_json::to_string(data)
    };
    let txt = match res {
        Ok(s) => s,
        Err(e) => {
            record_diagnostic("persist", &format!("serialize {} failed: {e}", path.display()));
            return false;
        }
    };
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}.{seq}.tmp", std::process::id()));
    match std::fs::write(&tmp, &txt) {
        Ok(()) => {
            if let Err(rename_err) = std::fs::rename(&tmp, path) {
                if let Err(write_err) = std::fs::write(path, &txt) {
                    record_diagnostic(
                        "persist",
                        &format!("write {} failed after rename err ({rename_err}): {write_err}", path.display()),
                    );
                    let _ = std::fs::remove_file(&tmp);
                    return false;
                }
                let _ = std::fs::remove_file(&tmp);
            }
            true
        }
        Err(e) => {
            record_diagnostic("persist", &format!("write temp {} failed: {e}", tmp.display()));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_json_roundtrip_atomic() {
        let dir = std::env::temp_dir().join(format!("rust_pet_core_test_{}", std::process::id()));
        let p = dir.join("sample.json");
        assert!(write_json_atomic(&p, &json!({ "ok": true, "n": 7 }), false));
        let v = read_json_value(&p);
        assert_eq!(v.get("ok").and_then(|x| x.as_bool()), Some(true));
        assert_eq!(v.get("n").and_then(|x| x.as_u64()), Some(7));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_safe_ark_key_blocks_traversal() {
        assert_ne!(safe_ark_key("."), ".");
        assert_ne!(safe_ark_key(".."), "..");
        assert!(!safe_ark_key("a..b").contains(".."));
        assert_eq!(safe_ark_key("amiya.skel"), "amiya.skel");
    }

    #[test]
    fn test_diagnostic_ring_buffer_caps_at_max() {
        for i in 0..(MAX_DIAG_LOGS + 10) {
            record_diagnostic("test", &format!("diag_{i}"));
        }
        let logs = diagnostic_logs();
        assert!(logs.len() <= MAX_DIAG_LOGS);
        assert!(logs.last().is_some_and(|s| s.contains("diag_49")));
    }
}
