use tiny_skia::PixmapMut;

use super::render::rgb;
use super::{HitAction, MenuInner, MenuPage, TrayAction, TrayMenuSnapshot};
use crate::platform::gfx::{fill_circle, fill_rr, fill_rr_border, RectI};

pub(super) fn natural_health_label(load_pct: u32, lang: &str) -> &'static str {
    if load_pct >= 85 {
        crate::core::i18n::tr(lang, "Căng thẳng", "Heavy Load", "高负载")
    } else if load_pct >= 70 {
        crate::core::i18n::tr(lang, "Trung bình", "Moderate", "中等负载")
    } else {
        crate::core::i18n::tr(lang, "Ổn định", "Healthy", "稳定")
    }
}
use crate::ui::icons::IconKind;
use crate::ui::theme::{with_alpha, RAD_CARD};

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn main_menu_pages(dev_mode: bool) -> Vec<MenuPage> {
    let mut pages = vec![
        MenuPage::MeetingDnd,
        MenuPage::Characters,
        MenuPage::System,
        MenuPage::QuickSettings,
    ];
    if dev_mode {
        pages.push(MenuPage::DevTools);
    }
    pages
}

impl MenuInner {
    pub(super) fn tr(
        snap: &TrayMenuSnapshot,
        vi: &'static str,
        en: &'static str,
        zh: &'static str,
    ) -> &'static str {
        crate::core::i18n::tr(&snap.lang, vi, en, zh)
    }

    pub(super) fn lang_code(snap: &TrayMenuSnapshot) -> &'static str {
        crate::core::i18n::I18nStore::normalize_lang(&snap.lang)
    }

    pub(super) fn build_main_zones(&mut self, snap: &TrayMenuSnapshot) {
        self.build_main_header(snap);
        self.build_main_rows(snap);
    }

    fn build_main_header(&mut self, snap: &TrayMenuSnapshot) {
        let win_w = self.win_w;
        let win_h = self.win_h;
        let sc = self.scale;
        let p = self.palette;
        if let Some(mut pm) = PixmapMut::from_bytes(&mut self.canvas, win_w as u32, win_h as u32) {
            let hdr_r = (
                sc.dpf(10.0),
                sc.dpf(10.0),
                win_w as f32 - sc.dpf(20.0),
                sc.dpf(108.0),
            );
            fill_rr_border(
                &mut pm,
                hdr_r,
                sc.dpf(RAD_CARD),
                p.bg_base,
                p.border_subtle,
            );
        }

        let vis_col = if snap.visible {
            p.status_ok
        } else {
            p.status_offline_dot
        };
        let mut c = self.ctx();
        c.blit_avatar_badge(sc.dp(18), sc.dp(18), sc.dp(32), snap);
        if let Some(mut pm) = PixmapMut::from_bytes(c.canvas, win_w as u32, win_h as u32) {
            fill_circle(&mut pm, sc.dpf(47.0), sc.dpf(47.0), sc.dpf(4.6), p.avatar_ring_bg);
            fill_circle(
                &mut pm,
                sc.dpf(47.0),
                sc.dpf(47.0),
                sc.dpf(3.2),
                with_alpha(vis_col, 255),
            );
        }

        let name = c
            .tmask
            .truncate(c.fonts.title, &snap.pet_display_name, win_w - sc.dp(82));
        c.draw_text(c.fonts.title, &name, (sc.dp(59), sc.dp(17)), p.ink_primary);

        let health_lbl = natural_health_label(u32::from(snap.sys_ram.load_pct), &snap.lang);
        let vis_word = if snap.visible {
            Self::tr(snap, "Desktop", "Desktop", "桌面")
        } else {
            Self::tr(snap, "Khay", "Tray", "托盘")
        };
        let status_line = format!("{health_lbl} · {vis_word}");
        c.draw_text(
            c.fonts.sub,
            &status_line,
            (sc.dp(59), sc.dp(35)),
            with_alpha(p.ink_secondary, 240),
        );
        // U2.3: Segmented RAM bar (OS · Apps · Free) + 'tnum' caption
        let bar_x = sc.dp(18);
        let bar_y = sc.dp(92);
        let bar_w = win_w - sc.dp(36);
        let bar_h = sc.dp(6);
        let tot = snap.sys_ram.total_mb.max(1) as f32;
        let used_f = (snap.sys_ram.in_use_mb as f32 / tot).clamp(0.0, 1.0);
        let os_f = (used_f * 0.32).clamp(0.0, used_f);
        let apps_f = (used_f - os_f).max(0.0);
        if let Some(mut pm) = PixmapMut::from_bytes(c.canvas, win_w as u32, win_h as u32) {
            fill_rr(&mut pm, (bar_x as f32, bar_y as f32, bar_w as f32, bar_h as f32), sc.dpf(3.0), p.bg_surface1);
            let os_w = (bar_w as f32 * os_f).round();
            let apps_w = (bar_w as f32 * apps_f).round();
            if os_w > 1.0 {
                fill_rr(&mut pm, (bar_x as f32, bar_y as f32, os_w, bar_h as f32), sc.dpf(2.0), p.accent);
            }
            if apps_w > 1.0 {
                fill_rr(&mut pm, (bar_x as f32 + os_w, bar_y as f32, apps_w, bar_h as f32), sc.dpf(2.0), p.status_ok);
            }
        }
        let used_g = snap.sys_ram.in_use_mb as f64 / 1024.0;
        let free_g = snap.sys_ram.avail_mb as f64 / 1024.0;
        let ram_cap = format!("OS·Apps {used_g:.1}G · Free {free_g:.1}G");
        c.draw_text(c.fonts.mono, &ram_cap, (bar_x, sc.dp(101)), p.ink_muted);

        let half_w = (win_w - sc.dp(42)) / 2;
        let vis_lbl = if snap.visible {
            Self::tr(snap, "Ẩn xuống khay", "Hide to Tray", "隐藏到托盘")
        } else {
            Self::tr(snap, "Hiện trên Desktop", "Show on Desktop", "显示在桌面")
        };
        c.draw_header_pill(
            RectI::new(sc.dp(18), sc.dp(57), half_w, sc.dp(28)),
            IconKind::Eye(snap.visible),
            vis_lbl,
            false,
            HitAction::Emit(TrayAction::ToggleVisible, true),
        );
        c.draw_header_pill(
            RectI::new(sc.dp(24) + half_w, sc.dp(57), half_w, sc.dp(28)),
            IconKind::Paw,
            "Pet Studio",
            true,
            HitAction::Emit(TrayAction::OpenStudio, true),
        );
    }

    fn build_main_rows(&mut self, snap: &TrayMenuSnapshot) {
        let sc = self.scale;
        let p = self.palette;
        let mut c = self.ctx();
        let mut y = sc.dp(126);
        let row_ink = rgb(p.ink_secondary);

        if let Some(rem) = snap.dnd_remaining_min {
            let status_lbl = if rem == 0 {
                Self::tr(
                    snap,
                    "Đang ẩn họp (Bật luôn)",
                    "Meeting DND (Indefinite)",
                    "会议免打扰（无限期）",
                )
                .to_string()
            } else {
                match Self::lang_code(snap) {
                    "en" => format!("Meeting DND · {rem}m left"),
                    "zh" => format!("会议免打扰 · 剩 {rem}分"),
                    _ => format!("Đang ẩn họp · còn {rem}p"),
                }
            };
            let resume_lbl = Self::tr(snap, "Bật lại", "Resume", "恢复");
            c.draw_dnd_active_banner(y, &status_lbl, resume_lbl);
            y += sc.dp(38);
        } else {
            let dnd_lbl = Self::tr(snap, "Tạm ẩn khi họp", "Meeting DND", "会议免打扰");
            let p30 = Self::tr(snap, "30p", "30m", "30分");
            let p_inf = Self::tr(snap, "Luôn", "All", "永久");
            c.draw_dnd_off_row(y, dnd_lbl, [(p30, 30), ("1h", 60), (p_inf, 0)]);
            y += sc.dp(34);
        }
        c.draw_separator(y);
        y += sc.dp(6);

        let qc_lbl = if snap.hotkey.is_empty() {
            Self::tr(snap, "Chat nhanh với Pet", "Quick Chat with Pet", "与宠物快捷聊天")
                .to_string()
        } else {
            match Self::lang_code(snap) {
                "en" => format!("Quick Chat ({})", snap.hotkey),
                "zh" => format!("快捷聊天 ({})", snap.hotkey),
                _ => format!("Chat nhanh với Pet ({})", snap.hotkey),
            }
        };
        c.draw_menu_row(
            y,
            IconKind::Chat,
            row_ink,
            &qc_lbl,
            "",
            HitAction::Emit(TrayAction::QuickChat, true),
        );
        y += sc.dp(32);

        c.draw_toggle_row(
            y,
            Self::tr(snap, "Ghost Mode", "Ghost Mode", "穿透模式"),
            snap.ghost_mode,
            HitAction::Emit(TrayAction::ToggleGhost, false),
        );
        y += sc.dp(32);

        c.draw_separator(y);
        y += sc.dp(6);

        c.draw_menu_row(
            y,
            IconKind::Shuffle,
            row_ink,
            Self::tr(snap, "Đổi nhân vật", "Switch Character", "切换角色"),
            "›",
            HitAction::GoPage(MenuPage::Characters),
        );
        y += sc.dp(32);

        let ram_used_g = snap.sys_ram.in_use_mb as f64 / 1024.0;
        let ram_tot_g = snap.sys_ram.total_mb as f64 / 1024.0;
        let ram_lbl = match Self::lang_code(snap) {
            "en" => format!("RAM {ram_used_g:.1}/{ram_tot_g:.1}G"),
            "zh" => format!("内存 {ram_used_g:.1}/{ram_tot_g:.1}G"),
            _ => format!("RAM {ram_used_g:.1}/{ram_tot_g:.1}G"),
        };
        let ram_col = if snap.sys_ram.load_pct >= 85 {
            rgb(p.status_warn)
        } else {
            row_ink
        };
        c.draw_menu_row(
            y,
            IconKind::Activity,
            ram_col,
            &ram_lbl,
            "›",
            HitAction::GoPage(MenuPage::System),
        );
        y += sc.dp(32);

        c.draw_menu_row(
            y,
            IconKind::Sliders,
            row_ink,
            Self::tr(snap, "Cài đặt nhanh", "Quick Settings", "快捷设置"),
            "›",
            HitAction::GoPage(MenuPage::QuickSettings),
        );
        y += sc.dp(32);

        if snap.dev_mode {
            c.draw_menu_row(
                y,
                IconKind::Code,
                rgb(p.accent_soft_fg),
                "AI & Dev",
                "›",
                HitAction::GoPage(MenuPage::DevTools),
            );
            y += sc.dp(32);
        }

        if let Some(st) = snap.desktop_ctl_state.as_deref() {
            c.draw_separator(y);
            y += sc.dp(6);
            let (lbl, act, badge, col) = if st == "paused" {
                (
                    Self::tr(
                        snap,
                        "Desktop Control: Tiếp tục",
                        "Desktop Control: Resume",
                        "Desktop Control: 继续",
                    ),
                    TrayAction::ResumeDesktopControl,
                    "PAUSED",
                    rgb(p.status_warn),
                )
            } else {
                (
                    Self::tr(
                        snap,
                        "Desktop Control: Tạm dừng",
                        "Desktop Control: Pause",
                        "Desktop Control: 暂停",
                    ),
                    TrayAction::PauseDesktopControl,
                    "LIVE",
                    row_ink,
                )
            };
            c.draw_menu_row(y, IconKind::Activity, col, lbl, badge, HitAction::Emit(act, true));
            y += sc.dp(32);
            c.draw_menu_row(
                y,
                IconKind::Close,
                row_ink,
                Self::tr(
                    snap,
                    "Desktop Control: Dừng ngay",
                    "Desktop Control: Stop",
                    "Desktop Control: 立即停止",
                ),
                "",
                HitAction::Emit(TrayAction::StopDesktopControl, true),
            );
            y += sc.dp(36);
        }

        c.draw_separator(y);
        y += sc.dp(6);
        c.draw_quick_action_footer_3(y, snap);
        y += sc.dp(34);
        c.draw_separator(y);
        y += sc.dp(6);
        c.draw_danger_row(
            y,
            IconKind::Close,
            Self::tr(snap, "Đóng Desktop Pet", "Quit Desktop Pet", "退出桌面宠物"),
            HitAction::Emit(TrayAction::Quit, true),
        );
    }

    pub(super) fn build_meeting_dnd_zones(&mut self, snap: &TrayMenuSnapshot) {
        let sc = self.scale;
        let p = self.palette;
        let mut c = self.ctx();
        c.draw_subpage_header(Self::tr(
            snap,
            "Tạm ẩn khi họp (DND)",
            "Meeting DND (Mute & Hide)",
            "会议免打扰（静音并隐藏）",
        ));
        let mut y = sc.dp(52);
        let row_ink = rgb(p.ink_secondary);
        let acc_ink = rgb(p.accent_soft_fg);
        if snap.dnd_remaining_min.is_some() {
            c.draw_menu_row(
                y,
                IconKind::Eye(true),
                rgb(p.status_ok),
                Self::tr(snap, "Bật lại Pet ngay", "Resume Pet Now", "立即恢复宠物"),
                "ON",
                HitAction::Emit(TrayAction::SetMeetingDnd(-1), true),
            );
            y += sc.dp(34);
            c.draw_separator(y);
            y += sc.dp(6);
        }
        c.draw_menu_row(
            y,
            IconKind::Clock,
            acc_ink,
            Self::tr(snap, "Tạm ẩn 30 phút", "Hide & Mute for 30 min", "静音并隐藏 30 分钟"),
            "30p",
            HitAction::Emit(TrayAction::SetMeetingDnd(30), true),
        );
        y += sc.dp(32);
        c.draw_menu_row(
            y,
            IconKind::Clock,
            row_ink,
            Self::tr(snap, "Tạm ẩn 1 giờ (60 phút)", "Hide & Mute for 1 hour", "静音并隐藏 1 小时"),
            "60p",
            HitAction::Emit(TrayAction::SetMeetingDnd(60), true),
        );
        y += sc.dp(32);
        c.draw_menu_row(
            y,
            IconKind::Pin(true),
            row_ink,
            Self::tr(
                snap,
                "Bật luôn (Không giới hạn)",
                "Hide & Mute Indefinitely",
                "无限期静音并隐藏",
            ),
            "∞",
            HitAction::Emit(TrayAction::SetMeetingDnd(0), true),
        );
    }

    fn favorite_toggle_props(
        snap: &TrayMenuSnapshot,
        p: crate::ui::theme::ThemePalette,
    ) -> ([u8; 3], String, &'static str) {
        let short_name = snap
            .pet_display_name
            .split(" · ")
            .next()
            .unwrap_or(&snap.pet_display_name);
        if snap.current_is_favorite {
            let lbl = match Self::lang_code(snap) {
                "en" => format!("Favorited: {short_name}"),
                "zh" => format!("已收藏: {short_name}"),
                _ => format!("Đã Yêu thích: {short_name}"),
            };
            (
                rgb(p.status_warn),
                lbl,
                Self::tr(snap, "Bỏ ×", "Remove ×", "移除 ×"),
            )
        } else {
            let lbl = match Self::lang_code(snap) {
                "en" => format!("+ Favorite: {short_name}"),
                "zh" => format!("+ 收藏: {short_name}"),
                _ => format!("+ Yêu thích: {short_name}"),
            };
            (rgb(p.ink_secondary), lbl, "")
        }
    }

    pub(super) fn build_characters_zones(&mut self, snap: &TrayMenuSnapshot) {
        let (scroll_y, max_scroll, win_h, sc, p) = (
            self.scroll_y,
            self.max_scroll,
            self.win_h,
            self.scale,
            self.palette,
        );
        let mut c = self.ctx();
        c.draw_subpage_header(Self::tr(snap, "Đổi nhân vật", "Characters", "切换角色"));
        let mut y = sc.dp(52) - scroll_y;

        if (sc.dp(48)..=win_h - sc.dp(36)).contains(&y) {
            let rand_badge = match Self::lang_code(snap) {
                "en" => format!("{} models", snap.all_models_count),
                "zh" => format!("{} 款", snap.all_models_count),
                _ => format!("{} mẫu", snap.all_models_count),
            };
            c.draw_menu_row(
                y,
                IconKind::Shuffle,
                rgb(p.accent_soft_fg),
                Self::tr(snap, "Đổi ngẫu nhiên", "Random Character", "随机切换角色"),
                &rand_badge,
                HitAction::Emit(TrayAction::RandomModel, true),
            );
        }
        y += sc.dp(32);

        let (fav_col, fav_lbl, fav_badge) = Self::favorite_toggle_props(snap, p);
        if (sc.dp(48)..=win_h - sc.dp(36)).contains(&y) {
            c.draw_menu_row(
                y,
                IconKind::Star(snap.current_is_favorite),
                fav_col,
                &fav_lbl,
                fav_badge,
                HitAction::Emit(TrayAction::ToggleCurrentFavorite, false),
            );
        }
        y += sc.dp(34);

        if (sc.dp(48)..=win_h - sc.dp(6)).contains(&y) {
            c.draw_separator(y);
        }
        y += sc.dp(6);

        if snap.favorites.is_empty() {
            if (sc.dp(48)..=win_h - sc.dp(26)).contains(&y) {
                c.draw_text(
                    c.fonts.sub,
                    Self::tr(
                        snap,
                        "Chưa có nhân vật yêu thích",
                        "No favorite characters yet",
                        "暂无收藏角色",
                    ),
                    (sc.dp(18), y + sc.dp(6)),
                    p.ink_muted,
                );
            }
            return;
        }
        let active_lbl = Self::tr(snap, "Đang dùng", "Active", "使用中");
        for it in &snap.favorites {
            if (sc.dp(48)..=win_h - sc.dp(36)).contains(&y) {
                let badge = if it.active { active_lbl } else { "" };
                c.draw_selectable_row(
                    y,
                    &it.label,
                    badge,
                    it.active,
                    HitAction::Emit(TrayAction::SelectPet(it.id.clone(), it.label.clone()), true),
                );
            }
            y += sc.dp(32);
        }
        c.draw_scrollbar_hint(scroll_y, max_scroll);
    }

    pub(super) fn build_devtools_zones(&mut self, snap: &TrayMenuSnapshot) {
        let sc = self.scale;
        let win_w = self.win_w;
        let win_h = self.win_h;
        let p = self.palette;
        let mut c = self.ctx();
        c.draw_subpage_header("AI & Dev");

        let mut y = sc.dp(50);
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
        let (status_txt, status_col) = if snap.online {
            ("IDE Online", p.status_ok)
        } else {
            ("IDE Offline", p.status_offline_dot)
        };
        c.draw_text(c.fonts.badge, status_txt, (sc.dp(18), y + sc.dp(9)), status_col);
        let quota_txt = if snap.metrics_line.is_empty() {
            Self::tr(snap, "Chưa có dữ liệu quota", "No quota metrics yet", "暂无配额数据")
                .to_string()
        } else {
            c.tmask
                .truncate(c.fonts.mono, &snap.metrics_line, card_w - sc.dp(16))
        };
        c.draw_text(
            c.fonts.mono,
            &quota_txt,
            (sc.dp(18), y + sc.dp(28)),
            with_alpha(p.ink_secondary, 235),
        );
        y += card_h + sc.dp(8);

        c.draw_separator(y);
        y += sc.dp(6);

        let row_ink = rgb(p.ink_secondary);
        c.draw_menu_row(
            y,
            IconKind::Code,
            row_ink,
            Self::tr(snap, "Mở Antigravity", "Open Antigravity", "打开 Antigravity"),
            "",
            HitAction::Emit(TrayAction::OpenIde, true),
        );
        y += sc.dp(32);
        c.draw_menu_row(
            y,
            IconKind::Bot,
            row_ink,
            Self::tr(snap, "Mở Gemini App", "Open Gemini App", "打开 Gemini App"),
            "",
            HitAction::Emit(TrayAction::OpenGemini, true),
        );
        y += sc.dp(32);
        c.draw_menu_row(
            y,
            IconKind::Shuffle,
            row_ink,
            Self::tr(snap, "Kết nối lại MCP", "Reconnect MCP", "重连 MCP"),
            "",
            HitAction::Emit(TrayAction::ForceReconnectMcp, true),
        );
    }

    pub(super) fn build_quick_settings_zones(&mut self, snap: &TrayMenuSnapshot) {
        let (win_w, sc, p) = (self.win_w, self.scale, self.palette);
        let mut c = self.ctx();
        c.draw_subpage_header(Self::tr(snap, "Cài đặt nhanh", "Quick Settings", "快捷设置"));
        let mut y = sc.dp(52);

        let focus_lbl = Self::tr(
            snap,
            "Hẹn giờ tập trung (25p)",
            "Focus Timer (25m)",
            "专注计时器 (25分)",
        );
        c.draw_toggle_row(
            y,
            focus_lbl,
            snap.focus_active,
            HitAction::Emit(TrayAction::ToggleFocusTimer, false),
        );
        y += sc.dp(32);

        c.draw_toggle_row(
            y,
            Self::tr(
                snap,
                "Tự ẩn khi Fullscreen",
                "Auto-hide Fullscreen",
                "全屏自动隐藏",
            ),
            snap.auto_hide_fullscreen,
            HitAction::Emit(TrayAction::ToggleFullscreenHide, false),
        );
        y += sc.dp(32);

        c.draw_toggle_row(
            y,
            Self::tr(snap, "Luôn nổi trên cùng", "Always on Top", "始终置顶"),
            snap.always_on_top,
            HitAction::Emit(TrayAction::ToggleTopmost, false),
        );
        y += sc.dp(36);

        c.draw_separator(y);
        y += sc.dp(8);

        c.draw_text(
            c.fonts.sub,
            Self::tr(snap, "Cỡ Pet", "Pet Size", "宠物尺寸"),
            (sc.dp(16), y + sc.dp(7)),
            with_alpha(p.ink_secondary, 240),
        );
        let seg_x0 = sc.dp(104);
        let seg_gap = sc.dp(6);
        let seg_w = (win_w - seg_x0 - sc.dp(14) - seg_gap * 2) / 3;
        let pill_h = sc.dp(28);
        for (i, (val, txt)) in [
            (128, Self::tr(snap, "Nhỏ", "S", "小")),
            (152, Self::tr(snap, "Vừa", "M", "中")),
            (184, Self::tr(snap, "Lớn", "L", "大")),
        ]
        .iter()
        .enumerate()
        {
            let active = match i {
                0 => snap.pet_size <= 136,
                1 => snap.pet_size > 136 && snap.pet_size <= 168,
                _ => snap.pet_size > 168,
            };
            c.draw_seg_pill(
                RectI::new(seg_x0 + i as i32 * (seg_w + seg_gap), y + sc.dp(1), seg_w, pill_h),
                txt,
                active,
                HitAction::Emit(TrayAction::SetSize(*val), false),
            );
        }
    }
}
