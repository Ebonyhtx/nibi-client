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

    /// 返回设置画廊与快捷菜单共用的五色缩略图元数据（纸面/侧栏/卡片/强调色/主文字）。
    pub fn swatch_meta(self) -> ThemeSwatchMeta {
        match self {
            Self::Light => ThemeSwatchMeta {
                paper: 0xfcf9f2,
                sidebar: 0xefe6d5,
                card: 0xfffefa,
                accent: 0xa85014,
                ink: 0x1c2b42,
                split_dark: None,
            },
            Self::Mist => ThemeSwatchMeta {
                paper: 0xfafbfc,
                sidebar: 0xe8ebef,
                card: 0xffffff,
                accent: 0x266161,
                ink: 0x171c24,
                split_dark: None,
            },
            Self::Dark => ThemeSwatchMeta {
                paper: 0x181714,
                sidebar: 0x100f0d,
                card: 0x211f1b,
                accent: 0xe6c28e,
                ink: 0xe6e0d6,
                split_dark: None,
            },
            Self::Obsidian => ThemeSwatchMeta {
                paper: 0x11161e,
                sidebar: 0x0a0d12,
                card: 0x171d27,
                accent: 0x5ec2b6,
                ink: 0xe4ebf3,
                split_dark: None,
            },
            Self::System => ThemeSwatchMeta {
                paper: 0xfcf9f2,
                sidebar: 0xefe6d5,
                card: 0xfffefa,
                accent: 0xa85014,
                ink: 0x1c2b42,
                split_dark: Some(ThemeSwatchSurface {
                    paper: 0x181714,
                    sidebar: 0x100f0d,
                    card: 0x211f1b,
                    accent: 0xe6c28e,
                    ink: 0xe6e0d6,
                }),
            },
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
            Self::Mist => "石膏灰",
            Self::Dark => "暖墨暗",
            Self::Obsidian => "冷曜石",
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
        self.palette_with_contrast(false)
    }

    /// 按 `packages/ui/src/styles.css` 四套宣纸书案主题 token 返回调色板；
    /// `high_contrast` 开启时提升正文、次要文字、强调色与边框对比度至 AAA 档。
    pub fn palette_with_contrast(self, high_contrast: bool) -> Palette {
        let base = match self {
            Self::Light => Palette {
                paper: 0xfcf9f2,
                sidebar: 0xefe6d5,
                card: 0xfffefa,
                surface: 0xf4f2ec,
                hover: 0xf1efe9,
                selected: 0xf3e6da,
                popover: 0xfffefa,
                ink: 0x1c2b42,
                ink_subtle: 0x56647a,
                accent: 0xf3ecdf,
                border: 0xe4ddd0,
                border_strong: 0xdadad8,
                focus_ring: 0xa85014,
                user_bubble: 0xebe5d8,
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
                surface: 0xf3f4f5,
                hover: 0xeff0f2,
                selected: 0xe3eaeb,
                popover: 0xffffff,
                ink: 0x171c24,
                ink_subtle: 0x5c6470,
                accent: 0xedf0f4,
                border: 0xdcdfe4,
                border_strong: 0xd8dadc,
                focus_ring: 0x266161,
                user_bubble: 0xe4e7ea,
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
                surface: 0x21201c,
                hover: 0x24221e,
                selected: 0x393228,
                popover: 0x22201c,
                ink: 0xe6e0d6,
                ink_subtle: 0xa9a399,
                accent: 0x27241f,
                border: 0x322f29,
                border_strong: 0x3b3832,
                focus_ring: 0xc9a276,
                user_bubble: 0x282622,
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
                surface: 0x191f27,
                hover: 0x1c212a,
                selected: 0x1d3236,
                popover: 0x171d27,
                ink: 0xe4ebf3,
                ink_subtle: 0xaeb6c2,
                accent: 0x1b2330,
                border: 0x252c38,
                border_strong: 0x313740,
                focus_ring: 0x5ec2b6,
                user_bubble: 0x20262e,
                primary: 0x5ec2b6,
                primary_foreground: 0x061c19,
                brand: 0x5ec2b6,
                success: 0x74b98a,
                error: 0xd98276,
                error_bg: 0x2b1d21,
            },
        };
        if !high_contrast {
            return base;
        }
        match self {
            Self::Light => Palette {
                ink: 0x0e1a2d,
                ink_subtle: 0x2d3b52,
                border: 0x4a576c,
                border_strong: 0x1c2b42,
                focus_ring: 0x873d0b,
                primary: 0x873d0b,
                ..base
            },
            Self::Mist => Palette {
                ink: 0x0b0e14,
                ink_subtle: 0x2e3642,
                border: 0x48515e,
                border_strong: 0x171c24,
                focus_ring: 0x184747,
                primary: 0x184747,
                ..base
            },
            Self::Dark => Palette {
                ink: 0xf7f2ea,
                ink_subtle: 0xcfc6b8,
                border: 0x9d9486,
                border_strong: 0xe6e0d6,
                focus_ring: 0xf0d2a4,
                primary: 0xf0d2a4,
                ..base
            },
            Self::Obsidian => Palette {
                ink: 0xf2f6fb,
                ink_subtle: 0xc9d5e3,
                border: 0x8fa1b5,
                border_strong: 0xe4ebf3,
                focus_ring: 0x82d8ce,
                primary: 0x82d8ce,
                ..base
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeSwatchSurface {
    pub paper: u32,
    pub sidebar: u32,
    pub card: u32,
    pub accent: u32,
    pub ink: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeSwatchMeta {
    pub paper: u32,
    pub sidebar: u32,
    pub card: u32,
    pub accent: u32,
    pub ink: u32,
    pub split_dark: Option<ThemeSwatchSurface>,
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub paper: u32,
    pub sidebar: u32,
    pub card: u32,
    pub surface: u32,
    pub hover: u32,
    pub selected: u32,
    pub popover: u32,
    pub ink: u32,
    pub ink_subtle: u32,
    pub accent: u32,
    pub border: u32,
    pub border_strong: u32,
    pub focus_ring: u32,
    pub user_bubble: u32,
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

    fn relative_luminance(color: u32) -> f64 {
        fn channel(byte: u32) -> f64 {
            let s = f64::from(byte & 0xff) / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(color >> 16) + 0.7152 * channel(color >> 8) + 0.0722 * channel(color)
    }

    fn contrast_ratio(a: u32, b: u32) -> f64 {
        let (hi, lo) = {
            let la = relative_luminance(a);
            let lb = relative_luminance(b);
            if la >= lb { (la, lb) } else { (lb, la) }
        };
        (hi + 0.05) / (lo + 0.05)
    }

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
        assert!(ThemePreference::System.swatch_meta().split_dark.is_some());
        assert!(ThemePreference::Light.swatch_meta().split_dark.is_none());
    }

    #[test]
    fn palettes_meet_wcag_contrast_and_high_contrast_thresholds() {
        for kind in [
            ThemeKind::Light,
            ThemeKind::Mist,
            ThemeKind::Dark,
            ThemeKind::Obsidian,
        ] {
            let regular = kind.palette();
            let high = kind.palette_with_contrast(true);
            assert_eq!(regular.paper, kind.palette_with_contrast(false).paper);
            assert!(
                contrast_ratio(regular.ink, regular.paper) >= 4.5,
                "{kind:?} regular ink/paper"
            );
            assert!(
                contrast_ratio(regular.primary_foreground, regular.primary) >= 4.5,
                "{kind:?} regular primary contrast"
            );
            assert!(
                contrast_ratio(regular.ink_subtle, regular.paper) >= 4.5,
                "{kind:?} regular subtle ink contrast"
            );
            assert!(
                contrast_ratio(high.ink, high.paper) >= 7.0,
                "{kind:?} high contrast ink/paper"
            );
            assert!(
                contrast_ratio(high.primary_foreground, high.primary) >= 7.0,
                "{kind:?} high contrast primary"
            );
            assert!(
                contrast_ratio(high.border_strong, high.paper)
                    > contrast_ratio(regular.border, regular.paper) + 3.0,
                "{kind:?} high contrast border_strong must be noticeably stronger than regular border"
            );
        }
    }
}
