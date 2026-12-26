use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::Duration;

use super::gate::*;
use super::owner::takeover_decision;
use super::semantic::*;
use super::*;
use crate::platform::desktop_ctl::input::TakeoverSignal;
use crate::platform::desktop_ctl::MouseBtn;

type Log = Arc<Mutex<Vec<String>>>;

#[derive(Default)]
struct MockPlat {
    log: Log,
    gemini_hwnd: Option<isize>,
    focus_ok: bool,
    active_gemini: bool,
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

struct MockSrc;
impl TakeoverSource for MockSrc {
    fn poll(&mut self, _d: f64, _b: bool) -> TakeoverSignal {
        TakeoverSignal::None
    }
    fn sync(&mut self) {}
}

struct MockBackend {
    plat: MockPlat,
    hwnd: Option<isize>,
    released: Arc<AtomicUsize>,
    cancel_wake: Arc<(Mutex<()>, Condvar)>,
    entered_tx: Mutex<Option<mpsc::Sender<()>>>,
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

struct NullOverlay;
impl OverlaySink for NullOverlay {
    fn show(&self, _b: CaptureRect, _s: &[OverlayShape], _t: u64) {}
    fn clear(&self) {}
    fn set_hidden_for_capture(&self, _h: bool) {}
}

/// Approves/denies; optional hook runs inside the prompt (simulates user delay), optional blocking until cancel.
struct Prompter {
    approve: bool,
    block_until_cancel: bool,
    on_prompt: Option<Box<dyn Fn() + Send + Sync>>,
    cancel_wake: Arc<(Mutex<()>, Condvar)>,
    entered_tx: Mutex<Option<mpsc::Sender<()>>>,
}
impl Prompter {
    fn new(approve: bool) -> Self {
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

struct Fixture {
    ctl: DesktopController,
    log: Log,
    released: Arc<AtomicUsize>,
}

fn fixture(approve: bool) -> Fixture {
    fixture_with(Prompter::new(approve))
}

fn fixture_with(prompter: Prompter) -> Fixture {
    fixture_with_backend_hook(prompter, None)
}

fn fixture_with_backend_hook(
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

fn env(seq: u64) -> SceneEnvelope {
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

fn mv(x: f64) -> DesktopAction {
    DesktopAction::Move { x, y: 0.5 }
}

fn key(chord: &[&str]) -> DesktopAction {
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
fn repeat_guard_blocks_fifth_identical() {
    let mut g = RepeatGuard::default();
    for _ in 0..4 {
        assert!(g.check(&mv(0.3)).is_ok());
    }
    assert!(g.check(&mv(0.3)).is_err());
    g.reset();
    let click = |x| DesktopAction::Click { x, y: 0.5, button: MouseBtn::Left, count: 1 };
    for i in 0..4 {
        assert!(g.check(&click(0.5 + f64::from(i) * 0.002)).is_ok());
    }
    assert!(g.check(&click(0.505)).is_err());
    assert!(g.check(&click(0.9)).is_ok());
}

#[test]
fn destructive_chords_need_approval() {
    assert!(is_destructive_chord(&["Alt".into(), "F4".into()]));
    assert!(is_destructive_chord(&["F4".into(), "alt".into()]));
    assert!(is_destructive_chord(&["Control".into(), "W".into()]));
    assert!(!is_destructive_chord(&["ctrl".into(), "c".into()]));
    assert!(matches!(classify_action_safety(&key(&["alt", "f4"])), Safety::RequireApproval { .. }));
    assert_eq!(classify_action_safety(&key(&["ctrl", "c"])), Safety::Allow);
    assert!(matches!(classify_action_safety(&mv(1.5)), Safety::Block(_)));
}

#[test]
fn denied_approval_blocks_execution() {
    let f = fixture(false);
    f.ctl.begin_session("s", 1).unwrap();
    let e = f.ctl.execute(env(1), key(&["alt", "f4"])).unwrap_err();
    assert_eq!(e.code(), "APPROVAL_DENIED");
    assert!(f.log.lock().unwrap().is_empty());
}

#[test]
fn url_validation() {
    assert!(validate_open_url("https://example.com/a?b=1").is_ok());
    assert!(validate_open_url("HTTP://localhost:8080").is_ok());
    for bad in ["-https://x.com", "file:///c:/x", "javascript:alert(1)", "https://", "https:///x", "https://a b.com", "https://a.com\n", "https://u@evil.com", "ftp://x.com"] {
        assert!(validate_open_url(bad).is_err(), "{bad}");
    }
}

fn handoff(p: &mut MockPlat, paste: bool, enter: bool) -> String {
    let a = SemanticAction::GeminiHandoff { prompt: "hi".into(), auto_paste: paste, auto_enter: enter };
    execute_semantic(p, &a).unwrap()
}

#[test]
fn gemini_handoff_never_pastes_without_verified_focus() {
    let mut p = MockPlat { gemini_hwnd: Some(3), focus_ok: false, active_gemini: true, ..Default::default() };
    assert!(handoff(&mut p, true, true).starts_with("NOT_PASTED"));
    p.focus_ok = true;
    p.active_gemini = false;
    assert!(handoff(&mut p, true, true).starts_with("NOT_PASTED"));
    p.active_gemini = true;
    p.gemini_hwnd = None;
    assert!(handoff(&mut p, true, true).starts_with("NOT_PASTED"));
    let log = p.log.lock().unwrap();
    assert!(!log.iter().any(|l| l.starts_with("key:")));
    assert!(log.iter().all(|l| l == "clip:hi"));
}

#[test]
fn gemini_handoff_pastes_when_verified() {
    let mut p = MockPlat { gemini_hwnd: Some(3), focus_ok: true, active_gemini: true, ..Default::default() };
    handoff(&mut p, true, true);
    let log = p.log.lock().unwrap().clone();
    assert_eq!(log, ["clip:hi", "key:ctrl+v", "key:enter"]);
}

#[test]
fn takeover_pointer_pauses_and_double_esc_stops() {
    let w = Duration::from_millis(400);
    let t0 = Duration::ZERO;
    let mut esc = None;
    assert_eq!(takeover_decision(TakeoverSignal::PointerMoved, &mut esc, t0, w), Some(SessionState::Paused));
    assert_eq!(takeover_decision(TakeoverSignal::EscapePressed, &mut esc, t0, w), None);
    let late = t0 + Duration::from_millis(900);
    assert_eq!(takeover_decision(TakeoverSignal::EscapePressed, &mut esc, late, w), None);
    let soon = late + Duration::from_millis(200);
    assert_eq!(takeover_decision(TakeoverSignal::EscapePressed, &mut esc, soon, w), Some(SessionState::Stopped));
}

#[test]
fn takeover_reason_and_input_exemption() {
    use super::owner::{ignore_user_input, takeover_reason};
    assert_eq!(takeover_reason(TakeoverSignal::PointerMoved), "pointer_moved");
    assert_eq!(takeover_reason(TakeoverSignal::PhysicalKeyOrClick), "user_input");
    assert_eq!(takeover_reason(TakeoverSignal::EscapePressed), "escape");
    assert!(ignore_user_input(false, 0, || false), "before first action");
    assert!(ignore_user_input(false, 5, || true), "exempt foreground");
    assert!(!ignore_user_input(false, 5, || false));
    assert!(!ignore_user_input(true, 0, || true), "bot busy never exempt");
}

fn chord(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|s| s.to_string()).collect()
}

#[test]
fn chord_gate_uses_aliases_and_subsets() {
    assert!(is_destructive_chord(&chord(&["menu", "f4"])));
    assert!(is_destructive_chord(&chord(&["alt", "f4", "shift"])));
    assert!(is_destructive_chord(&chord(&["shift", "ctrl", "del", "a"])));
    assert!(is_destructive_chord(&chord(&["lwin", "l"])));
    assert!(!is_destructive_chord(&chord(&["ctrl", "c"])));
    for c in [&["win", "r"][..], &["rwin", "r"], &["super"], &["alt", "tab"], &["menu", "tab", "shift"]] {
        assert!(matches!(classify_action_safety(&key(c)), Safety::RequireApproval { .. }), "{c:?}");
    }
    assert_eq!(classify_action_safety(&key(&["enter"])), Safety::Allow);
}

#[test]
fn text_and_local_urls_need_approval() {
    let long = "x".repeat(500);
    match classify_action_safety(&DesktopAction::Text { text: long }) {
        Safety::RequireApproval { detail, .. } => assert!(detail.chars().count() <= 260),
        o => panic!("{o:?}"),
    }
    assert!(matches!(classify_action_safety(&DesktopAction::Text { text: "x".repeat(2001) }), Safety::Block(_)));
    for u in ["http://localhost:3000", "http://127.0.0.1/", "http://[::1]:80/", "https://192.168.1.5/x", "http://10.0.0.2", "http://172.20.1.1"] {
        let a = SemanticAction::OpenUrl { url: u.into() };
        assert!(matches!(classify_semantic_safety(&a), Safety::RequireApproval { .. }), "{u}");
    }
    let a = SemanticAction::OpenUrl { url: "https://example.com".into() };
    assert_eq!(classify_semantic_safety(&a), Safety::Allow);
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
    assert_eq!((st.state, st.session_id.as_str(), st.generation_id, st.scene_revision, st.observation_id, st.last_seq),
        (SessionState::Running, "new", 2, 0, None, 0));
    // An envelope from the old session must never pass.
    assert_eq!(f.ctl.execute(env(1), mv(0.1)).unwrap_err().code(), "STALE_SCENE");
}

#[test]
fn server_bounds_and_hwnd_are_authoritative() {
    let f = fixture(true);
    f.ctl.begin_session("s", 1).unwrap();
    f.ctl.advance_scene_ctx(1, 5, CaptureRect::new(0, 0, 100, 100), Some(7));
    let mut e = env(1);
    e.scene_revision = 1;
    assert_eq!(f.ctl.execute(e.clone(), mv(0.1)).unwrap_err().code(), "STALE_SCENE"); // no observation_id
    e.observation_id = Some(5);
    e.seq = 2;
    assert_eq!(f.ctl.execute(e.clone(), mv(0.1)).unwrap_err().code(), "STALE_SCENE"); // no expected_hwnd
    e.expected_hwnd = Some(7);
    e.seq = 3;
    e.monitor_bounds = CaptureRect::new(0, 0, 999, 999);
    assert_eq!(f.ctl.execute(e.clone(), mv(0.1)).unwrap_err().code(), "STALE_SCENE"); // forged bounds
    e.monitor_bounds = CaptureRect::new(0, 0, 100, 100);
    e.seq = 4;
    f.ctl.execute(e, mv(0.1)).unwrap();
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
#[test]
fn gemini_handoff_rechecks_focus_before_paste() {
    struct Flaky(MockPlat, usize);
    impl SemanticPlatform for Flaky {
        fn open_url(&mut self, u: &str) -> bool { self.0.open_url(u) }
        fn write_clipboard(&mut self, t: &str) -> bool { self.0.write_clipboard(t) }
        fn open_gemini(&mut self) -> (bool, String) { self.0.open_gemini() }
        fn find_gemini_hwnd(&mut self) -> Option<isize> { self.0.find_gemini_hwnd() }
        fn find_window_hwnd(&mut self, q: &str) -> Option<isize> { self.0.find_window_hwnd(q) }
        fn focus_verified(&mut self, h: isize, t: u64) -> bool { self.0.focus_verified(h, t) }
        fn active_is_gemini(&mut self) -> bool {
            self.1 += 1;
            self.1 <= 1 // true in gemini_focused, false right before Ctrl+V
        }
        fn key_chord(&mut self, c: &[&str]) -> Result<(), String> { self.0.key_chord(c) }
    }
    let mut p = Flaky(MockPlat { gemini_hwnd: Some(3), focus_ok: true, active_gemini: true, ..Default::default() }, 0);
    let a = SemanticAction::GeminiHandoff { prompt: "hi".into(), auto_paste: true, auto_enter: true };
    let out = execute_semantic(&mut p, &a).unwrap();
    assert!(out.starts_with("NOT_PASTED"), "{out}");
    assert!(p.0.log.lock().unwrap().iter().all(|l| l == "clip:hi"));
}

#[test]
fn private_host_catches_single_label_and_integer_loopback() {
    assert!(is_private_host("localhost"));
    assert!(is_private_host("intranet"));
    assert!(is_private_host("nas.localdomain"));
    assert!(is_private_host("2130706433")); // 127.0.0.1
    assert!(!is_private_host("example.com"));
    assert!(!is_private_host("8.8.8.8"));
}

#[test]
fn overlay_for_action_covers_pointer_actions_only() {
    assert!(super::owner::overlay_for_action(&DesktopAction::Click {
        x: 0.5,
        y: 0.5,
        button: MouseBtn::Left,
        count: 2,
    })
    .is_some());
    assert!(super::owner::overlay_for_action(&DesktopAction::Drag {
        from_x: 0.1,
        from_y: 0.2,
        to_x: 0.8,
        to_y: 0.9,
    })
    .is_some());
    assert!(super::owner::overlay_for_action(&DesktopAction::Wait { ms: 50 }).is_none());
}

#[test]
fn wait_ignores_active_hwnd_and_focus_refreshes_expected_hwnd() {
    let log: Log = Arc::default();
    let released = Arc::new(AtomicUsize::new(0));
    let backend = MockBackend {
        plat: MockPlat { log, focus_ok: true, ..Default::default() },
        hwnd: Some(7),
        released,
        cancel_wake: Arc::default(),
        entered_tx: Mutex::new(None),
    };
    let cfg = ControlConfig { remote_enabled: true, ..Default::default() };
    let ctl = DesktopController::new(Box::new(backend), Arc::new(NullOverlay), Arc::new(Prompter::new(true)), cfg);
    ctl.begin_session("s", 1).unwrap();
    ctl.advance_scene_ctx(2, 3, CaptureRect::new(0, 0, 100, 100), Some(999));

    let mut e = env(1);
    e.scene_revision = 2;
    e.observation_id = Some(3);
    e.expected_hwnd = Some(999);
    // MockBackend::active_hwnd() returns Some(7), different from 999 — Wait must still succeed.
    ctl.execute(e, DesktopAction::Wait { ms: 10 }).unwrap();

    // FocusWindow refreshes expected_hwnd to MockBackend's active_hwnd (Some(7)).
    let mut e2 = env(2);
    e2.scene_revision = 2;
    e2.observation_id = Some(3);
    e2.expected_hwnd = Some(999);
    ctl.execute_semantic(e2, SemanticAction::FocusWindow { query: "demo".into() }).unwrap();
    assert_eq!(ctl.expected_hwnd(), Some(7));
}

#[test]
fn semantic_ui_actions_poll_click_wait_fill_and_cancel() {
    use crate::platform::desktop_ctl::uia::UiElementInfo;

    #[derive(Default)]
    struct UiMock {
        log: Vec<String>,
        polls: usize,
        present_after: usize,
        gone_after: Option<usize>,
        enabled_after: usize,
        elem_role: &'static str,
        elem_name: &'static str,
    }
    impl SemanticPlatform for UiMock {
        fn open_url(&mut self, _url: &str) -> bool { true }
        fn write_clipboard(&mut self, text: &str) -> bool {
            self.log.push(format!("clip:{text}"));
            true
        }
        fn open_gemini(&mut self) -> (bool, String) { (true, "ok".into()) }
        fn find_gemini_hwnd(&mut self) -> Option<isize> { None }
        fn find_window_hwnd(&mut self, _q: &str) -> Option<isize> { Some(42) }
        fn focus_verified(&mut self, _h: isize, _t: u64) -> bool { true }
        fn active_is_gemini(&mut self) -> bool { false }
        fn key_chord(&mut self, chord: &[&str]) -> Result<(), String> {
            self.log.push(format!("key:{}", chord.join("+")));
            Ok(())
        }
        fn active_hwnd(&mut self) -> Option<isize> { Some(42) }
        fn find_ui_element(
            &mut self,
            _hwnd: isize,
            _bounds: CaptureRect,
            query: &str,
            role: Option<&str>,
            _exact: bool,
            only_enabled: bool,
        ) -> Option<UiElementInfo> {
            self.polls += 1;
            if let Some(ga) = self.gone_after {
                if self.polls >= ga {
                    return None;
                }
            }
            if self.polls < self.present_after {
                return None;
            }
            let is_enabled = self.polls >= self.enabled_after;
            if only_enabled && !is_enabled {
                return None;
            }
            let r = role.unwrap_or(self.elem_role);
            let n = if query.is_empty() { self.elem_name } else { query };
            Some(UiElementInfo {
                role: r.to_string(),
                name: n.to_string(),
                bounds: CaptureRect::new(100, 100, 40, 20),
                center_x: 0.4,
                center_y: 0.6,
                is_enabled,
            })
        }
        fn click_norm(&mut self, _b: CaptureRect, x: f64, y: f64, _btn: MouseBtn, count: u8) -> Result<(), String> {
            self.log.push(format!("click:{x:.2},{y:.2}x{count}"));
            Ok(())
        }
        fn sleep_poll(&mut self, _ms: u64) {}
    }

    let bounds = CaptureRect::new(0, 0, 1000, 1000);
    let cancel = AtomicBool::new(false);
    let ctx = SemanticCtx { bounds, expected_hwnd: Some(42), cancel: &cancel };

    // ClickUi waits until element appears and is enabled.
    let mut m = UiMock { present_after: 2, enabled_after: 3, elem_role: "button", elem_name: "Thêm", ..Default::default() };
    let res = execute_semantic_ctx(
        &mut m,
        &SemanticAction::ClickUi {
            query: "Thêm".into(),
            role: Some("button".into()),
            exact: true,
            must_be_enabled: true,
            button: MouseBtn::Left,
            count: 1,
            timeout_ms: 500,
        },
        &ctx,
    )
    .unwrap();
    assert!(res.contains("clicked button \"Thêm\""));
    assert_eq!(m.log, ["click:0.40,0.60x1"]);

    // WaitUi with gone=true polls until element disappears.
    let mut m2 = UiMock { gone_after: Some(3), elem_role: "edit", elem_name: "", ..Default::default() };
    let res2 = execute_semantic_ctx(
        &mut m2,
        &SemanticAction::WaitUi {
            query: "".into(),
            role: Some("edit".into()),
            exact: false,
            must_be_enabled: false,
            gone: true,
            timeout_ms: 500,
        },
        &ctx,
    )
    .unwrap();
    assert!(res2.starts_with("gone"));
    assert!(m2.polls >= 3);

    // FillUi clicks field, clears, pastes, clicks submit, waits for submit gone.
    let mut m3 = UiMock { present_after: 1, enabled_after: 1, gone_after: Some(4), elem_role: "edit", elem_name: "", ..Default::default() };
    let res3 = execute_semantic_ctx(
        &mut m3,
        &SemanticAction::FillUi {
            query: "".into(),
            role: Some("edit".into()),
            exact: false,
            text: "hi".into(),
            clear: true,
            press_enter: false,
            submit_query: Some("Lưu".into()),
            submit_role: Some("button".into()),
            submit_exact: true,
            wait_submit_gone_ms: 500,
            timeout_ms: 500,
        },
        &ctx,
    )
    .unwrap();
    assert!(res3.contains("filled edit") && res3.contains("(closed)"));
    assert_eq!(m3.log, ["click:0.40,0.60x1", "key:ctrl+a", "clip:hi", "key:ctrl+v", "click:0.40,0.60x1"]);

    // Cancellation aborts polling immediately.
    let cancel_now = AtomicBool::new(true);
    let ctx_cancel = SemanticCtx { bounds, expected_hwnd: Some(42), cancel: &cancel_now };
    let mut m4 = UiMock::default();
    let err = execute_semantic_ctx(
        &mut m4,
        &SemanticAction::WaitUi {
            query: "Missing".into(),
            role: None,
            exact: false,
            must_be_enabled: false,
            gone: false,
            timeout_ms: 500,
        },
        &ctx_cancel,
    )
    .unwrap_err();
    assert_eq!(err, ControlError::Cancelled);
    assert_eq!(m4.polls, 0);

    // Safety gate checks.
    assert!(matches!(
        classify_semantic_safety(&SemanticAction::ClickUi {
            query: "".into(),
            role: None,
            exact: false,
            must_be_enabled: true,
            button: MouseBtn::Left,
            count: 1,
            timeout_ms: 1000,
        }),
        Safety::Block(_)
    ));
    assert!(matches!(
        classify_semantic_safety(&SemanticAction::FillUi {
            query: "".into(),
            role: Some("edit".into()),
            exact: false,
            text: "abc".into(),
            clear: false,
            press_enter: false,
            submit_query: None,
            submit_role: None,
            submit_exact: true,
            wait_submit_gone_ms: 0,
            timeout_ms: 1000,
        }),
        Safety::RequireApproval { .. }
    ));
}