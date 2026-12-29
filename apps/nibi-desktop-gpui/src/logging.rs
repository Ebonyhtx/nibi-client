//! 壳日志、日志脱敏、panic 钩子与日志导出（W0-07）。
//!
//! 口径对齐 Electron `packages/desktop/src/main/logger.ts` / `logRetention.ts` /
//! `exportLogs.ts` 的基础部分：
//! - 日志目录 `<config_dir>/logs`，按本地日期写 `YYYY-MM-DD.log`；
//! - 行格式 `[YYYY-MM-DD HH:MM:SS] [LEVEL] [pid:<pid>] [<source>] <message>`；
//! - 保留 14 天（只清理日期命名的 `.log` 文件）；
//! - 写入与导出都做敏感信息脱敏（PEM 私钥、token/password/secret/cookie/auth/key 等，
//!   保留 `max_tokens` / `budget_tokens` 等计数键）；
//! - panic 钩子写入日志与 `<config_dir>/crash/panic.log`；
//! - 导出到 `<data_base>/.nibi/export-log/nibi-logs-<时间>/`，复制前脱敏。

use std::collections::{HashSet, VecDeque};
use std::fs::OpenOptions;
#[cfg(test)]
use std::io::Read as _;
use std::io::Write as _;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::paths::ShellPaths;

pub const LOG_RETENTION_DAYS: i64 = 14;
pub const LOG_EXPORT_LOOKBACK_DAYS: u64 = 3;
const MAX_LOG_LINE_CHARS: usize = 4000;
const MAX_EXPORT_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub const REDACTED: &str = "***REDACTED***";
pub const FEEDBACK_REDACTED: &str = "[REDACTED]";
pub const USER_PATH_PLACEHOLDER: &str = "[USER_PATH]";
pub const EMAIL_PLACEHOLDER: &str = "[EMAIL]";
pub const CLI_MEMORY_DIAGNOSTIC_DIR: &str = "memory-diagnostics";
pub const CLI_MEMORY_MAX_FILE_BYTES: u64 = 64 * 1024;
pub const CLI_MEMORY_MAX_FILES: usize = 16;
pub const CRASH_ARCHIVE_MAX_FILES: usize = 5;
pub const CRASH_ARCHIVE_MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024;
pub const CRASH_DUMP_STABLE_AFTER_MS: i64 = 1_000;
const DEFAULT_LOG_EXPORT_LOOKBACK_DAYS: i64 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    fn label(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DateTimeParts {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
}

impl DateTimeParts {
    fn date_file_name(self) -> String {
        format!("{:04}-{:02}-{:02}.log", self.year, self.month, self.day)
    }

    fn timestamp(self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    fn compact_stamp(self) -> String {
        format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

pub struct Logger {
    config_dir: PathBuf,
    log_dir: PathBuf,
    write_lock: Mutex<()>,
}

impl Logger {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            config_dir: config_dir.to_path_buf(),
            log_dir: config_dir.join("logs"),
            write_lock: Mutex::new(()),
        }
    }

    pub fn log_dir(&self) -> &Path {
        &self.log_dir
    }

    #[allow(dead_code, reason = "日志 API：按级别写入供后续模块使用")]
    pub fn debug(&self, source: &str, message: &str) {
        if cfg!(debug_assertions) {
            self.write(LogLevel::Debug, source, message);
        }
    }

    pub fn info(&self, source: &str, message: &str) {
        self.write(LogLevel::Info, source, message);
    }

    #[allow(dead_code, reason = "日志 API：按级别写入供后续模块使用")]
    pub fn warn(&self, source: &str, message: &str) {
        self.write(LogLevel::Warn, source, message);
    }

    #[allow(dead_code, reason = "日志 API：按级别写入供后续模块使用")]
    pub fn error(&self, source: &str, message: &str) {
        self.write(LogLevel::Error, source, message);
    }

    pub fn write(&self, level: LogLevel, source: &str, message: &str) {
        if level == LogLevel::Debug && !cfg!(debug_assertions) {
            return;
        }
        if let Err(error) = self.try_write(level, source, message) {
            eprintln!(
                "[{}] [{}] [pid:{}] [{}] {}",
                local_now().timestamp(),
                level.label(),
                std::process::id(),
                source,
                redact_log_text(message)
            );
            let _ = error;
        }
    }

    fn try_write(&self, level: LogLevel, source: &str, message: &str) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.log_dir)?;
        let now = local_now();
        let path = self.log_dir.join(now.date_file_name());
        let redacted = redact_log_text(message);
        let redacted = truncate_chars(&redacted, MAX_LOG_LINE_CHARS);
        let line = format!(
            "[{}] [{}] [pid:{}] [{}] {}\n",
            now.timestamp(),
            level.label(),
            std::process::id(),
            source,
            redacted
        );
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        file.write_all(line.as_bytes())
    }

    /// 内核 stderr 落盘（逐行；空行忽略）。
    #[allow(dead_code, reason = "经全局 kernel_stderr_line 调用，测试直接使用")]
    pub fn kernel_stderr(&self, line: &str) {
        let line = line.trim_end();
        if line.is_empty() {
            return;
        }
        self.write(LogLevel::Info, "kernel-stderr", line);
    }

    /// panic / 崩溃钩子：写日常日志，并追加到 `<config_dir>/crash/panic.log`。
    pub fn record_crash(&self, message: &str) {
        self.write(LogLevel::Error, "crash", message);
        let crash_dir = self.config_dir.join("crash");
        if std::fs::create_dir_all(&crash_dir).is_err() {
            return;
        }
        let now = local_now();
        let path = crash_dir.join("panic.log");
        let redacted = redact_log_text(message);
        let line = format!(
            "[{}] [pid:{}] {}\n",
            now.timestamp(),
            std::process::id(),
            truncate_chars(&redacted, MAX_LOG_LINE_CHARS)
        );
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = file.write_all(line.as_bytes());
        }
        drop(_guard);
        write_panic_dump_if_supported(&self.config_dir);
    }

    /// 清理超过保留期的按日期命名日志；其他文件不动。
    pub fn cleanup_old_logs(&self, retention_days: i64) {
        let today = local_now();
        self.cleanup_old_logs_before(today, retention_days);
    }

    fn cleanup_old_logs_before(&self, today: DateTimeParts, retention_days: i64) {
        let Ok(entries) = std::fs::read_dir(&self.log_dir) else {
            return;
        };
        let cutoff_days =
            days_from_civil(today.year, today.month, today.day) - (retention_days.max(1) - 1);
        let (cut_year, cut_month, cut_day) = civil_from_days(cutoff_days);
        let cutoff_key = format!("{cut_year:04}-{cut_month:02}-{cut_day:02}");
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if parse_log_date_name(name).is_none() {
                continue;
            }
            let key = &name[..10];
            if key < cutoff_key.as_str() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// 手动导出脱敏日志到 `<data_base>/.nibi/export-log/nibi-logs-<时间>/`（zip，失败回退目录）。
    pub fn export_logs(&self) -> Result<PathBuf, String> {
        let paths = ShellPaths::resolve();
        let cli_root = paths
            .as_ref()
            .map(|paths| paths.cli_root())
            .unwrap_or_else(|| self.config_dir.join("cli"));
        let storage_root = paths
            .as_ref()
            .map(|paths| paths.storage_root().to_path_buf())
            .unwrap_or_else(|| {
                self.config_dir
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.config_dir.clone())
            });
        let data_root = self
            .config_dir
            .parent()
            .ok_or_else(|| "无法推导数据根目录".to_owned())?;
        let output_root = data_root.join("export-log");
        export_manual_logs(
            &self.config_dir,
            &cli_root,
            &storage_root,
            &output_root,
            unix_ms_now(),
        )
    }
}

struct ManualExportFile {
    archive_path: String,
    source: PathBuf,
}

fn unix_ms_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn is_memory_diagnostic_file_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("memory-") else {
        return false;
    };
    let Some(rest) = rest.strip_suffix(".jsonl") else {
        return false;
    };
    let Some((digits, uuid)) = rest.split_once('-') else {
        return false;
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let bytes = uuid.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    bytes.iter().enumerate().all(|(index, byte)| {
        if matches!(index, 8 | 13 | 18 | 23) {
            *byte == b'-'
        } else {
            byte.is_ascii_hexdigit()
        }
    })
}

fn is_excluded_export_path(archive_path: &str) -> bool {
    let normalized = archive_path.replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    let segments: Vec<&str> = lower.split('/').collect();
    let basename = segments.last().copied().unwrap_or("");
    if matches!(basename, "credentials.json" | ".credentials.json") {
        return true;
    }
    if segments.contains(&"debug") {
        return true;
    }
    if let Some(first) = segments.first()
        && (matches!(
            *first,
            "agent-config"
                | "certs"
                | "repo-snapshots"
                | "repo-wiki"
                | "sessions"
                | "session-bindings"
                | "checkpoints"
                | "acp-auth"
                | "acp-config"
                | "acp-stream-diagnostics"
                | "acp-traffic-proxy"
                | "dev"
                | "docshot-assets"
        ) || first.starts_with("docshot-backup-"))
    {
        return true;
    }
    if lower == "library/caches"
        || lower.ends_with("/library/caches")
        || lower.contains("/library/caches/")
    {
        return true;
    }
    // 生成资产/依赖安装：`.nibi/cli/{node_modules,.tmp,tmp,skills,plugins}` 不进入日志包。
    if let Some(rest) = lower.strip_prefix(".nibi/cli/") {
        let first = rest.split('/').next().unwrap_or("");
        if matches!(
            first,
            "node_modules" | ".tmp" | "tmp" | "skills" | "plugins"
        ) {
            return true;
        }
    }
    false
}

fn should_apply_log_export_retention(archive_path: &str) -> bool {
    let normalized = archive_path.replace('\\', "/");
    normalized.starts_with("logs/") || normalized.starts_with(".nibi/cli/log/")
}

fn file_mtime_ms(metadata: &std::fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn walk_export_directory(
    directory: &Path,
    archive_prefix: &str,
    visited_dirs: &mut HashSet<PathBuf>,
    cutoff_ms: i64,
    files: &mut Vec<ManualExportFile>,
) {
    let canonical = std::fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
    if !visited_dirs.insert(canonical) {
        return;
    }
    let Ok(read) = std::fs::read_dir(directory) else {
        return;
    };
    let mut entries: Vec<_> = read.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let archive_path = if archive_prefix.is_empty() {
            name
        } else {
            format!("{archive_prefix}/{name}")
        };
        if is_excluded_export_path(&archive_path) {
            continue;
        }
        let path = entry.path();
        // 按目标类型处理符号链接（与旧导出一致），目录通过 canonical visited 去重防环。
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            walk_export_directory(&path, &archive_path, visited_dirs, cutoff_ms, files);
            continue;
        }
        if !metadata.is_file() {
            continue;
        }
        if should_apply_log_export_retention(&archive_path) && file_mtime_ms(&metadata) < cutoff_ms
        {
            continue;
        }
        files.push(ManualExportFile {
            archive_path,
            source: path,
        });
    }
}

fn collect_shallow_named_files(
    directory: &Path,
    archive_prefix: &str,
    predicate: impl Fn(&str) -> bool,
    files: &mut Vec<ManualExportFile>,
) {
    let Ok(read) = std::fs::read_dir(directory) else {
        return;
    };
    let mut entries: Vec<_> = read.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !predicate(&name) {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let archive_path = format!("{archive_prefix}/{name}");
        if is_excluded_export_path(&archive_path) {
            continue;
        }
        files.push(ManualExportFile {
            archive_path,
            source: path,
        });
    }
}

fn collect_manual_export_files(
    config_dir: &Path,
    cli_root: &Path,
    storage_root: &Path,
    now_ms: i64,
) -> Vec<ManualExportFile> {
    let cutoff_ms = now_ms - DEFAULT_LOG_EXPORT_LOOKBACK_DAYS * 24 * 60 * 60 * 1000;
    let mut files = Vec::new();
    let mut visited_dirs = HashSet::new();
    walk_export_directory(config_dir, "", &mut visited_dirs, cutoff_ms, &mut files);
    walk_export_directory(
        &cli_root.join("log"),
        ".nibi/cli/log",
        &mut visited_dirs,
        cutoff_ms,
        &mut files,
    );
    collect_shallow_named_files(
        &cli_root.join(CLI_MEMORY_DIAGNOSTIC_DIR),
        &format!(".nibi/cli/{CLI_MEMORY_DIAGNOSTIC_DIR}"),
        is_memory_diagnostic_file_name,
        &mut files,
    );
    let config_path = cli_root.join("config.json");
    if let Ok(metadata) = std::fs::metadata(&config_path)
        && metadata.is_file()
        && !is_excluded_export_path(".nibi/cli/config.json")
    {
        files.push(ManualExportFile {
            archive_path: ".nibi/cli/config.json".to_owned(),
            source: config_path,
        });
    }
    walk_export_directory(
        &cli_root.join("rollout"),
        ".nibi/cli/rollout",
        &mut visited_dirs,
        cutoff_ms,
        &mut files,
    );
    collect_shallow_named_files(
        &storage_root.join("computer-use").join("run"),
        ".nibi/computer-use/run",
        |name| name.ends_with(".exit.log"),
        &mut files,
    );
    files.sort_by(|left, right| left.archive_path.cmp(&right.archive_path));
    files
}

fn decode_text_with_encoding(bytes: &[u8]) -> Option<(String, &'static str, &'static [u8])> {
    if bytes.len() >= 3 && bytes[0] == 0xef && bytes[1] == 0xbb && bytes[2] == 0xbf {
        let text = String::from_utf8(bytes[3..].to_vec()).ok()?;
        return Some((text, "utf-8", &[0xef, 0xbb, 0xbf]));
    }
    if bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] == 0xfe {
        return Some((decode_utf16(&bytes[2..], true)?, "utf-16le", &[0xff, 0xfe]));
    }
    if bytes.len() >= 2 && bytes[0] == 0xfe && bytes[1] == 0xff {
        return Some((decode_utf16(&bytes[2..], false)?, "utf-16be", &[0xfe, 0xff]));
    }
    if !bytes.contains(&0)
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        return Some((text.to_owned(), "utf-8", &[]));
    }
    let sample = &bytes[..bytes.len().min(64 * 1024)];
    if sample.len() >= 4 {
        let mut even_null = 0usize;
        let mut odd_null = 0usize;
        for (index, byte) in sample.iter().enumerate() {
            if *byte == 0 {
                if index % 2 == 0 {
                    even_null += 1;
                } else {
                    odd_null += 1;
                }
            }
        }
        let even_ratio = even_null as f64 / (sample.len() as f64 / 2.0).max(1.0);
        let odd_ratio = odd_null as f64 / (sample.len() as f64 / 2.0).max(1.0);
        if odd_ratio >= 0.3 && even_ratio <= 0.1 {
            return Some((decode_utf16(bytes, true)?, "utf-16le", &[]));
        }
        if even_ratio >= 0.3 && odd_ratio <= 0.1 {
            return Some((decode_utf16(bytes, false)?, "utf-16be", &[]));
        }
    }
    None
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Option<String> {
    let chunks: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            if little_endian {
                u16::from_le_bytes([pair[0], pair[1]])
            } else {
                u16::from_be_bytes([pair[0], pair[1]])
            }
        })
        .collect();
    String::from_utf16(&chunks).ok()
}

fn encode_text_with_encoding(text: &str, encoding: &str, bom: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(text.len() + bom.len());
    output.extend_from_slice(bom);
    match encoding {
        "utf-16le" => {
            for unit in text.encode_utf16() {
                output.extend_from_slice(&unit.to_le_bytes());
            }
        }
        "utf-16be" => {
            for unit in text.encode_utf16() {
                output.extend_from_slice(&unit.to_be_bytes());
            }
        }
        _ => output.extend_from_slice(text.as_bytes()),
    }
    output
}

fn manual_export_file_bytes(source: &Path) -> Option<Vec<u8>> {
    let metadata = std::fs::metadata(source).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_EXPORT_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(source).ok()?;
    match decode_text_with_encoding(&bytes) {
        Some((text, encoding, bom)) => {
            let sanitized = redact_log_text(&text);
            Some(encode_text_with_encoding(&sanitized, encoding, bom))
        }
        // 无法识别为文本的内容按二进制原样保留（旧导出口径）；不尝试猜测脱敏。
        None => Some(bytes),
    }
}

pub(crate) fn write_zip_entries(
    output_path: &Path,
    entries: &[(String, Vec<u8>)],
) -> Result<(), String> {
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("无法创建归档目录：{error}"))?;
    }
    let file = std::fs::File::create(output_path)
        .map_err(|error| format!("无法创建 zip 文件：{error}"))?;
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o600);
    for (name, bytes) in entries {
        writer
            .start_file(name.as_str(), options)
            .map_err(|error| format!("写入 zip 条目失败：{error}"))?;
        writer
            .write_all(bytes)
            .map_err(|error| format!("写入 zip 数据失败：{error}"))?;
    }
    writer
        .finish()
        .map_err(|error| format!("完成 zip 写入失败：{error}"))?;
    Ok(())
}

fn write_export_directory(entries: &[(String, Vec<u8>)], directory: &Path) -> Result<(), String> {
    std::fs::create_dir_all(directory).map_err(|error| format!("无法创建日志导出目录：{error}"))?;
    for (name, bytes) in entries {
        let target = directory.join(name);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("无法创建导出子目录：{error}"))?;
        }
        std::fs::write(&target, bytes).map_err(|error| format!("写入导出文件失败：{error}"))?;
    }
    Ok(())
}

fn manual_export_about(now_ms: i64, copied: usize, skipped: usize) -> String {
    let now = local_now();
    let platform = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    format!(
        "NIBI Desktop (GPUI) log export\nVersion: {}\nCommit: {}\nBuild Time: {}\nEnvironment: {}\nRuntime: GPUI native\nExported At: {}\nOS Type: {platform}\nOS Platform: {platform}\nOS Arch: {arch}\nFiles: {copied}\nSkipped Unreadable: {skipped}\nTimestamp ms: {now_ms}\n",
        crate::about::product_version(),
        option_env!("NIBI_BUILD_COMMIT").unwrap_or("unknown"),
        option_env!("NIBI_BUILD_TIME").unwrap_or("unknown"),
        option_env!("NIBI_ENV").unwrap_or("unknown"),
        now.timestamp(),
    )
}

pub(crate) fn export_manual_logs(
    config_dir: &Path,
    cli_root: &Path,
    storage_root: &Path,
    output_root: &Path,
    now_ms: i64,
) -> Result<PathBuf, String> {
    let files = collect_manual_export_files(config_dir, cli_root, storage_root, now_ms);
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut skipped = 0usize;
    for file in &files {
        match manual_export_file_bytes(&file.source) {
            Some(bytes) => entries.push((file.archive_path.clone(), bytes)),
            None => skipped += 1,
        }
    }
    let copied = entries.len();
    entries.push((
        "about.txt".to_owned(),
        manual_export_about(now_ms, copied, skipped).into_bytes(),
    ));
    let now = local_now();
    let base_name = format!("nibi-logs-{}", now.compact_stamp());
    std::fs::create_dir_all(output_root)
        .map_err(|error| format!("无法创建日志导出根目录：{error}"))?;
    let mut container = output_root.join(&base_name);
    if container.exists() {
        container = output_root.join(format!("{base_name}-{}", std::process::id()));
    }
    std::fs::create_dir_all(&container)
        .map_err(|error| format!("无法创建日志导出目录：{error}"))?;
    let zip_path = container.join(format!("{base_name}.zip"));
    match write_zip_entries(&zip_path, &entries) {
        Ok(()) => Ok(zip_path),
        Err(zip_error) => {
            let _ = std::fs::remove_file(&zip_path);
            let directory_path = container.join(&base_name);
            match write_export_directory(&entries, &directory_path) {
                Ok(()) => Ok(directory_path),
                Err(directory_error) => Err(format!(
                    "zip 导出失败：{zip_error}；目录导出失败：{directory_error}"
                )),
            }
        }
    }
}

fn parse_log_date_name(name: &str) -> Option<(i32, u32, u32)> {
    let bytes = name.as_bytes();
    if bytes.len() != 14
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !name.ends_with(".log")
        || !bytes[..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let year: i32 = name[0..4].parse().ok()?;
    let month: u32 = name[5..7].parse().ok()?;
    let day: u32 = name[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // 日期必须真实存在（2026-02-30 之类不算日志文件，不能被清理/导出）。
    if civil_from_days(days_from_civil(year, month, day)) != (year, month, day) {
        return None;
    }
    Some((year, month, day))
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut truncated: String = text.chars().take(max_chars).collect();
    truncated.push('…');
    truncated
}

fn utc_now() -> DateTimeParts {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let total_seconds = duration.as_secs() as i64;
    let days = total_seconds.div_euclid(86_400);
    let seconds_in_day = total_seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    DateTimeParts {
        year,
        month,
        day,
        hour: (seconds_in_day / 3600) as u32,
        minute: ((seconds_in_day % 3600) / 60) as u32,
        second: (seconds_in_day % 60) as u32,
    }
}

#[cfg(windows)]
fn local_now() -> DateTimeParts {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;

    // SAFETY: GetLocalTime 只向调用方提供的 SYSTEMTIME 写入。
    let mut system_time: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe {
        GetLocalTime(&mut system_time);
    }
    if system_time.wYear == 0 {
        return utc_now();
    }
    DateTimeParts {
        year: i32::from(system_time.wYear),
        month: u32::from(system_time.wMonth),
        day: u32::from(system_time.wDay),
        hour: u32::from(system_time.wHour),
        minute: u32::from(system_time.wMinute),
        second: u32::from(system_time.wSecond),
    }
}

#[cfg(unix)]
fn local_now() -> DateTimeParts {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as libc::time_t;
    // SAFETY: localtime_r 写入调用方提供的 tm 结构，不共享静态缓冲。
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let result = unsafe { libc::localtime_r(&seconds, &mut tm) };
    if result.is_null() {
        return utc_now();
    }
    DateTimeParts {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1).clamp(1, 12) as u32,
        day: tm.tm_mday.clamp(1, 31) as u32,
        hour: tm.tm_hour.clamp(0, 23) as u32,
        minute: tm.tm_min.clamp(0, 59) as u32,
        second: tm.tm_sec.clamp(0, 60) as u32,
    }
}

#[cfg(not(any(windows, unix)))]
fn local_now() -> DateTimeParts {
    utc_now()
}

/// 公历日期 → 1970-01-01 起的天数（Howard Hinnant 算法）。
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let yoe = year.rem_euclid(400);
    let month = i64::from(month);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(m <= 2);
    (year as i32, m as u32, d as u32)
}

fn is_sensitive_key_name(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase().replace('-', "_");
    if lower.is_empty() {
        return false;
    }
    let allowed = matches!(
        lower.as_str(),
        "public_key"
            | "keyword"
            | "keywords"
            | "tokenizer"
            | "build_snapshot"
            | "author"
            | "authors"
            | "authority"
            | "authorized"
    );
    if allowed {
        return false;
    }
    if is_token_count_key(&lower) {
        return false;
    }
    [
        "password",
        "passwd",
        "pwd",
        "secret",
        "token",
        "credential",
        "api_key",
        "access_key",
        "private_key",
        "auth",
        "cookie",
        "dsn",
        "database_url",
        "db_url",
        "connection_string",
        "conn_str",
        "conn_string",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn is_token_count_key(lower: &str) -> bool {
    // 保留原始拼写检查（大小写/连字符/下划线），口径对齐 shared/tokenCountKey.ts。
    let normalized: String = lower
        .chars()
        .filter(|ch| *ch != '_' && *ch != '-')
        .collect();
    if is_token_count_key_segment(&normalized) {
        return true;
    }
    // 配置项可能带命名空间前缀（如 `thinking.budget_tokens`）：只放行末段
    // 明确属于计数白名单的键，`foo.access_tokens` 等凭据键仍然脱敏。
    if let Some((_, tail)) = lower.rsplit_once('.') {
        let tail: String = tail.chars().filter(|ch| *ch != '_' && *ch != '-').collect();
        return is_token_count_key_segment(&tail);
    }
    false
}

fn is_token_count_key_segment(normalized: &str) -> bool {
    if matches!(normalized, "tokencount" | "tokenizer") {
        return true;
    }
    let prefixes = [
        "prompt",
        "completion",
        "total",
        "input",
        "output",
        "reasoning",
        "max",
        "budget",
        "audio",
        "candidates",
        "thoughts",
        "acceptedprediction",
        "rejectedprediction",
        "tooluseprompt",
        "maxoutput",
        "maxcompletion",
        "promptcachehit",
        "promptcachemiss",
        "cached",
        "uncached",
        "cachedread",
        "cachedwrite",
        "cachedcontent",
        "uncachedread",
        "uncachedwrite",
        "uncachedcontent",
        "cachedinput",
        "uncachedinput",
        "cachedreadinput",
        "cachedwriteinput",
        "cacheread",
        "cachewrite",
        "cachecreation",
        "cachereadinput",
        "cachewriteinput",
        "cachecreationinput",
    ];
    prefixes.iter().any(|prefix| {
        normalized == format!("{prefix}tokens")
            || normalized == format!("{prefix}tokencount")
            || normalized == format!("{prefix}tokensdetails")
            || normalized == format!("total{prefix}tokens")
            || normalized == format!("total{prefix}tokencount")
    }) || is_cli_token_count_key(normalized)
}

fn is_cli_token_count_key(normalized: &str) -> bool {
    const NAMES: [&str; 51] = [
        "autocompactthresholdtokens",
        "basetokencount",
        "baselinemaxoutputtokens",
        "buffertokens",
        "cachetokens",
        "computedtotaltokens",
        "contextusagetokencount",
        "contextusagetokens",
        "effectivebudgettokens",
        "estimatedtokencount",
        "freetokens",
        "incrementaltokencount",
        "inheritedtokens",
        "inputbudgettokens",
        "inputtokendetails",
        "maxfiletokens",
        "maxtotaltokens",
        "modelmaxoutputtokens",
        "modeltokens",
        "nocachetokens",
        "outputreservetokens",
        "outputtokendetails",
        "peakdaytokens",
        "percenttokens",
        "policycontextwindowtokens",
        "postcompacttokencount",
        "postmicrocompacttokencount",
        "precompacttokencount",
        "premicrocompacttokencount",
        "providerbasetokencount",
        "providercachereadtokens",
        "providercachewritetokens",
        "providercontexttokens",
        "providercontextusagetokencount",
        "providerincrementaltokencount",
        "providerinputtokens",
        "provideroutputtokens",
        "providertotaltokens",
        "requestedbudgettokens",
        "spenttokens",
        "summaryreservetokens",
        "texttokens",
        "thresholdtokens",
        "truepostcompacttokencount",
        "usagecachereadtokens",
        "usagecachewritetokens",
        "usageinputtokens",
        "usageoutputtokens",
        "usagereasoningtokens",
        "usagetotaltokens",
        "usedtokens",
    ];
    NAMES.contains(&normalized)
}

/// 日志/诊断文本脱敏：PEM 私钥、敏感键值（JSON/赋值/Header/查询参数）、Bearer 与连接串凭据。
pub fn redact_log_text(input: &str) -> String {
    let without_keys = redact_pem_blocks(input);
    let lines: Vec<String> = without_keys.lines().map(redact_line).collect();
    let joined = lines.join("\n");
    if without_keys.ends_with('\n') && !joined.ends_with('\n') {
        format!("{joined}\n")
    } else {
        joined
    }
}

fn redact_pem_blocks(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut in_key = false;
    let mut first = true;
    for line in input.split_inclusive('\n') {
        let upper = line.to_ascii_uppercase();
        if !in_key && upper.contains("-----BEGIN ") && upper.contains("PRIVATE KEY-----") {
            in_key = true;
            if !first && !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str(REDACTED);
            if line.ends_with('\n') {
                output.push('\n');
            }
            first = false;
            if upper.contains("-----END ") && upper.contains("PRIVATE KEY-----") {
                in_key = false;
            }
            continue;
        }
        if in_key {
            if upper.contains("-----END ") && upper.contains("PRIVATE KEY-----") {
                in_key = false;
            }
            if line.ends_with('\n') && output.ends_with(REDACTED) {
                output.push('\n');
            }
            continue;
        }
        output.push_str(line);
        first = false;
    }
    output
}

fn redact_line(line: &str) -> String {
    let mut text = redact_connection_credentials(line);
    text = redact_assignments(&text);
    redact_bearer_tokens(&text)
}

fn redact_connection_credentials(line: &str) -> String {
    let mut output = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if let Some(scheme_end) = find_scheme_separator(bytes, index) {
            let authority_start = scheme_end + 3;
            let authority_end = bytes[authority_start..]
                .iter()
                .position(|byte| {
                    matches!(
                        byte,
                        b'/' | b' ' | b'\t' | b'\n' | b'\r' | b'"' | b'\'' | b')' | b']'
                    )
                })
                .map(|relative| authority_start + relative)
                .unwrap_or(bytes.len());
            let authority = &line[authority_start..authority_end];
            if let Some((userinfo, host)) = authority.rsplit_once('@')
                && (userinfo.contains(':') || !userinfo.is_empty())
            {
                output.push_str(&line[index..authority_start]);
                if let Some((user, _)) = userinfo.split_once(':') {
                    output.push_str(user);
                    output.push(':');
                }
                output.push_str(REDACTED);
                output.push('@');
                output.push_str(host);
                index = authority_end;
                continue;
            }
        }
        let ch = line[index..].chars().next().expect("char boundary");
        output.push(ch);
        index += ch.len_utf8();
    }
    output
}

fn find_scheme_separator(bytes: &[u8], from: usize) -> Option<usize> {
    let mut index = from;
    while index + 3 <= bytes.len() {
        if &bytes[index..index + 3] == b"://" {
            // 只把前面是 scheme 字符（字母开头）的 `://` 当连接串。
            let mut start = index;
            while start > from
                && (bytes[start - 1].is_ascii_alphanumeric()
                    || matches!(bytes[start - 1], b'+' | b'-' | b'.'))
            {
                start -= 1;
            }
            if start < index && bytes[start].is_ascii_alphabetic() {
                return Some(index);
            }
        }
        index += 1;
    }
    None
}

fn redact_bearer_tokens(line: &str) -> String {
    let mut output = String::with_capacity(line.len());
    let lowercase = line.to_ascii_lowercase();
    let mut index = 0;
    while index < line.len() {
        if lowercase[index..].starts_with("bearer ") {
            let token_start = index + "bearer ".len();
            let token_end = line[token_start..]
                .find(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | ';' | ')'))
                .map(|relative| token_start + relative)
                .unwrap_or(line.len());
            if token_end > token_start && &line[token_start..token_end] != REDACTED {
                output.push_str(&line[index..token_start]);
                output.push_str(REDACTED);
                index = token_end;
                continue;
            }
        }
        let ch = line[index..].chars().next().expect("char boundary");
        output.push(ch);
        index += ch.len_utf8();
    }
    output
}

fn redact_assignments(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut output = String::with_capacity(line.len());
    let mut index = 0;
    while index < bytes.len() {
        // 读取候选 key（可选引号包裹）。
        let (key_start, key_end, after_quote) = if matches!(bytes[index], b'"' | b'\'') {
            let quote = bytes[index];
            let content_start = index + 1;
            let Some(end_relative) = bytes[content_start..]
                .iter()
                .position(|byte| *byte == quote)
            else {
                let ch = line[index..].chars().next().expect("char boundary");
                output.push(ch);
                index += ch.len_utf8();
                continue;
            };
            let content_end = content_start + end_relative;
            (content_start, content_end, Some(content_end + 1))
        } else if is_key_char(bytes[index], true) {
            let mut end = index + 1;
            while end < bytes.len() && is_key_char(bytes[end], false) {
                end += 1;
            }
            (index, end, Some(end))
        } else {
            let ch = line[index..].chars().next().expect("char boundary");
            output.push(ch);
            index += ch.len_utf8();
            continue;
        };
        let key = &line[key_start..key_end];
        if key.is_empty()
            || !key
                .bytes()
                .next()
                .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        {
            output.push_str(&line[index..after_quote.unwrap_or(key_end)]);
            index = after_quote.unwrap_or(key_end);
            continue;
        }
        let mut separator = after_quote.unwrap_or(key_end);
        while separator < bytes.len() && matches!(bytes[separator], b' ' | b'\t') {
            separator += 1;
        }
        let Some(separator_byte) = bytes.get(separator).copied() else {
            output.push_str(&line[index..]);
            break;
        };
        if separator_byte != b':' && separator_byte != b'=' {
            output.push_str(&line[index..after_quote.unwrap_or(key_end)]);
            index = after_quote.unwrap_or(key_end);
            continue;
        }
        // URL query 里的 `?token=...&x=y` 或 `Cookie: a=b; c=d` 都只处理紧邻的 value。
        let mut value_start = separator + 1;
        while value_start < bytes.len() && matches!(bytes[value_start], b' ' | b'\t') {
            value_start += 1;
        }
        if value_start >= bytes.len() {
            output.push_str(&line[index..]);
            break;
        }
        if !is_sensitive_key_name(key) {
            output.push_str(&line[index..=separator]);
            index = separator + 1;
            continue;
        }
        // 旧 `sanitizeSensitiveLogContent` 的赋值规则在行首 `key=value` 会把
        // 行内剩余内容都视为值：`token=***REDACTED*** trailing` 不能把 trailing 留下。
        // 若后面还有新的 `=` 赋值，则继续逐个字段脱敏以保留 max_tokens 等计数键。
        let at_line_start = line[..index]
            .chars()
            .all(|character| matches!(character, ' ' | '\t'));
        if at_line_start && !line[value_start..].contains('=') {
            output.push_str(&line[index..value_start]);
            output.push_str(REDACTED);
            return output;
        }
        let quote = bytes[value_start];
        output.push_str(&line[index..value_start]);
        if matches!(quote, b'"' | b'\'') {
            let mut value_end = value_start + 1;
            let mut escaped = false;
            while value_end < bytes.len() {
                let byte = bytes[value_end];
                if escaped {
                    escaped = false;
                } else if byte == b'\\' {
                    escaped = true;
                } else if byte == quote {
                    break;
                }
                value_end += 1;
            }
            let inner = &line[value_start + 1..value_end.min(line.len())];
            if inner.starts_with("Bearer ") || inner.starts_with("bearer ") {
                output.push(quote as char);
                output.push_str(&inner[..7]);
                output.push_str(REDACTED);
                output.push(quote as char);
            } else {
                output.push(quote as char);
                output.push_str(REDACTED);
                output.push(quote as char);
            }
            index = (value_end + 1).min(line.len());
        } else if quote == b'B' || quote == b'b' {
            let rest = &line[value_start..];
            if rest.len() >= 7 && rest[..7].eq_ignore_ascii_case("bearer ") {
                output.push_str(&rest[..7]);
                output.push_str(REDACTED);
                let token_end = rest[7..]
                    .find(|ch: char| {
                        ch.is_whitespace() || matches!(ch, ',' | ';' | '&' | ')' | ']' | '}')
                    })
                    .map(|relative| value_start + 7 + relative)
                    .unwrap_or(line.len());
                index = token_end;
            } else {
                let value_end = assignment_value_end(bytes, value_start);
                output.push_str(REDACTED);
                index = value_end;
            }
        } else {
            let value_end = assignment_value_end(bytes, value_start);
            output.push_str(REDACTED);
            index = value_end;
        }
    }
    output
}

fn assignment_value_end(bytes: &[u8], start: usize) -> usize {
    let mut end = start;
    while end < bytes.len()
        && !matches!(
            bytes[end],
            b' ' | b'\t' | b',' | b';' | b'&' | b')' | b']' | b'}' | b'"' | b'\''
        )
    {
        end += 1;
    }
    end.max(start + 1)
}

fn is_key_char(byte: u8, first: bool) -> bool {
    if first {
        byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.'
    } else {
        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-')
    }
}

/// 反馈上传包里的诊断日志脱敏：在日志脱敏基础上隐藏用户目录（`[USER_PATH]`）。
pub fn redact_diagnostic_log_text(input: &str) -> String {
    redact_user_paths(&redact_log_text(input))
}

/// 反馈正文脱敏（`redactFeedbackText(text)` 的 GPUI 版，非 diagnostic）。
pub fn redact_feedback_text(input: &str) -> String {
    redact_feedback_text_with(input, false)
}

/// 反馈模型轨迹/诊断文本脱敏（`redactFeedbackText(text, { diagnostic: true })`）。
pub fn redact_feedback_diagnostic_text(input: &str) -> String {
    redact_feedback_text_with(input, true)
}

fn redact_user_paths(input: &str) -> String {
    let bytes = input.as_bytes();
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let mut output = String::with_capacity(input.len());
    let mut index = 0usize;
    while index < bytes.len() {
        let rest = &lower_bytes[index..];
        let path_start = rest.starts_with(b"/users/")
            || rest.starts_with(b"/home/")
            || (index + 2 < lower_bytes.len()
                && lower_bytes[index].is_ascii_alphabetic()
                && lower_bytes[index + 1] == b':'
                && (rest.starts_with(b":\\users\\")
                    || rest.starts_with(b":\\\\users\\\\")
                    || rest.starts_with(b":/users/")));
        if !path_start {
            let ch = input[index..].chars().next().expect("char boundary");
            output.push(ch);
            index += ch.len_utf8();
            continue;
        }
        let mut end = index;
        while end < bytes.len() {
            let ch = input[end..].chars().next().expect("char boundary");
            if ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | ')') {
                break;
            }
            end += ch.len_utf8();
        }
        let token = &input[index..end];
        let trimmed = token.trim_end_matches(['.', ',', ';', ':', ']', '}', ')']);
        let trailing = &token[trimmed.len()..];
        output.push_str(USER_PATH_PLACEHOLDER);
        output.push_str(trailing);
        index = end;
    }
    output
}

fn redact_feedback_text_with(input: &str, diagnostic: bool) -> String {
    let without_keys = redact_pem_with_placeholder(input, FEEDBACK_REDACTED);
    let mut output = String::new();
    let mut lines = without_keys.split_inclusive('\n');
    for line in lines.by_ref() {
        let (content, newline) = match line.strip_suffix('\n') {
            Some(content) => (content, true),
            None => (line, false),
        };
        let (content, carriage) = match content.strip_suffix('\r') {
            Some(content) => (content, true),
            None => (content, false),
        };
        let sanitized = redact_feedback_line(content, diagnostic);
        output.push_str(&sanitized);
        if carriage {
            output.push('\r');
        }
        if newline {
            output.push('\n');
        }
    }
    output
}

fn redact_pem_with_placeholder(input: &str, placeholder: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut in_key = false;
    for line in input.split_inclusive('\n') {
        let upper = line.to_ascii_uppercase();
        if !in_key && upper.contains("-----BEGIN ") && upper.contains("PRIVATE KEY-----") {
            in_key = true;
            output.push_str(placeholder);
            if line.ends_with('\n') {
                output.push('\n');
            }
            if upper.contains("-----END ") && upper.contains("PRIVATE KEY-----") {
                in_key = false;
            }
            continue;
        }
        if in_key {
            if upper.contains("-----END ") && upper.contains("PRIVATE KEY-----") {
                in_key = false;
            }
            continue;
        }
        output.push_str(line);
    }
    output
}

fn redact_feedback_line(line: &str, diagnostic: bool) -> String {
    let trimmed = line.trim();
    if (trimmed.starts_with('{') || trimmed.starts_with('[') || trimmed.starts_with('"'))
        && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(trimmed)
    {
        let scrubbed = scrub_feedback_json(&parsed, false, diagnostic, 0);
        let text =
            serde_json::to_string(&scrubbed).unwrap_or_else(|_| FEEDBACK_REDACTED.to_owned());
        return text;
    }
    let lower = trimmed.to_ascii_lowercase();
    for header in [
        "authorization:",
        "proxy-authorization:",
        "cookie:",
        "set-cookie:",
    ] {
        if lower.starts_with(header) {
            let prefix_end = line
                .to_ascii_lowercase()
                .find(':')
                .map(|index| index + 1)
                .unwrap_or(0);
            let mut out = line[..prefix_end].to_owned();
            out.push(' ');
            out.push_str(FEEDBACK_REDACTED);
            return redact_feedback_emails_or_paths(&out, diagnostic);
        }
    }
    let mut text = redact_feedback_urls(line, diagnostic);
    text = redact_generic_bearer(&text, FEEDBACK_REDACTED);
    text = redact_feedback_assignments(&text);
    // 对齐旧 `redactPlainText`：只有「敏感的键」（带引号的键、诊断模式的正文键，
    // 或赋值后没有变成 [REDACTED] 的普通键）才把整行替换为占位符；普通值里出现
    // 敏感单词（如 `"sk-secret"`）不在此列，避免误伤同一行的 max_tokens 等字段。
    if feedback_line_has_unsafe_field(&text, diagnostic) {
        return redact_feedback_emails_or_paths(FEEDBACK_REDACTED, diagnostic);
    }
    redact_feedback_emails_or_paths(&text, diagnostic)
}

fn redact_feedback_emails_or_paths(text: &str, diagnostic: bool) -> String {
    let text = redact_user_paths(text);
    if !diagnostic {
        return text;
    }
    redact_emails(&text)
}

fn redact_generic_bearer(line: &str, placeholder: &str) -> String {
    let lowercase = line.to_ascii_lowercase();
    let mut output = String::with_capacity(line.len());
    let mut index = 0usize;
    while index < line.len() {
        if lowercase[index..].starts_with("bearer ") {
            let token_start = index + "bearer ".len();
            let token_end = line[token_start..]
                .find(|ch: char| {
                    ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | ';' | ')' | '}')
                })
                .map(|relative| token_start + relative)
                .unwrap_or(line.len());
            output.push_str(&line[index..token_start]);
            output.push_str(placeholder);
            index = token_end;
            continue;
        }
        let ch = line[index..].chars().next().expect("char boundary");
        output.push(ch);
        index += ch.len_utf8();
    }
    output
}

fn feedback_sensitive_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    if lower.is_empty() || is_token_count_key(&lower) {
        return false;
    }
    let normalized: String = lower
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    if matches!(
        normalized.as_str(),
        "publickey"
            | "keyword"
            | "keywords"
            | "tokenizer"
            | "buildsnapshot"
            | "author"
            | "authors"
            | "authority"
            | "authorized"
    ) {
        return false;
    }
    [
        "password",
        "passwd",
        "passphrase",
        "secret",
        "token",
        "apikey",
        "accesskey",
        "privatekey",
        "authorization",
        "cookie",
        "credential",
        "dsn",
        "connstr",
        "connectionstring",
        "databaseurl",
        "dburl",
    ]
    .iter()
    .any(|needle| normalized.contains(needle))
}

fn feedback_body_key(key: &str) -> bool {
    let normalized: String = key
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    matches!(
        normalized.as_str(),
        "content"
            | "message"
            | "messages"
            | "prompt"
            | "systemprompt"
            | "request"
            | "response"
            | "body"
            | "payload"
            | "input"
            | "output"
            | "toolinput"
            | "tooloutput"
            | "arguments"
            | "args"
            | "env"
            | "environment"
            | "headers"
            | "text"
            | "completion"
            | "result"
            | "stdout"
            | "stderr"
            | "data"
            | "params"
    )
}

fn should_redact_feedback_key(key: &str, diagnostic: bool) -> bool {
    feedback_sensitive_key(key) || (diagnostic && feedback_body_key(key))
}

fn scrub_feedback_json(
    value: &serde_json::Value,
    sensitive: bool,
    diagnostic: bool,
    depth: usize,
) -> serde_json::Value {
    use serde_json::Value;
    if depth > 32 {
        return Value::String(FEEDBACK_REDACTED.to_owned());
    }
    match value {
        Value::Bool(_) | Value::Null => value.clone(),
        Value::Number(_) => {
            if sensitive {
                Value::String(FEEDBACK_REDACTED.to_owned())
            } else {
                value.clone()
            }
        }
        Value::String(text) => {
            if sensitive {
                Value::String(FEEDBACK_REDACTED.to_owned())
            } else {
                Value::String(redact_feedback_line(text, diagnostic))
            }
        }
        Value::Array(items) => {
            if sensitive {
                Value::String(FEEDBACK_REDACTED.to_owned())
            } else {
                Value::Array(
                    items
                        .iter()
                        .map(|item| scrub_feedback_json(item, false, diagnostic, depth + 1))
                        .collect(),
                )
            }
        }
        Value::Object(map) => {
            if sensitive {
                return Value::String(FEEDBACK_REDACTED.to_owned());
            }
            let mut result = serde_json::Map::new();
            for (key, item) in map {
                if should_redact_feedback_key(key, diagnostic) {
                    if matches!(item, Value::Bool(_) | Value::Null) {
                        result.insert(key.clone(), item.clone());
                    } else {
                        result.insert(key.clone(), Value::String(FEEDBACK_REDACTED.to_owned()));
                    }
                } else {
                    result.insert(
                        key.clone(),
                        scrub_feedback_json(item, false, diagnostic, depth + 1),
                    );
                }
            }
            Value::Object(result)
        }
    }
}

/// 旧 `fieldKeys` + `redactPlainText` 的判定：扫描 `key: value` / `key=value`
/// 形式的字段，命中敏感键且不是已脱敏值（`[REDACTED]`）时整行替换。
fn feedback_line_has_unsafe_field(line: &str, diagnostic: bool) -> bool {
    let bytes = line.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let parsed = if matches!(bytes[index], b'"' | b'\'') {
            let quote = bytes[index];
            let start = index + 1;
            let mut end = start;
            let mut escaped = false;
            while end < bytes.len() {
                let byte = bytes[end];
                if escaped {
                    escaped = false;
                } else if byte == b'\\' && quote == b'"' {
                    escaped = true;
                } else if byte == quote {
                    break;
                }
                end += 1;
            }
            if end >= bytes.len() {
                index += 1;
                continue;
            }
            let key = if quote == b'"' {
                serde_json::from_str::<String>(&line[index..=end])
                    .unwrap_or_else(|_| line[start..end].to_owned())
            } else {
                line[start..end].to_owned()
            };
            Some((key, true, end + 1))
        } else if bytes[index].is_ascii_alphanumeric() || matches!(bytes[index], b'_' | b'.' | b'-')
        {
            if index > 0 {
                let previous = bytes[index - 1];
                if previous.is_ascii_alphanumeric() || matches!(previous, b'_' | b'.' | b'-') {
                    index += 1;
                    continue;
                }
            }
            let start = index;
            let mut end = index + 1;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'_' | b'.' | b'-'))
            {
                end += 1;
            }
            Some((line[start..end].to_owned(), false, end))
        } else {
            None
        };
        let Some((key, quoted, after_key)) = parsed else {
            index += 1;
            continue;
        };
        let mut separator = after_key;
        while separator < bytes.len() && matches!(bytes[separator], b' ' | b'\t') {
            separator += 1;
        }
        if separator >= bytes.len() || !matches!(bytes[separator], b':' | b'=') {
            index = after_key.max(index + 1);
            continue;
        }
        let mut value_start = separator + 1;
        while value_start < bytes.len() && matches!(bytes[value_start], b' ' | b'\t') {
            value_start += 1;
        }
        if should_redact_feedback_key(&key, diagnostic)
            && (quoted || diagnostic || !line[value_start..].starts_with(FEEDBACK_REDACTED))
        {
            return true;
        }
        index = value_start;
    }
    false
}

fn redact_feedback_assignments(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut output = String::with_capacity(line.len());
    let mut index = 0usize;
    while index < bytes.len() {
        let quote = matches!(bytes[index], b'"' | b'\'');
        let (key_start, key_end, after_key) = if quote {
            let q = bytes[index];
            let start = index + 1;
            let Some(relative) = line[start..].find(q as char) else {
                let ch = line[index..].chars().next().expect("char boundary");
                output.push(ch);
                index += ch.len_utf8();
                continue;
            };
            let end = start + relative;
            (start, end, end + 1)
        } else if bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_' {
            let mut end = index + 1;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'_' | b'.' | b'-'))
            {
                end += 1;
            }
            (index, end, end)
        } else {
            let ch = line[index..].chars().next().expect("char boundary");
            output.push(ch);
            index += ch.len_utf8();
            continue;
        };
        let key = if quote {
            serde_json::from_str::<String>(&line[key_start - 1..key_end + 1])
                .unwrap_or_else(|_| line[key_start..key_end].to_owned())
        } else {
            line[key_start..key_end].to_owned()
        };
        let mut separator = after_key;
        while separator < bytes.len() && matches!(bytes[separator], b' ' | b'\t') {
            separator += 1;
        }
        if separator >= bytes.len() || !matches!(bytes[separator], b':' | b'=') {
            output.push_str(&line[index..after_key]);
            index = after_key;
            continue;
        }
        // 跳过 `Bearer ` 前缀后再替换值。
        let mut value_start = separator + 1;
        while value_start < bytes.len() && matches!(bytes[value_start], b' ' | b'\t') {
            value_start += 1;
        }
        if !feedback_sensitive_key(&key) || value_start >= bytes.len() {
            output.push_str(&line[index..=separator]);
            index = separator + 1;
            continue;
        }
        output.push_str(&line[index..value_start]);
        let value_quote = bytes[value_start];
        if matches!(value_quote, b'"' | b'\'') {
            let start = value_start + 1;
            let mut end = start;
            let mut escaped = false;
            while end < bytes.len() {
                let byte = bytes[end];
                if escaped {
                    escaped = false;
                } else if byte == b'\\' && value_quote == b'"' {
                    escaped = true;
                } else if byte == value_quote {
                    break;
                }
                end += 1;
            }
            output.push(value_quote as char);
            output.push_str(FEEDBACK_REDACTED);
            output.push(value_quote as char);
            index = (end + 1).min(line.len());
        } else {
            let mut end = value_start;
            while end < bytes.len() {
                let ch = line[end..].chars().next().expect("char boundary");
                if ch.is_whitespace() || matches!(ch, ',' | ';' | '"' | '\'' | '<' | '>') {
                    break;
                }
                end += ch.len_utf8();
            }
            output.push_str(FEEDBACK_REDACTED);
            index = end;
        }
    }
    output
}

fn should_redact_feedback_url_path(url: &url::Url, diagnostic: bool) -> bool {
    if diagnostic || !url.username().is_empty() || url.password().is_some() {
        return true;
    }
    if url.host_str() == Some("hooks.slack.com") {
        return true;
    }
    if url.query_pairs().any(|(key, _)| {
        let normalized: String = key
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        feedback_sensitive_key(&key)
            || normalized.ends_with("signature")
            || normalized == "sig"
            || normalized == "code"
    }) {
        return true;
    }
    for segment in url.path_segments().into_iter().flatten() {
        let decoded = percent_decode_segment(segment);
        let normalized: String = decoded
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        if feedback_sensitive_key(&decoded)
            || normalized.starts_with("webhook")
            || normalized == "passwordreset"
            || normalized == "resetpassword"
            || normalized == "reset"
            || normalized == "invite"
            || normalized == "invites"
            || normalized == "invitation"
            || normalized == "invitations"
            || normalized == "callback"
            || normalized == "download"
            || normalized == "downloads"
            || normalized == "signed"
            || normalized == "verify"
            || normalized == "verification"
            || normalized == "activate"
            || normalized == "magiclink"
        {
            return true;
        }
    }
    false
}

fn percent_decode_segment(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
            if let Some(byte) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                output.push(byte);
                index += 3;
                continue;
            }
        }
        output.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&output).into_owned()
}

fn redact_feedback_urls(line: &str, diagnostic: bool) -> String {
    let bytes = line.as_bytes();
    let mut output = String::with_capacity(line.len());
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        let Some(separator) = find_scheme_separator(bytes, cursor) else {
            output.push_str(&line[cursor..]);
            break;
        };
        let mut scheme_start = separator;
        while scheme_start > cursor
            && (bytes[scheme_start - 1].is_ascii_alphanumeric()
                || matches!(bytes[scheme_start - 1], b'+' | b'-' | b'.'))
        {
            scheme_start -= 1;
        }
        if scheme_start == separator || !bytes[scheme_start].is_ascii_alphabetic() {
            output.push_str(&line[cursor..separator + 3]);
            cursor = separator + 3;
            continue;
        }
        output.push_str(&line[cursor..scheme_start]);
        let mut end = separator + 3;
        while end < bytes.len() {
            let ch = line[end..].chars().next().expect("char boundary");
            if ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | '\\') {
                break;
            }
            end += ch.len_utf8();
        }
        let raw_url = &line[scheme_start..end];
        let replacement = match url::Url::parse(raw_url) {
            Ok(mut url) => {
                if should_redact_feedback_url_path(&url, diagnostic)
                    && !url.path().is_empty()
                    && url.path() != "/"
                {
                    url.set_path("/[REDACTED]");
                }
                let _ = url.set_username("");
                let _ = url.set_password(None);
                url.set_query(None);
                url.set_fragment(None);
                url.to_string()
                    .replace("%5BREDACTED%5D", "[REDACTED]")
                    .replace("%5bredacted%5d", "[REDACTED]")
            }
            Err(_) => FEEDBACK_REDACTED.to_owned(),
        };
        output.push_str(&replacement);
        cursor = end;
    }
    output
}

fn redact_digit_boundary_emails(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(input.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index].is_ascii_alphanumeric()
            || matches!(bytes[index], b'.' | b'_' | b'%' | b'+' | b'-')
        {
            let start = index;
            let mut end = index;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric()
                    || matches!(bytes[end], b'.' | b'_' | b'%' | b'+' | b'-'))
            {
                end += 1;
            }
            if end < bytes.len() && bytes[end] == b'@' {
                let mut domain_end = end + 1;
                while domain_end < bytes.len()
                    && (bytes[domain_end].is_ascii_alphanumeric()
                        || matches!(bytes[domain_end], b'.' | b'-'))
                {
                    domain_end += 1;
                }
                let candidate = &input[start..domain_end];
                let domain = candidate
                    .split_once('@')
                    .map(|(_, domain)| domain)
                    .unwrap_or("");
                let valid_tld = domain
                    .rsplit_once('.')
                    .map(|(_, tld)| {
                        tld.len() >= 2 && tld.chars().all(|ch| ch.is_ascii_alphabetic())
                    })
                    .unwrap_or(false);
                if valid_tld && start > 0 && !bytes[start - 1].is_ascii_alphanumeric() {
                    output.push_str(EMAIL_PLACEHOLDER);
                    index = domain_end;
                    continue;
                }
            }
            output.push_str(&input[start..end]);
            index = end;
            continue;
        }
        let ch = input[index..].chars().next().expect("char boundary");
        output.push(ch);
        index += ch.len_utf8();
    }
    output
}

fn redact_emails(input: &str) -> String {
    redact_digit_boundary_emails(input)
}

// ── 本地 crash 留档（W2-10） ─────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashCapturePaths {
    pub root_dir: PathBuf,
    pub live_dir: PathBuf,
    pub archive_dir: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrashRetentionPolicy {
    pub max_files: usize,
    pub max_total_bytes: u64,
}

impl Default for CrashRetentionPolicy {
    fn default() -> Self {
        Self {
            max_files: CRASH_ARCHIVE_MAX_FILES,
            max_total_bytes: CRASH_ARCHIVE_MAX_TOTAL_BYTES,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CrashArchiveOutcome {
    pub archived_files: Vec<String>,
    pub skipped_files: Vec<String>,
    pub deleted_archive_files: Vec<String>,
    pub failed_archive_files: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CrashCleanupResult {
    pub deleted_files: Vec<String>,
    pub failed_files: Vec<String>,
}

pub fn resolve_crash_capture_paths(config_dir: &Path) -> CrashCapturePaths {
    let root_dir = config_dir.join("crash");
    CrashCapturePaths {
        live_dir: root_dir.join("live"),
        archive_dir: root_dir.join("archive"),
        root_dir,
    }
}

fn crash_source_dirs(live_dir: &Path, platform: &str) -> Vec<PathBuf> {
    match platform {
        "windows" => vec![live_dir.join("reports")],
        "macos" => vec![live_dir.join("completed"), live_dir.join("pending")],
        _ => vec![live_dir.join("completed")],
    }
}

fn iso_utc_from_ms(ms: i64) -> String {
    let seconds = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let seconds_in_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        seconds_in_day / 3600,
        (seconds_in_day % 3600) / 60,
        seconds_in_day % 60
    )
}

fn file_mtime_ms_from(metadata: &std::fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// 本地 `archive/` 清理：最多保留最近 5 个 `.dmp`、除最新外总大小 ≤ 100 MiB，
/// 最新一个始终保留；删除旧 `.dmp` 时同时删同名 `.dmp.json`，并回收孤立元数据。
pub fn prune_crash_dump_archive(
    archive_dir: &Path,
    policy: CrashRetentionPolicy,
) -> CrashCleanupResult {
    let mut result = CrashCleanupResult::default();
    let Ok(entries) = std::fs::read_dir(archive_dir) else {
        result.failed_files.push(archive_dir.display().to_string());
        return result;
    };
    let mut dumps: Vec<(String, PathBuf, i64, u64)> = Vec::new();
    let mut dump_entries: HashSet<String> = HashSet::new();
    let mut metadata_files: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if let Some(stem) = name.strip_suffix(".dmp.json") {
            metadata_files.push((format!("{stem}.dmp"), path));
            continue;
        }
        if !name.ends_with(".dmp") {
            continue;
        }
        dump_entries.insert(name.clone());
        match std::fs::metadata(&path) {
            Ok(metadata) => dumps.push((name, path, file_mtime_ms_from(&metadata), metadata.len())),
            Err(_) => result.failed_files.push(path.display().to_string()),
        }
    }
    dumps.sort_by(|left, right| right.2.cmp(&left.2).then_with(|| left.0.cmp(&right.0)));
    let max_files = policy.max_files.max(1);
    let max_total_bytes = policy.max_total_bytes;
    let mut kept_count = dumps.len();
    let mut kept_bytes: u64 = dumps.iter().map(|dump| dump.3).sum();
    let mut delete_indices = Vec::new();
    while kept_count > 1 && (kept_count > max_files || kept_bytes > max_total_bytes) {
        let index = kept_count - 1;
        let Some(dump) = dumps.get(index) else {
            break;
        };
        delete_indices.push(index);
        kept_count -= 1;
        kept_bytes = kept_bytes.saturating_sub(dump.3);
    }
    for index in delete_indices {
        let Some((_, path, _, _)) = dumps.get(index) else {
            continue;
        };
        match std::fs::remove_file(path) {
            Ok(()) => {
                result.deleted_files.push(path.display().to_string());
            }
            Err(_) => {
                result.failed_files.push(path.display().to_string());
                continue;
            }
        }
        let metadata_path = PathBuf::from(format!("{}.json", path.display()));
        if metadata_path.exists() {
            match std::fs::remove_file(&metadata_path) {
                Ok(()) => result
                    .deleted_files
                    .push(metadata_path.display().to_string()),
                Err(_) => result
                    .failed_files
                    .push(metadata_path.display().to_string()),
            }
        }
    }
    for (dump_entry, metadata_path) in metadata_files {
        if dump_entries.contains(&dump_entry) {
            continue;
        }
        match std::fs::remove_file(&metadata_path) {
            Ok(()) => result
                .deleted_files
                .push(metadata_path.display().to_string()),
            Err(_) => result
                .failed_files
                .push(metadata_path.display().to_string()),
        }
    }
    result
}

/// 把 `live/` 中已稳定的 `.dmp` 归档到 `archive/`（保留原 mtime 与同名元数据），然后清理归档。
pub fn archive_crash_dumps(
    paths: &CrashCapturePaths,
    platform: &str,
    now_ms: i64,
    policy: CrashRetentionPolicy,
) -> CrashArchiveOutcome {
    let mut outcome = CrashArchiveOutcome::default();
    let _ = std::fs::create_dir_all(&paths.archive_dir);
    for source_dir in crash_source_dirs(&paths.live_dir, platform) {
        let Ok(entries) = std::fs::read_dir(&source_dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".dmp") {
                continue;
            }
            let source_path = entry.path();
            let Ok(metadata) = std::fs::metadata(&source_path) else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            let mtime_ms = file_mtime_ms_from(&metadata);
            if now_ms - mtime_ms < CRASH_DUMP_STABLE_AFTER_MS {
                outcome
                    .skipped_files
                    .push(source_path.display().to_string());
                continue;
            }
            let archive_path = paths.archive_dir.join(&name);
            if archive_path.exists() {
                continue;
            }
            match std::fs::copy(&source_path, &archive_path) {
                Ok(_) => {
                    // 保留原 mtime，避免启动批量恢复按复制时间误删较新的 dump。
                    if let Ok(modified) = metadata.modified()
                        && let Ok(file) =
                            std::fs::OpenOptions::new().write(true).open(&archive_path)
                    {
                        let _ = file.set_times(std::fs::FileTimes::new().set_modified(modified));
                    }
                    let metadata_json = serde_json::json!({
                        "archivedAt": iso_utc_from_ms(now_ms),
                        "originalPath": source_path.display().to_string(),
                    });
                    let _ = std::fs::write(
                        paths.archive_dir.join(format!("{name}.json")),
                        serde_json::to_string_pretty(&metadata_json).unwrap_or_default(),
                    );
                    outcome
                        .archived_files
                        .push(source_path.display().to_string());
                }
                Err(_) => outcome
                    .skipped_files
                    .push(source_path.display().to_string()),
            }
        }
    }
    let cleanup = prune_crash_dump_archive(&paths.archive_dir, policy);
    outcome.deleted_archive_files = cleanup.deleted_files;
    outcome.failed_archive_files = cleanup.failed_files;
    outcome
}

/// 列出 `archive/` 中保留的 dump（供诊断面板显示，不读 dump 内容）。
pub fn list_archived_crash_dumps(archive_dir: &Path) -> Vec<(String, u64)> {
    let Ok(entries) = std::fs::read_dir(archive_dir) else {
        return Vec::new();
    };
    let mut dumps: Vec<(String, i64, u64)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".dmp") {
                return None;
            }
            let metadata = std::fs::metadata(entry.path()).ok()?;
            Some((name, file_mtime_ms_from(&metadata), metadata.len()))
        })
        .collect();
    dumps.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    dumps
        .into_iter()
        .map(|(name, _, bytes)| (name, bytes))
        .collect()
}

#[cfg(windows)]
fn write_minidump_file(path: &Path) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Diagnostics::Debug::{MiniDumpWithDataSegs, MiniDumpWriteDump};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let Ok(file) = std::fs::File::create(path) else {
        return false;
    };
    let file_handle = HANDLE(file.as_raw_handle());
    // SAFETY: 进程与文件句柄在调用期间有效；None 的系统/回调参数合法。
    let result = unsafe {
        MiniDumpWriteDump(
            GetCurrentProcess(),
            std::process::id(),
            file_handle,
            MiniDumpWithDataSegs,
            None,
            None,
            None,
        )
    };
    result.is_ok()
}

#[cfg(not(windows))]
fn write_minidump_file(_path: &Path) -> bool {
    false
}

#[cfg(windows)]
fn install_native_crash_handler(paths: &CrashCapturePaths) {
    use std::sync::OnceLock;
    use windows::Win32::System::Diagnostics::Debug::{
        EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
    };
    static LIVE_REPORTS: OnceLock<PathBuf> = OnceLock::new();
    let reports = paths.live_dir.join("reports");
    let _ = std::fs::create_dir_all(&reports);
    let _ = LIVE_REPORTS.set(reports);
    unsafe extern "system" fn filter(_info: *const EXCEPTION_POINTERS) -> i32 {
        use std::sync::Once;
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            if let Some(dir) = LIVE_REPORTS.get() {
                let name = format!("nibi-desktop-{}-{}.dmp", std::process::id(), unix_ms_now());
                let path = dir.join(name);
                if write_minidump_file(&path) {
                    let metadata = serde_json::json!({
                        "archivedAt": iso_utc_from_ms(unix_ms_now()),
                        "originalPath": path.display().to_string(),
                        "source": "unhandled-exception",
                    });
                    let _ = std::fs::write(
                        path.with_extension("dmp.json"),
                        serde_json::to_string_pretty(&metadata).unwrap_or_default(),
                    );
                }
            }
        });
        1
    }
    // SAFETY: 仅注册进程级未处理异常过滤器；回调只写本地 minidump。
    unsafe {
        SetUnhandledExceptionFilter(Some(filter));
    }
}

#[cfg(not(windows))]
fn install_native_crash_handler(_paths: &CrashCapturePaths) {}

/// 启动顺序：创建 `crash/{live,archive}`、归档上一轮残留 dump 并安装原生崩溃过滤器。
pub fn initialize_crash_capture(config_dir: &Path) -> String {
    let paths = resolve_crash_capture_paths(config_dir);
    let _ = std::fs::create_dir_all(&paths.root_dir);
    let _ = std::fs::create_dir_all(&paths.live_dir);
    let _ = std::fs::create_dir_all(&paths.archive_dir);
    install_native_crash_handler(&paths);
    let outcome = archive_crash_dumps(
        &paths,
        std::env::consts::OS,
        unix_ms_now(),
        CrashRetentionPolicy::default(),
    );
    format!(
        "crash archive initialized: archived={} skipped={} deleted={} failed={}",
        outcome.archived_files.len(),
        outcome.skipped_files.len(),
        outcome.deleted_archive_files.len(),
        outcome.failed_archive_files.len()
    )
}

fn write_panic_dump_if_supported(config_dir: &Path) {
    let paths = resolve_crash_capture_paths(config_dir);
    let _ = std::fs::create_dir_all(&paths.archive_dir);
    let name = format!("panic-{}-{}.dmp", std::process::id(), unix_ms_now());
    let path = paths.archive_dir.join(&name);
    if write_minidump_file(&path) {
        let metadata = serde_json::json!({
            "archivedAt": iso_utc_from_ms(unix_ms_now()),
            "originalPath": path.display().to_string(),
            "source": "rust-panic",
        });
        let _ = std::fs::write(
            paths.archive_dir.join(format!("{name}.json")),
            serde_json::to_string_pretty(&metadata).unwrap_or_default(),
        );
        let _ = prune_crash_dump_archive(&paths.archive_dir, CrashRetentionPolicy::default());
    }
}

static LOGGER: OnceLock<Logger> = OnceLock::new();
static BUFFERED_STARTUP_LOGS: Mutex<VecDeque<(LogLevel, String, String)>> =
    Mutex::new(VecDeque::new());
static LOGGING_READY: AtomicBool = AtomicBool::new(false);

/// 初始化文件日志与 panic 钩子；找不到配置目录时仍安装 panic 钩子。
pub fn init_logging() {
    if let Some(paths) = ShellPaths::resolve() {
        let logger = Logger::new(paths.config_dir());
        logger.cleanup_old_logs(LOG_RETENTION_DAYS);
        let _ = LOGGER.set(logger);
        let buffered = std::mem::take(
            &mut *BUFFERED_STARTUP_LOGS
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        if let Some(logger) = LOGGER.get() {
            for (level, source, message) in buffered {
                logger.write(level, &source, &message);
            }
        }
        let crash_notice = initialize_crash_capture(paths.config_dir());
        info("crash", &crash_notice);
    }
    LOGGING_READY.store(true, Ordering::Release);
    install_panic_hook();
}

fn global_log(level: LogLevel, source: &str, message: &str) {
    if let Some(logger) = LOGGER.get() {
        logger.write(level, source, message);
        return;
    }
    if LOGGING_READY.load(Ordering::Acquire) {
        eprintln!("[{}] [{source}] {message}", level.label());
        return;
    }
    let mut buffer = BUFFERED_STARTUP_LOGS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if buffer.len() >= 256 {
        buffer.pop_front();
    }
    buffer.push_back((level, source.to_owned(), message.to_owned()));
}

#[allow(dead_code, reason = "全局日志 API：供后续模块按级别写入")]
pub fn debug(source: &str, message: &str) {
    global_log(LogLevel::Debug, source, message);
}

pub fn info(source: &str, message: &str) {
    global_log(LogLevel::Info, source, message);
}

pub fn warn(source: &str, message: &str) {
    global_log(LogLevel::Warn, source, message);
}

#[allow(dead_code, reason = "全局日志 API：供后续模块按级别写入")]
pub fn error(source: &str, message: &str) {
    global_log(LogLevel::Error, source, message);
}

pub fn kernel_stderr_line(line: &str) {
    let line = line.trim_end();
    if line.is_empty() {
        return;
    }
    if let Some(logger) = LOGGER.get() {
        logger.kernel_stderr(line);
        return;
    }
    global_log(LogLevel::Info, "kernel-stderr", line);
}

fn install_panic_hook() {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            record_panic(info);
            previous(info);
        }));
    });
}

fn record_panic(info: &PanicHookInfo<'_>) {
    let payload = if let Some(message) = info.payload().downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = info.payload().downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_owned()
    };
    let location = info
        .location()
        .map(|location| {
            format!(
                "{}:{}:{}",
                location.file(),
                location.line(),
                location.column()
            )
        })
        .unwrap_or_else(|| "<unknown>".to_owned());
    let backtrace = std::backtrace::Backtrace::force_capture();
    let message = format!("panic at {location}: {payload}\n{backtrace}");
    if let Some(logger) = LOGGER.get() {
        logger.record_crash(&message);
    } else {
        eprintln!("[crash] {}", redact_log_text(&message));
    }
}

/// 暴露给 UI 的导出入口：写日志并返回导出目录。
pub fn export_logs_now() -> Result<PathBuf, String> {
    if let Some(logger) = LOGGER.get() {
        return logger.export_logs();
    }
    let paths = ShellPaths::resolve().ok_or_else(|| "找不到 NIBI 配置目录".to_owned())?;
    Logger::new(paths.config_dir()).export_logs()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "nibi-gpui-logging-{label}-{}-{nanos}",
            std::process::id()
        ));
        let dir = root.join(".nibi").join("v2");
        std::fs::create_dir_all(&dir).expect("temp config dir");
        dir
    }

    fn test_root(config_dir: &Path) -> PathBuf {
        config_dir
            .parent()
            .and_then(Path::parent)
            .expect("test root")
            .to_path_buf()
    }

    #[test]
    fn redacts_sensitive_keys_and_keeps_token_counts() {
        let input = r#"{"api_key":"sk-secret","max_tokens":5000,"thinking":{"budget_tokens":2000},"access_tokens":"abc","Authorization":"Bearer abcdef","Cookie":"session=xyz","prompt":"hello world","public_key":"ok"}"#;
        let output = redact_log_text(input);
        assert!(!output.contains("sk-secret"));
        assert!(!output.contains("abcdef"));
        assert!(!output.contains("xyz"));
        assert!(output.contains(r#""max_tokens":5000"#));
        assert!(output.contains(r#""budget_tokens":2000"#));
        assert!(output.contains(r#""prompt":"hello world""#));
        assert!(output.contains(r#""public_key":"ok""#));
        assert!(output.contains("Bearer ***REDACTED***"));

        let assignment =
            "password=hunter2 token=abc123 max_tokens=42 url=postgres://user:pass@db.local/app";
        let redacted = redact_log_text(assignment);
        assert!(!redacted.contains("hunter2"));
        assert!(!redacted.contains("abc123"));
        assert!(!redacted.contains("pass@"));
        assert!(redacted.contains("max_tokens=42"));
    }

    #[test]
    fn redacts_pem_private_key_blocks() {
        // 拆开 PEM 头字面量，避免公开仓检查器把测试夹具误判为私钥材料。
        let begin = concat!("-----BEGIN RSA ", "PRIVATE KEY-----");
        let end = concat!("-----END RSA ", "PRIVATE KEY-----");
        let input = format!("before\n{begin}\nMIIEowIBAAKCAQEA\n{end}\nafter");
        let output = redact_log_text(&input);
        assert!(!output.contains("MIIEowIBAAKCAQEA"));
        assert!(output.contains(REDACTED));
        assert!(output.contains("before"));
        assert!(output.contains("after"));
    }

    #[test]
    fn writes_daily_log_redacted_and_cleans_only_expired_date_files() {
        let dir = temp_config("write");
        let logger = Logger::new(&dir);
        logger.info("test", "token=topsecret hello");
        let today = local_now();
        let today_file = today.date_file_name();
        let file = logger.log_dir().join(&today_file);
        let content = std::fs::read_to_string(&file).expect("daily log");
        assert!(content.contains("[INFO]"));
        assert!(content.contains("[test]"));
        assert!(!content.contains("topsecret"));
        assert!(content.contains(REDACTED));

        std::fs::write(logger.log_dir().join("2020-01-01.log"), "old").unwrap();
        std::fs::write(logger.log_dir().join("notes.txt"), "keep").unwrap();
        logger.cleanup_old_logs_before(today, 14);
        assert!(!logger.log_dir().join("2020-01-01.log").exists());
        assert!(logger.log_dir().join("notes.txt").exists());
        assert!(logger.log_dir().join(&today_file).exists());

        logger.record_crash("panic at x: secret_token=boom");
        let crash =
            std::fs::read_to_string(dir.join("crash").join("panic.log")).expect("crash log");
        assert!(crash.contains("panic at x"));
        assert!(!crash.contains("boom"));
        let _ = std::fs::remove_dir_all(test_root(&dir));
    }

    #[test]
    fn exports_sanitized_zip_and_skips_credentials() {
        let dir = temp_config("export");
        let logger = Logger::new(&dir);
        logger.info("test", "visible line");
        logger.info("test", "api_key=sk-export-secret");
        std::fs::write(
            logger.log_dir().join("credentials.json"),
            r#"{"token":"nope"}"#,
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("debug")).unwrap();
        std::fs::write(dir.join("debug").join("trace.log"), "debug-secret").unwrap();
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        std::fs::write(dir.join("sessions").join("a.json"), "session-secret").unwrap();
        let root = test_root(&dir);
        let cli_root = root.join(".nibi").join("cli");
        std::fs::create_dir_all(cli_root.join("log")).unwrap();
        std::fs::write(
            cli_root.join("log").join("cli.log"),
            "cli visible token=abc",
        )
        .unwrap();
        std::fs::write(
            cli_root.join("config.json"),
            r#"{"token":"config-secret","model":"m"}"#,
        )
        .unwrap();
        let exported = export_manual_logs(
            &dir,
            &cli_root,
            &root.join(".nibi"),
            &root.join(".nibi").join("export-log"),
            unix_ms_now(),
        )
        .expect("export");
        assert!(exported.starts_with(root.join(".nibi").join("export-log")));
        assert_eq!(
            exported.extension().and_then(|ext| ext.to_str()),
            Some("zip")
        );
        let file = std::fs::File::open(&exported).expect("zip open");
        let mut archive = zip::ZipArchive::new(file).expect("zip archive");
        let mut log_name = None;
        for index in 0..archive.len() {
            let entry = archive.by_index(index).unwrap();
            let name = entry.name().unwrap().into_owned();
            if name.starts_with("logs/") && name.ends_with(".log") {
                log_name = Some(name);
                break;
            }
        }
        let log_name = log_name.expect("daily log entry in zip");
        let mut text = String::new();
        archive
            .by_name(&log_name)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert!(text.contains("visible line"));
        assert!(text.contains("api_key=***REDACTED***"));
        assert!(!text.contains("sk-export-secret"));
        let names: Vec<String> = (0..archive.len())
            .map(|index| {
                archive
                    .by_index(index)
                    .unwrap()
                    .name()
                    .unwrap()
                    .into_owned()
            })
            .collect();
        assert!(!names.iter().any(|name| name.ends_with("credentials.json")));
        assert!(!names.iter().any(|name| name.contains("debug/")));
        assert!(!names.iter().any(|name| name.starts_with("sessions/")));
        let mut about = String::new();
        archive
            .by_name("about.txt")
            .unwrap()
            .read_to_string(&mut about)
            .unwrap();
        assert!(about.contains("NIBI Desktop (GPUI)"));
        let mut cli_log = String::new();
        archive
            .by_name(".nibi/cli/log/cli.log")
            .unwrap()
            .read_to_string(&mut cli_log)
            .unwrap();
        assert!(!cli_log.contains("abc"));
        let mut cli_config = String::new();
        archive
            .by_name(".nibi/cli/config.json")
            .unwrap()
            .read_to_string(&mut cli_config)
            .unwrap();
        assert!(!cli_config.contains("config-secret"));
        // 清理测试独占的临时根目录。
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn redacts_feedback_text_and_diagnostic_rules() {
        let secret = redact_feedback_text(
            r#"api_key=sk-secret max_tokens=42 url=https://hooks.slack.com/services/T/B/X email a@b.com"#,
        );
        assert!(!secret.contains("sk-secret"));
        assert!(secret.contains("max_tokens=42"));
        assert!(!secret.contains("/services/T/B/X"));
        // 普通 URL 保留路径但去掉查询参数；非 diagnostic 保留邮箱。
        let normal =
            redact_feedback_text("见 https://example.com/docs/guide?view=details&x=1 联系 a@b.com");
        assert!(normal.contains("https://example.com/docs/guide"));
        assert!(!normal.contains("view=details"));
        assert!(normal.contains("a@b.com"));
        // 查询参数含敏感键时整段路径也隐藏（旧 shouldRedactUrlPath 口径）。
        let sensitive_url = redact_feedback_text("https://example.com/docs/guide?token=secret&x=1");
        assert!(!sensitive_url.contains("docs/guide"));
        assert!(!sensitive_url.contains("secret"));
        // diagnostic：正文字段整行/整值移除、邮箱替换、用户目录隐藏。
        let diagnostic = redact_feedback_diagnostic_text(
            r#"{"content":"private prompt","messages":[{"role":"user","text":"secret body"}],"usage":{"max_tokens":7,"access_tokens":"nope"}}"#,
        );
        assert!(!diagnostic.contains("private prompt"));
        assert!(!diagnostic.contains("secret body"));
        assert!(!diagnostic.contains("nope"));
        assert!(diagnostic.contains("max_tokens"));
        let diag_body = redact_feedback_diagnostic_text("request content: secret payload");
        assert!(!diag_body.contains("secret payload"));
        assert_eq!(diag_body, "[REDACTED]");
        let diag_line = redact_feedback_diagnostic_text(
            "request failed at /Users/alice/notes.txt mail a@b.com",
        );
        assert!(diag_line.contains("[USER_PATH]"));
        assert!(diag_line.contains("[EMAIL]"));
        assert!(!diag_line.contains("alice"));
        let pem = format!(
            "x {} body {} y",
            concat!("-----BEGIN RSA ", "PRIVATE KEY-----"),
            concat!("-----END RSA ", "PRIVATE KEY-----")
        );
        assert!(!redact_feedback_text(&pem).contains("body"));
        assert!(
            redact_feedback_diagnostic_text("usageInputTokens=12").contains("usageInputTokens=12")
        );
        let diag_json =
            redact_feedback_diagnostic_text(r#"{"usageInputTokens":12,"access_tokens":"secret"}"#);
        assert!(diag_json.contains("usageInputTokens"));
        assert!(!diag_json.contains("secret"));
    }

    #[test]
    fn diagnostic_log_redacts_user_paths_and_keeps_explicit_token_allowlist() {
        let text = redact_diagnostic_log_text(
            "[INFO] token=abc max_tokens=10 maxTokens=20 budget_tokens=30 thinking.budget_tokens=40 access_tokens=no refreshTokens=no2 session_tokens=no3 /home/u/x C:\\Users\\u\\y",
        );
        assert!(!text.contains("abc"));
        assert!(!text.contains("no"));
        assert!(text.contains("max_tokens=10"));
        assert!(text.contains("maxTokens=20"));
        assert!(text.contains("budget_tokens=30"));
        assert!(text.contains("thinking.budget_tokens=40"));
        assert!(text.contains("[USER_PATH]"));
    }

    #[test]
    fn crash_archive_retains_latest_and_prunes_with_metadata() {
        let root = temp_config("crash");
        let paths = resolve_crash_capture_paths(&root);
        std::fs::create_dir_all(paths.live_dir.join("reports")).unwrap();
        std::fs::create_dir_all(&paths.archive_dir).unwrap();
        // 启动归档：live 中稳定 2 秒的 dump 归档并保留原 mtime。
        let live_dump = paths.live_dir.join("reports").join("crash1.dmp");
        std::fs::write(&live_dump, vec![1u8; 10]).unwrap();
        let now_ms = file_mtime_ms(&std::fs::metadata(&live_dump).unwrap()) + 5_000;
        let outcome =
            archive_crash_dumps(&paths, "windows", now_ms, CrashRetentionPolicy::default());
        assert_eq!(outcome.archived_files.len(), 1);
        assert!(paths.archive_dir.join("crash1.dmp").exists());
        assert!(paths.archive_dir.join("crash1.dmp.json").exists());
        // 未稳定的 dump 跳过。
        let fresh = paths.live_dir.join("reports").join("fresh.dmp");
        std::fs::write(&fresh, vec![2u8; 10]).unwrap();
        let fresh_mtime = file_mtime_ms(&std::fs::metadata(&fresh).unwrap());
        let skipped = archive_crash_dumps(
            &paths,
            "windows",
            fresh_mtime + 500,
            CrashRetentionPolicy::default(),
        );
        assert!(skipped.archived_files.is_empty());
        assert!(!skipped.skipped_files.is_empty());

        // 归档保留：超过 5 个时只保留最新 5 个；同名元数据一并删除；孤立元数据回收。
        let archive_dir = paths.archive_dir.clone();
        for index in 0..6 {
            let path = archive_dir.join(format!("old-{index}.dmp"));
            std::fs::write(&path, vec![index as u8; 10]).unwrap();
            std::fs::write(archive_dir.join(format!("old-{index}.dmp.json")), "{}").unwrap();
        }
        let cleanup = prune_crash_dump_archive(
            &archive_dir,
            CrashRetentionPolicy {
                max_files: 2,
                max_total_bytes: u64::MAX,
            },
        );
        assert!(!cleanup.deleted_files.is_empty());
        let remaining: Vec<String> = list_archived_crash_dumps(&archive_dir)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(remaining.len(), 2);
        // 最新一个始终保留，即使超过字节上限。
        std::fs::write(archive_dir.join("orphan.dmp.json"), "{}").unwrap();
        let cleanup = prune_crash_dump_archive(
            &archive_dir,
            CrashRetentionPolicy {
                max_files: 1,
                max_total_bytes: 0,
            },
        );
        assert!(cleanup.deleted_files.len() >= 2);
        assert!(!archive_dir.join("orphan.dmp.json").exists());
        assert_eq!(list_archived_crash_dumps(&archive_dir).len(), 1);
        let _ = std::fs::remove_dir_all(test_root(&root));
    }

    #[test]
    fn civil_day_round_trips() {
        for (y, m, d) in [(1970, 1, 1), (2026, 12, 20), (2000, 2, 29), (2024, 3, 1)] {
            let days = days_from_civil(y, m, d);
            assert_eq!(civil_from_days(days), (y, m, d));
        }
    }
}
