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
    serde_json::from_str(&txt).unwrap_or_default()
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
    let _ = write_json_atomic(&path, &Value::Object(base), true);
}
