use tiny_skia::PixmapMut;

use super::render::{rgb, with_alpha};
use super::{HitAction, MenuInner, MenuPage, TrayAction, TrayMenuSnapshot, TrayPetItem};
use crate::platform::gfx::{fill_ambient_glow, fill_circle, fill_rr, stroke_top_rim, RectI};
use crate::ui::icons::IconKind;
use crate::ui::theme::{
    ACCENT_RGB, ACCENT_SOFT_FG, AVATAR_RING_BG, BG_CARD, INK_MUTED, INK_PRIMARY, INK_SECONDARY,
    OK_FG, RAD_CARD, STATUS_OFFLINE_DOT, TOP_RIM, WARN_FG,
};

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
        if let Some(mut pm) = PixmapMut::from_bytes(&mut self.canvas, win_w as u32, win_h as u32) {
            let hdr_r = (sc.dpf(10.0), sc.dpf(10.0), win_w as f32 - sc.dpf(20.0), sc.dpf(90.0));
            let rad = sc.dpf(RAD_CARD);
            fill_rr(&mut pm, hdr_r, rad, BG_CARD);
            stroke_top_rim(&mut pm, hdr_r, rad, TOP_RIM);
            fill_ambient_glow(
                &mut pm,
                (sc.dpf(36.0), sc.dpf(36.0)),
                sc.dpf(90.0),
                hdr_r,
                rad,
                ACCENT_RGB,
                20,
            );
        }

        let (status_txt, status_col) = if snap.online {
            ("Online", OK_FG)
        } else {
            ("Offline", STATUS_OFFLINE_DOT)
        };

        let mut c = self.ctx();
        c.blit_avatar_badge(sc.dp(18), sc.dp(18), sc.dp(36), snap);
        if let Some(mut pm) = PixmapMut::from_bytes(c.canvas, win_w as u32, win_h as u32) {
            fill_circle(&mut pm, sc.dpf(49.0), sc.dpf(49.0), sc.dpf(5.0), AVATAR_RING_BG);
            fill_circle(
                &mut pm,
                sc.dpf(49.0),
                sc.dpf(49.0),
                sc.dpf(3.6),
                with_alpha(status_col, 255),
            );
        }

        let name = c.tmask.truncate(c.fonts.title, &snap.pet_display_name, win_w - sc.dp(135));
        c.draw_text(c.fonts.title, &name, (sc.dp(62), sc.dp(17)), INK_PRIMARY);

        let (sw, _) = c.tmask.measure(c.fonts.badge, status_txt);
        c.draw_text(c.fonts.badge, status_txt, (win_w - sc.dp(20) - sw, sc.dp(20)), status_col);

        let sub = if snap.metrics_line.is_empty() {
            "Desktop Companion · Live Spine 3.8".to_string()
        } else {
            c.tmask.truncate(c.fonts.sub, &snap.metrics_line, win_w - sc.dp(86))
        };
        c.draw_text(c.fonts.sub, &sub, (sc.dp(62), sc.dp(36)), with_alpha(INK_SECONDARY, 240));

        let half_w = (win_w - sc.dp(44)) / 2;
        let vis_lbl = if snap.visible {
            Self::tr(snap, "Ẩn xuống khay", "Hide to Tray", "隐藏到托盘")
        } else {
            Self::tr(snap, "Hiện trên Desktop", "Show on Desktop", "显示在桌面")
        };
        c.draw_header_pill(
            RectI::new(sc.dp(18), sc.dp(62), half_w, sc.dp(28)),
            IconKind::Eye(snap.visible),
            vis_lbl,
            false,
            HitAction::Emit(TrayAction::ToggleVisible, true),
        );
        c.draw_header_pill(
            RectI::new(sc.dp(24) + half_w, sc.dp(62), half_w, sc.dp(28)),
            IconKind::Paw,
            "Pet Studio",
            true,
            HitAction::Emit(TrayAction::OpenStudio, true),
        );
    }

    fn build_main_rows(&mut self, snap: &TrayMenuSnapshot) {
        let sc = self.scale;
        let mut c = self.ctx();
        let mut y = sc.dp(108);
        let row_ink = rgb(INK_SECONDARY);

        // 1-click Meeting DND at the top of main rows
        if let Some(rem) = snap.dnd_remaining_min {
            let status_lbl = if rem == 0 {
                Self::tr(snap, "Đang ẩn họp (Bật luôn)", "Meeting DND (Indefinite)", "会议免打扰（无限期）")
                    .to_string()
            } else {
                match Self::lang_code(snap) {
                    "en" => format!("Meeting DND · {rem}m left"),
                    "zh" => format!("会议免打扰 · 剩 {rem}分"),
                    _ => format!("Đang ẩn họp · còn {rem}p"),
                }
            };
            let resume_lbl = Self::tr(snap, "Bật lại Pet ngay", "Resume Pet", "立即恢复宠物");
            c.draw_dnd_active_banner(y, &status_lbl, resume_lbl);
            y += sc.dp(38);
        } else {
            let dnd_lbl = Self::tr(snap, "Tạm ẩn khi họp (DND)", "Meeting DND", "会议免打扰");
            let p30 = Self::tr(snap, "30p", "30m", "30分");
            let p_inf = Self::tr(snap, "Luôn", "All", "永久");
            c.draw_dnd_off_row(y, dnd_lbl, [(p30, 30), ("1h", 60), (p_inf, 0)]);
            y += sc.dp(34);
        }
        c.draw_separator(y);
        y += sc.dp(6);

        let qc_hint = if snap.hotkey.is_empty() { "" } else { snap.hotkey.as_str() };
        c.draw_menu_row(
            y,
            IconKind::Chat,
            row_ink,
            Self::tr(snap, "Chat nhanh với Pet", "Quick Chat with Pet", "与宠物快捷聊天"),
            qc_hint,
            HitAction::Emit(TrayAction::QuickChat, true),
        );
        y += sc.dp(32);
        let (focus_lbl, focus_badge, focus_col) = if snap.focus_active {
            (
                Self::tr(snap, "Tắt hẹn giờ tập trung", "Stop Focus Timer", "停止专注计时"),
                "ON",
                rgb(WARN_FG),
            )
        } else {
            (
                Self::tr(snap, "Hẹn giờ tập trung (25p)", "Focus Timer (25m)", "专注计时器 (25分)"),
                "",
                row_ink,
            )
        };
        c.draw_menu_row(
            y,
            IconKind::Clock,
            focus_col,
            focus_lbl,
            focus_badge,
            HitAction::Emit(TrayAction::ToggleFocusTimer, true),
        );
        y += sc.dp(32);
        c.draw_menu_row(
            y,
            IconKind::Code,
            row_ink,
            Self::tr(snap, "Mở / Đánh thức Antigravity", "Open / Wake Antigravity", "打开 / 唤醒 Antigravity"),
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
        y += sc.dp(36);
        c.draw_separator(y);
        y += sc.dp(6);

        let (fav_col, fav_lbl, fav_badge) = Self::favorite_toggle_props(snap);
        c.draw_menu_row(
            y,
            IconKind::Star(snap.current_is_favorite),
            fav_col,
            &fav_lbl,
            fav_badge,
            HitAction::Emit(TrayAction::ToggleCurrentFavorite, false),
        );
        y += sc.dp(32);
        let fav_col_lbl = match Self::lang_code(snap) {
            "en" => format!("Favorites ({})", snap.favorites.len()),
            "zh" => format!("我的收藏 ({})", snap.favorites.len()),
            _ => format!("Bộ sưu tập Yêu thích ({})", snap.favorites.len()),
        };
        c.draw_menu_row(y, IconKind::Star(true), row_ink, &fav_col_lbl, "›", HitAction::GoPage(MenuPage::Favorites));
        y += sc.dp(32);
        c.draw_menu_row(
            y,
            IconKind::Shuffle,
            row_ink,
            Self::tr(snap, "Đổi nhân vật ngẫu nhiên", "Random Character", "随机切换角色"),
            &format!("{} models", snap.all_models_count),
            HitAction::Emit(TrayAction::RandomModel, true),
        );
        y += sc.dp(32);
        let prof_lbl = match Self::lang_code(snap) {
            "en" => format!("Custom Pose ({})", snap.profiles.len()),
            "zh" => format!("自定义动作 ({})", snap.profiles.len()),
            _ => format!("Nhân vật Custom Pose ({})", snap.profiles.len()),
        };
        c.draw_menu_row(y, IconKind::Layers, row_ink, &prof_lbl, "›", HitAction::GoPage(MenuPage::Profiles));
        y += sc.dp(32);
        let comp_lbl = match Self::lang_code(snap) {
            "en" => format!("Companions & Swarm ({}/{})", snap.companions.len(), snap.max_companions.max(1)),
            "zh" => format!("副宠与 Swarm ({}/{})", snap.companions.len(), snap.max_companions.max(1)),
            _ => format!("Pet phụ & Swarm ({}/{})", snap.companions.len(), snap.max_companions.max(1)),
        };
        c.draw_menu_row(y, IconKind::Users, row_ink, &comp_lbl, "›", HitAction::GoPage(MenuPage::Companions));
        y += sc.dp(32);
        c.draw_menu_row(
            y,
            IconKind::Sliders,
            row_ink,
            Self::tr(snap, "Cài đặt nhanh & HUD", "Quick Settings & HUD", "快捷设置与 HUD"),
            "›",
            HitAction::GoPage(MenuPage::Settings),
        );
        y += sc.dp(36);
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
        let mut c = self.ctx();
        c.draw_subpage_header(Self::tr(
            snap,
            "Tạm ẩn khi họp (DND)",
            "Meeting DND (Mute & Hide)",
            "会议免打扰（静音并隐藏）",
        ));
        let mut y = sc.dp(52);
        let row_ink = rgb(INK_SECONDARY);
        let acc_ink = rgb(ACCENT_SOFT_FG);
        if snap.dnd_remaining_min.is_some() {
            c.draw_menu_row(
                y,
                IconKind::Eye(true),
                rgb(OK_FG),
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
            Self::tr(snap, "Bật luôn (Không giới hạn)", "Hide & Mute Indefinitely", "无限期静音并隐藏"),
            "∞",
            HitAction::Emit(TrayAction::SetMeetingDnd(0), true),
        );
    }

    fn favorite_toggle_props(snap: &TrayMenuSnapshot) -> ([u8; 3], String, &'static str) {
        if snap.current_is_favorite {
            let lbl = match Self::lang_code(snap) {
                "en" => format!("Favorited: {}", snap.pet_display_name),
                "zh" => format!("已收藏: {}", snap.pet_display_name),
                _ => format!("Đã Yêu thích: {}", snap.pet_display_name),
            };
            (rgb(WARN_FG), lbl, Self::tr(snap, "Bỏ ×", "Remove ×", "移除 ×"))
        } else {
            let lbl = match Self::lang_code(snap) {
                "en" => format!("+ Favorite: {}", snap.pet_display_name),
                "zh" => format!("+ 收藏: {}", snap.pet_display_name),
                _ => format!("+ Yêu thích: {}", snap.pet_display_name),
            };
            (rgb(INK_SECONDARY), lbl, "")
        }
    }

    pub(super) fn build_favorites_zones(&mut self, snap: &TrayMenuSnapshot) {
        let (scroll_y, max_scroll, win_h, sc) = (self.scroll_y, self.max_scroll, self.win_h, self.scale);
        let mut c = self.ctx();
        c.draw_subpage_header(Self::tr(snap, "Bộ sưu tập Yêu thích", "Favorites", "我的收藏"));
        let mut y = sc.dp(52) - scroll_y;
        let (fav_col, fav_lbl, fav_badge) = Self::favorite_toggle_props(snap);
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
                    Self::tr(snap, "Chưa có nhân vật yêu thích", "No favorite characters yet", "暂无收藏角色"),
                    (sc.dp(18), y + sc.dp(6)),
                    INK_MUTED,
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

    pub(super) fn build_pet_list_zones(
        &mut self,
        snap: &TrayMenuSnapshot,
        title: &str,
        items: &[TrayPetItem],
        empty_msg: &str,
    ) {
        let (scroll_y, max_scroll, win_h, sc) = (self.scroll_y, self.max_scroll, self.win_h, self.scale);
        let mut c = self.ctx();
        c.draw_subpage_header(title);
        if items.is_empty() {
            c.draw_text(c.fonts.sub, empty_msg, (sc.dp(18), sc.dp(66)), INK_MUTED);
            return;
        }
        let active_lbl = Self::tr(snap, "Đang dùng", "Active", "使用中");
        let mut y = sc.dp(52) - scroll_y;
        for it in items {
            if y >= sc.dp(48) && y + sc.dp(30) <= win_h - sc.dp(6) {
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

    pub(super) fn build_companions_zones(&mut self, snap: &TrayMenuSnapshot) {
        let (win_h, sc) = (self.win_h, self.scale);
        let mut c = self.ctx();
        let row_ink = rgb(INK_SECONDARY);
        let acc_ink = rgb(ACCENT_SOFT_FG);
        let sub_hdr = match Self::lang_code(snap) {
            "en" => format!("Companions & Swarm ({}/{})", snap.companions.len(), snap.max_companions.max(1)),
            "zh" => format!("副宠与 Swarm ({}/{})", snap.companions.len(), snap.max_companions.max(1)),
            _ => format!("Pet phụ & Swarm ({}/{})", snap.companions.len(), snap.max_companions.max(1)),
        };
        c.draw_subpage_header(&sub_hdr);
        let mut y = sc.dp(52);
        c.draw_menu_row(
            y,
            IconKind::Paw,
            acc_ink,
            Self::tr(snap, "+ Thả Pet phụ ngẫu nhiên", "+ Random Companion", "+ 随机添加副宠"),
            "",
            HitAction::Emit(TrayAction::AddRandomCompanion, false),
        );
        y += sc.dp(32);
        c.draw_menu_row(
            y,
            IconKind::Target,
            row_ink,
            Self::tr(snap, "Triệu hồi về gần Pet chính", "Gather Near Main Pet", "召集到主宠身旁"),
            "",
            HitAction::Emit(TrayAction::GatherCompanions, false),
        );
        y += sc.dp(32);
        c.draw_menu_row(
            y,
            IconKind::Shuffle,
            row_ink,
            Self::tr(snap, "Đổi Skin Swarm ngẫu nhiên", "Shuffle Swarm Skins", "随机切换 Swarm 皮肤"),
            "",
            HitAction::Emit(TrayAction::ShuffleSwarmModels, false),
        );
        y += sc.dp(32);
        c.draw_danger_row(
            y,
            IconKind::Close,
            Self::tr(snap, "Gỡ tất cả Pet phụ", "Remove All Companions", "移除全部副宠"),
            HitAction::Emit(TrayAction::ClearCompanions, false),
        );
        y += sc.dp(36);
        c.draw_separator(y);
        y += sc.dp(6);
        if snap.companions.is_empty() {
            c.draw_text(
                c.fonts.sub,
                Self::tr(snap, "Chưa có Pet phụ nào đang chạy", "No companion pets active", "暂无运行中的副宠"),
                (sc.dp(18), y + sc.dp(6)),
                INK_MUTED,
            );
        } else {
            let rem_lbl = Self::tr(snap, "Gỡ ×", "Del ×", "移除 ×");
            for item in &snap.companions {
                if y + sc.dp(30) <= win_h - sc.dp(6) {
                    c.draw_menu_row(
                        y,
                        IconKind::Users,
                        acc_ink,
                        &item.label,
                        rem_lbl,
                        HitAction::Emit(TrayAction::RemoveCompanion(item.id.clone()), false),
                    );
                }
                y += sc.dp(32);
            }
        }
    }

    pub(super) fn build_settings_zones(&mut self, snap: &TrayMenuSnapshot) {
        let (scroll_y, win_w, win_h, sc) = (self.scroll_y, self.win_w, self.win_h, self.scale);
        let mut c = self.ctx();
        c.draw_subpage_header(Self::tr(snap, "Cài đặt nhanh & HUD", "Quick Settings & HUD", "快捷设置与 HUD"));
        let mut y = sc.dp(52) - scroll_y;
        let toggles: [(&str, bool, TrayAction); 7] = [
            (Self::tr(snap, "Đi lại tự do (Free Roam)", "Free Roam Walking", "桌面自由走动"), snap.free_roam, TrayAction::ToggleRoam),
            (Self::tr(snap, "Trọng lực & Nóc cửa sổ", "Gravity & Window Perch", "重力与窗口站立"), snap.window_physics, TrayAction::TogglePhysics),
            (Self::tr(snap, "Hiện bong bóng thoại", "Show Speech Bubble", "显示气泡对话"), snap.show_bubble, TrayAction::ToggleBubble),
            (Self::tr(snap, "Ghost Mode (Giữ Alt kéo)", "Ghost Mode (Hold Alt)", "穿透模式（按住 Alt）"), snap.ghost_mode, TrayAction::ToggleGhost),
            (Self::tr(snap, "Luôn nổi trên cùng", "Always on Top", "始终置顶"), snap.always_on_top, TrayAction::ToggleTopmost),
            (Self::tr(snap, "Tự ẩn khi Fullscreen", "Auto-hide Fullscreen", "全屏自动隐藏"), snap.auto_hide_fullscreen, TrayAction::ToggleFullscreenHide),
            (Self::tr(snap, "Chạy cùng Windows", "Run at Startup", "开机自启动"), snap.windows_startup, TrayAction::ToggleStartup),
        ];
        for (lbl, on, act) in toggles {
            if y >= sc.dp(46) && y + sc.dp(30) <= win_h - sc.dp(88) {
                c.draw_toggle_row(y, lbl, on, HitAction::Emit(act, false));
            }
            y += sc.dp(32);
        }

        let sy = win_h - sc.dp(82);
        c.draw_text(
            c.fonts.sub,
            Self::tr(snap, "Kích thước", "Size", "尺寸"),
            (sc.dp(16), sy + sc.dp(7)),
            with_alpha(INK_SECONDARY, 240),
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
                RectI::new(seg_x0 + i as i32 * (seg_w + seg_gap), sy + sc.dp(1), seg_w, pill_h),
                txt,
                active,
                HitAction::Emit(TrayAction::SetSize(*val), false),
            );
        }

        let hy = win_h - sc.dp(44);
        c.draw_text(
            c.fonts.sub,
            Self::tr(snap, "Số liệu HUD", "HUD Style", "HUD 位置"),
            (sc.dp(16), hy + sc.dp(7)),
            with_alpha(INK_SECONDARY, 240),
        );
        for (i, (val, txt)) in [
            ("top", Self::tr(snap, "Trên đầu", "Top", "顶部")),
            ("right", Self::tr(snap, "Bên phải", "Right", "右侧")),
            ("off", Self::tr(snap, "Ẩn", "Hide", "隐藏")),
        ]
        .iter()
        .enumerate()
        {
            let active = match *val {
                "right" => snap.hud_style == "right",
                "off" => snap.hud_style == "off",
                _ => snap.hud_style != "right" && snap.hud_style != "off",
            };
            c.draw_seg_pill(
                RectI::new(seg_x0 + i as i32 * (seg_w + seg_gap), hy + sc.dp(1), seg_w, pill_h),
                txt,
                active,
                HitAction::Emit(TrayAction::SetHudStyle((*val).to_string()), false),
            );
        }
    }
}
