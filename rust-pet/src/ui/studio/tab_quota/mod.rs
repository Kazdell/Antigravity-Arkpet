use crate::platform::gfx::{draw_divider_1px, draw_line, draw_prts_panel, fill_rr, fill_rr_border, RectI};

use crate::ui::theme::{ThemePalette, RAD_CARD, RAD_CTRL};
use super::{ScrollTarget, StudioWindow};

mod sessions;

type StatStripCell<'a> = (&'a str, String, [u8; 4], Option<(String, [u8; 4])>);

pub(super) fn format_compact_tokens(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2}B", n as f64 / 1_000_000_000.0)
    } else if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn tier_color_rgba(color_name: &str, p: ThemePalette) -> [u8; 4] {
    match color_name {
        "yellow" | "amber" | "orange" => p.status_warn,
        "red" | "danger" => p.status_danger,
        _ => p.status_ok,
    }
}

impl StudioWindow {
    pub(super) fn draw_tab_quota(&mut self, content: RectI) {
        let p = self.palette();
        let sc = self.dpi_scale;
        let clip = RectI::new(
            content.x + sc.dp(18),
            content.y + sc.dp(10),
            content.w - sc.dp(36),
            content.h - sc.dp(22),
        );
        self.quota_scroll = self.quota_scroll.clamp(0, self.quota_max_scroll.max(0));
        let start_y = clip.y - self.quota_scroll;
        self.conv_popover_rect = RectI::default();
        let mut y = start_y;
        let inner_w = clip.w - sc.dp(14);
        let x0 = clip.x;

        // Row 1: 3 summary cards (Model Quota, Context Window Tier, Cache Hit & Warmth)
        let card_gap = sc.dp(12);
        let card_w = (inner_w - card_gap * 2) / 3;
        let card_h = sc.dp(128);
        self.draw_quota_overview_row(RectI::new(x0, y, inner_w, card_h), card_w, card_gap, clip, p);
        y += card_h + sc.dp(14);

        // Row 2: Detailed Context Breakdown + Speed & Sparkline (2 columns)
        let detail_h = sc.dp(228);
        let col_gap = sc.dp(12);
        let left_w = (inner_w - col_gap) * 54 / 100;
        let right_w = inner_w - col_gap - left_w;
        self.draw_context_detail_card(RectI::new(x0, y, left_w, detail_h), clip, p);
        self.draw_speed_sparkline_card(RectI::new(x0 + left_w + col_gap, y, right_w, detail_h), clip, p);
        y += detail_h + sc.dp(14);

        // Row 3: Usage & Cost Summary (Session / Today / 7d) + Top Models
        let usage_h = sc.dp(204);
        self.draw_usage_cost_card(RectI::new(x0, y, inner_w, usage_h), clip, p);
        y += usage_h + sc.dp(14);

        // Row 4: Recent Conversations & Pet Activity
        let recent_h = sc.dp(68)
            + (self.metrics.recent_conversations.len().clamp(1, 8) as i32) * sc.dp(28)
            + sc.dp(14);
        self.draw_recent_sessions_card(RectI::new(x0, y, inner_w, recent_h), clip, p);
        y += recent_h + sc.dp(8);

        self.quota_max_scroll = ((y - start_y) - clip.h).max(0);
        self.quota_scroll = self.quota_scroll.clamp(0, self.quota_max_scroll);
        self.draw_scrollbar(ScrollTarget::Quota, clip, self.quota_scroll, self.quota_max_scroll, clip.h);
        self.draw_conv_popover_overlay(clip, p);
    }

    fn draw_card_box_clipped(&mut self, card: RectI, clip: RectI, p: ThemePalette) -> Option<RectI> {
        self.draw_card_box_bar(card, clip, p.border_control, p)
    }

    fn ctx_bar_color(&self, p: ThemePalette) -> [u8; 4] {
        match self.metrics.ctx_color.as_str() {
            "yellow" | "amber" | "orange" => p.status_warn,
            "red" | "danger" => p.status_danger,
            _ => p.border_control,
        }
    }

    fn draw_card_box_bar(&mut self, card: RectI, clip: RectI, bar: [u8; 4], p: ThemePalette) -> Option<RectI> {
        let vy = card.y.max(clip.y);
        let vb = (card.y + card.h).min(clip.y + clip.h);
        if vb - vy <= 6 {
            return None;
        }
        let vr = RectI::new(card.x, vy, card.w, vb - vy);
        let sc = self.dpi_scale;
        let surf_bg = p.bg_surface(self.mica_active());
        self.with_pm(|pm| {
            draw_prts_panel(
                pm,
                (vr.x as f32, vr.y as f32, vr.w as f32, vr.h as f32),
                sc.dpf(RAD_CARD),
                sc,
                surf_bg,
                p.border_subtle,
                bar,
            );
        });
        Some(vr)
    }

    fn draw_stat_strip(
        &mut self,
        strip: RectI,
        cells: &[StatStripCell<'_>],
        vc: RectI,
        p: ThemePalette,
    ) {
        if strip.y < vc.y + 2 || strip.y + strip.h > vc.y + vc.h - 2 || cells.is_empty() {
            return;
        }
        let sc = self.dpi_scale;
        let cw = strip.w / cells.len() as i32;
        self.with_pm(|pm| {
            draw_divider_1px(pm, (strip.x as f32, strip.y as f32), ((strip.x + strip.w) as f32, strip.y as f32), p.border_subtle);
            draw_divider_1px(pm, (strip.x as f32, (strip.y + strip.h) as f32), ((strip.x + strip.w) as f32, (strip.y + strip.h) as f32), p.border_subtle);
            for i in 1..cells.len() {
                let vx = (strip.x + i as i32 * cw) as f32;
                draw_divider_1px(pm, (vx, strip.y as f32 + 4.0), (vx, (strip.y + strip.h) as f32 - 4.0), p.border_subtle);
            }
        });
        for (i, (lbl, val, fg, sub)) in cells.iter().enumerate() {
            let cx = strip.x + i as i32 * cw;
            let px = cx + if i == 0 { 0 } else { sc.dp(12) };
            let mw = (cw - if i == 0 { sc.dp(8) } else { sc.dp(18) }).max(40);
            self.draw_text_clipped(self.font_badge, lbl, px, strip.y + sc.dp(6), p.ink_muted, vc);
            let val_tr = self.truncate(self.font_mono, val, mw);
            self.draw_text_clipped(self.font_mono, &val_tr, px, strip.y + sc.dp(23), *fg, vc);
            if let Some((sub_txt, sub_fg)) = sub {
                let sub_tr = self.truncate(self.font_mono, sub_txt, mw);
                self.draw_text_clipped(self.font_mono, &sub_tr, px, strip.y + sc.dp(40), *sub_fg, vc);
            }
        }
    }

    fn draw_progress_bar_clipped(&mut self, bar: RectI, frac: f32, col: [u8; 4], clip: RectI, p: ThemePalette) {
        if bar.y < clip.y + 2 || bar.y + bar.h > clip.y + clip.h - 2 {
            return;
        }
        let f = frac.clamp(0.0, 1.0);
        self.with_pm(|pm| {
            fill_rr(pm, (bar.x as f32, bar.y as f32, bar.w as f32, bar.h as f32), bar.h as f32 * 0.5, p.bg_base);
            if f > 0.005 {
                fill_rr(
                    pm,
                    (bar.x as f32, bar.y as f32, ((bar.w as f32) * f).max(bar.h as f32), bar.h as f32),
                    bar.h as f32 * 0.5,
                    col,
                );
            }
        });
    }

    fn draw_quota_model_card(&mut self, card: RectI, clip: RectI, p: ThemePalette) {
        let Some(vc) = self.draw_card_box_clipped(card, clip, p) else { return; };
        let sc = self.dpi_scale;
        let title = format!("Model Quota ({})", self.metrics.quota_label);
        let val = self.metrics.quota_pct.map(|pct| format!("{pct:.0}%")).unwrap_or_else(|| "—".into());
        let sub = self.format_quota_buckets_line();
        self.draw_text_clipped(self.font_small, &title, card.x + sc.dp(14), card.y + sc.dp(12), p.ink_secondary, vc);
        self.draw_text_clipped(self.font_mono, &val, card.x + sc.dp(14), card.y + sc.dp(42), p.status_ok, vc);
        let max_sub_w = card.w - sc.dp(28);
        let sub_lines = self.wrap_quota_buckets(&sub, max_sub_w);
        if sub_lines.len() == 1 {
            self.draw_text_clipped(self.font_mono, &sub_lines[0], card.x + sc.dp(14), card.y + sc.dp(72), p.ink_secondary, vc);
        } else {
            let start_y = if sub_lines.len() >= 3 { sc.dp(60) } else { sc.dp(64) };
            let step_y = sc.dp(14);
            for (idx, line) in sub_lines.iter().take(3).enumerate() {
                self.draw_text_clipped(
                    self.font_mono,
                    line,
                    card.x + sc.dp(14),
                    card.y + start_y + idx as i32 * step_y,
                    p.ink_secondary,
                    vc,
                );
            }
        }
        let frac = self.metrics.quota_pct.unwrap_or(0.0) / 100.0;
        let bar_y = if sub_lines.len() >= 3 { sc.dp(106) } else { sc.dp(102) };
        self.draw_progress_bar_clipped(
            RectI::new(card.x + sc.dp(14), card.y + bar_y, card.w - sc.dp(28), sc.dp(7)),
            frac,
            p.status_ok,
            vc,
            p,
        );
    }

    fn wrap_quota_buckets(&self, sub: &str, max_w: i32) -> Vec<String> {
        let tokens: Vec<&str> = sub.split(" · ").collect();
        if tokens.len() <= 1 || self.measure(self.font_mono, sub).0 <= max_w {
            return vec![self.truncate(self.font_mono, sub, max_w)];
        }
        let mut lines = Vec::new();
        let mut cur = String::new();
        for tok in tokens {
            let cand = if cur.is_empty() {
                tok.to_string()
            } else {
                format!("{cur} · {tok}")
            };
            if self.measure(self.font_mono, &cand).0 <= max_w {
                cur = cand;
            } else {
                if !cur.is_empty() {
                    lines.push(self.truncate(self.font_mono, &cur, max_w));
                }
                cur = tok.to_string();
            }
        }
        if !cur.is_empty() {
            lines.push(self.truncate(self.font_mono, &cur, max_w));
        }
        if lines.len() > 3 {
            let rest = lines.split_off(2).join(" · ");
            lines.push(self.truncate(self.font_mono, &rest, max_w));
        }
        lines
    }

    fn draw_quota_context_card(&mut self, card: RectI, clip: RectI, p: ThemePalette) {
        let bar = self.ctx_bar_color(p);
        let Some(vc) = self.draw_card_box_bar(card, clip, bar, p) else { return; };
        let sc = self.dpi_scale;
        let cap_lbl = if self.metrics.ctx_cap_label.is_empty() { "CTX".into() } else { self.metrics.ctx_cap_label.clone() };
        let title = format!("Context Window ({cap_lbl})");
        let col = tier_color_rgba(&self.metrics.ctx_color, p);
        let val = self.metrics.ctx_pct.map(|pct| format!("{pct:.0}%")).unwrap_or_else(|| "—".into());
        let sub = if self.metrics.context_limit > 0 {
            format!(
                "{} / {} ({:.1}%)",
                format_compact_tokens(self.metrics.context_used),
                format_compact_tokens(self.metrics.context_limit),
                self.metrics.context_total_pct
            )
        } else {
            self.tr("Chờ dữ liệu context...", "Waiting for context data...", "等待上下文数据...").into()
        };
        self.draw_text_clipped(self.font_small, &title, card.x + sc.dp(14), card.y + sc.dp(12), p.ink_secondary, vc);
        self.draw_text_clipped(self.font_mono, &val, card.x + sc.dp(14), card.y + sc.dp(42), col, vc);
        if self.metrics.context_compact_hint && card.y + sc.dp(42) >= vc.y && card.y + sc.dp(62) <= vc.y + vc.h {
            let hint_lbl = self.tr("Nên /compact", "Use /compact", "建议 /compact");
            let bw = self.measure(self.font_badge, hint_lbl).0 + sc.dp(14);
            let b = RectI::new(card.x + card.w - bw - sc.dp(14), card.y + sc.dp(40), bw, sc.dp(20));
            let warn_bg = p.warn_soft_bg;
            let warn_brd = p.warn_border;
            self.with_pm(|pm| fill_rr_border(pm, (b.x as f32, b.y as f32, b.w as f32, b.h as f32), sc.dpf(RAD_CTRL), warn_bg, warn_brd));
            self.draw_text_clipped(self.font_badge, hint_lbl, b.x + sc.dp(7), b.y + sc.dp(4), p.status_warn, vc);
        }
        let sub_font = if self.metrics.context_limit > 0 { self.font_mono } else { self.font_badge };
        let sub_tr = self.truncate(sub_font, &sub, card.w - sc.dp(28));
        self.draw_text_clipped(sub_font, &sub_tr, card.x + sc.dp(14), card.y + sc.dp(72), p.ink_muted, vc);
        let frac = self.metrics.ctx_pct.unwrap_or(0.0) / 100.0;
        self.draw_progress_bar_clipped(
            RectI::new(card.x + sc.dp(14), card.y + sc.dp(102), card.w - sc.dp(28), sc.dp(7)),
            frac,
            col,
            vc,
            p,
        );
    }

    fn draw_quota_cache_card(&mut self, card: RectI, clip: RectI, p: ThemePalette) {
        let Some(vc) = self.draw_card_box_clipped(card, clip, p) else { return; };
        let sc = self.dpi_scale;
        let val = self.metrics.cache_pct.map(|pct| format!("{pct:.1}%")).unwrap_or_else(|| "—".into());
        let has_warmth = self.metrics.cache_warmth_pct.is_some();
        let warm_sub = if let Some(wp) = self.metrics.cache_warmth_pct {
            let st = if self.metrics.cache_warmth_status.is_empty() { "WARM" } else { &self.metrics.cache_warmth_status };
            let (left, ttl) = (self.metrics.cache_warmth_left_sec, self.metrics.cache_warmth_ttl_sec);
            match self.lang_code() {
                "en" => format!("Cache {st} · {left}s/{ttl}s left ({wp:.0}%)"),
                "zh" => format!("缓存 {st} · 剩余 {left}s/{ttl}s ({wp:.0}%)"),
                _ => format!("Cache {st} · còn {left}s/{ttl}s ({wp:.0}%)"),
            }
        } else {
            self.tr("Cache Read Hit Rate", "Cache Read Hit Rate", "缓存读取命中率").into()
        };
        let cache_title = self.tr("Prompt Cache & Warmth", "Prompt Cache & Warmth", "Prompt 缓存与热度");
        self.draw_text_clipped(self.font_small, cache_title, card.x + sc.dp(14), card.y + sc.dp(12), p.ink_secondary, vc);
        self.draw_text_clipped(self.font_mono, &val, card.x + sc.dp(14), card.y + sc.dp(42), p.status_ok, vc);
        let sub_font = if has_warmth { self.font_mono } else { self.font_badge };
        let sub_tr = self.truncate(sub_font, &warm_sub, card.w - sc.dp(28));
        self.draw_text_clipped(sub_font, &sub_tr, card.x + sc.dp(14), card.y + sc.dp(72), p.ink_muted, vc);
        let wfrac = self.metrics.cache_warmth_pct.or(self.metrics.cache_pct).unwrap_or(0.0) / 100.0;
        self.draw_progress_bar_clipped(
            RectI::new(card.x + sc.dp(14), card.y + sc.dp(102), card.w - sc.dp(28), sc.dp(7)),
            wfrac,
            p.status_ok,
            vc,
            p,
        );
    }

    fn draw_quota_overview_row(&mut self, row: RectI, card_w: i32, gap: i32, clip: RectI, p: ThemePalette) {
        let c0 = RectI::new(row.x, row.y, card_w, row.h);
        let c1 = RectI::new(row.x + card_w + gap, row.y, card_w, row.h);
        let c2 = RectI::new(row.x + (card_w + gap) * 2, row.y, row.w - (card_w + gap) * 2, row.h);
        self.draw_quota_model_card(c0, clip, p);
        self.draw_quota_context_card(c1, clip, p);
        self.draw_quota_cache_card(c2, clip, p);
    }

    fn format_quota_buckets_line(&self) -> String {
        if self.metrics.quota_buckets.is_empty() {
            return self.tr("Theo dõi quota Antigravity", "Antigravity quota tracker", "Antigravity 配额监控").into();
        }
        let mut parts = Vec::new();
        for b in self.metrics.quota_buckets.iter().take(3) {
            let tag = if b.group.to_ascii_lowercase().contains("gemini") { "Gem" } else { "3P" };
            if b.countdown.is_empty() {
                parts.push(format!("{tag} {}: {:.0}%", b.window, b.percent));
            } else {
                parts.push(format!("{tag} {}: {:.0}% ({})", b.window, b.percent, b.countdown));
            }
        }
        parts.join(" · ")
    }

    fn draw_context_thresholds(&mut self, bar: RectI, limit: f32, vc: RectI, p: ThemePalette) {
        if bar.y < vc.y + 2 || bar.y + bar.h > vc.y + vc.h - 2 {
            return;
        }
        let sc = self.dpi_scale;
        let th_col = [p.ink_primary[0], p.ink_primary[1], p.ink_primary[2], 170];
        let ths = self.metrics.context_thresholds.clone();
        for (lbl, cap, _) in ths {
            let tf = (cap as f32 / limit).clamp(0.02, 0.99);
            let tx = bar.x as f32 + tf * bar.w as f32;
            self.with_pm(|pm| draw_line(pm, (tx, bar.y as f32 - 2.0), (tx, (bar.y + bar.h) as f32 + 2.0), 1.5, th_col));
            let ltx = (tx as i32 - sc.dp(14)).clamp(bar.x, bar.x + bar.w - sc.dp(32));
            self.draw_text_clipped(self.font_mono, &lbl, ltx, bar.y + sc.dp(16), p.ink_muted, vc);
        }
    }

    fn draw_context_burn_line(&mut self, burn_r: RectI, vc: RectI, p: ThemePalette) {
        if burn_r.y < vc.y + 2 || burn_r.y + burn_r.h > vc.y + vc.h - 2 {
            return;
        }
        let sc = self.dpi_scale;
        self.with_pm(|pm| fill_rr(pm, (burn_r.x as f32, burn_r.y as f32, burn_r.w as f32, burn_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base));
        let has_burn = self.metrics.burn_avg_delta > 0 || self.metrics.burn_tok_per_min > 0;
        let burn_txt = if has_burn {
            let d_str = format_compact_tokens(self.metrics.burn_avg_delta);
            let m_str = format_compact_tokens(self.metrics.burn_tok_per_min);
            match self.lang_code() {
                "en" => {
                    let eta = match (self.metrics.burn_turns_to_cap, self.metrics.burn_eta_min) {
                        (Some(t), Some(m)) => format!(" · ~{t} turns (~{m}m) to {}", self.metrics.burn_cap_label),
                        _ => String::new(),
                    };
                    format!("Burn: +{d_str}/turn · {m_str}/min{eta}")
                }
                "zh" => {
                    let eta = match (self.metrics.burn_turns_to_cap, self.metrics.burn_eta_min) {
                        (Some(t), Some(m)) => format!(" · 约 {t} 轮 (~{m}分) 达 {}", self.metrics.burn_cap_label),
                        _ => String::new(),
                    };
                    format!("消耗: +{d_str}/轮 · {m_str}/分{eta}")
                }
                _ => {
                    let eta = match (self.metrics.burn_turns_to_cap, self.metrics.burn_eta_min) {
                        (Some(t), Some(m)) => format!(" · Còn ~{t} lượt (~{m}p) chạm {}", self.metrics.burn_cap_label),
                        _ => String::new(),
                    };
                    format!("Burn: +{d_str}/lượt · {m_str}/phút{eta}")
                }
            }
        } else {
            self.tr("Burn Rate: đang thu thập dữ liệu lượt chạy...", "Burn Rate: collecting turn data...", "消耗速率：正在采集轮次数据...").into()
        };
        let fnt = if has_burn { self.font_mono } else { self.font_small };
        let max_bw = burn_r.w - sc.dp(16);
        if self.measure(fnt, &burn_txt).0 <= max_bw {
            self.draw_text_clipped(fnt, &burn_txt, burn_r.x + sc.dp(8), burn_r.y + sc.dp(10), p.ink_secondary, vc);
        } else if let Some((a, b)) = burn_txt.rsplit_once(" · ") {
            let b_clean = b.trim();
            self.draw_text_clipped(fnt, &self.truncate(fnt, a, max_bw), burn_r.x + sc.dp(8), burn_r.y + sc.dp(3), p.ink_secondary, vc);
            self.draw_text_clipped(fnt, &self.truncate(fnt, b_clean, max_bw), burn_r.x + sc.dp(8), burn_r.y + sc.dp(19), p.ink_primary, vc);
        } else {
            let tr = self.truncate(fnt, &burn_txt, max_bw);
            self.draw_text_clipped(fnt, &tr, burn_r.x + sc.dp(8), burn_r.y + sc.dp(10), p.ink_secondary, vc);
        }
    }

    fn draw_context_detail_card(&mut self, card: RectI, clip: RectI, p: ThemePalette) {
        let bar = self.ctx_bar_color(p);
        let Some(vc) = self.draw_card_box_bar(card, clip, bar, p) else { return; };
        let sc = self.dpi_scale;
        let x0 = card.x + sc.dp(16);
        let w_in = card.w - sc.dp(32);
        self.draw_text_clipped(
            self.font_h2,
            self.tr("CHI TIẾT CONTEXT WINDOW & BURN RATE", "CONTEXT WINDOW & BURN RATE", "上下文窗口与消耗速率"),
            x0,
            card.y + sc.dp(14),
            p.ink_primary,
            vc,
        );

        let model_lbl = if self.metrics.context_model.is_empty() {
            self.tr("Chưa có model active", "No active model", "暂无活动模型").into()
        } else {
            format!("{} · {} steps", self.metrics.context_model, self.metrics.context_step_count)
        };
        let model_lbl = self.truncate(self.font_small, &model_lbl, w_in - sc.dp(116));
        self.draw_text_clipped(self.font_small, &model_lbl, x0, card.y + sc.dp(40), p.ink_primary, vc);
        self.draw_session_controls(card, x0, w_in, vc, p);

        let limit = self.metrics.context_limit.max(200_000) as f32;
        let used_frac = (self.metrics.context_used as f32 / limit).clamp(0.0, 1.0);
        let bar = RectI::new(x0, card.y + sc.dp(86), w_in, sc.dp(12));
        let col = tier_color_rgba(&self.metrics.ctx_color, p);
        self.draw_progress_bar_clipped(bar, used_frac, col, vc, p);
        self.draw_context_thresholds(bar, limit, vc, p);

        let cell_y = card.y + sc.dp(122);
        let cells = [
            ("Fresh Input", format_compact_tokens(self.metrics.context_input_tokens), p.ink_primary, None),
            ("Cache Read", format_compact_tokens(self.metrics.context_cache_read_tokens), p.status_ok, None),
            ("Last Output", format_compact_tokens(self.metrics.context_output_tokens), p.accent, None),
        ];
        self.draw_stat_strip(RectI::new(x0, cell_y, w_in, sc.dp(44)), &cells, vc, p);

        self.draw_context_burn_line(RectI::new(x0, card.y + sc.dp(176), w_in, sc.dp(36)), vc, p);
    }

    fn draw_sparkline_box(&mut self, sp_r: RectI, vc: RectI, p: ThemePalette) {
        if sp_r.y < vc.y + 2 || sp_r.y + sp_r.h > vc.y + vc.h - 2 {
            return;
        }
        let sc = self.dpi_scale;
        self.with_pm(|pm| {
            draw_divider_1px(pm, (sp_r.x as f32, (sp_r.y + sp_r.h) as f32), ((sp_r.x + sp_r.w) as f32, (sp_r.y + sp_r.h) as f32), p.border_subtle);
        });
        if self.metrics.sparkline.len() < 2 {
            self.draw_text_clipped(
                self.font_small,
                self.tr("Chưa đủ điểm sparkline.", "Not enough sparkline data yet.", "趋势图数据点不足。"),
                sp_r.x + sc.dp(4),
                sp_r.y + sc.dp(36),
                p.ink_muted,
                vc,
            );
            return;
        }
        let min_u = self.metrics.sparkline.iter().map(|pt| pt.0).min().unwrap_or(0);
        let max_u = self.metrics.sparkline.iter().map(|pt| pt.0).max().unwrap_or(1).max(min_u + 1);
        let n_pts = self.metrics.sparkline.len();
        let min_s = format_compact_tokens(min_u);
        let max_s = format_compact_tokens(max_u);
        let header = match self.lang_code() {
            "en" => format!("Context last {n_pts} turns ({min_s} -> {max_s})"),
            "zh" => format!("最近 {n_pts} 轮上下文 ({min_s} -> {max_s})"),
            _ => format!("Context {n_pts} lượt gần nhất ({min_s} -> {max_s})"),
        };
        self.draw_text_clipped(self.font_mono, &header, sp_r.x + sc.dp(2), sp_r.y + sc.dp(6), p.ink_muted, vc);

        let pts = self.metrics.sparkline.clone();
        let n = pts.len();
        let px0 = sp_r.x as f32 + sc.dpf(4.0);
        let pw = (sp_r.w as f32 - sc.dpf(8.0)).max(20.0);
        let py0 = sp_r.y as f32 + sc.dpf(26.0);
        let ph = (sp_r.h as f32 - sc.dpf(30.0)).max(16.0);
        let bar_w = (pw / n as f32 - 5.0).max(5.0);
        let hi_col = [p.focus_ring[0], p.focus_ring[1], p.focus_ring[2], 225];
        let lo_col = [p.status_warn[0], p.status_warn[1], p.status_warn[2], 225];
        self.with_pm(|pm| {
            for (idx, (used, cache_hit)) in pts.iter().enumerate() {
                let frac = ((*used - min_u) as f32 / (max_u - min_u) as f32).clamp(0.15, 1.0);
                let bx = px0 + idx as f32 * (pw / n as f32);
                let bh = ph * frac;
                let by = py0 + ph - bh;
                let bcol = if *cache_hit >= 90.0 { hi_col } else { lo_col };
                fill_rr(pm, (bx, by, bar_w, bh), 2.0, bcol);
            }
        });
    }

    fn draw_speed_sparkline_card(&mut self, card: RectI, clip: RectI, p: ThemePalette) {
        let Some(vc) = self.draw_card_box_clipped(card, clip, p) else { return; };
        let sc = self.dpi_scale;
        let x0 = card.x + sc.dp(16);
        let w_in = card.w - sc.dp(32);
        self.draw_text_clipped(
            self.font_h2,
            self.tr("TỐC ĐỘ STREAM & XU HƯỚNG CONTEXT", "STREAM SPEED & CONTEXT TREND", "流式速度与上下文趋势"),
            x0,
            card.y + sc.dp(14),
            p.ink_primary,
            vc,
        );

        let speed_cells = [
            (self.tr("Tốc độ live", "Live Speed", "实时速度"), format!("{:.1} tok/s", self.metrics.speed_tps), p.status_ok, None),
            (self.tr("TB phiên", "Session Avg", "会话均值"), format!("{:.1} tok/s", self.metrics.speed_avg_tps), p.ink_primary, None),
            ("TTFT / Turn", format!("{:.1}s / {:.1}s", self.metrics.speed_ttft_sec, self.metrics.speed_turn_sec), p.accent, None),
        ];
        self.draw_stat_strip(RectI::new(x0, card.y + sc.dp(42), w_in, sc.dp(46)), &speed_cells, vc, p);

        let think_txt = format!(
            "Last Turn: {} output · {} thinking tokens",
            format_compact_tokens(self.metrics.speed_last_out),
            format_compact_tokens(self.metrics.speed_last_thinking),
        );
        self.draw_text_clipped(self.font_mono, &think_txt, x0, card.y + sc.dp(98), p.ink_secondary, vc);
        self.draw_sparkline_box(RectI::new(x0, card.y + sc.dp(120), w_in, sc.dp(92)), vc, p);
    }

    fn draw_usage_cost_card(&mut self, card: RectI, clip: RectI, p: ThemePalette) {
        let Some(vc) = self.draw_card_box_clipped(card, clip, p) else { return; };
        let sc = self.dpi_scale;
        let x0 = card.x + sc.dp(16);
        let w_in = card.w - sc.dp(32);
        self.draw_text_clipped(
            self.font_h2,
            self.tr("MỨC DÙNG & CHI PHÍ TOKEN", "TOKEN USAGE & COST", "用量监控与 Token 费用"),
            x0,
            card.y + sc.dp(14),
            p.ink_primary,
            vc,
        );

        let u_sess = &self.metrics.usage_session;
        let u_today = &self.metrics.usage_today;
        let u_week = &self.metrics.usage_week;
        let usage_cells = [
            (
                self.tr("Phiên hiện tại", "Current Session", "当前会话"),
                format!("{} turns · {}", u_sess.turns, format_compact_tokens(u_sess.total_tokens)),
                p.ink_primary,
                Some((format!("~${:.2} · Cache {:.1}%", u_sess.cost_usd, u_sess.cache_hit_rate), p.status_ok)),
            ),
            (
                self.tr("Hôm nay", "Today", "今日"),
                format!("{} turns · {}", u_today.turns, format_compact_tokens(u_today.total_tokens)),
                p.ink_primary,
                Some((format!("~${:.2} · Cache {:.1}%", u_today.cost_usd, u_today.cache_hit_rate), p.status_ok)),
            ),
            (
                self.tr("7 ngày gần nhất", "Last 7 Days", "近 7 天"),
                format!("{} turns · {}", u_week.turns, format_compact_tokens(u_week.total_tokens)),
                p.ink_primary,
                Some((format!("~${:.2} · Cache {:.1}%", u_week.cost_usd, u_week.cache_hit_rate), p.status_ok)),
            ),
        ];
        self.draw_stat_strip(RectI::new(x0, card.y + sc.dp(42), w_in, sc.dp(58)), &usage_cells, vc, p);

        self.draw_text_clipped(
            self.font_badge,
            self.tr("TOP MODELS SỬ DỤNG HÔM NAY", "TOP MODELS TODAY", "今日热门模型"),
            x0,
            card.y + sc.dp(110),
            p.ink_muted,
            vc,
        );
        let models = if !self.metrics.usage_today.top_models.is_empty() {
            self.metrics.usage_today.top_models.clone()
        } else {
            self.metrics.usage_week.top_models.clone()
        };
        let total_tok = models.iter().map(|m| m.total_tokens).sum::<u64>().max(1) as f32;
        let turn_unit = self.tr("lượt", "turns", "次");
        let mut my = card.y + sc.dp(130);
        for m in models.iter().take(3) {
            if my + sc.dp(20) > vc.y + vc.h - 4 { break; }
            let frac = (m.total_tokens as f32 / total_tok).clamp(0.03, 1.0);
            let txt = format!(
                "{} · {} {turn_unit} · {} · ~${:.2}",
                m.short,
                m.turns,
                format_compact_tokens(m.total_tokens),
                m.cost_usd
            );
            let bar_w = sc.dp(140);
            let txt_tr = self.truncate(self.font_mono, &txt, (w_in - bar_w - sc.dp(14)).max(80));
            self.draw_text_clipped(self.font_mono, &txt_tr, x0, my, p.ink_secondary, vc);
            self.draw_progress_bar_clipped(RectI::new(x0 + w_in - bar_w, my + sc.dp(5), bar_w, sc.dp(6)), frac, p.accent, vc, p);
            my += sc.dp(23);
        }
        if models.is_empty() {
            self.draw_text_clipped(
                self.font_small,
                self.tr("Chưa có thống kê theo model.", "No per-model usage stats yet.", "暂无模型用量统计。"),
                x0,
                my,
                p.ink_muted,
                vc,
            );
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::{CatppuccinFlavor, UiAccent};

    #[test]
    fn test_format_compact_tokens_and_tier_color() {
        assert_eq!(format_compact_tokens(0), "0");
        assert_eq!(format_compact_tokens(999), "999");
        assert_eq!(format_compact_tokens(1_500), "1.5K");
        assert_eq!(format_compact_tokens(2_500_000), "2.50M");
        assert_eq!(format_compact_tokens(3_250_000_000), "3.25B");

        let p = ThemePalette::for_theme(CatppuccinFlavor::Mocha, UiAccent::Mauve);
        assert_eq!(tier_color_rgba("yellow", p), p.status_warn);
        assert_eq!(tier_color_rgba("amber", p), p.status_warn);
        assert_eq!(tier_color_rgba("red", p), p.status_danger);
        assert_eq!(tier_color_rgba("green", p), p.status_ok);
    }
}
