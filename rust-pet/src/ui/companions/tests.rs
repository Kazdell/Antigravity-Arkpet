use std::collections::HashSet;

use super::formation::phase_for_swarm_status;
use super::slot::{CompanionInputState, CompanionRole, CompanionSlot};
use super::{compute_desired_slots};
use crate::core::settings::{ActiveAgentInfo, PetSettings, SnapshotMetrics};
use crate::engine::physics::{query_screen_metrics, PetPhysics, StepCtx};
use crate::engine::PetPlayer;
use crate::platform::gfx::DibSurface;

fn mk_agent(id: &str, title: &str, is_subagent: bool, status: &str) -> ActiveAgentInfo {
    ActiveAgentInfo {
        id: id.into(),
        title: title.into(),
        is_subagent,
        status: status.into(),
        age_sec: 1.0,
        used: 100,
    }
}

#[test]
fn test_compute_desired_slots_pinned_and_swarm_limits() {
    let settings = PetSettings {
        pet_id: "ark:2013_cerber".into(),
        companion_pets: vec![
            "ark:1001_amiya".into(),
            "ark:1002_exusiai".into(),
            "ark:1003_silverash".into(),
            "ark:1004_ignored".into(),
        ],
        swarm_companions: true,
        swarm_pet_models: vec!["ark:3001_skadi".into()],
        ..Default::default()
    };

    let snap = SnapshotMetrics {
        active_agents: vec![
            mk_agent("ag-main", "Coordinator", false, "thinking"),
            mk_agent("ag-1", "Reviewer", true, "thinking"),
            mk_agent("ag-2", "", true, "coding"),
            mk_agent("ag-idle", "DoneWorker", true, "done"),
            mk_agent("ag-3", "Tester", true, "waiting"),
            mk_agent("ag-4", "ExtraWorker", true, "running"),
        ],
        ..Default::default()
    };

    let catalog_models = vec![
        "ark:2013_cerber".into(),
        "ark:4001_kaltsit".into(),
        "ark:4002_mudrock".into(),
    ];
    let slots = compute_desired_slots(&settings, &snap, &catalog_models);
    assert_eq!(slots.len(), 6);
    assert_eq!(
        (slots[0].slot_key.as_str(), slots[0].pet_id.as_str(), slots[0].role),
        ("pinned:0", "ark:1001_amiya", CompanionRole::Pinned)
    );
    assert_eq!(
        (slots[2].slot_key.as_str(), slots[2].pet_id.as_str()),
        ("pinned:2", "ark:1003_silverash")
    );
    assert_eq!(
        (
            slots[3].slot_key.as_str(),
            slots[3].pet_id.as_str(),
            slots[3].badge_label.as_str(),
            slots[3].swarm_status.as_str()
        ),
        ("swarm:ag-1", "ark:3001_skadi", "Reviewer", "thinking")
    );
    assert_eq!(
        (slots[4].slot_key.as_str(), slots[4].pet_id.as_str(), slots[4].badge_label.as_str()),
        ("swarm:ag-2", "ark:4002_mudrock", "ag-2")
    );
    assert_eq!(
        (slots[5].slot_key.as_str(), slots[5].pet_id.as_str(), slots[5].swarm_status.as_str()),
        ("swarm:ag-3", "ark:4001_kaltsit", "waiting")
    );

    let mut settings_max5 = settings.clone();
    settings_max5.swarm_max_companions = 5;
    let mut snap5 = snap.clone();
    snap5.active_agents.push(mk_agent("ag-5", "Architect", true, "thinking"));
    snap5.active_agents.push(mk_agent("ag-6", "ExtraIgnored", true, "coding"));
    let slots5 = compute_desired_slots(&settings_max5, &snap5, &catalog_models);
    assert_eq!(slots5.len(), 9);
    assert_eq!(slots5[3].slot_key, "pinned:3");
    assert_eq!(slots5[7].slot_key, "swarm:ag-4");
    assert_eq!(slots5[8].slot_key, "swarm:ag-5");
}

#[test]
fn test_swarm_stand_still_and_lock_interact_when_working() {
    let scr = query_screen_metrics(600, 400, false);
    let (ps, ph, ww, wh) = CompanionSlot::compute_dims(140);
    let mut slot = CompanionSlot {
        slot_key: "swarm:ag-1".into(),
        pet_id: "ark:2013_cerber".into(),
        role: CompanionRole::Swarm,
        badge_label: "Reviewer".into(),
        swarm_status: "coding".into(),
        needs_load: false,
        hwnd: std::ptr::null_mut(),
        input: Box::new(CompanionInputState::new(300, 300)),
        player: PetPlayer::None,
        phys: PetPhysics::new(300.0, (scr.work_bottom - (wh - 14)) as f32),
        surface: DibSurface::new(ww, wh),
        canvas_rgba: vec![0u8; (ww as usize) * (wh as usize) * 4],
        sprite_rgba: Vec::new(),
        pet_size: ps,
        pet_h: ph,
        win_w: ww,
        win_h: wh,
        particles: Vec::new(),
        click_streak: 0,
        last_click_at: None,
        visible_now: false,
        topmost_now: false,
        ghost_now: false,
        hover_translucent_now: false,
        companion_scale: 90,
        idle_render_accum: 0.0,
        capture_excluded_now: false,
        cached_badge: None,
        cached_scr: scr,
        scr_tick: 0,
        last_head_screen_y: 324,
        social_dir: None,
        static_render_sig: None,
        static_head_offset_y: 24,
        bubble_was_visible: false,
        handoff: None,
        pair_highlight: false,
    };

    assert!(slot.is_swarm_working());
    assert_eq!(slot.select_animation_clip(false, true, &scr), "interact");
    assert_eq!(slot.select_animation_clip(false, false, &scr), "idle");

    slot.phys.airborne = true;
    assert_ne!(slot.select_animation_clip(false, true, &scr), "interact");
    slot.phys.airborne = false;

    slot.phys.roam_mode = crate::engine::physics::RoamMode::WalkRight;
    slot.phys.pause_walk();
    assert_eq!(slot.phys.roam_mode, crate::engine::physics::RoamMode::Idle);

    let start_x = slot.phys.x;
    let foot_off = slot.foot_offset();
    slot.phys.step(&StepCtx {
        dt: 0.05,
        win_w: slot.win_w,
        pet_w: slot.pet_size,
        foot_offset: foot_off,
        floor_win_y: scr.work_bottom - foot_off,
        scr: &scr,
        barriers: &[],
        free_roam: false,
        window_physics: true,
        is_grabbed: false,
        phase: slot.swarm_phase(),
    });
    assert_eq!(slot.phys.x, start_x);

    slot.swarm_status = "waiting".into();
    assert!(!slot.is_swarm_working());
}

#[test]
fn test_compute_desired_slots_swarm_disabled() {
    let settings = PetSettings { swarm_companions: false, ..Default::default() };
    let mut snap = SnapshotMetrics::default();
    snap.active_agents.push(mk_agent("ag-1", "Worker", true, "running"));
    let slots = compute_desired_slots(&settings, &snap, &["ark:2013_cerber".into()]);
    assert!(slots.is_empty());
}

#[test]
fn test_swarm_companion_roams_and_varies_clips_by_phase() {
    assert_eq!(phase_for_swarm_status("coding"), "editing");
    assert_eq!(phase_for_swarm_status("running"), "editing");
    assert_eq!(phase_for_swarm_status("thinking"), "thinking");
    assert_eq!(phase_for_swarm_status("waiting"), "idle");

    let scr = query_screen_metrics(600, 400, false);
    let win_w = 180;
    let foot_off = 200;
    let floor_y = scr.work_bottom - foot_off;
    let mut phys = PetPhysics::new((scr.work_left + 320) as f32, floor_y as f32);
    phys.roam_duration = 0.2;

    let mut seen_clips = HashSet::new();
    let start_x = phys.x;
    let mut max_dx = 0.0f32;
    for _ in 0..500 {
        phys.step(&StepCtx {
            dt: 0.05,
            win_w,
            pet_w: 152,
            foot_offset: foot_off,
            floor_win_y: floor_y,
            scr: &scr,
            barriers: &[],
            free_roam: true,
            window_physics: true,
            is_grabbed: false,
            phase: phase_for_swarm_status("coding"),
        });
        max_dx = max_dx.max((phys.x - start_x).abs());
        seen_clips.insert(phys.active_clip(false, true, true, false).to_string());
    }

    assert!(max_dx > 20.0, "expected swarm companion to walk horizontally, max_dx={max_dx}");
    assert!(seen_clips.len() >= 2, "expected multiple animation clips, got {seen_clips:?}");
}
