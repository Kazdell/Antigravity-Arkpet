use std::time::Duration;

use super::super::gate::*;
use super::super::owner::{ignore_user_input, overlay_for_action, takeover_decision, takeover_reason};
use super::super::*;
use super::{env, fixture, key, mv};
use crate::platform::desktop_ctl::input::TakeoverSignal;
use crate::platform::desktop_ctl::MouseBtn;

fn chord(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|s| s.to_string()).collect()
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
    assert_eq!(takeover_reason(TakeoverSignal::PointerMoved), "pointer_moved");
    assert_eq!(takeover_reason(TakeoverSignal::PhysicalKeyOrClick), "user_input");
    assert_eq!(takeover_reason(TakeoverSignal::EscapePressed), "escape");
    assert!(ignore_user_input(false, 0, || false), "before first action");
    assert!(ignore_user_input(false, 5, || true), "exempt foreground");
    assert!(!ignore_user_input(false, 5, || false));
    assert!(!ignore_user_input(true, 0, || true), "bot busy never exempt");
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
    for u in [
        "http://localhost:3000",
        "http://127.0.0.1/",
        "http://[::1]:80/",
        "https://192.168.1.5/x",
        "http://10.0.0.2",
        "http://172.20.1.1",
    ] {
        let a = SemanticAction::OpenUrl { url: u.into() };
        assert!(matches!(classify_semantic_safety(&a), Safety::RequireApproval { .. }), "{u}");
    }
    let a = SemanticAction::OpenUrl { url: "https://example.com".into() };
    assert_eq!(classify_semantic_safety(&a), Safety::Allow);
}

#[test]
fn overlay_for_action_covers_pointer_actions_only() {
    assert!(overlay_for_action(&DesktopAction::Click {
        x: 0.5,
        y: 0.5,
        button: MouseBtn::Left,
        count: 2,
    })
    .is_some());
    assert!(overlay_for_action(&DesktopAction::Drag {
        from_x: 0.1,
        from_y: 0.2,
        to_x: 0.8,
        to_y: 0.9,
    })
    .is_some());
    assert!(overlay_for_action(&DesktopAction::Wait { ms: 50 }).is_none());
}
