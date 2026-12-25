#![allow(dead_code)]

use std::collections::{HashMap, HashSet};

use crate::core::persona::{ParticleKind, PersonaArchetype};

use super::{ActorDirective, SocialActorSnapshot};

const PROP_CHASE_REACH_PX: f32 = 42.0;
const PROP_CALM_WATCH_DIST_PX: f32 = 320.0;
const PROP_SAME_FLOOR_TOL_PX: f32 = 64.0;
const PROP_CHASE_SPEED_MUL: f32 = 1.25;
const PROP_BOUNCE_VX: f32 = 220.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PropTarget {
    pub prop_id: u64,
    pub x: f32,
    pub foot_y: f32,
    pub standing_hwnd: isize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PropReaction {
    pub directive: ActorDirective,
    pub bounce_prop: bool,
    pub bounce_vx: f32,
}

#[derive(Debug, Default)]
pub struct PropReactionState {
    active_prop_id: Option<u64>,
    chasing_actor: Option<String>,
    reacted_props: HashSet<u64>,
    watched_props: HashSet<(u64, String)>,
}

impl PropReactionState {
    fn is_energetic(arch: PersonaArchetype) -> bool {
        matches!(
            arch,
            PersonaArchetype::CheerfulEnergetic
                | PersonaArchetype::FieryHotheaded
                | PersonaArchetype::GentleWarm
        )
    }

    fn is_eligible(a: &SocialActorSnapshot) -> bool {
        !a.is_grabbed && !a.airborne && !a.is_busy
    }

    pub fn active_chaser(&self) -> Option<&str> {
        self.chasing_actor.as_deref()
    }

    pub fn cancel_all(&mut self) {
        self.active_prop_id = None;
        self.chasing_actor = None;
    }

    pub fn evaluate_prop_reaction(
        &mut self,
        actors: &[SocialActorSnapshot],
        prop: Option<PropTarget>,
    ) -> HashMap<String, PropReaction> {
        let mut out = HashMap::new();
        let Some(target) = prop else {
            self.cancel_all();
            return out;
        };

        // Cancel-on-Retarget: new prop ID immediately cancels any prior chase
        if self.active_prop_id != Some(target.prop_id) {
            self.active_prop_id = Some(target.prop_id);
            self.chasing_actor = None;
        }

        // Cancel chase if current chaser was grabbed, became airborne/busy, or disappeared
        if let Some(cid) = &self.chasing_actor {
            let still_ok = actors.iter().any(|a| {
                a.actor_id == *cid
                    && Self::is_eligible(a)
                    && a.standing_hwnd == target.standing_hwnd
                    && (a.foot_y - target.foot_y).abs() <= PROP_SAME_FLOOR_TOL_PX
            });
            if !still_ok {
                self.chasing_actor = None;
            }
        }

        // Pick nearest energetic actor on same surface if not yet assigned and prop not yet bounced
        if self.chasing_actor.is_none() && !self.reacted_props.contains(&target.prop_id) {
            let best = actors
                .iter()
                .filter(|a| {
                    Self::is_eligible(a)
                        && Self::is_energetic(a.persona.archetype)
                        && a.standing_hwnd == target.standing_hwnd
                        && (a.foot_y - target.foot_y).abs() <= PROP_SAME_FLOOR_TOL_PX
                })
                .min_by(|a, b| {
                    (a.center_x - target.x)
                        .abs()
                        .total_cmp(&(b.center_x - target.x).abs())
                });
            if let Some(chaser) = best {
                self.chasing_actor = Some(chaser.actor_id.clone());
            }
        }

        for a in actors {
            if !Self::is_eligible(a) {
                continue;
            }
            let face_left = target.x < a.center_x;

            if self.chasing_actor.as_deref() == Some(a.actor_id.as_str()) {
                let dist = (a.center_x - target.x).abs();
                if dist <= PROP_CHASE_REACH_PX {
                    let bounce_vx = if face_left {
                        -PROP_BOUNCE_VX
                    } else {
                        PROP_BOUNCE_VX
                    };
                    self.reacted_props.insert(target.prop_id);
                    self.chasing_actor = None;
                    out.insert(
                        a.actor_id.clone(),
                        PropReaction {
                            directive: ActorDirective {
                                hold_roam: true,
                                facing_left: Some(face_left),
                                clip_override: Some("interact"),
                                spawn_particle: Some(ParticleKind::Sparkle),
                                ..Default::default()
                            },
                            bounce_prop: true,
                            bounce_vx,
                        },
                    );
                } else {
                    out.insert(
                        a.actor_id.clone(),
                        PropReaction {
                            directive: ActorDirective {
                                target_x: Some(target.x),
                                walk_speed_mul: PROP_CHASE_SPEED_MUL,
                                facing_left: Some(face_left),
                                ..Default::default()
                            },
                            bounce_prop: false,
                            bounce_vx: 0.0,
                        },
                    );
                }
                continue;
            }

            // Calm / non-chasing personas: look toward prop + Ellipsis (no chase)
            if !Self::is_energetic(a.persona.archetype)
                && (a.center_x - target.x).abs() <= PROP_CALM_WATCH_DIST_PX
            {
                let first_watch = self
                    .watched_props
                    .insert((target.prop_id, a.actor_id.clone()));
                out.insert(
                    a.actor_id.clone(),
                    PropReaction {
                        directive: ActorDirective {
                            facing_left: Some(face_left),
                            spawn_particle: first_watch.then_some(ParticleKind::Ellipsis),
                            ..Default::default()
                        },
                        bounce_prop: false,
                        bounce_vx: 0.0,
                    },
                );
            }
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::persona::{PersonaSpec, VoiceRegister};

    fn actor(id: &str, arch: PersonaArchetype, x: f32) -> SocialActorSnapshot {
        SocialActorSnapshot {
            actor_id: id.into(),
            pet_id: id.into(),
            display_name: id.into(),
            series: "ark".into(),
            rarity: 6,
            persona: PersonaSpec {
                archetype: arch,
                register: VoiceRegister::YouthF,
                particle: ParticleKind::Sparkle,
                base_key: id.into(),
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
            recent_pet_combo: 0,
        }
    }

    #[test]
    fn test_prop_reaction_energetic_vs_calm_and_cancel_on_retarget() {
        let mut st = PropReactionState::default();
        let mut active = actor("e1", PersonaArchetype::CheerfulEnergetic, 300.0);
        let calm = actor("c1", PersonaArchetype::CoolStoic, 460.0);
        let prop1 = PropTarget {
            prop_id: 1,
            x: 500.0,
            foot_y: 1000.0,
            standing_hwnd: 0,
        };

        // Energetic chases; calm only faces prop + Ellipsis
        let r1 = st.evaluate_prop_reaction(&[active.clone(), calm.clone()], Some(prop1));
        assert_eq!(r1["e1"].directive.target_x, Some(500.0));
        assert!(!r1["e1"].bounce_prop);
        assert_eq!(r1["c1"].directive.target_x, None);
        assert_eq!(r1["c1"].directive.facing_left, Some(false));
        assert_eq!(r1["c1"].directive.spawn_particle, Some(ParticleKind::Ellipsis));

        // Cancel-on-Retarget when grabbed
        active.is_grabbed = true;
        let _ = st.evaluate_prop_reaction(&[active.clone(), calm.clone()], Some(prop1));
        assert_eq!(st.active_chaser(), None);

        // Retarget to new prop near energetic -> immediate interact + Sparkle + bounce
        active.is_grabbed = false;
        active.center_x = 480.0;
        let prop2 = PropTarget {
            prop_id: 2,
            x: 500.0,
            foot_y: 1000.0,
            standing_hwnd: 0,
        };
        let r2 = st.evaluate_prop_reaction(&[active, calm], Some(prop2));
        assert!(r2["e1"].bounce_prop);
        assert_eq!(r2["e1"].directive.clip_override, Some("interact"));
        assert_eq!(r2["e1"].directive.spawn_particle, Some(ParticleKind::Sparkle));
    }
}
