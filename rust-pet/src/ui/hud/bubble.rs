use super::*;

pub(super) const MAX_BUBBLE_W_DP: i32 = 236;

pub(super) fn bubble_max_box_w(canvas_w: u32, scale: DpiScale) -> i32 {
    let avail = (canvas_w as i32 - scale.dp(12)).max(scale.dp(64));
    avail.min(scale.dp(MAX_BUBBLE_W_DP))
}

impl HudRenderer {
    pub fn draw_speech_bubble(
        &mut self,
        rgba: &mut [u8],
        csize: (u32, u32),
        text: &str,
        anchor: (f32, f32),
        scale: DpiScale,
    ) {
        let (w, h) = csize;
        let (anchor_x, bottom_y) = anchor;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        self.ensure_fonts(scale);
        let max_box_w = bubble_max_box_w(w, scale);
        let pad_x = scale.dp(12);
        let max_line_w = max_box_w - pad_x * 2;
        let lines = wrap_bubble_lines(&self.mask, self.font_bubble, trimmed, max_line_w);
        if lines.is_empty() {
            return;
        }

        let mut max_lw = 0i32;
        let mut line_h = 0i32;
        let mut line_widths = Vec::with_capacity(lines.len());
        for line in &lines {
            let (lw, lh) = self.mask.measure_wide(self.font_bubble, &to_wide(line));
            max_lw = max_lw.max(lw);
            line_h = line_h.max(lh);
            line_widths.push(lw);
        }
        let line_gap = scale.dp(2);
        let total_text_h = if lines.len() >= 2 {
            line_h * 2 + line_gap
        } else {
            line_h
        };

        let bw = (max_lw + pad_x * 2).clamp(scale.dp(64), max_box_w) as f32;
        let bh = (total_text_h + scale.dp(12)).max(scale.dp(26)) as f32;
        let bx = (anchor_x - bw * 0.5).clamp(6.0, (w as f32 - bw - 6.0).max(6.0));
        let tail_h = scale.dpf(6.0);
        let max_by = (h as f32 - bh - tail_h - 4.0).max(4.0);
        let by = (bottom_y - bh - tail_h).clamp(4.0, max_by);

        let bubble_bg = [
            crate::ui::theme::BG_SURFACE[0],
            crate::ui::theme::BG_SURFACE[1],
            crate::ui::theme::BG_SURFACE[2],
            242,
        ];
        if let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) {
            let r = scale.dpf(crate::ui::theme::RAD_CARD).min(bw * 0.5).min(bh * 0.5);
            let k = r * KAPPA;
            let tail_half = scale.dpf(5.5);
            let tip_min = bx + r + tail_half + 1.0;
            let tip_max = bx + bw - r - tail_half - 1.0;
            let tip_x = if tip_min <= tip_max {
                anchor_x.clamp(tip_min, tip_max)
            } else {
                bx + bw * 0.5
            };
            let tail_y = by + bh + tail_h;

            let mut pb = PathBuilder::new();
            pb.move_to(bx + r, by);
            pb.line_to(bx + bw - r, by);
            pb.cubic_to(bx + bw - r + k, by, bx + bw, by + r - k, bx + bw, by + r);
            pb.line_to(bx + bw, by + bh - r);
            pb.cubic_to(
                bx + bw,
                by + bh - r + k,
                bx + bw - r + k,
                by + bh,
                bx + bw - r,
                by + bh,
            );
            pb.line_to(tip_x + tail_half, by + bh);
            pb.line_to(tip_x, tail_y);
            pb.line_to(tip_x - tail_half, by + bh);
            pb.line_to(bx + r, by + bh);
            pb.cubic_to(bx + r - k, by + bh, bx, by + bh - r + k, bx, by + bh - r);
            pb.line_to(bx, by + r);
            pb.cubic_to(bx, by + r - k, bx + r - k, by, bx + r, by);
            pb.close();

            if let Some(path) = pb.finish() {
                let mut fill = Paint::default();
                fill.set_color(Color::from_rgba8(
                    bubble_bg[0],
                    bubble_bg[1],
                    bubble_bg[2],
                    bubble_bg[3],
                ));
                fill.anti_alias = true;
                pm.fill_path(&path, &fill, FillRule::Winding, Transform::identity(), None);

                let mut border = Paint::default();
                border.set_color(Color::from_rgba8(
                    crate::ui::theme::BORDER_CONTROL[0],
                    crate::ui::theme::BORDER_CONTROL[1],
                    crate::ui::theme::BORDER_CONTROL[2],
                    230,
                ));
                border.anti_alias = true;
                let st = Stroke {
                    width: 1.1,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pm.stroke_path(&path, &border, &st, Transform::identity(), None);
            }
        }

        let start_y = by + (bh - total_text_h as f32) * 0.5;
        for (idx, (line, &lw)) in lines.iter().zip(line_widths.iter()).enumerate() {
            let tx = (bx + (bw - lw as f32) * 0.5).round() as i32;
            let ty = (start_y + (idx as f32) * (line_h + line_gap) as f32).round() as i32;
            self.mask.draw_text(
                rgba,
                (w as usize, h as usize),
                self.font_bubble,
                line,
                (tx, ty),
                INK_PRIMARY,
            );
        }
    }
}

pub fn wrap_bubble_lines(
    mask: &GdiTextMask,
    font: HFONT,
    text: &str,
    max_line_w: i32,
) -> Vec<String> {
    wrap_bubble_lines_measured(
        text,
        max_line_w,
        |s| mask.measure_wide(font, &to_wide(s)).0,
        |s, mw| mask.truncate(font, s, mw),
    )
}

pub(super) fn wrap_bubble_lines_measured<M, T>(
    text: &str,
    max_line_w: i32,
    mut measure_w: M,
    mut truncate: T,
) -> Vec<String>
where
    M: FnMut(&str) -> i32,
    T: FnMut(&str, i32) -> String,
{
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let joined = words.join(" ");
    if measure_w(&joined) <= max_line_w {
        return vec![joined];
    }
    if words.len() == 1 {
        return vec![truncate(&joined, max_line_w)];
    }

    let mut best_balanced: Option<(usize, i32, String, String)> = None;
    let mut longest_fit_idx: Option<usize> = None;

    for i in 1..words.len() {
        let l1 = words[..i].join(" ");
        let w1 = measure_w(&l1);
        if w1 > max_line_w {
            break;
        }
        longest_fit_idx = Some(i);
        let l2 = words[i..].join(" ");
        let w2 = measure_w(&l2);
        if w2 <= max_line_w {
            let diff = (w1 - w2).abs();
            let replace = match &best_balanced {
                Some((_, best_diff, _, _)) => diff < *best_diff,
                None => true,
            };
            if replace {
                best_balanced = Some((i, diff, l1, l2));
            }
        }
    }

    if let Some((_, _, l1, l2)) = best_balanced {
        return vec![l1, l2];
    }

    if let Some(idx) = longest_fit_idx {
        let l1 = words[..idx].join(" ");
        let l2 = truncate(&words[idx..].join(" "), max_line_w);
        return vec![l1, l2];
    }

    let l1 = truncate(words[0], max_line_w);
    let l2 = truncate(&words[1..].join(" "), max_line_w);
    vec![l1, l2]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bubble_max_box_w_caps_at_max_dp_and_fits_small_high_dpi_canvas() {
        let s1 = DpiScale::from_dpi(96);
        assert_eq!(bubble_max_box_w(60, s1), s1.dp(64));
        assert_eq!(bubble_max_box_w(100, s1), 100 - s1.dp(12));
        assert_eq!(bubble_max_box_w(200, s1), 200 - s1.dp(12));
        assert_eq!(bubble_max_box_w(480, s1), s1.dp(MAX_BUBBLE_W_DP));
        assert_eq!(bubble_max_box_w(800, s1), s1.dp(MAX_BUBBLE_W_DP));

        let s15 = DpiScale::from_dpi(144);
        assert_eq!(bubble_max_box_w(160, s15), 160 - s15.dp(12));
        assert_eq!(bubble_max_box_w(900, s15), s15.dp(MAX_BUBBLE_W_DP));

        let s2 = DpiScale::from_dpi(192);
        assert_eq!(bubble_max_box_w(200, s2), 200 - s2.dp(12));
        assert!(bubble_max_box_w(200, s2) < s2.dp(120));
    }
}

