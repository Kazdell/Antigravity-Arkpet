use crate::core::settings::{CatppuccinFlavor, ThemeMode, UiAccent};
use crate::platform::gfx::{draw_divider_1px, fill_circle, fill_rr, fill_rr_border, stroke_rr, RectI};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{ThemePalette, RAD_CARD, RAD_CTRL};

use super::super::{HitCmd, StudioWindow};

const CMD_PALETTE_MAX_ROWS: usize = 8;

#[derive(Debug, Clone)]
pub(in crate::ui::studio) struct CmdPaletteEntry {
    pub label: String,
    pub action: HitCmd,
}

impl StudioWindow {
    pub(in crate::ui::studio) fn draw_theme_dropdown(&mut self, anchor: RectI) {
        let s = self.dpi_scale;
        let p = self.palette();

        let cur_mode = self.settings.effective_theme_mode();
        let active_theme = self.effective_theme();
        let presets: &[CatppuccinFlavor] = if active_theme.is_dark() {
            &CatppuccinFlavor::DARK_PRESETS
        } else {
            &CatppuccinFlavor::LIGHT_PRESETS
        };

        let drop_w = s.dp(276);
        let pad = s.dp(8);
        let sec_h = s.dp(17);
        let mode_h = s.dp(26);
        let row_h = s.dp(27);
        let preset_list_h = row_h * presets.len() as i32;
        let chip_h = s.dp(28);
        let drop_h = pad
            + sec_h + s.dp(4) + mode_h
            + s.dp(6) + 1 + s.dp(6)
            + sec_h + s.dp(4) + preset_list_h
            + s.dp(6) + 1 + s.dp(6)
            + sec_h + s.dp(4) + chip_h
            + pad;
        let align_anchor = RectI::new(anchor.x + anchor.w - drop_w, anchor.y, drop_w, anchor.h);
        let drop_r = Self::clamp_popover(align_anchor, drop_w, drop_h, RectI::new(0, 0, self.win_w, self.win_h), s.dp(8));
        let (dx, dy) = (drop_r.x, drop_r.y);
        self.overlay.last_overlay_rect = Some(drop_r);

        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (drop_r.x as f32, drop_r.y as f32, drop_r.w as f32, drop_r.h as f32),
                s.dpf(RAD_CARD),
                p.bg_mantle,
                p.border_control,
            );
        });
        self.zone(drop_r, HitCmd::Noop);

        // Section 1: Appearance mode (Dark | Light | System)
        let mut cy = dy + pad;
        let mode_hdr = self.tr("CHẾ ĐỘ", "APPEARANCE", "外观模式");
        let (_, mhdr_h) = self.measure(self.font_badge, mode_hdr);
        self.draw_text_clipped(self.font_badge, mode_hdr, dx + pad + s.dp(4), cy + (sec_h - mhdr_h) / 2, p.ink_muted, drop_r);
        cy += sec_h + s.dp(4);

        let gap = s.dp(5);
        let seg_w = (drop_w - pad * 2 - gap * 2) / 3;
        let modes = [
            (ThemeMode::Dark, self.tr("Tối", "Dark", "深色")),
            (ThemeMode::Light, self.tr("Sáng", "Light", "浅色")),
            (ThemeMode::System, self.tr("Theo máy", "System", "跟随系统")),
        ];
        for (i, (mode, lbl)) in modes.into_iter().enumerate() {
            let mr = RectI::new(dx + pad + i as i32 * (seg_w + gap), cy, seg_w, mode_h);
            let act = cur_mode == mode;
            let hov = mr.contains(self.hover_pt.0, self.hover_pt.1);
            self.with_pm(|pm| {
                let bg = if act { p.accent_soft_bg } else if hov { p.bg_surface0 } else { p.bg_base };
                let brd = if act { p.border_control } else { p.border_subtle };
                fill_rr_border(pm, (mr.x as f32, mr.y as f32, mr.w as f32, mr.h as f32), s.dpf(RAD_CTRL), bg, brd);
            });
            let (lw, lh) = self.measure(self.font_badge, lbl);
            self.draw_text_clipped(
                self.font_badge,
                lbl,
                mr.x + (mr.w - lw) / 2,
                mr.y + (mr.h - lh) / 2,
                if act { p.accent_soft_fg } else { p.ink_secondary },
                mr,
            );
            self.zone(mr, HitCmd::SetThemeMode(mode));
        }

        cy += mode_h + s.dp(6);
        let div1 = cy as f32;
        self.with_pm(|pm| {
            draw_divider_1px(pm, (dx as f32 + s.dpf(10.0), div1), ((dx + drop_w) as f32 - s.dpf(10.0), div1), p.border_subtle);
        });
        cy += 1 + s.dp(6);

        // Section 2: Theme presets for current dark/light polarity
        let sys_hint = if cur_mode == ThemeMode::System {
            if self.os_dark_mode { " (Windows: Dark)" } else { " (Windows: Light)" }
        } else {
            ""
        };
        let preset_hdr = format!(
            "{}{sys_hint}",
            if active_theme.is_dark() {
                self.tr("CHỦ ĐỀ TỐI", "DARK THEMES", "深色主题")
            } else {
                self.tr("CHỦ ĐỀ SÁNG", "LIGHT THEMES", "浅色主题")
            }
        );
        let (_, hdr_h) = self.measure(self.font_badge, &preset_hdr);
        self.draw_text_clipped(self.font_badge, &preset_hdr, dx + pad + s.dp(4), cy + (sec_h - hdr_h) / 2, p.ink_muted, drop_r);
        cy += sec_h + s.dp(4);

        for &flavor in presets {
            let rr = RectI::new(dx + s.dp(6), cy, drop_w - s.dp(12), row_h);
            let active = active_theme == flavor;
            let hov = rr.contains(self.hover_pt.0, self.hover_pt.1);
            let fp = ThemePalette::for_theme(flavor, UiAccent::Auto);
            self.with_pm(|pm| {
                if active || hov {
                    fill_rr(pm, (rr.x as f32, rr.y as f32, rr.w as f32, rr.h as f32), s.dpf(RAD_CTRL), p.bg_surface0);
                }
                let cy_f = rr.y as f32 + rr.h as f32 * 0.5;
                fill_circle(pm, rr.x as f32 + s.dpf(13.0), cy_f, s.dpf(5.5), fp.bg_base);
                stroke_rr(pm, (rr.x as f32 + s.dpf(7.5), cy_f - s.dpf(5.5), s.dpf(11.0), s.dpf(11.0)), s.dpf(5.5), 1.0, p.border_control);
                fill_circle(pm, rr.x as f32 + s.dpf(23.0), cy_f, s.dpf(3.2), fp.accent);
                if active {
                    draw_icon(pm, IconKind::Check, rr.x as f32 + rr.w as f32 - s.dpf(14.0), cy_f, s.dpf(12.0), p.accent);
                }
            });
            let (_, th) = self.measure(self.font_small, flavor.label());
            self.draw_text_clipped(
                self.font_small,
                flavor.label(),
                rr.x + s.dp(34),
                rr.y + (rr.h - th) / 2,
                if active { p.ink_primary } else { p.ink_secondary },
                rr,
            );
            self.zone(rr, HitCmd::SetThemeFlavor(flavor));
            cy += row_h;
        }

        cy += s.dp(6);
        let div2 = cy as f32;
        self.with_pm(|pm| {
            draw_divider_1px(pm, (dx as f32 + s.dpf(10.0), div2), ((dx + drop_w) as f32 - s.dpf(10.0), div2), p.border_subtle);
        });
        cy += 1 + s.dp(6);

        // Section 3: Accent override (Auto=Theme | Mauve | Lavender | Peach)
        let acc_hdr = self.tr("MÀU NHẤN", "ACCENT", "强调色");
        let (_, ahdr_h) = self.measure(self.font_badge, acc_hdr);
        self.draw_text_clipped(self.font_badge, acc_hdr, dx + pad + s.dp(4), cy + (sec_h - ahdr_h) / 2, p.ink_muted, drop_r);
        cy += sec_h + s.dp(4);

        let agap = s.dp(4);
        let chip_w = (drop_w - pad * 2 - agap * 3) / 4;
        for (i, accent) in UiAccent::ALL.iter().enumerate() {
            let cx = dx + pad + i as i32 * (chip_w + agap);
            let cr = RectI::new(cx, cy, chip_w, chip_h);
            let active = self.settings.ui_accent == *accent;
            let hov = cr.contains(self.hover_pt.0, self.hover_pt.1);
            let sw_col = ThemePalette::for_theme(active_theme, *accent).accent;
            self.with_pm(|pm| {
                let bg = if active { p.accent_soft_bg } else if hov { p.bg_surface0 } else { p.bg_base };
                let brd = if active { p.border_control } else { p.border_subtle };
                fill_rr_border(pm, (cr.x as f32, cr.y as f32, cr.w as f32, cr.h as f32), s.dpf(RAD_CTRL), bg, brd);
                fill_circle(pm, cr.x as f32 + s.dpf(9.0), cr.y as f32 + cr.h as f32 * 0.5, s.dpf(3.8), sw_col);
            });
            let lbl = accent.label();
            let tr_lbl = self.truncate(self.font_badge, lbl, cr.w - s.dp(18));
            let (_, th) = self.measure(self.font_badge, &tr_lbl);
            self.draw_text_clipped(
                self.font_badge,
                &tr_lbl,
                cr.x + s.dp(16),
                cr.y + (cr.h - th) / 2,
                if active { p.ink_primary } else { p.ink_secondary },
                cr,
            );
            self.zone(cr, HitCmd::SetThemeAccent(*accent));
        }
    }

    pub(in crate::ui::studio) fn draw_cmd_palette(&mut self, entries: &[CmdPaletteEntry]) {
        let s = self.dpi_scale;
        let p = self.palette();
        let scrim = [p.bg_crust[0], p.bg_crust[1], p.bg_crust[2], 110];
        let (ww, wh) = (self.win_w, self.win_h);
        self.with_pm(|pm| {
            fill_rr(pm, (0.0, 0.0, ww as f32, wh as f32), 0.0, scrim);
        });

        let vis_count = entries.len().min(CMD_PALETTE_MAX_ROWS);
        let row_h = s.dp(34);
        let input_h = s.dp(42);
        let list_h = if vis_count == 0 { s.dp(52) } else { vis_count as i32 * row_h + s.dp(8) };
        let cw = s.dp(480).min((self.win_w - s.dp(32)).max(s.dp(240)));
        let ch = input_h + 1 + list_h;
        let cx = (self.win_w - cw) / 2;
        let cy = s.dp(64);
        let card_r = RectI::new(cx, cy, cw, ch);
        self.overlay.last_overlay_rect = Some(card_r);

        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (card_r.x as f32, card_r.y as f32, card_r.w as f32, card_r.h as f32),
                s.dpf(RAD_CARD),
                p.bg_mantle,
                p.border_control,
            );
            draw_icon(
                pm,
                IconKind::Search,
                cx as f32 + s.dpf(18.0),
                cy as f32 + input_h as f32 * 0.5,
                s.dpf(14.0),
                p.ink_muted,
            );
            draw_divider_1px(
                pm,
                (cx as f32, (cy + input_h) as f32),
                ((cx + cw) as f32, (cy + input_h) as f32),
                p.border_subtle,
            );
        });
        self.zone(card_r, HitCmd::Noop);

        // Query input line with caret + placeholder
        let esc_lbl = "Esc";
        let (ew, eh) = self.measure(self.font_mono, esc_lbl);
        let esc_r = RectI::new(cx + cw - ew - s.dp(22), cy + (input_h - (eh + s.dp(4))) / 2, ew + s.dp(10), eh + s.dp(4));
        self.with_pm(|pm| {
            fill_rr_border(pm, (esc_r.x as f32, esc_r.y as f32, esc_r.w as f32, esc_r.h as f32), s.dpf(3.0), p.bg_surface0, p.border_subtle);
        });
        self.draw_text(self.font_mono, esc_lbl, esc_r.x + s.dp(5), esc_r.y + s.dp(2), p.ink_muted);

        let q_area = RectI::new(cx + s.dp(34), cy, (esc_r.x - (cx + s.dp(40))).max(40), input_h);
        if self.overlay.cmd_palette_query.is_empty() {
            let ph = self.tr("Gõ lệnh, tab hoặc chủ đề...", "Type a command, tab, or theme...", "输入命令、标签页或主题...");
            let (_, th) = self.measure(self.font_body, ph);
            self.draw_text_clipped(self.font_body, ph, q_area.x, cy + (input_h - th) / 2, p.ink_muted, q_area);
        } else {
            let q_disp = format!("{}|", self.overlay.cmd_palette_query);
            let (_, th) = self.measure(self.font_body, &q_disp);
            self.draw_text_clipped(self.font_body, &q_disp, q_area.x, cy + (input_h - th) / 2, p.ink_primary, q_area);
        }

        if entries.is_empty() {
            let empty = self.tr("Không tìm thấy lệnh phù hợp", "No matching commands", "未找到匹配命令");
            let (mw, mh) = self.measure(self.font_small, empty);
            self.draw_text_clipped(
                self.font_small,
                empty,
                cx + (cw - mw) / 2,
                cy + input_h + 1 + (list_h - mh) / 2,
                p.ink_muted,
                card_r,
            );
            return;
        }

        let sel = self.overlay.cmd_palette_sel.min(entries.len() - 1);
        let start = if sel >= CMD_PALETTE_MAX_ROWS {
            sel + 1 - CMD_PALETTE_MAX_ROWS
        } else {
            0
        };
        for (vi, (idx, entry)) in entries.iter().enumerate().skip(start).take(CMD_PALETTE_MAX_ROWS).enumerate() {
            let ry = cy + input_h + 1 + s.dp(4) + vi as i32 * row_h;
            let rr = RectI::new(cx + s.dp(6), ry, cw - s.dp(12), row_h - s.dp(2));
            let is_sel = idx == sel;
            let hov = rr.contains(self.hover_pt.0, self.hover_pt.1);
            self.with_pm(|pm| {
                let r_f = (rr.x as f32, rr.y as f32, rr.w as f32, rr.h as f32);
                if is_sel {
                    fill_rr_border(pm, r_f, s.dpf(RAD_CTRL), p.accent_soft_bg, p.border_subtle);
                } else if hov {
                    fill_rr(pm, r_f, s.dpf(RAD_CTRL), p.bg_surface0);
                }
            });
            let lbl_tr = self.truncate(self.font_body, &entry.label, rr.w - s.dp(24));
            let (_, lh) = self.measure(self.font_body, &lbl_tr);
            self.draw_text_clipped(
                self.font_body,
                &lbl_tr,
                rr.x + s.dp(14),
                rr.y + (rr.h - lh) / 2,
                if is_sel { p.ink_primary } else { p.ink_secondary },
                rr,
            );
            self.zone(rr, HitCmd::ExecCmdPalette(idx));
        }
    }
}

impl StudioWindow {
pub(in crate::ui::studio) fn active_workspace_preset_idx(
    s: &crate::core::settings::PetSettings,
) -> Option<u8> {
    if s.ghost_mode && s.desktop_hud_style == "off" && !s.ram_alert_enabled {
        Some(0)
    } else if s.ghost_mode && s.desktop_size <= 112 && s.ram_alert_enabled && s.ram_alert_used_pct == 85 {
        Some(2)
    } else if !s.ghost_mode && s.ram_alert_enabled && s.desktop_hud_style != "off" {
        Some(1)
    } else {
        None
    }
}

    /// 1-Click Workspace Preset Popover wired to real `PetSettings` (M-UI-01).
    pub(in crate::ui::studio) fn draw_preset_popover(&mut self, anchor: RectI) {
        use super::super::ShellCmd;
        let s = self.dpi_scale;
        let p = self.palette();
        let drop_w = s.dp(248);
        let pad = s.dp(10);
        let hdr_h = s.dp(24);
        let row_h = s.dp(42);
        let drop_h = pad + hdr_h + s.dp(6) + row_h * 3 + s.dp(4) * 2 + pad;
        let align_anchor = RectI::new(anchor.x + anchor.w - drop_w, anchor.y, drop_w, anchor.h);
        let drop_r = Self::clamp_popover(align_anchor, drop_w, drop_h, RectI::new(0, 0, self.win_w, self.win_h), s.dp(8));
        let (dx, dy) = (drop_r.x, drop_r.y);
        self.overlay.last_overlay_rect = Some(drop_r);
        self.with_pm(|pm| {
            fill_rr_border(pm, (drop_r.x as f32, drop_r.y as f32, drop_r.w as f32, drop_r.h as f32), s.dpf(RAD_CARD), p.bg_mantle, p.border_control);
        });
        self.zone(drop_r, HitCmd::Noop);

        let title = self.tr("Preset 1 chạm", "1-Click Presets", "一键预设");
        let (_, th) = self.measure(self.font_h2, title);
        self.draw_text_clipped(self.font_h2, title, dx + pad, dy + pad + (hdr_h - th) / 2, p.ink_primary, drop_r);

        let active_idx = Self::active_workspace_preset_idx(&self.settings);
        let presets = [
            (
                self.tr("Yên tĩnh", "Quiet Focus", "安静专注"),
                self.tr("Ghost Mode, tắt HUD & cảnh báo RAM", "Ghost Mode, HUD & RAM alerts off", "穿透模式，关闭 HUD 与内存提醒"),
            ),
            (
                self.tr("AI Hub", "AI Hub", "AI 中心"),
                self.tr("Hiện Pet, bật cảnh báo RAM & HUD", "Show Pet, enable RAM alerts & HUD", "显示宠物，启用内存提醒与 HUD"),
            ),
            (
                self.tr("Game nhẹ", "Game Light", "轻量游戏"),
                self.tr("Ghost Mode, Pet 112px, cảnh báo 85%", "Ghost Mode, 112px Pet, 85% alert", "穿透模式、112px 宠物、85% 提醒"),
            ),
        ];
        let mut cy = dy + pad + hdr_h + s.dp(6);
        for (i, (name, desc)) in presets.iter().enumerate() {
            let rr = RectI::new(dx + pad, cy, drop_w - pad * 2, row_h);
            let is_act = active_idx == Some(i as u8);
            let hov = rr.contains(self.hover_pt.0, self.hover_pt.1);
            self.with_pm(|pm| {
                let bg = if is_act { p.bg_surface0 } else if hov { p.hover_row_bg } else { p.bg_base };
                fill_rr_border(pm, (rr.x as f32, rr.y as f32, rr.w as f32, rr.h as f32), s.dpf(RAD_CTRL), bg, p.border_subtle);
            });
            self.draw_text_clipped(self.font_body, name, rr.x + s.dp(10), rr.y + s.dp(5), if is_act { p.accent } else { p.ink_primary }, rr);
            let d_tr = self.truncate(self.font_small, desc, rr.w - s.dp(20));
            self.draw_text_clipped(self.font_small, &d_tr, rr.x + s.dp(10), rr.y + s.dp(22), p.ink_muted, rr);
            self.zone(rr, HitCmd::Shell(ShellCmd::ApplyWorkspacePreset(i as u8)));
            cy += row_h + s.dp(4);
        }
    }

pub(in crate::ui::studio) fn filter_cmd_entries(
    entries: Vec<CmdPaletteEntry>,
    query: &str,
) -> Vec<CmdPaletteEntry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return entries;
    }
    entries
        .into_iter()
        .filter(|e| e.label.to_lowercase().contains(&q))
        .collect()
}

    pub(in crate::ui::studio) fn next_language_code(cur: &str) -> &'static str {
        match cur {
            "vi" => "en",
            "en" => "zh",
            _ => "vi",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CmdPaletteEntry;
    use crate::ui::studio::StudioWindow;
    use crate::ui::studio::HitCmd;

    fn sample_entries() -> Vec<CmdPaletteEntry> {
        vec![
            CmdPaletteEntry { label: "Go to: Character Catalog".into(), action: HitCmd::Noop },
            CmdPaletteEntry { label: "Theme: Mocha".into(), action: HitCmd::Noop },
            CmdPaletteEntry { label: "Theme: Latte".into(), action: HitCmd::Noop },
            CmdPaletteEntry { label: "Enable DEV Mode".into(), action: HitCmd::ToggleDevMode },
        ]
    }

    #[test]
    fn cmd_palette_filter_empty_returns_all() {
        let out = StudioWindow::filter_cmd_entries(sample_entries(), "   ");
        assert_eq!(out.len(), 4);
    }

    #[test]
    fn cmd_palette_filter_case_insensitive_substring() {
        let out = StudioWindow::filter_cmd_entries(sample_entries(), "lAtTe");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].label, "Theme: Latte");

        let dev = StudioWindow::filter_cmd_entries(sample_entries(), "dev");
        assert_eq!(dev.len(), 1);
        assert!(matches!(dev[0].action, HitCmd::ToggleDevMode));
    }

    #[test]
    fn cmd_palette_filter_no_match_is_empty() {
        let out = StudioWindow::filter_cmd_entries(sample_entries(), "nonexistent-xyz");
        assert!(out.is_empty());
    }

    #[test]
    fn next_language_code_cycles_vi_en_zh() {
        assert_eq!(StudioWindow::next_language_code("vi"), "en");
        assert_eq!(StudioWindow::next_language_code("en"), "zh");
        assert_eq!(StudioWindow::next_language_code("zh"), "vi");
        assert_eq!(StudioWindow::next_language_code("unknown"), "vi");
    }
}