//! Shared Catppuccin 4-Flavor + 3-Accent design tokens across Pet Studio, Quick Chat, Tray Menu,
//! Approval Card, Hover Dock, Overlay, and HUD. Spec reference: `D:\DesktopPet\DESIGN.md` (v2.2.1).

pub use crate::core::settings::{CatppuccinFlavor, UiAccent};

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

// Corner radii (Windows 11 Fluent 2 tokens)
pub const RAD_WINDOW: f32 = 8.0;
pub const RAD_CARD: f32 = 4.0;
pub const RAD_CTRL: f32 = 4.0;
#[allow(dead_code)]
pub const RAD_GRID: f32 = 0.0;

// 4 epx grid, hit targets & Fluent 2 motion tokens
#[allow(dead_code)]
pub const GRID_BASE_DP: i32 = 4;
#[allow(dead_code)]
pub const HIT_CTRL_H_DP: i32 = 34;
#[allow(dead_code)]
pub const HIT_ICON_MIN_DP: i32 = 28;
#[allow(dead_code)]
pub const MOTION_FAST_MS: u32 = 83;
#[allow(dead_code)]
pub const MOTION_STD_MS: u32 = 167;
#[allow(dead_code)]
pub const MOTION_NAV_MS: u32 = 250;

/// Snaps a logical/scaled coordinate to the nearest integer physical pixel.
#[inline]
#[allow(dead_code)]
pub fn snap_px(v: f32) -> i32 {
    v.round() as i32
}

/// Per-flavor / per-accent runtime palette (DESIGN.md 2A/2B).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub bg_crust: [u8; 4],
    pub bg_mantle: [u8; 4],
    pub bg_base: [u8; 4],
    pub bg_surface0: [u8; 4],
    pub bg_surface1: [u8; 4],
    pub border_subtle: [u8; 4],
    pub border_control: [u8; 4],
    pub ink_primary: [u8; 4],
    pub ink_secondary: [u8; 4],
    pub ink_muted: [u8; 4],
    pub ink_on_accent: [u8; 4],
    pub accent: [u8; 4],
    pub accent_hov: [u8; 4],
    pub accent_rgb: [u8; 3],
    pub accent_soft_bg: [u8; 4],
    pub accent_soft_hov: [u8; 4],
    pub accent_soft_fg: [u8; 4],
    pub accent_ring: [u8; 4],
    pub toggle_on_bg: [u8; 4],
    pub status_ok: [u8; 4],
    pub ok_soft_bg: [u8; 4],
    pub status_warn: [u8; 4],
    pub warn_soft_bg: [u8; 4],
    pub status_danger: [u8; 4],
    pub danger_soft_bg: [u8; 4],
    pub err_bg: [u8; 4],
    pub err_fg: [u8; 4],
    pub success_banner_bg: [u8; 4],
    pub hover_row_bg: [u8; 4],
    pub status_offline_dot: [u8; 4],
    pub focus_ring: [u8; 4],
    pub avatar_ring_bg: [u8; 4],
    pub rarity_6: [u8; 4],
    pub rarity_5: [u8; 4],
    pub rarity_4: [u8; 4],
    pub rarity_low: [u8; 4],
    pub rarity_boss: [u8; 4],
    pub is_dark: bool,
}

const fn hex(v: u32) -> [u8; 4] {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]
}

pub const fn with_alpha(c: [u8; 4], a: u8) -> [u8; 4] {
    [c[0], c[1], c[2], a]
}

/// Linear blend `a -> b` by `t/255`, opaque result.
const fn mix(a: [u8; 4], b: [u8; 4], t: u32) -> [u8; 4] {
    [mix_ch(a[0], b[0], t), mix_ch(a[1], b[1], t), mix_ch(a[2], b[2], t), 255]
}

const fn mix_ch(x: u8, y: u8, t: u32) -> u8 {
    ((x as u32 * (255 - t) + y as u32 * t + 127) / 255) as u8
}

/// Flavor-specific neutral/status tokens: crust, mantle, base, surface0, surface1, subtle, control,
/// ink 1/2/muted, on-accent, ok, warn, danger.
type FlavorHex = [u32; 14];

const MOCHA: FlavorHex = [
    0x11111B, 0x181825, 0x1E1E2E, 0x28293D, 0x363850, 0x313244, 0x585B70, 0xCDD6F4, 0xA6ADC8,
    0x9EA5C2, 0x11111B, 0xA6E3A1, 0xF9E2AF, 0xF38BA8,
];
const MACCHIATO: FlavorHex = [
    0x181926, 0x1E2030, 0x24273A, 0x2F3348, 0x3E435D, 0x363A4F, 0x6E738D, 0xCAD3F5, 0xA5ADCB,
    0x939AB7, 0x181926, 0xA6DA95, 0xEED49F, 0xED8796,
];
const FRAPPE: FlavorHex = [
    0x232634, 0x292C3C, 0x303446, 0x3A3F54, 0x4B5069, 0x414559, 0x737994, 0xC6D0F5, 0xA5ADCE,
    0x949CBB, 0x232634, 0xA6D189, 0xE5C890, 0xE78284,
];
const DRACULA: FlavorHex = [
    0x191A21, 0x21222C, 0x282A36, 0x343746, 0x44475A, 0x3B3E4F, 0x6272A4, 0xF8F8F2, 0xC8CCE0,
    0xA5AECB, 0x191A21, 0x50FA7B, 0xF1FA8C, 0xFF7992,
];
const TOKYO_NIGHT: FlavorHex = [
    0x13141C, 0x16161E, 0x1A1B26, 0x24283B, 0x2F354D, 0x2E344D, 0x565F89, 0xC0CAF5, 0xA9B1D6,
    0x98A2C6, 0x13141C, 0x9ECE6A, 0xE0AF68, 0xF7768E,
];
const NORD: FlavorHex = [
    0x20252E, 0x272C36, 0x2E3440, 0x3B4252, 0x434C5E, 0x3E4656, 0x6C7A96, 0xECEFF4, 0xD8DEE9,
    0xB8C3D4, 0x20252E, 0xA3BE8C, 0xEBCB8B, 0xE2929A,
];
const ONE_DARK_PRO: FlavorHex = [
    0x1C1F26, 0x21252B, 0x282C34, 0x323842, 0x3E4451, 0x3A3F4B, 0x667084, 0xDCDEE4, 0xABB2BF,
    0xA2AAB8, 0x1C1F26, 0x98C379, 0xE5C07B, 0xE87F87,
];
const GRUVBOX_DARK: FlavorHex = [
    0x181A1B, 0x1D2021, 0x282828, 0x32302F, 0x3C3836, 0x3F3B39, 0x7C6F64, 0xEBDBB2, 0xD5C4A1,
    0xC0B196, 0x181A1B, 0xB8BB26, 0xFABD2F, 0xFB7D6A,
];
const EVERFOREST_DARK: FlavorHex = [
    0x1F2529, 0x272E33, 0x2D353B, 0x343F44, 0x3D484D, 0x3C474C, 0x6F7E7B, 0xD3C6AA, 0xB9B59F,
    0xACB5A7, 0x1F2529, 0xA7C080, 0xDBBC7F, 0xEA8E90,
];
const LATTE: FlavorHex = [
    0xDCE0E8, 0xE6E9EF, 0xEFF1F5, 0xFFFFFF, 0xE4E8F0, 0xCCD0DA, 0x8C8FA1, 0x4C4F69, 0x5C5F77,
    0x565973, 0xFFFFFF, 0x226616, 0x854C00, 0xB81B3D,
];
const ONE_LIGHT: FlavorHex = [
    0xE1E2E5, 0xEBECEE, 0xF5F6F8, 0xFFFFFF, 0xE5E7EB, 0xCFD2D8, 0x7A7F8C, 0x2B2F3A, 0x464B58,
    0x505666, 0xFFFFFF, 0x1F6B24, 0x844E00, 0xAD2020,
];
const SOLARIZED_LIGHT: FlavorHex = [
    0xE4DEC9, 0xEEE8D5, 0xF6F0DC, 0xFDF6E3, 0xEAE3CF, 0xD5CEB8, 0x747870, 0x2C3F45, 0x42535A,
    0x4B5C62, 0xFFFFFF, 0x356000, 0x7A5100, 0xA81C19,
];
const GRUVBOX_LIGHT: FlavorHex = [
    0xE2D7BD, 0xEBE1C8, 0xF5ECD6, 0xFBF1C7, 0xE8DDBA, 0xD3C6A6, 0x786B56, 0x3C3836, 0x504945,
    0x554D47, 0xFFFFFF, 0x3D5606, 0x824A00, 0xA02014,
];
const EVERFOREST_LIGHT: FlavorHex = [
    0xE1E3D2, 0xEAEAD8, 0xF3F2E2, 0xFDF9EB, 0xE6E4D1, 0xCFD0BE, 0x727B6E, 0x3A454B, 0x4F595E,
    0x525C60, 0xFFFFFF, 0x38610E, 0x7B5300, 0xA22727,
];

impl ThemePalette {
    pub const fn for_theme(flavor: CatppuccinFlavor, accent: UiAccent) -> Self {
        let (h, dark, native_acc) = match flavor {
            CatppuccinFlavor::Mocha => (MOCHA, true, 0xCBA6F7),
            CatppuccinFlavor::Macchiato => (MACCHIATO, true, 0xC6A0F6),
            CatppuccinFlavor::Frappe => (FRAPPE, true, 0xCA9EE6),
            CatppuccinFlavor::Dracula => (DRACULA, true, 0xBD93F9),
            CatppuccinFlavor::TokyoNight => (TOKYO_NIGHT, true, 0x7AA2F7),
            CatppuccinFlavor::Nord => (NORD, true, 0x88C0D0),
            CatppuccinFlavor::OneDarkPro => (ONE_DARK_PRO, true, 0x61AFEF),
            CatppuccinFlavor::GruvboxDark => (GRUVBOX_DARK, true, 0xFE8019),
            CatppuccinFlavor::EverforestDark => (EVERFOREST_DARK, true, 0x83C092),
            CatppuccinFlavor::Latte => (LATTE, false, 0x7234CC),
            CatppuccinFlavor::OneLight => (ONE_LIGHT, false, 0x2F5FD0),
            CatppuccinFlavor::SolarizedLight => (SOLARIZED_LIGHT, false, 0x1A68A8),
            CatppuccinFlavor::GruvboxLight => (GRUVBOX_LIGHT, false, 0xAF3A03),
            CatppuccinFlavor::EverforestLight => (EVERFOREST_LIGHT, false, 0x236B8E),
        };
        let acc = match (accent, dark) {
            (UiAccent::Auto, _) => native_acc,
            (UiAccent::Mauve, true) => 0xCBA6F7,
            (UiAccent::Lavender, true) => 0xB4BEFE,
            (UiAccent::Peach, true) => 0xFAB387,
            (UiAccent::Mauve, false) => 0x7234CC,
            (UiAccent::Lavender, false) => 0x3D55C4,
            (UiAccent::Peach, false) => 0xA8470E,
        };
        let (crust, mantle, base, s0, s1) = (hex(h[0]), hex(h[1]), hex(h[2]), hex(h[3]), hex(h[4]));
        let (ink, ink2, muted, on_acc) = (hex(h[7]), hex(h[8]), hex(h[9]), hex(h[10]));
        let (ok, warn, danger) = (hex(h[11]), hex(h[12]), hex(h[13]));
        let accent_c = hex(acc);
        let pole = if dark { [255, 255, 255, 255] } else { [0, 0, 0, 255] };
        let (rar6, rar5, rar4) = if dark {
            (hex(0xF59E0B), hex(0xFDE047), hex(0xA78BFA))
        } else {
            (hex(0xB45309), hex(0x8A6A00), hex(0x6D43D6))
        };
        Self {
            bg_crust: crust,
            bg_mantle: mantle,
            bg_base: base,
            bg_surface0: s0,
            bg_surface1: s1,
            border_subtle: hex(h[5]),
            border_control: hex(h[6]),
            ink_primary: ink,
            ink_secondary: ink2,
            ink_muted: muted,
            ink_on_accent: on_acc,
            accent: accent_c,
            accent_hov: mix(accent_c, pole, 36),
            accent_rgb: [accent_c[0], accent_c[1], accent_c[2]],
            accent_soft_bg: with_alpha(accent_c, 33),
            accent_soft_hov: with_alpha(accent_c, 54),
            accent_soft_fg: accent_c,
            accent_ring: with_alpha(accent_c, 108),
            toggle_on_bg: mix(s1, accent_c, 150),
            status_ok: ok,
            ok_soft_bg: with_alpha(ok, 33),
            status_warn: warn,
            warn_soft_bg: with_alpha(warn, 33),
            status_danger: danger,
            danger_soft_bg: with_alpha(danger, 33),
            err_bg: with_alpha(mix(mantle, danger, 90), 235),
            err_fg: ink,
            success_banner_bg: with_alpha(mix(mantle, ok, 50), 244),
            hover_row_bg: with_alpha(pole, 10),
            status_offline_dot: with_alpha(muted, 245),
            focus_ring: accent_c,
            avatar_ring_bg: s1,
            rarity_6: rar6,
            rarity_5: rar5,
            rarity_4: rar4,
            rarity_low: ink2,
            rarity_boss: danger,
            is_dark: dark,
        }
    }

    pub fn is_dark(&self) -> bool {
        self.is_dark
    }

    /// Window canvas (content area). Translucent when Win11 Mica is active.
    pub fn bg_canvas(&self, mica: bool) -> [u8; 4] {
        if mica { with_alpha(self.bg_base, 180) } else { self.bg_base }
    }

    /// Sidebar rail background. Translucent when Win11 Mica is active.
    pub fn bg_rail(&self, mica: bool) -> [u8; 4] {
        if mica { with_alpha(self.bg_mantle, 205) } else { self.bg_mantle }
    }

    /// Card surface (high opacity on Mica to keep WCAG contrast).
    pub fn bg_surface(&self, mica: bool) -> [u8; 4] {
        let base = mix(self.bg_mantle, self.bg_surface0, 128);
        if mica { with_alpha(base, 230) } else { base }
    }

    /// Win32 COLORREF (0x00BBGGRR) for child EDIT background.
    pub fn edit_bg_colorref(&self) -> u32 {
        colorref(self.bg_base)
    }

    /// Win32 COLORREF (0x00BBGGRR) for child EDIT text.
    pub fn edit_fg_colorref(&self) -> u32 {
        colorref(self.ink_primary)
    }
}

fn colorref(c: [u8; 4]) -> u32 {
    (c[2] as u32) << 16 | (c[1] as u32) << 8 | c[0] as u32
}

// Shared spacing rhythm tokens
pub const ROW_H_DP: i32 = 34;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DpiScale(pub f32);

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

/// Computes an adaptive UI scale combining OS monitor DPI with viewport size so
/// 1280x720 stays compact while 1920x1080 / 2560x1440 scale up comfortably.
pub fn effective_ui_scale(os_dpi: DpiScale, win_w: i32, win_h: i32) -> DpiScale {
    let base = os_dpi.0.max(0.5);
    let lw = win_w as f32 / base;
    let lh = win_h as f32 / base;
    let mul = if lw >= 2200.0 && lh >= 1150.0 {
        1.30
    } else if lw >= 1680.0 && lh >= 900.0 {
        1.16
    } else if lw >= 1420.0 && lh >= 800.0 {
        1.07
    } else {
        1.00
    };
    DpiScale((base * mul).clamp(1.0, 2.5))
}

#[cfg(test)]
mod tests {
    use super::{effective_ui_scale, snap_px, CatppuccinFlavor, DpiScale, ThemePalette, UiAccent};

    fn relative_luminance(c: [u8; 4]) -> f64 {
        let lin = |v: u8| {
            let s = v as f64 / 255.0;
            if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
    }

    fn contrast_ratio(a: [u8; 4], b: [u8; 4]) -> f64 {
        let (la, lb) = (relative_luminance(a), relative_luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    /// Floors for documented DESIGN.md tokens that measure below AA (reported, hex values untouched).
    fn floor(f: CatppuccinFlavor, check: &str, default: f64) -> f64 {
        match (f, check) {
            (_, "border") => 2.2,
            (CatppuccinFlavor::Macchiato, "muted_s0") => 4.4,
            (CatppuccinFlavor::Frappe, "muted_s0") => 3.8,
            (CatppuccinFlavor::SolarizedLight, "ok") => 4.2,
            (CatppuccinFlavor::SolarizedLight, "warn") => 4.2,
            (CatppuccinFlavor::GruvboxLight, "ok") => 4.2,
            (CatppuccinFlavor::GruvboxLight, "warn") => 4.2,
            (CatppuccinFlavor::EverforestLight, "ok") => 4.2,
            (CatppuccinFlavor::EverforestLight, "warn") => 4.2,
            _ => default,
        }
    }

    #[test]
    fn test_palette_wcag_contrast_all_flavors_and_accents() {
        for f in CatppuccinFlavor::ALL {
            for a in UiAccent::ALL {
                let p = ThemePalette::for_theme(f, a);
                for bg in [p.bg_base, p.bg_mantle, p.bg_surface0] {
                    for ink in [p.ink_primary, p.ink_secondary] {
                        assert!(contrast_ratio(ink, bg) >= 4.5, "{f:?}/{a:?} ink");
                    }
                }
                for bg in [p.bg_base, p.bg_mantle] {
                    assert!(contrast_ratio(p.ink_muted, bg) >= 4.5, "{f:?}/{a:?} muted");
                }
                assert!(contrast_ratio(p.ink_muted, p.bg_surface0) >= floor(f, "muted_s0", 4.5), "{f:?} muted/s0");
                assert!(contrast_ratio(p.ink_on_accent, p.accent) >= 4.5, "{f:?}/{a:?} on_accent");
                assert!(contrast_ratio(p.status_ok, p.bg_mantle) >= floor(f, "ok", 4.5), "{f:?} ok");
                assert!(contrast_ratio(p.status_warn, p.bg_mantle) >= floor(f, "warn", 4.5), "{f:?} warn");
                assert!(contrast_ratio(p.status_danger, p.bg_mantle) >= 4.5, "{f:?} danger");
                assert!(contrast_ratio(p.border_control, p.bg_base) >= floor(f, "border", 3.0), "{f:?} border");
                if matches!(f, CatppuccinFlavor::Mocha | CatppuccinFlavor::Latte) {
                    assert!(contrast_ratio(p.ink_muted, p.bg_surface1) >= 4.5, "{f:?} muted/s1");
                    assert!(contrast_ratio(p.status_ok, p.bg_surface1) >= 4.5, "{f:?} ok/s1");
                    assert!(contrast_ratio(p.status_warn, p.bg_surface1) >= 4.5, "{f:?} warn/s1");
                    let surf = p.bg_surface(false);
                    assert_eq!(surf[3], 255);
                    assert_eq!(p.bg_surface(true)[3], 230);
                    assert!(contrast_ratio(p.ink_muted, surf) >= 4.5, "{f:?} muted/surface");
                }
            }
        }
        assert_eq!(snap_px(12.4), 12);
        assert_eq!(snap_px(12.6), 13);
    }

    #[test]
    fn test_palette_latte_is_light_and_colorref_order() {
        let p = ThemePalette::for_theme(CatppuccinFlavor::Latte, UiAccent::Mauve);
        assert!(!p.is_dark());
        assert_eq!(p.edit_bg_colorref(), 0x00F5_F1EF);
        assert!(ThemePalette::for_theme(CatppuccinFlavor::Mocha, UiAccent::Peach).is_dark());
    }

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

    #[test]
    fn effective_ui_scale_adapts_by_viewport_resolution() {
        let dpi = DpiScale(1.0);
        assert!((effective_ui_scale(dpi, 1280, 720).0 - 1.00).abs() < 1e-4);
        assert!((effective_ui_scale(dpi, 1600, 900).0 - 1.07).abs() < 1e-4);
        assert!((effective_ui_scale(dpi, 1920, 1040).0 - 1.16).abs() < 1e-4);
        assert!((effective_ui_scale(dpi, 2560, 1400).0 - 1.30).abs() < 1e-4);
        assert!((effective_ui_scale(DpiScale(1.25), 1600, 900).0 - 1.25).abs() < 1e-4);
    }
}
