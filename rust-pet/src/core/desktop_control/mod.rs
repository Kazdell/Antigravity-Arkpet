//! Desktop control core: session FSM, safety gate, semantic actions, owner thread.

pub mod compound;
pub mod gate;
pub mod reflex_engine;
pub mod reflex_policy;
pub(crate) mod owner;
pub mod semantic;
pub mod state;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

pub use self::semantic::SemanticPlatform;
pub use self::state::*;
use self::gate::RepeatGuard;
use self::owner::{sampler_loop, Cmd, Inner, Owner, Shared};
use crate::platform::desktop_ctl::dpi::{self, PhysicalPixels};
use crate::platform::desktop_ctl::input::{self, TakeoverSampler, TakeoverSignal};
use crate::platform::desktop_ctl::CaptureRect;

pub trait OverlaySink: Send + Sync {
    fn show(&self, bounds: CaptureRect, shapes: &[OverlayShape], ttl_ms: u64);
    fn clear(&self);
    fn set_hidden_for_capture(&self, hidden: bool);
}

pub trait ApprovalPrompter: Send + Sync {
    /// `Ok(())` = approved; `Err(reason)` = denied.
    /// Implementations must return promptly (as `Err`) once `cancel` becomes true.
    fn request_approval(&self, summary: &str, detail: &str, target: &str, cancel: &AtomicBool) -> Result<(), String>;
}

pub trait TakeoverSource: Send {
    fn poll(&mut self, deadband_px: f64, bot_busy: bool) -> TakeoverSignal;
    fn sync(&mut self);
    /// Called when the session resumes from Paused/Reviewing; defaults to `sync`.
    fn resume(&mut self) {
        self.sync();
    }
    /// True while the foreground window is Gemini or this app (user clicks there are not takeover).
    fn is_exempt_foreground(&self) -> bool {
        false
    }
}

pub trait DesktopBackend: Send {
    fn perform(&mut self, action: &DesktopAction, bounds: CaptureRect, cancel: &AtomicBool) -> Result<(), String>;
    fn active_hwnd(&mut self) -> Option<isize>;
    fn semantic_platform(&mut self) -> &mut dyn SemanticPlatform;
    fn takeover_source(&self) -> Box<dyn TakeoverSource>;
    fn releaser(&self) -> Arc<dyn Fn() + Send + Sync>;
}

#[derive(Default)]
pub struct Win32Backend {
    sys: semantic::SystemPlatform,
}

struct Win32Takeover(TakeoverSampler);

impl TakeoverSource for Win32Takeover {
    fn poll(&mut self, deadband_px: f64, bot_busy: bool) -> TakeoverSignal {
        self.0.poll(deadband_px, bot_busy)
    }
    fn sync(&mut self) {
        self.0.sync_bot_cursor();
    }
    fn resume(&mut self) {
        self.0.sync_tick();
    }
    fn is_exempt_foreground(&self) -> bool {
        crate::platform::desktop_ctl::windows::active_window_info().is_some_and(|w| w.is_gemini || w.pid == std::process::id())
    }
}

fn to_px(bounds: CaptureRect, x: f64, y: f64) -> Result<(i32, i32), String> {
    dpi::norm_to_physical_px(bounds, x, y).map_err(|e| e.to_string())
}

fn perform_win32(action: &DesktopAction, b: CaptureRect, cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        return Err("cancelled".into());
    }
    let _dpi = PhysicalPixels::enter().map_err(|e| e.to_string())?;
    let res = match action {
        DesktopAction::Move { x, y } => {
            let (px, py) = to_px(b, *x, *y)?;
            input::move_to(px, py)
        }
        DesktopAction::Click { x, y, button, count } => {
            let (px, py) = to_px(b, *x, *y)?;
            input::click_at(px, py, *button, *count)
        }
        DesktopAction::Drag { from_x, from_y, to_x, to_y } => {
            let (x0, y0) = to_px(b, *from_x, *from_y)?;
            let (x1, y1) = to_px(b, *to_x, *to_y)?;
            input::drag(x0, y0, x1, y1)
        }
        DesktopAction::Scroll { x, y, delta } => {
            let (px, py) = to_px(b, *x, *y)?;
            input::scroll_at(px, py, *delta)
        }
        DesktopAction::Key { chord } => input::key_chord(chord),
        DesktopAction::Text { text } => input::type_unicode_text_cancellable(text, cancel),
        DesktopAction::Wait { ms } => {
            // 25ms steps so pause/stop/shutdown abort promptly; hard cap 5s.
            let deadline = std::time::Instant::now() + Duration::from_millis((*ms).min(5_000));
            while std::time::Instant::now() < deadline {
                if cancel.load(Ordering::Acquire) {
                    return Err("cancelled".into());
                }
                std::thread::sleep(Duration::from_millis(25).min(deadline.saturating_duration_since(std::time::Instant::now())));
            }
            Ok(())
        }
    };
    res.map_err(|e| e.to_string())
}

impl DesktopBackend for Win32Backend {
    fn perform(&mut self, action: &DesktopAction, bounds: CaptureRect, cancel: &AtomicBool) -> Result<(), String> {
        perform_win32(action, bounds, cancel)
    }
    fn active_hwnd(&mut self) -> Option<isize> {
        crate::platform::desktop_ctl::windows::active_window_info().map(|w| w.hwnd)
    }
    fn semantic_platform(&mut self) -> &mut dyn SemanticPlatform {
        &mut self.sys
    }
    fn takeover_source(&self) -> Box<dyn TakeoverSource> {
        Box::new(Win32Takeover(TakeoverSampler::reset()))
    }
    fn releaser(&self) -> Arc<dyn Fn() + Send + Sync> {
        Arc::new(input::release_all_inputs)
    }
}

pub struct DesktopController {
    shared: Arc<Shared>,
    tx: Sender<Cmd>,
    prompter: Arc<dyn ApprovalPrompter>,
    threads: Vec<JoinHandle<()>>,
}

impl DesktopController {
    pub fn new(
        backend: Box<dyn DesktopBackend>,
        overlay: Arc<dyn OverlaySink>,
        prompter: Arc<dyn ApprovalPrompter>,
        cfg: ControlConfig,
    ) -> Self {
        let inner = Inner {
            state: SessionState::Ready,
            remote_enabled: cfg.remote_enabled,
            session_id: String::new(),
            generation_id: 0,
            scene_revision: 0,
            observation_id: None,
            last_seq: 0,
            actions_done: 0,
            last_observed_bounds: None,
            expected_hwnd: None,
            pause_reason: None,
        };
        let shared = Arc::new(Shared {
            inner: Mutex::new(inner),
            cv: Condvar::new(),
            busy: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            overlay_hide_depth: AtomicUsize::new(0),
            next_seq: AtomicU64::new(0),
            overlay,
            release: backend.releaser(),
            cfg,
        });
        let src = backend.takeover_source();
        let owner = Owner {
            shared: shared.clone(),
            backend,
            prompter: prompter.clone(),
            guard: RepeatGuard::default(),
            guard_revision: 0,
        };
        let (tx, rx) = mpsc::channel();
        let sh = shared.clone();
        let threads = vec![
            std::thread::spawn(move || owner.run(rx)),
            std::thread::spawn(move || sampler_loop(sh, src)),
        ];
        Self { shared, tx, prompter, threads }
    }

    /// Atomic: identity fields are written and `cancel` cleared before `Running` is visible.
    #[cfg(test)]
    pub fn begin_session(&self, session_id: &str, generation_id: u64) -> Result<(), ControlError> {
        self.shared.begin(session_id, generation_id)
    }

    /// Atomically transitions Ready|Stopped -> Running with an incremented `generation_id`.
    pub fn begin_next_session(&self, session_id: &str) -> Result<u64, ControlError> {
        self.shared.begin_next(session_id)
    }

    /// Atomically allocates the next monotonic envelope sequence number.
    pub fn alloc_seq(&self) -> u64 {
        self.shared.next_seq.fetch_add(1, Ordering::AcqRel).saturating_add(1)
    }

    /// Test helper: records a fresh observation without server-side context.
    #[cfg(test)]
    pub fn advance_scene(&self, scene_revision: u64, observation_id: Option<u64>) {
        let mut g = self.shared.lock();
        g.scene_revision = scene_revision;
        g.observation_id = observation_id;
        g.last_observed_bounds = None;
        g.expected_hwnd = None;
    }

    /// Records an observation with server-owned bounds/window; later envelopes must match them
    /// and carry `observation_id` (+ `expected_hwnd` when one is recorded).
    #[cfg(test)]
    pub fn advance_scene_ctx(&self, rev: u64, obs_id: u64, bounds: CaptureRect, hwnd: Option<isize>) {
        let mut g = self.shared.lock();
        g.scene_revision = rev;
        g.observation_id = Some(obs_id);
        g.last_observed_bounds = Some(bounds);
        g.expected_hwnd = hwnd;
    }

    /// Atomically increments `scene_revision` and `observation_id` under the controller lock.
    pub fn next_scene_ctx(&self, bounds: CaptureRect, hwnd: Option<isize>) -> ControlStatus {
        let mut g = self.shared.lock();
        g.scene_revision = g.scene_revision.saturating_add(1);
        g.observation_id = Some(g.observation_id.unwrap_or(0).saturating_add(1));
        g.last_observed_bounds = Some(bounds);
        g.expected_hwnd = hwnd;
        ControlStatus {
            state: g.state,
            remote_enabled: g.remote_enabled,
            session_id: g.session_id.clone(),
            generation_id: g.generation_id,
            scene_revision: g.scene_revision,
            observation_id: g.observation_id,
            last_seq: g.last_seq,
            actions_done: g.actions_done,
            pause_reason: g.pause_reason.clone(),
        }
    }

    pub fn expected_hwnd(&self) -> Option<isize> {
        self.shared.lock().expected_hwnd
    }

    pub fn last_observed_bounds(&self) -> Option<CaptureRect> {
        self.shared.lock().last_observed_bounds
    }

    /// True once cancel or shutdown has been signalled (polled by compound waits on every tick).
    pub fn is_cancelled(&self) -> bool {
        self.shared.cancel.load(Ordering::Acquire) || self.shared.shutdown.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub fn is_busy(&self) -> bool {
        self.shared.busy.load(Ordering::SeqCst)
    }
    pub fn pause(&self) -> Result<(), ControlError> {
        self.pause_with_reason("user_paused")
    }

    pub fn pause_with_reason(&self, reason: &str) -> Result<(), ControlError> {
        self.shared.transition_reason(None, SessionState::Paused, Some(reason))
    }

    pub fn resume(&self) -> Result<(), ControlError> {
        self.shared.transition(SessionState::Running)
    }

    /// Remote-safe resume: only from `Paused`, and only after the user approves.
    pub fn resume_with_approval(&self) -> Result<(), ControlError> {
        let state = self.shared.lock().state;
        if state != SessionState::Paused {
            return Err(ControlError::BadState(state));
        }
        self.prompter
            .request_approval("Resume desktop control", "Agent requests to resume after takeover/pause", "session", &self.shared.shutdown)
            .map_err(ControlError::ApprovalDenied)?;
        self.shared.transition_from(Some(SessionState::Paused), SessionState::Running)
    }

    #[cfg(test)]
    pub fn review(&self) -> Result<(), ControlError> {
        self.shared.transition(SessionState::Reviewing)
    }

    pub fn stop(&self) -> Result<(), ControlError> {
        match self.shared.transition(SessionState::Stopped) {
            Err(ControlError::BadState(SessionState::Stopped)) => Ok(()),
            other => other,
        }
    }

    pub fn reset(&self) -> Result<(), ControlError> {
        self.shared.transition(SessionState::Ready)
    }

    /// Disabling remote control stops any active session immediately.
    pub fn set_remote_enabled(&self, enabled: bool) {
        self.shared.lock().remote_enabled = enabled;
        if !enabled {
            let _ = self.stop();
        }
    }

    pub fn status(&self) -> ControlStatus {
        let g = self.shared.lock();
        ControlStatus {
            state: g.state,
            remote_enabled: g.remote_enabled,
            session_id: g.session_id.clone(),
            generation_id: g.generation_id,
            scene_revision: g.scene_revision,
            observation_id: g.observation_id,
            last_seq: g.last_seq,
            actions_done: g.actions_done,
            pause_reason: g.pause_reason.clone(),
        }
    }

    pub fn execute(&self, env: SceneEnvelope, action: DesktopAction) -> Result<ActionReceipt, ControlError> {
        self.round_trip(|reply| Cmd::Action(env, action, reply))
    }

    pub fn execute_semantic(&self, env: SceneEnvelope, action: SemanticAction) -> Result<ActionReceipt, ControlError> {
        self.round_trip(|reply| Cmd::Semantic(env, action, reply))
    }

    fn round_trip(&self, make: impl FnOnce(owner::Reply) -> Cmd) -> Result<ActionReceipt, ControlError> {
        let (rtx, rrx) = mpsc::channel();
        self.tx.send(make(rtx)).map_err(|_| ControlError::Closed)?;
        rrx.recv().map_err(|_| ControlError::Closed)?
    }

    pub fn show_overlay(&self, env: &SceneEnvelope, shapes: &[OverlayShape], ttl_ms: u64) -> Result<(), ControlError> {
        self.check_overlay_fence(env)?;
        self.shared.overlay.show(env.monitor_bounds, shapes, ttl_ms);
        Ok(())
    }

    /// Shows a local UI preview overlay directly on `bounds` without requiring an active MCP session.
    pub fn show_preview_overlay(&self, bounds: CaptureRect, shapes: &[OverlayShape], ttl_ms: u64) {
        self.shared.overlay.show(bounds, shapes, ttl_ms);
    }

    fn check_overlay_fence(&self, env: &SceneEnvelope) -> Result<(), ControlError> {
        let g = self.shared.lock();
        if !g.remote_enabled {
            return Err(ControlError::RemoteDisabled);
        }
        if g.session_id != env.session_id || g.generation_id != env.generation_id || g.scene_revision != env.scene_revision {
            return Err(ControlError::StaleScene("overlay on stale scene".into()));
        }
        Ok(())
    }

    pub fn clear_overlay(&self) {
        self.shared.overlay.clear();
    }

    pub fn set_overlay_hidden_for_capture(&self, hidden: bool) {
        if hidden {
            if self.shared.overlay_hide_depth.fetch_add(1, Ordering::AcqRel) == 0 {
                self.shared.overlay.set_hidden_for_capture(true);
            }
        } else if self
            .shared
            .overlay_hide_depth
            .try_update(Ordering::AcqRel, Ordering::Acquire, |d| (d > 0).then_some(d - 1))
            == Ok(1)
        {
            self.shared.overlay.set_hidden_for_capture(false);
        }
    }

    #[cfg(test)]
    pub fn overlay_hide_depth(&self) -> usize {
        self.shared.overlay_hide_depth.load(Ordering::Acquire)
    }
}

impl Drop for DesktopController {
    fn drop(&mut self) {
        // Flags first so a pending approval / Wait / Text aborts instead of hanging `join`.
        self.shared.shutdown.store(true, Ordering::SeqCst);
        self.shared.cancel.store(true, Ordering::SeqCst);
        let _ = self.tx.send(Cmd::Shutdown);
        drop(self.shared.lock()); // order the flag before the condvar wakeup
        self.shared.cv.notify_all();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        (self.shared.release)();
        self.shared.overlay.clear();
    }
}
