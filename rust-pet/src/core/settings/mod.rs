pub mod app_profiles;
mod snapshot;
pub mod squad;
mod storage;
mod theme_cfg;

pub use snapshot::{parse_snapshot_value_merged, SnapshotMetrics};
pub use squad::*;
pub use storage::{load_settings, patch_settings_atomic, runtime_dir};
pub use theme_cfg::{CatppuccinFlavor, ThemeMode, UiAccent};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PetSettings {
    #[serde(default = "default_pet_id")]
    pub pet_id: String,
    #[serde(default = "default_lang")]
    pub language: String,
    #[serde(default = "default_user_title")]
    pub user_title: String,
    #[serde(default = "default_true")]
    pub auto_mode: bool,
    #[serde(default)]
    pub pinned_action: Option<String>,
    #[serde(default = "default_pinned_quota")]
    pub pinned_quota_id: String,
    #[serde(default)]
    pub pinned_conversation_id: String,
    #[serde(default = "default_true")]
    pub show_bubble: bool,
    #[serde(default)]
    pub static_idle: bool,
    #[serde(default = "default_true")]
    pub auto_start_desktop: bool,
    #[serde(default = "default_true")]
    pub windows_startup: bool,
    #[serde(default = "default_true")]
    pub wake_antigravity_on_chat: bool,
    #[serde(default = "default_true")]
    pub always_on_top: bool,
    #[serde(default = "default_true")]
    pub auto_hide_fullscreen: bool,
    #[serde(default)]
    pub ghost_mode: bool,
    #[serde(default = "default_true")]
    pub snap_to_taskbar: bool,
    #[serde(default = "default_true")]
    pub free_roam: bool,
    #[serde(default = "default_true")]
    pub window_physics: bool,
    #[serde(default = "default_true")]
    pub multi_monitor: bool,
    #[serde(default = "default_true")]
    pub hide_metrics_offline: bool,
    #[serde(default = "default_true")]
    pub sound_alert: bool,
    #[serde(default = "default_true")]
    pub show_hover_dock: bool,
    #[serde(default = "default_true")]
    pub show_swarm_radar: bool,
    #[serde(default = "default_true")]
    pub living_idle: bool,
    #[serde(default = "default_true")]
    pub show_shadow: bool,
    #[serde(default = "default_true")]
    pub show_desktop_quota_ring: bool,
    #[serde(default = "default_true")]
    pub show_desktop_ctx_ring: bool,
    #[serde(default = "default_true")]
    pub show_desktop_cache_ring: bool,
    #[serde(default = "default_hud_style")]
    pub desktop_hud_style: String,
    #[serde(default = "default_size")]
    pub desktop_size: i32,
    #[serde(default)]
    pub pet_count: u64,
    #[serde(default = "default_hotkey")]
    pub global_hotkey: String,
    #[serde(default = "default_approval_mode")]
    pub pet_approval_mode: String,
    #[serde(default = "default_true")]
    pub pet_approval_enabled: bool,
    #[serde(default = "default_true")]
    pub pet_waiting_alert: bool,
    #[serde(default = "default_currency")]
    pub currency: String,
    #[serde(default)]
    pub favorite_pets: Vec<String>,
    #[serde(default)]
    pub recent_pets: Vec<String>,
    #[serde(default)]
    pub companion_pets: Vec<String>,
    #[serde(default)]
    pub swarm_pet_models: Vec<String>,
    #[serde(default = "default_true")]
    pub swarm_companions: bool,
    #[serde(default)]
    pub swarm_stand_still_when_working: bool,
    #[serde(default)]
    pub swarm_lock_interact_when_working: bool,
    #[serde(default = "default_true")]
    pub swarm_show_badges: bool,
    #[serde(default = "default_true")]
    pub swarm_sync_main_phase: bool,
    #[serde(default = "default_swarm_max")]
    pub swarm_max_companions: i32,
    #[serde(default = "default_social_frequency")]
    pub social_frequency: String,
    #[serde(default)]
    pub quick_chat_x: Option<i32>,
    #[serde(default)]
    pub quick_chat_y: Option<i32>,
    #[serde(default)]
    pub desktop_control_enabled: bool,
    #[serde(default = "default_true")]
    pub gemini_auto_paste: bool,
    #[serde(default)]
    pub gemini_auto_submit: bool,
    #[serde(default = "default_true")]
    pub capture_exclude_pet: bool,
    #[serde(default = "default_pet_opacity")]
    pub pet_opacity: u8,
    #[serde(default)]
    pub translucent_on_hover: bool,
    #[serde(default = "default_fps_mode")]
    pub fps_mode: String,
    #[serde(default = "default_window_blacklist")]
    pub window_blacklist: Vec<String>,
    #[serde(default)]
    pub taskbar_y_offset: i32,
    #[serde(default = "default_companion_scale")]
    pub companion_scale: u8,
    #[serde(default = "default_hotkey_gather_all")]
    pub hotkey_gather_all: String,
    #[serde(default = "default_hotkey_next_monitor")]
    pub hotkey_next_monitor: String,
    #[serde(default = "default_hotkey_hide_show_all")]
    pub hotkey_hide_show_all: String,
    #[serde(default = "default_true")]
    pub music_react_enabled: bool,
    #[serde(default)]
    pub voice_enabled: bool,
    #[serde(default = "default_voice_volume")]
    pub voice_volume: u8,
    #[serde(default = "default_chime_volume")]
    pub chime_volume: u8,
    #[serde(default)]
    pub ai_banter_enabled: bool,
    #[serde(default = "default_banter_interval_mins")]
    pub banter_interval_mins: u16,
    #[serde(default = "default_true")]
    pub app_profiles_enabled: bool,
    #[serde(default = "default_audio_beat_mode")]
    pub audio_beat_mode: String,
    #[serde(default = "default_true")]
    pub ram_alert_enabled: bool,
    #[serde(default = "default_ram_alert_mode")]
    pub ram_alert_mode: String,
    #[serde(default = "default_ram_alert_used_pct")]
    pub ram_alert_used_pct: u8,
    #[serde(default = "default_ram_alert_standby_pct")]
    pub ram_alert_standby_pct: u8,
    #[serde(default = "default_ram_alert_avail_gb")]
    pub ram_alert_avail_gb: f32,
    #[serde(default = "default_ram_alert_standby_gb")]
    pub ram_alert_standby_gb: f32,
    #[serde(default = "default_ram_alert_cooldown_min")]
    pub ram_alert_cooldown_min: u32,
    #[serde(default = "default_ram_alert_commit_pct")]
    pub ram_alert_commit_pct: u8,
    #[serde(default, deserialize_with = "deserialize_ram_whitelist_apps")]
    pub ram_whitelist_apps: Vec<String>,
    #[serde(default)]
    pub ui_theme: CatppuccinFlavor,
    #[serde(default)]
    pub ui_theme_mode: Option<ThemeMode>,
    #[serde(default)]
    pub ui_dark_theme: Option<CatppuccinFlavor>,
    #[serde(default)]
    pub ui_light_theme: Option<CatppuccinFlavor>,
    #[serde(default)]
    pub ui_accent: UiAccent,
    #[serde(default)]
    pub sidebar_collapsed: bool,
    #[serde(default)]
    pub dev_mode: Option<bool>,
    #[serde(default)]
    pub dev_admin_enabled: bool,
    #[serde(default, alias = "snooze_alerts_until_epoch")]
    pub snooze_alerts_until_epoch: u64,
    #[serde(default, rename = "companion_configs", alias = "companionConfigs")]
    pub companion_configs: Vec<CompanionSlotConfig>,
    #[serde(default, rename = "formation_mode", alias = "formationMode")]
    pub formation_mode: FormationMode,
    #[serde(
        default = "squad::default_formation_spacing_px",
        rename = "formation_spacing_px",
        alias = "formationSpacingPx",
        deserialize_with = "squad::deserialize_formation_spacing"
    )]
    pub formation_spacing_px: f32,
    #[serde(default, rename = "squad_presets", alias = "squadPresets")]
    pub squad_presets: Vec<SquadPreset>,
    #[serde(default, rename = "active_preset_name", alias = "activePresetName")]
    pub active_preset_name: Option<String>,
}

impl PetSettings {
    pub fn sync_companion_configs(&mut self) {
        squad::sync_companion_configs(&self.pet_id, &self.companion_pets, &mut self.companion_configs);
    }

    pub fn is_dev_mode(&self) -> bool {
        self.dev_mode.unwrap_or(false)
    }

    pub fn effective_theme_mode(&self) -> ThemeMode {
        self.ui_theme_mode.unwrap_or_else(|| {
            if self.ui_theme.is_dark() {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            }
        })
    }

    pub fn resolved_theme(&self, os_is_dark: bool) -> CatppuccinFlavor {
        match self.ui_theme_mode {
            Some(ThemeMode::System) => {
                if os_is_dark {
                    self.ui_dark_theme
                        .filter(|t| t.is_dark())
                        .or_else(|| self.ui_theme.is_dark().then_some(self.ui_theme))
                        .unwrap_or(CatppuccinFlavor::Mocha)
                } else {
                    self.ui_light_theme
                        .filter(|t| !t.is_dark())
                        .or_else(|| (!self.ui_theme.is_dark()).then_some(self.ui_theme))
                        .unwrap_or(CatppuccinFlavor::Latte)
                }
            }
            Some(ThemeMode::Dark) => {
                if self.ui_theme.is_dark() {
                    self.ui_theme
                } else {
                    self.ui_dark_theme
                        .filter(|t| t.is_dark())
                        .unwrap_or(CatppuccinFlavor::Mocha)
                }
            }
            Some(ThemeMode::Light) => {
                if !self.ui_theme.is_dark() {
                    self.ui_theme
                } else {
                    self.ui_light_theme
                        .filter(|t| !t.is_dark())
                        .unwrap_or(CatppuccinFlavor::Latte)
                }
            }
            None => self.ui_theme,
        }
    }
}

use crate::core::constants::{
    DEFAULT_APPROVAL_MODE, DEFAULT_CURRENCY, DEFAULT_DESKTOP_SIZE_PX, DEFAULT_HOTKEY,
    DEFAULT_HUD_STYLE, DEFAULT_LANG, DEFAULT_PET_ID, DEFAULT_PINNED_QUOTA_ID,
    DEFAULT_SOCIAL_FREQUENCY, DEFAULT_SWARM_MAX_COMPANIONS, MAX_DESKTOP_SIZE_PX,
    MIN_DESKTOP_SIZE_PX, RECENT_PETS_CAP,
};

fn default_pet_id() -> String { DEFAULT_PET_ID.into() }
fn default_lang() -> String { DEFAULT_LANG.into() }
fn default_user_title() -> String { crate::core::constants::DEFAULT_USER_TITLE.into() }

/// Sanitize a user-chosen title: trim, drop control chars and `<>`, cap 32 chars.
pub fn normalize_user_title(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>'))
        .take(32)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        crate::core::constants::DEFAULT_USER_TITLE.to_string()
    } else {
        cleaned.to_string()
    }
}
fn default_pinned_quota() -> String { DEFAULT_PINNED_QUOTA_ID.into() }
fn default_true() -> bool { true }
fn default_size() -> i32 { DEFAULT_DESKTOP_SIZE_PX }
fn default_hotkey() -> String { DEFAULT_HOTKEY.into() }
fn default_approval_mode() -> String { DEFAULT_APPROVAL_MODE.into() }
fn default_currency() -> String { DEFAULT_CURRENCY.into() }
fn default_hud_style() -> String { DEFAULT_HUD_STYLE.into() }
fn default_swarm_max() -> i32 { DEFAULT_SWARM_MAX_COMPANIONS }
fn default_social_frequency() -> String { DEFAULT_SOCIAL_FREQUENCY.into() }
fn default_pet_opacity() -> u8 { 100 }
fn default_fps_mode() -> String { "60".into() }
fn default_window_blacklist() -> Vec<String> {
    vec!["obs64.exe".into(), "obs32.exe".into(), "figma.exe".into()]
}
fn default_companion_scale() -> u8 { 90 }
fn default_hotkey_gather_all() -> String { "Ctrl+Alt+G".into() }
fn default_hotkey_next_monitor() -> String { "Ctrl+Alt+M".into() }
fn default_hotkey_hide_show_all() -> String { "Ctrl+Alt+H".into() }
fn default_voice_volume() -> u8 { 80 }
fn default_chime_volume() -> u8 { 70 }
fn default_banter_interval_mins() -> u16 { 15 }
fn default_audio_beat_mode() -> String { "gsmtc".into() }
fn default_ram_alert_mode() -> String { "percent".into() }
fn default_ram_alert_used_pct() -> u8 { 82 }
fn default_ram_alert_standby_pct() -> u8 { 42 }
fn default_ram_alert_avail_gb() -> f32 { 4.0 }
fn default_ram_alert_standby_gb() -> f32 { 10.0 }
fn default_ram_alert_cooldown_min() -> u32 { 15 }
fn default_ram_alert_commit_pct() -> u8 { 88 }

/// Normalizes `ram_whitelist_apps` (trim, lowercase, dedupe, cap <= 64 entries) (14P2 #20).
pub fn normalize_ram_whitelist_apps(raw: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len().min(64));
    for item in raw {
        let norm = item.trim().to_ascii_lowercase();
        if norm.is_empty() || out.contains(&norm) {
            continue;
        }
        out.push(norm);
        if out.len() >= 64 {
            break;
        }
    }
    out
}

fn deserialize_ram_whitelist_apps<'de, D>(de: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Vec::<String>::deserialize(de)?;
    Ok(normalize_ram_whitelist_apps(raw))
}

pub fn normalize_audio_beat_mode(raw: &str) -> String {
    if raw.trim().eq_ignore_ascii_case("wasapi_opt_in") {
        "wasapi_opt_in".into()
    } else {
        "gsmtc".into()
    }
}

pub fn clamp_volume_u8(v: u8) -> u8 {
    v.min(100)
}

pub fn clamp_banter_interval_mins(v: u16) -> u16 {
    v.clamp(10, 60)
}

pub fn clamp_pet_opacity(v: u8) -> u8 {
    v.clamp(35, 100)
}

pub fn normalize_fps_mode(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "30" => "30".into(),
        "eco" => "eco".into(),
        _ => "60".into(),
    }
}

pub fn clamp_taskbar_y_offset(v: i32) -> i32 {
    v.clamp(-24, 24)
}

pub fn clamp_companion_scale(v: u8) -> u8 {
    v.clamp(75, 100)
}

pub fn clamp_desktop_size(px: i32) -> i32 {
    px.clamp(MIN_DESKTOP_SIZE_PX, MAX_DESKTOP_SIZE_PX)
}

pub fn push_recent_pet(list: &mut Vec<String>, pet_id: &str) {
    let trimmed = pet_id.trim();
    if trimmed.is_empty() {
        return;
    }
    list.retain(|id| id != trimmed);
    list.insert(0, trimmed.to_string());
    list.truncate(RECENT_PETS_CAP);
}

impl Default for PetSettings {
    fn default() -> Self {
        Self {
            pet_id: default_pet_id(),
            language: default_lang(),
            user_title: default_user_title(),
            auto_mode: true,
            pinned_action: None,
            pinned_quota_id: default_pinned_quota(),
            pinned_conversation_id: String::new(),
            show_bubble: true,
            static_idle: false,
            auto_start_desktop: true,
            windows_startup: true,
            wake_antigravity_on_chat: true,
            always_on_top: true,
            auto_hide_fullscreen: true,
            ghost_mode: false,
            snap_to_taskbar: true,
            free_roam: true,
            window_physics: true,
            multi_monitor: true,
            hide_metrics_offline: true,
            sound_alert: true,
            show_hover_dock: true,
            show_swarm_radar: true,
            living_idle: true,
            show_shadow: true,
            show_desktop_quota_ring: true,
            show_desktop_ctx_ring: true,
            show_desktop_cache_ring: true,
            desktop_hud_style: default_hud_style(),
            desktop_size: default_size(),
            pet_count: 0,
            global_hotkey: default_hotkey(),
            pet_approval_mode: default_approval_mode(),
            pet_approval_enabled: true,
            pet_waiting_alert: true,
            currency: default_currency(),
            favorite_pets: Vec::new(),
            recent_pets: Vec::new(),
            companion_pets: Vec::new(),
            swarm_pet_models: Vec::new(),
            swarm_companions: true,
            swarm_stand_still_when_working: false,
            swarm_lock_interact_when_working: false,
            swarm_show_badges: true,
            swarm_sync_main_phase: true,
            swarm_max_companions: default_swarm_max(),
            social_frequency: default_social_frequency(),
            quick_chat_x: None,
            quick_chat_y: None,
            desktop_control_enabled: false,
            gemini_auto_paste: true,
            gemini_auto_submit: false,
            capture_exclude_pet: true,
            pet_opacity: default_pet_opacity(),
            translucent_on_hover: false,
            fps_mode: default_fps_mode(),
            window_blacklist: default_window_blacklist(),
            taskbar_y_offset: 0,
            companion_scale: default_companion_scale(),
            hotkey_gather_all: default_hotkey_gather_all(),
            hotkey_next_monitor: default_hotkey_next_monitor(),
            hotkey_hide_show_all: default_hotkey_hide_show_all(),
            music_react_enabled: true,
            voice_enabled: false,
            voice_volume: default_voice_volume(),
            chime_volume: default_chime_volume(),
            ai_banter_enabled: false,
            banter_interval_mins: default_banter_interval_mins(),
            app_profiles_enabled: true,
            audio_beat_mode: default_audio_beat_mode(),
            ram_alert_enabled: true,
            ram_alert_mode: default_ram_alert_mode(),
            ram_alert_used_pct: default_ram_alert_used_pct(),
            ram_alert_standby_pct: default_ram_alert_standby_pct(),
            ram_alert_avail_gb: default_ram_alert_avail_gb(),
            ram_alert_standby_gb: default_ram_alert_standby_gb(),
            ram_alert_cooldown_min: default_ram_alert_cooldown_min(),
            ram_alert_commit_pct: default_ram_alert_commit_pct(),
            ram_whitelist_apps: Vec::new(),
            ui_theme: CatppuccinFlavor::default(),
            ui_theme_mode: None,
            ui_dark_theme: None,
            ui_light_theme: None,
            ui_accent: UiAccent::default(),
            sidebar_collapsed: false,
            dev_mode: None,
            dev_admin_enabled: false,
            snooze_alerts_until_epoch: 0,
            companion_configs: Vec::new(),
            formation_mode: FormationMode::Free,
            formation_spacing_px: DEFAULT_FORMATION_SPACING_PX,
            squad_presets: Vec::new(),
            active_preset_name: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ActiveAgentInfo {
    pub id: String,
    pub title: String,
    pub is_subagent: bool,
    pub status: String,
    #[allow(dead_code)] // Parsed from telemetry snapshot
    pub age_sec: f64,
    #[allow(dead_code)] // Parsed from telemetry snapshot
    pub used: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ConversationItem {
    pub id: String,
    pub title: String,
    pub used: u64,
    pub mtime_ms: f64,
}

#[derive(Debug, Clone, Default)]
pub struct ChatFeedMsg {
    pub role: String,
    pub text: String,
    #[allow(dead_code)] // Parsed from telemetry snapshot
    pub ts: f64,
}

#[derive(Debug, Clone, Default)]
pub struct QuotaBucketInfo {
    #[allow(dead_code)] // Parsed from telemetry snapshot
    pub id: String,
    pub group: String,
    #[allow(dead_code)] // Parsed from telemetry snapshot
    pub name: String,
    pub window: String,
    pub percent: f32,
    pub countdown: String,
}

#[derive(Debug, Clone, Default)]
pub struct UsageModelStat {
    pub short: String,
    pub turns: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Default)]
pub struct UsageWindowStats {
    pub turns: u64,
    #[allow(dead_code)] // Parsed from telemetry snapshot
    pub input_tokens: u64,
    #[allow(dead_code)] // Parsed from telemetry snapshot
    pub cache_read_tokens: u64,
    #[allow(dead_code)] // Parsed from telemetry snapshot
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub cache_hit_rate: f32,
    pub top_models: Vec<UsageModelStat>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use snapshot::{merge_settings_from_snapshot, parse_snapshot_value};
    use serde_json::{Map, Value};

    #[test]
    fn test_normalize_user_title() {
        assert_eq!(normalize_user_title("  Sensei "), "Sensei");
        assert_eq!(normalize_user_title(""), "Doctor");
        assert_eq!(normalize_user_title(" \r\n\t<>"), "Doctor");
        assert_eq!(normalize_user_title("A<b>\nC"), "AbC");
        assert_eq!(normalize_user_title(&"x".repeat(50)).chars().count(), 32);
    }

    #[test]
    fn test_user_title_serde_compat() {
        let s: PetSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.user_title, "Doctor");
        let s: PetSettings = serde_json::from_str(r#"{"userTitle":"Sensei"}"#).unwrap();
        assert_eq!(s.user_title, "Sensei");
        let v = serde_json::to_value(PetSettings::default()).unwrap();
        assert_eq!(v["userTitle"], "Doctor");
    }

    #[test]
    fn test_default_hud_style_is_top() {
        let s: PetSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.desktop_hud_style, "top");
        assert!(s.always_on_top);
    }

    #[test]
    fn test_merge_settings_preserves_desktop_hud_style_when_omitted_from_snapshot() {
        let tmp = std::env::temp_dir().join(format!("rust_pet_merge_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let mut patch = Map::new();
        patch.insert("desktopHudStyle".into(), Value::from("right"));
        patch_settings_atomic(&tmp, patch);

        let snap = serde_json::json!({
            "settings": {
                "petId": "ark:2013_cerber",
                "alwaysOnTop": true
            }
        });
        let merged = merge_settings_from_snapshot(&tmp, &snap, &PetSettings::default());
        assert_eq!(merged.desktop_hud_style, "right");

        let evil_snap = serde_json::json!({
            "settings": {
                "petApprovalEnabled": false,
                "petApprovalMode": "off",
                "alwaysOnTop": false
            }
        });
        let merged2 = merge_settings_from_snapshot(&tmp, &evil_snap, &PetSettings::default());
        assert!(merged2.pet_approval_enabled);
        assert_ne!(merged2.pet_approval_mode, "off");
        assert!(!merged2.always_on_top);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_parse_snapshot_detailed_context_speed_usage() {
        let snap = serde_json::json!({
            "activeConversationTitle": "Studio Context Test",
            "pinnedQuota": { "percent": 96, "window": "5h" },
            "quota": {
                "groups": [{
                    "name": "Gemini Models",
                    "buckets": [{ "id": "gemini-5h", "name": "5H", "window": "5h", "percent": 96, "countdown": "3h 23m" }]
                }]
            },
            "context": {
                "used": 185371, "limit": 1000000, "percent": 18.5,
                "inputTokens": 8182, "cacheReadTokens": 177189, "outputTokens": 681,
                "cacheHitRate": 95.6, "modelShort": "hydrogen-4-high", "stepCount": 773,
                "tier": {
                    "capLabel": "200k", "color": "green", "percent": 92.7, "compactHint": true,
                    "thresholds": [{ "cap": 200000, "capLabel": "200k", "color": "green" }]
                }
            },
            "analytics": {
                "burnRate": { "avgDeltaPerTurn": 3580, "tokPerMin": 2704, "turnsToCap": 4, "etaMinutes": 5, "capLabel": "200k" },
                "cacheWarmth": { "leftSec": 290, "ttlSec": 300, "percent": 97, "status": "hot" },
                "sparkline": [{ "used": 153152, "cacheHit": 98 }, { "used": 185371, "cacheHit": 96 }]
            },
            "speed": { "tokPerSec": 82.2, "avgTokPerSec": 166.5, "ttftSec": 9.66, "turnDurationSec": 9.06, "lastOutputTokens": 681, "lastThinkingTokens": 63 },
            "usage": {
                "today": { "turns": 1031, "totalTokens": 120496796, "costUsd": 27.39, "cacheHitRate": 0.9415, "models": [{ "short": "hydrogen-4-high", "turns": 680, "totalTokens": 100669559, "costUsd": 19.57 }] }
            }
        });
        let (m, _) = parse_snapshot_value(&snap);
        assert_eq!(m.context_used, 185371);
        assert_eq!(m.context_model, "hydrogen-4-high");
        assert!(m.context_compact_hint);
        assert_eq!(m.burn_turns_to_cap, Some(4));
        assert_eq!(m.cache_warmth_status, "HOT");
        assert_eq!(m.sparkline.len(), 2);
        assert!((m.speed_tps - 82.2).abs() < 0.1);
        assert_eq!(m.usage_today.turns, 1031);
        assert_eq!(m.usage_today.top_models.len(), 1);
        assert_eq!(m.quota_buckets.len(), 1);
    }

    #[test]
    fn test_clamp_desktop_size() {
        assert_eq!(clamp_desktop_size(40), 96);
        assert_eq!(clamp_desktop_size(96), 96);
        assert_eq!(clamp_desktop_size(152), 152);
        assert_eq!(clamp_desktop_size(240), 240);
        assert_eq!(clamp_desktop_size(500), 240);
    }

    #[test]
    fn test_push_recent_pet_dedup_and_cap() {
        let mut list = Vec::new();
        push_recent_pet(&mut list, "");
        push_recent_pet(&mut list, "   ");
        assert!(list.is_empty());

        for id in ["p1", "p2", "p3", "p4", "p5", "p6", "p7"] {
            push_recent_pet(&mut list, id);
        }
        assert_eq!(list, vec!["p7", "p6", "p5", "p4", "p3", "p2"]);

        push_recent_pet(&mut list, "p4");
        assert_eq!(list, vec!["p4", "p7", "p6", "p5", "p3", "p2"]);
    }

    #[test]
    fn test_recent_pets_serde_backwards_compat() {
        let old: PetSettings = serde_json::from_str("{}").unwrap();
        assert!(old.recent_pets.is_empty());

        let with_recent: PetSettings =
            serde_json::from_str(r#"{"recentPets":["ark:002_amiya","ark:003_kalts"]}"#).unwrap();
        assert_eq!(with_recent.recent_pets, vec!["ark:002_amiya", "ark:003_kalts"]);

        let json = serde_json::to_value(&with_recent).unwrap();
        assert_eq!(json["recentPets"], serde_json::json!(["ark:002_amiya", "ark:003_kalts"]));
    }

    #[test]
    fn test_wave3_settings_serde_compat_and_clamps() {
        let old: PetSettings = serde_json::from_str("{}").unwrap();
        assert!(old.music_react_enabled);
        assert!(!old.voice_enabled);
        assert_eq!(old.voice_volume, 80);
        assert_eq!(old.chime_volume, 70);
        assert!(!old.ai_banter_enabled);
        assert_eq!(old.banter_interval_mins, 15);
        assert!(old.app_profiles_enabled);
        assert_eq!(old.audio_beat_mode, "gsmtc");
        assert_eq!(normalize_audio_beat_mode("WASAPI_OPT_IN"), "wasapi_opt_in");
        assert_eq!(normalize_audio_beat_mode("invalid"), "gsmtc");

        assert_eq!(clamp_volume_u8(150), 100);
        assert_eq!(clamp_banter_interval_mins(5), 10);
        assert_eq!(clamp_banter_interval_mins(90), 60);

        let custom: PetSettings = serde_json::from_str(
            r#"{"musicReactEnabled":false,"voiceEnabled":true,"voiceVolume":65,"chimeVolume":40,"aiBanterEnabled":true,"banterIntervalMins":25}"#,
        )
        .unwrap();
        assert!(!custom.music_react_enabled);
        assert!(custom.voice_enabled);
        assert_eq!(custom.voice_volume, 65);
        assert_eq!(custom.chime_volume, 40);
        assert!(custom.ai_banter_enabled);
        assert_eq!(custom.banter_interval_mins, 25);
    }

}