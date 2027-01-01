//! Wave U4.5 & U4.6: Automation SettingsCard/Expander, Snooze Alerts 24h (M-UI-08) & Log Level Filter.
//! Split out of tab_system/mod.rs & controls.rs to keep all files well under 800 LOC.

use crate::platform::gfx::{fill_rr_border, RectI};
use crate::ui::icons::IconKind;
use crate::ui::studio::widgets::SettingsCardSpec;
use crate::ui::studio::widgets::BtnTone;
use crate::ui::studio::{HitCmd, StudioWindow};
use crate::ui::theme::{ThemePalette, RAD_GRID};

use super::SysCmd;

impl StudioWindow {
    /// Handles lightweight Wave U4 UI commands without bloating controls.rs.
    pub(in crate::ui::studio) fn handle_sys_u4_cmd(&mut self, kind: u8, arg: u8) {
        match kind {
            1 => {
                // Spike click-to-inspect toggle (M-UI-06)
                if self.sys_tab.u4.inspected_spike == Some(arg) {
                    self.sys_tab.u4.inspected_spike = None;
                } else {
                    self.sys_tab.u4.inspected_spike = Some(arg);
                }
            }
            2 => {
                // Toggle Xem trước dọn dẹp drawer (M-UI-07)
                self.sys_tab.u4.cleanup_drawer_open = !self.sys_tab.u4.cleanup_drawer_open;
            }
            3 => {
                // U4.4: Sort Top Processes table by column
                if self.sys_tab.u4.proc_sort_col == arg {
                    self.sys_tab.u4.proc_sort_asc = !self.sys_tab.u4.proc_sort_asc;
                } else {
                    self.sys_tab.u4.proc_sort_col = arg;
                    self.sys_tab.u4.proc_sort_asc = arg == 0;
                }
            }
            4 => {
                // U4.5: Toggle Automation SettingsExpander
                self.sys_tab.u4.auto_expanded = !self.sys_tab.u4.auto_expanded;
            }
            5 => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let next_epoch = if now < self.settings.snooze_alerts_until_epoch {
                    0
                } else {
                    now.saturating_add(86_400)
                };
                self.settings.snooze_alerts_until_epoch = next_epoch;
                self.patch_setting("snoozeAlertsUntilEpoch", serde_json::Value::from(next_epoch));
                let msg = if next_epoch > 0 {
                    self.tr(
                        "Đã tạm ẩn cảnh báo RAM trong 24h.",
                        "RAM alerts snoozed for 24h.",
                        "已静音内存提醒 24 小时。",
                    )
                } else {
                    self.tr(
                        "Đã bật lại cảnh báo RAM.",
                        "RAM alerts resumed.",
                        "已恢复内存提醒。",
                    )
                };
                self.set_banner(msg, true);
            }
            6 => {
                // U4.6: System log level filter (0=ALL, 1=INFO, 2=WARN, 3=ERR)
                self.sys_tab.u4.log_level_filter = arg.min(3);
            }
            _ => {}
        }
        self.invalidate();
    }

    pub(super) fn sys_automation_card_height(&self) -> i32 {
        let s = self.dpi_scale;
        let exp_h = if self.sys_tab.u4.auto_expanded { s.dp(88) } else { 0 };
        s.dp(56) + s.dp(56) + exp_h + s.dp(120)
    }

    /// U4.5 + U4.6: SettingsCard & SettingsExpander for RAM alerts, exclusions, Snooze 24h (M-UI-08) & Log filter.
    pub(super) fn draw_sys_automation_section(&mut self, x: i32, y: i32, w: i32, clip: RectI, p: ThemePalette) -> i32 {
        let s = self.dpi_scale;
        let mut cy = y;

        // Card 1: SettingsCard for persistent Snooze Alerts 24h (M-UI-08)
        let snooze_r = RectI::new(x, cy, w, s.dp(48));
        if Self::rect_in_clip(snooze_r, clip) {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let rem_secs = self.settings.snooze_alerts_until_epoch.saturating_sub(now);
            let on = rem_secs > 0;
            let rem_h = rem_secs.div_ceil(3600).clamp(1, 24);
            let lbl_owned = if on {
                format!("{} {rem_h}h", self.tr("Còn", "Left", "剩"))
            } else {
                self.tr("Bật 24h", "Snooze", "静音24h").to_string()
            };
            let trail = self.draw_settings_card(
                snooze_r,
                &SettingsCardSpec {
                    icon: Some(IconKind::Clock),
                    title: self.tr("Tạm ẩn cảnh báo 24h", "Snooze Alerts 24h", "暂停提醒 24 小时"),
                    caption: Some(self.tr("Tạm tắt pop-up cảnh báo RAM khi đang họp hoặc chơi game", "Mute RAM alert popups for 24 hours", "会议或游戏期间静音内存提醒")),
                },
                s.dp(88),
            );
            let btn_r = RectI::new(trail.x, trail.y + s.dp(11), s.dp(86), s.dp(26));
            self.draw_pill_btn_clipped(&btn_r, &lbl_owned, if on { BtnTone::SoftActive } else { BtnTone::Secondary }, None, Some(clip));
            if let Some(hit) = Self::intersect_rect(btn_r, clip) {
                self.zone(hit, HitCmd::SysU4(5, 0));
            }
        }
        cy += s.dp(56);

        // Card 2: SettingsExpander for RAM Thresholds, Auto-Clean & Game/IDE Exclusions
        let exp_r = RectI::new(x, cy, w, s.dp(48));
        let expanded = self.sys_tab.u4.auto_expanded;
        let wl_count = self.settings.ram_whitelist_apps.len();
        let cap = format!("Ngưỡng >= {}% · Loại trừ {wl_count} app/game/IDE", self.settings.ram_alert_used_pct);
        if Self::rect_in_clip(exp_r, clip) {
            self.draw_settings_expander_header(
                exp_r,
                &SettingsCardSpec {
                    icon: Some(IconKind::Sliders),
                    title: self.tr("Tự động hóa RAM & Danh sách loại trừ", "RAM Automation & Exclusions", "内存自动化与排除列表"),
                    caption: Some(&cap),
                },
                expanded,
                HitCmd::SysU4(4, 0),
            );
        }
        cy += s.dp(54);

        if expanded {
            let body = RectI::new(x, cy, w, s.dp(82));
            if let Some(vis) = Self::intersect_rect(body, clip) {
                self.with_pm(|pm| {
                    fill_rr_border(pm, (vis.x as f32, vis.y as f32, vis.w as f32, vis.h as f32), s.dpf(4.0), p.bg_base, p.border_subtle);
                });
                let wl_line = if self.settings.ram_whitelist_apps.is_empty() {
                    self.tr("Loại trừ: chưa ghim app nào (ghim trong bảng Tiến trình).", "Exclusions: none pinned yet (pin in Processes table).", "排除列表：暂无锁定应用。").to_string()
                } else {
                    format!("Loại trừ: {}", self.settings.ram_whitelist_apps.join(", "))
                };
                let wl_tr = self.truncate(self.font_small, &wl_line, w - s.dp(24));
                self.draw_text_clipped(self.font_small, &wl_tr, x + s.dp(12), cy + s.dp(10), p.ink_secondary, vis);
                let b_en = RectI::new(x + s.dp(12), cy + s.dp(42), s.dp(146), s.dp(26));
                let en_lbl = if self.settings.ram_alert_enabled {
                    self.tr("Cảnh báo tự động: BẬT", "Auto-Alert: ON", "自动提醒：开")
                } else {
                    self.tr("Cảnh báo tự động: TẮT", "Auto-Alert: OFF", "自动提醒：关")
                };
                self.draw_sys_btn_clipped(b_en, en_lbl, if self.settings.ram_alert_enabled { BtnTone::SoftActive } else { BtnTone::Secondary }, None, SysCmd::ToggleAlertEnabled, clip);
            }
            cy += s.dp(88);
        }

        // U4.6: Compact System Log panel with INFO / WARN / ERR filter chips (not color-only)
        let filt = self.sys_tab.u4.log_level_filter;
        let mut fx = x;
        for (idx, lbl) in [(0u8, "ALL"), (1u8, "INFO"), (2u8, "WARN"), (3u8, "ERR")] {
            let bw = self.measure(self.font_badge, lbl).0 + s.dp(14);
            let r = RectI::new(fx, cy, bw, s.dp(22));
            self.draw_pill_btn_clipped(&r, lbl, if filt == idx { BtnTone::SoftActive } else { BtnTone::Secondary }, None, Some(clip));
            if let Some(hit) = Self::intersect_rect(r, clip) {
                self.zone(hit, HitCmd::SysU4(6, idx));
            }
            fx += bw + s.dp(6);
        }
        cy += s.dp(28);

        let log_r = RectI::new(x, cy, w, s.dp(84));
        if let Some(vis) = Self::intersect_rect(log_r, clip) {
            self.with_pm(|pm| {
                fill_rr_border(pm, (vis.x as f32, vis.y as f32, vis.w as f32, vis.h as f32), RAD_GRID, p.bg_crust, p.border_subtle);
            });
            let diags = crate::core::diagnostic_logs();
            let mut ly = log_r.y + s.dp(6);
            for line in diags.iter().rev().take(12) {
                if ly + s.dp(16) > log_r.y + log_r.h - s.dp(4) {
                    break;
                }
                let lo = line.to_ascii_lowercase();
                let (lvl, tag, col) = if lo.contains("err") || lo.contains("fail") {
                    (3u8, "[ERR ]", p.err_fg)
                } else if lo.contains("warn") || lo.contains("ram") {
                    (2u8, "[WARN]", p.status_warn)
                } else {
                    (1u8, "[INFO]", p.ink_secondary)
                };
                if filt != 0 && filt != lvl {
                    continue;
                }
                let txt = self.truncate(self.font_mono, &format!("{tag} {line}"), log_r.w - s.dp(14));
                self.draw_text_clipped(self.font_mono, &txt, log_r.x + s.dp(8), ly, col, vis);
                ly += s.dp(16);
            }
        }
        cy + s.dp(92)
    }
}
