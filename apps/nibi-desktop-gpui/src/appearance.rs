//! 外观与字体偏好（W1-12）：持久化在 `<config_dir>/gpui-desktop.json`。
//!
//! 字段与旧桌面对齐：`theme`（含 `system`）、`uiFontSizePx`（12–20，默认 14）、
//! `codeFontSizePx`（12–20，默认 12）。保留未知字段，唯一临时文件原子替换。

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::theme::ThemePreference;

pub const MIN_UI_FONT_SIZE_PX: u16 = 12;
pub const MAX_UI_FONT_SIZE_PX: u16 = 20;
pub const DEFAULT_UI_FONT_SIZE_PX: u16 = 14;
pub const MIN_CODE_FONT_SIZE_PX: u16 = 12;
pub const MAX_CODE_FONT_SIZE_PX: u16 = 20;
pub const DEFAULT_CODE_FONT_SIZE_PX: u16 = 12;
const MAX_APPEARANCE_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppearanceSettings {
    pub theme: ThemePreference,
    pub ui_font_size_px: u16,
    pub code_font_size_px: u16,
    pub high_contrast: bool,
    pub reduced_motion: bool,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::Light,
            ui_font_size_px: DEFAULT_UI_FONT_SIZE_PX,
            code_font_size_px: DEFAULT_CODE_FONT_SIZE_PX,
            high_contrast: false,
            reduced_motion: false,
        }
    }
}

impl AppearanceSettings {
    pub fn from_value(value: &Value) -> Self {
        let theme = value["theme"]
            .as_str()
            .and_then(ThemePreference::from_key)
            .unwrap_or_default();
        Self {
            theme,
            ui_font_size_px: normalize_font_size(
                value["uiFontSizePx"].as_u64(),
                MIN_UI_FONT_SIZE_PX,
                MAX_UI_FONT_SIZE_PX,
                DEFAULT_UI_FONT_SIZE_PX,
            ),
            code_font_size_px: normalize_font_size(
                value["codeFontSizePx"]
                    .as_u64()
                    .or_else(|| value["codePreview"]["fontSizePx"].as_u64()),
                MIN_CODE_FONT_SIZE_PX,
                MAX_CODE_FONT_SIZE_PX,
                DEFAULT_CODE_FONT_SIZE_PX,
            ),
            high_contrast: value["highContrast"].as_bool().unwrap_or(false),
            reduced_motion: value["reducedMotion"].as_bool().unwrap_or(false),
        }
    }

    pub fn ui_scale(&self) -> f32 {
        f32::from(self.ui_font_size_px) / f32::from(DEFAULT_UI_FONT_SIZE_PX)
    }

    pub fn ui_text_scale(&self) -> crate::theme::UiTextScale {
        crate::theme::UiTextScale::from_base_px(self.ui_font_size_px)
    }

    #[cfg(test)]
    pub fn next_ui_font_size(&self) -> u16 {
        match self.ui_font_size_px {
            12 => 13,
            13 => 14,
            14 => 15,
            15 => 16,
            16 => 18,
            18 => 20,
            _ => 12,
        }
    }

    #[cfg(test)]
    pub fn next_code_font_size(&self) -> u16 {
        match self.code_font_size_px {
            12 => 13,
            13 => 14,
            14 => 15,
            15 => 16,
            16 => 18,
            18 => 20,
            _ => 12,
        }
    }

    pub fn next_theme(&self) -> ThemePreference {
        self.theme.next()
    }
}

fn normalize_font_size(value: Option<u64>, min: u16, max: u16, default: u16) -> u16 {
    match value {
        Some(size) => (size as u16).clamp(min, max),
        None => default,
    }
}

pub fn load_appearance_from(path: &Path) -> AppearanceSettings {
    let Ok(metadata) = std::fs::metadata(path) else {
        return AppearanceSettings::default();
    };
    if metadata.len() > MAX_APPEARANCE_BYTES {
        return AppearanceSettings::default();
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return AppearanceSettings::default();
    };
    serde_json::from_str::<Value>(&text)
        .ok()
        .map(|value| AppearanceSettings::from_value(&value))
        .unwrap_or_default()
}

pub fn save_appearance_to(path: &Path, settings: &AppearanceSettings) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("外观配置缺少父目录".to_owned());
    };
    std::fs::create_dir_all(parent).map_err(|error| format!("创建配置目录失败：{error}"))?;
    let mut value = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::Object(Map::new()));
    apply_appearance(&mut value, settings);
    let serialized = serde_json::to_vec_pretty(&value)
        .map_err(|error| format!("序列化外观配置失败：{error}"))?;
    let temp = path.with_extension(format!("json.tmp-{}", unique_stamp()));
    if let Err(error) = std::fs::write(&temp, serialized) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("写入外观配置失败：{error}"));
    }
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("替换外观配置失败：{error}"));
    }
    Ok(())
}

fn apply_appearance(root: &mut Value, settings: &AppearanceSettings) {
    root["theme"] = json!(settings.theme.key());
    root["uiFontSizePx"] = json!(settings.ui_font_size_px);
    root["codeFontSizePx"] = json!(settings.code_font_size_px);
    root["highContrast"] = json!(settings.high_contrast);
    root["reducedMotion"] = json!(settings.reduced_motion);
    if let Some(map) = root.as_object_mut() {
        // 旧外观文件把代码字号放在 codePreview 对象里；保持两份同步，避免旧读取方漂移。
        let code_preview = map
            .entry("codePreview".to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if !code_preview.is_object() {
            *code_preview = Value::Object(Map::new());
        }
        code_preview["fontSizePx"] = json!(settings.code_font_size_px);
    }
}

fn unique_stamp() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(label: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nibi-gpui-appearance-{label}-{}", unique_stamp()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir.join("gpui-desktop.json")
    }

    #[test]
    fn parses_defaults_legacy_theme_and_clamps_fonts() {
        let defaults = AppearanceSettings::from_value(&json!({}));
        assert_eq!(defaults, AppearanceSettings::default());
        assert_eq!(defaults.theme, ThemePreference::Light);
        assert_eq!(defaults.ui_font_size_px, 14);
        assert_eq!(defaults.code_font_size_px, 12);
        assert!(!defaults.high_contrast);
        assert!(!defaults.reduced_motion);

        let system = AppearanceSettings::from_value(&json!({
            "theme": "system",
            "uiFontSizePx": 99,
            "codePreview": {"fontSizePx": 1},
            "highContrast": true,
            "reducedMotion": true
        }));
        assert_eq!(system.theme, ThemePreference::System);
        assert_eq!(system.ui_font_size_px, 20);
        assert_eq!(system.code_font_size_px, 12);
        assert!(system.high_contrast);
        assert!(system.reduced_motion);

        let legacy = AppearanceSettings::from_value(&json!({
            "theme": "nibi-obsidian",
            "uiFontSizePx": 10,
            "codeFontSizePx": 16
        }));
        assert_eq!(legacy.theme, ThemePreference::Obsidian);
        assert_eq!(legacy.ui_font_size_px, 12);
        assert_eq!(legacy.code_font_size_px, 16);
        assert_eq!(
            AppearanceSettings::from_value(&json!({"theme": "bogus"})).theme,
            ThemePreference::Light
        );
    }

    #[test]
    fn font_cycles_cover_bounds_and_scale() {
        let mut settings = AppearanceSettings::default();
        let seen: Vec<u16> = (0..7)
            .map(|_| {
                let current = settings.ui_font_size_px;
                settings.ui_font_size_px = settings.next_ui_font_size();
                current
            })
            .collect();
        assert_eq!(seen, vec![14, 15, 16, 18, 20, 12, 13]);
        assert!((settings.ui_scale() - 1.0).abs() < f32::EPSILON);
        let mut code = 12;
        for _ in 0..7 {
            let next = AppearanceSettings {
                code_font_size_px: code,
                ..AppearanceSettings::default()
            }
            .next_code_font_size();
            assert!((12..=20).contains(&next));
            code = next;
        }
    }

    #[test]
    fn saves_atomically_preserving_unknown_fields() {
        let path = temp_path("roundtrip");
        std::fs::write(
            &path,
            r#"{"theme":"mist","keep":123,"codePreview":{"showLineNumbers":false}}"#,
        )
        .expect("seed");
        let settings = AppearanceSettings {
            theme: ThemePreference::System,
            ui_font_size_px: 18,
            code_font_size_px: 15,
            high_contrast: true,
            reduced_motion: true,
        };
        save_appearance_to(&path, &settings).expect("save");
        let loaded = load_appearance_from(&path);
        assert_eq!(loaded, settings);
        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
        assert_eq!(raw["keep"], 123);
        assert_eq!(raw["codePreview"]["showLineNumbers"], false);
        assert_eq!(raw["codePreview"]["fontSizePx"], 15);
        assert_eq!(raw["theme"], "system");
        assert_eq!(raw["highContrast"], true);
        assert_eq!(raw["reducedMotion"], true);
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }
}
