pub mod assistant;
pub mod i18n;
pub mod settings;
pub mod spine_import;

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn safe_ark_key(key: &str) -> String {
    key.chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
        .collect()
}

pub fn read_json_value(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}

pub fn write_json_atomic(path: &Path, data: &Value, pretty: bool) -> bool {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let res = if pretty {
        serde_json::to_string_pretty(data)
    } else {
        serde_json::to_string(data)
    };
    let Ok(txt) = res else {
        return false;
    };
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}.{seq}.tmp", std::process::id()));
    if std::fs::write(&tmp, &txt).is_ok() {
        if std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::write(path, &txt);
            let _ = std::fs::remove_file(&tmp);
        }
        return true;
    }
    false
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
}
