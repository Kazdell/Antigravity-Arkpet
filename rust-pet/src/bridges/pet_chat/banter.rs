#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};

pub const BANTER_CACHE_CAPACITY: usize = 20;
pub const BANTER_MIN_INTERVAL_MINS: u16 = 10;
pub const BANTER_MAX_INTERVAL_MINS: u16 = 60;

#[derive(Debug, Clone, Default)]
pub struct BanterContext {
    pub pet_id: String,
    pub context_tag: String,
    pub ai_banter_enabled: bool,
    pub meeting_dnd: bool,
    pub focus_active: bool,
    pub fullscreen: bool,
    pub offline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BanterDecision {
    Suppressed,
    CallApi,
    UseCached(String),
}

#[derive(Debug, Clone, Default)]
pub struct RingCache {
    buckets: HashMap<(String, String), VecDeque<String>>,
    cursors: HashMap<(String, String), usize>,
}

impl RingCache {
    pub fn push(&mut self, pet_id: &str, context_tag: &str, line: String) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        let key = (pet_id.to_string(), context_tag.to_string());
        let ring = self.buckets.entry(key).or_default();
        if ring.iter().any(|s| s == trimmed) {
            return;
        }
        if ring.len() >= BANTER_CACHE_CAPACITY {
            ring.pop_front();
        }
        ring.push_back(trimmed.to_string());
    }

    pub fn next_line(&mut self, pet_id: &str, context_tag: &str) -> Option<String> {
        let key = (pet_id.to_string(), context_tag.to_string());
        if let Some(ring) = self.buckets.get(&key).filter(|r| !r.is_empty()) {
            let cur = self.cursors.entry(key).or_insert(0);
            let idx = *cur % ring.len();
            *cur = (*cur + 1) % ring.len();
            return ring.get(idx).cloned();
        }
        // Fallback to any cached line for the same pet_id
        for ((pid, _), ring) in &self.buckets {
            if pid == pet_id {
                if let Some(first) = ring.front() {
                    return Some(first.clone());
                }
            }
        }
        None
    }

    pub fn len_for(&self, pet_id: &str, context_tag: &str) -> usize {
        self.buckets
            .get(&(pet_id.to_string(), context_tag.to_string()))
            .map_or(0, VecDeque::len)
    }
}

#[derive(Debug, Clone)]
pub struct BanterScheduler {
    interval_mins: u16,
    elapsed_secs: f32,
    pub cache: RingCache,
}

impl Default for BanterScheduler {
    fn default() -> Self {
        Self::new(15)
    }
}

impl BanterScheduler {
    pub fn new(interval_mins: u16) -> Self {
        Self {
            interval_mins: interval_mins.clamp(BANTER_MIN_INTERVAL_MINS, BANTER_MAX_INTERVAL_MINS),
            elapsed_secs: 0.0,
            cache: RingCache::default(),
        }
    }

    pub fn set_interval_mins(&mut self, interval_mins: u16) {
        self.interval_mins = interval_mins.clamp(BANTER_MIN_INTERVAL_MINS, BANTER_MAX_INTERVAL_MINS);
    }

    pub fn interval_mins(&self) -> u16 {
        self.interval_mins
    }

    pub fn is_blocked(ctx: &BanterContext) -> bool {
        !ctx.ai_banter_enabled || ctx.meeting_dnd || ctx.focus_active || ctx.fullscreen
    }

    pub fn record_api_line(&mut self, pet_id: &str, context_tag: &str, line: String) {
        self.cache.push(pet_id, context_tag, line);
    }

    pub fn tick(&mut self, dt_secs: f32, ctx: &BanterContext) -> BanterDecision {
        if Self::is_blocked(ctx) {
            return BanterDecision::Suppressed;
        }
        self.elapsed_secs += dt_secs.max(0.0);
        let interval_secs = (self.interval_mins as f32) * 60.0;
        if self.elapsed_secs < interval_secs {
            return BanterDecision::Suppressed;
        }
        self.elapsed_secs = 0.0;

        if ctx.offline {
            if let Some(line) = self.cache.next_line(&ctx.pet_id, &ctx.context_tag) {
                return BanterDecision::UseCached(line);
            }
            return BanterDecision::Suppressed;
        }
        BanterDecision::CallApi
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_banter_interval_clamp_and_strict_guards() {
        let mut sched = BanterScheduler::new(3);
        assert_eq!(sched.interval_mins(), 10);
        sched.set_interval_mins(120);
        assert_eq!(sched.interval_mins(), 60);
        sched.set_interval_mins(10);

        let base = BanterContext {
            pet_id: "002_amiya".into(),
            context_tag: "coding".into(),
            ai_banter_enabled: true,
            meeting_dnd: false,
            focus_active: false,
            fullscreen: false,
            offline: false,
        };

        // Disabled -> 0 API calls
        let mut c = base.clone();
        c.ai_banter_enabled = false;
        assert_eq!(sched.tick(700.0, &c), BanterDecision::Suppressed);

        // Meeting DND -> 0 API calls
        let mut c = base.clone();
        c.meeting_dnd = true;
        assert_eq!(sched.tick(700.0, &c), BanterDecision::Suppressed);

        // Focus active -> 0 API calls
        let mut c = base.clone();
        c.focus_active = true;
        assert_eq!(sched.tick(700.0, &c), BanterDecision::Suppressed);

        // Fullscreen -> 0 API calls
        let mut c = base.clone();
        c.fullscreen = true;
        assert_eq!(sched.tick(700.0, &c), BanterDecision::Suppressed);

        // Normal online after 10 mins -> CallApi
        assert_eq!(sched.tick(600.0, &base), BanterDecision::CallApi);
    }

    #[test]
    fn test_banter_ring_cache_capacity_and_offline_fallback() {
        let mut sched = BanterScheduler::new(10);
        for i in 0..25 {
            sched.record_api_line("002_amiya", "idle", format!("Line {i}"));
        }
        assert_eq!(sched.cache.len_for("002_amiya", "idle"), BANTER_CACHE_CAPACITY);

        let offline_ctx = BanterContext {
            pet_id: "002_amiya".into(),
            context_tag: "idle".into(),
            ai_banter_enabled: true,
            meeting_dnd: false,
            focus_active: false,
            fullscreen: false,
            offline: true,
        };
        let dec = sched.tick(600.0, &offline_ctx);
        assert_eq!(dec, BanterDecision::UseCached("Line 5".to_string()));
    }
}
