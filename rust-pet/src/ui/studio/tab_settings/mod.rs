use crate::bridges::pet_chat::{
    load_pet_chat_config, masked_gemini_key_label, resolve_gemini_api_key, PetChatProvider,
};
use crate::platform::gfx::{
    draw_prts_panel, fill_rr, fill_rr_border, fill_rr_shadow, stroke_rr, RectI,
};
use crate::platform::sys::is_windows_startup_pointing_here;
use crate::ui::theme::{RAD_CARD, RAD_CTRL};

mod presets;
pub(in crate::ui::studio) use self::presets::{
    apply_settings_preset, SettingsPreset,
};
use super::widgets::BtnTone;
use super::layout::compute_settings_card_heights;
use super::{HitCmd, ScrollTarget, SettingsFilter, StudioWindow};

impl StudioWindow {
    pub(super) fn draw_settings_card_box(&mut self, card: RectI, clip: RectI, title: &str) -> Option<RectI> {
        let sc = self.dpi_scale;
        let p = self.palette();
        let vy = card.y.max(clip.y);
        let vb = (card.y + card.h).min(clip.y + clip.h);
        if vb - vy <= 8 {
            return None;
        }
        let vr = RectI::new(card.x, vy, card.w, vb - vy);
        self.with_pm(|pm| {
            draw_prts_panel(
                pm,
                (vr.x as f32, vr.y as f32, vr.w as f32, vr.h as f32),
                sc.dpf(RAD_CARD),
                sc,
                p.bg_mantle,
                p.border_subtle,
                p.border_control,
            );
        });
        if card.y + sc.dp(12) >= clip.y && card.y + sc.dp(30) <= clip.y + clip.h {
            self.draw_text_clipped(
                self.font_h2,
                title,
                card.x + sc.dp(14),
                card.y + sc.dp(12),
                p.ink_primary,
                vr,
            );
        }
        Some(vr)
    }

    fn draw_settings_hud_card(&mut self, card: RectI, clip: RectI, row_h: i32) {
        let Some(vc) = self.draw_settings_card_box(
            card,
            clip,
            self.tr("Hiển thị & Desktop HUD", "Display & Desktop HUD", "显示与桌面 HUD"),
        ) else {
            return;
        };
        let sc = self.dpi_scale;
        let p = self.palette();
        let (lx, left_w) = (card.x, card.w);
        let mut cy = card.y + sc.dp(42);

        // Row 1: Pet Calls You
        let (box_r, _edit_r, save_r, reset_r, in_view) = self.settings_user_title_rects();
        if in_view {
            let lbl = self.tr("Xưng hô của Pet", "Pet Calls You", "宠物称呼");
            let lbl_tr = self.truncate(self.font_small, lbl, (box_r.x - lx - sc.dp(20)).max(40));
            let (_, lh) = self.measure(self.font_small, &lbl_tr);
            self.draw_text_clipped(self.font_small, &lbl_tr, lx + sc.dp(14), cy + (row_h - lh) / 2, p.ink_primary, vc);
            let focused = !self.edit_user_title.is_null()
                && unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus() == self.edit_user_title };
            self.with_pm(|pm| {
                fill_rr_border(
                    pm,
                    (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32),
                    sc.dpf(RAD_CTRL),
                    p.bg_base,
                    if focused { p.accent_ring } else { p.border_subtle },
                );
            });
            if !focused {
                let cur = self.settings.user_title.clone();
                let (_, th) = self.measure(self.font_small, &cur);
                self.draw_text_clipped(self.font_small, &cur, box_r.x + sc.dp(10), box_r.y + (box_r.h - th) / 2, p.ink_secondary, vc);
            }
            self.zone(box_r, HitCmd::FocusEdit(4));
            self.draw_pill_btn(&save_r, self.tr("Lưu", "Save", "保存"), BtnTone::PrimaryCta, None);
            self.zone(save_r, HitCmd::SaveUserTitle);
            self.draw_pill_btn(&reset_r, self.tr("Mặc định", "Default", "默认"), BtnTone::Secondary, None);
            self.zone(reset_r, HitCmd::ResetUserTitle);
        }
        cy += row_h;

        // Row 2: HUD Position
        let hud_st = self.settings.desktop_hud_style.as_str();
        let hud_off = hud_st == "off";
        self.draw_settings_seg_compact(
            RectI::new(lx, cy + sc.dp(3), left_w, sc.dp(28)),
            vc,
            self.tr("Vị trí HUD", "HUD Position", "HUD 位置"),
            sc.dp(186),
            &[
                (self.tr("Trên đầu", "Top", "顶部"), hud_st != "right" && !hud_off, HitCmd::SetHudStyle("top")),
                (self.tr("Bên phải", "Right", "右侧"), hud_st == "right", HitCmd::SetHudStyle("right")),
                (self.tr("Ẩn", "Hide", "隐藏"), hud_off, HitCmd::SetHudStyle("off")),
            ],
        );
        cy += row_h;

        // Row 3: Pet Size click-to-jump Slider (96..240px)
        let sz = self.settings.desktop_size.clamp(96, 240);
        let sz_ratio = (sz - 96) as f32 / 144.0;
        let sz_txt = format!("{sz}px");
        self.draw_slider_row(
            RectI::new(lx, cy, left_w, row_h),
            vc,
            self.tr("Cỡ nhân vật", "Pet Size", "角色大小"),
            &sz_txt,
            sz_ratio,
            HitCmd::SetSize(0),
            Some((HitCmd::AdjustSizeDelta(-8), HitCmd::AdjustSizeDelta(8))),
        );
        cy += row_h;

        // Contextual Disclosure: HUD Metrics chips + Hide offline only when HUD != off
        if !hud_off {
            if cy >= vc.y + 2 && cy + row_h <= vc.y + vc.h - 2 {
                let lbl = self.tr("Thông số HUD", "HUD Metrics", "HUD 显示指标");
                let (_, lh) = self.measure(self.font_small, lbl);
                self.draw_text_clipped(self.font_small, lbl, lx + sc.dp(14), cy + (row_h - lh) / 2, p.ink_primary, vc);
                let chips = [
                    ("showDesktopQuotaRing", "Quota %", self.settings.show_desktop_quota_ring),
                    ("showDesktopCtxRing", "Context", self.settings.show_desktop_ctx_ring),
                    ("showDesktopCacheRing", "Cache", self.settings.show_desktop_cache_ring),
                ];
                let chip_widths: Vec<i32> = chips
                    .iter()
                    .map(|(_, l, on)| {
                        let t = if *on { format!("✓ {l}") } else { (*l).to_string() };
                        self.measure(self.font_badge, &t).0 + sc.dp(16)
                    })
                    .collect();
                let gap = sc.dp(6);
                let mut cx = lx + left_w - sc.dp(12);
                for ((key, clbl, on), cw) in chips.iter().zip(chip_widths.iter()).rev() {
                    cx -= *cw;
                    let cr = RectI::new(cx, cy + (row_h - sc.dp(26)) / 2, *cw, sc.dp(26));
                    let hov = cr.contains(self.hover_pt.0, self.hover_pt.1);
                    let txt = if *on { format!("✓ {clbl}") } else { (*clbl).to_string() };
                    self.with_pm(|pm| {
                        let rf = (cr.x as f32, cr.y as f32, cr.w as f32, cr.h as f32);
                        let rr = sc.dpf(RAD_CTRL);
                        let bg = if *on { p.accent_soft_bg } else if hov { p.bg_surface0 } else { p.bg_base };
                        let brd = if *on { p.accent_ring } else { p.border_subtle };
                        fill_rr_border(pm, rf, rr, bg, brd);
                    });
                    let (tw, th) = self.measure(self.font_badge, &txt);
                    self.draw_text_clipped(
                        self.font_badge,
                        &txt,
                        cr.x + (cr.w - tw) / 2,
                        cr.y + (cr.h - th) / 2,
                        if *on { p.accent_soft_fg } else { p.ink_muted },
                        vc,
                    );
                    self.zone(cr, HitCmd::ToggleSetting(key));
                    cx -= gap;
                }
            }
            cy += row_h;
            self.draw_clean_toggle_row(
                RectI::new(lx + sc.dp(6), cy, left_w - sc.dp(12), row_h),
                vc,
                self.tr("Ẩn số liệu khi đóng Antigravity", "Hide metrics when Antigravity closed", "关闭 Antigravity 时隐藏指标"),
                self.settings.hide_metrics_offline,
                HitCmd::ToggleSetting("hideMetricsOffline"),
            );
            cy += row_h;
        }

        for (key, lbl, val) in [
            ("captureExcludePet", self.tr("Ẩn Pet khi chụp màn hình", "Hide Pet in Screenshots", "截图时隐藏宠物"), self.settings.capture_exclude_pet),
            ("showBubble", self.tr("Hiện bong bóng thoại", "Show Speech Bubble", "显示对话气泡"), self.settings.show_bubble),
            ("showShadow", self.tr("Bóng đổ chân thực", "Realistic Drop Shadow", "真实桌面阴影"), self.settings.show_shadow),
        ] {
            self.draw_clean_toggle_row(RectI::new(lx + sc.dp(6), cy, left_w - sc.dp(12), row_h), vc, lbl, val, HitCmd::ToggleSetting(key));
            cy += row_h;
        }
    }

    fn draw_settings_ide_card(&mut self, card: RectI, clip: RectI, row_h: i32) {
        let Some(vc) = self.draw_settings_card_box(
            card,
            clip,
            self.tr("Tích hợp Antigravity & Hệ thống", "Antigravity & System", "Antigravity 与系统"),
        ) else {
            return;
        };
        let sc = self.dpi_scale;
        let p = self.palette();
        let (lx, left_w) = (card.x, card.w);
        let mut cy = card.y + sc.dp(42);
        let ap = &self.settings.pet_approval_mode;
        self.draw_settings_seg_compact(
            RectI::new(lx, cy + sc.dp(3), left_w, sc.dp(28)),
            vc,
            self.tr("Duyệt lệnh (IDE & Desktop)", "Approval (IDE & Desktop)", "审批弹窗 (IDE & 桌面)"),
            sc.dp(196),
            &[
                ("Auto", ap.eq_ignore_ascii_case("auto"), HitCmd::SetApprovalMode("auto")),
                ("Risky", ap.eq_ignore_ascii_case("risky"), HitCmd::SetApprovalMode("risky")),
                ("All", ap.eq_ignore_ascii_case("all"), HitCmd::SetApprovalMode("all")),
                ("Off", ap.eq_ignore_ascii_case("off"), HitCmd::SetApprovalMode("off")),
            ],
        );
        cy += row_h;
        for (key, lbl, val) in [
            ("wakeAntigravityOnChat", self.tr("Tự đánh thức Antigravity khi chat", "Auto-wake Antigravity on chat", "聊天时自动唤醒 Antigravity"), self.settings.wake_antigravity_on_chat),
            ("soundAlert", self.tr("Âm báo nhẹ khi có nhắc nhở", "Subtle alert chime", "轻提示音"), self.settings.sound_alert),
        ] {
            self.draw_clean_toggle_row(RectI::new(lx + sc.dp(6), cy, left_w - sc.dp(12), row_h), vc, lbl, val, HitCmd::ToggleSetting(key));
            cy += row_h;
        }
        let st_on = is_windows_startup_pointing_here();
        self.draw_clean_toggle_row(
            RectI::new(lx + sc.dp(6), cy, left_w - sc.dp(12), row_h),
            vc,
            self.tr("Chạy cùng Windows", "Run at Windows Startup", "开机自启动"),
            st_on,
            HitCmd::ToggleStartup,
        );
        cy += row_h;

        // Quick Chat Global Hotkey Recorder row
        let hk_h = sc.dp(28).max(28);
        if cy >= vc.y + 2 && cy + hk_h <= vc.y + vc.h - 2 {
            let lbl = self.tr("Phím tắt Quick Chat", "Quick Chat Hotkey", "Quick Chat 快捷键");
            let hk_w = sc.dp(184).min((left_w - sc.dp(130)).max(120));
            let hk_r = RectI::new(lx + left_w - hk_w - sc.dp(12), cy + (row_h - hk_h) / 2, hk_w, hk_h);
            let lbl_tr = self.truncate(self.font_small, lbl, (hk_r.x - lx - sc.dp(20)).max(60));
            let (_, lh) = self.measure(self.font_small, &lbl_tr);
            self.draw_text_clipped(self.font_small, &lbl_tr, lx + sc.dp(14), cy + (row_h - lh) / 2, p.ink_primary, vc);
            let hov = hk_r.contains(self.hover_pt.0, self.hover_pt.1);
            let capturing = self.hotkey_capture_active;
            let hk_failed = !crate::core::hotkey_registered_ok();
            self.with_pm(|pm| {
                let rf = (hk_r.x as f32, hk_r.y as f32, hk_r.w as f32, hk_r.h as f32);
                if capturing {
                    fill_rr(pm, rf, sc.dpf(RAD_CTRL), p.bg_base);
                    stroke_rr(pm, rf, sc.dpf(RAD_CTRL), sc.dpf(1.5), p.focus_ring);
                } else {
                    fill_rr_border(
                        pm,
                        rf,
                        sc.dpf(RAD_CTRL),
                        if hov { p.bg_surface1 } else { p.bg_base },
                        if hk_failed { p.status_warn } else if hov { p.accent_ring } else { p.border_subtle },
                    );
                }
            });
            let (font_k, txt_k, col_k) = if capturing {
                (self.font_badge, self.tr("Nhấn tổ hợp phím... (Esc hủy)", "Press combo... (Esc cancel)", "请按快捷键... (Esc 取消)").to_string(), p.accent_soft_fg)
            } else {
                let key_txt = if self.settings.global_hotkey.trim().is_empty() { "Ctrl+`" } else { self.settings.global_hotkey.trim() };
                let shown = if hk_failed { format!("{key_txt} ({})", self.tr("bị chiếm!", "in use!", "被占用!")) } else { key_txt.to_string() };
                (self.font_mono, shown, if hk_failed { p.status_warn } else { p.ink_primary })
            };
            let tr = self.truncate(font_k, &txt_k, hk_r.w - sc.dp(14));
            let (tw, th) = self.measure(font_k, &tr);
            self.draw_text_clipped(font_k, &tr, hk_r.x + (hk_r.w - tw) / 2, hk_r.y + (hk_r.h - th) / 2, col_k, vc);
            self.zone(hk_r, HitCmd::StartHotkeyCapture);
        }
        cy += row_h;
        if !crate::core::hotkey_registered_ok() && !self.hotkey_capture_active {
            if cy + sc.dp(26) <= vc.y + vc.h - 2 && cy >= vc.y {
                let hint = self.tr("Gợi ý đổi phím:", "Try preset:", "建议改用:");
                let (_, hh) = self.measure(self.font_badge, hint);
                self.draw_text_clipped(self.font_badge, hint, lx + sc.dp(14), cy + (sc.dp(26) - hh) / 2, p.ink_muted, vc);
                let mut cx = lx + left_w - sc.dp(12);
                for combo in ["Ctrl+Shift+Space", "Alt+Q"] {
                    let cw = self.measure(self.font_mono, combo).0 + sc.dp(16);
                    cx -= cw;
                    let cr = RectI::new(cx, cy, cw, sc.dp(24));
                    let chov = cr.contains(self.hover_pt.0, self.hover_pt.1);
                    self.with_pm(|pm| fill_rr(pm, (cr.x as f32, cr.y as f32, cr.w as f32, cr.h as f32), sc.dpf(RAD_CTRL), if chov { p.bg_surface1 } else { p.bg_surface0 }));
                    let (tw, th) = self.measure(self.font_mono, combo);
                    self.draw_text_clipped(self.font_mono, combo, cr.x + (cr.w - tw) / 2, cr.y + (cr.h - th) / 2, p.ink_primary, vc);
                    self.zone(cr, HitCmd::SetGlobalHotkey(if combo == "Alt+Q" { "Alt+Q" } else { "Ctrl+Shift+Space" }));
                    cx -= sc.dp(6);
                }
            }
            cy += sc.dp(30);
        }

        // Rescue Hotkeys summary (all 4 global rescue hotkeys)
        if cy >= vc.y + 2 && cy + sc.dp(40) <= vc.y + vc.h - 2 {
            let k_gather = if self.settings.hotkey_gather_all.trim().is_empty() { "Ctrl+Alt+G" } else { self.settings.hotkey_gather_all.trim() };
            let k_mon = if self.settings.hotkey_next_monitor.trim().is_empty() { "Ctrl+Alt+M" } else { self.settings.hotkey_next_monitor.trim() };
            let k_hide = if self.settings.hotkey_hide_show_all.trim().is_empty() { "Ctrl+Alt+H" } else { self.settings.hotkey_hide_show_all.trim() };
            let l1 = format!("{}: {}  ·  {}: {}", self.tr("Triệu tập", "Gather", "召集"), k_gather, self.tr("Đổi màn", "Monitor", "切屏"), k_mon);
            let l2 = format!("{}: {}", self.tr("Ẩn/Hiện tất cả", "Hide/Show All", "隐藏/显示全部"), k_hide);
            let t1 = self.truncate(self.font_badge, &l1, left_w - sc.dp(28));
            let t2 = self.truncate(self.font_badge, &l2, left_w - sc.dp(28));
            self.draw_text_clipped(self.font_badge, &t1, lx + sc.dp(14), cy + sc.dp(4), p.ink_muted, vc);
            self.draw_text_clipped(self.font_badge, &t2, lx + sc.dp(14), cy + sc.dp(22), p.ink_muted, vc);
        }
    }

    fn draw_settings_perf_and_physics_card(&mut self, card: RectI, clip: RectI, row_h: i32) {
        let Some(vc) = self.draw_settings_card_box(
            card,
            clip,
            self.tr("Hiệu năng & Tương tác", "Performance & Interaction", "性能与交互"),
        ) else {
            return;
        };
        let sc = self.dpi_scale;
        let (rx, right_w) = (card.x, card.w);
        let mut cy = card.y + sc.dp(42);

        // Row 1: FPS 4-step (60 / 30 / Eco / Tĩnh)
        let fps = self.settings.fps_mode.as_str();
        let is_static = self.settings.static_idle;
        self.draw_settings_seg_compact(
            RectI::new(rx, cy + sc.dp(3), right_w, sc.dp(28)),
            vc,
            self.tr("Chế độ FPS", "FPS Mode", "帧率模式"),
            sc.dp(206),
            &[
                ("60", !is_static && fps != "30" && fps != "eco", HitCmd::SetFpsMode("60")),
                ("30", !is_static && fps == "30", HitCmd::SetFpsMode("30")),
                ("Eco", !is_static && fps == "eco", HitCmd::SetFpsMode("eco")),
                (self.tr("Tĩnh", "Static", "静态"), is_static, HitCmd::SetFpsMode("static")),
            ],
        );
        cy += row_h;

        // Row 2: Mouse Mode 3-step (Bình thường / Mờ khi rê / Xuyên chuột)
        let is_ghost = self.settings.ghost_mode;
        let is_hover = !is_ghost && self.settings.translucent_on_hover;
        self.draw_settings_seg_compact(
            RectI::new(rx, cy + sc.dp(3), right_w, sc.dp(28)),
            vc,
            self.tr("Chế độ chuột", "Mouse Mode", "鼠标模式"),
            sc.dp(228),
            &[
                (self.tr("Bình thường", "Normal", "正常"), !is_ghost && !is_hover, HitCmd::SetMouseMode("normal")),
                (self.tr("Mờ khi rê", "Hover Dim", "悬停半透"), is_hover, HitCmd::SetMouseMode("hover")),
                (self.tr("Xuyên chuột", "Ghost", "穿透"), is_ghost, HitCmd::SetMouseMode("ghost")),
            ],
        );
        cy += row_h;

        // Row 3: Pet Opacity click-to-jump Slider (35..100%)
        let op = self.settings.pet_opacity.clamp(35, 100);
        let op_ratio = (op - 35) as f32 / 65.0;
        let op_txt = format!("{op}%");
        self.draw_slider_row(
            RectI::new(rx, cy, right_w, row_h),
            vc,
            self.tr("Độ mờ Pet", "Pet Opacity", "宠物不透明度"),
            &op_txt,
            op_ratio,
            HitCmd::SetPetOpacity(0),
            Some((HitCmd::AdjustPetOpacity(-5), HitCmd::AdjustPetOpacity(5))),
        );
        cy += row_h;

        // Rows 4..7: Core Physics & Behavior toggles
        for (key, lbl, val) in [
            ("freeRoam", self.tr("Đi lại tự do (Free Roam)", "Free Roam Walking", "桌面自由走动"), self.settings.free_roam),
            ("windowPhysics", self.tr("Trọng lực & Đứng trên nóc cửa sổ", "Gravity & Stand on Windows", "重力掉落与窗口站立"), self.settings.window_physics),
            ("autoHideFullscreen", self.tr("Tự ẩn khi mở Fullscreen thật", "Auto-hide in Fullscreen", "全屏应用时自动隐藏"), self.settings.auto_hide_fullscreen),
            ("appProfilesEnabled", self.tr("Hồ sơ ứng dụng thông minh", "Smart Foreground App Profiles", "智能前台应用配置"), self.settings.app_profiles_enabled),
        ] {
            self.draw_clean_toggle_row(RectI::new(rx + sc.dp(6), cy, right_w - sc.dp(12), row_h), vc, lbl, val, HitCmd::ToggleSetting(key));
            cy += row_h;
        }

        // Row 8: Single front-facing Swarm Focus switch (consolidates 4 Swarm micro-toggles)
        let swarm_focus = self.settings.swarm_stand_still_when_working && self.settings.swarm_lock_interact_when_working;
        self.draw_clean_toggle_row(
            RectI::new(rx + sc.dp(6), cy, right_w - sc.dp(12), row_h),
            vc,
            self.tr("Swarm tập trung khi làm việc", "Swarm Focus While Working", "工作时 Swarm 专注模式"),
            swarm_focus,
            HitCmd::ToggleSwarmFocus,
        );
    }

    fn draw_settings_petchat_card(&mut self, card: RectI, clip: RectI, row_h: i32) {
        let Some(vc) = self.draw_settings_card_box(card, clip, "Pet Chat Backend (Quick Chat)") else {
            return;
        };
        let sc = self.dpi_scale;
        let p = self.palette();
        let (rx, right_w) = (card.x, card.w);
        let cfg = load_pet_chat_config(&self.assistant.rt_dir());
        let mut cy = card.y + sc.dp(42);
        self.draw_settings_seg_compact(
            RectI::new(rx, cy + sc.dp(3), right_w, sc.dp(28)),
            vc,
            self.tr("Nhà cung cấp", "Provider", "模型提供商"),
            sc.dp(196),
            &[
                ("Gemini API", cfg.provider == PetChatProvider::GeminiApi, HitCmd::SetPetChatProvider(PetChatProvider::GeminiApi)),
                ("Ollama Local", cfg.provider == PetChatProvider::Ollama, HitCmd::SetPetChatProvider(PetChatProvider::Ollama)),
            ],
        );
        cy += row_h;
        let check_lbl = self.tr("Kiểm tra", "Check", "检测");
        let btn_h = sc.dp(28).max(28);
        if cy >= vc.y + 2 && cy + row_h <= vc.y + vc.h - 2 {
            let by = cy + (row_h - btn_h) / 2;
            let has_key = resolve_gemini_api_key(&cfg).is_some();
            let (_, lh) = self.measure(self.font_small, "Model");
            self.draw_text_clipped(self.font_small, self.tr("Model", "Model", "模型"), rx + sc.dp(14), cy + (row_h - lh) / 2, p.ink_secondary, vc);
            let check_w = sc.dp(86);
            let check_r = RectI::new(rx + right_w - check_w - sc.dp(12), by, check_w, btn_h);
            let pill_w = (check_r.x - rx - sc.dp(82)).clamp(sc.dp(110), sc.dp(210));
            let pill_r = RectI::new(check_r.x - pill_w - sc.dp(6), by, pill_w, btn_h);
            let (active_model, models, needs_key) = match cfg.provider {
                PetChatProvider::GeminiApi => (cfg.gemini_model.as_str(), cfg.gemini_models.as_slice(), !has_key),
                PetChatProvider::Ollama => (cfg.ollama_model.as_str(), cfg.ollama_models.as_slice(), false),
            };
            if self.checking_pet_chat_models {
                self.draw_pill_btn(&pill_r, self.tr("Đang kiểm tra...", "Checking...", "检测中..."), BtnTone::Secondary, None);
                self.draw_pill_btn(&check_r, "...", BtnTone::Secondary, None);
            } else if needs_key {
                self.draw_pill_btn(&pill_r, self.tr("Chờ API Key...", "Need API Key...", "等待密钥..."), BtnTone::Secondary, None);
                self.zone(pill_r, HitCmd::PastePetChatKey);
                self.draw_pill_btn(&check_r, check_lbl, BtnTone::Secondary, None);
            } else if models.is_empty() {
                let cur = if active_model.is_empty() { self.tr("Chưa kiểm tra", "Not checked", "未检测") } else { active_model };
                let lbl = self.truncate(self.font_badge, cur, pill_w - sc.dp(14));
                self.draw_pill_btn(&pill_r, &lbl, BtnTone::Secondary, None);
                self.zone(pill_r, HitCmd::CheckPetChatModels);
                self.draw_pill_btn(&check_r, check_lbl, BtnTone::Secondary, None);
                self.zone(check_r, HitCmd::CheckPetChatModels);
            } else {
                self.model_popover_rect = pill_r;
                let cur = if active_model.is_empty() { models.first().map(String::as_str).unwrap_or("") } else { active_model };
                let lbl = self.truncate(self.font_badge, &format!("{cur} ▾"), pill_w - sc.dp(14));
                let tone = if self.model_popover_open { BtnTone::AccentOutline } else { BtnTone::SoftActive };
                self.draw_pill_btn(&pill_r, &lbl, tone, None);
                self.zone(pill_r, HitCmd::ToggleModelPopover);
                self.draw_pill_btn(&check_r, check_lbl, BtnTone::Secondary, None);
                self.zone(check_r, HitCmd::CheckPetChatModels);
            }
        }
        cy += row_h;

        // Contextual Disclosure: hide API Key row + Paste/Clear buttons when provider == Ollama
        if cfg.provider != PetChatProvider::Ollama {
            if cy >= vc.y + 2 && cy + row_h <= vc.y + vc.h - 2 {
                let by = cy + (row_h - btn_h) / 2;
                let has_key = resolve_gemini_api_key(&cfg).is_some();
                let raw_status = masked_gemini_key_label(&cfg);
                let key_status = if !has_key {
                    self.tr("Chưa cấu hình Key", "Key not configured", "未配置密钥").to_string()
                } else if let Some(rest) = raw_status.strip_prefix("Đã lưu") {
                    format!("{}{rest}", self.tr("Đã lưu", "Saved", "已保存"))
                } else {
                    raw_status
                };
                let key_col = if !has_key { p.ink_muted } else { p.status_ok };
                let clear_w = sc.dp(72);
                let paste_w = sc.dp(98);
                let clear_r = RectI::new(rx + right_w - clear_w - sc.dp(12), by, clear_w, btn_h);
                let paste_r = RectI::new(clear_r.x - paste_w - sc.dp(6), by, paste_w, btn_h);
                let st_txt = self.truncate(self.font_badge, &format!("Key: {key_status}"), (paste_r.x - rx - sc.dp(20)).max(70));
                let (_, sh) = self.measure(self.font_badge, &st_txt);
                self.draw_text_clipped(self.font_badge, &st_txt, rx + sc.dp(14), cy + (row_h - sh) / 2, key_col, vc);
                self.draw_pill_btn(&paste_r, self.tr("Dán Key", "Paste Key", "粘贴密钥"), BtnTone::Secondary, None);
                self.zone(paste_r, HitCmd::PastePetChatKey);
                self.draw_pill_btn(&clear_r, self.tr("Xóa Key", "Clear Key", "清除密钥"), BtnTone::Secondary, None);
                self.zone(clear_r, HitCmd::ClearPetChatKey);
            }
            cy += row_h;
        }

        self.draw_clean_toggle_row(
            RectI::new(rx + sc.dp(6), cy, right_w - sc.dp(12), row_h),
            vc,
            self.tr("Gửi kèm Ghi chú ghim vào Pet Chat", "Include pinned Notes in Pet Chat", "在 Pet Chat 中附带置顶笔记"),
            cfg.include_notes,
            HitCmd::TogglePetChatNotes,
        );
    }

    fn draw_settings_ui_card(&mut self, card: RectI, clip: RectI, row_h: i32) {
        let Some(vc) = self.draw_settings_card_box(
            card,
            clip,
            self.tr("Giao diện & Ngôn ngữ", "Interface & Language", "界面与语言"),
        ) else {
            return;
        };
        let sc = self.dpi_scale;
        let (rx, right_w) = (card.x, card.w);
        let mut cy = card.y + sc.dp(42);
        let lang = self.lang_code();
        self.draw_settings_seg_compact(
            RectI::new(rx, cy + sc.dp(3), right_w, sc.dp(28)),
            vc,
            self.tr("Ngôn ngữ", "Language", "语言"),
            sc.dp(186),
            &[
                ("VI", lang == "vi", HitCmd::Lang("vi".into())),
                ("EN", lang == "en", HitCmd::Lang("en".into())),
                ("ZH", lang == "zh", HitCmd::Lang("zh".into())),
            ],
        );
        cy += row_h;
        self.draw_clean_toggle_row(
            RectI::new(rx + sc.dp(6), cy, right_w - sc.dp(12), row_h),
            vc,
            self.tr("Sidebar thu gọn (Icon Rail · Ctrl+B)", "Compact Sidebar (Icon Rail · Ctrl+B)", "收起侧边栏 (图标栏 · Ctrl+B)"),
            self.settings.sidebar_collapsed,
            HitCmd::ToggleSidebar,
        );
        cy += row_h;
        self.draw_clean_toggle_row(
            RectI::new(rx + sc.dp(6), cy, right_w - sc.dp(12), row_h),
            vc,
            self.tr("Chế độ AI / Dev (hiện MCP, Workspace, Quota)", "AI / Dev Mode (MCP, Workspace, Quota)", "AI / Dev 模式 (MCP、工作区、额度)"),
            self.settings.is_dev_mode(),
            HitCmd::ToggleDevMode,
        );
    }

    fn draw_model_popover_overlay(&mut self, bounds: RectI) {
        if !self.model_popover_open {
            return;
        }
        let cfg = load_pet_chat_config(&self.assistant.rt_dir());
        let (active_model, models) = match cfg.provider {
            PetChatProvider::GeminiApi => (cfg.gemini_model.as_str(), cfg.gemini_models.as_slice()),
            PetChatProvider::Ollama => (cfg.ollama_model.as_str(), cfg.ollama_models.as_slice()),
        };
        if models.is_empty() {
            return;
        }
        let sc = self.dpi_scale;
        let p = self.palette();
        let anchor = self.model_popover_rect;
        let item_h = sc.dp(28).max(28);
        let pad = sc.dp(6);
        let max_items = models.len().min(8);
        let pop_w = anchor.w.max(sc.dp(230)).min((bounds.w - sc.dp(16)).max(180));
        let pop_h = max_items as i32 * item_h + pad * 2;
        let min_x = bounds.x + sc.dp(6);
        let max_x = (bounds.x + bounds.w - pop_w - sc.dp(6)).max(min_x);
        let pop_x = anchor.x.clamp(min_x, max_x);
        let below_y = anchor.y + anchor.h + sc.dp(4);
        let pop_y = if below_y + pop_h <= bounds.y + bounds.h - sc.dp(6) {
            below_y
        } else {
            (anchor.y - pop_h - sc.dp(4)).max(bounds.y + sc.dp(6))
        };
        let pop = RectI::new(pop_x, pop_y, pop_w, pop_h);
        self.with_pm(|pm| {
            let rf = (pop.x as f32, pop.y as f32, pop.w as f32, pop.h as f32);
            fill_rr_shadow(pm, rf, sc.dpf(RAD_CARD), 96);
            fill_rr_border(pm, rf, sc.dpf(RAD_CARD), p.bg_surface1, p.accent_ring);
        });
        for (idx, m) in models.iter().take(max_items).enumerate() {
            let ir = RectI::new(pop.x + pad, pop.y + pad + idx as i32 * item_h, pop.w - pad * 2, item_h);
            let is_active = m == active_model;
            let hov = ir.contains(self.hover_pt.0, self.hover_pt.1);
            if is_active || hov {
                let row_bg = if is_active { p.accent_soft_bg } else if hov { p.hover_row_bg } else { p.bg_surface0 };
                self.with_pm(|pm| fill_rr(pm, (ir.x as f32, ir.y as f32, ir.w as f32, ir.h as f32), sc.dpf(RAD_CTRL), row_bg));
            }
            let prefix = if is_active { "✓ " } else { "  " };
            let txt = self.truncate(self.font_small, &format!("{prefix}{m}"), ir.w - sc.dp(12));
            let (_, th) = self.measure(self.font_small, &txt);
            self.draw_text_clipped(
                self.font_small,
                &txt,
                ir.x + sc.dp(6),
                ir.y + (ir.h - th) / 2,
                if is_active { p.accent_soft_fg } else if hov { p.ink_primary } else { p.ink_secondary },
                pop,
            );
            self.zone(ir, HitCmd::SelectPetChatModel(m.clone()));
        }
    }

    pub(super) fn draw_tab_settings(&mut self, content: RectI) {
        let sc = self.dpi_scale;
        let clip = RectI::new(
            content.x + sc.dp(18),
            content.y + sc.dp(10),
            content.w - sc.dp(36),
            content.h - sc.dp(20),
        );
        self.set_scroll = self.set_scroll.clamp(0, self.set_max_scroll.max(0));
        let start_y = clip.y - self.set_scroll;
        let inner_w = clip.w - sc.dp(18);
        let col_gap = sc.dp(12);
        let left_w = (inner_w - col_gap) / 2;
        let right_w = inner_w - col_gap - left_w;
        let lx = clip.x;
        let rx = clip.x + left_w + col_gap;

        let hud_off = self.settings.desktop_hud_style == "off";
        let is_ollama = load_pet_chat_config(&self.assistant.rt_dir()).provider == PetChatProvider::Ollama;
        let hk_failed = !crate::core::hotkey_registered_ok() && !self.hotkey_capture_active;
        let h = compute_settings_card_heights(sc, hud_off, is_ollama, hk_failed);

        self.draw_settings_top_bar(RectI::new(lx, start_y, inner_w, h.top_bar_h), clip);
        let cols_y = start_y + h.top_bar_h;

        let (ly, ry) = match self.settings_filter {
            SettingsFilter::Basic => {
                let mut ly = cols_y;
                let hud_card = RectI::new(lx, ly, left_w, h.hud_h);
                self.draw_settings_hud_card(hud_card, clip, h.row_h);
                ly += hud_card.h + sc.dp(12);
                let ide_card = RectI::new(lx, ly, left_w, h.ide_h);
                self.draw_settings_ide_card(ide_card, clip, h.row_h);
                ly += ide_card.h + sc.dp(8);

                let mut ry = cols_y;
                let perf_card = RectI::new(rx, ry, right_w, h.perf_h);
                self.draw_settings_perf_and_physics_card(perf_card, clip, h.row_h);
                ry += perf_card.h + sc.dp(12);
                let pc_card = RectI::new(rx, ry, right_w, h.pc_h);
                self.draw_settings_petchat_card(pc_card, clip, h.row_h);
                ry += pc_card.h + sc.dp(12);
                let ui_card = RectI::new(rx, ry, right_w, h.ui_h);
                self.draw_settings_ui_card(ui_card, clip, h.row_h);
                ry += ui_card.h + sc.dp(8);
                (ly, ry)
            }
            SettingsFilter::Advanced => {
                let mut ly = cols_y;
                let adv_phys = RectI::new(lx, ly, left_w, h.adv_phys_h);
                self.draw_settings_advanced_physics_card(adv_phys, clip, h.row_h);
                ly += adv_phys.h + sc.dp(8);

                let mut ry = cols_y;
                let adv_ai = RectI::new(rx, ry, right_w, h.adv_ai_h);
                self.draw_settings_advanced_ai_card(adv_ai, clip, h.row_h);
                ry += adv_ai.h + sc.dp(8);
                (ly, ry)
            }
        };

        let max_bottom = ly.max(ry);
        self.set_max_scroll = ((max_bottom - start_y) - clip.h).max(0);
        self.set_scroll = self.set_scroll.clamp(0, self.set_max_scroll);
        self.draw_scrollbar(ScrollTarget::Settings, clip, self.set_scroll, self.set_max_scroll, clip.h);
        self.draw_model_popover_overlay(content);
    }
}