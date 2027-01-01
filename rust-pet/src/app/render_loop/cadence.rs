use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::core::constants::{
    FRAME_TIMER_ACTIVE_MS, FRAME_TIMER_HIDDEN_MS, FRAME_TIMER_IDLE_MS, FRAME_TIMER_STATIC_MS,
    TIMER_DND_MS,
};
use crate::core::settings::clamp_pet_opacity;
use windows_sys::Win32::Foundation::{HWND, POINT};

use crate::platform::gfx::DibSurface;
use crate::platform::sys::is_antigravity_running;

#[repr(C)]
struct SystemPowerStatus {
    ac_line_status: u8,
    battery_flag: u8,
    battery_life_percent: u8,
    system_status_flag: u8,
    battery_life_time: u32,
    battery_full_life_time: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemPowerStatus(lp_system_power_status: *mut SystemPowerStatus) -> i32;
}

fn query_on_battery() -> bool {
    let mut sps = SystemPowerStatus {
        ac_line_status: 255,
        battery_flag: 0,
        battery_life_percent: 255,
        system_status_flag: 0,
        battery_life_time: u32::MAX,
        battery_full_life_time: u32::MAX,
    };
    let ok = unsafe { GetSystemPowerStatus(&mut sps) };
    ok != 0 && sps.ac_line_status == 0
}

const BG_POLL_ACTIVE_MS: u64 = 2_500;
const BG_POLL_LOW_POWER_STEPS: u32 = 6; // 6 * 2.5s = 15s

pub(crate) const AFK_MILD_SECS: f32 = 15.0;
pub(crate) const FRAME_TIMER_AFK_MILD_MS: u32 = 50;
pub(crate) const FRAME_TIMER_CALM_IDLE_MS: u32 = 50;
pub(crate) const AFK_SOFT_SECS: f32 = 60.0;
pub(crate) const FRAME_TIMER_AFK_SOFT_MS: u32 = 66;

struct BgPollCache {
    agy_running: Arc<AtomicBool>,
    on_battery: Arc<AtomicBool>,
    low_power: Arc<AtomicBool>,
}

static BG_POLL_CACHE: OnceLock<BgPollCache> = OnceLock::new();

#[cfg(test)]
pub(crate) fn desired_bg_poll_interval_ms(low_power: bool) -> u64 {
    if low_power {
        BG_POLL_ACTIVE_MS * (BG_POLL_LOW_POWER_STEPS as u64)
    } else {
        BG_POLL_ACTIVE_MS
    }
}

fn bg_poll_cache() -> &'static BgPollCache {
    BG_POLL_CACHE.get_or_init(|| {
        let agy_running = Arc::new(AtomicBool::new(is_antigravity_running()));
        let on_battery = Arc::new(AtomicBool::new(query_on_battery()));
        let low_power = Arc::new(AtomicBool::new(false));
        let agy_bg = Arc::clone(&agy_running);
        let bat_bg = Arc::clone(&on_battery);
        let lp_bg = Arc::clone(&low_power);
        let _ = std::thread::Builder::new()
            .name("pet-bg-poll".into())
            .spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_millis(BG_POLL_ACTIVE_MS));
                if lp_bg.load(Ordering::Relaxed) {
                    for _ in 1..BG_POLL_LOW_POWER_STEPS {
                        if !lp_bg.load(Ordering::Relaxed) {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(BG_POLL_ACTIVE_MS));
                    }
                }
                agy_bg.store(is_antigravity_running(), Ordering::Relaxed);
                bat_bg.store(query_on_battery(), Ordering::Relaxed);
            });
        BgPollCache {
            agy_running,
            on_battery,
            low_power,
        }
    })
}

pub(super) fn set_bg_poll_low_power(low_power: bool) {
    if let Some(cache) = BG_POLL_CACHE.get() {
        cache.low_power.store(low_power, Ordering::Relaxed);
    }
}

pub(super) fn cached_antigravity_running() -> bool {
    bg_poll_cache().agy_running.load(Ordering::Relaxed)
}

/// Returns whether the host is currently running on battery power (cached off-thread).
pub(crate) fn is_on_battery() -> bool {
    bg_poll_cache().on_battery.load(Ordering::Relaxed)
}

#[cfg(test)]
pub(crate) fn desired_frame_timer_ms(
    visible: bool,
    meeting_dnd: bool,
    is_active: bool,
    static_idle: bool,
) -> u32 {
    desired_frame_timer_ms_ex(visible, meeting_dnd, is_active, static_idle, "60", false, 0)
}

#[cfg(test)]
pub(crate) fn desired_frame_timer_ms_ex(
    visible: bool,
    meeting_dnd: bool,
    is_active: bool,
    static_idle: bool,
    fps_mode: &str,
    on_battery: bool,
    companion_count: usize,
) -> u32 {
    desired_frame_timer_ms_power(
        visible,
        meeting_dnd,
        false,
        is_active,
        static_idle,
        fps_mode,
        on_battery,
        companion_count,
        0.0,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn desired_frame_timer_ms_power(
    visible: bool,
    meeting_dnd: bool,
    power_paused: bool,
    is_active: bool,
    static_idle: bool,
    fps_mode: &str,
    on_battery: bool,
    companion_count: usize,
    idle_secs: f32,
) -> u32 {
    desired_frame_timer_ms_motion(
        visible,
        meeting_dnd,
        power_paused,
        is_active,
        static_idle,
        fps_mode,
        on_battery,
        companion_count,
        true,
        idle_secs,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn desired_frame_timer_ms_motion(
    visible: bool,
    meeting_dnd: bool,
    power_paused: bool,
    is_active: bool,
    static_idle: bool,
    fps_mode: &str,
    on_battery: bool,
    companion_count: usize,
    is_moving: bool,
    idle_secs: f32,
) -> u32 {
    if meeting_dnd || power_paused {
        return TIMER_DND_MS;
    }
    if !visible {
        return FRAME_TIMER_HIDDEN_MS;
    }
    let eco = fps_mode.eq_ignore_ascii_case("eco") || on_battery || companion_count >= 3;
    let cap_30 = fps_mode.trim() == "30";
    let base = if is_active {
        if eco || cap_30 {
            33
        } else {
            FRAME_TIMER_ACTIVE_MS
        }
    } else if static_idle {
        FRAME_TIMER_STATIC_MS
    } else if eco {
        66
    } else if !is_moving {
        FRAME_TIMER_CALM_IDLE_MS
    } else if cap_30 {
        FRAME_TIMER_IDLE_MS.max(33)
    } else {
        FRAME_TIMER_IDLE_MS
    };
    if idle_secs >= AFK_SOFT_SECS {
        base.max(FRAME_TIMER_AFK_SOFT_MS)
    } else if !is_active && !static_idle && idle_secs >= AFK_MILD_SECS {
        base.max(FRAME_TIMER_AFK_MILD_MS)
    } else {
        base
    }
}

/// Frame identity key for zero-dirty-frame skip and alpha-only fast presentation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FrameDirtyKey {
    pub clip: String,
    pub track_time_q: u32,
    pub facing_left: bool,
    pub opacity: u8,
    pub hover_dim_alpha: u8,
    pub hud_sig: u64,
    pub win_w: i32,
    pub win_h: i32,
}

impl FrameDirtyKey {
    /// True when only opacity or hover dim alpha changed while pose, HUD, and canvas size are unchanged.
    pub fn only_alpha_changed(&self, prev: &Self) -> bool {
        self.clip == prev.clip
            && self.track_time_q == prev.track_time_q
            && self.facing_left == prev.facing_left
            && self.hud_sig == prev.hud_sig
            && self.win_w == prev.win_w
            && self.win_h == prev.win_h
            && (self.opacity != prev.opacity || self.hover_dim_alpha != prev.hover_dim_alpha)
    }
}

/// Returns true only when the frame key is unchanged AND all dynamic animation guards are inactive.
pub fn can_skip_dirty_frame(
    prev: Option<&FrameDirtyKey>,
    curr: &FrameDirtyKey,
    grab_sway_active: bool,
    has_active_particles: bool,
    has_active_bubble: bool,
    has_animated_hud: bool,
) -> bool {
    if grab_sway_active || has_active_particles || has_active_bubble || has_animated_hud {
        return false;
    }
    prev == Some(curr)
}

pub(super) const HOVER_TRANSLUCENT_ALPHA: u8 = 72;

pub(super) fn compute_effective_alpha(pet_opacity: u8, ghost_dim: bool, hover_translucent: bool) -> u8 {
    let base = ((clamp_pet_opacity(pet_opacity) as u32 * 255 + 50) / 100).min(255) as u8;
    if hover_translucent {
        base.min(HOVER_TRANSLUCENT_ALPHA)
    } else if ghost_dim {
        ((base as u32 * 209) >> 8) as u8
    } else {
        base
    }
}

static LAST_DIRTY_KEY: OnceLock<Mutex<Option<FrameDirtyKey>>> = OnceLock::new();
static LAST_PRESENT_GATE: OnceLock<Mutex<crate::platform::gfx::LayeredPresentGate>> = OnceLock::new();
static ANIM_FRAME_SEQ: AtomicU32 = AtomicU32::new(1);

pub(super) fn next_anim_track_q(is_static: bool) -> u32 {
    if is_static {
        0
    } else {
        ANIM_FRAME_SEQ.fetch_add(1, Ordering::Relaxed).max(1)
    }
}

pub(super) fn get_last_dirty_key() -> Option<FrameDirtyKey> {
    LAST_DIRTY_KEY
        .get_or_init(|| Mutex::new(None))
        .lock()
        .ok()
        .and_then(|g| g.clone())
}

pub(super) fn present_layered_surface_alpha(hwnd: HWND, surface: &DibSurface, pt_dst: POINT, alpha: u8) {
    let gate = LAST_PRESENT_GATE.get_or_init(|| Mutex::new(crate::platform::gfx::LayeredPresentGate::default()));
    if let Ok(mut g) = gate.lock() {
        crate::platform::gfx::present_layered_surface_if_dirty(hwnd, surface, pt_dst, alpha, &mut g);
    } else {
        crate::platform::gfx::present_layered_surface_alpha(hwnd, surface, pt_dst, alpha);
    }
}

pub(super) fn set_last_dirty_key(key: Option<FrameDirtyKey>) {
    if let Ok(mut g) = LAST_DIRTY_KEY.get_or_init(|| Mutex::new(None)).lock() {
        *g = key;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        can_skip_dirty_frame, compute_effective_alpha, desired_bg_poll_interval_ms,
        desired_frame_timer_ms, desired_frame_timer_ms_ex, desired_frame_timer_ms_power,
        FrameDirtyKey, AFK_MILD_SECS, AFK_SOFT_SECS, FRAME_TIMER_AFK_MILD_MS,
        FRAME_TIMER_AFK_SOFT_MS, HOVER_TRANSLUCENT_ALPHA,
    };
    use crate::core::constants::{
        FRAME_TIMER_ACTIVE_MS, FRAME_TIMER_HIDDEN_MS, FRAME_TIMER_IDLE_MS, FRAME_TIMER_STATIC_MS,
        TIMER_DND_MS,
    };

    fn sample_key() -> FrameDirtyKey {
        FrameDirtyKey {
            clip: "idle".into(),
            track_time_q: 0,
            facing_left: false,
            opacity: 100,
            hover_dim_alpha: 255,
            hud_sig: 42,
            win_w: 380,
            win_h: 320,
        }
    }

    #[test]
    fn test_desired_frame_timer_ms_cadences() {
        assert_eq!(desired_frame_timer_ms(true, true, true, true), TIMER_DND_MS);
        assert_eq!(desired_frame_timer_ms(false, false, true, false), FRAME_TIMER_HIDDEN_MS);
        assert_eq!(desired_frame_timer_ms(true, false, true, true), FRAME_TIMER_ACTIVE_MS);
        assert_eq!(desired_frame_timer_ms(true, false, false, true), FRAME_TIMER_STATIC_MS);
        assert_eq!(desired_frame_timer_ms(true, false, false, false), FRAME_TIMER_IDLE_MS);
    }

    #[test]
    fn test_fps_modes_battery_and_companions() {
        // 60 FPS mode on AC with < 3 companions
        assert_eq!(desired_frame_timer_ms_ex(true, false, true, false, "60", false, 2), FRAME_TIMER_ACTIVE_MS);
        assert_eq!(desired_frame_timer_ms_ex(true, false, false, false, "60", false, 2), FRAME_TIMER_IDLE_MS);

        // 30 FPS mode caps active to 33ms
        assert_eq!(desired_frame_timer_ms_ex(true, false, true, false, "30", false, 0), 33);
        assert_eq!(desired_frame_timer_ms_ex(true, false, false, false, "30", false, 0), 33);

        // Eco mode drops active -> 33ms, idle -> 66ms
        assert_eq!(desired_frame_timer_ms_ex(true, false, true, false, "eco", false, 0), 33);
        assert_eq!(desired_frame_timer_ms_ex(true, false, false, false, "eco", false, 0), 66);

        // On battery automatically enforces eco tier even in "60" mode
        assert_eq!(desired_frame_timer_ms_ex(true, false, true, false, "60", true, 0), 33);
        assert_eq!(desired_frame_timer_ms_ex(true, false, false, false, "60", true, 0), 66);

        // >= 3 companions automatically enforces eco tier even on AC in "60" mode
        assert_eq!(desired_frame_timer_ms_ex(true, false, true, false, "60", false, 3), 33);
        assert_eq!(desired_frame_timer_ms_ex(true, false, false, false, "60", false, 3), 66);

        // Static idle preserves slow static timer
        assert_eq!(desired_frame_timer_ms_ex(true, false, false, true, "eco", true, 4), FRAME_TIMER_STATIC_MS);
    }

    #[test]
    fn test_dirty_guard_never_skips_active_effects() {
        let k = sample_key();
        assert!(!can_skip_dirty_frame(None, &k, false, false, false, false));
        assert!(can_skip_dirty_frame(Some(&k), &k, false, false, false, false));

        // Any single active guard must force false
        assert!(!can_skip_dirty_frame(Some(&k), &k, true, false, false, false));
        assert!(!can_skip_dirty_frame(Some(&k), &k, false, true, false, false));
        assert!(!can_skip_dirty_frame(Some(&k), &k, false, false, true, false));
        assert!(!can_skip_dirty_frame(Some(&k), &k, false, false, false, true));

        // Alpha-only change triggers alpha-only fast path, not full skip
        let mut k_alpha = k.clone();
        k_alpha.hover_dim_alpha = HOVER_TRANSLUCENT_ALPHA;
        assert!(!can_skip_dirty_frame(Some(&k), &k_alpha, false, false, false, false));
        assert!(k_alpha.only_alpha_changed(&k));

        // Pose change is not alpha-only
        let mut k_pose = k.clone();
        k_pose.facing_left = true;
        assert!(!k_pose.only_alpha_changed(&k));
    }

    #[test]
    fn test_effective_alpha_clamps_and_dims() {
        assert_eq!(compute_effective_alpha(100, false, false), 255);
        assert_eq!(compute_effective_alpha(10, false, false), 89); // clamped to 35%
        assert_eq!(compute_effective_alpha(100, false, true), HOVER_TRANSLUCENT_ALPHA);
        assert!(compute_effective_alpha(100, true, false) < 255);
    }

    #[test]
    fn test_power_pause_and_afk_auto_throttle() {
        // Power pause (display off / session locked / suspend) overrides active 60 FPS
        assert_eq!(
            desired_frame_timer_ms_power(true, false, true, true, false, "60", false, 0, 0.0),
            TIMER_DND_MS
        );
        // Below soft AFK threshold keeps normal 60/30 FPS
        assert_eq!(
            desired_frame_timer_ms_power(true, false, false, true, false, "60", false, 0, AFK_SOFT_SECS - 1.0),
            FRAME_TIMER_ACTIVE_MS
        );
        // AFK (>= 60s, including long AFK) stays smooth at 15 FPS (66ms), preserving slower static_idle (120ms)
        assert_eq!(
            desired_frame_timer_ms_power(true, false, false, false, false, "60", false, 0, AFK_SOFT_SECS),
            FRAME_TIMER_AFK_SOFT_MS
        );
        assert_eq!(
            desired_frame_timer_ms_power(true, false, false, false, false, "60", false, 0, 600.0),
            FRAME_TIMER_AFK_SOFT_MS
        );
        assert_eq!(
            desired_frame_timer_ms_power(true, false, false, false, true, "60", false, 0, 600.0),
            FRAME_TIMER_STATIC_MS
        );
        // Adaptive bg-poll interval backs off 2.5s -> 15s in low-power mode
        assert_eq!(desired_bg_poll_interval_ms(false), 2_500);
        assert_eq!(desired_bg_poll_interval_ms(true), 15_000);
    }

    #[test]
    fn test_afk_idle_tiers_0_15_60() {
        // 0s idle: full idle / active frame rates
        assert_eq!(
            desired_frame_timer_ms_power(true, false, false, false, false, "60", false, 0, 0.0),
            FRAME_TIMER_IDLE_MS
        );
        assert_eq!(
            desired_frame_timer_ms_power(true, false, false, true, false, "60", false, 0, AFK_MILD_SECS),
            FRAME_TIMER_ACTIVE_MS
        );
        // 15s idle (mild AFK): drops idle animation to 20 FPS (50ms), preserves static_idle
        assert_eq!(
            desired_frame_timer_ms_power(true, false, false, false, false, "60", false, 0, AFK_MILD_SECS),
            FRAME_TIMER_AFK_MILD_MS
        );
        assert_eq!(
            desired_frame_timer_ms_power(true, false, false, false, true, "60", false, 0, AFK_MILD_SECS),
            FRAME_TIMER_STATIC_MS
        );
        // 60s idle (soft AFK): drops to 15 FPS (66ms)
        assert_eq!(
            desired_frame_timer_ms_power(true, false, false, false, false, "60", false, 0, AFK_SOFT_SECS),
            FRAME_TIMER_AFK_SOFT_MS
        );
    }

    #[test]
    fn test_motion_idle_cadence_tiers() {
        use super::{desired_frame_timer_ms_motion, FRAME_TIMER_CALM_IDLE_MS};
        // Stationary breathing idle at os_idle=0 drops to 20 FPS (50ms)
        assert_eq!(
            desired_frame_timer_ms_motion(true, false, false, false, false, "60", false, 0, false, 0.0),
            FRAME_TIMER_CALM_IDLE_MS
        );
        // Walking keeps smooth 30 FPS (33ms)
        assert_eq!(
            desired_frame_timer_ms_motion(true, false, false, false, false, "60", false, 0, true, 0.0),
            FRAME_TIMER_IDLE_MS
        );
        // Active grab/throw/oneshot keeps 60 FPS (16ms)
        assert_eq!(
            desired_frame_timer_ms_motion(true, false, false, true, false, "60", false, 0, false, 0.0),
            FRAME_TIMER_ACTIVE_MS
        );
        // Soft AFK (60s) still steps stationary idle down to 66ms (15 FPS)
        assert_eq!(
            desired_frame_timer_ms_motion(true, false, false, false, false, "60", false, 0, false, AFK_SOFT_SECS),
            FRAME_TIMER_AFK_SOFT_MS
        );
    }
}