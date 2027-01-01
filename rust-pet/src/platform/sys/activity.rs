//! SP-5: Zero-lock `AppActivityState` (`AtomicU8`) shared across render timers & background workers.
//! Encodes `STUDIO_OPEN`, `PET_IDLE`, `WINDOW_OCCLUDED`, and `ACTIVE_TAB` (0..=31) in 1 atomic byte.

use std::sync::atomic::{AtomicU8, Ordering};

pub const FLAG_STUDIO_OPEN: u8 = 1 << 0;
pub const FLAG_PET_IDLE: u8 = 1 << 1;
pub const FLAG_WINDOW_OCCLUDED: u8 = 1 << 2;
pub const TAB_SYSTEM_INDEX: u8 = 6; // Matches StudioTab::System as u8

const FLAGS_MASK: u8 = FLAG_STUDIO_OPEN | FLAG_PET_IDLE | FLAG_WINDOW_OCCLUDED;
const TAB_SHIFT: u32 = 3;
const TAB_MAX: u8 = 0x1F; // 5 bits -> 0..=31

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ActivitySnapshot {
    pub studio_open: bool,
    pub pet_idle: bool,
    pub window_occluded: bool,
    pub active_tab: u8,
}

impl ActivitySnapshot {
    #[inline]
    pub const fn from_raw(raw: u8) -> Self {
        Self {
            studio_open: (raw & FLAG_STUDIO_OPEN) != 0,
            pet_idle: (raw & FLAG_PET_IDLE) != 0,
            window_occluded: (raw & FLAG_WINDOW_OCCLUDED) != 0,
            active_tab: raw >> TAB_SHIFT,
        }
    }
}

/// Lock-free single-byte activity state for coordinating UI timers and background pollers.
pub struct AppActivityState {
    bits: AtomicU8,
}

static APP_ACTIVITY: AppActivityState = AppActivityState::new();

#[inline]
pub fn app_activity() -> &'static AppActivityState {
    &APP_ACTIVITY
}

impl Default for AppActivityState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppActivityState {
    pub const fn new() -> Self {
        Self {
            bits: AtomicU8::new(0),
        }
    }

    #[inline]
    pub fn snapshot(&self) -> ActivitySnapshot {
        ActivitySnapshot::from_raw(self.bits.load(Ordering::Acquire))
    }

    #[inline]
    pub fn set_flag(&self, bit: u8, enabled: bool) {
        let masked = bit & FLAGS_MASK;
        if enabled {
            self.bits.fetch_or(masked, Ordering::AcqRel);
        } else {
            self.bits.fetch_and(!masked, Ordering::AcqRel);
        }
    }

    #[allow(dead_code)]
    #[inline]
    pub fn has_flag(&self, bit: u8) -> bool {
        (self.bits.load(Ordering::Acquire) & (bit & FLAGS_MASK)) != 0
    }

    #[inline]
    pub fn set_studio_open(&self, open: bool) {
        self.set_flag(FLAG_STUDIO_OPEN, open);
    }

    #[allow(dead_code)]
    #[inline]
    pub fn is_studio_open(&self) -> bool {
        self.has_flag(FLAG_STUDIO_OPEN)
    }

    #[inline]
    pub fn set_pet_idle(&self, idle: bool) {
        self.set_flag(FLAG_PET_IDLE, idle);
    }

    #[allow(dead_code)]
    #[inline]
    pub fn is_pet_idle(&self) -> bool {
        self.has_flag(FLAG_PET_IDLE)
    }

    #[inline]
    pub fn set_window_occluded(&self, occluded: bool) {
        self.set_flag(FLAG_WINDOW_OCCLUDED, occluded);
    }

    #[allow(dead_code)]
    #[inline]
    pub fn is_window_occluded(&self) -> bool {
        self.has_flag(FLAG_WINDOW_OCCLUDED)
    }

    /// Returns true when Studio is visible and the System tab is active.
    #[inline]
    pub fn is_system_tab_open(&self) -> bool {
        let s = self.snapshot();
        s.studio_open && s.active_tab == TAB_SYSTEM_INDEX
    }

    /// Updates the 5-bit active Studio tab index (clamped to `0..=31`) without disturbing flags.
    pub fn set_active_tab(&self, tab: u8) {
        let encoded = (tab & TAB_MAX) << TAB_SHIFT;
        let _ = self
            .bits
            .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                Some((cur & FLAGS_MASK) | encoded)
            });
    }

    #[allow(dead_code)]
    #[inline]
    pub fn active_tab(&self) -> u8 {
        self.bits.load(Ordering::Acquire) >> TAB_SHIFT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sp5_flags_and_active_tab_update_independently() {
        let st = AppActivityState::new();
        assert_eq!(st.snapshot(), ActivitySnapshot::default());

        st.set_studio_open(true);
        st.set_active_tab(5);
        st.set_pet_idle(true);
        let snap = st.snapshot();
        assert!(snap.studio_open);
        assert!(snap.pet_idle);
        assert!(!snap.window_occluded);
        assert_eq!(snap.active_tab, 5);

        st.set_window_occluded(true);
        st.set_studio_open(false);
        st.set_active_tab(12);
        let snap2 = st.snapshot();
        assert!(!snap2.studio_open);
        assert!(snap2.pet_idle);
        assert!(snap2.window_occluded);
        assert_eq!(snap2.active_tab, 12);

        // Max 5-bit tab value (31) preserves all flags.
        st.set_active_tab(31);
        assert_eq!(st.active_tab(), 31);
        assert!(st.is_pet_idle());
        assert!(st.is_window_occluded());
    }

    #[test]
    fn is_system_tab_open_requires_studio_open_and_system_tab() {
        let st = AppActivityState::new();
        assert!(!st.is_system_tab_open());

        st.set_active_tab(TAB_SYSTEM_INDEX);
        assert!(!st.is_system_tab_open());

        st.set_studio_open(true);
        assert!(st.is_system_tab_open());

        st.set_active_tab(TAB_SYSTEM_INDEX.wrapping_sub(1));
        assert!(!st.is_system_tab_open());

        st.set_active_tab(TAB_SYSTEM_INDEX);
        st.set_studio_open(false);
        assert!(!st.is_system_tab_open());
    }
}