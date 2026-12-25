use super::*;

fn mk_scr(left: i32, top: i32, right: i32, bottom: i32, monitors: &[(i32, i32, i32)]) -> ScreenMetrics {
    let mut arr = [MonitorWork::default(); 8];
    for (i, &(l, r, b)) in monitors.iter().take(8).enumerate() {
        arr[i] = MonitorWork { left: l, right: r, bottom: b };
    }
    ScreenMetrics {
        work_left: left,
        work_top: top,
        work_right: right,
        work_bottom: bottom,
        taskbar_visible_bottom: true,
        multi_monitor: true,
        monitors: arr,
        monitor_count: monitors.len().min(8),
    }
}

#[test]
fn test_contiguous_span_skips_misaligned_floor_monitor() {
    let scr_aligned = mk_scr(0, 0, 1920, 1032, &[(0, 1920, 1032), (1920, 3840, 1040)]);
    assert_eq!(PetPhysics::contiguous_floor_span(&scr_aligned), (0, 3840));

    let scr_offset = mk_scr(0, 0, 1920, 1032, &[(0, 1920, 1032), (1920, 3840, 720)]);
    assert_eq!(PetPhysics::contiguous_floor_span(&scr_offset), (0, 1920));
}

#[test]
fn test_clamp_to_screen_supports_negative_top_monitor() {
    let scr_top = mk_scr(0, -1080, 1920, -40, &[(0, 1920, -40)]);
    let mut phys = PetPhysics::new(-50.0, 200.0);
    phys.airborne = true;
    phys.clamp_to_screen(&scr_top, 340, 240);
    assert_eq!(phys.x, 0.0);
    assert_eq!(phys.y, (-40 - 240) as f32);
    assert!(!phys.airborne);

    let mut phys_high = PetPhysics::new(400.0, -1300.0);
    phys_high.airborne = true;
    phys_high.clamp_to_screen(&scr_top, 340, 240);
    assert_eq!(phys_high.y, (-1080 - 24) as f32);
}

#[test]
fn test_pause_walk_stops_walking_immediately() {
    let mut phys = PetPhysics::new(300.0, 700.0);
    phys.roam_mode = RoamMode::WalkRight;
    phys.pause_walk();
    assert!(matches!(phys.roam_mode, RoamMode::Idle));
    assert_eq!(phys.active_clip(false, true, true, false), "idle");
}

#[test]
fn test_just_landed_flag_sets_on_land_and_resets_next_step() {
    let scr = mk_scr(0, 0, 1920, 1032, &[(0, 1920, 1032)]);
    let mut phys = PetPhysics::new(400.0, 788.0);
    phys.airborne = true;
    phys.vy = 220.0;
    assert!(!phys.just_landed);

    let ctx = StepCtx {
        dt: 0.05,
        win_w: 340,
        pet_w: 220,
        foot_offset: 240,
        floor_win_y: 1032 - 240,
        scr: &scr,
        barriers: &[],
        free_roam: true,
        window_physics: true,
        is_grabbed: false,
        phase: "idle",
    };
    phys.step(&ctx);
    assert!(phys.just_landed);
    assert!(!phys.airborne);

    phys.step(&ctx);
    assert!(!phys.just_landed);
}

#[test]
fn test_social_helpers_stance_and_oneshot() {
    let mut phys = PetPhysics::new(400.0, 792.0);
    phys.set_social_stance(false, RoamMode::Sit, 12.0);
    assert!(!phys.facing_left);
    assert_eq!(phys.roam_mode, RoamMode::Sit);
    assert_eq!(phys.roam_duration, 12.0);

    phys.set_oneshot_sequence([("raw:Begin".to_string(), 0.2), ("raw:End".to_string(), 0.3)]);
    assert_eq!(phys.active_clip(false, true, true, false), "raw:Begin");
    let scr = mk_scr(0, 0, 1920, 1040, &[(0, 1920, 1040)]);
    let ctx = StepCtx {
        dt: 0.25,
        win_w: 348,
        pet_w: 152,
        foot_offset: 306,
        floor_win_y: 734,
        scr: &scr,
        barriers: &[],
        free_roam: false,
        window_physics: true,
        is_grabbed: false,
        phase: "idle",
    };
    phys.step(&ctx);
    assert_eq!(phys.active_clip(false, true, true, false), "raw:End");
    phys.step(&StepCtx { dt: 0.35, ..ctx });
    // Bare floor (standing_bar == None) must not allow Sit — falls back to Idle.
    assert_eq!(phys.active_clip(false, true, true, false), "idle");

    let mut floor_sits = 0usize;
    let mut floor_sleeps = 0usize;
    for _ in 0..400 {
        phys.pick_next_roam(&scr, 348, 152, "idle");
        match phys.roam_mode {
            RoamMode::Sit => floor_sits += 1,
            RoamMode::Sleep => {
                assert!(
                    phys.roam_duration >= ROAM_DURATION_SLEEP.min_sec,
                    "sleep should last >= {}s",
                    ROAM_DURATION_SLEEP.min_sec
                );
                floor_sleeps += 1;
            }
            _ => {}
        }
    }
    assert_eq!(floor_sits, 0, "must never sit on bare floor without a window ledge");
    assert!(
        (4..=60).contains(&floor_sleeps),
        "expected moderate sleep rate on floor, got sleep={floor_sleeps}"
    );

    // Perched on a window ledge: Sit is allowed, with reduced frequency vs walking/idle.
    phys.standing_hwnd = 99;
    phys.standing_bar = Some(WindowBarrier {
        hwnd: 99,
        left: 200,
        right: 1200,
        top: 400,
        bottom: 900,
        landable: true,
    });
    let mut ledge_sits = 0usize;
    let mut ledge_sleeps = 0usize;
    for _ in 0..400 {
        phys.pick_next_roam(&scr, 348, 152, "idle");
        match phys.roam_mode {
            RoamMode::Sit => {
                assert!(
                    phys.roam_duration >= ROAM_DURATION_SIT.min_sec,
                    "sit should last >= {}s",
                    ROAM_DURATION_SIT.min_sec
                );
                ledge_sits += 1;
            }
            RoamMode::Sleep => ledge_sleeps += 1,
            _ => {}
        }
    }
    assert!(
        (10..=70).contains(&ledge_sits) && (4..=55).contains(&ledge_sleeps),
        "expected moderate sit/sleep rates on ledge, got sit={ledge_sits} sleep={ledge_sleeps}"
    );
}

#[test]
fn test_roam_bounds_on_maximized_and_narrow_windows_prevent_walk_in_place() {
    let scr = mk_scr(0, 0, 1920, 1032, &[(0, 1920, 1032)]);
    let mut phys = PetPhysics::new(0.0, 200.0);
    phys.standing_hwnd = 1;
    phys.standing_bar = Some(WindowBarrier {
        hwnd: 1,
        left: 0,
        right: 1920,
        top: 500,
        bottom: 1000,
        landable: true,
    });
    phys.roam_mode = RoamMode::WalkLeft;
    phys.roam_duration = 10.0;
    let ctx = StepCtx {
        dt: 0.05,
        win_w: 372,
        pet_w: 184,
        foot_offset: 300,
        floor_win_y: 732,
        scr: &scr,
        barriers: &[phys.standing_bar.unwrap()],
        free_roam: true,
        window_physics: true,
        is_grabbed: false,
        phase: "idle",
    };
    phys.step(&ctx);
    assert_eq!(phys.roam_mode, RoamMode::WalkRight, "must reverse at screen left edge instead of walking in place");
    assert!(phys.x >= 0.0);

    // Narrow barrier (<4px roam span) must switch to Idle rather than flip-flopping Left/Right.
    let narrow = WindowBarrier {
        hwnd: 2,
        left: 500,
        right: 720,
        top: 500,
        bottom: 900,
        landable: true,
    };
    phys.standing_hwnd = 2;
    phys.standing_bar = Some(narrow);
    phys.x = 426.0;
    phys.roam_mode = RoamMode::WalkRight;
    phys.step(&StepCtx {
        barriers: &[narrow],
        ..ctx
    });
    assert_eq!(phys.roam_mode, RoamMode::Idle);
}

#[test]
fn test_drop_snap_respects_z_occlusion_and_negative_monitor_top() {
    let front_win = WindowBarrier { hwnd: 10, left: 100, right: 900, top: 260, bottom: 820, landable: true };
    let occluded_bg = WindowBarrier { hwnd: 11, left: 50, right: 950, top: 120, bottom: 700, landable: true };
    let mut phys = PetPhysics::new(300.0, 260.0 - 300.0 + 28.0);
    phys.vy = 120.0;
    // Foot is at 288 (inside front_win title bar 260..306), even though occluded_bg has top 120 behind it.
    let snapped = phys.try_snap_drop_to_window(&[front_win, occluded_bg], 372, 184, 300);
    assert!(snapped);
    assert_eq!(phys.standing_hwnd, 10);
    assert!(!phys.airborne);

    // Monitor 2 negative top coordinate (-120) must also land properly.
    let mon2_win = WindowBarrier { hwnd: 12, left: -1600, right: -400, top: -120, bottom: 600, landable: true };
    let mut phys2 = PetPhysics::new(-1100.0, -120.0 - 300.0 + 24.0);
    assert!(phys2.try_snap_drop_to_window(&[mon2_win], 372, 184, 300));
    assert_eq!(phys2.standing_hwnd, 12);

    // Maximized front window (landable=false) must occlude floating windows behind it.
    let max_front = WindowBarrier { hwnd: 13, left: 0, right: 1920, top: 0, bottom: 1032, landable: false };
    let bg_float = WindowBarrier { hwnd: 14, left: 200, right: 1000, top: 300, bottom: 800, landable: true };
    let mut phys3 = PetPhysics::new(400.0, 300.0 - 300.0 + 16.0);
    phys3.vy = 80.0;
    assert!(!phys3.try_snap_drop_to_window(&[max_front, bg_float], 372, 184, 300));
}

#[test]
fn test_interact_duration_streak_damp_and_phase_weights() {
    assert!((ROAM_DURATION_INTERACT.min_sec - 1.4).abs() < 1e-5);
    assert!((ROAM_DURATION_INTERACT.spread_sec - 0.8).abs() < 1e-5);
    const { assert!(STREAK_DAMP_INTERACT <= 0.05); }

    for (name, w, expected_interact) in [
        ("active_work", ROAM_WEIGHTS_ACTIVE_WORK, 0.16),
        ("thinking", ROAM_WEIGHTS_THINKING, 0.15),
        ("idle", ROAM_WEIGHTS_IDLE, 0.11),
    ] {
        let sum = w.walk + w.idle + w.sit + w.sleep + w.interact;
        assert!((sum - 1.0).abs() < 1e-5, "{name} weights sum to {sum}, expected 1.0");
        assert!((w.interact - expected_interact).abs() < 1e-5, "{name} interact weight mismatch");
    }

    let scr = mk_scr(0, 0, 1920, 1040, &[(0, 1920, 1040)]);
    let mut phys = PetPhysics::new(400.0, 734.0);
    let mut back_to_back = 0usize;
    let mut prev_interact = false;
    for _ in 0..400 {
        phys.pick_next_roam(&scr, 348, 152, "idle");
        let is_interact = phys.roam_mode == RoamMode::Interact;
        if is_interact && prev_interact {
            back_to_back += 1;
        }
        prev_interact = is_interact;
    }
    assert!(back_to_back <= 3, "too many back-to-back interact streaks: {back_to_back}");
}
