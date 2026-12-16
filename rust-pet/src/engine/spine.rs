use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_float, c_int, c_void};
use std::path::{Path, PathBuf};

use crate::core::safe_ark_key;
use crate::engine::poses::{BoneModSpec, CustomClipSpec, CustomPoseStore, TransformMixSpec};

extern "C" {
    fn sp38_last_error() -> *const c_char;
    fn sp38_create(atlas_path: *const c_char, skel_path: *const c_char, scale: c_float, pma: c_int) -> *mut c_void;
    fn sp38_destroy(handle: *mut c_void);
    fn sp38_anim_count(handle: *mut c_void) -> c_int;
    fn sp38_anim_name(handle: *mut c_void, idx: c_int) -> *const c_char;
    fn sp38_anim_duration(handle: *mut c_void, anim_name: *const c_char) -> c_float;
    fn sp38_set_default_mix(handle: *mut c_void, mix_sec: c_float);
    fn sp38_set_anim(handle: *mut c_void, track: c_int, anim_name: *const c_char, loop_flag: c_int) -> c_int;
    fn sp38_clear_tracks(handle: *mut c_void);
    fn sp38_update(handle: *mut c_void, dt: c_float);
    fn sp38_sample_pose(handle: *mut c_void, anim_name: *const c_char, time_sec: c_float) -> c_int;
    fn sp38_set_ik_mix(handle: *mut c_void, name: *const c_char, mix_val: c_float);
    fn sp38_set_transform_mix(
        handle: *mut c_void,
        name: *const c_char,
        rot_mix: c_float,
        tr_mix: c_float,
        has_rot: c_int,
        has_tr: c_int,
    );
    fn sp38_mod_bone(
        handle: *mut c_void,
        name: *const c_char,
        is_set: c_int,
        x: c_float,
        y: c_float,
        rot: c_float,
        sx: c_float,
        sy: c_float,
        osc_x: c_float,
        osc_y: c_float,
        osc_rot: c_float,
        flags: c_int,
    );
    fn sp38_update_world(handle: *mut c_void);
    fn sp38_get_bounds(handle: *mut c_void, out_xywh: *mut c_float);
    fn sp38_render(
        handle: *mut c_void,
        rgba_buf: *mut u8,
        width: c_int,
        height: c_int,
        cx: c_float,
        cy: c_float,
        view_size: c_float,
        flip_x: c_int,
    ) -> c_int;
}

pub fn find_rig_files(cache_root: &Path, ark_key: &str) -> Option<(PathBuf, PathBuf)> {
    let dir = cache_root.join(safe_ark_key(ark_key));
    let rd = std::fs::read_dir(&dir).ok()?;
    let mut atlas: Option<PathBuf> = None;
    let mut skel: Option<PathBuf> = None;
    let mut extless: Option<PathBuf> = None;
    let mut has_png = false;
    for ent in rd.flatten() {
        let p = ent.path();
        if !p.is_file() {
            continue;
        }
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
        if name.ends_with(".atlas") && atlas.is_none() {
            atlas = Some(p);
        } else if (name.ends_with(".skel") || (name.ends_with(".json") && name != "meta.json"))
            && skel.is_none()
        {
            skel = Some(p);
        } else if name.ends_with(".png") {
            has_png = true;
        } else if extless.is_none()
            && !name.ends_with(".txt")
            && !name.ends_with(".md")
            && !name.ends_with(".json")
            && !name.ends_with(".tmp")
        {
            extless = Some(p);
        }
    }
    if has_png {
        Some((atlas?, skel.or(extless)?))
    } else {
        None
    }
}

pub fn list_cached_rig_keys(cache_root: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(cache_root) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .flatten()
        .filter_map(|ent| {
            let p = ent.path();
            p.is_dir()
                .then(|| p.file_name().and_then(|s| s.to_str()).map(str::to_string))
                .flatten()
        })
        .collect();
    out.sort();
    out
}

fn pick_anim(names: &[String], patterns: &[&str], fallback_first: bool) -> String {
    for pat in patterns {
        if let Some(n) = names.iter().find(|n| n.eq_ignore_ascii_case(pat)) {
            return n.clone();
        }
    }
    for pat in patterns {
        if let Some(n) = names.iter().find(|n| n.to_ascii_lowercase().contains(pat)) {
            return n.clone();
        }
    }
    if fallback_first {
        names.first().cloned().unwrap_or_default()
    } else {
        String::new()
    }
}

#[derive(Clone)]
struct CompiledCustomClip {
    base_anim: Option<CString>,
    base_time_start: Option<f32>,
    base_time_speed: Option<f32>,
    duration: Option<f32>,
    ik_mix: Vec<(CString, f32)>,
    transform_mix: Vec<(CString, TransformMixSpec)>,
    bones: Vec<(CString, BoneModSpec)>,
}

fn compile_custom_clip(
    spec: &CustomClipSpec,
    anim_names: &[String],
    idle_anim: &str,
) -> CompiledCustomClip {
    let resolved_base = spec
        .base_anim
        .as_deref()
        .filter(|a| anim_names.iter().any(|n| n == a))
        .unwrap_or(idle_anim);
    let base_anim = (!resolved_base.is_empty())
        .then(|| CString::new(resolved_base).ok())
        .flatten();
    let ik_mix = spec
        .ik_mix
        .as_ref()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| CString::new(k.as_str()).ok().map(|cs| (cs, *v)))
                .collect()
        })
        .unwrap_or_default();
    let transform_mix = spec
        .transform_mix
        .as_ref()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| CString::new(k.as_str()).ok().map(|cs| (cs, v.clone())))
                .collect()
        })
        .unwrap_or_default();
    let bones = spec
        .bones
        .as_ref()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| CString::new(k.as_str()).ok().map(|cs| (cs, v.clone())))
                .collect()
        })
        .unwrap_or_default();
    CompiledCustomClip {
        base_anim,
        base_time_start: spec.base_time_start,
        base_time_speed: spec.base_time_speed,
        duration: spec.duration,
        ik_mix,
        transform_mix,
        bones,
    }
}

pub struct SpinePlayer {
    handle: *mut c_void,
    pub ark_key: String,
    clip_map: HashMap<String, String>,
    clip_cstrings: HashMap<String, CString>,
    custom_clips: HashMap<String, CompiledCustomClip>,
    base_vis_w: f32,
    base_vis_h: f32,
    idle_by: f32,
    vis_aspect: f32,
    idle_cam: (f32, f32, f32),
    clip_cams: HashMap<String, (f32, f32, f32)>,
    current_anim: String,
    in_custom_pose: bool,
    custom_clip_key: String,
    custom_elapsed: f32,
}

impl Drop for SpinePlayer {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { sp38_destroy(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

impl SpinePlayer {
    pub fn load(cache_root: &Path, ark_key: &str, poses: &CustomPoseStore) -> Result<Self, String> {
        let (atlas_p, skel_p) = find_rig_files(cache_root, ark_key)
            .ok_or_else(|| format!("Rig files not found in cache for {ark_key}"))?;
        let c_atlas = CString::new(atlas_p.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let c_skel = CString::new(skel_p.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;

        let handle = unsafe { sp38_create(c_atlas.as_ptr(), c_skel.as_ptr(), 1.0, 1) };
        if handle.is_null() {
            let err = unsafe {
                let p = sp38_last_error();
                if p.is_null() {
                    "Unknown Spine error".to_string()
                } else {
                    CStr::from_ptr(p).to_string_lossy().into_owned()
                }
            };
            return Err(err);
        }

        unsafe { sp38_set_default_mix(handle, 0.16) };
        let count = unsafe { sp38_anim_count(handle) };
        let mut anim_names = Vec::with_capacity(count.max(0) as usize);
        for i in 0..count {
            let ptr = unsafe { sp38_anim_name(handle, i) };
            if !ptr.is_null() {
                let s = unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() };
                anim_names.push(s);
            }
        }

        let mut idle_anim = pick_anim(&anim_names, &["relax", "idle"], true);
        if idle_anim.is_empty() || !anim_names.iter().any(|n| n.eq_ignore_ascii_case("relax") || n.to_ascii_lowercase().contains("idle")) {
            let fallback_idle = pick_anim(&anim_names, &["default", "stand"], true);
            if !fallback_idle.is_empty() {
                idle_anim = fallback_idle;
            }
        }
        let mut clip_map = HashMap::new();
        clip_map.insert("idle".into(), idle_anim.clone());
        clip_map.insert("move".into(), pick_anim(&anim_names, &["move_01", "move", "run", "walk", "relax", "idle"], true));
        clip_map.insert("sit".into(), pick_anim(&anim_names, &["sit", "relax", "idle"], true));
        clip_map.insert("interact".into(), pick_anim(&anim_names, &["interact", "victory", "special", "relax", "idle"], true));
        clip_map.insert("special".into(), pick_anim(&anim_names, &["special", "skill", "attack", "victory", "interact", "relax"], true));
        clip_map.insert("sleep".into(), pick_anim(&anim_names, &["sleep", "sit", "relax", "idle"], true));
        let ng = pick_anim(&anim_names, &["drag", "grab", "lift", "pick"], false);
        if !ng.is_empty() {
            clip_map.insert("grab".into(), ng);
        }
        let nf = pick_anim(&anim_names, &["fall", "drop", "air"], false);
        if !nf.is_empty() {
            clip_map.insert("fall".into(), nf);
        }

        let mut clip_cstrings = HashMap::with_capacity(clip_map.len());
        for anim in clip_map.values() {
            if !anim.is_empty() && !clip_cstrings.contains_key(anim) {
                if let Ok(cs) = CString::new(anim.as_str()) {
                    clip_cstrings.insert(anim.clone(), cs);
                }
            }
        }

        let custom_clips = poses
            .clips_for(ark_key)
            .into_iter()
            .map(|(k, spec)| (k, compile_custom_clip(&spec, &anim_names, &idle_anim)))
            .collect();

        let mut player = Self {
            handle,
            ark_key: ark_key.to_string(),
            clip_map,
            clip_cstrings,
            custom_clips,
            base_vis_w: 220.0,
            base_vis_h: 220.0,
            idle_by: 0.0,
            vis_aspect: 1.0,
            idle_cam: (0.0, 110.0, 260.0),
            clip_cams: HashMap::new(),
            current_anim: String::new(),
            in_custom_pose: false,
            custom_clip_key: String::new(),
            custom_elapsed: 0.0,
        };

        let mut ib_opt = player.try_measure_anim_bounds(&idle_anim);
        if ib_opt.is_none() {
            // Some bosses (e.g., 2119_dyshhj) have an empty primary Idle clip; fall back to first visible pose clip.
            'alt_search: for alt_pat in ["skill_idle", "a_idle", "idle", "default", "move", "skill_loop", "skill_begin", "attack"] {
                for alt in &anim_names {
                    if alt == &idle_anim || !alt.to_ascii_lowercase().contains(alt_pat) {
                        continue;
                    }
                    if let Some(b) = player.try_measure_anim_bounds(alt) {
                        let old_idle = idle_anim.clone();
                        idle_anim = alt.clone();
                        for val in player.clip_map.values_mut() {
                            if *val == old_idle {
                                *val = alt.clone();
                            }
                        }
                        player.clip_map.insert("idle".into(), alt.clone());
                        if let Ok(cs) = CString::new(alt.as_str()) {
                            player.clip_cstrings.insert(alt.clone(), cs);
                        }
                        ib_opt = Some(b);
                        break 'alt_search;
                    }
                }
            }
        }
        let ib = ib_opt.unwrap_or((-110.0, 0.0, 220.0, 220.0));
        player.base_vis_w = ib.2.max(80.0);
        player.base_vis_h = ib.3.max(80.0);
        player.idle_by = ib.1;
        player.vis_aspect = (player.base_vis_w / player.base_vis_h).clamp(1.28, 2.2);
        let init_vs = player.fit_view_size(ib.2, ib.3, player.vis_aspect);
        player.idle_cam = (ib.0 + ib.2 * 0.5, ib.1 + ib.3 * 0.5, init_vs);
        if !idle_anim.is_empty() {
            let bucket = (player.vis_aspect.max(1.0) * 10.0).round() as i32;
            player.clip_cams.insert(format!("{idle_anim}@{bucket}"), player.idle_cam);
        }

        if let Some(c_idle) = player.clip_cstrings.get(&idle_anim) {
            unsafe {
                sp38_clear_tracks(player.handle);
                sp38_set_anim(player.handle, 0, c_idle.as_ptr(), 1);
                sp38_update(player.handle, 0.016);
            }
            player.current_anim = idle_anim;
        }
        Ok(player)
    }

    pub fn has_clip(&self, clip: &str) -> bool {
        self.custom_clips.contains_key(clip) || self.clip_map.contains_key(clip)
    }

    pub fn is_seated(&self, clip: &str) -> bool {
        if matches!(clip, "sit" | "sleep") {
            return true;
        }
        if self.custom_clips.contains_key(clip) {
            return false;
        }
        self.clip_map
            .get(clip)
            .is_some_and(|a| {
                let l = a.to_ascii_lowercase();
                l.contains("sit") || l.contains("sleep")
            })
    }

    pub fn ideal_aspect(&self) -> f32 {
        self.vis_aspect
    }

    fn fit_view_size(&self, bw: f32, bh: f32, avail_aspect: f32) -> f32 {
        let a = avail_aspect.max(1.0);
        let eff_h = bh.max(self.base_vis_h);
        let eff_w = bw.max(self.base_vis_w);
        eff_h.max(eff_w / a).max(80.0) * 1.24
    }

    fn scan_alpha_bbox(probe_buf: &[u8], probe_sz: usize, thresh: u8) -> Option<(usize, usize, usize, usize)> {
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

    fn probe_visible_bounds_current(&self, probe_buf: &mut Vec<u8>) -> Option<(f32, f32, f32, f32)> {
        let mut b = [0.0f32; 4];
        unsafe { sp38_get_bounds(self.handle, b.as_mut_ptr()) };
        if b[2] <= 1.0 || b[3] <= 1.0 {
            return None;
        }
        const PROBE_SZ: usize = 96;
        let rcx = b[0] + b[2] * 0.5;
        let rcy = b[1] + b[3] * 0.5;
        let rvs = b[2].max(b[3]).max(80.0) * 1.06;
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
        for thresh in [24u8, 8u8] {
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

    fn try_measure_anim_bounds(&self, anim_name: &str) -> Option<(f32, f32, f32, f32)> {
        let c_name = CString::new(anim_name).ok()?;
        let raw_dur = unsafe { sp38_anim_duration(self.handle, c_name.as_ptr()) };
        let dur = if raw_dur > 0.05 { raw_dur.clamp(0.4, 8.0) } else { 1.2 };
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
        for frac in [0.05f32, 0.25, 0.50, 0.75, 0.92] {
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
        (max_x > min_x && max_y > min_y)
            .then(|| (min_x, min_y, (max_x - min_x).max(80.0), (max_y - min_y).max(80.0)))
    }

    fn measure_anim_bounds(&self, anim_name: &str) -> (f32, f32, f32, f32) {
        self.try_measure_anim_bounds(anim_name).unwrap_or((
            self.idle_cam.0 - self.base_vis_w * 0.5,
            self.idle_by,
            self.base_vis_w,
            self.base_vis_h,
        ))
    }

    fn apply_ik_mixes(&self, spec: &CompiledCustomClip) {
        for (cn, val) in &spec.ik_mix {
            unsafe { sp38_set_ik_mix(self.handle, cn.as_ptr(), *val) };
        }
    }

    fn apply_transform_mixes(&self, spec: &CompiledCustomClip) {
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

    fn apply_bone_overrides(&self, spec: &CompiledCustomClip, phase_tau: f32) {
        for (cn, cfg) in &spec.bones {
            apply_bone_override(self.handle, cn, cfg, phase_tau);
        }
    }

    fn apply_custom_pose(&self, spec: &CompiledCustomClip, u_norm: f32) {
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

    fn clamp_clip_camera(&self, bounds: (f32, f32, f32, f32), raw_vs: f32, avail_aspect: f32) -> (f32, f32, f32) {
        let (bx, by, bw, bh) = bounds;
        let base_vs = self.fit_view_size(self.base_vis_w, self.base_vis_h, avail_aspect);
        let vs = raw_vs.min(base_vs * 1.05);
        let mut cx = bx + bw * 0.5;
        let mut cy = by + bh * 0.5;

        // Keep feet inside the lower viewport and core body near idle_cx when effects/weapons expand beyond max_vs.
        let usable_h = vs * 0.90;
        if bh > usable_h {
            let idle_in_y = self.idle_by >= by - self.base_vis_h && self.idle_by <= by + bh;
            let anchor_by = if idle_in_y {
                by.max(self.idle_by - self.base_vis_h * 0.15)
            } else {
                by
            };
            cy = (anchor_by + vs * 0.45).min(by + bh * 0.5);
        }
        let usable_w = vs * avail_aspect.max(1.0) * 0.90;
        if bw > usable_w && self.idle_cam.0 >= bx && self.idle_cam.0 <= bx + bw {
            let min_cx = bx + usable_w * 0.5;
            let max_cx = bx + bw - usable_w * 0.5;
            if min_cx <= max_cx {
                cx = self.idle_cam.0.clamp(min_cx, max_cx);
            }
        }
        (cx, cy, vs)
    }

    fn measure_custom_camera(&mut self, spec: &CompiledCustomClip, avail_aspect: f32) -> (f32, f32, f32) {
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
        if max_x > min_x && max_y > min_y {
            let bw = (max_x - min_x).max(80.0);
            let bh = (max_y - min_y).max(80.0);
            let vs = self.fit_view_size(bw, bh, avail_aspect);
            self.clamp_clip_camera((min_x, min_y, bw, bh), vs, avail_aspect)
        } else {
            self.idle_cam
        }
    }

    fn get_camera(&mut self, clip: &str, anim: &str, is_custom: bool, avail_aspect: f32) -> (f32, f32, f32) {
        let bucket = (avail_aspect.max(1.0) * 10.0).round() as i32;
        let base_key = if is_custom { format!("custom:{clip}") } else { anim.to_string() };
        let cam_key = format!("{base_key}@{bucket}");
        if let Some(&c) = self.clip_cams.get(&cam_key) {
            return c;
        }
        let cam = if !is_custom {
            let bounds = self.measure_anim_bounds(anim);
            let vs = self.fit_view_size(bounds.2, bounds.3, avail_aspect);
            if clip == "idle" {
                (bounds.0 + bounds.2 * 0.5, bounds.1 + bounds.3 * 0.5, vs)
            } else {
                self.clamp_clip_camera(bounds, vs, avail_aspect)
            }
        } else if let Some(spec) = self.custom_clips.get(clip).cloned() {
            self.measure_custom_camera(&spec, avail_aspect)
        } else {
            self.idle_cam
        };
        self.clip_cams.insert(cam_key, cam);
        cam
    }

    fn step_custom_pose(&mut self, clip: &str, dt: f32, avail_aspect: f32) -> (f32, f32, f32) {
        let c = self.get_camera(clip, "", true, avail_aspect);
        if !self.in_custom_pose || self.custom_clip_key != clip {
            self.in_custom_pose = true;
            self.custom_clip_key = clip.to_string();
            self.custom_elapsed = 0.0;
        } else {
            self.custom_elapsed += dt;
        }
        if let Some(spec) = self.custom_clips.get(clip) {
            let dur = spec.duration.unwrap_or(1.4).clamp(0.4, 4.0);
            let u_norm = (self.custom_elapsed % dur) / dur;
            self.apply_custom_pose(spec, u_norm);
        }
        c
    }

    fn step_standard_anim(&mut self, clip: &str, dt: f32, avail_aspect: f32) -> Option<(f32, f32, f32)> {
        let anim = self
            .clip_map
            .get(clip)
            .or_else(|| self.clip_map.get("idle"))
            .cloned()
            .unwrap_or_default();
        if anim.is_empty() {
            return None;
        }
        let c = self.get_camera(clip, &anim, false, avail_aspect);
        if self.in_custom_pose || self.current_anim != anim {
            if self.in_custom_pose {
                unsafe { sp38_clear_tracks(self.handle) };
                self.in_custom_pose = false;
                self.custom_clip_key.clear();
            }
            if let Some(ca) = self.clip_cstrings.get(&anim) {
                unsafe {
                    sp38_set_anim(self.handle, 0, ca.as_ptr(), 1);
                    sp38_update(self.handle, 0.008);
                }
                self.current_anim = anim;
            }
        } else {
            unsafe { sp38_update(self.handle, dt) };
        }
        Some(c)
    }

    /// Steps animation by `dt` seconds and renders premultiplied RGBA into `rgba_out` (`width x height`).
    pub fn step_and_render_rgba(
        &mut self,
        clip: &str,
        dt: f32,
        flip_x: bool,
        width: usize,
        height: usize,
        rgba_out: &mut Vec<u8>,
    ) {
        let avail_aspect = (width.max(1) as f32 / height.max(1) as f32).max(1.0);
        let cam = if self.custom_clips.contains_key(clip) {
            self.step_custom_pose(clip, dt, avail_aspect)
        } else if let Some(c) = self.step_standard_anim(clip, dt, avail_aspect) {
            c
        } else {
            rgba_out.fill(0);
            return;
        };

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
}

fn eval_osc(o: Option<&[f32]>, phase_tau: f32) -> f32 {
    let Some(v) = o.filter(|v| v.len() >= 2) else {
        return 0.0;
    };
    let ph = v.get(2).copied().unwrap_or(0.0).to_radians();
    v[0] * (phase_tau * v[1] + ph).sin()
}

fn apply_bone_override(handle: *mut c_void, cn: &CStr, cfg: &BoneModSpec, phase_tau: f32) {
    let is_set = i32::from(cfg.mode.as_deref() == Some("set"));
    let src = if is_set == 1 {
        [cfg.x, cfg.y, cfg.rot, cfg.sx, cfg.sy]
    } else {
        [cfg.dx, cfg.dy, cfg.drot, cfg.dsx, cfg.dsy]
    };
    let mut vals = [0.0f32; 5];
    let mut flags = 0i32;
    for (idx, opt) in src.into_iter().enumerate() {
        if let Some(v) = opt {
            vals[idx] = v;
            flags |= 1 << idx;
        }
    }
    if let Some(v) = cfg.set_sx {
        vals[3] = v;
        flags |= 32;
    }
    if let Some(v) = cfg.set_sy {
        vals[4] = v;
        flags |= 64;
    }
    let osc_x = eval_osc(cfg.osc_x.as_deref(), phase_tau);
    let osc_y = eval_osc(cfg.osc_y.as_deref(), phase_tau);
    let osc_rot = eval_osc(cfg.osc_rot.as_deref(), phase_tau);
    unsafe {
        sp38_mod_bone(
            handle,
            cn.as_ptr(),
            is_set,
            vals[0],
            vals[1],
            vals[2],
            vals[3],
            vals[4],
            osc_x,
            osc_y,
            osc_rot,
            flags,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::gfx::compute_visible_vbounds;

    #[test]
    fn test_visible_probe_normalizes_rosmontis_skin_height() {
        let cache = Path::new(r"D:\DesktopPet\rig-data\ark-models\cache");
        if !cache.join("391_rosmon_sale_16").exists() || !cache.join("002_amiya").exists() {
            return;
        }
        let poses = CustomPoseStore::load(Path::new(r"D:\DesktopPet\rig-data\spine\custom_poses.json"));
        let mut amiya = SpinePlayer::load(cache, "002_amiya", &poses).unwrap();
        let mut rosmon = SpinePlayer::load(cache, "391_rosmon_sale#16", &poses).unwrap();

        let (h, mut buf_a, mut buf_r) = (160usize, Vec::new(), Vec::new());
        let wa = ((h as f32) * amiya.ideal_aspect()).round() as usize;
        let wr = ((h as f32) * rosmon.ideal_aspect()).round() as usize;
        amiya.step_and_render_rgba("idle", 0.016, false, wa, h, &mut buf_a);
        rosmon.step_and_render_rgba("idle", 0.016, false, wr, h, &mut buf_r);

        let (ta, ba) = compute_visible_vbounds(&buf_a, wa, h);
        let (tr, br) = compute_visible_vbounds(&buf_r, wr, h);
        let vis_ha = ba - ta;
        let vis_hr = br - tr;
        eprintln!("vis_h check: 002_amiya={vis_ha}/{h} ({wa}x{h}), 391_rosmon_sale#16={vis_hr}/{h} ({wr}x{h})");
        assert!(
            vis_hr >= (h * 65 / 100) && vis_hr.abs_diff(vis_ha) <= 24,
            "391_rosmon_sale#16 vis_h={vis_hr} vs 002_amiya vis_h={vis_ha} (h={h})"
        );

        if cache.join("285_medic2_boc_4").exists() {
            let mut medic = SpinePlayer::load(cache, "285_medic2_boc#4", &poses).unwrap();
            let wm = ((h as f32) * medic.ideal_aspect()).round() as usize;
            let mut buf_m = Vec::new();
            medic.step_and_render_rgba("idle", 0.016, false, wm, h, &mut buf_m);
            let (tm, bm) = compute_visible_vbounds(&buf_m, wm, h);
            let vis_hm = bm - tm;
            eprintln!("vis_h check: 285_medic2_boc#4={vis_hm}/{h} ({wm}x{h})");
            assert!(vis_hm >= (h * 65 / 100), "285_medic2_boc#4 vis_h={vis_hm}");
        }
    }

    #[test]
    fn test_grab_fall_preserves_idle_scale() {
        let cache = Path::new(r"D:\DesktopPet\rig-data\ark-models\cache");
        let poses_path = Path::new(r"D:\DesktopPet\rig-data\spine\custom_poses.json");
        if !cache.exists() || !poses_path.exists() {
            return;
        }
        let poses = CustomPoseStore::load(poses_path);
        for key in [
            "1020_reed2_epoque#30",
            "179_cgbird",
            "1023_ghost2",
            "4134_cetsyr_epoque#50",
        ] {
            let Ok(mut sp) = SpinePlayer::load(cache, key, &poses) else { continue };
            let asp = sp.ideal_aspect();
            let idle_anim = sp.clip_map.get("idle").cloned().unwrap_or_default();
            let idle_cam = sp.get_camera("idle", &idle_anim, false, asp);
            for clip in ["grab", "fall"] {
                if sp.has_clip(clip) {
                    let is_custom = sp.custom_clips.contains_key(clip);
                    let anim = if is_custom { String::new() } else { sp.clip_map.get(clip).cloned().unwrap_or_default() };
                    let c = sp.get_camera(clip, &anim, is_custom, asp);
                    let ratio = idle_cam.2 / c.2.max(1.0);
                    assert!(
                        ratio >= 0.95,
                        "{key} clip={clip} shrunk to {ratio:.2}x (idle_vs={:.1}, clip_vs={:.1})",
                        idle_cam.2,
                        c.2
                    );
                }
            }
        }
    }

    #[test]
    fn test_all_poses_preserve_scale_and_no_bottom_clip() {
        let cache = Path::new(r"D:\DesktopPet\rig-data\ark-models\cache");
        let poses_path = Path::new(r"D:\DesktopPet\rig-data\spine\custom_poses.json");
        if !cache.exists() || !poses_path.exists() {
            return;
        }
        let poses = CustomPoseStore::load(poses_path);
        let h = 175usize;
        let mut buf = Vec::new();
        for key in [
            "4195_radian_game#8",
            "010_chen_sale#10",
            "1033_swire2_nlc#1",
            "1052_kalts2",
            "2157_shadvr",
            "4077_palico",
            "4220_kormr_p3r#1",
        ] {
            let Ok(mut sp) = SpinePlayer::load(cache, key, &poses) else { continue };
            let w = ((h as f32) * sp.ideal_aspect()).round().clamp(h as f32, 348.0) as usize;
            let asp = (w as f32 / h as f32).max(1.0);
            let idle_anim = sp.clip_map.get("idle").cloned().unwrap_or_default();
            let idle_cam = sp.get_camera("idle", &idle_anim, false, asp);
            for clip in ["move", "sit", "interact", "special", "grab", "fall"] {
                if !sp.has_clip(clip) {
                    continue;
                }
                let is_custom = sp.custom_clips.contains_key(clip);
                let anim = if is_custom { String::new() } else { sp.clip_map.get(clip).cloned().unwrap_or_default() };
                let c = sp.get_camera(clip, &anim, is_custom, asp);
                let ratio = idle_cam.2 / c.2.max(1.0);
                assert!(ratio >= 0.94, "{key} [{clip}] shrunk to {ratio:.2}x");
                sp.step_and_render_rgba(clip, 0.35, false, w, h, &mut buf);
                let (_, vb) = compute_visible_vbounds(&buf, w, h);
                let stride = w * 4;
                let touch_bot = vb >= h && (0..w).any(|x| buf[(h - 1) * stride + x * 4 + 3] >= 48);
                assert!(!touch_bot, "{key} [{clip}] clipped at bottom");
            }
        }
    }

    #[test]
    fn test_boss_poses_preserve_scale() {
        let cache = Path::new(r"D:\DesktopPet\rig-data\ark-models\cache");
        let poses_path = Path::new(r"D:\DesktopPet\rig-data\spine\custom_poses.json");
        if !cache.exists() || !poses_path.exists() {
            return;
        }
        let poses = CustomPoseStore::load(poses_path);
        let h = 175usize;
        let mut buf = Vec::new();
        for key in ["1503_talula", "1506_patrt", "1505_frstar", "1515_bsnake", "2119_dyshhj", "1504_cqbw"] {
            let Ok(mut sp) = SpinePlayer::load(cache, key, &poses) else { continue };
            let sw = ((200.0 * sp.ideal_aspect()).round() as usize).clamp(200, 320);
            sp.step_and_render_rgba("idle", 0.05, false, sw, 200, &mut buf);
            let (it, ib) = compute_visible_vbounds(&buf, sw, 200);
            let idle_vis_h = ib.saturating_sub(it);
            assert!(idle_vis_h >= 120, "{key} [idle] too small: {idle_vis_h}/200");

            for clip in ["move", "sit", "interact", "special", "grab", "fall"] {
                if !sp.has_clip(clip) {
                    continue;
                }
                sp.step_and_render_rgba(clip, 0.05, false, sw, 200, &mut buf);
                let (ct, cb) = compute_visible_vbounds(&buf, sw, 200);
                let clip_vis_h = cb.saturating_sub(ct);
                assert!(
                    clip_vis_h * 100 >= idle_vis_h * 84,
                    "{key} [{clip}] shrunk too much in studio preview: {clip_vis_h}/200 vs idle {idle_vis_h}/200"
                );
            }
            let _ = h;
        }
    }
}
