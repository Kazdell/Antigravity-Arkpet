use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use crate::core::{read_json_value, write_json_atomic};
use crate::platform::gfx::wide_null;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use windows_sys::Win32::Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};
use windows_sys::Win32::UI::Shell::SHQueryUserNotificationState;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindowLongW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_STYLE, WS_CAPTION,
    WS_THICKFRAME,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PetSettings {
    #[serde(default = "default_pet_id")]
    pub pet_id: String,
    #[serde(default = "default_lang")]
    pub language: String,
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
    #[serde(default)]
    pub quick_chat_x: Option<i32>,
    #[serde(default)]
    pub quick_chat_y: Option<i32>,
}

fn default_pet_id() -> String { "ark:2013_cerber".into() }
fn default_lang() -> String { "vi".into() }
fn default_pinned_quota() -> String { "gemini-5h".into() }
fn default_true() -> bool { true }
fn default_size() -> i32 { 152 }
fn default_hotkey() -> String { "Alt+Space".into() }
fn default_approval_mode() -> String { "auto".into() }
fn default_currency() -> String { "USD".into() }
fn default_hud_style() -> String { "top".into() }
fn default_swarm_max() -> i32 { 3 }

impl Default for PetSettings {
    fn default() -> Self {
        Self {
            pet_id: default_pet_id(),
            language: default_lang(),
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
            companion_pets: Vec::new(),
            swarm_pet_models: Vec::new(),
            swarm_companions: true,
            swarm_stand_still_when_working: false,
            swarm_lock_interact_when_working: false,
            swarm_show_badges: true,
            swarm_sync_main_phase: true,
            swarm_max_companions: default_swarm_max(),
            quick_chat_x: None,
            quick_chat_y: None,
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct ActiveAgentInfo {
    pub id: String,
    pub title: String,
    pub is_subagent: bool,
    pub status: String,
    pub age_sec: f64,
    pub used: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct ConversationItem {
    pub id: String,
    pub title: String,
    pub used: u64,
    pub mtime_ms: f64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct ChatFeedMsg {
    pub role: String,
    pub text: String,
    pub ts: f64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct QuotaBucketInfo {
    pub id: String,
    pub group: String,
    pub name: String,
    pub window: String,
    pub percent: f32,
    pub countdown: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct UsageModelStat {
    pub short: String,
    pub turns: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct UsageWindowStats {
    pub turns: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub cache_hit_rate: f32,
    pub top_models: Vec<UsageModelStat>,
}

#[derive(Debug, Clone, Default)]
pub struct SnapshotMetrics {
    pub pet_id: String,
    pub pet_display_name: String,
    pub phase: String,
    pub source: String,
    pub ark_clip: String,
    pub action: String,
    pub bubble: String,
    pub quota_pct: Option<f32>,
    pub quota_label: String,
    pub quota_buckets: Vec<QuotaBucketInfo>,
    pub ctx_pct: Option<f32>,
    pub ctx_cap_label: String,
    pub ctx_color: String,
    pub cache_pct: Option<f32>,
    pub context_used: u64,
    pub context_limit: u64,
    pub context_total_pct: f32,
    pub context_input_tokens: u64,
    pub context_cache_read_tokens: u64,
    pub context_output_tokens: u64,
    pub context_model: String,
    pub context_step_count: u64,
    pub context_compact_hint: bool,
    pub context_thresholds: Vec<(String, u64, String)>,
    pub burn_avg_delta: u64,
    pub burn_tok_per_min: u64,
    pub burn_turns_to_cap: Option<u64>,
    pub burn_eta_min: Option<u64>,
    pub burn_cap_label: String,
    pub cache_warmth_pct: Option<f32>,
    pub cache_warmth_left_sec: u64,
    pub cache_warmth_ttl_sec: u64,
    pub cache_warmth_status: String,
    pub sparkline: Vec<(u64, f32)>,
    pub speed_tps: f32,
    pub speed_avg_tps: f32,
    pub speed_ttft_sec: f32,
    pub speed_turn_sec: f32,
    pub speed_last_out: u64,
    pub speed_last_thinking: u64,
    pub usage_session: UsageWindowStats,
    pub usage_today: UsageWindowStats,
    pub usage_week: UsageWindowStats,
    pub active_conv_title: String,
    pub active_swarms: Vec<(String, String, String)>, // (id, label, status)
    pub active_agents: Vec<ActiveAgentInfo>,
    pub recent_conversations: Vec<ConversationItem>,
    pub recent_messages: Vec<ChatFeedMsg>,
    pub cwd: String,
}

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

pub fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

pub fn parse_snapshot_merged(rt_dir: &Path, prev: &PetSettings) -> Option<(SnapshotMetrics, PetSettings)> {
    let path = rt_dir.join("snapshot.json");
    let txt = std::fs::read_to_string(&path).ok()?;
    let v: Value = serde_json::from_str(&txt).ok()?;
    Some(parse_snapshot_value_merged(rt_dir, &v, prev))
}

pub fn parse_snapshot_value_merged(rt_dir: &Path, v: &Value, prev: &PetSettings) -> (SnapshotMetrics, PetSettings) {
    let (m, _) = parse_snapshot_value(v);
    let merged = merge_settings_from_snapshot(rt_dir, v, prev);
    (m, merged)
}

const SNAPSHOT_ALLOWED_UI_KEYS: &[&str] = &[
    "petId",
    "language",
    "autoMode",
    "pinnedAction",
    "pinnedQuotaId",
    "pinnedConversationId",
    "showBubble",
    "staticIdle",
    "autoStartDesktop",
    "windowsStartup",
    "wakeAntigravityOnChat",
    "alwaysOnTop",
    "autoHideFullscreen",
    "ghostMode",
    "snapToTaskbar",
    "freeRoam",
    "windowPhysics",
    "multiMonitor",
    "hideMetricsOffline",
    "soundAlert",
    "showHoverDock",
    "showSwarmRadar",
    "livingIdle",
    "showShadow",
    "showDesktopQuotaRing",
    "showDesktopCtxRing",
    "showDesktopCacheRing",
    "desktopHudStyle",
    "desktopSize",
    "petCount",
    "globalHotkey",
    "petWaitingAlert",
    "currency",
    "favorites",
    "customDisplayNames",
];

pub fn merge_settings_from_snapshot(rt_dir: &Path, snap_val: &Value, prev: &PetSettings) -> PetSettings {
    let disk = load_settings(rt_dir);
    let mut merged: Map<String, Value> = serde_json::to_value(&disk)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_else(|| {
            serde_json::to_value(prev)
                .ok()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default()
        });
    if let Some(obj) = snap_val.get("settings").and_then(|s| s.as_object()) {
        for (k, val) in obj {
            if SNAPSHOT_ALLOWED_UI_KEYS.contains(&k.as_str()) {
                merged.insert(k.clone(), val.clone());
            }
        }
    }
    serde_json::from_value(Value::Object(merged)).unwrap_or(disk)
}

fn parse_snapshot_activity(v: &Value, m: &mut SnapshotMetrics) {
    if let Some(pet) = v.get("pet") {
        m.pet_id = pet.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
        m.pet_display_name = pet
            .get("displayName")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
    }
    if let Some(act) = v.get("activity") {
        m.phase = act.get("phase").and_then(|x| x.as_str()).unwrap_or("idle").to_ascii_lowercase();
        m.source = act.get("source").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
        m.ark_clip = act.get("arkClip").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
        m.action = act.get("action").and_then(|x| x.as_str()).unwrap_or("IDLE").to_string();
    }
    m.bubble = v.get("bubble").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
}

fn parse_snapshot_quota(v: &Value, m: &mut SnapshotMetrics) {
    if let Some(pq) = v.get("pinnedQuota") {
        if let Some(pct) = pq.get("percent").and_then(|x| x.as_f64()) {
            m.quota_pct = Some(pct as f32);
        } else if let Some(fr) = pq.get("fraction").and_then(|x| x.as_f64()) {
            m.quota_pct = Some((fr * 100.0) as f32);
        }
        let win = pq.get("window").and_then(|x| x.as_str()).unwrap_or("5H");
        m.quota_label = win.to_ascii_uppercase();
    }
    if let Some(groups) = v.pointer("/quota/groups").and_then(|x| x.as_array()) {
        for g in groups {
            let gname = g.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let Some(buckets) = g.get("buckets").and_then(|x| x.as_array()) else { continue };
            for b in buckets {
                let pct = b
                    .get("percent")
                    .and_then(|x| x.as_f64())
                    .or_else(|| b.get("fraction").and_then(|x| x.as_f64()).map(|f| f * 100.0))
                    .unwrap_or(0.0) as f32;
                m.quota_buckets.push(QuotaBucketInfo {
                    id: b.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    group: gname.clone(),
                    name: b.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    window: b.get("window").and_then(|x| x.as_str()).unwrap_or("").to_ascii_uppercase(),
                    percent: pct,
                    countdown: b.get("countdown").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                });
            }
        }
    }
}

fn parse_context_tier(ctx: &Value, m: &mut SnapshotMetrics) {
    let Some(tier) = ctx.get("tier") else {
        if let Some(p) = ctx.get("percent").and_then(|x| x.as_f64()) {
            m.ctx_pct = Some(p as f32);
            m.ctx_cap_label = "CTX".to_string();
            m.ctx_color = "green".to_string();
        }
        return;
    };
    if let Some(p) = tier.get("percent").and_then(|x| x.as_f64()) {
        m.ctx_pct = Some(p as f32);
    }
    m.ctx_cap_label = tier.get("capLabel").and_then(|x| x.as_str()).unwrap_or("512K").to_ascii_uppercase();
    m.ctx_color = tier.get("color").and_then(|x| x.as_str()).unwrap_or("green").to_ascii_lowercase();
    m.context_compact_hint = tier.get("compactHint").and_then(|x| x.as_bool()).unwrap_or(false);
    let Some(ths) = tier.get("thresholds").and_then(|x| x.as_array()) else {
        return;
    };
    for th in ths {
        let cap = th.get("cap").and_then(|x| x.as_u64()).unwrap_or(0);
        if cap > 0 {
            let lbl = th.get("capLabel").and_then(|x| x.as_str()).unwrap_or("").to_ascii_uppercase();
            let col = th.get("color").and_then(|x| x.as_str()).unwrap_or("green").to_ascii_lowercase();
            m.context_thresholds.push((lbl, cap, col));
        }
    }
}

fn parse_snapshot_context(v: &Value, m: &mut SnapshotMetrics) {
    let Some(ctx) = v.get("context") else { return; };
    m.context_used = ctx.get("used").and_then(|x| x.as_u64()).unwrap_or(0);
    m.context_limit = ctx.get("limit").and_then(|x| x.as_u64()).unwrap_or(0);
    m.context_total_pct = ctx.get("percent").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
    m.context_input_tokens = ctx.get("inputTokens").and_then(|x| x.as_u64()).unwrap_or(0);
    m.context_cache_read_tokens = ctx.get("cacheReadTokens").and_then(|x| x.as_u64()).unwrap_or(0);
    m.context_output_tokens = ctx.get("outputTokens").and_then(|x| x.as_u64()).unwrap_or(0);
    m.context_model = ctx
        .get("modelShort")
        .or_else(|| ctx.get("model"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    m.context_step_count = ctx.get("stepCount").and_then(|x| x.as_u64()).unwrap_or(0);

    parse_context_tier(ctx, m);
    if let Some(chr) = ctx.get("cacheHitRate").and_then(|x| x.as_f64()) {
        let pct = if chr <= 1.0 && chr > 0.0 { chr * 100.0 } else { chr };
        m.cache_pct = Some(pct as f32);
    }
}

fn parse_usage_window(node: Option<&Value>) -> UsageWindowStats {
    let Some(u) = node else {
        return UsageWindowStats::default();
    };
    let chr = u.get("cacheHitRate").and_then(|x| x.as_f64()).unwrap_or(0.0);
    let chr_pct = (if chr <= 1.0 && chr > 0.0 { chr * 100.0 } else { chr }) as f32;
    let mut top_models = Vec::new();
    if let Some(arr) = u.get("models").and_then(|x| x.as_array()) {
        for item in arr.iter().take(6) {
            top_models.push(UsageModelStat {
                short: item
                    .get("short")
                    .or_else(|| item.get("model"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("unknown")
                    .to_string(),
                turns: item.get("turns").and_then(|x| x.as_u64()).unwrap_or(0),
                total_tokens: item.get("totalTokens").and_then(|x| x.as_u64()).unwrap_or(0),
                cost_usd: item.get("costUsd").and_then(|x| x.as_f64()).unwrap_or(0.0),
            });
        }
    }
    UsageWindowStats {
        turns: u.get("turns").and_then(|x| x.as_u64()).unwrap_or(0),
        input_tokens: u.get("inputTokens").and_then(|x| x.as_u64()).unwrap_or(0),
        cache_read_tokens: u.get("cacheReadTokens").and_then(|x| x.as_u64()).unwrap_or(0),
        output_tokens: u.get("outputTokens").and_then(|x| x.as_u64()).unwrap_or(0),
        total_tokens: u.get("totalTokens").and_then(|x| x.as_u64()).unwrap_or(0),
        cost_usd: u.get("costUsd").and_then(|x| x.as_f64()).unwrap_or(0.0),
        cache_hit_rate: chr_pct,
        top_models,
    }
}

fn parse_snapshot_analytics_speed_usage(v: &Value, m: &mut SnapshotMetrics) {
    if let Some(br) = v.pointer("/analytics/burnRate") {
        m.burn_avg_delta = br.get("avgDeltaPerTurn").and_then(|x| x.as_u64()).unwrap_or(0);
        m.burn_tok_per_min = br.get("tokPerMin").and_then(|x| x.as_u64()).unwrap_or(0);
        m.burn_turns_to_cap = br.get("turnsToCap").and_then(|x| x.as_u64());
        m.burn_eta_min = br.get("etaMinutes").and_then(|x| x.as_u64());
        m.burn_cap_label = br.get("capLabel").and_then(|x| x.as_str()).unwrap_or("").to_ascii_uppercase();
    }
    if let Some(cw) = v.pointer("/analytics/cacheWarmth") {
        m.cache_warmth_pct = cw.get("percent").and_then(|x| x.as_f64()).map(|p| p as f32);
        m.cache_warmth_left_sec = cw.get("leftSec").and_then(|x| x.as_u64()).unwrap_or(0);
        m.cache_warmth_ttl_sec = cw.get("ttlSec").and_then(|x| x.as_u64()).unwrap_or(0);
        m.cache_warmth_status = cw.get("status").and_then(|x| x.as_str()).unwrap_or("").to_ascii_uppercase();
    }
    if let Some(sp) = v.pointer("/analytics/sparkline").and_then(|x| x.as_array()) {
        for pt in sp.iter().take(16) {
            let used = pt.get("used").and_then(|x| x.as_u64()).unwrap_or(0);
            let ch = pt.get("cacheHit").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
            m.sparkline.push((used, ch));
        }
    }
    if let Some(spd) = v.get("speed") {
        m.speed_tps = spd.get("tokPerSec").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
        m.speed_avg_tps = spd.get("avgTokPerSec").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
        m.speed_ttft_sec = spd.get("ttftSec").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
        m.speed_turn_sec = spd.get("turnDurationSec").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
        m.speed_last_out = spd.get("lastOutputTokens").and_then(|x| x.as_u64()).unwrap_or(0);
        m.speed_last_thinking = spd.get("lastThinkingTokens").and_then(|x| x.as_u64()).unwrap_or(0);
    }
    if let Some(usg) = v.get("usage") {
        m.usage_session = parse_usage_window(usg.get("session"));
        m.usage_today = parse_usage_window(usg.get("today"));
        m.usage_week = parse_usage_window(usg.get("week"));
    }
    m.active_conv_title = v
        .get("activeConversationTitle")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
}

fn parse_snapshot_swarms(v: &Value, m: &mut SnapshotMetrics) {
    let Some(swarms) = v.get("swarms").and_then(|x| x.as_array()) else { return; };
    for sw in swarms {
        let id = sw.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let lbl = sw.get("label").or_else(|| sw.get("name")).and_then(|x| x.as_str()).unwrap_or("Swarm").to_string();
        let st = sw.get("status").and_then(|x| x.as_str()).unwrap_or("working").to_ascii_lowercase();
        if !id.is_empty() && st != "killed" && st != "stopped" {
            m.active_swarms.push((id, lbl, st));
        }
    }
}

fn parse_snapshot_agents(v: &Value, m: &mut SnapshotMetrics) {
    let Some(agents) = v.get("activeAgents").and_then(|x| x.as_array()) else { return; };
    for ag in agents {
        let id = ag.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
        if id.is_empty() {
            continue;
        }
        m.active_agents.push(ActiveAgentInfo {
            id,
            title: ag.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            is_subagent: ag.get("isSubagent").and_then(|x| x.as_bool()).unwrap_or(false),
            status: ag.get("status").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase(),
            age_sec: ag.get("ageSec").and_then(|x| x.as_f64()).unwrap_or(0.0),
            used: ag.get("used").and_then(|x| x.as_u64()).unwrap_or(0),
        });
    }
}

fn parse_snapshot_conversations(v: &Value, m: &mut SnapshotMetrics) {
    let Some(convs) = v.get("recentConversations").and_then(|x| x.as_array()) else { return; };
    for c in convs.iter().take(12) {
        let id = c.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
        if id.is_empty() {
            continue;
        }
        m.recent_conversations.push(ConversationItem {
            id,
            title: c.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            used: c.get("used").and_then(|x| x.as_u64()).unwrap_or(0),
            mtime_ms: c.get("mtimeMs").and_then(|x| x.as_f64()).unwrap_or(0.0),
        });
    }
}

fn parse_snapshot_messages(v: &Value, m: &mut SnapshotMetrics) {
    let Some(msgs) = v.get("recentMessages").and_then(|x| x.as_array()) else { return; };
    for msg in msgs.iter().take(24) {
        let text = msg.get("text").and_then(|x| x.as_str()).unwrap_or("").to_string();
        if text.is_empty() {
            continue;
        }
        m.recent_messages.push(ChatFeedMsg {
            role: msg.get("role").and_then(|x| x.as_str()).unwrap_or("assistant").to_string(),
            text,
            ts: msg.get("ts").and_then(|x| x.as_f64()).unwrap_or(0.0),
        });
    }
}

pub fn parse_snapshot_value(v: &Value) -> (SnapshotMetrics, Option<PetSettings>) {
    let mut m = SnapshotMetrics::default();
    parse_snapshot_activity(v, &mut m);
    parse_snapshot_quota(v, &mut m);
    parse_snapshot_context(v, &mut m);
    parse_snapshot_analytics_speed_usage(v, &mut m);
    parse_snapshot_swarms(v, &mut m);
    parse_snapshot_agents(v, &mut m);
    parse_snapshot_conversations(v, &mut m);
    parse_snapshot_messages(v, &mut m);

    m.cwd = v.get("cwd").and_then(|x| x.as_str()).unwrap_or("").to_string();

    let settings = v
        .get("settings")
        .and_then(|s| serde_json::from_value::<PetSettings>(s.clone()).ok());

    (m, settings)
}

/// Checks if Antigravity.exe is currently running via Win32 Toolhelp snapshot (~0.5ms, zero shell spawn).
pub fn is_antigravity_running() -> bool {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return false;
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                let len = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
                let name = String::from_utf16_lossy(&pe.szExeFile[..len]).to_ascii_lowercase();
                if name == "antigravity.exe" {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}

fn process_exe_name_by_pid(target_pid: u32) -> String {
    if target_pid == 0 {
        return String::new();
    }
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return String::new();
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut out = String::new();
        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                if pe.th32ProcessID == target_pid {
                    let len = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
                    out = String::from_utf16_lossy(&pe.szExeFile[..len]).to_ascii_lowercase();
                    break;
                }
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        out
    }
}

unsafe fn is_ignored_window_class(fg: HWND) -> bool {
    let mut cls = [0u16; 128];
    let clen = GetClassNameW(fg, cls.as_mut_ptr(), 128);
    if clen <= 0 {
        return false;
    }
    let cname = String::from_utf16_lossy(&cls[..clen as usize]);
    matches!(
        cname.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TaskListThumbnailWnd"
            | "MultitaskingViewFrame"
            | "ForegroundStaging"
            | "Windows.UI.Core.CoreWindow"
    )
}

fn is_ignored_fullscreen_exe(pid: u32) -> bool {
    let exe = process_exe_name_by_pid(pid);
    matches!(
        exe.as_str(),
        "antigravity.exe"
            | "code.exe"
            | "explorer.exe"
            | "shellexperiencehost.exe"
            | "startmenuexperiencehost.exe"
            | "searchhost.exe"
            | "searchapp.exe"
            | "textinputhost.exe"
            | "lockapp.exe"
            | "wallpaper32.exe"
            | "wallpaper64.exe"
            | "lively.exe"
            | "rainmeter.exe"
            | "rust-pet.exe"
            | "msedgewebview2.exe"
            | "python.exe"
            | "pythonw.exe"
    )
}

unsafe fn window_covers_monitor(fg: HWND) -> bool {
    let mut rc: RECT = std::mem::zeroed();
    let hr = DwmGetWindowAttribute(
        fg,
        DWMWA_EXTENDED_FRAME_BOUNDS as u32,
        &mut rc as *mut _ as *mut _,
        std::mem::size_of::<RECT>() as u32,
    );
    if hr != 0 && GetWindowRect(fg, &mut rc) == 0 {
        return false;
    }
    let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
    if hmon.is_null() {
        return false;
    }
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(hmon, &mut mi) == 0 {
        return false;
    }
    let m = mi.rcMonitor;
    rc.left <= m.left && rc.top <= m.top && rc.right >= m.right && rc.bottom >= m.bottom
}

/// Detects true fullscreen video/games/presentations while NEVER hiding on
/// Antigravity, VS Code, Explorer desktop, or normal maximized windows
/// (including when Windows Auto-Hide Taskbar expands work area to full monitor).
pub fn is_fullscreen_app_active(self_hwnd: HWND) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null()
            || fg == self_hwnd
            || fg == GetDesktopWindow()
            || fg == GetShellWindow()
            || IsWindowVisible(fg) == 0
            || IsIconic(fg) != 0
        {
            return false;
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(fg, &mut pid);
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        if is_ignored_window_class(fg) || is_ignored_fullscreen_exe(pid) {
            return false;
        }

        // True exclusive D3D fullscreen game (3) or Windows Presentation Mode (4)
        let mut quns: i32 = 0;
        if SHQueryUserNotificationState(&mut quns) == 0 && (quns == 3 || quns == 4) {
            return true;
        }

        // Normal maximized desktop windows (Edge, Chrome, Discord, Terminal...) keep
        // WS_CAPTION or WS_THICKFRAME even with Taskbar Auto-Hide enabled; true fullscreen strips them.
        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        if (style & WS_CAPTION) == WS_CAPTION || (style & WS_THICKFRAME) != 0 {
            return false;
        }

        window_covers_monitor(fg)
    }
}

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const STARTUP_VALUE_NAME: &str = "AntigravityPetCompanion";

pub fn is_windows_startup_pointing_here() -> bool {
    unsafe {
        let sub = wide_null(RUN_SUBKEY);
        let val = wide_null(STARTUP_VALUE_NAME);
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }
        let mut buf = [0u16; 512];
        let mut sz = (buf.len() * 2) as u32;
        let rc = RegQueryValueExW(hkey, val.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut(), buf.as_mut_ptr() as *mut u8, &mut sz);
        RegCloseKey(hkey);
        if rc != 0 {
            return false;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        let s = String::from_utf16_lossy(&buf[..len]).to_ascii_lowercase();
        s.contains("rust-pet.exe")
    }
}

pub fn set_windows_startup(enabled: bool) {
    unsafe {
        let sub = wide_null(RUN_SUBKEY);
        let val = wide_null(STARTUP_VALUE_NAME);
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_WRITE, &mut hkey) != 0 {
            return;
        }
        if !enabled {
            RegDeleteValueW(hkey, val.as_ptr());
        } else if let Ok(exe) = std::env::current_exe() {
            let cmd = format!("\"{}\"", exe.display());
            let wcmd = wide_null(&cmd);
            RegSetValueExW(
                hkey,
                val.as_ptr(),
                0,
                REG_SZ,
                wcmd.as_ptr() as *const u8,
                (wcmd.len() * 2) as u32,
            );
        }
        RegCloseKey(hkey);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_hud_style_is_top() {
        let s: PetSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.desktop_hud_style, "top");
        assert!(s.always_on_top);
    }

    #[test]
    fn test_fullscreen_ignores_null_self_safely() {
        // Should never panic when called even if foreground is null/shell
        let _ = is_fullscreen_app_active(std::ptr::null_mut());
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
}
