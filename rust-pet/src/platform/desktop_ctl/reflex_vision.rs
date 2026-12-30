//! Ultra-fast local vision primitives on BGRA ROI slices (Sub-Plan 14C, < 2-5ms/frame).
//!
//! Pure Rust, zero per-frame allocations on the hot path via reusable `VisionScratch`.

use super::CaptureRect;

/// Reusable scratch buffers for zero-alloc hot-path color blob clustering.
#[derive(Default)]
pub struct VisionScratch {
    buckets: Vec<BucketAcc>,
    visited: Vec<bool>,
    stack: Vec<usize>,
}

#[derive(Clone, Copy, Default)]
struct BucketAcc {
    sum_x: u64,
    sum_y: u64,
    count: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct ColorBlobSpec {
    pub target_rgb: [u8; 3],
    pub tolerance: u8,
    pub stride: u32,
    pub min_area_px: u32,
    pub max_area_px: u32,
    pub sort_by_area: bool,
}

impl Default for ColorBlobSpec {
    fn default() -> Self {
        Self {
            target_rgb: [255, 64, 64],
            tolerance: 36,
            stride: 2,
            min_area_px: 16,
            max_area_px: 200_000,
            sort_by_area: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlobHit {
    pub cx: i32,
    pub cy: i32,
    pub area: u32,
    pub dist_to_center: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiffRegionHit {
    pub changed_pct: f64,
    pub changed_px: u32,
    pub bbox: Option<CaptureRect>,
    pub cx: i32,
    pub cy: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemplateHit {
    pub x: u32,
    pub y: u32,
    pub cx: i32,
    pub cy: i32,
    pub sad: u64,
}

/// Finds color blobs in a BGRA ROI slice using coarse grid bucketing (stride 1 or 2).
pub fn find_color_blobs(
    bgra: &[u8],
    width: u32,
    height: u32,
    spec: &ColorBlobSpec,
    scratch: &mut VisionScratch,
) -> Vec<BlobHit> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || bgra.len() < w.saturating_mul(h).saturating_mul(4) {
        return Vec::new();
    }
    let stride = spec.stride.clamp(1, 2) as usize;
    let cell = 32usize;
    let gx = w.div_ceil(cell);
    let gy = h.div_ceil(cell);
    let total_cells = gx.saturating_mul(gy);
    scratch.buckets.clear();
    scratch.buckets.resize(total_cells, BucketAcc::default());

    let [tr, tg, tb] = spec.target_rgb;
    let tol = spec.tolerance;
    let px_weight = (stride * stride) as u32;

    let mut y = 0usize;
    while y < h {
        let row_off = y * w * 4;
        let cy_idx = (y / cell) * gx;
        let mut x = 0usize;
        while x < w {
            let off = row_off + x * 4;
            let b = bgra[off];
            let g = bgra[off + 1];
            let r = bgra[off + 2];
            if r.abs_diff(tr) <= tol && g.abs_diff(tg) <= tol && b.abs_diff(tb) <= tol {
                let bidx = cy_idx + (x / cell);
                let acc = &mut scratch.buckets[bidx];
                acc.sum_x += (x as u64) * u64::from(px_weight);
                acc.sum_y += (y as u64) * u64::from(px_weight);
                acc.count = acc.count.saturating_add(px_weight);
            }
            x += stride;
        }
        y += stride;
    }

    // Merge 8-connected non-empty grid cells into blobs reusing scratch buffers (zero per-frame alloc).
    scratch.visited.clear();
    scratch.visited.resize(total_cells, false);
    scratch.stack.clear();
    let mut hits = Vec::new();
    let mid_x = (width as f64) * 0.5;
    let mid_y = (height as f64) * 0.5;
    let max_area = spec.max_area_px.max(spec.min_area_px);

    for idx in 0..total_cells {
        if scratch.visited[idx] || scratch.buckets[idx].count == 0 {
            continue;
        }
        scratch.visited[idx] = true;
        scratch.stack.clear();
        scratch.stack.push(idx);
        let mut sum_x = 0u64;
        let mut sum_y = 0u64;
        let mut area = 0u32;

        while let Some(cur) = scratch.stack.pop() {
            let acc = scratch.buckets[cur];
            sum_x += acc.sum_x;
            sum_y += acc.sum_y;
            area = area.saturating_add(acc.count);
            let cx_g = cur % gx;
            let cy_g = cur / gx;
            for dy in -1isize..=1 {
                let ny = cy_g as isize + dy;
                if ny < 0 || ny >= gy as isize {
                    continue;
                }
                for dx in -1isize..=1 {
                    let nx = cx_g as isize + dx;
                    if nx < 0 || nx >= gx as isize {
                        continue;
                    }
                    let nidx = (ny as usize) * gx + (nx as usize);
                    if !scratch.visited[nidx] && scratch.buckets[nidx].count > 0 {
                        scratch.visited[nidx] = true;
                        scratch.stack.push(nidx);
                    }
                }
            }
        }
        if area >= spec.min_area_px && area <= max_area && area > 0 {
            let cx = (sum_x / u64::from(area)) as i32;
            let cy = (sum_y / u64::from(area)) as i32;
            let dx = f64::from(cx) - mid_x;
            let dy = f64::from(cy) - mid_y;
            hits.push(BlobHit {
                cx,
                cy,
                area,
                dist_to_center: (dx * dx + dy * dy).sqrt(),
            });
        }
    }

    if spec.sort_by_area {
        hits.sort_by_key(|a| std::cmp::Reverse(a.area));
    } else {
        hits.sort_by(|a, b| a.dist_to_center.total_cmp(&b.dist_to_center));
    }
    hits
}

/// Computes changed bounding box, center, and percentage between two consecutive BGRA ROI frames.
pub fn diff_region(
    prev_bgra: &[u8],
    curr_bgra: &[u8],
    width: u32,
    height: u32,
    threshold: u8,
) -> DiffRegionHit {
    let w = width as usize;
    let h = height as usize;
    let px_total = w.saturating_mul(h);
    if px_total == 0 || prev_bgra.len() < px_total * 4 || curr_bgra.len() < px_total * 4 {
        return DiffRegionHit { changed_pct: 0.0, changed_px: 0, bbox: None, cx: 0, cy: 0 };
    }
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut changed = 0u32;

    for y in 0..h {
        let row = y * w * 4;
        for x in 0..w {
            let o = row + x * 4;
            if prev_bgra[o].abs_diff(curr_bgra[o]) > threshold
                || prev_bgra[o + 1].abs_diff(curr_bgra[o + 1]) > threshold
                || prev_bgra[o + 2].abs_diff(curr_bgra[o + 2]) > threshold
            {
                changed = changed.saturating_add(1);
                if x < min_x { min_x = x; }
                if y < min_y { min_y = y; }
                if x > max_x { max_x = x; }
                if y > max_y { max_y = y; }
            }
        }
    }
    if changed == 0 {
        return DiffRegionHit { changed_pct: 0.0, changed_px: 0, bbox: None, cx: 0, cy: 0 };
    }
    let bw = (max_x - min_x + 1) as u32;
    let bh = (max_y - min_y + 1) as u32;
    let bbox = CaptureRect::new(min_x as i32, min_y as i32, bw, bh);
    DiffRegionHit {
        changed_pct: f64::from(changed) * 100.0 / (px_total as f64),
        changed_px: changed,
        bbox: Some(bbox),
        cx: bbox.x + (bbox.width / 2) as i32,
        cy: bbox.y + (bbox.height / 2) as i32,
    }
}

/// Small template matching (<= 48x48) using Sum of Absolute Differences (SAD) with early-exit.
pub fn match_template_sad(
    bgra: &[u8],
    width: u32,
    height: u32,
    tpl_bgra: &[u8],
    tw: u32,
    th: u32,
    max_sad: u64,
) -> Option<TemplateHit> {
    if tw == 0 || th == 0 || tw > 48 || th > 48 || tw > width || th > height {
        return None;
    }
    let w = width as usize;
    let h = height as usize;
    let tw_u = tw as usize;
    let th_u = th as usize;
    let frame_bytes = w.checked_mul(h).and_then(|n| n.checked_mul(4))?;
    let tpl_bytes = tw_u.checked_mul(th_u).and_then(|n| n.checked_mul(4))?;
    if bgra.len() < frame_bytes || tpl_bgra.len() < tpl_bytes {
        return None;
    }

    let max_x = w - tw_u;
    let max_y = h - th_u;
    let mut best: Option<TemplateHit> = None;
    let mut best_sad = max_sad;

    let eval_exact = |x: usize, y: usize, limit: u64| -> Option<u64> {
        let mut sad = 0u64;
        for ty in 0..th_u {
            let s_row = (y + ty) * w * 4 + x * 4;
            let t_row = ty * tw_u * 4;
            for tx in 0..tw_u {
                let so = s_row + tx * 4;
                let to = t_row + tx * 4;
                sad += u64::from(bgra[so].abs_diff(tpl_bgra[to]))
                    + u64::from(bgra[so + 1].abs_diff(tpl_bgra[to + 1]))
                    + u64::from(bgra[so + 2].abs_diff(tpl_bgra[to + 2]));
                if sad > limit {
                    return None;
                }
            }
        }
        Some(sad)
    };

    // P5-19: Coarse-to-fine search when template >= 12x12 and search space is large.
    // Fallback to exact stride-1 scan for small templates (min(tw, th) < 12) or tiny ROIs.
    let min_t = tw_u.min(th_u);
    let coarse_stride = if min_t >= 24 && max_x >= 16 && max_y >= 16 {
        4usize
    } else if min_t >= 12 && max_x >= 8 && max_y >= 8 {
        2usize
    } else {
        1usize
    };

    if coarse_stride == 1 {
        for y in 0..=max_y {
            for x in 0..=max_x {
                if let Some(sad) = eval_exact(x, y, best_sad) {
                    best_sad = sad;
                    best = Some(TemplateHit {
                        x: x as u32,
                        y: y as u32,
                        cx: (x + tw_u / 2) as i32,
                        cy: (y + th_u / 2) as i32,
                        sad,
                    });
                    if sad == 0 {
                        return best;
                    }
                }
            }
        }
        return best;
    }

    // P5-19: Coarse-to-fine with inline 1px refine + early-exit so hits return immediately
    // while worst-case misses stay ~18x faster than brute-force.
    let slack = (tw_u * th_u) as u64 * 4;
    let mut coarse_limit = (max_sad / 2).saturating_add(slack);
    let rad = coarse_stride.saturating_sub(1);
    let mut y = 0usize;
    loop {
        let mut x = 0usize;
        loop {
            let mut csad = 0u64;
            'ctpl: for ty in (0..th_u).step_by(2) {
                let s_row = (y + ty) * w * 4 + x * 4;
                let t_row = ty * tw_u * 4;
                for tx in (0..tw_u).step_by(2) {
                    let so = s_row + tx * 4;
                    let to = t_row + tx * 4;
                    csad += u64::from(bgra[so].abs_diff(tpl_bgra[to]))
                        + u64::from(bgra[so + 1].abs_diff(tpl_bgra[to + 1]))
                        + u64::from(bgra[so + 2].abs_diff(tpl_bgra[to + 2]));
                    if csad > coarse_limit {
                        break 'ctpl;
                    }
                }
            }
            if csad <= coarse_limit {
                let x0 = x.saturating_sub(rad);
                let y0 = y.saturating_sub(rad);
                let x1 = (x + rad).min(max_x);
                let y1 = (y + rad).min(max_y);
                for ry in y0..=y1 {
                    for rx in x0..=x1 {
                        if let Some(sad) = eval_exact(rx, ry, best_sad) {
                            best_sad = sad;
                            best = Some(TemplateHit {
                                x: rx as u32,
                                y: ry as u32,
                                cx: (rx + tw_u / 2) as i32,
                                cy: (ry + th_u / 2) as i32,
                                sad,
                            });
                            if sad == 0 {
                                return best;
                            }
                            coarse_limit = coarse_limit.min((best_sad / 2).saturating_add(slack));
                        }
                    }
                }
            }
            if x == max_x {
                break;
            }
            x = (x + coarse_stride).min(max_x);
        }
        if y == max_y {
            break;
        }
        y = (y + coarse_stride).min(max_y);
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint_rect_bgra(buf: &mut [u8], w: u32, x0: u32, y0: u32, rw: u32, rh: u32, rgb: [u8; 3]) {
        for y in y0..(y0 + rh) {
            for x in x0..(x0 + rw) {
                let o = ((y * w + x) * 4) as usize;
                buf[o] = rgb[2];
                buf[o + 1] = rgb[1];
                buf[o + 2] = rgb[0];
                buf[o + 3] = 255;
            }
        }
    }

    #[test]
    fn test_14c_find_color_blobs_accuracy_noise_filter_and_empty() {
        let (w, h) = (160u32, 120u32);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        // Target blob centered at (80, 60) with 20x20 area (400px)
        paint_rect_bgra(&mut buf, w, 70, 50, 20, 20, [250, 40, 40]);
        // Tiny 2x2 noise speck (4px) should be filtered out by min_area_px = 32
        paint_rect_bgra(&mut buf, w, 10, 10, 2, 2, [250, 40, 40]);

        let spec = ColorBlobSpec {
            target_rgb: [255, 40, 40],
            tolerance: 15,
            stride: 2,
            min_area_px: 32,
            max_area_px: 5_000,
            sort_by_area: false,
        };
        let mut scratch = VisionScratch::default();
        let hits = find_color_blobs(&buf, w, h, &spec, &mut scratch);
        assert_eq!(hits.len(), 1);
        assert!((hits[0].cx - 79).abs() <= 1, "cx={}", hits[0].cx);
        assert!((hits[0].cy - 59).abs() <= 1, "cy={}", hits[0].cy);

        let empty = find_color_blobs(&vec![0u8; (w * h * 4) as usize], w, h, &spec, &mut scratch);
        assert!(empty.is_empty());
    }

    #[test]
    fn test_14c_diff_region_and_template_sad() {
        let (w, h) = (64u32, 64u32);
        let prev = vec![10u8; (w * h * 4) as usize];
        let mut curr = prev.clone();
        paint_rect_bgra(&mut curr, w, 20, 30, 8, 8, [220, 200, 50]);

        let diff = diff_region(&prev, &curr, w, h, 20);
        assert_eq!(diff.changed_px, 64);
        assert_eq!(diff.bbox, Some(CaptureRect::new(20, 30, 8, 8)));
        assert_eq!((diff.cx, diff.cy), (24, 34));

        let mut tpl = vec![0u8; (8 * 8 * 4) as usize];
        paint_rect_bgra(&mut tpl, 8, 0, 0, 8, 8, [220, 200, 50]);
        let hit = match_template_sad(&curr, w, h, &tpl, 8, 8, 100).expect("template hit");
        assert_eq!((hit.x, hit.y, hit.sad), (20, 30, 0));
        assert!(match_template_sad(&prev, w, h, &tpl, 8, 8, 100).is_none());
    }
}
