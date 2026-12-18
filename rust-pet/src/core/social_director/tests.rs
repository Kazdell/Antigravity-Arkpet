use super::*;
use crate::core::persona::VoiceRegister;

fn mk_actor(id: &str, pet_id: &str, arch: PersonaArchetype, x: f32) -> SocialActorSnapshot {
    SocialActorSnapshot {
        actor_id: id.to_string(),
        pet_id: pet_id.to_string(),
        display_name: id.to_string(),
        series: "ark".to_string(),
        rarity: 6,
        persona: PersonaSpec {
            archetype: arch,
            register: VoiceRegister::YouthF,
            particle: ParticleKind::Sparkle,
            base_key: pet_id.to_string(),
        },
        center_x: x,
        foot_y: 1000.0,
        standing_hwnd: 0,
        work_left: 0,
        work_right: 1920,
        is_grabbed: false,
        airborne: false,
        is_busy: false,
        just_landed: false,
    }
}

#[test]
fn test_four_beat_choreography_and_clean_gap_and_single_speaker() {
    let mut dir = SocialDirector::with_seed(0x517C_C1B7_2722_0A95);
    let aff = AffinityStore::empty();
    let mut a = mk_actor("main", "002_amiya", PersonaArchetype::GentleWarm, 400.0);
    a.just_landed = true;
    let b = mk_actor("comp1", "103_angel", PersonaArchetype::CheerfulEnergetic, 440.0);
    let mut actors = vec![a, b];

    // Trigger on Beat 1 (overlapping < 86px -> locked separation targets emitted)
    let d0 = dir.step(0.05, &actors, &aff, "en", false, 0.0, true, "balanced");
    assert!(dir.is_encounter_active());
    assert!(d0["main"].bubble_text.is_none());
    assert!(d0["comp1"].bubble_text.is_none());
    assert!(d0["main"].spawn_particle.is_some());
    assert!(d0["comp1"].spawn_particle.is_some());
    assert!(d0["main"].target_x.is_some());
    assert!(d0["comp1"].target_x.is_some());

    // Simulate smooth movement until locked separation completes (zero jitter)
    for _ in 0..24 {
        let dirs = dir.step(0.05, &actors, &aff, "en", false, 0.0, true, "balanced");
        if dirs.values().all(|d| d.target_x.is_none()) {
            break;
        }
        for actor in &mut actors {
            if let Some(d) = dirs.get(&actor.actor_id) {
                if let Some(tx) = d.target_x {
                    let step = (PET_WALK_SPEED_PX_SEC * d.walk_speed_mul * 0.05).min((tx - actor.center_x).abs());
                    actor.center_x += (tx - actor.center_x).signum() * step;
                }
            }
        }
    }
    assert!((actors[1].center_x - actors[0].center_x).abs() >= 86.0);

    // Beat 2: Actor A speaks
    let d2 = dir.step(0.05, &actors, &aff, "en", false, 0.0, true, "balanced");
    assert!(d2["main"].bubble_text.is_some());
    assert!(d2["comp1"].bubble_text.is_none());

    // Clean 150ms gap (t in 2.50..2.65)
    let d_gap = dir.step(2.45, &actors, &aff, "en", false, 0.0, true, "balanced");
    assert!(d_gap["main"].bubble_text.is_none());
    assert!(d_gap["comp1"].bubble_text.is_none());

    // Beat 3: Actor B responds
    let d3 = dir.step(0.15, &actors, &aff, "en", false, 0.0, true, "balanced");
    assert!(d3["main"].bubble_text.is_none());
    assert!(d3["comp1"].bubble_text.is_some());

    // Beat 4 (t > 5.15) -> SitTogether
    let d4 = dir.step(2.60, &actors, &aff, "en", false, 0.0, true, "balanced");
    assert!(d4["main"].bubble_text.is_none());
    assert!(d4["comp1"].bubble_text.is_none());
    assert_eq!(d4["main"].roam_mode_hint, Some(RoamMode::Sit));
    assert_eq!(d4["comp1"].roam_mode_hint, Some(RoamMode::Sit));
}

#[test]
fn test_quiet_mode_suppresses_bubbles_only() {
    let mut dir = SocialDirector::with_seed(11);
    let aff = AffinityStore::empty();
    let mut a = mk_actor("main", "002_amiya", PersonaArchetype::GentleWarm, 400.0);
    a.just_landed = true;
    // Start comfortably spaced at 95px -> immediate Beat 2 speech
    let b = mk_actor("comp1", "103_angel", PersonaArchetype::CheerfulEnergetic, 495.0);
    let actors = vec![a, b];

    let d2 = dir.step(0.05, &actors, &aff, "vi", true, 0.0, true, "balanced");
    assert!(d2["main"].bubble_text.is_none());
    assert!(d2["main"].clip_override.is_some());
    assert!(d2["main"].spawn_particle.is_some());

    let d3 = dir.step(2.7, &actors, &aff, "vi", true, 0.0, true, "balanced");
    assert!(d3["comp1"].bubble_text.is_none());
    assert!(d3["comp1"].clip_override.is_some());
    assert!(d3["comp1"].spawn_particle.is_some());
}

#[test]
fn test_drop_near_matchmaking_and_cooldown() {
    let mut dir = SocialDirector::with_seed(12);
    let aff = AffinityStore::empty();
    let a = mk_actor("main", "002_amiya", PersonaArchetype::GentleWarm, 400.0);
    let mut b = mk_actor("comp1", "103_angel", PersonaArchetype::CheerfulEnergetic, 495.0);
    b.just_landed = true;
    let actors = vec![a.clone(), b.clone()];

    dir.step(0.1, &actors, &aff, "en", false, 0.0, true, "balanced");
    assert!(dir.is_encounter_active());

    // Finish encounter (elapsed > 6.35)
    dir.step(6.5, &actors, &aff, "en", false, 0.0, true, "balanced");
    assert!(!dir.is_encounter_active());

    // Immediately dropping again should respect 12s pair cooldown
    dir.step(0.1, &actors, &aff, "en", false, 0.0, true, "balanced");
    assert!(!dir.is_encounter_active());

    // After 12.5s cooldown expires, dropping near triggers again
    let mut b_quiet = b;
    b_quiet.just_landed = false;
    dir.step(12.5, &[a.clone(), b_quiet], &aff, "en", false, 0.0, true, "balanced");
    assert!(!dir.is_encounter_active());
    dir.step(0.1, &actors, &aff, "en", false, 0.0, true, "balanced");
    assert!(dir.is_encounter_active());
}

#[test]
fn test_operator_x_boss_flinch_retreat() {
    let mut dir = SocialDirector::with_seed(13);
    let aff = AffinityStore::empty();
    let mut jessica = mk_actor("op", "235_jesica", PersonaArchetype::ShyReserved, 400.0);
    jessica.just_landed = true;
    let mut patriot = mk_actor("boss", "1506_patriot", PersonaArchetype::BossImposing, 495.0);
    patriot.series = "ark-boss".to_string();
    let actors = vec![jessica, patriot];

    dir.step(0.1, &actors, &aff, "en", false, 0.0, true, "balanced");
    let d4 = dir.step(5.3, &actors, &aff, "en", false, 0.0, true, "balanced");
    assert_eq!(d4["op"].spawn_particle, Some(ParticleKind::SweatDrop));
    assert_eq!(d4["op"].walk_speed_mul, 1.3);
    assert!(!d4["op"].hold_roam);
    assert!(d4["boss"].hold_roam);
}

#[test]
fn test_lore_pair_priority_and_squad_trigger() {
    let aff = AffinityStore::load(std::path::Path::new("D:/DesktopPet/rig-data"));
    let mut dir = SocialDirector::with_seed(42);
    let amiya = mk_actor("main", "002_amiya", PersonaArchetype::GentleWarm, 300.0);
    let angel = mk_actor("comp1", "103_angel", PersonaArchetype::CheerfulEnergetic, 360.0);
    let kalts = mk_actor("comp2", "003_kalts", PersonaArchetype::ScholarTactician, 600.0);
    let actors = vec![amiya, angel, kalts];

    assert!(dir.trigger_squad_encounter(&actors, "main", &aff, "vi"));
    assert_eq!(dir.active_encounter_pair(), Some(("main", "comp2")));
}

#[test]
fn test_trigger_squad_encounter_rotates_and_includes_chen_talulah() {
    let aff = AffinityStore::load(std::path::Path::new("D:/DesktopPet/rig-data"));
    let mut dir = SocialDirector::with_seed(7);
    let chen = mk_actor("main", "ark:010_chen_sale#10", PersonaArchetype::CoolStoic, 300.0);
    let hsg = mk_actor("comp1", "136_hsguma", PersonaArchetype::VeteranMature, 360.0);
    let mut talulah = mk_actor("comp2", "ark:1503_talula", PersonaArchetype::BossImposing, 460.0);
    talulah.series = "ark-boss".into();
    let actors = vec![chen.clone(), hsg.clone(), talulah.clone()];

    assert!(dir.trigger_squad_encounter(&actors, "main", &aff, "vi"));
    assert_eq!(dir.active_encounter_pair(), Some(("main", "comp1")));

    // Second trigger rotates to the next lore bond (Ch'en x Talulah)
    assert!(dir.trigger_squad_encounter(&actors, "main", &aff, "vi"));
    assert_eq!(dir.active_encounter_pair(), Some(("main", "comp2")));

    // Even when Main has no lore bonds, Companion x Companion lore pair (Ch'en x Talulah) triggers
    let guest = mk_actor("main", "103_angel", PersonaArchetype::CheerfulEnergetic, 240.0);
    let mut chen_comp = chen;
    chen_comp.actor_id = "comp1".into();
    let comp_lore = vec![guest, chen_comp, talulah];
    assert!(dir.trigger_squad_encounter(&comp_lore, "main", &aff, "vi"));
    assert_eq!(dir.active_encounter_pair(), Some(("comp1", "comp2")));
}

#[test]
fn test_boss_clash_mech_and_matrix_have_multiple_variants() {
    let mut boss = mk_actor("boss", "1506_patrt", PersonaArchetype::BossImposing, 400.0);
    boss.series = "ark-boss".into();
    let op = mk_actor("op", "010_chen", PersonaArchetype::CoolStoic, 460.0);
    let mut lines = std::collections::HashSet::new();
    for s in 0..8u64 {
        let (sc, _) = resolve_boss_clash(&boss, &op, true, "vi", s, None);
        lines.insert(sc.line_a);
    }
    assert!(lines.len() >= 3, "Expected >=3 Op x Boss lines, got {}", lines.len());

    let mech = mk_actor("m", "285_medic2", PersonaArchetype::MechanicalUnit, 400.0);
    let mut mech_lines = std::collections::HashSet::new();
    for s in 0..6u64 {
        let (sc, _) = resolve_mech_encounter(&mech, &op, true, "en", s, None);
        mech_lines.insert(sc.line_a);
    }
    assert!(mech_lines.len() >= 3);
}

#[test]
fn test_all_81_archetype_combinations_non_empty() {
    let all = [
        PersonaArchetype::GentleWarm,
        PersonaArchetype::CheerfulEnergetic,
        PersonaArchetype::CoolStoic,
        PersonaArchetype::VeteranMature,
        PersonaArchetype::FieryHotheaded,
        PersonaArchetype::ScholarTactician,
        PersonaArchetype::ShyReserved,
        PersonaArchetype::BossImposing,
        PersonaArchetype::MechanicalUnit,
    ];
    for lang in ["vi", "en", "zh"] {
        for &a in &all {
            for &b in &all {
                for seed in 0..4u64 {
                    let (s, _) = resolve_archetype_matrix(a, b, lang, seed, None);
                    assert!(!s.line_a.trim().is_empty(), "empty line_a for {a:?} x {b:?} ({lang})");
                    assert!(!s.line_b.trim().is_empty(), "empty line_b for {a:?} x {b:?} ({lang})");
                }
            }
        }
    }
}

#[test]
fn test_idle_campfire_sync_over_360s() {
    let mut dir = SocialDirector::new();
    let aff = AffinityStore::empty();
    let a = mk_actor("main", "002_amiya", PersonaArchetype::GentleWarm, 400.0);
    let b = mk_actor("comp1", "103_angel", PersonaArchetype::CheerfulEnergetic, 520.0);
    let actors = vec![a, b];

    let d = dir.step(0.25, &actors, &aff, "en", false, 365.0, true, "balanced");
    assert_eq!(d["main"].roam_mode_hint, Some(RoamMode::Sit));
    assert_eq!(d["comp1"].roam_mode_hint, Some(RoamMode::Sit));
}

#[test]
fn test_apply_social_directive_walk_sit_and_particle() {
    let scr = crate::engine::physics::query_screen_metrics(600, 400, false);
    let mut phys = PetPhysics::new(100.0, 400.0);
    let mut particles = Vec::new();
    let dir = ActorDirective {
        target_x: Some(300.0),
        walk_speed_mul: 1.0,
        spawn_particle: Some(ParticleKind::Heart),
        ..Default::default()
    };
    apply_social_directive(&mut phys, &mut particles, &dir, 160, 0.1, &scr, 42.0);
    assert_eq!(particles.len(), 1);
    assert_eq!(phys.roam_mode, RoamMode::WalkRight);
    assert!(!phys.facing_left);
    assert!((phys.x - 106.8).abs() < 0.01);

    let sit_dir = ActorDirective {
        clip_override: Some("sit"),
        roam_mode_hint: Some(RoamMode::Sit),
        ..Default::default()
    };
    apply_social_directive(&mut phys, &mut particles, &sit_dir, 160, 0.1, &scr, 42.0);
    if phys.can_sit(&scr) {
        assert_eq!(phys.roam_mode, RoamMode::Sit);
    } else {
        assert_eq!(phys.roam_mode, RoamMode::Idle);
    }
}

#[test]
fn test_middle_pet_sandwich_no_oscillation_three_pets() {
    let mut dir = SocialDirector::new();
    let aff = AffinityStore::empty();
    let a = mk_actor("p1", "002_amiya", PersonaArchetype::GentleWarm, 400.0);
    let b = mk_actor("p2", "103_angel", PersonaArchetype::CheerfulEnergetic, 440.0);
    let c = mk_actor("p3", "010_chen", PersonaArchetype::CoolStoic, 480.0);
    let mut actors = vec![a, b, c];

    // Repeatedly simulate spacing steps with no encounter (manual cadence); order p1 < p2 < p3 stays monotonic and converges cleanly.
    for _ in 0..80 {
        let dirs = dir.step(0.05, &actors, &aff, "en", false, 0.0, true, "manual");
        for actor in &mut actors {
            if let Some(d) = dirs.get(&actor.actor_id) {
                if let Some(tx) = d.target_x {
                    let step = (PET_WALK_SPEED_PX_SEC * 0.05f32).min((tx - actor.center_x).abs());
                    actor.center_x += (tx - actor.center_x).signum() * step;
                }
            }
        }
    }
    assert!(actors[0].center_x < actors[1].center_x);
    assert!(actors[1].center_x < actors[2].center_x);
    assert!(actors[1].center_x - actors[0].center_x >= 58.0);
    assert!(actors[2].center_x - actors[1].center_x >= 58.0);
    // Once settled, no more targets emitted (no ping-pong).
    let final_targets = SocialDirector::compute_idle_spacing_targets(&actors);
    assert!(final_targets.is_empty());
}

#[test]
fn test_same_screen_circle_chen_swire_hoshiguma_and_cadence() {
    let aff = AffinityStore::load(std::path::Path::new("D:/DesktopPet/rig-data"));
    let mut dir = SocialDirector::with_seed(99);
    // Placed far apart on the same screen (> 300px apart!) -> triggers circle encounter spontaneously
    let chen = mk_actor("c1", "1013_chen2", PersonaArchetype::CoolStoic, 180.0);
    let hsg = mk_actor("c2", "1044_hsgma2", PersonaArchetype::VeteranMature, 560.0);
    let swire = mk_actor("c3", "1033_swire2", PersonaArchetype::FieryHotheaded, 980.0);
    let mut actors = vec![chen, hsg, swire];

    // Manual cadence never triggers spontaneously
    dir.step(20.0, &actors, &aff, "vi", false, 0.0, true, "manual");
    assert!(!dir.is_encounter_active());

    // Balanced cadence triggers 3-pet circle across screen
    dir.step(0.1, &actors, &aff, "vi", false, 0.0, true, "balanced");
    assert!(dir.is_encounter_active());

    // Advance until approach settles
    for _ in 0..80 {
        let dirs = dir.step(0.05, &actors, &aff, "vi", false, 0.0, true, "balanced");
        for actor in &mut actors {
            if let Some(d) = dirs.get(&actor.actor_id) {
                if let Some(tx) = d.target_x {
                    let step = (PET_WALK_SPEED_PX_SEC * d.walk_speed_mul.max(1.0) * 0.05).min((tx - actor.center_x).abs());
                    actor.center_x += (tx - actor.center_x).signum() * step;
                }
            }
        }
    }
    // After approach, Beat 2/3/3.5 let all 3 speakers chime in sequentially
    let da = dir.step(0.1, &actors, &aff, "vi", false, 0.0, true, "balanced");
    assert!(da["c1"].bubble_text.is_some());
    let db = dir.step(2.65, &actors, &aff, "vi", false, 0.0, true, "balanced");
    assert!(db["c2"].bubble_text.is_some());
    let dc = dir.step(2.65, &actors, &aff, "vi", false, 0.0, true, "balanced");
    assert!(dc["c3"].bubble_text.is_some());
}

#[test]
fn test_explicit_pair_and_circle_triggers() {
    let aff = AffinityStore::load(std::path::Path::new("D:/DesktopPet/rig-data"));
    let mut dir = SocialDirector::with_seed(42);
    let chen = mk_actor("main", "1013_chen2", PersonaArchetype::CoolStoic, 300.0);
    let hsg = mk_actor("c1", "1044_hsgma2", PersonaArchetype::VeteranMature, 420.0);
    let swire = mk_actor("c2", "1033_swire2", PersonaArchetype::FieryHotheaded, 560.0);
    let actors = vec![chen, hsg, swire];

    assert!(dir.trigger_pair_encounter("1013_chen2", "1033_swire2", &actors, &aff, "vi"));
    let enc = dir.active.as_ref().expect("pair encounter active");
    assert_eq!(enc.actor_a, "main");
    assert_eq!(enc.actor_b, "c2");
    assert!(enc.actor_c.is_none());

    assert!(dir.trigger_circle_encounter(
        ["1013_chen2", "1044_hsgma2", "1033_swire2"],
        &actors,
        &aff,
        "vi"
    ));
    let enc3 = dir.active.as_ref().expect("circle encounter active");
    assert_eq!(enc3.actor_a, "main");
    assert_eq!(enc3.actor_b, "c1");
    assert_eq!(enc3.actor_c.as_deref(), Some("c2"));
}
