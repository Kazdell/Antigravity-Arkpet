//! Shared PRTS Tactical Obsidian design tokens across Pet Studio, Quick Chat, Tray Menu, Approval Card, and HUD.
//! Spec reference: `D:\DesktopPet\DESIGN.md`.

// Surface hierarchy (0 card-in-card nesting)
pub const BG_CANVAS: [u8; 4] = [11, 14, 20, 255];      // #0B0E14
pub const BG_SURFACE: [u8; 4] = [18, 23, 33, 255];     // #121721
pub const BG_SURFACE_TOP: [u8; 4] = [23, 29, 42, 255]; // #171D2A
pub const BG_ELEVATED: [u8; 4] = [26, 34, 48, 255];    // #1A2230
pub const BG_ELEVATED_HOV: [u8; 4] = [36, 46, 66, 255]; // #242E42
pub const BG_INSET: [u8; 4] = [8, 11, 16, 255];        // #080B10

// Backward-compatible surface aliases mapped to PRTS tokens
pub const BG_RAIL: [u8; 4] = BG_CANVAS;
#[allow(dead_code)]
pub const BG_INSPECTOR: [u8; 4] = BG_SURFACE;
pub const BG_CARD: [u8; 4] = BG_SURFACE;
pub const BG_CARD_HOV: [u8; 4] = BG_ELEVATED;
pub const BG_CARD_SEL: [u8; 4] = BG_ELEVATED;
pub const BG_BTN: [u8; 4] = BG_ELEVATED;
pub const BG_BTN_TOP: [u8; 4] = [32, 42, 58, 255];     // #202A3A
pub const BG_BTN_HOV: [u8; 4] = BG_ELEVATED_HOV;

/// Unpremultiplied RGBA canvas background (translucent obsidian when Win11 Mica is active).
pub fn bg_canvas(mica: bool) -> [u8; 4] {
    if mica {
        [11, 14, 20, 180]
    } else {
        BG_CANVAS
    }
}

/// Unpremultiplied RGBA sidebar rail background (translucent obsidian when Win11 Mica is active).
pub fn bg_rail(mica: bool) -> [u8; 4] {
    if mica {
        [11, 14, 20, 205]
    } else {
        BG_RAIL
    }
}

/// Unpremultiplied RGBA card surface background (high opacity to preserve WCAG AA/AAA contrast on Mica).
pub fn bg_surface(mica: bool) -> [u8; 4] {
    if mica {
        [18, 23, 33, 220]
    } else {
        BG_SURFACE
    }
}

#[allow(dead_code)]
pub const BORDER_SPECULAR: [u8; 4] = [255, 255, 255, 22];
#[allow(dead_code)]
pub const ELEVATION_SHADOW: [u8; 4] = [0, 0, 0, 56];

/// Win32 COLORREF (0x00BBGGRR) matching BG_INSET (#080B10) and INK_PRIMARY (#F1F5F9) for child EDIT controls.
pub const EDIT_BG_COLORREF: u32 = 0x0010_0B08;
pub const EDIT_FG_COLORREF: u32 = 0x00F9_F5F1;

// Typography ink tokens (WCAG AA/AAA verified)
pub const INK_PRIMARY: [u8; 4] = [241, 245, 249, 255];   // #F1F5F9 (16.38:1 on BG_SURFACE)
pub const INK_SECONDARY: [u8; 4] = [148, 163, 184, 255]; // #94A3B8 (7.00:1 on BG_SURFACE)
/// FROZEN WCAG AA >= 4.5:1 muted ink (`#8896AE`: 6.00:1 on `#121721`, 5.75:1 on `#171B26`).
pub const INK_MUTED: [u8; 4] = [136, 150, 174, 255];
/// High-contrast dark ink on cyan CTA `#22D3EE` (10.41:1).
pub const INK_ON_ACCENT: [u8; 4] = [6, 19, 26, 255];     // #06131A

// Unified PRTS Cyan interactive accent (eliminates #2563EB vs #38BDF8 conflict)
pub const ACCENT_PRTS: [u8; 4] = [34, 211, 238, 255];    // #22D3EE (9.93:1 on BG_SURFACE)
pub const ACCENT_PRTS_HOV: [u8; 4] = [56, 189, 248, 255]; // #38BDF8
pub const ACCENT_TOP: [u8; 4] = ACCENT_PRTS;
pub const ACCENT_BOT: [u8; 4] = [20, 184, 212, 255];     // #14B8D4
pub const ACCENT_RGB: [u8; 3] = [34, 211, 238];
pub const ACCENT_SOFT_BG: [u8; 4] = [34, 211, 238, 33];
pub const ACCENT_SOFT_HOV: [u8; 4] = [34, 211, 238, 54];
pub const ACCENT_SOFT_FG: [u8; 4] = [125, 211, 252, 255]; // #7DD3FC
pub const ACCENT_RING: [u8; 4] = [34, 211, 238, 108];
pub const TOGGLE_ON_BG: [u8; 4] = [36, 98, 120, 255]; // #246278 (muted slate-teal so toggles don't dilute primary CTA)

// Semantic status tokens (never used as neutral toggle/CTA background)
pub const STATUS_OK: [u8; 4] = [52, 211, 153, 255];      // #34D399 (9.33:1 on BG_SURFACE)
pub const STATUS_OK_BORDER: [u8; 4] = [52, 211, 153, 108];
pub const OK_SOFT_BG: [u8; 4] = [52, 211, 153, 33];
pub const OK_FG: [u8; 4] = STATUS_OK;

pub const ACCENT_AMBER: [u8; 4] = [251, 191, 36, 255];   // #FBBF24 (10.75:1 on BG_SURFACE)
#[allow(dead_code)]
pub const AMBER_SOFT_BG: [u8; 4] = [251, 191, 36, 33];
#[allow(dead_code)]
pub const AMBER_BORDER: [u8; 4] = [251, 191, 36, 115];
pub const WARN_FG: [u8; 4] = ACCENT_AMBER;

pub const STATUS_DANGER: [u8; 4] = [248, 113, 113, 255]; // #F87171 (6.49:1 on BG_SURFACE)
pub const DANGER_SOFT_BG: [u8; 4] = [248, 113, 113, 33];
pub const DANGER_BORDER: [u8; 4] = [248, 113, 113, 122];
pub const ERR_BG: [u8; 4] = [127, 29, 29, 235];
pub const ERR_FG: [u8; 4] = [254, 226, 226, 255];

// Structural 1px borders & dividers
pub const BORDER_SUBTLE: [u8; 4] = [35, 45, 63, 255];    // #232D3F
pub const BORDER_CONTROL: [u8; 4] = [86, 104, 130, 255]; // #566882 (3.16:1 UI AA)
#[allow(dead_code)]
pub const BORDER_CONTROL_HI: [u8; 4] = [104, 125, 156, 255]; // #687D9C
pub const HAIRLINE: [u8; 4] = BORDER_SUBTLE;
pub const BORDER_INSET: [u8; 4] = BORDER_SUBTLE;
pub const TOP_RIM: [u8; 4] = [255, 255, 255, 18];
pub const TOP_RIM_CTA: [u8; 4] = [255, 255, 255, 56];

// PRTS Rhodes Tactical aliases
pub const PRTS_CYAN: [u8; 4] = ACCENT_PRTS;
pub const PRTS_CYAN_RING: [u8; 4] = ACCENT_RING;
pub const PRTS_CYAN_SOFT: [u8; 4] = ACCENT_SOFT_BG;
pub const PRTS_DOT_MATRIX: [u8; 4] = [148, 163, 184, 16];

// Semantic & interactive tokens
#[allow(dead_code)]
pub const FOCUS_RING: [u8; 4] = ACCENT_PRTS_HOV;
#[allow(dead_code)]
pub const SEMANTIC_DANGER: [u8; 4] = STATUS_DANGER;
#[allow(dead_code)]
pub const DANGER_BAR: [u8; 4] = STATUS_DANGER;
#[allow(dead_code)]
pub const WARN_BAR: [u8; 4] = ACCENT_AMBER;
#[allow(dead_code)]
pub const OK_BAR: [u8; 4] = STATUS_OK;
#[allow(dead_code)]
pub const SUCCESS_BANNER_BG: [u8; 4] = [16, 42, 34, 244];
#[allow(dead_code)]
pub const HOVER_ROW_BG: [u8; 4] = [255, 255, 255, 10];
#[allow(dead_code)]
pub const STATUS_OFFLINE_DOT: [u8; 4] = [98, 109, 130, 245];
#[allow(dead_code)]
pub const AVATAR_RING_BG: [u8; 4] = BG_ELEVATED;

// Rarity signature colors
#[allow(dead_code)]
pub const RARITY_6: [u8; 4] = [245, 158, 11, 255];      // #F59E0B
#[allow(dead_code)]
pub const RARITY_5: [u8; 4] = [253, 224, 71, 255];      // #FDE047
#[allow(dead_code)]
pub const RARITY_4: [u8; 4] = [167, 139, 250, 255];     // #A78BFA
#[allow(dead_code)]
pub const RARITY_LOW: [u8; 4] = [148, 163, 184, 255];
#[allow(dead_code)]
pub const RARITY_BOSS: [u8; 4] = STATUS_DANGER;

// Reaction particle RGB tokens
pub const PARTICLE_HEART_RGB: [u8; 3] = [244, 114, 182];
pub const PARTICLE_SPARKLE_RGB: [u8; 3] = [250, 204, 21];
pub const PARTICLE_MUSIC_NOTE_RGB: [u8; 3] = [167, 139, 250];
pub const PARTICLE_ELLIPSIS_RGB: [u8; 3] = [166, 178, 198];
pub const PARTICLE_SWEAT_DROP_RGB: [u8; 3] = [125, 211, 252];
pub const PARTICLE_SWEAT_HIGHLIGHT_RGB: [u8; 3] = [255, 255, 255];
pub const PARTICLE_ANGER_MARK_RGB: [u8; 3] = [248, 113, 113];
pub const PARTICLE_EXCLAIM_RGB: [u8; 3] = [251, 191, 36];
pub const PARTICLE_TECH_PULSE_RGB: [u8; 3] = [56, 189, 248];
pub const PARTICLE_DARK_SIGIL_OUTER_RGB: [u8; 3] = [192, 132, 252];
pub const PARTICLE_DARK_SIGIL_INNER_RGB: [u8; 3] = [239, 68, 68];

// Corner radii (PRTS Tactical Obsidian — softened control surfaces)
#[allow(dead_code)]
pub const RAD_WINDOW: f32 = 5.0;
#[allow(dead_code)]
pub const RAD_CARD: f32 = 8.0;
#[allow(dead_code)]
pub const RAD_CTRL: f32 = 6.0;
#[allow(dead_code)]
pub const RAD_PILL: f32 = 999.0;

// Shared spacing rhythm tokens
#[allow(dead_code)]
pub const ROW_H_DP: i32 = 34;
#[allow(dead_code)]
pub const CARD_PAD_DP: i32 = 16;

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
