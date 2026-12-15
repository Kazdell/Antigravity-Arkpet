use std::path::Path;

use tiny_skia::PixmapMut;
use windows_sys::Win32::Graphics::Gdi::HFONT;

use crate::core::settings::ChatFeedMsg;
use crate::platform::gfx::{fill_rr, fill_rr_vgrad, stroke_rr, stroke_top_rim, RectI};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{
    ACCENT_BOT, ACCENT_RING, ACCENT_SOFT_BG, ACCENT_SOFT_FG, ACCENT_TOP, BG_BTN, BG_BTN_HOV,
    BG_CANVAS, BG_CARD, BG_INSET, BG_RAIL, BORDER_INSET, ERR_BG, INK_MUTED, INK_PRIMARY,
    INK_SECONDARY, OK_FG, TOP_RIM, TOP_RIM_CTA,
};

use super::{ChatTargetMode, QuickChatWindow, DRAWER_H, DRAWER_W};

#[derive(Default)]
pub(super) struct HitRects {
    pub close: RectI,
    pub copy: RectI,
    pub open_ide: RectI,
    pub conv: RectI,
    pub mode_pet: RectI,
    pub mode_code: RectI,
    pub mode_gemini: RectI,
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

    fn render_chrome_top_buttons(&mut self, pm: &mut PixmapMut<'_>) {
        (self.rects.copy, self.rects.open_ide, self.rects.close) = (
            RectI::new(316, 12, 24, 24),
            RectI::new(344, 12, 24, 24),
            RectI::new(374, 12, 24, 24),
        );
        for (r, ico, is_cls) in [
            (self.rects.copy, IconKind::Copy, false),
            (self.rects.open_ide, IconKind::Code, false),
            (self.rects.close, IconKind::Close, true),
        ] {
            let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
            if hov {
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), 6.0, if is_cls { ERR_BG } else { BG_BTN_HOV });
            }
            draw_icon(pm, ico, r.x as f32 + 12.0, r.y as f32 + 12.0, 13.0, if hov { INK_PRIMARY } else { INK_SECONDARY });
        }
    }

    fn render_chrome_mode_tabs(&mut self, pm: &mut PixmapMut<'_>) {
        (self.rects.mode_pet, self.rects.mode_code, self.rects.mode_gemini) = (
            RectI::new(14, 44, 116, 26),
            RectI::new(136, 44, 134, 26),
            RectI::new(276, 44, 124, 26),
        );
        for (rect, active, ico) in [
            (self.rects.mode_pet, self.mode == ChatTargetMode::PetChat, IconKind::Paw),
            (self.rects.mode_code, self.mode == ChatTargetMode::AntigravityCode, IconKind::Code),
            (self.rects.mode_gemini, self.mode == ChatTargetMode::GeminiApp, IconKind::Bot),
        ] {
            let bg = if active {
                ACCENT_SOFT_BG
            } else if rect.contains(self.hover_pt.0, self.hover_pt.1) {
                BG_BTN_HOV
            } else {
                BG_BTN
            };
            fill_rr(pm, (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32), 7.0, bg);
            if active {
                stroke_top_rim(pm, (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32), 7.0, TOP_RIM);
            }
            draw_icon(
                pm,
                ico,
                rect.x as f32 + 14.0,
                rect.y as f32 + 13.0,
                12.5,
                if active { ACCENT_SOFT_FG } else { INK_SECONDARY },
            );
        }
    }

    fn render_chrome_shapes(&mut self, pm: &mut PixmapMut<'_>) {
        fill_rr(pm, (0.0, 0.0, DRAWER_W as f32, DRAWER_H as f32), 0.0, BG_CANVAS);
        stroke_rr(pm, (0.5, 0.5, DRAWER_W as f32 - 1.0, DRAWER_H as f32 - 1.0), 12.0, 1.0, BORDER_INSET);
        fill_rr(pm, (14.0, 20.0, 8.0, 8.0), 4.0, if self.busy { ACCENT_TOP } else { OK_FG });
        self.rects.conv = RectI::new(28, 11, 280, 26);
        fill_rr(pm, (28.0, 11.0, 280.0, 26.0), 7.0, BG_RAIL);
        self.render_chrome_top_buttons(pm);
        self.render_chrome_mode_tabs(pm);
        let feed_h = if self.slash_open { 140 } else { 260 };
        self.rects.feed = RectI::new(14, 78, DRAWER_W - 28, feed_h);
        fill_rr(pm, (14.0, 78.0, (DRAWER_W - 28) as f32, feed_h as f32), 10.0, BG_CARD);
    }

    fn render_composer_chips(&mut self, pm: &mut PixmapMut<'_>, chip_y: i32) {
        self.rects.chip_attach = RectI::new(14, chip_y, 50, 24);
        self.rects.chip_clip = RectI::new(69, chip_y, 42, 24);
        self.rects.chip_clear = RectI::new(116, chip_y, 48, 24);
        self.rects.chip_save_note = RectI::new(169, chip_y, 76, 24);
        self.rects.chip_extra1 = RectI::new(250, chip_y, 58, 24);
        self.rects.chip_extra2 = RectI::new(313, chip_y, 87, 24);
        for r in [
            self.rects.chip_attach,
            self.rects.chip_clip,
            self.rects.chip_clear,
            self.rects.chip_save_note,
            self.rects.chip_extra1,
            self.rects.chip_extra2,
        ] {
            let bg = if r.contains(self.hover_pt.0, self.hover_pt.1) { BG_BTN_HOV } else { BG_BTN };
            fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), 7.0, bg);
        }
    }

    fn render_attach_pills(&mut self, pm: &mut PixmapMut<'_>, py: i32) {
        self.rects.attach_pills.clear();
        let mut px = 14;
        for _ in &self.attached_files {
            if px + 74 > DRAWER_W - 14 {
                break;
            }
            let r = RectI::new(px, py, 74, 20);
            fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), 6.0, [96, 165, 250, 42]);
            self.rects.attach_pills.push(r);
            px += 80;
        }
    }

    fn render_skill_popup(&mut self, pm: &mut PixmapMut<'_>, edit_y: i32) {
        self.rects.skill_rows.clear();
        if !self.slash_open || self.filtered_skills.is_empty() {
            return;
        }
        let rows = self.filtered_skills.len().min(6) as i32;
        let pop_h = rows * 22 + 8;
        let pop_y = edit_y - pop_h - 6;
        fill_rr(pm, (14.0, pop_y as f32, (DRAWER_W - 28) as f32, pop_h as f32), 9.0, [17, 22, 35, 252]);
        stroke_rr(pm, (14.0, pop_y as f32, (DRAWER_W - 28) as f32, pop_h as f32), 9.0, 1.0, [110, 162, 250, 90]);
        for i in 0..rows as usize {
            let r = RectI::new(18, pop_y + 4 + (i as i32) * 22, DRAWER_W - 36, 20);
            if i == self.skill_sel {
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), 6.0, [37, 99, 235, 96]);
            }
            self.rects.skill_rows.push(r);
        }
    }

    fn render_composer_and_popups(&mut self, pm: &mut PixmapMut<'_>) {
        let chip_y = 78 + self.rects.feed.h + 8;
        self.render_composer_chips(pm, chip_y);
        self.render_attach_pills(pm, chip_y + 28);
        let edit_h = if self.slash_open { 64 } else { 78 };
        let edit_y = DRAWER_H - 44 - edit_h - 6;
        fill_rr(pm, (14.0, (edit_y - 2) as f32, (DRAWER_W - 28) as f32, (edit_h + 4) as f32), 9.0, BG_INSET);
        stroke_rr(pm, (14.0, (edit_y - 2) as f32, (DRAWER_W - 28) as f32, (edit_h + 4) as f32), 9.0, 1.0, ACCENT_RING);
        self.render_skill_popup(pm, edit_y);
        self.rects.send = RectI::new(DRAWER_W - 120, DRAWER_H - 36, 106, 26);
        let sr = (self.rects.send.x as f32, self.rects.send.y as f32, self.rects.send.w as f32, self.rects.send.h as f32);
        if self.busy {
            fill_rr(pm, sr, 8.0, ERR_BG);
        } else {
            fill_rr_vgrad(pm, sr, 8.0, ACCENT_TOP, ACCENT_BOT);
            stroke_top_rim(pm, sr, 8.0, TOP_RIM_CTA);
        }
    }

    fn render_header_and_modes_text(&mut self) {
        let cs = (DRAWER_W as usize, DRAWER_H as usize);
        let conv_label = if self.selected_conv_id == "__new__" {
            self.tr("Hội thoại mới", "New chat", "新对话").to_string()
        } else if let Some(c) = self.recent_conversations.iter().find(|c| c.id == self.active_conv_id) {
            self.scratch.truncate(self.font_small, &c.title, 250)
        } else {
            "Antigravity Quick Chat".to_string()
        };
        let open_gemini_lbl = self.tr("Mở Gemini", "Open Gemini", "打开 Gemini");
        for (font, txt, pos, col) in [
            (self.font_small, "⋮⋮", (33, 16), INK_MUTED),
            (self.font_small, conv_label.as_str(), (48, 17), INK_PRIMARY),
            (
                self.font_small,
                "Pet Chat",
                (38, 50),
                if self.mode == ChatTargetMode::PetChat { ACCENT_SOFT_FG } else { INK_SECONDARY },
            ),
            (
                self.font_small,
                "Antigravity",
                (160, 50),
                if self.mode == ChatTargetMode::AntigravityCode { ACCENT_SOFT_FG } else { INK_SECONDARY },
            ),
            (
                self.font_small,
                open_gemini_lbl,
                (300, 50),
                if self.mode == ChatTargetMode::GeminiApp { ACCENT_SOFT_FG } else { INK_SECONDARY },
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
        if fy >= fr.y + 4 && fy < fr.y + fr.h - 14 {
            self.scratch.draw_text(&mut self.rgba, cs, font, text, (fr.x + 10, fy), col);
        }
    }

    fn render_feed_message(&mut self, cs: (usize, usize), fr: RectI, msg: &ChatFeedMsg, fy: &mut i32) {
        let is_user = msg.role == "user";
        let tag_col = if is_user { [147, 197, 253, 255] } else { [110, 231, 183, 255] };
        let tag_lbl = if is_user {
            self.tr("Bạn", "You", "你")
        } else if self.mode == ChatTargetMode::PetChat {
            "Pet Chat"
        } else {
            "Antigravity"
        };
        let lines = self.wrap_text(self.font_body, &msg.text, fr.w - 24);
        self.draw_feed_line_if_visible(cs, fr, self.font_small, tag_lbl, *fy, tag_col);
        *fy += 15;
        for line in lines.iter().take(6) {
            self.draw_feed_line_if_visible(cs, fr, self.font_body, line, *fy, [220, 230, 247, 255]);
            *fy += 15;
        }
        *fy += 6;
    }

    fn render_feed_text(&mut self) {
        let (cs, fr) = ((DRAWER_W as usize, DRAWER_H as usize), self.rects.feed);
        let mut fy = fr.y + 8 - self.feed_scroll;
        let msgs = self.active_messages().to_vec();
        for msg in msgs.iter().rev().take(8).rev() {
            self.render_feed_message(cs, fr, msg, &mut fy);
        }
    }

    fn render_attach_pill_labels(&mut self, cs: (usize, usize)) {
        for (idx, r) in self.rects.attach_pills.clone().iter().enumerate() {
            let Some(p) = self.attached_files.get(idx) else {
                continue;
            };
            let name = Path::new(p).file_name().and_then(|s| s.to_str()).unwrap_or(p);
            let lbl = self.scratch.truncate(self.font_small, &format!("{name} ×"), r.w - 8);
            self.scratch.draw_text(&mut self.rgba, cs, self.font_small, &lbl, (r.x + 4, r.y + 3), [191, 219, 254, 255]);
        }
    }

    fn render_skill_row_labels(&mut self, cs: (usize, usize)) {
        for (idx, r) in self.rects.skill_rows.clone().iter().enumerate() {
            let Some((name, desc)) = self.filtered_skills.get(idx) else {
                continue;
            };
            let text = if desc.is_empty() { format!("/{name}") } else { format!("/{name}  {desc}") };
            let lbl = self.scratch.truncate(self.font_small, &text, r.w - 12);
            self.scratch.draw_text(&mut self.rgba, cs, self.font_small, &lbl, (r.x + 6, r.y + 3), [230, 237, 248, 255]);
        }
    }

    fn render_chips_and_footer_text(&mut self) {
        let cs = (DRAWER_W as usize, DRAWER_H as usize);
        let (cy, muted) = (self.rects.chip_attach.y + 5, [183, 198, 223, 255]);
        let (e1_lbl, e2_lbl) = match self.mode {
            ChatTargetMode::PetChat => (("/note", 12), ("/remind", 18)),
            ChatTargetMode::AntigravityCode => (("/compact", 4), (self.tr("Tiếp tục", "Continue", "继续"), 16)),
            ChatTargetMode::GeminiApp => (("/note", 12), (self.tr("Mở Gemini", "Gemini", "打开 Gemini"), 10)),
        };
        for (txt, x) in [
            ("+ File", self.rects.chip_attach.x + 8),
            ("Clip", self.rects.chip_clip.x + 10),
            (self.tr("Xóa", "Clear", "清空"), self.rects.chip_clear.x + 10),
            (self.tr("Lưu Note", "Save Note", "存笔记"), self.rects.chip_save_note.x + 9),
            (e1_lbl.0, self.rects.chip_extra1.x + e1_lbl.1),
            (e2_lbl.0, self.rects.chip_extra2.x + e2_lbl.1),
        ] {
            self.scratch.draw_text(&mut self.rgba, cs, self.font_small, txt, (x, cy), muted);
        }
        self.render_attach_pill_labels(cs);
        if self.slash_open {
            self.render_skill_row_labels(cs);
        }
        let st_lbl = self.scratch.truncate(self.font_small, &self.status_text, DRAWER_W - 144);
        self.scratch.draw_text(&mut self.rgba, cs, self.font_small, &st_lbl, (14, DRAWER_H - 30), INK_MUTED);
        let send_lbl = if self.busy {
            self.tr("Đang gửi...", "Sending...", "发送中...")
        } else {
            match self.mode {
                ChatTargetMode::PetChat => self.tr("Gửi Pet", "Ask Pet", "问宠物"),
                ChatTargetMode::AntigravityCode => self.tr("Gửi Code", "Send Code", "发送指令"),
                ChatTargetMode::GeminiApp => self.tr("Mở Gemini", "Open Gemini", "打开 Gemini"),
            }
        };
        let (sw, _) = self.scratch.measure(self.font_small, send_lbl);
        let send_off_x = ((self.rects.send.w - sw) / 2).max(6);
        self.scratch.draw_text(&mut self.rgba, cs, self.font_small, send_lbl, (self.rects.send.x + send_off_x, self.rects.send.y + 6), [255, 255, 255, 255]);
    }

    pub(super) fn render_canvas(&mut self) {
        self.rgba.fill(0);
        let mut buf = std::mem::take(&mut self.rgba);
        if let Some(mut pm) = PixmapMut::from_bytes(&mut buf, DRAWER_W as u32, DRAWER_H as u32) {
            self.render_chrome_shapes(&mut pm);
            self.render_composer_and_popups(&mut pm);
        }
        self.rgba = buf;
        self.render_header_and_modes_text();
        self.render_feed_text();
        self.render_chips_and_footer_text();
        self.surface.present_rgba(&self.rgba);
    }
}
