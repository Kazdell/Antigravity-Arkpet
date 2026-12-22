use super::*;
use crate::ui::theme::DpiScale;

impl StudioWindow {
    pub(in crate::ui::studio) fn preview_box_rect(insp: RectI, sc: DpiScale) -> (RectI, i32) {
        let preview_box_h = ((insp.w - sc.dp(24)).min((insp.h as f32 * 0.38) as i32)).clamp(sc.dp(160), sc.dp(300));
        (RectI::new(insp.x + sc.dp(12), insp.y + sc.dp(12), insp.w - sc.dp(24), preview_box_h), preview_box_h)
    }

    pub(in crate::ui::studio) fn draw_preview_box_only(&mut self, insp: RectI) -> RectI {
        let sc = self.dpi_scale;
        let (box_r, preview_box_h) = Self::preview_box_rect(insp, sc);
        self.with_pm(|pm| {
            let rc = sc.dpf(RAD_CARD);
            fill_rr(pm, (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32), rc, BG_INSPECTOR);
            fill_ambient_glow(
                pm,
                (insp.x as f32 + insp.w as f32 * 0.5, insp.y as f32 + preview_box_h as f32 * 0.52),
                (preview_box_h as f32 * 0.95).max(sc.dpf(175.0)),
                (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32),
                rc,
                ACCENT_RGB,
                22,
            );
            fill_rr(pm, (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32), rc, BG_INSET);
            fill_dot_matrix(pm, (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32), sc.dpf(14.0), 1.0, PRTS_DOT_MATRIX);
            stroke_prts_brackets(pm, (box_r.x as f32 + sc.dpf(3.0), box_r.y as f32 + sc.dpf(3.0), box_r.w as f32 - sc.dpf(6.0), box_r.h as f32 - sc.dpf(6.0)), sc.dpf(12.0), 1.5, PRTS_CYAN_RING);
        });
        self.render_inspector_preview_content(insp, preview_box_h, false);
        box_r
    }

    pub(in crate::ui::studio) fn draw_catalog_inspector(&mut self, insp: RectI) {
        let sc = self.dpi_scale;
        let (box_r, preview_box_h) = Self::preview_box_rect(insp, sc);
        self.with_pm(|pm| {
            draw_prts_panel(
                pm,
                (insp.x as f32, insp.y as f32, insp.w as f32, insp.h as f32),
                sc.dpf(RAD_CARD),
                sc,
                BG_SURFACE,
                BORDER_SUBTLE,
                ACCENT_PRTS,
            );
            fill_ambient_glow(
                pm,
                (insp.x as f32 + insp.w as f32 * 0.5, insp.y as f32 + preview_box_h as f32 * 0.52),
                (preview_box_h as f32 * 0.95).max(sc.dpf(175.0)),
                (insp.x as f32 + 1.0, insp.y as f32 + 1.0, insp.w as f32 - 2.0, preview_box_h as f32 + sc.dpf(22.0)),
                sc.dpf(RAD_CARD),
                ACCENT_RGB,
                16,
            );
            fill_rr_border(
                pm,
                (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32),
                sc.dpf(RAD_CTRL),
                BG_INSET,
                BORDER_SUBTLE,
            );
            fill_dot_matrix(pm, (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32), sc.dpf(14.0), 1.0, PRTS_DOT_MATRIX);
            stroke_prts_brackets(pm, (box_r.x as f32 + sc.dpf(3.0), box_r.y as f32 + sc.dpf(3.0), box_r.w as f32 - sc.dpf(6.0), box_r.h as f32 - sc.dpf(6.0)), sc.dpf(12.0), 1.5, PRTS_CYAN_RING);
        });

        let title_y = self.draw_inspector_preview(insp, preview_box_h);
        if self.filtered_groups.get(self.selected_group_idx).is_some() {
            self.draw_inspector_variants(insp, title_y);
        }
    }

    pub(in crate::ui::studio) fn step_preview_frame(&mut self, active_clip: &str, pw: usize, ph: usize) -> bool {
        let Some(p) = &mut self.preview_player else {
            return false;
        };
        if !p.has_clip(active_clip) {
            return false;
        }
        let now = Instant::now();
        let dt = (now - self.last_preview_t).as_secs_f32().clamp(0.005, 0.05);
        self.last_preview_t = now;
        let use_cap = if active_clip == "idle" { 1.05 } else { 1.16 };
        if !self.preview_zoom {
            p.step_and_render_rgba_capped(active_clip, dt, self.preview_flip, true, 0, true, pw, ph, use_cap, &mut self.preview_rgba);
            return true;
        }
        let r_w = (pw * 3) / 2;
        let r_h = (ph * 3) / 2;
        let mut big = std::mem::take(&mut self.preview_zoom_buf);
        p.step_and_render_rgba_capped(active_clip, dt, self.preview_flip, true, 0, true, r_w, r_h, use_cap, &mut big);
        let ox = (r_w - pw) / 2;
        let oy = (r_h - ph) / 2;
        let need = pw * ph * 4;
        if self.preview_rgba.len() != need {
            self.preview_rgba.resize(need, 0);
        }
        for row in 0..ph {
            let src_off = ((oy + row) * r_w + ox) * 4;
            let dst_off = row * pw * 4;
            self.preview_rgba[dst_off..dst_off + pw * 4]
                .copy_from_slice(&big[src_off..src_off + pw * 4]);
        }
        self.preview_zoom_buf = big;
        true
    }

    pub(in crate::ui::studio) fn draw_preview_wip_notice(&mut self, insp: RectI, preview_box_h: i32, active_clip: &str) {
        let clip_name = match active_clip {
            "grab" => "Grab",
            "fall" => "Fall",
            _ => active_clip,
        };
        let sc = self.dpi_scale;
        let badge = self.tr("ĐANG PHÁT TRIỂN", "IN DEVELOPMENT", "开发中");
        let (bw, bh) = self.measure(self.font_badge, badge);
        let pill_w = bw + sc.dp(22);
        let pill_h = sc.dp(22);
        let pill_x = insp.x + (insp.w - pill_w) / 2;
        let mid_y = insp.y + sc.dp(12) + preview_box_h / 2;
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (pill_x as f32, (mid_y - sc.dp(34)) as f32, pill_w as f32, pill_h as f32),
                sc.dpf(RAD_CTRL),
                BG_CARD,
                WARN_FG,
            );
        });
        self.draw_text(self.font_badge, badge, pill_x + sc.dp(11), mid_y - sc.dp(34) + (pill_h - bh) / 2, WARN_FG);
        let title = match self.lang_code() {
            "en" => format!("{clip_name} animation in development"),
            "zh" => format!("{clip_name} 动作开发中"),
            _ => format!("Động tác {clip_name} đang phát triển"),
        };
        let (tw, _) = self.measure(self.font_h2, &title);
        self.draw_text(self.font_h2, &title, insp.x + (insp.w - tw) / 2, mid_y - sc.dp(2), INK_PRIMARY);
        let sub_raw = self.tr(
            "Trang phục này chưa có dữ liệu động tác.",
            "No motion data for this outfit yet.",
            "该皮肤暂无此动作数据。",
        );
        let sub = self.truncate(self.font_small, sub_raw, insp.w - sc.dp(40));
        let (sw, _) = self.measure(self.font_small, &sub);
        self.draw_text(self.font_small, &sub, insp.x + (insp.w - sw) / 2, mid_y + sc.dp(22), INK_MUTED);
    }

    pub(in crate::ui::studio) fn render_inspector_preview_content(&mut self, insp: RectI, preview_box_h: i32, register_zones: bool) {
        let sc = self.dpi_scale;
        let active_clip = self.preview_clip;
        let box_r = RectI::new(insp.x + sc.dp(12), insp.y + sc.dp(12), insp.w - sc.dp(24), preview_box_h);
        let side = (preview_box_h - sc.dp(16)).max(sc.dp(140)) as usize;
        let max_pw = (box_r.w - sc.dp(8)).max(side as i32) as usize;
        let pw = self.preview_player.as_mut().map_or(side, |p| {
            let asp = if self.preview_zoom { p.ideal_aspect() } else { p.clip_aspect(active_clip) };
            ((side as f32) * asp)
                .round()
                .clamp(side as f32, max_pw as f32) as usize
        });
        let clip_ready = self.preview_player.as_ref().is_some_and(|p| p.has_clip(active_clip));
        if self.step_preview_frame(active_clip, pw, side) {
            let tmp_rgba = std::mem::take(&mut self.preview_rgba);
            let px = box_r.x + (box_r.w - pw as i32) / 2;
            let py = box_r.y + (box_r.h - side as i32) / 2;
            self.blit_rgba_clipped(&tmp_rgba, pw, side, px, py, box_r);
            self.preview_rgba = tmp_rgba;

            let flip_lbl = self.tr("Đảo", "Flip", "翻转");
            let zoom_lbl = if self.preview_zoom { "1.5x" } else { "1x" };
            let zoom_w = (self.measure(self.font_badge, zoom_lbl).0 + sc.dp(16)).max(sc.dp(38));
            let flip_w = (self.measure(self.font_badge, flip_lbl).0 + sc.dp(16)).max(sc.dp(44));
            let btn_h = sc.dp(22);
            let b_zoom = RectI::new(box_r.x + box_r.w - zoom_w - sc.dp(8), box_r.y + sc.dp(7), zoom_w, btn_h);
            let b_flip = RectI::new(b_zoom.x - flip_w - sc.dp(5), box_r.y + sc.dp(7), flip_w, btn_h);
            if let Some(g) = self.filtered_groups.get(self.selected_group_idx).cloned() {
                let tag = if is_boss_series(&g.series) {
                    "BOSS // ARCHIVE".to_string()
                } else {
                    format!("OP-{}★ // ARCHIVE", g.rarity)
                };
                let tcol = rarity_accent_color(&g.series, g.rarity);
                let tag_clip = RectI::new(box_r.x + sc.dp(8), box_r.y + sc.dp(6), (b_flip.x - box_r.x - sc.dp(14)).max(40), sc.dp(24));
                self.draw_text_clipped(self.font_badge, &tag, box_r.x + sc.dp(10), box_r.y + sc.dp(10), tcol, tag_clip);
            }
            let flip_tone = if self.preview_flip { BtnTone::SoftActive } else { BtnTone::Secondary };
            let zoom_tone = if self.preview_zoom { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn(&b_flip, flip_lbl, flip_tone, None);
            self.draw_pill_btn(&b_zoom, zoom_lbl, zoom_tone, None);
            if register_zones {
                self.zone(b_flip, HitCmd::TogglePreviewFlip);
                self.zone(b_zoom, HitCmd::TogglePreviewZoom);
            }
        } else if self.preview_player.is_some() && !clip_ready {
            self.draw_preview_wip_notice(insp, preview_box_h, active_clip);
        } else {
            let lbl = self.tr("Chưa tải cache xem trước", "Preview cache not loaded", "未加载预览缓存");
            let (lw, _) = self.measure(self.font_small, lbl);
            self.draw_text(self.font_small, lbl, insp.x + (insp.w - lw) / 2, insp.y + preview_box_h / 2, INK_MUTED);
        }
        if !self.inspector_particles.is_empty() {
            draw_reaction_particles(
                &mut self.canvas,
                (self.win_w as usize, self.win_h as usize),
                &self.inspector_particles,
            );
        }
        if let Some((msg, until)) = self.inspector_reaction_msg.clone() {
            if Instant::now() < until {
                let b_w = (insp.w - sc.dp(36)).min(self.measure(self.font_small, &msg).0 + sc.dp(22));
                let bx = insp.x + (insp.w - b_w) / 2;
                let by = insp.y + sc.dp(44);
                let br = RectI::new(bx, by, b_w, sc.dp(26));
                self.with_pm(|pm| {
                    fill_rr_shadow(pm, (br.x as f32, br.y as f32, br.w as f32, br.h as f32), sc.dpf(RAD_CTRL), 85);
                    fill_rr_border(pm, (br.x as f32, br.y as f32, br.w as f32, br.h as f32), sc.dpf(RAD_CTRL), BG_CARD, ACCENT_RING);
                });
                let m_tr = self.truncate(self.font_small, &msg, b_w - sc.dp(16));
                self.draw_text_clipped(self.font_small, &m_tr, br.x + sc.dp(8), br.y + sc.dp(5), INK_PRIMARY, br);
            }
        }
    }

    pub(in crate::ui::studio) fn draw_inspector_preview(&mut self, insp: RectI, preview_box_h: i32) -> i32 {
        let sc = self.dpi_scale;
        self.render_inspector_preview_content(insp, preview_box_h, true);
        let row1 = [("interact", "Interact"), ("move", "Move"), ("idle", "Relax"), ("sit", "Sit")];
        let row2 = [("sleep", "Sleep"), ("special", "Special"), ("grab", "Grab"), ("fall", "Fall")];
        let seg_y = insp.y + sc.dp(12) + preview_box_h + sc.dp(8);
        let row_h = sc.dp(25);
        let seg_h = row_h * 2 + sc.dp(9);
        let seg_w = insp.w - sc.dp(24);
        self.with_pm(|pm| fill_rr_border(pm, ((insp.x + sc.dp(12)) as f32, seg_y as f32, seg_w as f32, seg_h as f32), sc.dpf(RAD_CTRL), BG_INSET, BORDER_SUBTLE));
        self.draw_preview_clip_row(&row1, insp.x + sc.dp(15), seg_y + sc.dp(3), insp.w - sc.dp(30), row_h, false);
        self.draw_preview_clip_row(&row2, insp.x + sc.dp(15), seg_y + sc.dp(5) + row_h, insp.w - sc.dp(30), row_h, true);
        seg_y + seg_h + sc.dp(10)
    }

    pub(in crate::ui::studio) fn clip_row_label(&self, cl: &str, max_w: i32, show_wip_suffix: bool, clip_ready: bool) -> String {
        if !show_wip_suffix || clip_ready {
            return cl.to_string();
        }
        let full = match self.lang_code() {
            "en" => format!("{cl} · In Dev"),
            "zh" => format!("{cl} · 开发中"),
            _ => format!("{cl} · Đang phát triển"),
        };
        if self.measure(self.font_badge, &full).0 <= max_w {
            return full;
        }
        let short = match self.lang_code() {
            "en" => format!("{cl} (WIP)"),
            "zh" => format!("{cl} (开发中)"),
            _ => format!("{cl} (Đang PT)"),
        };
        if self.measure(self.font_badge, &short).0 <= max_w {
            short
        } else {
            cl.to_string()
        }
    }

    pub(in crate::ui::studio) fn draw_preview_clip_row(
        &mut self,
        clips: &[(&'static str, &'static str)],
        x0: i32,
        y: i32,
        avail_w: i32,
        h: i32,
        show_wip_suffix: bool,
    ) {
        let sc = self.dpi_scale;
        let count = clips.len().max(1) as i32;
        let pw = avail_w / count;
        let has_player = self.preview_player.is_some();
        for (i, (ck, cl)) in clips.iter().enumerate() {
            let pr = RectI::new(x0 + i as i32 * pw, y, pw - sc.dp(2), h);
            let active = self.preview_clip == *ck;
            let hov = pr.contains(self.hover_pt.0, self.hover_pt.1);
            let clip_ready = !has_player || self.preview_player.as_ref().is_some_and(|p| p.has_clip(ck));
            if active || hov {
                let bg = match (active, clip_ready) {
                    (true, true) => ACCENT_SOFT_BG,
                    (true, false) => BG_CARD_SEL,
                    (false, _) => BG_BTN_HOV,
                };
                self.with_pm(|pm| fill_rr(pm, (pr.x as f32, pr.y as f32, pr.w as f32, pr.h as f32), sc.dpf(RAD_CTRL), bg));
            }
            let lbl = self.clip_row_label(cl, pr.w - 8, show_wip_suffix, clip_ready);
            let fg = match (active, clip_ready) {
                (true, true) => ACCENT_SOFT_FG,
                (true, false) => WARN_FG,
                (false, true) => INK_SECONDARY,
                (false, false) => INK_MUTED,
            };
            let (tw, th) = self.measure(self.font_badge, &lbl);
            self.draw_text(self.font_badge, &lbl, pr.x + (pr.w - tw) / 2, pr.y + (pr.h - th) / 2, fg);
            self.zone(pr, HitCmd::PreviewClip(ck));
        }
    }

    pub(in crate::ui::studio) fn draw_variant_row(
        &mut self,
        vr: RectI,
        list_clip: RectI,
        id: &str,
        skin_label: &str,
        is_baked: bool,
    ) {
        let sel = id == self.selected_variant_id;
        let hov = vr.contains(self.hover_pt.0, self.hover_pt.1);
        let draw_y = vr.y.max(list_clip.y);
        let draw_h = (vr.y + vr.h).min(list_clip.y + list_clip.h) - draw_y;
        if draw_h <= 4 {
            return;
        }
        let sc = self.dpi_scale;
        self.with_pm(|pm| {
            let bg = if sel { ACCENT_SOFT_BG } else if hov { BG_CARD_HOV } else { BG_CARD };
            fill_rr(pm, (vr.x as f32, draw_y as f32, vr.w as f32, draw_h as f32), sc.dpf(RAD_CTRL), bg);
            if sel && vr.y >= list_clip.y && vr.y + vr.h <= list_clip.y + list_clip.h {
                stroke_rr(pm, (vr.x as f32 + 0.5, vr.y as f32 + 0.5, vr.w as f32 - 1.0, vr.h as f32 - 1.0), sc.dpf(RAD_CTRL), 1.0, ACCENT_PRTS);
            }
        });
        let badge_txt = if is_baked {
            self.tr("Sẵn sàng", "Ready", "就绪")
        } else {
            self.tr("Chưa tải", "Not baked", "未加载")
        };
        let sc = self.dpi_scale;
        let (bw, bh) = self.measure(self.font_badge, badge_txt);
        let lbl = self.truncate(self.font_small, skin_label, vr.w - bw - sc.dp(34));
        let (_, lh) = self.measure(self.font_small, &lbl);
        self.draw_text_clipped(self.font_small, &lbl, vr.x + sc.dp(12), vr.y + (vr.h - lh) / 2, if sel { INK_PRIMARY } else { INK_SECONDARY }, list_clip);
        self.draw_text_clipped(self.font_badge, badge_txt, vr.x + vr.w - bw - sc.dp(10), vr.y + (vr.h - bh) / 2, if is_baked { OK_FG } else { INK_MUTED }, list_clip);
        self.zone(RectI::new(vr.x, draw_y, vr.w, draw_h), HitCmd::SelectVariant(id.to_string()));
    }

    pub(in crate::ui::studio) fn draw_inspector_variants(&mut self, insp: RectI, title_y: i32) {
        let Some(g) = self.filtered_groups.get(self.selected_group_idx).cloned() else {
            return;
        };
        let sc = self.dpi_scale;
        let nm = self.truncate(self.font_h1, &g.name, insp.w - sc.dp(28));
        self.draw_text(self.font_h1, &nm, insp.x + sc.dp(14), title_y, INK_PRIMARY);
        let unit = self.tr("trang phục", "outfits", "套皮肤");
        let star_str = format_rarity_badge(&g.series, g.rarity);
        let sub = format!("{star_str} · {} · {} {unit}", g.series, g.variants.len());
        self.draw_text(self.font_small, &sub, insp.x + sc.dp(14), title_y + sc.dp(25), INK_SECONDARY);

        let react_lbl = self.tr("Thử biểu cảm", "Test Reaction", "测试表情");
        let react_w = self.measure(self.font_badge, react_lbl).0 + sc.dp(20);
        let react_r = RectI::new(insp.x + sc.dp(14), title_y + sc.dp(48), react_w, sc.dp(24));
        self.draw_pill_btn(&react_r, react_lbl, BtnTone::Secondary, None);
        self.zone(react_r, HitCmd::TestInspectorReaction);

        self.draw_text(self.font_badge, self.tr("TRANG PHỤC / DẠNG", "OUTFITS / FORMS", "皮肤 / 形态"), insp.x + sc.dp(14), title_y + sc.dp(79), INK_MUTED);

        let list_y0 = title_y + sc.dp(99);
        let footer_top = insp.y + insp.h - sc.dp(100);
        let list_h = (footer_top - list_y0 - sc.dp(8)).max(sc.dp(38));
        let list_clip = RectI::new(insp.x + sc.dp(12), list_y0, insp.w - sc.dp(24), list_h);
        let row_h = sc.dp(32);
        let row_step = sc.dp(36);
        let max_sk = ((g.variants.len() as i32 * row_step) - list_h).max(0);
        self.skin_max_scroll = max_sk;
        self.skin_scroll = self.skin_scroll.clamp(0, max_sk);
        let item_w = if max_sk > 0 { insp.w - sc.dp(40) } else { insp.w - sc.dp(28) };

        for (vi, v) in g.variants.iter().enumerate() {
            let vy = list_y0 + vi as i32 * row_step - self.skin_scroll;
            if vy + row_h <= list_clip.y || vy >= list_clip.y + list_clip.h {
                continue;
            }
            self.draw_variant_row(RectI::new(insp.x + sc.dp(14), vy, item_w, row_h), list_clip, &v.id, &v.skin_label, v.is_baked);
        }
        self.draw_scrollbar(ScrollTarget::CatalogSkins, list_clip, self.skin_scroll, max_sk, list_clip.h);

        let cur_id = self.selected_variant_id.clone();
        let hint_raw = self.tr(
            "Enter: Chọn · Space: Động tác · Chuột phải: Menu",
            "Enter: Select · Space: Pose · Right-click: Menu",
            "Enter: 选用 · Space: 动作 · 右键: 菜单",
        );
        let hint = self.truncate(self.font_badge, hint_raw, insp.w - sc.dp(28));
        self.draw_text(self.font_badge, &hint, insp.x + sc.dp(14), insp.y + insp.h - sc.dp(95), INK_MUTED);
        let is_main = cur_id == self.settings.pet_id;
        let main_btn = RectI::new(insp.x + sc.dp(14), insp.y + insp.h - sc.dp(76), insp.w - sc.dp(28), sc.dp(34));
        let comp_btn = RectI::new(insp.x + sc.dp(14), insp.y + insp.h - sc.dp(36), insp.w - sc.dp(28), sc.dp(28));
        let cur_name = g.variants.iter().find(|v| v.id == cur_id).map(|v| v.name.clone()).unwrap_or_else(|| g.name.clone());
        let main_lbl = if is_main {
            self.tr("Đang là Pet chính", "Active Main Pet", "当前主宠")
        } else {
            self.tr("Chọn làm Pet chính", "Set as Main Pet", "设为主宠")
        };
        let comp_max = self.settings.swarm_max_companions.clamp(1, 5);
        let comp_cnt = self.settings.companion_pets.len();
        let comp_lbl = match self.lang_code() {
            "en" => format!("+ Add Companion ({comp_cnt}/{comp_max})"),
            "zh" => format!("+ 添加副宠 ({comp_cnt}/{comp_max})"),
            _ => format!("+ Thả làm Pet phụ ({comp_cnt}/{comp_max})"),
        };
        if is_main {
            let mb = main_btn;
            self.with_pm(|pm| {
                fill_rr_border(pm, (mb.x as f32, mb.y as f32, mb.w as f32, mb.h as f32), sc.dpf(RAD_CTRL), BG_ELEVATED, BORDER_CONTROL);
                draw_icon(pm, IconKind::Check, mb.x as f32 + sc.dpf(20.0), mb.y as f32 + mb.h as f32 * 0.5, sc.dpf(13.0), OK_FG);
            });
            let (mw, mh) = self.measure(self.font_small, main_lbl);
            self.draw_text_clipped(self.font_small, main_lbl, mb.x + (mb.w - mw) / 2 + sc.dp(8), mb.y + (mb.h - mh) / 2, OK_FG, mb);
        } else {
            self.draw_pill_btn(&main_btn, main_lbl, BtnTone::PrimaryCta, None);
        }
        self.draw_pill_btn(
            &comp_btn,
            &comp_lbl,
            BtnTone::Secondary,
            None,
        );
        self.zone(main_btn, HitCmd::ApplyAsMain(cur_id.clone(), cur_name));
        self.zone(comp_btn, HitCmd::AddAsCompanion(cur_id));
    }
}
