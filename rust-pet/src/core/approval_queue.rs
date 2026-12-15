use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::core::write_json_atomic;

pub fn safe_req_id(rid: &str) -> String {
    let clean: String = rid
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    if clean.is_empty() || clean.contains("..") {
        "req".to_string()
    } else {
        clean
    }
}

pub fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

pub fn normalize_expires_ms(v: f64) -> f64 {
    if v > 0.0 && v < 10_000_000_000.0 {
        v * 1000.0
    } else {
        v
    }
}

pub fn write_ready_marker(approvals_dir: &Path, ready_file: &Path) {
    let _ = std::fs::create_dir_all(approvals_dir);
    let _ = std::fs::write(ready_file, format!("{}", std::process::id()));
}

pub fn remove_ready_marker(ready_file: &Path) {
    let _ = std::fs::remove_file(ready_file);
}

pub fn scan_pending_requests(approvals_dir: &Path, now_ms_val: f64) -> Vec<Value> {
    let Ok(rd) = std::fs::read_dir(approvals_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ent in rd.flatten() {
        let p = ent.path();
        let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !name.starts_with("req-") || !name.ends_with(".json") {
            continue;
        }
        let Ok(txt) = std::fs::read_to_string(&p) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&txt) else {
            continue;
        };
        let Some(rid) = val.get("id").and_then(|x| x.as_str()) else {
            continue;
        };
        let exp = normalize_expires_ms(val.get("expiresAt").and_then(|x| x.as_f64()).unwrap_or(0.0));
        if exp > 0.0 && now_ms_val > exp + 1000.0 {
            continue;
        }
        if approvals_dir.join(format!("res-{}.json", safe_req_id(rid))).exists() {
            continue;
        }
        out.push(val);
    }
    out.sort_by(|a, b| {
        let ca = normalize_expires_ms(a.get("createdAt").and_then(|x| x.as_f64()).unwrap_or(0.0));
        let cb = normalize_expires_ms(b.get("createdAt").and_then(|x| x.as_f64()).unwrap_or(0.0));
        ca.partial_cmp(&cb).unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

#[derive(Default)]
pub struct HookToolCache {
    last_hook_mtime: Option<SystemTime>,
    cached_hook: Value,
}

impl HookToolCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn read_pending_tool(&mut self, rt_dir: &Path) -> Option<Value> {
        let hook_path = rt_dir.join("hook-state.json");
        let meta = std::fs::metadata(&hook_path).ok()?;
        let mtime = meta.modified().ok()?;
        if self.last_hook_mtime != Some(mtime) {
            if let Ok(txt) = std::fs::read_to_string(&hook_path) {
                if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                    self.last_hook_mtime = Some(mtime);
                    self.cached_hook = val;
                }
            }
        }
        let pt = self.cached_hook.get("pendingTool")?.clone();
        if pt.get("id").and_then(|x| x.as_str()).is_some() {
            Some(pt)
        } else {
            None
        }
    }
}

pub fn write_file_approval_response(
    approvals_dir: &Path,
    rid: &str,
    decision: &str,
    reason: &str,
    at_sec: f64,
) {
    let resp_json = json!({
        "id": rid,
        "decision": decision,
        "reason": reason,
        "at": at_sec,
    });
    let safe_id = safe_req_id(rid);
    let res_path = approvals_dir.join(format!("res-{safe_id}.json"));
    write_json_atomic(&res_path, &resp_json, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_safe_req_id_sanitizes() {
        assert_eq!(safe_req_id("abc-123_def.json"), "abc-123_def.json");
        assert_eq!(safe_req_id("../../evil"), "req");
        assert_eq!(safe_req_id(""), "req");
        assert_eq!(safe_req_id("id/with spaces"), "idwithspaces");
    }

    #[test]
    fn test_normalize_expires_ms_handles_sec_and_ms() {
        assert_eq!(normalize_expires_ms(1_700_000_000.0), 1_700_000_000_000.0);
        assert_eq!(normalize_expires_ms(1_700_000_000_000.0), 1_700_000_000_000.0);
        assert_eq!(normalize_expires_ms(0.0), 0.0);
    }
}
