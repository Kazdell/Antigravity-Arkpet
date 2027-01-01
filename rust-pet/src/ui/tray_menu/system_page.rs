use tiny_skia::PixmapMut;

use super::render::rgb;
use super::{HitAction, HitZone, MenuInner, TrayAction, TrayMenuSnapshot};
use crate::platform::gfx::{fill_circle, fill_rr, fill_rr_border, RectI};
use crate::platform::sys::memory::FlushMode;
use crate::ui::icons::IconKind;
use crate::ui::theme::{with_alpha, RAD_CARD, RAD_CTRL};

fn fmt_mb_compact(mb: u64) -> String {
    if mb >= 1024 {
        format!("{:.1}G", mb as f64 / 1024.0)
    } else {
        format!("{mb}M")
    }
}

impl MenuInner {
    pub(super) fn build_system_zones(&mut self, snap: &TrayMenuSnapshot) {
        let sc = self.scale;
        let win_w = self.win_w;
        let win_h = self.win_h;
        let p = self.palette;
        let mut c = self.ctx();

        let title = Self::tr(snap, "Hệ thống & RAM", "System & RAM", "系统与内存");
        c.draw_subpage_header(title);
        let mut y = sc.dp(50);

        // U2.4: Compact 2x2 health grid (CPU, RAM, MCP, Pet FPS — single flat surface, 'tnum')
        let g_gap = sc.dp(6);
        let tile_w = (win_w - sc.dp(20) - g_gap) / 2;
        let tile_h = sc.dp(34);
        let ram_val = format!("{}%", snap.sys_ram.load_pct);
        let mcp_val = if snap.online { "ON" } else { "OFF" };
        let tiles: [(&str, String, [u8; 4]); 4] = [
            ("CPU", "—".to_string(), p.ink_muted),
            ("RAM", ram_val, if snap.sys_ram.load_pct >= 85 { p.status_warn } else { p.status_ok }),
            ("MCP", mcp_val.to_string(), if snap.online { p.status_ok } else { p.ink_muted }),
            ("Pet FPS", if snap.visible { "60".to_string() } else { "0".to_string() }, p.accent),
        ];
        for (idx, (lbl, val, dot_col)) in tiles.iter().enumerate() {
            let col_i = (idx % 2) as i32;
            let row_i = (idx / 2) as i32;
            let tx = sc.dp(10) + col_i * (tile_w + g_gap);
            let ty = y + row_i * (tile_h + g_gap);
            if let Some(mut pm) = PixmapMut::from_bytes(c.canvas, win_w as u32, win_h as u32) {
                fill_rr_border(&mut pm, (tx as f32, ty as f32, tile_w as f32, tile_h as f32), sc.dpf(RAD_CTRL), p.bg_surface0, p.border_subtle);
                fill_circle(&mut pm, tx as f32 + sc.dpf(10.0), ty as f32 + tile_h as f32 * 0.5, sc.dpf(3.0), *dot_col);
            }
            c.draw_text(c.fonts.badge, lbl, (tx + sc.dp(18), ty + sc.dp(9)), p.ink_secondary);
            let (vw, _) = c.tmask.measure(c.fonts.mono, val);
            c.draw_text(c.fonts.mono, val, (tx + tile_w - vw - sc.dp(8), ty + sc.dp(9)), p.ink_primary);
        }
        y += tile_h * 2 + g_gap + sc.dp(8);

        let card_x = sc.dp(10);
        let card_w = win_w - sc.dp(20);
        let card_h = sc.dp(50);
        if let Some(mut pm) = PixmapMut::from_bytes(c.canvas, win_w as u32, win_h as u32) {
            fill_rr_border(
                &mut pm,
                (card_x as f32, y as f32, card_w as f32, card_h as f32),
                sc.dpf(RAD_CARD),
                with_alpha(p.bg_surface0, 245),
                p.border_subtle,
            );
        }
        let r = &snap.sys_ram;
        let used_g = r.in_use_mb as f64 / 1024.0;
        let total_g = r.total_mb as f64 / 1024.0;
        let avail_g = r.avail_mb as f64 / 1024.0;
        let standby_g = r.standby_mb.unwrap_or(r.system_cache_mb) as f64 / 1024.0;
        let sb_prefix = if r.standby_exact { "" } else { "~" };

        let line1 = format!("RAM {used_g:.1} / {total_g:.1} GB ({}%)", r.load_pct);
        let line2 = match Self::lang_code(snap) {
            "en" => format!("Avail {avail_g:.1}G · Standby {sb_prefix}{standby_g:.1}G"),
            "zh" => format!("可用 {avail_g:.1}G · 备用 {sb_prefix}{standby_g:.1}G"),
            _ => format!("Trống {avail_g:.1}G · Standby {sb_prefix}{standby_g:.1}G"),
        };
        let l1_col = if r.load_pct >= 85 {
            p.status_warn
        } else {
            p.ink_primary
        };
        c.draw_text(c.fonts.mono, &line1, (sc.dp(18), y + sc.dp(9)), l1_col);
        c.draw_text(
            c.fonts.mono,
            &line2,
            (sc.dp(18), y + sc.dp(28)),
            with_alpha(p.ink_secondary, 235),
        );
        y += card_h + sc.dp(8);

        if snap.ram_flush_busy {
            let busy_txt = Self::tr(
                snap,
                "Đang dọn RAM (chờ xác nhận UAC)...",
                "Flushing RAM (awaiting UAC)...",
                "正在清理内存（等待 UAC）…",
            );
            c.draw_text(c.fonts.sub, busy_txt, (sc.dp(16), y + sc.dp(7)), p.status_ok);
            y += sc.dp(34);
        } else {
            let gap = sc.dp(6);
            let btn_w = (card_w - gap * 2) / 3;
            let btn_h = sc.dp(28);
            let btns: [(&str, FlushMode, bool); 3] = [
                ("P0", FlushMode::P0, false),
                ("Standby", FlushMode::Standby, true),
                ("Deep", FlushMode::Deep, false),
            ];
            for (i, (lbl, mode, primary)) in btns.iter().enumerate() {
                let bx = card_x + i as i32 * (btn_w + gap);
                let zidx = c.zones.len();
                let hovered = c.hover_idx == Some(zidx);
                if let Some(mut pm) = PixmapMut::from_bytes(c.canvas, win_w as u32, win_h as u32) {
                    let rect = (bx as f32, y as f32, btn_w as f32, btn_h as f32);
                    if *primary {
                        let bg = if hovered { p.accent_hov } else { p.accent };
                        fill_rr(&mut pm, rect, sc.dpf(RAD_CTRL), bg);
                    } else {
                        let bg = if hovered {
                            p.bg_surface1
                        } else {
                            p.bg_surface0
                        };
                        let br = if hovered {
                            p.border_control
                        } else {
                            p.border_subtle
                        };
                        fill_rr_border(&mut pm, rect, sc.dpf(RAD_CTRL), bg, br);
                    }
                }
                let (tw, _) = c.tmask.measure(c.fonts.badge, lbl);
                let tcol = if *primary {
                    p.ink_on_accent
                } else {
                    p.ink_primary
                };
                c.draw_text(c.fonts.badge, lbl, (bx + (btn_w - tw) / 2, y + sc.dp(7)), tcol);
                c.zones.push(HitZone {
                    rect: RectI::new(bx, y, btn_w, btn_h),
                    action: HitAction::Emit(TrayAction::FlushRam(*mode), true),
                });
            }
            y += btn_h + sc.dp(8);
        }

        c.draw_separator(y);
        y += sc.dp(6);

        let alert_lbl = Self::tr(snap, "Cảnh báo RAM tự động", "RAM Auto-Alert", "自动内存提醒");
        c.draw_toggle_row(
            y,
            alert_lbl,
            snap.ram_alert_enabled,
            HitAction::Emit(TrayAction::ToggleRamAlert, false),
        );
        y += sc.dp(32);

        let is_fixed = snap.ram_alert_mode.eq_ignore_ascii_case("fixed");
        let mode_lbl = Self::tr(snap, "Ngưỡng cảnh báo", "Alert Threshold", "提醒阈值");
        let mode_badge = if is_fixed {
            format!("< {:.1}G", snap.ram_alert_avail_gb)
        } else {
            format!(">= {}%", snap.ram_alert_used_pct)
        };
        c.draw_menu_row(
            y,
            IconKind::Sliders,
            rgb(p.ink_secondary),
            mode_lbl,
            &mode_badge,
            HitAction::Emit(TrayAction::ToggleRamAlertMode, false),
        );
        y += sc.dp(34);

        if snap.is_elevated {
            let drop_lbl = Self::tr(snap, "Ngắt quyền Admin", "Drop Admin", "退出管理员模式");
            c.draw_menu_row(
                y,
                IconKind::Close,
                rgb(p.err_fg),
                drop_lbl,
                "ADMIN",
                HitAction::Emit(TrayAction::DropAdmin, true),
            );
            y += sc.dp(34);
        }

        c.draw_separator(y);
        y += sc.dp(6);

        let top_hdr = Self::tr(
            snap,
            "TOP TIẾN TRÌNH CHIẾM RAM",
            "TOP MEMORY PROCESSES",
            "内存占用前五进程",
        );
        c.draw_text(
            c.fonts.badge,
            top_hdr,
            (sc.dp(16), y),
            with_alpha(p.ink_muted, 230),
        );
        y += sc.dp(18);

        if snap.sys_top_procs.is_empty() {
            let empty = Self::tr(snap, "Đang quét...", "Scanning...", "扫描中…");
            c.draw_text(c.fonts.sub, empty, (sc.dp(16), y + sc.dp(2)), p.ink_muted);
        } else {
            for grp in snap.sys_top_procs.iter().take(5) {
                let left = if grp.count > 1 {
                    format!("{} ({})", grp.exe_name, grp.count)
                } else {
                    grp.exe_name.clone()
                };
                let right = fmt_mb_compact(grp.working_set_mb);
                let (rw, _) = c.tmask.measure(c.fonts.mono, &right);
                let max_lw = win_w - sc.dp(44) - rw;
                let left_trunc = c.tmask.truncate(c.fonts.mono, &left, max_lw);
                c.draw_text(
                    c.fonts.mono,
                    &left_trunc,
                    (sc.dp(16), y + sc.dp(3)),
                    with_alpha(p.ink_primary, 235),
                );
                c.draw_text(
                    c.fonts.mono,
                    &right,
                    (win_w - sc.dp(18) - rw, y + sc.dp(3)),
                    with_alpha(p.ink_secondary, 235),
                );
                y += sc.dp(22);
            }
        }
    }
}
