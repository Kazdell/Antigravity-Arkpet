//! Safety gate: repeat-loop guard and action classification.

use super::semantic::validate_open_url;
use super::state::{DesktopAction, SemanticAction};

pub const REPEAT_LIMIT: u32 = 4;
pub const CLICK_TOLERANCE: f64 = 0.008;
pub const MAX_WAIT_MS: u64 = 5_000;
pub const MAX_UI_TIMEOUT_MS: u64 = 15_000;
pub const MAX_TEXT_CHARS: usize = 2_000;

#[derive(Debug, Clone, PartialEq)]
pub enum Safety {
    Allow,
    RequireApproval { summary: String, detail: String, target: String },
    Block(String),
}

/// Blocks the action after `REPEAT_LIMIT` identical consecutive actions.
#[derive(Debug, Default)]
pub struct RepeatGuard {
    last: Option<DesktopAction>,
    count: u32,
}

impl RepeatGuard {
    pub fn reset(&mut self) {
        self.last = None;
        self.count = 0;
    }

    pub fn check(&mut self, action: &DesktopAction) -> Result<(), String> {
        if matches!(action, DesktopAction::Wait { .. }) {
            return Ok(());
        }
        let same = self.last.as_ref().is_some_and(|prev| is_repeat(prev, action));
        if !same {
            self.last = Some(action.clone());
            self.count = 1;
            return Ok(());
        }
        if self.count >= REPEAT_LIMIT {
            return Err(format!("{REPEAT_LIMIT} identical consecutive actions; change approach"));
        }
        self.count += 1;
        Ok(())
    }
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= CLICK_TOLERANCE
}

fn is_repeat(prev: &DesktopAction, next: &DesktopAction) -> bool {
    use DesktopAction::*;
    match (prev, next) {
        (Click { x: x0, y: y0, button: b0, count: c0 }, Click { x, y, button, count }) => {
            b0 == button && c0 == count && near(*x0, *x) && near(*y0, *y)
        }
        _ => prev == next,
    }
}

/// Canonical key token; mirrors the alias table of `input::parse_vk`.
fn canon_key(k: &str) -> String {
    let k = k.trim().to_ascii_lowercase();
    match k.as_str() {
        "control" => "ctrl",
        "menu" => "alt",
        "lwin" | "rwin" | "super" | "meta" | "windows" => "win",
        "return" => "enter",
        "escape" => "esc",
        "del" => "delete",
        "ins" => "insert",
        "back" => "backspace",
        _ => return k,
    }
    .to_string()
}

fn normalize_chord(chord: &[String]) -> Vec<String> {
    let mut keys: Vec<String> = chord.iter().map(|k| canon_key(k)).collect();
    keys.sort();
    keys.dedup();
    keys
}

fn has_all(keys: &[String], want: &[&str]) -> bool {
    want.iter().all(|w| keys.iter().any(|k| k == w))
}

/// Subset match: extra modifiers/keys can never bypass a destructive combo.
pub fn is_destructive_chord(chord: &[String]) -> bool {
    const DESTRUCTIVE: [&[&str]; 10] = [
        &["alt", "f4"],
        &["ctrl", "w"],
        &["ctrl", "f4"],
        &["ctrl", "q"],
        &["ctrl", "shift", "w"],
        &["ctrl", "shift", "delete"],
        &["delete", "shift"],
        &["alt", "ctrl", "delete"],
        &["l", "win"],
        &["esc", "shift", "ctrl"],
    ];
    let keys = normalize_chord(chord);
    DESTRUCTIVE.iter().any(|d| has_all(&keys, d))
}

/// Chords that can launch/switch programs (Win key, Alt+Tab) need explicit approval.
pub fn is_launcher_chord(chord: &[String]) -> bool {
    let keys = normalize_chord(chord);
    has_all(&keys, &["win"]) || has_all(&keys, &["alt", "tab"])
}

fn is_ip_private_or_local(ip: std::net::IpAddr) -> bool {
    use std::net::{IpAddr, Ipv4Addr};
    match ip {
        IpAddr::V4(ip) => {
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified() || ip == Ipv4Addr::BROADCAST
        }
        IpAddr::V6(ip) => {
            let s = ip.segments();
            ip.is_loopback()
                || ip.is_unspecified()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback() || v4.is_private() || v4.is_link_local())
        }
    }
}

pub fn is_private_host(host: &str) -> bool {
    use std::net::{IpAddr, Ipv4Addr};
    let h = host.trim_matches(['[', ']']).trim_end_matches('.');
    if h.is_empty()
        || h == "localhost"
        || h == "ip6-localhost"
        || h == "ip6-loopback"
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".localdomain")
        || h.ends_with(".internal")
        || !h.contains('.') && h.parse::<IpAddr>().is_err()
    {
        return true;
    }
    if let Ok(raw_num) = h.parse::<u32>() {
        return is_ip_private_or_local(IpAddr::V4(Ipv4Addr::from(raw_num)));
    }
    h.parse::<IpAddr>().is_ok_and(is_ip_private_or_local)
}

/// Checks syntactic local/private host rules plus live DNS resolution (catches DNS rebinding / nip.io).
pub fn url_resolves_to_private_ip(url: &str) -> bool {
    use std::net::ToSocketAddrs;
    let host = url_host(url);
    if is_private_host(&host) {
        return true;
    }
    (host.as_str(), 80)
        .to_socket_addrs()
        .is_ok_and(|addrs| addrs.into_iter().any(|sa| is_ip_private_or_local(sa.ip())))
}

/// Host part of an already-validated http(s) URL (lowercased, no port/brackets).
fn url_host(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")).unwrap_or(&lower);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if let Some(v6) = authority.strip_prefix('[') {
        return v6.split(']').next().unwrap_or("").to_string();
    }
    authority.split(':').next().unwrap_or("").to_string()
}
fn finite_unit(v: f64) -> bool {
    v.is_finite() && (0.0..=1.0).contains(&v)
}

fn coords_ok(points: &[f64]) -> bool {
    points.iter().all(|v| finite_unit(*v))
}

fn approval(summary: &str, detail: String, target: &str) -> Safety {
    Safety::RequireApproval { summary: summary.into(), detail, target: target.into() }
}

pub fn classify_action_safety(action: &DesktopAction) -> Safety {
    use DesktopAction::*;
    let bad_coords = |p: &[f64]| (!coords_ok(p)).then(|| Safety::Block("coordinates outside [0,1]".into()));
    let early = match action {
        Move { x, y } | Scroll { x, y, .. } | Click { x, y, .. } => bad_coords(&[*x, *y]),
        Drag { from_x, from_y, to_x, to_y } => bad_coords(&[*from_x, *from_y, *to_x, *to_y]),
        _ => None,
    };
    if let Some(block) = early {
        return block;
    }
    match action {
        Key { chord } if chord.is_empty() => Safety::Block("empty key chord".into()),
        Key { chord } if is_destructive_chord(chord) => {
            approval("Destructive shortcut", chord.join("+"), "keyboard")
        }
        Key { chord } if is_launcher_chord(chord) => approval("Launcher/switch shortcut", chord.join("+"), "keyboard"),
        Text { text } if text.chars().count() > MAX_TEXT_CHARS => {
            Safety::Block(format!("text exceeds {MAX_TEXT_CHARS} chars"))
        }
        Text { text } => approval(
            "Type text into active window",
            format!("{} chars: {}", text.chars().count(), preview(text)),
            "active window",
        ),
        Click { count, .. } if *count == 0 || *count > 3 => Safety::Block("click count must be 1..=3".into()),
        Wait { ms } if *ms > MAX_WAIT_MS => Safety::Block(format!("wait exceeds {MAX_WAIT_MS}ms")),
        _ => Safety::Allow,
    }
}

pub fn classify_semantic_safety(action: &SemanticAction) -> Safety {
    match action {
        SemanticAction::OpenUrl { url } => match validate_open_url(url) {
            Ok(()) if is_private_host(&url_host(url)) => {
                approval("Open local/private-network URL", preview(url), "browser")
            }
            Ok(()) => Safety::Allow,
            Err(e) => Safety::Block(e),
        },
        SemanticAction::FocusWindow { query } if query.trim().is_empty() => {
            Safety::Block("empty window query".into())
        }
        SemanticAction::FocusWindow { .. } => Safety::Allow,
        SemanticAction::ClipboardPaste { text, .. } => {
            let detail = text.as_deref().map_or("current clipboard".to_string(), preview);
            approval("Paste into active window", detail, "active window")
        }
        SemanticAction::GeminiHandoff { prompt, .. } if prompt.trim().is_empty() => Safety::Block("empty prompt".into()),
        SemanticAction::GeminiHandoff { prompt, auto_paste: true, .. } => {
            approval("Send prompt to Gemini app", preview(prompt), "Gemini")
        }
        SemanticAction::GeminiHandoff { .. } => Safety::Allow,
        SemanticAction::ClickUi { query, role, count, timeout_ms, .. } => {
            if query.trim().is_empty() && role.as_deref().is_none_or(|r| r.trim().is_empty()) {
                Safety::Block("click_ui requires query or role".into())
            } else if *count == 0 || *count > 3 {
                Safety::Block("click count must be 1..=3".into())
            } else if *timeout_ms > MAX_UI_TIMEOUT_MS {
                Safety::Block(format!("timeout exceeds {MAX_UI_TIMEOUT_MS}ms"))
            } else {
                Safety::Allow
            }
        }
        SemanticAction::WaitUi { query, role, timeout_ms, .. } => {
            if query.trim().is_empty() && role.as_deref().is_none_or(|r| r.trim().is_empty()) {
                Safety::Block("wait_ui requires query or role".into())
            } else if *timeout_ms > MAX_UI_TIMEOUT_MS {
                Safety::Block(format!("timeout exceeds {MAX_UI_TIMEOUT_MS}ms"))
            } else {
                Safety::Allow
            }
        }
        SemanticAction::FillUi { query, role, text, timeout_ms, wait_submit_gone_ms, .. } => {
            if query.trim().is_empty() && role.as_deref().is_none_or(|r| r.trim().is_empty()) {
                Safety::Block("fill_ui requires query or role".into())
            } else if text.chars().count() > MAX_TEXT_CHARS {
                Safety::Block(format!("text exceeds {MAX_TEXT_CHARS} chars"))
            } else if *timeout_ms > MAX_UI_TIMEOUT_MS || *wait_submit_gone_ms > MAX_UI_TIMEOUT_MS {
                Safety::Block(format!("timeout exceeds {MAX_UI_TIMEOUT_MS}ms"))
            } else {
                approval(
                    "Fill UI field",
                    format!("{} chars: {}", text.chars().count(), preview(text)),
                    "active window",
                )
            }
        }
    }
}

fn preview(text: &str) -> String {
    text.chars().take(240).collect()
}
