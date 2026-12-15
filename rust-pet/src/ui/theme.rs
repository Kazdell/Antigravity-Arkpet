//! Shared Wand Obsidian design tokens across Pet Studio, Quick Chat, Tray Menu, Approval Card, and HUD.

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
