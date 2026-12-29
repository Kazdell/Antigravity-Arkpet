//! Theme appearance mode, preset catalog (9 dark + 5 light), and accent choices.

use serde::{Deserialize, Serialize};

/// Appearance mode controlling whether the UI uses a dark preset, light preset, or tracks Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemeMode {
    #[default]
    #[serde(alias = "Dark")]
    Dark,
    #[serde(alias = "Light")]
    Light,
    #[serde(alias = "System")]
    System,
}

/// UI color preset (kept as `CatppuccinFlavor` for crate-wide backward compatibility).
/// Legacy `Dark`/`Light` JSON values map to `Mocha`/`Latte`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum CatppuccinFlavor {
    // Dark presets (9)
    #[default]
    #[serde(alias = "Dark", alias = "dark", alias = "mocha")]
    Mocha,
    #[serde(alias = "macchiato")]
    Macchiato,
    #[serde(alias = "frappe")]
    Frappe,
    #[serde(alias = "dracula")]
    Dracula,
    #[serde(alias = "tokyoNight", alias = "tokyo_night")]
    TokyoNight,
    #[serde(alias = "nord")]
    Nord,
    #[serde(alias = "oneDarkPro", alias = "one_dark_pro")]
    OneDarkPro,
    #[serde(alias = "gruvboxDark", alias = "gruvbox_dark")]
    GruvboxDark,
    #[serde(alias = "everforestDark", alias = "everforest_dark")]
    EverforestDark,
    // Light presets (5)
    #[serde(alias = "Light", alias = "light", alias = "latte")]
    Latte,
    #[serde(alias = "oneLight", alias = "one_light")]
    OneLight,
    #[serde(alias = "solarizedLight", alias = "solarized_light")]
    SolarizedLight,
    #[serde(alias = "gruvboxLight", alias = "gruvbox_light")]
    GruvboxLight,
    #[serde(alias = "everforestLight", alias = "everforest_light")]
    EverforestLight,
}

impl CatppuccinFlavor {
    pub const DARK_PRESETS: [Self; 9] = [
        Self::Mocha,
        Self::Macchiato,
        Self::Frappe,
        Self::Dracula,
        Self::TokyoNight,
        Self::Nord,
        Self::OneDarkPro,
        Self::GruvboxDark,
        Self::EverforestDark,
    ];

    pub const LIGHT_PRESETS: [Self; 5] = [
        Self::Latte,
        Self::OneLight,
        Self::SolarizedLight,
        Self::GruvboxLight,
        Self::EverforestLight,
    ];

    pub const ALL: [Self; 14] = [
        Self::Mocha,
        Self::Macchiato,
        Self::Frappe,
        Self::Dracula,
        Self::TokyoNight,
        Self::Nord,
        Self::OneDarkPro,
        Self::GruvboxDark,
        Self::EverforestDark,
        Self::Latte,
        Self::OneLight,
        Self::SolarizedLight,
        Self::GruvboxLight,
        Self::EverforestLight,
    ];

    pub const fn is_dark(self) -> bool {
        !matches!(
            self,
            Self::Latte
                | Self::OneLight
                | Self::SolarizedLight
                | Self::GruvboxLight
                | Self::EverforestLight
        )
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mocha => "Catppuccin Mocha",
            Self::Macchiato => "Catppuccin Macchiato",
            Self::Frappe => "Catppuccin Frappé",
            Self::Dracula => "Dracula",
            Self::TokyoNight => "Tokyo Night",
            Self::Nord => "Nord",
            Self::OneDarkPro => "One Dark Pro",
            Self::GruvboxDark => "Gruvbox Dark",
            Self::EverforestDark => "Everforest Dark",
            Self::Latte => "Catppuccin Latte",
            Self::OneLight => "One Light",
            Self::SolarizedLight => "Solarized Light",
            Self::GruvboxLight => "Gruvbox Light",
            Self::EverforestLight => "Everforest Light",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Mocha => "Mocha",
            Self::Macchiato => "Macchiato",
            Self::Frappe => "Frappé",
            Self::Dracula => "Dracula",
            Self::TokyoNight => "Tokyo",
            Self::Nord => "Nord",
            Self::OneDarkPro => "One Dark",
            Self::GruvboxDark => "Gruvbox",
            Self::EverforestDark => "Everforest",
            Self::Latte => "Latte",
            Self::OneLight => "One Light",
            Self::SolarizedLight => "Solarized",
            Self::GruvboxLight => "Gruvbox",
            Self::EverforestLight => "Everforest",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum UiAccent {
    #[serde(alias = "auto", alias = "theme")]
    Auto,
    #[default]
    Mauve,
    Lavender,
    Peach,
}

impl UiAccent {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Mauve, Self::Lavender, Self::Peach];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Theme",
            Self::Mauve => "Mauve",
            Self::Lavender => "Lavender",
            Self::Peach => "Peach",
        }
    }
}
