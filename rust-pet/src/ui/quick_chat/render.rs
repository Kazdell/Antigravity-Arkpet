use std::path::Path;

use tiny_skia::PixmapMut;
use windows_sys::Win32::Graphics::Gdi::HFONT;

use crate::core::settings::ChatFeedMsg;
use crate::platform::gfx::{
    draw_divider_1px, draw_prts_panel, fill_circle, fill_rr, fill_rr_border, fill_rr_shadow,
    stroke_focus_ring, stroke_rr, RectI,
};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{CatppuccinFlavor, DpiScale, ThemePalette, UiAccent, RAD_CARD, RAD_CTRL, RAD_WINDOW};

use super::{ChatTargetMode, QuickChatWindow};

#[derive(Default)]
pub(super) struct HitRects {
    pub close: RectI,
    pub copy: RectI,
    pub open_ide: RectI,
    pub conv: RectI,
    pub conv_rows: Vec<(RectI, String)>,
    pub mode_pet: RectI,
    pub mode_code: RectI,
    pub feed: RectI,
    pub chip_attach: RectI,
    pub chip_clip: RectI,
    pub chip_clear: RectI,
    pub chip_save_note: RectI,
    pub chip_extra1: RectI,
    pub chip_extra2: RectI,
    pub send: RectI,
    pub attach_pills: Vec<RectI>,
    pub skill_rows: Vec<RectI>,
}

impl QuickChatWindow {
    fn wrap_paragraph(&self, font: HFONT, para: &str, max_w: i32, out: &mut Vec<String>) {
        if para.trim().is_empty() {
            out.push(String::new());
            return;
        }
        let mut cur = String::new();
        for word in para.split_whitespace() {
            let cand = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if self.scratch.measure(font, &cand).0 <= max_w {
                cur = cand;
                continue;
            }
            if !cur.is_empty() {
                out.push(cur);
            }
            cur = word.to_string();
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }

    fn wrap_text(&self, font: HFONT, text: &str, max_w: i32) -> Vec<String> {
        let mut lines = Vec::new();
        for para in text.lines() {
            self.wrap_paragraph(font, para, max_w, &mut lines);
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        lines
    }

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
        draw_prts_panel(
            pm,
            (
                self.rects.feed.x as f32,
                self.rects.feed.y as f32,
                self.rects.feed.w as f32,
                self.rects.feed.h as f32,
            ),
            self.dpf(RAD_CARD),
            DpiScale(self.dpf(1.0)),
            p.bg_mantle,
            p.border_subtle,
            p.accent,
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

    fn conv_title_of(&self, id: &str) -> Option<String> {
        let c = self.recent_conversations.iter().find(|c| c.id == id)?;
        let clean = sanitize_display_title(&c.title);
        let stripped = clean
            .strip_prefix("TASK:")
            .or_else(|| clean.strip_prefix("TASK :"))
            .map(str::trim_start)
            .filter(|s| !s.is_empty())
            .unwrap_or(&clean);
        Some(stripped.to_string())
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

    fn draw_feed_line_if_visible(
        &mut self,
        cs: (usize, usize),
        fr: RectI,
        font: HFONT,
        text: &str,
        fy: i32,
        col: [u8; 4],
    ) {
        if fy >= fr.y + self.dp(4) && fy < fr.y + fr.h - self.dp(16) {
            let x = fr.x + self.dp(10);
            self.scratch.draw_text(&mut self.rgba, cs, font, text, (x, fy), col);
        }
    }

    fn render_feed_message(&mut self, cs: (usize, usize), fr: RectI, p: &ThemePalette, msg: &ChatFeedMsg, fy: &mut i32) {
        let is_user = msg.role == "user";
        let tag_col = if is_user { p.accent_soft_fg } else { p.status_ok };
        let tag_lbl = if is_user {
            self.tr("Bạn", "You", "你")
        } else if self.mode == ChatTargetMode::PetChat {
            "Pet Chat"
        } else {
            "Antigravity"
        };
        let line_step = self.dp(17);
        let lines = self.wrap_text(self.font_body, &msg.text, fr.w - self.dp(24));
        self.draw_feed_line_if_visible(cs, fr, self.font_small, tag_lbl, *fy, tag_col);
        *fy += line_step;
        for line in lines.iter().take(6) {
            self.draw_feed_line_if_visible(cs, fr, self.font_body, line, *fy, p.ink_primary);
            *fy += line_step;
        }
        *fy += self.dp(4);
        let div_y = *fy;
        if div_y >= fr.y + self.dp(6) && div_y < fr.y + fr.h - self.dp(6) {
            let (win_w, win_h, pad10) = (self.win_w() as u32, self.win_h() as u32, self.dp(10));
            if let Some(mut pm) = PixmapMut::from_bytes(&mut self.rgba, win_w, win_h) {
                draw_divider_1px(
                    &mut pm,
                    ((fr.x + pad10) as f32, div_y as f32),
                    ((fr.x + fr.w - pad10) as f32, div_y as f32),
                    p.border_subtle,
                );
            }
        }
        *fy += self.dp(6);
    }

    fn render_feed_text(&mut self, p: &ThemePalette) {
        let (cs, fr) = ((self.win_w() as usize, self.win_h() as usize), self.rects.feed);
        let mut fy = fr.y + self.dp(8) - self.feed_scroll;
        let msgs = self.active_messages().to_vec();
        if msgs.is_empty() {
            let (l1, l2) = if self.mode == ChatTargetMode::PetChat {
                (
                    self.tr("Nhập tin nhắn hoặc gõ /note, /remind, /timer", "Type a message or use /note, /remind, /timer", "输入消息或使用 /note, /remind, /timer"),
                    self.tr("Enter để gửi · Shift+Enter xuống dòng", "Enter to send · Shift+Enter for newline", "Enter 发送 · Shift+Enter 换行"),
                )
            } else {
                (
                    self.tr("Enter để gửi tới Antigravity · gõ / chọn skill", "Enter to send to Antigravity · type / for skills", "Enter 发送给 Antigravity · 输入 / 选择技能"),
                    self.tr("Đính kèm file bằng nút ghim", "Attach files with the clip button", "使用回形针按钮添加附件"),
                )
            };
            let step = self.dp(20);
            let y0 = fr.y + fr.h / 2 - step;
            for (i, t) in [l1, l2].into_iter().enumerate() {
                let s = self.scratch.truncate(self.font_small, t, fr.w - self.dp(16));
                let w = self.scratch.measure(self.font_small, &s).0;
                let x = fr.x + ((fr.w - w) / 2).max(self.dp(8));
                self.scratch.draw_text(&mut self.rgba, cs, self.font_small, &s, (x, y0 + step * i as i32), p.ink_muted);
            }
            return;
        }
        for msg in msgs.iter().rev().take(8).rev() {
            self.render_feed_message(cs, fr, p, msg, &mut fy);
        }
    }

    fn render_attach_pill_labels(&mut self, cs: (usize, usize), p: &ThemePalette) {
        let (pad_x, pad_y, pad_w) = (self.dp(4), self.dp(3), self.dp(8));
        for (idx, r) in self.rects.attach_pills.clone().iter().enumerate() {
            let Some(fp) = self.attached_files.get(idx) else {
                continue;
            };
            let name = Path::new(fp).file_name().and_then(|s| s.to_str()).unwrap_or(fp);
            let lbl = self.scratch.truncate(self.font_small, &format!("{name} ×"), r.w - pad_w);
            self.scratch.draw_text(&mut self.rgba, cs, self.font_small, &lbl, (r.x + pad_x, r.y + pad_y), p.accent_soft_fg);
        }
    }

    fn render_skill_row_labels(&mut self, cs: (usize, usize), p: &ThemePalette) {
        let (pad_x, pad_y, pad_w) = (self.dp(8), self.dp(6), self.dp(16));
        for (idx, r) in self.rects.skill_rows.clone().iter().enumerate() {
            let Some((name, desc)) = self.filtered_skills.get(idx) else {
                continue;
            };
            let text = if desc.is_empty() { format!("/{name}") } else { format!("/{name}  {desc}") };
            let lbl = self.scratch.truncate(self.font_small, &text, r.w - pad_w);
            self.scratch.draw_text(&mut self.rgba, cs, self.font_small, &lbl, (r.x + pad_x, r.y + pad_y), p.ink_primary);
        }
    }

    fn render_chips_and_footer_text(&mut self, p: &ThemePalette) {
        let (win_w, win_h) = (self.win_w(), self.win_h());
        let cs = (win_w as usize, win_h as usize);
        let cy = self.rects.chip_attach.y + self.dp(6);
        let (e1_lbl, e1_mono) = match self.mode {
            ChatTargetMode::PetChat => ("/note", true),
            ChatTargetMode::AntigravityCode => ("/compact", true),
        };
        let (e2_lbl, e2_mono) = match self.mode {
            ChatTargetMode::PetChat => ("/remind", true),
            ChatTargetMode::AntigravityCode => (self.tr("Tiếp tục", "Continue", "继续"), false),
        };
        for (font, txt, rect) in [
            (self.font_small, "+ File", self.rects.chip_attach),
            (self.font_small, "Clip", self.rects.chip_clip),
            (self.font_small, self.tr("Xóa", "Clear", "清空"), self.rects.chip_clear),
            (self.font_small, self.tr("Lưu Note", "Save Note", "存笔记"), self.rects.chip_save_note),
            (if e1_mono { self.font_mono } else { self.font_small }, e1_lbl, self.rects.chip_extra1),
            (if e2_mono { self.font_mono } else { self.font_small }, e2_lbl, self.rects.chip_extra2),
        ] {
            let (tw, _) = self.scratch.measure(font, txt);
            let tx = rect.x + ((rect.w - tw) / 2).max(self.dp(4));
            self.scratch.draw_text(&mut self.rgba, cs, font, txt, (tx, cy), p.ink_secondary);
        }
        self.render_attach_pill_labels(cs, p);
        if self.slash_open {
            self.render_skill_row_labels(cs, p);
        }
        let raw_st = if self.status_text.trim().is_empty() {
            if self.busy { "Streaming..." } else { "Ready" }
        } else {
            self.status_text.as_str()
        };
        let st_lbl = self.scratch.truncate(self.font_small, raw_st, win_w - self.dp(146));
        let (st_x, st_y) = (self.dp(14), win_h - self.dp(30));
        self.scratch.draw_text(&mut self.rgba, cs, self.font_small, &st_lbl, (st_x, st_y), p.ink_muted);
        let send_lbl = if self.busy {
            self.tr("Đang gửi...", "Sending...", "发送中...")
        } else {
            match self.mode {
                ChatTargetMode::PetChat => self.tr("Gửi Pet", "Ask Pet", "问宠物"),
                ChatTargetMode::AntigravityCode => self.tr("Gửi Code", "Send Code", "发送指令"),
            }
        };
        let (sw, _) = self.scratch.measure(self.font_small, send_lbl);
        let send_off_x = ((self.rects.send.w - sw) / 2).max(self.dp(6));
        let send_off_y = self.dp(7);
        let send_fg = if self.busy { p.err_fg } else { p.ink_on_accent };
        self.scratch.draw_text(
            &mut self.rgba,
            cs,
            self.font_small,
            send_lbl,
            (self.rects.send.x + send_off_x, self.rects.send.y + send_off_y),
            send_fg,
        );
    }

    fn render_conv_dropdown(&mut self, p: &ThemePalette) {
        self.rects.conv_rows.clear();
        if !self.conv_open {
            return;
        }
        let (win_w, win_h) = (self.win_w(), self.win_h());
        let cs = (win_w as usize, win_h as usize);
        let (item_h, pad) = (self.dp(26), self.dp(5));
        let mut entries: Vec<(String, String)> = vec![
            ("__auto__".into(), format!("● {}", self.tr("Tự động (phiên active)", "Auto (active session)", "自动（活动会话）"))),
            ("__new__".into(), format!("+ {}", self.tr("Hội thoại mới", "New chat", "新对话"))),
        ];
        for c in self.recent_conversations.iter().take(6) {
            let t = self.conv_title_of(&c.id).unwrap_or_else(|| c.title.clone());
            entries.push((c.id.clone(), t));
        }
        let conv = self.rects.conv;
        let pop = RectI::new(conv.x, conv.y + conv.h + self.dp(4), conv.w, entries.len() as i32 * item_h + pad * 2);
        if let Some(mut pm) = PixmapMut::from_bytes(&mut self.rgba, win_w as u32, win_h as u32) {
            let rf = (pop.x as f32, pop.y as f32, pop.w as f32, pop.h as f32);
            let rad_card = self.dpi_scale.dpf(RAD_CARD);
            fill_rr_shadow(&mut pm, rf, rad_card, 96);
            fill_rr_border(&mut pm, rf, rad_card, p.bg_surface0, p.accent_ring);
            for (i, (id, _)) in entries.iter().enumerate() {
                let r = RectI::new(pop.x + pad, pop.y + pad + i as i32 * item_h, pop.w - pad * 2, item_h);
                let sel = *id == self.selected_conv_id;
                if sel || r.contains(self.hover_pt.0, self.hover_pt.1) {
                    let bg = if sel { p.accent_soft_bg } else { p.bg_surface1 };
                    fill_rr(&mut pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), self.dpi_scale.dpf(RAD_CTRL), bg);
                }
                if sel {
                    let sc = self.dpi_scale;
                    fill_rr(&mut pm, (r.x as f32, (r.y + sc.dp(4)) as f32, sc.dpf(2.0), (r.h - sc.dp(8)) as f32), 0.0, p.accent);
                }
            }
        }
        for (i, (id, label)) in entries.into_iter().enumerate() {
            let r = RectI::new(pop.x + pad, pop.y + pad + i as i32 * item_h, pop.w - pad * 2, item_h);
            let sel = id == self.selected_conv_id;
            let txt = self.scratch.truncate(self.font_small, &label, r.w - self.dp(20));
            let fg = if sel { p.ink_primary } else { p.ink_secondary };
            let (tx, ty) = (r.x + self.dp(10), r.y + self.dp(5));
            self.scratch.draw_text(&mut self.rgba, cs, self.font_small, &txt, (tx, ty), fg);
            self.rects.conv_rows.push((r, id));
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

fn sanitize_display_title(raw: &str) -> String {
    let is_junk = |c: char| {
        let u = c as u32;
        c == '\u{FFFD}'
            || c == '\u{200D}'
            || (0xFE00..=0xFE0F).contains(&u)
            || (u >= 0x2600
                && !(0x4E00..=0x9FFF).contains(&u)
                && !(0x3000..=0x303F).contains(&u)
                && !(0xFF00..=0xFFEF).contains(&u))
    };
    let t = raw.trim_start_matches(|c: char| is_junk(c) || c.is_whitespace()).trim();
    if t.is_empty() {
        "Antigravity Quick Chat".to_string()
    } else {
        t.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::sanitize_display_title;

    #[test]
    fn strips_emoji_and_tofu_prefix() {
        assert_eq!(sanitize_display_title("📌 đọc c:\\x"), "đọc c:\\x");
        assert_eq!(sanitize_display_title("\u{FFFD}\u{FE0F} hello "), "hello");
    }

    #[test]
    fn keeps_vietnamese_and_cjk() {
        assert_eq!(sanitize_display_title("Đặt lịch họp"), "Đặt lịch họp");
        assert_eq!(sanitize_display_title("你好，世界"), "你好，世界");
    }

    #[test]
    fn empty_falls_back() {
        assert_eq!(sanitize_display_title("📌🔥 "), "Antigravity Quick Chat");
    }
}
