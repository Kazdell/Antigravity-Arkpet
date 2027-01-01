//! Lightweight bottom-right `ToastHost` queue (max 3 stacked toasts, neutral card + `StatusBadge`).

use std::time::{Duration, Instant};

use crate::platform::gfx::{fill_rr_border, RectI};
use crate::ui::theme::RAD_CARD;

use super::status_badge::BadgeTone;
use super::super::{HitCmd, StudioWindow, STATUSBAR_H};

const MAX_TOASTS: usize = 3;

pub(in crate::ui::studio) use super::overlay_state::ToastMsg;

impl StudioWindow {
pub(in crate::ui::studio) fn push_toast(queue: &mut Vec<ToastMsg>, tone: BadgeTone, text: String) {
    let ttl_secs = match tone {
        BadgeTone::Danger => 5,
        _ => 4,
    };
    if queue.len() >= MAX_TOASTS {
        queue.remove(0);
    }
    queue.push(ToastMsg {
        tone,
        text,
        expires_at: Instant::now() + Duration::from_secs(ttl_secs),
    });
}

pub(in crate::ui::studio) fn prune_expired_toasts(queue: &mut Vec<ToastMsg>, now: Instant) -> bool {
    let before = queue.len();
    queue.retain(|item| now < item.expires_at);
    queue.len() != before
}

    /// Draws up to 3 active toasts stacked from the bottom-right corner above the status bar.
    pub(in crate::ui::studio) fn draw_toast_host(&mut self) {
        let now = Instant::now();
        Self::prune_expired_toasts(&mut self.overlay.toasts, now);
        if self.overlay.toasts.is_empty() {
            return;
        }
        let toasts = self.overlay.toasts.clone();
        let sc = self.dpi_scale;
        let p = self.palette();
        let toast_w = sc.dp(340).min((self.win_w - sc.dp(32)).max(sc.dp(180)));
        let toast_h = sc.dp(36);
        let gap = sc.dp(8);
        let right_margin = sc.dp(16);
        let mut cur_y = self.win_h - sc.dp(STATUSBAR_H) - sc.dp(12) - toast_h;
        let rad = sc.dpf(RAD_CARD);

        for (idx, msg) in toasts.iter().enumerate().rev().take(MAX_TOASTS) {
            if cur_y < sc.dp(48) {
                continue;
            }
            let rect = RectI::new(self.win_w - right_margin - toast_w, cur_y, toast_w, toast_h);
            self.with_pm(|pm| {
                fill_rr_border(
                    pm,
                    (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32),
                    rad,
                    p.bg_surface0,
                    p.border_subtle,
                );
            });
            let bx = rect.x + sc.dp(10);
            let by = rect.y + (rect.h - sc.dp(20)) / 2;
            let bw = self.draw_status_badge(bx, by, msg.tone, "");
            let tx = bx + bw + sc.dp(8);
            let max_tw = (rect.x + rect.w - tx - sc.dp(10)).max(sc.dp(40));
            let trunc = self.truncate(self.font_small, &msg.text, max_tw);
            let (_, th) = self.measure(self.font_small, &trunc);
            self.draw_text_clipped(
                self.font_small,
                &trunc,
                tx,
                rect.y + (rect.h - th) / 2,
                p.ink_primary,
                rect,
            );
            self.zone(rect, HitCmd::DismissToast(idx));
            cur_y -= toast_h + gap;
        }
    }
}
