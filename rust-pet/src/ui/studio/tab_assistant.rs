use crate::platform::gfx::{draw_divider_1px, fill_rr, fill_rr_border, RectI};
use crate::ui::icons::IconKind;
use crate::ui::theme::{ThemePalette, RAD_CARD, RAD_CTRL};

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
    fn draw_assist_filter_bar(&mut self, x: i32, y: i32, labels: [&str; 3], active_idx: u8, is_bridge: bool, _p: ThemePalette) {
        let sc = self.dpi_scale;
        let h = sc.dp(26);
        let mut total_w = sc.dp(8);
        for lbl in &labels {
            total_w += (self.measure(self.font_badge, lbl).0 + sc.dp(16)).max(sc.dp(48)) + sc.dp(2);
        }
        let track = RectI::new(x, y, total_w, h);
        let items = [
            (labels[0], active_idx == 0, if is_bridge { HitCmd::SetAssistBridgeFilter(0) } else { HitCmd::SetAssistNoteFilter(0) }),
            (labels[1], active_idx == 1, if is_bridge { HitCmd::SetAssistBridgeFilter(1) } else { HitCmd::SetAssistNoteFilter(1) }),
            (labels[2], active_idx == 2, if is_bridge { HitCmd::SetAssistBridgeFilter(2) } else { HitCmd::SetAssistNoteFilter(2) }),
        ];
        self.draw_segmented_bar(track, track, &items);
    }

    pub(super) fn draw_tab_assistant(&mut self, _content: RectI) {
        let l = self.layouts().assistant;
        let sc = self.dpi_scale;
        let p = self.palette();
        let surf_bg = p.bg_surface(self.mica_active());
        self.with_pm(|pm| {
            let r_card = sc.dpf(RAD_CARD);
            for card in [l.gemini_card, l.col_left, l.col_right] {
                fill_rr_border(
                    pm,
                    (card.x as f32, card.y as f32, card.w as f32, card.h as f32),
                    r_card,
                    surf_bg,
                    p.border_subtle,
                );
            }
            for ibox in [l.gemini_box, l.note_box] {
                fill_rr_border(pm, (ibox.x as f32, ibox.y as f32, ibox.w as f32, ibox.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
            }
        });

        let g_title = self.tr("Gửi nhanh sang Google Gemini App", "Quick Send to Google Gemini App", "快速发送至 Google Gemini App");
        let title_w = self.measure(self.font_h2, g_title).0;
        let ap_lbl = if self.settings.gemini_auto_paste {
            self.tr("Tự dán: BẬT", "Auto-paste: ON", "自动粘贴: 开")
        } else {
            self.tr("Tự dán: TẮT", "Auto-paste: OFF", "自动粘贴: 关")
        };
        let ap_w = (self.measure(self.font_badge, ap_lbl).0 + sc.dp(18)).max(sc.dp(84));
        let ap_h = sc.dp(26);
        let session_right_w = if self.desktop_session_active() { sc.dp(94) + sc.dp(54) + sc.dp(14) } else { 0 };
        let (title_max_w, ap_r) = layout_gemini_card_header(
            l.gemini_card,
            title_w,
            ap_w,
            ap_h,
            session_right_w,
            sc.dp(14),
            sc.dp(8),
        );
        let g_title_tr = self.truncate(self.font_h2, g_title, title_max_w);
        self.draw_text_clipped(self.font_h2, &g_title_tr, l.gemini_card.x + sc.dp(14), l.gemini_card.y + sc.dp(10), p.ink_primary, l.gemini_card);
        let ap_tone = if self.settings.gemini_auto_paste { BtnTone::SoftActive } else { BtnTone::Secondary };
        self.draw_pill_btn(&ap_r, ap_lbl, ap_tone, None);
        self.zone(ap_r, HitCmd::ToggleSetting("geminiAutoPaste"));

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
                BtnTone::SoftActive,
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
        let note_tone = if !note_txt.trim().is_empty() && !is_rem_prefix { BtnTone::SoftActive } else { BtnTone::Secondary };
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
        list_clip: RectI,
        rems: &[serde_json::Value],
        row_right_pad: i32,
        ly: &mut i32,
    ) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let rh = sc.dp(34);
        let step = sc.dp(40);
        for r in rems {
            let rid = r.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let txt = r.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if *ly >= list_clip.y && *ly + rh <= list_clip.y + list_clip.h {
                let row_r = RectI::new(list_clip.x, *ly, list_clip.w - row_right_pad, rh);
                let row_hov = row_r.contains(self.hover_pt.0, self.hover_pt.1);
                self.with_pm(|pm| {
                    let bg = if row_hov { p.hover_row_bg } else { p.bg_base };
                    fill_rr_border(pm, (row_r.x as f32, row_r.y as f32, row_r.w as f32, row_r.h as f32), sc.dpf(RAD_CTRL), bg, p.border_subtle);
                    crate::ui::icons::draw_icon(pm, IconKind::Clock, row_r.x as f32 + sc.dpf(16.0), *ly as f32 + rh as f32 * 0.5, sc.dpf(13.0), p.status_warn);
                });
                let lbl = self.truncate(self.font_small, txt, (row_r.w - sc.dp(92)).max(sc.dp(60)));
                self.draw_text_clipped(self.font_small, &lbl, row_r.x + sc.dp(30), *ly + sc.dp(9), p.ink_primary, list_clip);
                let btn_y = *ly + (rh - sc.dp(22)) / 2;
                let dl_r = RectI::new(row_r.x + row_r.w - sc.dp(30), btn_y, sc.dp(24), sc.dp(22));
                let ok_r = RectI::new(dl_r.x - sc.dp(28), btn_y, sc.dp(24), sc.dp(22));
                self.draw_icon_btn(&ok_r, IconKind::Check, if row_hov { p.status_ok } else { p.ink_muted });
                self.draw_icon_btn(&dl_r, IconKind::Trash, if row_hov { p.ink_secondary } else { p.border_control });
                self.zone(ok_r, HitCmd::DoneRem(rid.clone()));
                self.zone(dl_r, HitCmd::DelRem(rid));
            }
            *ly += step;
        }
    }

    fn draw_assistant_notes(
        &mut self,
        list_clip: RectI,
        notes: &[serde_json::Value],
        row_right_pad: i32,
        ly: &mut i32,
    ) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let rh = sc.dp(34);
        let step = sc.dp(40);
        for n in notes {
            let nid = n.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let txt = n.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let pinned = n.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false);
            if *ly >= list_clip.y && *ly + rh <= list_clip.y + list_clip.h {
                let row_r = RectI::new(list_clip.x, *ly, list_clip.w - row_right_pad, rh);
                let row_hov = row_r.contains(self.hover_pt.0, self.hover_pt.1);
                self.with_pm(|pm| {
                    let bg = if pinned { p.bg_surface0 } else if row_hov { p.hover_row_bg } else { p.bg_base };
                    fill_rr_border(pm, (row_r.x as f32, row_r.y as f32, row_r.w as f32, row_r.h as f32), sc.dpf(RAD_CTRL), bg, p.border_subtle);
                    crate::ui::icons::draw_icon(pm, IconKind::Pin(pinned), row_r.x as f32 + sc.dpf(16.0), *ly as f32 + rh as f32 * 0.5, sc.dpf(12.5), if pinned { p.accent_soft_fg } else { p.ink_muted });
                });
                let lbl = self.truncate(self.font_small, txt, (row_r.w - sc.dp(92)).max(sc.dp(60)));
                self.draw_text_clipped(self.font_small, &lbl, row_r.x + sc.dp(30), *ly + sc.dp(9), if pinned { p.ink_primary } else { p.ink_secondary }, list_clip);
                let btn_y = *ly + (rh - sc.dp(22)) / 2;
                let dl_r = RectI::new(row_r.x + row_r.w - sc.dp(30), btn_y, sc.dp(24), sc.dp(22));
                let pn_r = RectI::new(dl_r.x - sc.dp(28), btn_y, sc.dp(24), sc.dp(22));
                let pin_col = if pinned { p.accent_soft_fg } else if row_hov { p.ink_secondary } else { p.border_control };
                let del_col = if row_hov { p.ink_secondary } else { p.border_control };
                self.draw_icon_btn(&pn_r, IconKind::Pin(pinned), pin_col);
                self.draw_icon_btn(&dl_r, IconKind::Trash, del_col);
                self.zone(pn_r, HitCmd::PinNote(nid.clone()));
                self.zone(dl_r, HitCmd::DelNote(nid));
            }
            *ly += step;
        }
    }

    fn draw_assistant_left_col(&mut self, col: RectI) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let notes = self.assistant.list_notes(30);
        let rems = self.assistant.list_reminders(false, 30);

        // Header + right-aligned filter tabs (Tất cả | Nhắc | Ghi chú)
        let f_all = self.tr("Tất cả", "All", "全部").to_string();
        let f_rem = match self.lang_code() {
            "en" => format!("Rem ({})", rems.len()),
            "zh" => format!("提醒 ({})", rems.len()),
            _ => format!("Nhắc ({})", rems.len()),
        };
        let f_note = match self.lang_code() {
            "en" => format!("Notes ({})", notes.len()),
            "zh" => format!("笔记 ({})", notes.len()),
            _ => format!("Ghi chú ({})", notes.len()),
        };
        let fl_w = (self.measure(self.font_badge, &f_all).0 + sc.dp(14)).max(sc.dp(44))
            + (self.measure(self.font_badge, &f_rem).0 + sc.dp(14)).max(sc.dp(44))
            + (self.measure(self.font_badge, &f_note).0 + sc.dp(14)).max(sc.dp(44))
            + sc.dp(12);
        let fx = (col.x + col.w - sc.dp(14) - fl_w).max(col.x + sc.dp(120));
        self.draw_assist_filter_bar(fx, col.y + sc.dp(9), [&f_all, &f_rem, &f_note], self.assist_note_filter, false, p);

        let hdr = self.tr("Nhắc nhở & Ghi chú", "Reminders & Notes", "提醒与笔记");
        let hdr_tr = self.truncate(self.font_h2, hdr, (fx - col.x - sc.dp(20)).max(60));
        self.draw_text_clipped(self.font_h2, &hdr_tr, col.x + sc.dp(14), col.y + sc.dp(12), p.ink_primary, col);

        // Input bar occupies col.y + 42..72; always-visible quick preset chips at col.y + 78..100
        let chips_y = col.y + sc.dp(78);
        let chips = [
            (self.tr("+15p Nghỉ mắt", "+15m Break", "+15m 休息"), self.tr("15m Nghỉ mắt", "15m Eye break", "15m 休息护眼")),
            (self.tr("+45p Pomodoro", "+45m Pomodoro", "+45m 番茄钟"), "45m Pomodoro"),
            (self.tr("+30p Review", "+30m Review", "+30m 审查"), self.tr("30m Review code", "30m Code review", "30m 代码审查")),
        ];
        let mut cx = col.x + sc.dp(14);
        let ch = sc.dp(22);
        for (lbl, spec) in chips {
            let cw = self.measure(self.font_badge, lbl).0 + sc.dp(14);
            if cx + cw > col.x + col.w - sc.dp(14) {
                break;
            }
            let cr = RectI::new(cx, chips_y, cw, ch);
            self.draw_pill_btn(&cr, lbl, BtnTone::Secondary, None);
            self.zone(cr, HitCmd::QuickReminder(spec));
            cx += cw + sc.dp(6);
        }

        let list_top = col.y + sc.dp(108);
        let list_h = (col.y + col.h - list_top - sc.dp(10)).max(36);
        let list_clip = RectI::new(col.x + sc.dp(14), list_top, col.w - sc.dp(28), list_h);

        let show_rems = self.assist_note_filter != 2;
        let show_notes = self.assist_note_filter != 1;
        let vis_count = (if show_rems { rems.len() } else { 0 }) + (if show_notes { notes.len() } else { 0 });
        if vis_count == 0 {
            self.assist_max_scroll = 0;
            self.assist_scroll = 0;
            self.draw_text_clipped(
                self.font_small,
                self.tr("Chưa có mục nào — bấm chip phía trên để hẹn nhanh 1 chạm.", "No items yet — click a preset chip above.", "暂无项目 — 点击上方快捷标签创建。"),
                list_clip.x + sc.dp(2),
                list_clip.y + sc.dp(6),
                p.ink_muted,
                list_clip,
            );
            return;
        }
        let total_items_h = (vis_count as i32) * sc.dp(40);
        self.assist_max_scroll = (total_items_h - list_clip.h).max(0);
        self.assist_scroll = self.assist_scroll.clamp(0, self.assist_max_scroll);
        let row_right_pad = if self.assist_max_scroll > 0 { sc.dp(12) } else { 0 };
        let mut ly = list_clip.y - self.assist_scroll;
        if show_rems {
            self.draw_assistant_reminders(list_clip, &rems, row_right_pad, &mut ly);
        }
        if show_notes {
            self.draw_assistant_notes(list_clip, &notes, row_right_pad, &mut ly);
        }
        self.draw_scrollbar(ScrollTarget::Assistant, list_clip, self.assist_scroll, self.assist_max_scroll, list_clip.h);
    }

    fn draw_assistant_bridge_col(&mut self, col: RectI) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let mut all_tasks: Vec<_> = self
            .assistant
            .list_bridge_tasks(None, None, 24)
            .into_iter()
            .filter(|t| t.status != "closed")
            .collect();
        all_tasks.sort_by_key(|t| bridge_task_is_done(&t.status, &t.title));
        let done_cnt = all_tasks.iter().filter(|t| bridge_task_is_done(&t.status, &t.title)).count();
        let wait_cnt = all_tasks.len().saturating_sub(done_cnt);

        let open_mcp_lbl = self.tr("Mở tab MCP", "Open MCP", "打开 MCP");
        let mcp_btn_w = (self.measure(self.font_small, open_mcp_lbl).0 + sc.dp(30)).max(sc.dp(106));
        let mcp_btn = RectI::new(col.x + col.w - mcp_btn_w - sc.dp(14), col.y + sc.dp(8), mcp_btn_w, sc.dp(26));
        let left_most_btn_x = if done_cnt > 0 {
            let clr_lbl = match self.lang_code() {
                "en" => format!("Clear DONE ({done_cnt})"),
                "zh" => format!("清理已完成 ({done_cnt})"),
                _ => format!("Dọn DONE ({done_cnt})"),
            };
            let clr_w = (self.measure(self.font_badge, &clr_lbl).0 + sc.dp(18)).max(sc.dp(88));
            let clr_btn = RectI::new(mcp_btn.x - clr_w - sc.dp(6), col.y + sc.dp(8), clr_w, sc.dp(26));
            self.draw_pill_btn(&clr_btn, &clr_lbl, BtnTone::StopAction, None);
            self.zone(clr_btn, HitCmd::ClearDoneBridgeTasks);
            clr_btn.x
        } else {
            mcp_btn.x
        };
        let hdr = format!("Bridge Relay · {wait_cnt}");
        let hdr_tr = self.truncate(self.font_h2, &hdr, (left_most_btn_x - col.x - sc.dp(22)).max(60));
        self.draw_text_clipped(self.font_h2, &hdr_tr, col.x + sc.dp(14), col.y + sc.dp(12), p.ink_primary, col);
        self.draw_pill_btn(&mcp_btn, open_mcp_lbl, BtnTone::Secondary, Some(IconKind::Target));
        self.zone(mcp_btn, HitCmd::Tab(StudioTab::Mcp));

        // Filter bar (Tất cả | Đang chờ | Đã xong)
        let b_all = self.tr("Tất cả", "All", "全部");
        let b_wait = self.tr("Đang chờ", "Pending", "待办");
        let b_done = self.tr("Đã xong", "Done", "已完成");
        self.draw_assist_filter_bar(col.x + sc.dp(14), col.y + sc.dp(42), [b_all, b_wait, b_done], self.assist_bridge_filter, true, p);

        let bridge_tasks: Vec<_> = all_tasks
            .into_iter()
            .filter(|t| {
                let done = bridge_task_is_done(&t.status, &t.title);
                match self.assist_bridge_filter {
                    1 => !done,
                    2 => done,
                    _ => true,
                }
            })
            .collect();

        let foot_h = sc.dp(36);
        let list_top = col.y + sc.dp(74);
        let list_clip = RectI::new(col.x + sc.dp(14), list_top, col.w - sc.dp(28), (col.y + col.h - list_top - foot_h - sc.dp(6)).max(40));
        if bridge_tasks.is_empty() {
            self.bridge_max_scroll = 0;
            self.bridge_scroll = 0;
            self.draw_text_clipped(
                self.font_small,
                self.tr("Chưa có Bridge Task nào trong mục này.", "No Bridge Tasks in this view.", "此视图下暂无 Bridge 任务。"),
                list_clip.x + sc.dp(2),
                list_clip.y + sc.dp(6),
                p.ink_muted,
                list_clip,
            );
        } else {
            let row_h = sc.dp(50);
            let step = sc.dp(56);
            let total_h = (bridge_tasks.len() as i32) * step;
            self.bridge_max_scroll = (total_h - list_clip.h).max(0);
            self.bridge_scroll = self.bridge_scroll.clamp(0, self.bridge_max_scroll);
            let rpad = if self.bridge_max_scroll > 0 { sc.dp(12) } else { 0 };
            let copy_lbl = self.tr("Copy Prompt", "Copy Prompt", "复制提示词");
            let copy_w = (self.measure(self.font_badge, copy_lbl).0 + sc.dp(18)).max(sc.dp(92));
            let cls_w = sc.dp(24);
            let mut ry = list_clip.y - self.bridge_scroll;
            for t in &bridge_tasks {
                if ry >= list_clip.y && ry + row_h <= list_clip.y + list_clip.h {
                    let row_r = RectI::new(list_clip.x, ry, list_clip.w - rpad, row_h);
                    let is_done = bridge_task_is_done(&t.status, &t.title);
                    let (tag, p_bg, p_fg, title_fg) = if is_done {
                        (self.tr("DONE", "DONE", "已完成"), p.bg_surface0, p.ink_muted, p.ink_muted)
                    } else {
                        (self.tr("CHỜ", "WAIT", "待办"), p.warn_soft_bg, p.status_warn, p.ink_primary)
                    };
                    self.with_pm(|pm| {
                        fill_rr_border(pm, (row_r.x as f32, row_r.y as f32, row_r.w as f32, row_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
                    });
                    let pw = self.measure(self.font_badge, tag).0 + sc.dp(12);
                    let pill_r = RectI::new(row_r.x + sc.dp(10), ry + sc.dp(8), pw, sc.dp(18));
                    self.with_pm(|pm| fill_rr(pm, (pill_r.x as f32, pill_r.y as f32, pill_r.w as f32, pill_r.h as f32), sc.dpf(RAD_CTRL), p_bg));
                    self.draw_text_clipped(self.font_badge, tag, pill_r.x + sc.dp(6), pill_r.y + sc.dp(2), p_fg, pill_r);

                    let cls_r = RectI::new(row_r.x + row_r.w - cls_w - sc.dp(8), ry + sc.dp(13), cls_w, sc.dp(24));
                    let copy_r = RectI::new(cls_r.x - copy_w - sc.dp(6), ry + sc.dp(13), copy_w, sc.dp(24));
                    let tx = pill_r.x + pill_r.w + sc.dp(8);
                    let max_tw = (copy_r.x - tx - sc.dp(8)).max(60);
                    let title_tr = self.truncate(self.font_small, &t.title, max_tw);
                    self.draw_text_clipped(self.font_small, &title_tr, tx, ry + sc.dp(8), title_fg, list_clip);

                    let sub_line = if !t.reply.is_empty() {
                        t.reply.as_str()
                    } else if is_done {
                        self.tr("Đã hoàn thành", "Completed", "已完成")
                    } else {
                        self.tr("Đang chờ phản hồi qua Gemini Web", "Waiting for Gemini Web relay", "等待 Gemini Web 响应")
                    };
                    let sub_tr = self.truncate(self.font_badge, sub_line, (copy_r.x - row_r.x - sc.dp(18)).max(60));
                    self.draw_text_clipped(self.font_badge, &sub_tr, row_r.x + sc.dp(10), ry + sc.dp(29), p.ink_muted, list_clip);

                    let copy_tone = if is_done { BtnTone::Secondary } else { BtnTone::SoftActive };
                    self.draw_pill_btn_clipped(&copy_r, copy_lbl, copy_tone, None, Some(list_clip));
                    self.draw_icon_btn(&cls_r, IconKind::Close, p.ink_muted);
                    self.zone(copy_r, HitCmd::CopyBridgeTask(t.id.clone()));
                    self.zone(cls_r, HitCmd::CloseBridgeTask(t.id.clone()));
                }
                ry += step;
            }
            self.draw_scrollbar(ScrollTarget::BridgeRelay, list_clip, self.bridge_scroll, self.bridge_max_scroll, list_clip.h);
        }

        let fy = col.y + col.h - foot_h;
        self.with_pm(|pm| draw_divider_1px(pm, (col.x as f32 + sc.dpf(14.0), fy as f32), ((col.x + col.w - sc.dp(14)) as f32, fy as f32), p.border_subtle));
        let hint = self.tr(
            "Dùng /gemini-bridge hoặc Copy Prompt để chuyển tiếp nhanh với Gemini Web.",
            "Use /gemini-bridge or Copy Prompt to relay tasks with Gemini Web.",
            "使用 /gemini-bridge 或复制提示词与 Gemini Web 联动任务。",
        );
        let htr = self.truncate(self.font_badge, hint, col.w - sc.dp(28));
        self.draw_text_clipped(self.font_badge, &htr, col.x + sc.dp(14), fy + sc.dp(10), p.ink_muted, col);
    }

    /// Compact `Desktop Control` badge + stop button in the Gemini card header while an AI session runs.
    fn draw_desktop_session_badge(&mut self, card: RectI) {
        if !self.desktop_session_active() {
            return;
        }
        let sc = self.dpi_scale;
        let (bw, sw, h) = (sc.dp(94), sc.dp(54), sc.dp(22));
        let stop = RectI::new(card.x + card.w - sw - sc.dp(14), card.y + sc.dp(8), sw, h);
        let badge = RectI::new(stop.x - bw - sc.dp(6), stop.y, bw, h);
        self.draw_pill_btn(&badge, "Desktop Control", BtnTone::SoftActive, None);
        self.draw_pill_btn(&stop, self.tr("Dừng", "Stop", "停止"), BtnTone::StopAction, None);
        self.zone(stop, HitCmd::StopDesktopControl);
    }
}

pub(in crate::ui::studio) fn layout_gemini_card_header(
    card: RectI,
    title_w: i32,
    ap_w: i32,
    ap_h: i32,
    session_right_w: i32,
    pad: i32,
    gap: i32,
) -> (i32, RectI) {
    let right_limit = card.x + card.w - pad - session_right_w;
    let min_title_w = 80;
    let desired_ap_x = card.x + pad + title_w + gap;
    let max_ap_x = (right_limit - ap_w).max(card.x + pad + min_title_w + gap);
    let ap_x = desired_ap_x.min(max_ap_x);
    let title_max_w = (ap_x - (card.x + pad) - gap).max(min_title_w);
    let ap_r = RectI::new(ap_x, card.y + (pad / 2).max(5), ap_w, ap_h);
    (title_max_w, ap_r)
}

#[cfg(test)]
mod tests {
    use super::{has_reminder_time_prefix, layout_gemini_card_header};
    use crate::platform::gfx::RectI;

    #[test]
    fn gemini_header_keeps_autopaste_visible_at_150_dpi_without_overlap() {
        // 960px window minus sidebar/padding -> card ~640px wide at 150% DPI
        let card = RectI::new(220, 48, 640, 128);
        let session_right_w = 141 + 81 + 21; // 94+54+14 @ 150% DPI
        let session_badge_x = card.x + card.w - 21 - session_right_w;
        let (title_max_w, ap_r) = layout_gemini_card_header(card, 320, 130, 39, session_right_w, 21, 12);
        assert!(title_max_w >= 80);
        assert!(ap_r.w == 130 && ap_r.h >= 26);
        assert!(ap_r.x + ap_r.w <= session_badge_x + 21);
    }

    #[test]
    fn reminder_time_prefix_accepts_valid_with_whitespace() {
        assert!(has_reminder_time_prefix("15m "));
        assert!(has_reminder_time_prefix("15m Nghỉ mắt"));
        assert!(has_reminder_time_prefix("1h Review PR"));
        assert!(has_reminder_time_prefix("2H Standup"));
        assert!(has_reminder_time_prefix("18:30 "));
        assert!(has_reminder_time_prefix("0:05 Test"));
        assert!(has_reminder_time_prefix("23:59 Sleep"));
        assert!(has_reminder_time_prefix("  10m\tBreak"));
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
