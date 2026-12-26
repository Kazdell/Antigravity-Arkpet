mod bubble;
pub mod handoff;
mod render;
mod slot;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{HINSTANCE, HWND};
use windows_sys::Win32::Graphics::Gdi::{DeleteObject, HFONT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_MENU};

use crate::core::constants::{HARD_LANDING_IMPACT_MIN_VEL, MAX_COMPANIONS};
use crate::core::persona::{ParticleKind, PersonaStore, ReactionParticle};
use crate::core::settings::{PetSettings, SnapshotMetrics};
use crate::engine::social_director::{apply_social_directive, ActorDirective, SocialActorSnapshot};
use crate::engine::catalog::PublicCatalog;
use crate::engine::physics::{query_screen_metrics, RoamMode, ScreenMetrics, StepCtx, WindowBarrier};
use crate::engine::poses::CustomPoseStore;
use crate::engine::spine::{find_rig_files, list_cached_rig_keys};
use crate::engine::PetPlayer;
use crate::platform::gfx::{make_role_font, window_dpi_scale, FontRole, GdiTextMask};
use slot::{
    is_active_swarm_status, CompanionRole, CompanionSlot, DesiredSlot,
};

const MAX_PINNED_COMPANIONS: usize = MAX_COMPANIONS;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanionInteraction {
    pub slot_key: String,
    pub pet_id: String,
    pub pet_increment: u64,
}

fn collect_available_ark_models(catalog: &PublicCatalog, rig_cache: &Path) -> Vec<String> {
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

fn compute_desired_slots(
    settings: &PetSettings,
    snap: &SnapshotMetrics,
    available_models: &[String],
) -> Vec<DesiredSlot> {
    let max_pinned = settings
        .swarm_max_companions
        .clamp(1, MAX_PINNED_COMPANIONS as i32) as usize;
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

pub struct CompanionStepCtx<'a> {
    pub dt: f32,
    pub visible: bool,
    pub allow_topmost_assert: bool,
    pub settings: &'a PetSettings,
    pub barriers: &'a [WindowBarrier],
    pub screen: &'a ScreenMetrics,
    pub poses: &'a CustomPoseStore,
    pub personas: &'a PersonaStore,
}

pub struct CompanionManager {
    hinstance: HINSTANCE,
    rig_cache: PathBuf,
    slots: Vec<CompanionSlot>,
    bubble: bubble::SocialBubbleOverlay,
    scratch: GdiTextMask,
    font_badge: HFONT,
    spawn_seq: usize,
    anchor_scr: ScreenMetrics,
    topmost_tick: u32,
    available_ark_models: Option<Vec<String>>,
    cached_catalog_len: usize,
    pair_drop_target: Option<String>,
    pending_pair_drops: Vec<(String, String)>,
    handoff_completed_pets: Vec<String>,
    last_main_center_x: f32,
}

struct SlotStepEnv<'a> {
    ctx: &'a CompanionStepCtx<'a>,
    dt: f32,
    want_ghost: bool,
    force_topmost: bool,
    rig_cache: &'a Path,
    font_badge: HFONT,
}

impl CompanionManager {
    pub fn new(hinstance: HINSTANCE, owner: HWND, rig_cache: PathBuf) -> Self {
        let anchor_scale = window_dpi_scale(owner);
        Self {
            hinstance,
            rig_cache,
            slots: Vec::new(),
            bubble: bubble::SocialBubbleOverlay::new(hinstance),
            scratch: GdiTextMask::new(220, 32),
            font_badge: make_role_font(FontRole::Text, anchor_scale.dp(11), true),
            spawn_seq: 0,
            anchor_scr: query_screen_metrics(1200, 600, true),
            topmost_tick: 0,
            available_ark_models: None,
            cached_catalog_len: 0,
            pair_drop_target: None,
            pending_pair_drops: Vec::new(),
            handoff_completed_pets: Vec::new(),
            last_main_center_x: 600.0,
        }
    }

    fn cached_available_ark_models(&mut self, catalog: &PublicCatalog) -> &[String] {
        if self.available_ark_models.is_none() || self.cached_catalog_len != catalog.by_id.len() {
            self.available_ark_models =
                Some(collect_available_ark_models(catalog, &self.rig_cache));
            self.cached_catalog_len = catalog.by_id.len();
        }
        self.available_ark_models.as_deref().unwrap_or(&[])
    }

    pub fn has_active_motion(&self) -> bool {
        self.slots.iter().any(|s| {
            s.visible_now
                && !s.needs_load
                && ((s.input.dragging && s.input.drag_moved)
                    || s.phys.airborne
                    || s.phys.grab_sway.is_active()
                    || s.handoff.is_some()
                    || !s.particles.is_empty()
                    || s.phys.oneshot_clip.is_some()
                    || s.phys.vx.abs() > 0.1
                    || s.phys.vy.abs() > 0.1)
        })
    }

    pub fn sync_capture_excluded(&mut self, exclude: bool) {
        for slot in &mut self.slots {
            slot.sync_capture_excluded(exclude);
        }
    }

    pub fn set_main_center_x(&mut self, cx: f32) {
        self.last_main_center_x = cx;
    }

    pub fn update_main_drag_pair_target(&mut self, main_center: (f32, f32)) {
        let cands: Vec<handoff::PairCandidate> = self
            .slots
            .iter()
            .filter(|s| s.visible_now && !s.needs_load && !s.hwnd.is_null())
            .map(|s| handoff::PairCandidate {
                actor_id: s.slot_key.clone(),
                center: (s.phys.x + (s.win_w as f32) * 0.5, s.phys.y + (s.win_h as f32) * 0.5),
                is_busy: s.is_swarm_working() || s.handoff.is_some(),
            })
            .collect();
        self.pair_drop_target = handoff::find_pair_drop_target(
            "main",
            main_center,
            &cands,
            handoff::PAIR_DROP_RADIUS_PX,
        );
    }

    pub fn finish_main_pair_drop(&mut self) -> Option<String> {
        for slot in &mut self.slots {
            slot.pair_highlight = false;
        }
        self.pair_drop_target.take()
    }

    pub fn clear_pair_drop_target(&mut self) {
        self.pair_drop_target = None;
    }

    pub fn take_pending_pair_drops(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.pending_pair_drops)
    }

    pub fn take_completed_handoff_pets(&mut self) -> Vec<String> {
        std::mem::take(&mut self.handoff_completed_pets)
    }

    pub fn sync_topmost(&mut self, always_on_top: bool) {
        for slot in &mut self.slots {
            if !slot.hwnd.is_null() && slot.visible_now {
                slot.sync_topmost_flag(always_on_top, true);
            }
        }
        self.bubble.sync_topmost(always_on_top);
    }

    pub fn sync_desired(
        &mut self,
        settings: &PetSettings,
        snap: &SnapshotMetrics,
        catalog: &PublicCatalog,
        _lang: &str,
    ) {
        let _ = self.cached_available_ark_models(catalog);
        let available_models = self.available_ark_models.as_deref().unwrap_or(&[]);
        let desired = compute_desired_slots(settings, snap, available_models);
        let desired_keys: HashSet<&str> = desired.iter().map(|d| d.slot_key.as_str()).collect();

        // Remove stale companion windows cleanly; completed Swarm slots run a ~3.5s handoff first.
        self.slots.retain_mut(|slot| {
            let keep = desired_keys.contains(slot.slot_key.as_str());
            if keep {
                return true;
            }
            if slot.role == CompanionRole::Swarm && slot.visible_now && !slot.hwnd.is_null() {
                if slot.handoff.is_none() {
                    slot.handoff = Some(handoff::SwarmHandoff::new(&slot.badge_label));
                }
                return true;
            }
            slot.destroy_window();
            false
        });

        for d in desired {
            self.upsert_desired_slot(d, settings);
        }
    }

    fn upsert_desired_slot(&mut self, d: DesiredSlot, settings: &PetSettings) {
        if let Some(existing) = self.slots.iter_mut().find(|s| s.slot_key == d.slot_key) {
            if existing.pet_id != d.pet_id {
                existing.pet_id = d.pet_id.clone();
                existing.needs_load = true;
            }
            existing.role = d.role;
            existing.badge_label = d.badge_label;
            existing.swarm_status = d.swarm_status;
            return;
        }
        self.spawn_seq = self.spawn_seq.wrapping_add(1);
        let slot = CompanionSlot::create(
            self.hinstance,
            d,
            settings,
            self.anchor_scr,
            self.spawn_seq,
        );
        self.slots.push(slot);
    }

    fn step_single_slot(
        slot: &mut CompanionSlot,
        env: &SlotStepEnv<'_>,
        scratch: &mut GdiTextMask,
        interactions: &mut Vec<CompanionInteraction>,
    ) {
        let ctx = env.ctx;
        if slot.hwnd.is_null() {
            return;
        }
        slot.ensure_player_loaded(env.rig_cache, ctx.poses);
        let cx = slot.phys.x.round() as i32 + slot.win_w / 2;
        let cy = slot.phys.y.round() as i32 + slot.win_h / 2;
        let is_grabbed = slot.input.dragging && slot.input.drag_moved;
        slot.scr_tick = slot.scr_tick.wrapping_add(1);
        if is_grabbed || !slot.cached_scr.contains_point(cx, cy) || slot.scr_tick.is_multiple_of(60)
        {
            slot.cached_scr = query_screen_metrics(cx, cy, ctx.settings.multi_monitor);
        }
        let slot_scr = slot.cached_scr;
        slot.resize_if_needed(ctx.settings.desktop_size, slot_scr.work_top);
        if !slot.sync_window_flags(
            ctx.visible,
            ctx.settings.always_on_top,
            env.want_ghost,
            env.force_topmost,
        ) {
            return;
        }
        slot.sync_capture_excluded(ctx.settings.capture_exclude_pet);
        slot.drain_input(ctx.personas, interactions);

        let is_swarm_working = slot.is_swarm_working();
        let lock_roam = (is_swarm_working && ctx.settings.swarm_stand_still_when_working)
            || slot.player.is_finishing_action();
        let social_locks_roam = slot
            .social_dir
            .as_ref()
            .is_some_and(|d| d.hold_roam || d.target_x.is_some() || d.clip_override.is_some());
        let social_freezes_walk = slot.social_dir.as_ref().is_some_and(|d| {
            (d.hold_roam || d.clip_override.is_some())
                && d.target_x.is_none()
                && d.roam_mode_hint.is_none()
        });
        if lock_roam || social_freezes_walk || !ctx.settings.free_roam {
            slot.phys.pause_walk();
        }
        let foot_off = slot.foot_offset();
        let phase = if ctx.settings.swarm_sync_main_phase {
            slot.swarm_phase()
        } else {
            "idle"
        };
        slot.phys.step(&StepCtx {
            dt: env.dt,
            win_w: slot.win_w,
            pet_w: slot.pet_size,
            foot_offset: foot_off,
            floor_win_y: slot_scr.work_bottom - foot_off,
            scr: &slot_scr,
            barriers: ctx.barriers,
            free_roam: ctx.settings.free_roam && !lock_roam && !social_locks_roam,
            window_physics: ctx.settings.window_physics,
            is_grabbed,
            phase,
        });
        let drag_idle_ms = slot.input.last_cursor_t.elapsed().as_millis();
        slot.phys.step_grab_sway(env.dt, drag_idle_ms);
        if slot.phys.just_landed && slot.phys.just_landed_impact >= HARD_LANDING_IMPACT_MIN_VEL {
            let dur = slot.player.clip_duration("interact");
            slot.phys.set_oneshot("interact", dur);
        }
        if !is_grabbed {
            slot.phys.clamp_to_screen(&slot_scr, slot.win_w, foot_off);
        }
        slot.render_frame(
            env.dt,
            ctx.settings,
            &slot_scr,
            scratch,
            env.font_badge,
        );
    }

    pub fn step_and_draw(&mut self, ctx: &CompanionStepCtx<'_>) -> Vec<CompanionInteraction> {
        self.anchor_scr = *ctx.screen;
        self.topmost_tick = self.topmost_tick.wrapping_add(1);
        let force_topmost = ctx.allow_topmost_assert
            && ctx.settings.always_on_top
            && self.topmost_tick.is_multiple_of(90);
        let mut interactions = Vec::new();
        let dt = ctx.dt.clamp(0.001, 0.08);
        let want_ghost = if ctx.settings.ghost_mode {
            let alt_down = unsafe { (GetAsyncKeyState(VK_MENU as i32) as u16 & 0x8000) != 0 };
            !alt_down
        } else {
            false
        };
        let env = SlotStepEnv {
            ctx,
            dt,
            want_ghost,
            force_topmost,
            rig_cache: &self.rig_cache,
            font_badge: self.font_badge,
        };

        if !ctx.visible {
            self.bubble.hide();
        }
        let main_cx = self.last_main_center_x;
        let mut handoff_bubble: Option<(i32, i32, String, ScreenMetrics)> = None;
        let mut completed_pets = Vec::new();
        for slot in &mut self.slots {
            slot.pair_highlight = self.pair_drop_target.as_deref() == Some(slot.slot_key.as_str());
            if let Some(ref mut h) = slot.handoff {
                let phase = h.step(dt);
                let scx = slot.phys.x + (slot.win_w as f32) * 0.5;
                match phase {
                    handoff::HandoffPhase::Approaching => {
                        let tx = handoff::SwarmHandoff::target_x_near_main(main_cx, scx, slot.win_w);
                        let dx = tx - slot.phys.x;
                        slot.phys.facing_left = dx < 0.0;
                        slot.phys.x += dx * (dt * 4.5).min(1.0);
                    }
                    handoff::HandoffPhase::Reporting | handoff::HandoffPhase::Fading => {
                        if !h.particle_emitted {
                            h.particle_emitted = true;
                            slot.particles.push(ReactionParticle::new((slot.win_w as f32) * 0.5 - 10.0, 36.0, 1.0, ParticleKind::TechPulse));
                            slot.particles.push(ReactionParticle::new((slot.win_w as f32) * 0.5 + 10.0, 32.0, 1.0, ParticleKind::Sparkle));
                        }
                        if ctx.visible && ctx.settings.show_bubble && handoff_bubble.is_none() {
                            handoff_bubble = Some((scx.round() as i32, slot.last_head_screen_y, h.report_text.clone(), slot.cached_scr));
                        }
                    }
                    handoff::HandoffPhase::Done => {
                        completed_pets.push(slot.pet_id.clone());
                    }
                }
            }
            Self::step_single_slot(slot, &env, &mut self.scratch, &mut interactions);
        }
        self.slots.retain_mut(|slot| {
            let done = slot.handoff.as_ref().is_some_and(|h| h.phase() == handoff::HandoffPhase::Done);
            if done {
                slot.destroy_window();
            }
            !done
        });
        self.handoff_completed_pets.extend(completed_pets);
        if let Some((cx, head_y, txt, scr)) = handoff_bubble {
            self.bubble.show_for_companion(cx, head_y, &txt, &scr, ctx.settings.always_on_top, false);
        }
        interactions
    }

    pub fn collect_social_snapshots(
        &self,
        catalog: &PublicCatalog,
        personas: &PersonaStore,
    ) -> Vec<SocialActorSnapshot> {
        let mut out = Vec::with_capacity(self.slots.len());
        for slot in &self.slots {
            if !slot.visible_now
                || slot.needs_load
                || matches!(slot.player, PetPlayer::None)
                || slot.hwnd.is_null()
            {
                continue;
            }
            let short = slot.pet_id.strip_prefix("ark:").unwrap_or(&slot.pet_id);
            let entry = catalog
                .by_id
                .get(&slot.pet_id)
                .or_else(|| catalog.by_id.get(&format!("ark:{short}")));
            let (display_name, series, rarity) = if let Some(e) = entry {
                let name = if e.name.trim().is_empty() {
                    short.to_string()
                } else {
                    e.name.clone()
                };
                (name, e.series.clone(), e.rarity)
            } else {
                (short.to_string(), String::new(), 4)
            };
            let persona = personas.resolve(&slot.pet_id, &display_name, &series, rarity);
            let (work_left, work_right) = slot
                .phys
                .standing_bar
                .map_or((slot.cached_scr.work_left, slot.cached_scr.work_right), |b| {
                    (b.left, b.right)
                });
            out.push(SocialActorSnapshot {
                actor_id: slot.slot_key.clone(),
                pet_id: slot.pet_id.clone(),
                display_name,
                series,
                rarity,
                persona,
                center_x: slot.phys.x + (slot.win_w as f32) * 0.5,
                foot_y: slot.phys.y + (slot.foot_offset() as f32),
                standing_hwnd: slot.phys.standing_hwnd,
                work_left,
                work_right,
                is_grabbed: slot.input.dragging && slot.input.drag_moved,
                airborne: slot.phys.airborne,
                is_busy: slot.is_swarm_working() || slot.handoff.is_some(),
                just_landed: slot.phys.just_landed,
                recent_pet_combo: slot.recent_pet_combo(),
            });
        }
        out
    }

    pub fn apply_social_directives(
        &mut self,
        dirs: &HashMap<String, ActorDirective>,
        dt: f32,
        visible: bool,
        settings: &PetSettings,
        ghost_dim: bool,
    ) {
        let mut active_bubble: Option<(i32, i32, String, ScreenMetrics)> = None;
        for slot in &mut self.slots {
            if let Some(dir) = dirs.get(&slot.slot_key) {
                let is_grabbed = slot.input.dragging && slot.input.drag_moved;
                if !is_grabbed {
                    let prev_locked = slot
                        .social_dir
                        .as_ref()
                        .is_some_and(|d| d.hold_roam || d.target_x.is_some() || d.clip_override.is_some());
                    let steer_dt = if prev_locked { dt } else { 0.0 };
                    apply_social_directive(
                        &mut slot.phys,
                        &mut slot.particles,
                        dir,
                        slot.win_w,
                        steer_dt,
                        &slot.cached_scr,
                        38.0,
                    );
                }
                let has_bubble = visible && settings.show_bubble && dir.bubble_text.is_some();
                if has_bubble && !slot.bubble_was_visible {
                    slot.raise_topmost_once();
                }
                slot.bubble_was_visible = has_bubble;
                if has_bubble && active_bubble.is_none() {
                    if let Some(ref txt) = dir.bubble_text {
                        let cx = slot.phys.x.round() as i32 + slot.win_w / 2;
                        active_bubble = Some((cx, slot.last_head_screen_y, txt.clone(), slot.cached_scr));
                    }
                }
                slot.social_dir = Some(dir.clone());
            } else {
                slot.bubble_was_visible = false;
                slot.social_dir = None;
            }
        }
        if let Some((cx, head_y, txt, slot_scr)) = active_bubble {
            self.bubble.show_for_companion(
                cx,
                head_y,
                &txt,
                &slot_scr,
                settings.always_on_top,
                ghost_dim,
            );
        } else {
            self.bubble.hide();
        }
    }

    pub fn gather_near(
        &mut self,
        main_x: f32,
        main_bar: Option<WindowBarrier>,
        scr: &ScreenMetrics,
        catalog: &PublicCatalog,
        personas: &PersonaStore,
    ) {
        let use_bar = main_bar.filter(|b| (b.right - b.left) >= 240);
        for (i, slot) in self.slots.iter_mut().enumerate() {
            let tier = (i / 2) as f32;
            let dist = 84.0 + tier * 88.0;
            let sign = if i % 2 == 0 { -1.0 } else { 1.0 };
            let (min_x, max_x, target_y, bar_hwnd, bar_opt) = if let Some(b) = use_bar {
                let lo = b.left as f32;
                let hi = (b.right - slot.win_w).max(b.left) as f32;
                let y = (b.top - slot.foot_offset()).max(scr.work_top) as f32;
                (lo, hi, y, b.hwnd, Some(b))
            } else {
                let lo = scr.work_left as f32;
                let hi = (scr.work_right - slot.win_w).max(scr.work_left) as f32;
                let y = (scr.work_bottom - slot.foot_offset()).max(scr.work_top) as f32;
                (lo, hi, y, 0, None)
            };
            slot.phys.x = (main_x - (slot.win_w as f32) * 0.5 + sign * dist).clamp(min_x, max_x);
            slot.phys.y = target_y;
            slot.phys.vx = 0.0;
            slot.phys.vy = 0.0;
            slot.phys.airborne = false;
            slot.phys.altitude = 0.0;
            slot.phys.standing_hwnd = bar_hwnd;
            slot.phys.standing_bar = bar_opt;
            slot.phys.clear_oneshot();
            slot.phys.set_social_stance(sign > 0.0, RoamMode::Idle, 1.8);
            slot.social_dir = None;
            let (dname, series, rarity) = catalog
                .find_variant(&slot.pet_id)
                .map_or(("", "", 4), |e| (e.name.as_str(), e.series.as_str(), e.rarity));
            let spec = personas.resolve(&slot.pet_id, dname, series, rarity);
            let jitter = (slot.phys.next_rand_f32() - 0.5) * 20.0;
            slot.particles.push(ReactionParticle::new(
                (slot.win_w as f32) * 0.5 + jitter,
                38.0,
                1.0,
                spec.particle,
            ));
        }
    }

    fn build_shuffled_model_pool(&mut self, catalog: &PublicCatalog, main_pet_id: &str) -> Vec<String> {
        let cached = self.cached_available_ark_models(catalog);
        let mut models: Vec<String> = cached.to_vec();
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

        self.spawn_seq = self.spawn_seq.wrapping_add(1);
        let mut seed = 0x9E37_79B9_7F4A_7C15u64
            ^ (self.spawn_seq as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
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

    fn apply_shuffled_models_to_slots(&mut self, models: &[String]) -> usize {
        let mut swarm_idx = 0usize;
        for slot in &mut self.slots {
            if slot.role != CompanionRole::Swarm {
                continue;
            }
            if let Some(new_id) = models.get(swarm_idx) {
                if slot.pet_id != *new_id {
                    slot.pet_id = new_id.clone();
                    slot.needs_load = true;
                }
            }
            swarm_idx += 1;
        }
        swarm_idx
    }

    pub fn shuffle_swarm_models(
        &mut self,
        catalog: &PublicCatalog,
        main_pet_id: &str,
        settings: &mut PetSettings,
    ) -> bool {
        let mut pool = self.build_shuffled_model_pool(catalog, main_pet_id);
        if pool.is_empty() {
            return false;
        }
        if pool.len() > 1 && settings.swarm_pet_models.first() == pool.first() {
            pool.rotate_left(1);
        }
        let target_count = settings.swarm_max_companions.clamp(1, MAX_COMPANIONS as i32) as usize;
        let next_models: Vec<String> = (0..target_count).map(|i| pool[i % pool.len()].clone()).collect();
        let changed = settings.swarm_pet_models != next_models;
        settings.swarm_pet_models = next_models;
        let swarm_idx = self.apply_shuffled_models_to_slots(&settings.swarm_pet_models);
        changed || swarm_idx > 0
    }

    pub fn destroy_all(&mut self) {
        self.bubble.destroy();
        for slot in &mut self.slots {
            slot.destroy_window();
        }
        self.slots.clear();
    }
}

impl Drop for CompanionManager {
    fn drop(&mut self) {
        self.destroy_all();
        unsafe {
            if !self.font_badge.is_null() {
                DeleteObject(self.font_badge as _);
            }
        }
    }
}

#[cfg(test)]
mod tests;
