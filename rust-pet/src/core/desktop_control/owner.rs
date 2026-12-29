//! Owner thread (serial command executor) and takeover sampler thread.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::gate::{classify_action_safety, classify_semantic_safety, RepeatGuard, Safety};
use super::semantic::{execute_semantic_ctx, SemanticCtx};
use super::state::*;
use super::{ApprovalPrompter, DesktopBackend, OverlaySink, TakeoverSource};
use crate::platform::desktop_ctl::input::{self, TakeoverSignal};
use crate::platform::desktop_ctl::CaptureRect;

pub(crate) type Reply = Sender<Result<ActionReceipt, ControlError>>;

pub(crate) enum Cmd {
    Action(SceneEnvelope, DesktopAction, Reply),
    Semantic(SceneEnvelope, SemanticAction, Reply),
    Shutdown,
}

pub(crate) struct Inner {
    pub state: SessionState,
    pub remote_enabled: bool,
    pub session_id: String,
    pub generation_id: u64,
    pub scene_revision: u64,
    pub observation_id: Option<u64>,
    pub last_seq: u64,
    pub actions_done: u64,
    /// Server-authoritative monitor bounds of the last observation (set by `advance_scene_ctx`).
    pub last_observed_bounds: Option<CaptureRect>,
    /// Server-authoritative window the last observation was taken of.
    pub expected_hwnd: Option<isize>,
    /// Why the session left Running (Paused/Stopped); cleared on egin/resume.
    pub pause_reason: Option<String>,
}

pub(crate) struct Shared {
    pub inner: Mutex<Inner>,
    pub cv: Condvar,
    pub busy: AtomicBool,
    pub shutdown: AtomicBool,
    /// Aborts in-flight actions/approvals; set on Paused/Stopped/Reviewing and on shutdown.
    pub cancel: AtomicBool,
    pub overlay_hide_depth: AtomicUsize,
    pub next_seq: AtomicU64,
    pub overlay: Arc<dyn OverlaySink>,
    pub release: Arc<dyn Fn() + Send + Sync>,
    pub cfg: ControlConfig,
}

impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Validated FSM transition; quiescent targets release inputs and clear the overlay.
    pub fn transition(&self, to: SessionState) -> Result<(), ControlError> {
        self.transition_from(None, to)
    }

    /// Like `transition`, but when `from` is set the current state must equal it.
    pub fn transition_from(&self, from: Option<SessionState>, to: SessionState) -> Result<(), ControlError> {
        self.transition_reason(from, to, None)
    }

    /// Transition recording the reason for Paused/Stopped (defaults to paused/stopped).
    pub fn transition_reason(&self, from: Option<SessionState>, to: SessionState, reason: Option<&str>) -> Result<(), ControlError> {
        {
            let mut g = self.lock();
            if from.is_some_and(|f| f != g.state) || !g.state.can_transition(to) {
                return Err(ControlError::BadState(g.state));
            }
            // Cancel flag and state change under one lock so a resumed action never sees a stale flag.
            // Reviewing (approval card open) must not cancel: the prompt itself runs in that state.
            match to {
                SessionState::Running => self.cancel.store(false, Ordering::SeqCst),
                SessionState::Paused | SessionState::Stopped => self.cancel.store(true, Ordering::SeqCst),
                _ => {}
            }
            match to {
                SessionState::Running | SessionState::Ready => g.pause_reason = None,
                SessionState::Paused => g.pause_reason = Some(reason.unwrap_or("paused").to_string()),
                SessionState::Stopped => g.pause_reason = Some(reason.unwrap_or("stopped").to_string()),
                SessionState::Reviewing => {}
            }
            g.state = to;
        }
        self.cv.notify_all();
        if to.is_quiescent() {
            (self.release)();
        }
        // Keep the highlight visible while the user reads the approval card (Reviewing).
        if matches!(to, SessionState::Paused | SessionState::Stopped) {
            self.overlay.clear();
        }
        Ok(())
    }

    /// Starts a session atomically: all identity fields are written before `Running` becomes visible.
    #[cfg(test)]
    pub fn begin(&self, session_id: &str, generation_id: u64) -> Result<(), ControlError> {
        {
            let mut g = self.lock();
            if !g.state.can_transition(SessionState::Running) {
                return Err(ControlError::BadState(g.state));
            }
            g.session_id = session_id.to_string();
            g.generation_id = generation_id;
            g.scene_revision = 0;
            g.observation_id = None;
            g.last_seq = 0;
            g.last_observed_bounds = None;
            g.expected_hwnd = None;
            g.pause_reason = None;
            self.next_seq.store(0, Ordering::Release);
            self.cancel.store(false, Ordering::SeqCst);
            g.state = SessionState::Running;
        }
        self.cv.notify_all();
        Ok(())
    }

    /// Atomically starts a new session, incrementing `generation_id` under the same lock.
    pub fn begin_next(&self, session_id: &str) -> Result<u64, ControlError> {
        let generation_id = {
            let mut g = self.lock();
            if !g.remote_enabled {
                return Err(ControlError::RemoteDisabled);
            }
            match g.state {
                SessionState::Ready | SessionState::Stopped => {}
                other => return Err(ControlError::BadState(other)),
            }
            let next_gen = g.generation_id.saturating_add(1);
            g.session_id = session_id.to_string();
            g.generation_id = next_gen;
            g.scene_revision = 0;
            g.observation_id = None;
            g.last_seq = 0;
            g.last_observed_bounds = None;
            g.expected_hwnd = None;
            g.pause_reason = None;
            self.next_seq.store(0, Ordering::Release);
            self.cancel.store(false, Ordering::SeqCst);
            g.state = SessionState::Running;
            next_gen
        };
        self.cv.notify_all();
        Ok(generation_id)
    }

    /// Blocks on the condvar until `Running`; returns false on shutdown.
    fn wait_running(&self) -> bool {
        let mut g = self.lock();
        loop {
            if self.shutdown.load(Ordering::SeqCst) {
                return false;
            }
            if g.state == SessionState::Running {
                return true;
            }
            g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Inner {
    /// Gate for every command: remote toggle, FSM state, then the staleness fence.
    /// `first` = initial admission (consumes `seq`); re-checks after approval pass `false`.
    /// Returns the bounds to act on (server-authoritative when an observation context exists).
    pub fn admit(&mut self, env: &SceneEnvelope, first: bool) -> Result<CaptureRect, ControlError> {
        if !self.remote_enabled {
            return Err(ControlError::RemoteDisabled);
        }
        if self.state != SessionState::Running {
            return Err(ControlError::BadState(self.state));
        }
        self.check_fence(env, first)?;
        let mut bounds = env.monitor_bounds;
        if let Some(server) = self.last_observed_bounds {
            if env.observation_id.is_none() {
                return Err(ControlError::StaleScene("observation_id required".into()));
            }
            if self.expected_hwnd.is_some() && env.expected_hwnd != self.expected_hwnd {
                return Err(ControlError::StaleScene("expected_hwnd mismatch or missing".into()));
            }
            if env.monitor_bounds != server {
                return Err(ControlError::StaleScene("monitor bounds mismatch".into()));
            }
            bounds = server;
        }
        if first {
            self.last_seq = env.seq;
        }
        Ok(bounds)
    }

    fn check_fence(&self, env: &SceneEnvelope, check_seq: bool) -> Result<(), ControlError> {
        let stale = |m: &str| Err(ControlError::StaleScene(m.to_string()));
        if env.session_id != self.session_id || env.generation_id != self.generation_id {
            return stale("session/generation mismatch");
        }
        if env.scene_revision != self.scene_revision {
            return stale("scene revision changed");
        }
        if env.observation_id.is_some() && env.observation_id != self.observation_id {
            return stale("observation superseded");
        }
        if check_seq && env.seq <= self.last_seq {
            return stale("non-monotonic seq");
        }
        Ok(())
    }
}

/// RAII busy marker (panic-safe): updates the shared flag and the input-layer flag together.
pub(crate) struct BusyGuard(Arc<Shared>);

impl BusyGuard {
    fn new(shared: &Arc<Shared>) -> Self {
        shared.busy.store(true, Ordering::SeqCst);
        input::set_bot_busy(true);
        Self(shared.clone())
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        input::set_bot_busy(false);
        self.0.busy.store(false, Ordering::SeqCst);
    }
}

pub(crate) struct Owner {
    pub shared: Arc<Shared>,
    pub backend: Box<dyn DesktopBackend>,
    pub prompter: Arc<dyn ApprovalPrompter>,
    pub guard: RepeatGuard,
    pub guard_revision: u64,
}

impl Owner {
    pub fn run(mut self, rx: Receiver<Cmd>) {
        while let Ok(cmd) = rx.recv() {
            if self.shared.shutdown.load(Ordering::SeqCst) {
                break;
            }
            let (reply, result) = match cmd {
                Cmd::Shutdown => break,
                Cmd::Action(env, a, r) => (r, self.guarded(|o| o.do_action(&env, &a))),
                Cmd::Semantic(env, a, r) => (r, self.guarded(|o| o.do_semantic(&env, &a))),
            };
            let _ = reply.send(result);
        }
        (self.shared.release)();
    }

    /// Marks the bot busy so the takeover sampler ignores self-inflicted input.
    fn guarded<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let _busy = BusyGuard::new(&self.shared);
        f(self)
    }

    fn cancelled(&self) -> bool {
        self.shared.cancel.load(Ordering::Acquire)
    }

    fn admit(&mut self, env: &SceneEnvelope, check_hwnd: bool, first: bool) -> Result<CaptureRect, ControlError> {
        let bounds = self.shared.lock().admit(env, first)?;
        if check_hwnd && env.expected_hwnd.is_some() && env.expected_hwnd != self.backend.active_hwnd() {
            return Err(ControlError::StaleScene("active window changed".into()));
        }
        Ok(bounds)
    }

    /// Returns `Ok(true)` when a user approval was obtained (caller must re-admit: state may have changed).
    fn approve(&self, safety: Safety) -> Result<bool, ControlError> {
        match safety {
            Safety::Allow => Ok(false),
            Safety::Block(m) => Err(ControlError::Blocked(m)),
            Safety::RequireApproval { summary, detail, target } => {
                // Running -> Reviewing disarms takeover sampling while the user reads/clicks the card.
                self.shared.transition_from(Some(SessionState::Running), SessionState::Reviewing)?;
                if let Some(bounds) = self.shared.lock().last_observed_bounds {
                    let msg = format!("Desktop Control Review: {summary}");
                    let banner = OverlayShape::Label { x: 0.02, y: 0.02, text: msg.chars().take(80).collect() };
                    self.shared.overlay.show(bounds, &[banner], 25_000);
                }
                let res = self.prompter.request_approval(&summary, &detail, &target, &self.shared.cancel);
                let cancelled = self.cancelled();
                self.shared.overlay.clear();
                match res {
                    Ok(()) if !cancelled => {
                        // Fails (BadState) if the user paused/stopped during review.
                        self.shared.transition_from(Some(SessionState::Reviewing), SessionState::Running)?;
                        Ok(true)
                    }
                    other => {
                        let _ = self.shared.transition_from(Some(SessionState::Reviewing), SessionState::Paused);
                        if cancelled {
                            Err(ControlError::Cancelled)
                        } else {
                            Err(ControlError::ApprovalDenied(other.err().unwrap_or_default()))
                        }
                    }
                }
            }
        }
    }

    fn receipt(&self, env: &SceneEnvelope, detail: String) -> ActionReceipt {
        let mut g = self.shared.lock();
        g.actions_done += 1;
        ActionReceipt { seq: env.seq, detail, state: g.state }
    }

    fn do_action(&mut self, env: &SceneEnvelope, action: &DesktopAction) -> Result<ActionReceipt, ControlError> {
        let check_hwnd = !matches!(action, DesktopAction::Wait { .. });
        let mut bounds = self.admit(env, check_hwnd, true)?;
        if self.approve(classify_action_safety(action))? {
            bounds = self.admit(env, check_hwnd, false)?;
        }
        if self.cancelled() {
            return Err(ControlError::Cancelled);
        }
        if self.guard_revision != env.scene_revision {
            self.guard.reset();
            self.guard_revision = env.scene_revision;
        }
        self.guard.check(action).map_err(ControlError::RepeatBlocked)?;
        if let Some((shapes, ttl)) = overlay_for_action(action) {
            self.shared.overlay.show(bounds, &shapes, ttl);
        }
        let res = self.backend.perform(action, bounds, &self.shared.cancel);
        if self.cancelled() && res.is_err() {
            return Err(ControlError::Cancelled);
        }
        res.map_err(ControlError::Backend)?;
        if matches!(action, DesktopAction::Click { .. }) {
            let active = self.backend.active_hwnd();
            self.shared.lock().expected_hwnd = active;
        }
        Ok(self.receipt(env, "ok".into()))
    }

    fn do_semantic(&mut self, env: &SceneEnvelope, action: &SemanticAction) -> Result<ActionReceipt, ControlError> {
        // Paste & UIA actions target the active window: bind them to the observed window when the envelope names one.
        let check_hwnd = matches!(
            action,
            SemanticAction::ClipboardPaste { .. }
                | SemanticAction::ClickUi { .. }
                | SemanticAction::WaitUi { .. }
                | SemanticAction::FillUi { .. }
        ) && env.expected_hwnd.is_some();
        let mut bounds = self.admit(env, check_hwnd, true)?;
        if self.approve(classify_semantic_safety(action))? {
            bounds = self.admit(env, check_hwnd, false)?;
        }
        if self.cancelled() {
            return Err(ControlError::Cancelled);
        }
        let ctx = SemanticCtx { bounds, expected_hwnd: env.expected_hwnd, cancel: &self.shared.cancel };
        let detail = execute_semantic_ctx(self.backend.semantic_platform(), action, &ctx)?;
        if matches!(
            action,
            SemanticAction::FocusWindow { .. } | SemanticAction::ClickUi { .. } | SemanticAction::FillUi { .. }
        ) {
            let active = self.backend.active_hwnd();
            self.shared.lock().expected_hwnd = active;
        }
        Ok(self.receipt(env, detail))
    }
}

/// Maps a pointer/scroll/drag action to an automatic PRTS visual reticle so the user sees what AI targets.
pub(crate) fn overlay_for_action(action: &DesktopAction) -> Option<(Vec<OverlayShape>, u64)> {
    match action {
        DesktopAction::Move { x, y } => Some((
            vec![OverlayShape::Circle { x: *x, y: *y, radius_px: 16.0, label: "MOVE".into() }],
            1200,
        )),
        DesktopAction::Click { x, y, button, count } => {
            let btn = match button {
                crate::platform::desktop_ctl::MouseBtn::Left => "CLICK",
                crate::platform::desktop_ctl::MouseBtn::Right => "R-CLICK",
                crate::platform::desktop_ctl::MouseBtn::Middle => "M-CLICK",
            };
            let lbl = if *count > 1 { format!("{count}x {btn}") } else { btn.into() };
            Some((
                vec![OverlayShape::Circle { x: *x, y: *y, radius_px: 22.0, label: lbl }],
                1600,
            ))
        }
        DesktopAction::Drag { from_x, from_y, to_x, to_y } => Some((
            vec![
                OverlayShape::Arrow { from_x: *from_x, from_y: *from_y, to_x: *to_x, to_y: *to_y },
                OverlayShape::Circle { x: *to_x, y: *to_y, radius_px: 16.0, label: "DRAG".into() },
            ],
            1800,
        )),
        DesktopAction::Scroll { x, y, delta } => {
            let lbl = if *delta >= 0 { "SCROLL UP" } else { "SCROLL DOWN" };
            Some((
                vec![OverlayShape::Circle { x: *x, y: *y, radius_px: 18.0, label: lbl.into() }],
                1400,
            ))
        }
        DesktopAction::Key { .. } | DesktopAction::Text { .. } | DesktopAction::Wait { .. } => None,
    }
}

/// Maps a takeover signal to the state to enter (double-Esc within the window stops).
pub(crate) fn takeover_decision(
    sig: TakeoverSignal,
    last_esc: &mut Option<Duration>,
    now: Duration,
    window: Duration,
) -> Option<SessionState> {
    match sig {
        TakeoverSignal::None => None,
        TakeoverSignal::PointerMoved | TakeoverSignal::PhysicalKeyOrClick => Some(SessionState::Paused),
        TakeoverSignal::EscapePressed => {
            let double = last_esc.is_some_and(|t| now.saturating_sub(t) <= window);
            *last_esc = if double { None } else { Some(now) };
            double.then_some(SessionState::Stopped)
        }
    }
}

/// Reason string recorded when a takeover signal pauses/stops the session.
pub(crate) fn takeover_reason(sig: TakeoverSignal) -> &'static str {
    match sig {
        TakeoverSignal::PointerMoved => "pointer_moved",
        TakeoverSignal::PhysicalKeyOrClick => "user_input",
        _ => "escape",
    }
}

/// Pointer/key/click takeover is ignored before the first action and while the foreground is
/// Gemini/Pet (approval clicks); Esc always stays armed.
pub(crate) fn ignore_user_input(busy: bool, actions_done: u64, exempt: impl FnOnce() -> bool) -> bool {
    !busy && (actions_done == 0 || exempt())
}

pub(crate) fn sampler_loop(shared: Arc<Shared>, mut src: Box<dyn TakeoverSource>) {
    let window = Duration::from_millis(shared.cfg.esc_window_ms);
    let interval = Duration::from_millis(shared.cfg.poll_interval_ms);
    let (mut last_esc, mut was_busy) = (None, false);
    let loop_start = Instant::now();
    src.sync();
    loop {
        let was_idle = shared.lock().state != SessionState::Running;
        if !shared.wait_running() {
            break;
        }
        if was_idle {
            // Resumed: drop stale cursor/tick/Esc baselines so time spent paused is not a takeover.
            src.resume();
            was_busy = false;
        }
        let busy = shared.busy.load(Ordering::SeqCst);
        if was_busy && !busy {
            src.sync();
        }
        was_busy = busy;
        let mut sig = src.poll(shared.cfg.deadband_px, busy);
        if matches!(sig, TakeoverSignal::PointerMoved | TakeoverSignal::PhysicalKeyOrClick) {
            let actions_done = shared.lock().actions_done;
            if ignore_user_input(busy, actions_done, || src.is_exempt_foreground()) {
                src.sync();
                src.resume();
                sig = TakeoverSignal::None;
            }
        }
        if let Some(to) = takeover_decision(sig, &mut last_esc, loop_start.elapsed(), window) {
            let _ = shared.transition_reason(None, to, Some(takeover_reason(sig)));
        }
        std::thread::sleep(interval);
    }
}