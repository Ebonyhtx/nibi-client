//! 构建脚本：注入单一来源的产品版本号，并在 Windows 目标嵌入产品图标与版本资源（W0-04 / W2-11）。
//!
//! 产品版本优先级：`NIBI_RELEASE_VERSION` 环境变量 → 仓库根目录 `VERSION` →
//! 仓库根目录 `package.json`（兼容回退）→ `CARGO_PKG_VERSION`，统一写入 `NIBI_PRODUCT_VERSION`
//! 供 `about`、自动更新、强更门禁、日志与反馈共用。
//! DPI 感知 manifest 由 rustc 默认内嵌（PerMonitorV2），这里不再额外写入，
//! 否则与 rustc 的 MANIFEST 资源重名导致 CVTRES CVT1100 / LNK1123。

use std::path::{Path, PathBuf};

fn extract_json_string_field(raw: &str, field: &str) -> Option<String> {
    let needle = format!("\"{field}\"");
    let start = raw.find(&needle)?;
    let rest = &raw[start + needle.len()..];
    let colon = rest.find(':')?;
    let after_colon = rest[colon + 1..].trim_start();
    let quoted = after_colon.strip_prefix('"')?;
    let end = quoted.find('"')?;
    let value = quoted[..end].trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

fn resolve_product_version(manifest_dir: &Path) -> String {
    if let Ok(explicit) = std::env::var("NIBI_RELEASE_VERSION") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    let root_version_file = manifest_dir.join("../../VERSION");
    if let Ok(raw) = std::fs::read_to_string(&root_version_file) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    let root_package_json = manifest_dir.join("../../package.json");
    if let Ok(raw) = std::fs::read_to_string(&root_package_json)
        && let Some(version) = extract_json_string_field(&raw, "version")
    {
        return version;
    }
    std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_owned())
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=NIBI_RELEASE_VERSION");

    let manifest_dir = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"),
    );
    let root_version_file = manifest_dir.join("../../VERSION");
    println!("cargo:rerun-if-changed={}", root_version_file.display());
    let root_package_json = manifest_dir.join("../../package.json");
    if root_package_json.exists() {
        println!("cargo:rerun-if-changed={}", root_package_json.display());
    }

    let product_version = resolve_product_version(&manifest_dir);
    println!("cargo:rustc-env=NIBI_PRODUCT_VERSION={product_version}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        // Windows MSVC 默认主线程栈仅 1 MB；GPUI debug 构建下 `NibiDesktopApp::new` 与
        // 深层视图树渲染极易触发 `STATUS_STACK_OVERFLOW`，统一提升主线程栈至 16 MB。
        println!("cargo:rustc-link-arg-bins=/STACK:16777216");
        println!("cargo:rustc-link-arg-tests=/STACK:16777216");
    }

    #[cfg(windows)]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
            return;
        }

        fn pack_windows_version_u64(version: &str) -> Option<u64> {
            let trimmed = version.trim();
            let core = trimmed
                .strip_prefix('v')
                .or_else(|| trimmed.strip_prefix('V'))
                .unwrap_or(trimmed);
            let numeric = core.split(['-', '+']).next()?;
            let mut parts = numeric.split('.');
            let major = u64::from(parts.next()?.parse::<u16>().ok()?);
            let minor = u64::from(
                parts
                    .next()
                    .and_then(|s| s.parse::<u16>().ok())
                    .unwrap_or(0),
            );
            let patch = u64::from(
                parts
                    .next()
                    .and_then(|s| s.parse::<u16>().ok())
                    .unwrap_or(0),
            );
            let release = u64::from(
                parts
                    .next()
                    .and_then(|s| s.parse::<u16>().ok())
                    .unwrap_or(0),
            );
            Some((major << 48) | (minor << 32) | (patch << 16) | release)
        }

        let icon = manifest_dir.join("assets/icon.ico");
        println!("cargo:rerun-if-changed={}", icon.display());

        let mut resource = winresource::WindowsResource::new();
        resource.set_icon(&icon.to_string_lossy());
        resource.set("ProductName", "NIBI Desktop");
        resource.set("FileDescription", "NIBI Desktop");
        resource.set("OriginalFilename", "nibi-desktop-gpui.exe");
        resource.set("InternalName", "nibi-desktop-gpui");
        resource.set("FileVersion", &product_version);
        resource.set("ProductVersion", &product_version);
        if let Some(packed) = pack_windows_version_u64(&product_version) {
            resource.set_version_info(winresource::VersionInfo::FILEVERSION, packed);
            resource.set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed);
        }
        resource
            .compile()
            .expect("embedding Windows icon/version resources failed");
    }
}
