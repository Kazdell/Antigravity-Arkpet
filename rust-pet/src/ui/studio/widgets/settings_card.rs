//! Windows 11 PowerToys-style `SettingsCard` & `SettingsExpander` header primitives.
//! Enforces DESIGN.md v2.2.1 Zero Colored Borders/Stripes (`1px border_subtle` + `bg_surface0`).

#![allow(dead_code)]

use crate::platform::gfx::{fill_rr_border, RectI};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::RAD_CARD;

use super::super::{HitCmd, StudioWindow};

#[derive(Debug, Clone, Copy)]
pub(in crate::ui::studio) struct SettingsCardSpec<'a> {
    pub icon: Option<IconKind>,
    pub title: &'a str,
    pub caption: Option<&'a str>,
}

impl StudioWindow {
    /// Draws a neutral settings card (`bg_surface0` + `1px border_subtle`, radius `RAD_CARD`)
    /// with optional left icon, truncated title + optional `DEMO` pill, optional caption line,
    /// and returns the right-aligned trailing control rect of width `trailing_w`.
    pub(in crate::ui::studio) fn draw_settings_card(
        &mut self,
        rect: RectI,
        spec: &SettingsCardSpec<'_>,
        trailing_w: i32,
    ) -> RectI {
        let sc = self.dpi_scale;
        let p = self.palette();
        let pad_x = sc.dp(12);
        let tw_clamped = trailing_w.max(0).min((rect.w - pad_x * 2).max(0));
        let trail_x = rect.x + rect.w - pad_x - tw_clamped;
        let trail_rect = RectI::new(trail_x, rect.y, tw_clamped, rect.h);

        let hov = rect.contains(self.hover_pt.0, self.hover_pt.1);
        let fill = if hov { p.bg_surface1 } else { p.bg_surface0 };
        let rad = sc.dpf(RAD_CARD);
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32),
                rad,
                fill,
                p.border_subtle,
            );
            if let Some(ico) = spec.icon {
                let cx = rect.x as f32 + pad_x as f32 + sc.dpf(8.0);
                let cy = rect.y as f32 + rect.h as f32 * 0.5;
                draw_icon(pm, ico, cx, cy, sc.dpf(15.0), p.ink_secondary);
            }
        });

        let text_x = rect.x + pad_x + if spec.icon.is_some() { sc.dp(26) } else { 0 };
        let text_max_w = (trail_x - text_x - sc.dp(10)).max(sc.dp(40));
        let title_tr = self.truncate(self.font_body, spec.title, text_max_w);
        let (_, title_h) = self.measure(self.font_body, &title_tr);

        let has_cap = spec.caption.is_some_and(|c| !c.is_empty());
        let title_y = if has_cap {
            rect.y + ((rect.h - title_h - sc.dp(16)) / 2).max(sc.dp(4))
        } else {
            rect.y + (rect.h - title_h) / 2
        };
        self.draw_text_clipped(self.font_body, &title_tr, text_x, title_y, p.ink_primary, rect);

        if let Some(cap) = spec.caption.filter(|c| !c.is_empty()) {
            let cap_max_w = (trail_x - text_x - sc.dp(10)).max(sc.dp(40));
            let cap_tr = self.truncate(self.font_small, cap, cap_max_w);
            let cap_y = title_y + title_h + sc.dp(2);
            self.draw_text_clipped(self.font_small, &cap_tr, text_x, cap_y, p.ink_muted, rect);
        }

        trail_rect
    }

    /// Draws a clickable `SettingsExpander` header reusing `draw_settings_card`,
    /// painting a neutral chevron indicator (`▸`/`▾`) and registering `cmd` on `rect`.
    pub(in crate::ui::studio) fn draw_settings_expander_header(
        &mut self,
        rect: RectI,
        spec: &SettingsCardSpec<'_>,
        expanded: bool,
        cmd: HitCmd,
    ) -> RectI {
        let sc = self.dpi_scale;
        let p = self.palette();
        let trail = self.draw_settings_card(rect, spec, sc.dp(24));
        let cx = trail.x as f32 + trail.w as f32 * 0.5;
        let cy = trail.y as f32 + trail.h as f32 * 0.5;
        self.with_pm(|pm| {
            draw_icon(pm, IconKind::Chevron(expanded), cx, cy, sc.dpf(12.0), p.ink_secondary);
        });
        self.zone(rect, cmd);
        trail
    }
}
