use super::*;
use crate::platform::gfx::compute_visible_vbounds;

fn repo_rig_data_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("rig-data")
}

#[test]
fn test_visible_probe_normalizes_rosmontis_skin_height() {
    let rig_data = repo_rig_data_dir();
    let cache_buf = rig_data.join("ark-models").join("cache");
    let cache = cache_buf.as_path();
    if !cache.join("391_rosmon_sale_16").exists() || !cache.join("002_amiya").exists() {
        return;
    }
    let poses_buf = rig_data.join("spine").join("custom_poses.json");
    let poses = CustomPoseStore::load(poses_buf.as_path());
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
    let rig_data = repo_rig_data_dir();
    let cache_buf = rig_data.join("ark-models").join("cache");
    let cache = cache_buf.as_path();
    let poses_buf = rig_data.join("spine").join("custom_poses.json");
    let poses_path = poses_buf.as_path();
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
    let rig_data = repo_rig_data_dir();
    let cache_buf = rig_data.join("ark-models").join("cache");
    let cache = cache_buf.as_path();
    let poses_buf = rig_data.join("spine").join("custom_poses.json");
    let poses_path = poses_buf.as_path();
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
    let rig_data = repo_rig_data_dir();
    let cache_buf = rig_data.join("ark-models").join("cache");
    let cache = cache_buf.as_path();
    let poses_buf = rig_data.join("spine").join("custom_poses.json");
    let poses_path = poses_buf.as_path();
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

#[test]
fn test_special_touch_anims_and_raw_clip_duration() {
    let names = vec![
        "Relax".to_string(),
        "Move".to_string(),
        "Sit".to_string(),
        "Sleep".to_string(),
        "Interact".to_string(),
        "Special".to_string(),
        "Skill_01".to_string(),
        "Attack".to_string(),
        "Die".to_string(),
    ];
    let picked = collect_special_touch_anims(&names);
    assert_eq!(picked, vec!["Interact", "Special", "Skill_01", "Attack"]);

    let rig_data = repo_rig_data_dir();
    let cache_buf = rig_data.join("ark-models").join("cache");
    let cache = cache_buf.as_path();
    let poses_buf = rig_data.join("spine").join("custom_poses.json");
    let poses_path = poses_buf.as_path();
    if !cache.exists() || !poses_path.exists() {
        return;
    }
    let poses = CustomPoseStore::load(poses_path);
    for key in ["311_mudrok", "1013_chen2", "1503_talula"] {
        let Ok(mut sp) = SpinePlayer::load(cache, key, &poses) else { continue };
        assert!(sp.has_clip("work"), "{key} missing work clip");
        let acts = sp.available_actions();
        assert!(!acts.is_empty(), "{key} expected available_actions");
        let combo = sp.pick_touch_clip(true, 0.7);
        assert!(sp.has_clip(&combo), "{key} missing combo clip {combo}");
        let dur = sp.clip_duration(&combo);
        assert!(dur > 0.05 && dur.is_finite(), "{key} bad clip_duration {dur}");
        let mut buf = Vec::new();
        sp.step_and_render_rgba(&combo, 0.05, false, 160, 160, &mut buf);
        assert_eq!(buf.len(), 160 * 160 * 4);
    }

    assert!(should_finish_current_action(false, true, 2.5, 0.9));
    assert!(!should_finish_current_action(false, true, 2.5, 2.48));
    assert!(!should_finish_current_action(true, true, 2.5, 0.9));
    assert!(!should_finish_current_action(false, false, 2.5, 0.9));
    assert!(is_action_clip("work", "Special"));
    assert!(!is_action_clip("idle", "Relax"));
}

#[test]
fn test_transition_chain_and_wake_detection() {
    assert!(is_loop_stage_clip("raw:Skill_Loop"));
    assert!(is_loop_stage_clip("raw:A_Skill_1_Loop_B"));
    assert!(is_loop_stage_clip("SkillLoop"));
    assert!(!is_loop_stage_clip("raw:Skill_Begin"));
    assert!(!is_loop_stage_clip("raw:Skill_End"));

    let rig_data = repo_rig_data_dir();
    let cache_buf = rig_data.join("ark-models").join("cache");
    let cache = cache_buf.as_path();
    let poses_buf = rig_data.join("spine").join("custom_poses.json");
    let poses_path = poses_buf.as_path();
    if !cache.exists() || !poses_path.exists() {
        return;
    }
    let poses = CustomPoseStore::load(poses_path);

    for boss_key in ["2157_shadvr", "2119_dyshhj", "1537_mhrors"] {
        let Ok(sp) = SpinePlayer::load(cache, boss_key, &poses) else { continue };
        let begin_anim = sp
            .raw_anim_names
            .iter()
            .find(|n| split_begin_or_start(n).is_some())
            .cloned();
        if let Some(begin) = begin_anim {
            let start_clip = format!("raw:{begin}");
            let chain = sp.resolve_transition_chain(&start_clip);
            if chain.len() > 1 {
                assert_eq!(chain[0].0, start_clip);
                assert!(
                    (chain[0].1 - sp.clip_duration(&start_clip)).abs() < 1e-4,
                    "{boss_key} start stage truncated: {}",
                    chain[0].1
                );
                for (step_clip, step_dur) in &chain[1..] {
                    if is_loop_stage_clip(step_clip) {
                        let raw_name = step_clip.strip_prefix("raw:").unwrap_or(step_clip);
                        let expected = sp.loop_stage_duration(raw_name);
                        assert!(
                            (*step_dur - expected).abs() < 1e-4,
                            "{boss_key} loop stage {step_clip} dur {step_dur} != {expected}"
                        );
                    } else {
                        let expected = sp.clip_duration(step_clip);
                        assert!(
                            (*step_dur - expected).abs() < 1e-4,
                            "{boss_key} end stage {step_clip} dur {step_dur} != {expected}"
                        );
                    }
                }
            }
        }
        if let Some((wake_clip, wake_dur)) = sp.wake_transition_clip() {
            assert!(wake_clip.starts_with("raw:"));
            assert!((wake_dur - sp.clip_duration(&wake_clip)).abs() < 1e-4);
        }
    }

    if let Ok(op) = SpinePlayer::load(cache, "1052_kalts2", &poses) {
        let chain = op.resolve_transition_chain("interact");
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].0, "interact");
        assert!((chain[0].1 - op.clip_duration("interact")).abs() < 1e-4);
    }
}

#[test]
fn test_ac1_shared_asset_pool_reuse_scale_isolation_and_drop_cleanup() {
    let rig_data = repo_rig_data_dir();
    let cache_buf = rig_data.join("ark-models").join("cache");
    let cache = cache_buf.as_path();
    let poses_buf = rig_data.join("spine").join("custom_poses.json");
    let poses_path = poses_buf.as_path();
    let Some((atlas_p, skel_p)) = find_rig_files(cache, "002_amiya") else {
        return;
    };
    let poses = CustomPoseStore::load(poses_path);

    // 1. Two SpinePlayers for the same rig & scale share 1 SpineSharedAsset
    let mut p1 = SpinePlayer::load(cache, "002_amiya", &poses).unwrap();
    let mut p2 = SpinePlayer::load(cache, "002_amiya", &poses).unwrap();
    let a1_ptr = Arc::as_ptr(p1._shared_asset.as_ref().expect("shared asset 1"));
    let a2_ptr = Arc::as_ptr(p2._shared_asset.as_ref().expect("shared asset 2"));
    assert_eq!(a1_ptr, a2_ptr, "Expected identical shared asset Arc for same (atlas, skel, scale)");

    // Both instances render independently without sharing mutable AnimationStateData
    let (mut b1, mut b2) = (Vec::new(), Vec::new());
    p1.step_and_render_rgba("idle", 0.05, false, 160, 160, &mut b1);
    p2.step_and_render_rgba("move", 0.12, true, 160, 160, &mut b2);
    assert_eq!(b1.len(), 160 * 160 * 4);
    assert_eq!(b2.len(), 160 * 160 * 4);

    // 2. Different scale creates a distinct asset pool entry (isolated from parallel scale=1.0 tests)
    let a_half = acquire_shared_asset(&atlas_p, &skel_p, 0.5).unwrap();
    let a_half_2 = acquire_shared_asset(&atlas_p, &skel_p, 0.5).unwrap();
    assert!(Arc::ptr_eq(&a_half, &a_half_2), "Same scale-0.5 must share 1 SpineSharedAsset");
    assert_ne!(a1_ptr, Arc::as_ptr(&a_half), "Different scale must not alias the same SpineSharedAsset");

    let weak_1 = asset_pool::lookup_weak_asset(&atlas_p, &skel_p, 1.0).expect("weak 1.0");
    let weak_half = asset_pool::lookup_weak_asset(&atlas_p, &skel_p, 0.5).expect("weak 0.5");
    assert!(weak_1.upgrade().is_some());
    assert!(weak_half.upgrade().is_some());

    // 3. Dropping all instances releases assets cleanly (Weak::upgrade -> None, 0 UAF / double-free)
    drop(p1);
    assert!(weak_1.upgrade().is_some(), "Asset must stay alive while p2 holds Arc");
    drop(p2);
    drop(a_half);
    assert!(weak_half.upgrade().is_some(), "Scale-0.5 asset must stay alive while a_half_2 holds Arc");
    drop(a_half_2);
    assert!(weak_half.upgrade().is_none(), "Scale-0.5 asset must be freed once last Arc drops");
}

#[test]
fn test_desktop_headroom_prevents_all_edge_clipping() {
    let rig_data = repo_rig_data_dir();
    let cache_buf = rig_data.join("ark-models").join("cache");
    let cache = cache_buf.as_path();
    let poses_buf = rig_data.join("spine").join("custom_poses.json");
    let poses_path = poses_buf.as_path();
    if !cache.exists() || !poses_path.exists() {
        return;
    }
    let poses = CustomPoseStore::load(poses_path);
    let base_h = 196usize;
    let max_w = 420usize;
    let max_h = 310usize;
    let mut buf = Vec::new();
    for key in [
        "416_zumama_boc#3",
        "391_rosmon_sale#16",
        "1033_swire2_nlc#1",
        "1503_talula",
        "1505_frstar",
        "1506_patrt",
    ] {
        let Ok(mut sp) = SpinePlayer::load(cache, key, &poses) else { continue };
        for clip in ["idle", "move", "sit", "interact", "special"] {
            if !sp.has_clip(clip) {
                continue;
            }
            let (w, h) = sp.step_and_render_desktop_rgba(
                clip, 0.25, false, true, 0, true, base_h, max_w, max_h, &mut buf,
            );
            assert!(w <= max_w && h <= max_h && w >= h, "{key} [{clip}] bad dims {w}x{h}");
            let stride = w * 4;
            let touch_top = (0..w).any(|x| buf[x * 4 + 3] >= 64);
            let touch_bot = (0..w).any(|x| buf[(h - 1) * stride + x * 4 + 3] >= 64);
            let touch_left = (0..h).any(|y| buf[y * stride + 3] >= 64);
            let touch_right = (0..h).any(|y| buf[y * stride + (w - 1) * 4 + 3] >= 64);
            assert!(
                !touch_top && !touch_bot && !touch_left && !touch_right,
                "{key} [{clip}] clipped on edge ({w}x{h}): top={touch_top} bot={touch_bot} left={touch_left} right={touch_right}"
            );
        }
    }
}

#[test]
fn test_render_ex_bbox_and_premultiplied_alpha() {
    let rig_data = repo_rig_data_dir();
    let cache_buf = rig_data.join("ark-models").join("cache");
    let cache = cache_buf.as_path();
    let poses_buf = rig_data.join("spine").join("custom_poses.json");
    let poses_path = poses_buf.as_path();
    if !cache.join("002_amiya").exists() || !poses_path.exists() {
        return;
    }
    let poses = CustomPoseStore::load(poses_path);
    let mut sp = SpinePlayer::load(cache, "002_amiya", &poses).unwrap();
    assert!(sp.last_render_bbox().is_none());

    let mut buf = Vec::new();
    let (w, h) = sp.step_and_render_desktop_rgba("idle", 0.016, false, true, 0, true, 160, 320, 240, &mut buf);
    let (x0, y0, x1, y1) = sp.last_render_bbox().expect("expected non-empty render bbox");
    assert!(x0 < x1 && y0 < y1 && x1 <= w && y1 <= h, "invalid bbox ({x0},{y0},{x1},{y1}) for {w}x{h}");

    let mut non_zero_alpha = 0usize;
    for y in 0..h {
        let row = &buf[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let r = row[x * 4];
            let g = row[x * 4 + 1];
            let b = row[x * 4 + 2];
            let a = row[x * 4 + 3];
            assert!(
                r <= a && g <= a && b <= a,
                "premultiplied invariant violated at ({x},{y}): rgba=({r},{g},{b},{a})"
            );
            if a > 0 {
                non_zero_alpha += 1;
                assert!(
                    x >= x0 && x < x1 && y >= y0 && y < y1,
                    "pixel ({x},{y}) a={a} outside bbox ({x0},{y0},{x1},{y1})"
                );
            }
        }
    }
    assert!(non_zero_alpha > 0, "expected rendered opaque pixels");
}
