use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

static PET_CHAT_CFG_REV: AtomicU64 = AtomicU64::new(1);

/// Monotonic revision bumped whenever `save_pet_chat_config()` persists to disk.
#[inline]
pub fn pet_chat_config_rev() -> u64 {
    PET_CHAT_CFG_REV.load(Ordering::Acquire)
}

pub fn config_path(rt_dir: &Path) -> PathBuf {
    rt_dir.join(PET_CHAT_FILE)
}

pub fn load_pet_chat_config(rt_dir: &Path) -> PetChatConfig {
    let val = read_json_value(&config_path(rt_dir));
    if val.is_null() {
        return PetChatConfig::default();
    }
    serde_json::from_value(val).unwrap_or_default()
}

pub fn save_pet_chat_config(rt_dir: &Path, cfg: &PetChatConfig) -> bool {
    let Ok(val) = serde_json::to_value(cfg) else {
        return false;
    };
    let ok = write_json_atomic(&config_path(rt_dir), &val, true);
    if ok {
        PET_CHAT_CFG_REV.fetch_add(1, Ordering::Release);
    }
    ok
}

pub fn set_gemini_api_key(rt_dir: &Path, plain_key: &str) -> Result<PetChatConfig, String> {
    let trimmed = plain_key.trim();
    if trimmed.is_empty() {
        return Err("API Key không được để trống.".to_string());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("API Key chứa ký tự điều khiển hoặc xuống dòng không hợp lệ.".to_string());
    }
    let encrypted = dpapi_protect_str(trimmed)?;
    let mut cfg = load_pet_chat_config(rt_dir);
    cfg.encrypted_api_key = encrypted;
    if !save_pet_chat_config(rt_dir, &cfg) {
        return Err("Không thể lưu cấu hình pet-chat.json.".to_string());
    }
    Ok(cfg)
}

pub fn clear_gemini_api_key(rt_dir: &Path) -> bool {
    let mut cfg = load_pet_chat_config(rt_dir);
    cfg.encrypted_api_key.clear();
    cfg.gemini_models.clear();
    cfg.gemini_model.clear();
    save_pet_chat_config(rt_dir, &cfg)
}

pub fn resolve_gemini_api_key(cfg: &PetChatConfig) -> Option<(String, &'static str)> {
    if let Ok(env_key) = std::env::var("GEMINI_API_KEY") {
        let trimmed = env_key.trim();
        if !trimmed.is_empty() {
            return Some((trimmed.to_string(), "env"));
        }
    }
    let enc = cfg.encrypted_api_key.trim();
    if !enc.is_empty() {
        if let Ok(plain) = dpapi_unprotect_str(enc) {
            let trimmed = plain.trim();
            if !trimmed.is_empty() {
                return Some((trimmed.to_string(), "dpapi"));
            }
        }
    }
    None
}

pub fn masked_gemini_key_label(cfg: &PetChatConfig) -> String {
    match resolve_gemini_api_key(cfg) {
        Some((_, "env")) => "ENV (GEMINI_API_KEY)".to_string(),
        Some((key, _)) => {
            let char_count = key.chars().count();
            if char_count > 8 {
                let prefix: String = key.chars().take(4).collect();
                let suffix: String = key
                    .chars()
                    .rev()
                    .take(4)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                format!("Đã lưu ({prefix}...{suffix})")
            } else if char_count > 4 {
                let prefix: String = key.chars().take(2).collect();
                let suffix: String = key
                    .chars()
                    .rev()
                    .take(2)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                format!("Đã lưu ({prefix}...{suffix})")
            } else {
                "Đã lưu (****)".to_string()
            }
        }
        None => "Chưa cấu hình Key".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pet_chat_config_rev_bumps_on_save() {
        let dir = std::env::temp_dir().join(format!("arkpet_pchat_rev_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let before = pet_chat_config_rev();
        let ok = save_pet_chat_config(&dir, &PetChatConfig::default());
        assert!(ok);
        assert!(pet_chat_config_rev() > before);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
