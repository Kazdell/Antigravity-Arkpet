use crate::bridges::pet_chat::{
    load_pet_chat_config, masked_gemini_key_label, resolve_gemini_api_key, PetChatProvider,
};
use crate::platform::gfx::{
    draw_prts_panel, fill_rr, fill_rr_border, fill_rr_shadow, stroke_focus_ring, stroke_top_rim,
    RectI,
};
use crate::platform::sys::is_windows_startup_pointing_here;
use crate::ui::theme::{
    ACCENT_RING, ACCENT_SOFT_BG, ACCENT_SOFT_FG, BG_BTN, BG_BTN_HOV, BG_CARD_HOV, BG_INSET,
    BG_SURFACE, BORDER_CONTROL, BORDER_INSET, BORDER_SUBTLE, HOVER_ROW_BG, INK_MUTED, INK_PRIMARY,
    INK_SECONDARY, OK_FG, RAD_CARD, RAD_CTRL, TOP_RIM,
};

use super::widgets::BtnTone;
use super::{HitCmd, ScrollTarget, StudioWindow};

impl StudioWindow {
    fn draw_settings_card_box(&mut self, card: RectI, clip: RectI, title: &str) -> Option<RectI> {
        let sc = self.dpi_scale;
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
                BG_SURFACE,
                BORDER_SUBTLE,
                BORDER_CONTROL,
            );
        });
        if card.y + sc.dp(12) >= clip.y && card.y + sc.dp(30) <= clip.y + clip.h {
            self.draw_text_clipped(
                self.font_h2,
                title,
                card.x + sc.dp(14),
                card.y + sc.dp(12),
                INK_PRIMARY,
                vr,
            );
        }
        Some(vr)
    }

    fn draw_settings_hud_card(&mut self, card: RectI, clip: RectI) {
        let Some(vc) = self.draw_settings_card_box(
            card,
            clip,
            self.tr("Hiển thị & Desktop HUD", "Display & Desktop HUD", "显示与桌面 HUD"),
        ) else {
            return;
        };
        let sc = self.dpi_scale;
        let (lx, left_w) = (card.x, card.w);
        let mut cy = card.y + sc.dp(42);

        // "Pet Calls You" row
        let (box_r, _edit_r, save_r, reset_r, in_view) = self.settings_user_title_rects();
        if in_view {
            let lbl = self.tr("Xưng hô của Pet", "Pet Calls You", "宠物称呼");
            let lbl_tr = self.truncate(self.font_small, lbl, (box_r.x - lx - sc.dp(20)).max(40));
            self.draw_text_clipped(self.font_small, &lbl_tr, lx + sc.dp(14), cy + sc.dp(6), INK_PRIMARY, vc);
            let focused = !self.edit_user_title.is_null()
                && unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus() == self.edit_user_title };
            self.with_pm(|pm| {
                fill_rr_border(
                    pm,
                    (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32),
                    sc.dpf(RAD_CTRL),
                    BG_INSET,
                    if focused { ACCENT_RING } else { BORDER_INSET },
                );
            });
            if !focused {
                let cur = self.settings.user_title.clone();
                let (_, th) = self.measure(self.font_small, &cur);
                self.draw_text_clipped(self.font_small, &cur, box_r.x + sc.dp(10), box_r.y + (box_r.h - th) / 2, INK_SECONDARY, vc);
            }
            self.zone(box_r, HitCmd::FocusEdit(4));
            self.draw_pill_btn(&save_r, self.tr("Lưu", "Save", "保存"), BtnTone::PrimaryCta, None);
            self.zone(save_r, HitCmd::SaveUserTitle);
            self.draw_pill_btn(&reset_r, self.tr("Mặc định", "Default", "默认"), BtnTone::Secondary, None);
            self.zone(reset_r, HitCmd::ResetUserTitle);
        }
        cy += sc.dp(34);
        let hud_st = self.settings.desktop_hud_style.as_str();
        self.draw_settings_seg_compact(
            RectI::new(lx, cy, left_w, sc.dp(28)),
            vc,
            self.tr("Vị trí HUD", "HUD Position", "HUD 位置"),
            sc.dp(186),
            &[
                (
                    self.tr("Trên đầu", "Top", "顶部"),
                    hud_st != "right" && hud_st != "off",
                    HitCmd::SetHudStyle("top"),
                ),
                (
                    self.tr("Bên phải", "Right", "右侧"),
                    hud_st == "right",
                    HitCmd::SetHudStyle("right"),
                ),
                (
                    self.tr("Ẩn", "Hide", "隐藏"),
                    hud_st == "off",
                    HitCmd::SetHudStyle("off"),
                ),
            ],
        );
        cy += sc.dp(34);

        // Pet Size: single aligned row [-] [presets] [+] (right cluster = 236dp)
        let row_h = sc.dp(28).max(28);
        if cy >= vc.y + 2 && cy + row_h <= vc.y + vc.h - 2 {
            let lbl = format!(
                "{} · {}px",
                self.tr("Cỡ nhân vật", "Pet Size", "角色大小"),
                self.settings.desktop_size
            );
            let step_w = sc.dp(26);
            let gap = sc.dp(4);
            let presets: [i32; 5] = [96, 128, 152, 184, 224];
            let strip_w = sc.dp(176);
            let plus_r = RectI::new(lx + left_w - step_w - sc.dp(12), cy, step_w, row_h);
            let strip_r = RectI::new(plus_r.x - gap - strip_w, cy, strip_w, row_h);
            let minus_r = RectI::new(strip_r.x - gap - step_w, cy, step_w, row_h);
            let lbl_tr = self.truncate(self.font_small, &lbl, (minus_r.x - lx - sc.dp(20)).max(60));
            let (_, lh) = self.measure(self.font_small, &lbl_tr);
            self.draw_text_clipped(self.font_small, &lbl_tr, lx + sc.dp(14), cy + (row_h - lh) / 2, INK_PRIMARY, vc);

            self.draw_pill_btn(&minus_r, "-", BtnTone::Secondary, None);
            self.zone(minus_r, HitCmd::AdjustSizeDelta(-8));
            self.draw_pill_btn(&plus_r, "+", BtnTone::Secondary, None);
            self.zone(plus_r, HitCmd::AdjustSizeDelta(8));

            self.with_pm(|pm| fill_rr(pm, (strip_r.x as f32, strip_r.y as f32, strip_r.w as f32, strip_r.h as f32), sc.dpf(RAD_CTRL), BG_INSET));
            let iw = (strip_w - sc.dp(6)) / presets.len() as i32;
            for (i, sz) in presets.iter().enumerate() {
                let r = RectI::new(strip_r.x + sc.dp(2) + i as i32 * (iw + sc.dp(1)), strip_r.y + sc.dp(2), iw, row_h - sc.dp(4));
                let active = self.settings.desktop_size == *sz;
                let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
                if active || hov {
                    self.with_pm(|pm| {
                        let rf = (r.x as f32, r.y as f32, r.w as f32, r.h as f32);
                        let rr = sc.dpf(RAD_CTRL);
                        fill_rr(pm, rf, rr, BG_BTN_HOV);
                        if active {
                            stroke_top_rim(pm, rf, rr, TOP_RIM);
                        }
                    });
                }
                let ptxt = sz.to_string();
                let (tw, th) = self.measure(self.font_mono, &ptxt);
                self.draw_text_clipped(
                    self.font_mono,
                    &ptxt,
                    r.x + (r.w - tw) / 2,
                    r.y + (r.h - th) / 2,
                    if active { INK_PRIMARY } else { INK_SECONDARY },
                    vc,
                );
                self.zone(r, HitCmd::SetSize(*sz));
            }
        }
        cy += sc.dp(34);

        // Compact 1-row HUD Metric Chips (replaces 3 stacked toggle switches)
        let chip_row_h = sc.dp(32);
        if cy >= vc.y + 2 && cy + chip_row_h <= vc.y + vc.h - 2 {
            let lbl = self.tr("Thông số HUD", "HUD Metrics", "HUD 显示指标");
            self.draw_text_clipped(self.font_small, lbl, lx + sc.dp(14), cy + sc.dp(7), INK_PRIMARY, vc);
            let chips = [
                ("showDesktopQuotaRing", self.tr("Quota %", "Quota %", "配额 %"), self.settings.show_desktop_quota_ring),
                ("showDesktopCtxRing", self.tr("Context", "Context", "上下文"), self.settings.show_desktop_ctx_ring),
                ("showDesktopCacheRing", self.tr("Cache Hit", "Cache Hit", "缓存命中"), self.settings.show_desktop_cache_ring),
            ];
            let chip_widths: Vec<i32> = chips
                .iter()
                .map(|(_, l, on)| {
                    let t = if *on { format!("✓ {l}") } else { (*l).to_string() };
                    self.measure(self.font_badge, &t).0 + sc.dp(18)
                })
                .collect();
            let gap = sc.dp(6);
            let mut cx = lx + left_w - sc.dp(12);
            for ((key, clbl, on), cw) in chips.iter().zip(chip_widths.iter()).rev() {
                cx -= *cw;
                let cr = RectI::new(cx, cy + sc.dp(2), *cw, sc.dp(26));
                let hov = cr.contains(self.hover_pt.0, self.hover_pt.1);
                let txt = if *on { format!("✓ {clbl}") } else { (*clbl).to_string() };
                self.with_pm(|pm| {
                    let rf = (cr.x as f32, cr.y as f32, cr.w as f32, cr.h as f32);
                    let rr = sc.dpf(RAD_CTRL);
                    let bg = if *on { BG_BTN_HOV } else if hov { BG_BTN } else { BG_INSET };
                    fill_rr(pm, rf, rr, bg);
                    if *on {
                        stroke_top_rim(pm, rf, rr, TOP_RIM);
                    }
                });
                let (tw, th) = self.measure(self.font_badge, &txt);
                self.draw_text_clipped(
                    self.font_badge,
                    &txt,
                    cr.x + (cr.w - tw) / 2,
                    cr.y + (cr.h - th) / 2,
                    if *on { INK_PRIMARY } else { INK_MUTED },
                    vc,
                );
                self.zone(cr, HitCmd::ToggleSetting(key));
                cx -= gap;
            }
        }
        cy += chip_row_h;

        let toggle_h = sc.dp(30);
        for (key, lbl, val) in [
            ("hideMetricsOffline", self.tr("Ẩn số liệu khi đóng Antigravity", "Hide metrics when Antigravity closed", "关闭 Antigravity 时隐藏指标"), self.settings.hide_metrics_offline),
            ("captureExcludePet", self.tr("Ẩn Pet khi chụp màn hình (Screen/AI)", "Hide Pet in Screenshots (Screen/AI)", "截图时隐藏宠物与 HUD"), self.settings.capture_exclude_pet),
            ("showBubble", self.tr("Hiện bong bóng thoại của Pet", "Show Pet Speech Bubble", "显示宠物气泡对话"), self.settings.show_bubble),
            ("showShadow", self.tr("Bóng đổ chân thực", "Realistic Drop Shadow", "显示桌面真实阴影"), self.settings.show_shadow),
        ] {
            self.draw_clean_toggle_row(RectI::new(lx + sc.dp(6), cy, left_w - sc.dp(12), toggle_h), vc, lbl, val, HitCmd::ToggleSetting(key));
            cy += toggle_h;
        }
    }

    fn draw_settings_ide_card(&mut self, card: RectI, clip: RectI) {
        let Some(vc) = self.draw_settings_card_box(
            card,
            clip,
            self.tr("Tích hợp Antigravity & Hệ thống", "Antigravity & System Integration", "Antigravity 与系统集成"),
        ) else {
            return;
        };
        let sc = self.dpi_scale;
        let (lx, left_w) = (card.x, card.w);
        let mut cy = card.y + sc.dp(42);
        let ap = &self.settings.pet_approval_mode;
        self.draw_settings_seg_compact(
            RectI::new(lx, cy, left_w, sc.dp(28)),
            vc,
            self.tr("Duyệt lệnh (IDE & PRTS)", "Approval (IDE & PRTS)", "审批弹窗 (IDE & PRTS)"),
            sc.dp(196),
            &[
                ("Auto", ap.eq_ignore_ascii_case("auto"), HitCmd::SetApprovalMode("auto")),
                ("Risky", ap.eq_ignore_ascii_case("risky"), HitCmd::SetApprovalMode("risky")),
                ("All", ap.eq_ignore_ascii_case("all"), HitCmd::SetApprovalMode("all")),
                ("Off", ap.eq_ignore_ascii_case("off"), HitCmd::SetApprovalMode("off")),
            ],
        );
        cy += sc.dp(36);
        let toggle_h = sc.dp(30);
        for (key, lbl, val) in [
            ("wakeAntigravityOnChat", self.tr("Tự đánh thức Antigravity khi chat", "Auto-wake Antigravity on chat", "聊天时自动唤醒 Antigravity"), self.settings.wake_antigravity_on_chat),
            ("soundAlert", self.tr("Âm báo nhẹ khi có nhắc nhở / duyệt", "Subtle chime on reminder / approval", "提醒或确认时播放轻提示音"), self.settings.sound_alert),
        ] {
            self.draw_clean_toggle_row(RectI::new(lx + sc.dp(6), cy, left_w - sc.dp(12), toggle_h), vc, lbl, val, HitCmd::ToggleSetting(key));
            cy += toggle_h;
        }
        let st_on = is_windows_startup_pointing_here();
        self.draw_clean_toggle_row(
            RectI::new(lx + sc.dp(6), cy, left_w - sc.dp(12), toggle_h),
            vc,
            self.tr("Chạy cùng Windows (Startup)", "Run at Windows Startup", "开机自启动 (Windows)"),
            st_on,
            HitCmd::ToggleStartup,
        );
        cy += toggle_h + sc.dp(4);

        // Global Hotkey Recorder row
        let hk_h = sc.dp(28).max(28);
        if cy >= vc.y + 2 && cy + hk_h <= vc.y + vc.h - 2 {
            let lbl = self.tr("Phím tắt Quick Chat", "Quick Chat Hotkey", "Quick Chat 快捷键");
            let hk_w = sc.dp(188).min((left_w - sc.dp(130)).max(120));
            let hk_r = RectI::new(lx + left_w - hk_w - sc.dp(12), cy, hk_w, hk_h);
            let lbl_tr = self.truncate(self.font_small, lbl, (hk_r.x - lx - sc.dp(20)).max(60));
            self.draw_text_clipped(self.font_small, &lbl_tr, lx + sc.dp(14), cy + sc.dp(6), INK_PRIMARY, vc);

            let hov = hk_r.contains(self.hover_pt.0, self.hover_pt.1);
            let capturing = self.hotkey_capture_active;
            let hk_failed = !crate::core::hotkey_registered_ok();
            self.with_pm(|pm| {
                let rf = (hk_r.x as f32, hk_r.y as f32, hk_r.w as f32, hk_r.h as f32);
                if capturing {
                    fill_rr(pm, rf, sc.dpf(RAD_CTRL), BG_INSET);
                    stroke_focus_ring(pm, rf, sc.dpf(RAD_CTRL), sc);
                } else {
                    fill_rr_border(
                        pm,
                        rf,
                        sc.dpf(RAD_CTRL),
                        if hov { BG_BTN_HOV } else { BG_INSET },
                        if hk_failed {
                            crate::ui::theme::WARN_FG
                        } else if hov {
                            ACCENT_RING
                        } else {
                            BORDER_INSET
                        },
                    );
                }
            });

            if capturing {
                let msg = self.tr(
                    "Nhấn tổ hợp phím... (Esc hủy)",
                    "Press key combo... (Esc cancel)",
                    "请按快捷键... (Esc 取消)",
                );
                let tr = self.truncate(self.font_badge, msg, hk_r.w - sc.dp(14));
                let (tw, th) = self.measure(self.font_badge, &tr);
                self.draw_text_clipped(
                    self.font_badge,
                    &tr,
                    hk_r.x + (hk_r.w - tw) / 2,
                    hk_r.y + (hk_r.h - th) / 2,
                    ACCENT_SOFT_FG,
                    vc,
                );
            } else {
                let key_txt = if self.settings.global_hotkey.trim().is_empty() {
                    "Ctrl+`"
                } else {
                    self.settings.global_hotkey.trim()
                };
                let shown = if hk_failed {
                    format!(
                        "{key_txt} ({})",
                        self.tr("bị chiếm!", "in use!", "被占用!")
                    )
                } else {
                    key_txt.to_string()
                };
                let tr = self.truncate(self.font_mono, &shown, hk_r.w - sc.dp(14));
                let (tw, th) = self.measure(self.font_mono, &tr);
                self.draw_text_clipped(
                    self.font_mono,
                    &tr,
                    hk_r.x + (hk_r.w - tw) / 2,
                    hk_r.y + (hk_r.h - th) / 2,
                    if hk_failed { crate::ui::theme::WARN_FG } else { INK_PRIMARY },
                    vc,
                );
            }
            self.zone(hk_r, HitCmd::StartHotkeyCapture);
            if hk_failed && !capturing {
                let ry = cy + hk_h + sc.dp(4);
                if ry + sc.dp(26) <= vc.y + vc.h - 2 {
                    let hint = self.tr("Gợi ý đổi phím:", "Try preset:", "建议改用:");
                    let (_, hh) = self.measure(self.font_badge, hint);
                    self.draw_text_clipped(self.font_badge, hint, lx + sc.dp(14), ry + (sc.dp(26) - hh) / 2, INK_MUTED, vc);
                    let mut cx = lx + left_w - sc.dp(12);
                    for combo in ["Ctrl+Shift+Space", "Alt+Q"] {
                        let cw = self.measure(self.font_mono, combo).0 + sc.dp(18);
                        cx -= cw;
                        let cr = RectI::new(cx, ry, cw, sc.dp(26));
                        let chov = cr.contains(self.hover_pt.0, self.hover_pt.1);
                        self.with_pm(|pm| {
                            fill_rr(
                                pm,
                                (cr.x as f32, cr.y as f32, cr.w as f32, cr.h as f32),
                                sc.dpf(RAD_CTRL),
                                if chov { BG_BTN_HOV } else { BG_BTN },
                            );
                        });
                        let (tw, th) = self.measure(self.font_mono, combo);
                        self.draw_text_clipped(self.font_mono, combo, cr.x + (cr.w - tw) / 2, cr.y + (cr.h - th) / 2, INK_PRIMARY, vc);
                        self.zone(cr, HitCmd::SetGlobalHotkey(if combo == "Alt+Q" { "Alt+Q" } else { "Ctrl+Shift+Space" }));
                        cx -= sc.dp(6);
                    }
                }
            }
        }
    }

    fn draw_settings_physics_card(&mut self, card: RectI, clip: RectI) {
        let Some(vc) = self.draw_settings_card_box(
            card,
            clip,
            self.tr("Vật lý & Di chuyển Pet", "Physics & Pet Movement", "物理交互与移动"),
        ) else {
            return;
        };
        let sc = self.dpi_scale;
        let (rx, right_w) = (card.x, card.w);
        let mut cy = card.y + sc.dp(42);
        let row_h = sc.dp(31);
        for (key, lbl, val) in [
            ("freeRoam", self.tr("Đi lại tự do (Free Roam)", "Free Roam Walking", "桌面自由走动"), self.settings.free_roam),
            ("windowPhysics", self.tr("Trọng lực & Đứng trên nóc cửa sổ", "Gravity & Stand on Windows", "重力掉落与窗口顶部站立"), self.settings.window_physics),
            ("multiMonitor", self.tr("Đi xuyên đa màn hình", "Multi-Monitor Roaming", "跨多显示器走动"), self.settings.multi_monitor),
            ("snapToTaskbar", self.tr("Bám mép thanh Taskbar", "Snap to Taskbar Edge", "吸附任务栏边缘"), self.settings.snap_to_taskbar),
            ("alwaysOnTop", self.tr("Luôn nổi trên cùng (Always on Top)", "Always on Top", "始终置顶"), self.settings.always_on_top),
            ("autoHideFullscreen", self.tr("Tự ẩn khi mở Fullscreen thật", "Auto-hide in Fullscreen", "全屏应用时自动隐藏"), self.settings.auto_hide_fullscreen),
            ("ghostMode", self.tr("Ghost Mode (Xuyên chuột · Giữ Alt)", "Ghost Mode (Click-through · Hold Alt)", "幽灵穿透模式（按住 Alt 拖动）"), self.settings.ghost_mode),
            ("staticIdle", self.tr("Đứng yên tiết kiệm CPU", "Static Idle (Save CPU)", "静态待机省电模式"), self.settings.static_idle),
        ] {
            self.draw_clean_toggle_row(RectI::new(rx + sc.dp(6), cy, right_w - sc.dp(12), row_h), vc, lbl, val, HitCmd::ToggleSetting(key));
            cy += row_h;
        }
    }

    fn draw_settings_petchat_card(&mut self, card: RectI, clip: RectI) {
        let Some(vc) = self.draw_settings_card_box(card, clip, "Pet Chat Backend (Quick Chat)") else {
            return;
        };
        let sc = self.dpi_scale;
        let (rx, right_w) = (card.x, card.w);
        let cfg = load_pet_chat_config(&self.assistant.rt_dir());
        let mut cy = card.y + sc.dp(42);
        self.draw_settings_seg_compact(
            RectI::new(rx, cy, right_w, sc.dp(28)),
            vc,
            self.tr("Nhà cung cấp", "Provider", "模型提供商"),
            sc.dp(196),
            &[
                ("Gemini API", cfg.provider == PetChatProvider::GeminiApi, HitCmd::SetPetChatProvider(PetChatProvider::GeminiApi)),
                ("Ollama Local", cfg.provider == PetChatProvider::Ollama, HitCmd::SetPetChatProvider(PetChatProvider::Ollama)),
            ],
        );
        cy += sc.dp(34);
        let check_lbl = self.tr("Kiểm tra", "Check", "检测");
        let btn_h = sc.dp(28).max(28);
        if cy >= vc.y + 2 && cy + btn_h <= vc.y + vc.h - 2 {
            let has_key = resolve_gemini_api_key(&cfg).is_some();
            self.draw_text_clipped(self.font_small, self.tr("Model", "Model", "模型"), rx + sc.dp(14), cy + sc.dp(6), INK_SECONDARY, vc);
            let check_w = sc.dp(88);
            let check_r = RectI::new(rx + right_w - check_w - sc.dp(12), cy, check_w, btn_h);
            let pill_w = (check_r.x - rx - sc.dp(82)).clamp(sc.dp(110), sc.dp(210));
            let pill_r = RectI::new(check_r.x - pill_w - sc.dp(6), cy, pill_w, btn_h);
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
                let cur = if active_model.is_empty() {
                    models.first().map(String::as_str).unwrap_or("")
                } else {
                    active_model
                };
                let lbl = self.truncate(self.font_badge, &format!("{cur} ▾"), pill_w - sc.dp(14));
                let tone = if self.model_popover_open {
                    BtnTone::AccentOutline
                } else {
                    BtnTone::SoftActive
                };
                self.draw_pill_btn(&pill_r, &lbl, tone, None);
                self.zone(pill_r, HitCmd::ToggleModelPopover);
                self.draw_pill_btn(&check_r, check_lbl, BtnTone::Secondary, None);
                self.zone(check_r, HitCmd::CheckPetChatModels);
            }
        }
        cy += sc.dp(34);
        if cy >= vc.y + 2 && cy + btn_h <= vc.y + vc.h - 2 {
            let has_key = resolve_gemini_api_key(&cfg).is_some();
            let raw_status = masked_gemini_key_label(&cfg);
            let key_status = if !has_key {
                self.tr("Chưa cấu hình Key", "Key not configured", "未配置密钥").to_string()
            } else if let Some(rest) = raw_status.strip_prefix("Đã lưu") {
                format!("{}{rest}", self.tr("Đã lưu", "Saved", "已保存"))
            } else {
                raw_status
            };
            let key_col = if !has_key { INK_MUTED } else { OK_FG };
            let clear_w = sc.dp(72);
            let paste_w = sc.dp(98);
            let clear_r = RectI::new(rx + right_w - clear_w - sc.dp(12), cy, clear_w, btn_h);
            let paste_r = RectI::new(clear_r.x - paste_w - sc.dp(6), cy, paste_w, btn_h);
            let st_txt = self.truncate(self.font_badge, &format!("Key: {key_status}"), (paste_r.x - rx - sc.dp(20)).max(70));
            self.draw_text_clipped(self.font_badge, &st_txt, rx + sc.dp(14), cy + sc.dp(7), key_col, vc);
            self.draw_pill_btn(&paste_r, self.tr("Dán Key", "Paste Key", "粘贴密钥"), BtnTone::Secondary, None);
            self.zone(paste_r, HitCmd::PastePetChatKey);
            self.draw_pill_btn(&clear_r, self.tr("Xóa Key", "Clear Key", "清除密钥"), BtnTone::Secondary, None);
            self.zone(clear_r, HitCmd::ClearPetChatKey);
        }
        cy += sc.dp(34);
        self.draw_clean_toggle_row(
            RectI::new(rx + sc.dp(6), cy, right_w - sc.dp(12), sc.dp(30)),
            vc,
            self.tr("Gửi kèm Ghi chú ghim vào Pet Chat", "Include pinned Notes in Pet Chat", "在 Pet Chat 中附带置顶笔记"),
            cfg.include_notes,
            HitCmd::TogglePetChatNotes,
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
            fill_rr_border(pm, rf, sc.dpf(RAD_CARD), BG_CARD_HOV, ACCENT_RING);
        });

        for (idx, m) in models.iter().take(max_items).enumerate() {
            let ir = RectI::new(pop.x + pad, pop.y + pad + idx as i32 * item_h, pop.w - pad * 2, item_h);
            let is_active = m == active_model;
            let hov = ir.contains(self.hover_pt.0, self.hover_pt.1);
            if is_active || hov {
                let row_bg = if is_active {
                    ACCENT_SOFT_BG
                } else if hov {
                    HOVER_ROW_BG
                } else {
                    BG_BTN
                };
                self.with_pm(|pm| {
                    fill_rr(pm, (ir.x as f32, ir.y as f32, ir.w as f32, ir.h as f32), sc.dpf(RAD_CTRL), row_bg);
                });
            }
            let prefix = if is_active { "✓ " } else { "  " };
            let txt = self.truncate(self.font_small, &format!("{prefix}{m}"), ir.w - sc.dp(12));
            let (_, th) = self.measure(self.font_small, &txt);
            self.draw_text_clipped(
                self.font_small,
                &txt,
                ir.x + sc.dp(6),
                ir.y + (ir.h - th) / 2,
                if is_active { ACCENT_SOFT_FG } else if hov { INK_PRIMARY } else { INK_SECONDARY },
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

        let hdr_h = sc.dp(42);
        let pad_b = sc.dp(12);
        let hud_h = hdr_h + sc.dp(34) * 3 + sc.dp(32) + sc.dp(30) * 4 + pad_b;
        let hk_failed = !crate::core::hotkey_registered_ok() && !self.hotkey_capture_active;
        let ide_h = hdr_h + sc.dp(36) + sc.dp(30) * 3 + sc.dp(36) + pad_b + if hk_failed { sc.dp(32) } else { 0 };
        let phys_h = hdr_h + sc.dp(31) * 8 + pad_b;
        let pc_h = hdr_h + sc.dp(34) * 3 + sc.dp(30) + pad_b;

        let mut ly = start_y;
        let hud_card = RectI::new(lx, ly, left_w, hud_h);
        self.draw_settings_hud_card(hud_card, clip);
        ly += hud_card.h + sc.dp(12);

        let ide_card = RectI::new(lx, ly, left_w, ide_h);
        self.draw_settings_ide_card(ide_card, clip);
        ly += ide_card.h + sc.dp(8);

        let mut ry = start_y;
        let phys_card = RectI::new(rx, ry, right_w, phys_h);
        self.draw_settings_physics_card(phys_card, clip);
        ry += phys_card.h + sc.dp(12);

        let pc_card = RectI::new(rx, ry, right_w, pc_h);
        self.draw_settings_petchat_card(pc_card, clip);
        ry += pc_card.h + sc.dp(8);

        let max_bottom = ly.max(ry);
        self.set_max_scroll = ((max_bottom - start_y) - clip.h).max(0);
        self.set_scroll = self.set_scroll.clamp(0, self.set_max_scroll);
        self.draw_scrollbar(ScrollTarget::Settings, clip, self.set_scroll, self.set_max_scroll, clip.h);

        // Floating Level +2 Model Popover rendered last so it stays on top of cards
        self.draw_model_popover_overlay(content);
    }
}
