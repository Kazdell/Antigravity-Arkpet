use crate::bridges::pet_chat::{
    masked_gemini_key_label, resolve_gemini_api_key, PetChatProvider,
};
use crate::platform::gfx::{fill_rr, fill_rr_border, fill_rr_shadow, RectI};
use crate::ui::theme::{RAD_CARD, RAD_CTRL};

use super::super::widgets::overlay_state::ActiveOverlay;
use super::super::widgets::BtnTone;
use super::super::{HitCmd, StudioWindow};

impl StudioWindow {
    pub(in crate::ui::studio) fn draw_settings_petchat_card(&mut self, card: RectI, clip: RectI, row_h: i32) {
        let Some(vc) = self.draw_settings_card_box(card, clip, "Pet Chat Backend (Quick Chat)") else {
            return;
        };
        let sc = self.dpi_scale;
        let p = self.palette();
        let (rx, right_w) = (card.x, card.w);
        let cfg = self.cached_pet_chat_config();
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
                self.overlay.model_popover_rect = pill_r;
                let cur = if active_model.is_empty() { models.first().map(String::as_str).unwrap_or("") } else { active_model };
                let lbl = self.truncate(self.font_badge, &format!("{cur} ▾"), pill_w - sc.dp(14));
                let is_open = matches!(self.overlay.active, ActiveOverlay::ModelPopover { .. });
                let tone = if is_open { BtnTone::AccentOutline } else { BtnTone::SoftActive };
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

    pub(in crate::ui::studio) fn draw_model_popover_overlay(&mut self, bounds: RectI) {
        if !matches!(self.overlay.active, ActiveOverlay::ModelPopover { .. }) {
            return;
        }
        let cfg = self.cached_pet_chat_config();
        let (active_model, models) = match cfg.provider {
            PetChatProvider::GeminiApi => (cfg.gemini_model.as_str(), cfg.gemini_models.as_slice()),
            PetChatProvider::Ollama => (cfg.ollama_model.as_str(), cfg.ollama_models.as_slice()),
        };
        if models.is_empty() {
            return;
        }
        let sc = self.dpi_scale;
        let p = self.palette();
        let anchor = self.overlay.model_popover_rect;
        let item_h = sc.dp(28).max(28);
        let pad = sc.dp(6);
        let max_items = models.len().min(8);
        let pop_w = anchor.w.max(sc.dp(230)).min((bounds.w - sc.dp(16)).max(180));
        let pop_h = max_items as i32 * item_h + pad * 2;
        let pop = Self::clamp_popover(anchor, pop_w, pop_h, bounds, sc.dp(6));
        self.overlay.last_overlay_rect = Some(pop);
        self.with_pm(|pm| {
            let rf = (pop.x as f32, pop.y as f32, pop.w as f32, pop.h as f32);
            fill_rr_shadow(pm, rf, sc.dpf(RAD_CARD), 96);
            fill_rr_border(pm, rf, sc.dpf(RAD_CARD), p.bg_surface1, p.border_control);
        });
        self.zone(pop, HitCmd::Noop);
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
}
