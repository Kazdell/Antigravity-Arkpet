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
        let mut st = PetSettings::default();
        resolve_dev_mode(rt_dir, &mut st);
        return st;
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
    resolve_dev_mode(rt_dir, &mut st);
    st
}

/// Legacy migration: unset `devMode` becomes true when assistant.json shows MCP/workspace use (in memory only).
fn resolve_dev_mode(rt_dir: &Path, st: &mut PetSettings) {
    if st.dev_mode.is_some() {
        return;
    }
    let a = read_json_value(&rt_dir.join("assistant.json"));
    let has_workspaces = a.get("workspaces").and_then(Value::as_array).is_some_and(|w| !w.is_empty());
    let mcp_on = a.get("mcpEnabled").and_then(Value::as_bool) == Some(true);
    let has_token = a.get("mcpToken").and_then(Value::as_str).is_some_and(|t| !t.is_empty());
    st.dev_mode = Some(has_workspaces || mcp_on || has_token);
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

    fn fresh_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rust_pet_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn legacy_ui_theme_values_map_to_catppuccin() {
        let dir = fresh_dir("theme_legacy");
        std::fs::write(dir.join("settings.json"), "{\"uiTheme\":\"Dark\"}").unwrap();
        assert_eq!(load_settings(&dir).ui_theme, super::super::CatppuccinFlavor::Mocha);
        std::fs::write(dir.join("settings.json"), "{\"uiTheme\":\"Light\"}").unwrap();
        assert_eq!(load_settings(&dir).ui_theme, super::super::CatppuccinFlavor::Latte);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dev_mode_inferred_from_assistant_json() {
        let dir = fresh_dir("dev_infer");
        assert_eq!(load_settings(&dir).dev_mode, Some(false));
        std::fs::write(dir.join("assistant.json"), "{\"mcpEnabled\":true}").unwrap();
        assert_eq!(load_settings(&dir).dev_mode, Some(true));
        std::fs::write(dir.join("assistant.json"), "{\"workspaces\":[{\"id\":1}]}").unwrap();
        std::fs::write(dir.join("settings.json"), "{}").unwrap();
        assert!(load_settings(&dir).is_dev_mode());
        std::fs::write(dir.join("assistant.json"), "{\"mcpToken\":\"\",\"workspaces\":[]}").unwrap();
        assert_eq!(load_settings(&dir).dev_mode, Some(false));
        std::fs::write(dir.join("assistant.json"), "{\"mcpToken\":\"abc\"}").unwrap();
        assert_eq!(load_settings(&dir).dev_mode, Some(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explicit_dev_mode_false_is_kept_and_new_fields_roundtrip() {
        let dir = fresh_dir("dev_explicit");
        std::fs::write(dir.join("assistant.json"), "{\"mcpEnabled\":true}").unwrap();
        std::fs::write(
            dir.join("settings.json"),
            "{\"devMode\":false,\"uiTheme\":\"Frappe\",\"uiAccent\":\"Peach\",\"sidebarCollapsed\":true}",
        )
        .unwrap();
        let st = load_settings(&dir);
        assert_eq!(st.dev_mode, Some(false));
        let back: PetSettings = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
        assert_eq!(back.ui_theme, super::super::CatppuccinFlavor::Frappe);
        assert_eq!(back.ui_accent, super::super::UiAccent::Peach);
        assert!(back.sidebar_collapsed);
        assert_eq!(back.dev_mode, Some(false));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

