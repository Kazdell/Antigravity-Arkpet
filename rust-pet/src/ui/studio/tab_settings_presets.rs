use serde_json::{Map, Value};

use crate::core::i18n::I18nStore;
use crate::core::settings::PetSettings;
use crate::platform::gfx::{fill_rr, fill_rr_border, stroke_top_rim, RectI};
use crate::ui::theme::{
    DpiScale, ACCENT_RING, ACCENT_SOFT_BG, ACCENT_SOFT_FG, BG_BTN, BG_BTN_HOV, BG_INSET,
    BG_SURFACE, BORDER_SUBTLE, INK_MUTED, INK_PRIMARY, INK_SECONDARY, RAD_CARD, RAD_CTRL,
    ROW_H_DP, TOP_RIM,
};

use super::widgets::BtnTone;
use super::{HitCmd, StudioWindow};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::studio) enum SettingsPreset {
    FocusGaming,
    LivelySquad,
    EcoLaptop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::ui::studio) enum SettingsFilter {
    #[default]
    Basic,
    Advanced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::studio) struct SettingsCardHeights {
    pub top_bar_h: i32,
    pub hdr_h: i32,
    pub row_h: i32,
    pub hud_h: i32,
    pub ide_h: i32,
    pub perf_h: i32,
    pub pc_h: i32,
    pub adv_phys_h: i32,
    pub adv_ai_h: i32,
}

/// Single layout formula shared by `draw_tab_settings` and `settings_user_title_rects`.
pub(in crate::ui::studio) fn compute_settings_card_heights(
    sc: DpiScale,
    hud_off: bool,
    is_ollama: bool,
    hk_failed: bool,
) -> SettingsCardHeights {
    let top_bar_h = sc.dp(54 + 8 + 30 + 12);
    let hdr_h = sc.dp(42);
    let row_h = sc.dp(ROW_H_DP).max(30);
    let pad_b = sc.dp(12);
    let kicker_h = sc.dp(22);
    let hud_rows = if hud_off { 6 } else { 8 };
    let hud_h = hdr_h + row_h * hud_rows + pad_b;
    let ide_h = hdr_h + row_h * 5 + sc.dp(46) + pad_b + if hk_failed { sc.dp(30) } else { 0 };
    let perf_h = hdr_h + row_h * 8 + pad_b;
    let pc_rows = if is_ollama { 3 } else { 4 };
    let pc_h = hdr_h + row_h * pc_rows + pad_b;
    let adv_phys_h = hdr_h + kicker_h + row_h * 5 + pad_b;
    let adv_ai_h = hdr_h + kicker_h * 2 + row_h * 7 + pad_b;
    SettingsCardHeights {
        top_bar_h,
        hdr_h,
        row_h,
        hud_h,
        ide_h,
        perf_h,
        pc_h,
        adv_phys_h,
        adv_ai_h,
    }
}

/// Returns the preset matching the current `PetSettings`, if any.
pub(in crate::ui::studio) fn active_matching_preset(s: &PetSettings) -> Option<SettingsPreset> {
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

/// Applies a 1-click settings preset in place and returns the camelCase JSON patch map
/// for `StudioAction::ApplySettingsPatch`.
pub(in crate::ui::studio) fn apply_settings_preset(
    settings: &mut PetSettings,
    preset: SettingsPreset,
) -> Map<String, Value> {
    let mut patch = Map::new();
    match preset {
        SettingsPreset::FocusGaming => {
            settings.translucent_on_hover = true;
            settings.ghost_mode = false;
            settings.static_idle = false;
            settings.fps_mode = "eco".to_string();
            settings.auto_hide_fullscreen = true;
            settings.social_frequency = "calm".to_string();
            settings.sound_alert = false;
            patch.insert("translucentOnHover".into(), Value::from(true));
            patch.insert("ghostMode".into(), Value::from(false));
            patch.insert("staticIdle".into(), Value::from(false));
            patch.insert("fpsMode".into(), Value::from("eco"));
            patch.insert("autoHideFullscreen".into(), Value::from(true));
            patch.insert("socialFrequency".into(), Value::from("calm"));
            patch.insert("soundAlert".into(), Value::from(false));
        }
        SettingsPreset::LivelySquad => {
            settings.translucent_on_hover = false;
            settings.ghost_mode = false;
            settings.static_idle = false;
            settings.fps_mode = "60".to_string();
            settings.free_roam = true;
            settings.window_physics = true;
            settings.social_frequency = "lively".to_string();
            patch.insert("translucentOnHover".into(), Value::from(false));
            patch.insert("ghostMode".into(), Value::from(false));
            patch.insert("staticIdle".into(), Value::from(false));
            patch.insert("fpsMode".into(), Value::from("60"));
            patch.insert("freeRoam".into(), Value::from(true));
            patch.insert("windowPhysics".into(), Value::from(true));
            patch.insert("socialFrequency".into(), Value::from("lively"));
        }
        SettingsPreset::EcoLaptop => {
            settings.static_idle = false;
            settings.fps_mode = "eco".to_string();
            settings.pet_opacity = 85;
            settings.show_shadow = false;
            settings.companion_scale = 80;
            patch.insert("staticIdle".into(), Value::from(false));
            patch.insert("fpsMode".into(), Value::from("eco"));
            patch.insert("petOpacity".into(), Value::from(85u8));
            patch.insert("showShadow".into(), Value::from(false));
            patch.insert("companionScale".into(), Value::from(80u8));
        }
    }
    patch
}

impl StudioWindow {
    pub(super) fn draw_stepper_row(
        &mut self,
        row: RectI,
        clip: RectI,
        label: &str,
        value_txt: &str,
        minus_cmd: HitCmd,
        plus_cmd: HitCmd,
    ) {
        if row.y < clip.y + 2 || row.y + row.h > clip.y + clip.h - 2 {
            return;
        }
        let sc = self.dpi_scale;
        let btn_w = sc.dp(26);
        let btn_h = sc.dp(26).min(row.h - sc.dp(4));
        let by = row.y + (row.h - btn_h) / 2;
        let val_w = sc.dp(62);
        let gap = sc.dp(4);
        let plus_r = RectI::new(row.x + row.w - btn_w - sc.dp(12), by, btn_w, btn_h);
        let val_x = plus_r.x - val_w - gap;
        let minus_r = RectI::new(val_x - btn_w - gap, by, btn_w, btn_h);
        let lbl_tr = self.truncate(self.font_small, label, (minus_r.x - row.x - sc.dp(20)).max(40));
        let (_, lh) = self.measure(self.font_small, &lbl_tr);
        self.draw_text_clipped(
            self.font_small,
            &lbl_tr,
            row.x + sc.dp(14),
            row.y + (row.h - lh) / 2,
            INK_PRIMARY,
            clip,
        );
        self.draw_pill_btn(&minus_r, "-", BtnTone::Secondary, None);
        self.zone(minus_r, minus_cmd);
        let (vw, vh) = self.measure(self.font_mono, value_txt);
        self.draw_text_clipped(
            self.font_mono,
            value_txt,
            val_x + (val_w - vw) / 2,
            row.y + (row.h - vh) / 2,
            INK_PRIMARY,
            clip,
        );
        self.draw_pill_btn(&plus_r, "+", BtnTone::Secondary, None);
        self.zone(plus_r, plus_cmd);
    }

    /// Full-width 3-card Preset strip + 2-mode Basic/Advanced segmented bar at the top of Settings.
    pub(super) fn draw_settings_top_bar(&mut self, area: RectI, clip: RectI) {
        let sc = self.dpi_scale;
        let strip_h = sc.dp(54);
        let active = active_matching_preset(&self.settings);
        if area.y + strip_h > clip.y && area.y < clip.y + clip.h {
            let gap = sc.dp(10);
            let cw = ((area.w - gap * 2) / 3).max(120);
            let items = [
                (
                    I18nStore::preset_label(&self.settings.language, "focus_gaming"),
                    self.tr("Mờ khi rê · Eco FPS · Tắt chuông", "Hover dim · Eco FPS · Mute chime", "悬停半透明 · 节能 · 静音"),
                    SettingsPreset::FocusGaming,
                ),
                (
                    I18nStore::preset_label(&self.settings.language, "lively_squad"),
                    self.tr("60 FPS · Đi tự do · Đàn sôi nổi", "60 FPS · Free roam · Lively squad", "60 FPS · 自由走动 · 活跃"),
                    SettingsPreset::LivelySquad,
                ),
                (
                    I18nStore::preset_label(&self.settings.language, "eco_laptop"),
                    self.tr("Eco FPS · Mờ 85% · Tắt bóng đổ", "Eco FPS · 85% opacity · No shadow", "节能 · 85% 透明 · 关闭阴影"),
                    SettingsPreset::EcoLaptop,
                ),
            ];
            for (i, (title, sub, preset)) in items.iter().enumerate() {
                let r = RectI::new(area.x + i as i32 * (cw + gap), area.y, cw, strip_h);
                let is_act = active == Some(*preset);
                let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
                let bg = if is_act {
                    ACCENT_SOFT_BG
                } else if hov {
                    BG_BTN_HOV
                } else {
                    BG_SURFACE
                };
                let brd = if is_act { ACCENT_RING } else { BORDER_SUBTLE };
                self.with_pm(|pm| {
                    let rf = (r.x as f32, r.y as f32, r.w as f32, r.h as f32);
                    fill_rr_border(pm, rf, sc.dpf(RAD_CARD), bg, brd);
                    if is_act {
                        stroke_top_rim(pm, rf, sc.dpf(RAD_CARD), TOP_RIM);
                    }
                });
                let t_tr = self.truncate(self.font_small, title, cw - sc.dp(24));
                let s_tr = self.truncate(self.font_badge, sub, cw - sc.dp(24));
                self.draw_text_clipped(
                    self.font_small,
                    &t_tr,
                    r.x + sc.dp(12),
                    r.y + sc.dp(10),
                    if is_act { ACCENT_SOFT_FG } else { INK_PRIMARY },
                    clip,
                );
                self.draw_text_clipped(
                    self.font_badge,
                    &s_tr,
                    r.x + sc.dp(12),
                    r.y + sc.dp(30),
                    INK_MUTED,
                    clip,
                );
                self.zone(r, HitCmd::ApplySettingsPreset(*preset));
            }
        }

        let fy = area.y + strip_h + sc.dp(8);
        let fh = sc.dp(30);
        if fy + fh > clip.y && fy < clip.y + clip.h {
            let seg_w = sc.dp(224).min(area.w);
            let seg = RectI::new(area.x, fy, seg_w, fh);
            self.with_pm(|pm| {
                fill_rr(pm, (seg.x as f32, seg.y as f32, seg.w as f32, seg.h as f32), sc.dpf(RAD_CTRL), BG_INSET);
            });
            let bw = (seg.w - sc.dp(6)) / 2;
            let modes = [
                (self.tr("Cơ bản", "Basic", "基础"), SettingsFilter::Basic),
                (self.tr("Nâng cao", "Advanced", "高级"), SettingsFilter::Advanced),
            ];
            for (i, (lbl, flt)) in modes.iter().enumerate() {
                let r = RectI::new(seg.x + sc.dp(2) + i as i32 * (bw + sc.dp(2)), seg.y + sc.dp(2), bw, seg.h - sc.dp(4));
                let on = self.settings_filter == *flt;
                let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
                if on || hov {
                    self.with_pm(|pm| {
                        let rf = (r.x as f32, r.y as f32, r.w as f32, r.h as f32);
                        fill_rr(pm, rf, sc.dpf(RAD_CTRL), if on { BG_BTN_HOV } else { BG_BTN });
                        if on {
                            stroke_top_rim(pm, rf, sc.dpf(RAD_CTRL), TOP_RIM);
                        }
                    });
                }
                let (tw, th) = self.measure(self.font_badge, lbl);
                self.draw_text_clipped(
                    self.font_badge,
                    lbl,
                    r.x + (r.w - tw) / 2,
                    r.y + (r.h - th) / 2,
                    if on { INK_PRIMARY } else { INK_SECONDARY },
                    clip,
                );
                self.zone(r, HitCmd::SetSettingsFilter(*flt));
            }
        }
    }

    pub(super) fn draw_settings_advanced_physics_card(&mut self, card: RectI, clip: RectI, row_h: i32) {
        let Some(vc) = self.draw_settings_card_box(
            card,
            clip,
            self.tr("Vật lý & Đa màn hình nâng cao", "Advanced Physics & Display", "高级物理与显示"),
        ) else {
            return;
        };
        let sc = self.dpi_scale;
        let (lx, lw) = (card.x, card.w);
        let mut cy = card.y + sc.dp(42);
        self.draw_section_kicker(RectI::new(lx, cy, lw, sc.dp(22)), vc, self.tr("VỊ TRÍ & TỈ LỆ", "POSITION & SCALE", "位置与缩放"));
        cy += sc.dp(22);
        let off = self.settings.taskbar_y_offset.clamp(-24, 24);
        let off_txt = if off > 0 { format!("+{off}px") } else { format!("{off}px") };
        self.draw_stepper_row(
            RectI::new(lx, cy, lw, row_h),
            vc,
            self.tr("Bù độ cao Taskbar", "Taskbar Y Offset", "任务栏高度微调"),
            &off_txt,
            HitCmd::AdjustTaskbarYOffset(-2),
            HitCmd::AdjustTaskbarYOffset(2),
        );
        cy += row_h;
        let cs_txt = format!("{}%", self.settings.companion_scale.clamp(75, 100));
        self.draw_stepper_row(
            RectI::new(lx, cy, lw, row_h),
            vc,
            self.tr("Tỉ lệ Companion", "Companion Scale", "副宠缩放比例"),
            &cs_txt,
            HitCmd::AdjustCompanionScale(-5),
            HitCmd::AdjustCompanionScale(5),
        );
        cy += row_h;
        for (key, lbl, val) in [
            ("snapToTaskbar", self.tr("Bám mép thanh Taskbar", "Snap to Taskbar Edge", "吸附任务栏边缘"), self.settings.snap_to_taskbar),
            ("alwaysOnTop", self.tr("Luôn nổi trên cùng (Always on Top)", "Always on Top", "始终置顶"), self.settings.always_on_top),
            ("multiMonitor", self.tr("Đi xuyên đa màn hình", "Multi-Monitor Roaming", "跨多显示器走动"), self.settings.multi_monitor),
        ] {
            self.draw_clean_toggle_row(RectI::new(lx + sc.dp(6), cy, lw - sc.dp(12), row_h), vc, lbl, val, HitCmd::ToggleSetting(key));
            cy += row_h;
        }
    }

    pub(super) fn draw_settings_advanced_ai_card(&mut self, card: RectI, clip: RectI, row_h: i32) {
        let Some(vc) = self.draw_settings_card_box(
            card,
            clip,
            self.tr("Âm thanh, Banter & Tự động hóa", "Audio, Banter & Automation", "音频、闲聊与自动化"),
        ) else {
            return;
        };
        let sc = self.dpi_scale;
        let (rx, rw) = (card.x, card.w);
        let mut cy = card.y + sc.dp(42);
        self.draw_section_kicker(RectI::new(rx, cy, rw, sc.dp(22)), vc, self.tr("ÂM THANH & BANTER", "AUDIO & BANTER", "音频与闲聊"));
        cy += sc.dp(22);
        self.draw_clean_toggle_row(
            RectI::new(rx + sc.dp(6), cy, rw - sc.dp(12), row_h),
            vc,
            self.tr("Phản hồi nhịp nhạc nền", "Music Beat Reactivity", "音乐节拍互动"),
            self.settings.music_react_enabled,
            HitCmd::ToggleSetting("musicReactEnabled"),
        );
        cy += row_h;
        if cy >= vc.y + 2 && cy + row_h <= vc.y + vc.h - 2 {
            let bw = sc.dp(126);
            let bh = sc.dp(26).min(row_h - sc.dp(4));
            let br = RectI::new(rx + rw - bw - sc.dp(12), cy + (row_h - bh) / 2, bw, bh);
            let lbl = self.tr("Nguồn nhịp âm thanh", "Audio Beat Source", "音频节拍来源");
            let (_, lh) = self.measure(self.font_small, lbl);
            self.draw_text_clipped(self.font_small, lbl, rx + sc.dp(14), cy + (row_h - lh) / 2, INK_PRIMARY, vc);
            let mode_lbl = if self.settings.audio_beat_mode.eq_ignore_ascii_case("wasapi") { "WASAPI Loopback" } else { "GSMTC (Nhẹ)" };
            self.draw_pill_btn(&br, mode_lbl, BtnTone::Secondary, None);
            self.zone(br, HitCmd::ToggleSetting("audioBeatModeCycle"));
        }
        cy += row_h;
        self.draw_clean_toggle_row(
            RectI::new(rx + sc.dp(6), cy, rw - sc.dp(12), row_h),
            vc,
            self.tr("Phát thoại cục bộ (Voice Line)", "Local Operator Voice Lines", "本地角色语音"),
            self.settings.voice_enabled,
            HitCmd::ToggleSetting("voiceEnabled"),
        );
        cy += row_h;
        self.draw_clean_toggle_row(
            RectI::new(rx + sc.dp(6), cy, rw - sc.dp(12), row_h),
            vc,
            self.tr("AI Banter nền chu kỳ thưa", "Ambient AI Banter", "后台轻量 AI 闲聊"),
            self.settings.ai_banter_enabled,
            HitCmd::ToggleSetting("aiBanterEnabled"),
        );
        cy += row_h;
        if cy >= vc.y + 2 && cy + row_h <= vc.y + vc.h - 2 {
            let bw = sc.dp(92);
            let bh = sc.dp(26).min(row_h - sc.dp(4));
            let br = RectI::new(rx + rw - bw - sc.dp(12), cy + (row_h - bh) / 2, bw, bh);
            let lbl = self.tr("Chu kỳ AI Banter", "AI Banter Interval", "AI 闲聊间隔");
            let (_, lh) = self.measure(self.font_small, lbl);
            self.draw_text_clipped(self.font_small, lbl, rx + sc.dp(14), cy + (row_h - lh) / 2, INK_PRIMARY, vc);
            let txt = format!("{}m", self.settings.banter_interval_mins.max(5));
            self.draw_pill_btn(&br, &txt, BtnTone::Secondary, None);
            self.zone(br, HitCmd::ToggleSetting("banterIntervalCycle"));
        }
        cy += row_h;
        self.draw_section_kicker(RectI::new(rx, cy, rw, sc.dp(22)), vc, "GEMINI HANDOFF");
        cy += sc.dp(22);
        for (key, lbl, val) in [
            ("geminiAutoPaste", self.tr("Tự dán prompt vào Gemini App", "Auto-paste into Gemini App", "自动粘贴到 Gemini App"), self.settings.gemini_auto_paste),
            ("geminiAutoSubmit", self.tr("Tự nhấn gửi trong Gemini App", "Auto-submit in Gemini App", "在 Gemini App 中自动发送"), self.settings.gemini_auto_submit),
        ] {
            self.draw_clean_toggle_row(RectI::new(rx + sc.dp(6), cy, rw - sc.dp(12), row_h), vc, lbl, val, HitCmd::ToggleSetting(key));
            cy += row_h;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings_filter_defaults_to_basic_two_modes() {
        assert_eq!(SettingsFilter::default(), SettingsFilter::Basic);
        assert_ne!(SettingsFilter::Basic, SettingsFilter::Advanced);
    }

    #[test]
    fn test_active_matching_preset_reflects_live_settings() {
        let mut s = PetSettings::default();
        assert_eq!(active_matching_preset(&s), None);
        let _ = apply_settings_preset(&mut s, SettingsPreset::FocusGaming);
        assert_eq!(active_matching_preset(&s), Some(SettingsPreset::FocusGaming));
        s.sound_alert = true;
        assert_eq!(active_matching_preset(&s), None);

        let mut s2 = PetSettings::default();
        let _ = apply_settings_preset(&mut s2, SettingsPreset::LivelySquad);
        assert_eq!(active_matching_preset(&s2), Some(SettingsPreset::LivelySquad));

        let mut s3 = PetSettings::default();
        let _ = apply_settings_preset(&mut s3, SettingsPreset::EcoLaptop);
        assert_eq!(active_matching_preset(&s3), Some(SettingsPreset::EcoLaptop));
    }

    #[test]
    fn test_compute_settings_card_heights_contextual_disclosure() {
        let sc = DpiScale::DEFAULT;
        let full = compute_settings_card_heights(sc, false, false, false);
        let hud_off = compute_settings_card_heights(sc, true, false, false);
        let ollama = compute_settings_card_heights(sc, false, true, false);
        assert!(hud_off.hud_h < full.hud_h);
        assert_eq!(full.hud_h - hud_off.hud_h, full.row_h * 2);
        assert!(ollama.pc_h < full.pc_h);
        assert_eq!(full.pc_h - ollama.pc_h, full.row_h);
    }

    #[test]
    fn test_legacy_settings_json_deserializes_with_defaults() {
        let parsed: PetSettings = serde_json::from_str(
            r#"{"petId":"char_002_amiya","staticIdle":true,"ghostMode":true,"translucentOnHover":false}"#,
        )
        .expect("legacy settings.json must deserialize");
        assert_eq!(parsed.pet_id, "char_002_amiya");
        assert!(parsed.static_idle);
        assert!(parsed.ghost_mode);
        assert!(!parsed.translucent_on_hover);
    }
}