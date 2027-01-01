//! Wave U4.4: 0px-radius Top Processes Table with sortable column headers & 'tnum' metrics.
//! Split out of controls.rs / render.rs to stay well below the 800 LOC cap.

use std::time::Instant;

use crate::platform::gfx::{draw_divider_1px, fill_rr, fill_rr_border, RectI};
use crate::ui::studio::widgets::BtnTone;
use crate::ui::studio::{HitCmd, StudioWindow};
use crate::ui::theme::{ThemePalette, RAD_GRID};

use super::{SysCmd, CONFIRM_KILL_TIMEOUT_SECS};

impl StudioWindow {
    /// U4.4: Renders the 0px Top Processes data grid (Name · RAM 'tnum' · CPU 'tnum' · Whitelist/Kill)
    /// with clickable sortable column headers.
    pub(super) fn draw_sys_proc_table_0px(&mut self, x: i32, y: i32, w: i32, clip: RectI, p: ThemePalette) -> i32 {
        let s = self.dpi_scale;
        let pad = s.dp(12);
        let hdr_h = s.dp(28);
        let row_h = s.dp(32);

        let mut procs = self.sys_tab.snapshot.top_procs.clone();
        let sort_col = self.sys_tab.u4.proc_sort_col;
        let asc = self.sys_tab.u4.proc_sort_asc;
        procs.sort_by(|a, b| {
            let ord = match sort_col {
                0 => a.exe_name.to_ascii_lowercase().cmp(&b.exe_name.to_ascii_lowercase()),
                2 => a.count.cmp(&b.count).then_with(|| a.working_set_mb.cmp(&b.working_set_mb)),
                _ => a.working_set_mb.cmp(&b.working_set_mb),
            };
            if asc { ord } else { ord.reverse() }
        });

        let total_h = s.dp(34) + hdr_h + (procs.len().max(1) as i32) * row_h + s.dp(10);
        let card = RectI::new(x, y, w, total_h);
        if !Self::rect_in_clip(card, clip) {
            return y + total_h;
        }
        if let Some(vis) = Self::intersect_rect(card, clip) {
            self.with_pm(|pm| {
                fill_rr_border(pm, (vis.x as f32, vis.y as f32, vis.w as f32, vis.h as f32), RAD_GRID, p.bg_mantle, p.border_subtle);
            });
        }

        let title = self.tr("Bảng Top Tiến Trình (Click cột để sắp xếp)", "Top Processes Table (Click header to sort)", "进程内存表（点击表头排序）");
        self.draw_text_clipped(self.font_h2, title, x + pad, y + s.dp(8), p.ink_primary, clip);

        // Sortable header row (RAD_GRID 0px)
        let hy = y + s.dp(34);
        let hdr_r = RectI::new(x + 1, hy, w - 2, hdr_h);
        if let Some(vis) = Self::intersect_rect(hdr_r, clip) {
            self.with_pm(|pm| {
                fill_rr(pm, (vis.x as f32, vis.y as f32, vis.w as f32, vis.h as f32), RAD_GRID, p.bg_surface0);
                draw_divider_1px(pm, (vis.x as f32, (hy + hdr_h) as f32), ((vis.x + vis.w) as f32, (hy + hdr_h) as f32), p.border_subtle);
            });
        }

        let act_w = s.dp(122);
        let cpu_w = s.dp(64);
        let ram_w = s.dp(86);
        let name_x = x + pad;
        let act_x = x + w - pad - act_w;
        let cpu_x = act_x - s.dp(8) - cpu_w;
        let ram_x = cpu_x - s.dp(8) - ram_w;
        let name_w = (ram_x - name_x - s.dp(8)).max(s.dp(80));

        let arrow = |col: u8| -> &'static str {
            if sort_col == col { if asc { " ▲" } else { " ▼" } } else { "" }
        };
        let cols = [
            (0u8, RectI::new(name_x, hy, name_w, hdr_h), format!("{}{}", self.tr("Ứng dụng", "Application", "应用"), arrow(0))),
            (1u8, RectI::new(ram_x, hy, ram_w, hdr_h), format!("RAM{}", arrow(1))),
            (2u8, RectI::new(cpu_x, hy, cpu_w, hdr_h), format!("CPU{}", arrow(2))),
        ];
        for (cid, cr, lbl) in cols {
            self.draw_text_clipped(self.font_badge, &lbl, cr.x + s.dp(2), hy + s.dp(7), if sort_col == cid { p.accent } else { p.ink_secondary }, clip);
            if let Some(hit) = Self::intersect_rect(cr, clip) {
                self.zone(hit, HitCmd::SysU4(3, cid));
            }
        }
        self.draw_text_clipped(self.font_badge, self.tr("Ghim / Tác vụ", "Pin / Action", "白名单 / 操作"), act_x, hy + s.dp(7), p.ink_muted, clip);

        let mut ry = hy + hdr_h;
        if procs.is_empty() {
            self.draw_text_clipped(self.font_small, self.tr("Đang thu thập tiến trình…", "Collecting process list…", "正在采集进程…"), name_x, ry + s.dp(8), p.ink_muted, clip);
            return y + total_h;
        }

        let now = Instant::now();
        for (idx, grp) in procs.iter().enumerate() {
            let rr = RectI::new(x + 1, ry, w - 2, row_h);
            if let Some(vis) = Self::intersect_rect(rr, clip) {
                if idx % 2 == 1 {
                    self.with_pm(|pm| {
                        fill_rr(pm, (vis.x as f32, vis.y as f32, vis.w as f32, vis.h as f32), RAD_GRID, p.bg_base);
                    });
                }
                let exe_disp = if grp.count > 1 { format!("{} ({})", grp.exe_name, grp.count) } else { grp.exe_name.clone() };
                let name_tr = self.truncate(self.font_small, &exe_disp, name_w);
                self.draw_text_clipped(self.font_small, &name_tr, name_x, ry + s.dp(8), p.ink_primary, vis);

                let ram_s = if grp.working_set_mb >= 1024 {
                    format!("{:.1} GB", grp.working_set_mb as f64 / 1024.0)
                } else {
                    format!("{} MB", grp.working_set_mb)
                };
                self.draw_text_clipped(self.font_mono, &ram_s, ram_x, ry + s.dp(8), p.ink_primary, vis);
                self.draw_text_clipped(self.font_mono, "—", cpu_x, ry + s.dp(8), p.ink_muted, vis);

                let is_wl = self.settings.ram_whitelist_apps.iter().any(|w_exe| w_exe.eq_ignore_ascii_case(&grp.exe_name));
                let pin_r = RectI::new(act_x, ry + s.dp(4), s.dp(56), s.dp(24));
                let pin_lbl = if is_wl { self.tr("Đã ghim", "Pinned", "已锁定") } else { self.tr("Ghim", "Pin", "锁定") };
                self.draw_sys_btn_clipped(pin_r, pin_lbl, if is_wl { BtnTone::SoftActive } else { BtnTone::Secondary }, None, SysCmd::ToggleWhitelistApp(grp.exe_name.clone()), clip);

                if grp.user_killable && !is_wl {
                    let armed = self.sys_tab.confirm_kill_exe.as_ref().is_some_and(|(e, t)| {
                        e.eq_ignore_ascii_case(&grp.exe_name) && now.duration_since(*t).as_secs() < CONFIRM_KILL_TIMEOUT_SECS
                    });
                    let kill_r = RectI::new(pin_r.x + pin_r.w + s.dp(4), ry + s.dp(4), s.dp(60), s.dp(24));
                    let (klbl, ktone, kcmd) = if armed {
                        (self.tr("Dừng?", "Kill?", "结束?"), BtnTone::StopAction, SysCmd::ConfirmKillProc(grp.exe_name.clone()))
                    } else {
                        (self.tr("Dừng", "End", "结束"), BtnTone::Secondary, SysCmd::ArmKillProc(grp.exe_name.clone()))
                    };
                    self.draw_sys_btn_clipped(kill_r, klbl, ktone, None, kcmd, clip);
                }
            }
            ry += row_h;
        }
        y + total_h
    }
}
