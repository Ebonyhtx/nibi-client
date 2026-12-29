//! 「关于 NIBI」快照与版权年份纯逻辑（W2-01）。
//!
//! 原生壳用应用内模态展示版本、版权与构建信息；文案走 i18n 目录。
//! 版本号来自 `build.rs` 注入的单一产品版本 `NIBI_PRODUCT_VERSION`，构建提交/时间来自可选构建环境，缺失统一显示 `unknown`。

use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AboutInfo {
    pub version: String,
    pub commit: String,
    pub build_time: String,
    pub environment: String,
    pub copyright_year: u32,
}

fn normalize_build_value(value: Option<&str>) -> String {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("unknown")
        .to_owned()
}

pub fn current_year_from_unix_seconds(seconds: u64) -> u32 {
    let days = (seconds / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    year.max(0) as u32
}

pub fn current_year() -> u32 {
    current_year_from_unix_seconds(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0),
    )
}

/// 编译期注入的统一产品版本（优先 `NIBI_RELEASE_VERSION` / 根 `package.json`，回退 crate 版本）。
pub fn product_version() -> &'static str {
    match option_env!("NIBI_PRODUCT_VERSION") {
        Some(version) if !version.trim().is_empty() => version,
        _ => env!("CARGO_PKG_VERSION"),
    }
}

impl AboutInfo {
    pub fn current() -> Self {
        Self {
            version: normalize_build_value(Some(product_version())),
            commit: normalize_build_value(option_env!("NIBI_BUILD_COMMIT")),
            build_time: normalize_build_value(option_env!("NIBI_BUILD_TIME")),
            environment: normalize_build_value(option_env!("NIBI_ENV")),
            copyright_year: current_year(),
        }
    }
}

pub fn optimized_for_apple_silicon() -> bool {
    cfg!(all(target_os = "macos", target_arch = "aarch64"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_civil_year_from_unix_seconds() {
        assert_eq!(current_year_from_unix_seconds(0), 1970);
        assert_eq!(current_year_from_unix_seconds(1_700_000_000), 2023);
        assert_eq!(current_year_from_unix_seconds(1_735_689_600), 2025);
        assert_eq!(current_year_from_unix_seconds(1_766_169_600), 2025);
        assert_eq!(current_year_from_unix_seconds(1_800_000_000), 2027);
        // 2026-12-20T00:00:00Z
        assert_eq!(current_year_from_unix_seconds(1_797_724_800), 2026);
        // 跨年前一秒 2026-12-31T23:59:59Z
        assert_eq!(current_year_from_unix_seconds(1_798_675_199), 2026);
    }

    #[test]
    fn normalizes_missing_build_metadata() {
        assert_eq!(normalize_build_value(None), "unknown");
        assert_eq!(normalize_build_value(Some("   ")), "unknown");
        assert_eq!(normalize_build_value(Some(" abc123 ")), "abc123");
        let info = AboutInfo::current();
        assert_eq!(info.version, product_version());
        assert!(!info.commit.is_empty());
        assert!(info.copyright_year >= 2026);
    }
}
