//! Opt-in Layout Debug Inspector overlay (disabled by default; toggled via `Ctrl+Shift+I` in U1).

#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, Ordering};

use crate::platform::gfx::{fill_rr, stroke_rr, RectI};
use crate::ui::theme::{with_alpha, RAD_GRID};

use super::super::StudioWindow;

static LAYOUT_DEBUG_ENABLED: AtomicBool = AtomicBool::new(false);

impl StudioWindow {
pub(in crate::ui::studio) fn is_layout_debug_enabled() -> bool {
    LAYOUT_DEBUG_ENABLED.load(Ordering::Relaxed)
}

fn set_layout_debug_enabled(enabled: bool) {
    LAYOUT_DEBUG_ENABLED.store(enabled, Ordering::Relaxed);
}

pub(in crate::ui::studio) fn toggle_layout_debug() -> bool {
    !LAYOUT_DEBUG_ENABLED.fetch_xor(true, Ordering::Relaxed)
}
}

#[derive(Debug, Clone, Copy)]
pub(in crate::ui::studio) struct DebugBox {
    pub rect: RectI,
    pub tag: &'static str,
}

impl StudioWindow {
    /// Paints `1px` bounding boxes and `WxH` (`dp`) labels when layout debug mode is active.
    pub(in crate::ui::studio) fn draw_layout_debug_overlay(&mut self, boxes: &[DebugBox]) {
        if !Self::is_layout_debug_enabled() || boxes.is_empty() {
            return;
        }
        let scale = self.dpi_scale.0.max(1.0);
        let p = self.palette();
        let stroke_col = with_alpha(p.accent, 210);
        let chip_bg = with_alpha(p.bg_crust, 225);

        for b in boxes {
            if b.rect.w <= 0 || b.rect.h <= 0 {
                continue;
            }
            let w_dp = (b.rect.w as f32 / scale).round() as i32;
            let h_dp = (b.rect.h as f32 / scale).round() as i32;
            let lbl = format!("{} {}x{}", b.tag, w_dp, h_dp);
            let (tw, th) = self.measure(self.font_mono, &lbl);
            let pad = self.dpi_scale.dp(3);
            let chip_w = (tw + pad * 2).min(b.rect.w.max(tw + pad * 2));
            let chip_h = th + pad;
            let r = b.rect;
            self.with_pm(|pm| {
                stroke_rr(
                    pm,
                    (r.x as f32, r.y as f32, r.w as f32, r.h as f32),
                    RAD_GRID,
                    1.0,
                    stroke_col,
                );
                fill_rr(
                    pm,
                    (r.x as f32, r.y as f32, chip_w as f32, chip_h as f32),
                    RAD_GRID,
                    chip_bg,
                );
            });
            self.draw_text(self.font_mono, &lbl, r.x + pad, r.y + pad / 2, p.ink_primary);
        }
    }
}
