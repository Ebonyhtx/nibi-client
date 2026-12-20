//! NIBI Folio Desk 四主题配色与主题偏好（W1-12）：light/mist/dark/obsidian + system。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeKind {
    Light,
    Mist,
    Dark,
    Obsidian,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemePreference {
    System,
    #[default]
    Light,
    Mist,
    Dark,
    Obsidian,
}

impl ThemePreference {
    #[cfg(test)]
    pub const ALL: [ThemePreference; 5] = [
        ThemePreference::System,
        ThemePreference::Light,
        ThemePreference::Mist,
        ThemePreference::Dark,
        ThemePreference::Obsidian,
    ];

    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Mist,
            Self::Mist => Self::Dark,
            Self::Dark => Self::Obsidian,
            Self::Obsidian => Self::System,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Mist => "mist",
            Self::Dark => "dark",
            Self::Obsidian => "obsidian",
        }
    }

    pub fn i18n_key(self) -> &'static str {
        match self {
            Self::System => "settings.theme.system",
            Self::Light => "settings.theme.light",
            Self::Mist => "settings.theme.mist",
            Self::Dark => "settings.theme.dark",
            Self::Obsidian => "settings.theme.obsidian",
        }
    }

    pub fn from_key(value: &str) -> Option<Self> {
        match value.trim() {
            "system" => Some(Self::System),
            "light" | "nibi-light" => Some(Self::Light),
            "mist" | "nibi-mist" => Some(Self::Mist),
            "dark" | "nibi-dark" => Some(Self::Dark),
            "obsidian" | "nibi-obsidian" => Some(Self::Obsidian),
            _ => None,
        }
    }

    /// `system` 在浅色下回落到宣纸浅、深色下回落到墨夜深（与旧 `applyTheme` 一致）。
    pub fn resolve(self, system_dark: bool) -> ThemeKind {
        match self {
            Self::System if system_dark => ThemeKind::Dark,
            Self::System => ThemeKind::Light,
            Self::Light => ThemeKind::Light,
            Self::Mist => ThemeKind::Mist,
            Self::Dark => ThemeKind::Dark,
            Self::Obsidian => ThemeKind::Obsidian,
        }
    }

    pub fn is_system(self) -> bool {
        self == Self::System
    }
}

impl ThemeKind {
    pub fn next(self) -> Self {
        match self {
            Self::Light => Self::Mist,
            Self::Mist => Self::Dark,
            Self::Dark => Self::Obsidian,
            Self::Obsidian => Self::Light,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "宣纸浅",
            Self::Mist => "雾色",
            Self::Dark => "墨夜深",
            Self::Obsidian => "曜石",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Mist => "mist",
            Self::Dark => "dark",
            Self::Obsidian => "obsidian",
        }
    }

    pub fn from_key(value: &str) -> Option<Self> {
        match value.trim() {
            "light" | "nibi-light" => Some(Self::Light),
            "mist" | "nibi-mist" => Some(Self::Mist),
            "dark" | "nibi-dark" => Some(Self::Dark),
            "obsidian" | "nibi-obsidian" => Some(Self::Obsidian),
            _ => None,
        }
    }

    pub fn palette(self) -> Palette {
        match self {
            Self::Light => Palette {
                paper: 0xfcf9f2,
                sidebar: 0xefe6d5,
                card: 0xfffefa,
                ink: 0x1c2b42,
                ink_subtle: 0x56647a,
                accent: 0xf3ecdf,
                border: 0xe4ddd0,
                primary: 0xa85014,
                primary_foreground: 0xfffaf2,
                brand: 0xd9843b,
                success: 0x3f8f5f,
                error: 0xb04033,
                error_bg: 0xfbe9e7,
            },
            Self::Mist => Palette {
                paper: 0xfafbfc,
                sidebar: 0xe8ebef,
                card: 0xffffff,
                ink: 0x171c24,
                ink_subtle: 0x5c6470,
                accent: 0xedf0f4,
                border: 0xdcdfe4,
                primary: 0x266161,
                primary_foreground: 0xffffff,
                brand: 0x266161,
                success: 0x4d8c68,
                error: 0xb25a68,
                error_bg: 0xfbe9ec,
            },
            Self::Dark => Palette {
                paper: 0x181714,
                sidebar: 0x100f0d,
                card: 0x211f1b,
                ink: 0xe6e0d6,
                ink_subtle: 0xa9a399,
                accent: 0x27241f,
                border: 0x322f29,
                primary: 0xe6c28e,
                primary_foreground: 0x1c1308,
                brand: 0xe6c28e,
                success: 0x74b98a,
                error: 0xd97e6e,
                error_bg: 0x3a2622,
            },
            Self::Obsidian => Palette {
                paper: 0x11161e,
                sidebar: 0x0a0d12,
                card: 0x171d27,
                ink: 0xe4ebf3,
                ink_subtle: 0xaeb6c2,
                accent: 0x1b2330,
                border: 0x252c38,
                primary: 0x5ec2b6,
                primary_foreground: 0x061c19,
                brand: 0x5ec2b6,
                success: 0x74b98a,
                error: 0xd98276,
                error_bg: 0x2b1d21,
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub paper: u32,
    pub sidebar: u32,
    pub card: u32,
    pub ink: u32,
    pub ink_subtle: u32,
    pub accent: u32,
    pub border: u32,
    pub primary: u32,
    pub primary_foreground: u32,
    pub brand: u32,
    pub success: u32,
    pub error: u32,
    pub error_bg: u32,
}

fn config_path() -> Option<std::path::PathBuf> {
    crate::paths::ShellPaths::resolve().map(|paths| paths.theme_file())
}

/// 读取外观文件（`gpui-desktop.json`）；旧文件只有 `theme` 字段时按主题偏好加载。
pub fn load_appearance() -> crate::appearance::AppearanceSettings {
    config_path()
        .map(|path| crate::appearance::load_appearance_from(&path))
        .unwrap_or_default()
}

pub fn save_appearance(settings: &crate::appearance::AppearanceSettings) -> Result<(), String> {
    let path = config_path().ok_or_else(|| "找不到用户目录".to_owned())?;
    crate::appearance::save_appearance_to(&path, settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_keys_round_trip() {
        for kind in [
            ThemeKind::Light,
            ThemeKind::Mist,
            ThemeKind::Dark,
            ThemeKind::Obsidian,
        ] {
            assert_eq!(ThemeKind::from_key(kind.key()), Some(kind));
            assert_eq!(kind.next().next().next().next(), kind);
        }
        assert_eq!(
            ThemeKind::from_key("nibi-obsidian"),
            Some(ThemeKind::Obsidian)
        );
        assert_eq!(ThemeKind::from_key("unknown"), None);
    }

    #[test]
    fn theme_preference_supports_four_themes_and_system() {
        for preference in ThemePreference::ALL {
            assert_eq!(
                ThemePreference::from_key(preference.key()),
                Some(preference)
            );
        }
        assert_eq!(
            ThemePreference::from_key("nibi-light"),
            Some(ThemePreference::Light)
        );
        assert_eq!(
            ThemePreference::from_key("nibi-dark"),
            Some(ThemePreference::Dark)
        );
        assert_eq!(
            ThemePreference::from_key("system"),
            Some(ThemePreference::System)
        );
        assert_eq!(ThemePreference::System.resolve(false), ThemeKind::Light);
        assert_eq!(ThemePreference::System.resolve(true), ThemeKind::Dark);
        assert_eq!(ThemePreference::Mist.resolve(true), ThemeKind::Mist);
        assert_eq!(ThemePreference::Obsidian.next(), ThemePreference::System);
        assert_eq!(ThemePreference::System.next(), ThemePreference::Light);
        assert!(ThemePreference::System.is_system());
        assert_eq!(ThemePreference::Dark.i18n_key(), "settings.theme.dark");
    }
}
