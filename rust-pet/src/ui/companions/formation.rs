//! Squad formation layout, companion behavior policy, scale overrides, and
//! Sprint 7.5 stationary-only idle render cadence for multi-pet companions.

use std::collections::HashSet;
use std::f32::consts::TAU;
use std::path::Path;

use crate::core::constants::{
    COMPANION_MAX_SIZE_PX, MAX_COMPANIONS, MIN_DESKTOP_SIZE_PX, PET_HEIGHT_ASPECT_RATIO,
};
use crate::core::settings::{
    clamp_formation_spacing, clamp_slot_scale_override, CompanionBehavior, FormationMode,
    PetSettings, SnapshotMetrics,
};
use crate::engine::catalog::PublicCatalog;
use crate::engine::physics::{PetPhysics, ScreenMetrics};
use crate::engine::poses::CustomPoseStore;
use crate::engine::spine::{find_rig_files, list_cached_rig_keys, SpinePlayer};
use crate::engine::PetPlayer;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CompanionRole {
    Pinned,
    Swarm,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DesiredSlot {
    pub slot_key: String,
    pub pet_id: String,
    pub role: CompanionRole,
    pub badge_label: String,
    pub swarm_status: String,
}

/// Target render cadence (Hz) for stationary, calm companions (Sprint 7.5: 15–20 Hz).
pub const IDLE_CADENCE_HZ: f32 = 18.0;
/// Seconds between redraws when a companion is completely stationary and calm.
pub const IDLE_CADENCE_STEP_SECS: f32 = 1.0 / IDLE_CADENCE_HZ;
/// Deadzone (px) around formation target so companions settle and enter idle cadence cleanly.
const FORMATION_SETTLE_DEADZONE_PX: f32 = 10.0;
/// Maximum horizontal steering speed (px/sec) when moving into formation.
const FORMATION_STEER_SPEED_PX_SEC: f32 = 220.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct BehaviorStep {
    pub freeze_walk: bool,
    pub allow_roam: bool,
    pub steer_dx: f32,
}

/// Resolves a companion slot's configured behavior from `PetSettings.companion_configs`.
#[inline]
pub fn resolve_slot_behavior(settings: &PetSettings, pet_id: &str) -> CompanionBehavior {
    settings
        .companion_configs
        .iter()
        .find(|c| c.pet_id == pet_id)
        .map(|c| c.mode)
        .unwrap_or(CompanionBehavior::Follow)
}

/// Resolves effective companion scale percentage (`50..=150`) combining per-slot
/// `scale_override` (NaN/Inf-safe `0.5..=1.5`) with fallback `settings.companion_scale`.
#[inline]
pub fn resolve_effective_scale_pct(settings: &PetSettings, pet_id: &str) -> u16 {
    let override_mul = settings
        .companion_configs
        .iter()
        .find(|c| c.pet_id == pet_id)
        .and_then(|c| clamp_slot_scale_override(c.scale_override));
    if let Some(mul) = override_mul {
        (mul * 100.0).round().clamp(50.0, 150.0) as u16
    } else {
        u16::from(settings.companion_scale.clamp(75, 100))
    }
}

/// Computes `(pet_size, pet_h, win_w, win_h)` from desktop base size and effective scale percentage.
#[inline]
pub fn compute_scaled_slot_dims(desktop_size: i32, scale_pct: u16) -> (i32, i32, i32, i32) {
    let pct = f32::from(scale_pct.clamp(50, 150));
    let max_px = ((COMPANION_MAX_SIZE_PX as f32) * 1.5).round() as i32;
    let scaled = ((desktop_size as f32) * pct / 100.0).round() as i32;
    let ps = scaled.clamp(MIN_DESKTOP_SIZE_PX, max_px);
    let ph = ((ps as f32) * PET_HEIGHT_ASPECT_RATIO).round() as i32;
    let ww = ((ps as f32) * 1.95).round().max((ps + 96) as f32) as i32;
    let wh = ((ph as f32) * 1.40).round() as i32 + 48;
    (ps, ph, ww.max(200), wh)
}

/// Computes the target center-X position for a companion slot under `FormationMode`.
/// Returns `None` for `FormationMode::Free`.
pub fn compute_formation_target_x(
    mode: FormationMode,
    main_cx: f32,
    slot_index: usize,
    total_slots: usize,
    spacing_px: f32,
    orbit_phase_rad: f32,
) -> Option<f32> {
    let anchor = if main_cx.is_finite() { main_cx } else { 600.0 };
    let spacing = clamp_formation_spacing(spacing_px);
    let tier = ((slot_index / 2) + 1) as f32;
    let sign = if slot_index.is_multiple_of(2) { -1.0 } else { 1.0 };

    match mode {
        FormationMode::Free => None,
        FormationMode::Line => Some(anchor + sign * tier * spacing),
        FormationMode::VFormation => Some(anchor + sign * tier * spacing * 1.15),
        FormationMode::Orbit => {
            let phase = if orbit_phase_rad.is_finite() { orbit_phase_rad } else { 0.0 };
            let denom = total_slots.max(1) as f32;
            let angle = phase + (slot_index as f32) * (TAU / denom);
            Some(anchor + angle.cos() * spacing)
        }
    }
}

/// Evaluates horizontal steering and roaming policy for a companion based on
/// `CompanionBehavior` and active `FormationMode`.
#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_behavior_step(
    behavior: CompanionBehavior,
    formation: FormationMode,
    slot_cx: f32,
    main_cx: f32,
    slot_index: usize,
    total_slots: usize,
    spacing_px: f32,
    orbit_phase_rad: f32,
    dt: f32,
) -> BehaviorStep {
    let spacing = clamp_formation_spacing(spacing_px);
    let safe_dt = if dt.is_finite() { dt.clamp(0.0, 0.1) } else { 0.0 };
    let max_step = FORMATION_STEER_SPEED_PX_SEC * safe_dt;

    match behavior {
        CompanionBehavior::Rest => BehaviorStep {
            freeze_walk: true,
            allow_roam: false,
            steer_dx: 0.0,
        },
        CompanionBehavior::Roam => BehaviorStep {
            freeze_walk: false,
            allow_roam: true,
            steer_dx: 0.0,
        },
        CompanionBehavior::Guard => {
            let target_cx = compute_formation_target_x(
                formation,
                main_cx,
                slot_index,
                total_slots,
                spacing,
                orbit_phase_rad,
            )
            .unwrap_or_else(|| {
                let tier = ((slot_index / 2) + 1) as f32;
                let sign = if slot_index.is_multiple_of(2) { -1.0 } else { 1.0 };
                main_cx + sign * tier * (spacing * 0.75)
            });
            let dx = target_cx - slot_cx;
            if dx.abs() <= FORMATION_SETTLE_DEADZONE_PX * 1.5 {
                BehaviorStep {
                    freeze_walk: true,
                    allow_roam: false,
                    steer_dx: 0.0,
                }
            } else {
                let step = (dx * (safe_dt * 4.0).min(1.0)).clamp(-max_step, max_step);
                BehaviorStep {
                    freeze_walk: true,
                    allow_roam: false,
                    steer_dx: step,
                }
            }
        }
        CompanionBehavior::Follow => {
            if let Some(target_cx) = compute_formation_target_x(
                formation,
                main_cx,
                slot_index,
                total_slots,
                spacing,
                orbit_phase_rad,
            ) {
                let dx = target_cx - slot_cx;
                if dx.abs() <= FORMATION_SETTLE_DEADZONE_PX {
                    BehaviorStep {
                        freeze_walk: true,
                        allow_roam: false,
                        steer_dx: 0.0,
                    }
                } else {
                    let step = (dx * (safe_dt * 4.5).min(1.0)).clamp(-max_step, max_step);
                    BehaviorStep {
                        freeze_walk: true,
                        allow_roam: false,
                        steer_dx: step,
                    }
                }
            } else {
                let dx = main_cx - slot_cx;
                let leash = spacing * 2.2;
                if dx.abs() > leash {
                    let step = (dx * (safe_dt * 2.5).min(1.0)).clamp(-max_step, max_step);
                    BehaviorStep {
                        freeze_walk: false,
                        allow_roam: true,
                        steer_dx: step,
                    }
                } else {
                    BehaviorStep {
                        freeze_walk: false,
                        allow_roam: true,
                        steer_dx: 0.0,
                    }
                }
            }
        }
    }
}

/// Sprint 7.5 stationary-only idle render cadence controller.
///
/// - When `is_calm` is `false` (moving, dragged, airborne, clicking, particles, handoff, hover),
///   wakes immediately at full 60 Hz and returns `Some(effective_dt)`.
/// - When `is_calm` is `true`, accumulates `dt` until `IDLE_CADENCE_STEP_SECS` (~18 Hz)
///   and returns `None` on skipped frames so Spine/GDI redraws drop by ~70% at rest.
#[inline]
pub fn step_idle_render_cadence(accum: &mut f32, dt: f32, is_calm: bool) -> Option<f32> {
    let safe_dt = if dt.is_finite() && dt >= 0.0 { dt } else { 0.0 };
    if !is_calm {
        let eff = (*accum + safe_dt).clamp(0.0, 0.12);
        *accum = 0.0;
        return Some(eff);
    }
    *accum += safe_dt;
    if *accum >= IDLE_CADENCE_STEP_SECS {
        let eff = (*accum).min(0.12);
        *accum = 0.0;
        Some(eff)
    } else {
        None
    }
}


pub(super) fn phase_for_swarm_status(status: &str) -> &'static str {
    match status {
        "coding" | "editing" | "running" => "editing",
        "thinking" | "reading" | "searching" => "thinking",
        _ => "idle",
    }
}

pub(super) fn is_active_swarm_status(status: &str) -> bool {
    matches!(status, "thinking" | "coding" | "running" | "waiting")
}

pub(super) fn load_fallback_spine(rig_cache: &Path, poses: &CustomPoseStore) -> PetPlayer {
    if let Ok(sp) = SpinePlayer::load(rig_cache, "2013_cerber", poses) {
        return PetPlayer::Spine(Box::new(sp));
    }
    for name in list_cached_rig_keys(rig_cache) {
        if let Ok(sp) = SpinePlayer::load(rig_cache, &name, poses) {
            return PetPlayer::Spine(Box::new(sp));
        }
    }
    PetPlayer::None
}

pub(super) fn select_clip_from_fields<'a>(
    phys: &'a PetPhysics,
    player: &PetPlayer,
    is_grabbed: bool,
    is_working: bool,
    lock_work: bool,
    static_idle: bool,
    scr: &ScreenMetrics,
) -> &'a str {
    let (has_grab, has_fall) = (player.has_clip("grab"), player.has_clip("fall"));
    if lock_work {
        return if player.has_clip("work") { "work" } else { "interact" };
    }
    let mut clip = phys.active_clip(is_grabbed, has_grab, has_fall, static_idle);
    if !phys.can_sit(scr) && player.is_seated(clip) {
        clip = "idle";
    }
    if is_working
        && !is_grabbed
        && !phys.airborne
        && phys.oneshot_clip.is_none()
        && matches!(clip, "idle" | "interact")
        && player.has_clip("work")
    {
        clip = "work";
    }
    clip
}

pub(super) fn collect_available_ark_models(catalog: &PublicCatalog, rig_cache: &Path) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out: Vec<String> = catalog
        .by_id
        .values()
        .filter(|e| e.id.starts_with("ark:") && seen.insert(e.id.clone()))
        .filter(|e| find_rig_files(rig_cache, &e.ark_key).is_some())
        .map(|e| e.id.clone())
        .collect();
    if out.is_empty() {
        out = list_cached_rig_keys(rig_cache)
            .into_iter()
            .filter(|name| find_rig_files(rig_cache, name).is_some())
            .map(|name| format!("ark:{name}"))
            .collect();
    }
    out
}

pub(super) fn compute_desired_slots(
    settings: &PetSettings,
    snap: &SnapshotMetrics,
    available_models: &[String],
) -> Vec<DesiredSlot> {
    let max_pinned = settings.swarm_max_companions.clamp(1, MAX_COMPANIONS as i32) as usize;
    let mut slots: Vec<DesiredSlot> = settings
        .companion_pets
        .iter()
        .filter(|s| !s.trim().is_empty())
        .take(max_pinned)
        .enumerate()
        .map(|(idx, pid)| DesiredSlot {
            slot_key: format!("pinned:{idx}"),
            pet_id: pid.trim().to_string(),
            role: CompanionRole::Pinned,
            badge_label: String::new(),
            swarm_status: String::new(),
        })
        .collect();

    if !settings.swarm_companions {
        return slots;
    }
    let fallback: Vec<String> = available_models
        .iter()
        .filter(|m| m.as_str() != settings.pet_id.as_str())
        .cloned()
        .collect();
    let pool = if fallback.is_empty() { available_models } else { fallback.as_slice() };

    let max_swarm = settings.swarm_max_companions.clamp(1, MAX_COMPANIONS as i32) as usize;
    let mut swarm_idx = 0usize;
    for ag in &snap.active_agents {
        if swarm_idx >= max_swarm {
            break;
        }
        if ag.id.is_empty() || !ag.is_subagent || !is_active_swarm_status(&ag.status) {
            continue;
        }
        let configured = settings
            .swarm_pet_models
            .get(swarm_idx)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let pet_id = configured
            .or_else(|| (!pool.is_empty()).then(|| pool[swarm_idx % pool.len()].clone()))
            .unwrap_or_else(|| settings.pet_id.clone());
        let badge_label = if ag.title.trim().is_empty() {
            ag.id.clone()
        } else {
            ag.title.trim().to_string()
        };
        slots.push(DesiredSlot {
            slot_key: format!("swarm:{}", ag.id),
            pet_id,
            role: CompanionRole::Swarm,
            badge_label,
            swarm_status: ag.status.clone(),
        });
        swarm_idx += 1;
    }
    slots
}


#[allow(clippy::too_many_arguments)]
pub(super) fn compute_static_render_sig(
    clip: &str,
    facing_left: bool,
    pet_size: i32,
    pet_id: &str,
    show_shadow: bool,
    halo_rgb: Option<(u8, u8, u8)>,
    badge_label: &str,
    swarm_status: &str,
    win_pos: (i32, i32),
    seated: bool,
    effective_alpha: u8,
    pair_highlight: bool,
) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    clip.hash(&mut h);
    facing_left.hash(&mut h);
    pet_size.hash(&mut h);
    pet_id.hash(&mut h);
    show_shadow.hash(&mut h);
    halo_rgb.hash(&mut h);
    badge_label.hash(&mut h);
    swarm_status.hash(&mut h);
    win_pos.hash(&mut h);
    seated.hash(&mut h);
    effective_alpha.hash(&mut h);
    pair_highlight.hash(&mut h);
    h.finish()
}

pub(super) fn shuffle_model_pool(
    cached_models: &[String],
    catalog: &PublicCatalog,
    main_pet_id: &str,
    spawn_seq: usize,
) -> Vec<String> {
    let mut models: Vec<String> = cached_models.to_vec();
    if models.is_empty() {
        let mut seen = HashSet::new();
        models = catalog
            .by_id
            .values()
            .filter(|e| e.id.starts_with("ark:") && seen.insert(e.id.clone()))
            .map(|e| e.id.clone())
            .collect();
    }
    if models.is_empty() {
        return models;
    }
    let filtered: Vec<String> = models.iter().filter(|m| m.as_str() != main_pet_id).cloned().collect();
    let mut pool = if filtered.is_empty() { models } else { filtered };

    let mut seed = 0x9E37_79B9_7F4A_7C15u64
        ^ (spawn_seq as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64)
            .unwrap_or(0);
    for i in (1..pool.len()).rev() {
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        let j = (seed.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as usize % (i + 1);
        pool.swap(i, j);
    }
    pool
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::CompanionSlotConfig;

    #[test]
    fn formation_targets_cover_all_modes_and_nan_safety() {
        assert_eq!(compute_formation_target_x(FormationMode::Free, 500.0, 0, 3, 120.0, 0.0), None);

        let l0 = compute_formation_target_x(FormationMode::Line, 500.0, 0, 3, 120.0, 0.0);
        let l1 = compute_formation_target_x(FormationMode::Line, 500.0, 1, 3, 120.0, 0.0);
        let l2 = compute_formation_target_x(FormationMode::Line, 500.0, 2, 3, 120.0, 0.0);
        assert_eq!(l0, Some(380.0));
        assert_eq!(l1, Some(620.0));
        assert_eq!(l2, Some(260.0));

        let v0 = compute_formation_target_x(FormationMode::VFormation, 500.0, 0, 2, 100.0, 0.0);
        assert_eq!(v0, Some(385.0));

        let o0 = compute_formation_target_x(FormationMode::Orbit, 500.0, 0, 2, 100.0, 0.0);
        let o1 = compute_formation_target_x(FormationMode::Orbit, 500.0, 1, 2, 100.0, 0.0);
        assert!(o0.is_some_and(|x| (x - 600.0).abs() < 0.01));
        assert!(o1.is_some_and(|x| (x - 400.0).abs() < 0.01));

        // NaN/Inf spacing and phase clamp safely to finite values
        let safe = compute_formation_target_x(FormationMode::Orbit, f32::NAN, 0, 2, f32::NAN, f32::INFINITY);
        assert!(safe.is_some_and(f32::is_finite));
    }

    #[test]
    fn scale_override_clamps_safely_and_falls_back() {
        let s = PetSettings {
            companion_scale: 85,
            companion_configs: vec![
            CompanionSlotConfig {
                pet_id: "ark:a".into(),
                mode: CompanionBehavior::Guard,
                scale_override: Some(1.4),
            },
            CompanionSlotConfig {
                pet_id: "ark:b".into(),
                mode: CompanionBehavior::Rest,
                scale_override: Some(f32::NAN),
            },
            CompanionSlotConfig {
                pet_id: "ark:c".into(),
                mode: CompanionBehavior::Roam,
                scale_override: Some(3.0),
            },
            ],
            ..PetSettings::default()
        };
        assert_eq!(resolve_slot_behavior(&s, "ark:a"), CompanionBehavior::Guard);
        assert_eq!(resolve_slot_behavior(&s, "ark:missing"), CompanionBehavior::Follow);
        assert_eq!(resolve_effective_scale_pct(&s, "ark:a"), 140);
        assert_eq!(resolve_effective_scale_pct(&s, "ark:b"), 85);
        assert_eq!(resolve_effective_scale_pct(&s, "ark:c"), 150);
    }

    #[test]
    fn behavior_transitions_respect_rest_roam_guard_follow() {
        let rest = evaluate_behavior_step(CompanionBehavior::Rest, FormationMode::Line, 100.0, 500.0, 0, 2, 120.0, 0.0, 0.016);
        assert!(rest.freeze_walk && !rest.allow_roam && rest.steer_dx == 0.0);

        let roam = evaluate_behavior_step(CompanionBehavior::Roam, FormationMode::Line, 100.0, 500.0, 0, 2, 120.0, 0.0, 0.016);
        assert!(!roam.freeze_walk && roam.allow_roam && roam.steer_dx == 0.0);

        let follow = evaluate_behavior_step(CompanionBehavior::Follow, FormationMode::Line, 100.0, 500.0, 0, 2, 120.0, 0.0, 0.016);
        assert!(follow.freeze_walk && follow.steer_dx > 0.0);

        let guard_settled = evaluate_behavior_step(CompanionBehavior::Guard, FormationMode::Line, 382.0, 500.0, 0, 2, 120.0, 0.0, 0.016);
        assert!(guard_settled.freeze_walk && guard_settled.steer_dx == 0.0);
    }

    #[test]
    fn stationary_cadence_throttles_to_18hz_and_wakes_instantly_on_motion() {
        let mut accum = 0.0f32;
        let mut draws = 0u32;
        for _ in 0..60 {
            if step_idle_render_cadence(&mut accum, 1.0 / 60.0, true).is_some() {
                draws += 1;
            }
        }
        // ~15–20 Hz when stationary
        assert!((15..=20).contains(&draws), "expected 15..=20 draws/sec, got {draws}");

        // Instant wake-up on the very first non-calm frame
        let mut wake_accum = 0.01f32;
        let woke = step_idle_render_cadence(&mut wake_accum, 1.0 / 60.0, false);
        assert!(woke.is_some());
        assert_eq!(wake_accum, 0.0);
    }
}