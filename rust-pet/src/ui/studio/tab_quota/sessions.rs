//! Quota tab: session picker (Auto / pinned), recent-session history and popover.

use crate::platform::gfx::{fill_circle, fill_rr, fill_rr_border, fill_rr_shadow, RectI};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::studio::widgets::BtnTone;
use crate::ui::studio::{HitCmd, StudioWindow};
use crate::ui::theme::{
    ACCENT_AMBER, ACCENT_PRTS, ACCENT_RING, BG_CARD_HOV, BG_ELEVATED, BG_INSET, BORDER_CONTROL, HOVER_ROW_BG,
    INK_MUTED, INK_PRIMARY, INK_SECONDARY, OK_FG, RAD_CARD, RAD_CTRL,
};

use super::format_compact_tokens;

/// `diff_sec` seconds ago -> "vừa xong" / "5m trước" / "2h trước" / "3d trước".
pub(super) fn age_label(diff_sec: i64, lang: &str) -> String {
    let (n, unit) = match diff_sec.max(0) {
        s if s < 60 => {
            return match lang {
                "en" => "just now",
                "zh" => "刚刚",
                _ => "vừa xong",
            }
            .to_string()
        }
        s if s < 3600 => (s / 60, 'm'),
        s if s < 86_400 => (s / 3600, 'h'),
        s => (s / 86_400, 'd'),
    };
    match lang {
        "en" => format!("{n}{unit} ago"),
        "zh" => format!("{n}{unit}前"),
        _ => format!("{n}{unit} trước"),
    }
}

fn now_ms_f64() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

fn inside(r: RectI, vc: RectI) -> bool {
    r.y >= vc.y + 2 && r.y + r.h <= vc.y + vc.h - 2
}

impl StudioWindow {
    fn conv_age(&self, mtime_ms: f64) -> String {
        age_label(((now_ms_f64() - mtime_ms) / 1000.0) as i64, self.lang_code())
    }

    /// Auto/Unpin pill + clickable session selector inside the Context Window detail card.
    pub(super) fn draw_session_controls(&mut self, card: RectI, x0: i32, w_in: i32, vc: RectI) {
        let sc = self.dpi_scale;
        let pinned = self.metrics.is_conv_pinned;
        let pill = RectI::new(x0 + w_in - sc.dp(104), card.y + sc.dp(36), sc.dp(104), sc.dp(22));
        if inside(pill, vc) {
            if pinned {
                let lbl = self.tr("↺ Bỏ ghim", "↺ Unpin", "↺ 取消固定");
                self.draw_pill_btn(&pill, lbl, BtnTone::AccentOutline, None);
                self.zone(pill, HitCmd::SelectPinnedConv(String::new()));
            } else {
                let lbl = self.tr("● Tự động", "● Auto", "● 自动");
                self.draw_pill_btn(&pill, lbl, BtnTone::Secondary, None);
                self.zone(pill, HitCmd::ToggleConvPopover);
            }
        }

        let sel = RectI::new(x0, card.y + sc.dp(58), w_in, sc.dp(21));
        if !inside(sel, vc) {
            return;
        }
        let hov = sel.contains(self.hover_pt.0, self.hover_pt.1);
        let border = if self.conv_popover_open || hov { ACCENT_PRTS } else { BORDER_CONTROL };
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (sel.x as f32, sel.y as f32, sel.w as f32, sel.h as f32),
                sc.dpf(RAD_CTRL),
                BG_INSET,
                border,
            )
        });
        let sess = self.tr("Phiên", "Session", "会话");
        let tag = if pinned { self.tr(" [GHIM]", " [PIN]", " [固定]") } else { "" };
        let title = if self.metrics.active_conv_title.is_empty() {
            self.tr("Chưa có phiên", "No session yet", "暂无会话").to_string()
        } else {
            self.metrics.active_conv_title.clone()
        };
        let txt = self.truncate(self.font_badge, &format!("{sess}{tag}: {title}"), sel.w - sc.dp(30));
        let (_, th) = self.measure(self.font_badge, &txt);
        let fg = if pinned { ACCENT_AMBER } else { INK_SECONDARY };
        self.draw_text_clipped(self.font_badge, &txt, sel.x + sc.dp(8), sel.y + ((sel.h - th) / 2).max(1), fg, vc);
        let is_open = self.conv_popover_open;
        let chev_col = if is_open || hov { ACCENT_PRTS } else { INK_MUTED };
        self.with_pm(|pm| {
            draw_icon(
                pm,
                IconKind::Chevron(is_open),
                (sel.x + sel.w) as f32 - sc.dpf(11.0),
                sel.y as f32 + sel.h as f32 * 0.5,
                sc.dpf(11.0),
                chev_col,
            );
        });
        self.zone(sel, HitCmd::ToggleConvPopover);
        self.conv_popover_rect = sel;
    }

    pub(super) fn draw_recent_sessions_card(&mut self, card: RectI, clip: RectI) {
        let Some(vc) = self.draw_card_box_clipped(card, clip) else { return };
        let sc = self.dpi_scale;
        let pats = self.settings.pet_count;
        let rems = self.assistant.pending_count();
        let sws = self.active_swarm_workers().len();
        let summary = match self.lang_code() {
            "en" => format!("Headpats: {pats}   ·   Reminders: {rems}   ·   Active Swarms: {sws}"),
            "zh" => format!("摸头次数: {pats}   ·   待办提醒: {rems}   ·   运行中 Swarm: {sws}"),
            _ => format!("Lượt vỗ đầu: {pats}   ·   Nhắc nhở chờ: {rems}   ·   Swarm đang chạy: {sws}"),
        };
        self.draw_text_clipped(self.font_mono, &summary, card.x + sc.dp(16), card.y + sc.dp(14), INK_PRIMARY, vc);
        self.draw_text_clipped(
            self.font_badge,
            self.tr("PHIÊN LÀM VIỆC GẦN ĐÂY", "RECENT SESSIONS", "近期会话"),
            card.x + sc.dp(16),
            card.y + sc.dp(44),
            INK_MUTED,
            vc,
        );

        let pinned_id = self.settings.pinned_conversation_id.clone();
        let is_pinned = self.metrics.is_conv_pinned;
        if is_pinned {
            let pill = RectI::new(card.x + card.w - sc.dp(16) - sc.dp(160), card.y + sc.dp(40), sc.dp(160), sc.dp(22));
            if inside(pill, vc) {
                let lbl = self.tr("↺ Bỏ ghim → Tự động", "↺ Unpin → Auto", "↺ 取消固定 → 自动");
                self.draw_pill_btn(&pill, lbl, BtnTone::AccentOutline, None);
                self.zone(pill, HitCmd::SelectPinnedConv(String::new()));
            }
        } else {
            let status_txt = self.tr("Tự động theo dõi", "Auto-following", "自动跟随");
            let (tw, th) = self.measure(self.font_badge, status_txt);
            let right_x = card.x + card.w - sc.dp(16);
            let txt_x = right_x - tw;
            let row_r = RectI::new(txt_x - sc.dp(14), card.y + sc.dp(40), tw + sc.dp(14), sc.dp(22));
            if inside(row_r, vc) {
                let dot_cx = (txt_x - sc.dp(7)) as f32;
                let dot_cy = (card.y + sc.dp(51)) as f32;
                self.with_pm(|pm| fill_circle(pm, dot_cx, dot_cy, sc.dpf(3.0), OK_FG));
                self.draw_text_clipped(self.font_badge, status_txt, txt_x, card.y + sc.dp(40) + (sc.dp(22) - th) / 2, INK_MUTED, vc);
            }
        }

        let convs: Vec<_> = self.metrics.recent_conversations.iter().take(8).cloned().collect();
        let active_id = self.metrics.active_conv_id.clone();
        let (live_tag, pin_tag) = (self.tr("[LIVE] ", "[LIVE] ", "[实时] "), self.tr("[GHIM] ", "[PIN] ", "[固定] "));
        let mut cy = card.y + sc.dp(68);
        for c in &convs {
            let row = RectI::new(card.x + sc.dp(10), cy, card.w - sc.dp(20), sc.dp(26));
            cy += sc.dp(28);
            if !inside(row, vc) {
                continue;
            }
            let active = !active_id.is_empty() && c.id == active_id;
            let hov = row.contains(self.hover_pt.0, self.hover_pt.1);
            if active || hov {
                let bg = if active { BG_ELEVATED } else { HOVER_ROW_BG };
                self.with_pm(|pm| fill_rr(pm, (row.x as f32, row.y as f32, row.w as f32, row.h as f32), sc.dpf(RAD_CTRL), bg));
            }
            if active {
                let bar = if is_pinned { ACCENT_AMBER } else { ACCENT_PRTS };
                self.with_pm(|pm| fill_rr(pm, (row.x as f32, (row.y + sc.dp(4)) as f32, sc.dpf(2.0), (row.h - sc.dp(8)) as f32), 0.0, bar));
            }
            let stats = if c.used > 0 {
                format!("{} tok · {}", format_compact_tokens(c.used), self.conv_age(c.mtime_ms))
            } else {
                self.conv_age(c.mtime_ms)
            };
            let (tw, th) = self.measure(self.font_mono, &stats);
            let ty = row.y + ((row.h - th) / 2).max(1);
            self.draw_text_clipped(self.font_mono, &stats, row.x + row.w - sc.dp(10) - tw, ty, INK_MUTED, vc);
            let prefix = if !active { "" } else if is_pinned { pin_tag } else { live_tag };
            let title = self.truncate(self.font_small, &format!("{prefix}{}", c.title), row.w - tw - sc.dp(36));
            let fg = if active { INK_PRIMARY } else { INK_SECONDARY };
            self.draw_text_clipped(self.font_small, &title, row.x + sc.dp(12), row.y + ((row.h - th) / 2).max(1), fg, vc);
            let cmd = if !pinned_id.is_empty() && pinned_id == c.id {
                HitCmd::SelectPinnedConv(String::new())
            } else {
                HitCmd::SelectPinnedConv(c.id.clone())
            };
            self.zone(row, cmd);
        }
        if convs.is_empty() {
            self.draw_text_clipped(
                self.font_small,
                self.tr(
                    "Chưa tìm thấy phiên Antigravity nào.",
                    "No Antigravity sessions found yet.",
                    "尚未发现 Antigravity 会话。",
                ),
                card.x + sc.dp(16),
                cy,
                INK_MUTED,
                vc,
            );
        }
    }

    pub(super) fn draw_conv_popover_overlay(&mut self, bounds: RectI) {
        let anchor = self.conv_popover_rect;
        if !self.conv_popover_open || anchor.w <= 0 {
            return;
        }
        let sc = self.dpi_scale;
        let convs: Vec<_> = self.metrics.recent_conversations.iter().take(8).cloned().collect();
        let (item_h, pad) = (sc.dp(28), sc.dp(6));
        let pop_w = anchor.w.max(sc.dp(280)).min((bounds.w - sc.dp(16)).max(200));
        let pop_h = (convs.len() as i32 + 1) * item_h + pad * 2;
        let min_x = bounds.x + sc.dp(6);
        let pop_x = anchor.x.clamp(min_x, (bounds.x + bounds.w - pop_w - sc.dp(6)).max(min_x));
        let below = anchor.y + anchor.h + sc.dp(4);
        let pop_y = if below + pop_h <= bounds.y + bounds.h - sc.dp(6) {
            below
        } else {
            (anchor.y - pop_h - sc.dp(4)).max(bounds.y + sc.dp(6))
        };
        let pop = RectI::new(pop_x, pop_y, pop_w, pop_h);
        self.with_pm(|pm| {
            let rf = (pop.x as f32, pop.y as f32, pop.w as f32, pop.h as f32);
            fill_rr_shadow(pm, rf, sc.dpf(RAD_CARD), 96);
            fill_rr_border(pm, rf, sc.dpf(RAD_CARD), BG_CARD_HOV, ACCENT_RING);
        });
        let is_pinned = self.metrics.is_conv_pinned;
        let active_id = self.metrics.active_conv_id.clone();
        let mut entries: Vec<(String, String, String, bool)> = vec![(
            String::new(),
            self.tr("● Tự động (theo phiên đang chạy)", "● Auto (follow active session)", "● 自动（跟随活动会话）").to_string(),
            String::new(),
            !is_pinned,
        )];
        for c in &convs {
            let stats = if c.used > 0 {
                format!("{} · {}", format_compact_tokens(c.used), self.conv_age(c.mtime_ms))
            } else {
                self.conv_age(c.mtime_ms)
            };
            entries.push((c.id.clone(), c.title.clone(), stats, is_pinned && c.id == active_id));
        }
        for (idx, (id, title, stats, selected)) in entries.into_iter().enumerate() {
            let ir = RectI::new(pop.x + pad, pop.y + pad + idx as i32 * item_h, pop.w - pad * 2, item_h);
            let hov = ir.contains(self.hover_pt.0, self.hover_pt.1);
            if selected || hov {
                let bg = if selected { BG_ELEVATED } else { HOVER_ROW_BG };
                self.with_pm(|pm| fill_rr(pm, (ir.x as f32, ir.y as f32, ir.w as f32, ir.h as f32), sc.dpf(RAD_CTRL), bg));
            }
            let (tw, th) = self.measure(self.font_mono, &stats);
            let ty = ir.y + ((ir.h - th) / 2).max(1);
            if tw > 0 {
                self.draw_text_clipped(self.font_mono, &stats, ir.x + ir.w - sc.dp(8) - tw, ty, INK_MUTED, bounds);
            }
            let prefix = if selected && !id.is_empty() { "✓ " } else { "" };
            let txt = self.truncate(self.font_small, &format!("{prefix}{title}"), ir.w - tw - sc.dp(28));
            let fg = if selected { INK_PRIMARY } else { INK_SECONDARY };
            self.draw_text_clipped(self.font_small, &txt, ir.x + sc.dp(8), ir.y + ((ir.h - th) / 2).max(1), fg, bounds);
            self.zone(ir, HitCmd::SelectPinnedConv(id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::age_label;

    #[test]
    fn test_age_label() {
        assert_eq!(age_label(5, "vi"), "vừa xong");
        assert_eq!(age_label(300, "en"), "5m ago");
        assert_eq!(age_label(7200, "vi"), "2h trước");
        assert_eq!(age_label(3 * 86_400, "en"), "3d ago");
    }
}
