use crate::platform::gfx::{draw_divider_1px, draw_prts_panel, fill_rr, fill_rr_border, RectI};
use crate::ui::icons::IconKind;
use crate::ui::theme::{RAD_CARD, RAD_CTRL};

use super::widgets::BtnTone;
use super::{HitCmd, ScrollTarget, StudioTab, StudioWindow};

fn bridge_task_is_done(status: &str, title: &str) -> bool {
    status == "replied" || title.to_ascii_uppercase().contains("DONE")
}

pub(crate) fn has_reminder_time_prefix(text: &str) -> bool {
    let s = text.trim_start();
    let Some((tok, _)) = s.split_once(char::is_whitespace) else {
        return false;
    };
    if tok.is_empty() {
        return false;
    }
    if let Some((hh_s, mm_s)) = tok.split_once(':') {
        if (1..=2).contains(&hh_s.len())
            && mm_s.len() == 2
            && hh_s.bytes().all(|b| b.is_ascii_digit())
            && mm_s.bytes().all(|b| b.is_ascii_digit())
        {
            if let (Ok(hh), Ok(mm)) = (hh_s.parse::<u8>(), mm_s.parse::<u8>()) {
                return hh <= 23 && mm <= 59;
            }
        }
        return false;
    }
    let bytes = tok.as_bytes();
    let last = *bytes.last().unwrap_or(&0);
    if matches!(last, b'm' | b'M' | b'h' | b'H') && bytes.len() >= 2 {
        let num = &tok[..bytes.len() - 1];
        if num.bytes().all(|b| b.is_ascii_digit()) {
            return num.parse::<u32>().map(|v| v > 0).unwrap_or(false);
        }
    }
    false
}

impl StudioWindow {
    pub(super) fn draw_tab_assistant(&mut self, _content: RectI) {
        let l = self.layouts().assistant;
        let sc = self.dpi_scale;
        let p = self.palette();
        let has_pending = self
            .assistant
            .list_bridge_tasks(None, None, 24)
            .iter()
            .any(|t| t.status != "closed" && !bridge_task_is_done(&t.status, &t.title));
        self.with_pm(|pm| {
            let r_card = sc.dpf(RAD_CARD);
            let bars = [
                (l.gemini_card, p.accent),
                (l.col_left, p.border_control),
                (l.col_right, if has_pending { p.status_warn } else { p.border_control }),
            ];
            for (card, bar) in bars {
                draw_prts_panel(
                    pm,
                    (card.x as f32, card.y as f32, card.w as f32, card.h as f32),
                    r_card,
                    sc,
                    p.bg_mantle,
                    p.border_subtle,
                    bar,
                );
            }
            for ibox in [l.gemini_box, l.note_box] {
                fill_rr_border(pm, (ibox.x as f32, ibox.y as f32, ibox.w as f32, ibox.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
            }
        });
        self.draw_text(self.font_h2, self.tr("Gửi nhanh sang Google Gemini App", "Quick Send to Google Gemini App", "快速发送至 Google Gemini App"), l.gemini_card.x + sc.dp(14), l.gemini_card.y + sc.dp(10), p.ink_primary);
        if !self.edit_has_text(1) {
            let ph = self.tr("Nhập câu hỏi / prompt muốn gửi sang Gemini...", "Enter question / prompt for Gemini...", "输入要发送给 Gemini 的问题或提示词...");
            self.draw_text_clipped(self.font_small, ph, l.gemini_box.x + sc.dp(12), l.gemini_box.y + sc.dp(8), p.ink_muted, l.gemini_box);
        }
        self.zone(l.gemini_box, HitCmd::FocusEdit(1));
        let note_txt = self.read_edit(self.edit_note);
        let is_rem_prefix = has_reminder_time_prefix(&note_txt);
        let has_prompt = self.edit_has_text(1);
        let (gem_lbl, gem_cmd, gem_tone) = if has_prompt {
            let lbl = if self.settings.gemini_auto_paste {
                self.tr("Dán & Mở Gemini", "Paste & Open Gemini", "粘贴并打开 Gemini")
            } else {
                self.tr("Copy & Mở Gemini", "Copy & Open Gemini", "复制并打开 Gemini")
            };
            let tone = if is_rem_prefix { BtnTone::AccentOutline } else { BtnTone::PrimaryCta };
            (lbl, HitCmd::GeminiHandoff, tone)
        } else {
            (
                self.tr("Mở Gemini App", "Open Gemini App", "打开 Gemini App"),
                HitCmd::OpenGemini,
                BtnTone::AccentOutline,
            )
        };
        self.draw_pill_btn(&l.gemini_send, gem_lbl, gem_tone, None);
        self.draw_desktop_session_badge(l.gemini_card);
        self.zone(l.gemini_send, gem_cmd);

        if note_txt.is_empty() {
            let ph = self.tr("vd: 15m Nghỉ mắt · 18:30 Review code...", "e.g. 15m Break · 18:30 Code review...", "例：15m 休息 · 18:30 代码审查...");
            self.draw_text_clipped(self.font_small, ph, l.note_box.x + sc.dp(10), l.note_box.y + sc.dp(7), p.ink_muted, l.note_box);
        }
        self.zone(l.note_box, HitCmd::FocusEdit(2));
        let note_tone = if !note_txt.trim().is_empty() && !is_rem_prefix { BtnTone::AccentOutline } else { BtnTone::Secondary };
        let rem_tone = if is_rem_prefix { BtnTone::PrimaryCta } else { BtnTone::Secondary };
        self.draw_pill_btn(&l.note_add, self.tr("+ Ghi chú", "+ Note", "+ 笔记"), note_tone, None);
        self.draw_pill_btn(&l.rem_add, self.tr("+ Nhắc nhở", "+ Remind", "+ 提醒"), rem_tone, None);
        self.zone(l.note_add, HitCmd::AddNote);
        self.zone(l.rem_add, HitCmd::AddReminder);

        self.draw_assistant_left_col(l.col_left);
        self.draw_assistant_bridge_col(l.col_right);
    }

    fn draw_assistant_reminders(
        &mut self,
        col: RectI,
        list_clip: RectI,
        rems: &[serde_json::Value],
        row_right_pad: i32,
        ly: &mut i32,
    ) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let rh = sc.dp(34);
        for r in rems {
            let rid = r.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let txt = r.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if *ly >= list_clip.y && *ly + rh <= list_clip.y + list_clip.h {
                let row_r = RectI::new(list_clip.x + sc.dp(2), *ly + sc.dp(1), list_clip.w - sc.dp(4) - row_right_pad, rh - sc.dp(2));
                let row_hov = row_r.contains(self.hover_pt.0, self.hover_pt.1);
                self.with_pm(|pm| {
                    if row_hov {
                        fill_rr(pm, (row_r.x as f32, row_r.y as f32, row_r.w as f32, row_r.h as f32), sc.dpf(RAD_CTRL), p.hover_row_bg);
                    }
                    crate::ui::icons::draw_icon(pm, IconKind::Clock, col.x as f32 + sc.dpf(21.0), *ly as f32 + rh as f32 * 0.5, sc.dpf(13.0), p.status_warn);
                });
                let lbl = self.truncate(self.font_small, txt, col.w - sc.dp(104) - row_right_pad);
                self.draw_text_clipped(self.font_small, &lbl, col.x + sc.dp(34), *ly + sc.dp(9), p.status_warn, list_clip);
                let btn_y = *ly + (rh - sc.dp(22)) / 2;
                let ok_r = RectI::new(col.x + col.w - sc.dp(64) - row_right_pad, btn_y, sc.dp(24), sc.dp(22));
                let dl_r = RectI::new(col.x + col.w - sc.dp(36) - row_right_pad, btn_y, sc.dp(24), sc.dp(22));
                self.draw_icon_btn(&ok_r, IconKind::Check, if row_hov { p.status_ok } else { p.ink_muted });
                self.draw_icon_btn(&dl_r, IconKind::Trash, if row_hov { p.ink_secondary } else { p.border_control });
                self.zone(ok_r, HitCmd::DoneRem(rid.clone()));
                self.zone(dl_r, HitCmd::DelRem(rid));
            }
            *ly += rh;
        }
    }

    fn draw_assistant_notes(
        &mut self,
        col: RectI,
        list_clip: RectI,
        notes: &[serde_json::Value],
        row_right_pad: i32,
        ly: &mut i32,
    ) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let rh = sc.dp(34);
        for n in notes {
            let nid = n.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let txt = n.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let pinned = n.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false);
            if *ly >= list_clip.y && *ly + rh <= list_clip.y + list_clip.h {
                let row_r = RectI::new(list_clip.x + sc.dp(2), *ly + sc.dp(1), list_clip.w - sc.dp(4) - row_right_pad, rh - sc.dp(2));
                let row_hov = row_r.contains(self.hover_pt.0, self.hover_pt.1);
                self.with_pm(|pm| {
                    if row_hov {
                        fill_rr(pm, (row_r.x as f32, row_r.y as f32, row_r.w as f32, row_r.h as f32), sc.dpf(RAD_CTRL), p.hover_row_bg);
                    }
                    crate::ui::icons::draw_icon(pm, IconKind::Pin(pinned), col.x as f32 + sc.dpf(21.0), *ly as f32 + rh as f32 * 0.5, sc.dpf(12.5), if pinned { p.accent_soft_fg } else { p.ink_muted });
                });
                let lbl = self.truncate(self.font_small, txt, col.w - sc.dp(104) - row_right_pad);
                self.draw_text_clipped(self.font_small, &lbl, col.x + sc.dp(34), *ly + sc.dp(9), p.ink_secondary, list_clip);
                let btn_y = *ly + (rh - sc.dp(22)) / 2;
                let pn_r = RectI::new(col.x + col.w - sc.dp(64) - row_right_pad, btn_y, sc.dp(24), sc.dp(22));
                let dl_r = RectI::new(col.x + col.w - sc.dp(36) - row_right_pad, btn_y, sc.dp(24), sc.dp(22));
                let pin_col = if pinned { p.accent_soft_fg } else if row_hov { p.ink_secondary } else { p.border_control };
                let del_col = if row_hov { p.ink_secondary } else { p.border_control };
                self.draw_icon_btn(&pn_r, IconKind::Pin(pinned), pin_col);
                self.draw_icon_btn(&dl_r, IconKind::Trash, del_col);
                self.zone(pn_r, HitCmd::PinNote(nid.clone()));
                self.zone(dl_r, HitCmd::DelNote(nid));
            }
            *ly += rh;
        }
    }

    fn draw_assistant_left_col(&mut self, col: RectI) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let notes = self.assistant.list_notes(30);
        let rems = self.assistant.list_reminders(false, 30);
        let hdr = match self.lang_code() {
            "en" => format!("Reminders ({}) & Notes ({})", rems.len(), notes.len()),
            "zh" => format!("提醒 ({}) 与 笔记 ({})", rems.len(), notes.len()),
            _ => format!("Nhắc nhở ({}) & Ghi chú ({})", rems.len(), notes.len()),
        };
        self.draw_text(self.font_h2, &hdr, col.x + sc.dp(14), col.y + sc.dp(12), p.ink_primary);

        // Input bar occupies col.y + 42..72; list starts at col.y + 82
        let list_top = col.y + sc.dp(82);
        let list_h = (col.y + col.h - list_top - sc.dp(10)).max(36);
        let list_clip = RectI::new(col.x + sc.dp(8), list_top, col.w - sc.dp(16), list_h);
        if rems.is_empty() && notes.is_empty() {
            self.assist_max_scroll = 0;
            self.assist_scroll = 0;
            let chips = [
                (self.tr("+ 15p Nghỉ mắt", "+ 15m Break", "+ 15m 休息"), self.tr("15m Nghỉ mắt", "15m Eye break", "15m 休息护眼")),
                (self.tr("+ 45p Pomodoro", "+ 45m Pomodoro", "+ 45m 番茄钟"), "45m Pomodoro"),
                (self.tr("+ Nhắc review code", "+ Code review", "+ 代码审查"), self.tr("30m Review code", "30m Code review", "30m 代码审查")),
            ];
            let mut cx = col.x + sc.dp(14);
            let cy = list_clip.y + sc.dp(4);
            let ch = sc.dp(24);
            for (lbl, spec) in chips {
                let cw = self.measure(self.font_badge, lbl).0 + sc.dp(16);
                if cx + cw > col.x + col.w - sc.dp(12) {
                    break;
                }
                let cr = RectI::new(cx, cy, cw, ch);
                self.draw_pill_btn(&cr, lbl, BtnTone::Secondary, None);
                self.zone(cr, HitCmd::QuickReminder(spec));
                cx += cw + sc.dp(6);
            }
            self.draw_text_clipped(
                self.font_small,
                self.tr("Chưa có nhắc nhở hay ghi chú nào — bấm chip trên để hẹn nhanh 1 chạm.", "No reminders or notes yet — click a preset chip above.", "暂无提醒或笔记 — 点击上方芯片快速创建。"),
                col.x + sc.dp(14),
                cy + sc.dp(34),
                p.ink_muted,
                list_clip,
            );
            return;
        }
        let total_items_h = ((rems.len() + notes.len()) as i32) * sc.dp(34);
        self.assist_max_scroll = (total_items_h - list_clip.h).max(0);
        self.assist_scroll = self.assist_scroll.clamp(0, self.assist_max_scroll);
        let row_right_pad = if self.assist_max_scroll > 0 { sc.dp(12) } else { 0 };
        let mut ly = list_clip.y - self.assist_scroll;
        self.draw_assistant_reminders(col, list_clip, &rems, row_right_pad, &mut ly);
        self.draw_assistant_notes(col, list_clip, &notes, row_right_pad, &mut ly);
        self.draw_scrollbar(ScrollTarget::Assistant, list_clip, self.assist_scroll, self.assist_max_scroll, list_clip.h);
    }

    fn draw_assistant_bridge_col(&mut self, col: RectI) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let mut bridge_tasks: Vec<_> = self
            .assistant
            .list_bridge_tasks(None, None, 24)
            .into_iter()
            .filter(|t| t.status != "closed")
            .collect();
        bridge_tasks.sort_by_key(|t| bridge_task_is_done(&t.status, &t.title));
        let done_cnt = bridge_tasks.iter().filter(|t| bridge_task_is_done(&t.status, &t.title)).count();
        let open_mcp_lbl = self.tr("Mở tab MCP", "Open MCP", "打开 MCP");
        let mcp_btn_w = (self.measure(self.font_small, open_mcp_lbl).0 + sc.dp(34)).max(sc.dp(116));
        let mcp_btn = RectI::new(col.x + col.w - mcp_btn_w - sc.dp(14), col.y + sc.dp(8), mcp_btn_w, sc.dp(26));
        let left_most_btn_x = if done_cnt > 0 {
            let clr_lbl = match self.lang_code() {
                "en" => format!("Clear DONE ({done_cnt})"),
                "zh" => format!("清理已完成 ({done_cnt})"),
                _ => format!("Dọn DONE ({done_cnt})"),
            };
            let clr_w = (self.measure(self.font_badge, &clr_lbl).0 + sc.dp(18)).max(sc.dp(92));
            let clr_btn = RectI::new(mcp_btn.x - clr_w - sc.dp(6), col.y + sc.dp(8), clr_w, sc.dp(26));
            self.draw_pill_btn(&clr_btn, &clr_lbl, BtnTone::StopAction, None);
            self.zone(clr_btn, HitCmd::ClearDoneBridgeTasks);
            clr_btn.x
        } else {
            mcp_btn.x
        };
        let hdr = format!("Bridge Relay (AGY <-> Gemini) · {}", bridge_tasks.len());
        let hdr_max_w = (left_most_btn_x - col.x - sc.dp(22)).max(60);
        let hdr_tr = self.truncate(self.font_h2, &hdr, hdr_max_w);
        self.draw_text_clipped(self.font_h2, &hdr_tr, col.x + sc.dp(14), col.y + sc.dp(12), p.ink_primary, col);
        self.draw_pill_btn(&mcp_btn, open_mcp_lbl, BtnTone::Secondary, Some(IconKind::Target));
        self.zone(mcp_btn, HitCmd::Tab(StudioTab::Mcp));

        let foot_h = sc.dp(42);
        let list_clip = RectI::new(col.x + sc.dp(8), col.y + sc.dp(42), col.w - sc.dp(16), (col.h - sc.dp(50) - foot_h).max(40));
        if bridge_tasks.is_empty() {
            self.bridge_max_scroll = 0;
            self.bridge_scroll = 0;
            self.draw_text_clipped(
                self.font_small,
                self.tr("Chưa có Bridge Task nào đang mở.", "No active Bridge Tasks.", "暂无进行中的 Bridge 任务。"),
                col.x + sc.dp(14),
                list_clip.y + sc.dp(6),
                p.ink_muted,
                list_clip,
            );
        } else {
            let row_h = sc.dp(36);
            let total_h = (bridge_tasks.len() as i32) * row_h;
            self.bridge_max_scroll = (total_h - list_clip.h).max(0);
            self.bridge_scroll = self.bridge_scroll.clamp(0, self.bridge_max_scroll);
            let rpad = if self.bridge_max_scroll > 0 { sc.dp(12) } else { 0 };
            let copy_lbl = self.tr("Copy Prompt", "Copy Prompt", "复制提示词");
            let copy_w = (self.measure(self.font_small, copy_lbl).0 + sc.dp(18)).max(sc.dp(106));
            let cls_w = sc.dp(24);
            let mut ry = list_clip.y - self.bridge_scroll;
            for t in &bridge_tasks {
                if ry >= list_clip.y && ry + row_h <= list_clip.y + list_clip.h {
                    let is_done = bridge_task_is_done(&t.status, &t.title);
                    let (tag, p_bg, p_br, p_fg, title_fg) = if is_done {
                        (
                            self.tr("DONE", "DONE", "已完成"),
                            p.bg_base,
                            p.border_subtle,
                            p.ink_muted,
                            p.ink_muted,
                        )
                    } else {
                        (
                            self.tr("CHỜ", "WAIT", "待办"),
                            p.warn_soft_bg,
                            p.warn_border,
                            p.status_warn,
                            p.ink_primary,
                        )
                    };
                    let pw = self.measure(self.font_badge, tag).0 + sc.dp(14);
                    let pill_r = RectI::new(col.x + sc.dp(12), ry + sc.dp(8), pw, sc.dp(20));
                    self.with_pm(|pm| {
                        fill_rr_border(pm, (pill_r.x as f32, pill_r.y as f32, pill_r.w as f32, pill_r.h as f32), sc.dpf(RAD_CTRL), p_bg, p_br);
                        draw_divider_1px(pm, (col.x as f32 + sc.dpf(12.0), (ry + row_h) as f32), ((col.x + col.w - sc.dp(14) - rpad) as f32, (ry + row_h) as f32), p.border_subtle);
                    });
                    self.draw_text_clipped(self.font_badge, tag, pill_r.x + sc.dp(6), pill_r.y + sc.dp(3), p_fg, pill_r);

                    let summary = if t.status == "replied" && !t.reply.is_empty() {
                        format!("{} · {}", t.title, t.reply)
                    } else {
                        t.title.clone()
                    };
                    let cls_r = RectI::new(col.x + col.w - cls_w - sc.dp(10) - rpad, ry + sc.dp(6), cls_w, sc.dp(24));
                    let copy_r = RectI::new(cls_r.x - copy_w - sc.dp(6), ry + sc.dp(6), copy_w, sc.dp(24));
                    let tx = pill_r.x + pill_r.w + sc.dp(8);
                    let max_tw = (copy_r.x - tx - sc.dp(8)).max(60);
                    let lbl = self.truncate(self.font_small, &summary, max_tw);
                    self.draw_text_clipped(self.font_small, &lbl, tx, ry + sc.dp(9), title_fg, list_clip);

                    if is_done {
                        let chov = copy_r.contains(self.hover_pt.0, self.hover_pt.1);
                        self.with_pm(|pm| {
                            fill_rr_border(
                                pm,
                                (copy_r.x as f32, copy_r.y as f32, copy_r.w as f32, copy_r.h as f32),
                                sc.dpf(RAD_CTRL),
                                if chov { p.bg_surface0 } else { p.bg_base },
                                p.border_subtle,
                            );
                        });
                        let (cw2, ch2) = self.measure(self.font_small, copy_lbl);
                        self.draw_text_clipped(
                            self.font_small,
                            copy_lbl,
                            copy_r.x + (copy_r.w - cw2) / 2,
                            copy_r.y + (copy_r.h - ch2) / 2,
                            if chov { p.ink_secondary } else { p.ink_muted },
                            copy_r,
                        );
                    } else {
                        self.draw_pill_btn(&copy_r, copy_lbl, BtnTone::Secondary, None);
                    }
                    self.draw_icon_btn(&cls_r, IconKind::Close, p.ink_muted);
                    self.zone(copy_r, HitCmd::CopyBridgeTask(t.id.clone()));
                    self.zone(cls_r, HitCmd::CloseBridgeTask(t.id.clone()));
                }
                ry += row_h;
            }
            self.draw_scrollbar(ScrollTarget::BridgeRelay, list_clip, self.bridge_scroll, self.bridge_max_scroll, list_clip.h);
        }

        let fy = col.y + col.h - foot_h;
        self.with_pm(|pm| draw_divider_1px(pm, (col.x as f32 + sc.dpf(12.0), fy as f32), ((col.x + col.w - sc.dp(12)) as f32, fy as f32), p.border_subtle));
        let hint = self.tr(
            "Dùng /gemini-bridge hoặc Copy Prompt để chuyển tiếp nhanh với Gemini Web.",
            "Use /gemini-bridge or Copy Prompt to relay tasks with Gemini Web.",
            "使用 /gemini-bridge 或复制提示词与 Gemini Web 联动任务。",
        );
        let htr = self.truncate(self.font_badge, hint, col.w - sc.dp(28));
        self.draw_text_clipped(self.font_badge, &htr, col.x + sc.dp(14), fy + sc.dp(12), p.ink_muted, col);
    }
}

impl StudioWindow {
    /// Compact `Desktop Control` badge + stop button in the Gemini card header while an AI session runs.
    fn draw_desktop_session_badge(&mut self, card: RectI) {
        if !self.desktop_session_active() {
            return;
        }
        let sc = self.dpi_scale;
        let (bw, sw, h) = (sc.dp(84), sc.dp(56), sc.dp(22));
        let stop = RectI::new(card.x + card.w - sw - sc.dp(14), card.y + sc.dp(8), sw, h);
        let badge = RectI::new(stop.x - bw - sc.dp(6), stop.y, bw, h);
        let title = self.tr("Gửi nhanh sang Google Gemini App", "Quick Send to Google Gemini App", "快速发送至 Google Gemini App");
        let title_end = card.x + 14 + self.measure(self.font_h2, title).0 + sc.dp(10);
        if stop.x < title_end {
            return;
        }
        if badge.x >= title_end {
            self.draw_pill_btn(&badge, "Desktop Control", BtnTone::SoftActive, None);
        }
        self.draw_pill_btn(&stop, self.tr("Dừng", "Stop", "停止"), BtnTone::Secondary, None);
        self.zone(stop, HitCmd::StopDesktopControl);
    }
}

#[cfg(test)]
mod tests {
    use super::has_reminder_time_prefix;

    #[test]
    fn reminder_time_prefix_accepts_valid_with_whitespace() {
        assert!(has_reminder_time_prefix("15m "));
        assert!(has_reminder_time_prefix("15m Nghỉ mắt"));
        assert!(has_reminder_time_prefix("1h Review PR"));
        assert!(has_reminder_time_prefix("2H Standup"));
        assert!(has_reminder_time_prefix("18:30 "));
        assert!(has_reminder_time_prefix("0:05 Test"));
        assert!(has_reminder_time_prefix("23:59 Sleep"));
        assert!(has_reminder_time_prefix("  10m	Break"));
    }

    #[test]
    fn reminder_time_prefix_rejects_false_positives_and_invalid_clock() {
        assert!(!has_reminder_time_prefix(""));
        assert!(!has_reminder_time_prefix("15m"));
        assert!(!has_reminder_time_prefix("18:30"));
        assert!(!has_reminder_time_prefix("15mb file"));
        assert!(!has_reminder_time_prefix("99:99 err"));
        assert!(!has_reminder_time_prefix("24:00 midnight"));
        assert!(!has_reminder_time_prefix("12:60 invalid"));
        assert!(!has_reminder_time_prefix("12:5 short"));
        assert!(!has_reminder_time_prefix("0m zero"));
        assert!(!has_reminder_time_prefix("mua sữa"));
    }
}
