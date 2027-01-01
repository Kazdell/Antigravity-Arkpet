//! Accessible `StatusBadge` (always dot + text label; never color-only).

#![allow(dead_code)]

use crate::platform::gfx::{fill_circle, fill_rr_border};
use crate::ui::theme::{ThemePalette, RAD_CTRL};

use super::super::StudioWindow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::studio) enum BadgeTone {
    Ok,
    Warn,
    Danger,
    Muted,
}

impl StudioWindow {
    fn badge_tone_colors(tone: BadgeTone, p: &ThemePalette) -> ([u8; 4], [u8; 4], [u8; 4]) {
        match tone {
            BadgeTone::Ok => (p.ok_soft_bg, p.status_ok, p.status_ok),
            BadgeTone::Warn => (p.warn_soft_bg, p.status_warn, p.status_warn),
            BadgeTone::Danger => (p.danger_soft_bg, p.status_danger, p.status_danger),
            BadgeTone::Muted => (p.bg_surface1, p.ink_muted, p.ink_muted),
        }
    }

    const fn badge_tone_fallback_label(tone: BadgeTone) -> &'static str {
        match tone {
            BadgeTone::Ok => "OK",
            BadgeTone::Warn => "WARN",
            BadgeTone::Danger => "ERR",
            BadgeTone::Muted => "IDLE",
        }
    }

    /// Draws a compact pill badge with a leading status dot and mandatory text label.
    /// Returns the total painted pixel width.
    pub(in crate::ui::studio) fn draw_status_badge(
        &mut self,
        x: i32,
        y: i32,
        tone: BadgeTone,
        label: &str,
    ) -> i32 {
        let sc = self.dpi_scale;
        let p = self.palette();
        let text = if label.trim().is_empty() { Self::badge_tone_fallback_label(tone) } else { label };
        let (tw, th) = self.measure(self.font_badge, text);
        let pad_x = sc.dp(8);
        let dot_r = sc.dpf(3.0);
        let dot_gap = sc.dp(6);
        let h = (th + sc.dp(6)).max(sc.dp(20));
        let w = pad_x + sc.dp(6) + dot_gap + tw + pad_x;
        let (bg, dot_col, fg_col) = Self::badge_tone_colors(tone, &p);
        let rad = sc.dpf(RAD_CTRL);
        self.with_pm(|pm| {
            fill_rr_border(pm, (x as f32, y as f32, w as f32, h as f32), rad, bg, p.border_subtle);
            let cx = x as f32 + pad_x as f32 + dot_r;
            let cy = y as f32 + h as f32 * 0.5;
            fill_circle(pm, cx, cy, dot_r, dot_col);
        });
        let tx = x + pad_x + sc.dp(6) + dot_gap;
        let ty = y + (h - th) / 2;
        self.draw_text(self.font_badge, text, tx, ty, fg_col);
        w
    }
}
