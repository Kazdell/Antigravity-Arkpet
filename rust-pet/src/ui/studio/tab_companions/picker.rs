//! Sprint 4.4: Inline Quick Companion Picker (`ActiveOverlay::CompanionPicker`)
//! Receives keyboard search directly via `WM_CHAR` (zero 6th HWND) and caches synergy ranking on open/filter change.

use crate::platform::gfx::{fill_rr, fill_rr_border, fill_rr_shadow, RectI};
use crate::ui::theme::{RAD_CARD, RAD_CTRL};

use super::super::widgets::overlay_state::ActiveOverlay;
use super::super::widgets::BtnTone;
use super::super::{HitCmd, StudioWindow};
use super::SquadCmd;

pub(in crate::ui::studio) use super::super::widgets::overlay_state::PickerCandidate;

/// Pure synergy ranking: 3-Pet Circle (2) > 2-Pet Pair (1) > normal (0), then alphabetical.
pub(in crate::ui::studio) fn sort_picker_candidates(list: &mut [PickerCandidate]) {
    list.sort_by(|a, b| {
        b.synergy_tier
            .cmp(&a.synergy_tier)
            .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
    });
}

impl StudioWindow {
    /// Recomputes candidate list once on open or when query / chem_only changes (never inside WM_PAINT).
    pub(in crate::ui::studio) fn rebuild_companion_picker_candidates(&mut self) {
        let q = self.overlay.picker_query.trim().to_lowercase();
        let chem_only = self.overlay.picker_chem_only;
        let main_id = self.settings.pet_id.clone();
        let existing = self.settings.companion_pets.clone();
        let mut out = Vec::new();
        if let Some(cat) = self.catalog.as_ref() {
            for grp in cat.operator_groups.iter().chain(cat.boss_groups.iter()) {
                let Some(v) = grp.variants.first() else {
                    continue;
                };
                if v.id == main_id || existing.iter().any(|e| e == &v.id) {
                    continue;
                }
                if !q.is_empty() && !v.name.to_lowercase().contains(&q) && !v.id.to_lowercase().contains(&q) {
                    continue;
                }
                let mut probe_squad = existing.clone();
                probe_squad.push(v.id.clone());
                let circles_after = self.affinity.squad_circles(&main_id, &probe_squad).len();
                let circles_before = self.affinity.squad_circles(&main_id, &existing).len();
                let bonds_after = self.affinity.squad_chemistry(&main_id, &probe_squad).len();
                let bonds_before = self.affinity.squad_chemistry(&main_id, &existing).len();
                let tier = if circles_after > circles_before {
                    2
                } else if bonds_after > bonds_before {
                    1
                } else {
                    0
                };
                if chem_only && tier == 0 {
                    continue;
                }
                out.push(PickerCandidate {
                    pet_id: v.id.clone(),
                    display_name: v.name.clone(),
                    synergy_tier: tier,
                });
            }
        }
        sort_picker_candidates(&mut out);
        out.truncate(40);
        self.overlay.picker_candidates = out;
        if self.overlay.picker_candidates.is_empty() {
            self.overlay.picker_sel = 0;
        } else {
            self.overlay.picker_sel = self.overlay.picker_sel.min(self.overlay.picker_candidates.len() - 1);
        }
    }

    pub(in crate::ui::studio) fn handle_companion_picker_char(&mut self, ch: u32) -> bool {
        if !matches!(self.overlay.active, ActiveOverlay::CompanionPicker { .. }) {
            return false;
        }
        if ch == 8 {
            self.overlay.picker_query.pop();
            self.rebuild_companion_picker_candidates();
            self.invalidate();
            return true;
        }
        if let Some(c) = char::from_u32(ch) {
            if !c.is_control() && self.overlay.picker_query.chars().count() < 32 {
                self.overlay.picker_query.push(c);
                self.rebuild_companion_picker_candidates();
                self.invalidate();
                return true;
            }
        }
        false
    }

    pub(in crate::ui::studio) fn handle_companion_picker_keydown(&mut self, vk: u16) -> (bool, Option<HitCmd>) {
        let ActiveOverlay::CompanionPicker { slot, .. } = self.overlay.active else {
            return (false, None);
        };
        let len = self.overlay.picker_candidates.len();
        match vk {
            0x26 => {
                // VK_UP
                self.overlay.picker_sel = self.overlay.picker_sel.saturating_sub(1);
                self.invalidate();
                (true, None)
            }
            0x28 => {
                // VK_DOWN
                if len > 0 {
                    self.overlay.picker_sel = (self.overlay.picker_sel + 1).min(len - 1);
                }
                self.invalidate();
                (true, None)
            }
            0x0D => {
                // VK_RETURN
                let cmd = self.overlay.picker_candidates.get(self.overlay.picker_sel).cloned().map(|cand| {
                    self.overlay.active = ActiveOverlay::None;
                    HitCmd::AssignCompanionSlot(slot, cand.pet_id)
                });
                (true, cmd)
            }
            _ => (false, None),
        }
    }

    pub(in crate::ui::studio) fn draw_companion_picker_overlay(&mut self, slot: usize, anchor: RectI) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let pad = sc.dp(8);
        let pop_w = sc.dp(292).min((self.win_w - sc.dp(24)).max(sc.dp(210)));
        let max_rows = 7i32;
        let row_h = sc.dp(30);
        let pop_h = pad * 2 + sc.dp(28) + sc.dp(6) + sc.dp(26) + sc.dp(6) + max_rows * row_h;
        let pop = Self::clamp_popover(anchor, pop_w, pop_h, RectI::new(0, 0, self.win_w, self.win_h), sc.dp(8));
        self.overlay.last_overlay_rect = Some(pop);

        self.with_pm(|pm| {
            let rf = (pop.x as f32, pop.y as f32, pop.w as f32, pop.h as f32);
            fill_rr_shadow(pm, rf, sc.dpf(RAD_CARD), 96);
            fill_rr_border(pm, rf, sc.dpf(RAD_CARD), p.bg_mantle, p.border_control);
        });
        self.zone(pop, HitCmd::Noop);

        // Search input box (WM_CHAR driven — zero 6th HWND)
        let sr = RectI::new(pop.x + pad, pop.y + pad, pop.w - pad * 2, sc.dp(28));
        self.with_pm(|pm| {
            fill_rr_border(pm, (sr.x as f32, sr.y as f32, sr.w as f32, sr.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_control);
        });
        let q_disp = if self.overlay.picker_query.is_empty() {
            self.tr("Gõ tên nhân vật để lọc...", "Type character name to filter...", "输入干员名称筛选...").to_string()
        } else {
            format!("{}|", self.overlay.picker_query)
        };
        let q_col = if self.overlay.picker_query.is_empty() { p.ink_muted } else { p.ink_primary };
        let q_tr = self.truncate(self.font_small, &q_disp, sr.w - sc.dp(14));
        self.draw_text_clipped(self.font_small, &q_tr, sr.x + sc.dp(8), sr.y + sc.dp(6), q_col, sr);

        // Chemistry-only toggle pill
        let fy = sr.y + sr.h + sc.dp(6);
        let chem_r = RectI::new(pop.x + pad, fy, pop.w - pad * 2, sc.dp(26));
        let chem_on = self.overlay.picker_chem_only;
        let chem_lbl = if chem_on {
            self.tr("✓ Chỉ hiện có Chemistry", "✓ Chemistry Matches Only", "✓ 仅显示有羁绊")
        } else {
            self.tr("Chỉ hiện có Chemistry", "Chemistry Matches Only", "仅显示有羁绊")
        };
        self.draw_pill_btn_clipped(&chem_r, chem_lbl, if chem_on { BtnTone::SoftActive } else { BtnTone::Secondary }, None, Some(pop));
        self.zone(chem_r, HitCmd::Squad(SquadCmd::TogglePickerChemOnly));

        let mut cy = chem_r.y + chem_r.h + sc.dp(6);
        let cands = self.overlay.picker_candidates.clone();
        if cands.is_empty() {
            let msg = if chem_on {
                self.tr("Không có nhân vật nào tạo Chemistry mới.", "No characters add new Chemistry.", "暂无可触发新羁绊的干员。")
            } else {
                self.tr("Không tìm thấy nhân vật khớp.", "No matching characters.", "未找到匹配的干员。")
            };
            self.draw_text_clipped(self.font_small, msg, pop.x + pad, cy + sc.dp(8), p.ink_muted, pop);
            if chem_on {
                let off_r = RectI::new(pop.x + pad, cy + sc.dp(34), pop.w - pad * 2, sc.dp(28));
                self.draw_pill_btn_clipped(&off_r, self.tr("Tắt bộ lọc Chemistry", "Disable Chemistry Filter", "关闭羁绊筛选"), BtnTone::Secondary, None, Some(pop));
                self.zone(off_r, HitCmd::Squad(SquadCmd::TogglePickerChemOnly));
            }
            return;
        }

        for (idx, c) in cands.iter().take(max_rows as usize).enumerate() {
            let rr = RectI::new(pop.x + pad, cy, pop.w - pad * 2, row_h - sc.dp(2));
            let is_sel = self.overlay.picker_sel == idx;
            let hov = rr.contains(self.hover_pt.0, self.hover_pt.1);
            if is_sel || hov {
                let bg = if is_sel { p.accent_soft_bg } else { p.hover_row_bg };
                self.with_pm(|pm| fill_rr(pm, (rr.x as f32, rr.y as f32, rr.w as f32, rr.h as f32), sc.dpf(RAD_CTRL), bg));
            }
            let badge_w = if c.synergy_tier > 0 {
                let (blbl, bbg, bfg) = if c.synergy_tier >= 2 {
                    (self.tr("Vòng 3 Pet", "3-Pet Trio", "三人圈"), p.accent_soft_bg, p.accent_soft_fg)
                } else {
                    (self.tr("Cặp 2 Pet", "2-Pet Pair", "双人羁绊"), p.ok_soft_bg, p.status_ok)
                };
                let bw = self.measure(self.font_badge, blbl).0 + sc.dp(12);
                let br = RectI::new(rr.x + rr.w - bw - sc.dp(4), rr.y + sc.dp(4), bw, rr.h - sc.dp(8));
                self.with_pm(|pm| fill_rr(pm, (br.x as f32, br.y as f32, br.w as f32, br.h as f32), sc.dpf(3.0), bbg));
                self.draw_text_clipped(self.font_badge, blbl, br.x + sc.dp(6), br.y + sc.dp(1), bfg, pop);
                bw + sc.dp(8)
            } else {
                0
            };
            let nm_tr = self.truncate(self.font_small, &c.display_name, (rr.w - badge_w - sc.dp(12)).max(sc.dp(48)));
            let (_, th) = self.measure(self.font_small, &nm_tr);
            self.draw_text_clipped(self.font_small, &nm_tr, rr.x + sc.dp(6), rr.y + (rr.h - th) / 2, p.ink_primary, pop);
            self.zone(rr, HitCmd::AssignCompanionSlot(slot, c.pet_id.clone()));
            cy += row_h;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{sort_picker_candidates, PickerCandidate};

    #[test]
    fn synergy_ranking_prioritizes_trio_over_pair_over_normal() {
        let mut list = vec![
            PickerCandidate { pet_id: "c".into(), display_name: "Alpha".into(), synergy_tier: 0 },
            PickerCandidate { pet_id: "b".into(), display_name: "Zeta".into(), synergy_tier: 1 },
            PickerCandidate { pet_id: "a".into(), display_name: "Mid".into(), synergy_tier: 2 },
        ];
        sort_picker_candidates(&mut list);
        assert_eq!(list[0].synergy_tier, 2);
        assert_eq!(list[1].synergy_tier, 1);
        assert_eq!(list[2].synergy_tier, 0);
    }
}
