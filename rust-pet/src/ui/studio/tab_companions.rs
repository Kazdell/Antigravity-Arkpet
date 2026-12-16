use crate::core::affinity::bond_badge_label;
use crate::platform::gfx::{fill_rr, fill_rr_border, stroke_top_rim, RectI};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{
    ACCENT_RING, ACCENT_SOFT_BG, ACCENT_SOFT_FG, BG_CARD, BG_INSET, BORDER_INSET, HAIRLINE,
    HOVER_ROW_BG, INK_MUTED, INK_PRIMARY, INK_SECONDARY, OK_FG, OK_SOFT_BG, RAD_CARD, RAD_CTRL,
};

use super::widgets::BtnTone;
use super::{HitCmd, ScrollTarget, StudioWindow};

impl StudioWindow {
    pub(super) fn resolve_pet_display_and_persona(
        &self,
        pet_id: &str,
    ) -> (String, String, i32) {
        if let Some(v) = self.catalog.as_ref().and_then(|c| c.by_id.get(pet_id)) {
            return (v.name.clone(), v.series.clone(), v.rarity);
        }
        let canon = self.affinity.canonical_key(pet_id);
        let fallback = if canon.is_empty() {
            pet_id.to_string()
        } else {
            canon
        };
        (fallback, String::new(), 0)
    }

    pub(super) fn draw_tab_companions(&mut self, _content: RectI) {
        let l = self.layouts().companions;
        let sc = self.dpi_scale;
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
            INK_SECONDARY,
        );

        let btn_y = l.action_row.y + sc.dp(24);
        let btn_h = sc.dp(30).max(28);
        let gap = sc.dp(10);
        let w_add = sc.dp(182);
        let w_clr = sc.dp(118);
        let w_gather = sc.dp(172);
        let b_add = RectI::new(l.action_row.x, btn_y, w_add, btn_h);
        let b_clr = RectI::new(b_add.x + w_add + gap, btn_y, w_clr, btn_h);
        let b_gather = RectI::new(b_clr.x + w_clr + gap, btn_y, w_gather, btn_h);
        self.draw_pill_btn(
            &b_add,
            self.tr("+ Thả Pet ngẫu nhiên", "+ Random Companion", "+ 随机添加副宠"),
            BtnTone::PrimaryCta,
            Some(IconKind::Paw),
        );
        self.draw_pill_btn(
            &b_clr,
            self.tr("Gỡ tất cả", "Clear All", "全部移除"),
            BtnTone::Secondary,
            None,
        );
        self.draw_pill_btn(
            &b_gather,
            self.tr("Triệu hồi gần Main", "Gather Near Main", "召集到主宠旁"),
            BtnTone::AccentOutline,
            Some(IconKind::Target),
        );
        self.zone(b_add, HitCmd::AddRandCompanion);
        self.zone(b_clr, HitCmd::ClearCompanions);
        self.zone(b_gather, HitCmd::GatherCompanions);

        for (i, slot) in l.slots.iter().take(l.slot_count).enumerate() {
            let slot_hov = slot.contains(self.hover_pt.0, self.hover_pt.1);
            self.with_pm(|pm| {
                fill_rr(
                    pm,
                    (slot.x as f32, slot.y as f32, slot.w as f32, slot.h as f32),
                    RAD_CARD,
                    BG_CARD,
                );
                stroke_top_rim(
                    pm,
                    (slot.x as f32, slot.y as f32, slot.w as f32, slot.h as f32),
                    RAD_CARD,
                    HAIRLINE,
                );
            });
            self.draw_text(
                self.font_mono,
                &format!("SLOT {}", i + 1),
                slot.x + sc.dp(10),
                slot.y + sc.dp(6),
                INK_MUTED,
            );

            if let Some(pid) = self.settings.companion_pets.get(i).cloned() {
                let variant_opt = self
                    .catalog
                    .as_ref()
                    .and_then(|c| c.by_id.get(&pid))
                    .cloned();
                let (nm, _, _) = self.resolve_pet_display_and_persona(&pid);

                let thumb_side = sc.dp(34).min((slot.h - sc.dp(48)).max(24));
                let thumb_r = RectI::new(slot.x + sc.dp(10), slot.y + sc.dp(23), thumb_side, thumb_side);
                self.with_pm(|pm| {
                    fill_rr_border(
                        pm,
                        (
                            thumb_r.x as f32,
                            thumb_r.y as f32,
                            thumb_r.w as f32,
                            thumb_r.h as f32,
                        ),
                        RAD_CTRL,
                        BG_INSET,
                        BORDER_INSET,
                    );
                });
                if let Some(ref v) = variant_opt {
                    if let Some(thumb) = self.load_catalog_thumb(v, thumb_side as usize) {
                        self.blit_rgba_clipped(
                            &thumb,
                            thumb_side as usize,
                            thumb_side as usize,
                            thumb_r.x,
                            thumb_r.y,
                            *slot,
                        );
                    }
                }

                let tx = thumb_r.x + thumb_side + sc.dp(8);
                let avail_w = (slot.x + slot.w - tx - sc.dp(10)).max(40);
                let tr = self.truncate(self.font_h2, &nm, avail_w);
                let (_, th) = self.measure(self.font_h2, &tr);
                let name_y = thumb_r.y + ((thumb_side - th) / 2).max(1);
                self.draw_text_clipped(self.font_h2, &tr, tx, name_y, INK_PRIMARY, *slot);

                let btn_gap = sc.dp(6);
                let slot_btn_h = sc.dp(22).max(22);
                let by = slot.y + slot.h - slot_btn_h - sc.dp(6);
                let inner_bw = slot.w - sc.dp(20);
                let swap_w = ((inner_bw - btn_gap) / 2).max(52);
                let rem_w = (inner_bw - btn_gap - swap_w).max(52);
                let swap_r = RectI::new(slot.x + sc.dp(10), by, swap_w, slot_btn_h);
                let rem_r = RectI::new(swap_r.x + swap_w + btn_gap, by, rem_w, slot_btn_h);
                self.draw_pill_btn(
                    &swap_r,
                    self.tr("Đổi", "Swap", "更换"),
                    BtnTone::Secondary,
                    Some(IconKind::Shuffle),
                );
                self.draw_pill_btn(
                    &rem_r,
                    self.tr("Gỡ", "Remove", "移除"),
                    BtnTone::Secondary,
                    Some(IconKind::Trash),
                );
                self.zone(swap_r, HitCmd::PickCompanionForSlot(i));
                self.zone(rem_r, HitCmd::RemoveCompanion(pid));
            } else {
                let prompt_r = RectI::new(
                    slot.x + sc.dp(10),
                    slot.y + sc.dp(23),
                    slot.w - sc.dp(20),
                    (slot.h - sc.dp(30)).max(32),
                );
                self.with_pm(|pm| {
                    fill_rr_border(
                        pm,
                        (
                            prompt_r.x as f32,
                            prompt_r.y as f32,
                            prompt_r.w as f32,
                            prompt_r.h as f32,
                        ),
                        RAD_CTRL,
                        BG_INSET,
                        if slot_hov { ACCENT_RING } else { BORDER_INSET },
                    );
                    draw_icon(
                        pm,
                        IconKind::Paw,
                        prompt_r.x as f32 + prompt_r.w as f32 * 0.5,
                        prompt_r.y as f32 + prompt_r.h as f32 * 0.36,
                        sc.dpf(14.0),
                        if slot_hov { ACCENT_SOFT_FG } else { INK_MUTED },
                    );
                });
                let prompt_lbl = match lang {
                    "en" => format!("Pick Pet for Slot {}", i + 1),
                    "zh" => format!("为槽位 {} 选择宠物", i + 1),
                    _ => format!("Chọn Pet cho Slot {}", i + 1),
                };
                let tr = self.truncate(self.font_small, &prompt_lbl, prompt_r.w - sc.dp(16));
                let (tw, _) = self.measure(self.font_small, &tr);
                self.draw_text_clipped(
                    self.font_small,
                    &tr,
                    prompt_r.x + ((prompt_r.w - tw) / 2).max(6),
                    prompt_r.y + (prompt_r.h * 58 / 100),
                    if slot_hov { INK_PRIMARY } else { INK_MUTED },
                    prompt_r,
                );
                self.zone(*slot, HitCmd::PickCompanionForSlot(i));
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

    pub(super) fn squad_chem_card_rect(&mut self) -> RectI {
        let sc = self.dpi_scale;
        let sw_total = self.layouts().companions.swarm_card;
        let chem_h = (sw_total.h - sc.dp(216)).clamp(sc.dp(116), sc.dp(176));
        RectI::new(sw_total.x, sw_total.y, sw_total.w, chem_h)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_chem_action_row(
        &mut self,
        row_r: RectI,
        list_clip: RectI,
        title_txt: &str,
        badge_txt: &str,
        btn_txt: &str,
        pill_colors: ([u8; 4], [u8; 4]),
        is_circle: bool,
        cmd: HitCmd,
    ) {
        let sc = self.dpi_scale;
        let vis_y = row_r.y.max(list_clip.y);
        let vis_bot = (row_r.y + row_r.h).min(list_clip.y + list_clip.h);
        if vis_bot - vis_y <= sc.dp(8) {
            return;
        }
        let vis_r = RectI::new(row_r.x, vis_y, row_r.w, vis_bot - vis_y);
        let hov = vis_r.contains(self.hover_pt.0, self.hover_pt.1);

        self.with_pm(|pm| {
            let r_f = (vis_r.x as f32, vis_r.y as f32, vis_r.w as f32, vis_r.h as f32);
            if is_circle {
                fill_rr_border(pm, r_f, RAD_CTRL, ACCENT_SOFT_BG, if hov { ACCENT_RING } else { HAIRLINE });
            } else {
                fill_rr(pm, r_f, RAD_CTRL, if hov { HOVER_ROW_BG } else { BG_INSET });
            }
        });

        let fully_visible = row_r.y >= list_clip.y && row_r.y + row_r.h <= list_clip.y + list_clip.h;
        let btn_w = sc.dp(84);
        let btn_h = sc.dp(22).max(20);
        let btn_r = RectI::new(
            row_r.x + row_r.w - btn_w - sc.dp(6),
            row_r.y + (row_r.h - btn_h) / 2,
            btn_w,
            btn_h,
        );
        if fully_visible {
            self.draw_pill_btn(&btn_r, btn_txt, BtnTone::AccentOutline, Some(IconKind::Target));
        }

        let (bw, bh) = self.measure(self.font_badge, badge_txt);
        let pill_w = (bw + sc.dp(12)).min((row_r.w / 3).max(88));
        let pill_h = (bh + sc.dp(4)).max(sc.dp(18));
        let pill_r = RectI::new(
            btn_r.x - pill_w - sc.dp(8),
            row_r.y + (row_r.h - pill_h) / 2,
            pill_w,
            pill_h,
        );
        if fully_visible {
            self.with_pm(|pm| {
                fill_rr(
                    pm,
                    (pill_r.x as f32, pill_r.y as f32, pill_r.w as f32, pill_r.h as f32),
                    RAD_CTRL,
                    pill_colors.0,
                );
            });
            let badge_tr = self.truncate(self.font_badge, badge_txt, pill_w - sc.dp(8));
            self.draw_text_clipped(
                self.font_badge,
                &badge_tr,
                pill_r.x + sc.dp(6),
                pill_r.y + ((pill_r.h - bh) / 2).max(1),
                pill_colors.1,
                list_clip,
            );
        }

        let title_x = row_r.x + sc.dp(10);
        let title_max_w = (pill_r.x - title_x - sc.dp(8)).max(72);
        let title_tr = self.truncate(self.font_small, title_txt, title_max_w);
        let (_, th) = self.measure(self.font_small, &title_tr);
        self.draw_text_clipped(
            self.font_small,
            &title_tr,
            title_x,
            row_r.y + ((row_r.h - th) / 2).max(1),
            if is_circle { ACCENT_SOFT_FG } else { INK_PRIMARY },
            list_clip,
        );

        self.zone(vis_r, cmd);
    }

    fn draw_squad_chemistry_card(&mut self, card: RectI, lang: &str) {
        let sc = self.dpi_scale;
        self.with_pm(|pm| {
            fill_rr(
                pm,
                (card.x as f32, card.y as f32, card.w as f32, card.h as f32),
                RAD_CARD,
                BG_CARD,
            );
            stroke_top_rim(
                pm,
                (card.x as f32, card.y as f32, card.w as f32, card.h as f32),
                RAD_CARD,
                HAIRLINE,
            );
        });

        let bonds = self
            .affinity
            .squad_chemistry(&self.settings.pet_id, &self.settings.companion_pets);
        let circles = self
            .affinity
            .squad_circles(&self.settings.pet_id, &self.settings.companion_pets);

        let hdr_txt = if bonds.is_empty() {
            self.tr(
                "Phản ứng hóa học đội hình (Squad Chemistry)",
                "Squad Chemistry Preview",
                "队伍化学反应预览",
            )
            .to_string()
        } else if circles.is_empty() {
            match lang {
                "en" => format!("Squad Chemistry · {} pair(s)", bonds.len()),
                "zh" => format!("队伍化学反应 · {} 组羁绊", bonds.len()),
                _ => format!("Phản ứng hóa học đội hình · {} cặp", bonds.len()),
            }
        } else {
            match lang {
                "en" => format!("Squad Chemistry · {} pair(s) · {} 3-Pet circle", bonds.len(), circles.len()),
                "zh" => format!("队伍化学反应 · {} 组羁绊 · {} 个三人圈", bonds.len(), circles.len()),
                _ => format!("Phản ứng hóa học đội hình · {} cặp · {} vòng 3 Pet", bonds.len(), circles.len()),
            }
        };
        let enc_w = sc.dp(152);
        let enc_h = sc.dp(26).max(26);
        let enc_r = RectI::new(
            card.x + card.w - enc_w - sc.dp(14),
            card.y + sc.dp(9),
            enc_w,
            enc_h,
        );
        let hdr_max_w = (enc_r.x - card.x - sc.dp(24)).max(120);
        let hdr_tr = self.truncate(self.font_h2, &hdr_txt, hdr_max_w);
        self.draw_text_clipped(
            self.font_h2,
            &hdr_tr,
            card.x + sc.dp(16),
            card.y + sc.dp(12),
            ACCENT_SOFT_FG,
            card,
        );

        self.draw_pill_btn(
            &enc_r,
            self.tr("Thử ngẫu nhiên", "Random Test", "随机测试"),
            BtnTone::Secondary,
            Some(IconKind::Shuffle),
        );
        self.zone(enc_r, HitCmd::PlayChemEncounter);

        if bonds.is_empty() {
            self.chem_max_scroll = 0;
            self.chem_scroll = 0;
            let empty_msg = self.tr(
                "Chưa có liên kết đặc biệt nào giữa Pet chính & Pet phụ. Thử ghép cặp kinh điển như Amiya + Kal'tsit hoặc Texas + Lappland!",
                "No special bonds active between Main & Companions yet. Try classic pairs like Amiya + Kal'tsit or Texas + Lappland!",
                "当前主宠与副宠之间暂无特殊羁绊。可尝试阿米娅 + 凯尔希或德克萨斯 + 拉普兰德！",
            );
            let tr = self.truncate(self.font_small, empty_msg, card.w - sc.dp(32));
            self.draw_text_clipped(
                self.font_small,
                &tr,
                card.x + sc.dp(16),
                card.y + sc.dp(48),
                INK_MUTED,
                card,
            );
            return;
        }

        let list_clip = RectI::new(
            card.x + sc.dp(12),
            card.y + sc.dp(40),
            card.w - sc.dp(24),
            (card.h - sc.dp(46)).max(28),
        );
        let row_h = sc.dp(26);
        let row_gap = sc.dp(4);
        let total_items = circles.len() + bonds.len();
        let total_h = (total_items as i32) * (row_h + row_gap) - row_gap;
        self.chem_max_scroll = (total_h - list_clip.h).max(0);
        self.chem_scroll = self.chem_scroll.clamp(0, self.chem_max_scroll);
        let row_w = if self.chem_max_scroll > 0 {
            list_clip.w - sc.dp(14)
        } else {
            list_clip.w
        };

        let mut ry = list_clip.y - self.chem_scroll;
        let circle_btn = self.tr("Thử 3 Pet", "Test Trio", "测三人");
        let pair_btn = self.tr("Thử cặp", "Test Pair", "测这组");

        for circle in &circles {
            let (n0, _, _) = self.resolve_pet_display_and_persona(&circle.ids[0]);
            let (n1, _, _) = self.resolve_pet_display_and_persona(&circle.ids[1]);
            let (n2, _, _) = self.resolve_pet_display_and_persona(&circle.ids[2]);
            let title = match lang {
                "en" => format!("3-Pet Circle: {n0} · {n1} · {n2}"),
                "zh" => format!("三人互动圈：{n0} · {n1} · {n2}"),
                _ => format!("Vòng 3 Pet: {n0} · {n1} · {n2}"),
            };
            let badge = match lang {
                "en" => format!("Trio ({} bonds)", circle.bond_count),
                "zh" => format!("三人圈（{} 羁绊）", circle.bond_count),
                _ => format!("Tam giác {} mqh", circle.bond_count),
            };
            self.draw_chem_action_row(
                RectI::new(list_clip.x, ry, row_w, row_h),
                list_clip,
                &title,
                &badge,
                circle_btn,
                (ACCENT_SOFT_BG, ACCENT_SOFT_FG),
                true,
                HitCmd::PlayChemCircle(circle.ids.clone()),
            );
            ry += row_h + row_gap;
        }

        for bond in &bonds {
            let (left_name, _, _) = self.resolve_pet_display_and_persona(&bond.left_id);
            let (right_name, _, _) = self.resolve_pet_display_and_persona(&bond.right_id);
            let pair_txt = format!("{left_name} ⚡ {right_name}");
            let badge_txt = bond_badge_label(&bond.category, &bond.tone, lang);
            let pill_colors = if bond.is_main_link {
                (ACCENT_SOFT_BG, ACCENT_SOFT_FG)
            } else {
                (OK_SOFT_BG, OK_FG)
            };
            self.draw_chem_action_row(
                RectI::new(list_clip.x, ry, row_w, row_h),
                list_clip,
                &pair_txt,
                &badge_txt,
                pair_btn,
                pill_colors,
                false,
                HitCmd::PlayChemPair(bond.left_id.clone(), bond.right_id.clone()),
            );
            ry += row_h + row_gap;
        }

        self.draw_scrollbar(
            ScrollTarget::SquadChem,
            list_clip,
            self.chem_scroll,
            self.chem_max_scroll,
            list_clip.h,
        );
    }

    fn draw_swarm_options_card(&mut self, sw: RectI) {
        let sc = self.dpi_scale;
        self.with_pm(|pm| {
            fill_rr(
                pm,
                (sw.x as f32, sw.y as f32, sw.w as f32, sw.h as f32),
                RAD_CARD,
                BG_CARD,
            );
            stroke_top_rim(
                pm,
                (sw.x as f32, sw.y as f32, sw.w as f32, sw.h as f32),
                RAD_CARD,
                HAIRLINE,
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
            INK_PRIMARY,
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
            INK_SECONDARY,
            sw,
        );

        let top_btn_h = sc.dp(28).max(28);
        let sw_w = sc.dp(98);
        let shuf_w = sc.dp(142);
        let sw_r = RectI::new(sw.x + sw.w - sw_w - sc.dp(14), sw.y + sc.dp(12), sw_w, top_btn_h);
        let shuf_r = RectI::new(sw_r.x - shuf_w - sc.dp(8), sw.y + sc.dp(12), shuf_w, top_btn_h);
        self.draw_pill_btn(
            &shuf_r,
            self.tr("Đổi Skin Swarm", "Shuffle Skins", "随机更换皮肤"),
            BtnTone::AccentOutline,
            Some(IconKind::Shuffle),
        );
        self.zone(shuf_r, HitCmd::ShuffleSwarmModels);

        let sw_lbl = if self.settings.swarm_companions {
            self.tr("Swarm: BẬT", "Swarm: ON", "Swarm: 开启")
        } else {
            self.tr("Swarm: TẮT", "Swarm: OFF", "Swarm: 关闭")
        };
        self.draw_pill_btn(
            &sw_r,
            sw_lbl,
            if self.settings.swarm_companions {
                BtnTone::SoftActive
            } else {
                BtnTone::Secondary
            },
            None,
        );
        self.zone(sw_r, HitCmd::ToggleSwarmCompanions);

        let max_n = self.settings.swarm_max_companions;
        self.draw_settings_seg_compact(
            RectI::new(sw.x + 4, sw.y + sc.dp(48), sw.w - 8, sc.dp(24)),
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
            RectI::new(sw.x + 4, sw.y + sc.dp(74), sw.w - 8, sc.dp(24)),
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
                self.tr(
                    "Đứng yên khi worker đang chạy (khóa đi lại)",
                    "Stand still while worker is running (lock roam)",
                    "Worker 运行时保持站立（锁定走动）",
                ),
                self.settings.swarm_stand_still_when_working,
                "swarmStandStillWhenWorking",
            ),
            (
                self.tr(
                    "Lặp động tác làm việc (work/interact) khi đang chạy",
                    "Loop work/interact animation while running",
                    "运行时循环播放工作/互动动作",
                ),
                self.settings.swarm_lock_interact_when_working,
                "swarmLockInteractWhenWorking",
            ),
            (
                self.tr(
                    "Đổi động tác theo phase worker (coding / thinking)",
                    "Sync animation with worker phase (coding / thinking)",
                    "按 Worker 阶段同步动作（编码 / 思考）",
                ),
                self.settings.swarm_sync_main_phase,
                "swarmSyncMainPhase",
            ),
            (
                self.tr(
                    "Hiện thẻ tên & chấm trạng thái trên pet Swarm",
                    "Show name badge & status dot on Swarm pets",
                    "显示 Swarm 宠物名称与状态圆点",
                ),
                self.settings.swarm_show_badges,
                "swarmShowBadges",
            ),
        ];
        let mut ty = sw.y + sc.dp(100);
        let row_h = sc.dp(22);
        for (lbl, val, key) in toggles {
            self.draw_toggle_row(
                RectI::new(sw.x + 4, ty, sw.w - 8, row_h),
                sw,
                lbl,
                val,
                HitCmd::ToggleSetting(key),
            );
            ty += row_h;
        }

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
                    INK_MUTED,
                    sw,
                );
            } else {
                let joined = workers
                    .iter()
                    .map(|(_, lbl, st)| format!("{lbl} ({st})"))
                    .collect::<Vec<_>>()
                    .join(" · ");
                let line = format!("• {joined}");
                let tr = self.truncate(self.font_small, &line, sw.w - sc.dp(32));
                self.draw_text_clipped(
                    self.font_small,
                    &tr,
                    sw.x + sc.dp(16),
                    summary_y,
                    INK_SECONDARY,
                    sw,
                );
            }
        }
    }
}
