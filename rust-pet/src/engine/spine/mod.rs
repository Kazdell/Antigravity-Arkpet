use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::sync::{Arc, Mutex, OnceLock};
use std::os::raw::{c_char, c_float, c_int, c_void};
use std::path::{Path, PathBuf};

use crate::core::safe_ark_key;
use crate::engine::poses::{BoneModSpec, CustomClipSpec, CustomPoseStore, TransformMixSpec};

const MIN_VALID_ANIM_DUR_SECS: f32 = 0.05;
const ONESHOT_END_MIX_PAD_SECS: f32 = 0.04;
const FALLBACK_CLIP_DUR_SECS: f32 = 1.8;
const ACTION_FINISH_MIN_DUR_SECS: f32 = 0.12;
const ACTION_FINISH_EDGE_SECS: f32 = 0.04;
const TOUCH_NORMAL_INTERACT_SPLIT: f32 = 0.45;
pub const LOOP_SHORT_CLIP_THRESHOLD_SECS: f32 = 0.8;
pub const LOOP_SHORT_REPEAT_CYCLES: f32 = 2.0;
pub const LOOP_END_EXTRA_PAD_SECS: f32 = 0.04;

pub fn is_loop_stage_clip(clip: &str) -> bool {
    let name = clip.strip_prefix("raw:").unwrap_or(clip);
    let lower = name.to_ascii_lowercase();
    lower.contains("_loop") || lower == "loop" || name.ends_with("Loop")
}

fn split_begin_or_start(anim: &str) -> Option<(&str, &str)> {
    let lower = anim.to_ascii_lowercase();
    for token in ["begin", "start"] {
        let mut search_from = 0;
        while let Some(rel) = lower[search_from..].find(token) {
            let idx = search_from + rel;
            let end = idx + token.len();
            let prev_byte = if idx > 0 { Some(anim.as_bytes()[idx - 1]) } else { None };
            let next_byte = anim.as_bytes().get(end).copied();
            let curr_first = anim.as_bytes()[idx];
            let left_ok = prev_byte.is_none()
                || prev_byte == Some(b'_')
                || curr_first.is_ascii_uppercase();
            let right_ok = next_byte.is_none()
                || next_byte == Some(b'_')
                || next_byte.is_some_and(|b| b.is_ascii_digit() || b.is_ascii_uppercase());
            if left_ok && right_ok {
                return Some((&anim[..idx], &anim[end..]));
            }
            search_from = idx + 1;
        }
    }
    None
}


static RIG_FILES_CACHE: OnceLock<Mutex<HashMap<PathBuf, (PathBuf, PathBuf)>>> = OnceLock::new();

pub fn find_rig_files(cache_root: &Path, ark_key: &str) -> Option<(PathBuf, PathBuf)> {
    let dir = cache_root.join(safe_ark_key(ark_key));
    if let Ok(map) = RIG_FILES_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if let Some((a, s)) = map.get(&dir) {
            if a.is_file() && s.is_file() {
                return Some((a.clone(), s.clone()));
            }
        }
    }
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
        let found = (atlas?, skel.or(extless)?);
        if let Ok(mut map) = RIG_FILES_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
            map.insert(dir, found.clone());
        }
        Some(found)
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
    // Declared AFTER `handle` so `Drop::drop` destroys `handle` before releasing the shared asset.
    _shared_asset: Option<Arc<SpineSharedAsset>>,
    pub ark_key: String,
    raw_anim_names: Vec<String>,
    anim_durations: HashMap<String, f32>,
    special_touch_anims: Vec<String>,
    clip_map: HashMap<String, String>,
    clip_cstrings: HashMap<String, CString>,
    custom_clips: HashMap<String, CompiledCustomClip>,
    custom_transitions: HashMap<String, Vec<String>>,
    base_vis_w: f32,
    base_vis_h: f32,
    idle_by: f32,
    vis_aspect: f32,
    idle_cam: (f32, f32, f32),
    clip_cams: HashMap<String, (f32, f32, f32)>,
    clip_world_bounds: HashMap<String, (f32, f32, f32, f32)>,
    current_anim: String,
    current_clip_key: String,
    current_anim_dur: f32,
    current_anim_elapsed: f32,
    finishing_tail: bool,
    current_loop: bool,
    last_oneshot_seq: u64,
    in_custom_pose: bool,
    custom_clip_key: String,
    custom_elapsed: f32,
    grab_tilt_deg: f32,
    last_render_bbox: Option<(usize, usize, usize, usize)>,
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
        let shared_asset = acquire_shared_asset(&atlas_p, &skel_p, 1.0)?;
        let handle = create_instance_from_asset(&shared_asset, true)?;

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
        let nw = pick_anim(&anim_names, &["work", "special", "skill_loop", "skill", "interact", "victory", "relax", "idle"], true);
        if !nw.is_empty() {
            clip_map.insert("work".into(), nw);
        }
        let na = pick_anim(&anim_names, &["attack", "skill_loop", "skill_begin", "skill"], false);
        if !na.is_empty() {
            clip_map.insert("attack".into(), na);
        }
        clip_map.insert("sleep".into(), pick_anim(&anim_names, &["sleep", "sit", "relax", "idle"], true));
        let ng = pick_anim(&anim_names, &["drag", "grab", "lift", "pick"], false);
        if !ng.is_empty() {
            clip_map.insert("grab".into(), ng);
        }
        let nf = pick_anim(&anim_names, &["fall", "drop", "air"], false);
        if !nf.is_empty() {
            clip_map.insert("fall".into(), nf);
        }

        let mut clip_cstrings = HashMap::with_capacity(anim_names.len() + clip_map.len());
        let mut anim_durations = HashMap::with_capacity(anim_names.len());
        for anim in &anim_names {
            if !anim.is_empty() && !clip_cstrings.contains_key(anim) {
                if let Ok(cs) = CString::new(anim.as_str()) {
                    let dur = unsafe { sp38_anim_duration(handle, cs.as_ptr()) };
                    if dur.is_finite() && dur > 0.0 {
                        anim_durations.insert(anim.clone(), dur);
                    }
                    clip_cstrings.insert(anim.clone(), cs);
                }
            }
        }
        let special_touch_anims = collect_special_touch_anims(&anim_names);

        let custom_clips = poses
            .clips_for(ark_key)
            .into_iter()
            .map(|(k, spec)| (k, compile_custom_clip(&spec, &anim_names, &idle_anim)))
            .collect();
        let custom_transitions = poses.transitions_for(ark_key);

        let mut player = Self {
            handle,
            _shared_asset: Some(shared_asset),
            ark_key: ark_key.to_string(),
            raw_anim_names: anim_names.clone(),
            anim_durations,
            special_touch_anims,
            clip_map,
            clip_cstrings,
            custom_clips,
            custom_transitions,
            base_vis_w: 220.0,
            base_vis_h: 220.0,
            idle_by: 0.0,
            vis_aspect: 1.0,
            idle_cam: (0.0, 110.0, 260.0),
            clip_cams: HashMap::new(),
            clip_world_bounds: HashMap::new(),
            current_anim: String::new(),
            current_clip_key: "idle".to_string(),
            current_anim_dur: 0.0,
            current_anim_elapsed: 0.0,
            finishing_tail: false,
            current_loop: true,
            last_oneshot_seq: 0,
            in_custom_pose: false,
            custom_clip_key: String::new(),
            custom_elapsed: 0.0,
            grab_tilt_deg: 0.0,
            last_render_bbox: None,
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
            player.current_anim = idle_anim.clone();
            player.current_clip_key = "idle".to_string();
            player.current_anim_dur = player.anim_durations.get(&idle_anim).copied().unwrap_or(0.0);
        }
        Ok(player)
    }
}

mod asset_pool;
mod ffi;
mod render;
#[cfg(test)]
mod tests;
mod transitions;

pub use asset_pool::{acquire_shared_asset, SpineSharedAsset};
use asset_pool::create_instance_from_asset;
use ffi::*;
use render::*;
use transitions::*;
