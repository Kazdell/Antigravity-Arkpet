//! P3-23 + P3-24: Pre-formatted `QuotaViewModel` backed by SP-4 `RevisionedViewModel`.
//! Rebuilds only when `(metrics_rev, lang_code, panel_width)` changes — 0 `format!` / 0 `clone` on static frames.

use crate::core::settings::SnapshotMetrics;

use super::format_compact_tokens;

#[derive(Debug, Clone, Default)]
pub(in crate::ui::studio) struct CachedConvRow {
    pub id: String,
    pub title: String,
    pub stats_list: String,
    pub stats_pop: String,
    pub active: bool,
    pub pinned_selected: bool,
}

#[derive(Debug, Clone, Default)]
pub(in crate::ui::studio) struct CachedTopModelRow {
    pub label: String,
    pub frac: f32,
}

#[derive(Debug, Clone, Default)]
pub(in crate::ui::studio) struct QuotaViewModel {
    pub model_title: String,
    pub model_val: String,
    pub model_buckets_sub: String,
    pub ctx_title: String,
    pub ctx_val: String,
    pub ctx_sub: String,
    pub cache_val: String,
    pub cache_sub: String,
    pub detail_model_lbl: String,
    pub fresh_input: String,
    pub cache_read: String,
    pub last_output: String,
    pub burn_txt: String,
    pub speed_live: String,
    pub speed_avg: String,
    pub speed_ttft: String,
    pub think_txt: String,
    pub sparkline_header: String,
    pub sparkline_min: u64,
    pub sparkline_max: u64,
    pub usage_sess_val: String,
    pub usage_sess_sub: String,
    pub usage_today_val: String,
    pub usage_today_sub: String,
    pub usage_week_val: String,
    pub usage_week_sub: String,
    pub top_models: Vec<CachedTopModelRow>,
    pub conv_rows: Vec<CachedConvRow>,
}

impl QuotaViewModel {
    pub(in crate::ui::studio) fn rebuild(&mut self, m: &SnapshotMetrics, lang: &str, now_ms: i64) {
        self.model_title = format!("Model Quota ({})", m.quota_label);
        self.model_val = m.quota_pct.map(|pct| format!("{pct:.0}%")).unwrap_or_else(|| "—".into());
        self.model_buckets_sub = if m.quota_buckets.is_empty() {
            match lang {
                "en" => "Antigravity quota tracker".into(),
                "zh" => "Antigravity 配额监控".into(),
                _ => "Theo dõi quota Antigravity".into(),
            }
        } else {
            let mut parts = Vec::with_capacity(3);
            for b in m.quota_buckets.iter().take(3) {
                let tag = if b.group.to_ascii_lowercase().contains("gemini") { "Gem" } else { "3P" };
                if b.countdown.is_empty() {
                    parts.push(format!("{tag} {}: {:.0}%", b.window, b.percent));
                } else {
                    parts.push(format!("{tag} {}: {:.0}% ({})", b.window, b.percent, b.countdown));
                }
            }
            parts.join(" · ")
        };

        let cap_lbl = if m.ctx_cap_label.is_empty() { "CTX" } else { &m.ctx_cap_label };
        self.ctx_title = format!("Context Window ({cap_lbl})");
        self.ctx_val = m.ctx_pct.map(|pct| format!("{pct:.0}%")).unwrap_or_else(|| "—".into());
        self.ctx_sub = if m.context_limit > 0 {
            format!(
                "{} / {} ({:.1}%)",
                format_compact_tokens(m.context_used),
                format_compact_tokens(m.context_limit),
                m.context_total_pct
            )
        } else {
            match lang {
                "en" => "Waiting for context data...".into(),
                "zh" => "等待上下文数据...".into(),
                _ => "Chờ dữ liệu context...".into(),
            }
        };

        self.cache_val = m.cache_pct.map(|pct| format!("{pct:.1}%")).unwrap_or_else(|| "—".into());
        self.cache_sub = if let Some(wp) = m.cache_warmth_pct {
            let st = if m.cache_warmth_status.is_empty() { "WARM" } else { &m.cache_warmth_status };
            let (left, ttl) = (m.cache_warmth_left_sec, m.cache_warmth_ttl_sec);
            match lang {
                "en" => format!("Cache {st} · {left}s/{ttl}s left ({wp:.0}%)"),
                "zh" => format!("缓存 {st} · 剩余 {left}s/{ttl}s ({wp:.0}%)"),
                _ => format!("Cache {st} · còn {left}s/{ttl}s ({wp:.0}%)"),
            }
        } else {
            match lang {
                "zh" => "缓存读取命中率".into(),
                "en" => "Cache Read Hit Rate".into(),
                _ => "Tỉ lệ trúng Cache Read".into(),
            }
        };

        self.detail_model_lbl = if m.context_model.is_empty() {
            match lang {
                "en" => "No active model".into(),
                "zh" => "暂无活动模型".into(),
                _ => "Chưa có model active".into(),
            }
        } else {
            format!("{} · {} steps", m.context_model, m.context_step_count)
        };
        self.fresh_input = format_compact_tokens(m.context_input_tokens);
        self.cache_read = format_compact_tokens(m.context_cache_read_tokens);
        self.last_output = format_compact_tokens(m.context_output_tokens);

        let has_burn = m.burn_avg_delta > 0 || m.burn_tok_per_min > 0;
        self.burn_txt = if has_burn {
            let d_str = format_compact_tokens(m.burn_avg_delta);
            let m_str = format_compact_tokens(m.burn_tok_per_min);
            match lang {
                "en" => {
                    let eta = match (m.burn_turns_to_cap, m.burn_eta_min) {
                        (Some(t), Some(min)) => format!(" · ~{t} turns (~{min}m) to {}", m.burn_cap_label),
                        _ => String::new(),
                    };
                    format!("Burn: +{d_str}/turn · {m_str}/min{eta}")
                }
                "zh" => {
                    let eta = match (m.burn_turns_to_cap, m.burn_eta_min) {
                        (Some(t), Some(min)) => format!(" · 约 {t} 轮 (~{min}分) 达 {}", m.burn_cap_label),
                        _ => String::new(),
                    };
                    format!("消耗: +{d_str}/轮 · {m_str}/分{eta}")
                }
                _ => {
                    let eta = match (m.burn_turns_to_cap, m.burn_eta_min) {
                        (Some(t), Some(min)) => format!(" · Còn ~{t} lượt (~{min}p) chạm {}", m.burn_cap_label),
                        _ => String::new(),
                    };
                    format!("Burn: +{d_str}/lượt · {m_str}/phút{eta}")
                }
            }
        } else {
            match lang {
                "en" => "Burn Rate: collecting turn data...".into(),
                "zh" => "消耗速率：正在采集轮次数据...".into(),
                _ => "Burn Rate: đang thu thập dữ liệu lượt chạy...".into(),
            }
        };

        self.speed_live = format!("{:.1} tok/s", m.speed_tps);
        self.speed_avg = format!("{:.1} tok/s", m.speed_avg_tps);
        self.speed_ttft = format!("{:.1}s / {:.1}s", m.speed_ttft_sec, m.speed_turn_sec);
        let out_s = format_compact_tokens(m.speed_last_out);
        let thk_s = format_compact_tokens(m.speed_last_thinking);
        self.think_txt = match lang {
            "en" => format!("Last Turn: {out_s} output · {thk_s} thinking tokens"),
            "zh" => format!("上一轮: {out_s} 输出 · {thk_s} 思考 token"),
            _ => format!("Lượt trước: {out_s} output · {thk_s} thinking token"),
        };

        let min_u = m.sparkline.iter().map(|pt| pt.0).min().unwrap_or(0);
        let max_u = m.sparkline.iter().map(|pt| pt.0).max().unwrap_or(1).max(min_u + 1);
        self.sparkline_min = min_u;
        self.sparkline_max = max_u;
        let n_pts = m.sparkline.len();
        let min_s = format_compact_tokens(min_u);
        let max_s = format_compact_tokens(max_u);
        self.sparkline_header = match lang {
            "en" => format!("Context last {n_pts} turns ({min_s} -> {max_s})"),
            "zh" => format!("最近 {n_pts} 轮上下文 ({min_s} -> {max_s})"),
            _ => format!("Context {n_pts} lượt gần nhất ({min_s} -> {max_s})"),
        };

        self.usage_sess_val = format!("{} turns · {}", m.usage_session.turns, format_compact_tokens(m.usage_session.total_tokens));
        self.usage_sess_sub = format!("~${:.2} · Cache {:.1}%", m.usage_session.cost_usd, m.usage_session.cache_hit_rate);
        self.usage_today_val = format!("{} turns · {}", m.usage_today.turns, format_compact_tokens(m.usage_today.total_tokens));
        self.usage_today_sub = format!("~${:.2} · Cache {:.1}%", m.usage_today.cost_usd, m.usage_today.cache_hit_rate);
        self.usage_week_val = format!("{} turns · {}", m.usage_week.turns, format_compact_tokens(m.usage_week.total_tokens));
        self.usage_week_sub = format!("~${:.2} · Cache {:.1}%", m.usage_week.cost_usd, m.usage_week.cache_hit_rate);

        // Top models (single pass)
        self.top_models.clear();
        let models = if !m.usage_today.top_models.is_empty() {
            &m.usage_today.top_models
        } else {
            &m.usage_week.top_models
        };
        let total_tok = models.iter().map(|x| x.total_tokens).sum::<u64>().max(1) as f32;
        let turn_unit = match lang { "en" => "turns", "zh" => "次", _ => "lượt" };
        for x in models.iter().take(3) {
            self.top_models.push(CachedTopModelRow {
                label: format!(
                    "{} · {} {turn_unit} · {} · ~${:.2}",
                    x.short,
                    x.turns,
                    format_compact_tokens(x.total_tokens),
                    x.cost_usd
                ),
                frac: (x.total_tokens as f32 / total_tok).clamp(0.03, 1.0),
            });
        }

        // P3-24: Single pass over recent_conversations (reused by both list and popover)
        self.conv_rows.clear();
        let active_id = &m.active_conv_id;
        let is_pinned = m.is_conv_pinned;
        for c in m.recent_conversations.iter().take(8) {
            let age = super::sessions::age_label((now_ms - c.mtime_ms as i64) / 1000, lang);
            let (stats_list, stats_pop) = if c.used > 0 {
                let tok = format_compact_tokens(c.used);
                (format!("{tok} tok · {age}"), format!("{tok} · {age}"))
            } else {
                (age.clone(), age)
            };
            let active = !active_id.is_empty() && c.id == *active_id;
            self.conv_rows.push(CachedConvRow {
                id: c.id.clone(),
                title: c.title.clone(),
                stats_list,
                stats_pop,
                active,
                pinned_selected: is_pinned && active,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::studio::widgets::view_model::{RevisionedViewModel, ViewCacheKey};

    #[test]
    fn p3_23_24_quota_vm_rebuilds_only_on_rev_change() {
        let m = SnapshotMetrics {
            quota_label: "Pro".into(),
            quota_pct: Some(82.0),
            ..Default::default()
        };
        let mut vm = RevisionedViewModel::new(QuotaViewModel::default());
        let mut rebuilds = 0usize;
        vm.get_or_rebuild(ViewCacheKey::new(1, 600), |dst| {
            rebuilds += 1;
            dst.rebuild(&m, "en", 1_700_000_000_000);
        });
        assert_eq!(rebuilds, 1);
        assert_eq!(vm.get().model_title, "Model Quota (Pro)");
        assert_eq!(vm.get().model_val, "82%");

        // Static frame -> 0 rebuilds
        vm.get_or_rebuild(ViewCacheKey::new(1, 600), |_| {
            rebuilds += 1;
        });
        assert_eq!(rebuilds, 1);
    }
}