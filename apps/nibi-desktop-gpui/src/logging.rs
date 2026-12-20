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

use std::collections::VecDeque;
use std::fs::OpenOptions;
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

    /// 导出脱敏日志到 `<data_base>/.nibi/export-log/nibi-logs-<时间>/`。
    pub fn export_logs(&self) -> Result<PathBuf, String> {
        let cli_log = ShellPaths::resolve().map(|paths| paths.cli_root().join("log"));
        self.export_logs_with_cli_log(cli_log.as_deref())
    }

    fn export_logs_with_cli_log(&self, cli_log: Option<&Path>) -> Result<PathBuf, String> {
        let data_base = self
            .config_dir
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| "无法推导数据根目录".to_owned())?;
        let output_root = data_base.join(".nibi").join("export-log");
        let now = local_now();
        let mut destination = output_root.join(format!("nibi-logs-{}", now.compact_stamp()));
        if destination.exists() {
            destination = output_root.join(format!(
                "nibi-logs-{}-{}",
                now.compact_stamp(),
                std::process::id()
            ));
        }
        export_logs_to(&self.config_dir, &destination, cli_log)?;
        Ok(destination)
    }
}

fn export_logs_to(
    config_dir: &Path,
    destination: &Path,
    cli_log: Option<&Path>,
) -> Result<(), String> {
    std::fs::create_dir_all(destination)
        .map_err(|error| format!("无法创建日志导出目录：{error}"))?;
    let now = local_now();
    let lookback_cutoff = SystemTime::now()
        .checked_sub(std::time::Duration::from_secs(
            LOG_EXPORT_LOOKBACK_DAYS * 24 * 60 * 60,
        ))
        .unwrap_or(UNIX_EPOCH);
    let mut sources: Vec<(String, PathBuf)> = vec![
        ("logs".to_owned(), config_dir.join("logs")),
        ("crash".to_owned(), config_dir.join("crash")),
    ];
    if let Some(cli_log) = cli_log {
        sources.push(("cli-log".to_owned(), cli_log.to_path_buf()));
    }
    let mut copied = 0usize;
    for (prefix, source) in sources {
        if !source.is_dir() {
            continue;
        }
        copy_directory_sanitized(
            &source,
            destination,
            &prefix,
            Some(lookback_cutoff),
            &mut copied,
        )?;
    }
    let about = format!(
        "NIBI Desktop (GPUI) log export\nversion: {}\nexported_at: {}\nplatform: {}\nfiles: {copied}\n",
        env!("CARGO_PKG_VERSION"),
        now.timestamp(),
        std::env::consts::OS
    );
    std::fs::write(destination.join("about.txt"), about)
        .map_err(|error| format!("无法写入 about.txt：{error}"))?;
    Ok(())
}

fn copy_directory_sanitized(
    source: &Path,
    destination: &Path,
    prefix: &str,
    mtime_cutoff: Option<SystemTime>,
    copied: &mut usize,
) -> Result<(), String> {
    let mut stack = vec![(source.to_path_buf(), PathBuf::from(prefix))];
    while let Some((dir, relative)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_text) = name.to_str() else {
                continue;
            };
            if is_excluded_log_export_name(name_text) {
                continue;
            }
            let path = entry.path();
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if metadata.file_type().is_symlink() {
                continue;
            }
            if metadata.is_dir() {
                stack.push((path, relative.join(name_text)));
                continue;
            }
            if !metadata.is_file() || metadata.len() > MAX_EXPORT_FILE_BYTES {
                continue;
            }
            if let Some(cutoff) = mtime_cutoff
                && prefix == "logs"
                && metadata
                    .modified()
                    .map(|modified| modified < cutoff)
                    .unwrap_or(false)
            {
                continue;
            }
            let target = destination.join(&relative).join(name_text);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("无法创建导出子目录：{error}"))?;
            }
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(_) => continue,
            };
            let is_text = !bytes.contains(&0);
            let output = if is_text {
                let text = String::from_utf8_lossy(&bytes);
                redact_log_text(&text).into_bytes()
            } else {
                bytes
            };
            std::fs::write(&target, output)
                .map_err(|error| format!("写入导出文件失败：{error}"))?;
            *copied += 1;
        }
    }
    Ok(())
}

fn is_excluded_log_export_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "credentials.json"
            | ".credentials.json"
            | "sessions"
            | "session-bindings"
            | "checkpoints"
            | "repo-snapshots"
            | "repo-wiki"
            | "agent-config"
            | "certs"
            | "acp-auth"
            | "acp-config"
            | "acp-stream-diagnostics"
            | "acp-traffic-proxy"
            | "dev"
            | "debug"
            | "docshot-assets"
    ) || lower.starts_with("docshot-backup-")
}

fn parse_log_date_name(name: &str) -> Option<(i32, u32, u32)> {
    if name.len() != 14 || !name.ends_with(".log") {
        return None;
    }
    let bytes = name.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year: i32 = name[0..4].parse().ok()?;
    let month: u32 = name[5..7].parse().ok()?;
    let day: u32 = name[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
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
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn is_token_count_key(lower: &str) -> bool {
    if matches!(
        lower,
        "token_count" | "max_tokens" | "budget_tokens" | "prompt_tokens" | "completion_tokens"
    ) {
        return true;
    }
    let is_count_suffix = lower.ends_with("_token_count") || lower.ends_with("_tokens");
    if !is_count_suffix {
        return false;
    }
    let prefixes = [
        "max",
        "budget",
        "prompt",
        "completion",
        "total",
        "input",
        "output",
        "reasoning",
        "cache",
        "cached",
        "thinking",
    ];
    prefixes.iter().any(|prefix| {
        lower == format!("{prefix}_tokens") || lower.starts_with(&format!("{prefix}_"))
    }) || lower.ends_with("_token_count")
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
    fn exports_sanitized_logs_and_skips_credentials() {
        let dir = temp_config("export");
        let logger = Logger::new(&dir);
        logger.info("test", "api_key=sk-export-secret visible line");
        std::fs::write(
            logger.log_dir().join("credentials.json"),
            r#"{"token":"nope"}"#,
        )
        .unwrap();
        let exported = logger.export_logs_with_cli_log(None).expect("export");
        let root = test_root(&dir);
        assert!(exported.starts_with(root.join(".nibi").join("export-log")));
        let about = std::fs::read_to_string(exported.join("about.txt")).expect("about");
        assert!(about.contains("NIBI Desktop (GPUI)"));
        let log_name = local_now().date_file_name();
        let exported_log =
            std::fs::read_to_string(exported.join("logs").join(log_name)).expect("exported log");
        assert!(exported_log.contains("visible line"));
        assert!(!exported_log.contains("sk-export-secret"));
        assert!(!exported.join("logs").join("credentials.json").exists());
        // 清理测试独占的临时根目录。
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn civil_day_round_trips() {
        for (y, m, d) in [(1970, 1, 1), (2026, 12, 20), (2000, 2, 29), (2024, 3, 1)] {
            let days = days_from_civil(y, m, d);
            assert_eq!(civil_from_days(days), (y, m, d));
        }
    }
}
