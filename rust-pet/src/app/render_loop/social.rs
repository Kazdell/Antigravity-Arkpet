use super::*;

impl AppState {
    pub(super) fn build_main_social_snapshot(&self) -> SocialActorSnapshot {
        let (series, rarity) = self
            .find_catalog_entry(&self.settings.pet_id)
            .map_or((String::new(), 4), |e| (e.series.clone(), e.rarity));
        let (work_left, work_right) = self
            .phys
            .standing_bar
            .map_or((self.scr.work_left, self.scr.work_right), |b| (b.left, b.right));
        let foot_y = if let Some(b) = self.phys.standing_bar {
            b.top as f32
        } else if !self.phys.airborne {
            self.scr.work_bottom as f32
        } else {
            self.phys.y + (self.foot_offset() as f32)
        };
        SocialActorSnapshot {
            actor_id: "main".to_string(),
            pet_id: self.settings.pet_id.clone(),
            display_name: self.resolve_pet_display_name(),
            series,
            rarity,
            persona: self.current_persona(),
            center_x: self.phys.x + (self.win_w as f32) * 0.5,
            foot_y,
            standing_hwnd: self.phys.standing_hwnd,
            work_left,
            work_right,
            is_grabbed: self.dragging && self.drag_moved,
            airborne: self.phys.airborne,
            is_busy: self.approval_card.is_open()
                || self.quick_chat.is_visible()
                || self.tray_menu.is_open(),
            just_landed: self.phys.just_landed,
            recent_pet_combo: if self
                .last_click_at
                .is_some_and(|t| t.elapsed().as_secs_f32() <= 4.0)
            {
                self.click_streak.min(255) as u8
            } else {
                0
            },
        }
    }

    pub(super) fn collect_all_social_actors(&self) -> Vec<SocialActorSnapshot> {
        let mut actors = Vec::new();
        if self.user_visible && !self.hidden_by_fullscreen && !self.is_meeting_dnd() {
            actors.push(self.build_main_social_snapshot());
        }
        actors.extend(
            self.companions
                .collect_social_snapshots(&self.catalog, &self.personas),
        );
        actors
    }

    pub(crate) fn trigger_squad_encounter(&mut self) {
        let actors = self.collect_all_social_actors();
        let _ = self.social.trigger_squad_encounter(
            &actors,
            "main",
            &self.affinity,
            &self.settings.language,
        );
    }

    pub(crate) fn record_dynamic_bond(&self, pet_a: &str, pet_b: &str, delta: u32) {
        if pet_a.is_empty() || pet_b.is_empty() || pet_a == pet_b {
            return;
        }
        let mut store = crate::core::affinity::DynamicBondStore::load(&self.rt_dir);
        store.record_encounter(pet_a, pet_b, delta);
        store.save();
    }

    pub(crate) fn trigger_pair_encounter(&mut self, id_a: &str, id_b: &str) {
        let actors = self.collect_all_social_actors();
        let _ = self.social.trigger_pair_encounter(
            id_a,
            id_b,
            &actors,
            &self.affinity,
            &self.settings.language,
        );
    }

    pub(crate) fn trigger_pair_drop(&mut self, id_a: &str, id_b: &str) {
        let actors = self.collect_all_social_actors();
        let pet_a = actors.iter().find(|a| a.actor_id == id_a).map(|a| a.pet_id.clone());
        let pet_b = actors.iter().find(|a| a.actor_id == id_b).map(|a| a.pet_id.clone());
        if self.social.trigger_pair_encounter(
            id_a,
            id_b,
            &actors,
            &self.affinity,
            &self.settings.language,
        ) {
            if let (Some(pa), Some(pb)) = (pet_a, pet_b) {
                self.record_dynamic_bond(&pa, &pb, 2);
            }
        }
    }

    pub(crate) fn trigger_circle_encounter(&mut self, ids: [String; 3]) {
        let actors = self.collect_all_social_actors();
        let _ = self.social.trigger_circle_encounter(
            [&ids[0], &ids[1], &ids[2]],
            &actors,
            &self.affinity,
            &self.settings.language,
        );
    }

    pub(super) fn step_social_director(&mut self, dt: f32, ghost_dim: bool) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static SOLO_SOCIAL_ACC_BITS: AtomicU32 = AtomicU32::new(0);
        const SOLO_SOCIAL_STEP_SECS: f32 = 0.20;

        let solo_calm = self.settings.companion_pets.is_empty()
            && self.metrics.active_swarms.is_empty()
            && self.social_main_dir.is_none()
            && self.social_main_bubble.is_none()
            && !self.phys.just_landed;
        let step_dt = if solo_calm {
            let acc = f32::from_bits(SOLO_SOCIAL_ACC_BITS.load(Ordering::Relaxed)) + dt;
            if acc < SOLO_SOCIAL_STEP_SECS {
                SOLO_SOCIAL_ACC_BITS.store(acc.to_bits(), Ordering::Relaxed);
                return;
            }
            SOLO_SOCIAL_ACC_BITS.store(0.0f32.to_bits(), Ordering::Relaxed);
            acc
        } else {
            let prev = f32::from_bits(SOLO_SOCIAL_ACC_BITS.swap(0.0f32.to_bits(), Ordering::Relaxed));
            dt + prev
        };

        self.companions.set_main_center_x(self.phys.x + (self.win_w as f32) * 0.5);
        for (a_id, b_id) in self.companions.take_pending_pair_drops() {
            self.trigger_pair_drop(&a_id, &b_id);
        }
        for pet_id in self.companions.take_completed_handoff_pets() {
            let main_pet = self.settings.pet_id.clone();
            self.record_dynamic_bond(&main_pet, &pet_id, 1);
        }
        let had_main_bubble = self.social_main_bubble.is_some();
        let visible = self.user_visible && !self.hidden_by_fullscreen && !self.is_meeting_dnd();
        let quiet_mode =
            self.approval_card.is_open() || self.quick_chat.is_visible() || self.is_meeting_dnd();
        let os_idle_secs = crate::platform::sys::os_idle_secs();
        let actors = self.collect_all_social_actors();
        let mut dirs = self.social.step(
            step_dt,
            &actors,
            &self.affinity,
            &self.settings.language,
            quiet_mode,
            os_idle_secs,
            self.settings.living_idle,
            &self.settings.social_frequency,
        );
        if let Some(dir) = dirs.remove("main") {
            let is_grabbed = self.dragging && self.drag_moved;
            if !is_grabbed {
                let prev_locked = self
                    .social_main_dir
                    .as_ref()
                    .is_some_and(|d| d.hold_roam || d.target_x.is_some() || d.clip_override.is_some());
                let steer_dt = if prev_locked { step_dt } else { 0.0 };
                apply_social_directive(
                    &mut self.phys,
                    &mut self.particles,
                    &dir,
                    self.win_w,
                    steer_dt,
                    &self.scr,
                    76.0,
                );
            }
            let now_has_bubble = dir.bubble_text.is_some();
            if now_has_bubble && !had_main_bubble && self.settings.always_on_top && !self.hwnd.is_null() {
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos(
                        self.hwnd,
                        windows_sys::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                            | windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOSIZE
                            | windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
                    );
                }
            }
            self.social_main_bubble = dir.bubble_text.clone();
            self.social_main_dir = Some(dir);
        } else {
            self.social_main_dir = None;
            self.social_main_bubble = None;
        }
        self.companions.apply_social_directives(
            &dirs,
            dt,
            visible,
            &self.settings,
            ghost_dim,
        );
    }

    pub(crate) fn step_companions(&mut self, dt: f32) {
        let comp_hits = self.companions.step_and_draw(&CompanionStepCtx {
            dt,
            visible: self.user_visible && !self.hidden_by_fullscreen && !self.is_meeting_dnd(),
            allow_topmost_assert: !self.in_menu && !self.tray_menu.is_open(),
            settings: &self.settings,
            barriers: &self.barriers,
            screen: &self.scr,
            poses: &self.poses,
            personas: &self.personas,
        });
        for hit in comp_hits {
            self.settings.pet_count += hit.pet_increment;
            self.pet_count_dirty = true;
        }
    }
}

