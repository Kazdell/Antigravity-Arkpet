//! Split helpers for QuickChatWindow feed/error bubbles, chips, footer & conversation dropdown.

use std::path::Path;

use tiny_skia::PixmapMut;
use windows_sys::Win32::Graphics::Gdi::HFONT;

use crate::core::settings::ChatFeedMsg;
use crate::platform::gfx::{draw_divider_1px, fill_rr, fill_rr_border, fill_rr_shadow, RectI};
use crate::ui::theme::{ThemePalette, RAD_CARD, RAD_CTRL};

use super::{ChatTargetMode, QuickChatWindow};

/// Classifies a Quick Chat error bubble into a short source badge (MCP / Model / Network / Timeout).
pub(super) fn classify_chat_error_source(text: &str) -> Option<&'static str> {
    let lo = text.to_ascii_lowercase();
    let looks_err = lo.contains("error")
        || lo.contains("failed")
        || lo.contains("lỗi")
        || lo.contains("thất bại")
        || lo.contains("không thể")
        || lo.contains("chưa sẵn sàng")
        || lo.contains("timeout")
        || lo.contains("timed out");
    if !looks_err {
        return None;
    }
    if lo.contains("timeout") || lo.contains("timed out") || lo.contains("hết thời gian") {
        Some("Timeout")
    } else if lo.contains("mcp") || lo.contains("relay") || lo.contains("bridge") {
        Some("MCP")
    } else if lo.contains("network") || lo.contains("connect") || lo.contains("dns") || lo.contains("socket") || lo.contains("mạng") {
        Some("Network")
    } else {
        Some("Model")
    }
}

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
    pub retry_btn: Option<RectI>,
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

    pub(super) fn wrap_text(&self, font: HFONT, text: &str, max_w: i32) -> Vec<String> {
        let mut lines = Vec::new();
        for para in text.lines() {
            self.wrap_paragraph(font, para, max_w, &mut lines);
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        lines
    }

    pub(super) fn conv_title_of(&self, id: &str) -> Option<String> {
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
        let err_src = if !is_user { classify_chat_error_source(&msg.text) } else { None };
        let lines = self.wrap_text(self.font_body, &msg.text, fr.w - self.dp(24));
        if let Some(src) = err_src {
            let hdr = format!("{tag_lbl} · [{src}]");
            self.draw_feed_line_if_visible(cs, fr, self.font_small, &hdr, *fy, p.err_fg);
            if *fy >= fr.y + self.dp(4) && *fy < fr.y + fr.h - self.dp(16) {
                let retry_lbl = self.tr("Thử lại", "Retry", "重试");
                let (rw, _) = self.scratch.measure(self.font_small, retry_lbl);
                let bw = rw + self.dp(12);
                let bh = self.dp(18);
                let bx = fr.x + fr.w - bw - self.dp(10);
                let by = *fy - self.dp(2);
                let rr = RectI::new(bx, by, bw, bh);
                let (win_w, win_h) = (self.win_w() as u32, self.win_h() as u32);
                let r_ctrl = self.dpf(RAD_CTRL);
                let tx = bx + self.dp(6);
                if let Some(mut pm) = PixmapMut::from_bytes(&mut self.rgba, win_w, win_h) {
                    fill_rr_border(&mut pm, (rr.x as f32, rr.y as f32, rr.w as f32, rr.h as f32), r_ctrl, p.bg_surface0, p.border_subtle);
                }
                self.scratch.draw_text(&mut self.rgba, cs, self.font_small, retry_lbl, (tx, *fy), p.accent);
                self.rects.retry_btn = Some(rr);
            }
        } else {
            self.draw_feed_line_if_visible(cs, fr, self.font_small, tag_lbl, *fy, tag_col);
        }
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

    pub(super) fn render_feed_text(&mut self, p: &ThemePalette) {
        self.rects.retry_btn = None;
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

    pub(super) fn render_chips_and_footer_text(&mut self, p: &ThemePalette) {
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

    pub(super) fn render_conv_dropdown(&mut self, p: &ThemePalette) {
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

}

pub(super) fn sanitize_display_title(raw: &str) -> String {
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
