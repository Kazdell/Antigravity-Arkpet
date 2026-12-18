use super::*;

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
            let step = (PET_WALK_SPEED_PX_SEC * dir.walk_speed_mul * dt.max(0.0)).min(dx.abs());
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

impl SocialDirector {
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
}
