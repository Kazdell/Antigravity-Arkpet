//! Auto RAM Alert (inline numeric inputs) & Safe Cleaners (selectable checkboxes) cards.

use crate::platform::gfx::{draw_divider_1px, fill_circle, fill_rr, fill_rr_border, stroke_rr, RectI};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::studio::widgets::BtnTone;
use crate::ui::studio::{HitCmd, StudioWindow};
use crate::ui::theme::{ThemePalette, RAD_CARD, RAD_CTRL};

use super::controls::format_numeric_field_value;
use super::{temp_item_category, SysCmd, SysNumericField};

impl StudioWindow {
    #[inline]
    pub(super) fn intersect_rect(r: RectI, clip: RectI) -> Option<RectI> {
        let x0 = r.x.max(clip.x);
        let y0 = r.y.max(clip.y);
        let x1 = (r.x + r.w).min(clip.x + clip.w);
        let y1 = (r.y + r.h).min(clip.y + clip.h);
        (x1 > x0 && y1 > y0).then_some(RectI::new(x0, y0, x1 - x0, y1 - y0))
    }

    #[inline]
    pub(super) fn rect_in_clip(r: RectI, clip: RectI) -> bool {
        Self::intersect_rect(r, clip).is_some()
    }

    pub(super) fn draw_sys_card_clipped(&mut self, card: RectI, clip: RectI, p: ThemePalette) {
        let Some(vis) = Self::intersect_rect(card, clip) else {
            return;
        };
        let bg = p.bg_mantle;
        let rad = if vis.x == card.x && vis.y == card.y && vis.w == card.w && vis.h == card.h {
            self.dpi_scale.dpf(RAD_CARD)
        } else {
            0.0
        };
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (vis.x as f32, vis.y as f32, vis.w as f32, vis.h as f32),
                rad,
                bg,
                p.border_subtle,
            );
        });
    }

    pub(super) fn draw_sys_btn_clipped(
        &mut self,
        r: RectI,
        lbl: &str,
        tone: BtnTone,
        icon: Option<IconKind>,
        cmd: SysCmd,
        clip: RectI,
    ) {
        if let Some(hit) = Self::intersect_rect(r, clip) {
            self.draw_pill_btn(&r, lbl, tone, icon);
            self.zone(hit, HitCmd::System(cmd));
        }
    }

    pub(super) fn sys_cleaners_card_height(&self) -> i32 {
        let s = self.dpi_scale;
        let row_h = s.dp(28);
        let list_h = if self.sys_tab.clean_mode_app_cache {
            if self.sys_tab.app_cache_busy {
                s.dp(28)
            } else if let Some(ref prev) = self.sys_tab.app_cache_preview {
                let n = prev.groups.len().min(7) as i32;
                let extra = if prev.groups.len() > 7 { s.dp(18) } else { 0 };
                (n.max(1)) * row_h + extra + s.dp(8)
            } else {
                s.dp(34)
            }
        } else if self.sys_tab.temp_busy {
            s.dp(28)
        } else if let Some(ref prev) = self.sys_tab.temp_preview {
            let mut active_cats = 0i32;
            let mut present = [false; 3];
            for item in &prev.items {
                let cat = temp_item_category(item);
                if !present[cat] {
                    present[cat] = true;
                    active_cats += 1;
                }
            }
            (active_cats.max(1)) * row_h + s.dp(8)
        } else {
            s.dp(34)
        };
        s.dp(116) + list_h
    }

    pub(super) fn sys_alert_card_height(&self) -> i32 {
        let s = self.dpi_scale;
        let hint_h = if self.sys_tab.editing_field.is_some() { s.dp(18) } else { 0 };
        s.dp(212) + hint_h
    }

    fn draw_sys_numeric_row(
        &mut self,
        (x, y, w): (i32, i32, i32),
        label: &str,
        field: SysNumericField,
        unit: &str,
        clip: RectI,
        p: ThemePalette,
    ) {
        let s = self.dpi_scale;
        let box_w = s.dp(92);
        let box_h = s.dp(26);
        let box_r = RectI::new(x + w - s.dp(14) - box_w, y + s.dp(2), box_w, box_h);
        let lbl_max = (box_r.x - (x + s.dp(14)) - s.dp(10)).max(s.dp(40));
        let lbl_tr = self.truncate(self.font_small, label, lbl_max);
        let (_, lh) = self.measure(self.font_small, &lbl_tr);
        self.draw_text_clipped(
            self.font_small,
            &lbl_tr,
            x + s.dp(14),
            y + s.dp(2) + (box_h - lh) / 2,
            p.ink_primary,
            clip,
        );

        let Some(hit) = Self::intersect_rect(box_r, clip) else {
            return;
        };
        let is_editing = self.sys_tab.editing_field == Some(field);
        let hov = box_r.contains(self.hover_pt.0, self.hover_pt.1);
        let rad = s.dpf(RAD_CTRL);
        let brd = if is_editing {
            p.accent
        } else if hov {
            p.border_control
        } else {
            p.border_subtle
        };
        let bg = if is_editing && self.sys_tab.edit_replace_on_type {
            p.accent_soft_bg
        } else {
            p.bg_base
        };
        self.with_pm(|pm| {
            let rf = (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32);
            fill_rr_border(pm, rf, rad, bg, brd);
            if is_editing {
                stroke_rr(pm, rf, rad, 1.5, p.focus_ring);
            }
        });

        let (uw, uh) = self.measure(self.font_mono, unit);
        let ux = box_r.x + box_r.w - uw - s.dp(8);
        self.draw_text_clipped(
            self.font_mono,
            unit,
            ux,
            box_r.y + (box_h - uh) / 2,
            p.ink_muted,
            hit,
        );

        let val_str = if is_editing {
            if self.sys_tab.edit_replace_on_type {
                self.sys_tab.edit_buf.clone()
            } else {
                format!("{}|", self.sys_tab.edit_buf)
            }
        } else {
            format_numeric_field_value(&self.settings, field)
        };
        let (vw, vh) = self.measure(self.font_mono, &val_str);
        let vx = (ux - vw - s.dp(4)).max(box_r.x + s.dp(8));
        self.draw_text_clipped(
            self.font_mono,
            &val_str,
            vx,
            box_r.y + (box_h - vh) / 2,
            if is_editing { p.accent_soft_fg } else { p.ink_primary },
            hit,
        );
        self.zone(hit, HitCmd::System(SysCmd::FocusNumericField(field)));
    }

    pub(super) fn draw_sys_alert_card(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        clip: RectI,
        p: ThemePalette,
    ) {
        let s = self.dpi_scale;
        let card = RectI::new(x, y, w, h);
        if !Self::rect_in_clip(card, clip) {
            return;
        }
        self.draw_sys_card_clipped(card, clip, p);
        let hdr = self.tr("Cảnh báo RAM tự động", "Auto RAM Alerts", "自动内存提醒");
        self.draw_text_clipped(self.font_h2, hdr, x + s.dp(14), y + s.dp(12), p.ink_primary, clip);

        let on = self.settings.ram_alert_enabled;
        let tog_r = RectI::new(x + s.dp(14), y + s.dp(38), s.dp(92), s.dp(25));
        let tog_lbl = if on {
            self.tr("Đang bật", "Enabled", "已开启")
        } else {
            self.tr("Đang tắt", "Disabled", "已关闭")
        };
        self.draw_sys_btn_clipped(
            tog_r,
            tog_lbl,
            if on { BtnTone::SoftActive } else { BtnTone::Secondary },
            None,
            SysCmd::ToggleAlertEnabled,
            clip,
        );

        let is_fixed = self.settings.ram_alert_mode.eq_ignore_ascii_case("fixed");
        let seg_fix = RectI::new(x + w - s.dp(14) - s.dp(70), y + s.dp(38), s.dp(70), s.dp(25));
        let seg_pct = RectI::new(seg_fix.x - s.dp(6) - s.dp(70), y + s.dp(38), s.dp(70), s.dp(25));
        self.draw_sys_btn_clipped(
            seg_pct,
            "% RAM",
            if !is_fixed { BtnTone::SoftActive } else { BtnTone::Secondary },
            None,
            SysCmd::SetAlertMode("percent"),
            clip,
        );
        self.draw_sys_btn_clipped(
            seg_fix,
            "Fix GB",
            if is_fixed { BtnTone::SoftActive } else { BtnTone::Secondary },
            None,
            SysCmd::SetAlertMode("fixed"),
            clip,
        );

        let div_y = (y + s.dp(71)) as f32;
        if div_y >= clip.y as f32 && div_y <= (clip.y + clip.h) as f32 {
            self.with_pm(|pm| {
                draw_divider_1px(
                    pm,
                    ((x + s.dp(14)) as f32, div_y),
                    ((x + w - s.dp(14)) as f32, div_y),
                    p.border_subtle,
                );
            });
        }

        let ry1 = y + s.dp(78);
        let ry2 = y + s.dp(110);
        let ry3 = y + s.dp(142);
        let ry4 = y + s.dp(174);
        if is_fixed {
            let l1 = self.tr("RAM trống tối thiểu", "Min available RAM", "最低可用内存");
            self.draw_sys_numeric_row((x, ry1, w), l1, SysNumericField::AvailGb, "GB", clip, p);
            let l2 = self.tr("Ngưỡng Standby cao", "High Standby limit", "高备用缓存阈值");
            self.draw_sys_numeric_row((x, ry2, w), l2, SysNumericField::StandbyGb, "GB", clip, p);
        } else {
            let l1 = self.tr("Ngưỡng RAM sử dụng", "RAM usage limit", "内存占用阈值");
            self.draw_sys_numeric_row((x, ry1, w), l1, SysNumericField::UsedPct, "%", clip, p);
            let l2 = self.tr("Ngưỡng Standby", "Standby share limit", "备用内存占比");
            self.draw_sys_numeric_row((x, ry2, w), l2, SysNumericField::StandbyPct, "%", clip, p);
        }
        let l3 = self.tr("Áp lực Commit", "Commit pressure", "提交压力阈值");
        self.draw_sys_numeric_row((x, ry3, w), l3, SysNumericField::CommitPct, "%", clip, p);
        let l4 = self.tr("Giãn cách nhắc lại", "Alert cooldown", "提醒冷却时间");
        self.draw_sys_numeric_row((x, ry4, w), l4, SysNumericField::CooldownMin, "min", clip, p);

        if self.sys_tab.editing_field.is_some() {
            let hint = self.tr(
                "Enter để lưu · ↑↓ chỉnh nhanh · Tab chuyển ô · Esc hủy",
                "Enter save · ↑↓ nudge · Tab next · Esc cancel",
                "Enter 保存 · ↑↓ 微调 · Tab 切换 · Esc 取消",
            );
            self.draw_text_clipped(self.font_badge, hint, x + s.dp(14), y + h - s.dp(20), p.ink_muted, clip);
        }
    }

    fn draw_checkbox_row(
        &mut self,
        r: RectI,
        (checked, frac): (bool, f32),
        (title, meta): (&str, &str),
        cmd: SysCmd,
        clip: RectI,
        p: ThemePalette,
    ) {
        let Some(hit) = Self::intersect_rect(r, clip) else {
            return;
        };
        let s = self.dpi_scale;
        let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
        let cb_sz = s.dp(15);
        let cb_x = r.x + s.dp(6);
        let cb_y = r.y + (r.h - cb_sz) / 2;
        self.with_pm(|pm| {
            if hov {
                fill_rr(
                    pm,
                    (r.x as f32, r.y as f32, r.w as f32, r.h as f32),
                    s.dpf(RAD_CTRL),
                    p.hover_row_bg,
                );
            }
            if frac > 0.01 {
                let bw = ((r.w - s.dp(12)) as f32 * frac.clamp(0.0, 1.0)).max(2.0);
                fill_rr(
                    pm,
                    (r.x as f32 + s.dpf(6.0), (r.y + r.h - 2) as f32, bw, 2.0),
                    1.0,
                    if checked { p.accent } else { p.border_control },
                );
            }
            let cbf = (cb_x as f32, cb_y as f32, cb_sz as f32, cb_sz as f32);
            if checked {
                fill_rr(pm, cbf, s.dpf(4.0), p.accent);
                draw_icon(
                    pm,
                    IconKind::Check,
                    cb_x as f32 + cb_sz as f32 * 0.5,
                    cb_y as f32 + cb_sz as f32 * 0.5,
                    s.dpf(10.0),
                    p.ink_on_accent,
                );
            } else {
                fill_rr_border(pm, cbf, s.dpf(4.0), p.bg_base, p.border_control);
            }
        });
        let (mw, mh) = self.measure(self.font_mono, meta);
        let mx = r.x + r.w - mw - s.dp(8);
        self.draw_text_clipped(self.font_mono, meta, mx, r.y + (r.h - mh) / 2, p.ink_secondary, hit);
        let tx = cb_x + cb_sz + s.dp(8);
        let tw = (mx - tx - s.dp(8)).max(s.dp(36));
        let tr_title = self.truncate(self.font_small, title, tw);
        let (_, th) = self.measure(self.font_small, &tr_title);
        self.draw_text_clipped(
            self.font_small,
            &tr_title,
            tx,
            r.y + (r.h - th) / 2,
            if checked { p.ink_primary } else { p.ink_muted },
            hit,
        );
        self.zone(hit, HitCmd::System(cmd));
    }

    pub(super) fn draw_sys_cleaners_card(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        clip: RectI,
        p: ThemePalette,
    ) {
        let s = self.dpi_scale;
        let card = RectI::new(x, y, w, h);
        if !Self::rect_in_clip(card, clip) {
            return;
        }
        self.draw_sys_card_clipped(card, clip, p);
        let app_mode = self.sys_tab.clean_mode_app_cache;
        let hdr = self.tr("Dọn dẹp an toàn", "Safe Cleaners", "安全清理");
        self.draw_text_clipped(self.font_h2, hdr, x + s.dp(14), y + s.dp(12), p.ink_primary, clip);

        let tab_tmp = RectI::new(x + w - s.dp(14) - s.dp(92), y + s.dp(9), s.dp(92), s.dp(24));
        let tab_app = RectI::new(tab_tmp.x - s.dp(6) - s.dp(84), y + s.dp(9), s.dp(84), s.dp(24));
        self.draw_sys_btn_clipped(
            tab_app,
            "App Cache",
            if app_mode { BtnTone::SoftActive } else { BtnTone::Secondary },
            None,
            SysCmd::SetCleanMode(true),
            clip,
        );
        self.draw_sys_btn_clipped(
            tab_tmp,
            "%TEMP%",
            if !app_mode { BtnTone::SoftActive } else { BtnTone::Secondary },
            None,
            SysCmd::SetCleanMode(false),
            clip,
        );

        let mut cy = y + s.dp(40);
        if app_mode {
            self.draw_app_cache_body(x, &mut cy, w, clip, p);
        } else {
            self.draw_temp_body(x, &mut cy, w, clip, p);
        }

        let by = y + h - s.dp(38);
        let bh = s.dp(26);
        let busy = if app_mode { self.sys_tab.app_cache_busy } else { self.sys_tab.temp_busy };
        if !busy {
            let dry_lbl = self.tr("Quét thử", "Scan", "预扫");
            let dry_r = RectI::new(x + s.dp(14), by, s.dp(106), bh);
            let scan_cmd = if app_mode { SysCmd::ScanAppCache } else { SysCmd::ScanTemp };
            self.draw_sys_btn_clipped(dry_r, dry_lbl, BtnTone::Secondary, Some(IconKind::Search), scan_cmd, clip);

            let (sel_count, has_preview, clean_cmd) = if app_mode {
                let has_p = self.sys_tab.app_cache_preview.is_some();
                let sc = self
                    .sys_tab
                    .app_cache_preview
                    .as_ref()
                    .map(|pr| pr.groups.iter().filter(|g| self.sys_tab.selected_app_caches.contains(&g.app_name)).count())
                    .unwrap_or(0);
                (sc, has_p, SysCmd::CleanAppCache)
            } else {
                let has_p = self.sys_tab.temp_preview.is_some();
                let sc = self
                    .sys_tab
                    .temp_preview
                    .as_ref()
                    .map(|pr| pr.items.iter().filter(|it| self.sys_tab.selected_temp_cats[temp_item_category(it)]).count())
                    .unwrap_or(0);
                (sc, has_p, SysCmd::CleanTemp)
            };

            if has_preview {
                let clean_lbl = self.tr("Dọn đã chọn", "Clean Selected", "清理所选");
                let clean_r = RectI::new(dry_r.x + dry_r.w + s.dp(8), by, s.dp(122), bh);
                if sel_count > 0 {
                    self.draw_sys_btn_clipped(clean_r, clean_lbl, BtnTone::StopAction, Some(IconKind::Trash), clean_cmd, clip);
                } else {
                    self.draw_text_clipped(
                        self.font_badge,
                        self.tr("Chọn mục để dọn", "Select items", "请选择清理项"),
                        clean_r.x + s.dp(6),
                        by + s.dp(6),
                        p.ink_muted,
                        clip,
                    );
                }
            }
        }
    }

    fn draw_select_all_controls(
        &mut self,
        (x, y, w): (i32, i32, i32),
        summary: &str,
        (all_cmd, none_cmd): (SysCmd, SysCmd),
        clip: RectI,
        p: ThemePalette,
    ) {
        let s = self.dpi_scale;
        let none_r = RectI::new(x + w - s.dp(14) - s.dp(56), y - s.dp(2), s.dp(56), s.dp(20));
        let all_r = RectI::new(none_r.x - s.dp(4) - s.dp(64), y - s.dp(2), s.dp(64), s.dp(20));
        let sum_max = (all_r.x - (x + s.dp(14)) - s.dp(8)).max(s.dp(40));
        let sum_tr = self.truncate(self.font_small, summary, sum_max);
        self.draw_text_clipped(self.font_small, &sum_tr, x + s.dp(14), y, p.ink_secondary, clip);
        self.draw_sys_btn_clipped(all_r, self.tr("Chọn hết", "All", "全选"), BtnTone::Secondary, None, all_cmd, clip);
        self.draw_sys_btn_clipped(none_r, self.tr("Bỏ chọn", "None", "清空"), BtnTone::Secondary, None, none_cmd, clip);
    }

    fn draw_app_cache_body(&mut self, x: i32, cy: &mut i32, w: i32, clip: RectI, p: ThemePalette) {
        let s = self.dpi_scale;
        if self.sys_tab.app_cache_busy {
            let busy = self.tr("Đang xử lý App Cache ở nền...", "Processing App Cache...", "正在处理应用缓存…");
            self.draw_text_clipped(self.font_small, busy, x + s.dp(14), *cy + s.dp(4), p.accent, clip);
            *cy += s.dp(28);
            return;
        }
        if let Some(prev) = self.sys_tab.app_cache_preview.clone() {
            let sel_bytes: u64 = prev
                .groups
                .iter()
                .filter(|g| self.sys_tab.selected_app_caches.contains(&g.app_name))
                .map(|g| g.bytes)
                .sum();
            let sel_n = prev
                .groups
                .iter()
                .filter(|g| self.sys_tab.selected_app_caches.contains(&g.app_name))
                .count();
            let sum = format!("Đã chọn {sel_n}/{} · {:.1} MB", prev.groups.len(), sel_bytes as f64 / (1024.0 * 1024.0));
            let sum_i18n = match self.lang_code() {
                "en" => format!("Selected {sel_n}/{} · {:.1} MB", prev.groups.len(), sel_bytes as f64 / (1024.0 * 1024.0)),
                "zh" => format!("已选 {sel_n}/{} · {:.1} MB", prev.groups.len(), sel_bytes as f64 / (1024.0 * 1024.0)),
                _ => sum,
            };
            self.draw_select_all_controls((x, *cy, w), &sum_i18n, (SysCmd::SetAllAppCacheItems(true), SysCmd::SetAllAppCacheItems(false)), clip, p);
            *cy += s.dp(24);
            let max_b = prev.groups.first().map(|g| g.bytes).unwrap_or(1).max(1) as f32;
            let row_h = s.dp(28);
            for g in prev.groups.iter().take(7) {
                let checked = self.sys_tab.selected_app_caches.contains(&g.app_name);
                let meta = format!("{:.1} MB · {} files", g.bytes as f64 / (1024.0 * 1024.0), g.file_count);
                let rr = RectI::new(x + s.dp(10), *cy, w - s.dp(20), row_h - s.dp(2));
                self.draw_checkbox_row(rr, (checked, g.bytes as f32 / max_b), (&g.app_name, &meta), SysCmd::ToggleAppCacheItem(g.app_name.clone()), clip, p);
                *cy += row_h;
            }
            if prev.groups.len() > 7 {
                let more = format!("+{} ứng dụng khác", prev.groups.len() - 7);
                self.draw_text_clipped(self.font_badge, &more, x + s.dp(20), *cy, p.ink_muted, clip);
            }
            return;
        }
        let info = if let Some(ref rep) = self.sys_tab.last_app_cache_report {
            let mb = rep.freed_bytes as f64 / (1024.0 * 1024.0);
            match self.lang_code() {
                "en" => format!("Done: removed {} files · freed {mb:.1} MB (skipped {})", rep.removed_files, rep.skipped_locked),
                "zh" => format!("已完成: 清理 {} 文件 · 释放 {mb:.1} MB (跳过 {})", rep.removed_files, rep.skipped_locked),
                _ => format!("Đã xong: dọn {} file · trống thêm {mb:.1} MB (bỏ qua {})", rep.removed_files, rep.skipped_locked),
            }
        } else {
            self.tr(
                "Quét GPUCache/Code Cache của trình duyệt & IDE (không chạm Cookies/mật khẩu).",
                "Scans browser & IDE cache only (never touches Cookies/logins).",
                "仅扫描浏览器和 IDE 纯缓存（不触碰 Cookies/登录数据）。",
            )
            .to_string()
        };
        let tr_info = self.truncate(self.font_small, &info, w - s.dp(28));
        self.draw_text_clipped(self.font_small, &tr_info, x + s.dp(14), *cy + s.dp(6), p.ink_secondary, clip);
    }

    fn draw_temp_body(&mut self, x: i32, cy: &mut i32, w: i32, clip: RectI, p: ThemePalette) {
        let s = self.dpi_scale;
        if self.sys_tab.temp_busy {
            let busy = self.tr("Đang xử lý %TEMP% ở nền...", "Processing %TEMP%...", "正在处理 %TEMP%…");
            self.draw_text_clipped(self.font_small, busy, x + s.dp(14), *cy + s.dp(4), p.accent, clip);
            *cy += s.dp(28);
            return;
        }
        if let Some(prev) = self.sys_tab.temp_preview.clone() {
            let mut counts = [0usize; 3];
            let mut bytes = [0u64; 3];
            for item in &prev.items {
                let c = temp_item_category(item);
                counts[c] += 1;
                bytes[c] = bytes[c].saturating_add(item.bytes);
            }
            let sel_bytes: u64 = (0..3).filter(|&i| self.sys_tab.selected_temp_cats[i]).map(|i| bytes[i]).sum();
            let sel_items: usize = (0..3).filter(|&i| self.sys_tab.selected_temp_cats[i]).map(|i| counts[i]).sum();
            let sum = match self.lang_code() {
                "en" => format!("Selected {sel_items} items · {:.1} MB", sel_bytes as f64 / (1024.0 * 1024.0)),
                "zh" => format!("已选 {sel_items} 项 · {:.1} MB", sel_bytes as f64 / (1024.0 * 1024.0)),
                _ => format!("Đã chọn {sel_items} mục · {:.1} MB", sel_bytes as f64 / (1024.0 * 1024.0)),
            };
            self.draw_select_all_controls((x, *cy, w), &sum, (SysCmd::SetAllTempCats(true), SysCmd::SetAllTempCats(false)), clip, p);
            *cy += s.dp(24);
            let max_b = bytes.into_iter().max().unwrap_or(1).max(1) as f32;
            let labels = [
                self.tr("File tạm (.tmp)", "Temp files (.tmp)", "临时文件 (.tmp)"),
                self.tr("Crash dumps (.dmp)", "Crash dumps (.dmp)", "崩溃转储 (.dmp)"),
                self.tr("Thư mục cũ (scoped_dir*)", "Old folders (scoped_dir*)", "旧目录 (scoped_dir*)"),
            ];
            let row_h = s.dp(28);
            let mut shown = 0;
            for i in 0..3 {
                if counts[i] == 0 { continue; }
                shown += 1;
                let checked = self.sys_tab.selected_temp_cats[i];
                let meta = format!("{:.1} MB · {} items", bytes[i] as f64 / (1024.0 * 1024.0), counts[i]);
                let rr = RectI::new(x + s.dp(10), *cy, w - s.dp(20), row_h - s.dp(2));
                self.draw_checkbox_row(rr, (checked, bytes[i] as f32 / max_b), (labels[i], &meta), SysCmd::ToggleTempCat(i), clip, p);
                *cy += row_h;
            }
            if shown == 0 {
                let empty = self.tr("Không có file %TEMP% nào cũ hơn 24h.", "No %TEMP% files older than 24h.", "没有超过 24 小时的 %TEMP% 文件。");
                self.draw_text_clipped(self.font_small, empty, x + s.dp(14), *cy + s.dp(4), p.status_ok, clip);
            }
            return;
        }
        let info = if let Some(ref rep) = self.sys_tab.last_temp_report {
            let mb = rep.freed_bytes as f64 / (1024.0 * 1024.0);
            match self.lang_code() {
                "en" => format!("Done: removed {} files, {} dirs · freed {mb:.1} MB", rep.removed_files, rep.removed_dirs),
                "zh" => format!("已完成: 清理 {} 文件, {} 目录 · 释放 {mb:.1} MB", rep.removed_files, rep.removed_dirs),
                _ => format!("Đã xong: dọn {} file, {} thư mục · trống thêm {mb:.1} MB", rep.removed_files, rep.removed_dirs),
            }
        } else {
            self.tr(
                "Quét file .tmp/.dmp và thư mục scoped_dir* cũ hơn 24 giờ trong %TEMP%.",
                "Scans .tmp/.dmp files and scoped_dir* folders older than 24h.",
                "扫描 %TEMP% 中超过 24 小时的 .tmp/.dmp 与 scoped_dir*。",
            )
            .to_string()
        };
        let tr_info = self.truncate(self.font_small, &info, w - s.dp(28));
        self.draw_text_clipped(self.font_small, &tr_info, x + s.dp(14), *cy + s.dp(6), p.ink_secondary, clip);
    }

    pub(super) fn draw_legend_tile(
        &mut self,
        r: RectI,
        dot_col: [u8; 4],
        label: &str,
        val: &str,
        clip: RectI,
        p: ThemePalette,
    ) {
        let Some(vis) = Self::intersect_rect(r, clip) else {
            return;
        };
        let s = self.dpi_scale;
        self.with_pm(|pm| {
            fill_rr_border(pm, (vis.x as f32, vis.y as f32, vis.w as f32, vis.h as f32), s.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
            if r.y + r.h / 2 >= clip.y && r.y + r.h / 2 <= clip.y + clip.h {
                fill_circle(pm, r.x as f32 + s.dpf(12.0), r.y as f32 + r.h as f32 * 0.5, s.dpf(3.5), dot_col);
            }
        });
        let (_, lh) = self.measure(self.font_badge, label);
        self.draw_text_clipped(self.font_badge, label, r.x + s.dp(21), r.y + (r.h - lh) / 2, p.ink_muted, vis);
        let (vw, vh) = self.measure(self.font_mono, val);
        self.draw_text_clipped(self.font_mono, val, r.x + r.w - vw - s.dp(10), r.y + (r.h - vh) / 2, p.ink_primary, vis);
    }
}
