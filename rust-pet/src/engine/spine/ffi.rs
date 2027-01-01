use super::*;

extern "C" {
    pub(super) fn sp38_last_error() -> *const c_char;
    pub(super) fn sp38_asset_load(atlas_path: *const c_char, skel_path: *const c_char, scale: c_float) -> *mut c_void;
    pub(super) fn sp38_create_from_asset(asset_handle: *mut c_void, pma: c_int) -> *mut c_void;
    pub(super) fn sp38_asset_release(asset_handle: *mut c_void);
    pub(super) fn sp38_destroy(handle: *mut c_void);
    pub(super) fn sp38_anim_count(handle: *mut c_void) -> c_int;
    pub(super) fn sp38_anim_name(handle: *mut c_void, idx: c_int) -> *const c_char;
    pub(super) fn sp38_anim_duration(handle: *mut c_void, anim_name: *const c_char) -> c_float;
    pub(super) fn sp38_set_default_mix(handle: *mut c_void, mix_sec: c_float);
    pub(super) fn sp38_set_anim(handle: *mut c_void, track: c_int, anim_name: *const c_char, loop_flag: c_int) -> c_int;
    pub(super) fn sp38_clear_tracks(handle: *mut c_void);
    pub(super) fn sp38_update(handle: *mut c_void, dt: c_float);
    pub(super) fn sp38_sample_pose(handle: *mut c_void, anim_name: *const c_char, time_sec: c_float) -> c_int;
    pub(super) fn sp38_set_ik_mix(handle: *mut c_void, name: *const c_char, mix_val: c_float);
    pub(super) fn sp38_set_transform_mix(
        handle: *mut c_void,
        name: *const c_char,
        rot_mix: c_float,
        tr_mix: c_float,
        has_rot: c_int,
        has_tr: c_int,
    );
    pub(super) fn sp38_mod_bone(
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
    pub(super) fn sp38_update_world(handle: *mut c_void);
    pub(super) fn sp38_get_bounds(handle: *mut c_void, out_xywh: *mut c_float);
    pub(super) fn sp38_render(
        handle: *mut c_void,
        rgba_buf: *mut u8,
        width: c_int,
        height: c_int,
        cx: c_float,
        cy: c_float,
        view_size: c_float,
        flip_x: c_int,
    ) -> c_int;
    pub(super) fn sp38_render_ex(
        handle: *mut c_void,
        rgba_buf: *mut u8,
        width: c_int,
        height: c_int,
        cx: c_float,
        cy: c_float,
        view_size: c_float,
        flip_x: c_int,
        out_bbox: *mut c_int,
    ) -> c_int;
}

pub(super) fn apply_bone_override(handle: *mut c_void, cn: &CStr, cfg: &BoneModSpec, phase_tau: f32) {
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
