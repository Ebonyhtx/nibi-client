//! Windows 可执行文件资源：产品图标与版本信息（W0-04）。
//!
//! 只有目标平台是 Windows 时才调用 `winresource`；其他平台的构建不受影响。
//! DPI 感知 manifest 由 rustc 默认内嵌（PerMonitorV2），这里不再额外写入，
//! 否则与 rustc 的 MANIFEST 资源重名导致 CVTRES CVT1100 / LNK1123。

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(not(windows))]
    {
        // 非 Windows 平台不需要可执行文件资源；winresource 也只在 Windows 构建依赖里。
        let _ = std::env::var_os("CARGO_CFG_TARGET_OS");
    }
    #[cfg(windows)]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
            return;
        }

        let manifest_dir = std::path::PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"),
        );
        let icon = manifest_dir.join("../../packages/desktop/build/icon.ico");
        println!("cargo:rerun-if-changed={}", icon.display());

        let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_owned());
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon(&icon.to_string_lossy());
        resource.set("ProductName", "NIBI Desktop");
        resource.set("FileDescription", "NIBI Desktop");
        resource.set("OriginalFilename", "nibi-desktop-gpui.exe");
        resource.set("InternalName", "nibi-desktop-gpui");
        resource.set("FileVersion", &version);
        resource.set("ProductVersion", &version);
        resource
            .compile()
            .expect("embedding Windows icon/version resources failed");
    }
}
