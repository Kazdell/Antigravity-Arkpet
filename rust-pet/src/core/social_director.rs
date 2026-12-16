#![allow(dead_code)]

use std::collections::HashMap;

use crate::core::affinity::{AffinityStore, EncounterEnding};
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

/// Applies a social `ActorDirective` to a pet's physics state and reaction particles.
pub fn apply_social_directive(
    phys: &mut PetPhysics,
    particles: &mut Vec<ReactionParticle>,
    dir: &ActorDirective,
    win_w: i32,
    dt: f32,
    scr: &ScreenMetrics,
    particle_y: f32,
) {
    if let Some(fl) = dir.facing_left {
        phys.facing_left = fl;
    }
    if let Some(pk) = dir.spawn_particle {
        particles.push(ReactionParticle::new(
            (win_w as f32) * 0.5,
            particle_y,
            1.0,
            pk,
        ));
    }
    if let Some(tx) = dir.target_x.filter(|_| dir.walk_speed_mul > 0.0) {
        let target_win_x = tx - (win_w as f32) * 0.5;
        let dx = target_win_x - phys.x;
        if dx.abs() <= 3.0 {
            phys.x = target_win_x;
            phys.roam_mode = RoamMode::Idle;
            if let Some(fl) = dir.facing_left {
                phys.facing_left = fl;
            }
        } else {
            let step = (68.0 * dir.walk_speed_mul * dt.max(0.0)).min(dx.abs());
            phys.x += dx.signum() * step;
            let go_left = dx < 0.0;
            phys.facing_left = dir.facing_left.unwrap_or(go_left);
            phys.roam_mode = if go_left {
                RoamMode::WalkLeft
            } else {
                RoamMode::WalkRight
            };
            phys.oneshot_clip = None;
        }
        return;
    }

    if let Some(mode) = dir.roam_mode_hint {
        let safe_mode = if matches!(mode, RoamMode::Sit | RoamMode::Sleep) && !phys.can_sit(scr) {
            RoamMode::Idle
        } else {
            mode
        };
        let face = dir.facing_left.unwrap_or(phys.facing_left);
        phys.set_social_stance(face, safe_mode, 0.5);
    }
    if let Some(clip) = dir.clip_override {
        if clip == "sit" {
            if phys.can_sit(scr) {
                phys.roam_mode = RoamMode::Sit;
                phys.oneshot_clip = None;
                phys.oneshot_timer = 0.0;
            }
        } else if clip == "idle" {
            phys.roam_mode = RoamMode::Idle;
            phys.oneshot_clip = None;
            phys.oneshot_timer = 0.0;
        } else {
            phys.set_oneshot(clip, 0.25);
        }
    }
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

    pub fn compute_idle_spacing_targets(actors: &[SocialActorSnapshot]) -> HashMap<String, f32> {
        let mut targets = HashMap::new();
        let eligible: Vec<&SocialActorSnapshot> = actors
            .iter()
            .filter(|a| Self::is_eligible(a))
            .collect();
        if eligible.len() < 2 {
            return targets;
        }

        // Partition into same-floor groups, then sort left-to-right to keep neighbor order invariant.
        let mut used = vec![false; eligible.len()];
        for start_i in 0..eligible.len() {
            if used[start_i] {
                continue;
            }
            used[start_i] = true;
            let mut floor_group = vec![eligible[start_i]];
            let ref_y = eligible[start_i].foot_y;
            for j in (start_i + 1)..eligible.len() {
                if !used[j] && (eligible[j].foot_y - ref_y).abs() < 32.0 {
                    used[j] = true;
                    floor_group.push(eligible[j]);
                }
            }
            if floor_group.len() < 2 {
                continue;
            }
            floor_group.sort_by(|a, b| {
                a.center_x
                    .partial_cmp(&b.center_x)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.actor_id.cmp(&b.actor_id))
            });

            // Split into contiguous crowded clusters (< 72px link, triggered only when min gap < 58px).
            let mut c_start = 0usize;
            while c_start < floor_group.len() {
                let mut c_end = c_start + 1;
                let mut min_gap = f32::MAX;
                while c_end < floor_group.len() {
                    let gap = floor_group[c_end].center_x - floor_group[c_end - 1].center_x;
                    if gap < 72.0 {
                        min_gap = min_gap.min(gap);
                        c_end += 1;
                    } else {
                        break;
                    }
                }
                let cluster = &floor_group[c_start..c_end];
                c_start = c_end;
                if cluster.len() < 2 || min_gap >= 58.0 {
                    continue;
                }
                let lo = cluster
                    .iter()
                    .map(|c| c.work_left + 44)
                    .max()
                    .unwrap_or(44);
                let hi = cluster
                    .iter()
                    .map(|c| c.work_right - 44)
                    .min()
                    .unwrap_or(lo)
                    .max(lo);
                let count = cluster.len() as f32;
                let ideal_gap = (((hi - lo) as f32) / (count - 1.0)).clamp(28.0, 76.0);
                let span = ideal_gap * (count - 1.0);
                let mid = (cluster[0].center_x + cluster[cluster.len() - 1].center_x) * 0.5;
                let start_x = (mid - span * 0.5).clamp(lo as f32, (hi as f32 - span).max(lo as f32));
                for (k, actor) in cluster.iter().enumerate() {
                    let tx = Self::clamp_cx(start_x + (k as f32) * ideal_gap, actor);
                    if (tx - actor.center_x).abs() > 4.0 {
                        targets.insert(actor.actor_id.clone(), tx);
                    }
                }
            }
        }
        targets
    }

    fn spontaneous_cadence_range(freq: &str) -> Option<(f32, f32)> {
        match freq.trim().to_ascii_lowercase().as_str() {
            "manual" => None,
            "lively" => Some((18.0, 32.0)),
            "calm" => Some((80.0, 125.0)),
            _ => Some((36.0, 58.0)),
        }
    }

    fn compute_locked_pair_targets(
        a: &SocialActorSnapshot,
        b: &SocialActorSnapshot,
        a_is_left: bool,
    ) -> (Option<f32>, Option<f32>) {
        let dist = (a.center_x - b.center_x).abs();
        if (86.0..=140.0).contains(&dist) {
            return (None, None);
        }
        let lo = a.work_left.max(b.work_left) + 48;
        let hi = (a.work_right.min(b.work_right) - 48).max(lo + 96);
        let mid = ((a.center_x + b.center_x) * 0.5).clamp((lo + 48) as f32, (hi - 48) as f32);
        let sign = if a_is_left { -1.0 } else { 1.0 };
        let tx_a = Self::clamp_cx(mid + sign * 48.0, a);
        let tx_b = Self::clamp_cx(mid - sign * 48.0, b);
        (
            ((tx_a - a.center_x).abs() > 4.5).then_some(tx_a),
            ((tx_b - b.center_x).abs() > 4.5).then_some(tx_b),
        )
    }

    fn start_encounter(
        &mut self,
        a: &SocialActorSnapshot,
        b: &SocialActorSnapshot,
        affinity: &AffinityStore,
        lang: &str,
    ) {
        let key = Self::pair_key(&a.actor_id, &b.actor_id);
        let avoid_idx = self.last_variant_by_pair.get(&key).copied();
        let seed = self.next_rand();
        let (script, picked_idx) = resolve_chemistry(a, b, affinity, lang, seed, avoid_idx);
        self.last_variant_by_pair.insert(key, picked_idx);
        let a_is_left = if (a.center_x - b.center_x).abs() < 2.0 {
            a.actor_id <= b.actor_id
        } else {
            a.center_x < b.center_x
        };
        let (sep_x_a, sep_x_b) = Self::compute_locked_pair_targets(a, b, a_is_left);
        self.sit_until.remove(&a.actor_id);
        self.sit_until.remove(&b.actor_id);
        self.active = Some(ActiveEncounter {
            actor_a: a.actor_id.clone(),
            actor_b: b.actor_id.clone(),
            actor_c: None,
            a_is_left,
            c_is_left_of_pair: false,
            sep_x_a,
            sep_x_b,
            sep_x_c: None,
            approach_elapsed: 0.0,
            elapsed: 0.0,
            beat_stage: 0,
            script,
        });
    }

    fn start_circle_encounter(
        &mut self,
        a: &SocialActorSnapshot,
        b: &SocialActorSnapshot,
        c: &SocialActorSnapshot,
        affinity: &AffinityStore,
        lang: &str,
    ) {
        let key = Self::pair_key(&a.actor_id, &b.actor_id);
        let avoid_idx = self.last_variant_by_pair.get(&key).copied();
        let seed = self.next_rand();
        let (mut script, picked_idx) = resolve_chemistry(a, b, affinity, lang, seed, avoid_idx);
        self.last_variant_by_pair.insert(key, picked_idx);

        // Pull authentic 3rd speaker reaction from B<->C or A<->C lore bond
        let norm_lang = I18nStore::normalize_lang(lang);
        let third_seed = self.next_rand();
        let c_script = affinity
            .pick_pair_script_avoiding(&c.pet_id, &b.pet_id, norm_lang, third_seed, None)
            .or_else(|| {
                affinity.pick_pair_script_avoiding(&c.pet_id, &a.pet_id, norm_lang, third_seed, None)
            });
        if let Some((cs, _)) = c_script {
            script.line_c = Some(cs.line_a);
            script.sig_c = Some(cs.particle_a);
            script.particle_c = Some(cs.particle_a);
        } else {
            let (fb, _) =
                resolve_chemistry(c, a, affinity, lang, third_seed, None);
            script.line_c = Some(fb.line_a);
            script.sig_c = Some(fb.sig_a);
            script.particle_c = Some(fb.particle_a);
        }

        // Order all 3 actors left-to-right into 3 cleanly spaced slots (94px apart)
        let mut sorted = [a, b, c];
        sorted.sort_by(|x, y| {
            x.center_x
                .total_cmp(&y.center_x)
                .then_with(|| x.actor_id.cmp(&y.actor_id))
        });
        let lo = sorted.iter().map(|s| s.work_left + 48).max().unwrap_or(48);
        let hi = sorted
            .iter()
            .map(|s| s.work_right - 48)
            .min()
            .unwrap_or(lo + 220)
            .max(lo + 188);
        let span = 188.0f32.min((hi - lo) as f32);
        let gap = span * 0.5;
        let mid = ((sorted[0].center_x + sorted[2].center_x) * 0.5)
            .clamp(lo as f32 + gap, hi as f32 - gap);
        let slots_x = [mid - gap, mid, mid + gap];
        let slot_for = |id: &str| -> (usize, f32) {
            let pos = sorted.iter().position(|s| s.actor_id == id).unwrap_or(0);
            (pos, slots_x[pos])
        };
        let (pos_a, raw_xa) = slot_for(&a.actor_id);
        let (pos_b, raw_xb) = slot_for(&b.actor_id);
        let (pos_c, raw_xc) = slot_for(&c.actor_id);

        let tx_a = Self::clamp_cx(raw_xa, a);
        let tx_b = Self::clamp_cx(raw_xb, b);
        let tx_c = Self::clamp_cx(raw_xc, c);

        let a_is_left = pos_a < pos_b;
        let mid_ab = (tx_a + tx_b) * 0.5;
        let c_is_left_of_pair = tx_c < mid_ab || pos_c == 0;

        self.sit_until.remove(&a.actor_id);
        self.sit_until.remove(&b.actor_id);
        self.sit_until.remove(&c.actor_id);
        self.recent_squad_pair = Some(Self::pair_key(&a.actor_id, &b.actor_id));
        self.active = Some(ActiveEncounter {
            actor_a: a.actor_id.clone(),
            actor_b: b.actor_id.clone(),
            actor_c: Some(c.actor_id.clone()),
            a_is_left,
            c_is_left_of_pair,
            sep_x_a: ((tx_a - a.center_x).abs() > 4.5).then_some(tx_a),
            sep_x_b: ((tx_b - b.center_x).abs() > 4.5).then_some(tx_b),
            sep_x_c: ((tx_c - c.center_x).abs() > 4.5).then_some(tx_c),
            approach_elapsed: 0.0,
            elapsed: 0.0,
            beat_stage: 0,
            script,
        });
    }

    pub fn trigger_squad_encounter(
        &mut self,
        actors: &[SocialActorSnapshot],
        main_id: &str,
        affinity: &AffinityStore,
        lang: &str,
    ) -> bool {
        if let Some((ia, ib, ic)) = self.find_lore_circle_triplet(actors, affinity) {
            let circle_lead = Self::pair_key(&actors[ia].actor_id, &actors[ib].actor_id);
            if self.recent_squad_pair.as_ref() != Some(&circle_lead) {
                let a = actors[ia].clone();
                let b = actors[ib].clone();
                let c = actors[ic].clone();
                self.start_circle_encounter(&a, &b, &c, affinity, lang);
                return true;
            }
        }

        let mut main_lore: Vec<(&SocialActorSnapshot, &SocialActorSnapshot, f32)> = Vec::new();
        let mut comp_lore: Vec<(&SocialActorSnapshot, &SocialActorSnapshot, f32)> = Vec::new();
        let mut main_near: Vec<(&SocialActorSnapshot, &SocialActorSnapshot, f32)> = Vec::new();

        for i in 0..actors.len() {
            let a = &actors[i];
            if !Self::is_eligible(a) {
                continue;
            }
            for b in actors.iter().skip(i + 1) {
                if !Self::is_eligible(b) {
                    continue;
                }
                let dist = (a.center_x - b.center_x).abs() + (a.foot_y - b.foot_y).abs() * 2.0;
                let has_main = a.actor_id == main_id || b.actor_id == main_id;
                let has_lore = affinity.find_pair(&a.pet_id, &b.pet_id).is_some();
                let (first, second) = if b.actor_id == main_id { (b, a) } else { (a, b) };
                if has_main && has_lore {
                    main_lore.push((first, second, dist));
                } else if has_lore {
                    comp_lore.push((first, second, dist));
                } else if has_main {
                    main_near.push((first, second, dist));
                }
            }
        }

        let mut pool = if !main_lore.is_empty() {
            main_lore
        } else if !comp_lore.is_empty() {
            comp_lore
        } else {
            main_near
        };
        if pool.is_empty() {
            return false;
        }
        pool.sort_by(|x, y| x.2.total_cmp(&y.2));

        let chosen = if pool.len() > 1 {
            pool.iter()
                .find(|(a, b, _)| {
                    self.recent_squad_pair.as_ref() != Some(&Self::pair_key(&a.actor_id, &b.actor_id))
                })
                .copied()
                .unwrap_or(pool[0])
        } else {
            pool[0]
        };

        self.recent_squad_pair = Some(Self::pair_key(&chosen.0.actor_id, &chosen.1.actor_id));
        self.start_encounter(chosen.0, chosen.1, affinity, lang);
        true
    }

    fn find_eligible_actor_idx(
        actors: &[SocialActorSnapshot],
        query_id: &str,
        affinity: &AffinityStore,
        exclude: &[usize],
    ) -> Option<usize> {
        let q_canon = affinity.canonical_key(query_id);
        actors.iter().enumerate().find_map(|(idx, a)| {
            if exclude.contains(&idx) || !Self::is_eligible(a) {
                return None;
            }
            let matched = a.pet_id == query_id
                || (!q_canon.is_empty() && affinity.canonical_key(&a.pet_id) == q_canon);
            matched.then_some(idx)
        })
    }

    pub fn trigger_pair_encounter(
        &mut self,
        id_a: &str,
        id_b: &str,
        actors: &[SocialActorSnapshot],
        affinity: &AffinityStore,
        lang: &str,
    ) -> bool {
        let Some(ia) = Self::find_eligible_actor_idx(actors, id_a, affinity, &[]) else {
            return false;
        };
        let Some(ib) = Self::find_eligible_actor_idx(actors, id_b, affinity, &[ia]) else {
            return false;
        };
        let a = actors[ia].clone();
        let b = actors[ib].clone();
        let key = Self::pair_key(&a.actor_id, &b.actor_id);
        self.pair_cooldowns.remove(&key);
        self.active = None;
        self.recent_squad_pair = Some(key);
        self.start_encounter(&a, &b, affinity, lang);
        true
    }

    pub fn trigger_circle_encounter(
        &mut self,
        ids: [&str; 3],
        actors: &[SocialActorSnapshot],
        affinity: &AffinityStore,
        lang: &str,
    ) -> bool {
        let Some(ia) = Self::find_eligible_actor_idx(actors, ids[0], affinity, &[]) else {
            return false;
        };
        let Some(ib) = Self::find_eligible_actor_idx(actors, ids[1], affinity, &[ia]) else {
            return false;
        };
        let Some(ic) = Self::find_eligible_actor_idx(actors, ids[2], affinity, &[ia, ib]) else {
            return false;
        };
        let a = actors[ia].clone();
        let b = actors[ib].clone();
        let c = actors[ic].clone();
        self.pair_cooldowns.remove(&Self::pair_key(&a.actor_id, &b.actor_id));
        self.pair_cooldowns.remove(&Self::pair_key(&a.actor_id, &c.actor_id));
        self.pair_cooldowns.remove(&Self::pair_key(&b.actor_id, &c.actor_id));
        self.active = None;
        self.start_circle_encounter(&a, &b, &c, affinity, lang);
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        dt: f32,
        actors: &[SocialActorSnapshot],
        affinity: &AffinityStore,
        lang: &str,
        quiet_mode: bool,
        os_idle_secs: f32,
        living_idle: bool,
        social_frequency: &str,
    ) -> HashMap<String, ActorDirective> {
        let dt = dt.max(0.0);
        self.spontaneous_cooldown = (self.spontaneous_cooldown - dt).max(0.0);

        self.pair_cooldowns.retain(|_, rem| {
            *rem -= dt;
            *rem > 0.0
        });
        self.sit_until.retain(|_, rem| {
            *rem -= dt;
            *rem > 0.0
        });

        let mut out: HashMap<String, ActorDirective> = HashMap::new();

        // If no active encounter: check Drop-Near Matchmaking, then Spontaneous Same-Screen Circle / Lore / Near Pair
        if self.active.is_none() {
            if let Some((idx_a, idx_b)) = self.find_drop_near_pair(actors) {
                let a = &actors[idx_a];
                let b = &actors[idx_b];
                self.start_encounter(a, b, affinity, lang);
            } else if self.spontaneous_cooldown <= 0.0 {
                if let Some((cd_min, cd_max)) = Self::spontaneous_cadence_range(social_frequency) {
                    if let Some((ia, ib, ic)) = self.find_lore_circle_triplet(actors, affinity) {
                        let a = actors[ia].clone();
                        let b = actors[ib].clone();
                        let c = actors[ic].clone();
                        self.start_circle_encounter(&a, &b, &c, affinity, lang);
                    } else if let Some((ia, ib)) = self.find_same_screen_lore_pair(actors, affinity) {
                        let a = actors[ia].clone();
                        let b = actors[ib].clone();
                        self.recent_squad_pair = Some(Self::pair_key(&a.actor_id, &b.actor_id));
                        self.start_encounter(&a, &b, affinity, lang);
                    } else if let Some((idx_a, idx_b)) = self.find_spontaneous_pair(actors) {
                        let a = &actors[idx_a];
                        let b = &actors[idx_b];
                        self.start_encounter(a, b, affinity, lang);
                    } else {
                        // Retry shortly when pets aren't within range yet
                        self.spontaneous_cooldown = (cd_min * 0.25).clamp(4.0, 10.0);
                    }
                    let _ = cd_max;
                }
            }
        }

        // Advance active 2-pet or 3-pet encounter choreography
        let mut finished: Option<(Vec<String>, EncounterEnding)> = None;
        if let Some(enc) = self.active.as_mut() {
            let a_opt = actors.iter().find(|x| x.actor_id == enc.actor_a);
            let b_opt = actors.iter().find(|x| x.actor_id == enc.actor_b);
            let c_opt = enc
                .actor_c
                .as_ref()
                .and_then(|cid| actors.iter().find(|x| x.actor_id == *cid));
            let c_valid = enc.actor_c.is_none() || c_opt.is_some_and(Self::is_eligible);

            match (a_opt, b_opt, c_valid) {
                (Some(a), Some(b), true) if Self::is_eligible(a) && Self::is_eligible(b) => {
                    let a_is_left = enc.a_is_left;
                    let face_a = Some(!a_is_left);
                    let face_b = Some(a_is_left);
                    let face_c = Some(!enc.c_is_left_of_pair);

                    let mut dir_a = ActorDirective {
                        hold_roam: true,
                        facing_left: face_a,
                        ..Default::default()
                    };
                    let mut dir_b = ActorDirective {
                        hold_roam: true,
                        facing_left: face_b,
                        ..Default::default()
                    };
                    let mut dir_c_opt = c_opt.map(|_| ActorDirective {
                        hold_roam: true,
                        facing_left: face_c,
                        ..Default::default()
                    });

                    // Beat 1: Latched positioning / approach (prevents overlapping dialogue & jitter)
                    let still_moving = enc.sep_x_a.is_some() || enc.sep_x_b.is_some() || enc.sep_x_c.is_some();
                    if still_moving {
                        if enc.beat_stage < 1 {
                            enc.beat_stage = 1;
                            dir_a.spawn_particle = Some(enc.script.sig_a);
                            dir_b.spawn_particle = Some(enc.script.sig_b);
                            if let Some(dc) = dir_c_opt.as_mut() {
                                dc.spawn_particle = enc.script.sig_c;
                            }
                        }
                        enc.approach_elapsed += dt;
                        let force_settle = enc.approach_elapsed >= 3.2;

                        let step_sep =
                            |snap: &SocialActorSnapshot, sep: &mut Option<f32>, dir: &mut ActorDirective| {
                                if let Some(tx) = *sep {
                                    let rem = (snap.center_x - tx).abs();
                                    if rem <= 4.5 || force_settle {
                                        *sep = None;
                                        dir.roam_mode_hint = Some(RoamMode::Idle);
                                    } else {
                                        dir.target_x = Some(tx);
                                        dir.walk_speed_mul = if rem > 160.0 { 1.25 } else { 1.05 };
                                        dir.facing_left = None; // Face direction of travel while separating
                                    }
                                }
                            };
                        step_sep(a, &mut enc.sep_x_a, &mut dir_a);
                        step_sep(b, &mut enc.sep_x_b, &mut dir_b);
                        if let (Some(c), Some(dc)) = (c_opt, dir_c_opt.as_mut()) {
                            step_sep(c, &mut enc.sep_x_c, dc);
                        }
                    } else {
                        enc.elapsed += dt;
                        let t = enc.elapsed;
                        let has_c = c_opt.is_some() && enc.script.line_c.is_some();

                        if t < 2.5 {
                            // Beat 2: Actor A speaks
                            if enc.beat_stage < 2 {
                                enc.beat_stage = 2;
                                dir_a.spawn_particle = Some(enc.script.particle_a);
                            }
                            dir_a.clip_override = Some(enc.script.clip_a);
                            if !quiet_mode {
                                dir_a.bubble_text = Some(enc.script.line_a.clone());
                            }
                            dir_b.roam_mode_hint = Some(RoamMode::Idle);
                            if let Some(dc) = dir_c_opt.as_mut() {
                                dc.roam_mode_hint = Some(RoamMode::Idle);
                            }
                        } else if t < 2.65 {
                            // Clean 150ms silent gap
                        } else if t < 5.15 {
                            // Beat 3: Actor B responds
                            if enc.beat_stage < 3 {
                                enc.beat_stage = 3;
                                dir_b.spawn_particle = Some(enc.script.particle_b);
                            }
                            dir_b.clip_override = Some(enc.script.clip_b);
                            if !quiet_mode {
                                dir_b.bubble_text = Some(enc.script.line_b.clone());
                            }
                            dir_a.roam_mode_hint = Some(RoamMode::Idle);
                            if let Some(dc) = dir_c_opt.as_mut() {
                                dc.roam_mode_hint = Some(RoamMode::Idle);
                            }
                        } else if has_c && t < 5.30 {
                            // Clean 150ms gap before 3rd speaker
                        } else if has_c && t < 7.80 {
                            // Beat 3.5: Actor C chimes in (3-Pet Relationship Circle)
                            if enc.beat_stage < 4 {
                                enc.beat_stage = 4;
                                if let Some(dc) = dir_c_opt.as_mut() {
                                    dc.spawn_particle = enc.script.particle_c;
                                }
                            }
                            if let Some(dc) = dir_c_opt.as_mut() {
                                dc.clip_override = Some(enc.script.clip_c);
                                if !quiet_mode {
                                    dc.bubble_text = enc.script.line_c.clone();
                                }
                            }
                            dir_a.roam_mode_hint = Some(RoamMode::Idle);
                            dir_b.roam_mode_hint = Some(RoamMode::Idle);
                        } else {
                            let end_start = if has_c { 7.80 } else { 5.15 };
                            let end_until = end_start + 1.20;
                            if t < end_until {
                                let first_follow = enc.beat_stage < 5;
                                if first_follow {
                                    enc.beat_stage = 5;
                                }
                                match enc.script.ending {
                                    EncounterEnding::SitTogether => {
                                        dir_a.roam_mode_hint = Some(RoamMode::Sit);
                                        dir_b.roam_mode_hint = Some(RoamMode::Sit);
                                        dir_a.clip_override = Some("sit");
                                        dir_b.clip_override = Some("sit");
                                        if let Some(dc) = dir_c_opt.as_mut() {
                                            dc.roam_mode_hint = Some(RoamMode::Sit);
                                            dc.clip_override = Some("sit");
                                        }
                                    }
                                    EncounterEnding::TurnAndPart => {
                                        let out_left_a = a_is_left;
                                        let out_left_b = !a_is_left;
                                        dir_a.hold_roam = false;
                                        dir_b.hold_roam = false;
                                        dir_a.facing_left = Some(out_left_a);
                                        dir_b.facing_left = Some(out_left_b);
                                        dir_a.walk_speed_mul = 1.0;
                                        dir_b.walk_speed_mul = 1.0;
                                        dir_a.roam_mode_hint = Some(if out_left_a { RoamMode::WalkLeft } else { RoamMode::WalkRight });
                                        dir_b.roam_mode_hint = Some(if out_left_b { RoamMode::WalkLeft } else { RoamMode::WalkRight });
                                        let sign_a = if out_left_a { -1.0 } else { 1.0 };
                                        dir_a.target_x = Some(Self::clamp_cx(b.center_x + sign_a * 110.0, a));
                                        dir_b.target_x = Some(Self::clamp_cx(a.center_x - sign_a * 110.0, b));
                                        if let (Some(c), Some(dc)) = (c_opt, dir_c_opt.as_mut()) {
                                            let out_c = enc.c_is_left_of_pair;
                                            let sign_c = if out_c { -1.0 } else { 1.0 };
                                            dc.hold_roam = false;
                                            dc.facing_left = Some(out_c);
                                            dc.walk_speed_mul = 1.0;
                                            dc.roam_mode_hint = Some(if out_c { RoamMode::WalkLeft } else { RoamMode::WalkRight });
                                            dc.target_x = Some(Self::clamp_cx(c.center_x + sign_c * 85.0, c));
                                        }
                                    }
                                    EncounterEnding::FlinchRetreat => {
                                        let (retreat, dom, retreat_left) = if enc.script.flinch_a {
                                            (&mut dir_a, &mut dir_b, a_is_left)
                                        } else {
                                            (&mut dir_b, &mut dir_a, !a_is_left)
                                        };
                                        let (retreat_snap, dom_snap) = if enc.script.flinch_a { (a, b) } else { (b, a) };
                                        if first_follow {
                                            retreat.spawn_particle = Some(ParticleKind::SweatDrop);
                                        }
                                        retreat.hold_roam = false;
                                        retreat.facing_left = Some(retreat_left);
                                        retreat.walk_speed_mul = 1.3;
                                        retreat.roam_mode_hint = Some(if retreat_left { RoamMode::WalkLeft } else { RoamMode::WalkRight });
                                        let sign = if retreat_left { -1.0 } else { 1.0 };
                                        retreat.target_x = Some(Self::clamp_cx(dom_snap.center_x + sign * 160.0, retreat_snap));
                                        dom.hold_roam = true;
                                        dom.roam_mode_hint = Some(RoamMode::Idle);
                                        if let Some(dc) = dir_c_opt.as_mut() {
                                            dc.roam_mode_hint = Some(RoamMode::Idle);
                                        }
                                    }
                                    EncounterEnding::SilentNod => {
                                        dir_a.roam_mode_hint = Some(RoamMode::Idle);
                                        dir_b.roam_mode_hint = Some(RoamMode::Idle);
                                        if let Some(dc) = dir_c_opt.as_mut() {
                                            dc.roam_mode_hint = Some(RoamMode::Idle);
                                        }
                                    }
                                }
                            } else {
                                let mut ids = vec![enc.actor_a.clone(), enc.actor_b.clone()];
                                if let Some(cid) = &enc.actor_c {
                                    ids.push(cid.clone());
                                }
                                finished = Some((ids, enc.script.ending));
                            }
                        }
                    }

                    if finished.is_none() {
                        out.insert(a.actor_id.clone(), dir_a);
                        out.insert(b.actor_id.clone(), dir_b);
                        if let (Some(c), Some(dc)) = (c_opt, dir_c_opt) {
                            out.insert(c.actor_id.clone(), dc);
                        }
                    }
                }
                _ => {
                    // Interrupted by grab, airborne, busy, or despawn
                    self.active = None;
                }
            }
        }

        if let Some((ids, ending)) = finished {
            self.active = None;
            for i in 0..ids.len() {
                for j in (i + 1)..ids.len() {
                    self.pair_cooldowns
                        .insert(Self::pair_key(&ids[i], &ids[j]), 12.0);
                }
            }
            if let Some((cd_min, cd_max)) = Self::spontaneous_cadence_range(social_frequency) {
                self.spontaneous_cooldown = cd_min + self.next_rand_f32() * (cd_max - cd_min);
            } else {
                self.spontaneous_cooldown = 36.0;
            }
            if ending == EncounterEnding::SitTogether {
                for id in ids {
                    self.sit_until.insert(id, 12.0);
                }
            }
        }

        // Apply lingering SitTogether, Idle Campfire Sync, and Tier 1 Soft Spacing for non-encounter actors
        let spacing_targets = Self::compute_idle_spacing_targets(actors);
        let campfire_active = self.active.is_none() && os_idle_secs > 360.0 && living_idle;

        for (i, a) in actors.iter().enumerate() {
            if out.contains_key(&a.actor_id) {
                continue;
            }
            if !Self::is_eligible(a) {
                self.sit_until.remove(&a.actor_id);
                continue;
            }

            if self.sit_until.contains_key(&a.actor_id) {
                out.insert(
                    a.actor_id.clone(),
                    ActorDirective {
                        hold_roam: true,
                        clip_override: Some("sit"),
                        roam_mode_hint: Some(RoamMode::Sit),
                        ..Default::default()
                    },
                );
                continue;
            }

            if campfire_active {
                let has_neighbor = actors.iter().enumerate().any(|(j, b)| {
                    j != i
                        && Self::is_eligible(b)
                        && (a.foot_y - b.foot_y).abs() < 32.0
                        && (a.center_x - b.center_x).abs() < 180.0
                });
                if has_neighbor {
                    out.insert(
                        a.actor_id.clone(),
                        ActorDirective {
                            hold_roam: false,
                            roam_mode_hint: Some(RoamMode::Sit),
                            ..Default::default()
                        },
                    );
                    continue;
                }
            }

            if let Some(&target_x) = spacing_targets.get(&a.actor_id) {
                let go_left = target_x < a.center_x;
                out.insert(
                    a.actor_id.clone(),
                    ActorDirective {
                        hold_roam: false,
                        target_x: Some(target_x),
                        walk_speed_mul: 1.0,
                        facing_left: Some(go_left),
                        roam_mode_hint: Some(if go_left {
                            RoamMode::WalkLeft
                        } else {
                            RoamMode::WalkRight
                        }),
                        ..Default::default()
                    },
                );
            }
        }

        out
    }

    fn find_drop_near_pair(&self, actors: &[SocialActorSnapshot]) -> Option<(usize, usize)> {
        let mut best: Option<(usize, usize, f32)> = None;
        for (i, a) in actors.iter().enumerate() {
            if !a.just_landed || !Self::is_eligible(a) {
                continue;
            }
            for (j, b) in actors.iter().enumerate() {
                if i == j || !Self::is_eligible(b) {
                    continue;
                }
                let dx = (a.center_x - b.center_x).abs();
                let dy = (a.foot_y - b.foot_y).abs();
                if dx <= 95.0 && dy <= 48.0 {
                    let key = Self::pair_key(&a.actor_id, &b.actor_id);
                    if self.pair_cooldowns.contains_key(&key) {
                        continue;
                    }
                    if best.is_none_or(|(_, _, d)| dx < d) {
                        best = Some((i, j, dx));
                    }
                }
            }
        }
        best.map(|(i, j, _)| (i, j))
    }

    fn same_floor_monitor(a: &SocialActorSnapshot, b: &SocialActorSnapshot) -> bool {
        a.work_left == b.work_left
            && a.work_right == b.work_right
            && (a.foot_y - b.foot_y).abs() <= 64.0
    }

    fn find_lore_circle_triplet(
        &self,
        actors: &[SocialActorSnapshot],
        affinity: &AffinityStore,
    ) -> Option<(usize, usize, usize)> {
        if actors.len() < 3 {
            return None;
        }
        let mut best: Option<(usize, usize, usize, usize)> = None;
        for i in 0..actors.len() {
            if !Self::is_eligible(&actors[i]) {
                continue;
            }
            for j in (i + 1)..actors.len() {
                if !Self::is_eligible(&actors[j])
                    || !Self::same_floor_monitor(&actors[i], &actors[j])
                {
                    continue;
                }
                let ij = affinity.find_pair(&actors[i].pet_id, &actors[j].pet_id).is_some();
                let key_ij = Self::pair_key(&actors[i].actor_id, &actors[j].actor_id);
                if self.pair_cooldowns.contains_key(&key_ij) {
                    continue;
                }
                for k in (j + 1)..actors.len() {
                    if !Self::is_eligible(&actors[k])
                        || !Self::same_floor_monitor(&actors[i], &actors[k])
                    {
                        continue;
                    }
                    let key_ik = Self::pair_key(&actors[i].actor_id, &actors[k].actor_id);
                    let key_jk = Self::pair_key(&actors[j].actor_id, &actors[k].actor_id);
                    if self.pair_cooldowns.contains_key(&key_ik)
                        || self.pair_cooldowns.contains_key(&key_jk)
                    {
                        continue;
                    }
                    let ik = affinity.find_pair(&actors[i].pet_id, &actors[k].pet_id).is_some();
                    let jk = affinity.find_pair(&actors[j].pet_id, &actors[k].pet_id).is_some();
                    let bond_count = usize::from(ij) + usize::from(ik) + usize::from(jk);
                    if bond_count < 2 {
                        continue;
                    }
                    let (a_idx, b_idx, c_idx) = if ij {
                        (i, j, k)
                    } else if ik {
                        (i, k, j)
                    } else {
                        (j, k, i)
                    };
                    if best.is_none_or(|(_, _, _, bc)| bond_count > bc) {
                        best = Some((a_idx, b_idx, c_idx, bond_count));
                    }
                }
            }
        }
        best.map(|(a, b, c, _)| (a, b, c))
    }

    fn find_same_screen_lore_pair(
        &self,
        actors: &[SocialActorSnapshot],
        affinity: &AffinityStore,
    ) -> Option<(usize, usize)> {
        let mut cands: Vec<(usize, usize, f32)> = Vec::new();
        for i in 0..actors.len() {
            let a = &actors[i];
            if !Self::is_eligible(a) {
                continue;
            }
            for (j, b) in actors.iter().enumerate().skip(i + 1) {
                if !Self::is_eligible(b) || !Self::same_floor_monitor(a, b) {
                    continue;
                }
                if affinity.find_pair(&a.pet_id, &b.pet_id).is_none() {
                    continue;
                }
                let key = Self::pair_key(&a.actor_id, &b.actor_id);
                if self.pair_cooldowns.contains_key(&key) {
                    continue;
                }
                cands.push((i, j, (a.center_x - b.center_x).abs()));
            }
        }
        if cands.is_empty() {
            return None;
        }
        cands.sort_by(|x, y| x.2.total_cmp(&y.2));
        if cands.len() > 1 {
            if let Some(&(i, j, _)) = cands.iter().find(|&&(i, j, _)| {
                self.recent_squad_pair.as_ref()
                    != Some(&Self::pair_key(&actors[i].actor_id, &actors[j].actor_id))
            }) {
                return Some((i, j));
            }
        }
        Some((cands[0].0, cands[0].1))
    }

    fn find_spontaneous_pair(&self, actors: &[SocialActorSnapshot]) -> Option<(usize, usize)> {
        let mut best: Option<(usize, usize, f32)> = None;
        for i in 0..actors.len() {
            let a = &actors[i];
            if !Self::is_eligible(a) {
                continue;
            }
            for (j, b) in actors.iter().enumerate().skip(i + 1) {
                if !Self::is_eligible(b) {
                    continue;
                }
                let dx = (a.center_x - b.center_x).abs();
                let dy = (a.foot_y - b.foot_y).abs();
                if dx < 140.0 && dy < 40.0 {
                    let key = Self::pair_key(&a.actor_id, &b.actor_id);
                    if self.pair_cooldowns.contains_key(&key) {
                        continue;
                    }
                    if best.is_none_or(|(_, _, d)| dx < d) {
                        best = Some((i, j, dx));
                    }
                }
            }
        }
        best.map(|(i, j, _)| (i, j))
    }
}

fn pick_variant_idx(seed: u64, count: usize, avoid_idx: Option<usize>) -> usize {
    if count <= 1 {
        return 0;
    }
    let mut idx = (seed as usize) % count;
    if avoid_idx == Some(idx) {
        idx = (idx + 1) % count;
    }
    idx
}

fn resolve_chemistry(
    a: &SocialActorSnapshot,
    b: &SocialActorSnapshot,
    affinity: &AffinityStore,
    lang: &str,
    seed: u64,
    avoid_idx: Option<usize>,
) -> (EncounterScript, usize) {
    let norm_lang = I18nStore::normalize_lang(lang);

    // Priority 1: Lore Affinity Pairs
    if let Some((pair, idx)) =
        affinity.pick_pair_script_avoiding(&a.pet_id, &b.pet_id, norm_lang, seed, avoid_idx)
    {
        let flinch_a = matches!(a.persona.archetype, PersonaArchetype::ShyReserved);
        return (
            EncounterScript {
                line_a: pair.line_a,
                line_b: pair.line_b,
                line_c: None,
                clip_a: "idle",
                clip_b: "idle",
                clip_c: "idle",
                sig_a: pair.particle_a,
                sig_b: pair.particle_b,
                sig_c: None,
                particle_a: pair.particle_a,
                particle_b: pair.particle_b,
                particle_c: None,
                ending: pair.ending,
                flinch_a,
            },
            idx,
        );
    }

    // Priority 2: Asymmetric Role Clash (Operator x Boss & Human x Mechanical)
    let a_boss = SocialDirector::is_boss(a);
    let b_boss = SocialDirector::is_boss(b);
    if a_boss != b_boss {
        return resolve_boss_clash(a, b, a_boss, norm_lang, seed, avoid_idx);
    }

    let a_mech = SocialDirector::is_mech(a);
    let b_mech = SocialDirector::is_mech(b);
    if a_mech != b_mech {
        return resolve_mech_encounter(a, b, a_mech, norm_lang, seed, avoid_idx);
    }

    // Priority 3: 9x9 PersonaArchetype Matrix
    resolve_archetype_matrix(a.persona.archetype, b.persona.archetype, norm_lang, seed, avoid_idx)
}

fn resolve_boss_clash(
    a: &SocialActorSnapshot,
    b: &SocialActorSnapshot,
    a_is_boss: bool,
    lang: &str,
    seed: u64,
    avoid_idx: Option<usize>,
) -> (EncounterScript, usize) {
    let op = if a_is_boss { b } else { a };
    let op_arch = op.persona.archetype;

    let (pool, ending, is_shy): (&[(&str, &str)], EncounterEnding, bool) = match (op_arch, lang) {
        (PersonaArchetype::ShyReserved, "en") => (
            &[
                ("Out of the way.", "S-sorry! Moving right now...!"),
                ("You're blocking the line of sight.", "Ah, pardon me! I'll step aside!"),
                ("Hold your nerve, or step back.", "Y-yes! Stepping back...!"),
            ],
            EncounterEnding::FlinchRetreat,
            true,
        ),
        (PersonaArchetype::ShyReserved, "zh") => (
            &[
                ("让开。", "对、对不起！我马上让开……！"),
                ("你挡住视线了。", "啊，抱歉！我这就退到一边！"),
                ("站不稳就退下。", "是、是……我马上走！"),
            ],
            EncounterEnding::FlinchRetreat,
            true,
        ),
        (PersonaArchetype::ShyReserved, _) => (
            &[
                ("Tránh đường.", "X-xin lỗi! Tôi tránh ngay đây...!"),
                ("Ngươi chắn tầm nhìn rồi.", "A, xin lỗi! Tôi lùi sang bên ngay!"),
                ("Không giữ nổi bình tĩnh thì lùi lại.", "V-vâng! Tôi lùi ngay ạ...!"),
            ],
            EncounterEnding::FlinchRetreat,
            true,
        ),

        (PersonaArchetype::FieryHotheaded | PersonaArchetype::CoolStoic | PersonaArchetype::VeteranMature, "en") => (
            &[
                ("Sheathe that weapon. Not here.", "Keep your distance and we're fine."),
                ("Hmph. Still carrying Rhodes Island steel?", "You're one to talk. Watch your step."),
                ("Don't block the corridor.", "Speak for yourself. Move along."),
                ("A truce doesn't make us allies.", "Good. Easier that way."),
            ],
            EncounterEnding::TurnAndPart,
            false,
        ),
        (PersonaArchetype::FieryHotheaded | PersonaArchetype::CoolStoic | PersonaArchetype::VeteranMature, "zh") => (
            &[
                ("收起武器，这里不交手。", "只要你别惹事，大家相安无事。"),
                ("哼，还带着罗德岛的铁器？", "彼此彼此，管好你自己就行。"),
                ("别挡着路。", "这话留给你自己吧，走开。"),
                ("停战不代表我们是同伴。", "正合我意，省事。"),
            ],
            EncounterEnding::TurnAndPart,
            false,
        ),
        (PersonaArchetype::FieryHotheaded | PersonaArchetype::CoolStoic | PersonaArchetype::VeteranMature, _) => (
            &[
                ("Thu vũ khí lại. Ở đây không giao chiến.", "Giữ đúng khoảng cách là được."),
                ("Hừ, vẫn kè kè vũ khí Rhodes Island à?", "Ngươi cũng vậy thôi. Coi chừng bước đi đấy."),
                ("Đừng chắn lối.", "Tự lo phần ngươi đi. Tránh ra."),
                ("Đình chiến không có nghĩa là đồng đội.", "Tốt. Đỡ phiền."),
            ],
            EncounterEnding::TurnAndPart,
            false,
        ),

        (PersonaArchetype::ScholarTactician, "en") => (
            &[
                ("Stop staring like you're reading a dossier.", "Merely checking Originium output. Carry on."),
                ("Taking notes again, Rhodes tactician?", "Habit. Unusual Arts signatures are hard to ignore."),
                ("Keep your theories to yourself.", "Fair. Today's record stays blank."),
            ],
            EncounterEnding::SilentNod,
            false,
        ),
        (PersonaArchetype::ScholarTactician, "zh") => (
            &[
                ("别用看档案的眼神盯着我。", "只是确认一下源石出力罢了，请便。"),
                ("又在记笔记了，罗德岛的战术官？", "职业习惯，罕见的源石技艺确实值得记录。"),
                ("少拿我做推演。", "明白，今天的记录就留白吧。"),
            ],
            EncounterEnding::SilentNod,
            false,
        ),
        (PersonaArchetype::ScholarTactician, _) => (
            &[
                ("Đừng nhìn ta như đang đọc hồ sơ thế.", "Chỉ đo qua chỉ số Originium thôi. Cứ tự nhiên."),
                ("Lại ghi chép nữa à, quân sư Rhodes?", "Thói quen thôi. Chỉ số Arts cỡ này hiếm gặp lắm."),
                ("Giữ mấy giả thuyết đó cho riêng mình đi.", "Được. Hôm nay không ghi gì cả."),
            ],
            EncounterEnding::SilentNod,
            false,
        ),

        (_, "en") => (
            &[
                ("Keep your distance, Rhodes operator.", "Relax, I'm off duty right now."),
                ("Aren't you straying too close?", "Doctor said no fighting in the base zone."),
                ("Hmph. Quiet sector today.", "Beats getting caught in a sandstorm."),
                ("Move along unless you want trouble.", "Heading back to the dorms anyway—see ya."),
            ],
            EncounterEnding::FlinchRetreat,
            false,
        ),
        (_, "zh") => (
            &[
                ("离远点，罗德岛干员。", "放轻松，我现在可没在执勤。"),
                ("靠得太近了吧？", "博士规定基地内禁止动武嘛。"),
                ("哼，今天这片区倒是安静。", "总比在风沙里赶路强多啦。"),
                ("不想惹麻烦就走开。", "正好回宿舍休息，拜拜。"),
            ],
            EncounterEnding::FlinchRetreat,
            false,
        ),
        (_, _) => (
            &[
                ("Giữ khoảng cách đi, đặc vụ Rhodes.", "Bình tĩnh nào, tôi đang hết ca trực rồi."),
                ("Đứng gần hơi quá rồi đấy.", "Doctor cấm đánh nhau trong khu sinh hoạt mà."),
                ("Hừ. Hôm nay khu này yên tĩnh phết.", "Đỡ hơn chui đầu vào bão cát nhiều."),
                ("Không muốn phiền phức thì tránh ra.", "Tôi cũng đang về ký túc xá đây, chào nhé."),
            ],
            EncounterEnding::FlinchRetreat,
            false,
        ),
    };

    let idx = pick_variant_idx(seed, pool.len(), avoid_idx);
    let (boss_line, op_line) = pool[idx];
    let final_ending = if is_shy {
        EncounterEnding::FlinchRetreat
    } else if matches!(op_arch, PersonaArchetype::GentleWarm | PersonaArchetype::CheerfulEnergetic)
        && idx >= 2
    {
        EncounterEnding::SilentNod
    } else {
        ending
    };

    let script = if a_is_boss {
        EncounterScript {
            line_a: boss_line.into(),
            line_b: op_line.into(),
            line_c: None,
            clip_a: "idle",
            clip_b: "idle",
            clip_c: "idle",
            sig_a: ParticleKind::DarkSigil,
            sig_b: ParticleKind::Exclaim,
            sig_c: None,
            particle_a: ParticleKind::DarkSigil,
            particle_b: if is_shy { ParticleKind::SweatDrop } else { ParticleKind::AngerMark },
            particle_c: None,
            ending: final_ending,
            flinch_a: false,
        }
    } else {
        EncounterScript {
            line_a: op_line.into(),
            line_b: boss_line.into(),
            line_c: None,
            clip_a: "idle",
            clip_b: "idle",
            clip_c: "idle",
            sig_a: ParticleKind::Exclaim,
            sig_b: ParticleKind::DarkSigil,
            sig_c: None,
            particle_a: if is_shy { ParticleKind::SweatDrop } else { ParticleKind::AngerMark },
            particle_b: ParticleKind::DarkSigil,
            particle_c: None,
            ending: final_ending,
            flinch_a: is_shy || final_ending == EncounterEnding::FlinchRetreat,
        }
    };
    (script, idx)
}

fn resolve_mech_encounter(
    a: &SocialActorSnapshot,
    b: &SocialActorSnapshot,
    a_is_mech: bool,
    lang: &str,
    seed: u64,
    avoid_idx: Option<usize>,
) -> (EncounterScript, usize) {
    let human = if a_is_mech { b } else { a };
    let human_arch = human.persona.archetype;
    let is_scholar = human_arch == PersonaArchetype::ScholarTactician;
    let is_warm = matches!(
        human_arch,
        PersonaArchetype::GentleWarm | PersonaArchetype::CheerfulEnergetic
    );

    let (pool, ending): (&[(&str, &str)], EncounterEnding) = match (is_scholar, is_warm, lang) {
        (true, _, "en") => (
            &[
                ("Diagnostics nominal! Ready for routine maintenance check.", "Good. Hold still while I inspect your thermal sensors."),
                ("Battery efficiency at 97.4%! Awaiting Calibration.", "Impressive. Let me log that voltage curve real quick."),
                ("Core fan RPM stable. Dust accumulation: minimal.", "Closure will be thrilled—your armor seals held up cleanly."),
            ],
            EncounterEnding::SilentNod,
        ),
        (true, _, "zh") => (
            &[
                ("自检正常！随时准备接受例行维护检查。", "很好，别动，我检查一下你的热感模块。"),
                ("电量效率 97.4%！等待校准指令！", "不错，我顺手把这段电压曲线记录下来。"),
                ("核心散热转速稳定，灰尘附着极少。", "看来可露希尔的防尘涂装发挥作用了。"),
            ],
            EncounterEnding::SilentNod,
        ),
        (true, _, _) => (
            &[
                ("Thông số ổn định! Sẵn sàng kiểm tra bảo trì định kỳ.", "Tốt lắm, đứng yên để tôi kiểm tra cảm biến nhiệt."),
                ("Hiệu suất pin đạt 97.4%! Đang chờ hiệu chuẩn!", "Ấn tượng đấy, để tôi ghi nhanh đường cong điện áp lại."),
                ("Quạt tản nhiệt chạy êm, lượng bụi bám ở mức tối thiểu.", "Closure chắc vui lắm — lớp phớt chống bụi giữ rất tốt."),
            ],
            EncounterEnding::SilentNod,
        ),
        (false, true, "en") => (
            &[
                ("BEEP! Friendly unit detected—boosting cheer subroutine!", "Haha, look how shiny your chassis is today!"),
                ("Sensors detect high morale! Shall I play victory chimes?", "Go right ahead! Having you around makes the shift fly by!"),
                ("Rolling smoothly! Zero obstacles on this desktop!", "Careful near the window edge—let's take a breather here!"),
            ],
            EncounterEnding::SitTogether,
        ),
        (false, true, "zh") => (
            &[
                ("嘀！检测到友好单位——启动鼓舞子程序！", "哈哈，今天你的外壳擦得真亮呀！"),
                ("传感器显示士气高涨！要播放胜利提示音吗？", "好呀！有你在旁边执勤，气氛都热闹多啦！"),
                ("履带运转顺滑！桌面路径一切畅通！", "小心别滑出窗口边缘，先在这儿歇口气吧！"),
            ],
            EncounterEnding::SitTogether,
        ),
        (false, true, _) => (
            &[
                ("BÍP! Phát hiện đồng đội thân thiện — bật chế độ cổ vũ!", "Haha, hôm nay lớp vỏ của cậu sáng bóng ghê luôn đó!"),
                ("Cảm biến báo tinh thần đang cao! Phát nhạc chiến thắng nhé?", "Triển luôn đi! Có cậu chạy quanh đây thấy vui hẳn!"),
                ("Bánh xích vận hành trơn tru! Đường băng thông thoáng!", "Cẩn thận mép cửa sổ đấy, nghỉ chân chút với mình nào!"),
            ],
            EncounterEnding::SitTogether,
        ),
        (_, _, "en") => (
            &[
                ("BEEP! Thermal output rising—full speed ahead!", "Whoa, easy with those sparks right next to me!"),
                ("Target: clear desktop sector! Out of the lane!", "Hey! Watch where you're steering those treads!"),
                ("Patrol log updated. No slacking permitted!", "Got it, got it—just don't ram my boots again!"),
            ],
            EncounterEnding::TurnAndPart,
        ),
        (_, _, "zh") => (
            &[
                ("嘀！核心出力上升——全速前进！", "喂，别在我旁边乱冒火花啊！"),
                ("目标：清理桌面扇区！前方请让道！", "喂！看着点你的履带往哪儿压呢！"),
                ("巡逻日志已更新，禁止偷懒！", "知道了知道了——别再撞我脚背就行！"),
            ],
            EncounterEnding::TurnAndPart,
        ),
        (_, _, _) => (
            &[
                ("BÍP! Công suất nhiệt tăng cao — tiến lên hết tốc lực!", "Khoan đã, đừng phóng tia lửa sát bên tôi chứ!"),
                ("Mục tiêu: dọn trống hành lang desktop! Xin nhường đường!", "Này! Ngó chừng bánh xích cậu cán vào chân tôi bây giờ!"),
                ("Đã cập nhật nhật ký tuần tra. Nghiêm cấm lơ là!", "Biết rồi, biết rồi — miễn đừng húc vào gót giày tôi nữa!"),
            ],
            EncounterEnding::TurnAndPart,
        ),
    };

    let idx = pick_variant_idx(seed, pool.len(), avoid_idx);
    let (mech_line, human_line) = pool[idx];

    let script = if a_is_mech {
        EncounterScript {
            line_a: mech_line.into(),
            line_b: human_line.into(),
            line_c: None,
            clip_a: "idle",
            clip_b: "idle",
            clip_c: "idle",
            sig_a: ParticleKind::TechPulse,
            sig_b: ParticleKind::Exclaim,
            sig_c: None,
            particle_a: ParticleKind::TechPulse,
            particle_b: if is_scholar || is_warm {
                ParticleKind::Sparkle
            } else {
                ParticleKind::SweatDrop
            },
            particle_c: None,
            ending,
            flinch_a: false,
        }
    } else {
        EncounterScript {
            line_a: human_line.into(),
            line_b: mech_line.into(),
            line_c: None,
            clip_a: "idle",
            clip_b: "idle",
            clip_c: "idle",
            sig_a: ParticleKind::Exclaim,
            sig_b: ParticleKind::TechPulse,
            sig_c: None,
            particle_a: if is_scholar || is_warm {
                ParticleKind::Sparkle
            } else {
                ParticleKind::SweatDrop
            },
            particle_b: ParticleKind::TechPulse,
            particle_c: None,
            ending,
            flinch_a: false,
        }
    };
    (script, idx)
}

fn resolve_archetype_matrix(
    a: PersonaArchetype,
    b: PersonaArchetype,
    lang: &str,
    seed: u64,
    avoid_idx: Option<usize>,
) -> (EncounterScript, usize) {
    use PersonaArchetype::*;

    let (ending, flinch_a) = match (a, b) {
        (GentleWarm, GentleWarm | CheerfulEnergetic | VeteranMature | ShyReserved | ScholarTactician)
        | (CheerfulEnergetic | VeteranMature | ShyReserved | ScholarTactician, GentleWarm)
        | (CheerfulEnergetic, CheerfulEnergetic)
        | (ShyReserved, ShyReserved) => (EncounterEnding::SitTogether, false),

        (FieryHotheaded, FieryHotheaded | CoolStoic | CheerfulEnergetic)
        | (CheerfulEnergetic | CoolStoic, FieryHotheaded) => (EncounterEnding::TurnAndPart, false),

        (ShyReserved, FieryHotheaded | BossImposing) => (EncounterEnding::FlinchRetreat, true),
        (FieryHotheaded | BossImposing, ShyReserved) => (EncounterEnding::FlinchRetreat, false),

        _ => (EncounterEnding::SilentNod, false),
    };

    let (sig_a, pa) = matrix_particles(a, b);
    let (sig_b, pb) = matrix_particles(b, a);
    let (line_a, line_b, picked_idx) = matrix_dialogue(a, b, lang, seed, avoid_idx);

    (
        EncounterScript {
            line_a,
            line_b,
            line_c: None,
            clip_a: "idle",
            clip_b: "idle",
            clip_c: "idle",
            sig_a,
            sig_b,
            sig_c: None,
            particle_a: pa,
            particle_b: pb,
            particle_c: None,
            ending,
            flinch_a,
        },
        picked_idx,
    )
}

fn matrix_particles(self_arch: PersonaArchetype, other: PersonaArchetype) -> (ParticleKind, ParticleKind) {
    use PersonaArchetype::*;
    match (self_arch, other) {
        (GentleWarm, _) => (ParticleKind::Sparkle, ParticleKind::Heart),
        (CheerfulEnergetic, _) => (ParticleKind::MusicNote, ParticleKind::Sparkle),
        (FieryHotheaded, CheerfulEnergetic | FieryHotheaded | CoolStoic) => {
            (ParticleKind::AngerMark, ParticleKind::AngerMark)
        }
        (FieryHotheaded, _) => (ParticleKind::Exclaim, ParticleKind::AngerMark),
        (ShyReserved, FieryHotheaded | BossImposing) => (ParticleKind::Exclaim, ParticleKind::SweatDrop),
        (ShyReserved, _) => (ParticleKind::Ellipsis, ParticleKind::SweatDrop),
        (ScholarTactician, _) => (ParticleKind::Exclaim, ParticleKind::Sparkle),
        (BossImposing, _) => (ParticleKind::DarkSigil, ParticleKind::DarkSigil),
        (MechanicalUnit, _) => (ParticleKind::TechPulse, ParticleKind::TechPulse),
        (CoolStoic | VeteranMature, _) => (ParticleKind::Ellipsis, ParticleKind::Ellipsis),
    }
}

fn matrix_dialogue(
    a: PersonaArchetype,
    b: PersonaArchetype,
    lang: &str,
    seed: u64,
    avoid_idx: Option<usize>,
) -> (String, String, usize) {
    use PersonaArchetype::*;
    let pair_pool: Option<&[(&str, &str)]> = match (a, b, lang) {
        (FieryHotheaded, FieryHotheaded, "en") => Some(&[
            ("Out of my way! You're blocking the lane!", "Watch where you're walking yourself!"),
            ("Bet I finish patrol faster than you!", "Dream on. Let's race!"),
            ("Tch, move it already.", "You move first!"),
        ]),
        (FieryHotheaded, FieryHotheaded, "zh") => Some(&[
            ("让开，你挡道了！", "明明是你自己不看路！"),
            ("我肯定比你先巡完这圈！", "做梦，有本事比比看！"),
            ("切，快点让开。", "要让也是你先让！"),
        ]),
        (FieryHotheaded, FieryHotheaded, _) => Some(&[
            ("Tránh ra coi, cậu chắn hết lối rồi!", "Cậu tự đi không nhìn đường thì có!"),
            ("Cá là tôi tuần tra xong trước cậu!", "Đừng mơ. Đua thử xem!"),
            ("Chậc, nhường đường coi.", "Cậu tránh trước đi!"),
        ]),

        (CheerfulEnergetic, FieryHotheaded, "en") => Some(&[
            ("Hey! Wanna race to the other edge?", "Too noisy! Keep your voice down!"),
            ("Break time! Grab a snack from the canteen?", "Only if you quit shouting in my ear."),
            ("Yo, why the scowl? Shift's almost over!", "Tch... quit grinning right at me."),
        ]),
        (CheerfulEnergetic, FieryHotheaded, "zh") => Some(&[
            ("嘿，要不要赛跑到屏幕那头？", "吵死了！小声点！"),
            ("休息时间到！去食堂买点零食不？", "别在我耳边大喊大叫我就去。"),
            ("干嘛板着脸呀，快换班了！", "切……少冲我傻笑。"),
        ]),
        (CheerfulEnergetic, FieryHotheaded, _) => Some(&[
            ("Này! Chạy đua sang mép bên kia không?", "Ồn quá đấy! Nói nhỏ thôi!"),
            ("Đến giờ nghỉ rồi, xuống căng-tin ăn vặt không?", "Miễn cậu đừng hét sát tai tôi nữa."),
            ("Ơ kìa, sao mặt nhăn thế? Sắp hết ca rồi!", "Chậc... đừng có cười ngay trước mặt tôi."),
        ]),

        (ShyReserved, FieryHotheaded, "en") => Some(&[
            ("Eek—! I-I'll step aside right away!", "Uh... Didn't mean to scare you."),
            ("S-sorry! Did I bump into you?", "No, you're fine. Keep walking."),
            ("P-please go ahead first...!", "Stop shrinking back—I'm not mad."),
        ]),
        (ShyReserved, FieryHotheaded, "zh") => Some(&[
            ("呀——！我、我马上让开！", "呃……我也没打算吓你。"),
            ("抱、抱歉！我撞到你了吗？", "没有，没事，走你的吧。"),
            ("请、请您先走……！", "别老往后缩，我又没生气。"),
        ]),
        (ShyReserved, FieryHotheaded, _) => Some(&[
            ("Á—! T-tôi tránh đường ngay đây!", "Ơ... Tôi đâu có định dọa cậu."),
            ("X-xin lỗi! Tôi có đụng trúng cậu không?", "Không sao. Đi tiếp đi."),
            ("X-xin mời đi trước ạ...!", "Đừng co rúm lại nữa — tôi có cáu đâu."),
        ]),

        (GentleWarm, CoolStoic, "en") => Some(&[
            ("Long shift today. Care for some hot tea?", "I'm fine. ...Actually, one cup works."),
            ("Don't skip break time again.", "Noted. Just finishing this patrol."),
            ("Need a bandage or spare supplies?", "No injuries. Thanks for checking."),
        ]),
        (GentleWarm, CoolStoic, "zh") => Some(&[
            ("今天值班辛苦了，来杯热茶吗？", "没事……不过一杯倒也行。"),
            ("别又跳过休息时间了。", "明白，巡完这趟就歇。"),
            ("需要绷带或备用补给吗？", "没有受伤，谢了。"),
        ]),
        (GentleWarm, CoolStoic, _) => Some(&[
            ("Hôm nay trực hơi lâu rồi, uống tách trà nóng không?", "Không sao... Mà thôi, một tách cũng được."),
            ("Đừng có bỏ bữa nghỉ giữa ca nữa đấy.", "Rõ. Hết vòng này tôi nghỉ."),
            ("Có cần băng gạc hay tiếp tế thêm không?", "Không bị thương. Cảm ơn đã hỏi."),
        ]),

        (CheerfulEnergetic, CoolStoic, "en") => Some(&[
            ("Bet I can make you laugh before noon!", "Save your breath. Focus on the route."),
            ("Want an Originium-free candy?", "...Fine. Leave it on the desk."),
            ("Whoa, so serious! Take five already!", "I'll rest when the shift ends."),
        ]),
        (CheerfulEnergetic, CoolStoic, "zh") => Some(&[
            ("打赌中午前我能把你逗笑！", "省省力气，专心看路。"),
            ("要不要尝一颗无源石糖果？", "……放这儿吧，谢了。"),
            ("哇，别这么严肃嘛，歇五分钟！", "值完这班再说。"),
        ]),
        (CheerfulEnergetic, CoolStoic, _) => Some(&[
            ("Cá là trước trưa mình chọc cậu cười được!", "Đỡ tốn hơi đi. Lo đường tuần tra kìa."),
            ("Ăn kẹo không? Mới mua ở căng-tin đó!", "...Được rồi. Để đấy đi."),
            ("Ui, nghiêm túc quá vậy! Nghỉ năm phút đi!", "Hết ca tôi tự nghỉ."),
        ]),

        (VeteranMature, CheerfulEnergetic, "en") => Some(&[
            ("Slow down, rookie. Save stamina for later.", "Aye-aye, senior! Watch my pace!"),
            ("Good energy—just don't trip over a taskbar.", "Haha, my footing's rock solid!"),
            ("Break bell's about to ring. Grab a seat.", "Sweet! Got any old field stories?"),
        ]),
        (VeteranMature, CheerfulEnergetic, "zh") => Some(&[
            ("慢点跑，新人，留着体力后面用。", "遵命前辈！看我步子稳得很！"),
            ("精神不错，别被任务栏绊倒就行。", "哈哈，我脚下功夫稳着呢！"),
            ("快到休息时间了，坐下喘口气。", "太好啦！前辈讲讲以前的事呗？"),
        ]),
        (VeteranMature, CheerfulEnergetic, _) => Some(&[
            ("Chậm lại chút, lính mới. Để dành sức cho hiệp sau.", "Rõ thưa tiền bối! Nhịp của em chuẩn lắm!"),
            ("Năng lượng tốt đấy, đừng vấp taskbar là được.", "Haha, chân em vững cực kỳ luôn!"),
            ("Sắp tới giờ nghỉ rồi, ngồi xuống thở chút đi.", "Tuyệt! Tiền bối kể chuyện chiến trường cũ đi!"),
        ]),

        (BossImposing, BossImposing, "en") => Some(&[
            ("Two commanders on one sector. Stay on your side.", "Hmph. Mind your own territory."),
            ("Still haven't lost that edge, I see.", "Neither have you. Keep walking."),
            ("No point clashing here.", "Agreed. Don't cross the line."),
        ]),
        (BossImposing, BossImposing, "zh") => Some(&[
            ("同一片区容不下两位统御者，守好你自己那半边。", "哼，管好你自己的领地吧。"),
            ("你的锋芒倒是一点没减。", "彼此彼此，继续走你的路。"),
            ("在这里交手毫无意义。", "赞同，别越界就行。"),
        ]),
        (BossImposing, BossImposing, _) => Some(&[
            ("Hai kẻ đứng đầu chung một khu vực. Giữ đúng phần sân của ngươi.", "Hừ. Lo phần đất của ngươi trước đi."),
            ("Khí thế của ngươi vẫn chưa sứt mẻ chút nào nhỉ.", "Ngươi cũng thế thôi. Đi tiếp đi."),
            ("Giao chiến ở đây chẳng ích gì.", "Phải. Đừng bước qua ranh giới."),
        ]),

        (MechanicalUnit, MechanicalUnit, "en") => Some(&[
            ("BEEP! Firmware checksum match: 100%.", "BEEP! Sync complete. Patrol optimal!"),
            ("Battery at 88%. Need a recharge port?", "Negative. Ready for next shift!"),
            ("Obstacle scan: zero bugs on taskbar.", "Acknowledged! Reporting to Closure!"),
        ]),
        (MechanicalUnit, MechanicalUnit, "zh") => Some(&[
            ("嘀！固件校验一致：100%。", "嘀！同步完成，巡逻效率最佳！"),
            ("电量 88%，需要充电接口吗？", "不需要，随时可以执行下一班！"),
            ("障碍扫描：任务栏无异常。", "收到！正在向可露希尔汇报！"),
        ]),
        (MechanicalUnit, MechanicalUnit, _) => Some(&[
            ("BÍP! Kiểm tra firmware trùng khớp: 100%.", "BÍP! Đồng bộ hoàn tất. Tối ưu tuần tra!"),
            ("Pin còn 88%. Có cần sạc dự phòng không?", "Không cần. Sẵn sàng cho ca tiếp theo!"),
            ("Quét vật cản: taskbar sạch bóng.", "Đã rõ! Đang báo cáo về cho Closure!"),
        ]),

        _ => None,
    };

    if let Some(pool) = pair_pool {
        let idx = pick_variant_idx(seed, pool.len(), avoid_idx);
        return (pool[idx].0.to_string(), pool[idx].1.to_string(), idx);
    }

    let va = pick_variant_idx(seed, 4, avoid_idx);
    let vb = ((seed >> 8) as usize) % 4;
    (
        opening_line(a, lang, va).to_string(),
        reply_line(b, lang, vb).to_string(),
        va,
    )
}

fn opening_line(arch: PersonaArchetype, lang: &str, variant: usize) -> &'static str {
    use PersonaArchetype::*;
    let list: [&'static str; 4] = match (arch, lang) {
        (GentleWarm, "en") => [
            "Short break? Feel free to sit here.",
            "Everything good on your patrol route?",
            "Don't overwork yourself today, alright?",
            "I brought spare water from the canteen.",
        ],
        (CheerfulEnergetic, "en") => [
            "Hey! Just wrapped up my patrol!",
            "Yo! Quiet shift on your end too?",
            "Snacks are stocked in the break room!",
            "Tag, you're up next for perimeter watch!",
        ],
        (CoolStoic, "en") => [
            "Sector clear. Stay sharp.",
            "Passing through. Status nominal?",
            "Keep an eye on the perimeter.",
            "Off duty in ten. Hold the line.",
        ],
        (VeteranMature, "en") => [
            "Steady pace. How's the shift?",
            "Good to see reliable backup around.",
            "Pace yourself—still a long shift ahead.",
            "Check your gear before heading back out.",
        ],
        (FieryHotheaded, "en") => [
            "Hey! Don't slack off on patrol!",
            "Out of the way or pick up the pace!",
            "Need backup over here or what?",
            "Move it—base perimeter won't guard itself!",
        ],
        (ScholarTactician, "en") => [
            "Interesting—our patrol intervals just synced.",
            "Cross-squad logistics look smoother today.",
            "Got a minute to compare field notes?",
            "Tracking ambient data. Anything unusual?",
        ],
        (ShyReserved, "en") => [
            "Um, hello... Hope I'm not blocking the way.",
            "Oh, good shift... Everything going smoothly?",
            "Er, nice seeing someone else on duty here.",
            "Excuse me... is this spot taken?",
        ],
        (BossImposing, "en") => [
            "Watch your step.",
            "Keep your distance from my flank.",
            "Hmph. Maintain order here.",
            "Speak only if it's worth my time.",
        ],
        (MechanicalUnit, "en") => [
            "BEEP! Proximity within nominal bounds.",
            "Unit online. Any maintenance requests?",
            "Patrol log updated. Path clear!",
            "Telemetry synced. Carrying on!",
        ],

        (GentleWarm, "zh") => [
            "休息一下吗？这边正好有空位。",
            "你那边巡逻还顺利吗？",
            "今天可别太拼过头了。",
            "我从食堂多带了瓶水过来。",
        ],
        (CheerfulEnergetic, "zh") => [
            "嗨！我刚巡逻完回来！",
            "哟！你那边值班也挺清闲吧？",
            "休息室刚补了一批零食哦！",
            "换岗啦，接下来交给你盯着咯！",
        ],
        (CoolStoic, "zh") => [
            "区域正常，保持警戒。",
            "例行路过。情况稳定？",
            "留意周边动静。",
            "还有十分钟换班，稳住。",
        ],
        (VeteranMature, "zh") => [
            "节奏不错，今天值班还顺利吗？",
            "有靠谱的人在旁边守着确实省心。",
            "别急着冲太快，班还长着呢。",
            "出门前记得再检查一遍装备。",
        ],
        (FieryHotheaded, "zh") => [
            "喂，执勤别偷懒啊！",
            "让道，要不就跟上速度！",
            "需不需要帮忙？快说！",
            "麻利点，防线可不会自己巡逻！",
        ],
        (ScholarTactician, "zh") => [
            "有意思，我们的巡逻周期刚好交汇了。",
            "今天跨队调度效率比昨天高。",
            "方便对一下外勤笔记吗？",
            "例行采集数据，你这边有异常吗？",
        ],
        (ShyReserved, "zh") => [
            "那个、你好……没挡到你路吧？",
            "啊，执勤辛苦了……一切顺利吗？",
            "原、原来你也在这一带值班呀。",
            "请问……这里有人坐吗？",
        ],
        (BossImposing, "zh") => [
            "走路看清脚下。",
            "离我侧翼远点。",
            "哼，守好规矩。",
            "没事别来搭话。",
        ],
        (MechanicalUnit, "zh") => [
            "嘀！距离处于安全阈值内。",
            "单元在线，需要支援请呼叫！",
            "巡逻日志已更新，道路畅通！",
            "遥测同步完成，继续作业！",
        ],

        (GentleWarm, _) => [
            "Nghỉ chân chút không? Góc này khá thoáng đấy.",
            "Tuyến tuần tra bên cậu ổn cả chứ?",
            "Hôm nay đừng làm quá sức đấy nhé.",
            "Mình có cầm dư chai nước từ căng-tin này.",
        ],
        (CheerfulEnergetic, _) => [
            "Chào! Mình vừa đi hết vòng tuần tra xong!",
            "Ê! Bên cậu trực ca cũng êm ả chứ?",
            "Phòng nghỉ mới tiếp tế đồ ăn vặt đó!",
            "Đổi ca nhé, tới lượt cậu canh góc này đấy!",
        ],
        (CoolStoic, _) => [
            "Khu vực an toàn. Giữ cảnh giác.",
            "Đi ngang thôi. Mọi thứ ổn định chứ?",
            "Để ý xung quanh đi.",
            "Còn mười phút đổi ca. Giữ vị trí.",
        ],
        (VeteranMature, _) => [
            "Giữ nhịp ổn đấy. Ca trực thế nào?",
            "Có đồng đội cứng tay đứng cạnh cũng đỡ mệt.",
            "Chia sức hợp lý đi, ca trực còn dài.",
            "Kiểm tra lại trang bị trước khi đi tiếp nhé.",
        ],
        (FieryHotheaded, _) => [
            "Này, trực ca đừng có lơ là đấy!",
            "Tránh đường hoặc tăng tốc lên coi!",
            "Có cần phụ một tay không thì bảo?",
            "Nhanh chân lên — vành đai đâu tự canh được!",
        ],
        (ScholarTactician, _) => [
            "Trùng hợp thật, nhịp tuần tra vừa khớp lịch.",
            "Hôm nay luồng phối hợp liên đội khá mượt.",
            "Rảnh một phút đối chiếu ghi chép thực địa không?",
            "Đang đo dữ liệu môi trường. Có gì bất thường không?",
        ],
        (ShyReserved, _) => [
            "Ưm, chào cậu... Mong là không chắn đường.",
            "Ơ, trực ca vất vả rồi... Bên cậu ổn chứ?",
            "À, hóa ra cậu cũng trực ở khu này ạ.",
            "Xin lỗi... chỗ này có ai ngồi chưa ạ?",
        ],
        (BossImposing, _) => [
            "Bước đi cẩn trọng.",
            "Tránh xa mạn sườn của ta ra.",
            "Hừ. Giữ kỷ luật ở đây.",
            "Không có việc cần thì đừng bắt chuyện.",
        ],
        (MechanicalUnit, _) => [
            "BÍP! Khoảng cách nằm trong ngưỡng an toàn.",
            "Đơn vị trực tuyến! Cần hỗ trợ gì không?",
            "Đã cập nhật nhật ký tuần tra. Đường thông thoáng!",
            "Đồng bộ xong! Tiếp tục nhiệm vụ!",
        ],
    };
    list[variant % list.len()]
}

fn reply_line(arch: PersonaArchetype, lang: &str, variant: usize) -> &'static str {
    use PersonaArchetype::*;
    let list: [&'static str; 4] = match (arch, lang) {
        (GentleWarm, "en") => [
            "Thanks. A short break sounds good.",
            "All clear here too. Take it easy.",
            "Sure—let's catch our breath for a minute.",
            "Oh, thank you! Right on time.",
        ],
        (CheerfulEnergetic, "en") => [
            "Count me in! Shift's a breeze together!",
            "Roger that! Let's keep moving!",
            "Oh nice! Save one for me!",
            "Haha, you've got a deal!",
        ],
        (CoolStoic, "en") => [
            "Understood. Back to post.",
            "All clear. Moving on.",
            "Got it.",
            "Acknowledged. Stay alert.",
        ],
        (VeteranMature, "en") => [
            "Good. Catch your breath while it's quiet.",
            "Same here. Keep your guard up.",
            "Appreciate it. Watch your six.",
            "Fair enough. Let's wrap this shift cleanly.",
        ],
        (FieryHotheaded, "en") => [
            "Tch, fine! Just don't slow me down!",
            "Got it, got it—keep moving!",
            "Hah, try keeping up with me!",
            "Alright then! Back to work!",
        ],
        (ScholarTactician, "en") => [
            "Noted. Logging that observation.",
            "Interesting. Cross-team data is useful.",
            "Agreed. Let's sync schedules next shift.",
            "All nominal on my instruments.",
        ],
        (ShyReserved, "en") => [
            "Y-yes... Thank you!",
            "Ah, everything's clear on my side too.",
            "N-no, it's open—go right ahead!",
            "Okay... I'll keep watch carefully.",
        ],
        (BossImposing, "en") => [
            "Hm. Keep it that way.",
            "Adequate.",
            "Do not test my patience.",
            "See that you remember it.",
        ],
        (MechanicalUnit, "en") => [
            "Acknowledged! Telemetry synced!",
            "Confirmed! Ready for dispatch!",
            "Roger! Efficiency up 12%!",
            "Logged! Have a productive patrol!",
        ],

        (GentleWarm, "zh") => [
            "谢谢，刚好歇一会儿。",
            "我这边也一切正常，别太累啦。",
            "好呀，稍微喘口气吧。",
            "哎呀，谢谢你！来得真及时。",
        ],
        (CheerfulEnergetic, "zh") => [
            "好啊！一起值班轻松多了！",
            "收到！继续前进咯！",
            "太棒了！帮我留一份！",
            "哈哈，一言为定！",
        ],
        (CoolStoic, "zh") => [
            "明白，回岗位了。",
            "一切正常，继续巡逻。",
            "知道了。",
            "收到，保持警戒。",
        ],
        (VeteranMature, "zh") => [
            "不错，趁安静多歇会儿。",
            "我这边也一样，注意安全。",
            "谢了，留神背后。",
            "行，稳稳把这班值完吧。",
        ],
        (FieryHotheaded, "zh") => [
            "切，行吧！别拖后腿！",
            "知道了知道了——继续走！",
            "哈，跟得上我再说吧！",
            "行！回去干活了！",
        ],
        (ScholarTactician, "zh") => [
            "收到，已记入观察日志。",
            "有意思，跨组数据挺有参考价值。",
            "赞同，下班后再核对排期。",
            "仪器读数一切正常。",
        ],
        (ShyReserved, "zh") => [
            "是、是的……谢谢！",
            "啊，我这边也都正常。",
            "没、没人坐，请便！",
            "好的……我会认真站岗的。",
        ],
        (BossImposing, "zh") => [
            "哼，保持下去。",
            "尚可。",
            "别试探我的底线。",
            "记住你自己说的话。",
        ],
        (MechanicalUnit, "zh") => [
            "已确认，遥测同步完成！",
            "收到！随时准备出动！",
            "明白！效率提升 12%！",
            "已归档！祝巡逻顺利！",
        ],

        (GentleWarm, _) => [
            "Cảm ơn nhé, nghỉ vài phút cũng tốt.",
            "Bên mình cũng ổn cả. Cậu đừng cố quá.",
            "Ừm, ngồi thở xíu rồi đi tiếp.",
            "Ôi cảm ơn! Đúng lúc đang khát luôn.",
        ],
        (CheerfulEnergetic, _) => [
            "Chốt luôn! Có đồng đội trực chung nhanh hẳn!",
            "Rõ rồi! Đi tiếp thôi!",
            "Ngon lành! Chừa cho mình một phần nha!",
            "Haha, giao kèo thế nhé!",
        ],
        (CoolStoic, _) => [
            "Rõ. Quay lại vị trí.",
            "Mọi thứ ổn. Đi tiếp.",
            "Đã rõ.",
            "Tiếp nhận. Giữ cảnh giác.",
        ],
        (VeteranMature, _) => [
            "Tốt. Tranh thủ nghỉ lúc khu này còn yên.",
            "Bên tôi cũng vậy. Giữ chừng mực nhé.",
            "Cảm ơn. Để ý phía sau đấy.",
            "Được thôi, làm gọn ca trực hôm nay nào.",
        ],
        (FieryHotheaded, _) => [
            "Chậc, được thôi! Đừng làm vướng chân!",
            "Biết rồi, biết rồi — đi tiếp đi!",
            "Hừ, theo kịp tốc độ tôi đã rồi nói!",
            "Chốt! Quay lại việc thôi!",
        ],
        (ScholarTactician, _) => [
            "Đã ghi nhận vào nhật ký quan sát.",
            "Thú vị đấy, dữ liệu liên đội rất hữu ích.",
            "Nhất trí. Ca sau đối chiếu tiếp.",
            "Thiết bị đo của tôi báo bình thường.",
        ],
        (ShyReserved, _) => [
            "V-vâng... Cảm ơn cậu!",
            "À, bên tôi mọi thứ cũng ổn ạ.",
            "K-không có ai đâu ạ, cậu cứ ngồi!",
            "Dạ... Tôi sẽ canh gác cẩn thận ạ.",
        ],
        (BossImposing, _) => [
            "Hừ. Giữ nguyên như vậy.",
            "Tạm được.",
            "Đừng thử sự kiên nhẫn của ta.",
            "Nhớ kỹ lời ngươi vừa nói.",
        ],
        (MechanicalUnit, _) => [
            "Đã tiếp nhận! Đồng bộ hoàn tất!",
            "Xác nhận! Sẵn sàng xuất kích!",
            "Rõ! Hiệu suất tăng 12%!",
            "Đã lưu! Chúc tuần tra suôn sẻ!",
        ],
    };
    list[variant % list.len()]
}

#[cfg(test)]
mod tests {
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
                        let step = (68.0 * d.walk_speed_mul * 0.05).min((tx - actor.center_x).abs());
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
                        let step = (68.0 * 0.05f32).min((tx - actor.center_x).abs());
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
                        let step = (68.0 * d.walk_speed_mul.max(1.0) * 0.05).min((tx - actor.center_x).abs());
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
}
