//! NIBI Folio Desk 四主题配色、随包三族字体、语义色阶与 `gpui_component::Theme` 同步。

use std::cell::RefCell;
use std::sync::{Arc, PoisonError, RwLock};

use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::{Colorize as _, Theme as ComponentTheme, ThemeMode, ThemeRegistry};
use gpui_kit::{App, Hsla, Pixels, SharedString, Window, px, rgb, rgba, transparent_black};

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
    sans: SharedString,
    display: SharedString,
    mono: SharedString,
}

static RESOLVED_FONTS: RwLock<Option<ResolvedFontFamilies>> = RwLock::new(None);

#[derive(Debug, Clone, PartialEq, Eq)]
struct ComponentThemeSyncKey {
    kind: ThemeKind,
    high_contrast: bool,
    ui_font_size_px: u16,
    code_font_size_px: u16,
    reduced_motion: bool,
    font_sans: SharedString,
    font_mono: SharedString,
}

thread_local! {
    static LAST_SYNCED_COMPONENT_THEME: RefCell<Option<ComponentThemeSyncKey>> =
        const { RefCell::new(None) };
}

/// 缓存由 `register_bundled_fonts` 探测到的真实已注册字族名，避免硬编码字族名漂移。
pub fn set_resolved_font_families(
    sans: impl Into<SharedString>,
    display: impl Into<SharedString>,
    mono: impl Into<SharedString>,
) {
    let mut guard = RESOLVED_FONTS
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    *guard = Some(ResolvedFontFamilies {
        sans: sans.into(),
        display: display.into(),
        mono: mono.into(),
    });
    LAST_SYNCED_COMPONENT_THEME.with(|cell| {
        *cell.borrow_mut() = None;
    });
}

/// 返回 `(sans, display, mono)` 当前生效字族名快照。
pub fn resolved_font_families() -> (SharedString, SharedString, SharedString) {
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
            SharedString::from(DEFAULT_SANS_FAMILY),
            SharedString::from(DEFAULT_DISPLAY_FAMILY),
            SharedString::from(DEFAULT_MONO_FAMILY),
        ),
    }
}

/// 正文与控件无衬线字族（Inter Variable + 平台 CJK 无衬线回退）。
pub fn font_sans() -> SharedString {
    resolved_font_families().0
}

/// 宣纸品牌/展示标题衬线字族（Newsreader Variable + 平台 CJK 衬线回退）。
pub fn font_display() -> SharedString {
    resolved_font_families().1
}

/// 路径、命令、代码与 Diff 等宽字族（JetBrains Mono Variable + 平台等宽/CJK 回退）。
pub fn font_mono() -> SharedString {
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

pub fn text_ui_xl(ui_font_size_px: u16) -> Pixels {
    px(UiTextScale::from_base_px(ui_font_size_px).xl)
}

pub fn text_ui_lg(ui_font_size_px: u16) -> Pixels {
    px(UiTextScale::from_base_px(ui_font_size_px).lg)
}

pub fn text_ui_base(ui_font_size_px: u16) -> Pixels {
    px(UiTextScale::from_base_px(ui_font_size_px).base)
}

pub fn text_ui_caption(ui_font_size_px: u16) -> Pixels {
    px(UiTextScale::from_base_px(ui_font_size_px).caption)
}

pub fn text_ui_sm(ui_font_size_px: u16) -> Pixels {
    px(UiTextScale::from_base_px(ui_font_size_px).sm)
}

pub fn text_ui_xs(ui_font_size_px: u16) -> Pixels {
    px(UiTextScale::from_base_px(ui_font_size_px).xs)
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

#[inline]
fn hsla_rgb(hex: u32) -> Hsla {
    Hsla::from(rgb(hex))
}

/// 将当前宣纸书案四套主题配色、随包三族字体及明暗模式完整同步到 `gpui_component::Theme`，
/// 确保 `Diff`、`Tree`、`PopupMenu`、`Collapsible`、`Questionnaire`、`Setting`、`Tooltip`、`Kbd`
/// 等原生组件始终与宣纸书案保持一致，不掉色为默认黑白。
pub fn sync_gpui_component_theme(
    kind: ThemeKind,
    palette: &Palette,
    appearance: &crate::appearance::AppearanceSettings,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    if !cx.has_global::<ComponentTheme>() && !cx.has_global::<ThemeRegistry>() {
        return;
    }
    let target_mode = if kind.is_dark() {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    let sans = font_sans();
    let mono = font_mono();
    // 先登记本次同步键再触发 `ComponentTheme::change/update`，防止任何平台同步重入刷新导致递归。
    let sync_key = ComponentThemeSyncKey {
        kind,
        high_contrast: appearance.high_contrast,
        ui_font_size_px: appearance.ui_font_size_px,
        code_font_size_px: appearance.code_font_size_px,
        reduced_motion: appearance.reduced_motion,
        font_sans: sans.clone(),
        font_mono: mono.clone(),
    };
    LAST_SYNCED_COMPONENT_THEME.with(|cell| {
        *cell.borrow_mut() = Some(sync_key);
    });

    if !cx.has_global::<ComponentTheme>() || ComponentTheme::global(cx).mode != target_mode {
        ComponentTheme::change(target_mode, window, cx);
    }

    let is_dark = kind.is_dark();

    let paper = hsla_rgb(palette.paper);
    let sidebar = hsla_rgb(palette.sidebar);
    let card = hsla_rgb(palette.card);
    let surface = hsla_rgb(palette.surface);
    let hover = hsla_rgb(palette.hover);
    let selected = hsla_rgb(palette.selected);
    let popover = hsla_rgb(palette.popover);
    let ink = hsla_rgb(palette.ink);
    let ink_subtle = hsla_rgb(palette.ink_subtle);
    let border = hsla_rgb(palette.border);
    let border_strong = hsla_rgb(palette.border_strong);
    let focus_ring = hsla_rgb(palette.focus_ring);
    let primary = hsla_rgb(palette.primary);
    let primary_fg = hsla_rgb(palette.primary_foreground);
    let brand = hsla_rgb(palette.brand);
    // `gpui_component::diff::Diff` 直接用 `cx.theme().success` / `danger` 的 12% 与 28% 透明度
    // 绘制整行底色与词级内联高亮；浅色常态下调亮色阶使词级块清透温润不发浊，
    // 同时保持 `Palette` 自有文字色阶与 WCAG AA/AAA 对比度单测不变。
    let success = if !is_dark && !appearance.high_contrast {
        match kind {
            ThemeKind::Light => hsla_rgb(0x2e9a58),
            ThemeKind::Mist => hsla_rgb(0x289658),
            ThemeKind::Dark | ThemeKind::Obsidian => hsla_rgb(palette.diff_added_fg),
        }
    } else {
        hsla_rgb(palette.diff_added_fg)
    };
    let success_bg = hsla_rgb(palette.diff_added_bg);
    let warning = hsla_rgb(palette.warning);
    let info = hsla_rgb(palette.info);
    let danger = if !is_dark && !appearance.high_contrast {
        match kind {
            ThemeKind::Light => hsla_rgb(0xd94b3e),
            ThemeKind::Mist => hsla_rgb(0xd64554),
            ThemeKind::Dark | ThemeKind::Obsidian => hsla_rgb(palette.diff_removed_fg),
        }
    } else {
        hsla_rgb(palette.diff_removed_fg)
    };
    let danger_bg = hsla_rgb(palette.diff_removed_bg);
    let git_added = hsla_rgb(palette.git_added);

    let primary_hover = if is_dark {
        primary.lighten(0.08)
    } else {
        primary.darken(0.08)
    };
    let primary_active = if is_dark {
        primary.darken(0.10)
    } else {
        primary.darken(0.16)
    };
    let danger_hover = if is_dark {
        danger.lighten(0.08)
    } else {
        danger.darken(0.08)
    };
    let danger_active = danger.darken(0.14);
    let success_hover = if is_dark {
        success.lighten(0.08)
    } else {
        success.darken(0.08)
    };
    let success_active = success.darken(0.14);
    let warning_hover = if is_dark {
        warning.lighten(0.08)
    } else {
        warning.darken(0.08)
    };
    let warning_active = warning.darken(0.14);
    let info_hover = if is_dark {
        info.lighten(0.08)
    } else {
        info.darken(0.08)
    };
    let info_active = info.darken(0.14);
    let selection = primary.opacity(if is_dark { 0.28 } else { 0.20 });
    let overlay = if is_dark {
        Hsla::from(rgba(0x00000066))
    } else {
        Hsla::from(rgba(0x1c2b4238))
    };

    let base_highlight = if is_dark {
        HighlightTheme::default_dark()
    } else {
        HighlightTheme::default_light()
    };
    let mut highlight = (*base_highlight).clone();
    highlight.name = format!("NIBI {}", kind.label());
    highlight.appearance = target_mode;
    highlight.style.editor_background = Some(card);
    highlight.style.editor_foreground = Some(ink);
    highlight.style.editor_active_line = Some(surface);
    highlight.style.editor_gutter_background = Some(surface);
    highlight.style.editor_line_number = Some(ink_subtle);
    highlight.style.editor_active_line_number = Some(ink);
    highlight.style.status = Default::default();
    let highlight_arc = Arc::new(highlight);

    ComponentTheme::update(cx, |theme| {
        theme.font_family = sans.clone();
        theme.mono_font_family = mono.clone();
        theme.font_size = px(f32::from(appearance.ui_font_size_px));
        theme.mono_font_size = px(f32::from(appearance.code_font_size_px));
        theme.radius = px(8.0);
        theme.radius_lg = px(12.0);
        theme.window_radius = px(10.0);
        theme.highlight_theme = highlight_arc;

        let c = &mut theme.colors;
        c.background = paper;
        c.foreground = ink;
        c.muted = surface;
        c.muted_foreground = ink_subtle;
        c.popover = popover;
        c.popover_foreground = ink;
        c.group_box = card;
        c.group_box_foreground = ink;
        c.accordion = card;
        c.accent = hover;
        c.accent_foreground = ink;
        c.border = border;
        c.input = border_strong;
        c.ring = focus_ring;
        c.caret = primary;
        c.selection = selection;
        c.drag_border = primary.opacity(0.65);
        c.drop_target = primary.opacity(0.18);
        c.link = primary;
        c.link_hover = brand;
        c.link_active = primary_active;

        c.primary = primary;
        c.primary_foreground = primary_fg;
        c.primary_hover = primary_hover;
        c.primary_active = primary_active;
        c.secondary = surface;
        c.secondary_foreground = ink;
        c.secondary_hover = hover;
        c.secondary_active = selected;

        c.button = card;
        c.button_foreground = ink;
        c.button_hover = hover;
        c.button_active = selected;
        c.button_primary = primary;
        c.button_primary_foreground = primary_fg;
        c.button_primary_hover = primary_hover;
        c.button_primary_active = primary_active;
        c.button_secondary = surface;
        c.button_secondary_foreground = ink;
        c.button_secondary_hover = hover;
        c.button_secondary_active = selected;

        c.danger = danger;
        c.danger_foreground = primary_fg;
        c.danger_hover = danger_hover;
        c.danger_active = danger_active;
        c.button_danger = danger.mix_oklab(transparent_black(), 0.2);
        c.button_danger_foreground = danger;
        c.button_danger_hover = danger.mix_oklab(transparent_black(), 0.3);
        c.button_danger_active = danger.mix_oklab(transparent_black(), 0.4);

        c.success = success;
        c.success_foreground = primary_fg;
        c.success_hover = success_hover;
        c.success_active = success_active;
        c.button_success = success.mix_oklab(transparent_black(), 0.2);
        c.button_success_foreground = success;
        c.button_success_hover = success.mix_oklab(transparent_black(), 0.3);
        c.button_success_active = success.mix_oklab(transparent_black(), 0.4);

        c.warning = warning;
        c.warning_foreground = primary_fg;
        c.warning_hover = warning_hover;
        c.warning_active = warning_active;
        c.button_warning = warning.mix_oklab(transparent_black(), 0.2);
        c.button_warning_foreground = warning;
        c.button_warning_hover = warning.mix_oklab(transparent_black(), 0.3);
        c.button_warning_active = warning.mix_oklab(transparent_black(), 0.4);

        c.info = info;
        c.info_foreground = primary_fg;
        c.info_hover = info_hover;
        c.info_active = info_active;
        c.button_info = info.mix_oklab(transparent_black(), 0.2);
        c.button_info_foreground = info;
        c.button_info_hover = info.mix_oklab(transparent_black(), 0.3);
        c.button_info_active = info.mix_oklab(transparent_black(), 0.4);

        c.sidebar = sidebar;
        c.sidebar_foreground = ink;
        c.sidebar_border = border;
        c.sidebar_accent = selected;
        c.sidebar_accent_foreground = ink;
        c.sidebar_primary = primary;
        c.sidebar_primary_foreground = primary_fg;

        c.list = card;
        c.list_even = paper;
        c.list_head = surface;
        c.list_hover = hover;
        c.list_active = selected;
        c.list_active_border = primary;
        c.list_highlight_foreground = primary;

        c.table = card;
        c.table_even = paper;
        c.table_head = surface;
        c.table_head_foreground = ink_subtle;
        c.table_foot = surface;
        c.table_foot_foreground = ink_subtle;
        c.table_hover = hover;
        c.table_active = selected;
        c.table_active_border = primary;
        c.table_row_border = border;

        c.tab = transparent_black();
        c.tab_foreground = ink_subtle;
        c.tab_active = card;
        c.tab_active_foreground = ink;
        c.tab_bar = surface;
        c.tab_bar_segmented = surface;

        c.switch = border_strong;
        c.switch_thumb = card;
        c.progress_bar = primary;
        c.skeleton = surface;
        c.slider_bar = primary;
        c.slider_thumb = card;

        c.scrollbar = transparent_black();
        c.scrollbar_thumb = border_strong.opacity(0.75);
        c.scrollbar_thumb_hover = ink_subtle.opacity(0.8);

        c.title_bar = paper;
        c.title_bar_border = border;
        c.status_bar = surface;
        c.status_bar_border = border;
        c.description_list_label = surface;
        c.description_list_label_foreground = ink_subtle;
        c.overlay = overlay;
        c.window_border = border_strong;

        c.red = danger;
        c.red_light = danger_bg;
        c.green = success;
        c.green_light = success_bg;
        c.blue = info;
        c.blue_light = hsla_rgb(palette.info_bg);
        c.yellow = warning;
        c.yellow_light = hsla_rgb(palette.warning_bg);
        c.cyan = git_added;
        c.cyan_light = success_bg;
    });

    cx.set_reduce_motion(appearance.reduced_motion);
}

/// 仅当主题、高对比度、字号、减少动效或已探测字体变化时同步 `gpui_component::Theme`，避免每帧重刷。
pub fn sync_gpui_component_theme_if_needed(
    kind: ThemeKind,
    palette: &Palette,
    appearance: &crate::appearance::AppearanceSettings,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    let key = ComponentThemeSyncKey {
        kind,
        high_contrast: appearance.high_contrast,
        ui_font_size_px: appearance.ui_font_size_px,
        code_font_size_px: appearance.code_font_size_px,
        reduced_motion: appearance.reduced_motion,
        font_sans: font_sans(),
        font_mono: font_mono(),
    };
    let unchanged = LAST_SYNCED_COMPONENT_THEME.with(|cell| cell.borrow().as_ref() == Some(&key));
    if unchanged {
        return;
    }
    sync_gpui_component_theme(kind, palette, appearance, window, cx);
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
        assert_eq!(text_ui_xl(16), px(20.0));
        assert_eq!(text_ui_xs(12), px(8.0));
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
