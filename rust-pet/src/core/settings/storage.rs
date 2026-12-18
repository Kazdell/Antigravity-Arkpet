use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::core::{read_json_value, write_json_atomic};
use serde_json::{Map, Value};

use super::PetSettings;

pub fn runtime_dir(rig_data: &Path) -> PathBuf {
    let rt = rig_data.join("runtime");
    if rt.is_dir() {
        return rt;
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let cand = PathBuf::from(profile).join(".gemini").join("antigravity-pet-monitor");
        if cand.is_dir() {
            return cand;
        }
    }
    rt
}

pub fn load_settings(rt_dir: &Path) -> PetSettings {
    let path = rt_dir.join("settings.json");
    let Ok(txt) = std::fs::read_to_string(&path) else {
        return PetSettings::default();
    };
    let mut st: PetSettings = match serde_json::from_str(&txt) {
        Ok(s) => s,
        Err(e) => {
            if !txt.trim().is_empty() {
                let bak = rt_dir.join("settings.json.corrupt.bak");
                if let Err(be) = crate::core::write_bytes_atomic(&bak, txt.as_bytes()) {
                    crate::core::record_diagnostic("settings", &format!("corrupt backup failed: {be}"));
                }
                crate::core::record_diagnostic(
                    "settings",
                    &format!("settings.json parse failed ({e}); backed up to settings.json.corrupt.bak"),
                );
            }
            PetSettings::default()
        }
    };
    st.user_title = super::normalize_user_title(&st.user_title);
    st
}

static SETTINGS_LOCK: Mutex<()> = Mutex::new(());

/// Merges `patch` atomically into settings.json preserving all unknown keys from Antigravity sidecar.
pub fn patch_settings_atomic(rt_dir: &Path, patch: Map<String, Value>) {
    let _guard = SETTINGS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = rt_dir.join("settings.json");
    let mut base: Map<String, Value> = read_json_value(&path).as_object().cloned().unwrap_or_default();
    for (k, v) in patch {
        base.insert(k, v);
    }
    if !write_json_atomic(&path, &Value::Object(base), true) {
        crate::core::record_diagnostic(
            "settings",
            &format!("patch_settings_atomic failed for {}", path.display()),
        );
    }
}

#[cfg(test)]
mod storage_tests {
    use super::*;

    #[test]
    fn corrupt_settings_backed_up_and_title_normalized() {
        let dir = std::env::temp_dir().join(format!("rust_pet_storage_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), "{ not json").unwrap();
        let _ = load_settings(&dir);
        assert!(dir.join("settings.json.corrupt.bak").is_file());
        std::fs::write(dir.join("settings.json"), "{\"userTitle\":\"a\\u0007b\"}").unwrap();
        let st = load_settings(&dir);
        assert!(!st.user_title.chars().any(|c| c.is_control()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

