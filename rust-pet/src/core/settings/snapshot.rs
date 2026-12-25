use std::path::Path;

use serde_json::{Map, Value};

use super::{
    load_settings, ActiveAgentInfo, ChatFeedMsg, ConversationItem, PetSettings, QuotaBucketInfo,
    UsageModelStat, UsageWindowStats,
};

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
    pub active_conv_id: String,
    pub is_conv_pinned: bool,
    pub active_swarms: Vec<(String, String, String)>, // (id, label, status)
    pub active_agents: Vec<ActiveAgentInfo>,
    pub recent_conversations: Vec<ConversationItem>,
    pub recent_messages: Vec<ChatFeedMsg>,
    pub cwd: String,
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
    "petOpacity",
    "translucentOnHover",
    "fpsMode",
    "windowBlacklist",
    "taskbarYOffset",
    "companionScale",
    "hotkeyGatherAll",
    "hotkeyNextMonitor",
    "hotkeyHideShowAll",
    "musicReactEnabled",
    "voiceEnabled",
    "voiceVolume",
    "chimeVolume",
    "aiBanterEnabled",
    "banterIntervalMins",
    "audioBeatMode",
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
    let mut st: PetSettings = serde_json::from_value(Value::Object(merged)).unwrap_or(disk);
    st.user_title = super::normalize_user_title(&st.user_title);
    st.pet_opacity = super::clamp_pet_opacity(st.pet_opacity);
    st.fps_mode = super::normalize_fps_mode(&st.fps_mode);
    st.taskbar_y_offset = super::clamp_taskbar_y_offset(st.taskbar_y_offset);
    st.companion_scale = super::clamp_companion_scale(st.companion_scale);
    st.voice_volume = super::clamp_volume_u8(st.voice_volume);
    st.chime_volume = super::clamp_volume_u8(st.chime_volume);
    st.banter_interval_mins = super::clamp_banter_interval_mins(st.banter_interval_mins);
    st.audio_beat_mode = super::normalize_audio_beat_mode(&st.audio_beat_mode);
    st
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
    m.active_conv_id = v
        .get("activeConversationId")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    m.is_conv_pinned = v.get("isConversationPinned").and_then(|x| x.as_bool()).unwrap_or(false);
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
