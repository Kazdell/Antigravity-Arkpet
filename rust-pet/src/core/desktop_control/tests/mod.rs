mod input;
mod window;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::Duration;

use super::semantic::*;
use super::*;
use crate::platform::desktop_ctl::input::TakeoverSignal;

pub(super) type Log = Arc<Mutex<Vec<String>>>;

#[derive(Default)]
pub(super) struct MockPlat {
    pub(super) log: Log,
    pub(super) gemini_hwnd: Option<isize>,
    pub(super) focus_ok: bool,
    pub(super) active_gemini: bool,
}

impl SemanticPlatform for MockPlat {
    fn open_url(&mut self, url: &str) -> bool {
        self.log.lock().unwrap().push(format!("url:{url}"));
        true
    }
    fn write_clipboard(&mut self, text: &str) -> bool {
        self.log.lock().unwrap().push(format!("clip:{text}"));
        true
    }
    fn open_gemini(&mut self) -> (bool, String) {
        (true, "ok".into())
    }
    fn find_gemini_hwnd(&mut self) -> Option<isize> {
        self.gemini_hwnd
    }
    fn find_window_hwnd(&mut self, _q: &str) -> Option<isize> {
        Some(1)
    }
    fn focus_verified(&mut self, _h: isize, _t: u64) -> bool {
        self.focus_ok
    }
    fn active_is_gemini(&mut self) -> bool {
        self.active_gemini
    }
    fn key_chord(&mut self, chord: &[&str]) -> Result<(), String> {
        self.log.lock().unwrap().push(format!("key:{}", chord.join("+")));
        Ok(())
    }
}

pub(super) struct MockSrc;
impl TakeoverSource for MockSrc {
    fn poll(&mut self, _d: f64, _b: bool) -> TakeoverSignal {
        TakeoverSignal::None
    }
    fn sync(&mut self) {}
}

pub(super) struct MockBackend {
    pub(super) plat: MockPlat,
    pub(super) hwnd: Option<isize>,
    pub(super) released: Arc<AtomicUsize>,
    pub(super) cancel_wake: Arc<(Mutex<()>, Condvar)>,
    pub(super) entered_tx: Mutex<Option<mpsc::Sender<()>>>,
}

impl DesktopBackend for MockBackend {
    fn perform(&mut self, a: &DesktopAction, _b: CaptureRect, cancel: &AtomicBool) -> Result<(), String> {
        if let DesktopAction::Wait { ms } = a {
            if let Some(tx) = self.entered_tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
            let g = self.cancel_wake.0.lock().unwrap();
            let _ = self.cancel_wake.1.wait_timeout_while(
                g,
                Duration::from_millis(*ms),
                |_| !cancel.load(Ordering::Acquire),
            );
            if cancel.load(Ordering::Acquire) {
                return Err("cancelled".into());
            }
        }
        self.plat.log.lock().unwrap().push(format!("{a:?}"));
        Ok(())
    }
    fn active_hwnd(&mut self) -> Option<isize> {
        self.hwnd
    }
    fn semantic_platform(&mut self) -> &mut dyn SemanticPlatform {
        &mut self.plat
    }
    fn takeover_source(&self) -> Box<dyn TakeoverSource> {
        Box::new(MockSrc)
    }
    fn releaser(&self) -> Arc<dyn Fn() + Send + Sync> {
        let n = self.released.clone();
        let wake = self.cancel_wake.clone();
        Arc::new(move || {
            n.fetch_add(1, Ordering::SeqCst);
            let _g = wake.0.lock().unwrap();
            wake.1.notify_all();
        })
    }
}

pub(super) struct NullOverlay;
impl OverlaySink for NullOverlay {
    fn show(&self, _b: CaptureRect, _s: &[OverlayShape], _t: u64) {}
    fn clear(&self) {}
    fn set_hidden_for_capture(&self, _h: bool) {}
}

/// Approves/denies; optional hook runs inside the prompt (simulates user delay), optional blocking until cancel.
pub(super) struct Prompter {
    pub(super) approve: bool,
    pub(super) block_until_cancel: bool,
    pub(super) on_prompt: Option<Box<dyn Fn() + Send + Sync>>,
    pub(super) cancel_wake: Arc<(Mutex<()>, Condvar)>,
    pub(super) entered_tx: Mutex<Option<mpsc::Sender<()>>>,
}
impl Prompter {
    pub(super) fn new(approve: bool) -> Self {
        Self {
            approve,
            block_until_cancel: false,
            on_prompt: None,
            cancel_wake: Arc::default(),
            entered_tx: Mutex::new(None),
        }
    }
}
impl ApprovalPrompter for Prompter {
    fn request_approval(&self, _s: &str, _d: &str, _t: &str, cancel: &AtomicBool) -> Result<(), String> {
        if let Some(tx) = self.entered_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        if let Some(h) = &self.on_prompt {
            h();
        }
        if self.block_until_cancel {
            let mut g = self.cancel_wake.0.lock().unwrap();
            while !cancel.load(Ordering::Acquire) {
                g = self.cancel_wake.1.wait(g).unwrap();
            }
            return Err("cancelled".into());
        }
        if self.approve { Ok(()) } else { Err("denied".into()) }
    }
}

pub(super) struct Fixture {
    pub(super) ctl: DesktopController,
    pub(super) log: Log,
    pub(super) released: Arc<AtomicUsize>,
}

pub(super) fn fixture(approve: bool) -> Fixture {
    fixture_with(Prompter::new(approve))
}

pub(super) fn fixture_with(prompter: Prompter) -> Fixture {
    fixture_with_backend_hook(prompter, None)
}

pub(super) fn fixture_with_backend_hook(
    prompter: Prompter,
    entered_tx: Option<mpsc::Sender<()>>,
) -> Fixture {
    let log: Log = Arc::default();
    let released = Arc::new(AtomicUsize::new(0));
    let cancel_wake = prompter.cancel_wake.clone();
    let backend = MockBackend {
        plat: MockPlat { log: log.clone(), ..Default::default() },
        hwnd: Some(7),
        released: released.clone(),
        cancel_wake,
        entered_tx: Mutex::new(entered_tx),
    };
    let cfg = ControlConfig { remote_enabled: true, ..Default::default() };
    let ctl = DesktopController::new(Box::new(backend), Arc::new(NullOverlay), Arc::new(prompter), cfg);
    Fixture { ctl, log, released }
}

pub(super) fn env(seq: u64) -> SceneEnvelope {
    SceneEnvelope {
        session_id: "s".into(),
        generation_id: 1,
        observation_id: None,
        scene_revision: 0,
        seq,
        monitor_id: "m".into(),
        monitor_bounds: CaptureRect::new(0, 0, 100, 100),
        expected_hwnd: None,
    }
}

pub(super) fn mv(x: f64) -> DesktopAction {
    DesktopAction::Move { x, y: 0.5 }
}

pub(super) fn key(chord: &[&str]) -> DesktopAction {
    DesktopAction::Key { chord: chord.iter().map(|s| s.to_string()).collect() }
}

#[test]
fn fsm_transitions() {
    let f = fixture(true);
    assert_eq!(f.ctl.pause(), Err(ControlError::BadState(SessionState::Ready)));
    f.ctl.begin_session("s", 1).unwrap();
    f.ctl.pause().unwrap();
    f.ctl.resume().unwrap();
    f.ctl.review().unwrap();
    f.ctl.resume().unwrap();
    f.ctl.stop().unwrap();
    f.ctl.stop().unwrap();
    assert_eq!(f.ctl.resume(), Err(ControlError::BadState(SessionState::Stopped)));
    f.ctl.reset().unwrap();
    assert_eq!(f.ctl.status().state, SessionState::Ready);
    assert!(f.released.load(Ordering::SeqCst) >= 3);
}

#[test]
fn rejects_unless_running_and_remote_enabled() {
    let f = fixture(true);
    let e = f.ctl.execute(env(1), mv(0.1)).unwrap_err();
    assert_eq!(e, ControlError::BadState(SessionState::Ready));
    f.ctl.begin_session("s", 1).unwrap();
    f.ctl.execute(env(1), mv(0.1)).unwrap();
    f.ctl.set_remote_enabled(false);
    assert_eq!(f.ctl.status().state, SessionState::Stopped);
    assert_eq!(f.ctl.execute(env(2), mv(0.2)), Err(ControlError::RemoteDisabled));
}

#[test]
fn stale_envelope_is_fenced() {
    let f = fixture(true);
    f.ctl.begin_session("s", 1).unwrap();
    f.ctl.advance_scene(5, Some(9));
    let mut e = env(1);
    e.scene_revision = 4;
    assert_eq!(f.ctl.execute(e, mv(0.1)).unwrap_err().code(), "STALE_SCENE");
    let mut e = env(1);
    e.scene_revision = 5;
    e.observation_id = Some(8);
    assert_eq!(f.ctl.execute(e, mv(0.1)).unwrap_err().code(), "STALE_SCENE");
    let mut ok = env(1);
    ok.scene_revision = 5;
    ok.observation_id = Some(9);
    f.ctl.execute(ok.clone(), mv(0.1)).unwrap();
    assert_eq!(f.ctl.execute(ok, mv(0.2)).unwrap_err().code(), "STALE_SCENE");
    let mut w = env(3);
    w.scene_revision = 5;
    w.expected_hwnd = Some(99);
    assert_eq!(f.ctl.execute(w, mv(0.3)).unwrap_err().code(), "STALE_SCENE");
}

#[test]
fn begin_session_is_atomic_with_fresh_identity() {
    let f = fixture(true);
    f.ctl.begin_session("old", 1).unwrap();
    f.ctl.advance_scene(3, Some(2));
    f.ctl.pause().unwrap();
    f.ctl.resume().unwrap();
    f.ctl.stop().unwrap();
    f.ctl.reset().unwrap();
    f.ctl.begin_session("new", 2).unwrap();
    let st = f.ctl.status();
    assert_eq!(
        (st.state, st.session_id.as_str(), st.generation_id, st.scene_revision, st.observation_id, st.last_seq),
        (SessionState::Running, "new", 2, 0, None, 0)
    );
    // An envelope from the old session must never pass.
    assert_eq!(f.ctl.execute(env(1), mv(0.1)).unwrap_err().code(), "STALE_SCENE");
}

#[test]
fn state_change_during_approval_aborts_action() {
    let slot: Arc<Mutex<Option<Arc<DesktopController>>>> = Arc::default();
    let s2 = slot.clone();
    let mut p = Prompter::new(true);
    p.on_prompt = Some(Box::new(move || {
        // User hits pause while the approval card is open.
        let c = s2.lock().unwrap().clone().unwrap();
        c.pause().unwrap();
    }));
    let Fixture { ctl, log, .. } = fixture_with(p);
    let ctl = Arc::new(ctl);
    *slot.lock().unwrap() = Some(ctl.clone());
    ctl.begin_session("s", 1).unwrap();
    let e = ctl.execute(env(1), key(&["alt", "f4"])).unwrap_err();
    assert!(matches!(e, ControlError::BadState(_) | ControlError::Cancelled), "{e:?}");
    assert!(log.lock().unwrap().is_empty());
    *slot.lock().unwrap() = None;
}

#[test]
fn approval_runs_in_reviewing_then_restores_running_or_pauses() {
    let slot: Arc<Mutex<Option<Arc<DesktopController>>>> = Arc::default();
    let seen: Arc<Mutex<Vec<SessionState>>> = Arc::default();
    let (s2, seen2) = (slot.clone(), seen.clone());
    let mut p = Prompter::new(true);
    p.on_prompt = Some(Box::new(move || {
        let c = s2.lock().unwrap().clone().unwrap();
        seen2.lock().unwrap().push(c.status().state);
    }));
    let Fixture { ctl, log, .. } = fixture_with(p);
    let ctl = Arc::new(ctl);
    *slot.lock().unwrap() = Some(ctl.clone());
    ctl.begin_session("s", 1).unwrap();
    ctl.execute(env(1), key(&["alt", "f4"])).unwrap();
    assert_eq!(*seen.lock().unwrap(), [SessionState::Reviewing]);
    assert_eq!(ctl.status().state, SessionState::Running);
    assert_eq!(log.lock().unwrap().len(), 1);
    *slot.lock().unwrap() = None;
    // Denied approval leaves the session Paused.
    let d = fixture(false);
    d.ctl.begin_session("s", 1).unwrap();
    assert_eq!(d.ctl.execute(env(1), key(&["alt", "f4"])).unwrap_err().code(), "APPROVAL_DENIED");
    assert_eq!(d.ctl.status().state, SessionState::Paused);
}

#[test]
fn resume_with_approval_requires_paused_and_approval() {
    let f = fixture(true);
    assert_eq!(f.ctl.resume_with_approval(), Err(ControlError::BadState(SessionState::Ready)));
    f.ctl.begin_session("s", 1).unwrap();
    f.ctl.stop().unwrap();
    assert_eq!(f.ctl.resume_with_approval(), Err(ControlError::BadState(SessionState::Stopped)));
    f.ctl.reset().unwrap();
    f.ctl.begin_session("s", 2).unwrap();
    f.ctl.pause().unwrap();
    f.ctl.resume_with_approval().unwrap();
    assert_eq!(f.ctl.status().state, SessionState::Running);
    let d = fixture(false);
    d.ctl.begin_session("s", 1).unwrap();
    d.ctl.pause().unwrap();
    assert_eq!(d.ctl.resume_with_approval().unwrap_err().code(), "APPROVAL_DENIED");
    assert_eq!(d.ctl.status().state, SessionState::Paused);
}

#[test]
fn pause_cancels_inflight_wait_and_drop_does_not_hang() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let f = fixture_with_backend_hook(Prompter::new(true), Some(entered_tx));
    f.ctl.begin_session("s", 1).unwrap();
    let ctl = Arc::new(f.ctl);
    let c2 = ctl.clone();
    let (done_tx, done_rx) = mpsc::channel();
    let h = std::thread::spawn(move || {
        let _ = done_tx.send(c2.execute(env(1), DesktopAction::Wait { ms: 5000 }));
    });
    entered_rx.recv_timeout(Duration::from_secs(2)).expect("wait action did not start");
    ctl.pause().unwrap();
    assert_eq!(
        done_rx.recv_timeout(Duration::from_secs(2)).expect("cancel hung").unwrap_err(),
        ControlError::Cancelled
    );
    h.join().unwrap();
    assert!(!ctl.is_busy());
}

#[test]
fn pause_cancels_pending_approval() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let mut p = Prompter::new(true);
    p.block_until_cancel = true;
    p.entered_tx = Mutex::new(Some(entered_tx));
    let f = fixture_with(p);
    f.ctl.begin_session("s", 1).unwrap();
    let ctl = &f.ctl;
    std::thread::scope(|s| {
        let h = s.spawn(|| ctl.execute(env(1), key(&["alt", "f4"])));
        entered_rx.recv_timeout(Duration::from_secs(2)).expect("approval prompt did not start");
        ctl.pause().unwrap();
        assert_eq!(h.join().unwrap().unwrap_err(), ControlError::Cancelled);
    });
    assert!(f.log.lock().unwrap().is_empty());
}
