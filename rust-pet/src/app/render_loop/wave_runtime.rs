//! Live runtime wiring for Wave 3-5 modules (Pomodoro, GSMTC/WASAPI, Voice, 2D Props,
//! Foreground App Profiles, Dev Reactions, AI Banter, and Crash Diagnostics Context).

use std::path::Path;
use std::time::{Duration, Instant};

use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::app::AppState;
use crate::bridges::pet_chat::banter::{BanterContext, BanterDecision, BanterScheduler};
use crate::core::assistant::pomodoro::{PomodoroEvent, PomodoroPhase, PomodoroPreset, PomodoroTimer};
use crate::core::diagnostics::set_crash_context;
use crate::core::persona::ParticleKind;
use crate::core::settings::app_profiles::{effective_dnd, resolve_app_profile, AppProfileOverride};
use crate::core::social_director::apply_social_directive;
use crate::core::social_director::props::{PropReactionState, PropTarget};
use crate::core::telemetry::dev_reactions::{DevReactionKind, DevReactionState};
use crate::platform::desktop_ctl::CaptureRect;
use crate::platform::sys::audio_voice::{list_voice_wavs, VoicePlayer};
use crate::platform::sys::audio_wasapi::WasapiLoopbackMonitor;
use crate::platform::sys::media_gsmtc::{effective_beat_energy, GsmtcMonitor, MediaPlaybackState};
use crate::platform::sys::{is_fullscreen_app_active, play_subtle_chime, query_window_identity};
use crate::ui::overlay::{PropKind, PropManager};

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
    pub(crate) profile_auto_dnd: bool,
    pub(crate) active_profile: AppProfileOverride,
    pub(crate) last_topology_key: String,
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
            last_topology_key: String::new(),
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

#[allow(dead_code)]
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

    fn ensure_pomodoro(&mut self, rt_dir: &Path) -> &mut PomodoroTimer {
        self.pomodoro.get_or_insert_with(|| PomodoroTimer::new(rt_dir))
    }

    fn is_pomodoro_focus(&self) -> bool {
        matches!(self.pomodoro.as_ref().map(PomodoroTimer::phase), Some(PomodoroPhase::Focus { .. }))
    }
}

impl AppState {
    pub(crate) fn effective_meeting_dnd(&self) -> bool {
        effective_dnd(self.is_meeting_dnd(), self.wave_rt.profile_auto_dnd)
    }

    pub(super) fn step_wave_runtime(&mut self, now: Instant, dt: f32, foot_off: i32) {
        self.poll_foreground_app_profile(dt);
        let eff_dnd = self.effective_meeting_dnd();
        self.step_pomodoro_runtime(now, dt, eff_dnd);
        let focus_active = self.wave_rt.is_pomodoro_focus() || self.focus_until.is_some();
        self.wave_rt.voice.set_hard_mute(eff_dnd || focus_active);
        self.step_music_and_wasapi(dt, eff_dnd);
        self.step_props_runtime(dt, foot_off);
        self.step_dev_reactions(dt, eff_dnd);
        self.step_banter_runtime(now, dt, eff_dnd, focus_active);
        self.sync_diagnostics_context();
    }

    fn poll_foreground_app_profile(&mut self, dt: f32) {
        if !self.settings.app_profiles_enabled {
            self.wave_rt.profile_auto_dnd = false;
            self.wave_rt.active_profile = AppProfileOverride::default();
            return;
        }
        self.wave_rt.profile_poll_accum += dt;
        if self.wave_rt.profile_poll_accum < APP_PROFILE_POLL_SECS {
            return;
        }
        self.wave_rt.profile_poll_accum = 0.0;
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_null() || fg == self.hwnd {
            return;
        }
        let (exe, title) = query_window_identity(fg);
        let is_fs = is_fullscreen_app_active(self.hwnd);
        let prof = resolve_app_profile(&exe, &title, is_fs);
        self.wave_rt.profile_auto_dnd = prof.profile_auto_dnd;
        self.wave_rt.active_profile = prof;
    }

    fn step_pomodoro_runtime(&mut self, now: Instant, dt: f32, eff_dnd: bool) {
        let toggled = self.hover_dock.take_pomodoro_toggle_requested();
        let rt_dir = self.rt_dir.clone();
        let (event, ratio, running) = {
            let pomo = self.wave_rt.ensure_pomodoro(&rt_dir);
            if toggled {
                match pomo.phase() {
                    PomodoroPhase::Idle => pomo.start(PomodoroPreset::Focus25Break5),
                    _ => pomo.toggle_pause(),
                }
            }
            let ev = pomo.tick(dt);
            let ratio = pomo.progress_ratio();
            let running = matches!(pomo.phase(), PomodoroPhase::Focus { .. } | PomodoroPhase::Break { .. });
            (ev, ratio, running)
        };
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
        let wavs = list_voice_wavs(&assets_dir, &self.settings.pet_id);
        if wavs.is_empty() {
            return;
        }
        let idx = (self.wave_rt.last_voice_seq as usize) % wavs.len();
        self.wave_rt.last_voice_seq = self.wave_rt.last_voice_seq.wrapping_add(1);
        let _ = self.wave_rt.voice.play_wav(
            &wavs[idx],
            self.settings.voice_volume,
            eff_dnd,
            focus_silent,
        );
    }

    fn step_music_and_wasapi(&mut self, dt: f32, eff_dnd: bool) {
        let music_gate = self.settings.music_react_enabled && !eff_dnd;
        self.wave_rt.gsmtc.set_active(music_gate);
        self.wave_rt.wasapi.sync_gate(
            &self.settings.audio_beat_mode,
            self.settings.music_react_enabled,
            eff_dnd,
        );
        if !music_gate {
            self.wave_rt.music_playing_now = false;
            self.wave_rt.music_note_accum = 0.0;
            return;
        }
        let snap = self.wave_rt.gsmtc.snapshot();
        let energy = effective_beat_energy(
            &snap,
            self.wave_rt.wasapi.beat_energy(),
            self.wave_rt.wasapi.is_active(),
        );
        let playing = snap.state == MediaPlaybackState::Playing || energy >= 0.15;
        self.wave_rt.music_playing_now = playing;
        if playing {
            self.wave_rt.music_note_accum += dt;
            let interval = MUSIC_NOTE_MAX_SECS - (MUSIC_NOTE_MAX_SECS - MUSIC_NOTE_MIN_SECS) * energy;
            if self.wave_rt.music_note_accum >= interval {
                self.wave_rt.music_note_accum = 0.0;
                let px = (self.win_w as f32) * 0.5 + (self.phys.next_rand_f32() - 0.5) * 28.0;
                self.push_pet_particle(px, 72.0, ParticleKind::MusicNote);
            }
        } else {
            self.wave_rt.music_note_accum = 0.0;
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
            let kind = if self.wave_rt.throw_toggle_kind {
                PropKind::OriginitePrime
            } else {
                PropKind::Ball
            };
            self.wave_rt.throw_toggle_kind = !self.wave_rt.throw_toggle_kind;
            let start_x = self.phys.x + (self.win_w as f32) * 0.5;
            let start_y = (self.phys.y + (foot_off as f32) - 48.0).max(work_rect.1 as f32 + 24.0);
            let dir = if self.phys.facing_left { -1.0 } else { 1.0 };
            self.wave_rt.props.spawn(kind, start_x, start_y, dir * 240.0, -320.0);
            self.play_pet_voice_once(self.effective_meeting_dnd(), self.wave_rt.is_pomodoro_focus());
        }

        let had_props = !self.wave_rt.props.is_empty();
        if !had_props {
            return;
        }
        self.wave_rt.props.step_all(dt, work_rect, &self.barriers);
        let bounds = CaptureRect::new(
            work_rect.0,
            work_rect.1,
            (work_rect.2 - work_rect.0).max(1) as u32,
            (work_rect.3 - work_rect.1).max(1) as u32,
        );

        let prop_target = self.wave_rt.props.active_prop().map(|p| PropTarget {
            prop_id: p.id,
            x: p.x,
            foot_y: p.y + p.radius,
            standing_hwnd: 0,
        });
        let actors = self.collect_all_social_actors();
        let mut reactions = self.wave_rt.prop_reactions.evaluate_prop_reaction(&actors, prop_target);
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
                self.wave_rt.props.bounce_back_near(pet_x, pet_y, 72.0);
            }
        }
        self.prts_overlay.set_props(bounds, self.wave_rt.props.props().to_vec());
    }

    fn step_dev_reactions(&mut self, dt: f32, eff_dnd: bool) {
        let ph = self.metrics.phase.as_str();
        let is_running = self.antigravity_open && matches!(ph, "thinking" | "editing" | "running");
        if is_running {
            self.wave_rt.ai_run_secs += dt;
        } else {
            self.wave_rt.ai_run_secs = 0.0;
        }
        let has_err = ph == "error";
        let now_secs = crate::core::assistant::now_epoch_f64();
        let ev = self.wave_rt.dev_reactions.evaluate_dev_reaction(
            &self.metrics.action,
            &self.metrics.bubble,
            has_err,
            self.wave_rt.ai_run_secs,
            eff_dnd,
            now_secs,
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
        self.wave_rt.banter.set_interval_mins(self.settings.banter_interval_mins);
        let ctx = BanterContext {
            pet_id: self.settings.pet_id.clone(),
            context_tag: self.metrics.phase.clone(),
            ai_banter_enabled: self.settings.ai_banter_enabled,
            meeting_dnd: eff_dnd,
            focus_active,
            fullscreen: self.hidden_by_fullscreen,
            offline: !self.antigravity_open,
        };
        if let BanterDecision::UseCached(line) = self.wave_rt.banter.tick(dt, &ctx) {
            if self.settings.show_bubble && self.local_bubble.is_none() {
                self.local_bubble = Some((line, now + Duration::from_secs(5)));
            }
        }
    }

    fn sync_diagnostics_context(&mut self) {
        let mon_cnt = self.scr.monitor_count.max(1);
        let comp_cnt = self.settings.companion_pets.len();
        let key = (self.settings.pet_id.clone(), comp_cnt, mon_cnt);
        if self.wave_rt.last_crash_ctx != key {
            set_crash_context(&key.0, key.1, key.2);
            self.wave_rt.last_crash_ctx = key;
        }
    }
}
