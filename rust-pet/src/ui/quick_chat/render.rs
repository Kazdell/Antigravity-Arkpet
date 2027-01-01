use std::path::Path;

use tiny_skia::PixmapMut;

use crate::core::settings::ChatFeedMsg;
use crate::platform::gfx::{
    fill_circle, fill_rr, fill_rr_border,
    stroke_focus_ring, stroke_rr, RectI,
};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{CatppuccinFlavor, ThemePalette, UiAccent, RAD_CARD, RAD_CTRL, RAD_WINDOW};

use super::{ChatTargetMode, QuickChatWindow};


impl QuickChatWindow {
    fn palette(&self) -> ThemePalette {
        ThemePalette::for_theme(self.ui_theme, self.ui_accent)
    }

    fn render_chrome_top_buttons(&mut self, pm: &mut PixmapMut<'_>, p: &ThemePalette) {
        let (win_w, pad, btn, gap, top_y) = (
            self.win_w(),
            self.dp(14),
            self.dp(28),
            self.dp(4),
            self.dp(10),
        );
        let close_x = win_w - pad - btn;
        let ide_x = close_x - gap - btn;
        let copy_x = ide_x - gap - btn;
        (self.rects.copy, self.rects.open_ide, self.rects.close) = (
            RectI::new(copy_x, top_y, btn, btn),
            RectI::new(ide_x, top_y, btn, btn),
            RectI::new(close_x, top_y, btn, btn),
        );
        let rad = self.dpf(RAD_CTRL);
        let ico_sz = self.dpf(13.0);
        for (r, ico, is_cls) in [
            (self.rects.copy, IconKind::Copy, false),
            (self.rects.open_ide, IconKind::Code, false),
            (self.rects.close, IconKind::Close, true),
        ] {
            let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
            if hov {
                fill_rr(
                    pm,
                    (r.x as f32, r.y as f32, r.w as f32, r.h as f32),
                    rad,
                    if is_cls { p.err_bg } else { p.bg_surface1 },
                );
            }
            draw_icon(
                pm,
                ico,
                r.x as f32 + r.w as f32 * 0.5,
                r.y as f32 + r.h as f32 * 0.5,
                ico_sz,
                if hov { p.ink_primary } else { p.ink_secondary },
            );
        }
    }

    fn render_chrome_mode_tabs(&mut self, pm: &mut PixmapMut<'_>, p: &ThemePalette) {
        let (win_w, pad, tab_y, tab_h, gap) = (
            self.win_w(),
            self.dp(14),
            self.dp(44),
            self.dp(28),
            self.dp(6),
        );
        let avail = (win_w - pad * 2 - gap).max(self.dp(180));
        let w_pet = avail * 46 / 100;
        let w_code = avail - w_pet;
        (self.rects.mode_pet, self.rects.mode_code) = (
            RectI::new(pad, tab_y, w_pet, tab_h),
            RectI::new(pad + w_pet + gap, tab_y, w_code, tab_h),
        );
        let rad = self.dpf(RAD_CTRL);
        let ico_off_x = self.dpf(14.0);
        let ico_sz = self.dpf(12.5);
        for (rect, active, ico) in [
            (self.rects.mode_pet, self.mode == ChatTargetMode::PetChat, IconKind::Paw),
            (self.rects.mode_code, self.mode == ChatTargetMode::AntigravityCode, IconKind::Code),
        ] {
            let bg = if active {
                p.bg_mantle
            } else if rect.contains(self.hover_pt.0, self.hover_pt.1) {
                p.bg_surface1
            } else {
                p.bg_surface0
            };
            let br = if active { p.accent } else { p.border_subtle };
            fill_rr_border(pm, (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32), rad, bg, br);
            if active {
                fill_rr(
                    pm,
                    (rect.x as f32 + self.dpf(6.0), (rect.y + rect.h - self.dp(2)) as f32, (rect.w - self.dp(12)) as f32, self.dpf(2.0)),
                    0.0,
                    p.accent,
                );
            }
            draw_icon(
                pm,
                ico,
                rect.x as f32 + ico_off_x,
                rect.y as f32 + rect.h as f32 * 0.5,
                ico_sz,
                if active { p.accent } else { p.ink_secondary },
            );
        }
    }

    fn render_chrome_shapes(&mut self, pm: &mut PixmapMut<'_>, p: &ThemePalette) {
        let (win_w, win_h, pad) = (self.win_w(), self.win_h(), self.dp(14));
        fill_rr(pm, (0.0, 0.0, win_w as f32, win_h as f32), 0.0, p.bg_base);
        stroke_rr(
            pm,
            (0.5, 0.5, win_w as f32 - 1.0, win_h as f32 - 1.0),
            self.dpf(RAD_WINDOW),
            1.0,
            p.border_subtle,
        );
        fill_circle(
            pm,
            (pad + self.dp(5)) as f32,
            self.dpf(24.0),
            self.dpf(4.0),
            if self.busy { p.status_warn } else { p.status_ok },
        );
        self.render_chrome_top_buttons(pm, p);
        let conv_x = self.dp(30);
        let conv_w = (self.rects.copy.x - self.dp(8) - conv_x).max(self.dp(100));
        self.rects.conv = RectI::new(conv_x, self.dp(10), conv_w, self.dp(28));
        let conv_hov = self.rects.conv.contains(self.hover_pt.0, self.hover_pt.1);
        let conv_brd = if self.conv_open || conv_hov { p.accent } else { p.border_subtle };
        fill_rr_border(
            pm,
            (
                self.rects.conv.x as f32,
                self.rects.conv.y as f32,
                self.rects.conv.w as f32,
                self.rects.conv.h as f32,
            ),
            self.dpf(RAD_CTRL),
            p.bg_base,
            conv_brd,
        );
        draw_icon(
            pm,
            IconKind::Chevron(self.conv_open),
            (self.rects.conv.x + self.rects.conv.w) as f32 - self.dpf(12.0),
            self.rects.conv.y as f32 + self.rects.conv.h as f32 * 0.5,
            self.dpf(11.5),
            if self.conv_open { p.accent } else { p.ink_secondary },
        );
        fill_rr(
            pm,
            (
                self.rects.conv.x as f32,
                (self.rects.conv.y + self.dp(6)) as f32,
                self.dpf(2.0),
                self.dpf(16.0),
            ),
            0.0,
            p.accent,
        );
        self.render_chrome_mode_tabs(pm, p);
        let feed_y = self.dp(80);
        let feed_h = self.dp(if self.slash_open { 142 } else { 258 });
        self.rects.feed = RectI::new(pad, feed_y, win_w - pad * 2, feed_h);
        fill_rr_border(
            pm,
            (
                self.rects.feed.x as f32,
                self.rects.feed.y as f32,
                self.rects.feed.w as f32,
                self.rects.feed.h as f32,
            ),
            self.dpf(RAD_CARD),
            p.bg_mantle,
            p.border_subtle,
        );
    }

    fn render_composer_chips(&mut self, pm: &mut PixmapMut<'_>, p: &ThemePalette, chip_y: i32) {
        let (win_w, pad, chip_h, gap) = (self.win_w(), self.dp(14), self.dp(28), self.dp(5));
        let avail = (win_w - pad * 2 - gap * 5).max(self.dp(200));
        let w1 = avail * 14 / 100;
        let w2 = avail * 12 / 100;
        let w3 = avail * 13 / 100;
        let w4 = avail * 21 / 100;
        let w5 = avail * 16 / 100;
        let w6 = avail - (w1 + w2 + w3 + w4 + w5);
        let mut x = pad;
        self.rects.chip_attach = RectI::new(x, chip_y, w1, chip_h);
        x += w1 + gap;
        self.rects.chip_clip = RectI::new(x, chip_y, w2, chip_h);
        x += w2 + gap;
        self.rects.chip_clear = RectI::new(x, chip_y, w3, chip_h);
        x += w3 + gap;
        self.rects.chip_save_note = RectI::new(x, chip_y, w4, chip_h);
        x += w4 + gap;
        self.rects.chip_extra1 = RectI::new(x, chip_y, w5, chip_h);
        x += w5 + gap;
        self.rects.chip_extra2 = RectI::new(x, chip_y, w6, chip_h);
        let rad = self.dpf(RAD_CTRL);
        for r in [
            self.rects.chip_attach,
            self.rects.chip_clip,
            self.rects.chip_clear,
            self.rects.chip_save_note,
            self.rects.chip_extra1,
            self.rects.chip_extra2,
        ] {
            let bg = if r.contains(self.hover_pt.0, self.hover_pt.1) { p.bg_surface1 } else { p.bg_surface0 };
            fill_rr_border(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), rad, bg, p.border_subtle);
        }
    }

    fn render_attach_pills(&mut self, pm: &mut PixmapMut<'_>, p: &ThemePalette, py: i32) {
        self.rects.attach_pills.clear();
        let (win_w, pad, pill_w, pill_h, step) = (
            self.win_w(),
            self.dp(14),
            self.dp(74),
            self.dp(22),
            self.dp(80),
        );
        let rad = self.dpf(RAD_CTRL);
        let mut px = pad;
        for _ in &self.attached_files {
            if px + pill_w > win_w - pad {
                break;
            }
            let r = RectI::new(px, py, pill_w, pill_h);
            fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), rad, p.accent_soft_bg);
            self.rects.attach_pills.push(r);
            px += step;
        }
    }

    fn render_skill_popup(&mut self, pm: &mut PixmapMut<'_>, p: &ThemePalette, edit_y: i32) {
        self.rects.skill_rows.clear();
        if !self.slash_open || self.filtered_skills.is_empty() {
            return;
        }
        let (win_w, pad, row_h) = (self.win_w(), self.dp(14), self.dp(28));
        let rows = self.filtered_skills.len().min(6) as i32;
        let pop_h = rows * row_h + self.dp(8);
        let pop_y = edit_y - pop_h - self.dp(6);
        let pop_r = (pad as f32, pop_y as f32, (win_w - pad * 2) as f32, pop_h as f32);
        fill_rr(pm, pop_r, self.dpf(RAD_CARD), p.bg_mantle);
        stroke_rr(pm, pop_r, self.dpf(RAD_CARD), 1.0, p.accent_ring);
        let row_rad = self.dpf(RAD_CTRL);
        let row_x = self.dp(18);
        let row_w = win_w - self.dp(36);
        for i in 0..rows as usize {
            let r = RectI::new(row_x, pop_y + self.dp(4) + (i as i32) * row_h, row_w, row_h);
            if i == self.skill_sel {
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), row_rad, p.accent_soft_hov);
            }
            self.rects.skill_rows.push(r);
        }
    }

    fn render_composer_and_popups(&mut self, pm: &mut PixmapMut<'_>, p: &ThemePalette) {
        let (win_w, win_h, pad) = (self.win_w(), self.win_h(), self.dp(14));
        let edit_h = self.dp(if self.slash_open { 64 } else { 78 });
        let edit_y = win_h - self.dp(46) - edit_h - self.dp(6);
        let chip_y = (edit_y - self.dp(34)).max(self.rects.feed.y + self.rects.feed.h + self.dp(6));
        self.render_composer_chips(pm, p, chip_y);
        self.render_attach_pills(pm, p, self.rects.feed.y + self.rects.feed.h + self.dp(6));
        let comp_r = (
            pad as f32,
            (edit_y - self.dp(2)) as f32,
            (win_w - pad * 2) as f32,
            (edit_h + self.dp(4)) as f32,
        );
        let comp_rad = self.dpf(RAD_CTRL);
        fill_rr(pm, comp_r, comp_rad, p.bg_base);
        if self.edit_focused {
            stroke_focus_ring(pm, comp_r, comp_rad, self.dpi_scale);
        } else {
            stroke_rr(pm, comp_r, comp_rad, 1.0, p.border_control);
        }
        self.render_skill_popup(pm, p, edit_y);
        let (send_w, send_h) = (self.dp(108), self.dp(30));
        self.rects.send = RectI::new(win_w - pad - send_w, win_h - self.dp(38), send_w, send_h);
        let sr = (
            self.rects.send.x as f32,
            self.rects.send.y as f32,
            self.rects.send.w as f32,
            self.rects.send.h as f32,
        );
        let btn_rad = self.dpf(RAD_CTRL);
        if self.busy {
            fill_rr_border(pm, sr, btn_rad, p.err_bg, p.err_fg);
        } else {
            fill_rr(pm, sr, btn_rad, p.accent);
        }
    }

    fn render_header_and_modes_text(&mut self, p: &ThemePalette) {
        let cs = (self.win_w() as usize, self.win_h() as usize);
        let max_conv_w = (self.rects.conv.w - self.dp(44)).max(self.dp(80));
        let fallback = "Antigravity Quick Chat".to_string();
        let raw_label = match self.selected_conv_id.as_str() {
            "__new__" => format!("+ {}", self.tr("Hội thoại mới", "New chat", "新对话")),
            "__auto__" => {
                let t = self.conv_title_of(&self.active_conv_id).unwrap_or(fallback);
                format!("Auto · {t}")
            }
            id => self.conv_title_of(id).unwrap_or(fallback),
        };
        let conv_label = self.scratch.truncate(self.font_title, &raw_label, max_conv_w);
        let tab_y = self.rects.mode_pet.y + self.dp(6);
        let ico_pad = self.dp(24);
        for (font, txt, pos, col) in [
            (self.font_title, conv_label.as_str(), (self.rects.conv.x + self.dp(10), self.rects.conv.y + self.dp(5)), p.ink_primary),
            (
                self.font_small,
                "Pet Chat",
                (self.rects.mode_pet.x + ico_pad, tab_y),
                if self.mode == ChatTargetMode::PetChat { p.accent } else { p.ink_secondary },
            ),
            (
                self.font_small,
                "Antigravity",
                (self.rects.mode_code.x + ico_pad, tab_y),
                if self.mode == ChatTargetMode::AntigravityCode { p.accent } else { p.ink_secondary },
            ),
        ] {
            self.scratch.draw_text(&mut self.rgba, cs, font, txt, pos, col);
        }
    }

    fn render_rgba_frame(&mut self) {
        let p = self.palette();
        let (win_w, win_h) = (self.win_w(), self.win_h());
        let expected_len = (win_w * win_h * 4) as usize;
        if self.rgba.len() != expected_len {
            self.rgba.resize(expected_len, 0);
        }
        self.rgba.fill(0);
        let mut buf = std::mem::take(&mut self.rgba);
        if let Some(mut pm) = PixmapMut::from_bytes(&mut buf, win_w as u32, win_h as u32) {
            self.render_chrome_shapes(&mut pm, &p);
            self.render_composer_and_popups(&mut pm, &p);
        }
        self.rgba = buf;
        self.render_header_and_modes_text(&p);
        self.render_feed_text(&p);
        self.render_chips_and_footer_text(&p);
        self.render_conv_dropdown(&p);
    }

    pub(super) fn render_canvas(&mut self) {
        self.render_rgba_frame();
        let (win_w, win_h) = (self.win_w(), self.win_h());
        if self.surface.w != win_w || self.surface.h != win_h {
            self.surface = crate::platform::gfx::DibSurface::new(win_w, win_h);
        }
        self.surface.present_rgba(&self.rgba);
    }

    /// Renders a sample Quick Chat conversation off-screen to a PNG file for visual QA.
    pub fn dump_sample_png(
        &mut self,
        out_path: &Path,
        flavor: CatppuccinFlavor,
        accent: UiAccent,
        lang: &str,
    ) -> Result<(), String> {
        let saved = (
            self.ui_theme, self.ui_accent, std::mem::take(&mut self.lang),
            self.mode, std::mem::take(&mut self.status_text), self.busy, self.feed_scroll,
            self.conv_open, self.slash_open, self.edit_focused, self.hover_pt,
            std::mem::take(&mut self.pet_messages), std::mem::take(&mut self.attached_files),
            std::mem::take(&mut self.rgba),
        );
        self.ui_theme = flavor;
        self.ui_accent = accent;
        self.lang = lang.to_string();
        self.mode = ChatTargetMode::PetChat;
        self.status_text = "Ready".to_string();
        self.busy = false;
        self.feed_scroll = 0;
        self.conv_open = false;
        self.slash_open = false;
        self.edit_focused = true;
        self.hover_pt = (-1, -1);
        self.pet_messages = vec![
            ChatFeedMsg { role: "user".into(), text: "Tóm tắt tiến độ UI-4 giúp mình nhé.".into(), ts: 0.0 },
            ChatFeedMsg { role: "assistant".into(), text: "Hover Dock và Quick Chat đã chuyển sang Catppuccin 4-flavor.".into(), ts: 0.0 },
        ];
        self.render_rgba_frame();
        let (w, h) = (self.win_w() as u32, self.win_h() as u32);
        let res = (|| {
            if let Some(parent) = out_path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
                }
            }
            let png = crate::platform::desktop_ctl::capture::encode_rgba_png(&self.rgba, w, h)
                .map_err(|e| format!("encode_rgba_png failed: {e}"))?;
            std::fs::write(out_path, png).map_err(|e| format!("write failed: {e}"))
        })();
        (
            self.ui_theme, self.ui_accent, self.lang,
            self.mode, self.status_text, self.busy, self.feed_scroll,
            self.conv_open, self.slash_open, self.edit_focused, self.hover_pt,
            self.pet_messages, self.attached_files, self.rgba,
        ) = saved;
        res
    }
}

