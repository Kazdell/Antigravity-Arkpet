//! Model pricing / context-limit lookup and PRTS context tiers (200K -> 512K -> 1M).

use std::path::Path;

use serde_json::{Map, Value};

#[derive(Debug, Clone)]
pub struct ModelRateInfo {
    pub short: String,
    pub input: f64,
    pub cache: f64,
    pub output: f64,
    pub context_limit: u64,
}

#[derive(Debug, Clone, Default)]
pub struct PricingCatalog {
    pricing: Map<String, Value>,
    placeholders: Map<String, Value>,
}

#[derive(Debug, Clone)]
pub struct ContextTier {
    pub cap: u64,
    pub cap_label: String,
    pub color: &'static str,
    pub percent: f32,
    pub compact_hint: bool,
    pub thresholds: Vec<(String, u64, String)>,
}

fn num(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(|x| x.as_f64()).unwrap_or(0.0)
}

impl PricingCatalog {
    pub fn load(app_root: &Path) -> Self {
        let raw = std::fs::read_to_string(app_root.join("pricing-catalog.json")).unwrap_or_default();
        let v: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        Self {
            pricing: v.get("pricing").and_then(|x| x.as_object()).cloned().unwrap_or_default(),
            placeholders: v.get("placeholders").and_then(|x| x.as_object()).cloned().unwrap_or_default(),
        }
    }

    fn resolve_key(&self, model: &str) -> String {
        if let Some(id) = self
            .placeholders
            .get(model)
            .and_then(|p| p.get("modelId"))
            .and_then(|x| x.as_str())
        {
            return id.to_ascii_lowercase();
        }
        model.to_ascii_lowercase()
    }

    pub fn model_info(&self, raw_model: &str) -> ModelRateInfo {
        let trimmed = raw_model.trim();
        let model = self.resolve_key(if trimmed.is_empty() { "unknown" } else { trimmed });
        let mut entry = self.pricing.get(&model);
        if entry.is_none() {
            // Longest catalog key contained in the model id wins (e.g. `gemini-4-hydrogen-high-foo`).
            entry = self
                .pricing
                .iter()
                .filter(|(k, _)| model.contains(k.as_str()))
                .max_by_key(|(k, _)| k.len())
                .map(|(_, v)| v);
        }
        let (input, cache, output, short, family) = if let Some(e) = entry {
            (
                num(e, "input"),
                num(e, "cache"),
                num(e, "output"),
                e.get("short").and_then(|x| x.as_str()).unwrap_or(&model).to_string(),
                e.get("family").and_then(|x| x.as_str()).unwrap_or("Other").to_string(),
            )
        } else if ["claude", "opus", "sonnet", "fable", "haiku"].iter().any(|k| model.contains(k)) {
            (4.0, 0.2, 20.0, model.clone(), "Claude".to_string())
        } else if model.contains("gpt") || ["o1", "o3", "o4"].iter().any(|k| model.starts_with(k)) {
            (2.5, 0.25, 10.0, model.clone(), "GPT".to_string())
        } else if ["gemini", "neon", "hydrogen", "carbon", "argon", "helix", "flash", "orchestrator"]
            .iter()
            .any(|k| model.contains(k))
        {
            (2.0, 0.1, 10.0, model.clone(), "Gemini".to_string())
        } else {
            (1.5, 0.1, 7.5, model.clone(), "Other".to_string())
        };
        let context_limit = if family == "Claude" || model.contains("claude") {
            if is_claude_1m_model(&model) { 1_000_000 } else { 200_000 }
        } else if family == "GPT" {
            if is_gpt_1m_model(&model) { 1_000_000 } else { 128_000 }
        } else {
            1_000_000
        };
        ModelRateInfo { short, input, cache, output, context_limit }
    }

    pub fn cost_usd(&self, model: &str, input: u64, cache_read: u64, output: u64) -> f64 {
        let i = self.model_info(model);
        (input as f64 * i.input + cache_read as f64 * i.cache + output as f64 * i.output) / 1_000_000.0
    }
}

/// Claude generations with a 1M window on Antigravity (4.6+, 5.x, Fable). Older Claude stays 200K.
fn is_claude_1m_model(model: &str) -> bool {
    if model.contains("fable") {
        return true;
    }
    const PREFIXES_1M: &[&str] = &[
        "opus-4-6", "opus-4.6", "opus-4-7", "opus-4.7", "opus-4-8", "opus-4.8", "opus-4-9", "opus-4.9",
        "sonnet-4-6", "sonnet-4.6", "sonnet-4-7", "sonnet-4.7", "sonnet-4-8", "sonnet-4.8", "sonnet-4-9",
        "sonnet-4.9", "opus-5", "sonnet-5", "opus-6", "sonnet-6",
    ];
    PREFIXES_1M.iter().any(|p| model.contains(p))
}

/// GPT generations with a 1M window (5.4+ and 6.x).
fn is_gpt_1m_model(model: &str) -> bool {
    const GPT_1M: &[&str] = &["gpt-5.4", "gpt-5-4", "gpt-5.5", "gpt-5-5", "gpt-5.6", "gpt-5-6", "gpt-6"];
    GPT_1M.iter().any(|p| model.contains(p))
}

/// Promotes to 1M when observed usage already exceeds the nominal limit.
pub fn effective_context_limit(used: u64, base_limit: u64) -> u64 {
    let lim = base_limit.max(1);
    if used > lim {
        1_000_000u64.max(used)
    } else {
        lim
    }
}

fn cap_label(cap: u64, limit: u64) -> String {
    if cap >= 1_000_000 && cap == limit && limit.is_multiple_of(1_000_000) {
        format!("{}M", cap / 1_000_000)
    } else {
        format!("{}K", (cap as f64 / 1000.0).round() as u64)
    }
}

pub fn compute_context_tier(used: u64, limit: u64) -> ContextTier {
    let lim = effective_context_limit(used, limit);
    let caps: [(u64, &'static str); 3] = if lim >= 500_000 {
        [(200_000, "green"), (512_000, "yellow"), (lim, "red")]
    } else {
        [((lim as f64 * 0.5) as u64, "green"), ((lim as f64 * 0.8) as u64, "yellow"), (lim, "red")]
    };
    let mut active = 2usize;
    for (i, (cap, _)) in caps.iter().enumerate() {
        if used <= *cap {
            active = i;
            break;
        }
    }
    let (cap, color) = caps[active];
    let frac = (used as f64 / cap.max(1) as f64).min(1.0);
    ContextTier {
        cap,
        cap_label: cap_label(cap, lim),
        color,
        percent: ((frac * 1000.0).round() / 10.0) as f32,
        compact_hint: active >= 1 || frac >= 0.85,
        thresholds: caps
            .iter()
            .map(|(c, col)| (cap_label(*c, lim), *c, (*col).to_string()))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_context_tier_1m_model() {
        let t = compute_context_tier(150_000, 1_000_000);
        assert_eq!((t.color, t.cap), ("green", 200_000));
        assert_eq!(t.thresholds[0].0, "200K");
        assert_eq!(t.thresholds[1].0, "512K");
        assert_eq!(t.thresholds[2].0, "1M");
        assert!(!t.compact_hint);
        let t2 = compute_context_tier(300_000, 1_000_000);
        assert_eq!((t2.color, t2.cap_label.as_str()), ("yellow", "512K"));
        assert!(t2.compact_hint);
    }

    #[test]
    fn test_model_info_fallbacks() {
        let cat = PricingCatalog::default();
        assert_eq!(cat.model_info("claude-whatever").context_limit, 200_000);
        assert_eq!(cat.model_info("gpt-9").context_limit, 128_000);
        assert_eq!(cat.model_info("gemini-4-hydrogen-high").context_limit, 1_000_000);
    }

    #[test]
    fn test_generation_context_limits() {
        let cat = PricingCatalog::default();
        for m in ["claude-sonnet-5-5-medium", "claude-opus-5-5", "orchestrator-opus-5-5", "claude-sonnet-4-6", "claude-fable-5-2"] {
            assert_eq!(cat.model_info(m).context_limit, 1_000_000, "{m}");
        }
        for m in ["claude-sonnet-4-5", "claude-opus-4-5", "claude-haiku-4-5"] {
            assert_eq!(cat.model_info(m).context_limit, 200_000, "{m}");
        }
        for m in ["gpt-6-sol", "gpt-5.4"] {
            assert_eq!(cat.model_info(m).context_limit, 1_000_000, "{m}");
        }
        for m in ["gpt-4o", "gpt-oss-120b-medium"] {
            assert_eq!(cat.model_info(m).context_limit, 128_000, "{m}");
        }
        assert_eq!(effective_context_limit(400_208, 200_000), 1_000_000);
        let t = compute_context_tier(400_208, 200_000);
        assert_eq!((t.color, t.cap_label.as_str()), ("yellow", "512K"));
        let labels: Vec<_> = t.thresholds.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(labels, ["200K", "512K", "1M"]);
    }
}
