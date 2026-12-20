//! 窗口尺寸/位置与界面缩放（W2-01）。
//!
//! 尺寸默认 1200×800、最小 480×640，持久化在 `setting.json.desktopWindowSize`；
//! 缩放等级 -3..=5（步进 1.1），持久化在 `setting.json.desktopZoomLevel`。
//! 最大化时只保存普通窗口尺寸，不把最大化后的工作区尺寸写回。

use gpui_kit::{App, Pixels, WindowBounds, px, size};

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

pub fn startup_window_bounds(settings: &NativeSettings, cx: &mut App) -> WindowBounds {
    let (available_width, available_height) = cx
        .primary_display()
        .map(|display| {
            let bounds = display.visible_bounds();
            (bounds.size.width.as_f32(), bounds.size.height.as_f32())
        })
        .unwrap_or((f32::INFINITY, f32::INFINITY));
    let resolved = resolve_window_size(
        settings.desktop_window_size.as_ref(),
        available_width,
        available_height,
    );
    let centered = WindowBounds::centered(None, size(px(resolved.width), px(resolved.height)), cx);
    if resolved.maximized {
        WindowBounds::Maximized(centered.get_bounds())
    } else {
        centered
    }
}

pub fn min_window_size() -> gpui_kit::Size<Pixels> {
    size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT))
}

/// 从窗口当前 `WindowBounds` 生成可持久化尺寸。GPUI 的 Maximized/Fullscreen 变体携带
/// 的是恢复尺寸，最大化标志独立保存。
pub fn persistable_window_size(bounds: WindowBounds) -> WindowSizeSettings {
    let (inner, maximized) = match bounds {
        WindowBounds::Windowed(bounds) => (bounds, false),
        WindowBounds::Maximized(restore) => (restore, true),
        WindowBounds::Fullscreen(restore) => (restore, false),
    };
    let width = inner.size.width.as_f32().floor().max(MIN_WINDOW_WIDTH);
    let height = inner.size.height.as_f32().floor().max(MIN_WINDOW_HEIGHT);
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
    use gpui_kit::Bounds;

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
        let restore = Bounds::new(
            gpui_kit::point(px(10.0), px(20.0)),
            size(px(1000.9), px(700.2)),
        );
        let windowed = persistable_window_size(WindowBounds::Windowed(restore));
        assert_eq!(
            windowed,
            WindowSizeSettings {
                width: 1000,
                height: 700,
                maximized: false,
            }
        );
        let maximized = persistable_window_size(WindowBounds::Maximized(restore));
        assert_eq!(
            maximized,
            WindowSizeSettings {
                width: 1000,
                height: 700,
                maximized: true,
            }
        );
        let tiny = persistable_window_size(WindowBounds::Windowed(Bounds::new(
            gpui_kit::point(px(0.0), px(0.0)),
            size(px(100.0), px(100.0)),
        )));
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
