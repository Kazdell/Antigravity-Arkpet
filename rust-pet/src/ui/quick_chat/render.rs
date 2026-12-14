use std::path::Path;

use tiny_skia::PixmapMut;
use windows_sys::Win32::Graphics::Gdi::HFONT;

use crate::core::settings::ChatFeedMsg;
use crate::platform::gfx::{fill_rr, stroke_rr, RectI};

use super::{ChatTargetMode, QuickChatWindow, DRAWER_H, DRAWER_W};

#[derive(Default)]
pub(super) struct HitRects {
    pub close: RectI,
    pub copy: RectI,
    pub open_ide: RectI,
    pub conv: RectI,
    pub mode_gemini: RectI,
    pub mode_code: RectI,
    pub feed: RectI,
    pub chip_attach: RectI,
    pub chip_clip: RectI,
    pub chip_compact: RectI,
    pub chip_plan: RectI,
    pub chip_continue: RectI,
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

    fn render_chrome_shapes(&mut self, pm: &mut PixmapMut<'_>) {
        fill_rr(pm, (0.0, 0.0, DRAWER_W as f32, DRAWER_H as f32), 0.0, [19, 23, 34, 255]);
        stroke_rr(pm, (0.5, 0.5, DRAWER_W as f32 - 1.0, DRAWER_H as f32 - 1.0), 12.0, 1.0, [255, 255, 255, 28]);
        fill_rr(pm, (14.0, 20.0, 8.0, 8.0), 4.0, if self.busy { [96, 165, 250, 255] } else { [52, 211, 153, 255] });
        self.rects.conv = RectI::new(28, 11, 280, 26);
        fill_rr(pm, (28.0, 11.0, 280.0, 26.0), 7.0, [255, 255, 255, 14]);
        (self.rects.copy, self.rects.open_ide, self.rects.close) = (
            RectI::new(316, 12, 24, 24),
            RectI::new(344, 12, 24, 24),
            RectI::new(374, 12, 24, 24),
        );
        for r in [self.rects.copy, self.rects.open_ide, self.rects.close] {
            if r.contains(self.hover_pt.0, self.hover_pt.1) {
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), 6.0, [255, 255, 255, 22]);
            }
        }
        (self.rects.mode_gemini, self.rects.mode_code) = (RectI::new(14, 44, 162, 26), RectI::new(184, 44, 162, 26));
        let is_gem = self.mode == ChatTargetMode::GeminiApp;
        fill_rr(pm, (14.0, 44.0, 162.0, 26.0), 7.0, if is_gem { [16, 185, 129, 64] } else { [255, 255, 255, 14] });
        if is_gem {
            stroke_rr(pm, (14.0, 44.0, 162.0, 26.0), 7.0, 1.0, [52, 211, 153, 150]);
        }
        fill_rr(pm, (184.0, 44.0, 162.0, 26.0), 7.0, if !is_gem { [59, 130, 246, 72] } else { [255, 255, 255, 14] });
        if !is_gem {
            stroke_rr(pm, (184.0, 44.0, 162.0, 26.0), 7.0, 1.0, [96, 165, 250, 160]);
        }
        let feed_h = if self.slash_open { 140 } else { 260 };
        self.rects.feed = RectI::new(14, 78, DRAWER_W - 28, feed_h);
        fill_rr(pm, (14.0, 78.0, (DRAWER_W - 28) as f32, feed_h as f32), 10.0, [14, 18, 28, 255]);
        stroke_rr(pm, (14.0, 78.0, (DRAWER_W - 28) as f32, feed_h as f32), 10.0, 1.0, [255, 255, 255, 16]);
    }

    fn render_composer_chips(&mut self, pm: &mut PixmapMut<'_>, chip_y: i32) {
        self.rects.chip_attach = RectI::new(14, chip_y, 58, 24);
        self.rects.chip_clip = RectI::new(78, chip_y, 68, 24);
        self.rects.chip_compact = RectI::new(152, chip_y, 78, 24);
        self.rects.chip_plan = RectI::new(236, chip_y, 68, 24);
        self.rects.chip_continue = RectI::new(310, chip_y, 90, 24);
        for r in [
            self.rects.chip_attach,
            self.rects.chip_clip,
            self.rects.chip_compact,
            self.rects.chip_plan,
            self.rects.chip_continue,
        ] {
            let bg = if r.contains(self.hover_pt.0, self.hover_pt.1) {
                [79, 134, 247, 56]
            } else {
                [255, 255, 255, 14]
            };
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
        fill_rr(pm, (14.0, (edit_y - 2) as f32, (DRAWER_W - 28) as f32, (edit_h + 4) as f32), 9.0, [14, 18, 28, 255]);
        stroke_rr(pm, (14.0, (edit_y - 2) as f32, (DRAWER_W - 28) as f32, (edit_h + 4) as f32), 9.0, 1.0, [110, 162, 250, 120]);
        self.render_skill_popup(pm, edit_y);
        self.rects.send = RectI::new(DRAWER_W - 106, DRAWER_H - 36, 92, 26);
        let send_col = if self.busy {
            [239, 68, 68, 80]
        } else if self.mode == ChatTargetMode::GeminiApp {
            [16, 185, 129, 220]
        } else {
            [37, 99, 235, 255]
        };
        fill_rr(pm, (self.rects.send.x as f32, self.rects.send.y as f32, self.rects.send.w as f32, self.rects.send.h as f32), 8.0, send_col);
    }

    fn render_header_and_modes_text(&mut self) {
        let cs = (DRAWER_W as usize, DRAWER_H as usize);
        let conv_label = if self.selected_conv_id == "__new__" {
            "New chat".to_string()
        } else if let Some(c) = self.recent_conversations.iter().find(|c| c.id == self.active_conv_id) {
            self.scratch.truncate(self.font_small, &c.title, 250)
        } else {
            "Antigravity Quick Chat".to_string()
        };
        for (font, txt, pos, col) in [
            (self.font_small, conv_label.as_str(), (38, 17), [220, 230, 247, 255]),
            (self.font_small, "⧉", (322, 16), [180, 196, 222, 255]),
            (self.font_small, "↗", (350, 16), [180, 196, 222, 255]),
            (self.font_title, "×", (381, 14), [180, 196, 222, 255]),
            (
                self.font_small,
                "✦ Gemini App (0 tok)",
                (26, 50),
                if self.mode == ChatTargetMode::GeminiApp { [167, 243, 208, 255] } else { [147, 167, 199, 255] },
            ),
            (
                self.font_small,
                "⌘ Antigravity Code",
                (198, 50),
                if self.mode == ChatTargetMode::AntigravityCode { [239, 246, 255, 255] } else { [147, 167, 199, 255] },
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
        let tag_lbl = if is_user { "You" } else { "✦ Antigravity" };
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
        let msgs = self.messages.clone();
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
        let (c_lbl, p_lbl, k_lbl) = if self.mode == ChatTargetMode::GeminiApp {
            (("/note", 20), ("/remind", 10), ("Mở Gemini", 12))
        } else {
            (("/compact", 10), ("/plan", 16), ("Tiếp tục", 18))
        };
        for (txt, x) in [
            ("+ File", self.rects.chip_attach.x + 12),
            ("Clip", self.rects.chip_clip.x + 20),
            (c_lbl.0, self.rects.chip_compact.x + c_lbl.1),
            (p_lbl.0, self.rects.chip_plan.x + p_lbl.1),
            (k_lbl.0, self.rects.chip_continue.x + k_lbl.1),
        ] {
            self.scratch.draw_text(&mut self.rgba, cs, self.font_small, txt, (x, cy), muted);
        }
        self.render_attach_pill_labels(cs);
        if self.slash_open {
            self.render_skill_row_labels(cs);
        }
        let st_lbl = self.scratch.truncate(self.font_small, &self.status_text, DRAWER_W - 130);
        self.scratch.draw_text(&mut self.rgba, cs, self.font_small, &st_lbl, (14, DRAWER_H - 30), [143, 163, 194, 255]);
        let send_lbl = if self.busy {
            "Stop"
        } else if self.mode == ChatTargetMode::GeminiApp {
            "Gemini ↗"
        } else {
            "Send"
        };
        self.scratch.draw_text(&mut self.rgba, cs, self.font_small, send_lbl, (self.rects.send.x + 22, self.rects.send.y + 6), [255, 255, 255, 255]);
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
