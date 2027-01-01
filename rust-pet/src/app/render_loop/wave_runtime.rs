//! Live runtime wiring for Wave 3-5 modules (Pomodoro, GSMTC/WASAPI, Voice, 2D Props,
//! Foreground App Profiles, Dev Reactions, AI Banter, and Crash Diagnostics Context).

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::app::AppState;
use crate::bridges::pet_chat::banter::{BanterContext, BanterDecision, BanterScheduler};
use crate::core::assistant::pomodoro::{PomodoroEvent, PomodoroTimer};
use crate::core::diagnostics::set_crash_context;
use crate::core::persona::ParticleKind;
use crate::core::settings::app_profiles::{effective_dnd, resolve_app_profile, AppProfileOverride};
use crate::core::telemetry::dev_reactions::{DevReactionEvent, DevReactionKind, DevReactionState};
use crate::engine::physics::WindowBarrier;
use crate::engine::social_director::apply_social_directive;
use crate::engine::social_director::props::{PropReaction, PropReactionState, PropTarget};
use crate::engine::social_director::SocialActorSnapshot;
use crate::platform::desktop_ctl::CaptureRect;
use crate::platform::sys::audio_voice::{list_voice_wavs, VoicePlayer};
use crate::platform::sys::audio_wasapi::WasapiLoopbackMonitor;
use crate::platform::sys::media_gsmtc::{effective_beat_energy, GsmtcMonitor, MediaPlaybackState};
use crate::platform::sys::{cached_fullscreen_app_active, play_subtle_chime, query_window_identity};
use crate::ui::overlay::{AnnotationOverlayHandle, PropKind, PropManager};

const APP_PROFILE_POLL_SECS: f32 = 2.0;
const MUSIC_NOTE_MIN_SECS: f32 = 4.0;
const MUSIC_NOTE_MAX_SECS: f32 = 6.0;

pub(crate) struct WaveRuntime {
    pomodoro: Option<PomodoroTimer>,
    gsmtc: GsmtcMonitor,
    wasapi: WasapiLoopbackMonitor,
    voice: VoicePlayer,
    props: PropManager,
    prop_reactions: PropReactionState,
    dev_reactions: DevReactionState,
    banter: BanterScheduler,
    profile_auto_dnd: bool,
    active_profile: AppProfileOverride,
    profile_poll_accum: f32,
    music_note_accum: f32,
    music_playing_now: bool,
    ai_run_secs: f32,
    throw_toggle_kind: bool,
    last_crash_ctx: (String, usize, usize),
    last_voice_seq: u32,
}

impl Default for WaveRuntime {
    fn default() -> Self {
        Self {
            pomodoro: None,
            gsmtc: GsmtcMonitor::new(),
            wasapi: WasapiLoopbackMonitor::new(),
            voice: VoicePlayer::new(),
            props: PropManager::default(),
            prop_reactions: PropReactionState::default(),
            dev_reactions: DevReactionState::new(),
            banter: BanterScheduler::default(),
            profile_auto_dnd: false,
            active_profile: AppProfileOverride::default(),
            profile_poll_accum: APP_PROFILE_POLL_SECS,
            music_note_accum: 0.0,
            music_playing_now: false,
            ai_run_secs: 0.0,
            throw_toggle_kind: false,
            last_crash_ctx: (String::new(), usize::MAX, usize::MAX),
            last_voice_seq: 0,
        }
    }
}

impl WaveRuntime {
    pub(crate) fn new(rt_dir: &Path) -> Self {
        Self {
            pomodoro: Some(PomodoroTimer::new(rt_dir)),
            ..Self::default()
        }
    }

    /// True while a 2D prop is alive or music beat sync is active (keeps dirty-frame guard awake).
    pub(crate) fn is_live_anim_active(&self) -> bool {
        !self.props.is_empty() || self.music_playing_now || self.wasapi.is_active()
    }

    fn is_pomodoro_focus(&self) -> bool {
        self.pomodoro.as_ref().is_some_and(PomodoroTimer::is_focus)
    }

    fn effective_dnd(&self, meeting_dnd: bool) -> bool {
        effective_dnd(meeting_dnd, self.profile_auto_dnd)
    }

    fn poll_foreground_profile(&mut self, enabled: bool, own_hwnd: HWND, dt: f32) {
        if !enabled {
            self.profile_auto_dnd = false;
            self.active_profile = AppProfileOverride::default();
            return;
        }
        self.profile_poll_accum += dt;
        if self.profile_poll_accum < APP_PROFILE_POLL_SECS {
            return;
        }
        self.profile_poll_accum = 0.0;
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_null() || fg == own_hwnd {
            return;
        }
        let (exe, title) = query_window_identity(fg);
        let is_fs = cached_fullscreen_app_active(own_hwnd);
        let prof = resolve_app_profile(&exe, &title, is_fs);
        self.profile_auto_dnd = prof.profile_auto_dnd;
        self.active_profile = prof;
    }

    /// Advances the Pomodoro timer; returns `(event, ring_ratio, running)`.
    fn step_pomodoro(
        &mut self,
        rt_dir: &Path,
        toggled: bool,
        dt: f32,
    ) -> (Option<PomodoroEvent>, Option<(f32, bool)>, bool) {
        let pomo = self.pomodoro.get_or_insert_with(|| PomodoroTimer::new(rt_dir));
        if toggled {
            pomo.toggle_or_start_default();
        }
        let ev = pomo.tick(dt);
        (ev, pomo.progress_ratio(), pomo.is_running())
    }

    fn play_voice_once(&mut self, assets_dir: &Path, pet_id: &str, volume: u8, eff_dnd: bool, focus_silent: bool) {
        let wavs = list_voice_wavs(assets_dir, pet_id);
        if wavs.is_empty() {
            return;
        }
        let idx = (self.last_voice_seq as usize) % wavs.len();
        self.last_voice_seq = self.last_voice_seq.wrapping_add(1);
        let _ = self.voice.play_wav(&wavs[idx], volume, eff_dnd, focus_silent);
    }

    /// Advances music/WASAPI beat sync; returns `true` when a music-note particle should spawn.
    fn step_music(&mut self, dt: f32, react_enabled: bool, beat_mode: &str, eff_dnd: bool) -> bool {
        let music_gate = react_enabled && !eff_dnd;
        self.gsmtc.set_active(music_gate);
        self.wasapi.sync_gate(beat_mode, react_enabled, eff_dnd);
        if !music_gate {
            self.music_playing_now = false;
            self.music_note_accum = 0.0;
            return false;
        }
        let snap = self.gsmtc.snapshot();
        let energy = effective_beat_energy(&snap, self.wasapi.beat_energy(), self.wasapi.is_active());
        let playing = snap.state == MediaPlaybackState::Playing || energy >= 0.15;
        self.music_playing_now = playing;
        if !playing {
            self.music_note_accum = 0.0;
            return false;
        }
        self.music_note_accum += dt;
        let interval = MUSIC_NOTE_MAX_SECS - (MUSIC_NOTE_MAX_SECS - MUSIC_NOTE_MIN_SECS) * energy;
        if self.music_note_accum >= interval {
            self.music_note_accum = 0.0;
            return true;
        }
        false
    }

    /// Alternates between ball and originite prop on each throw.
    fn throw_prop(&mut self, x: f32, y: f32, dir: f32) {
        let kind = if self.throw_toggle_kind { PropKind::OriginitePrime } else { PropKind::Ball };
        self.throw_toggle_kind = !self.throw_toggle_kind;
        self.props.spawn(kind, x, y, dir * 240.0, -320.0);
    }

    /// Steps live props; returns `false` when none are alive (nothing else to do this frame).
    fn step_props(&mut self, dt: f32, work_rect: (i32, i32, i32, i32), barriers: &[WindowBarrier]) -> bool {
        if self.props.is_empty() {
            return false;
        }
        self.props.step_all(dt, work_rect, barriers);
        true
    }

    fn react_to_props(&mut self, actors: &[SocialActorSnapshot]) -> HashMap<String, PropReaction> {
        let target = self.props.active_prop().map(|p| PropTarget {
            prop_id: p.id,
            x: p.x,
            foot_y: p.y + p.radius,
            standing_hwnd: 0,
        });
        self.prop_reactions.evaluate_prop_reaction(actors, target)
    }

    fn set_voice_hard_mute(&mut self, mute: bool) {
        self.voice.set_hard_mute(mute);
    }

    fn bounce_props_near(&mut self, x: f32, y: f32, reach_px: f32) {
        self.props.bounce_back_near(x, y, reach_px);
    }

    fn push_props_to_overlay(&self, overlay: &AnnotationOverlayHandle, bounds: CaptureRect) {
        self.props.push_to_overlay(overlay, bounds);
    }

    fn step_dev(
        &mut self,
        dt: f32,
        is_running: bool,
        (action, bubble): (&str, &str),
        has_err: bool,
        eff_dnd: bool,
    ) -> Option<DevReactionEvent> {
        if is_running {
            self.ai_run_secs += dt;
        } else {
            self.ai_run_secs = 0.0;
        }
        let now_secs = crate::core::assistant::now_epoch_f64();
        self.dev_reactions
            .evaluate_dev_reaction(action, bubble, has_err, self.ai_run_secs, eff_dnd, now_secs)
    }

    fn step_banter(&mut self, dt: f32, interval_mins: u16, ctx: &BanterContext) -> BanterDecision {
        self.banter.set_interval_mins(interval_mins);
        self.banter.tick(dt, ctx)
    }

    fn sync_crash_context(&mut self, pet_id: &str, companions: usize, monitors: usize) {
        if self.last_crash_ctx.0 != pet_id
            || self.last_crash_ctx.1 != companions
            || self.last_crash_ctx.2 != monitors
        {
            set_crash_context(pet_id, companions, monitors);
            self.last_crash_ctx.0.clear();
            self.last_crash_ctx.0.push_str(pet_id);
            self.last_crash_ctx.1 = companions;
            self.last_crash_ctx.2 = monitors;
        }
    }
}

impl AppState {
    pub(crate) fn effective_meeting_dnd(&self) -> bool {
        self.wave_rt.effective_dnd(self.is_meeting_dnd())
    }

    pub(super) fn step_wave_runtime(&mut self, now: Instant, dt: f32, foot_off: i32) {
        self.wave_rt.poll_foreground_profile(self.settings.app_profiles_enabled, self.hwnd, dt);
        let eff_dnd = self.effective_meeting_dnd();
        self.step_pomodoro_runtime(now, dt, eff_dnd);
        let focus_active = self.wave_rt.is_pomodoro_focus() || self.focus_until.is_some();
        self.wave_rt.set_voice_hard_mute(eff_dnd || focus_active);
        self.step_music_and_wasapi(dt, eff_dnd);
        self.step_props_runtime(dt, foot_off);
        self.step_dev_reactions(dt, eff_dnd);
        self.step_banter_runtime(now, dt, eff_dnd, focus_active);
        self.sync_diagnostics_context();
    }

    fn step_pomodoro_runtime(&mut self, now: Instant, dt: f32, eff_dnd: bool) {
        let toggled = self.hover_dock.take_pomodoro_toggle_requested();
        let (event, ratio, running) = self.wave_rt.step_pomodoro(&self.rt_dir, toggled, dt);
        if ratio.is_some() || self.focus_until.is_none() {
            self.set_pomodoro_ring_snapshot(ratio);
        }
        self.hover_dock.set_pomodoro_active(running);
        if let Some(ev) = event {
            if !eff_dnd {
                let msg = match (ev, self.settings.language.as_str()) {
                    (PomodoroEvent::FocusCompleted, "en") => "Focus complete! Time for a short break.",
                    (PomodoroEvent::FocusCompleted, "zh") => "专注完成！休息一下吧。",
                    (PomodoroEvent::FocusCompleted, _) => "Hoàn thành phiên tập trung! Nghỉ ngơi chút nhé.",
                    (PomodoroEvent::BreakCompleted, "en") => "Break over! Ready for the next round.",
                    (PomodoroEvent::BreakCompleted, "zh") => "休息结束！准备开始下一轮吧。",
                    (PomodoroEvent::BreakCompleted, _) => "Hết giờ nghỉ! Bắt đầu phiên mới nào.",
                };
                self.local_bubble = Some((msg.to_string(), now + Duration::from_secs(5)));
                self.push_pet_particle((self.win_w as f32) * 0.5, 76.0, ParticleKind::Sparkle);
                if self.settings.sound_alert && self.settings.chime_volume > 0 {
                    play_subtle_chime();
                }
                self.play_pet_voice_once(eff_dnd, false);
            }
        }
    }

    fn play_pet_voice_once(&mut self, eff_dnd: bool, focus_silent: bool) {
        if !self.settings.voice_enabled || self.settings.voice_volume == 0 {
            return;
        }
        let assets_dir = self.app_root.join("assets");
        self.wave_rt.play_voice_once(
            &assets_dir,
            &self.settings.pet_id,
            self.settings.voice_volume,
            eff_dnd,
            focus_silent,
        );
    }

    fn step_music_and_wasapi(&mut self, dt: f32, eff_dnd: bool) {
        let emit = self.wave_rt.step_music(
            dt,
            self.settings.music_react_enabled,
            &self.settings.audio_beat_mode,
            eff_dnd,
        );
        if emit {
            let px = (self.win_w as f32) * 0.5 + (self.phys.next_rand_f32() - 0.5) * 28.0;
            self.push_pet_particle(px, 72.0, ParticleKind::MusicNote);
        }
    }

    fn step_props_runtime(&mut self, dt: f32, foot_off: i32) {
        let work_rect = (
            self.scr.work_left,
            self.scr.work_top,
            self.scr.work_right,
            self.scr.work_bottom,
        );
        if self.hover_dock.take_throw_prop_requested() {
            let start_x = self.phys.x + (self.win_w as f32) * 0.5;
            let start_y = (self.phys.y + (foot_off as f32) - 48.0).max(work_rect.1 as f32 + 24.0);
            let dir = if self.phys.facing_left { -1.0 } else { 1.0 };
            self.wave_rt.throw_prop(start_x, start_y, dir);
            self.play_pet_voice_once(self.effective_meeting_dnd(), self.wave_rt.is_pomodoro_focus());
        }

        if !self.wave_rt.step_props(dt, work_rect, &self.barriers) {
            return;
        }
        let bounds = CaptureRect::new(
            work_rect.0,
            work_rect.1,
            (work_rect.2 - work_rect.0).max(1) as u32,
            (work_rect.3 - work_rect.1).max(1) as u32,
        );

        let actors = self.collect_all_social_actors();
        let mut reactions = self.wave_rt.react_to_props(&actors);
        if let Some(main_rx) = reactions.remove("main") {
            if !(self.dragging && self.drag_moved) {
                apply_social_directive(
                    &mut self.phys,
                    &mut self.particles,
                    &main_rx.directive,
                    self.win_w,
                    dt,
                    &self.scr,
                    76.0,
                );
            }
            if main_rx.bounce_prop {
                let pet_x = self.phys.x + (self.win_w as f32) * 0.5;
                let pet_y = self.phys.y + foot_off as f32 - 20.0;
                self.wave_rt.bounce_props_near(pet_x, pet_y, 72.0);
            }
        }
        self.wave_rt.push_props_to_overlay(&self.prts_overlay, bounds);
    }

    fn step_dev_reactions(&mut self, dt: f32, eff_dnd: bool) {
        let ph = self.metrics.phase.as_str();
        let is_running = self.antigravity_open && matches!(ph, "thinking" | "editing" | "running");
        let has_err = ph == "error";
        let ev = self.wave_rt.step_dev(
            dt,
            is_running,
            (&self.metrics.action, &self.metrics.bubble),
            has_err,
            eff_dnd,
        );
        if let Some(ev) = ev {
            match ev.kind {
                DevReactionKind::BuildPass => {
                    self.push_pet_particle((self.win_w as f32) * 0.5, 74.0, ParticleKind::Sparkle);
                }
                DevReactionKind::BuildFail => {
                    self.push_pet_particle((self.win_w as f32) * 0.5, 74.0, ParticleKind::SweatDrop);
                }
                DevReactionKind::LongAiRun => {
                    self.apply_dev_reaction_hud_hint(true);
                }
            }
            if let Some(bub) = ev.bubble {
                self.local_bubble = Some((bub, Instant::now() + Duration::from_secs(4)));
            }
        }
    }

    fn step_banter_runtime(&mut self, now: Instant, dt: f32, eff_dnd: bool, focus_active: bool) {
        let ctx = BanterContext {
            pet_id: self.settings.pet_id.clone(),
            context_tag: self.metrics.phase.clone(),
            ai_banter_enabled: self.settings.ai_banter_enabled,
            meeting_dnd: eff_dnd,
            focus_active,
            fullscreen: self.hidden_by_fullscreen,
            offline: !self.antigravity_open,
        };
        if let BanterDecision::UseCached(line) =
            self.wave_rt.step_banter(dt, self.settings.banter_interval_mins, &ctx)
        {
            if self.settings.show_bubble && self.local_bubble.is_none() {
                self.local_bubble = Some((line, now + Duration::from_secs(5)));
            }
        }
    }

    fn sync_diagnostics_context(&mut self) {
        let mon_cnt = self.scr.monitor_count.max(1);
        let comp_cnt = self.settings.companion_pets.len();
        self.wave_rt.sync_crash_context(&self.settings.pet_id, comp_cnt, mon_cnt);
    }
}
