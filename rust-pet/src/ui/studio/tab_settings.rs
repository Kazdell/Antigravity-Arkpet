use crate::bridges::pet_chat::{
    load_pet_chat_config, masked_gemini_key_label, resolve_gemini_api_key, PetChatProvider,
};
use crate::core::settings::is_windows_startup_pointing_here;
use crate::platform::gfx::{fill_rr, stroke_top_rim, RectI};
use crate::ui::theme::{ACCENT_SOFT_FG, BG_CARD, HAIRLINE, INK_MUTED, INK_SECONDARY, OK_FG};

use super::widgets::BtnTone;
use super::{HitCmd, ScrollTarget, StudioWindow};

impl StudioWindow {
    fn draw_settings_card_box(&mut self, card: RectI, clip: RectI, title: &str) -> Option<RectI> {
        let vy = card.y.max(clip.y);
        let vb = (card.y + card.h).min(clip.y + clip.h);
        if vb - vy <= 8 {
            return None;
        }
        let vr = RectI::new(card.x, vy, card.w, vb - vy);
        self.with_pm(|pm| {
            fill_rr(pm, (vr.x as f32, vr.y as f32, vr.w as f32, vr.h as f32), 10.0, BG_CARD);
            if card.y >= clip.y {
                stroke_top_rim(pm, (vr.x as f32, vr.y as f32, vr.w as f32, vr.h as f32), 10.0, HAIRLINE);
            }
        });
        if card.y + 12 >= clip.y && card.y + 30 <= clip.y + clip.h {
            self.draw_text_clipped(self.font_h2, title, card.x + 14, card.y + 12, ACCENT_SOFT_FG, vr);
        }
        Some(vr)
    }

    fn draw_settings_hud_card(&mut self, card: RectI, clip: RectI) {
        let Some(vc) = self.draw_settings_card_box(card, clip, self.tr("Hiển thị & Desktop HUD", "Display & Desktop HUD", "显示与桌面 HUD")) else { return; };
        let (lx, left_w) = (card.x, card.w);
        let mut cy = card.y + 42;
        let hud_st = self.settings.desktop_hud_style.as_str();
        self.draw_settings_seg_compact(
            RectI::new(lx, cy, left_w, 28), vc, self.tr("Vị trí HUD", "HUD Position", "HUD 位置"), 186,
            &[
                (self.tr("Trên đầu", "Top", "顶部"), hud_st != "right" && hud_st != "off", HitCmd::SetHudStyle("top")),
                (self.tr("Bên phải", "Right", "右侧"), hud_st == "right", HitCmd::SetHudStyle("right")),
                (self.tr("Ẩn", "Hide", "隐藏"), hud_st == "off", HitCmd::SetHudStyle("off")),
            ],
        );
        cy += 34;
        self.draw_settings_seg_compact(
            RectI::new(lx, cy, left_w, 28), vc, self.tr("Cỡ nhân vật", "Pet Size", "角色大小"), 186,
            &[
                ("128px", self.settings.desktop_size <= 136, HitCmd::SetSize(128)),
                ("152px", self.settings.desktop_size > 136 && self.settings.desktop_size <= 168, HitCmd::SetSize(152)),
                ("184px", self.settings.desktop_size > 168, HitCmd::SetSize(184)),
            ],
        );
        cy += 38;
        for (key, lbl, val) in [
            ("showDesktopQuotaRing", self.tr("Hiện Model Quota (%) trên HUD", "Show Model Quota (%) on HUD", "HUD 显示模型配额 (%)"), self.settings.show_desktop_quota_ring),
            ("showDesktopCtxRing", self.tr("Hiện Context Window trên HUD", "Show Context Window on HUD", "HUD 显示上下文占用"), self.settings.show_desktop_ctx_ring),
            ("showDesktopCacheRing", self.tr("Hiện Cache Hit (%) trên HUD", "Show Cache Hit (%) on HUD", "HUD 显示缓存命中 (%)"), self.settings.show_desktop_cache_ring),
            ("hideMetricsOffline", self.tr("Ẩn số liệu khi đóng Antigravity", "Hide metrics when Antigravity closed", "关闭 Antigravity 时隐藏指标"), self.settings.hide_metrics_offline),
            ("showBubble", self.tr("Hiện bong bóng thoại của Pet", "Show Pet Speech Bubble", "显示宠物气泡对话"), self.settings.show_bubble),
            ("showShadow", self.tr("Bóng đổ chân thực", "Realistic Drop Shadow", "显示桌面真实阴影"), self.settings.show_shadow),
        ] {
            self.draw_clean_toggle_row(RectI::new(lx + 6, cy, left_w - 12, 30), vc, lbl, val, HitCmd::ToggleSetting(key));
            cy += 30;
        }
    }

    fn draw_settings_ide_card(&mut self, card: RectI, clip: RectI) {
        let Some(vc) = self.draw_settings_card_box(card, clip, self.tr("Tích hợp Antigravity & Hệ thống", "Antigravity & System Integration", "Antigravity 与系统集成")) else { return; };
        let (lx, left_w) = (card.x, card.w);
        let mut cy = card.y + 42;
        let ap = &self.settings.pet_approval_mode;
        self.draw_settings_seg_compact(
            RectI::new(lx, cy, left_w, 28), vc, self.tr("Duyệt lệnh IDE", "IDE Approval", "IDE 工具确认"), 196,
            &[
                ("Auto", ap.eq_ignore_ascii_case("auto"), HitCmd::SetApprovalMode("auto")),
                ("Risky", ap.eq_ignore_ascii_case("risky"), HitCmd::SetApprovalMode("risky")),
                ("All", ap.eq_ignore_ascii_case("all"), HitCmd::SetApprovalMode("all")),
                ("Off", ap.eq_ignore_ascii_case("off"), HitCmd::SetApprovalMode("off")),
            ],
        );
        cy += 36;
        for (key, lbl, val) in [
            ("wakeAntigravityOnChat", self.tr("Tự đánh thức Antigravity khi chat", "Auto-wake Antigravity on chat", "聊天时自动唤醒 Antigravity"), self.settings.wake_antigravity_on_chat),
            ("soundAlert", self.tr("Âm báo nhẹ khi có nhắc nhở / duyệt", "Subtle chime on reminder / approval", "提醒或确认时播放轻提示音"), self.settings.sound_alert),
        ] {
            self.draw_clean_toggle_row(RectI::new(lx + 6, cy, left_w - 12, 30), vc, lbl, val, HitCmd::ToggleSetting(key));
            cy += 30;
        }
        let st_on = is_windows_startup_pointing_here();
        self.draw_clean_toggle_row(RectI::new(lx + 6, cy, left_w - 12, 30), vc, self.tr("Chạy cùng Windows (Startup)", "Run at Windows Startup", "开机自启动 (Windows)"), st_on, HitCmd::ToggleStartup);
    }

    fn draw_settings_physics_card(&mut self, card: RectI, clip: RectI) {
        let Some(vc) = self.draw_settings_card_box(card, clip, self.tr("Vật lý & Di chuyển Pet", "Physics & Pet Movement", "物理交互与移动")) else { return; };
        let (rx, right_w) = (card.x, card.w);
        let mut cy = card.y + 42;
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
            self.draw_clean_toggle_row(RectI::new(rx + 6, cy, right_w - 12, 31), vc, lbl, val, HitCmd::ToggleSetting(key));
            cy += 31;
        }
    }

    fn draw_settings_petchat_card(&mut self, card: RectI, clip: RectI) {
        let Some(vc) = self.draw_settings_card_box(card, clip, "Pet Chat Backend (Quick Chat)") else { return; };
        let (rx, right_w) = (card.x, card.w);
        let cfg = load_pet_chat_config(&self.assistant.rt_dir());
        let mut cy = card.y + 42;
        self.draw_settings_seg_compact(
            RectI::new(rx, cy, right_w, 28), vc, self.tr("Nhà cung cấp", "Provider", "模型提供商"), 196,
            &[
                ("Gemini API", cfg.provider == PetChatProvider::GeminiApi, HitCmd::SetPetChatProvider(PetChatProvider::GeminiApi)),
                ("Ollama Local", cfg.provider == PetChatProvider::Ollama, HitCmd::SetPetChatProvider(PetChatProvider::Ollama)),
            ],
        );
        cy += 34;
        let check_lbl = self.tr("Kiểm tra", "Check", "检测");
        if cy >= vc.y + 2 && cy + 28 <= vc.y + vc.h - 2 {
            let has_key = resolve_gemini_api_key(&cfg).is_some();
            self.draw_text_clipped(self.font_small, self.tr("Model", "Model", "模型"), rx + 14, cy + 6, INK_SECONDARY, vc);
            let check_w = 88;
            let check_r = RectI::new(rx + right_w - check_w - 12, cy, check_w, 26);
            let pill_w = (check_r.x - rx - 82).clamp(110, 190);
            let pill_r = RectI::new(check_r.x - pill_w - 6, cy, pill_w, 26);
            let (active_model, models, needs_key) = match cfg.provider {
                PetChatProvider::GeminiApi => (cfg.gemini_model.as_str(), cfg.gemini_models.as_slice(), !has_key),
                PetChatProvider::Ollama => (cfg.ollama_model.as_str(), cfg.ollama_models.as_slice(), false),
            };
            if self.checking_pet_chat_models {
                self.draw_pill_btn(&pill_r, self.tr("Đang kiểm tra...", "Checking...", "检测中..."), BtnTone::Secondary, None);
                self.draw_pill_btn(&check_r, "...", BtnTone::Secondary, None);
            } else if needs_key {
                self.draw_pill_btn(&pill_r, self.tr("Chờ API Key...", "Need API Key...", "等待密钥..."), BtnTone::Secondary, None);
                self.draw_pill_btn(&check_r, check_lbl, BtnTone::Secondary, None);
            } else if models.is_empty() {
                let cur = if active_model.is_empty() { self.tr("Chưa kiểm tra", "Not checked", "未检测") } else { active_model };
                let lbl = self.truncate(self.font_badge, cur, pill_w - 14);
                self.draw_pill_btn(&pill_r, &lbl, BtnTone::Secondary, None);
                self.zone(pill_r, HitCmd::CheckPetChatModels);
                self.draw_pill_btn(&check_r, check_lbl, BtnTone::AccentOutline, None);
                self.zone(check_r, HitCmd::CheckPetChatModels);
            } else {
                let pos = models.iter().position(|m| m == active_model).map(|i| i + 1).unwrap_or(1);
                let lbl = self.truncate(self.font_badge, &format!("{active_model} ({pos}/{})", models.len()), pill_w - 14);
                self.draw_pill_btn(&pill_r, &lbl, BtnTone::SoftActive, None);
                self.zone(pill_r, HitCmd::CyclePetChatModel);
                self.draw_pill_btn(&check_r, check_lbl, BtnTone::Secondary, None);
                self.zone(check_r, HitCmd::CheckPetChatModels);
            }
        }
        cy += 34;
        if cy >= vc.y + 2 && cy + 28 <= vc.y + vc.h - 2 {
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
            let clear_r = RectI::new(rx + right_w - 84, cy, 72, 26);
            let paste_r = RectI::new(clear_r.x - 104, cy, 98, 26);
            let st_txt = self.truncate(self.font_badge, &format!("Key: {key_status}"), (paste_r.x - rx - 20).max(70));
            self.draw_text_clipped(self.font_badge, &st_txt, rx + 14, cy + 7, key_col, vc);
            self.draw_pill_btn(&paste_r, self.tr("Dán Key", "Paste Key", "粘贴密钥"), BtnTone::AccentOutline, None);
            self.zone(paste_r, HitCmd::PastePetChatKey);
            self.draw_pill_btn(&clear_r, self.tr("Xóa Key", "Clear Key", "清除密钥"), BtnTone::Secondary, None);
            self.zone(clear_r, HitCmd::ClearPetChatKey);
        }
        cy += 34;
        self.draw_clean_toggle_row(RectI::new(rx + 6, cy, right_w - 12, 30), vc, self.tr("Gửi kèm Ghi chú ghim vào Pet Chat", "Include pinned Notes in Pet Chat", "在 Pet Chat 中附带置顶笔记"), cfg.include_notes, HitCmd::TogglePetChatNotes);
    }

    pub(super) fn draw_tab_settings(&mut self, content: RectI) {
        let clip = RectI::new(content.x + 18, content.y + 10, content.w - 36, content.h - 20);
        self.set_scroll = self.set_scroll.clamp(0, self.set_max_scroll.max(0));
        let start_y = clip.y - self.set_scroll;
        let inner_w = clip.w - 14;
        let col_gap = 12;
        let left_w = (inner_w - col_gap) / 2;
        let right_w = inner_w - col_gap - left_w;
        let lx = clip.x;
        let rx = clip.x + left_w + col_gap;

        let mut ly = start_y;
        let hud_card = RectI::new(lx, ly, left_w, 298);
        self.draw_settings_hud_card(hud_card, clip);
        ly += hud_card.h + 12;

        let ide_card = RectI::new(lx, ly, left_w, 186);
        self.draw_settings_ide_card(ide_card, clip);
        ly += ide_card.h + 8;

        let mut ry = start_y;
        let phys_card = RectI::new(rx, ry, right_w, 298);
        self.draw_settings_physics_card(phys_card, clip);
        ry += phys_card.h + 12;

        let pc_card = RectI::new(rx, ry, right_w, 186);
        self.draw_settings_petchat_card(pc_card, clip);
        ry += pc_card.h + 8;

        let max_bottom = ly.max(ry);
        self.set_max_scroll = ((max_bottom - start_y) - clip.h).max(0);
        self.set_scroll = self.set_scroll.clamp(0, self.set_max_scroll);
        self.draw_scrollbar(ScrollTarget::Settings, clip, self.set_scroll, self.set_max_scroll, clip.h);
    }
}
