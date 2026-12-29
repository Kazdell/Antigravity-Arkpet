//! 5-10 minute RAM & Commit Pressure sparkline renderer (auto Y-scale + area fill).

use tiny_skia::{Color, LineCap, LineJoin, Paint, PathBuilder, Stroke, StrokeDash, Transform};

use crate::core::sys_health::{compute_commit_pct, history_min_max_latest};
use crate::platform::gfx::{fill_circle, fill_rr_border, RectI};
use crate::ui::studio::StudioWindow;
use crate::ui::theme::ThemePalette;

fn compute_sparkline_y_range(points: &[(u8, u8)], cur_load: u8, cur_commit: u8) -> (u8, u8) {
    let (mut min_v, mut max_v) = (cur_load.min(cur_commit), cur_load.max(cur_commit));
    for &(l, c) in points {
        min_v = min_v.min(l).min(c);
        max_v = max_v.max(l).max(c);
    }
    let mut lo = (min_v.saturating_sub(10) / 10) * 10;
    let mut hi = (max_v.saturating_add(10).min(100).div_ceil(10)) * 10;
    if hi.saturating_sub(lo) < 20 {
        let mid = ((lo as u16 + hi as u16) / 2).clamp(10, 90) as u8;
        lo = mid.saturating_sub(10);
        hi = (mid.saturating_add(10)).min(100);
    }
    (lo, hi.max(lo.saturating_add(10)))
}

impl StudioWindow {
    /// Draws the RAM load + commit pressure sparkline (auto Y-axis, area fill, live dots) inside Card 1.
    pub(super) fn draw_sys_sparkline(&mut self, x: i32, y: i32, w: i32, clip: RectI, p: ThemePalette) {
        let s = self.dpi_scale;
        let plot = RectI::new(x, y, w, s.dp(140));
        let used_thresh = self.settings.ram_alert_used_pct.clamp(50, 95);
        let commit_thresh = self.settings.ram_alert_commit_pct.clamp(60, 98);
        let commit_used_mb = self.sys_tab.snapshot.ram.commit_used_mb;
        let commit_limit_mb = self.sys_tab.snapshot.ram.commit_limit_mb;
        let commit_pct = compute_commit_pct(&self.sys_tab.snapshot.ram);
        let cur_load = self.sys_tab.snapshot.ram.load_pct;
        let left_txt = match history_min_max_latest(self.sys_tab.history.iter().copied()) {
            Some((lo, hi, now_p)) => format!("Min {lo}% · Now {now_p}% · Peak {hi}%"),
            None => format!("Min {cur_load}% · Now {cur_load}% · Peak {cur_load}%"),
        };
        let points: Vec<(u8, u8)> = self
            .sys_tab
            .history
            .iter()
            .map(|r| (r.load_pct, r.commit_pct))
            .collect();
        let (y_lo, y_hi) = compute_sparkline_y_range(&points, cur_load, commit_pct);
        let y_span = (y_hi - y_lo).max(1) as f32;

        let intersects = plot.y + plot.h > clip.y
            && plot.y < clip.y + clip.h
            && plot.x + plot.w > clip.x
            && plot.x < clip.x + clip.w;
        if intersects {
            let rad = s.dpf(5.0);
            let axis_w = s.dp(36);
            let pad_y = s.dpf(8.0);
            let pad_r = s.dpf(8.0);
            let ix = (plot.x + axis_w) as f32;
            let iy = plot.y as f32 + pad_y;
            let iw = ((plot.x + plot.w) as f32 - pad_r - ix).max(8.0);
            let ih = (plot.h as f32 - pad_y * 2.0).max(8.0);
            let y_for = |pct: u8| -> f32 {
                let norm = ((pct as f32 - y_lo as f32) / y_span).clamp(0.0, 1.0);
                iy + ih * (1.0 - norm)
            };
            self.with_pm(|pm| {
                fill_rr_border(
                    pm,
                    (plot.x as f32, plot.y as f32, plot.w as f32, plot.h as f32),
                    rad,
                    p.bg_base,
                    p.border_subtle,
                );

                // 5 horizontal grid lines spanning [y_lo, y_hi]
                for step_i in 0..=4 {
                    let frac = step_i as f32 / 4.0;
                    let gy = iy + ih * frac;
                    let mut gpb = PathBuilder::new();
                    gpb.move_to(ix, gy);
                    gpb.line_to(ix + iw, gy);
                    if let Some(path) = gpb.finish() {
                        let paint = Paint {
                            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(
                                p.border_subtle[0],
                                p.border_subtle[1],
                                p.border_subtle[2],
                                105,
                            )),
                            anti_alias: false,
                            ..Default::default()
                        };
                        let stroke = Stroke { width: 1.0, ..Default::default() };
                        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                    }
                }

                // Dashed warning threshold lines when visible within current Y-range
                for (thr, col, alpha) in [
                    (used_thresh, p.status_warn, 145u8),
                    (commit_thresh, p.status_danger, 130u8),
                ] {
                    if thr < y_lo || thr > y_hi {
                        continue;
                    }
                    let ty = y_for(thr);
                    let mut pb = PathBuilder::new();
                    pb.move_to(ix, ty);
                    pb.line_to(ix + iw, ty);
                    if let Some(path) = pb.finish() {
                        let paint = Paint {
                            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(
                                col[0], col[1], col[2], alpha,
                            )),
                            anti_alias: true,
                            ..Default::default()
                        };
                        let stroke = Stroke {
                            width: 1.0,
                            dash: StrokeDash::new(vec![4.0, 3.0], 0.0),
                            ..Default::default()
                        };
                        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                    }
                }

                // Soft translucent area fill beneath RAM % line
                if !points.is_empty() {
                    let mut fpb = PathBuilder::new();
                    let bot_y = iy + ih;
                    if points.len() == 1 {
                        let py = y_for(points[0].0);
                        fpb.move_to(ix, bot_y);
                        fpb.line_to(ix, py);
                        fpb.line_to(ix + iw, py);
                        fpb.line_to(ix + iw, bot_y);
                    } else {
                        let denom = (points.len() - 1) as f32;
                        fpb.move_to(ix, bot_y);
                        for (i, (load_p, _)) in points.iter().copied().enumerate() {
                            fpb.line_to(ix + (i as f32 / denom) * iw, y_for(load_p));
                        }
                        fpb.line_to(ix + iw, bot_y);
                    }
                    fpb.close();
                    if let Some(path) = fpb.finish() {
                        let paint = Paint {
                            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(
                                p.accent[0], p.accent[1], p.accent[2], 36,
                            )),
                            anti_alias: true,
                            ..Default::default()
                        };
                        pm.fill_path(&path, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
                    }
                }

                // Commit % warn line, then RAM % primary accent line + live endpoint dots
                let series: [(bool, [u8; 4], f32, f32); 2] = [
                    (true, p.status_warn, 1.5, 2.5),
                    (false, p.accent, 2.2, 3.2),
                ];
                for (is_commit, col, width, dot_r) in series {
                    if points.is_empty() {
                        continue;
                    }
                    let mut spb = PathBuilder::new();
                    let last_y = if points.len() == 1 {
                        let v = if is_commit { points[0].1 } else { points[0].0 };
                        let py = y_for(v);
                        spb.move_to(ix, py);
                        spb.line_to(ix + iw, py);
                        py
                    } else {
                        let denom = (points.len() - 1) as f32;
                        let mut ly = iy;
                        for (i, (load_p, c_p)) in points.iter().copied().enumerate() {
                            let px = ix + (i as f32 / denom) * iw;
                            let v = if is_commit { c_p } else { load_p };
                            let py = y_for(v);
                            ly = py;
                            if i == 0 {
                                spb.move_to(px, py);
                            } else {
                                spb.line_to(px, py);
                            }
                        }
                        ly
                    };
                    if let Some(path) = spb.finish() {
                        let paint = Paint {
                            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(
                                col[0], col[1], col[2], col[3],
                            )),
                            anti_alias: true,
                            ..Default::default()
                        };
                        let stroke = Stroke {
                            width,
                            line_cap: LineCap::Round,
                            line_join: LineJoin::Round,
                            ..Default::default()
                        };
                        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                    }
                    fill_circle(pm, ix + iw, last_y, s.dpf(dot_r), col);
                }
            });

            // Y-axis percentage labels & threshold captions
            for step_i in 0..=4 {
                let frac = step_i as f32 / 4.0;
                let val = (y_hi as f32 - frac * y_span).round() as u8;
                let lbl = format!("{val}%");
                let (lw, lh) = self.measure(self.font_badge, &lbl);
                let gy = (iy + ih * frac).round() as i32;
                self.draw_text_clipped(
                    self.font_badge,
                    &lbl,
                    plot.x + axis_w - lw - s.dp(5),
                    gy - lh / 2,
                    p.ink_muted,
                    clip,
                );
            }
            for (thr, col) in [(used_thresh, p.status_warn), (commit_thresh, p.status_danger)] {
                if thr >= y_lo && thr <= y_hi {
                    let lbl = format!("{thr}%");
                    let (lw, lh) = self.measure(self.font_badge, &lbl);
                    let ty = y_for(thr).round() as i32 - lh - 1;
                    self.draw_text_clipped(
                        self.font_badge,
                        &lbl,
                        (ix + iw) as i32 - lw - s.dp(2),
                        ty.max(plot.y + 2),
                        col,
                        clip,
                    );
                }
            }
        }

        let stats_y = y + plot.h + s.dp(5);
        self.with_pm(|pm| {
            fill_circle(pm, x as f32 + s.dpf(4.0), stats_y as f32 + s.dpf(7.0), s.dpf(3.0), p.accent);
        });
        let legend_left = format!("RAM % · {left_txt}");
        self.draw_text_clipped(self.font_mono, &legend_left, x + s.dp(12), stats_y, p.ink_secondary, clip);

        let c_used_g = commit_used_mb as f64 / 1024.0;
        let c_lim_g = commit_limit_mb as f64 / 1024.0;
        let right_txt = format!("Commit {c_used_g:.1} / {c_lim_g:.1} GB ({commit_pct}%)");
        let (rw, _) = self.measure(self.font_mono, &right_txt);
        let r_col = if commit_pct >= commit_thresh {
            p.status_danger
        } else {
            p.status_warn
        };
        let rx_txt = x + w - rw;
        self.with_pm(|pm| {
            fill_circle(pm, rx_txt as f32 - s.dpf(8.0), stats_y as f32 + s.dpf(7.0), s.dpf(3.0), r_col);
        });
        self.draw_text_clipped(self.font_mono, &right_txt, rx_txt, stats_y, r_col, clip);
    }
}

#[cfg(test)]
mod tests {
    use super::compute_sparkline_y_range;

    #[test]
    fn sparkline_y_range_zooms_tightly_for_small_fluctuations() {
        let pts = vec![(54, 57), (58, 56), (62, 59)];
        assert_eq!(compute_sparkline_y_range(&pts, 62, 59), (40, 80));
    }

    #[test]
    fn sparkline_y_range_spans_full_for_wide_swings() {
        let pts = vec![(5, 10), (95, 88)];
        assert_eq!(compute_sparkline_y_range(&pts, 95, 88), (0, 100));
    }
}
