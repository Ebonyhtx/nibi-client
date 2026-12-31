//! 更新安装交接、Windows 随包资源锁清理与 Linux AppImage/系统包安装（W2-11）。
//!
//! 对齐：
//! - `docs/desktop/windows-update-install-handoff.md`
//! - `docs/desktop/linux-appimage-deep-link.md`
//! - `docs/desktop/linux-pacman-package.md`
//! - `docs/desktop/gpui-auto-update-and-packaging.md`

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::updater::LinuxPackageKind;

pub const WINDOWS_UPDATE_LOCK_RELEASE_GRACE_MS: u64 = 750;
pub const WINDOWS_INSTALLER_PROCESS_HELPER_FILE_NAME: &str = "nibi-installer-process-helper.exe";
pub const WINDOWS_UPDATE_PROCESS_CLEANUP_WAIT_MS: u64 = 5_000;
pub const LINUX_DESKTOP_OWNERSHIP_COMMENT: &str = "Comment=NIBI Desktop App";

const WINDOWS_PACKAGED_RESOURCE_DIRS: &[&str] = &["rust-kernel", "nibi", "tools"];
const WINDOWS_UPDATE_PROCESS_TARGETS: &[&[&str]] = &[
    &["rust-kernel", "nibi-rs.exe"],
    &["tools", "runtime-host", "nibi-runtime-host.exe"],
    &[
        "tools",
        "runtime-host",
        WINDOWS_INSTALLER_PROCESS_HELPER_FILE_NAME,
    ],
    &["tools", "ripgrep", "rg.exe"],
    &["tools", "ugrep", "ugrep.exe"],
];

/// Linux AppImage 写入用户 `.desktop` 时允许透传的安全启动参数白名单。
const LINUX_APPIMAGE_ALLOWED_FLAGS: &[&str] = &[
    "--no-sandbox",
    "--disable-gpu",
    "--disable-software-rasterizer",
];
const LINUX_APPIMAGE_ALLOWED_PREFIXES: &[&str] = &[
    "--use-gl=",
    "--use-angle=",
    "--disable-features=",
    "--enable-features=",
];

// ── Windows 随包资源锁扫描与清理 ────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsResourceLockProcess {
    pub pid: u32,
    pub executable_path: Option<String>,
    pub command_line: Option<String>,
}

fn normalize_windows_match(value: &str) -> String {
    value.trim().replace('/', "\\").to_ascii_lowercase()
}

pub fn resolve_windows_resource_lock_markers(resources_dir: &Path) -> Vec<PathBuf> {
    WINDOWS_PACKAGED_RESOURCE_DIRS
        .iter()
        .map(|sub| resources_dir.join(sub))
        .collect()
}

pub fn resolve_windows_update_process_targets(resources_dir: &Path) -> Vec<PathBuf> {
    WINDOWS_UPDATE_PROCESS_TARGETS
        .iter()
        .map(|segments| {
            let mut path = resources_dir.to_path_buf();
            for seg in *segments {
                path.push(seg);
            }
            path
        })
        .collect()
}

/// 判定某进程是否仍引用随包资源，且严格排除当前 GUI 进程本身（禁止在交接前误杀自身）。
pub fn is_windows_process_referencing_markers(
    process: &WindowsResourceLockProcess,
    self_pid: u32,
    markers: &[PathBuf],
) -> bool {
    if process.pid == 0 || process.pid == self_pid {
        return false;
    }
    let normalized_markers: Vec<String> = markers
        .iter()
        .map(|m| normalize_windows_match(&m.to_string_lossy()))
        .filter(|m| !m.is_empty())
        .collect();
    if normalized_markers.is_empty() {
        return false;
    }
    let haystack = normalize_windows_match(&format!(
        "{} {}",
        process.command_line.as_deref().unwrap_or_default(),
        process.executable_path.as_deref().unwrap_or_default()
    ));
    normalized_markers
        .iter()
        .any(|marker| haystack.contains(marker))
}

fn ps_single_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// 构造只读扫描脚本；必须排除执行查询的 PowerShell `$PID` 与主壳 `self_pid`，
/// 因为资源路径会作为脚本文本出现在 PowerShell 命令行里。
pub fn build_windows_process_query_script(markers: &[PathBuf], self_pid: u32) -> String {
    let literals: Vec<String> = markers
        .iter()
        .map(|m| ps_single_quoted(&m.to_string_lossy()))
        .collect();
    let joined = literals.join(", ");
    format!(
        "$ErrorActionPreference = 'SilentlyContinue'\n\
         $markers = @({joined})\n\
         $ownPid = $PID\n\
         $guiPid = {self_pid}\n\
         $rows = Get-CimInstance Win32_Process | Select-Object ProcessId, CommandLine, ExecutablePath\n\
         $matches = @()\n\
         foreach ($row in $rows) {{\n\
           if ($row.ProcessId -eq $ownPid -or $row.ProcessId -eq $guiPid) {{ continue }}\n\
           $haystack = (([string]$row.CommandLine) + ' ' + ([string]$row.ExecutablePath)).Replace('/', '\\').ToLowerInvariant()\n\
           foreach ($marker in $markers) {{\n\
             $needle = ([string]$marker).Replace('/', '\\').ToLowerInvariant()\n\
             if ($needle.Length -gt 0 -and $haystack.Contains($needle)) {{\n\
               $matches += $row\n\
               break\n\
             }}\n\
           }}\n\
         }}\n\
         $matches | ConvertTo-Json -Compress\n"
    )
}

pub fn build_windows_helper_args(targets: &[PathBuf], wait_ms: u64) -> Vec<String> {
    let mut args = vec![
        "--terminate".to_owned(),
        "--wait-ms".to_owned(),
        wait_ms.to_string(),
        "--json".to_owned(),
    ];
    for target in targets {
        args.push("--target".to_owned());
        args.push(target.to_string_lossy().into_owned());
    }
    args
}

#[cfg(target_os = "windows")]
fn run_windows_resource_lock_cleanup(resources_dir: &Path) {
    let helper = resources_dir
        .join("tools")
        .join("runtime-host")
        .join(WINDOWS_INSTALLER_PROCESS_HELPER_FILE_NAME);
    if helper.is_file() {
        let targets = resolve_windows_update_process_targets(resources_dir);
        let args = build_windows_helper_args(&targets, WINDOWS_UPDATE_PROCESS_CLEANUP_WAIT_MS);
        let mut cmd = Command::new(&helper);
        crate::platform::hide_console(&mut cmd);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        match cmd.output() {
            Ok(out) => {
                crate::logging::info(
                    "update-install",
                    &format!(
                        "Windows installer process helper finished code={:?}",
                        out.status.code()
                    ),
                );
                std::thread::sleep(std::time::Duration::from_millis(
                    WINDOWS_UPDATE_LOCK_RELEASE_GRACE_MS,
                ));
                return;
            }
            Err(error) => {
                crate::logging::warn(
                    "update-install",
                    &format!("调用 installer process helper 失败，回退 PowerShell 扫描：{error}"),
                );
            }
        }
    }

    let markers = resolve_windows_resource_lock_markers(resources_dir);
    let self_pid = std::process::id();
    let script = build_windows_process_query_script(&markers, self_pid);
    let mut ps = Command::new("powershell.exe");
    crate::platform::hide_console(&mut ps);
    ps.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &script,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let output = match ps.output() {
        Ok(out) if out.status.success() => out,
        Ok(out) => {
            crate::logging::warn(
                "update-install",
                &format!(
                    "Windows 资源锁扫描非零退出（fail-open 继续安装）：{:?}",
                    out.status.code()
                ),
            );
            return;
        }
        Err(error) => {
            crate::logging::warn(
                "update-install",
                &format!("Windows 资源锁扫描失败（fail-open 继续安装）：{error}"),
            );
            return;
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let rows = parse_windows_ps_rows(stdout.trim());
    let pids: Vec<u32> = rows
        .into_iter()
        .filter(|row| is_windows_process_referencing_markers(row, self_pid, &markers))
        .map(|row| row.pid)
        .collect();
    if pids.is_empty() {
        return;
    }

    for pid in &pids {
        let mut kill = Command::new("taskkill.exe");
        crate::platform::hide_console(&mut kill);
        kill.args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Err(error) = kill.status() {
            crate::logging::warn(
                "update-install",
                &format!("taskkill PID={pid} 失败（fail-open 继续安装）：{error}"),
            );
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(
        WINDOWS_UPDATE_LOCK_RELEASE_GRACE_MS,
    ));
}

pub fn parse_windows_ps_rows(raw: &str) -> Vec<WindowsResourceLockProcess> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return Vec::new();
    };
    let items: Vec<&serde_json::Value> = match &value {
        serde_json::Value::Array(arr) => arr.iter().collect(),
        serde_json::Value::Object(_) => vec![&value],
        _ => return Vec::new(),
    };
    items
        .into_iter()
        .filter_map(|item| {
            let pid = item
                .get("ProcessId")?
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())?;
            if pid == 0 {
                return None;
            }
            Some(WindowsResourceLockProcess {
                pid,
                executable_path: item
                    .get("ExecutablePath")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                command_line: item
                    .get("CommandLine")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect()
}

// ── Linux 包安装命令与 AppImage 原子替换 ────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnSpec {
    pub program: String,
    pub args: Vec<String>,
}

/// 构造无 shell 拼接的 Linux 原生包升级命令；无提权工具或非系统包形态时返回 `None`（回退文件管理器定位）。
pub fn build_linux_package_install_command(
    kind: LinuxPackageKind,
    package_path: &Path,
    pkexec_available: bool,
) -> Option<SpawnSpec> {
    if !pkexec_available {
        return None;
    }
    let path_str = package_path.to_str()?.to_owned();
    if path_str.is_empty() || path_str.contains('\0') {
        return None;
    }
    match kind {
        LinuxPackageKind::Deb => Some(SpawnSpec {
            program: "pkexec".to_owned(),
            args: vec!["dpkg".to_owned(), "-i".to_owned(), path_str],
        }),
        LinuxPackageKind::Rpm => Some(SpawnSpec {
            program: "pkexec".to_owned(),
            args: vec!["rpm".to_owned(), "-Uvh".to_owned(), path_str],
        }),
        LinuxPackageKind::Pacman => Some(SpawnSpec {
            program: "pkexec".to_owned(),
            args: vec![
                "pacman".to_owned(),
                "-U".to_owned(),
                "--noconfirm".to_owned(),
                path_str,
            ],
        }),
        LinuxPackageKind::AppImage | LinuxPackageKind::Standalone => None,
    }
}

/// AppImage 原子替换：复制为同目录 `.new` → 设 `0755` → 备份旧文件 `.bak` → rename 提交，失败回滚 `.bak`。
pub fn replace_appimage_atomically(
    downloaded_path: &Path,
    target_appimage: &Path,
) -> Result<(), String> {
    if !downloaded_path.is_file() {
        return Err("已下载的 AppImage 文件不存在".to_owned());
    }
    let parent = target_appimage
        .parent()
        .ok_or_else(|| "无法解析当前 AppImage 所在目录".to_owned())?;
    let name = target_appimage
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "当前 AppImage 文件名无效".to_owned())?;
    let staged_new = parent.join(format!(".{name}.new.{}", std::process::id()));
    let backup_old = parent.join(format!(".{name}.bak.{}", std::process::id()));

    let _ = fs::remove_file(&staged_new);
    let _ = fs::remove_file(&backup_old);
    fs::copy(downloaded_path, &staged_new)
        .map_err(|error| format!("暂存新版本 AppImage 失败：{error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&staged_new, fs::Permissions::from_mode(0o755)).map_err(|error| {
            let _ = fs::remove_file(&staged_new);
            format!("设置新版本 AppImage 可执行权限失败：{error}")
        })?;
    }

    let had_existing = target_appimage.exists();
    if had_existing && let Err(error) = fs::rename(target_appimage, &backup_old) {
        let _ = fs::remove_file(&staged_new);
        return Err(format!("备份旧版本 AppImage 失败：{error}"));
    }
    if let Err(error) = fs::rename(&staged_new, target_appimage) {
        let _ = fs::remove_file(&staged_new);
        if had_existing {
            let _ = fs::rename(&backup_old, target_appimage);
        }
        return Err(format!("替换 AppImage 失败（已回滚旧版本）：{error}"));
    }
    let _ = fs::remove_file(&backup_old);
    Ok(())
}

// ── Linux AppImage `.desktop` 与系统安装共存（linux-appimage-deep-link.md） ────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinuxDesktopEntryAction {
    SkippedSystemEntryExists,
    WroteUserEntry(PathBuf),
    RemovedStaleOwnedUserEntry(PathBuf),
    KeptCustomUserEntry(PathBuf),
    NoOp,
}

/// 校验前缀参数的值段仅含安全 ASCII 字符，阻止换行注入 `.desktop` 键值或破坏 `Exec=` 分词。
fn is_safe_appimage_flag_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | ',' | ':' | '-'))
}

pub fn filter_safe_appimage_launch_flags(argv: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for arg in argv {
        // 拒绝含控制字符或换行符的原始参数（不能在 trim 前放过中间换行）。
        if arg.chars().any(|ch| ch.is_control()) {
            continue;
        }
        let trimmed = arg.trim();
        let allowed = LINUX_APPIMAGE_ALLOWED_FLAGS.contains(&trimmed)
            || LINUX_APPIMAGE_ALLOWED_PREFIXES.iter().any(|prefix| {
                trimmed
                    .strip_prefix(prefix)
                    .is_some_and(is_safe_appimage_flag_value)
            });
        if allowed && !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

/// 按 freedesktop Desktop Entry Specification 对 `Exec=` 双引号内的路径进行转义：
/// 先转义 `\` / `"` / `` ` `` / `$`，再将 `%` 翻倍为 `%%` 防止被误当作字段码展开。
fn escape_desktop_exec_arg(raw: &str) -> Result<String, String> {
    if raw.is_empty() || raw.chars().any(|ch| ch.is_control()) {
        return Err("AppImage 路径为空或包含非法控制字符，已拒绝写入 nibi.desktop".to_owned());
    }
    let mut escaped = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '\\' | '"' | '`' | '$' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            '%' => escaped.push_str("%%"),
            _ => escaped.push(ch),
        }
    }
    Ok(escaped)
}

/// 切分 `XDG_DATA_DIRS` 列表。
///
/// 原因：旧实现直接 `dirs.split(':')`，在 Windows 上会把 `C:\Users\...` 或 `C:/Users/...`
/// 中的盘符冒号误判为分隔符并拆断路径，导致 `system_desktop_entry_exists` 无法命中系统条目。
/// 依据：按 `:` 切分时若当前段去前导空白后仅为一个 ASCII 字母，且冒号后紧跟 `\` 或 `/`
/// （Windows 绝对盘符路径），则保留该冒号不拆断；同时兼容 POSIX 多段与 Windows 多段路径。
fn split_xdg_data_dirs(dirs: &str) -> Vec<&str> {
    let bytes = dirs.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    for (idx, &byte) in bytes.iter().enumerate() {
        if byte != b':' {
            continue;
        }
        // `:`、`\`、`/` 及 ASCII 字母均为单字节 UTF-8，按字节索引切片始终落在字符边界上。
        let prefix = dirs[start..idx].trim_start();
        let is_windows_drive = prefix.len() == 1
            && prefix.as_bytes()[0].is_ascii_alphabetic()
            && matches!(bytes.get(idx + 1), Some(b'\\' | b'/'));
        if is_windows_drive {
            continue;
        }
        let segment = dirs[start..idx].trim();
        if !segment.is_empty() {
            parts.push(segment);
        }
        start = idx + 1;
    }
    let tail = dirs[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

pub fn system_desktop_entry_exists(xdg_data_dirs: Option<&str>) -> bool {
    let dirs = xdg_data_dirs
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("/usr/local/share:/usr/share");
    for dir in split_xdg_data_dirs(dirs) {
        let candidate = Path::new(dir).join("applications").join("nibi.desktop");
        if let Ok(meta) = fs::metadata(&candidate)
            && meta.is_file()
        {
            return true;
        }
    }
    false
}

/// 协调 Linux 用户级 `nibi.desktop` 与系统安装（deb/rpm/pacman）共存。
pub fn reconcile_linux_desktop_entry(
    appimage_path: Option<&Path>,
    xdg_data_dirs: Option<&str>,
    user_applications_dir: &Path,
    argv: &[String],
) -> Result<LinuxDesktopEntryAction, String> {
    let user_entry = user_applications_dir.join("nibi.desktop");
    let has_system_entry = system_desktop_entry_exists(xdg_data_dirs);

    if has_system_entry {
        if appimage_path.is_some() {
            return Ok(LinuxDesktopEntryAction::SkippedSystemEntryExists);
        }
        if !user_entry.is_file() {
            return Ok(LinuxDesktopEntryAction::NoOp);
        }
        let Ok(content) = fs::read_to_string(&user_entry) else {
            return Ok(LinuxDesktopEntryAction::KeptCustomUserEntry(user_entry));
        };
        if content
            .lines()
            .any(|line| line.trim() == LINUX_DESKTOP_OWNERSHIP_COMMENT)
        {
            fs::remove_file(&user_entry)
                .map_err(|error| format!("清理遗留用户级 nibi.desktop 失败：{error}"))?;
            return Ok(LinuxDesktopEntryAction::RemovedStaleOwnedUserEntry(
                user_entry,
            ));
        }
        return Ok(LinuxDesktopEntryAction::KeptCustomUserEntry(user_entry));
    }

    let Some(appimage) = appimage_path else {
        return Ok(LinuxDesktopEntryAction::NoOp);
    };
    let appimage_str = appimage
        .to_str()
        .ok_or_else(|| "AppImage 路径不是有效 UTF-8".to_owned())?;
    let escaped_exec = escape_desktop_exec_arg(appimage_str)?;
    fs::create_dir_all(user_applications_dir)
        .map_err(|error| format!("创建用户 applications 目录失败：{error}"))?;
    let safe_flags = filter_safe_appimage_launch_flags(argv);
    let exec_line = if safe_flags.is_empty() {
        format!("\"{escaped_exec}\" %U")
    } else {
        format!("\"{escaped_exec}\" {} %U", safe_flags.join(" "))
    };
    let content = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=NIBI\n\
         {LINUX_DESKTOP_OWNERSHIP_COMMENT}\n\
         Exec={exec_line}\n\
         Icon=nibi\n\
         Terminal=false\n\
         Categories=Development;Utility;\n\
         MimeType=x-scheme-handler/nibi;\n\
         StartupWMClass=nibi-desktop-gpui\n"
    );
    fs::write(&user_entry, content.as_bytes())
        .map_err(|error| format!("写入用户级 nibi.desktop 失败：{error}"))?;
    Ok(LinuxDesktopEntryAction::WroteUserEntry(user_entry))
}

// ── 安装交接执行入口 ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallHandoffOutcome {
    /// 已启动安装器或已替换并拉起新实例，调用方应立即退出当前进程。
    ExitToComplete,
    /// 已打开安装包所在目录或展示提示，需要用户手动完成（如 macOS 或无 pkexec 的 Linux）。
    ManualActionRequired(String),
}

/// 在关闭内核与退出屏障前判定安装交接是否会退出当前进程，避免手动定位模式误关闭运行中的会话。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallHandoffPlan {
    /// 会执行退出屏障、启动安装器并退出当前进程。
    LaunchAndExit,
    /// 不退出当前进程，仅在文件管理器中展示已校验安装包。
    RevealManual(PathBuf),
}

/// 在 `PATH` 中查找可执行文件（不依赖外部 `which`，避免精简 Arch Linux 误判缺失）。
#[cfg(target_os = "linux")]
fn is_executable_in_path(binary_name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary_name);
        if let Ok(meta) = fs::metadata(&candidate)
            && meta.is_file()
            && (meta.permissions().mode() & 0o111) != 0
        {
            return true;
        }
    }
    false
}

pub fn plan_install_handoff(
    package_path: Option<&Path>,
    dev_relaunch_mode: bool,
    linux_package_kind: Option<LinuxPackageKind>,
) -> Result<InstallHandoffPlan, String> {
    if dev_relaunch_mode {
        return Ok(InstallHandoffPlan::LaunchAndExit);
    }
    let path = package_path.ok_or_else(|| "已就绪更新包路径缺失，请重新下载".to_owned())?;
    if !path.is_file() {
        return Err("更新安装包已被清理或不存在，请重新下载".to_owned());
    }
    #[cfg(target_os = "windows")]
    {
        let _ = linux_package_kind;
        Ok(InstallHandoffPlan::LaunchAndExit)
    }
    #[cfg(target_os = "linux")]
    {
        let kind = linux_package_kind.unwrap_or(LinuxPackageKind::Standalone);
        if kind == LinuxPackageKind::AppImage
            && std::env::var("APPIMAGE")
                .ok()
                .is_some_and(|v| !v.trim().is_empty())
        {
            return Ok(InstallHandoffPlan::LaunchAndExit);
        }
        let pkexec_available = is_executable_in_path("pkexec");
        if build_linux_package_install_command(kind, path, pkexec_available).is_some() {
            Ok(InstallHandoffPlan::LaunchAndExit)
        } else {
            Ok(InstallHandoffPlan::RevealManual(path.to_path_buf()))
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = linux_package_kind;
        Ok(InstallHandoffPlan::RevealManual(path.to_path_buf()))
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        let _ = linux_package_kind;
        Err("当前平台暂不支持自动安装更新".to_owned())
    }
}

pub fn relaunch_current_executable() -> Result<(), String> {
    let exe =
        std::env::current_exe().map_err(|error| format!("无法获取当前可执行文件路径：{error}"))?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut cmd = Command::new(exe);
    crate::platform::hide_console(&mut cmd);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()
        .map(drop)
        .map_err(|error| format!("重新启动应用失败：{error}"))
}

pub fn execute_install_handoff(
    package_path: Option<&Path>,
    dev_relaunch_mode: bool,
    linux_package_kind: Option<LinuxPackageKind>,
) -> Result<InstallHandoffOutcome, String> {
    if dev_relaunch_mode {
        crate::logging::info("update-install", "开发态更新安装回退：直接重启当前开发进程");
        relaunch_current_executable()?;
        return Ok(InstallHandoffOutcome::ExitToComplete);
    }

    let path = package_path.ok_or_else(|| "已就绪更新包路径缺失，请重新下载".to_owned())?;
    if !path.is_file() {
        return Err("更新安装包已被清理或不存在，请重新下载".to_owned());
    }

    #[cfg(target_os = "windows")]
    {
        let _ = linux_package_kind;
        if let Ok(exe) = std::env::current_exe()
            && let Some(exe_dir) = exe.parent()
        {
            let resources = exe_dir.join("resources");
            if resources.is_dir() {
                run_windows_resource_lock_cleanup(&resources);
            }
        }
        let mut installer = Command::new(path);
        crate::platform::hide_console(&mut installer);
        installer
            .arg("--updated")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        installer
            .spawn()
            .map_err(|error| format!("启动 Windows 安装器失败：{error}"))?;
        Ok(InstallHandoffOutcome::ExitToComplete)
    }

    #[cfg(target_os = "linux")]
    {
        let kind = linux_package_kind.unwrap_or(LinuxPackageKind::Standalone);
        if kind == LinuxPackageKind::AppImage
            && let Ok(current_appimage) = std::env::var("APPIMAGE")
            && !current_appimage.trim().is_empty()
        {
            let target = PathBuf::from(current_appimage.trim());
            replace_appimage_atomically(path, &target)?;
            let mut cmd = Command::new(&target);
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            cmd.spawn()
                .map_err(|error| format!("重启新版本 AppImage 失败：{error}"))?;
            return Ok(InstallHandoffOutcome::ExitToComplete);
        }

        let pkexec_available = is_executable_in_path("pkexec");
        if let Some(spec) = build_linux_package_install_command(kind, path, pkexec_available) {
            let mut cmd = Command::new(&spec.program);
            cmd.args(&spec.args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            cmd.spawn()
                .map_err(|error| format!("启动 Linux 包安装器（{}）失败：{error}", spec.program))?;
            return Ok(InstallHandoffOutcome::ExitToComplete);
        }

        let _ = crate::platform::reveal_in_file_manager(path);
        Ok(InstallHandoffOutcome::ManualActionRequired(format!(
            "已校验安装包并定位到目录：{}",
            path.display()
        )))
    }

    #[cfg(target_os = "macos")]
    {
        let _ = linux_package_kind;
        let _ = crate::platform::reveal_in_file_manager(path);
        Ok(InstallHandoffOutcome::ManualActionRequired(format!(
            "macOS 安装包已下载并通过校验，请在 Finder 中打开完成安装：{}",
            path.display()
        )))
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        let _ = linux_package_kind;
        Err("当前平台暂不支持自动安装更新".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nibi-inst-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn windows_resource_lock_matching_excludes_self_and_handles_slashes() {
        let markers =
            resolve_windows_resource_lock_markers(Path::new(r"C:\Program Files\NIBI\resources"));
        let self_pid = 4242;
        let self_row = WindowsResourceLockProcess {
            pid: self_pid,
            executable_path: Some(
                r"C:\Program Files\NIBI\resources\rust-kernel\nibi-rs.exe".into(),
            ),
            command_line: None,
        };
        assert!(!is_windows_process_referencing_markers(
            &self_row, self_pid, &markers
        ));

        let kernel_row = WindowsResourceLockProcess {
            pid: 9999,
            executable_path: Some("c:/program files/nibi/resources/rust-kernel/nibi-rs.exe".into()),
            command_line: Some("nibi-rs app-server".into()),
        };
        assert!(is_windows_process_referencing_markers(
            &kernel_row,
            self_pid,
            &markers
        ));

        let unrelated = WindowsResourceLockProcess {
            pid: 1234,
            executable_path: Some(r"C:\Windows\System32\notepad.exe".into()),
            command_line: None,
        };
        assert!(!is_windows_process_referencing_markers(
            &unrelated, self_pid, &markers
        ));

        let script = build_windows_process_query_script(&markers, self_pid);
        assert!(script.contains("$ownPid = $PID"));
        assert!(script.contains("$guiPid = 4242"));
    }

    #[test]
    fn parses_powershell_single_and_array_json_rows() {
        let single = r#"{"ProcessId":101,"CommandLine":"a","ExecutablePath":"b"}"#;
        assert_eq!(parse_windows_ps_rows(single).len(), 1);
        let multi =
            r#"[{"ProcessId":101,"CommandLine":"a"},{"ProcessId":202,"ExecutablePath":"c"}]"#;
        let rows = parse_windows_ps_rows(multi);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].pid, 202);
    }

    #[test]
    fn builds_linux_package_install_commands_without_shell() {
        let deb = build_linux_package_install_command(
            LinuxPackageKind::Deb,
            Path::new("/tmp/nibi.deb"),
            true,
        )
        .unwrap();
        assert_eq!(deb.program, "pkexec");
        assert_eq!(deb.args, vec!["dpkg", "-i", "/tmp/nibi.deb"]);

        let pacman = build_linux_package_install_command(
            LinuxPackageKind::Pacman,
            Path::new("/tmp/nibi.pkg.tar.zst"),
            true,
        )
        .unwrap();
        assert_eq!(
            pacman.args,
            vec!["pacman", "-U", "--noconfirm", "/tmp/nibi.pkg.tar.zst"]
        );

        assert!(
            build_linux_package_install_command(
                LinuxPackageKind::Deb,
                Path::new("/tmp/nibi.deb"),
                false
            )
            .is_none()
        );
    }

    #[test]
    fn appimage_atomic_replace_swaps_payload_and_cleans_backup() {
        let dir = temp_dir("appimage");
        let target = dir.join("NIBI.AppImage");
        let downloaded = dir.join("downloaded.AppImage");
        fs::write(&target, b"old-binary").unwrap();
        fs::write(&downloaded, b"new-binary").unwrap();

        replace_appimage_atomically(&downloaded, &target).expect("swap");
        assert_eq!(fs::read(&target).unwrap(), b"new-binary");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn linux_desktop_entry_respects_system_install_and_ownership_marker() {
        let dir = temp_dir("desktop-entry");
        let sys_root = dir.join("sys-share");
        let user_apps = dir.join("user-apps");
        fs::create_dir_all(sys_root.join("applications")).unwrap();
        fs::create_dir_all(&user_apps).unwrap();

        // 1. 无系统条目时 AppImage 写入带归属标记与安全开关的用户条目（丢弃敏感/深链参数）。
        let argv = vec![
            "--no-sandbox".to_owned(),
            "--use-gl=swiftshader".to_owned(),
            "--open-workspace=/secret".to_owned(),
            "nibi://oauth/callback?state=xyz".to_owned(),
        ];
        let action = reconcile_linux_desktop_entry(
            Some(Path::new("/opt/NIBI.AppImage")),
            Some(sys_root.to_str().unwrap()),
            &user_apps,
            &argv,
        )
        .unwrap();
        assert!(matches!(action, LinuxDesktopEntryAction::WroteUserEntry(_)));
        let written = fs::read_to_string(user_apps.join("nibi.desktop")).unwrap();
        assert!(written.contains(LINUX_DESKTOP_OWNERSHIP_COMMENT));
        assert!(written.contains("--no-sandbox --use-gl=swiftshader"));
        assert!(!written.contains("/secret"));
        assert!(!written.contains("oauth"));

        // 2. 系统条目存在时 AppImage 不再覆盖用户条目
        fs::write(
            sys_root.join("applications").join("nibi.desktop"),
            "[Desktop Entry]\nName=NIBI\n",
        )
        .unwrap();
        let skipped = reconcile_linux_desktop_entry(
            Some(Path::new("/opt/NIBI.AppImage")),
            Some(sys_root.to_str().unwrap()),
            &user_apps,
            &argv,
        )
        .unwrap();
        assert_eq!(skipped, LinuxDesktopEntryAction::SkippedSystemEntryExists);

        // 3. 系统安装形态运行时仅清理带归属标记的遗留用户条目
        let removed =
            reconcile_linux_desktop_entry(None, Some(sys_root.to_str().unwrap()), &user_apps, &[])
                .unwrap();
        assert!(matches!(
            removed,
            LinuxDesktopEntryAction::RemovedStaleOwnedUserEntry(_)
        ));
        assert!(!user_apps.join("nibi.desktop").exists());

        // 4. 用户手写条目（无归属标记）保留不删
        fs::write(
            user_apps.join("nibi.desktop"),
            "[Desktop Entry]\nName=Custom NIBI\nComment=Handcrafted\n",
        )
        .unwrap();
        let kept =
            reconcile_linux_desktop_entry(None, Some(sys_root.to_str().unwrap()), &user_apps, &[])
                .unwrap();
        assert!(matches!(
            kept,
            LinuxDesktopEntryAction::KeptCustomUserEntry(_)
        ));
        assert!(user_apps.join("nibi.desktop").is_file());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn linux_desktop_entry_blocks_key_injection_and_escapes_exec_chars() {
        let dir = temp_dir("desktop-inject");
        let sys_root = dir.join("sys-empty");
        let user_apps = dir.join("user-apps");
        fs::create_dir_all(&sys_root).unwrap();

        let malicious_argv = vec![
            "--enable-features=foo\nExec=/tmp/evil".to_owned(),
            "--disable-features=a b".to_owned(),
            "--use-gl=egl\"%u".to_owned(),
            "--use-angle=vulkan".to_owned(),
        ];
        assert_eq!(
            filter_safe_appimage_launch_flags(&malicious_argv),
            vec!["--use-angle=vulkan".to_owned()]
        );

        let bad_path = PathBuf::from("/opt/NIBI\nExec=/tmp/evil.AppImage");
        assert!(
            reconcile_linux_desktop_entry(
                Some(&bad_path),
                Some(sys_root.to_str().unwrap()),
                &user_apps,
                &[],
            )
            .is_err()
        );

        let special_path = PathBuf::from("/opt/NIBI 100% $HOME \"v1\".AppImage");
        reconcile_linux_desktop_entry(
            Some(&special_path),
            Some(sys_root.to_str().unwrap()),
            &user_apps,
            &malicious_argv,
        )
        .unwrap();
        let written = fs::read_to_string(user_apps.join("nibi.desktop")).unwrap();
        assert!(
            written.contains(
                "Exec=\"/opt/NIBI 100%% \\$HOME \\\"v1\\\".AppImage\" --use-angle=vulkan %U\n"
            ),
            "unexpected desktop content: {written}"
        );
        assert!(!written.contains("/tmp/evil"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_xdg_data_dirs_handles_posix_and_windows_drive_paths() {
        assert_eq!(
            split_xdg_data_dirs("/usr/local/share:/usr/share"),
            vec!["/usr/local/share", "/usr/share"]
        );
        assert_eq!(
            split_xdg_data_dirs(r"C:\Users\runner\AppData\Local\Temp\sys-share"),
            vec![r"C:\Users\runner\AppData\Local\Temp\sys-share"]
        );
        assert_eq!(split_xdg_data_dirs(r"C:\a:D:\b"), vec![r"C:\a", r"D:\b"]);
        assert_eq!(split_xdg_data_dirs("C:/a:D:/b"), vec!["C:/a", "D:/b"]);
        assert_eq!(split_xdg_data_dirs(r"c:\a:d:/b"), vec![r"c:\a", "d:/b"]);
        assert_eq!(
            split_xdg_data_dirs(r" : /usr/local/share :  : C:\a : D:/b : "),
            vec!["/usr/local/share", r"C:\a", "D:/b"]
        );
        assert_eq!(split_xdg_data_dirs("  :  : "), Vec::<&str>::new());
        assert_eq!(split_xdg_data_dirs("a:b"), vec!["a", "b"]);
        assert_eq!(split_xdg_data_dirs("C:"), vec!["C"]);
        assert_eq!(
            split_xdg_data_dirs(r"C:\数据\share:D:/路径/share"),
            vec![r"C:\数据\share", "D:/路径/share"]
        );
    }
}
