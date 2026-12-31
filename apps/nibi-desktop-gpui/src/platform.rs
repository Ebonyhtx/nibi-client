//! 原生壳平台身份与进程启动形态（W0-04）。

use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;

pub const APP_NAME: &str = "NIBI";
const MAX_ICON_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Windows AppUserModelID。
///
/// GPUI 壳与 Electron 4.3.0 并行分发期间使用独立身份，避免两个壳互相覆盖开始菜单 /
/// 通知 / 任务栏身份；W4-07 默认切换时改为与打包身份一致的 `dev.nibi.app` /
/// `dev.nibi.app.preview`。
pub fn app_user_model_id() -> &'static str {
    if cfg!(debug_assertions) {
        "dev.nibi.app.gpui.dev"
    } else {
        "dev.nibi.app.gpui"
    }
}

/// Windows：给子进程加 `CREATE_NO_WINDOW`，避免 GUI 壳弹出控制台黑框。
/// 其他平台为 no-op。
#[cfg(windows)]
pub fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub fn hide_console(_command: &mut Command) {}

/// 在系统文件管理器中显示目标文件（Windows `explorer /select,`、macOS Finder 显示、
/// Linux 打开所在目录）。
pub fn reveal_in_file_manager(path: &std::path::Path) -> Result<(), String> {
    let target = path
        .canonicalize()
        .map_err(|error| format!("定位文件失败：{error}"))?;
    #[cfg(target_os = "windows")]
    let mut command = {
        use std::os::windows::process::CommandExt as _;
        let mut command = Command::new("explorer.exe");
        command.raw_arg(format!("/select,\"{}\"", target.display()));
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        command.arg("-R").arg(&target);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(target.parent().unwrap_or(target.as_path()));
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    hide_console(&mut command);
    command
        .spawn()
        .map(drop)
        .map_err(|error| format!("打开文件管理器失败：{error}"))
}

/// Windows Job Object：带 `KILL_ON_JOB_CLOSE`，把子进程绑定到当前壳进程的生命周期。
///
/// 句柄在本结构 Drop 时关闭；壳进程正常退出、崩溃或被系统结束时，Job 关闭会连带终止
/// assign 进去的子进程（内核），避免 Windows 关机/强杀路径留下孤儿 `nibi-rs`。
#[cfg(windows)]
pub struct ProcessJob {
    handle: isize,
}

#[cfg(windows)]
impl ProcessJob {
    pub fn attach(child: &std::process::Child) -> Option<Self> {
        use std::os::windows::io::AsRawHandle as _;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };

        // SAFETY: 句柄由本结构独占拥有并在 Drop 中关闭；`info` 在调用期间存活。
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let configured = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            let assigned = AssignProcessToJobObject(job, child.as_raw_handle() as _);
            if configured == 0 || assigned == 0 {
                CloseHandle(job);
                return None;
            }
            Some(Self {
                handle: job as isize,
            })
        }
    }
}

#[cfg(windows)]
impl Drop for ProcessJob {
    fn drop(&mut self) {
        // SAFETY: `handle` 来自成功的 `CreateJobObjectW`，只在这里关闭一次。
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.handle as _);
        }
    }
}

#[cfg(not(windows))]
pub struct ProcessJob;

#[cfg(not(windows))]
impl ProcessJob {
    pub fn attach(_child: &std::process::Child) -> Option<Self> {
        None
    }
}

/// 本机已安装编辑器/外部打开应用条目（供 `getInstalledEditors` RPC 返回）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledEditorInfo {
    pub id: String,
    pub name: String,
    pub icon_data_url: String,
}

/// 应用图标定位描述符（与 `ApplicationIconLocator` 对齐）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppIconLocator {
    pub kind: String,
    pub value: String,
}

/// 在 `PATH`（以及常见本机安装目录）中查找可执行文件，不启动任何外部子进程。
pub fn resolve_executable_in_path(binary: &str) -> Option<PathBuf> {
    let trimmed = binary.trim();
    if trimmed.is_empty() {
        return None;
    }
    let direct = Path::new(trimmed);
    if direct.is_absolute() && direct.is_file() {
        return Some(direct.to_path_buf());
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if let Some(found) = check_executable_in_dir(&dir, trimmed) {
                return Some(found);
            }
        }
    }
    None
}

fn check_executable_in_dir(dir: &Path, binary: &str) -> Option<PathBuf> {
    let exact = dir.join(binary);
    if exact.is_file() {
        return Some(exact);
    }
    #[cfg(windows)]
    {
        let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".to_owned());
        for ext in pathext.split(';').filter(|item| !item.trim().is_empty()) {
            let candidate = dir.join(format!("{binary}{}", ext.trim().to_ascii_lowercase()));
            if candidate.is_file() {
                return Some(candidate);
            }
            let upper = dir.join(format!("{binary}{}", ext.trim().to_ascii_uppercase()));
            if upper.is_file() {
                return Some(upper);
            }
        }
    }
    None
}

fn resolve_known_editor_executable(id: &str, binaries: &[&str]) -> Option<PathBuf> {
    for bin in binaries {
        if let Some(found) = resolve_executable_in_path(bin) {
            return Some(found);
        }
    }
    #[cfg(windows)]
    {
        let mut roots = Vec::new();
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            roots.push(PathBuf::from(local).join("Programs"));
        }
        if let Some(pf) = std::env::var_os("PROGRAMFILES") {
            roots.push(PathBuf::from(pf));
        }
        let rel_paths: &[&str] = match id {
            "vscode" => &["Microsoft VS Code\\Code.exe"],
            "cursor" => &["cursor\\Cursor.exe", "Cursor\\Cursor.exe"],
            "windsurf" => &["Windsurf\\Windsurf.exe"],
            "zed" => &["Zed\\Zed.exe"],
            "sublime" => &["Sublime Text\\sublime_text.exe"],
            _ => &[],
        };
        for root in roots {
            for rel in rel_paths {
                let candidate = root.join(rel);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = id;
    }
    None
}

fn svg_badge_data_url(label: &str, background: &str) -> String {
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"32\" height=\"32\" \
         viewBox=\"0 0 32 32\"><rect width=\"32\" height=\"32\" rx=\"7\" \
         fill=\"{background}\"/><text x=\"16\" y=\"21\" text-anchor=\"middle\" \
         font-family=\"system-ui,sans-serif\" font-size=\"13\" font-weight=\"700\" \
         fill=\"#FFFFFF\">{label}</text></svg>"
    );
    format!(
        "data:image/svg+xml;base64,{}",
        BASE64_STANDARD.encode(svg.as_bytes())
    )
}

fn read_icon_file_data_url(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_ICON_FILE_BYTES {
        return None;
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        "jpg" | "jpeg" => "image/jpeg",
        _ => return None,
    };
    let bytes = std::fs::read(path).ok()?;
    Some(format!(
        "data:{mime};base64,{}",
        BASE64_STANDARD.encode(bytes)
    ))
}

fn find_icon_near_executable(exe_path: &Path) -> Option<String> {
    let dir = exe_path.parent()?;
    let stem = exe_path.file_stem()?.to_str()?;
    let direct_candidates = [
        dir.join(format!("{stem}.png")),
        dir.join(format!("{stem}.svg")),
        dir.join(format!("{stem}.ico")),
        dir.join("resources")
            .join("app")
            .join("resources")
            .join("linux")
            .join("code.png"),
        dir.join("resources")
            .join("app")
            .join("resources")
            .join("win32")
            .join("code.ico"),
    ];
    for candidate in direct_candidates {
        if let Some(url) = read_icon_file_data_url(&candidate) {
            return Some(url);
        }
    }
    None
}

fn known_app_badge_for_token(raw: &str) -> Option<String> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    if lower.contains("nibi")
        && let Some(svg) = crate::load_bundled_icon(crate::nibi_icons::APP_MARK)
    {
        return Some(format!(
            "data:image/svg+xml;base64,{}",
            BASE64_STANDARD.encode(svg)
        ));
    }
    let badge = if lower.contains("vscode")
        || lower.ends_with("\\code.exe")
        || lower.ends_with("/code")
        || lower == "code"
    {
        ("VS", "#007ACC")
    } else if lower.contains("cursor") {
        ("CU", "#18181B")
    } else if lower.contains("windsurf") {
        ("WS", "#0F766E")
    } else if lower.contains("zed") {
        ("ZD", "#2563EB")
    } else if lower.contains("sublime") || lower == "subl" {
        ("ST", "#D97706")
    } else if lower.contains("intellij") || lower.contains("idea") {
        ("IJ", "#4F46E5")
    } else if lower.contains("nvim") || lower.contains("neovim") {
        ("NV", "#15803D")
    } else if lower.contains("chrome") || lower.contains("chromium") {
        ("CR", "#2563EB")
    } else if lower.contains("edge") || lower.contains("msedge") {
        ("ED", "#0284C7")
    } else if lower.contains("firefox") {
        ("FF", "#EA580C")
    } else if lower.contains("safari") {
        ("SF", "#0284C7")
    } else if lower.contains("explorer")
        || lower.contains("finder")
        || lower.contains("file-manager")
    {
        ("FM", "#475569")
    } else if lower.contains("terminal")
        || lower.contains("powershell")
        || lower.contains("iterm")
        || lower.ends_with("\\wt.exe")
        || lower == "wt"
    {
        (">_", "#1E293B")
    } else if lower.contains("feishu") || lower.contains("lark") {
        ("FL", "#00B96B")
    } else if lower.contains("telegram") {
        ("TG", "#229ED9")
    } else if lower.contains("slack") {
        ("SL", "#4A154B")
    } else if lower.contains("discord") {
        ("DC", "#5865F2")
    } else if lower.contains("notion") {
        ("NT", "#111827")
    } else if lower.contains("figma") {
        ("FG", "#7C3AED")
    } else {
        return None;
    };
    Some(svg_badge_data_url(badge.0, badge.1))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn lookup_linux_system_icon(identifier: &str) -> Option<String> {
    let slug = identifier
        .rsplit(['.', '/', '\\'])
        .next()
        .unwrap_or(identifier)
        .trim()
        .to_ascii_lowercase();
    if slug.is_empty()
        || !slug
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return None;
    }
    let candidates = [
        PathBuf::from(format!("/usr/share/icons/hicolor/48x48/apps/{slug}.png")),
        PathBuf::from(format!("/usr/share/icons/hicolor/scalable/apps/{slug}.svg")),
        PathBuf::from(format!("/usr/share/pixmaps/{slug}.png")),
        PathBuf::from(format!("/usr/share/pixmaps/{slug}.svg")),
    ];
    for candidate in candidates {
        if let Some(url) = read_icon_file_data_url(&candidate) {
            return Some(url);
        }
    }
    None
}

/// 探测本机已安装的外部编辑器/打开方式，返回带图标 data URL 的有序列表。
pub fn detect_installed_editors(file_path: Option<&str>) -> Vec<InstalledEditorInfo> {
    let specs: &[(&str, &str, &[&str], &str, &str)] = &[
        ("vscode", "VS Code", &["code", "code.cmd"], "VS", "#007ACC"),
        (
            "cursor",
            "Cursor",
            &["cursor", "cursor.cmd"],
            "CU",
            "#18181B",
        ),
        (
            "windsurf",
            "Windsurf",
            &["windsurf", "windsurf.cmd"],
            "WS",
            "#0F766E",
        ),
        ("zed", "Zed", &["zed"], "ZD", "#2563EB"),
        (
            "sublime",
            "Sublime Text",
            &["subl", "sublime_text"],
            "ST",
            "#D97706",
        ),
        (
            "idea",
            "IntelliJ IDEA",
            &["idea", "idea64"],
            "IJ",
            "#4F46E5",
        ),
        ("neovim", "Neovim", &["nvim"], "NV", "#15803D"),
    ];
    let mut editors = Vec::new();
    for (id, name, binaries, badge, color) in specs {
        if let Some(exe_path) = resolve_known_editor_executable(id, binaries) {
            let icon_data_url = find_icon_near_executable(&exe_path)
                .unwrap_or_else(|| svg_badge_data_url(badge, color));
            editors.push(InstalledEditorInfo {
                id: (*id).to_owned(),
                name: (*name).to_owned(),
                icon_data_url,
            });
        }
    }
    if file_path.is_some_and(|raw| !raw.trim().is_empty()) {
        let (fm_id, fm_name) = if cfg!(target_os = "windows") {
            ("explorer", "File Explorer")
        } else if cfg!(target_os = "macos") {
            ("finder", "Finder")
        } else {
            ("file-manager", "File Manager")
        };
        editors.push(InstalledEditorInfo {
            id: fm_id.to_owned(),
            name: fm_name.to_owned(),
            icon_data_url: svg_badge_data_url("FM", "#475569"),
        });
    }
    editors
}

/// 根据应用定位符列表解析真实图标或内置 SVG 徽标 data URL。
pub fn resolve_application_icon(locators: &[AppIconLocator]) -> Option<String> {
    for locator in locators {
        let value = locator.value.trim();
        if value.is_empty() {
            continue;
        }
        let path = Path::new(value);
        if let Some(direct_icon) = read_icon_file_data_url(path) {
            return Some(direct_icon);
        }
        if path.is_file()
            && let Some(near_icon) = find_icon_near_executable(path)
        {
            return Some(near_icon);
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(linux_icon) = lookup_linux_system_icon(value) {
            return Some(linux_icon);
        }
        if let Some(badge) = known_app_badge_for_token(value) {
            return Some(badge);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_stable_per_profile() {
        if cfg!(debug_assertions) {
            assert_eq!(app_user_model_id(), "dev.nibi.app.gpui.dev");
        } else {
            assert_eq!(app_user_model_id(), "dev.nibi.app.gpui");
        }
        assert_eq!(APP_NAME, "NIBI");
    }

    #[test]
    fn application_icon_resolves_nibi_and_known_apps() {
        let nibi_icon = resolve_application_icon(&[AppIconLocator {
            kind: "windows-aumid".to_owned(),
            value: app_user_model_id().to_owned(),
        }])
        .expect("nibi icon");
        assert!(nibi_icon.starts_with("data:image/svg+xml;base64,"));

        let vscode_icon = resolve_application_icon(&[AppIconLocator {
            kind: "darwin-bundle-id".to_owned(),
            value: "com.microsoft.VSCode".to_owned(),
        }])
        .expect("vscode icon");
        assert!(vscode_icon.starts_with("data:image/svg+xml;base64,"));

        assert!(
            resolve_application_icon(&[AppIconLocator {
                kind: "darwin-bundle-id".to_owned(),
                value: "com.example.nonexistent-app-xyz".to_owned(),
            }])
            .is_none()
        );
    }
}
