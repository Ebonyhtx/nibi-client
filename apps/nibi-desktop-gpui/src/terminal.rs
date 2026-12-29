//! 终端 PTY Host 服务与终端模型（W1-09）。
//!
//! 对齐 `packages/services/src/terminal/{terminalService,terminal,terminalProfile}.ts` 与
//! `packages/ui/src/terminal/{terminalLinks,terminalTheme}.ts`：
//! - 纯函数负责 Shell/CWD/环境探测、按键编码、HTTP 链接识别、ANSI 颜色与行渲染；
//! - `TerminalService` 用 `portable-pty` 在 Windows 走 ConPTY、Unix 走 PTY，
//!   创建/输入/resize/退出清理/按 cwd 查询占用终端；输出有界缓存，退出前输出仍可排空；
//! - `TerminalTab` 用 `vt100` 维护屏幕状态、滚动回看与单元格样式；
//! - 主题颜色取 `packages/ui/src/styles.css` 的终端 token（浅色两主题 / 深色两主题）。

use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use smol::channel::Sender;

use crate::theme::ThemeKind;
use crate::worktree::is_path_inside_resolved;

pub const TERMINAL_CELL_WIDTH: f32 = 8.0;
pub const TERMINAL_LINE_HEIGHT: f32 = 18.0;
pub const TERMINAL_OUTPUT_BUFFER_LIMIT: usize = 1_048_576;
const TERMINAL_SCROLLBACK_LIMIT: usize = 1_000;

pub const DEFAULT_TERMINAL_FONT_FAMILY: &str = "ui-monospace, SFMono-Regular, 'SF Mono', Menlo, Monaco, Consolas, 'Cascadia Mono', 'JetBrains Mono', 'MesloLGS NF', 'Hack Nerd Font', monospace";

const FONT_FAMILY_FALLBACKS: [&str; 8] = [
    "SFMono-Regular",
    "SF Mono",
    "Menlo",
    "Monaco",
    "Consolas",
    "Cascadia Mono",
    "JetBrains Mono",
    "monospace",
];

const DARWIN_GUI_FALLBACK_PATHS: [&str; 8] = [
    "/opt/homebrew/bin",
    "/opt/homebrew/sbin",
    "/usr/local/bin",
    "/usr/local/sbin",
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalPlatform {
    Windows,
    MacOs,
    Unix,
}

impl TerminalPlatform {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Unix
        }
    }

    fn path_separator(self) -> char {
        if self == Self::Windows { ';' } else { ':' }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalTheme {
    pub background: u32,
    pub foreground: u32,
    pub cursor: u32,
    pub cursor_accent: u32,
    pub ansi: [u32; 16],
}

impl TerminalTheme {
    pub fn for_theme(theme: ThemeKind) -> Self {
        match theme {
            ThemeKind::Light | ThemeKind::Mist => Self {
                background: 0x1c1a17,
                foreground: 0xe5dfd5,
                cursor: 0xe8c491,
                cursor_accent: 0x1c1a17,
                ansi: [
                    0x38342f, 0xe08372, 0x8cc99b, 0xe5b76b, 0x8ab4e6, 0xc49fdb, 0x83cbc3, 0xe5dfd5,
                    0x7d766d, 0xeda091, 0xa6dbb2, 0xf2cd8f, 0xa8ccf2, 0xd9bcf0, 0xa6e0d9, 0xf7f3eb,
                ],
            },
            ThemeKind::Dark | ThemeKind::Obsidian => Self {
                background: 0x131210,
                foreground: 0xddd7cd,
                cursor: 0xe6c28e,
                cursor_accent: 0x131210,
                ansi: [
                    0x3a3733, 0xd97e6e, 0x8fc79c, 0xd9a24a, 0xd8b088, 0xc39ad9, 0x8fc9c2, 0xddd7cd,
                    0x736d65, 0xe89a8c, 0xa6d8b2, 0xf0c98a, 0xe6c28e, 0xd8b6ea, 0xa9ded8, 0xf4f0e8,
                ],
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalCellStyle {
    pub fg: u32,
    pub bg: u32,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSpan {
    pub range: std::ops::Range<usize>,
    pub style: TerminalCellStyle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRow {
    pub text: String,
    pub spans: Vec<TerminalSpan>,
    /// 每个终端列对应的 `text` 字符下标（宽字符续列为同一字符；缺失为 `None`）。
    pub col_to_char: Vec<Option<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalWindowsPtyInfo {
    pub backend: &'static str,
    pub build_number: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSessionInfo {
    pub id: String,
    pub shell: String,
    pub cwd: String,
    pub font_family: String,
    pub windows_pty: Option<TerminalWindowsPtyInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEvent {
    Data(String),
    Exit { id: String, code: i32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpLinkMatch {
    pub text: String,
    /// 字符下标（含），不是字节下标。
    pub start: usize,
    /// 字符下标（不含）。
    pub end: usize,
}

pub fn parse_windows_build_number(release_text: &str) -> Option<u32> {
    release_text
        .split('.')
        .nth(2)
        .and_then(|build| build.parse::<u32>().ok())
}

pub fn resolve_terminal_windows_pty_info(
    platform: TerminalPlatform,
    release_text: Option<&str>,
) -> Option<TerminalWindowsPtyInfo> {
    if platform != TerminalPlatform::Windows {
        return None;
    }
    Some(TerminalWindowsPtyInfo {
        backend: "conpty",
        build_number: release_text.and_then(parse_windows_build_number),
    })
}

pub fn resolve_terminal_font_family(settings: Option<&serde_json::Value>) -> String {
    let Some(custom) = settings
        .and_then(|value| value.get("terminalFontFamily"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return DEFAULT_TERMINAL_FONT_FAMILY.to_owned();
    };
    let mut stack: Vec<String> = custom
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect();
    if stack.is_empty() {
        return DEFAULT_TERMINAL_FONT_FAMILY.to_owned();
    }
    let has_monospace = stack.iter().any(|part| part == "monospace");
    for fallback in FONT_FAMILY_FALLBACKS {
        if !stack.iter().any(|part| part == fallback) {
            stack.push(fallback.to_owned());
        }
    }
    if !has_monospace {
        stack.retain(|part| part != "monospace");
        stack.push("monospace".to_owned());
    }
    stack.join(", ")
}

fn env_get<'a>(
    env: &'a BTreeMap<String, String>,
    platform: TerminalPlatform,
    key: &str,
) -> Option<&'a str> {
    if platform == TerminalPlatform::Windows {
        env.iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, value)| value.as_str())
    } else {
        env.get(key).map(String::as_str)
    }
}

fn env_set(
    env: &mut BTreeMap<String, String>,
    platform: TerminalPlatform,
    key: &str,
    value: String,
) {
    if platform == TerminalPlatform::Windows
        && let Some(existing) = env
            .keys()
            .find(|name| name.eq_ignore_ascii_case(key))
            .cloned()
    {
        env.insert(existing, value);
        return;
    }
    env.insert(key.to_owned(), value);
}

fn env_remove(env: &mut BTreeMap<String, String>, platform: TerminalPlatform, key: &str) {
    if platform == TerminalPlatform::Windows {
        env.retain(|name, _| !name.eq_ignore_ascii_case(key));
    } else {
        env.remove(key);
    }
}

fn is_utf8_locale(value: &str) -> bool {
    let lower = value.to_ascii_lowercase().replace('-', "");
    lower.contains("utf8")
}

fn is_missing_or_c_locale(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return true;
    };
    let normalized = value.trim().to_ascii_uppercase();
    normalized.is_empty() || normalized == "C" || normalized == "POSIX"
}

fn merge_path_entries(entries: impl IntoIterator<Item = String>, separator: char) -> String {
    let mut seen = std::collections::BTreeSet::new();
    let mut merged = Vec::new();
    for value in entries {
        for entry in value.split(separator) {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                continue;
            }
            if seen.insert(trimmed.to_owned()) {
                merged.push(trimmed.to_owned());
            }
        }
    }
    merged.join(&separator.to_string())
}

pub fn resolve_terminal_env(
    platform: TerminalPlatform,
    env: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut next = env.clone();
    let inherited_utf8_locale = [
        env_get(env, platform, "LC_ALL"),
        env_get(env, platform, "LC_CTYPE"),
        env_get(env, platform, "LANG"),
    ]
    .into_iter()
    .flatten()
    .find(|value| is_utf8_locale(value))
    .map(str::to_owned);
    let fallback_locale = inherited_utf8_locale.unwrap_or_else(|| {
        if platform == TerminalPlatform::MacOs {
            "en_US.UTF-8".to_owned()
        } else {
            "C.UTF-8".to_owned()
        }
    });

    if platform == TerminalPlatform::MacOs {
        let merged = merge_path_entries(
            std::iter::once(
                env_get(env, platform, "PATH")
                    .unwrap_or_default()
                    .to_owned(),
            )
            .chain(
                DARWIN_GUI_FALLBACK_PATHS
                    .iter()
                    .map(|path| (*path).to_owned()),
            ),
            platform.path_separator(),
        );
        env_set(&mut next, platform, "PATH", merged);
    }

    let original_term = env_get(env, platform, "TERM").map(str::to_owned);
    let original_colorterm = env_get(env, platform, "COLORTERM")
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    env_set(&mut next, platform, "TERM", "xterm-256color".to_owned());
    env_set(
        &mut next,
        platform,
        "COLORTERM",
        if original_colorterm.is_empty() {
            "truecolor".to_owned()
        } else {
            original_colorterm
        },
    );
    if env_get(&next, platform, "CI").map(str::to_owned).as_deref() == Some("1")
        && original_term.as_deref() == Some("dumb")
    {
        env_remove(&mut next, platform, "CI");
    }

    if is_missing_or_c_locale(env_get(&next, platform, "LANG")) {
        env_set(&mut next, platform, "LANG", fallback_locale.clone());
    }
    if is_missing_or_c_locale(env_get(&next, platform, "LC_CTYPE")) {
        env_set(&mut next, platform, "LC_CTYPE", fallback_locale.clone());
    }
    if let Some(lc_all) = env_get(&next, platform, "LC_ALL")
        && is_missing_or_c_locale(Some(lc_all))
    {
        env_set(&mut next, platform, "LC_ALL", fallback_locale);
    }

    if platform == TerminalPlatform::Windows {
        env_set(
            &mut next,
            platform,
            "POWERSHELL_UPDATECHECK",
            "Off".to_owned(),
        );
    }
    next
}

pub fn collect_process_env() -> BTreeMap<String, String> {
    std::env::vars().collect()
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

fn is_executable_command(command: &str) -> bool {
    if command.trim().is_empty() {
        return false;
    }
    let path = Path::new(command);
    if command.contains('/') || command.contains('\\') {
        return is_executable_file(path);
    }
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| {
        if dir.as_os_str().is_empty() {
            return false;
        }
        is_executable_file(&dir.join(command))
    })
}

pub fn resolve_terminal_shell(
    platform: TerminalPlatform,
    env: &BTreeMap<String, String>,
    is_executable: &dyn Fn(&str) -> bool,
) -> Result<String, String> {
    if platform == TerminalPlatform::Windows {
        let candidates = [
            Some("pwsh.exe".to_owned()),
            Some("powershell.exe".to_owned()),
            env_get(env, platform, "ComSpec").map(str::to_owned),
            Some("cmd.exe".to_owned()),
        ];
        for candidate in candidates.into_iter().flatten() {
            if !candidate.is_empty() && is_executable(&candidate) {
                return Ok(candidate);
            }
        }
        return Err("No usable Windows shell found for terminal startup".to_owned());
    }
    let candidates = [
        env_get(env, platform, "SHELL").map(str::to_owned),
        Some("/bin/zsh".to_owned()),
        Some("/bin/bash".to_owned()),
        Some("/bin/sh".to_owned()),
    ];
    for candidate in candidates.into_iter().flatten() {
        if !candidate.is_empty() && is_executable(&candidate) {
            return Ok(candidate);
        }
    }
    Err("No usable shell found for terminal startup".to_owned())
}

pub fn resolve_terminal_cwd(
    cwd: Option<&str>,
    env: &BTreeMap<String, String>,
    platform: TerminalPlatform,
    is_dir: &dyn Fn(&str) -> bool,
) -> Result<String, String> {
    let candidates = [
        cwd.map(str::to_owned),
        env_get(env, platform, "HOME").map(str::to_owned),
        if platform == TerminalPlatform::Windows {
            env_get(env, platform, "USERPROFILE").map(str::to_owned)
        } else {
            None
        },
        Some("/".to_owned()),
    ];
    for candidate in candidates.into_iter().flatten() {
        if !candidate.is_empty() && is_dir(&candidate) {
            return Ok(candidate);
        }
    }
    Err("No usable working directory found for terminal startup".to_owned())
}

fn is_existing_directory(path: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

pub fn ansi_color(index: u8, theme: &TerminalTheme) -> u32 {
    if index < 16 {
        return theme.ansi[usize::from(index)];
    }
    if index < 232 {
        let value = u32::from(index - 16);
        let r = value / 36;
        let g = (value % 36) / 6;
        let b = value % 6;
        let component = |c: u32| if c == 0 { 0 } else { 55 + c * 40 };
        return (component(r) << 16) | (component(g) << 8) | component(b);
    }
    let gray = 8 + u32::from(index - 232) * 10;
    (gray << 16) | (gray << 8) | gray
}

pub fn resolve_terminal_color(
    color: vt100::Color,
    theme: &TerminalTheme,
    default: u32,
    bold: bool,
) -> u32 {
    match color {
        vt100::Color::Default => default,
        vt100::Color::Idx(index) => {
            let resolved = if bold && index < 8 { index + 8 } else { index };
            ansi_color(resolved, theme)
        }
        vt100::Color::Rgb(r, g, b) => (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b),
    }
}

pub fn resolve_cell_colors(
    fg: vt100::Color,
    bg: vt100::Color,
    bold: bool,
    inverse: bool,
    theme: &TerminalTheme,
) -> (u32, u32) {
    let mut foreground = resolve_terminal_color(fg, theme, theme.foreground, bold);
    let mut background = resolve_terminal_color(bg, theme, theme.background, false);
    if inverse {
        std::mem::swap(&mut foreground, &mut background);
    }
    (foreground, background)
}

pub fn build_terminal_row(
    screen: &vt100::Screen,
    row: u16,
    theme: &TerminalTheme,
    show_cursor: bool,
) -> TerminalRow {
    let (_, cols) = screen.size();
    let cols = usize::from(cols.get());
    let cursor = if show_cursor && !screen.hide_cursor() {
        Some(screen.cursor_position())
    } else {
        None
    };
    let mut text = String::new();
    let mut spans: Vec<TerminalSpan> = Vec::new();
    let mut col_to_char: Vec<Option<usize>> = vec![None; cols];
    let mut char_count = 0usize;
    let mut last_char_index = 0usize;

    for (col, slot) in col_to_char.iter_mut().enumerate() {
        let Some(cell) = screen.cell(row, col as u16) else {
            continue;
        };
        if cell.is_wide_continuation() {
            *slot = Some(last_char_index);
            continue;
        }
        let contents = cell.contents();
        let cell_text = if contents.is_empty() { " " } else { contents };
        let char_index = char_count;
        char_count += cell_text.chars().count();
        last_char_index = char_index;
        *slot = Some(char_index);

        let (mut fg, mut bg) = resolve_cell_colors(
            cell.fgcolor(),
            cell.bgcolor(),
            cell.bold(),
            cell.inverse(),
            theme,
        );
        if cursor == Some((row, col as u16)) {
            fg = theme.cursor_accent;
            bg = theme.cursor;
        }
        let style = TerminalCellStyle {
            fg,
            bg,
            bold: cell.bold(),
            dim: cell.dim(),
            italic: cell.italic(),
            underline: cell.underline(),
        };
        let start = text.len();
        text.push_str(cell_text);
        let end = text.len();
        if let Some(last) = spans.last_mut()
            && last.style == style
            && last.range.end == start
        {
            last.range.end = end;
        } else {
            spans.push(TerminalSpan {
                range: start..end,
                style,
            });
        }
    }

    TerminalRow {
        text,
        spans,
        col_to_char,
    }
}

fn trim_terminal_url_candidate(value: &str) -> String {
    let is_trailing_punctuation = |c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '?');
    let mut trimmed = value.trim_end_matches(is_trailing_punctuation).to_owned();
    loop {
        let Some(last) = trimmed.chars().last() else {
            return trimmed;
        };
        let opening = match last {
            ')' => '(',
            ']' => '[',
            '}' => '{',
            _ => return trimmed,
        };
        let closing_count = trimmed.chars().filter(|c| *c == last).count();
        let opening_count = trimmed.chars().filter(|c| *c == opening).count();
        if closing_count <= opening_count {
            return trimmed;
        }
        trimmed.pop();
        trimmed = trimmed.trim_end_matches(is_trailing_punctuation).to_owned();
    }
}

pub fn extract_http_links(text: &str) -> Vec<HttpLinkMatch> {
    let lower = text.to_ascii_lowercase();
    let chars: Vec<char> = text.chars().collect();
    let mut byte_to_char: BTreeMap<usize, usize> = BTreeMap::new();
    for (char_index, (byte_index, _)) in text.char_indices().enumerate() {
        byte_to_char.insert(byte_index, char_index);
    }
    let mut matches = Vec::new();
    let mut search_from = 0usize;
    while let Some(relative) = lower[search_from..].find("http") {
        let start_byte = search_from + relative;
        let boundary_ok = start_byte == 0
            || !chars
                .get(byte_to_char[&start_byte].saturating_sub(1))
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_');
        let rest = &lower[start_byte..];
        let scheme_len = if rest.starts_with("https://") {
            8
        } else if rest.starts_with("http://") {
            7
        } else {
            search_from = start_byte + 4;
            continue;
        };
        if !boundary_ok {
            search_from = start_byte + 4;
            continue;
        }
        let mut end_byte = start_byte + scheme_len;
        for (offset, ch) in text[start_byte + scheme_len..].char_indices() {
            if ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '\'' | '`') {
                break;
            }
            end_byte = start_byte + scheme_len + offset + ch.len_utf8();
        }
        let candidate = &text[start_byte..end_byte];
        let trimmed = trim_terminal_url_candidate(candidate);
        if !trimmed.is_empty() {
            let start = byte_to_char[&start_byte];
            let end = start + trimmed.chars().count();
            matches.push(HttpLinkMatch {
                text: trimmed,
                start,
                end,
            });
        }
        search_from = end_byte.max(start_byte + 4);
    }
    matches
}

fn row_text_without_style(screen: &vt100::Screen, row: u16) -> (String, Vec<Option<usize>>) {
    let (_, cols) = screen.size();
    let cols = usize::from(cols.get());
    let mut text = String::new();
    let mut col_to_char = vec![None; cols];
    let mut char_count = 0usize;
    let mut last_char_index = 0usize;
    for (col, slot) in col_to_char.iter_mut().enumerate() {
        let Some(cell) = screen.cell(row, col as u16) else {
            continue;
        };
        if cell.is_wide_continuation() {
            *slot = Some(last_char_index);
            continue;
        }
        let contents = cell.contents();
        let cell_text = if contents.is_empty() { " " } else { contents };
        let char_index = char_count;
        char_count += cell_text.chars().count();
        last_char_index = char_index;
        *slot = Some(char_index);
        text.push_str(cell_text);
    }
    (text, col_to_char)
}

/// 返回 `(row, col)` 处悬停/点击命中的 HTTP 链接（跨折行拼接，与旧
/// `getHttpLinksForTerminalBufferLine` 的包装行语义一致）。
pub fn terminal_link_at(screen: &vt100::Screen, row: u16, col: u16) -> Option<String> {
    let (rows_nonzero, cols_nonzero) = screen.size();
    let rows = rows_nonzero.get();
    let cols = cols_nonzero.get();
    if row >= rows || col >= cols {
        return None;
    }
    let mut start_row = row;
    while start_row > 0 && screen.row_wrapped(start_row - 1) {
        start_row -= 1;
    }
    let mut end_row = row;
    while end_row + 1 < rows && screen.row_wrapped(end_row) {
        end_row += 1;
    }
    let mut combined = String::new();
    let mut target_char = None;
    let mut row_offset = 0usize;
    for current_row in start_row..=end_row {
        let (text, col_to_char) = row_text_without_style(screen, current_row);
        if current_row == row {
            target_char = col_to_char
                .get(usize::from(col))
                .copied()
                .flatten()
                .map(|char_index| row_offset + char_index);
        }
        row_offset += text.chars().count();
        combined.push_str(&text);
    }
    let target_char = target_char?;
    extract_http_links(&combined)
        .into_iter()
        .find(|link| target_char >= link.start && target_char < link.end)
        .map(|link| link.text)
}

#[derive(Debug, Clone, Default)]
pub struct TerminalKeyInput<'a> {
    pub key: &'a str,
    pub key_char: Option<&'a str>,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub platform: bool,
    pub prefer_character_input: bool,
    pub application_cursor: bool,
}

fn modifier_parameter(shift: bool, alt: bool, ctrl: bool) -> u8 {
    1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl)
}

fn control_character(ch: char) -> Option<char> {
    match ch {
        'a'..='z' => Some(((ch as u8 - b'a') + 1) as char),
        'A'..='Z' => Some(((ch as u8 - b'A') + 1) as char),
        '@' | ' ' => Some('\0'),
        '[' => Some('\x1b'),
        '\\' => Some('\x1c'),
        ']' => Some('\x1d'),
        '^' => Some('\x1e'),
        '_' => Some('\x1f'),
        '?' => Some('\x7f'),
        _ => None,
    }
}

pub fn encode_terminal_key(input: &TerminalKeyInput<'_>) -> Option<String> {
    if input.platform {
        return None;
    }
    let key = input.key.to_ascii_lowercase();
    let modifier = modifier_parameter(input.shift, input.alt, input.ctrl);

    let special = match key.as_str() {
        "enter" | "return" => Some("\r".to_owned()),
        "tab" => Some(if input.shift {
            "\x1b[Z".to_owned()
        } else {
            "\t".to_owned()
        }),
        "backspace" => Some("\x7f".to_owned()),
        "escape" | "esc" => Some("\x1b".to_owned()),
        "delete" => Some(if modifier > 1 {
            format!("\x1b[3;{modifier}~")
        } else {
            "\x1b[3~".to_owned()
        }),
        "insert" => Some(if modifier > 1 {
            format!("\x1b[2;{modifier}~")
        } else {
            "\x1b[2~".to_owned()
        }),
        "pageup" => Some(if modifier > 1 {
            format!("\x1b[5;{modifier}~")
        } else {
            "\x1b[5~".to_owned()
        }),
        "pagedown" => Some(if modifier > 1 {
            format!("\x1b[6;{modifier}~")
        } else {
            "\x1b[6~".to_owned()
        }),
        "home" => Some(if modifier > 1 {
            format!("\x1b[1;{modifier}H")
        } else if input.application_cursor {
            "\x1bOH".to_owned()
        } else {
            "\x1b[H".to_owned()
        }),
        "end" => Some(if modifier > 1 {
            format!("\x1b[1;{modifier}F")
        } else if input.application_cursor {
            "\x1bOF".to_owned()
        } else {
            "\x1b[F".to_owned()
        }),
        "up" | "down" | "right" | "left" => {
            let letter = match key.as_str() {
                "up" => 'A',
                "down" => 'B',
                "right" => 'C',
                _ => 'D',
            };
            Some(if modifier > 1 {
                format!("\x1b[1;{modifier}{letter}")
            } else if input.application_cursor {
                format!("\x1bO{letter}")
            } else {
                format!("\x1b[{letter}")
            })
        }
        "f1" => Some("\x1bOP".to_owned()),
        "f2" => Some("\x1bOQ".to_owned()),
        "f3" => Some("\x1bOR".to_owned()),
        "f4" => Some("\x1bOS".to_owned()),
        "f5" => Some("\x1b[15~".to_owned()),
        "f6" => Some("\x1b[17~".to_owned()),
        "f7" => Some("\x1b[18~".to_owned()),
        "f8" => Some("\x1b[19~".to_owned()),
        "f9" => Some("\x1b[20~".to_owned()),
        "f10" => Some("\x1b[21~".to_owned()),
        "f11" => Some("\x1b[23~".to_owned()),
        "f12" => Some("\x1b[24~".to_owned()),
        _ => None,
    };
    if let Some(sequence) = special {
        return Some(sequence);
    }

    if input.prefer_character_input
        && let Some(text) = input.key_char.filter(|text| !text.is_empty())
    {
        return Some(text.to_owned());
    }

    if input.ctrl {
        let control_source = if key == "space" {
            Some(' ')
        } else if key.chars().count() == 1 {
            key.chars().next()
        } else {
            None
        };
        let control = control_source.and_then(control_character)?;
        let mut out = String::new();
        if input.alt {
            out.push('\x1b');
        }
        out.push(control);
        return Some(out);
    }

    let text = if let Some(key_char) = input.key_char.filter(|text| !text.is_empty()) {
        key_char.to_owned()
    } else if key == "space" {
        " ".to_owned()
    } else if key.chars().count() == 1 {
        let ch = key.chars().next()?;
        if input.shift && ch.is_ascii_lowercase() {
            ch.to_ascii_uppercase().to_string()
        } else {
            ch.to_string()
        }
    } else {
        return None;
    };

    if input.alt {
        if let Some(key_char) = input.key_char.filter(|text| !text.is_empty())
            && key_char != key
        {
            return Some(key_char.to_owned());
        }
        return Some(format!("\x1b{text}"));
    }
    Some(text)
}

pub fn format_shell_label(shell: &str) -> String {
    let last = shell
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty())
        .unwrap_or(shell);
    let trimmed = last
        .strip_suffix(".EXE")
        .or_else(|| last.strip_suffix(".exe"))
        .unwrap_or(last);
    let name = trimmed.to_ascii_lowercase();
    if name.is_empty() {
        return shell.to_owned();
    }
    if name == "powershell" || name == "pwsh" {
        return "PowerShell".to_owned();
    }
    name
}

pub fn format_tab_title(project_name: &str, index: usize) -> String {
    if index == 1 {
        project_name.to_owned()
    } else {
        format!("{project_name} {index}")
    }
}

pub fn next_terminal_index(indices: impl IntoIterator<Item = usize>) -> usize {
    let used: std::collections::BTreeSet<usize> = indices.into_iter().collect();
    let mut index = 1;
    while used.contains(&index) {
        index += 1;
    }
    index
}

pub struct TerminalTab {
    pub id: String,
    pub index: usize,
    pub workspace_key: String,
    pub cwd: String,
    pub shell: String,
    pub font_family: String,
    pub windows_pty: Option<TerminalWindowsPtyInfo>,
    parser: vt100::Parser,
    dsr_tail: Vec<u8>,
    pub cols: u16,
    pub rows: u16,
    pub scroll_offset: usize,
    pub exited: Option<i32>,
}

impl TerminalTab {
    pub fn new(
        info: &TerminalSessionInfo,
        index: usize,
        workspace_key: String,
        cols: u16,
        rows: u16,
    ) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        let parser = vt100::Parser::new(
            NonZeroU16::new(rows).unwrap_or(NonZeroU16::MIN),
            NonZeroU16::new(cols).unwrap_or(NonZeroU16::MIN),
            TERMINAL_SCROLLBACK_LIMIT,
        );
        Self {
            id: info.id.clone(),
            index,
            workspace_key,
            cwd: info.cwd.clone(),
            shell: info.shell.clone(),
            font_family: info.font_family.clone(),
            windows_pty: info.windows_pty.clone(),
            parser,
            dsr_tail: Vec::new(),
            cols,
            rows,
            scroll_offset: 0,
            exited: None,
        }
    }

    /// 处理 PTY 输出，返回本段输出中新出现的设备状态查询（`ESC[6n`）数量。
    /// 终端模拟器需要按光标位置回复 `ESC[{row};{col}R`（ConPTY 启动时依赖它）。
    pub fn process(&mut self, bytes: &[u8]) -> usize {
        const DSR_QUERY: &[u8] = b"\x1b[6n";
        self.parser.process(bytes);
        self.clamp_scroll();
        let mut combined = std::mem::take(&mut self.dsr_tail);
        combined.extend_from_slice(bytes);
        let queries = combined
            .windows(DSR_QUERY.len())
            .filter(|window| *window == DSR_QUERY)
            .count();
        let keep = combined.len().min(DSR_QUERY.len() - 1);
        self.dsr_tail = combined[combined.len() - keep..].to_vec();
        queries
    }

    pub fn dsr_response(&self) -> String {
        let (rows, cols) = self.parser.screen().size();
        let (row, col) = self.parser.screen().cursor_position();
        let row = (row.min(rows.get().saturating_sub(1)) + 1).max(1);
        let col = (col.min(cols.get().saturating_sub(1)) + 1).max(1);
        format!("\x1b[{row};{col}R")
    }

    fn clamp_scroll(&mut self) {
        let max = self.parser.screen().scrollback_len();
        if self.scroll_offset > max {
            self.scroll_offset = max;
        }
        let offset = self.scroll_offset;
        self.parser.screen_mut().set_scrollback(offset);
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> bool {
        let cols = cols.max(1);
        let rows = rows.max(1);
        if cols == self.cols && rows == self.rows {
            return false;
        }
        if let (Some(cols), Some(rows)) = (NonZeroU16::new(cols), NonZeroU16::new(rows)) {
            self.parser.set_size(rows, cols);
        }
        self.cols = cols;
        self.rows = rows;
        self.clamp_scroll();
        true
    }

    pub fn scroll_by(&mut self, lines: i32) -> bool {
        let max = self.parser.screen().scrollback_len();
        let next = (self.scroll_offset as i64 + i64::from(lines)).clamp(0, max as i64) as usize;
        if next == self.scroll_offset {
            return false;
        }
        self.scroll_offset = next;
        self.parser.screen_mut().set_scrollback(next);
        true
    }

    pub fn row(&self, row: u16, theme: &TerminalTheme) -> TerminalRow {
        let show_cursor = self.scroll_offset == 0 && self.exited.is_none();
        build_terminal_row(self.parser.screen(), row, theme, show_cursor)
    }

    pub fn link_at(&self, row: u16, col: u16) -> Option<String> {
        terminal_link_at(self.parser.screen(), row, col)
    }

    pub fn shell_label(&self) -> String {
        format_shell_label(&self.shell)
    }

    pub fn set_exited(&mut self, code: i32) {
        self.exited = Some(code);
    }

    pub fn application_cursor(&self) -> bool {
        self.parser.screen().application_cursor()
    }

    pub fn bracketed_paste(&self) -> bool {
        self.parser.screen().bracketed_paste()
    }

    pub fn visible_contents(&self) -> String {
        self.parser.screen().contents()
    }
}

struct TerminalBackend {
    cwd: String,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    killer: Mutex<Option<Box<dyn portable_pty::ChildKiller + Send + Sync>>>,
    output: Mutex<VecDeque<u8>>,
    data_pending: AtomicBool,
    reader_done: AtomicBool,
    alive: AtomicBool,
    disposed: AtomicBool,
}

fn push_bounded_output(queue: &mut VecDeque<u8>, bytes: &[u8], limit: usize) {
    queue.extend(bytes);
    if queue.len() > limit {
        let excess = queue.len() - limit;
        queue.drain(..excess);
    }
}

impl TerminalBackend {
    fn push_output(&self, bytes: &[u8]) {
        let mut queue = self.output.lock().unwrap_or_else(PoisonError::into_inner);
        push_bounded_output(&mut queue, bytes, TERMINAL_OUTPUT_BUFFER_LIMIT);
    }

    fn drain_output(&self) -> Vec<u8> {
        let mut queue = self.output.lock().unwrap_or_else(PoisonError::into_inner);
        queue.drain(..).collect()
    }

    fn has_output(&self) -> bool {
        !self
            .output
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    }
}

pub struct TerminalService {
    terminals: Mutex<BTreeMap<String, Arc<TerminalBackend>>>,
    next_id: std::sync::atomic::AtomicU64,
    events: Sender<TerminalEvent>,
    blocked: Arc<dyn Fn(&str) -> bool + Send + Sync>,
}

fn normalize_pty_size(cols: u16, rows: u16) -> (u16, u16) {
    (cols.clamp(1, 1000), rows.clamp(1, 1000))
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

impl TerminalService {
    pub fn new(
        events: Sender<TerminalEvent>,
        blocked: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    ) -> Self {
        Self {
            terminals: Mutex::new(BTreeMap::new()),
            next_id: std::sync::atomic::AtomicU64::new(0),
            events,
            blocked,
        }
    }

    pub fn create(
        &self,
        cols: u16,
        rows: u16,
        cwd: Option<&str>,
    ) -> Result<TerminalSessionInfo, String> {
        let platform = TerminalPlatform::current();
        let process_env = collect_process_env();
        let shell = resolve_terminal_shell(platform, &process_env, &is_executable_command)?;
        let cwd = resolve_terminal_cwd(cwd, &process_env, platform, &is_existing_directory)?;
        let env = resolve_terminal_env(platform, &process_env);
        if (self.blocked)(&cwd) {
            return Err("worktree.removing".to_owned());
        }
        let (cols, rows) = normalize_pty_size(cols, rows);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();
        let font_family = resolve_terminal_font_family(crate::settings::raw_json().as_ref());
        let windows_pty = resolve_terminal_windows_pty_info(platform, None);

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(pty_size(cols, rows))
            .map_err(|error| format!("Failed to allocate terminal PTY: {error}"))?;
        let mut command = CommandBuilder::new(&shell);
        for (key, value) in &env {
            command.env(key, value);
        }
        if env_get(&env, platform, "CI").is_none() {
            command.env_remove("CI");
        }
        command.cwd(&cwd);
        let mut child = pair.slave.spawn_command(command).map_err(|error| {
            format!("Failed to start terminal with shell '{shell}' in '{cwd}': {error}")
        })?;
        drop(pair.slave);

        let reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(error) => {
                let _ = child.kill();
                return Err(format!(
                    "Failed to read terminal with shell '{shell}' in '{cwd}': {error}"
                ));
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(error) => {
                let _ = child.kill();
                return Err(format!(
                    "Failed to write terminal with shell '{shell}' in '{cwd}': {error}"
                ));
            }
        };
        let killer = child.clone_killer();

        let backend = Arc::new(TerminalBackend {
            cwd: cwd.clone(),
            master: Mutex::new(Some(pair.master)),
            writer: Mutex::new(Some(writer)),
            killer: Mutex::new(Some(killer)),
            output: Mutex::new(VecDeque::new()),
            data_pending: AtomicBool::new(false),
            reader_done: AtomicBool::new(false),
            alive: AtomicBool::new(true),
            disposed: AtomicBool::new(false),
        });
        self.terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.clone(), backend.clone());

        let events = self.events.clone();
        let reader_backend = backend.clone();
        let reader_id = id.clone();
        let _ = std::thread::Builder::new()
            .name("nibi-terminal-reader".to_owned())
            .spawn(move || {
                let mut reader = reader;
                let mut buffer = [0u8; 8192];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(read) => {
                            reader_backend.push_output(&buffer[..read]);
                            if !reader_backend.data_pending.swap(true, Ordering::AcqRel)
                                && events
                                    .try_send(TerminalEvent::Data(reader_id.clone()))
                                    .is_err()
                            {
                                break;
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                reader_backend.reader_done.store(true, Ordering::Release);
            });

        let events = self.events.clone();
        let wait_backend = backend.clone();
        let wait_id = id.clone();
        let _ = std::thread::Builder::new()
            .name("nibi-terminal-wait".to_owned())
            .spawn(move || {
                let code = child
                    .wait()
                    .map(|status| status.exit_code() as i32)
                    .unwrap_or(1);
                wait_backend.alive.store(false, Ordering::Release);
                // 先给读取线程一个短时间窗口把退出前的尾部输出读完，保证 Data 事件先于 Exit 入队；
                // Windows ConPTY 的读取端可能直到 master 释放才 EOF，因此使用有界等待。
                let drain_deadline = Instant::now() + Duration::from_millis(100);
                while !wait_backend.reader_done.load(Ordering::Acquire)
                    && Instant::now() < drain_deadline
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                if !wait_backend.disposed.load(Ordering::Acquire) {
                    let _ = events.try_send(TerminalEvent::Exit { id: wait_id, code });
                }
            });

        Ok(TerminalSessionInfo {
            id,
            shell,
            cwd,
            font_family,
            windows_pty,
        })
    }

    pub fn write(&self, id: &str, data: &str) -> Result<(), String> {
        let backend = self.backend(id)?;
        if !backend.alive.load(Ordering::Acquire) {
            return Err(format!("Terminal has exited: {id}"));
        }
        let mut guard = backend
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(writer) = guard.as_mut() else {
            return Err(format!("Terminal writer unavailable: {id}"));
        };
        writer
            .write_all(data.as_bytes())
            .and_then(|_| writer.flush())
            .map_err(|error| format!("Terminal write failed: {error}"))
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<(), String> {
        let backend = self.backend(id)?;
        if !backend.alive.load(Ordering::Acquire) {
            return Err(format!("Terminal has exited: {id}"));
        }
        let (cols, rows) = normalize_pty_size(cols, rows);
        let guard = backend
            .master
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(master) = guard.as_ref() else {
            return Err(format!("Terminal master unavailable: {id}"));
        };
        master
            .resize(pty_size(cols, rows))
            .map_err(|error| format!("Terminal resize failed: {error}"))
    }

    pub fn dispose(&self, id: &str) {
        let backend = {
            let mut terminals = self
                .terminals
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            terminals.remove(id)
        };
        let Some(backend) = backend else {
            return;
        };
        backend.disposed.store(true, Ordering::Release);
        backend.alive.store(false, Ordering::Release);
        if let Some(mut killer) = backend
            .killer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = killer.kill();
        }
        backend
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        backend
            .master
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    pub fn drain_output(&self, id: &str) -> Vec<u8> {
        let Ok(backend) = self.backend(id) else {
            return Vec::new();
        };
        loop {
            let bytes = backend.drain_output();
            backend.data_pending.store(false, Ordering::Release);
            let has_more = backend.has_output();
            if !bytes.is_empty() {
                if has_more && !backend.data_pending.swap(true, Ordering::AcqRel) {
                    let _ = self.events.try_send(TerminalEvent::Data(id.to_owned()));
                }
                return bytes;
            }
            if !has_more {
                return bytes;
            }
        }
    }

    pub fn list_ids_under_path(&self, path: &str) -> Vec<String> {
        let root = Path::new(path);
        self.terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(_, backend)| {
                backend.alive.load(Ordering::Acquire)
                    && is_path_inside_resolved(root, Path::new(&backend.cwd))
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub fn has_terminals_under_path(&self, path: &str) -> bool {
        !self.list_ids_under_path(path).is_empty()
    }

    pub fn dispose_all(&self) {
        let ids: Vec<String> = self
            .terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        for id in ids {
            self.dispose(&id);
        }
    }

    fn backend(&self, id: &str) -> Result<Arc<TerminalBackend>, String> {
        self.terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
            .ok_or_else(|| format!("Terminal not found: {id}"))
    }
}

impl Drop for TerminalService {
    fn drop(&mut self) {
        self.dispose_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn theme_colors_follow_app_theme_and_ansi_palette() {
        let light = TerminalTheme::for_theme(ThemeKind::Light);
        let mist = TerminalTheme::for_theme(ThemeKind::Mist);
        let dark = TerminalTheme::for_theme(ThemeKind::Dark);
        let obsidian = TerminalTheme::for_theme(ThemeKind::Obsidian);
        assert_eq!(light, mist);
        assert_eq!(dark, obsidian);
        assert_eq!(light.background, 0x1c1a17);
        assert_eq!(dark.background, 0x131210);
        assert_eq!(ansi_color(1, &light), 0xe08372);
        assert_eq!(ansi_color(9, &dark), 0xe89a8c);
        // 16..232 颜色立方体与 232..256 灰阶
        assert_eq!(ansi_color(16, &light), 0x000000);
        assert_eq!(ansi_color(196, &light), 0xff0000);
        assert_eq!(ansi_color(231, &light), 0xffffff);
        assert_eq!(ansi_color(232, &light), 0x080808);
        assert_eq!(ansi_color(255, &light), 0xeeeeee);

        let (fg, bg) = resolve_cell_colors(
            vt100::Color::Idx(1),
            vt100::Color::Default,
            false,
            false,
            &light,
        );
        assert_eq!((fg, bg), (0xe08372, 0x1c1a17));
        let (fg, bg) = resolve_cell_colors(
            vt100::Color::Idx(1),
            vt100::Color::Idx(4),
            true,
            true,
            &light,
        );
        assert_eq!((fg, bg), (light.ansi[4], light.ansi[9]));
        let (fg, bg) = resolve_cell_colors(
            vt100::Color::Rgb(1, 2, 3),
            vt100::Color::Rgb(4, 5, 6),
            false,
            false,
            &dark,
        );
        assert_eq!((fg, bg), (0x010203, 0x040506));
    }

    #[test]
    fn terminal_env_matches_node_rules() {
        let base = env(&[
            ("PATH", "/usr/bin:/bin"),
            ("TERM", "dumb"),
            ("CI", "1"),
            ("LANG", "C"),
            ("LC_ALL", "POSIX"),
            ("COLORTERM", "  "),
        ]);
        let resolved = resolve_terminal_env(TerminalPlatform::MacOs, &base);
        assert_eq!(resolved["TERM"], "xterm-256color");
        assert_eq!(resolved["COLORTERM"], "truecolor");
        assert!(!resolved.contains_key("CI"));
        assert_eq!(resolved["LANG"], "en_US.UTF-8");
        assert_eq!(resolved["LC_CTYPE"], "en_US.UTF-8");
        assert_eq!(resolved["LC_ALL"], "en_US.UTF-8");
        let path = &resolved["PATH"];
        assert!(path.starts_with("/usr/bin:/bin:/opt/homebrew/bin:/opt/homebrew/sbin"));
        assert!(path.ends_with("/usr/sbin:/sbin"));
        assert_eq!(path.matches("/usr/bin").count(), 1);

        let base = env(&[
            ("TERM", "xterm"),
            ("CI", "1"),
            ("LANG", "zh_CN.UTF-8"),
            ("LC_CTYPE", "C"),
        ]);
        let resolved = resolve_terminal_env(TerminalPlatform::Unix, &base);
        assert_eq!(resolved.get("CI").map(String::as_str), Some("1"));
        assert_eq!(resolved["LANG"], "zh_CN.UTF-8");
        assert_eq!(resolved["LC_CTYPE"], "zh_CN.UTF-8");
        assert!(!resolved.contains_key("LC_ALL"));
        assert_eq!(resolved["TERM"], "xterm-256color");
        assert_eq!(resolved["COLORTERM"], "truecolor");

        let base = env(&[("Path", "C:\\Windows"), ("ComSpec", "C:\\Windows\\cmd.exe")]);
        let resolved = resolve_terminal_env(TerminalPlatform::Windows, &base);
        assert_eq!(resolved["POWERSHELL_UPDATECHECK"], "Off");
        assert_eq!(resolved["Path"], "C:\\Windows");
        assert_eq!(resolved["LANG"], "C.UTF-8");
        assert_eq!(resolved["LC_CTYPE"], "C.UTF-8");
    }

    #[test]
    fn shell_and_cwd_resolution_fall_back_in_order() {
        let windows = env(&[("ComSpec", "C:\\Windows\\cmd.exe")]);
        let resolved = resolve_terminal_shell(TerminalPlatform::Windows, &windows, &|cmd| {
            cmd == "powershell.exe" || cmd == "C:\\Windows\\cmd.exe"
        })
        .expect("windows shell");
        assert_eq!(resolved, "powershell.exe");
        let resolved = resolve_terminal_shell(TerminalPlatform::Windows, &windows, &|cmd| {
            cmd == "C:\\Windows\\cmd.exe"
        })
        .expect("comspec");
        assert_eq!(resolved, "C:\\Windows\\cmd.exe");
        assert!(resolve_terminal_shell(TerminalPlatform::Windows, &windows, &|_| false).is_err());

        let unix = env(&[("SHELL", "/usr/bin/fish")]);
        let resolved = resolve_terminal_shell(TerminalPlatform::Unix, &unix, &|cmd| {
            cmd == "/bin/bash" || cmd == "/usr/bin/fish"
        })
        .expect("unix shell");
        assert_eq!(resolved, "/usr/bin/fish");
        let resolved =
            resolve_terminal_shell(TerminalPlatform::Unix, &unix, &|cmd| cmd == "/bin/bash")
                .expect("fallback shell");
        assert_eq!(resolved, "/bin/bash");
        assert!(resolve_terminal_shell(TerminalPlatform::Unix, &unix, &|_| false).is_err());

        let base = env(&[("HOME", "/home/nibi")]);
        let cwd = resolve_terminal_cwd(
            Some("/missing/workspace"),
            &base,
            TerminalPlatform::Unix,
            &|dir| dir == "/home/nibi",
        )
        .expect("fallback home");
        assert_eq!(cwd, "/home/nibi");
        assert_eq!(
            resolve_terminal_cwd(
                Some("/workspace"),
                &base,
                TerminalPlatform::Unix,
                &|dir| dir == "/workspace" || dir == "/",
            )
            .expect("cwd"),
            "/workspace"
        );
        assert_eq!(
            resolve_terminal_cwd(None, &env(&[]), TerminalPlatform::Unix, &|dir| dir == "/")
                .expect("root"),
            "/"
        );
        assert!(resolve_terminal_cwd(None, &env(&[]), TerminalPlatform::Unix, &|_| false).is_err());
    }

    #[test]
    fn terminal_font_family_and_windows_versions() {
        assert_eq!(
            resolve_terminal_font_family(None),
            DEFAULT_TERMINAL_FONT_FAMILY
        );
        let settings = serde_json::json!({"terminalFontFamily": "Fira Code, Menlo"});
        let family = resolve_terminal_font_family(Some(&settings));
        assert!(family.starts_with("Fira Code, Menlo, SFMono-Regular"));
        assert!(family.ends_with("monospace"));
        assert_eq!(family.matches("Menlo").count(), 1);
        let settings = serde_json::json!({"terminalFontFamily": "  "});
        assert_eq!(
            resolve_terminal_font_family(Some(&settings)),
            DEFAULT_TERMINAL_FONT_FAMILY
        );

        assert_eq!(parse_windows_build_number("10.0.19045"), Some(19045));
        assert_eq!(parse_windows_build_number("10.0"), None);
        assert_eq!(parse_windows_build_number("10.0.x"), None);
        let info = resolve_terminal_windows_pty_info(TerminalPlatform::Windows, Some("10.0.22631"))
            .expect("windows pty");
        assert_eq!(info.backend, "conpty");
        assert_eq!(info.build_number, Some(22631));
        assert!(
            resolve_terminal_windows_pty_info(TerminalPlatform::Unix, Some("10.0.1")).is_none()
        );
    }

    #[test]
    fn http_links_trim_punctuation_and_balance_brackets() {
        let links = extract_http_links(
            "打开 https://example.com/path). 再看 (https://en.wikipedia.org/wiki/Foo_(bar)) HTTP://EXAMPLE.COM/x?y=1!",
        );
        let texts: Vec<&str> = links.iter().map(|link| link.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "https://example.com/path",
                "https://en.wikipedia.org/wiki/Foo_(bar)",
                "HTTP://EXAMPLE.COM/x?y=1",
            ]
        );
        assert_eq!((links[0].start, links[0].end), (3, 27));

        let links = extract_http_links(
            "xhttps://ignored.example https://ok.example/a, https://ok.example/b;",
        );
        assert_eq!(
            links
                .iter()
                .map(|link| link.text.as_str())
                .collect::<Vec<_>>(),
            vec!["https://ok.example/a", "https://ok.example/b"]
        );
        assert!(extract_http_links("no links here http:/broken").is_empty());
    }

    #[test]
    fn key_encoding_covers_special_and_modified_keys() {
        fn key(key: &str) -> TerminalKeyInput<'_> {
            TerminalKeyInput {
                key,
                ..Default::default()
            }
        }
        assert_eq!(encode_terminal_key(&key("enter")).as_deref(), Some("\r"));
        assert_eq!(encode_terminal_key(&key("tab")).as_deref(), Some("\t"));
        assert_eq!(
            encode_terminal_key(&TerminalKeyInput {
                shift: true,
                ..key("tab")
            })
            .as_deref(),
            Some("\x1b[Z")
        );
        assert_eq!(
            encode_terminal_key(&key("backspace")).as_deref(),
            Some("\x7f")
        );
        assert_eq!(encode_terminal_key(&key("escape")).as_deref(), Some("\x1b"));
        assert_eq!(encode_terminal_key(&key("up")).as_deref(), Some("\x1b[A"));
        assert_eq!(
            encode_terminal_key(&TerminalKeyInput {
                application_cursor: true,
                ..key("up")
            })
            .as_deref(),
            Some("\x1bOA")
        );
        assert_eq!(
            encode_terminal_key(&TerminalKeyInput {
                ctrl: true,
                ..key("up")
            })
            .as_deref(),
            Some("\x1b[1;5A")
        );
        assert_eq!(
            encode_terminal_key(&key("pageup")).as_deref(),
            Some("\x1b[5~")
        );
        assert_eq!(
            encode_terminal_key(&key("delete")).as_deref(),
            Some("\x1b[3~")
        );
        assert_eq!(encode_terminal_key(&key("f1")).as_deref(), Some("\x1bOP"));
        assert_eq!(
            encode_terminal_key(&key("f12")).as_deref(),
            Some("\x1b[24~")
        );

        assert_eq!(
            encode_terminal_key(&TerminalKeyInput {
                ctrl: true,
                ..key("c")
            })
            .as_deref(),
            Some("\x03")
        );
        assert_eq!(
            encode_terminal_key(&TerminalKeyInput {
                ctrl: true,
                alt: true,
                ..key("d")
            })
            .as_deref(),
            Some("\x1b\x04")
        );
        assert_eq!(
            encode_terminal_key(&TerminalKeyInput {
                key_char: Some("ß"),
                alt: true,
                ..key("s")
            })
            .as_deref(),
            Some("ß")
        );
        assert_eq!(
            encode_terminal_key(&TerminalKeyInput {
                alt: true,
                ..key("x")
            })
            .as_deref(),
            Some("\x1bx")
        );
        assert_eq!(
            encode_terminal_key(&TerminalKeyInput {
                key_char: Some("A"),
                shift: true,
                ..key("a")
            })
            .as_deref(),
            Some("A")
        );
        assert_eq!(
            encode_terminal_key(&TerminalKeyInput {
                shift: true,
                ..key("a")
            })
            .as_deref(),
            Some("A")
        );
        assert_eq!(
            encode_terminal_key(&TerminalKeyInput {
                key_char: Some("€"),
                ctrl: true,
                alt: true,
                prefer_character_input: true,
                ..key("e")
            })
            .as_deref(),
            Some("€")
        );
        assert_eq!(
            encode_terminal_key(&TerminalKeyInput {
                platform: true,
                ..key("v")
            }),
            None
        );
    }

    #[test]
    fn vt100_tab_tracks_colors_cursor_scrollback_and_links() {
        let info = TerminalSessionInfo {
            id: "0".to_owned(),
            shell: "/bin/zsh".to_owned(),
            cwd: "/tmp".to_owned(),
            font_family: DEFAULT_TERMINAL_FONT_FAMILY.to_owned(),
            windows_pty: None,
        };
        let theme = TerminalTheme::for_theme(ThemeKind::Light);
        let mut tab = TerminalTab::new(&info, 1, "/tmp".to_owned(), 40, 3);
        assert_eq!(tab.dsr_response(), "\x1b[1;1R");
        assert_eq!(tab.process(b"\x1b[6"), 0);
        assert_eq!(
            tab.process(b"n\x1b[31mred\x1b[0m https://example.com/x\r\nline2"),
            1
        );
        assert_eq!(tab.process(b"\x1b[6n"), 1);
        assert_eq!(tab.process(b"\x1b[6n\x1b[6n"), 2);
        let mut dsr_tab = TerminalTab::new(&info, 1, "/tmp".to_owned(), 20, 3);
        assert_eq!(dsr_tab.process(b"\x1b[6n"), 1);
        assert_eq!(dsr_tab.dsr_response(), "\x1b[1;1R");
        let row0 = tab.row(0, &theme);
        assert!(row0.text.starts_with("red https://example.com/x"));
        let red = &row0.spans[0];
        assert_eq!(red.range, 0..3);
        assert_eq!(red.style.fg, theme.ansi[1]);
        let row1 = tab.row(1, &theme);
        assert!(row1.text.starts_with("line2"));
        // 光标在 line2 末尾，显示为 cursor 背景色
        let cursor_col = row1.text.chars().take_while(|c| *c != ' ').count();
        let cursor_span = row1
            .spans
            .iter()
            .find(|span| row1.col_to_char[5] == Some(cursor_col) && span.style.bg == theme.cursor);
        assert!(cursor_span.is_some());

        let screen = tab.parser.screen();
        let link_col = row0.text.find("https").expect("url") as u16;
        assert_eq!(
            terminal_link_at(screen, 0, link_col).as_deref(),
            Some("https://example.com/x")
        );
        assert_eq!(terminal_link_at(screen, 0, 0), None);

        tab.resize(20, 3);
        assert_eq!((tab.cols, tab.rows), (20, 3));
        tab.scroll_by(5);
        assert_eq!(tab.scroll_offset, 0);

        let mut scroll_tab = TerminalTab::new(&info, 1, "/tmp".to_owned(), 20, 2);
        for index in 0..10 {
            scroll_tab.process(format!("line{index}\r\n").as_bytes());
        }
        assert!(scroll_tab.parser.screen().scrollback_len() > 0);
        assert!(scroll_tab.scroll_by(2));
        assert_eq!(scroll_tab.scroll_offset, 2);
        let scrolled_row = scroll_tab.row(0, &theme);
        assert!(scrolled_row.text.contains("line6") || scrolled_row.text.contains("line7"));
        assert!(scroll_tab.scroll_by(100));
        assert_eq!(
            scroll_tab.scroll_offset,
            scroll_tab.parser.screen().scrollback_len()
        );
        assert!(scroll_tab.scroll_by(-1000));
        assert_eq!(scroll_tab.scroll_offset, 0);

        assert_eq!(
            format_shell_label("C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"),
            "PowerShell"
        );
        assert_eq!(format_shell_label("/opt/homebrew/bin/pwsh"), "PowerShell");
        assert_eq!(format_shell_label("/bin/zsh"), "zsh");
        assert_eq!(format_tab_title("NIBI-Client", 1), "NIBI-Client");
        assert_eq!(format_tab_title("NIBI-Client", 3), "NIBI-Client 3");
        assert_eq!(next_terminal_index([1, 3]), 2);
        assert_eq!(next_terminal_index([1, 2]), 3);
        assert_eq!(next_terminal_index(std::iter::empty()), 1);
    }

    #[test]
    fn output_buffer_is_bounded_by_dropping_oldest_bytes() {
        let mut queue = VecDeque::new();
        push_bounded_output(&mut queue, b"hello", 10);
        assert_eq!(queue.iter().copied().collect::<Vec<_>>(), b"hello");
        push_bounded_output(&mut queue, b" world!", 10);
        assert_eq!(queue.len(), 10);
        assert_eq!(queue.iter().copied().collect::<Vec<_>>(), b"llo world!");
    }

    #[test]
    fn pty_service_spawns_writes_resizes_exits_and_lists_by_cwd() {
        let (tx, rx) = smol::channel::unbounded();
        let service = TerminalService::new(tx, Arc::new(|_| false));
        let unique = format!(
            "nibi-terminal-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        let child_dir = root.join("sub");
        let sibling_dir = root.join("sibling");
        std::fs::create_dir_all(&child_dir).expect("child dir");
        std::fs::create_dir_all(&sibling_dir).expect("sibling dir");
        let root_text = root.to_string_lossy().into_owned();
        let child_text = child_dir.to_string_lossy().into_owned();
        let sibling_text = sibling_dir.to_string_lossy().into_owned();

        let info = service
            .create(80, 24, Some(&child_text))
            .expect("create terminal");
        assert_eq!(info.cwd, child_text);
        assert!(!info.shell.is_empty());
        assert!(!info.font_family.is_empty());
        assert_eq!(
            service.list_ids_under_path(&root_text),
            vec![info.id.clone()]
        );
        assert_eq!(
            service.list_ids_under_path(&child_text),
            vec![info.id.clone()]
        );
        assert!(service.list_ids_under_path(&sibling_text).is_empty());
        assert!(service.has_terminals_under_path(&root_text));
        assert!(!service.has_terminals_under_path(&sibling_text));

        // 原因：Windows GitHub Actions 运行器默认使用 pwsh.exe 7.6.11，冷启动期间在 PSReadLine
        // 进入交互读取循环前会发出 `\x1b[6n` 光标位置查询（DSR）与 `\x1b[?9001h` Win32 输入模式，
        // 过早写入的 `echo NIBI_PTY_TEST\r` 会被吞掉或延迟；且原退出循环重置了缓冲却未重置
        // `answered_dsr`，导致后续 DSR 查询不再应答。
        // 修复：先执行启动静默等待（最长 3s 或首块输出后停顿 250ms），跨阶段复用同一个 `collected`
        // 与 `answered_dsr` 应答所有 `\x1b[6n`；回显阶段放宽至 25s 并每 3s 重试一次命令；
        // 退出阶段放宽至 20s 并按需重试 `exit\r`。
        let mut collected = Vec::new();
        let mut answered_dsr = 0usize;
        let mut drain_and_answer_dsr = |service: &TerminalService, id: &str| -> (usize, String) {
            let chunk = service.drain_output(id);
            let chunk_len = chunk.len();
            if chunk_len > 0 {
                collected.extend_from_slice(&chunk);
            }
            let text = String::from_utf8_lossy(&collected).into_owned();
            let queries = text.matches("\x1b[6n").count();
            while answered_dsr < queries {
                let _ = service.write(id, "\x1b[1;1R");
                answered_dsr += 1;
            }
            (chunk_len, text)
        };

        let settle_started = std::time::Instant::now();
        let mut saw_output = false;
        let mut last_output_at = settle_started;
        while settle_started.elapsed() < std::time::Duration::from_secs(3) {
            while rx.try_recv().is_ok() {}
            let (chunk_len, _) = drain_and_answer_dsr(&service, &info.id);
            if chunk_len > 0 {
                saw_output = true;
                last_output_at = std::time::Instant::now();
            } else if saw_output
                && last_output_at.elapsed() >= std::time::Duration::from_millis(250)
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }

        service
            .write(&info.id, "echo NIBI_PTY_TEST\r")
            .expect("write");
        let started = std::time::Instant::now();
        let mut last_echo_sent = started;
        let mut last_text = String::new();
        while started.elapsed() < std::time::Duration::from_secs(25) {
            while rx.try_recv().is_ok() {}
            let (_, text) = drain_and_answer_dsr(&service, &info.id);
            let found = text.contains("NIBI_PTY_TEST");
            last_text = text;
            if found {
                break;
            }
            if last_echo_sent.elapsed() >= std::time::Duration::from_secs(3) {
                let _ = service.write(&info.id, "echo NIBI_PTY_TEST\r");
                last_echo_sent = std::time::Instant::now();
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        assert!(
            last_text.contains("NIBI_PTY_TEST"),
            "terminal output did not contain echoed marker: {last_text}"
        );

        service.resize(&info.id, 100, 30).expect("resize");
        service.write(&info.id, "exit\r").expect("exit write");
        let started = std::time::Instant::now();
        let mut last_exit_sent = started;
        let mut exit_code = None;
        while started.elapsed() < std::time::Duration::from_secs(20) {
            let _ = drain_and_answer_dsr(&service, &info.id);
            loop {
                match rx.try_recv() {
                    Ok(TerminalEvent::Exit { code, .. }) => {
                        exit_code = Some(code);
                        break;
                    }
                    Ok(TerminalEvent::Data(_)) => continue,
                    Err(_) => break,
                }
            }
            if exit_code.is_some() {
                break;
            }
            if last_exit_sent.elapsed() >= std::time::Duration::from_secs(3) {
                let _ = service.write(&info.id, "exit\r");
                last_exit_sent = std::time::Instant::now();
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(exit_code.is_some(), "terminal did not emit exit event");
        assert!(!service.has_terminals_under_path(&root_text));
        let _ = service.drain_output(&info.id);
        service.dispose(&info.id);
        assert!(service.write(&info.id, "x").is_err());
        service.dispose_all();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pty_service_rejects_blocked_cwd_without_spawning() {
        let (tx, _rx) = smol::channel::unbounded();
        let service = TerminalService::new(tx, Arc::new(|cwd| cwd.ends_with("blocked")));
        let cwd = std::env::temp_dir().join(format!("nibi-blocked-{}", std::process::id()));
        std::fs::create_dir_all(&cwd).expect("cwd");
        let blocked = cwd.join("blocked");
        std::fs::create_dir_all(&blocked).expect("blocked cwd");
        assert_eq!(
            service
                .create(80, 24, Some(&blocked.to_string_lossy()))
                .expect_err("blocked terminal"),
            "worktree.removing"
        );
        assert!(
            service
                .list_ids_under_path(&cwd.to_string_lossy())
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&cwd);
    }
}
