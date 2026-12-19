//! NIBI Folio Desk 四主题配色，取值来自 packages/ui/src/styles.css 的 `.theme-nibi-*`。

use std::path::PathBuf;

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeKind {
    Light,
    Mist,
    Dark,
    Obsidian,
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

fn config_path() -> Option<PathBuf> {
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE")
    } else {
        std::env::var_os("HOME")
    }?;
    Some(PathBuf::from(home).join(".nibi/v2/gpui-desktop.json"))
}

pub fn load_theme() -> ThemeKind {
    let Some(path) = config_path() else {
        return ThemeKind::Light;
    };
    let Ok(metadata) = std::fs::metadata(&path) else {
        return ThemeKind::Light;
    };
    if metadata.len() > 256 * 1024 {
        return ThemeKind::Light;
    }
    let Ok(text) = std::fs::read_to_string(&path) else {
        return ThemeKind::Light;
    };
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| value["theme"].as_str().and_then(ThemeKind::from_key))
        .unwrap_or(ThemeKind::Light)
}

pub fn save_theme(theme: ThemeKind) {
    let Some(path) = config_path() else {
        return;
    };
    let Some(parent) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let mut value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    value["theme"] = Value::String(theme.key().to_owned());
    let Ok(serialized) = serde_json::to_vec_pretty(&value) else {
        return;
    };
    let temp = path.with_extension("json.tmp");
    if std::fs::write(&temp, serialized).is_ok() {
        let _ = std::fs::rename(&temp, &path);
    }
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
}
