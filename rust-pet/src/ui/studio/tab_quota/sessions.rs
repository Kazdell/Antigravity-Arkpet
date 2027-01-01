//! Quota tab: unified SSOT top session picker, recent-session list and popover.

use crate::platform::gfx::{fill_circle, fill_rr, fill_rr_border, fill_rr_shadow, RectI};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::studio::widgets::BtnTone;
use crate::ui::studio::{HitCmd, StudioWindow};
use crate::ui::theme::{ThemePalette, RAD_CARD, RAD_CTRL};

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

fn inside(r: RectI, vc: RectI) -> bool {
    r.y >= vc.y + 2 && r.y + r.h <= vc.y + vc.h - 2
}

impl StudioWindow {
    /// Unified SSOT top strip: left session picker (+ unpin when pinned), right Pet Activity pill.
    pub(super) fn draw_quota_top_session_bar(&mut self, bar: RectI, clip: RectI, p: ThemePalette) {
        let sc = self.dpi_scale;
        let pinned = self.metrics.is_conv_pinned;

        // Right: compact Pet Activity pill
        let pats = self.settings.pet_count;
        let rems = self.assistant.pending_count();
        let sws = self.active_swarm_workers().len();
        let act_txt = match self.lang_code() {
            "en" => format!("Headpats: {pats} · Rem: {rems} · Swarm: {sws}"),
            "zh" => format!("摸头: {pats} · 提醒: {rems} · Swarm: {sws}"),
            _ => format!("Vỗ đầu: {pats} · Nhắc: {rems} · Swarm: {sws}"),
        };
        let (aw, ah) = self.measure(self.font_mono, &act_txt);
        let act_w = aw + sc.dp(20);
        let act_r = RectI::new(bar.x + bar.w - act_w, bar.y + sc.dp(4), act_w, sc.dp(24));
        if act_r.x > bar.x + sc.dp(260) {
            self.with_pm(|pm| fill_rr(pm, (act_r.x as f32, act_r.y as f32, act_r.w as f32, act_r.h as f32), sc.dpf(RAD_CTRL), p.bg_surface0));
            self.draw_text_clipped(self.font_mono, &act_txt, act_r.x + sc.dp(10), act_r.y + (act_r.h - ah) / 2, p.ink_secondary, clip);
        }

        // Left: unified session picker pill + optional Unpin button
        let unpin_w = if pinned { sc.dp(88) } else { 0 };
        let avail_left = (if act_r.x > bar.x + sc.dp(260) { act_r.x - bar.x - sc.dp(12) } else { bar.w } - unpin_w).max(sc.dp(180));
        let sel_w = avail_left.min(sc.dp(460));
        let sel = RectI::new(bar.x, bar.y, sel_w, bar.h);
        let hov = sel.contains(self.hover_pt.0, self.hover_pt.1);
        let bg = if pinned || hov { p.bg_surface0 } else { p.bg_mantle };
        let conv_open = matches!(self.overlay.active, super::super::widgets::overlay_state::ActiveOverlay::QuotaConvPopover { .. });
        let border = if conv_open || hov { p.border_control } else { p.border_subtle };
        self.with_pm(|pm| {
            fill_rr_border(pm, (sel.x as f32, sel.y as f32, sel.w as f32, sel.h as f32), sc.dpf(RAD_CTRL), bg, border);
            let dot_col = if pinned { p.status_warn } else { p.status_ok };
            fill_circle(pm, sel.x as f32 + sc.dpf(12.0), sel.y as f32 + sel.h as f32 * 0.5, sc.dpf(3.0), dot_col);
        });
        let mode_lbl = if pinned {
            self.tr("Đã ghim", "Pinned", "已固定")
        } else {
            self.tr("Tự động", "Auto", "自动")
        };
        let title = if self.metrics.active_conv_title.is_empty() {
            self.tr("Chưa có phiên", "No session yet", "暂无会话").to_string()
        } else {
            self.metrics.active_conv_title.clone()
        };
        let txt = self.truncate(self.font_small, &format!("{mode_lbl} · {title}"), sel.w - sc.dp(42));
        let (_, th) = self.measure(self.font_small, &txt);
        self.draw_text_clipped(self.font_small, &txt, sel.x + sc.dp(22), sel.y + ((sel.h - th) / 2).max(1), p.ink_primary, clip);
        let is_open = conv_open;
        let chev_col = if is_open || hov { p.ink_primary } else { p.ink_muted };
        self.with_pm(|pm| {
            draw_icon(
                pm,
                IconKind::Chevron(is_open),
                (sel.x + sel.w) as f32 - sc.dpf(12.0),
                sel.y as f32 + sel.h as f32 * 0.5,
                sc.dpf(11.0),
                chev_col,
            );
        });
        self.zone(sel, HitCmd::ToggleConvPopover);
        self.overlay.conv_popover_rect = sel;

        if pinned {
            let unpin_r = RectI::new(sel.x + sel.w + sc.dp(8), bar.y + sc.dp(3), sc.dp(80), sc.dp(26));
            self.draw_pill_btn(&unpin_r, self.tr("↺ Bỏ ghim", "↺ Unpin", "↺ 取消固定"), BtnTone::SoftActive, None);
            self.zone(unpin_r, HitCmd::SelectPinnedConv(String::new()));
        }
    }

    pub(super) fn draw_recent_sessions_card(&mut self, card: RectI, clip: RectI, p: ThemePalette) {
        let Some(vc) = self.draw_card_box_clipped(card, clip, p) else { return };
        let sc = self.dpi_scale;
        self.draw_text_clipped(
            self.font_h2,
            self.tr("PHIÊN ANTIGRAVITY GẦN ĐÂY", "RECENT ANTIGRAVITY SESSIONS", "近期 Antigravity 会话"),
            card.x + sc.dp(16),
            card.y + sc.dp(14),
            p.ink_primary,
            vc,
        );
        let hint_txt = self.tr("Bấm để ghim theo dõi", "Click to pin", "点击固定");
        let (hw, _) = self.measure(self.font_badge, hint_txt);
        self.draw_text_clipped(self.font_badge, hint_txt, card.x + card.w - sc.dp(16) - hw, card.y + sc.dp(16), p.ink_muted, vc);

        let pinned_id = self.settings.pinned_conversation_id.clone();
        let is_pinned = self.metrics.is_conv_pinned;
        let convs = self.quota_vm.get().conv_rows.clone();
        let list_top = card.y + sc.dp(44);
        let list_h = (card.y + card.h - list_top - sc.dp(12)).max(sc.dp(40));
        let list_clip = RectI::new(card.x + sc.dp(14), list_top, card.w - sc.dp(28), list_h);

        let row_h = sc.dp(32);
        let step = sc.dp(38);
        let total_h = (convs.len() as i32 * step - sc.dp(6)).max(0);
        self.quota_max_scroll = (total_h - list_clip.h).max(0);
        self.quota_scroll = self.quota_scroll.clamp(0, self.quota_max_scroll);

        let (live_tag, pin_tag) = (self.tr("LIVE", "LIVE", "实时"), self.tr("GHIM", "PIN", "固定"));
        let mut cy = list_clip.y - self.quota_scroll;
        for c in &convs {
            let row = RectI::new(list_clip.x, cy, list_clip.w, row_h);
            cy += step;
            if !inside(row, list_clip) {
                continue;
            }
            let active = c.active;
            let hov = row.contains(self.hover_pt.0, self.hover_pt.1);
            let bg = if active { p.bg_surface0 } else if hov { p.hover_row_bg } else { p.bg_base };
            let br = if active { p.border_control } else { p.border_subtle };
            self.with_pm(|pm| {
                fill_rr_border(pm, (row.x as f32, row.y as f32, row.w as f32, row.h as f32), sc.dpf(RAD_CTRL), bg, br);
            });

            let (tw, th) = self.measure(self.font_mono, &c.stats_list);
            let ty = row.y + ((row.h - th) / 2).max(1);
            self.draw_text_clipped(self.font_mono, &c.stats_list, row.x + row.w - sc.dp(10) - tw, ty, p.ink_muted, list_clip);

            let mut tx = row.x + sc.dp(10);
            if active {
                let tag = if is_pinned { pin_tag } else { live_tag };
                let (tbg, tfg) = if is_pinned { (p.warn_soft_bg, p.status_warn) } else { (p.accent_soft_bg, p.accent_soft_fg) };
                let pw = self.measure(self.font_badge, tag).0 + sc.dp(12);
                let pr = RectI::new(tx, row.y + sc.dp(7), pw, sc.dp(18));
                self.with_pm(|pm| fill_rr(pm, (pr.x as f32, pr.y as f32, pr.w as f32, pr.h as f32), sc.dpf(RAD_CTRL), tbg));
                self.draw_text_clipped(self.font_badge, tag, pr.x + sc.dp(6), pr.y + sc.dp(2), tfg, pr);
                tx = pr.x + pr.w + sc.dp(8);
            }
            let max_w = (row.x + row.w - sc.dp(18) - tw - tx).max(sc.dp(60));
            let title = self.truncate(self.font_small, &c.title, max_w);
            let (_, sth) = self.measure(self.font_small, &title);
            let fg = if active { p.ink_primary } else { p.ink_secondary };
            self.draw_text_clipped(self.font_small, &title, tx, row.y + ((row.h - sth) / 2).max(1), fg, list_clip);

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
                self.tr("Chưa tìm thấy phiên Antigravity nào.", "No Antigravity sessions found yet.", "尚未发现 Antigravity 会话。"),
                list_clip.x + sc.dp(2),
                list_clip.y + sc.dp(6),
                p.ink_muted,
                list_clip,
            );
        }
    }

    pub(in crate::ui::studio) fn draw_conv_popover_overlay(&mut self, bounds: RectI, p: ThemePalette) {
        let anchor = self.overlay.conv_popover_rect;
        if anchor.w <= 0 {
            return;
        }
        let sc = self.dpi_scale;
        let convs = self.quota_vm.get().conv_rows.clone();
        let (item_h, pad) = (sc.dp(28), sc.dp(6));
        let pop_w = anchor.w.max(sc.dp(300)).min((bounds.w - sc.dp(16)).max(200));
        let pop_h = (convs.len() as i32 + 1) * item_h + pad * 2;
        let pop = Self::clamp_popover(anchor, pop_w, pop_h, bounds, sc.dp(6));
        self.overlay.last_overlay_rect = Some(pop);
        self.with_pm(|pm| {
            let rf = (pop.x as f32, pop.y as f32, pop.w as f32, pop.h as f32);
            fill_rr_shadow(pm, rf, sc.dpf(RAD_CARD), 96);
            fill_rr_border(pm, rf, sc.dpf(RAD_CARD), p.bg_surface0, p.border_control);
        });
        self.zone(pop, HitCmd::Noop);
        let is_pinned = self.metrics.is_conv_pinned;
        let mut entries: Vec<(String, String, String, bool)> = Vec::with_capacity(convs.len() + 1);
        entries.push((
            String::new(),
            self.tr("● Tự động (theo phiên đang chạy)", "● Auto (follow active session)", "● 自动（跟随活动会话）").to_string(),
            String::new(),
            !is_pinned,
        ));
        for c in &convs {
            entries.push((c.id.clone(), c.title.clone(), c.stats_pop.clone(), c.pinned_selected));
        }
        for (idx, (id, title, stats, selected)) in entries.into_iter().enumerate() {
            let ir = RectI::new(pop.x + pad, pop.y + pad + idx as i32 * item_h, pop.w - pad * 2, item_h);
            let hov = ir.contains(self.hover_pt.0, self.hover_pt.1);
            if selected || hov {
                let bg = if selected { p.accent_soft_bg } else { p.hover_row_bg };
                self.with_pm(|pm| fill_rr(pm, (ir.x as f32, ir.y as f32, ir.w as f32, ir.h as f32), sc.dpf(RAD_CTRL), bg));
            }
            let (tw, th) = self.measure(self.font_mono, &stats);
            let ty = ir.y + ((ir.h - th) / 2).max(1);
            if tw > 0 {
                self.draw_text_clipped(self.font_mono, &stats, ir.x + ir.w - sc.dp(8) - tw, ty, p.ink_muted, bounds);
            }
            let prefix = if selected && !id.is_empty() { "✓ " } else { "" };
            let txt = self.truncate(self.font_small, &format!("{prefix}{title}"), ir.w - tw - sc.dp(28));
            let (_, sth) = self.measure(self.font_small, &txt);
            let fg = if selected { p.ink_primary } else { p.ink_secondary };
            self.draw_text_clipped(self.font_small, &txt, ir.x + sc.dp(8), ir.y + ((ir.h - sth) / 2).max(1), fg, bounds);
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
