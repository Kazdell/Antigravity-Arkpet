//! Hard Global Kill-Switch (< 5ms) for Local Reflex Engine (Sub-Plan 14D).
//!
//! Two independent tiers (zero dependency on UI message loop):
//! 1. Inline hot-path poll (< 0.1ms): `AtomicBool` + `GetAsyncKeyState(VK_ESCAPE)` + optional F8 / corner escape.
//! 2. Dedicated ultra-lightweight `WH_KEYBOARD_LL` hook thread with its own `GetMessageW` loop;
//!    `PeekMessageW` + `sync_channel` handshake ensures the queue exists before `Drop` can post `WM_QUIT`.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::Arc;
use std::thread::JoinHandle;

use windows_sys::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_F8, VK_PAUSE, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetCursorPos, GetMessageW, PeekMessageW, PostThreadMessageW,
    SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, MSG, PM_NOREMOVE,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN,
};

/// Monotonic hook trip counters (never blindly reset across instances, preventing cross-session clobber).
static GLOBAL_ESC_TRIP_SEQ: AtomicU64 = AtomicU64::new(0);
static GLOBAL_F8_TRIP_SEQ: AtomicU64 = AtomicU64::new(0);
/// Refcount of active hook instances that enabled F8 so `ll_keyboard_proc` respects `cfg.enable_f8`.
static HOOK_F8_ENABLED_REFS: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && (wparam == WM_KEYDOWN as WPARAM || wparam == WM_SYSKEYDOWN as WPARAM) {
        let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
        if kb.vkCode == u32::from(VK_ESCAPE) {
            GLOBAL_ESC_TRIP_SEQ.fetch_add(1, Ordering::Release);
        } else if kb.vkCode == u32::from(VK_F8) && HOOK_F8_ENABLED_REFS.load(Ordering::Acquire) > 0 {
            GLOBAL_F8_TRIP_SEQ.fetch_add(1, Ordering::Release);
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

/// Configuration for emergency stop triggers on `KillSwitch`.
#[derive(Debug, Clone, Copy)]
pub struct KillSwitchConfig {
    pub enable_f8: bool,
    pub enable_ctrl_shift_pause: bool,
    pub enable_corner_escape: bool,
    pub corner_px: i32,
}

impl Default for KillSwitchConfig {
    fn default() -> Self {
        Self {
            enable_f8: true,
            enable_ctrl_shift_pause: true,
            enable_corner_escape: true,
            corner_px: 2,
        }
    }
}

/// Pure helper checking if a cursor coordinate is inside the top-left corner escape zone.
pub fn is_in_escape_corner(x: i32, y: i32, corner_px: i32) -> bool {
    let c = corner_px.max(0);
    x >= 0 && x <= c && y >= 0 && y <= c
}

/// Global hard kill-switch with inline < 0.1ms poll and optional dedicated WH_KEYBOARD_LL thread.
pub struct KillSwitch {
    tripped: Arc<AtomicBool>,
    cfg: KillSwitchConfig,
    use_os_poll: bool,
    esc_baseline: u64,
    f8_baseline: u64,
    f8_ref_held: bool,
    hook_tid: Arc<AtomicU32>,
    hook_thread: Option<JoinHandle<()>>,
}

impl KillSwitch {
    /// Headless kill-switch for deterministic tests (never installs OS hooks or calls Win32 input).
    #[cfg(test)]
    pub fn new_headless() -> Self {
        Self {
            tripped: Arc::new(AtomicBool::new(false)),
            cfg: KillSwitchConfig::default(),
            use_os_poll: false,
            esc_baseline: GLOBAL_ESC_TRIP_SEQ.load(Ordering::Acquire),
            f8_baseline: GLOBAL_F8_TRIP_SEQ.load(Ordering::Acquire),
            f8_ref_held: false,
            hook_tid: Arc::new(AtomicU32::new(0)),
            hook_thread: None,
        }
    }

    /// Arms both Tier 1 (inline `GetAsyncKeyState` + corner escape) and Tier 2 (`WH_KEYBOARD_LL` thread).
    /// Synchronizes via `PeekMessageW` + `sync_channel(1)` so `Drop` can never deadlock on an uncreated queue.
    pub fn arm_with_hook(cfg: KillSwitchConfig) -> Self {
        let esc_baseline = GLOBAL_ESC_TRIP_SEQ.load(Ordering::Acquire);
        let f8_baseline = GLOBAL_F8_TRIP_SEQ.load(Ordering::Acquire);
        if cfg.enable_f8 {
            HOOK_F8_ENABLED_REFS.fetch_add(1, Ordering::AcqRel);
        }
        let tripped = Arc::new(AtomicBool::new(false));
        let tripped_t = Arc::clone(&tripped);
        let hook_tid = Arc::new(AtomicU32::new(0));
        let tid_clone = Arc::clone(&hook_tid);
        let (ready_tx, ready_rx) = sync_channel::<u32>(1);

        let handle = std::thread::Builder::new()
            .name("arkpet-killswitch".into())
            .spawn(move || unsafe {
                let mut msg: MSG = std::mem::zeroed();
                // Force OS thread message queue creation BEFORE publishing tid so PostThreadMessageW never fails.
                let _ = PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
                let tid = GetCurrentThreadId();
                tid_clone.store(tid, Ordering::Release);

                let hook: HHOOK = SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(ll_keyboard_proc),
                    std::ptr::null_mut() as HINSTANCE,
                    0,
                );
                let _ = ready_tx.send(tid);

                if !tripped_t.load(Ordering::Acquire) {
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        if tripped_t.load(Ordering::Acquire) {
                            break;
                        }
                    }
                }
                if !hook.is_null() {
                    let _ = UnhookWindowsHookEx(hook);
                }
            })
            .ok();

        if handle.is_some() {
            let _ = ready_rx.recv();
        }

        Self {
            tripped,
            cfg,
            use_os_poll: true,
            esc_baseline,
            f8_baseline,
            f8_ref_held: cfg.enable_f8,
            hook_tid,
            hook_thread: handle,
        }
    }

    /// Manually trips the kill-switch (e.g. from unit tests).
    #[cfg(test)]
    pub fn trip(&self) {
        self.tripped.store(true, Ordering::Release);
    }

    /// Tier 1 inline hot-path poll (< 0.1ms): checks atomic flag, global hook seq, ESC, F8, Ctrl+Shift+Pause, corner.
    pub fn is_tripped(&self) -> bool {
        if self.tripped.load(Ordering::Acquire) {
            return true;
        }
        if !self.use_os_poll {
            return false;
        }
        if GLOBAL_ESC_TRIP_SEQ.load(Ordering::Acquire) != self.esc_baseline {
            self.tripped.store(true, Ordering::Release);
            return true;
        }
        if self.cfg.enable_f8 && GLOBAL_F8_TRIP_SEQ.load(Ordering::Acquire) != self.f8_baseline {
            self.tripped.store(true, Ordering::Release);
            return true;
        }
        unsafe {
            if GetAsyncKeyState(i32::from(VK_ESCAPE)) < 0 {
                self.tripped.store(true, Ordering::Release);
                return true;
            }
            if self.cfg.enable_f8 && GetAsyncKeyState(i32::from(VK_F8)) < 0 {
                self.tripped.store(true, Ordering::Release);
                return true;
            }
            if self.cfg.enable_ctrl_shift_pause
                && GetAsyncKeyState(i32::from(VK_CONTROL)) < 0
                && GetAsyncKeyState(i32::from(VK_SHIFT)) < 0
                && GetAsyncKeyState(i32::from(VK_PAUSE)) < 0
            {
                self.tripped.store(true, Ordering::Release);
                return true;
            }
            if self.cfg.enable_corner_escape {
                let mut pt = POINT { x: 100, y: 100 };
                if GetCursorPos(&mut pt) != 0 && is_in_escape_corner(pt.x, pt.y, self.cfg.corner_px) {
                    self.tripped.store(true, Ordering::Release);
                    return true;
                }
            }
        }
        false
    }

    /// Releases any held mouse buttons and modifier keys so Windows never gets stuck input on abort.
    pub fn release_held_inputs(&self) {
        if self.use_os_poll {
            super::input::release_all_inputs();
        }
    }
}

impl Drop for KillSwitch {
    fn drop(&mut self) {
        self.tripped.store(true, Ordering::Release);
        if self.f8_ref_held {
            self.f8_ref_held = false;
            HOOK_F8_ENABLED_REFS.fetch_sub(1, Ordering::AcqRel);
        }
        let tid = self.hook_tid.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
        if let Some(h) = self.hook_thread.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_14d_headless_killswitch_trip_and_corner_escape() {
        let ks = KillSwitch::new_headless();
        assert!(!ks.is_tripped());
        ks.trip();
        assert!(ks.is_tripped());
        assert!(is_in_escape_corner(0, 0, 2));
        assert!(is_in_escape_corner(2, 2, 2));
        assert!(!is_in_escape_corner(10, 0, 2));
        assert!(!is_in_escape_corner(-1, 0, 2));
    }

    #[test]
    fn test_14p5_b1_i6_arm_drop_no_deadlock_and_no_cross_session_reset() {
        // B1: Repeated arm + immediate drop must never deadlock on message queue creation.
        for _ in 0..5 {
            let ks = KillSwitch::arm_with_hook(KillSwitchConfig {
                enable_f8: false,
                enable_ctrl_shift_pause: false,
                enable_corner_escape: false,
                corner_px: 0,
            });
            drop(ks);
        }
        // I6: Arming a second KillSwitch must NOT clobber an already-tripped hook sequence on the first.
        let ks1 = KillSwitch::arm_with_hook(KillSwitchConfig {
            enable_f8: false,
            enable_ctrl_shift_pause: false,
            enable_corner_escape: false,
            corner_px: 0,
        });
        GLOBAL_F8_TRIP_SEQ.fetch_add(1, Ordering::Release);
        assert!(!ks1.is_tripped(), "enable_f8=false must ignore F8 trip sequence");

        GLOBAL_ESC_TRIP_SEQ.fetch_add(1, Ordering::Release);
        let ks2 = KillSwitch::arm_with_hook(KillSwitchConfig {
            enable_f8: true,
            enable_ctrl_shift_pause: false,
            enable_corner_escape: false,
            corner_px: 0,
        });
        assert!(ks1.is_tripped(), "arming ks2 must not reset ks1 ESC trip");
        assert!(!ks2.is_tripped(), "ks2 starts with fresh baseline seq");
        drop(ks2);
        drop(ks1);
    }
}
