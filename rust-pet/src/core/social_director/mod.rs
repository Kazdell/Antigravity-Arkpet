#![allow(dead_code)]

use std::collections::{HashMap, HashSet};

use crate::core::affinity::{AffinityStore, EncounterEnding};
use crate::core::constants::PET_WALK_SPEED_PX_SEC;
use crate::core::i18n::I18nStore;
use crate::core::persona::{ParticleKind, PersonaArchetype, PersonaSpec, ReactionParticle};
use crate::engine::physics::{PetPhysics, RoamMode, ScreenMetrics};

#[derive(Debug, Clone)]
pub struct SocialActorSnapshot {
    pub actor_id: String,
    pub pet_id: String,
    pub display_name: String,
    pub series: String,
    pub rarity: i32,
    pub persona: PersonaSpec,
    pub center_x: f32,
    pub foot_y: f32,
    pub standing_hwnd: isize,
    pub work_left: i32,
    pub work_right: i32,
    pub is_grabbed: bool,
    pub airborne: bool,
    pub is_busy: bool,
    pub just_landed: bool,
    pub recent_pet_combo: u8,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ActorDirective {
    pub hold_roam: bool,
    pub target_x: Option<f32>,
    pub walk_speed_mul: f32,
    pub facing_left: Option<bool>,
    pub clip_override: Option<&'static str>,
    pub bubble_text: Option<String>,
    pub spawn_particle: Option<ParticleKind>,
    pub roam_mode_hint: Option<RoamMode>,
}


#[derive(Debug, Clone)]
struct EncounterScript {
    line_a: String,
    line_b: String,
    line_c: Option<String>,
    clip_a: &'static str,
    clip_b: &'static str,
    clip_c: &'static str,
    sig_a: ParticleKind,
    sig_b: ParticleKind,
    sig_c: Option<ParticleKind>,
    particle_a: ParticleKind,
    particle_b: ParticleKind,
    particle_c: Option<ParticleKind>,
    ending: EncounterEnding,
    flinch_a: bool,
}

#[derive(Debug, Clone)]
struct ActiveEncounter {
    actor_a: String,
    actor_b: String,
    actor_c: Option<String>,
    initial_hwnd_a: isize,
    initial_hwnd_b: isize,
    initial_hwnd_c: Option<isize>,
    initial_foot_y_a: f32,
    initial_foot_y_b: f32,
    initial_foot_y_c: Option<f32>,
    a_is_left: bool,
    c_is_left_of_pair: bool,
    sep_x_a: Option<f32>,
    sep_x_b: Option<f32>,
    sep_x_c: Option<f32>,
    approach_elapsed: f32,
    elapsed: f32,
    beat_stage: u8,
    script: EncounterScript,
}

#[derive(Debug)]
pub struct SocialDirector {
    active: Option<ActiveEncounter>,
    spontaneous_cooldown: f32,
    pair_cooldowns: HashMap<(String, String), f32>,
    sit_until: HashMap<String, f32>,
    last_variant_by_pair: HashMap<(String, String), usize>,
    recent_squad_pair: Option<(String, String)>,
    bystander: bystander::BystanderState,
    squad_modes: squad_modes::SquadModeState,
    rng_state: u64,
}

impl Default for SocialDirector {
    fn default() -> Self {
        Self::new()
    }
}

impl SocialDirector {
    pub fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x517C_C1B7_2722_0A95, |d| d.as_nanos() as u64);
        let seed = (nanos ^ 0x9E37_79B9_7F4A_7C15).max(1);
        Self::with_seed(seed)
    }

    pub fn with_seed(seed: u64) -> Self {
        Self {
            active: None,
            spontaneous_cooldown: 10.0,
            pair_cooldowns: HashMap::new(),
            sit_until: HashMap::new(),
            last_variant_by_pair: HashMap::new(),
            recent_squad_pair: None,
            bystander: bystander::BystanderState::default(),
            squad_modes: squad_modes::SquadModeState::default(),
            rng_state: seed.max(1),
        }
    }

    pub fn is_encounter_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn active_encounter_pair(&self) -> Option<(&str, &str)> {
        self.active
            .as_ref()
            .map(|e| (e.actor_a.as_str(), e.actor_b.as_str()))
    }

    fn next_rand(&mut self) -> u64 {
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn next_rand_f32(&mut self) -> f32 {
        let v = self.next_rand() >> 40;
        (v as f32) / ((1u64 << 24) as f32)
    }

    fn pair_key(a: &str, b: &str) -> (String, String) {
        if a <= b {
            (a.to_string(), b.to_string())
        } else {
            (b.to_string(), a.to_string())
        }
    }

    fn is_eligible(a: &SocialActorSnapshot) -> bool {
        !a.is_grabbed && !a.airborne && !a.is_busy
    }

    fn is_boss(a: &SocialActorSnapshot) -> bool {
        a.series == "ark-boss" || a.persona.archetype == PersonaArchetype::BossImposing
    }

    fn is_mech(a: &SocialActorSnapshot) -> bool {
        a.persona.archetype == PersonaArchetype::MechanicalUnit
    }

    fn clamp_cx(cx: f32, a: &SocialActorSnapshot) -> f32 {
        let lo = (a.work_left + 44) as f32;
        let hi = (a.work_right - 44).max(a.work_left + 44) as f32;
        cx.clamp(lo, hi)
    }
}

mod apply;
mod bystander;
mod lines;
pub mod props;
mod scripts;
mod squad_modes;
#[cfg(test)]
mod tests;
mod triggers;

pub use apply::apply_social_directive;
#[allow(unused_imports)]
pub use props::{PropReaction, PropReactionState, PropTarget};
#[cfg(test)]
pub use squad_modes::allocate_cluster_sleep_slots;
use lines::*;
use scripts::*;
