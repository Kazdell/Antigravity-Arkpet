//! Sprint 4.3: Compact Squad Presets dropdown (`Đội hình: <Tên> ▾`) supporting up to 8 presets,
//! save current squad, 2-click delete confirm, and missing-catalog-ID guard.

use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::core::settings::squad::{
    sync_companion_configs, upsert_squad_preset, SquadPreset, MAX_SQUAD_PRESETS,
};
use crate::platform::gfx::{fill_rr, fill_rr_border, fill_rr_shadow, RectI};
use crate::ui::theme::{RAD_CARD, RAD_CTRL};

use super::super::widgets::overlay_state::ActiveOverlay;
use super::super::widgets::BtnTone;
use super::super::{HitCmd, StudioAction, StudioWindow};
use super::SquadCmd;

const PRESET_DEL_CONFIRM_SECS: u64 = 3;

/// Filters preset companions against the live catalog, returning `(valid_ids, skipped_count)`.
pub(in crate::ui::studio) fn filter_valid_preset_companions(
    preset: &SquadPreset,
    has_id: impl Fn(&str) -> bool,
) -> (Vec<String>, usize) {
    let mut valid = Vec::new();
    let mut skipped = 0usize;
    for slot in &preset.companions {
        if slot.pet_id == preset.main_pet || !has_id(&slot.pet_id) {
            skipped += 1;
        } else if !valid.iter().any(|x| x == &slot.pet_id) {
            valid.push(slot.pet_id.clone());
        }
    }
    (valid, skipped)
}

impl StudioWindow {
    pub(in crate::ui::studio) fn draw_squad_presets_overlay(&mut self, anchor: RectI) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let pad = sc.dp(8);
        let row_h = sc.dp(32);
        let presets = self.settings.squad_presets.clone();
        let list_rows = presets.len().max(1) as i32;
        let pop_w = sc.dp(276).min((self.win_w - sc.dp(24)).max(sc.dp(200)));
        let pop_h = pad * 2 + sc.dp(24) + list_rows * row_h + sc.dp(8) + sc.dp(30);
        let pop = Self::clamp_popover(anchor, pop_w, pop_h, RectI::new(0, 0, self.win_w, self.win_h), sc.dp(8));
        self.overlay.last_overlay_rect = Some(pop);

        self.with_pm(|pm| {
            let rf = (pop.x as f32, pop.y as f32, pop.w as f32, pop.h as f32);
            fill_rr_shadow(pm, rf, sc.dpf(RAD_CARD), 96);
            fill_rr_border(pm, rf, sc.dpf(RAD_CARD), p.bg_mantle, p.border_control);
        });
        self.zone(pop, HitCmd::Noop);

        let hdr = format!(
            "{} ({}/{MAX_SQUAD_PRESETS})",
            self.tr("Đội hình đã lưu", "Saved Squads", "已保存队伍"),
            presets.len()
        );
        self.draw_text_clipped(self.font_h2, &hdr, pop.x + pad, pop.y + pad + sc.dp(2), p.ink_primary, pop);

        let mut cy = pop.y + pad + sc.dp(24);
        if presets.is_empty() {
            let empty = self.tr("Chưa có đội hình nào — bấm Lưu bên dưới.", "No saved squads yet — click Save below.", "暂无保存队伍 — 点击下方保存。");
            let e_tr = self.truncate(self.font_small, empty, pop.w - pad * 2);
            self.draw_text_clipped(self.font_small, &e_tr, pop.x + pad, cy + sc.dp(6), p.ink_muted, pop);
            cy += row_h;
        } else {
            let now = Instant::now();
            for (idx, pr) in presets.iter().enumerate() {
                let rr = RectI::new(pop.x + pad, cy, pop.w - pad * 2, row_h - sc.dp(2));
                let is_active = self.settings.active_preset_name.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&pr.name));
                let hov = rr.contains(self.hover_pt.0, self.hover_pt.1);
                if is_active || hov {
                    let bg = if is_active { p.accent_soft_bg } else { p.hover_row_bg };
                    self.with_pm(|pm| fill_rr(pm, (rr.x as f32, rr.y as f32, rr.w as f32, rr.h as f32), sc.dpf(RAD_CTRL), bg));
                }
                let confirming = self
                    .overlay
                    .pending_delete_preset
                    .as_ref()
                    .is_some_and(|(nm, t)| nm == &pr.name && now < *t);
                let del_w = if confirming { sc.dp(50) } else { sc.dp(28) };
                let del_h = sc.dp(26).min(rr.h - sc.dp(2));
                let del_r = RectI::new(rr.x + rr.w - del_w - sc.dp(2), rr.y + (rr.h - del_h) / 2, del_w, del_h);

                let lbl = format!("{} ({})", pr.name, pr.companions.len());
                let lbl_tr = self.truncate(self.font_small, &lbl, (del_r.x - rr.x - sc.dp(10)).max(sc.dp(40)));
                let (_, th) = self.measure(self.font_small, &lbl_tr);
                self.draw_text_clipped(
                    self.font_small,
                    &lbl_tr,
                    rr.x + sc.dp(6),
                    rr.y + (rr.h - th) / 2,
                    if is_active { p.accent_soft_fg } else { p.ink_primary },
                    pop,
                );
                // Register row zone BEFORE delete zone (last-zone-wins)
                self.zone(rr, HitCmd::Squad(SquadCmd::LoadSquadPreset(idx)));
                let del_lbl = if confirming { self.tr("Xóa?", "Del?", "删?") } else { "×" };
                let del_tone = if confirming { BtnTone::StopAction } else { BtnTone::Secondary };
                self.draw_pill_btn_clipped(&del_r, del_lbl, del_tone, None, Some(pop));
                self.zone(del_r, HitCmd::Squad(SquadCmd::RequestDeleteSquadPreset(pr.name.clone())));
                cy += row_h;
            }
        }

        let save_r = RectI::new(pop.x + pad, cy + sc.dp(6), pop.w - pad * 2, sc.dp(28));
        self.draw_pill_btn_clipped(
            &save_r,
            self.tr("+ Lưu đội hình hiện tại", "+ Save Current Squad", "+ 保存当前队伍"),
            BtnTone::Secondary,
            None,
            Some(pop),
        );
        self.zone(save_r, HitCmd::Squad(SquadCmd::SaveSquadPreset));
    }

    pub(in crate::ui::studio) fn handle_save_squad_preset(&mut self) {
        sync_companion_configs(&self.settings.pet_id, &self.settings.companion_pets, &mut self.settings.companion_configs);
        let fallback_name = format!("Đội hình #{}", self.settings.squad_presets.len().saturating_add(1));
        let preset = SquadPreset {
            name: fallback_name,
            main_pet: self.settings.pet_id.clone(),
            companions: self.settings.companion_configs.clone(),
            formation: self.settings.formation_mode,
            spacing_px: self.settings.formation_spacing_px,
            swarm_on: self.settings.swarm_companions,
        };
        let saved_name = preset.name.clone();
        match upsert_squad_preset(&mut self.settings.squad_presets, preset) {
            Ok(()) => {
                self.settings.active_preset_name = Some(saved_name.clone());
                let mut patch = Map::new();
                if let Ok(v) = serde_json::to_value(&self.settings.squad_presets) {
                    patch.insert("squad_presets".into(), v);
                }
                patch.insert("active_preset_name".into(), Value::from(saved_name.clone()));
                let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(patch));
                self.set_banner(format!("Đã lưu đội hình: {saved_name}"), true);
            }
            Err(_) => {
                self.set_banner(
                    self.tr("Đã đạt tối đa 8 đội hình — hãy xóa bớt trước.", "Max 8 squad presets reached — remove one first.", "已达最多 8 个队伍预设 — 请先删除旧预设。"),
                    false,
                );
            }
        }
        self.invalidate();
    }

    pub(in crate::ui::studio) fn handle_load_squad_preset(&mut self, idx: usize) {
        let Some(preset) = self.settings.squad_presets.get(idx).cloned() else {
            return;
        };
        let (valid_ids, skipped) = filter_valid_preset_companions(&preset, |id| {
            self.catalog.as_ref().is_none_or(|c| c.by_id.contains_key(id))
        });
        self.settings.companion_pets = valid_ids.clone();
        self.settings.companion_configs = preset.companions.clone();
        sync_companion_configs(&self.settings.pet_id, &self.settings.companion_pets, &mut self.settings.companion_configs);
        self.settings.formation_mode = preset.formation;
        self.settings.formation_spacing_px = preset.spacing_px;
        self.settings.active_preset_name = Some(preset.name.clone());
        let mut patch = Map::new();
        patch.insert("companionPets".into(), Value::from(valid_ids));
        if let Ok(v) = serde_json::to_value(&self.settings.companion_configs) {
            patch.insert("companion_configs".into(), v);
        }
        patch.insert("active_preset_name".into(), Value::from(preset.name.clone()));
        let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(patch));
        self.overlay.active = ActiveOverlay::None;
        let msg = if skipped > 0 {
            format!("Đã tải '{}' (bỏ qua {skipped} Pet không còn trong kho)", preset.name)
        } else {
            format!("Đã tải đội hình '{}'", preset.name)
        };
        self.set_banner(msg, true);
        self.invalidate();
    }

    pub(in crate::ui::studio) fn handle_request_delete_squad_preset(&mut self, name: String) {
        let now = Instant::now();
        let confirmed = self
            .overlay
            .pending_delete_preset
            .as_ref()
            .is_some_and(|(n, exp)| n == &name && now < *exp);
        if confirmed {
            self.overlay.pending_delete_preset = None;
            self.settings.squad_presets.retain(|p| p.name != name);
            if self.settings.active_preset_name.as_deref() == Some(name.as_str()) {
                self.settings.active_preset_name = None;
            }
            let mut patch = Map::new();
            if let Ok(v) = serde_json::to_value(&self.settings.squad_presets) {
                patch.insert("squad_presets".into(), v);
            }
            let active_val = self.settings.active_preset_name.clone().map(Value::String).unwrap_or(Value::Null);
            patch.insert("active_preset_name".into(), active_val);
            let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(patch));
            self.set_banner(format!("Đã xóa đội hình '{name}'"), true);
        } else {
            self.overlay.pending_delete_preset = Some((name, now + Duration::from_secs(PRESET_DEL_CONFIRM_SECS)));
        }
        self.invalidate();
    }
}

#[cfg(test)]
mod tests {
    use super::filter_valid_preset_companions;
    use crate::core::settings::squad::{CompanionBehavior, CompanionSlotConfig, SquadPreset};

    #[test]
    fn filter_preset_skips_missing_and_main_pet() {
        let pr = SquadPreset {
            name: "Alpha".into(),
            main_pet: "amiya".into(),
            companions: vec![
                CompanionSlotConfig { pet_id: "amiya".into(), mode: CompanionBehavior::Follow, scale_override: None },
                CompanionSlotConfig { pet_id: "kaltsit".into(), mode: CompanionBehavior::Guard, scale_override: None },
                CompanionSlotConfig { pet_id: "deleted_pet".into(), mode: CompanionBehavior::Rest, scale_override: None },
            ],
            ..SquadPreset::default()
        };
        let (valid, skipped) = filter_valid_preset_companions(&pr, |id| id != "deleted_pet");
        assert_eq!(valid, vec!["kaltsit".to_string()]);
        assert_eq!(skipped, 2);
    }
}
