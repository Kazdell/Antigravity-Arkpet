//! Pure data types for the desktop-control session (no I/O).

use std::fmt;

use crate::platform::desktop_ctl::{CaptureRect, MouseBtn};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Ready,
    Running,
    Reviewing,
    Paused,
    Stopped,
}

impl SessionState {
    pub fn can_transition(self, to: SessionState) -> bool {
        use SessionState::*;
        matches!(
            (self, to),
            (Ready, Running)
                | (Ready, Stopped)
                | (Running, Reviewing)
                | (Running, Paused)
                | (Running, Stopped)
                | (Reviewing, Running)
                | (Reviewing, Paused)
                | (Reviewing, Stopped)
                | (Paused, Running)
                | (Paused, Stopped)
                | (Stopped, Ready)
        )
    }

    /// States in which held keys/buttons must be released and overlays dropped.
    pub fn is_quiescent(self) -> bool {
        matches!(self, SessionState::Paused | SessionState::Stopped | SessionState::Reviewing)
    }
}

/// Fence attached to every command; stale values are rejected with `STALE_SCENE`.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneEnvelope {
    pub session_id: String,
    pub generation_id: u64,
    pub observation_id: Option<u64>,
    pub scene_revision: u64,
    pub seq: u64,
    pub monitor_id: String,
    pub monitor_bounds: CaptureRect,
    pub expected_hwnd: Option<isize>,
}

/// Pointer coordinates are normalized `[0.0..1.0]` relative to `monitor_bounds`.
#[derive(Debug, Clone, PartialEq)]
pub enum DesktopAction {
    Move { x: f64, y: f64 },
    Click { x: f64, y: f64, button: MouseBtn, count: u8 },
    Drag { from_x: f64, from_y: f64, to_x: f64, to_y: f64 },
    Scroll { x: f64, y: f64, delta: i32 },
    Key { chord: Vec<String> },
    Text { text: String },
    Wait { ms: u64 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum SemanticAction {
    OpenUrl { url: String },
    FocusWindow { query: String },
    ClipboardPaste { text: Option<String>, press_enter: bool },
    GeminiHandoff { prompt: String, auto_paste: bool, auto_enter: bool },
    ClickUi {
        query: String,
        role: Option<String>,
        exact: bool,
        must_be_enabled: bool,
        button: MouseBtn,
        count: u8,
        timeout_ms: u64,
    },
    WaitUi {
        query: String,
        role: Option<String>,
        exact: bool,
        must_be_enabled: bool,
        gone: bool,
        timeout_ms: u64,
    },
    FillUi {
        query: String,
        role: Option<String>,
        exact: bool,
        text: String,
        clear: bool,
        press_enter: bool,
        submit_query: Option<String>,
        submit_role: Option<String>,
        submit_exact: bool,
        wait_submit_gone_ms: u64,
        timeout_ms: u64,
    },
}

/// Normalized `[0.0..1.0]` annotation shapes drawn over the monitor.
#[derive(Debug, Clone, PartialEq)]
pub enum OverlayShape {
    Box { x: f64, y: f64, w: f64, h: f64, label: String },
    Circle { x: f64, y: f64, radius_px: f64, label: String },
    Arrow { from_x: f64, from_y: f64, to_x: f64, to_y: f64 },
    Label { x: f64, y: f64, text: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ControlConfig {
    pub remote_enabled: bool,
    pub deadband_px: f64,
    pub esc_window_ms: u64,
    pub poll_interval_ms: u64,
}

impl Default for ControlConfig {
    fn default() -> Self {
        Self { remote_enabled: false, deadband_px: 6.0, esc_window_ms: 400, poll_interval_ms: 25 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ControlStatus {
    pub state: SessionState,
    pub remote_enabled: bool,
    pub session_id: String,
    pub generation_id: u64,
    pub scene_revision: u64,
    pub observation_id: Option<u64>,
    pub last_seq: u64,
    pub actions_done: u64,
    pub pause_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActionReceipt {
    pub seq: u64,
    pub detail: String,
    pub state: SessionState,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ControlError {
    RemoteDisabled,
    BadState(SessionState),
    StaleScene(String),
    Blocked(String),
    RepeatBlocked(String),
    ApprovalDenied(String),
    Backend(String),
    /// Action or approval aborted by pause/stop/shutdown.
    Cancelled,
    Closed,
}

impl ControlError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::RemoteDisabled => "REMOTE_DISABLED",
            Self::BadState(_) => "BAD_STATE",
            Self::StaleScene(_) => "STALE_SCENE",
            Self::Blocked(_) => "BLOCKED",
            Self::RepeatBlocked(_) => "REPEAT_BLOCKED",
            Self::ApprovalDenied(_) => "APPROVAL_DENIED",
            Self::Backend(_) => "BACKEND_ERROR",
            Self::Cancelled => "CANCELLED",
            Self::Closed => "CLOSED",
        }
    }
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadState(s) => write!(f, "{}: session is {s:?}", self.code()),
            Self::StaleScene(m)
            | Self::Blocked(m)
            | Self::RepeatBlocked(m)
            | Self::ApprovalDenied(m)
            | Self::Backend(m) => write!(f, "{}: {m}", self.code()),
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for ControlError {}
