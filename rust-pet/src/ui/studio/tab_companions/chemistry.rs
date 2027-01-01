use crate::core::affinity::{bond_badge_label, dynamic_bonds_rev, BondTier, DynamicBondStore};

fn bond_tier_label(tier: BondTier, lang: &str) -> &'static str {
    match (tier, lang) {
        (BondTier::Acquaintance, "en") => "Acquaintance",
        (BondTier::Acquaintance, "zh") => "初识",
        (BondTier::Acquaintance, _) => "Quen biết",
        (BondTier::Comrades, "en") => "Comrades",
        (BondTier::Comrades, "zh") => "战友",
        (BondTier::Comrades, _) => "Đồng đội",
        (BondTier::Trusted, "en") => "Trusted",
        (BondTier::Trusted, "zh") => "信赖",
        (BondTier::Trusted, _) => "Tin cậy",
        (BondTier::Inseparable, "en") => "Inseparable",
        (BondTier::Inseparable, "zh") => "密不可分",
        (BondTier::Inseparable, _) => "Gắn bó",
    }
}
use crate::platform::gfx::{
    draw_divider_1px, fill_rr, fill_rr_border, RectI,
};
use crate::ui::icons::IconKind;
use crate::ui::theme::{RAD_CARD, RAD_CTRL};

use super::super::widgets::BtnTone;
use super::super::{HitCmd, ScrollTarget, StudioWindow};

impl StudioWindow {

    #[allow(clippy::too_many_arguments)]
    pub(in crate::ui::studio) fn draw_chem_action_row(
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
        let p = self.palette();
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
                fill_rr_border(pm, r_f, sc.dpf(RAD_CTRL), p.accent_soft_bg, if hov { p.accent_ring } else { p.border_subtle });
            } else {
                if hov {
                    fill_rr(pm, r_f, sc.dpf(RAD_CTRL), p.hover_row_bg);
                }
                draw_divider_1px(pm, (vis_r.x as f32, (vis_r.y + vis_r.h) as f32), ((vis_r.x + vis_r.w) as f32, (vis_r.y + vis_r.h) as f32), p.border_subtle);
            }
        });

        let fully_visible = row_r.y >= list_clip.y && row_r.y + row_r.h <= list_clip.y + list_clip.h;
        let btn_w = sc.dp(86);
        let btn_h = sc.dp(28).max(28);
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
        let pill_w = (bw + sc.dp(12)).min((row_r.w * 45 / 100).max(110));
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
                    sc.dpf(RAD_CTRL),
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
            if is_circle { p.accent_soft_fg } else { p.ink_primary },
            list_clip,
        );

        self.zone(vis_r, cmd);
    }

    pub(in crate::ui::studio) fn draw_squad_chemistry_card(&mut self, card: RectI, lang: &str) {
        let sc = self.dpi_scale;
        let p = self.palette();
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (card.x as f32, card.y as f32, card.w as f32, card.h as f32),
                sc.dpf(RAD_CARD),
                p.bg_mantle,
                p.border_subtle,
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
            p.ink_primary,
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
            let max_w = (card.w - sc.dp(32)).min(sc.dp(620)).max(120);
            let mut lines = Vec::new();
            let mut cur = String::new();
            for w in empty_msg.split_whitespace() {
                let cand = if cur.is_empty() { w.to_string() } else { format!("{cur} {w}") };
                if self.measure(self.font_small, &cand).0 <= max_w {
                    cur = cand;
                } else {
                    if !cur.is_empty() {
                        lines.push(cur);
                        if lines.len() >= 2 { cur = String::new(); break; }
                    }
                    cur = w.to_string();
                }
            }
            if !cur.is_empty() && lines.len() < 2 { lines.push(cur); }
            for (li, ltxt) in lines.iter().enumerate() {
                self.draw_text_clipped(
                    self.font_small,
                    ltxt,
                    card.x + sc.dp(16),
                    card.y + sc.dp(46) + li as i32 * sc.dp(18),
                    p.ink_muted,
                    card,
                );
            }
            return;
        }

        let list_clip = RectI::new(
            card.x + sc.dp(12),
            card.y + sc.dp(40),
            card.w - sc.dp(24),
            (card.h - sc.dp(46)).max(28),
        );
        let row_h = sc.dp(42);
        let row_gap = sc.dp(4);
        let rt_dir = self.assistant.rt_dir();
        let bonds_key = super::super::widgets::view_model::ViewCacheKey::new(dynamic_bonds_rev(), 0);
        let dynamic_bonds = self
            .overlay
            .bonds_vm
            .get_or_rebuild(bonds_key, |dst| *dst = DynamicBondStore::load(&rt_dir))
            .clone();

        // Compute up to 3 synergy suggestions (3-Pet Circle first, then 2-Pet Pair)
        let mut suggestions: Vec<(String, String, u8)> = Vec::new();
        if let Some(cat) = self.catalog.as_ref() {
            let main_id = &self.settings.pet_id;
            let comps = &self.settings.companion_pets;
            for grp in cat.operator_groups.iter().chain(cat.boss_groups.iter()) {
                let Some(v) = grp.variants.first() else { continue; };
                if &v.id == main_id || comps.iter().any(|c| c == &v.id) { continue; }
                let mut probe = comps.clone();
                probe.push(v.id.clone());
                let tier = if self.affinity.squad_circles(main_id, &probe).len() > circles.len() {
                    2
                } else if self.affinity.squad_chemistry(main_id, &probe).len() > bonds.len() {
                    1
                } else {
                    0
                };
                if tier > 0 {
                    suggestions.push((v.id.clone(), v.name.clone(), tier));
                }
            }
            suggestions.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
            suggestions.truncate(3);
        }
        let total_items = circles.len() + bonds.len() + suggestions.len();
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
                (p.accent_soft_bg, p.accent_soft_fg),
                true,
                HitCmd::PlayChemCircle(circle.ids.clone()),
            );
            ry += row_h + row_gap;
        }

        for bond in &bonds {
            let (left_name, _, _) = self.resolve_pet_display_and_persona(&bond.left_id);
            let (right_name, _, _) = self.resolve_pet_display_and_persona(&bond.right_id);
            let pair_txt = format!("{left_name} ⚡ {right_name}");
            let base_badge = bond_badge_label(&bond.category, &bond.tone, lang);
            let dyn_score = dynamic_bonds.score(&bond.left_id, &bond.right_id);
            let (_, next_thr, ratio) = BondTier::progress(dyn_score);
            let dyn_tier = bond_tier_label(dynamic_bonds.tier(&bond.left_id, &bond.right_id), lang);
            let badge_txt = format!("{base_badge} · {dyn_tier} ({dyn_score}/{next_thr})");
            let pill_colors = if bond.is_main_link {
                (p.accent_soft_bg, p.accent_soft_fg)
            } else {
                (p.ok_soft_bg, p.status_ok)
            };
            let rr = RectI::new(list_clip.x, ry, row_w, row_h);
            self.draw_chem_action_row(
                rr,
                list_clip,
                &pair_txt,
                &badge_txt,
                pair_btn,
                pill_colors,
                false,
                HitCmd::PlayChemPair(bond.left_id.clone(), bond.right_id.clone()),
            );
            // Line 2: 4dp BondTier progress bar
            let bar_y = rr.y + rr.h - sc.dp(7);
            if bar_y >= list_clip.y && bar_y + sc.dp(4) <= list_clip.y + list_clip.h {
                let bar_w = (rr.w - sc.dp(110)).max(sc.dp(60));
                let fill_w = ((bar_w as f32) * ratio.clamp(0.0, 1.0)).round() as i32;
                self.with_pm(|pm| {
                    fill_rr(pm, ((rr.x + sc.dp(10)) as f32, bar_y as f32, bar_w as f32, sc.dpf(4.0)), sc.dpf(2.0), p.bg_surface0);
                    if fill_w > 0 {
                        fill_rr(pm, ((rr.x + sc.dp(10)) as f32, bar_y as f32, fill_w as f32, sc.dpf(4.0)), sc.dpf(2.0), p.accent);
                    }
                });
            }
            ry += row_h + row_gap;
        }

        let add_btn = self.tr("+ Thêm", "+ Add", "+ 添加");
        for (sid, sname, stier) in &suggestions {
            let title = format!("{} {sname}", self.tr("Gợi ý:", "Suggest:", "推荐:"));
            let badge = if *stier >= 2 {
                self.tr("Mở Vòng 3 Pet", "Unlocks 3-Pet Trio", "解锁三人圈")
            } else {
                self.tr("Mở Cặp 2 Pet", "Unlocks 2-Pet Pair", "解锁双人羁绊")
            };
            self.draw_chem_action_row(
                RectI::new(list_clip.x, ry, row_w, row_h),
                list_clip,
                &title,
                badge,
                add_btn,
                (p.bg_surface0, p.ink_secondary),
                false,
                HitCmd::Squad(super::SquadCmd::AddSynergyPet(sid.clone())),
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

}
