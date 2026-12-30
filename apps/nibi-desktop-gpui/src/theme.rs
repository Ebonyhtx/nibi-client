//! NIBI Folio Desk 四主题配色、字体栈与 WCAG 对比度调色板（纯 Rust，不依赖 GPUI）。

use std::sync::{PoisonError, RwLock};

const DEFAULT_SANS_FAMILY: &str = "Inter";
const DEFAULT_DISPLAY_FAMILY: &str = "Newsreader";
const DEFAULT_MONO_FAMILY: &str = "JetBrains Mono";

#[cfg(target_os = "windows")]
const CJK_SANS_FALLBACKS: &[&str] = &["Microsoft YaHei UI", "Microsoft YaHei", "Segoe UI"];
#[cfg(target_os = "macos")]
const CJK_SANS_FALLBACKS: &[&str] = &["PingFang SC", "Hiragino Sans GB", "Helvetica Neue"];
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const CJK_SANS_FALLBACKS: &[&str] = &["Noto Sans CJK SC", "Noto Sans SC", "DejaVu Sans"];

#[cfg(target_os = "windows")]
const CJK_SERIF_FALLBACKS: &[&str] = &["Noto Serif SC", "NSimSun", "Georgia"];
#[cfg(target_os = "macos")]
const CJK_SERIF_FALLBACKS: &[&str] = &["Noto Serif SC", "Songti SC", "Georgia"];
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const CJK_SERIF_FALLBACKS: &[&str] = &["Noto Serif CJK SC", "Noto Serif SC", "DejaVu Serif"];

#[derive(Debug, Clone)]
struct ResolvedFontFamilies {
    sans: String,
    display: String,
    mono: String,
}

static RESOLVED_FONTS: RwLock<Option<ResolvedFontFamilies>> = RwLock::new(None);

/// 缓存解析到的字族名，供诊断与外观配置共用。
pub fn set_resolved_font_families(
    sans: impl Into<String>,
    display: impl Into<String>,
    mono: impl Into<String>,
) {
    let mut guard = RESOLVED_FONTS
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    *guard = Some(ResolvedFontFamilies {
        sans: sans.into(),
        display: display.into(),
        mono: mono.into(),
    });
}

/// 返回 `(sans, display, mono)` 当前生效字族名快照。
pub fn resolved_font_families() -> (String, String, String) {
    let guard = RESOLVED_FONTS
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    match guard.as_ref() {
        Some(fonts) => (
            fonts.sans.clone(),
            fonts.display.clone(),
            fonts.mono.clone(),
        ),
        None => (
            DEFAULT_SANS_FAMILY.to_owned(),
            DEFAULT_DISPLAY_FAMILY.to_owned(),
            DEFAULT_MONO_FAMILY.to_owned(),
        ),
    }
}

/// 正文与控件无衬线字族（Inter Variable + 平台 CJK 无衬线回退）。
pub fn font_sans() -> String {
    resolved_font_families().0
}

/// 宣纸品牌/展示标题衬线字族（Newsreader Variable + 平台 CJK 衬线回退）。
pub fn font_display() -> String {
    resolved_font_families().1
}

/// 路径、命令、代码与 Diff 等宽字族（JetBrains Mono Variable + 平台等宽/CJK 回退）。
pub fn font_mono() -> String {
    resolved_font_families().2
}

/// 平台 CJK 无衬线回退栈（用于诊断与回退探测）。
pub fn cjk_fallback_sans() -> &'static [&'static str] {
    CJK_SANS_FALLBACKS
}

/// 平台 CJK 衬线回退栈（用于诊断与回退探测）。
pub fn cjk_fallback_serif() -> &'static [&'static str] {
    CJK_SERIF_FALLBACKS
}

pub(crate) fn platform_fallback_sans() -> &'static str {
    CJK_SANS_FALLBACKS
        .first()
        .copied()
        .unwrap_or(".SystemUIFont")
}

pub(crate) fn platform_fallback_serif() -> &'static str {
    CJK_SERIF_FALLBACKS.first().copied().unwrap_or("Georgia")
}

pub(crate) fn platform_fallback_mono() -> &'static str {
    if cfg!(target_os = "windows") {
        "Cascadia Mono"
    } else if cfg!(target_os = "macos") {
        "Menlo"
    } else {
        "DejaVu Sans Mono"
    }
}

/// `DESIGN.md` `text-ui-*` 字号阶梯：严格以 `--ui-font-size`（默认 14px）按相对偏移计算。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiTextScale {
    pub xl: f32,
    pub lg: f32,
    pub base: f32,
    pub caption: f32,
    pub sm: f32,
    pub xs: f32,
}

impl UiTextScale {
    pub fn from_base_px(ui_font_size_px: u16) -> Self {
        let base = f32::from(ui_font_size_px.clamp(
            crate::appearance::MIN_UI_FONT_SIZE_PX,
            crate::appearance::MAX_UI_FONT_SIZE_PX,
        ));
        Self {
            xl: base + 4.0,
            lg: base + 2.0,
            base,
            caption: (base - 1.0).max(9.0),
            sm: (base - 2.0).max(9.0),
            xs: (base - 4.0).max(8.0),
        }
    }
}

pub fn text_ui_xl(ui_font_size_px: u16) -> f32 {
    UiTextScale::from_base_px(ui_font_size_px).xl
}

pub fn text_ui_lg(ui_font_size_px: u16) -> f32 {
    UiTextScale::from_base_px(ui_font_size_px).lg
}

pub fn text_ui_base(ui_font_size_px: u16) -> f32 {
    UiTextScale::from_base_px(ui_font_size_px).base
}

pub fn text_ui_caption(ui_font_size_px: u16) -> f32 {
    UiTextScale::from_base_px(ui_font_size_px).caption
}

pub fn text_ui_sm(ui_font_size_px: u16) -> f32 {
    UiTextScale::from_base_px(ui_font_size_px).sm
}

pub fn text_ui_xs(ui_font_size_px: u16) -> f32 {
    UiTextScale::from_base_px(ui_font_size_px).xs
}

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
    pub fn is_dark(self) -> bool {
        matches!(self, Self::Dark | Self::Obsidian)
    }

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

    /// 对应 `@nibi/ui` CSS 主题名（`nibi-light` / `nibi-mist` / `nibi-dark` / `nibi-obsidian`）。
    pub fn css_key(self) -> &'static str {
        match self {
            Self::Light => "nibi-light",
            Self::Mist => "nibi-mist",
            Self::Dark => "nibi-dark",
            Self::Obsidian => "nibi-obsidian",
        }
    }

    /// 返回窗口/WebView 初始化背景色 `(r, g, b, a)`，防止启动首帧白屏闪烁。
    pub fn background_rgba(self) -> (u8, u8, u8, u8) {
        let hex = self.palette().paper;
        (
            ((hex >> 16) & 0xff) as u8,
            ((hex >> 8) & 0xff) as u8,
            (hex & 0xff) as u8,
            255,
        )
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
    /// `high_contrast` 开启时提升正文、次要文字、强调色、边框与 Git/Diff 语义色对比度至 AAA 档。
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
                success: 0x2b6e47,
                success_bg: 0xe7f4ec,
                warning: 0x8a5200,
                warning_bg: 0xfaf0dc,
                info: 0x1e5c8c,
                info_bg: 0xe6f0f8,
                error: 0xb04033,
                error_bg: 0xfbe9e7,
                git_modified: 0x8f5600,
                git_added: 0x1d6b5e,
                git_deleted: 0xa8362a,
                git_renamed: 0x1e5c8c,
                git_untracked: 0x1d6b5e,
                diff_added_fg: 0x20683c,
                diff_added_bg: 0xe4f3e9,
                diff_removed_fg: 0xa83228,
                diff_removed_bg: 0xfbe7e5,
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
                success: 0x276a45,
                success_bg: 0xe6f4ec,
                warning: 0x875000,
                warning_bg: 0xf9efdb,
                info: 0x1b5a8a,
                info_bg: 0xe5eff8,
                error: 0xa33642,
                error_bg: 0xfbe9ec,
                git_modified: 0x8c5300,
                git_added: 0x1b685c,
                git_deleted: 0xa33642,
                git_renamed: 0x1b5a8a,
                git_untracked: 0x1b685c,
                diff_added_fg: 0x1f663b,
                diff_added_bg: 0xe3f3e8,
                diff_removed_fg: 0xa1333f,
                diff_removed_bg: 0xfae6e9,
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
                success_bg: 0x1b2d22,
                warning: 0xe6b450,
                warning_bg: 0x332917,
                info: 0x78b4e6,
                info_bg: 0x1b2a38,
                error: 0xe37d72,
                error_bg: 0x3a2622,
                git_modified: 0xe8b24a,
                git_added: 0x66c2b0,
                git_deleted: 0xe37d72,
                git_renamed: 0x7ab6e8,
                git_untracked: 0x66c2b0,
                diff_added_fg: 0x79c993,
                diff_added_bg: 0x1a2e22,
                diff_removed_fg: 0xe88076,
                diff_removed_bg: 0x38201e,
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
                success: 0x74c292,
                success_bg: 0x152b23,
                warning: 0xe6b85c,
                warning_bg: 0x2b2517,
                info: 0x74b8f0,
                info_bg: 0x162738,
                error: 0xe8827a,
                error_bg: 0x2b1d21,
                git_modified: 0xebb854,
                git_added: 0x5ec2b6,
                git_deleted: 0xe8827a,
                git_renamed: 0x74b8f0,
                git_untracked: 0x5ec2b6,
                diff_added_fg: 0x76cc98,
                diff_added_bg: 0x152b22,
                diff_removed_fg: 0xeb847c,
                diff_removed_bg: 0x331c20,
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
                success: 0x195331,
                warning: 0x683c00,
                info: 0x12446b,
                error: 0x821d14,
                git_modified: 0x6b3e00,
                git_added: 0x125247,
                git_deleted: 0x821d14,
                git_renamed: 0x12446b,
                git_untracked: 0x125247,
                diff_added_fg: 0x134e2a,
                diff_removed_fg: 0x821b14,
                ..base
            },
            Self::Mist => Palette {
                ink: 0x0b0e14,
                ink_subtle: 0x2e3642,
                border: 0x48515e,
                border_strong: 0x171c24,
                focus_ring: 0x184747,
                primary: 0x184747,
                success: 0x18502f,
                warning: 0x663a00,
                info: 0x104269,
                error: 0x7d1c28,
                git_modified: 0x693c00,
                git_added: 0x105045,
                git_deleted: 0x7d1c28,
                git_renamed: 0x104269,
                git_untracked: 0x105045,
                diff_added_fg: 0x124c28,
                diff_removed_fg: 0x7d1a26,
                ..base
            },
            Self::Dark => Palette {
                ink: 0xf7f2ea,
                ink_subtle: 0xcfc6b8,
                border: 0x9d9486,
                border_strong: 0xe6e0d6,
                focus_ring: 0xf0d2a4,
                primary: 0xf0d2a4,
                success: 0x98e0ae,
                success_bg: 0x14251b,
                warning: 0xf7cc74,
                warning_bg: 0x2b2110,
                info: 0x9bd0fc,
                info_bg: 0x152330,
                error: 0xffa399,
                git_modified: 0xf7ca70,
                git_added: 0x8ae0cf,
                git_deleted: 0xffa399,
                git_renamed: 0x9bd0fc,
                git_untracked: 0x8ae0cf,
                diff_added_fg: 0x98e6b1,
                diff_added_bg: 0x132419,
                diff_removed_fg: 0xffa69c,
                diff_removed_bg: 0x301917,
                ..base
            },
            Self::Obsidian => Palette {
                ink: 0xf2f6fb,
                ink_subtle: 0xc9d5e3,
                border: 0x8fa1b5,
                border_strong: 0xe4ebf3,
                focus_ring: 0x82d8ce,
                primary: 0x82d8ce,
                success: 0x94e3b2,
                success_bg: 0x0f241c,
                warning: 0xf7cf7a,
                warning_bg: 0x241e11,
                info: 0x99d2ff,
                info_bg: 0x102030,
                error: 0xffa69e,
                git_modified: 0xfad078,
                git_added: 0x87e3d6,
                git_deleted: 0xffa69e,
                git_renamed: 0x99d2ff,
                git_untracked: 0x87e3d6,
                diff_added_fg: 0x96e8b7,
                diff_added_bg: 0x10231b,
                diff_removed_fg: 0xffa8a0,
                diff_removed_bg: 0x2b161a,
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
    pub success_bg: u32,
    pub warning: u32,
    pub warning_bg: u32,
    pub info: u32,
    pub info_bg: u32,
    pub error: u32,
    pub error_bg: u32,
    pub git_modified: u32,
    pub git_added: u32,
    pub git_deleted: u32,
    pub git_renamed: u32,
    pub git_untracked: u32,
    pub diff_added_fg: u32,
    pub diff_added_bg: u32,
    pub diff_removed_fg: u32,
    pub diff_removed_bg: u32,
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
        assert!(!ThemeKind::Light.is_dark());
        assert!(!ThemeKind::Mist.is_dark());
        assert!(ThemeKind::Dark.is_dark());
        assert!(ThemeKind::Obsidian.is_dark());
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
    fn ui_text_scale_follows_design_md_offsets() {
        let default_scale = UiTextScale::from_base_px(14);
        assert_eq!(default_scale.xl, 18.0);
        assert_eq!(default_scale.lg, 16.0);
        assert_eq!(default_scale.base, 14.0);
        assert_eq!(default_scale.caption, 13.0);
        assert_eq!(default_scale.sm, 12.0);
        assert_eq!(default_scale.xs, 10.0);
        assert_eq!(text_ui_xl(16), 20.0);
        assert_eq!(text_ui_xs(12), 8.0);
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
                contrast_ratio(regular.git_modified, regular.card) >= 4.5,
                "{kind:?} regular git_modified contrast"
            );
            assert!(
                contrast_ratio(regular.git_added, regular.card) >= 4.5,
                "{kind:?} regular git_added contrast"
            );
            assert!(
                contrast_ratio(regular.git_deleted, regular.card) >= 4.5,
                "{kind:?} regular git_deleted contrast"
            );
            assert!(
                contrast_ratio(regular.diff_added_fg, regular.diff_added_bg) >= 4.5,
                "{kind:?} regular diff_added contrast"
            );
            assert!(
                contrast_ratio(regular.diff_removed_fg, regular.diff_removed_bg) >= 4.5,
                "{kind:?} regular diff_removed contrast"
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
                contrast_ratio(high.diff_added_fg, high.diff_added_bg) >= 7.0,
                "{kind:?} high contrast diff_added"
            );
            assert!(
                contrast_ratio(high.diff_removed_fg, high.diff_removed_bg) >= 7.0,
                "{kind:?} high contrast diff_removed"
            );
            assert!(
                contrast_ratio(high.border_strong, high.paper)
                    > contrast_ratio(regular.border, regular.paper) + 3.0,
                "{kind:?} high contrast border_strong must be noticeably stronger than regular border"
            );
        }
    }
}
