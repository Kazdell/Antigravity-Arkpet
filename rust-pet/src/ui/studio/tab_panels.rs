use std::time::Instant;

use crate::platform::gfx::{
    draw_divider_1px, fill_rr, fill_rr_border, stroke_rr, RectI,
};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{DpiScale, RAD_CARD, RAD_CTRL};

use super::layout::ShellLayout;
use super::widgets::BtnTone;
use super::{HitCmd, SettingsPreset, StudioTab, StudioWindow};

#[derive(Debug, Clone, Copy)]
struct SidebarNavLayout {
    pet_card_y: i32,
    pet_card_h: i32,
    nav_start_y: i32,
    grp_hdr_h: i32,
    grp_gap: i32,
    item_h: i32,
    item_step: i32,
    #[cfg_attr(not(test), allow(dead_code))]
    nav_bottom: i32,
    footer_top: i32,
}

fn compute_sidebar_nav_layout(win_h: i32, dev_mode: bool, collapsed: bool, s: DpiScale) -> SidebarNavLayout {
    let usable_bottom = win_h - s.dp(super::STATUSBAR_H);
    let footer_h = if collapsed { s.dp(96) } else { s.dp(40) };
    let footer_top = usable_bottom - footer_h;
    let pet_card_y = s.dp(10);
    let pet_card_h = s.dp(if collapsed { 44 } else { 54 });
    let nav_start_y = pet_card_y + pet_card_h + s.dp(12);
    let grp_hdr_h = if collapsed { 0 } else { s.dp(16) };
    let grp_gap = s.dp(8);
    let item_h = s.dp(if collapsed { 32 } else { 29 });
    let item_step = s.dp(if collapsed { 36 } else { 32 });
    let group_counts: &[i32] = if dev_mode { &[2, 2, 3] } else { &[2, 2] };
    let mut ny = nav_start_y;
    for (gi, count) in group_counts.iter().enumerate() {
        if gi > 0 { ny += grp_gap; }
        ny += grp_hdr_h + count * item_step;
    }
    SidebarNavLayout { pet_card_y, pet_card_h, nav_start_y, grp_hdr_h, grp_gap, item_h, item_step, nav_bottom: ny, footer_top }
}

impl StudioWindow {
    pub(super) fn render_canvas(&mut self) {
        self.canvas.fill(0);
        self.zones.clear();
        self.scrollbar_tracks.clear();
        let (ww, wh) = (self.win_w, self.win_h);
        let shell = self.layouts().shell;
        let p = self.palette();
        let mica = self.mica_active();
        let c_rail = p.bg_rail(mica);
        let c_canvas = p.bg_canvas(mica);
        let rail_x = shell.sidebar.w as f32;
        let main_h = (shell.statusbar.y).max(0) as f32;
        self.with_pm(|pm| {
            fill_rr(pm, (0.0, 0.0, rail_x, main_h), 0.0, c_rail);
            fill_rr(pm, (rail_x, 0.0, (ww as f32 - rail_x).max(0.0), main_h), 0.0, c_canvas);
            draw_divider_1px(pm, (rail_x, 0.0), (rail_x, main_h), p.border_subtle);
            draw_divider_1px(pm, (rail_x, shell.header.h as f32), (ww as f32, shell.header.h as f32), p.border_subtle);
        });

        self.draw_sidebar(&shell);
        let theme_btn_rect = self.draw_header(&shell);

        match self.tab {
            StudioTab::Catalog => self.draw_tab_catalog(shell.content),
            StudioTab::Assistant => self.draw_tab_assistant(shell.content),
            StudioTab::Mcp => self.draw_tab_mcp(shell.content),
            StudioTab::Workspaces => self.draw_tab_workspaces(shell.content),
            StudioTab::Companions => self.draw_tab_companions(shell.content),
            StudioTab::Quota => self.draw_tab_quota(shell.content),
            StudioTab::System => self.draw_tab_system(shell.content),
            StudioTab::Settings => self.draw_tab_settings(shell.content),
        }

        self.draw_statusbar(&shell);

        if let Some((msg, ok, until)) = self.banner_msg.clone() {
            if Instant::now() < until {
                let s = self.dpi_scale;
                let bx = shell.content.x + s.dp(20);
                let bh = s.dp(32);
                let by = shell.statusbar.y - s.dp(10) - bh;
                let bw = (shell.content.w - s.dp(40)).max(s.dp(80));
                let bg = if ok { p.success_banner_bg } else { p.err_bg };
                let bbrd = if ok { p.status_ok_border } else { p.danger_border };
                let fg = if ok { p.status_ok } else { p.err_fg };
                self.with_pm(|pm| {
                    fill_rr_border(pm, (bx as f32, by as f32, bw as f32, bh as f32), s.dpf(RAD_CTRL), bg, bbrd);
                });
                self.draw_text_clipped(self.font_small, &msg, bx + s.dp(14), by + s.dp(8), fg, RectI::new(bx, by, bw, bh));
            } else {
                self.banner_msg = None;
            }
        }

        self.with_pm(|pm| {
            stroke_rr(pm, (0.5, 0.5, ww as f32 - 1.0, wh as f32 - 1.0), 0.0, 1.0, p.border_subtle);
        });

        // Overlay popovers rendered last so they sit above content & win hit-testing.
        self.draw_theme_dropdown(theme_btn_rect);
        let entries = self.cmd_palette_entries();
        self.draw_cmd_palette(&entries);

        self.surf.present_rgba(&self.canvas);
    }

    pub(super) fn render_preview_only(&mut self) -> RectI {
        let l = self.layouts().catalog;
        let box_r = self.draw_preview_box_only(l.inspector);
        self.surf.present_rgba_rect(&self.canvas, box_r);
        box_r
    }

    fn active_preset_match(&self) -> Option<SettingsPreset> {
        let s = &self.settings;
        if !s.static_idle
            && s.fps_mode.eq_ignore_ascii_case("eco")
            && s.pet_opacity == 85
            && !s.show_shadow
            && s.companion_scale == 80
        {
            return Some(SettingsPreset::EcoLaptop);
        }
        if !s.static_idle
            && s.translucent_on_hover
            && !s.ghost_mode
            && s.fps_mode.eq_ignore_ascii_case("eco")
            && s.auto_hide_fullscreen
            && s.social_frequency.eq_ignore_ascii_case("calm")
            && !s.sound_alert
        {
            return Some(SettingsPreset::FocusGaming);
        }
        if !s.static_idle
            && !s.translucent_on_hover
            && !s.ghost_mode
            && s.fps_mode.eq_ignore_ascii_case("60")
            && s.free_roam
            && s.window_physics
            && s.social_frequency.eq_ignore_ascii_case("lively")
        {
            return Some(SettingsPreset::LivelySquad);
        }
        None
    }

    fn draw_header(&mut self, shell: &ShellLayout) -> RectI {
        let s = self.dpi_scale;
        let p = self.palette();
        let hdr_y = shell.header.y;
        let hdr_h = shell.header.h;
        let rad = s.dpf(RAD_CTRL);

        // Left: screen title only (avatar in sidebar toggles expand/collapse).
        let title = match self.tab {
            StudioTab::Catalog => self.tr("Kho Nhân Vật", "Character Catalog", "角色库"),
            StudioTab::Assistant => self.tr("Trợ Lý & Ghi Chú", "Assistant & Notes", "助手与笔记"),
            StudioTab::Mcp => self.tr("MCP & Công Cụ", "MCP & Tools", "MCP 与工具"),
            StudioTab::Workspaces => self.tr("Workspaces", "Workspaces", "工作区"),
            StudioTab::Companions => self.tr("Đội Hình", "Companions", "队形"),
            StudioTab::Quota => self.tr("Quota & Bảo Vệ", "Quota & Guard", "配额与保护"),
            StudioTab::System => self.tr("Hệ Thống & RAM", "System & RAM", "系统与内存"),
            StudioTab::Settings => self.tr("Cài Đặt", "Settings", "设置"),
        };
        // Left: screen title (sidebar expand/collapse is handled by clicking the pet avatar).
        let tx = shell.header.x + s.dp(16);
        let (_, th) = self.measure(self.font_h1, title);
        self.draw_text(self.font_h1, title, tx, hdr_y + (hdr_h - th) / 2, p.ink_primary);
        let (tw, _) = self.measure(self.font_h1, title);
        let left_end = self.draw_admin_header_badge(tx + tw + s.dp(10), hdr_y, hdr_h, p);

        // Window controls (right edge)
        let (min_r, max_r, cls_r) = (shell.btn_min, shell.btn_max, shell.btn_close);
        let mh = min_r.contains(self.hover_pt.0, self.hover_pt.1);
        let xh = max_r.contains(self.hover_pt.0, self.hover_pt.1);
        let ch = cls_r.contains(self.hover_pt.0, self.hover_pt.1);
        let is_max = self.maximized;
        let ico_sz = s.dpf(13.0);
        self.with_pm(|pm| {
            if mh { fill_rr(pm, (min_r.x as f32, min_r.y as f32, min_r.w as f32, min_r.h as f32), rad, p.bg_surface0); }
            if xh { fill_rr(pm, (max_r.x as f32, max_r.y as f32, max_r.w as f32, max_r.h as f32), rad, p.bg_surface0); }
            if ch { fill_rr(pm, (cls_r.x as f32, cls_r.y as f32, cls_r.w as f32, cls_r.h as f32), rad, p.err_bg); }
            draw_icon(pm, IconKind::Minimize, min_r.x as f32 + min_r.w as f32 * 0.5, min_r.y as f32 + min_r.h as f32 * 0.5, ico_sz, p.ink_secondary);
            draw_icon(pm, IconKind::Maximize(is_max), max_r.x as f32 + max_r.w as f32 * 0.5, max_r.y as f32 + max_r.h as f32 * 0.5, ico_sz, p.ink_secondary);
            draw_icon(pm, IconKind::Close, cls_r.x as f32 + cls_r.w as f32 * 0.5, cls_r.y as f32 + cls_r.h as f32 * 0.5, ico_sz, if ch { p.err_fg } else { p.ink_secondary });
        });
        self.zone(min_r, HitCmd::Minimize);
        self.zone(max_r, HitCmd::ToggleMaximize);
        self.zone(cls_r, HitCmd::Close);

        // Right cluster laid out right-to-left (truncate-safe at 960dp):
        // [Focus|Lively|Eco] [Ghost] [<Flavor> ▾] [min max close]
        let ctrl_h = s.dp(26);
        let ctrl_y = hdr_y + (hdr_h - ctrl_h) / 2;
        let gap = s.dp(6);
        let mut rx = min_r.x - s.dp(10);

        let flavor_lbl = format!("{} ▾", self.effective_theme().short_label());
        let (fw, _) = self.measure(self.font_small, &flavor_lbl);
        let theme_w = (fw + s.dp(18)).max(s.dp(74));
        let theme_btn = RectI::new(rx - theme_w, ctrl_y, theme_w, ctrl_h);
        if theme_btn.x >= left_end {
            let tone = if self.theme_dropdown_open { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn(&theme_btn, &flavor_lbl, tone, None);
            self.zone(theme_btn, HitCmd::ToggleThemeDropdown);
            rx = theme_btn.x - gap;
        }

        let ghost_lbl = self.tr("Ghost", "Ghost", "穿透");
        let (gw, _) = self.measure(self.font_small, ghost_lbl);
        let ghost_w = (gw + s.dp(18)).max(s.dp(52));
        let ghost_r = RectI::new(rx - ghost_w, ctrl_y, ghost_w, ctrl_h);
        if ghost_r.x >= left_end {
            let tone = if self.settings.ghost_mode { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn(&ghost_r, ghost_lbl, tone, None);
            self.zone(ghost_r, HitCmd::ToggleSetting("ghostMode"));
            rx = ghost_r.x - gap;
        }

        let active_preset = self.active_preset_match();
        let presets = [
            (SettingsPreset::FocusGaming, "Focus"),
            (SettingsPreset::LivelySquad, "Lively"),
            (SettingsPreset::EcoLaptop, "Eco"),
        ];
        let seg_pad = s.dp(14);
        let seg_ws: [i32; 3] = [
            self.measure(self.font_small, presets[0].1).0 + seg_pad,
            self.measure(self.font_small, presets[1].1).0 + seg_pad,
            self.measure(self.font_small, presets[2].1).0 + seg_pad,
        ];
        let seg_total = seg_ws[0] + seg_ws[1] + seg_ws[2] + s.dp(8);
        let seg_x = rx - seg_total;
        if seg_x >= left_end {
            let track = RectI::new(seg_x, ctrl_y, seg_total, ctrl_h);
            self.with_pm(|pm| {
                fill_rr_border(pm, (track.x as f32, track.y as f32, track.w as f32, track.h as f32), rad, p.bg_base, p.border_subtle);
            });
            let mut sx = seg_x + s.dp(2);
            for (i, (preset, lbl)) in presets.iter().enumerate() {
                let pr = RectI::new(sx, ctrl_y + s.dp(2), seg_ws[i], ctrl_h - s.dp(4));
                let is_act = active_preset == Some(*preset);
                let hov = pr.contains(self.hover_pt.0, self.hover_pt.1);
                if is_act || hov {
                    self.with_pm(|pm| {
                        fill_rr(
                            pm,
                            (pr.x as f32, pr.y as f32, pr.w as f32, pr.h as f32),
                            s.dpf(RAD_CTRL - 2.0),
                            if is_act { p.accent_soft_bg } else { p.bg_surface0 },
                        );
                    });
                }
                let (lw, lh) = self.measure(self.font_small, lbl);
                self.draw_text_clipped(self.font_small, lbl, pr.x + (pr.w - lw) / 2, pr.y + (pr.h - lh) / 2, if is_act { p.accent_soft_fg } else { p.ink_secondary }, pr);
                self.zone(pr, HitCmd::ApplySettingsPreset(*preset));
                sx += seg_ws[i] + s.dp(2);
            }
            rx = seg_x - s.dp(10);
        }

        // Center: RustCast-style Command Palette trigger
        let kbd_lbl = "Ctrl+K";
        let (kw, kh) = self.measure(self.font_mono, kbd_lbl);
        let avail_w = (rx - left_end - s.dp(8)).max(0);
        let trigger_w = s.dp(220).min(avail_w);
        if trigger_w >= kw + s.dp(24) {
            let trig_h = s.dp(28);
            let trig_r = RectI::new((left_end + (avail_w - trigger_w) / 2).max(left_end), hdr_y + (hdr_h - trig_h) / 2, trigger_w, trig_h);
            let thov = trig_r.contains(self.hover_pt.0, self.hover_pt.1) || self.cmd_palette_open;
            self.with_pm(|pm| {
                fill_rr_border(pm, (trig_r.x as f32, trig_r.y as f32, trig_r.w as f32, trig_r.h as f32), rad, if thov { p.bg_surface0 } else { p.bg_base }, if thov { p.border_control } else { p.border_subtle });
            });
            let (kchip_w, kchip_h) = (kw + s.dp(10), kh + s.dp(4));
            let kchip_r = RectI::new(trig_r.x + trig_r.w - kchip_w - s.dp(5), trig_r.y + (trig_r.h - kchip_h) / 2, kchip_w, kchip_h);
            self.with_pm(|pm| {
                fill_rr_border(pm, (kchip_r.x as f32, kchip_r.y as f32, kchip_r.w as f32, kchip_r.h as f32), s.dpf(3.0), p.bg_mantle, p.border_subtle);
            });
            self.draw_text(self.font_mono, kbd_lbl, kchip_r.x + s.dp(5), kchip_r.y + s.dp(2), p.ink_secondary);

            let prompt_space = kchip_r.x - trig_r.x - s.dp(32);
            if prompt_space >= s.dp(44) {
                self.with_pm(|pm| {
                    draw_icon(pm, IconKind::Search, trig_r.x as f32 + s.dpf(14.0), trig_r.y as f32 + trig_r.h as f32 * 0.5, s.dpf(12.5), p.ink_muted);
                });
                let p_tr = self.truncate(self.font_small, self.tr("Tìm nhanh...", "Quick search...", "快速搜索..."), prompt_space);
                let (_, ph) = self.measure(self.font_small, &p_tr);
                self.draw_text_clipped(self.font_small, &p_tr, trig_r.x + s.dp(26), trig_r.y + (trig_r.h - ph) / 2, p.ink_muted, trig_r);
            }
            self.zone(trig_r, HitCmd::ToggleCmdPalette);
        }

        theme_btn
    }

    fn draw_sidebar(&mut self, shell: &ShellLayout) {
        let collapsed = self.is_sidebar_collapsed();
        let sw = shell.sidebar.w;
        let nav = compute_sidebar_nav_layout(self.win_h, self.settings.is_dev_mode(), collapsed, self.dpi_scale);
        self.draw_sidebar_active_card(sw, collapsed, &nav);
        self.draw_sidebar_nav(sw, collapsed, &nav);
        self.draw_sidebar_footer(sw, collapsed, &nav);
    }

    fn active_pet_and_outfit(&self) -> (String, String) {
        let av = self.catalog.as_ref().and_then(|c| c.by_id.get(&self.settings.pet_id));
        let pet_name = av
            .map(|v| v.name.clone())
            .unwrap_or_else(|| self.settings.pet_id.strip_prefix("ark:").unwrap_or(&self.settings.pet_id).to_string());
        let outfit = av
            .map(|v| if v.skin_label.is_empty() { v.name.clone() } else { v.skin_label.clone() })
            .unwrap_or_else(|| self.tr("Mặc định", "Default", "默认").to_string());
        (pet_name, outfit)
    }

    fn draw_sidebar_active_card(&mut self, sw: i32, collapsed: bool, nav: &SidebarNavLayout) {
        let s = self.dpi_scale;
        let p = self.palette();
        let (active_name, outfit_name) = self.active_pet_and_outfit();
        let active_variant = self
            .catalog
            .as_ref()
            .and_then(|c| c.by_id.get(&self.settings.pet_id))
            .cloned();

        if collapsed {
            let av_side = s.dp(38);
            let av_r = RectI::new((sw - av_side) / 2, nav.pet_card_y + (nav.pet_card_h - av_side) / 2, av_side, av_side);
            let av_hov = av_r.contains(self.hover_pt.0, self.hover_pt.1);
            self.with_pm(|pm| {
                fill_rr_border(pm, (av_r.x as f32, av_r.y as f32, av_r.w as f32, av_r.h as f32), s.dpf(RAD_CTRL), p.bg_base, if av_hov { p.accent } else { p.border_control });
            });
            self.blit_pet_avatar(&active_variant, &active_name, av_r);
            if av_hov {
                let bd = s.dp(14);
                let br = RectI::new(av_r.x + av_r.w - bd + s.dp(3), av_r.y + av_r.h - bd + s.dp(3), bd, bd);
                self.with_pm(|pm| {
                    fill_rr_border(pm, (br.x as f32, br.y as f32, br.w as f32, br.h as f32), bd as f32 * 0.5, p.accent, p.bg_mantle);
                });
                let (_, ch) = self.measure(self.font_badge, "›");
                self.draw_text_clipped(self.font_badge, "›", br.x + s.dp(4), br.y + (br.h - ch) / 2 - 1, p.ink_on_accent, br);
            }
            self.zone(av_r, HitCmd::ToggleSidebar);
            return;
        }

        let card_x = s.dp(10);
        let card_w = sw - s.dp(20);
        let card_y = nav.pet_card_y;
        let card_h = nav.pet_card_h;
        let surf = p.bg_surface(self.mica_active());
        self.with_pm(|pm| {
            fill_rr_border(pm, (card_x as f32, card_y as f32, card_w as f32, card_h as f32), s.dpf(RAD_CARD), surf, p.border_subtle);
        });

        let av_side = s.dp(36);
        let av_r = RectI::new(card_x + s.dp(8), card_y + (card_h - av_side) / 2, av_side, av_side);
        let av_hov = av_r.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            fill_rr_border(pm, (av_r.x as f32, av_r.y as f32, av_r.w as f32, av_r.h as f32), s.dpf(RAD_CTRL), p.bg_base, if av_hov { p.accent } else { p.border_control });
        });
        self.blit_pet_avatar(&active_variant, &active_name, av_r);
        if av_hov {
            let bd = s.dp(14);
            let br = RectI::new(av_r.x + av_r.w - bd + s.dp(3), av_r.y + av_r.h - bd + s.dp(3), bd, bd);
            self.with_pm(|pm| {
                fill_rr_border(pm, (br.x as f32, br.y as f32, br.w as f32, br.h as f32), bd as f32 * 0.5, p.accent, p.bg_mantle);
            });
            let (_, ch) = self.measure(self.font_badge, "‹");
            self.draw_text_clipped(self.font_badge, "‹", br.x + s.dp(4), br.y + (br.h - ch) / 2 - 1, p.ink_on_accent, br);
        }
        self.zone(av_r, HitCmd::ToggleSidebar);

        let eye_sz = s.dp(26);
        let eye_r = RectI::new(card_x + card_w - eye_sz - s.dp(6), card_y + (card_h - eye_sz) / 2, eye_sz, eye_sz);
        let ehov = eye_r.contains(self.hover_pt.0, self.hover_pt.1);
        let pet_vis = self.pet_visible;
        self.with_pm(|pm| {
            if ehov {
                fill_rr(pm, (eye_r.x as f32, eye_r.y as f32, eye_r.w as f32, eye_r.h as f32), s.dpf(RAD_CTRL), p.bg_surface0);
            }
            draw_icon(
                pm,
                IconKind::Eye(pet_vis),
                eye_r.x as f32 + eye_r.w as f32 * 0.5,
                eye_r.y as f32 + eye_r.h as f32 * 0.5,
                s.dpf(14.0),
                if pet_vis { p.ink_secondary } else { p.ink_muted },
            );
        });
        self.zone(eye_r, HitCmd::ToggleVisible);

        let meta_x = av_r.x + av_r.w + s.dp(8);
        let meta_w = (eye_r.x - meta_x - s.dp(4)).max(30);
        let name_tr = self.truncate(self.font_h2, &active_name, meta_w);
        self.draw_text_clipped(self.font_h2, &name_tr, meta_x, card_y + s.dp(9), p.ink_primary, RectI::new(meta_x, card_y, meta_w, s.dp(22)));

        let sub = if self.pet_visible {
            outfit_name
        } else {
            self.tr("Đang ẩn", "Hidden", "已隐藏").to_string()
        };
        let sub_tr = self.truncate(self.font_small, &sub, meta_w);
        self.draw_text_clipped(self.font_small, &sub_tr, meta_x, card_y + s.dp(29), p.ink_muted, RectI::new(meta_x, card_y + s.dp(26), meta_w, s.dp(20)));
    }

    fn blit_pet_avatar(
        &mut self,
        variant: &Option<std::sync::Arc<crate::engine::catalog::CatalogVariant>>,
        name: &str,
        av_r: RectI,
    ) {
        let inner = (av_r.w - 4).max(16) as usize;
        let thumb = variant.as_ref().and_then(|v| self.load_catalog_thumb(v, inner));
        if let Some(th) = thumb {
            let sw_img = inner;
            let sh_img = th.len() / (sw_img * 4).max(1);
            if sw_img > 0 && sh_img > 0 && th.len() >= sw_img * sh_img * 4 {
                self.blit_rgba_clipped(
                    &th,
                    sw_img,
                    sh_img,
                    av_r.x + (av_r.w - sw_img as i32) / 2,
                    av_r.y + (av_r.h - sh_img as i32) / 2,
                    RectI::new(av_r.x + 1, av_r.y + 1, av_r.w - 2, av_r.h - 2),
                );
                return;
            }
        }
        let p = self.palette();
        let init: String = name.chars().take(2).collect();
        let (iw, ih) = self.measure(self.font_mono, &init);
        self.draw_text_clipped(self.font_mono, &init, av_r.x + (av_r.w - iw) / 2, av_r.y + (av_r.h - ih) / 2, p.accent, av_r);
    }

    fn draw_sidebar_nav_item(&mut self, r: RectI, tab: StudioTab, ico: IconKind, lbl: &str, collapsed: bool) {
        let s = self.dpi_scale;
        let p = self.palette();
        let active = self.tab == tab;
        let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
        let rad = s.dpf(RAD_CTRL);
        self.with_pm(|pm| {
            if active {
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), rad, p.bg_surface0);
                fill_rr(
                    pm,
                    (r.x as f32, r.y as f32 + s.dpf(5.0), s.dpf(3.0), r.h as f32 - s.dpf(10.0)),
                    s.dpf(1.5),
                    p.accent,
                );
            } else if hov {
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), rad, p.hover_row_bg);
            }
            let ic_x = if collapsed { r.x as f32 + r.w as f32 * 0.5 } else { r.x as f32 + s.dpf(18.0) };
            let icol = if active { p.accent } else { p.ink_secondary };
            draw_icon(pm, ico, ic_x, r.y as f32 + r.h as f32 * 0.5, s.dpf(15.0), icol);
        });
        if !collapsed {
            let txt = self.truncate(self.font_body, lbl, r.w - s.dp(40));
            let (_, lh) = self.measure(self.font_body, &txt);
            self.draw_text_clipped(
                self.font_body,
                &txt,
                r.x + s.dp(34),
                r.y + ((r.h - lh) / 2).max(2),
                if active { p.ink_primary } else { p.ink_secondary },
                r,
            );
        }
        self.zone(r, HitCmd::Tab(tab));
    }

    fn draw_sidebar_nav(&mut self, sw: i32, collapsed: bool, nav: &SidebarNavLayout) {
        let s = self.dpi_scale;
        let p = self.palette();
        let g1 = [
            (StudioTab::Catalog, IconKind::Grid, self.tr("Kho Nhân Vật", "Catalog", "角色库")),
            (StudioTab::Companions, IconKind::Users, self.tr("Đội Hình", "Companions", "队形")),
        ];
        let g2 = [
            (StudioTab::Assistant, IconKind::Bot, self.tr("Trợ Lý & Ghi Chú", "Assistant & Notes", "助手与笔记")),
            (StudioTab::System, IconKind::Activity, self.tr("Hệ Thống & RAM", "System & RAM", "系统与内存")),
        ];
        let g3 = [
            (StudioTab::Mcp, IconKind::Target, self.tr("MCP & Công Cụ", "MCP & Tools", "MCP 与工具")),
            (StudioTab::Workspaces, IconKind::FolderPlus, self.tr("Workspaces", "Workspaces", "工作区")),
            (StudioTab::Quota, IconKind::Code, self.tr("Quota & Bảo Vệ", "Quota & Guard", "配额与保护")),
        ];
        type NavGroup<'a> = (&'a str, &'a [(StudioTab, IconKind, &'a str)]);
        let dev_t = self.anim.dev_reveal_factor(self.settings.is_dev_mode());
        let groups: [NavGroup<'_>; 2] = [
            (self.tr("ĐỒNG HÀNH", "COMPANIONS", "伙伴"), &g1),
            (self.tr("TIỆN ÍCH", "UTILITIES", "实用工具"), &g2),
        ];

        let mut ny = nav.nav_start_y;
        let ix = if collapsed { s.dp(8) } else { s.dp(10) };
        let iw = sw - ix * 2;
        for (gi, (grp_lbl, items)) in groups.iter().enumerate() {
            if gi > 0 {
                if collapsed {
                    let dy = (ny + nav.grp_gap / 2) as f32;
                    self.with_pm(|pm| {
                        draw_divider_1px(pm, (s.dpf(14.0), dy), (sw as f32 - s.dpf(14.0), dy), p.border_subtle);
                    });
                }
                ny += nav.grp_gap;
            }
            if !collapsed {
                self.draw_text(self.font_badge, grp_lbl, s.dp(14), ny, p.ink_muted);
                ny += nav.grp_hdr_h;
            }
            for (tab, ico, lbl) in *items {
                self.draw_sidebar_nav_item(RectI::new(ix, ny, iw, nav.item_h), *tab, *ico, lbl, collapsed);
                ny += nav.item_step;
            }
        }

        if dev_t > 0.01 {
            let full_h = nav.grp_gap + (if collapsed { 0 } else { nav.grp_hdr_h }) + g3.len() as i32 * nav.item_step;
            let vis_h = ((full_h as f32) * dev_t).round() as i32;
            let slide_y = -((1.0 - dev_t) * s.dpf(10.0)).round() as i32;
            let clip_y = ny;
            let max_y = (nav.footer_top - s.dp(6)).min(clip_y + vis_h);
            let mut dy_cur = ny + slide_y;
            if collapsed && dy_cur + nav.grp_gap / 2 >= clip_y && dy_cur + nav.grp_gap / 2 <= max_y {
                let div_y = (dy_cur + nav.grp_gap / 2) as f32;
                self.with_pm(|pm| {
                    draw_divider_1px(pm, (s.dpf(14.0), div_y), (sw as f32 - s.dpf(14.0), div_y), p.border_subtle);
                });
            }
            dy_cur += nav.grp_gap;
            if !collapsed {
                if dy_cur + nav.grp_hdr_h <= max_y && dy_cur >= clip_y - nav.grp_hdr_h {
                    self.draw_text_clipped(
                        self.font_badge,
                        self.tr("AI & DEV", "AI & DEV", "AI 与开发"),
                        s.dp(14),
                        dy_cur,
                        p.ink_muted,
                        RectI::new(0, clip_y, sw, (max_y - clip_y).max(0)),
                    );
                }
                dy_cur += nav.grp_hdr_h;
            }
            for (tab, ico, lbl) in g3 {
                if dy_cur + nav.item_h > clip_y && dy_cur < max_y {
                    let item_r = RectI::new(ix, dy_cur, iw, nav.item_h);
                    let prev_zones_len = self.zones.len();
                    self.draw_sidebar_nav_item(item_r, tab, ico, lbl, collapsed);
                    if dev_t < 0.5 {
                        self.zones.truncate(prev_zones_len);
                    }
                }
                dy_cur += nav.item_step;
            }
        }
    }

    fn draw_sidebar_footer(&mut self, sw: i32, collapsed: bool, nav: &SidebarNavLayout) {
        let s = self.dpi_scale;
        let p = self.palette();
        let dev_on = self.settings.is_dev_mode();
        let div_y = (nav.footer_top - s.dp(5)) as f32;
        self.with_pm(|pm| {
            draw_divider_1px(pm, (s.dpf(10.0), div_y), (sw as f32 - s.dpf(10.0), div_y), p.border_subtle);
        });

        let (dev_r, lang_r, set_r) = if collapsed {
            let dw = s.dp(38);
            let dh = s.dp(22);
            let dr = RectI::new((sw - dw) / 2, nav.footer_top, dw, dh);
            let lr = RectI::new((sw - dw) / 2, dr.y + dr.h + s.dp(4), dw, dh);
            let sr = RectI::new(s.dp(8), lr.y + lr.h + s.dp(6), sw - s.dp(16), s.dp(30));
            (dr, lr, sr)
        } else {
            let dw = s.dp(38);
            let lw = s.dp(34);
            let dh = s.dp(22);
            let fy = nav.footer_top;
            let dr = RectI::new(s.dp(10), fy + (s.dp(30) - dh) / 2, dw, dh);
            let lr = RectI::new(dr.x + dr.w + s.dp(6), fy + (s.dp(30) - dh) / 2, lw, dh);
            let sx = lr.x + lr.w + s.dp(6);
            let sr = RectI::new(sx, fy, (sw - s.dp(10) - sx).max(s.dp(60)), s.dp(30));
            (dr, lr, sr)
        };

        // Monospace DEV chip 38x22dp
        let dhov = dev_r.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            let (bg, brd) = if dev_on {
                (if dhov { p.accent_hov } else { p.accent }, p.accent)
            } else {
                (if dhov { p.bg_surface0 } else { p.bg_base }, p.border_control)
            };
            fill_rr_border(pm, (dev_r.x as f32, dev_r.y as f32, dev_r.w as f32, dev_r.h as f32), s.dpf(4.0), bg, brd);
        });
        let (lw, lh) = self.measure(self.font_mono, "DEV");
        self.draw_text(
            self.font_mono,
            "DEV",
            dev_r.x + (dev_r.w - lw) / 2,
            dev_r.y + (dev_r.h - lh) / 2,
            if dev_on { p.ink_on_accent } else { p.ink_secondary },
        );
        self.zone(dev_r, HitCmd::ToggleDevMode);

        // Quick language switch chip (VI / EN / ZH)
        let cur_lang = self.lang_code();
        let lang_lbl = cur_lang.to_ascii_uppercase();
        let lhov = lang_r.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            let bg = if lhov { p.bg_surface0 } else { p.bg_base };
            fill_rr_border(pm, (lang_r.x as f32, lang_r.y as f32, lang_r.w as f32, lang_r.h as f32), s.dpf(4.0), bg, p.border_control);
        });
        let (lgw, lgh) = self.measure(self.font_mono, &lang_lbl);
        self.draw_text(
            self.font_mono,
            &lang_lbl,
            lang_r.x + (lang_r.w - lgw) / 2,
            lang_r.y + (lang_r.h - lgh) / 2,
            if lhov { p.ink_primary } else { p.ink_secondary },
        );
        self.zone(lang_r, HitCmd::Lang(Self::next_language_code(cur_lang).to_string()));

        // Settings button
        let set_active = self.tab == StudioTab::Settings;
        let shov = set_r.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            if set_active {
                fill_rr(pm, (set_r.x as f32, set_r.y as f32, set_r.w as f32, set_r.h as f32), s.dpf(RAD_CTRL), p.bg_surface0);
            } else if shov {
                fill_rr(pm, (set_r.x as f32, set_r.y as f32, set_r.w as f32, set_r.h as f32), s.dpf(RAD_CTRL), p.hover_row_bg);
            }
            let ic_x = if collapsed { set_r.x as f32 + set_r.w as f32 * 0.5 } else { set_r.x as f32 + s.dpf(14.0) };
            draw_icon(
                pm,
                IconKind::Sliders,
                ic_x,
                set_r.y as f32 + set_r.h as f32 * 0.5,
                s.dpf(14.5),
                if set_active { p.accent } else { p.ink_secondary },
            );
        });
        if !collapsed {
            let lbl = self.tr("Cài Đặt", "Settings", "设置");
            let (_, th) = self.measure(self.font_small, lbl);
            self.draw_text_clipped(
                self.font_small,
                lbl,
                set_r.x + s.dp(28),
                set_r.y + (set_r.h - th) / 2,
                if set_active { p.ink_primary } else { p.ink_secondary },
                set_r,
            );
        }
        self.zone(set_r, HitCmd::Tab(StudioTab::Settings));
    }

    fn draw_statusbar(&mut self, shell: &ShellLayout) {
        let s = self.dpi_scale;
        let p = self.palette();
        let sb = shell.statusbar;
        self.with_pm(|pm| {
            fill_rr(pm, (sb.x as f32, sb.y as f32, sb.w as f32, sb.h as f32), 0.0, p.bg_crust);
            draw_divider_1px(pm, (sb.x as f32, sb.y as f32), ((sb.x + sb.w) as f32, sb.y as f32), p.border_subtle);
        });

        let (pet_name, outfit_name) = self.active_pet_and_outfit();
        let mode_lbl = if self.settings.ghost_mode {
            "Ghost"
        } else {
            match self.active_preset_match() {
                Some(SettingsPreset::FocusGaming) => "Focus",
                Some(SettingsPreset::LivelySquad) => "Lively",
                Some(SettingsPreset::EcoLaptop) => "Eco",
                None => self.tr("Chuẩn", "Normal", "标准"),
            }
        };
        let left_txt = if outfit_name == pet_name {
            format!("{pet_name} · {mode_lbl}")
        } else {
            format!("{pet_name} · {outfit_name} · {mode_lbl}")
        };

        let ram = &self.sys_tab.snapshot.ram;
        let right_txt = if ram.total_mb > 0 {
            let used_g = ram.in_use_mb as f32 / 1024.0;
            let total_g = ram.total_mb as f32 / 1024.0;
            format!("CPU — · RAM {used_g:.1}/{total_g:.0}G")
        } else {
            "CPU — · RAM —".to_string()
        };
        let (rw, rh) = self.measure(self.font_mono, &right_txt);
        let right_r = RectI::new(sb.x + sb.w - rw - s.dp(20), sb.y, rw + s.dp(16), sb.h);
        let rhov = right_r.contains(self.hover_pt.0, self.hover_pt.1);
        self.draw_text_clipped(self.font_mono, &right_txt, right_r.x + s.dp(6), sb.y + (sb.h - rh) / 2, if rhov { p.accent } else { p.ink_secondary }, right_r);
        self.zone(right_r, HitCmd::JumpToSystemTab);

        let left_max = (right_r.x - sb.x - s.dp(24)).max(60);
        let left_tr = self.truncate(self.font_badge, &left_txt, left_max);
        let (_, lh) = self.measure(self.font_badge, &left_tr);
        self.draw_text_clipped(self.font_badge, &left_tr, sb.x + s.dp(12), sb.y + (sb.h - lh) / 2, p.ink_secondary, RectI::new(sb.x, sb.y, left_max + s.dp(12), sb.h));
    }

    pub(in crate::ui::studio) fn cmd_palette_entries(&self) -> Vec<super::widgets::CmdPaletteEntry> {
        use crate::core::settings::{CatppuccinFlavor, UiAccent};
        use super::widgets::CmdPaletteEntry;
        let mut entries = Vec::with_capacity(24);
        for tab in self.visible_tabs() {
            let lbl = match tab {
                StudioTab::Catalog => self.tr("Chuyển tab: Kho Nhân Vật", "Go to: Character Catalog", "前往：角色库"),
                StudioTab::Companions => self.tr("Chuyển tab: Đội Hình", "Go to: Companions", "前往：队形"),
                StudioTab::Assistant => self.tr("Chuyển tab: Trợ Lý & Ghi Chú", "Go to: Assistant & Notes", "前往：助手与笔记"),
                StudioTab::System => self.tr("Chuyển tab: Hệ Thống & RAM", "Go to: System & RAM", "前往：系统与内存"),
                StudioTab::Mcp => self.tr("Chuyển tab: MCP & Công Cụ", "Go to: MCP & Tools", "前往：MCP 与工具"),
                StudioTab::Workspaces => self.tr("Chuyển tab: Workspaces", "Go to: Workspaces", "前往：工作区"),
                StudioTab::Quota => self.tr("Chuyển tab: Quota & Bảo Vệ", "Go to: Quota & Guard", "前往：配额与保护"),
                StudioTab::Settings => self.tr("Chuyển tab: Cài Đặt", "Go to: Settings", "前往：设置"),
            };
            entries.push(CmdPaletteEntry { label: lbl.to_string(), action: HitCmd::Tab(tab) });
        }
        let ghost_lbl = if self.settings.ghost_mode {
            self.tr("Tắt Ghost Mode (Xuyên chuột)", "Disable Ghost Mode (Click-through)", "关闭 Ghost 模式")
        } else {
            self.tr("Bật Ghost Mode (Xuyên chuột)", "Enable Ghost Mode (Click-through)", "开启 Ghost 模式")
        };
        entries.push(CmdPaletteEntry { label: ghost_lbl.to_string(), action: HitCmd::ToggleSetting("ghostMode") });
        entries.push(CmdPaletteEntry {
            label: self.tr("Chế độ: Focus (Gaming)", "Preset: Focus (Gaming)", "预设：Focus (专注)").to_string(),
            action: HitCmd::ApplySettingsPreset(SettingsPreset::FocusGaming),
        });
        entries.push(CmdPaletteEntry {
            label: self.tr("Chế độ: Lively (Squad)", "Preset: Lively (Squad)", "预设：Lively (活跃)").to_string(),
            action: HitCmd::ApplySettingsPreset(SettingsPreset::LivelySquad),
        });
        entries.push(CmdPaletteEntry {
            label: self.tr("Chế độ: Eco (Laptop)", "Preset: Eco (Laptop)", "预设：Eco (省电)").to_string(),
            action: HitCmd::ApplySettingsPreset(SettingsPreset::EcoLaptop),
        });
        for (code, lbl) in [
            ("vi", "Ngôn ngữ: Tiếng Việt"),
            ("en", "Language: English"),
            ("zh", "语言: 中文"),
        ] {
            entries.push(CmdPaletteEntry { label: lbl.to_string(), action: HitCmd::Lang(code.to_string()) });
        }
        for flavor in CatppuccinFlavor::ALL {
            entries.push(CmdPaletteEntry {
                label: format!("{} {}", self.tr("Chủ đề:", "Theme:", "主题："), flavor.label()),
                action: HitCmd::SetThemeFlavor(flavor),
            });
        }
        for accent in UiAccent::ALL {
            entries.push(CmdPaletteEntry {
                label: format!("{} {}", self.tr("Màu nhấn:", "Accent:", "强调色："), accent.label()),
                action: HitCmd::SetThemeAccent(accent),
            });
        }
        entries.push(CmdPaletteEntry {
            label: self.tr("Dọn RAM / Mở Hệ Thống & RAM", "Flush RAM / Open System & RAM", "清理内存 / 系统与内存").to_string(),
            action: HitCmd::JumpToSystemTab,
        });
        let dev_lbl = if self.settings.is_dev_mode() {
            self.tr("Tắt chế độ DEV (AI & DEV)", "Disable DEV Mode (AI & DEV)", "关闭 DEV 模式")
        } else {
            self.tr("Bật chế độ DEV (AI & DEV)", "Enable DEV Mode (AI & DEV)", "开启 DEV 模式")
        };
        entries.push(CmdPaletteEntry { label: dev_lbl.to_string(), action: HitCmd::ToggleDevMode });
        super::widgets::filter_cmd_entries(entries, &self.cmd_palette_query)
    }
}

#[cfg(test)]
mod tests {
    use super::compute_sidebar_nav_layout;
    use crate::ui::theme::DpiScale;

    #[test]
    fn sidebar_nav_fits_above_footer_at_960x620() {
        for dpi in [1.0_f32, 1.25] {
            let s = DpiScale(dpi);
            for dev_mode in [false, true] {
                for collapsed in [false, true] {
                    let lay = compute_sidebar_nav_layout(620, dev_mode, collapsed, s);
                    assert!(lay.nav_bottom <= lay.footer_top - s.dp(8), "overflow dpi={dpi} dev={dev_mode} col={collapsed}");
                }
            }
        }
    }
}
