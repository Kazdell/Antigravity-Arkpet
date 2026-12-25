use std::collections::{HashMap, HashSet};

use crate::core::affinity::AffinityStore;
use crate::core::persona::{ParticleKind, PersonaArchetype};

use super::{ActorDirective, SocialActorSnapshot};

const LANDING_REACT_DIST_PX: f32 = 150.0;
const LANDING_COOLDOWN_SECS: f32 = 8.0;
const GRAB_WATCH_DIST_PX: f32 = 280.0;
const JEALOUSY_COMBO_THRESHOLD: u8 = 3;
const JEALOUSY_COOLDOWN_SECS: f32 = 45.0;
const JEALOUSY_MAX_DIST_PX: f32 = 340.0;

#[derive(Debug, Default)]
pub struct BystanderState {
    landing_cooldowns: HashMap<String, f32>,
    jealousy_cooldowns: HashMap<String, f32>,
}

impl BystanderState {
    fn tick_cooldowns(map: &mut HashMap<String, f32>, dt: f32) {
        map.retain(|_, rem| {
            *rem -= dt;
            *rem > 0.0
        });
    }

    fn is_bystander_eligible(a: &SocialActorSnapshot, protected: &HashSet<String>) -> bool {
        !a.is_grabbed && !a.airborne && !a.is_busy && !protected.contains(&a.actor_id)
    }

    fn same_work_rect(a: &SocialActorSnapshot, b: &SocialActorSnapshot) -> bool {
        a.work_left == b.work_left && a.work_right == b.work_right
    }

    fn is_jealous_candidate(
        petted: &SocialActorSnapshot,
        bystander: &SocialActorSnapshot,
        affinity: &AffinityStore,
    ) -> bool {
        let archetype_match = matches!(
            bystander.persona.archetype,
            PersonaArchetype::FieryHotheaded
                | PersonaArchetype::CoolStoic
                | PersonaArchetype::ShyReserved
        );
        if archetype_match {
            return true;
        }
        affinity
            .find_pair(&petted.pet_id, &bystander.pet_id)
            .is_some_and(|p| {
                p.category.eq_ignore_ascii_case("rival") || p.tone.eq_ignore_ascii_case("rival")
            })
    }

    fn jealousy_line(archetype: PersonaArchetype, lang: &str) -> String {
        let l = lang.to_ascii_lowercase();
        if l.starts_with("vi") {
            match archetype {
                PersonaArchetype::FieryHotheaded => "Này, còn bên này thì sao?!".to_string(),
                PersonaArchetype::CoolStoic => "...Hừm. Ưu ái quá đấy.".to_string(),
                PersonaArchetype::ShyReserved => "...Mình cũng ở đây mà...".to_string(),
                _ => "Hmm... thiên vị rồi nhé.".to_string(),
            }
        } else if l.starts_with("zh") {
            match archetype {
                PersonaArchetype::FieryHotheaded => "喂，这边也别忘了啊！".to_string(),
                PersonaArchetype::CoolStoic => "……哼，真偏心。".to_string(),
                PersonaArchetype::ShyReserved => "……我也在这里的……".to_string(),
                _ => "嗯……有点偏心呢。".to_string(),
            }
        } else {
            match archetype {
                PersonaArchetype::FieryHotheaded => "Hey, what about me?!".to_string(),
                PersonaArchetype::CoolStoic => "...Hmph. Playing favorites.".to_string(),
                PersonaArchetype::ShyReserved => "...I'm right here too...".to_string(),
                _ => "Hmm... a bit biased, aren't we?".to_string(),
            }
        }
    }

    pub fn step(
        &mut self,
        dt: f32,
        actors: &[SocialActorSnapshot],
        affinity: &AffinityStore,
        lang: &str,
        quiet_mode: bool,
        protected: &HashSet<String>,
    ) -> HashMap<String, ActorDirective> {
        let dt = dt.clamp(0.0, 2.0);
        Self::tick_cooldowns(&mut self.landing_cooldowns, dt);
        Self::tick_cooldowns(&mut self.jealousy_cooldowns, dt);

        let mut out: HashMap<String, ActorDirective> = HashMap::new();
        if actors.len() < 2 {
            return out;
        }

        // 1. Hard landing reflex: just_landed && dist < 150px (same work_rect), 8s cooldown
        for lander in actors.iter().filter(|a| a.just_landed) {
            for b in actors {
                if b.actor_id == lander.actor_id || !Self::is_bystander_eligible(b, protected) {
                    continue;
                }
                if !Self::same_work_rect(lander, b)
                    || self.landing_cooldowns.contains_key(&b.actor_id)
                {
                    continue;
                }
                let dist = (lander.center_x - b.center_x).hypot(lander.foot_y - b.foot_y);
                if dist < LANDING_REACT_DIST_PX {
                    let particle = if b.persona.archetype == PersonaArchetype::ShyReserved {
                        ParticleKind::SweatDrop
                    } else {
                        ParticleKind::Exclaim
                    };
                    out.insert(
                        b.actor_id.clone(),
                        ActorDirective {
                            facing_left: Some(lander.center_x < b.center_x),
                            spawn_particle: Some(particle),
                            ..Default::default()
                        },
                    );
                    self.landing_cooldowns
                        .insert(b.actor_id.clone(), LANDING_COOLDOWN_SECS);
                }
            }
        }

        // 2. Mild jealousy reflex: recent_pet_combo >= 3, 45s cooldown
        for petted in actors
            .iter()
            .filter(|a| a.recent_pet_combo >= JEALOUSY_COMBO_THRESHOLD)
        {
            let mut best: Option<(&SocialActorSnapshot, f32)> = None;
            for b in actors {
                if b.actor_id == petted.actor_id
                    || !Self::is_bystander_eligible(b, protected)
                    || out.contains_key(&b.actor_id)
                    || self.jealousy_cooldowns.contains_key(&b.actor_id)
                {
                    continue;
                }
                if !Self::is_jealous_candidate(petted, b, affinity) {
                    continue;
                }
                let dist = (petted.center_x - b.center_x).abs();
                if dist <= JEALOUSY_MAX_DIST_PX && best.is_none_or(|(_, d)| dist < d) {
                    best = Some((b, dist));
                }
            }
            if let Some((b, _)) = best {
                let particle = if b.persona.archetype == PersonaArchetype::FieryHotheaded {
                    ParticleKind::AngerMark
                } else {
                    ParticleKind::Ellipsis
                };
                let bubble = if quiet_mode {
                    None
                } else {
                    Some(Self::jealousy_line(b.persona.archetype, lang))
                };
                out.insert(
                    b.actor_id.clone(),
                    ActorDirective {
                        facing_left: Some(petted.center_x < b.center_x),
                        spawn_particle: Some(particle),
                        bubble_text: bubble,
                        ..Default::default()
                    },
                );
                self.jealousy_cooldowns
                    .insert(b.actor_id.clone(), JEALOUSY_COOLDOWN_SECS);
            }
        }

        // 3. Watch grabbed pet: is_grabbed && dist < 280px (non-intrusive facing turn)
        for grabbed in actors.iter().filter(|a| a.is_grabbed) {
            for b in actors {
                if b.actor_id == grabbed.actor_id
                    || !Self::is_bystander_eligible(b, protected)
                    || out.contains_key(&b.actor_id)
                {
                    continue;
                }
                let dist = (grabbed.center_x - b.center_x).hypot(grabbed.foot_y - b.foot_y);
                if dist < GRAB_WATCH_DIST_PX {
                    out.insert(
                        b.actor_id.clone(),
                        ActorDirective {
                            facing_left: Some(grabbed.center_x < b.center_x),
                            ..Default::default()
                        },
                    );
                }
            }
        }

        out
    }
}
