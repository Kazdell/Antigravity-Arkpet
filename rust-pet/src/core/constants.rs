//! Shared application-wide constants, defaults, limits, and phase helpers.

pub const APP_TITLE: &str = "Antigravity Pet";
pub const DEFAULT_RIG_DATA_DIR: &str = r"D:\DesktopPet\rig-data";
pub const DEFAULT_APP_DIR: &str = r"D:\DesktopPet\app";

// Default user preferences (Settings / Pet identity)
pub const DEFAULT_USER_TITLE: &str = "Doctor";
pub const DEFAULT_PET_KEY: &str = "2013_cerber";
pub const DEFAULT_PET_ID: &str = "ark:2013_cerber";
pub const DEFAULT_LANG: &str = "vi";
pub const DEFAULT_HOTKEY: &str = "Alt+Space";
pub const DEFAULT_HUD_STYLE: &str = "top";
pub const DEFAULT_APPROVAL_MODE: &str = "auto";
pub const DEFAULT_CURRENCY: &str = "USD";
pub const DEFAULT_PINNED_QUOTA_ID: &str = "gemini-5h";
pub const DEFAULT_SOCIAL_FREQUENCY: &str = "balanced";
pub const DEFAULT_FOCUS_MINS: u64 = 25;

// Sizing, scaling & companion limits
pub const DEFAULT_DESKTOP_SIZE_PX: i32 = 152;
pub const MIN_DESKTOP_SIZE_PX: i32 = 96;
pub const MAX_DESKTOP_SIZE_PX: i32 = 240;
pub const COMPANION_MAX_SIZE_PX: i32 = 176;
pub const PET_HEIGHT_ASPECT_RATIO: f32 = 208.0 / 192.0;
pub const MAX_COMPANIONS: usize = 5;
pub const DEFAULT_SWARM_MAX_COMPANIONS: i32 = 3;
pub const RECENT_PETS_CAP: usize = 6;

// Shared motion, drag & bubble durations
pub const PET_WALK_SPEED_PX_SEC: f32 = 68.0;
pub const DRAG_THROW_MAX_VEL_PX_SEC: f32 = 900.0;
pub const HARD_LANDING_IMPACT_MIN_VEL: f32 = 160.0;
pub const HARD_LANDING_QUOTE_IMPACT_VEL: f32 = 220.0;
pub const LOCAL_BUBBLE_SECS: f32 = 2.6;
pub const LOCAL_BUBBLE_ALERT_SECS: f32 = 2.8;

// Main loop timer cadences & clamped frame dt
pub const FRAME_TIMER_ACTIVE_MS: u32 = 16;
pub const FRAME_TIMER_IDLE_MS: u32 = 33;
pub const FRAME_TIMER_STATIC_MS: u32 = 120;
pub const FRAME_TIMER_HIDDEN_MS: u32 = 250;
pub const SYNC_TIMER_ONLINE_MS: u32 = 500;
pub const SYNC_TIMER_HIDDEN_MS: u32 = 1500;
pub const TIMER_DND_MS: u32 = 1000;
pub const RENDER_DT_MIN_SECS: f32 = 0.005;
pub const RENDER_DT_MAX_SECS: f32 = 0.05;

// Runtime state filenames shared across IPC & security allow/deny rules
pub const PID_FILE_NAME: &str = "desktop-pet.pid";
pub const IPC_FILE_NAME: &str = "ipc.json";
pub const ASSISTANT_FILE_NAME: &str = "assistant.json";
pub const PET_CHAT_FILE_NAME: &str = "pet-chat.json";

/// Returns `true` when an Antigravity hook phase represents active agent work.
pub fn is_working_hook_phase(phase: &str) -> bool {
    matches!(
        phase,
        "editing" | "running" | "thinking" | "reading" | "searching"
    )
}
