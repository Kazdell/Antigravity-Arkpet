use super::*;

const ROOT_BONE_CSTR: &[u8] = b"root\0";
type AnimBoundsCache = OnceLock<Mutex<HashMap<(String, String), (f32, f32, f32, f32)>>>;
static ANIM_BOUNDS_CACHE: AnimBoundsCache = OnceLock::new();

impl SpinePlayer {
    pub fn set_grab_tilt_deg(&mut self, tilt_screen_deg: f32) {
        if self.handle.is_null() || !tilt_screen_deg.is_finite() || tilt_screen_deg.abs() < 0.05 {
            self.grab_tilt_deg = 0.0;
        } else {
            self.grab_tilt_deg = tilt_screen_deg;
        }
    }

    pub fn last_render_bbox(&self) -> Option<(usize, usize, usize, usize)> {
        self.last_render_bbox
    }

    fn grab_tilt_deg(&self) -> f32 {
        if self.handle.is_null() {
            0.0
        } else {
            self.grab_tilt_deg
        }
    }

    #[cfg(test)]
    pub fn ideal_aspect(&self) -> f32 {
        self.vis_aspect
    }

    pub(super) fn fit_view_size(&self, bw: f32, bh: f32, avail_aspect: f32) -> f32 {
        let a = avail_aspect.max(1.0);
        let eff_h = bh.max(self.base_vis_h);
        let eff_w = bw.max(self.base_vis_w);
        eff_h.max(eff_w / a).max(80.0) * 1.24
    }

    pub(super) fn scan_alpha_bbox(probe_buf: &[u8], probe_sz: usize, thresh: u8) -> Option<(usize, usize, usize, usize)> {
        let (mut px0, mut py0, mut px1, mut py1) = (probe_sz, probe_sz, 0usize, 0usize);
        for y in 0..probe_sz {
            let row = &probe_buf[y * probe_sz * 4..(y + 1) * probe_sz * 4];
            for x in 0..probe_sz {
                if row[x * 4 + 3] >= thresh {
                    px0 = px0.min(x);
                    py0 = py0.min(y);
                    px1 = px1.max(x);
                    py1 = py1.max(y);
                }
            }
        }
        (px1 >= px0 && py1 >= py0).then_some((px0, py0, px1, py1))
    }

    pub(super) fn probe_visible_bounds_current(&self, probe_buf: &mut Vec<u8>) -> Option<(f32, f32, f32, f32)> {
        let mut b = [0.0f32; 4];
        unsafe { sp38_get_bounds(self.handle, b.as_mut_ptr()) };
        if b[2] <= 1.0 || b[3] <= 1.0 {
            return None;
        }
        const PROBE_SZ: usize = 96;
        let rcx = b[0] + b[2] * 0.5;
        let rcy = b[1] + b[3] * 0.5;
        let rvs = b[2].max(b[3]).max(80.0) * 1.12;
        let need = PROBE_SZ * PROBE_SZ * 4;
        if probe_buf.len() != need {
            probe_buf.resize(need, 0);
        }
        unsafe {
            sp38_render(
                self.handle,
                probe_buf.as_mut_ptr(),
                PROBE_SZ as c_int,
                PROBE_SZ as c_int,
                rcx,
                rcy,
                rvs,
                0,
            );
        }
        let scale = (PROBE_SZ as f32) / rvs;
        let half = (PROBE_SZ as f32) * 0.5;
        for thresh in [16u8, 4u8] {
            if let Some((px0, py0, px1, py1)) = Self::scan_alpha_bbox(probe_buf, PROBE_SZ, thresh) {
                let vx0 = rcx + ((px0 as f32) - 0.5 - half) / scale;
                let vx1 = rcx + ((px1 as f32) + 1.5 - half) / scale;
                let vy1 = rcy - ((py0 as f32) - 0.5 - half) / scale;
                let vy0 = rcy - ((py1 as f32) + 1.5 - half) / scale;
                return Some((vx0, vy0, (vx1 - vx0).max(20.0), (vy1 - vy0).max(20.0)));
            }
        }
        None
    }

    pub(super) fn try_measure_anim_bounds(&self, anim_name: &str) -> Option<(f32, f32, f32, f32)> {
        let cache_key = (self.ark_key.clone(), anim_name.to_string());
        if let Ok(map) = ANIM_BOUNDS_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
            if let Some(&b) = map.get(&cache_key) {
                return Some(b);
            }
        }
        let c_name = CString::new(anim_name).ok()?;
        let raw_dur = unsafe { sp38_anim_duration(self.handle, c_name.as_ptr()) };
        let dur = if raw_dur > 0.05 { raw_dur.max(0.2) } else { 1.2 };
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut probe_buf = Vec::new();

        unsafe {
            sp38_clear_tracks(self.handle);
            sp38_set_anim(self.handle, 0, c_name.as_ptr(), 1);
        }
        let mut prev_t = 0.0f32;
        for frac in [0.02f32, 0.14, 0.26, 0.38, 0.50, 0.62, 0.74, 0.86, 0.96] {
            let target_t = (dur * frac).max(0.01);
            unsafe {
                sp38_update(self.handle, (target_t - prev_t).max(0.001));
            }
            prev_t = target_t;
            if let Some(b) = self.probe_visible_bounds_current(&mut probe_buf) {
                min_x = min_x.min(b.0);
                min_y = min_y.min(b.1);
                max_x = max_x.max(b.0 + b.2);
                max_y = max_y.max(b.1 + b.3);
            }
        }
        let res = (max_x > min_x && max_y > min_y)
            .then(|| (min_x, min_y, (max_x - min_x).max(80.0), (max_y - min_y).max(80.0)));
        if let Some(b) = res {
            if let Ok(mut map) = ANIM_BOUNDS_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
                map.insert(cache_key, b);
            }
        }
        res
    }

    pub(super) fn measure_anim_bounds(&self, anim_name: &str) -> (f32, f32, f32, f32) {
        self.try_measure_anim_bounds(anim_name).unwrap_or((
            self.idle_cam.0 - self.base_vis_w * 0.5,
            self.idle_by,
            self.base_vis_w,
            self.base_vis_h,
        ))
    }

    pub(super) fn apply_ik_mixes(&self, spec: &CompiledCustomClip) {
        for (cn, val) in &spec.ik_mix {
            unsafe { sp38_set_ik_mix(self.handle, cn.as_ptr(), *val) };
        }
    }

    pub(super) fn apply_transform_mixes(&self, spec: &CompiledCustomClip) {
        for (cn, cfg) in &spec.transform_mix {
            unsafe {
                sp38_set_transform_mix(
                    self.handle,
                    cn.as_ptr(),
                    cfg.rot.unwrap_or(0.0),
                    cfg.tr.unwrap_or(0.0),
                    c_int::from(cfg.rot.is_some()),
                    c_int::from(cfg.tr.is_some()),
                );
            }
        }
    }

    pub(super) fn apply_bone_overrides(&self, spec: &CompiledCustomClip, phase_tau: f32) {
        for (cn, cfg) in &spec.bones {
            apply_bone_override(self.handle, cn, cfg, phase_tau);
        }
    }

    pub(super) fn apply_custom_pose(&self, spec: &CompiledCustomClip, u_norm: f32) {
        let Some(c_base) = spec.base_anim.as_ref() else { return };
        let raw_dur = unsafe { sp38_anim_duration(self.handle, c_base.as_ptr()) };
        let base_dur = if raw_dur > 0.05 { raw_dur } else { 1.2 };
        let base_start = spec.base_time_start.unwrap_or(0.2);
        let base_speed = spec.base_time_speed.unwrap_or(0.25);
        let clip_dur = spec.duration.unwrap_or(1.4);
        let tri = if u_norm <= 0.5 { u_norm * 2.0 } else { (1.0 - u_norm) * 2.0 };
        let t = (base_start + tri * (base_dur * 0.45).min(clip_dur * base_speed)).max(0.001);

        unsafe { sp38_sample_pose(self.handle, c_base.as_ptr(), t) };
        self.apply_ik_mixes(spec);
        self.apply_transform_mixes(spec);
        self.apply_bone_overrides(spec, std::f32::consts::TAU * u_norm);
        unsafe { sp38_update_world(self.handle) };
    }

    pub(super) fn clamp_clip_camera(&self, bounds: (f32, f32, f32, f32), raw_vs: f32, avail_aspect: f32, max_vs_mul: f32) -> (f32, f32, f32) {
        let base_vs = self.fit_view_size(self.base_vis_w, self.base_vis_h, avail_aspect);
        let vs = raw_vs.min(base_vs * max_vs_mul);
        self.anchor_camera_to_bounds(bounds, vs, avail_aspect)
    }

    pub(super) fn anchor_camera_to_bounds(&self, bounds: (f32, f32, f32, f32), vs: f32, avail_aspect: f32) -> (f32, f32, f32) {
        let (bx, by, bw, bh) = bounds;
        let mut cx = bx + bw * 0.5;
        let mut cy = by + bh * 0.5;

        // Keep feet inside the lower viewport and core body near idle_cx when effects/weapons expand beyond vs.
        let usable_h = vs * 0.96;
        if bh > usable_h {
            let idle_in_y = self.idle_by >= by - self.base_vis_h && self.idle_by <= by + bh;
            let anchor_by = if idle_in_y {
                by.max(self.idle_by - self.base_vis_h * 0.12)
            } else {
                by
            };
            cy = (anchor_by + vs * 0.48).min(by + bh * 0.5);
        }
        let usable_w = vs * avail_aspect.max(1.0) * 0.96;
        if bw > usable_w && self.idle_cam.0 >= bx && self.idle_cam.0 <= bx + bw {
            let min_cx = bx + usable_w * 0.5;
            let max_cx = bx + bw - usable_w * 0.5;
            if min_cx <= max_cx {
                cx = self.idle_cam.0.clamp(min_cx, max_cx);
            }
        }
        (cx, cy, vs)
    }

    pub(super) fn measure_custom_bounds(&mut self, spec: &CompiledCustomClip) -> Option<(f32, f32, f32, f32)> {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut probe_buf = Vec::new();
        for frac in [0.0f32, 0.25, 0.5, 0.75] {
            self.apply_custom_pose(spec, frac);
            if let Some(b) = self.probe_visible_bounds_current(&mut probe_buf) {
                min_x = min_x.min(b.0);
                min_y = min_y.min(b.1);
                max_x = max_x.max(b.0 + b.2);
                max_y = max_y.max(b.1 + b.3);
            }
        }
        (max_x > min_x && max_y > min_y).then(|| {
            (min_x, min_y, (max_x - min_x).max(80.0), (max_y - min_y).max(80.0))
        })
    }

    pub(super) fn resolve_clip_target(&self, clip: &str) -> (bool, String) {
        if self.custom_clips.contains_key(clip) {
            return (true, String::new());
        }
        let anim = if let Some(raw) = clip.strip_prefix("raw:") {
            if self.clip_cstrings.contains_key(raw) {
                raw.to_string()
            } else {
                self.clip_map.get("idle").cloned().unwrap_or_default()
            }
        } else {
            self.clip_map
                .get(clip)
                .or_else(|| self.clip_map.get("idle"))
                .cloned()
                .unwrap_or_default()
        };
        (false, anim)
    }

    pub(super) fn get_clip_world_bounds(&mut self, clip: &str, anim: &str, is_custom: bool) -> (f32, f32, f32, f32) {
        if !is_custom {
            if let Some(&b) = self.clip_world_bounds.get(anim) {
                return b;
            }
        }
        let key = if is_custom { format!("custom:{clip}") } else { anim.to_string() };
        if let Some(&b) = self.clip_world_bounds.get(&key) {
            return b;
        }
        let bounds = if !is_custom {
            self.measure_anim_bounds(anim)
        } else if let Some(spec) = self.custom_clips.get(clip).cloned() {
            self.measure_custom_bounds(&spec).unwrap_or((
                self.idle_cam.0 - self.base_vis_w * 0.5,
                self.idle_by,
                self.base_vis_w,
                self.base_vis_h,
            ))
        } else {
            (
                self.idle_cam.0 - self.base_vis_w * 0.5,
                self.idle_by,
                self.base_vis_w,
                self.base_vis_h,
            )
        };
        self.clip_world_bounds.insert(key, bounds);
        bounds
    }

    pub(super) fn get_camera_with_cap(&mut self, clip: &str, anim: &str, is_custom: bool, avail_aspect: f32, max_vs_mul: f32) -> (f32, f32, f32) {
        let bucket = (avail_aspect.max(1.0) * 10.0).round() as i32;
        let cap_bucket = (max_vs_mul * 100.0).round() as i32;
        let base_key = if is_custom { format!("custom:{clip}") } else { anim.to_string() };
        let cam_key = format!("{base_key}@{bucket}@{cap_bucket}");
        if let Some(&c) = self.clip_cams.get(&cam_key) {
            return c;
        }
        let bounds = self.get_clip_world_bounds(clip, anim, is_custom);
        let vs = self.fit_view_size(bounds.2, bounds.3, avail_aspect);
        let cam = if !is_custom && clip == "idle" {
            (bounds.0 + bounds.2 * 0.5, bounds.1 + bounds.3 * 0.5, vs)
        } else {
            self.clamp_clip_camera(bounds, vs, avail_aspect, max_vs_mul)
        };
        self.clip_cams.insert(cam_key, cam);
        cam
    }

    #[cfg(test)]
    pub(super) fn get_camera(&mut self, clip: &str, anim: &str, is_custom: bool, avail_aspect: f32) -> (f32, f32, f32) {
        self.get_camera_with_cap(clip, anim, is_custom, avail_aspect, 1.05)
    }

    pub fn clip_aspect(&mut self, clip: &str) -> f32 {
        let (is_custom, anim) = self.resolve_clip_target(clip);
        if !is_custom && anim.is_empty() {
            return self.vis_aspect;
        }
        let (_, _, bw, bh) = self.get_clip_world_bounds(clip, &anim, is_custom);
        (bw / bh.max(1.0)).clamp(self.vis_aspect, 2.2)
    }

    pub fn desktop_canvas_dims(&mut self, clip: &str, base_h: usize, max_w: usize, max_h: usize) -> (usize, usize) {
        let base_h = base_h.max(1);
        let base_aspect = self.vis_aspect.max(1.0);
        let base_vs = self.fit_view_size(self.base_vis_w, self.base_vis_h, base_aspect);
        let px_per_unit = (base_h as f32) / base_vs.max(1.0);
        let base_w = ((base_h as f32) * base_aspect).round() as usize;

        let (is_custom, anim) = self.resolve_clip_target(clip);
        if !is_custom && anim.is_empty() {
            let h = base_h.min(max_h.max(base_h));
            let w = base_w.clamp(h, max_w.max(h));
            return (w, h);
        }
        let (_, _, bw, bh) = self.get_clip_world_bounds(clip, &anim, is_custom);
        let need_h = (bh * px_per_unit * 1.14).ceil().max(base_h as f32) as usize;
        let need_w = (bw * px_per_unit * 1.14).ceil().max(base_w as f32) as usize;
        let out_h = need_h.clamp(base_h.min(max_h.max(1)), max_h.max(base_h.min(max_h.max(1))));
        let out_w = need_w.clamp(out_h, max_w.max(out_h));
        (out_w, out_h)
    }

    pub(super) fn step_anim_state(
        &mut self,
        clip: &str,
        dt: f32,
        loop_clip: bool,
        oneshot_seq: u64,
        urgent_interrupt: bool,
    ) -> Option<(String, String, bool)> {
        if self.custom_clips.contains_key(clip) {
            self.finishing_tail = false;
            if !self.in_custom_pose || self.custom_clip_key != clip {
                self.in_custom_pose = true;
                self.custom_clip_key = clip.to_string();
                self.custom_elapsed = 0.0;
            } else {
                self.custom_elapsed += dt;
            }
            if let Some(spec) = self.custom_clips.get(clip) {
                let dur = spec.duration.unwrap_or(1.4).max(0.1);
                let u_norm = (self.custom_elapsed % dur) / dur;
                self.apply_custom_pose(spec, u_norm);
            }
            return Some((clip.to_string(), String::new(), true));
        }

        let (_, anim) = self.resolve_clip_target(clip);
        if anim.is_empty() {
            self.finishing_tail = false;
            return None;
        }
        let new_oneshot = oneshot_seq != 0 && oneshot_seq != self.last_oneshot_seq;
        let urgent = urgent_interrupt || new_oneshot;
        let cur_is_action = is_action_clip(&self.current_clip_key, &self.current_anim);

        if !self.in_custom_pose
            && !self.current_anim.is_empty()
            && self.current_anim != anim
            && should_finish_current_action(
                urgent,
                cur_is_action,
                self.current_anim_dur,
                self.current_anim_elapsed,
            )
        {
            self.finishing_tail = true;
            let hold_clip = self.current_clip_key.clone();
            let hold_anim = self.current_anim.clone();
            unsafe { sp38_update(self.handle, dt) };
            self.current_anim_elapsed += dt;
            return Some((hold_clip, hold_anim, false));
        }

        self.finishing_tail = false;
        if oneshot_seq == 0 {
            self.last_oneshot_seq = 0;
        } else {
            self.last_oneshot_seq = oneshot_seq;
        }
        if self.in_custom_pose || self.current_anim != anim || self.current_loop != loop_clip || new_oneshot {
            if self.in_custom_pose {
                unsafe { sp38_clear_tracks(self.handle) };
                self.in_custom_pose = false;
                self.custom_clip_key.clear();
            }
            if let Some(ca) = self.clip_cstrings.get(&anim) {
                let adv = dt.max(0.008);
                unsafe {
                    sp38_set_anim(self.handle, 0, ca.as_ptr(), c_int::from(loop_clip));
                    sp38_update(self.handle, adv);
                }
                self.current_anim_dur = self.anim_durations.get(&anim).copied().unwrap_or(0.0);
                self.current_anim_elapsed = adv;
                self.current_anim = anim.clone();
                self.current_clip_key = clip.to_string();
                self.current_loop = loop_clip;
            }
        } else {
            unsafe { sp38_update(self.handle, dt) };
            self.current_anim_elapsed += dt;
            if self.current_loop
                && self.current_anim_dur > MIN_VALID_ANIM_DUR_SECS
                && self.current_anim_elapsed >= self.current_anim_dur
            {
                self.current_anim_elapsed %= self.current_anim_dur;
            }
        }
        Some((clip.to_string(), anim, false))
    }

    /// Steps animation by `dt` seconds and renders premultiplied RGBA into `rgba_out` (`width x height`).
    #[cfg(test)]
    pub fn step_and_render_rgba(
        &mut self,
        clip: &str,
        dt: f32,
        flip_x: bool,
        width: usize,
        height: usize,
        rgba_out: &mut Vec<u8>,
    ) {
        self.step_and_render_rgba_ex(clip, dt, flip_x, true, 0, true, width, height, rgba_out);
    }

    /// Extended render step supporting non-looping oneshots, sequence restarts, and smooth action completion.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn step_and_render_rgba_ex(
        &mut self,
        clip: &str,
        dt: f32,
        flip_x: bool,
        loop_clip: bool,
        oneshot_seq: u64,
        urgent_interrupt: bool,
        width: usize,
        height: usize,
        rgba_out: &mut Vec<u8>,
    ) {
        self.step_and_render_rgba_capped(
            clip,
            dt,
            flip_x,
            loop_clip,
            oneshot_seq,
            urgent_interrupt,
            width,
            height,
            1.05,
            rgba_out,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_and_render_rgba_capped(
        &mut self,
        clip: &str,
        dt: f32,
        flip_x: bool,
        loop_clip: bool,
        oneshot_seq: u64,
        urgent_interrupt: bool,
        width: usize,
        height: usize,
        max_vs_mul: f32,
        rgba_out: &mut Vec<u8>,
    ) {
        let Some((act_clip, act_anim, is_custom)) =
            self.step_anim_state(clip, dt, loop_clip, oneshot_seq, urgent_interrupt)
        else {
            rgba_out.fill(0);
            return;
        };
        let avail_aspect = (width.max(1) as f32 / height.max(1) as f32).max(1.0);
        let cam = self.get_camera_with_cap(&act_clip, &act_anim, is_custom, avail_aspect, max_vs_mul);

        let need = width * height * 4;
        if rgba_out.len() != need {
            rgba_out.resize(need, 0);
        }
        unsafe {
            sp38_render(
                self.handle,
                rgba_out.as_mut_ptr(),
                width as c_int,
                height as c_int,
                cam.0,
                cam.1,
                cam.2,
                c_int::from(flip_x),
            );
        }
    }

    /// Renders `clip` at invariant `base_h` character pixel scale while expanding the canvas up to `(max_w, max_h)`
    /// so energetic jumps, capes, or wide weapons never clip on top, bottom, left, or right edges.
    #[allow(clippy::too_many_arguments)]
    pub fn step_and_render_desktop_rgba(
        &mut self,
        clip: &str,
        dt: f32,
        flip_x: bool,
        loop_clip: bool,
        oneshot_seq: u64,
        urgent_interrupt: bool,
        base_h: usize,
        max_w: usize,
        max_h: usize,
        rgba_out: &mut Vec<u8>,
    ) -> (usize, usize) {
        let base_h = base_h.max(1);
        let Some((_act_clip, act_anim, is_custom)) =
            self.step_anim_state(clip, dt, loop_clip, oneshot_seq, urgent_interrupt)
        else {
            let need = base_h * base_h * 4;
            if rgba_out.len() != need {
                rgba_out.resize(need, 0);
            }
            rgba_out.fill(0);
            self.last_render_bbox = None;
            return (base_h, base_h);
        };
        let bounds = self.get_clip_world_bounds(&_act_clip, &act_anim, is_custom);
        let base_aspect = self.vis_aspect.max(1.0);
        let base_vs = self.fit_view_size(self.base_vis_w, self.base_vis_h, base_aspect);
        let px_per_unit = (base_h as f32) / base_vs.max(1.0);
        let base_w = ((base_h as f32) * base_aspect).round() as usize;
        let (_, _, bw, bh) = bounds;
        let tilt_screen_deg = self.grab_tilt_deg();
        let tilt_pad_w = if tilt_screen_deg.abs() > 1.0 { 1.08 } else { 1.0 };
        let need_h = (bh * px_per_unit * 1.14).ceil().max(base_h as f32) as usize;
        let need_w = (bw * px_per_unit * 1.14 * tilt_pad_w)
            .ceil()
            .max((base_w as f32 * tilt_pad_w).ceil()) as usize;
        let out_h = need_h.clamp(base_h.min(max_h.max(1)), max_h.max(base_h.min(max_h.max(1))));
        let out_w = need_w.clamp(out_h, max_w.max(out_h));
        let headroom = (out_h as f32) / (base_h as f32);
        let target_vs = base_vs * headroom;
        let avail_aspect = (out_w as f32 / out_h.max(1) as f32).max(1.0);
        let fit_vs = (bh * 1.08).max((bw * 1.08 * tilt_pad_w) / avail_aspect);
        let cam_vs = if fit_vs > target_vs {
            fit_vs.min(target_vs * 1.14)
        } else {
            target_vs
        };
        let cam = self.anchor_camera_to_bounds(bounds, cam_vs, avail_aspect);

        let mut applied_root_tilt_deg = 0.0f32;
        let mut applied_root_dx = 0.0f32;
        if tilt_screen_deg.abs() >= 0.05 {
            let rot = crate::engine::physics::screen_tilt_to_spine_rot_deg(tilt_screen_deg, flip_x);
            let body_h = bh.max(self.base_vis_h);
            let dx = rot.to_radians().sin() * body_h * 0.18;
            unsafe {
                sp38_mod_bone(
                    self.handle,
                    ROOT_BONE_CSTR.as_ptr().cast::<c_char>(),
                    0,
                    dx,
                    0.0,
                    rot,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    1 | 4,
                );
                sp38_update_world(self.handle);
            }
            applied_root_tilt_deg = rot;
            applied_root_dx = dx;
        }

        let need = out_w * out_h * 4;
        if rgba_out.len() != need {
            rgba_out.resize(need, 0);
        }
        let mut bbox = [0 as c_int, 0 as c_int, -1 as c_int, -1 as c_int];
        unsafe {
            sp38_render_ex(
                self.handle,
                rgba_out.as_mut_ptr(),
                out_w as c_int,
                out_h as c_int,
                cam.0,
                cam.1,
                cam.2,
                c_int::from(flip_x),
                bbox.as_mut_ptr(),
            );
            if applied_root_tilt_deg != 0.0 || applied_root_dx != 0.0 {
                sp38_mod_bone(
                    self.handle,
                    ROOT_BONE_CSTR.as_ptr().cast::<c_char>(),
                    0,
                    -applied_root_dx,
                    0.0,
                    -applied_root_tilt_deg,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    1 | 4,
                );
                sp38_update_world(self.handle);
            }
        }
        self.last_render_bbox = if bbox[2] >= bbox[0] && bbox[3] >= bbox[1] {
            let x0 = (bbox[0].max(0) as usize).min(out_w);
            let y0 = (bbox[1].max(0) as usize).min(out_h);
            let x1 = (bbox[2].max(0) as usize).saturating_add(1).min(out_w);
            let y1 = (bbox[3].max(0) as usize).saturating_add(1).min(out_h);
            (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
        } else {
            None
        };
        (out_w, out_h)
    }
}

pub(super) fn eval_osc(o: Option<&[f32]>, phase_tau: f32) -> f32 {
    let Some(v) = o.filter(|v| v.len() >= 2) else {
        return 0.0;
    };
    let ph = v.get(2).copied().unwrap_or(0.0).to_radians();
    v[0] * (phase_tau * v[1] + ph).sin()
}
