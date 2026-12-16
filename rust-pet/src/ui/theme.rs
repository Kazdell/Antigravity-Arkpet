//! Shared Rhodes Obsidian v2 design tokens across Pet Studio, Quick Chat, Tray Menu, Approval Card, and HUD.

pub const BG_CANVAS: [u8; 4] = [13, 15, 20, 255];      // #0D0F14
pub const BG_RAIL: [u8; 4] = [18, 21, 30, 255];        // #12151E
pub const BG_INSPECTOR: [u8; 4] = [20, 24, 34, 255];   // #141822
pub const BG_CARD: [u8; 4] = [23, 27, 38, 255];        // #171B26
pub const BG_CARD_HOV: [u8; 4] = [31, 37, 51, 255];    // #1F2533
pub const BG_CARD_SEL: [u8; 4] = [34, 42, 60, 255];    // #222A3C
pub const BG_INSET: [u8; 4] = [9, 11, 16, 255];        // #090B10
pub const BG_BTN: [u8; 4] = [29, 35, 50, 255];         // #1D2332
pub const BG_BTN_HOV: [u8; 4] = [39, 47, 67, 255];     // #272F43

/// Win32 COLORREF (0x00BBGGRR) matching BG_INSET (#090B10) for child EDIT controls.
pub const EDIT_BG_COLORREF: u32 = 0x0010_0B09;
pub const EDIT_FG_COLORREF: u32 = 0x00F5_EDE8;

pub const INK_PRIMARY: [u8; 4] = [232, 237, 245, 255];   // #E8EDF5 (~14.6:1 on BG_CARD)
pub const INK_SECONDARY: [u8; 4] = [166, 178, 198, 255]; // #A6B2C6 (~7.9:1 on BG_CARD)
/// WCAG AA >= 4.5:1 muted ink on BG_CARD & BG_RAIL (#8896AE -> ~5.3:1 on #171B26).
pub const INK_MUTED: [u8; 4] = [136, 150, 174, 255];

/// Single vivid Primary CTA accent (1-Primary-Glow discipline).
pub const ACCENT_TOP: [u8; 4] = [75, 143, 248, 255];
pub const ACCENT_BOT: [u8; 4] = [37, 99, 235, 255];
pub const ACCENT_RGB: [u8; 3] = [59, 130, 246];
pub const ACCENT_SOFT_BG: [u8; 4] = [56, 98, 168, 44];
pub const ACCENT_SOFT_HOV: [u8; 4] = [56, 98, 168, 66];
pub const ACCENT_SOFT_FG: [u8; 4] = [164, 198, 245, 255];
pub const ACCENT_RING: [u8; 4] = [88, 138, 214, 130];
pub const TOGGLE_ON_BG: [u8; 4] = [62, 102, 168, 235];

pub const OK_SOFT_BG: [u8; 4] = [44, 118, 82, 42];
pub const OK_FG: [u8; 4] = [126, 206, 158, 255];
pub const WARN_FG: [u8; 4] = [250, 204, 21, 255];
pub const ERR_BG: [u8; 4] = [127, 29, 29, 242];
pub const ERR_FG: [u8; 4] = [254, 226, 226, 255];

pub const HAIRLINE: [u8; 4] = [255, 255, 255, 14];
pub const BORDER_INSET: [u8; 4] = [255, 255, 255, 22];
pub const TOP_RIM: [u8; 4] = [255, 255, 255, 22];
pub const TOP_RIM_CTA: [u8; 4] = [255, 255, 255, 48];

// Rhodes Obsidian v2 semantic & interactive tokens
#[allow(dead_code)]
pub const FOCUS_RING: [u8; 4] = [96, 165, 250, 255];         // #60A5FA
#[allow(dead_code)]
pub const SEMANTIC_DANGER: [u8; 4] = [252, 165, 165, 255]; // #FCA5A5
#[allow(dead_code)]
pub const DANGER_BAR: [u8; 4] = [239, 68, 68, 255];        // #EF4444
#[allow(dead_code)]
pub const WARN_BAR: [u8; 4] = [245, 158, 11, 255];
#[allow(dead_code)]
pub const OK_BAR: [u8; 4] = [52, 211, 153, 240];
#[allow(dead_code)]
pub const SUCCESS_BANNER_BG: [u8; 4] = [20, 48, 36, 244];
#[allow(dead_code)]
pub const HOVER_ROW_BG: [u8; 4] = [255, 255, 255, 10];
#[allow(dead_code)]
pub const STATUS_OFFLINE_DOT: [u8; 4] = [98, 109, 130, 245];
#[allow(dead_code)]
pub const AVATAR_RING_BG: [u8; 4] = [18, 23, 36, 255];

// Rarity signature colors
#[allow(dead_code)]
pub const RARITY_6: [u8; 4] = [245, 158, 11, 255];
#[allow(dead_code)]
pub const RARITY_5: [u8; 4] = [253, 230, 138, 255];
#[allow(dead_code)]
pub const RARITY_4: [u8; 4] = [167, 139, 250, 255];
#[allow(dead_code)]
pub const RARITY_LOW: [u8; 4] = [148, 163, 184, 255];
#[allow(dead_code)]
pub const RARITY_BOSS: [u8; 4] = [248, 113, 113, 255];

// Corner radii
#[allow(dead_code)]
pub const RAD_WINDOW: f32 = 12.0;
#[allow(dead_code)]
pub const RAD_CARD: f32 = 10.0;
#[allow(dead_code)]
pub const RAD_CTRL: f32 = 7.0;
#[allow(dead_code)]
pub const RAD_PILL: f32 = 999.0;

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DpiScale(pub f32);

#[allow(dead_code)]
impl DpiScale {
    pub const DEFAULT: Self = Self(1.0);

    pub fn from_dpi(dpi: u32) -> Self {
        Self((dpi as f32 / 96.0).clamp(1.0, 2.5))
    }

    #[inline]
    pub fn dp(self, logical: i32) -> i32 {
        (logical as f32 * self.0).round() as i32
    }

    #[inline]
    pub fn dpf(self, logical: f32) -> f32 {
        logical * self.0
    }
}

#[cfg(test)]
mod tests {
    use super::DpiScale;

    #[test]
    fn test_dpi_scale_clamping() {
        assert_eq!(DpiScale::from_dpi(0), DpiScale::DEFAULT);
        assert_eq!(DpiScale::from_dpi(72), DpiScale(1.0));
        assert_eq!(DpiScale::from_dpi(96), DpiScale(1.0));
        assert_eq!(DpiScale::from_dpi(120), DpiScale(1.25));
        assert_eq!(DpiScale::from_dpi(144), DpiScale(1.5));
        assert_eq!(DpiScale::from_dpi(240), DpiScale(2.5));
        assert_eq!(DpiScale::from_dpi(384), DpiScale(2.5));
    }

    #[test]
    fn test_dpi_scale_rounding() {
        let s125 = DpiScale(1.25);
        assert_eq!(s125.dp(10), 13);
        assert_eq!(s125.dp(11), 14);
        assert_eq!(s125.dp(12), 15);
        assert_eq!(DpiScale(1.5).dp(3), 5);
        assert_eq!(DpiScale::DEFAULT.dp(-5), -5);
        assert_eq!(DpiScale(1.5).dpf(1.5), 2.25);
    }
}
