use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};

use super::super::gate::*;
use super::super::semantic::*;
use super::super::*;
use super::{env, fixture, mv, Log, MockBackend, MockPlat, NullOverlay, Prompter};
use crate::platform::desktop_ctl::MouseBtn;

fn handoff(p: &mut MockPlat, paste: bool, enter: bool) -> String {
    let a = SemanticAction::GeminiHandoff { prompt: "hi".into(), auto_paste: paste, auto_enter: enter };
    execute_semantic(p, &a).unwrap()
}

#[test]
fn url_validation() {
    assert!(validate_open_url("https://example.com/a?b=1").is_ok());
    assert!(validate_open_url("HTTP://localhost:8080").is_ok());
    for bad in [
        "-https://x.com",
        "file:///c:/x",
        "javascript:alert(1)",
        "https://",
        "https:///x",
        "https://a b.com",
        "https://a.com\n",
        "https://u@evil.com",
        "ftp://x.com",
    ] {
        assert!(validate_open_url(bad).is_err(), "{bad}");
    }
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
