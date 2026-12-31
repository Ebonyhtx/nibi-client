//! 窗口尺寸/位置与界面缩放（W2-01）。
//!
//! 尺寸默认 1200×800、最小 480×640，持久化在 `setting.json.desktopWindowSize`；
//! 缩放等级 -3..=5（步进 1.1），持久化在 `setting.json.desktopZoomLevel`。
//! 最大化时只保存普通窗口尺寸，不把最大化后的工作区尺寸写回。

use crate::settings::{NativeSettings, WindowSizeSettings};

pub const DEFAULT_WINDOW_WIDTH: f32 = 1200.0;
pub const DEFAULT_WINDOW_HEIGHT: f32 = 800.0;
pub const MIN_WINDOW_WIDTH: f32 = 480.0;
pub const MIN_WINDOW_HEIGHT: f32 = 640.0;
pub const WINDOW_SIZE_PERSIST_DEBOUNCE_MS: u64 = 250;

pub const ZOOM_MIN_LEVEL: i32 = -3;
pub const ZOOM_MAX_LEVEL: i32 = 5;
pub const ZOOM_FACTOR_STEP: f32 = 1.1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedWindowSize {
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

fn clamp_dimension(value: f32, minimum: f32, available: f32) -> f32 {
    let value = if value.is_finite() { value } else { minimum };
    let maximum = if available.is_finite() {
        available.floor().max(minimum)
    } else {
        f32::INFINITY
    };
    value.floor().max(minimum).min(maximum)
}

pub fn resolve_window_size(
    persisted: Option<&WindowSizeSettings>,
    work_area_width: f32,
    work_area_height: f32,
) -> ResolvedWindowSize {
    let width = persisted
        .map(|size| size.width as f32)
        .unwrap_or(DEFAULT_WINDOW_WIDTH);
    let height = persisted
        .map(|size| size.height as f32)
        .unwrap_or(DEFAULT_WINDOW_HEIGHT);
    ResolvedWindowSize {
        width: clamp_dimension(width, MIN_WINDOW_WIDTH, work_area_width),
        height: clamp_dimension(height, MIN_WINDOW_HEIGHT, work_area_height),
        maximized: persisted.is_some_and(|size| size.maximized),
    }
}

pub fn resolve_startup_window_size(
    settings: &NativeSettings,
    work_area_width: f32,
    work_area_height: f32,
) -> ResolvedWindowSize {
    resolve_window_size(
        settings.desktop_window_size.as_ref(),
        work_area_width,
        work_area_height,
    )
}

pub fn min_window_logical_size() -> tao::dpi::LogicalSize<f64> {
    tao::dpi::LogicalSize::new(f64::from(MIN_WINDOW_WIDTH), f64::from(MIN_WINDOW_HEIGHT))
}

/// 从逻辑窗口恢复尺寸与最大化标志生成可持久化尺寸。
pub fn persistable_window_size(width: f32, height: f32, maximized: bool) -> WindowSizeSettings {
    let width = if width.is_finite() {
        width
    } else {
        MIN_WINDOW_WIDTH
    }
    .floor()
    .max(MIN_WINDOW_WIDTH);
    let height = if height.is_finite() {
        height
    } else {
        MIN_WINDOW_HEIGHT
    }
    .floor()
    .max(MIN_WINDOW_HEIGHT);
    WindowSizeSettings {
        width: width.min(u32::MAX as f32) as u32,
        height: height.min(u32::MAX as f32) as u32,
        maximized,
    }
}

pub fn clamp_zoom_level(level: i32) -> i32 {
    level.clamp(ZOOM_MIN_LEVEL, ZOOM_MAX_LEVEL)
}

pub fn normalized_zoom_level(level: Option<i32>) -> i32 {
    clamp_zoom_level(level.unwrap_or(0))
}

pub fn zoom_factor(level: i32) -> f32 {
    ZOOM_FACTOR_STEP.powi(clamp_zoom_level(level))
}

pub fn next_zoom_level(current: i32, delta: i32) -> i32 {
    clamp_zoom_level(clamp_zoom_level(current).saturating_add(delta))
}

pub fn zoom_percent_label(level: i32) -> String {
    format!("{}%", (zoom_factor(level) * 100.0).round() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_default_and_clamps_to_work_area() {
        let defaults = resolve_window_size(None, 1920.0, 1080.0);
        assert_eq!(defaults.width, 1200.0);
        assert_eq!(defaults.height, 800.0);
        assert!(!defaults.maximized);

        let small = resolve_window_size(
            Some(&WindowSizeSettings {
                width: 320,
                height: 200,
                maximized: true,
            }),
            1920.0,
            1080.0,
        );
        assert_eq!(small.width, 480.0);
        assert_eq!(small.height, 640.0);
        assert!(small.maximized);

        let oversized = resolve_window_size(
            Some(&WindowSizeSettings {
                width: 4000,
                height: 3000,
                maximized: false,
            }),
            1366.4,
            768.9,
        );
        assert_eq!(oversized.width, 1366.0);
        assert_eq!(oversized.height, 768.0);

        let tiny_work_area = resolve_window_size(None, 400.0, 500.0);
        assert_eq!(tiny_work_area.width, 480.0);
        assert_eq!(tiny_work_area.height, 640.0);
    }

    #[test]
    fn persists_normal_bounds_for_maximized_and_windowed() {
        let windowed = persistable_window_size(1000.9, 700.2, false);
        assert_eq!(
            windowed,
            WindowSizeSettings {
                width: 1000,
                height: 700,
                maximized: false,
            }
        );
        let maximized = persistable_window_size(1000.9, 700.2, true);
        assert_eq!(
            maximized,
            WindowSizeSettings {
                width: 1000,
                height: 700,
                maximized: true,
            }
        );
        let tiny = persistable_window_size(100.0, 100.0, false);
        assert_eq!(tiny.width, 480);
        assert_eq!(tiny.height, 640);
    }

    #[test]
    fn clamps_zoom_levels_and_computes_factor() {
        assert_eq!(clamp_zoom_level(-99), -3);
        assert_eq!(clamp_zoom_level(99), 5);
        assert_eq!(normalized_zoom_level(None), 0);
        assert_eq!(next_zoom_level(5, 1), 5);
        assert_eq!(next_zoom_level(-3, -1), -3);
        assert_eq!(next_zoom_level(0, 1), 1);
        assert!((zoom_factor(0) - 1.0).abs() < 1e-6);
        assert!((zoom_factor(1) - 1.1).abs() < 1e-6);
        assert!((zoom_factor(-1) - (1.0 / 1.1)).abs() < 1e-5);
        assert_eq!(zoom_percent_label(0), "100%");
        assert_eq!(zoom_percent_label(5), "161%");
    }
}
