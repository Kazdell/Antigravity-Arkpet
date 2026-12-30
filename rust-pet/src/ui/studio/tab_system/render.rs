use crate::platform::gfx::{draw_divider_1px, fill_rr, fill_rr_border, RectI};
use crate::platform::sys::memory::FlushMode;
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::studio::widgets::BtnTone;
use crate::ui::studio::{ScrollTarget, StudioWindow};
use crate::ui::theme::{ThemePalette, RAD_CTRL};

use super::{SysCmd, CONFIRM_KILL_TIMEOUT_SECS};

impl StudioWindow {
    fn fmt_mb(mb: u64) -> String {
        if mb >= 1024 {
            format!("{:.1}G", mb as f64 / 1024.0)
        } else {
            format!("{mb}M")
        }
    }

    pub(super) fn layout_ram_action_buttons(
        x: i32,
        y: i32,
        w: i32,
        pad: i32,
        bh: i32,
        gap: i32,
        widths: [i32; 4],
    ) -> ([RectI; 4], i32) {
        let inner_w = (w - pad * 2).max(1);
        let total_w = widths[0] + widths[1] + widths[2] + widths[3] + gap * 3;
        if total_w <= inner_w {
            let mut bx = x + pad;
            let b0 = RectI::new(bx, y, widths[0], bh);
            bx += widths[0] + gap;
            let b1 = RectI::new(bx, y, widths[1], bh);
            bx += widths[1] + gap;
            let b2 = RectI::new(bx, y, widths[2], bh);
            let b3 = RectI::new(x + w - pad - widths[3], y, widths[3], bh);
            ([b0, b1, b2, b3], bh)
        } else {
            let col_w = ((inner_w - gap) / 2).max(1);
            let row2_y = y + bh + gap;
            let b0 = RectI::new(x + pad, y, col_w, bh);
            let b1 = RectI::new(x + pad + col_w + gap, y, (inner_w - col_w - gap).max(1), bh);
            let b2 = RectI::new(x + pad, row2_y, col_w, bh);
            let b3 = RectI::new(x + pad + col_w + gap, row2_y, (inner_w - col_w - gap).max(1), bh);
            ([b0, b1, b2, b3], bh * 2 + gap)
        }
    }

    pub(super) fn layout_proc_row_columns(
        x: i32,
        w: i32,
        (pad, gap): (i32, i32),
        (btn_w, pin_w): (i32, i32),
        mem_reserve: i32,
        min_name_w: i32,
    ) -> (i32, Option<i32>, i32, i32) {
        let btn_x = x + w - pad - btn_w;
        let pin_x = btn_x - gap - pin_w;
        let avail = pin_x - gap - (x + pad);
        if avail >= min_name_w + gap + mem_reserve {
            let mem_x = pin_x - gap - mem_reserve;
            let name_w = (mem_x - gap - (x + pad)).max(1);
            (name_w, Some(mem_x), pin_x, btn_x)
        } else {
            (avail.max(1), None, pin_x, btn_x)
        }
    }

    pub(in crate::ui::studio) fn draw_tab_system(&mut self, area: RectI) {
        let p = self.palette();
        let s = self.dpi_scale;
        let pad = s.dp(18);
        let gap = s.dp(12);
        let clip = RectI::new(area.x, area.y, area.w, area.h);
        let cw = area.w - pad * 2 - s.dp(10);
        let cx = area.x + pad;
        let (_, btn_block_h) = Self::layout_ram_action_buttons(
            cx,
            0,
            cw,
            s.dp(14),
            s.dp(30),
            s.dp(8),
            [s.dp(146), s.dp(104), s.dp(104), s.dp(100)],
        );
        let ram_h = s.dp(270) + btn_block_h + s.dp(14);
        self.sys_tab.set_startup_scan_enabled(true);

        let two_col = cw >= s.dp(780);
        let alert_raw_h = self.sys_alert_card_height();
        let clean_raw_h = self.sys_cleaners_card_height();
        let row2_h = if two_col { alert_raw_h.max(clean_raw_h) } else { alert_raw_h + gap + clean_raw_h };

        let row_h = s.dp(32);
        let admin_h = s.dp(54);
        let procs_h = s.dp(62) + (self.sys_tab.snapshot.top_procs.len().max(1) as i32) * row_h + s.dp(8);
        let startup_h = s.dp(62) + (self.sys_tab.snapshot.startup_entries.len().max(1) as i32) * row_h + s.dp(8);
        let content_h = (pad + admin_h + gap + ram_h + gap + row2_h + gap + procs_h + gap + startup_h + pad).max(0);
        self.sys_tab.max_scroll = (content_h - area.h).max(0);
        self.sys_tab.scroll = self.sys_tab.scroll.clamp(0, self.sys_tab.max_scroll);

        let mut y = area.y + pad - self.sys_tab.scroll;

        // 0. Dev Mode (Admin) privilege banner (Wave 16D SP-2)
        y = self.draw_sys_dev_admin_card(cx, y, cw, clip, p);
        y += gap;

        // 1. Hero RAM Allocation + Legend + Sparkline + Actions
        y = self.draw_sys_ram_card(cx, y, cw, clip, p);
        y += gap;

        // 2. Responsive 2-column row: Auto RAM Alerts (inline numeric) | Safe Cleaners (checkboxes)
        if two_col {
            let left_w = ((cw - gap) as f32 * 0.46).round() as i32;
            let right_w = cw - gap - left_w;
            self.draw_sys_alert_card(cx, y, left_w, row2_h, clip, p);
            self.draw_sys_cleaners_card(cx + left_w + gap, y, right_w, row2_h, clip, p);
            y += row2_h + gap;
        } else {
            self.draw_sys_alert_card(cx, y, cw, alert_raw_h, clip, p);
            y += alert_raw_h + gap;
            self.draw_sys_cleaners_card(cx, y, cw, clean_raw_h, clip, p);
            y += clean_raw_h + gap;
        }

        // 3. Top 10 Process Groups table
        y = self.draw_sys_procs_card(cx, y, cw, clip, p);
        y += gap;

        // 4. Startup Apps (HKCU\Run) table
        let _ = self.draw_sys_startup_card(cx, y, cw, clip, p);

        self.draw_scrollbar(
            ScrollTarget::System,
            clip,
            self.sys_tab.scroll,
            self.sys_tab.max_scroll,
            clip.h,
        );
    }

    fn draw_sys_dev_admin_card(&mut self, x: i32, y: i32, w: i32, clip: RectI, p: ThemePalette) -> i32 {
        let s = self.dpi_scale;
        let h = s.dp(54);
        let card = RectI::new(x, y, w, h);
        if !Self::rect_in_clip(card, clip) {
            return y + h;
        }
        self.draw_sys_card_clipped(card, clip, p);
        let elevated = crate::platform::sys::elevation::is_elevated();
        let can_elev = crate::platform::sys::elevation::can_elevate_account();
        let title = self.tr("Chế độ Dev (Admin)", "Dev Mode (Admin)", "开发者模式（管理员）");
        self.draw_text_clipped(self.font_h2, title, x + s.dp(14), y + s.dp(10), p.ink_primary, clip);
        let badge = if elevated { "ADMIN" } else { "STANDARD" };
        let b_col = if elevated { p.err_fg } else { p.ink_muted };
        self.draw_text_clipped(self.font_small, badge, x + s.dp(14), y + s.dp(30), b_col, clip);
        if elevated || can_elev {
            let bw = s.dp(150);
            let btn_r = RectI::new(x + w - s.dp(14) - bw, y + s.dp(12), bw, s.dp(30));
            let (lbl, tone) = if elevated {
                (self.tr("Ngắt quyền Admin", "Drop Admin", "退出管理员"), BtnTone::StopAction)
            } else {
                (self.tr("Bật chế độ Admin", "Enable Admin", "启用管理员"), BtnTone::Secondary)
            };
            self.draw_sys_btn_clipped(btn_r, lbl, tone, None, SysCmd::ToggleDevAdmin(!elevated), clip);
        } else {
            let note = self.tr(
                "Tài khoản Standard User — không thể nâng quyền Admin",
                "Standard User account — Admin elevation unavailable",
                "标准用户账号 — 无法提升管理员权限",
            );
            self.draw_text_clipped(self.font_small, note, x + s.dp(110), y + s.dp(30), p.ink_muted, clip);
        }
        y + h
    }

    /// P1-2 (Wave 16D): Prominent red `ADMIN` pill badge on the Studio header bar when elevated.
    pub(in crate::ui::studio) fn draw_admin_header_badge(
        &mut self,
        x: i32,
        hdr_y: i32,
        hdr_h: i32,
        p: ThemePalette,
    ) -> i32 {
        let s = self.dpi_scale;
        if !crate::platform::sys::elevation::is_elevated() {
            return x + s.dp(2);
        }
        let lbl = "ADMIN";
        let (bw_txt, bh_txt) = self.measure(self.font_badge, lbl);
        let bw = bw_txt + s.dp(14);
        let bh = s.dp(20);
        let by = hdr_y + (hdr_h - bh) / 2;
        self.with_pm(|pm| {
            fill_rr_border(pm, (x as f32, by as f32, bw as f32, bh as f32), s.dpf(RAD_CTRL), p.err_bg, p.err_fg);
        });
        self.draw_text(self.font_badge, lbl, x + (bw - bw_txt) / 2, by + (bh - bh_txt) / 2, p.err_fg);
        x + bw + s.dp(10)
    }

    fn draw_sys_ram_card(&mut self, x: i32, y: i32, w: i32, clip: RectI, p: ThemePalette) -> i32 {
        let s = self.dpi_scale;
        let by = y + s.dp(270);
        let bh = s.dp(30);
        let gap = s.dp(8);
        let ([b_sb, b_p0, b_dp, b_rf], btn_block_h) = Self::layout_ram_action_buttons(
            x,
            by,
            w,
            s.dp(14),
            bh,
            gap,
            [s.dp(146), s.dp(104), s.dp(104), s.dp(100)],
        );
        let h = s.dp(270) + btn_block_h + s.dp(14);
        let card = RectI::new(x, y, w, h);
        if !Self::rect_in_clip(card, clip) {
            return y + h;
        }
        self.draw_sys_card_clipped(card, clip, p);

        let total_mb = self.sys_tab.snapshot.ram.total_mb;
        let in_use_mb = self.sys_tab.snapshot.ram.in_use_mb;
        let load_pct = self.sys_tab.snapshot.ram.load_pct;
        let sb_mb = self
            .sys_tab
            .snapshot
            .ram
            .standby_mb
            .unwrap_or(self.sys_tab.snapshot.ram.system_cache_mb);
        let mod_mb = self.sys_tab.snapshot.ram.modified_mb.unwrap_or(0);
        let free_mb = self
            .sys_tab
            .snapshot
            .ram
            .free_mb
            .unwrap_or(self.sys_tab.snapshot.ram.avail_mb.saturating_sub(sb_mb));
        let active_mb = in_use_mb.saturating_sub(mod_mb);
        let seg_sum = active_mb.saturating_add(sb_mb).saturating_add(mod_mb).saturating_add(free_mb);
        let tot = seg_sum.max(total_mb).max(1) as f32;
        let standby_exact = self.sys_tab.snapshot.ram.standby_exact;

        if y + s.dp(24) >= clip.y && y <= clip.y + clip.h {
            self.with_pm(|pm| {
                draw_icon(pm, IconKind::Activity, x as f32 + s.dpf(20.0), y as f32 + s.dpf(20.0), s.dpf(14.0), p.accent);
            });
        }
        let hdr = self.tr("Bộ nhớ RAM & Xả bộ đệm", "Memory & Cache Flush", "内存与缓存清理");
        self.draw_text_clipped(self.font_h2, hdr, x + s.dp(34), y + s.dp(11), p.ink_primary, clip);

        let (st_lbl, st_col) = if load_pct >= 88 {
            (self.tr("Căng", "High", "紧张"), p.status_danger)
        } else if load_pct >= 72 {
            (self.tr("Cao", "Warm", "偏高"), p.status_warn)
        } else {
            (self.tr("Ổn định", "Healthy", "健康"), p.status_ok)
        };
        let (stw, sth) = self.measure(self.font_badge, st_lbl);
        let pill_r = RectI::new(x + w - s.dp(14) - (stw + s.dp(16)), y + s.dp(10), stw + s.dp(16), s.dp(20));
        if let Some(vis) = Self::intersect_rect(pill_r, clip) {
            self.with_pm(|pm| {
                fill_rr_border(pm, (vis.x as f32, vis.y as f32, vis.w as f32, vis.h as f32), s.dpf(RAD_CTRL), p.bg_base, st_col);
            });
            self.draw_text_clipped(self.font_badge, st_lbl, pill_r.x + s.dp(8), pill_r.y + (pill_r.h - sth) / 2, st_col, vis);
        }

        let summary = format!("{:.1} / {:.1} GB ({load_pct}%)", in_use_mb as f64 / 1024.0, total_mb as f64 / 1024.0);
        let (sw, _) = self.measure(self.font_mono, &summary);
        self.draw_text_clipped(self.font_mono, &summary, pill_r.x - s.dp(10) - sw, y + s.dp(12), p.ink_primary, clip);

        let bar = RectI::new(x + s.dp(14), y + s.dp(36), w - s.dp(28), s.dp(16));
        if Self::rect_in_clip(bar, clip) {
            let segs = [
                (active_mb as f32 / tot, p.accent),
                (sb_mb as f32 / tot, p.status_warn),
                (mod_mb as f32 / tot, p.status_danger),
                (free_mb as f32 / tot, p.status_ok),
            ];
            self.with_pm(|pm| {
                fill_rr_border(pm, (bar.x as f32, bar.y as f32, bar.w as f32, bar.h as f32), s.dpf(5.0), p.bg_base, p.border_subtle);
                let mut sx = bar.x as f32 + 1.0;
                let inner_w = (bar.w as f32 - 2.0).max(0.0);
                for (frac, col) in segs {
                    let sw_px = (inner_w * frac.clamp(0.0, 1.0)).min((bar.x + bar.w) as f32 - 1.0 - sx);
                    if sw_px >= 1.0 {
                        fill_rr(pm, (sx, bar.y as f32 + 1.0, sw_px, (bar.h - 2) as f32), 2.5, col);
                        sx += sw_px;
                    }
                }
            });
        }

        let tile_gap = s.dp(8);
        let tile_w = ((w - s.dp(28) - tile_gap * 3) / 4).max(s.dp(60));
        let tile_y = y + s.dp(60);
        let tile_h = s.dp(24);
        let sb_pre = if standby_exact { "" } else { "~" };
        let tiles = [
            (p.accent, "Active", Self::fmt_mb(active_mb)),
            (p.status_warn, "Standby", format!("{sb_pre}{}", Self::fmt_mb(sb_mb))),
            (p.status_danger, "Modified", Self::fmt_mb(mod_mb)),
            (p.status_ok, "Free", Self::fmt_mb(free_mb)),
        ];
        for (i, (col, lbl, val)) in tiles.into_iter().enumerate() {
            let tr = RectI::new(x + s.dp(14) + i as i32 * (tile_w + tile_gap), tile_y, tile_w, tile_h);
            self.draw_legend_tile(tr, col, lbl, &val, clip, p);
        }

        self.draw_sys_sparkline(x + s.dp(14), y + s.dp(94), w - s.dp(28), clip, p);

        if self.sys_tab.flush_busy {
            let busy = self.tr("Đang xả RAM...", "Flushing RAM...", "正在清理内存…");
            self.draw_text_clipped(self.font_body, busy, x + s.dp(14), by + s.dp(6), p.status_ok, clip);
        } else {
            let sb_lbl = self.tr("Xả Standby", "Flush Standby", "清理备用");
            let p0_lbl = self.tr("Xả nhẹ (P0)", "Light (P0)", "轻量 (P0)");
            let dp_lbl = self.tr("Xả sâu", "Deep Flush", "深度清理");
            self.draw_sys_btn_clipped(b_sb, sb_lbl, BtnTone::PrimaryCta, Some(IconKind::Activity), SysCmd::FlushRam(FlushMode::Standby), clip);
            self.draw_sys_btn_clipped(b_p0, p0_lbl, BtnTone::Secondary, None, SysCmd::FlushRam(FlushMode::P0), clip);
            self.draw_sys_btn_clipped(b_dp, dp_lbl, BtnTone::Secondary, None, SysCmd::FlushRam(FlushMode::Deep), clip);
        }
        let rf_lbl = self.tr("Làm mới", "Refresh", "刷新");
        self.draw_sys_btn_clipped(b_rf, rf_lbl, BtnTone::Secondary, Some(IconKind::Shuffle), SysCmd::Refresh, clip);
        y + h
    }

    fn draw_table_header(&mut self, x: i32, y: i32, w: i32, cols: &[(i32, &str)], clip: RectI, p: ThemePalette) {
        for &(cx, lbl) in cols {
            self.draw_text_clipped(self.font_badge, lbl, cx, y, p.ink_muted, clip);
        }
        let s = self.dpi_scale;
        let div_y = (y + s.dp(18)) as f32;
        if div_y >= clip.y as f32 && div_y <= (clip.y + clip.h) as f32 {
            self.with_pm(|pm| {
                draw_divider_1px(pm, ((x + s.dp(14)) as f32, div_y), ((x + w - s.dp(14)) as f32, div_y), p.border_subtle);
            });
        }
    }

    fn draw_sys_procs_card(&mut self, x: i32, y: i32, w: i32, clip: RectI, p: ThemePalette) -> i32 {
        let s = self.dpi_scale;
        let count = self.sys_tab.snapshot.top_procs.len();
        let row_h = s.dp(32);
        let h = s.dp(62) + (count.max(1) as i32) * row_h + s.dp(8);
        let card = RectI::new(x, y, w, h);
        if !Self::rect_in_clip(card, clip) {
            return y + h;
        }
        self.draw_sys_card_clipped(card, clip, p);
        let hdr_base = self.tr("Top tiến trình chiếm RAM", "Top Memory Process Groups", "内存占用前十进程组");
        let hdr = format!("{hdr_base} ({count})");
        self.draw_text_clipped(self.font_h2, &hdr, x + s.dp(14), y + s.dp(12), p.ink_primary, clip);

        let (name_w, mem_x_opt, pin_x, btn_x) = Self::layout_proc_row_columns(
            x,
            w,
            (s.dp(14), s.dp(6)),
            (s.dp(90), s.dp(26)),
            s.dp(168),
            s.dp(110),
        );
        let th_y = y + s.dp(36);
        if let Some(mem_x) = mem_x_opt {
            self.draw_table_header(
                x,
                th_y,
                w,
                &[
                    (x + s.dp(14), self.tr("Ứng dụng", "Application", "应用")),
                    (mem_x, "Working Set / Private"),
                    (btn_x, self.tr("Thao tác", "Action", "操作")),
                ],
                clip,
                p,
            );
        } else {
            self.draw_table_header(
                x,
                th_y,
                w,
                &[
                    (x + s.dp(14), self.tr("Ứng dụng", "Application", "应用")),
                    (btn_x, self.tr("Thao tác", "Action", "操作")),
                ],
                clip,
                p,
            );
        }

        let mut ry = y + s.dp(60);
        if count == 0 {
            let empty = self.tr("Đang quét tiến trình...", "Scanning processes...", "正在扫描进程…");
            self.draw_text_clipped(self.font_small, empty, x + s.dp(14), ry + s.dp(6), p.ink_muted, clip);
            return y + h;
        }
        let max_ws = self.sys_tab.snapshot.top_procs.first().map(|g| g.working_set_mb).unwrap_or(1).max(1) as f32;
        for i in 0..count {
            let (exe_name, tree_label, ws_mb, priv_mb, user_killable) = {
                let g = &self.sys_tab.snapshot.top_procs[i];
                (g.exe_name.clone(), g.tree_label.clone(), g.working_set_mb, g.private_mb, g.user_killable)
            };
            let row_r = RectI::new(x + s.dp(8), ry, w - s.dp(16), row_h - s.dp(2));
            if let Some(vis) = Self::intersect_rect(row_r, clip) {
                let hov = row_r.contains(self.hover_pt.0, self.hover_pt.1);
                let frac = (ws_mb as f32 / max_ws).clamp(0.0, 1.0);
                self.with_pm(|pm| {
                    if hov {
                        fill_rr(pm, (vis.x as f32, vis.y as f32, vis.w as f32, vis.h as f32), s.dpf(RAD_CTRL), p.hover_row_bg);
                    }
                    let bw = ((row_r.w - s.dp(12)) as f32 * frac).max(3.0);
                    fill_rr(pm, (row_r.x as f32 + s.dpf(6.0), (row_r.y + row_r.h - 2) as f32, bw, 2.0), 1.0, p.accent_soft_bg);
                });
            }
            let name_txt = if tree_label.is_empty() { exe_name.clone() } else { tree_label };
            let nt = self.truncate(self.font_mono, &name_txt, name_w);
            self.draw_text_clipped(self.font_mono, &nt, x + s.dp(14), ry + s.dp(7), p.ink_primary, clip);
            if let Some(mem_x) = mem_x_opt {
                let mem_txt = format!("WS {} · Priv {}", Self::fmt_mb(ws_mb), Self::fmt_mb(priv_mb));
                self.draw_text_clipped(self.font_mono, &mem_txt, mem_x, ry + s.dp(7), p.ink_secondary, clip);
            }
            let btn_r = RectI::new(btn_x, ry + s.dp(3), s.dp(90), s.dp(24));
            if user_killable {
                let whitelisted = crate::core::sys_health::is_ram_whitelisted(&self.settings.ram_whitelist_apps, &exe_name);
                let pin_r = RectI::new(pin_x, ry + s.dp(3), s.dp(26), s.dp(24));
                self.draw_sys_btn_clipped(
                    pin_r,
                    "",
                    if whitelisted { BtnTone::SoftActive } else { BtnTone::Secondary },
                    Some(IconKind::Pin(whitelisted)),
                    SysCmd::ToggleWhitelistApp(exe_name.clone()),
                    clip,
                );
                if whitelisted {
                    let kept = self.tr("Đã giữ", "Protected", "已保护");
                    let (kw, _) = self.measure(self.font_badge, kept);
                    self.draw_text_clipped(self.font_badge, kept, btn_r.x + (btn_r.w - kw).max(0) / 2, ry + s.dp(8), p.status_ok, clip);
                } else {
                    let armed = self.sys_tab.confirm_kill_exe.as_ref().is_some_and(|(e, t)| {
                        t.elapsed().as_secs() < CONFIRM_KILL_TIMEOUT_SECS && e.eq_ignore_ascii_case(&exe_name)
                    });
                    let lbl = if armed { self.tr("Xác nhận?", "Force Kill?", "确认强杀?") } else { self.tr("Đóng", "Close", "关闭") };
                    let tone = if armed { BtnTone::StopAction } else { BtnTone::Secondary };
                    let cmd = if armed { SysCmd::ConfirmKillProc(exe_name) } else { SysCmd::ArmKillProc(exe_name) };
                    self.draw_sys_btn_clipped(btn_r, lbl, tone, None, cmd, clip);
                }
            } else {
                let prot = self.tr("Hệ thống", "Protected", "受保护");
                let (pw, _) = self.measure(self.font_badge, prot);
                self.draw_text_clipped(self.font_badge, prot, btn_r.x + (btn_r.w - pw).max(0) / 2, ry + s.dp(8), p.ink_muted, clip);
            }
            ry += row_h;
        }
        y + h
    }

    fn draw_sys_startup_card(&mut self, x: i32, y: i32, w: i32, clip: RectI, p: ThemePalette) -> i32 {
        let s = self.dpi_scale;
        let count = self.sys_tab.snapshot.startup_entries.len();
        let row_h = s.dp(32);
        let h = s.dp(62) + (count.max(1) as i32) * row_h + s.dp(8);
        let card = RectI::new(x, y, w, h);
        if !Self::rect_in_clip(card, clip) {
            return y + h;
        }
        self.draw_sys_card_clipped(card, clip, p);
        let hdr_base = self.tr("Khởi động cùng Windows (HKCU\\Run)", "Startup Apps (HKCU\\Run)", "开机启动项 (HKCU\\Run)");
        let hdr = format!("{hdr_base} · {count}");
        self.draw_text_clipped(self.font_h2, &hdr, x + s.dp(14), y + s.dp(12), p.ink_primary, clip);

        let nw = s.dp(180);
        let btn_w = s.dp(74);
        let btn_x = x + w - s.dp(14) - btn_w;
        let path_x = x + s.dp(202);
        let pw = (btn_x - s.dp(8) - path_x).max(s.dp(40));
        self.draw_table_header(
            x,
            y + s.dp(36),
            w,
            &[
                (x + s.dp(14), self.tr("Ứng dụng", "Application", "应用")),
                (path_x, self.tr("Đường dẫn", "Executable Path", "路径")),
                (btn_x, self.tr("Trạng thái", "State", "状态")),
            ],
            clip,
            p,
        );

        let mut ry = y + s.dp(60);
        if count == 0 {
            let empty = self.tr("Không có mục Startup HKCU.", "No HKCU Startup entries.", "无 HKCU 开机项。");
            self.draw_text_clipped(self.font_small, empty, x + s.dp(14), ry + s.dp(6), p.ink_muted, clip);
            return y + h;
        }
        for i in 0..count {
            let (name, exe_path, enabled) = {
                let ent = &self.sys_tab.snapshot.startup_entries[i];
                (ent.name.clone(), ent.exe_path.clone(), ent.enabled)
            };
            let row_r = RectI::new(x + s.dp(8), ry, w - s.dp(16), row_h - s.dp(2));
            if let Some(vis) = Self::intersect_rect(row_r, clip) {
                if row_r.contains(self.hover_pt.0, self.hover_pt.1) {
                    self.with_pm(|pm| {
                        fill_rr(pm, (vis.x as f32, vis.y as f32, vis.w as f32, vis.h as f32), s.dpf(RAD_CTRL), p.hover_row_bg);
                    });
                }
            }
            let nt = self.truncate(self.font_body, &name, nw);
            self.draw_text_clipped(self.font_body, &nt, x + s.dp(14), ry + s.dp(7), p.ink_primary, clip);
            let pt = self.truncate(self.font_mono, &exe_path, pw);
            self.draw_text_clipped(self.font_mono, &pt, path_x, ry + s.dp(8), p.ink_muted, clip);
            let btn_r = RectI::new(btn_x, ry + s.dp(3), btn_w, s.dp(24));
            let lbl = if enabled { "ON" } else { "OFF" };
            let tone = if enabled { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_sys_btn_clipped(btn_r, lbl, tone, None, SysCmd::ToggleStartup(name, !enabled), clip);
            ry += row_h;
        }
        y + h
    }
}
