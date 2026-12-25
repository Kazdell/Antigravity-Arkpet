use std::collections::{HashMap, HashSet};

use crate::core::persona::{ParticleKind, PersonaArchetype};
use crate::engine::physics::RoamMode;

use super::{ActorDirective, SocialActorSnapshot};

pub const DEFAULT_CLUSTER_PET_SIZE_PX: f32 = 144.0;
pub const CLUSTER_SLOT_FACTOR: f32 = 0.78;
pub const CLUSTER_SLEEP_IDLE_SECS: f32 = 300.0;

const CROSS_EDGE_MAX_DX: f32 = 260.0;
const CROSS_EDGE_MAX_DY: f32 = 140.0;
const CROSS_EDGE_DURATION_SECS: f32 = 2.2;
const CROSS_EDGE_COOLDOWN_SECS: f32 = 18.0;

const TRAIN_MIN_DURATION_SECS: f32 = 4.0;
const TRAIN_MAX_DURATION_SECS: f32 = 6.0;
const TRAIN_TARGET_GAP_PX: f32 = 75.0;
const TRAIN_MIN_GAP_PX: f32 = 65.0;
const TRAIN_MAX_GAP_PX: f32 = 85.0;
const TRAIN_WALK_SPEED_MUL: f32 = 1.15;
const TRAIN_COOLDOWN_SECS: f32 = 20.0;
const TRAIN_EDGE_MARGIN_PX: f32 = 24.0;
const WIDE_SURFACE_MIN_PX: i32 = 320;

#[derive(Debug, Clone)]
struct CrossEdgeWave {
    actor_a: String,
    actor_b: String,
    elapsed: f32,
    emitted_sparkle: bool,
}

#[derive(Debug, Clone)]
struct FollowTrain {
    leader: String,
    follower: String,
    standing_hwnd: isize,
    elapsed: f32,
    duration: f32,
}

#[derive(Debug, Default)]
pub struct SquadModeState {
    active_wave: Option<CrossEdgeWave>,
    wave_cooldown: f32,
    active_train: Option<FollowTrain>,
    train_cooldown: f32,
}

pub fn allocate_cluster_sleep_slots(
    actors: &[SocialActorSnapshot],
    pet_size_px: f32,
) -> HashMap<String, f32> {
    let mut slots = HashMap::new();
    let step = pet_size_px.max(64.0) * CLUSTER_SLOT_FACTOR;

    // Group eligible actors by surface (standing_hwnd, work_left, work_right)
    let mut groups: HashMap<(isize, i32, i32), Vec<&SocialActorSnapshot>> = HashMap::new();
    for a in actors {
        if a.is_grabbed || a.airborne || a.is_busy {
            continue;
        }
        if a.work_right - a.work_left < WIDE_SURFACE_MIN_PX {
            continue;
        }
        groups
            .entry((a.standing_hwnd, a.work_left, a.work_right))
            .or_default()
            .push(a);
    }

    for ((_, wl, wr), mut group) in groups {
        if group.is_empty() {
            continue;
        }
        group.sort_by(|a, b| {
            a.center_x
                .total_cmp(&b.center_x)
                .then_with(|| a.actor_id.cmp(&b.actor_id))
        });
        let n = group.len();
        let margin = (step * 0.5).max(32.0);
        let lo = (wl as f32) + margin;
        let hi = ((wr as f32) - margin).max(lo);
        let span = step * (n.saturating_sub(1) as f32);
        let mean_x = group.iter().map(|a| a.center_x).sum::<f32>() / (n as f32);
        let max_start = (hi - span).max(lo);
        let start_x = (mean_x - span * 0.5).clamp(lo, max_start);

        for (idx, actor) in group.iter().enumerate() {
            let x = (start_x + (idx as f32) * step).min(hi);
            slots.insert(actor.actor_id.clone(), x);
        }
    }

    slots
}

impl SquadModeState {
    fn is_eligible(a: &SocialActorSnapshot, protected: &HashSet<String>) -> bool {
        !a.is_grabbed && !a.airborne && !a.is_busy && !protected.contains(&a.actor_id)
    }

    fn is_near_edge(a: &SocialActorSnapshot) -> bool {
        let lo = (a.work_left as f32) + TRAIN_EDGE_MARGIN_PX;
        let hi = (a.work_right as f32) - TRAIN_EDGE_MARGIN_PX;
        hi <= lo || a.center_x <= lo || a.center_x >= hi
    }

    fn is_energetic(a: &SocialActorSnapshot) -> bool {
        matches!(
            a.persona.archetype,
            PersonaArchetype::CheerfulEnergetic
                | PersonaArchetype::FieryHotheaded
                | PersonaArchetype::GentleWarm
        )
    }

    pub fn active_actor_ids(&self) -> HashSet<String> {
        let mut ids = HashSet::new();
        if let Some(w) = &self.active_wave {
            ids.insert(w.actor_a.clone());
            ids.insert(w.actor_b.clone());
        }
        if let Some(t) = &self.active_train {
            ids.insert(t.leader.clone());
            ids.insert(t.follower.clone());
        }
        ids
    }

    pub fn is_follow_train_active(&self) -> bool {
        self.active_train.is_some()
    }

    pub fn is_cross_edge_wave_active(&self) -> bool {
        self.active_wave.is_some()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        dt: f32,
        actors: &[SocialActorSnapshot],
        os_idle_secs: f32,
        living_idle: bool,
        cadence: &str,
        protected: &HashSet<String>,
        rng_seed: &mut u64,
    ) -> HashMap<String, ActorDirective> {
        let dt = dt.clamp(0.0, 2.0);
        self.wave_cooldown = (self.wave_cooldown - dt).max(0.0);
        self.train_cooldown = (self.train_cooldown - dt).max(0.0);

        let mut out: HashMap<String, ActorDirective> = HashMap::new();
        if actors.len() < 2 {
            self.active_wave = None;
            self.active_train = None;
            return out;
        }

        // 1. Cluster Sleep when OS idle > 300s (highest squad mode priority)
        if living_idle && os_idle_secs > CLUSTER_SLEEP_IDLE_SECS {
            self.active_wave = None;
            self.active_train = None;
            let slots = allocate_cluster_sleep_slots(actors, DEFAULT_CLUSTER_PET_SIZE_PX);
            for a in actors {
                if !Self::is_eligible(a, protected) {
                    continue;
                }
                let Some(&slot_x) = slots.get(&a.actor_id) else {
                    continue;
                };
                let settled = (slot_x - a.center_x).abs() <= 8.0;
                let (mode_hint, clip) = if a.standing_hwnd != 0 {
                    (RoamMode::Sit, Some("sit"))
                } else {
                    (RoamMode::Sleep, Some("sleep"))
                };
                out.insert(
                    a.actor_id.clone(),
                    ActorDirective {
                        hold_roam: settled,
                        target_x: if settled { None } else { Some(slot_x) },
                        walk_speed_mul: if settled { 1.0 } else { 0.85 },
                        clip_override: if settled { clip } else { None },
                        roam_mode_hint: Some(mode_hint),
                        ..Default::default()
                    },
                );
            }
            return out;
        }

        let by_id: HashMap<&str, &SocialActorSnapshot> =
            actors.iter().map(|a| (a.actor_id.as_str(), a)).collect();

        // 2. Cross-Edge Wave (different standing_hwnd, dx <= 260, dy <= 140)
        if let Some(wave) = &mut self.active_wave {
            let valid = by_id
                .get(wave.actor_a.as_str())
                .zip(by_id.get(wave.actor_b.as_str()))
                .filter(|(a, b)| {
                    Self::is_eligible(a, protected)
                        && Self::is_eligible(b, protected)
                        && a.standing_hwnd != b.standing_hwnd
                        && (a.center_x - b.center_x).abs() <= CROSS_EDGE_MAX_DX
                        && (a.foot_y - b.foot_y).abs() <= CROSS_EDGE_MAX_DY
                });
            wave.elapsed += dt;
            if let Some((a, b)) = valid {
                if wave.elapsed < CROSS_EDGE_DURATION_SECS {
                    let particle = if !wave.emitted_sparkle {
                        wave.emitted_sparkle = true;
                        Some(ParticleKind::Sparkle)
                    } else {
                        None
                    };
                    out.insert(
                        a.actor_id.clone(),
                        ActorDirective {
                            hold_roam: true,
                            facing_left: Some(b.center_x < a.center_x),
                            clip_override: Some("interact"),
                            spawn_particle: particle,
                            ..Default::default()
                        },
                    );
                    out.insert(
                        b.actor_id.clone(),
                        ActorDirective {
                            hold_roam: true,
                            facing_left: Some(a.center_x < b.center_x),
                            clip_override: Some("interact"),
                            spawn_particle: particle,
                            ..Default::default()
                        },
                    );
                    return out;
                }
            }
            self.active_wave = None;
            self.wave_cooldown = CROSS_EDGE_COOLDOWN_SECS;
        } else if cadence != "manual" && self.wave_cooldown <= 0.0 && self.active_train.is_none() {
            'wave_search: for i in 0..actors.len() {
                if !Self::is_eligible(&actors[i], protected) {
                    continue;
                }
                for j in (i + 1)..actors.len() {
                    if !Self::is_eligible(&actors[j], protected) {
                        continue;
                    }
                    let a = &actors[i];
                    let b = &actors[j];
                    if a.standing_hwnd != b.standing_hwnd
                        && (a.center_x - b.center_x).abs() <= CROSS_EDGE_MAX_DX
                        && (a.foot_y - b.foot_y).abs() <= CROSS_EDGE_MAX_DY
                    {
                        self.active_wave = Some(CrossEdgeWave {
                            actor_a: a.actor_id.clone(),
                            actor_b: b.actor_id.clone(),
                            elapsed: 0.0,
                            emitted_sparkle: true,
                        });
                        out.insert(
                            a.actor_id.clone(),
                            ActorDirective {
                                hold_roam: true,
                                facing_left: Some(b.center_x < a.center_x),
                                clip_override: Some("interact"),
                                spawn_particle: Some(ParticleKind::Sparkle),
                                ..Default::default()
                            },
                        );
                        out.insert(
                            b.actor_id.clone(),
                            ActorDirective {
                                hold_roam: true,
                                facing_left: Some(a.center_x < b.center_x),
                                clip_override: Some("interact"),
                                spawn_particle: Some(ParticleKind::Sparkle),
                                ..Default::default()
                            },
                        );
                        break 'wave_search;
                    }
                }
            }
            if !out.is_empty() {
                return out;
            }
        }

        // 3. Follow Train (4..6s, 65..85px gap, walk_speed_mul = 1.15, auto-cancel on grab/airborne/edge)
        if let Some(train) = &mut self.active_train {
            train.elapsed += dt;
            let valid = by_id
                .get(train.leader.as_str())
                .zip(by_id.get(train.follower.as_str()))
                .filter(|(l, f)| {
                    train.elapsed < train.duration
                        && Self::is_eligible(l, protected)
                        && Self::is_eligible(f, protected)
                        && l.standing_hwnd == train.standing_hwnd
                        && f.standing_hwnd == train.standing_hwnd
                        && !Self::is_near_edge(l)
                        && !Self::is_near_edge(f)
                });
            if let Some((leader, follower)) = valid {
                let side = if follower.center_x <= leader.center_x {
                    -1.0
                } else {
                    1.0
                };
                let dist = (leader.center_x - follower.center_x).abs();
                let target_x = if !(TRAIN_MIN_GAP_PX..=TRAIN_MAX_GAP_PX).contains(&dist) {
                    let raw = leader.center_x + side * TRAIN_TARGET_GAP_PX;
                    let lo = (follower.work_left as f32) + TRAIN_EDGE_MARGIN_PX;
                    let hi = ((follower.work_right as f32) - TRAIN_EDGE_MARGIN_PX).max(lo);
                    Some(raw.clamp(lo, hi))
                } else {
                    None
                };
                out.insert(
                    follower.actor_id.clone(),
                    ActorDirective {
                        target_x,
                        walk_speed_mul: TRAIN_WALK_SPEED_MUL,
                        facing_left: Some(leader.center_x < follower.center_x),
                        ..Default::default()
                    },
                );
                return out;
            }
            self.active_train = None;
            self.train_cooldown = TRAIN_COOLDOWN_SECS;
        } else if cadence != "manual" && self.train_cooldown <= 0.0 {
            'train_search: for i in 0..actors.len() {
                let l = &actors[i];
                if !Self::is_eligible(l, protected)
                    || Self::is_near_edge(l)
                    || l.work_right - l.work_left < WIDE_SURFACE_MIN_PX
                {
                    continue;
                }
                for (j, f) in actors.iter().enumerate() {
                    if i == j
                        || !Self::is_eligible(f, protected)
                        || Self::is_near_edge(f)
                        || l.standing_hwnd != f.standing_hwnd
                        || (l.foot_y - f.foot_y).abs() > 48.0
                    {
                        continue;
                    }
                    if !Self::is_energetic(l) && !Self::is_energetic(f) {
                        continue;
                    }
                    let dist = (l.center_x - f.center_x).abs();
                    if (60.0..=280.0).contains(&dist) {
                        *rng_seed = rng_seed
                            .wrapping_mul(6364136223846793005)
                            .wrapping_add(1442695040888963407);
                        let frac = ((*rng_seed >> 33) as f32) / (u32::MAX as f32);
                        let duration = TRAIN_MIN_DURATION_SECS
                            + frac * (TRAIN_MAX_DURATION_SECS - TRAIN_MIN_DURATION_SECS);
                        self.active_train = Some(FollowTrain {
                            leader: l.actor_id.clone(),
                            follower: f.actor_id.clone(),
                            standing_hwnd: l.standing_hwnd,
                            elapsed: 0.0,
                            duration,
                        });
                        let side = if f.center_x <= l.center_x { -1.0 } else { 1.0 };
                        let target_x = Some(l.center_x + side * TRAIN_TARGET_GAP_PX);
                        out.insert(
                            f.actor_id.clone(),
                            ActorDirective {
                                target_x,
                                walk_speed_mul: TRAIN_WALK_SPEED_MUL,
                                facing_left: Some(l.center_x < f.center_x),
                                ..Default::default()
                            },
                        );
                        break 'train_search;
                    }
                }
            }
        }

        out
    }
}
