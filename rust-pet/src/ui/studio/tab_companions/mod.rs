use serde_json::{Map, Value};

use crate::core::settings::squad::{sync_companion_configs, CompanionBehavior};
use crate::platform::gfx::{
    draw_divider_1px, fill_circle, fill_rr, fill_rr_border, stroke_rr_dashed, RectI,
};
use crate::ui::icons::IconKind;
use crate::ui::theme::{RAD_CARD, RAD_CTRL};

use super::widgets::overlay_state::ActiveOverlay;
use super::widgets::BtnTone;
use super::{HitCmd, StudioAction, StudioWindow};

mod chemistry;
pub(in crate::ui::studio) mod picker;
pub(in crate::ui::studio) mod presets;

#[derive(Debug, Clone)]
pub(in crate::ui::studio) enum SquadCmd {
    CycleSlotBehavior(usize),
    PromoteSlotToMain(usize),
    ToggleSquadPresetsDropdown,
    SaveSquadPreset,
    LoadSquadPreset(usize),
    RequestDeleteSquadPreset(String),
    OpenCompanionPicker(usize, RectI),
    TogglePickerChemOnly,
    AddSynergyPet(String),
}

impl StudioWindow {

    pub(in crate::ui::studio) fn draw_tab_companions(&mut self, _content: RectI) {
        let l = self.layouts().companions;
        let sc = self.dpi_scale;
        let p = self.palette();
        let lang = self.lang_code();
        let max_c = self.settings.swarm_max_companions.clamp(1, 5);
        let sub_hdr = match lang {
            "en" => format!("Up to {max_c} Companion Pets roaming together on Desktop"),
            "zh" => format!("最多 {max_c} 只副宠在桌面协同漫游"),
            _ => format!("Nuôi tối đa {max_c} Pet phụ chạy cùng trên Desktop"),
        };
        self.draw_text(
            self.font_h2,
            &sub_hdr,
            l.action_row.x,
            l.action_row.y + sc.dp(2),
            p.ink_secondary,
        );

        let btn_y = l.action_row.y + sc.dp(24);
        let btn_h = sc.dp(30).max(28);
        let gap = sc.dp(10);
        let w_add = sc.dp(168);
        let w_clr = sc.dp(106);
        let w_gather = sc.dp(158);
        let preset_name = self
            .settings
            .active_preset_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.tr("Mặc định", "Default", "默认"));
        let preset_lbl = self.truncate(self.font_badge, &format!("{}: {preset_name} ▾", self.tr("Đội hình", "Squad", "队伍")), sc.dp(180));
        let w_preset = (self.measure(self.font_badge, &preset_lbl).0 + sc.dp(20)).clamp(sc.dp(120), sc.dp(196));
        let b_add = RectI::new(l.action_row.x, btn_y, w_add, btn_h);
        let b_gather = RectI::new(b_add.x + w_add + gap, btn_y, w_gather, btn_h);
        let b_preset = RectI::new(b_gather.x + w_gather + gap, btn_y, w_preset, btn_h);
        self.overlay.squad_presets_btn_rect = b_preset;
        let clr_x = (l.action_row.x + l.action_row.w - w_clr).max(b_preset.x + w_preset + gap);
        let b_clr = RectI::new(clr_x, btn_y, w_clr, btn_h);
        self.draw_pill_btn(
            &b_add,
            self.tr("+ Thả Pet ngẫu nhiên", "+ Random Companion", "+ 随机添加副宠"),
            BtnTone::PrimaryCta,
            Some(IconKind::Paw),
        );
        self.draw_pill_btn(
            &b_clr,
            self.tr("Gỡ tất cả", "Clear All", "全部移除"),
            BtnTone::StopAction,
            None,
        );
        self.draw_pill_btn(
            &b_gather,
            self.tr("Triệu hồi gần Main", "Gather Near Main", "召集到主宠旁"),
            BtnTone::AccentOutline,
            Some(IconKind::Target),
        );
        let preset_tone = if matches!(self.overlay.active, ActiveOverlay::SquadPresets { .. }) {
            BtnTone::SoftActive
        } else {
            BtnTone::Secondary
        };
        self.draw_pill_btn(&b_preset, &preset_lbl, preset_tone, None);
        self.zone(b_add, HitCmd::AddRandCompanion);
        self.zone(b_clr, HitCmd::ClearCompanions);
        self.zone(b_gather, HitCmd::GatherCompanions);
        self.zone(b_preset, HitCmd::Squad(SquadCmd::ToggleSquadPresetsDropdown));

        for (i, slot) in l.slots.iter().take(l.slot_count).enumerate() {
            let slot_hov = slot.contains(self.hover_pt.0, self.hover_pt.1);
            let slot_code = format!("0{}", i + 1);
            if let Some(pid) = self.settings.companion_pets.get(i).cloned() {
                let variant_opt = self
                    .catalog
                    .as_ref()
                    .and_then(|c| c.by_id.get(&pid))
                    .cloned();
                let (nm, series, rarity) = self.resolve_pet_display_and_persona(&pid);
                let (rar_lbl, rar_col) = if series.eq_ignore_ascii_case("ark-boss") || series.to_ascii_lowercase().contains("boss") {
                    ("BOSS", p.rarity_boss)
                } else if rarity >= 6 {
                    ("6★", p.rarity_6)
                } else if rarity == 5 {
                    ("5★", p.rarity_5)
                } else if rarity == 4 {
                    ("4★", p.rarity_4)
                } else {
                    ("", p.rarity_low)
                };
                self.with_pm(|pm| {
                    let sr = (slot.x as f32, slot.y as f32, slot.w as f32, slot.h as f32);
                    fill_rr_border(
                        pm,
                        sr,
                        sc.dpf(RAD_CARD),
                        if slot_hov { p.bg_surface0 } else { p.bg_mantle },
                        if slot_hov { p.border_control } else { p.border_subtle },
                    );
                    if !slot_hov {
                        fill_circle(pm, slot.x as f32 + slot.w as f32 - sc.dpf(14.0), slot.y as f32 + sc.dpf(13.0), sc.dpf(3.0), p.status_ok);
                    }
                });
                self.draw_text_clipped(
                    self.font_mono,
                    &slot_code,
                    slot.x + sc.dp(10),
                    slot.y + sc.dp(7),
                    p.ink_muted,
                    *slot,
                );
                if !rar_lbl.is_empty() {
                    self.draw_text_clipped(self.font_badge, rar_lbl, slot.x + sc.dp(32), slot.y + sc.dp(7), rar_col, *slot);
                }
                if slot_hov {
                    let up_s = sc.dp(24).max(24);
                    let up_r = RectI::new(slot.x + slot.w - up_s - sc.dp(6), slot.y + sc.dp(4), up_s, up_s);
                    self.draw_pill_btn_clipped(&up_r, "↑", BtnTone::Secondary, None, Some(*slot));
                    self.zone(up_r, HitCmd::Squad(SquadCmd::PromoteSlotToMain(i)));
                }

                let thumb_side = sc.dp(66).min((slot.w - sc.dp(24)).max(36));
                let thumb_x = slot.x + (slot.w - thumb_side) / 2;
                let thumb_y = slot.y + sc.dp(28);
                self.with_pm(|pm| {
                    fill_rr(
                        pm,
                        (thumb_x as f32, thumb_y as f32, thumb_side as f32, thumb_side as f32),
                        sc.dpf(RAD_CTRL),
                        p.bg_base,
                    );
                });
                if let Some(ref v) = variant_opt {
                    if let Some(thumb) = self.load_catalog_thumb(v, thumb_side as usize) {
                        self.blit_rgba_clipped(
                            &thumb,
                            thumb_side as usize,
                            thumb_side as usize,
                            thumb_x,
                            thumb_y,
                            *slot,
                        );
                    }
                }

                let tr = self.truncate(self.font_h2, &nm, (slot.w - sc.dp(16)).max(40));
                let (nw, _) = self.measure(self.font_h2, &tr);
                let name_x = slot.x + ((slot.w - nw) / 2).max(sc.dp(6));
                let name_y = thumb_y + thumb_side + sc.dp(8);
                self.draw_text_clipped(self.font_h2, &tr, name_x, name_y, p.ink_primary, *slot);

                let cur_mode = self
                    .settings
                    .companion_configs
                    .iter()
                    .find(|c| c.pet_id == pid)
                    .map(|c| c.mode)
                    .unwrap_or(CompanionBehavior::Follow);
                let mode_lbl = match cur_mode {
                    CompanionBehavior::Follow => "Follow ▾",
                    CompanionBehavior::Roam => "Roam ▾",
                    CompanionBehavior::Guard => "Guard ▾",
                    CompanionBehavior::Rest => "Rest ▾",
                };
                let mode_w = (self.measure(self.font_badge, mode_lbl).0 + sc.dp(16)).min(slot.w - sc.dp(16)).max(sc.dp(64));
                let mode_r = RectI::new(slot.x + (slot.w - mode_w) / 2, name_y + sc.dp(18), mode_w, sc.dp(22));
                self.draw_pill_btn_clipped(&mode_r, mode_lbl, BtnTone::Secondary, None, Some(*slot));
                self.zone(mode_r, HitCmd::Squad(SquadCmd::CycleSlotBehavior(i)));

                let btn_gap = sc.dp(6);
                let slot_btn_h = sc.dp(26).max(26);
                let by = slot.y + slot.h - slot_btn_h - sc.dp(8);
                let inner_bw = slot.w - sc.dp(18);
                let swap_w = ((inner_bw - btn_gap) / 2).max(40);
                let rem_w = (inner_bw - btn_gap - swap_w).max(40);
                let swap_r = RectI::new(slot.x + sc.dp(9), by, swap_w, slot_btn_h);
                let rem_r = RectI::new(swap_r.x + swap_w + btn_gap, by, rem_w, slot_btn_h);
                self.draw_pill_btn(
                    &swap_r,
                    self.tr("Đổi", "Swap", "更换"),
                    BtnTone::Secondary,
                    None,
                );
                self.draw_pill_btn(
                    &rem_r,
                    self.tr("Gỡ", "Remove", "移除"),
                    BtnTone::StopAction,
                    None,
                );
                self.zone(swap_r, HitCmd::Squad(SquadCmd::OpenCompanionPicker(i, *slot)));
                self.zone(rem_r, HitCmd::RemoveCompanion(pid));
            } else {
                // Flat empty vertical Squad slot: dashed 1px border, zero inner nested card
                self.with_pm(|pm| {
                    let sr = (slot.x as f32, slot.y as f32, slot.w as f32, slot.h as f32);
                    fill_rr(
                        pm,
                        sr,
                        sc.dpf(RAD_CARD),
                        if slot_hov { p.bg_surface0 } else { p.bg_mantle },
                    );
                    stroke_rr_dashed(
                        pm,
                        sr,
                        sc.dpf(RAD_CARD),
                        1.0,
                        if slot_hov { p.accent } else { p.border_control },
                        sc.dpf(5.0),
                        sc.dpf(4.0),
                    );
                    let cx = slot.x as f32 + slot.w as f32 * 0.5;
                    let cy = slot.y as f32 + slot.h as f32 * 0.44;
                    draw_divider_1px(pm, (cx - sc.dpf(8.0), cy), (cx + sc.dpf(8.0), cy), p.accent);
                    draw_divider_1px(pm, (cx, cy - sc.dpf(8.0)), (cx, cy + sc.dpf(8.0)), p.accent);
                });
                let lbl1 = self.tr("Chọn Pet", "Select Pet", "选择干员");
                let (w1, _) = self.measure(self.font_small, lbl1);
                self.draw_text_clipped(self.font_mono, &slot_code, slot.x + sc.dp(10), slot.y + sc.dp(8), p.ink_muted, *slot);
                self.draw_text_clipped(
                    self.font_small,
                    lbl1,
                    slot.x + ((slot.w - w1) / 2).max(sc.dp(6)),
                    slot.y + (slot.h * 58 / 100),
                    if slot_hov { p.ink_primary } else { p.ink_secondary },
                    *slot,
                );
                self.zone(*slot, HitCmd::Squad(SquadCmd::OpenCompanionPicker(i, *slot)));
            }
        }

        let sw_total = l.swarm_card;
        let card_gap = sc.dp(10);
        let chem_card = self.squad_chem_card_rect();
        let swarm_y = chem_card.y + chem_card.h + card_gap;
        let sw = RectI::new(
            sw_total.x,
            swarm_y,
            sw_total.w,
            (sw_total.y + sw_total.h - swarm_y).max(120),
        );

        self.draw_squad_chemistry_card(chem_card, lang);
        self.draw_swarm_options_card(sw);
    }

    pub(in crate::ui::studio) fn draw_swarm_options_card(&mut self, sw: RectI) {
        let sc = self.dpi_scale;
        let p = self.palette();
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (sw.x as f32, sw.y as f32, sw.w as f32, sw.h as f32),
                sc.dpf(RAD_CARD),
                p.bg_mantle,
                p.border_subtle,
            );
        });
        self.draw_text_clipped(
            self.font_h2,
            self.tr(
                "Tùy chọn & QOL Swarm Companions",
                "Swarm Companions QOL & Options",
                "Swarm 副宠协同选项",
            ),
            sw.x + sc.dp(16),
            sw.y + sc.dp(12),
            p.ink_primary,
            sw,
        );
        let workers = self.active_swarm_workers();
        let worker_lbl = match self.lang_code() {
            "en" => format!("{} active workers", workers.len()),
            "zh" => format!("{} 个活跃 Worker", workers.len()),
            _ => format!("{} worker hoạt động", workers.len()),
        };
        self.draw_text_clipped(
            self.font_small,
            &worker_lbl,
            sw.x + sc.dp(16),
            sw.y + sc.dp(34),
            p.ink_secondary,
            sw,
        );

        let top_btn_h = sc.dp(28).max(28);
        let act_w = sc.dp(88);
        let pill_w = sc.dp(110);
        let shuf_w = sc.dp(136);
        let sw_r = RectI::new(sw.x + sw.w - act_w - sc.dp(14), sw.y + sc.dp(12), act_w, top_btn_h);
        let st_r = RectI::new(sw_r.x - pill_w - sc.dp(8), sw.y + sc.dp(14), pill_w, sc.dp(24));
        let shuf_r = RectI::new(st_r.x - shuf_w - sc.dp(8), sw.y + sc.dp(12), shuf_w, top_btn_h);
        self.draw_pill_btn(
            &shuf_r,
            self.tr("Đổi Skin Swarm", "Shuffle Skins", "随机更换皮肤"),
            BtnTone::AccentOutline,
            Some(IconKind::Shuffle),
        );
        self.zone(shuf_r, HitCmd::ShuffleSwarmModels);

        let swarm_on = self.settings.swarm_companions;
        let st_pill_lbl = if swarm_on {
            self.tr("Swarm: BẬT", "Swarm: ON", "Swarm: 开启")
        } else {
            self.tr("Swarm: TẮT", "Swarm: OFF", "Swarm: 关闭")
        };
        self.with_pm(|pm| {
            let bg = if swarm_on { p.ok_soft_bg } else { p.bg_base };
            let br = p.border_subtle;
            crate::platform::gfx::fill_rr_border(pm, (st_r.x as f32, st_r.y as f32, st_r.w as f32, st_r.h as f32), sc.dpf(RAD_CTRL), bg, br);
            crate::platform::gfx::fill_circle(pm, st_r.x as f32 + sc.dpf(11.0), st_r.y as f32 + st_r.h as f32 * 0.5, sc.dpf(3.0), if swarm_on { p.status_ok } else { p.ink_muted });
        });
        self.draw_text_clipped(
            self.font_badge,
            st_pill_lbl,
            st_r.x + sc.dp(19),
            st_r.y + sc.dp(5),
            if swarm_on { p.status_ok } else { p.ink_muted },
            st_r,
        );

        let (btn_lbl, btn_tone) = if self.settings.swarm_companions {
            (self.tr("Tắt Swarm", "Disable", "停用"), BtnTone::StopAction)
        } else {
            (self.tr("Bật Swarm", "Enable", "启用"), BtnTone::AccentOutline)
        };
        self.draw_pill_btn(&sw_r, btn_lbl, btn_tone, None);
        self.zone(sw_r, HitCmd::ToggleSwarmCompanions);

        let max_n = self.settings.swarm_max_companions;
        self.draw_settings_seg_compact(
            RectI::new(sw.x + sc.dp(4), sw.y + sc.dp(46), sw.w - sc.dp(8), sc.dp(24)),
            sw,
            self.tr("Số Swarm Pet tối đa", "Max Swarm Pets", "Swarm 最大副宠数"),
            sc.dp(260),
            &[
                ("1", max_n == 1, HitCmd::SetSwarmMax(1)),
                ("2", max_n == 2, HitCmd::SetSwarmMax(2)),
                ("3", max_n == 3, HitCmd::SetSwarmMax(3)),
                ("5", max_n == 5, HitCmd::SetSwarmMax(5)),
            ],
        );

        let freq = self.settings.social_frequency.as_str();
        self.draw_settings_seg_compact(
            RectI::new(sw.x + sc.dp(4), sw.y + sc.dp(72), sw.w - sc.dp(8), sc.dp(24)),
            sw,
            self.tr("Tần suất tương tác giữa Pet", "Auto Encounter Cadence", "宠物自动互动频率"),
            sc.dp(340),
            &[
                (self.tr("Nhiều", "Lively", "频繁"), freq == "lively", HitCmd::SetSocialFrequency("lively")),
                (self.tr("Vừa", "Balanced", "适中"), freq == "balanced" || (!matches!(freq, "lively" | "calm" | "manual")), HitCmd::SetSocialFrequency("balanced")),
                (self.tr("Ít", "Calm", "较慢"), freq == "calm", HitCmd::SetSocialFrequency("calm")),
                (self.tr("Thủ công", "Manual", "手动"), freq == "manual", HitCmd::SetSocialFrequency("manual")),
            ],
        );

        let toggles = [
            (
                self.tr("Đứng yên khi worker chạy", "Stand still while running", "运行时保持站立"),
                self.settings.swarm_stand_still_when_working,
                "swarmStandStillWhenWorking",
            ),
            (
                self.tr("Lặp động tác làm việc", "Loop work animation", "循环播放工作动作"),
                self.settings.swarm_lock_interact_when_working,
                "swarmLockInteractWhenWorking",
            ),
            (
                self.tr("Đổi động tác theo phase", "Sync with worker phase", "按阶段同步动作"),
                self.settings.swarm_sync_main_phase,
                "swarmSyncMainPhase",
            ),
            (
                self.tr("Hiện thẻ tên & trạng thái", "Show name & status badge", "显示名称与状态圆点"),
                self.settings.swarm_show_badges,
                "swarmShowBadges",
            ),
        ];
        let base_y = sw.y + sc.dp(98);
        let row_h = sc.dp(24);
        let half_w = (sw.w - sc.dp(12)) / 2;
        for (idx, (lbl, val, key)) in toggles.into_iter().enumerate() {
            let col = (idx % 2) as i32;
            let row = (idx / 2) as i32;
            let rx = sw.x + sc.dp(4) + col * (half_w + sc.dp(4));
            let ry = base_y + row * row_h;
            self.draw_toggle_row(RectI::new(rx, ry, half_w, row_h), sw, lbl, val, HitCmd::ToggleSetting(key));
        }
        let ty = base_y + row_h * 2;

        let summary_y = ty + sc.dp(4);
        if summary_y + sc.dp(18) <= sw.y + sw.h - sc.dp(6) {
            if workers.is_empty() {
                self.draw_text_clipped(
                    self.font_small,
                    self.tr(
                        "Chưa có Swarm worker đang chạy.",
                        "No active Swarm workers running.",
                        "暂无运行中的 Swarm Worker。",
                    ),
                    sw.x + sc.dp(16),
                    summary_y,
                    p.ink_muted,
                    sw,
                );
            } else {
                let joined = workers
                    .iter()
                    .map(|(_, lbl, st)| format!("{lbl} ({st})"))
                    .collect::<Vec<_>>()
                    .join(" · ");
                let line = format!("• {joined}");
                self.draw_text_clipped(
                    self.font_small,
                    &line,
                    sw.x + sc.dp(16),
                    summary_y,
                    p.ink_secondary,
                    sw,
                );
            }
        }
    }

    pub(in crate::ui::studio) fn handle_squad_cmd(&mut self, cmd: SquadCmd) {
        match cmd {
            SquadCmd::CycleSlotBehavior(idx) => {
                let Some(pid) = self.settings.companion_pets.get(idx).cloned() else {
                    return;
                };
                sync_companion_configs(&self.settings.pet_id, &self.settings.companion_pets, &mut self.settings.companion_configs);
                if let Some(cfg) = self.settings.companion_configs.iter_mut().find(|c| c.pet_id == pid) {
                    cfg.mode = cfg.mode.next();
                }
                let mut patch = Map::new();
                if let Ok(v) = serde_json::to_value(&self.settings.companion_configs) {
                    patch.insert("companion_configs".into(), v);
                }
                let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(patch));
                self.invalidate();
            }
            SquadCmd::PromoteSlotToMain(idx) => {
                let Some(new_main) = self.settings.companion_pets.get(idx).cloned() else {
                    return;
                };
                let old_main = self.settings.pet_id.clone();
                if new_main == old_main {
                    return;
                }
                self.settings.companion_pets[idx] = old_main.clone();
                self.settings.pet_id = new_main.clone();
                sync_companion_configs(&self.settings.pet_id, &self.settings.companion_pets, &mut self.settings.companion_configs);
                let mut patch = Map::new();
                patch.insert("companionPets".into(), Value::from(self.settings.companion_pets.clone()));
                if let Ok(v) = serde_json::to_value(&self.settings.companion_configs) {
                    patch.insert("companion_configs".into(), v);
                }
                let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(patch));
                let series = self.catalog.as_ref().and_then(|c| c.by_id.get(&new_main)).map(|v| v.series.clone()).unwrap_or_default();
                let _ = self.action_tx.send(StudioAction::SelectPet(series, new_main));
                self.set_banner(self.tr("Đã đôn lên Pet chính!", "Promoted to Main Pet!", "已晋升为主宠！"), true);
                self.invalidate();
            }
            SquadCmd::ToggleSquadPresetsDropdown => {
                let anchor = self.overlay.squad_presets_btn_rect;
                Self::overlay_toggle(&mut self.overlay.active, ActiveOverlay::SquadPresets { anchor });
                self.sync_child_edits();
                self.invalidate();
            }
            SquadCmd::SaveSquadPreset => self.handle_save_squad_preset(),
            SquadCmd::LoadSquadPreset(idx) => self.handle_load_squad_preset(idx),
            SquadCmd::RequestDeleteSquadPreset(name) => self.handle_request_delete_squad_preset(name),
            SquadCmd::OpenCompanionPicker(slot, anchor) => {
                self.overlay.picker_query.clear();
                self.overlay.picker_sel = 0;
                self.rebuild_companion_picker_candidates();
                self.overlay.active = ActiveOverlay::CompanionPicker { slot, anchor };
                self.sync_child_edits();
                self.invalidate();
            }
            SquadCmd::TogglePickerChemOnly => {
                self.overlay.picker_chem_only = !self.overlay.picker_chem_only;
                self.overlay.picker_sel = 0;
                self.rebuild_companion_picker_candidates();
                self.invalidate();
            }
            SquadCmd::AddSynergyPet(pid) => {
                let _ = self.action_tx.send(StudioAction::AddCompanion(Some(pid)));
                self.invalidate();
            }
        }
    }
}
