//! Native Antigravity telemetry: transcripts -> context / burn / usage / history, plus `agy usage` quota.
//!
//! Replaces the retired Node sidecar (`snapshot.json`) so the active session always follows the
//! newest user conversation (or the one the user pinned in Studio / Quick Chat).

pub mod dev_reactions;
pub mod pricing;
pub mod quota;
pub mod transcript;

#[allow(unused_imports)]
pub use dev_reactions::{DevReactionEvent, DevReactionKind, DevReactionState};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde::Deserialize;

/// P3-02: Typed hook-state.json payload replacing generic `serde_json::Value`.
#[derive(Debug, Clone, Default, Deserialize)]
struct HookState {
    #[serde(rename = "updatedAt", default)]
    updated_at: i64,
    #[serde(rename = "conversationId", default)]
    conversation_id: String,
    #[serde(rename = "modelName", default)]
    model_name: String,
    #[serde(default)]
    cwd: String,
    #[serde(rename = "lastLatencyMs", default)]
    last_latency_ms: Option<f64>,
}

use super::settings::{
    ActiveAgentInfo, ConversationItem, PetSettings, QuotaBucketInfo, SnapshotMetrics, UsageModelStat,
    UsageWindowStats,
};
use pricing::{compute_context_tier, effective_context_limit, PricingCatalog};
use quota::{format_countdown, QuotaSnapshot};
use transcript::{ParsedResponse, ParsedTranscript, TranscriptCache};

const MAX_SCAN_AGE_MS: i64 = 10 * 24 * 3600 * 1000;
const WEEK_MS: i64 = 7 * 24 * 3600 * 1000;
const HOOK_FRESH_MS: i64 = 120_000;
const AGENT_FRESH_MS: i64 = 120_000;
const CACHE_TTL_SEC: i64 = 300;
const REFRESH_EVERY: Duration = Duration::from_millis(2500);
const REFRESH_IDLE_EVERY: Duration = Duration::from_millis(5000);
const REFRESH_OCCLUDED_EVERY: Duration = Duration::from_millis(10_000);
const QUOTA_EVERY: Duration = Duration::from_secs(60);
const QUOTA_RETRY: Duration = Duration::from_secs(15);

pub(super) fn telemetry_refresh_interval(
    pet_idle: bool,
    studio_open: bool,
    window_occluded: bool,
    hook_fresh: bool,
) -> Duration {
    if window_occluded && !studio_open {
        REFRESH_OCCLUDED_EVERY
    } else if pet_idle && !studio_open && !hook_fresh {
        REFRESH_IDLE_EVERY
    } else {
        REFRESH_EVERY
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TelemetryPrefs {
    pub pinned_conv_id: String,
    pub pinned_quota_id: String,
    pub lang: String,
}

impl TelemetryPrefs {
    pub fn from_settings(s: &PetSettings) -> Self {
        Self {
            pinned_conv_id: s.pinned_conversation_id.clone(),
            pinned_quota_id: s.pinned_quota_id.clone(),
            lang: s.language.clone(),
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub(super) fn local_day_start_from_sample(utc_now_ms: i64, local_equiv_ms: i64) -> i64 {
    let tz_off_min = ((local_equiv_ms - utc_now_ms) as f64 / 60_000.0).round() as i64;
    let tz_off_ms = tz_off_min * 60_000;
    let local_ms = utc_now_ms + tz_off_ms;
    let local_midnight = local_ms.div_euclid(86_400_000) * 86_400_000;
    local_midnight - tz_off_ms
}

/// Start of the local calendar day (ms since epoch).
fn local_day_start_ms(now: i64) -> i64 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    let days = transcript::days_from_civil(st.wYear as i64, st.wMonth as i64, st.wDay as i64);
    let local_equiv_ms = ((days * 86_400 + st.wHour as i64 * 3600 + st.wMinute as i64 * 60 + st.wSecond as i64) * 1000)
        + st.wMilliseconds as i64;
    local_day_start_from_sample(now, local_equiv_ms)
}

fn default_brain_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_default();
    PathBuf::from(home).join(".gemini").join("antigravity").join("brain")
}

#[derive(Default)]
struct UsageAcc {
    turns: u64,
    input: u64,
    cache: u64,
    output: u64,
    cost: f64,
    by_model: HashMap<String, (u64, u64, f64)>,
}

impl UsageAcc {
    fn add(&mut self, cat: &PricingCatalog, r: &ParsedResponse) {
        let cost = cat.cost_usd(&r.model, r.input, r.cache_read, r.output);
        self.turns += 1;
        self.input += r.input;
        self.cache += r.cache_read;
        self.output += r.output;
        self.cost += cost;
        let e = self.by_model.entry(cat.model_info(&r.model).short).or_default();
        e.0 += 1;
        e.1 += r.input + r.cache_read + r.output;
        e.2 += cost;
    }

    fn finish(self) -> UsageWindowStats {
        let prompt = self.input + self.cache;
        let mut models: Vec<UsageModelStat> = self
            .by_model
            .into_iter()
            .map(|(short, (turns, total_tokens, cost_usd))| UsageModelStat { short, turns, total_tokens, cost_usd })
            .collect();
        models.sort_by(|a, b| {
            b.cost_usd
                .partial_cmp(&a.cost_usd)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(b.total_tokens.cmp(&a.total_tokens))
        });
        models.truncate(6);
        UsageWindowStats {
            turns: self.turns,
            input_tokens: self.input,
            cache_read_tokens: self.cache,
            output_tokens: self.output,
            total_tokens: self.input + self.cache + self.output,
            cost_usd: self.cost,
            cache_hit_rate: if prompt > 0 { self.cache as f32 / prompt as f32 * 100.0 } else { 0.0 },
            top_models: models,
        }
    }
}

pub struct TelemetryCollector {
    brain_dir: PathBuf,
    rt_dir: PathBuf,
    pricing: PricingCatalog,
    cache: TranscriptCache,
    /// P3-01: Cached `brain_dir` mtime + discovered `(conv_id, transcript_path, last_mtime)`.
    brain_dir_mtime: Option<i64>,
    cached_dirs: Vec<(String, PathBuf, i64)>,
    /// P3-02: Cached `hook-state.json` keyed by `(mtime_ms, len)`.
    hook_cache: Option<(i64, u64, HookState)>,
    last_hook_fresh: bool,
}

impl TelemetryCollector {
    pub fn new(app_root: &Path, rt_dir: &Path) -> Self {
        Self::with_brain_dir(app_root, rt_dir, default_brain_dir())
    }

    pub fn with_brain_dir(app_root: &Path, rt_dir: &Path, brain_dir: PathBuf) -> Self {
        Self {
            brain_dir,
            rt_dir: rt_dir.to_path_buf(),
            pricing: PricingCatalog::load(app_root),
            cache: TranscriptCache::default(),
            brain_dir_mtime: None,
            cached_dirs: Vec::new(),
            hook_cache: None,
            last_hook_fresh: false,
        }
    }

    fn refresh_brain_dir_entries(&mut self) {
        let dir_mtime = std::fs::metadata(&self.brain_dir)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);
        if dir_mtime.is_some() && dir_mtime == self.brain_dir_mtime {
            return;
        }
        self.brain_dir_mtime = dir_mtime;
        self.cached_dirs.clear();
        let Ok(rd) = std::fs::read_dir(&self.brain_dir) else { return };
        for ent in rd.flatten() {
            let Ok(name) = ent.file_name().into_string() else { continue };
            let path = ent.path().join(".system_generated").join("logs").join("transcript.jsonl");
            self.cached_dirs.push((name, path, i64::MAX));
        }
    }

    fn scan(&mut self, pinned: &str, now: i64) -> Vec<Arc<ParsedTranscript>> {
        self.refresh_brain_dir_entries();
        let mut out = Vec::with_capacity(self.cached_dirs.len().min(32));
        for (name, path, last_mtime) in &mut self.cached_dirs {
            // Skip known-stale dirs unless pinned (P3-01).
            if *last_mtime != i64::MAX && now - *last_mtime > MAX_SCAN_AGE_MS && name != pinned {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&*path) else {
                *last_mtime = 0;
                continue;
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            *last_mtime = mtime;
            if now - mtime > MAX_SCAN_AGE_MS && name != pinned {
                continue;
            }
            if let Some(p) = self.cache.load_arc(name, path) {
                out.push(p);
            }
        }
        out
    }

    fn read_fresh_hook(&mut self, now: i64) -> Option<HookState> {
        let path = self.rt_dir.join("hook-state.json");
        let meta = std::fs::metadata(&path).ok()?;
        let len = meta.len();
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        if let Some((cm, cl, ref cached)) = self.hook_cache {
            if cm == mtime && cl == len {
                return (now - cached.updated_at <= HOOK_FRESH_MS).then(|| cached.clone());
            }
        }
        let raw = std::fs::read_to_string(&path).ok()?;
        let state: HookState = serde_json::from_str(&raw).ok()?;
        let fresh = now - state.updated_at <= HOOK_FRESH_MS;
        self.hook_cache = Some((mtime, len, state.clone()));
        fresh.then_some(state)
    }

    /// Returns `(metrics, clear_stale_pin)`.
    pub fn collect(
        &mut self,
        prefs: &TelemetryPrefs,
        now: i64,
        day_start: i64,
        quota: Option<&QuotaSnapshot>,
    ) -> (SnapshotMetrics, bool) {
        let all = self.scan(&prefs.pinned_conv_id, now);
        let mut user_convs: Vec<&ParsedTranscript> =
            all.iter().map(|p| p.as_ref()).filter(|p| p.is_user_conv).collect();
        if user_convs.iter().any(|p| p.has_req_tag) {
            user_convs.retain(|p| p.has_req_tag || !p.title.starts_with("TASK:"));
        }
        user_convs.sort_by_key(|a| std::cmp::Reverse(a.last_activity_ms));
        let hook = self.read_fresh_hook(now);
        self.last_hook_fresh = hook.is_some();

        let mut clear_stale_pin = false;
        let mut is_pinned = false;
        let mut active: Option<&ParsedTranscript> = None;
        if !prefs.pinned_conv_id.is_empty() {
            if let Some(p) = all.iter().find(|p| p.conv_id == prefs.pinned_conv_id) {
                active = Some(p.as_ref());
                is_pinned = true;
            } else {
                let tr = self.brain_dir.join(&prefs.pinned_conv_id).join(".system_generated").join("logs").join("transcript.jsonl");
                clear_stale_pin = !tr.exists();
            }
        }
        if active.is_none() {
            let hook_id = hook.as_ref().map(|h| h.conversation_id.as_str()).unwrap_or("");
            active = user_convs
                .iter()
                .find(|p| !hook_id.is_empty() && p.conv_id == hook_id)
                .copied()
                .or_else(|| user_convs.first().copied());
        }

        let mut m = SnapshotMetrics::default();
        self.fill_history(&mut m, &all, &user_convs, active, is_pinned, now);
        self.fill_usage(&mut m, &all, active, now, day_start);
        if let Some(a) = active {
            self.fill_context(&mut m, a, hook.as_ref(), now);
        }
        if let Some(h) = &hook {
            m.cwd = h.cwd.clone();
        }
        if let Some(q) = quota {
            fill_quota(&mut m, q, prefs, now);
        }
        (m, clear_stale_pin)
    }

    fn fill_history(
        &self,
        m: &mut SnapshotMetrics,
        all: &[Arc<ParsedTranscript>],
        user_convs: &[&ParsedTranscript],
        active: Option<&ParsedTranscript>,
        is_pinned: bool,
        now: i64,
    ) {
        m.is_conv_pinned = is_pinned;
        if let Some(a) = active {
            m.active_conv_id = a.conv_id.clone();
            m.active_conv_title = a.title.clone();
            m.recent_messages = a.recent_messages.clone();
        }
        for p in user_convs.iter().take(10) {
            m.recent_conversations.push(ConversationItem {
                id: p.conv_id.clone(),
                title: p.title.clone(),
                used: p.used_tokens(),
                mtime_ms: p.last_activity_ms as f64,
            });
        }
        let active_id = active.map(|a| a.conv_id.as_str()).unwrap_or("");
        let mut others: Vec<&ParsedTranscript> = all
            .iter()
            .map(|p| p.as_ref())
            .filter(|p| p.conv_id != active_id && now - p.mtime_ms <= AGENT_FRESH_MS)
            .collect();
        others.sort_by_key(|a| std::cmp::Reverse(a.mtime_ms));
        for p in others.into_iter().take(6) {
            let age = ((now - p.mtime_ms).max(0) / 1000) as f64;
            m.active_agents.push(ActiveAgentInfo {
                id: p.conv_id.clone(),
                title: p.title.clone(),
                is_subagent: !p.is_user_conv,
                status: if age <= 18.0 { "running" } else { "done" }.to_string(),
                age_sec: age,
                used: p.used_tokens(),
            });
        }
    }

    fn fill_usage(&self, m: &mut SnapshotMetrics, all: &[Arc<ParsedTranscript>], active: Option<&ParsedTranscript>, now: i64, day_start: i64) {
        let (mut today, mut week, mut session) = (UsageAcc::default(), UsageAcc::default(), UsageAcc::default());
        let week_cutoff = now - WEEK_MS;
        for p in all {
            if p.mtime_ms < week_cutoff {
                continue;
            }
            for r in p.responses.iter().chain(p.checkpoint_usage.iter()) {
                if r.ts_ms >= week_cutoff {
                    week.add(&self.pricing, r);
                    if r.ts_ms >= day_start {
                        today.add(&self.pricing, r);
                    }
                }
            }
        }
        if let Some(a) = active {
            for r in a.responses.iter().chain(a.checkpoint_usage.iter()) {
                session.add(&self.pricing, r);
            }
        }
        m.usage_session = session.finish();
        m.usage_today = today.finish();
        m.usage_week = week.finish();
    }

    fn fill_context(&self, m: &mut SnapshotMetrics, a: &ParsedTranscript, hook: Option<&HookState>, now: i64) {
        let last = a.last_resp();
        let hook_matches = hook.is_some_and(|h| h.conversation_id == a.conv_id);
        let model_name = last
            .map(|r| r.model.clone())
            .or_else(|| {
                hook.filter(|h| hook_matches && !h.model_name.is_empty())
                    .map(|h| h.model_name.clone())
            })
            .unwrap_or_else(|| "unknown".into());
        let info = self.pricing.model_info(&model_name);
        let used = a.used_tokens();
        let context_limit = effective_context_limit(used, info.context_limit);
        let tier = compute_context_tier(used, context_limit);
        m.context_used = used;
        m.context_limit = context_limit;
        m.context_total_pct = (used as f64 / context_limit.max(1) as f64 * 100.0).min(100.0) as f32;
        m.context_model = info.short.clone();
        m.context_step_count = a.step_count;
        let post_cp_last = last.filter(|r| a.last_checkpoint_idx.is_none_or(|cp| r.line_idx > cp));
        if let Some(r) = post_cp_last {
            m.context_input_tokens = r.input;
            m.context_cache_read_tokens = r.cache_read;
            m.context_output_tokens = r.output;
            let prompt = r.input + r.cache_read;
            if prompt > 0 {
                m.cache_pct = Some(((r.cache_read as f64 / prompt as f64) * 1000.0).round() as f32 / 10.0);
            }
        }
        m.ctx_pct = Some(tier.percent);
        m.ctx_cap_label = tier.cap_label.clone();
        m.ctx_color = tier.color.to_string();
        m.context_compact_hint = tier.compact_hint;
        m.context_thresholds = tier.thresholds.clone();

        let recent: Vec<&ParsedResponse> = {
            let post = a.post_checkpoint();
            post[post.len().saturating_sub(10)..].iter().collect()
        };
        m.sparkline = recent
            .iter()
            .map(|r| {
                let u = r.input + r.cache_read;
                (u, if u > 0 { (r.cache_read as f32 / u as f32 * 100.0).round() } else { 0.0 })
            })
            .collect();
        m.burn_cap_label = tier.cap_label.clone();
        if recent.len() >= 2 {
            let u = |r: &ParsedResponse| (r.input + r.cache_read) as i64;
            let deltas: Vec<i64> = recent.windows(2).map(|w| u(w[1]) - u(w[0])).filter(|d| *d > 0 && *d < 250_000).collect();
            let remaining = tier.cap.saturating_sub(used);
            if !deltas.is_empty() {
                m.burn_avg_delta = (deltas.iter().sum::<i64>() / deltas.len() as i64) as u64;
                if m.burn_avg_delta > 200 {
                    m.burn_turns_to_cap = Some((remaining / m.burn_avg_delta).max(1));
                }
            }
            let span_min = (recent[recent.len() - 1].ts_ms - recent[0].ts_ms) as f64 / 60_000.0;
            let total = u(recent[recent.len() - 1]) - u(recent[0]);
            if span_min >= 0.5 && total > 1000 {
                m.burn_tok_per_min = (total as f64 / span_min).round() as u64;
                if m.burn_tok_per_min > 100 {
                    m.burn_eta_min = Some((remaining / m.burn_tok_per_min).clamp(1, 999));
                }
            }
        }
        if let Some(r) = last {
            let idle = ((now - r.ts_ms) / 1000).max(0);
            let left = (CACHE_TTL_SEC - idle).max(0);
            m.cache_warmth_pct = Some(((left as f64 / CACHE_TTL_SEC as f64) * 100.0).round().min(100.0) as f32);
            m.cache_warmth_left_sec = left as u64;
            m.cache_warmth_ttl_sec = CACHE_TTL_SEC as u64;
            m.cache_warmth_status = if left >= 240 { "HOT" } else if left >= 60 { "COOLING" } else { "COLD" }.to_string();
            m.speed_last_out = r.output;
            m.speed_last_thinking = r.est_thinking;
            m.speed_turn_sec = r.duration_sec.unwrap_or(0.0) as f32;
            if let Some(d) = r.duration_sec.filter(|d| *d > 0.0) {
                m.speed_tps = (r.output as f64 / d) as f32;
            }
        }
        let (out_sum, dur_sum) = recent
            .iter()
            .filter_map(|r| r.duration_sec.map(|d| (r.output as f64, d)))
            .fold((0.0, 0.0), |(o, d), (ro, rd)| (o + ro, d + rd));
        if dur_sum > 0.0 {
            m.speed_avg_tps = (out_sum / dur_sum) as f32;
            if m.speed_tps == 0.0 {
                m.speed_tps = m.speed_avg_tps;
            }
        }
        if let Some(h) = hook.filter(|_| hook_matches) {
            if let Some(ms) = h.last_latency_ms.filter(|v| *v > 50.0) {
                m.speed_ttft_sec = (ms / 1000.0) as f32;
            }
        }
    }
}

fn fill_quota(m: &mut SnapshotMetrics, q: &QuotaSnapshot, prefs: &TelemetryPrefs, now: i64) {
    for b in &q.buckets {
        m.quota_buckets.push(QuotaBucketInfo {
            id: b.id.clone(),
            group: b.group.clone(),
            name: b.name.clone(),
            window: b.window.clone(),
            percent: b.percent,
            countdown: format_countdown(b.reset_ms, now, &prefs.lang),
        });
    }
    let want = if prefs.pinned_quota_id.is_empty() { "gemini-5h" } else { prefs.pinned_quota_id.as_str() };
    let pinned = [want, "gemini-5h", "gemini-weekly"]
        .iter()
        .find_map(|id| q.buckets.iter().find(|b| b.id == *id))
        .or_else(|| q.buckets.first());
    if let Some(b) = pinned {
        m.quota_pct = Some(b.percent);
        m.quota_label = b.window.clone();
    }
}

/// Fast synchronous scan (no `agy usage` call) for startup and `--dump-studio-tabs`.
pub fn collect_initial_metrics(app_root: &Path, rt_dir: &Path, settings: &PetSettings) -> (SnapshotMetrics, bool) {
    let now = now_ms();
    TelemetryCollector::new(app_root, rt_dir).collect(&TelemetryPrefs::from_settings(settings), now, local_day_start_ms(now), None)
}

struct Shared {
    prefs: Mutex<(TelemetryPrefs, bool)>,
    cv: Condvar,
    stop: AtomicBool,
    paused: AtomicBool,
    quota: Mutex<Option<QuotaSnapshot>>,
}

pub struct TelemetryHandle {
    shared: Arc<Shared>,
}

impl TelemetryHandle {
    pub fn spawn(
        app_root: PathBuf,
        rt_dir: PathBuf,
        prefs: TelemetryPrefs,
        tx: Sender<(SnapshotMetrics, bool)>,
    ) -> Self {
        let shared = Arc::new(Shared {
            prefs: Mutex::new((prefs, true)),
            cv: Condvar::new(),
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            quota: Mutex::new(None),
        });
        let sq = Arc::clone(&shared);
        std::thread::spawn(move || {
            while !sq.stop.load(Ordering::Relaxed) {
                if sq.paused.load(Ordering::Relaxed) {
                    let guard = sq.prefs.lock().unwrap_or_else(|e| e.into_inner());
                    if sq.paused.load(Ordering::Relaxed) && !sq.stop.load(Ordering::Relaxed) {
                        let _ = sq.cv.wait_timeout(guard, Duration::from_secs(30));
                    }
                    continue;
                }
                let wait = match quota::fetch_quota_interruptible(&sq.stop) {
                    Some(q) => {
                        *sq.quota.lock().unwrap_or_else(|e| e.into_inner()) = Some(q);
                        sq.prefs.lock().unwrap_or_else(|e| e.into_inner()).1 = true;
                        sq.cv.notify_all();
                        QUOTA_EVERY
                    }
                    None => QUOTA_RETRY,
                };
                let mut slept = Duration::ZERO;
                while slept < wait && !sq.stop.load(Ordering::Relaxed) && !sq.paused.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(250));
                    slept += Duration::from_millis(250);
                }
            }
        });
        let sc = Arc::clone(&shared);
        std::thread::spawn(move || {
            let mut collector = TelemetryCollector::new(&app_root, &rt_dir);
            loop {
                if sc.stop.load(Ordering::Relaxed) {
                    break;
                }
                while sc.paused.load(Ordering::Relaxed) && !sc.stop.load(Ordering::Relaxed) {
                    let guard = sc.prefs.lock().unwrap_or_else(|e| e.into_inner());
                    if sc.paused.load(Ordering::Relaxed) && !sc.stop.load(Ordering::Relaxed) {
                        let _ = sc.cv.wait_timeout(guard, Duration::from_secs(30));
                    }
                }
                if sc.stop.load(Ordering::Relaxed) {
                    break;
                }
                let prefs = {
                    let mut g = sc.prefs.lock().unwrap_or_else(|e| e.into_inner());
                    g.1 = false;
                    g.0.clone()
                };
                let quota = sc.quota.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let now = now_ms();
                let out = collector.collect(&prefs, now, local_day_start_ms(now), quota.as_ref());
                let hook_fresh = collector.last_hook_fresh;
                if tx.send(out).is_err() {
                    break;
                }
                let act = crate::platform::sys::activity::app_activity().snapshot();
                let wait_dur = telemetry_refresh_interval(
                    act.pet_idle,
                    act.studio_open,
                    act.window_occluded,
                    hook_fresh,
                );
                let guard = sc.prefs.lock().unwrap_or_else(|e| e.into_inner());
                if !guard.1 && !sc.stop.load(Ordering::Relaxed) {
                    let _ = sc.cv.wait_timeout(guard, wait_dur);
                }
            }
        });
        Self { shared }
    }

    /// Updates preferences and wakes the collector for an immediate refresh.
    pub fn update_prefs(&self, prefs: TelemetryPrefs) {
        let mut g = self.shared.prefs.lock().unwrap_or_else(|e| e.into_inner());
        g.0 = prefs;
        g.1 = true;
        drop(g);
        self.shared.cv.notify_all();
    }

    /// Pauses or resumes background telemetry collection and quota polling.
    pub fn set_paused(&self, paused: bool) {
        let prev = self.shared.paused.swap(paused, Ordering::AcqRel);
        if prev && !paused {
            self.shared.prefs.lock().unwrap_or_else(|e| e.into_inner()).1 = true;
            self.shared.cv.notify_all();
        }
    }
}

impl Drop for TelemetryHandle {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.cv.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_conv(brain: &Path, id: &str, lines: &[&str]) {
        let dir = brain.join(id).join(".system_generated").join("logs");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("transcript.jsonl"), lines.join("\n")).unwrap();
    }

    fn user(ts: &str, msg: &str) -> String {
        format!("{{\"type\":\"USER_INPUT\",\"created_at\":\"{ts}\",\"content\":\"<USER_REQUEST>{msg}</USER_REQUEST>\"}}")
    }

    fn resp(ts: &str, input: u64, cache: u64) -> String {
        format!("{{\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"{ts}\",\"model\":\"gemini-4-hydrogen-high\",\"input_tokens\":{input},\"cache_read_tokens\":{cache},\"output_tokens\":10}}")
    }

    #[test]
    fn test_active_follows_newest_and_pin_fallback() {
        let root = std::env::temp_dir().join(format!("rust_pet_telem_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let brain = root.join("brain");
        let (u1, r1) = (user("2026-12-18T01:00:00Z", "old chat"), resp("2026-12-18T01:00:10Z", 10, 100));
        let (u2, r2) = (user("2026-12-18T05:00:00Z", "new chat"), resp("2026-12-18T05:00:10Z", 20, 200));
        write_conv(&brain, "conv-old", &[&u1, &r1]);
        write_conv(&brain, "conv-new", &[&u2, &r2]);
        write_conv(
            &brain,
            "conv-sub",
            &["{\"type\":\"SYSTEM_MESSAGE\",\"content\":\"x\"}", &resp("2026-12-18T06:00:00Z", 1, 1)],
        );
        let now = transcript::parse_iso8601_ms("2026-12-18T06:00:30Z").unwrap();
        let mut c = TelemetryCollector::with_brain_dir(&root, &root, brain.clone());

        let auto = TelemetryPrefs::default();
        let (m, clear) = c.collect(&auto, now, now - 3_600_000, None);
        assert!(!clear && !m.is_conv_pinned);
        assert_eq!(m.active_conv_id, "conv-new");
        assert_eq!(m.recent_conversations.len(), 2, "subagent excluded");
        assert_eq!(m.recent_conversations[0].id, "conv-new");
        assert_eq!(m.context_used, 220);

        let pin = TelemetryPrefs { pinned_conv_id: "conv-old".into(), ..Default::default() };
        let (m, _) = c.collect(&pin, now, now - 3_600_000, None);
        assert!(m.is_conv_pinned);
        assert_eq!(m.active_conv_id, "conv-old");

        let stale = TelemetryPrefs { pinned_conv_id: "missing".into(), ..Default::default() };
        let (m, clear) = c.collect(&stale, now, now - 3_600_000, None);
        assert!(clear && !m.is_conv_pinned);
        assert_eq!(m.active_conv_id, "conv-new");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_claude_1m_tiers_and_checkpoint_reset() {
        let root = std::env::temp_dir().join(format!("rust_pet_telem_cl_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let brain = root.join("brain");
        let u = user("2026-12-18T01:00:00Z", "hi");
        let r = "{\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-18T01:00:10Z\",\"model\":\"claude-sonnet-5-5-medium\",\"input_tokens\":4190,\"cache_read_tokens\":396018,\"output_tokens\":608}";
        write_conv(&brain, "conv-cl", &[&u, r]);
        let now = transcript::parse_iso8601_ms("2026-12-18T01:01:00Z").unwrap();
        let mut c = TelemetryCollector::with_brain_dir(&root, &root, brain.clone());
        let (m, _) = c.collect(&TelemetryPrefs::default(), now, now - 3_600_000, None);
        assert_eq!(m.context_limit, 1_000_000);
        assert_eq!(m.ctx_cap_label, "512K");
        assert_eq!(m.ctx_color, "yellow");
        let labels: Vec<&str> = m.context_thresholds.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(labels, ["200K", "512K", "1M"]);

        let cp = "{\"type\":\"CHECKPOINT\",\"created_at\":\"2026-12-18T01:00:20Z\",\"input_tokens\":1,\"cache_read_tokens\":0,\"output_tokens\":1}";
        write_conv(&brain, "conv-cl", &[&u, r, cp]);
        let mut c2 = TelemetryCollector::with_brain_dir(&root, &root, brain.clone());
        let (m, _) = c2.collect(&TelemetryPrefs::default(), now, now - 3_600_000, None);
        assert_eq!((m.context_used, m.context_input_tokens, m.context_cache_read_tokens), (0, 0, 0));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_local_day_start_midnight_straddle() {
        let utc_now_ms = transcript::parse_iso8601_ms("2026-12-18T16:59:59.999Z").unwrap();
        let local_equiv_ms = transcript::parse_iso8601_ms("2026-12-19T00:00:00.001Z").unwrap();
        let expected_start = transcript::parse_iso8601_ms("2026-12-17T17:00:00.000Z").unwrap();
        assert_eq!(local_day_start_from_sample(utc_now_ms, local_equiv_ms), expected_start);
    }

    #[test]
    fn test_telemetry_refresh_interval_backoff() {
        assert_eq!(telemetry_refresh_interval(false, false, false, false), REFRESH_EVERY);
        assert_eq!(telemetry_refresh_interval(true, false, false, false), REFRESH_IDLE_EVERY);
        assert_eq!(telemetry_refresh_interval(true, false, false, true), REFRESH_EVERY);
        assert_eq!(telemetry_refresh_interval(true, true, false, false), REFRESH_EVERY);
        assert_eq!(telemetry_refresh_interval(false, false, true, true), REFRESH_OCCLUDED_EVERY);
        assert_eq!(telemetry_refresh_interval(true, false, true, false), REFRESH_OCCLUDED_EVERY);
        assert_eq!(telemetry_refresh_interval(true, true, true, false), REFRESH_EVERY);
    }
}
