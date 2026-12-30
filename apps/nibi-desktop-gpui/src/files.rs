//! 工作区文件面板：目录浏览、文件操作、搜索、基础预览与本地文件链接解析（W1-10）。

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{HighlightStyle, Image, ImageFormat};
use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::attachments::AttachmentPreview;
use crate::documents::{
    DocumentKind, MAX_DOCUMENT_PREVIEW_BYTES, media_preview_format, preview_document_bytes,
};
use crate::model::format_attachment_bytes;

/// 文本/文档预览读取上限（对齐旧桌面 512 KiB 文本边界）。
pub const MAX_TEXT_PREVIEW_BYTES: u64 = 512 * 1024;
pub const MAX_IMAGE_PREVIEW_BYTES: u64 = 16 * 1024 * 1024;
pub const WORKSPACE_SEARCH_LIMIT: usize = 1000;
const WORKSPACE_SEARCH_MAX_DEPTH: usize = 32;

const BUILTIN_IGNORE_LINES: &[&str] = &[
    ".git/",
    ".hg/",
    ".svn/",
    "node_modules/",
    "bower_components/",
    "jspm_packages/",
    "__pycache__/",
    "site-packages/",
    "venv/",
    "coverage/",
    "htmlcov/",
    "lcov-report/",
    "cmakefiles/",
    "cmake-build-*/",
    "bazel-*/",
    "pods/",
    "deriveddata/",
    "storybook-static/",
    "playwright-report/",
    "test-results/",
    "allure-results/",
    "allure-report/",
    "cdk.out/",
    "*.egg-info/",
    "*.dist-info/",
    "eggs/",
    "pip-wheel-metadata/",
    "wheels/",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size_bytes: u64,
}

impl FileEntry {
    #[allow(dead_code)]
    pub fn size_label(&self) -> String {
        if self.is_dir {
            "目录".to_owned()
        } else {
            format_attachment_bytes(self.size_bytes)
        }
    }
}

pub fn is_within_root(path: &Path, root: &Path) -> bool {
    let (Ok(root), Ok(path)) = (fs::canonicalize(root), fs::canonicalize(path)) else {
        return false;
    };
    path.starts_with(root)
}

fn canonical_root(root: &Path) -> Result<PathBuf, String> {
    fs::canonicalize(root).map_err(|error| format!("读取工作区失败：{error}"))
}

/// 解析一个可能尚不存在的目标的父目录，确认父目录真实位于工作区内。
/// 返回规范化的父目录；文件名本身由调用方校验（不允许分隔符或 `..`）。
fn canonical_parent_within_root(path: &Path, root: &Path) -> Result<PathBuf, String> {
    let root_canon = canonical_root(root)?;
    let Some(name) = path.file_name() else {
        return Err("文件名不能为空。".to_owned());
    };
    if name.is_empty() {
        return Err("文件名不能为空。".to_owned());
    }
    let parent = path.parent().ok_or_else(|| "缺少父目录。".to_owned())?;
    let parent_canon =
        fs::canonicalize(parent).map_err(|error| format!("读取目录失败：{error}"))?;
    if !parent_canon.starts_with(&root_canon) {
        return Err("路径不在当前工作区内。".to_owned());
    }
    Ok(parent_canon)
}

pub fn list_directory(dir: &Path, root: &Path) -> Result<Vec<FileEntry>, String> {
    let root_canon = canonical_root(root)?;
    let dir_canon = fs::canonicalize(dir).map_err(|error| format!("读取目录失败：{error}"))?;
    if !dir_canon.starts_with(&root_canon) {
        return Err("路径不在当前工作区内。".to_owned());
    }
    let read_dir = fs::read_dir(&dir_canon).map_err(|error| format!("读取目录失败：{error}"))?;
    let mut entries = Vec::new();
    for item in read_dir.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if name.is_empty() {
            continue;
        }
        let path = item.path();
        let Ok(file_type) = item.file_type() else {
            continue;
        };
        let metadata = if file_type.is_symlink() {
            if !is_within_root(&path, root) {
                continue;
            }
            match fs::metadata(&path) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            }
        } else {
            match item.metadata() {
                Ok(metadata) => metadata,
                Err(_) => continue,
            }
        };
        let is_dir = metadata.is_dir();
        entries.push(FileEntry {
            name,
            path,
            is_dir,
            size_bytes: if is_dir { 0 } else { metadata.len() },
        });
    }
    entries.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(entries)
}

#[allow(dead_code)]
pub fn parent_directory(dir: &Path, root: &Path) -> Option<PathBuf> {
    let root_canon = canonical_root(root).ok()?;
    let dir_canon = fs::canonicalize(dir).ok()?;
    if !dir_canon.starts_with(&root_canon) || dir_canon == root_canon {
        return None;
    }
    dir_canon
        .parent()
        .filter(|parent| parent.starts_with(&root_canon))
        .map(Path::to_path_buf)
}

fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

pub fn relative_label(path: &Path, root: &Path) -> String {
    if let Ok(relative) = path.strip_prefix(root) {
        return if relative.as_os_str().is_empty() {
            ".".to_owned()
        } else {
            relative.to_string_lossy().replace('\\', "/")
        };
    }
    let path_plain = strip_verbatim_prefix(path);
    let root_plain = strip_verbatim_prefix(root);
    if let Ok(relative) = path_plain.strip_prefix(&root_plain) {
        return if relative.as_os_str().is_empty() {
            ".".to_owned()
        } else {
            relative.to_string_lossy().replace('\\', "/")
        };
    }
    let root_canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let path_canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    match path_canon.strip_prefix(&root_canon) {
        Ok(relative) if relative.as_os_str().is_empty() => ".".to_owned(),
        Ok(relative) => relative.to_string_lossy().replace('\\', "/"),
        Err(_) => path_canon.display().to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceMentionFile {
    pub relative: String,
    pub is_dir: bool,
}

fn validate_new_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("文件名不能为空。".to_owned());
    }
    if name == "." || name == ".." {
        return Err("文件名无效。".to_owned());
    }
    if name.chars().any(|character| {
        character == '/' || character == '\\' || character == '\0' || character.is_control()
    }) {
        return Err("文件名不能包含路径分隔符或控制字符。".to_owned());
    }
    Ok(name)
}

/// 重命名工作区内的文件或目录（不跟随符号链接，不覆盖已有目标）。
pub fn rename_path(path: &Path, new_name: &str, root: &Path) -> Result<PathBuf, String> {
    let new_name = validate_new_name(new_name)?;
    let root_canon = canonical_root(root)?;
    let parent_canon = canonical_parent_within_root(path, root)?;
    let source = parent_canon.join(
        path.file_name()
            .ok_or_else(|| "文件名不能为空。".to_owned())?,
    );
    let metadata =
        fs::symlink_metadata(&source).map_err(|error| format!("读取文件信息失败：{error}"))?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        let source_canon =
            fs::canonicalize(&source).map_err(|error| format!("读取文件失败：{error}"))?;
        if source_canon == root_canon {
            return Err("不能重命名工作区根目录。".to_owned());
        }
    }
    if !parent_canon.starts_with(&root_canon) {
        return Err("路径不在当前工作区内。".to_owned());
    }
    let target = parent_canon.join(new_name);
    if fs::symlink_metadata(&target).is_ok() {
        return Err("目标名称已存在。".to_owned());
    }
    fs::rename(&source, &target).map_err(|error| format!("重命名失败：{error}"))?;
    Ok(target)
}

/// 删除工作区内的文件或目录（不跟随符号链接；拒绝删除工作区根）。
pub fn delete_path(path: &Path, root: &Path) -> Result<(), String> {
    let root_canon = canonical_root(root)?;
    let parent_canon = canonical_parent_within_root(path, root)?;
    let source = parent_canon.join(
        path.file_name()
            .ok_or_else(|| "文件名不能为空。".to_owned())?,
    );
    let metadata =
        fs::symlink_metadata(&source).map_err(|error| format!("读取文件信息失败：{error}"))?;
    if !parent_canon.starts_with(&root_canon) {
        return Err("路径不在当前工作区内。".to_owned());
    }
    if !metadata.file_type().is_symlink() {
        let canonical =
            fs::canonicalize(&source).map_err(|error| format!("读取文件失败：{error}"))?;
        if canonical == root_canon {
            return Err("不能删除工作区根目录。".to_owned());
        }
    }
    if metadata.file_type().is_symlink() {
        #[cfg(windows)]
        {
            if metadata.is_dir() {
                return fs::remove_dir(&source).map_err(|error| format!("删除失败：{error}"));
            }
        }
        return fs::remove_file(&source).map_err(|error| format!("删除失败：{error}"));
    }
    if metadata.is_dir() {
        fs::remove_dir_all(&source).map_err(|error| format!("删除目录失败：{error}"))
    } else {
        fs::remove_file(&source).map_err(|error| format!("删除文件失败：{error}"))
    }
}

fn build_ignore_matcher(root: &Path) -> Gitignore {
    let root_canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut builder = GitignoreBuilder::new(&root_canon);
    let nibiignore = root_canon.join(".nibiignore");
    let gitignore = root_canon.join(".gitignore");
    let mut added_any = false;
    if let Ok(content) = fs::read_to_string(&nibiignore) {
        for line in content.lines() {
            let _ = builder.add_line(None, line);
        }
        added_any = true;
    } else if let Ok(content) = fs::read_to_string(&gitignore) {
        for line in content.lines() {
            let _ = builder.add_line(None, line);
        }
        added_any = true;
    }
    if !added_any || !nibiignore.exists() {
        for line in BUILTIN_IGNORE_LINES {
            let _ = builder.add_line(None, line);
        }
    }
    builder.build().unwrap_or_else(|_| Gitignore::empty())
}

fn is_ignored_relative(matcher: &Gitignore, relative: &str, is_dir: bool) -> bool {
    matcher.matched(Path::new(relative), is_dir).is_ignore()
}

/// 递归列出工作区内的文件与目录（受 `.nibiignore` / `.gitignore` / 默认排除规则约束）。
/// 跳过符号链接，避免越界与循环。
pub fn scan_workspace_files(root: &Path, limit: usize) -> Vec<WorkspaceMentionFile> {
    let root_canon = canonical_root(root).unwrap_or_else(|_| root.to_path_buf());
    let matcher = build_ignore_matcher(&root_canon);
    let mut out = Vec::new();
    let mut stack = vec![(root_canon.clone(), String::new(), 0usize)];
    while let Some((dir, prefix, depth)) = stack.pop() {
        if out.len() >= limit || depth > WORKSPACE_SEARCH_MAX_DEPTH {
            continue;
        }
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = read_dir.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        let mut children = Vec::new();
        for entry in entries {
            if out.len() >= limit {
                break;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.is_empty() {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let is_dir = file_type.is_dir();
            let relative = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if is_ignored_relative(&matcher, &relative, is_dir) {
                continue;
            }
            out.push(WorkspaceMentionFile {
                relative: relative.clone(),
                is_dir,
            });
            if is_dir {
                children.push((entry.path(), relative, depth + 1));
            }
        }
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
    out
}

/// 兼容旧调用：composer `@` 文件提及使用的目录列表。
pub fn list_workspace_files(root: &Path, limit: usize) -> Vec<WorkspaceMentionFile> {
    scan_workspace_files(root, limit)
}

fn score_fuzzy_match(text: &str, query: &str) -> Option<i64> {
    let text = text.trim().to_lowercase();
    let query = query.trim().to_lowercase();
    if text.is_empty() {
        return None;
    }
    if query.is_empty() {
        return Some(0);
    }
    if text.starts_with(&query) {
        return Some((text.chars().count() - query.chars().count()) as i64);
    }
    if let Some(index) = text.find(&query) {
        return Some(100 + text[..index].chars().count() as i64);
    }
    let mut score = 200i64;
    let mut search_start = 0usize;
    for character in query.chars() {
        let rest = &text[search_start..];
        let offset = rest.find(character)?;
        let found = search_start + offset;
        score += text[search_start..found].chars().count() as i64;
        search_start = found + character.len_utf8();
        if search_start > text.len() {
            return None;
        }
    }
    Some(score + (text.chars().count() as i64 - query.chars().count() as i64))
}

fn workspace_search_score(name: &str, relative: &str, absolute: &str, query: &str) -> Option<i64> {
    let name_score = score_fuzzy_match(name, query);
    let relative_score = score_fuzzy_match(relative, query);
    let path_score = score_fuzzy_match(absolute, query);
    let keyword_score = match (relative_score, path_score) {
        (Some(left), Some(right)) => Some((left + 300).min(right + 300)),
        (Some(left), None) => Some(left + 300),
        (None, Some(right)) => Some(right + 300),
        (None, None) => None,
    };
    let mut best = name_score;
    if let Some(score) = relative_score {
        let candidate = score + 25;
        best = Some(best.map_or(candidate, |current| current.min(candidate)));
    }
    if let Some(score) = keyword_score {
        best = Some(best.map_or(score, |current| current.min(score)));
    }
    best
}

/// 工作区文件搜索：复刻旧桌面模糊打分与 `.nibiignore` 规则，最多返回 `limit` 条。
pub fn search_workspace_files(root: &Path, query: &str, limit: usize) -> Vec<WorkspaceMentionFile> {
    let limit = limit.min(WORKSPACE_SEARCH_LIMIT);
    if limit == 0 {
        return Vec::new();
    }
    let root_canon = canonical_root(root).unwrap_or_else(|_| root.to_path_buf());
    let files = scan_workspace_files(&root_canon, usize::MAX);
    let normalized_query = query.trim();
    if normalized_query.is_empty() {
        let mut files_only: Vec<WorkspaceMentionFile> = files
            .iter()
            .filter(|entry| !entry.is_dir)
            .cloned()
            .chain(files.iter().filter(|entry| entry.is_dir).cloned())
            .collect();
        files_only.truncate(limit);
        return files_only;
    }
    let mut scored: Vec<(i64, usize, WorkspaceMentionFile)> = Vec::new();
    for (index, entry) in files.into_iter().enumerate() {
        let name = entry.relative.rsplit('/').next().unwrap_or(&entry.relative);
        let absolute = root_canon
            .join(entry.relative.replace('/', std::path::MAIN_SEPARATOR_STR))
            .to_string_lossy()
            .into_owned();
        let Some(score) =
            workspace_search_score(name, &entry.relative, &absolute, normalized_query)
        else {
            continue;
        };
        scored.push((score, index, entry));
    }
    scored.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.cmp(&right.1))
            .then_with(|| left.2.relative.cmp(&right.2.relative))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, entry)| entry)
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileLineRange {
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLinkTarget {
    pub path: PathBuf,
    pub relative: Option<String>,
    pub line_ranges: Vec<FileLineRange>,
    pub column: Option<usize>,
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                (bytes[index + 1] as char).to_digit(16),
                (bytes[index + 2] as char).to_digit(16),
            )
        {
            out.push((high * 16 + low) as u8);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_line_number(raw: &str) -> Option<usize> {
    raw.strip_prefix('L')
        .or_else(|| raw.strip_prefix('l'))
        .unwrap_or(raw)
        .parse()
        .ok()
}

fn parse_line_ranges_suffix(suffix: &str) -> Option<Vec<FileLineRange>> {
    let mut ranges = Vec::new();
    for segment in suffix.split(',') {
        let segment = segment.trim();
        if segment.is_empty() {
            return None;
        }
        let (start, end) = match segment.split_once('-') {
            Some((start, end)) => (start, end),
            None => (segment, segment),
        };
        let start = parse_line_number(start)?;
        let end = parse_line_number(end)?;
        if start == 0 || end == 0 {
            return None;
        }
        ranges.push(FileLineRange {
            start_line: start,
            end_line: end.max(start),
        });
    }
    (!ranges.is_empty()).then_some(ranges)
}

/// 解析本地文件链接：支持 `path:12`、`path:12:3`、`path:12-15,20`、`path#L12-L15`、
/// `file:///...` 以及 `%20` 转义。只做词法拆分，路径/jail 校验在 `resolve_file_link`。
pub fn parse_file_link_target(raw: &str) -> (String, Vec<FileLineRange>, Option<usize>) {
    let mut href = raw.trim();
    if href.starts_with('<') && href.ends_with('>') && href.len() >= 2 {
        href = &href[1..href.len() - 1];
    }
    href = href.trim();
    let path = if let Some(rest) = href.strip_prefix("file://") {
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        let decoded = percent_decode(rest.split(['?', '#']).next().unwrap_or(rest));
        #[cfg(windows)]
        let decoded = {
            let bytes = decoded.as_bytes();
            if bytes.len() >= 3
                && bytes[0] == b'/'
                && bytes[1].is_ascii_alphabetic()
                && bytes[2] == b':'
            {
                decoded[1..].to_owned()
            } else {
                decoded
            }
        };
        decoded
    } else {
        href.to_owned()
    };
    if let Some(hash_index) = path.rfind('#') {
        let suffix = &path[hash_index + 1..];
        if let Some(rest) = suffix
            .strip_prefix('L')
            .or_else(|| suffix.strip_prefix('l'))
            && let Some(ranges) = parse_line_ranges_suffix(rest)
        {
            let clean_path = path[..hash_index].to_owned();
            return (clean_path, ranges, None);
        }
    }
    // `path:line:column`
    if let Some((before_col, col)) = path.rsplit_once(':')
        && !col.is_empty()
        && col.chars().all(|character| character.is_ascii_digit())
        && let Some((before_line, line)) = before_col.rsplit_once(':')
        && !line.is_empty()
        && line.chars().all(|character| character.is_ascii_digit())
        && !before_line.is_empty()
        && let (Ok(line), Ok(column)) = (line.parse::<usize>(), col.parse::<usize>())
        && line > 0
        && column > 0
    {
        return (
            before_line.to_owned(),
            vec![FileLineRange {
                start_line: line,
                end_line: line,
            }],
            Some(column),
        );
    }
    // `path:line` / `path:30-35,40-42`
    if let Some((before_ranges, suffix)) = path.rsplit_once(':')
        && !before_ranges.is_empty()
        && suffix
            .chars()
            .all(|character| character.is_ascii_digit() || character == '-' || character == ',')
        && let Some(ranges) = parse_line_ranges_suffix(suffix)
    {
        return (before_ranges.to_owned(), ranges, None);
    }
    let decoded = percent_decode(&path);
    let text = decoded.trim().trim_matches('"').to_owned();
    (text, Vec::new(), None)
}

pub fn resolve_file_link(workspace: &Path, raw: &str) -> Result<FileLinkTarget, String> {
    let (raw_path, line_ranges, column) = parse_file_link_target(raw);
    if raw_path.is_empty() {
        return Err("文件链接为空。".to_owned());
    }
    let root_canon = canonical_root(workspace)?;
    let candidate = Path::new(&raw_path);
    let candidate = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else if raw_path.starts_with("~/") || raw_path.starts_with("~\\") {
        return Err("不支持解析主目录相对路径。".to_owned());
    } else {
        if candidate
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
        {
            return Err("链接路径无效。".to_owned());
        }
        workspace.join(candidate)
    };
    let canonical =
        fs::canonicalize(&candidate).map_err(|error| format!("打开文件链接失败：{error}"))?;
    if !canonical.starts_with(&root_canon) {
        return Err("链接指向当前工作区之外。".to_owned());
    }
    let metadata = fs::metadata(&canonical).map_err(|error| format!("读取文件失败：{error}"))?;
    if metadata.is_dir() {
        return Err("链接指向目录。".to_owned());
    }
    let relative = canonical
        .strip_prefix(&root_canon)
        .ok()
        .map(|path| path.to_string_lossy().replace('\\', "/"));
    Ok(FileLinkTarget {
        path: canonical,
        relative,
        line_ranges,
        column,
    })
}

fn extension_lower(path: &Path) -> String {
    path.extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn guess_image_mime(path: &Path) -> Option<&'static str> {
    match extension_lower(path).as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "bmp" => Some("image/bmp"),
        "tiff" | "tif" => Some("image/tiff"),
        "ico" => Some("image/x-icon"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    }
}

fn guess_text_mime(path: &Path) -> Option<&'static str> {
    match extension_lower(path).as_str() {
        "md" | "markdown" => Some("text/markdown"),
        "json" => Some("application/json"),
        "html" | "htm" => Some("text/html"),
        "css" => Some("text/css"),
        "js" | "mjs" | "cjs" => Some("text/javascript"),
        "ts" | "tsx" | "jsx" => Some("text/plain"),
        "xml" => Some("application/xml"),
        "yaml" | "yml" => Some("application/yaml"),
        "toml" => Some("application/toml"),
        "rs" | "py" | "sh" | "txt" | "log" | "csv" | "tsv" => Some("text/plain"),
        _ => None,
    }
}

fn looks_binary(bytes: &[u8]) -> bool {
    if bytes.contains(&0) {
        return true;
    }
    if bytes.is_empty() {
        return false;
    }
    let control = bytes
        .iter()
        .filter(|byte| **byte < 0x09 || (**byte > 0x0d && **byte < 0x20))
        .count();
    control * 20 > bytes.len()
}

#[derive(Debug, Clone)]
pub struct FilePreview {
    pub preview: AttachmentPreview,
    pub editable: bool,
    #[allow(dead_code)]
    pub mime: String,
    pub size_bytes: u64,
}

impl FilePreview {
    pub fn size_label(&self) -> String {
        format_attachment_bytes(self.size_bytes)
    }

    pub fn text_content(&self) -> Option<&str> {
        match &self.preview {
            AttachmentPreview::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }
    }
}

fn read_limited(path: &Path, max_bytes: u64) -> Result<(Vec<u8>, bool), String> {
    let file = File::open(path).map_err(|error| format!("读取文件失败：{error}"))?;
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("读取文件失败：{error}"))?;
    let truncated = bytes.len() as u64 > max_bytes;
    if truncated {
        bytes.truncate(max_bytes as usize);
    }
    Ok((bytes, truncated))
}

pub fn read_file_preview(path: &Path, root: &Path) -> Result<FilePreview, String> {
    if !is_within_root(path, root) {
        return Err("路径不在当前工作区内。".to_owned());
    }
    let metadata = fs::metadata(path).map_err(|error| format!("读取文件失败：{error}"))?;
    if metadata.is_dir() {
        return Err("这是一个目录。".to_owned());
    }
    let size_bytes = metadata.len();
    if let Some(image_mime) = guess_image_mime(path) {
        let Some(format) = ImageFormat::from_mime_type(image_mime) else {
            return Ok(FilePreview {
                preview: AttachmentPreview::Unsupported {
                    message: format!("暂不支持内嵌预览 {image_mime} 图片。"),
                },
                editable: false,
                mime: image_mime.to_owned(),
                size_bytes,
            });
        };
        if size_bytes > MAX_IMAGE_PREVIEW_BYTES {
            return Ok(FilePreview {
                preview: AttachmentPreview::Unsupported {
                    message: format!(
                        "图片过大（{}，上限 {}），未内嵌预览。",
                        format_attachment_bytes(size_bytes),
                        format_attachment_bytes(MAX_IMAGE_PREVIEW_BYTES)
                    ),
                },
                editable: false,
                mime: image_mime.to_owned(),
                size_bytes,
            });
        }
        let bytes = fs::read(path).map_err(|error| format!("读取文件失败：{error}"))?;
        if bytes.is_empty() {
            return Err("文件内容为空。".to_owned());
        }
        return Ok(FilePreview {
            preview: AttachmentPreview::Image {
                image: Arc::new(Image::from_bytes(format, bytes)),
                mime: image_mime.to_owned(),
                total_bytes: size_bytes,
            },
            editable: false,
            mime: image_mime.to_owned(),
            size_bytes,
        });
    }
    if let Some((media_kind, media_type)) = media_preview_format(path) {
        return Ok(FilePreview {
            preview: AttachmentPreview::Media {
                kind: media_kind.label().to_owned(),
                mime: media_type.to_owned(),
                total_bytes: size_bytes,
            },
            editable: false,
            mime: media_type.to_owned(),
            size_bytes,
        });
    }
    if let Some(document_kind) = DocumentKind::from_path(path) {
        if size_bytes > MAX_DOCUMENT_PREVIEW_BYTES {
            return Ok(FilePreview {
                preview: AttachmentPreview::Unsupported {
                    message: format!(
                        "{} 文件过大（{}，上限 {}），未内嵌预览。",
                        document_kind.label(),
                        format_attachment_bytes(size_bytes),
                        format_attachment_bytes(MAX_DOCUMENT_PREVIEW_BYTES)
                    ),
                },
                editable: false,
                mime: document_kind.mime().to_owned(),
                size_bytes,
            });
        }
        let bytes = fs::read(path).map_err(|error| format!("读取文件失败：{error}"))?;
        return Ok(FilePreview {
            preview: match preview_document_bytes(document_kind, &bytes) {
                Ok(document) => AttachmentPreview::Document {
                    kind: document_kind.label().to_owned(),
                    text: document.text,
                    page_count: document.page_count,
                    truncated: document.truncated,
                    total_bytes: size_bytes,
                },
                Err(error) => AttachmentPreview::Unsupported { message: error },
            },
            editable: false,
            mime: document_kind.mime().to_owned(),
            size_bytes,
        });
    }
    let (bytes, truncated) = read_limited(path, MAX_TEXT_PREVIEW_BYTES)?;
    if looks_binary(&bytes) {
        let label = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "该文件".to_owned());
        return Ok(FilePreview {
            preview: AttachmentPreview::Unsupported {
                message: format!(
                    "{label}（{}）疑似二进制文件，暂不支持内嵌预览。",
                    format_attachment_bytes(size_bytes)
                ),
            },
            editable: false,
            mime: "application/octet-stream".to_owned(),
            size_bytes,
        });
    }
    let mime = guess_text_mime(path).unwrap_or("text/plain").to_owned();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok(FilePreview {
        preview: AttachmentPreview::Text {
            text,
            shown_bytes: bytes.len() as u64,
            total_bytes: size_bytes,
            truncated,
        },
        editable: !truncated,
        mime,
        size_bytes,
    })
}

pub fn create_text_file(path: &Path, root: &Path) -> Result<(), String> {
    let parent_canon = canonical_parent_within_root(path, root)?;
    let name = path
        .file_name()
        .ok_or_else(|| "文件名不能为空。".to_owned())?;
    let target = parent_canon.join(name);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    options
        .open(&target)
        .map(|_| ())
        .map_err(|error| format!("新建文件失败：{error}"))
}

pub fn create_directory(path: &Path, root: &Path) -> Result<(), String> {
    let parent_canon = canonical_parent_within_root(path, root)?;
    let raw_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "文件夹名不能为空。".to_owned())?;
    let name = validate_new_name(raw_name)?;
    let target = parent_canon.join(name);
    if fs::symlink_metadata(&target).is_ok() {
        return Err("目标名称已存在。".to_owned());
    }
    fs::create_dir(&target).map_err(|error| format!("新建文件夹失败：{error}"))
}

// ── 多级文件树状态、语言识别、Tree-sitter 高亮缓存与视觉快照夹具 ──

const MAX_TREE_DEPTH: usize = 16;
const MAX_HIGHLIGHT_BYTES: usize = 256 * 1024;
const MAX_HIGHLIGHT_LINES: usize = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileTreeGitStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
}

impl FileTreeGitStatus {
    pub fn badge_letter(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "U",
        }
    }

    pub fn from_git_change(change: &crate::git::GitChange) -> Self {
        if change.untracked {
            return Self::Untracked;
        }
        if change.index_status == 'R' || change.worktree_status == 'R' {
            return Self::Renamed;
        }
        if change.index_status == 'D' || change.worktree_status == 'D' {
            return Self::Deleted;
        }
        if change.index_status == 'A' || change.worktree_status == 'A' {
            return Self::Added;
        }
        Self::Modified
    }
}

pub fn build_git_status_map(
    changes: &[crate::git::GitChange],
) -> BTreeMap<String, FileTreeGitStatus> {
    let mut map = BTreeMap::new();
    for change in changes {
        let normalized = change
            .path
            .replace('\\', "/")
            .trim_start_matches("./")
            .to_owned();
        if normalized.is_empty() {
            continue;
        }
        let status = FileTreeGitStatus::from_git_change(change);
        map.entry(normalized)
            .and_modify(|existing| {
                if status < *existing {
                    *existing = status;
                }
            })
            .or_insert(status);
    }
    map
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileIconKind {
    Rust,
    TypeScript,
    JavaScript,
    Json,
    Toml,
    Markdown,
    Yaml,
    Web,
    Python,
    Go,
    Shell,
    Sql,
    Config,
    Image,
    Document,
    Text,
    Generic,
}

pub fn detect_file_icon_kind(path: &Path) -> FileIconKind {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        file_name.as_str(),
        "dockerfile" | ".gitignore" | ".nibiignore" | ".env" | "cargo.lock" | "makefile"
    ) || file_name.starts_with(".env.")
    {
        return FileIconKind::Config;
    }
    match extension_lower(path).as_str() {
        "rs" => FileIconKind::Rust,
        "ts" | "tsx" | "mts" | "cts" => FileIconKind::TypeScript,
        "js" | "jsx" | "mjs" | "cjs" => FileIconKind::JavaScript,
        "json" | "jsonc" => FileIconKind::Json,
        "toml" => FileIconKind::Toml,
        "md" | "markdown" | "mdx" => FileIconKind::Markdown,
        "yaml" | "yml" => FileIconKind::Yaml,
        "html" | "htm" | "css" | "scss" | "sass" => FileIconKind::Web,
        "py" | "pyi" => FileIconKind::Python,
        "go" => FileIconKind::Go,
        "sh" | "bash" | "zsh" | "ps1" | "bat" | "cmd" => FileIconKind::Shell,
        "sql" => FileIconKind::Sql,
        "ini" | "cfg" | "conf" | "lock" | "xml" => FileIconKind::Config,
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "svg" => FileIconKind::Image,
        "pdf" | "docx" | "xlsx" | "pptx" => FileIconKind::Document,
        "txt" | "log" | "csv" | "tsv" => FileIconKind::Text,
        _ => FileIconKind::Generic,
    }
}

/// 返回 `(tree_sitter_language_id, display_badge)`。
pub fn detect_syntax_language(path: &Path) -> (&'static str, &'static str) {
    match extension_lower(path).as_str() {
        "rs" => ("rust", "Rust"),
        "ts" | "mts" | "cts" => ("typescript", "TypeScript"),
        "tsx" => ("tsx", "TSX"),
        "js" | "mjs" | "cjs" | "jsx" => ("javascript", "JavaScript"),
        "json" | "jsonc" => ("json", "JSON"),
        "toml" => ("toml", "TOML"),
        "md" | "markdown" => ("markdown", "Markdown"),
        "yaml" | "yml" => ("yaml", "YAML"),
        "py" | "pyi" => ("python", "Python"),
        "go" => ("go", "Go"),
        "c" | "h" => ("c", "C"),
        "cpp" | "cc" | "cxx" | "hpp" | "hh" => ("cpp", "C++"),
        "css" | "scss" => ("css", "CSS"),
        "html" | "htm" => ("html", "HTML"),
        "sh" | "bash" | "zsh" => ("bash", "Shell"),
        "sql" => ("sql", "SQL"),
        "diff" | "patch" => ("diff", "Diff"),
        _ => ("text", "Plain Text"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileTreeNode {
    pub name: String,
    pub relative_path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub expanded: bool,
    pub git_status: Option<FileTreeGitStatus>,
    pub children: Vec<FileTreeNode>,
}

impl FileTreeNode {
    #[allow(dead_code)]
    pub fn dir(
        name: impl Into<String>,
        relative_path: impl Into<String>,
        expanded: bool,
        children: Vec<FileTreeNode>,
    ) -> Self {
        Self {
            name: name.into(),
            relative_path: normalize_tree_relative(&relative_path.into()),
            is_dir: true,
            size_bytes: 0,
            expanded,
            git_status: None,
            children,
        }
    }

    #[allow(dead_code)]
    pub fn file(
        name: impl Into<String>,
        relative_path: impl Into<String>,
        size_bytes: u64,
        git_status: Option<FileTreeGitStatus>,
    ) -> Self {
        Self {
            name: name.into(),
            relative_path: normalize_tree_relative(&relative_path.into()),
            is_dir: false,
            size_bytes,
            expanded: false,
            git_status,
            children: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleFileTreeRow {
    pub path: PathBuf,
    pub relative_path: String,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
    #[allow(dead_code)]
    pub size_bytes: u64,
    pub git_status: Option<FileTreeGitStatus>,
    pub descendant_git_status: Option<FileTreeGitStatus>,
    #[allow(dead_code)]
    pub is_demo_fixture: bool,
}

#[derive(Debug, Clone)]
pub struct HighlightedCodeLine {
    pub text: String,
    pub highlights: Vec<(Range<usize>, HighlightStyle)>,
}

struct CachedSyntaxHighlight {
    path: PathBuf,
    lang: &'static str,
    content_hash: u64,
    theme_key: u8,
    lines: Arc<Vec<HighlightedCodeLine>>,
}

#[derive(Default)]
struct FileTreeWorkspaceState {
    expanded_dirs: BTreeSet<String>,
    children_cache: HashMap<String, Vec<FileEntry>>,
    demo_tree: Option<Vec<FileTreeNode>>,
    highlight_cache: Option<CachedSyntaxHighlight>,
}

thread_local! {
    static FILE_TREE_UI_STATE: RefCell<HashMap<PathBuf, FileTreeWorkspaceState>> =
        RefCell::new(HashMap::new());
}

fn normalize_tree_relative(raw: &str) -> String {
    raw.replace('\\', "/")
        .trim_start_matches("./")
        .trim_matches('/')
        .to_owned()
}

fn collect_initial_expanded_dirs(nodes: &[FileTreeNode], out: &mut BTreeSet<String>) {
    for node in nodes {
        if node.is_dir {
            if node.expanded {
                out.insert(node.relative_path.clone());
            }
            collect_initial_expanded_dirs(&node.children, out);
        }
    }
}

fn demo_node_descendant_status(node: &FileTreeNode) -> Option<FileTreeGitStatus> {
    let mut best: Option<FileTreeGitStatus> = None;
    for child in &node.children {
        let candidate = child
            .git_status
            .or_else(|| demo_node_descendant_status(child));
        if let Some(status) = candidate {
            best = Some(match best {
                Some(current) => current.min(status),
                None => status,
            });
        }
    }
    best
}

fn flatten_demo_nodes(
    workspace: &Path,
    nodes: &[FileTreeNode],
    expanded_dirs: &BTreeSet<String>,
    depth: usize,
    out: &mut Vec<VisibleFileTreeRow>,
) {
    if depth > MAX_TREE_DEPTH {
        return;
    }
    for node in nodes {
        let expanded = node.is_dir && expanded_dirs.contains(&node.relative_path);
        let descendant_git_status = if node.is_dir {
            demo_node_descendant_status(node)
        } else {
            None
        };
        let path = workspace.join(
            node.relative_path
                .replace('/', std::path::MAIN_SEPARATOR_STR),
        );
        out.push(VisibleFileTreeRow {
            path,
            relative_path: node.relative_path.clone(),
            name: node.name.clone(),
            depth,
            is_dir: node.is_dir,
            expanded,
            size_bytes: node.size_bytes,
            git_status: node.git_status,
            descendant_git_status,
            is_demo_fixture: true,
        });
        if expanded {
            flatten_demo_nodes(workspace, &node.children, expanded_dirs, depth + 1, out);
        }
    }
}

fn descendant_git_status_for_dir(
    dir_relative: &str,
    status_map: &BTreeMap<String, FileTreeGitStatus>,
) -> Option<FileTreeGitStatus> {
    let prefix = format!("{dir_relative}/");
    let mut best: Option<FileTreeGitStatus> = None;
    for (path, &status) in status_map.range(prefix.clone()..) {
        if !path.starts_with(&prefix) {
            break;
        }
        best = Some(match best {
            Some(current) => current.min(status),
            None => status,
        });
    }
    best
}

fn flatten_disk_entries(
    workspace: &Path,
    entries: &[FileEntry],
    state: &mut FileTreeWorkspaceState,
    status_map: &BTreeMap<String, FileTreeGitStatus>,
    depth: usize,
    out: &mut Vec<VisibleFileTreeRow>,
) {
    if depth > MAX_TREE_DEPTH {
        return;
    }
    for entry in entries {
        let relative = normalize_tree_relative(&relative_label(&entry.path, workspace));
        let expanded = entry.is_dir && state.expanded_dirs.contains(&relative);
        let git_status = status_map.get(&relative).copied();
        let descendant_git_status = if entry.is_dir {
            descendant_git_status_for_dir(&relative, status_map)
        } else {
            None
        };
        out.push(VisibleFileTreeRow {
            path: entry.path.clone(),
            relative_path: relative.clone(),
            name: entry.name.clone(),
            depth,
            is_dir: entry.is_dir,
            expanded,
            size_bytes: entry.size_bytes,
            git_status,
            descendant_git_status,
            is_demo_fixture: false,
        });
        if expanded {
            if !state.children_cache.contains_key(&relative)
                && let Ok(children) = list_directory(&entry.path, workspace)
            {
                state.children_cache.insert(relative.clone(), children);
            }
            if let Some(children) = state.children_cache.get(&relative).cloned() {
                flatten_disk_entries(workspace, &children, state, status_map, depth + 1, out);
            }
        }
    }
}

/// 注入或清除纯数据多级文件树演示夹具（供视觉快照与单测使用，不依赖磁盘或 Git 命令）。
#[allow(dead_code)]
pub fn set_demo_file_tree(workspace: &Path, nodes: Option<Vec<FileTreeNode>>) {
    let key = workspace.to_path_buf();
    FILE_TREE_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        let state = map.entry(key).or_default();
        state.expanded_dirs.clear();
        state.children_cache.clear();
        if let Some(ref tree) = nodes {
            collect_initial_expanded_dirs(tree, &mut state.expanded_dirs);
        }
        state.demo_tree = nodes;
    });
}

pub fn has_demo_file_tree(workspace: &Path) -> bool {
    let key = workspace.to_path_buf();
    FILE_TREE_UI_STATE.with(|map| {
        map.borrow()
            .get(&key)
            .is_some_and(|state| state.demo_tree.is_some())
    })
}

/// 构造一套贴近真实 Rust/GPUI 开发的纯数据多级目录树夹具，含 Git `M`/`A`/`D`/`U`/`R` 语义状态。
#[allow(dead_code)]
pub fn demo_rust_workspace_tree() -> Vec<FileTreeNode> {
    vec![
        FileTreeNode::dir(
            "apps",
            "apps",
            true,
            vec![FileTreeNode::dir(
                "nibi-desktop-gpui",
                "apps/nibi-desktop-gpui",
                true,
                vec![
                    FileTreeNode::dir(
                        "src",
                        "apps/nibi-desktop-gpui/src",
                        true,
                        vec![
                            FileTreeNode::dir(
                                "app",
                                "apps/nibi-desktop-gpui/src/app",
                                true,
                                vec![
                                    FileTreeNode::dir(
                                        "render",
                                        "apps/nibi-desktop-gpui/src/app/render",
                                        true,
                                        vec![
                                            FileTreeNode::file(
                                                "composer.rs",
                                                "apps/nibi-desktop-gpui/src/app/render/composer.rs",
                                                29_420,
                                                Some(FileTreeGitStatus::Modified),
                                            ),
                                            FileTreeNode::file(
                                                "conversation.rs",
                                                "apps/nibi-desktop-gpui/src/app/render/conversation.rs",
                                                41_800,
                                                Some(FileTreeGitStatus::Modified),
                                            ),
                                            FileTreeNode::file(
                                                "inspector.rs",
                                                "apps/nibi-desktop-gpui/src/app/render/inspector.rs",
                                                54_120,
                                                Some(FileTreeGitStatus::Modified),
                                            ),
                                            FileTreeNode::file(
                                                "sidebar.rs",
                                                "apps/nibi-desktop-gpui/src/app/render/sidebar.rs",
                                                18_640,
                                                Some(FileTreeGitStatus::Renamed),
                                            ),
                                        ],
                                    ),
                                    FileTreeNode::file(
                                        "state.rs",
                                        "apps/nibi-desktop-gpui/src/app/state.rs",
                                        32_110,
                                        None,
                                    ),
                                ],
                            ),
                            FileTreeNode::file(
                                "files.rs",
                                "apps/nibi-desktop-gpui/src/files.rs",
                                24_860,
                                Some(FileTreeGitStatus::Added),
                            ),
                            FileTreeNode::file(
                                "git.rs",
                                "apps/nibi-desktop-gpui/src/git.rs",
                                21_440,
                                Some(FileTreeGitStatus::Modified),
                            ),
                            FileTreeNode::file(
                                "theme.rs",
                                "apps/nibi-desktop-gpui/src/theme.rs",
                                15_920,
                                None,
                            ),
                            FileTreeNode::file(
                                "visual_snapshot.rs",
                                "apps/nibi-desktop-gpui/src/visual_snapshot.rs",
                                9_840,
                                Some(FileTreeGitStatus::Untracked),
                            ),
                            FileTreeNode::file(
                                "legacy_panel.rs",
                                "apps/nibi-desktop-gpui/src/legacy_panel.rs",
                                4_120,
                                Some(FileTreeGitStatus::Deleted),
                            ),
                        ],
                    ),
                    FileTreeNode::file(
                        "Cargo.toml",
                        "apps/nibi-desktop-gpui/Cargo.toml",
                        3_140,
                        Some(FileTreeGitStatus::Modified),
                    ),
                ],
            )],
        ),
        FileTreeNode::dir(
            "docs",
            "docs",
            false,
            vec![FileTreeNode::file(
                "folio-desk-themes.md",
                "docs/design/folio-desk-themes.md",
                4_280,
                None,
            )],
        ),
        FileTreeNode::file("DESIGN.md", "DESIGN.md", 6_512, None),
        FileTreeNode::file("package.json", "package.json", 1_940, None),
        FileTreeNode::file("README.md", "README.md", 8_240, None),
    ]
}

/// 纯数据构造代码/文本预览对象（不读取磁盘，供视觉快照与单测直接赋值 `file_selected`）。
#[allow(dead_code)]
pub fn set_demo_file_preview(
    path: PathBuf,
    text: String,
    mime: impl Into<String>,
) -> (PathBuf, FilePreview) {
    let bytes = text.len() as u64;
    let preview = FilePreview {
        preview: AttachmentPreview::Text {
            text,
            shown_bytes: bytes,
            total_bytes: bytes,
            truncated: false,
        },
        editable: true,
        mime: mime.into(),
        size_bytes: bytes,
    };
    (path, preview)
}

#[allow(dead_code)]
pub fn clear_file_tree_state(workspace: &Path) {
    let key = workspace.to_path_buf();
    FILE_TREE_UI_STATE.with(|map| {
        map.borrow_mut().remove(&key);
    });
}

pub fn collapse_all_tree_dirs(workspace: &Path) {
    let key = workspace.to_path_buf();
    FILE_TREE_UI_STATE.with(|map| {
        if let Some(state) = map.borrow_mut().get_mut(&key) {
            state.expanded_dirs.clear();
        }
    });
}

#[allow(dead_code)]
pub fn is_tree_dir_expanded(workspace: &Path, relative_path: &str) -> bool {
    let key = workspace.to_path_buf();
    let normalized = normalize_tree_relative(relative_path);
    FILE_TREE_UI_STATE.with(|map| {
        map.borrow()
            .get(&key)
            .is_some_and(|state| state.expanded_dirs.contains(&normalized))
    })
}

pub fn toggle_tree_dir(
    workspace: &Path,
    relative_path: &str,
    abs_path: &Path,
) -> Result<bool, String> {
    let key = workspace.to_path_buf();
    let normalized = normalize_tree_relative(relative_path);
    let mut needs_disk_load = false;
    let next_expanded = FILE_TREE_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        let state = map.entry(key.clone()).or_default();
        if state.expanded_dirs.remove(&normalized) {
            false
        } else {
            state.expanded_dirs.insert(normalized.clone());
            needs_disk_load = state.demo_tree.is_none();
            true
        }
    });
    if next_expanded && needs_disk_load {
        let children = list_directory(abs_path, workspace)?;
        FILE_TREE_UI_STATE.with(|map| {
            let mut map = map.borrow_mut();
            let state = map.entry(key).or_default();
            state.children_cache.insert(normalized, children);
        });
    }
    Ok(next_expanded)
}

pub fn expand_ancestors_for_path(workspace: &Path, target: &Path) {
    let relative = normalize_tree_relative(&relative_label(target, workspace));
    if relative.is_empty() || relative == "." {
        return;
    }
    let parts: Vec<&str> = relative.split('/').collect();
    if parts.len() <= 1 {
        return;
    }
    let key = workspace.to_path_buf();
    let mut prefix = String::new();
    let mut to_load = Vec::new();
    FILE_TREE_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        let state = map.entry(key.clone()).or_default();
        for segment in &parts[..parts.len() - 1] {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(segment);
            state.expanded_dirs.insert(prefix.clone());
            if state.demo_tree.is_none() {
                to_load.push(prefix.clone());
            }
        }
    });
    for rel in to_load {
        let dir = workspace.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Ok(children) = list_directory(&dir, workspace) {
            FILE_TREE_UI_STATE.with(|map| {
                if let Some(state) = map.borrow_mut().get_mut(&key) {
                    state.children_cache.insert(rel, children);
                }
            });
        }
    }
}

pub fn refresh_expanded_tree_dirs(workspace: &Path) {
    let key = workspace.to_path_buf();
    let expanded: Vec<String> = FILE_TREE_UI_STATE.with(|map| {
        let map = map.borrow();
        let Some(state) = map.get(&key) else {
            return Vec::new();
        };
        if state.demo_tree.is_some() {
            return Vec::new();
        }
        state.expanded_dirs.iter().cloned().collect()
    });
    if expanded.is_empty() {
        return;
    }
    let mut refreshed = HashMap::new();
    let mut stale = Vec::new();
    for rel in expanded {
        let dir = workspace.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        match list_directory(&dir, workspace) {
            Ok(children) => {
                refreshed.insert(rel, children);
            }
            Err(_) => {
                stale.push(rel);
            }
        }
    }
    FILE_TREE_UI_STATE.with(|map| {
        if let Some(state) = map.borrow_mut().get_mut(&key) {
            for rel in stale {
                state.expanded_dirs.remove(&rel);
                state.children_cache.remove(&rel);
            }
            for (rel, children) in refreshed {
                state.children_cache.insert(rel, children);
            }
        }
    });
}

pub fn visible_file_tree_rows(
    workspace: &Path,
    root_entries: &[FileEntry],
    git_changes: &[crate::git::GitChange],
) -> Vec<VisibleFileTreeRow> {
    let key = workspace.to_path_buf();
    let status_map = build_git_status_map(git_changes);
    FILE_TREE_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        let state = map.entry(key).or_default();
        let mut rows = Vec::new();
        if let Some(demo_nodes) = state.demo_tree.clone() {
            flatten_demo_nodes(workspace, &demo_nodes, &state.expanded_dirs, 0, &mut rows);
        } else {
            flatten_disk_entries(workspace, root_entries, state, &status_map, 0, &mut rows);
        }
        rows
    })
}

fn hash_content(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// 以 Tree-sitter 同步高亮文本预览并按 `(workspace, path, lang, content_hash, theme_key)` 缓存。
pub fn highlight_code_lines(
    workspace: &Path,
    path: &Path,
    text: &str,
    theme_key: u8,
    highlight_theme: &gpui_kit::component::highlighter::HighlightTheme,
) -> Arc<Vec<HighlightedCodeLine>> {
    let (lang, _) = detect_syntax_language(path);
    let content_hash = hash_content(text);
    let workspace_key = workspace.to_path_buf();
    let cached = FILE_TREE_UI_STATE.with(|map| {
        map.borrow()
            .get(&workspace_key)
            .and_then(|state| state.highlight_cache.as_ref())
            .filter(|entry| {
                entry.path == path
                    && entry.lang == lang
                    && entry.content_hash == content_hash
                    && entry.theme_key == theme_key
            })
            .map(|entry| Arc::clone(&entry.lines))
    });
    if let Some(lines) = cached {
        return lines;
    }

    let raw_lines: Vec<String> = text
        .split('\n')
        .map(|line| line.trim_end_matches('\r').to_owned())
        .collect();
    let highlighted: Vec<HighlightedCodeLine> = if lang == "text"
        || text.len() > MAX_HIGHLIGHT_BYTES
        || raw_lines.len() > MAX_HIGHLIGHT_LINES
    {
        raw_lines
            .into_iter()
            .map(|line| HighlightedCodeLine {
                text: line,
                highlights: Vec::new(),
            })
            .collect()
    } else {
        let normalized = raw_lines.join("\n");
        let rope = gpui_kit::component::Rope::from_str(&normalized);
        let mut highlighter = gpui_kit::component::highlighter::SyntaxHighlighter::new(lang);
        highlighter.update(None, &rope, None);
        let mut offset = 0usize;
        raw_lines
            .into_iter()
            .map(|line| {
                let line_len = line.len();
                let line_start = offset;
                let line_end = line_start + line_len;
                offset = line_end + 1;
                let mut spans = Vec::new();
                if line_len > 0 {
                    let raw_styles = highlighter.styles(&(line_start..line_end), highlight_theme);
                    let mut cursor = 0usize;
                    for (span, style) in raw_styles {
                        if style == HighlightStyle::default() {
                            continue;
                        }
                        let start = span
                            .start
                            .saturating_sub(line_start)
                            .min(line_len)
                            .max(cursor);
                        let end = span.end.saturating_sub(line_start).min(line_len);
                        if start < end && line.is_char_boundary(start) && line.is_char_boundary(end)
                        {
                            spans.push((start..end, style));
                            cursor = end;
                        }
                    }
                }
                HighlightedCodeLine {
                    text: line,
                    highlights: spans,
                }
            })
            .collect()
    };

    let arc = Arc::new(highlighted);
    FILE_TREE_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        let state = map.entry(workspace_key).or_default();
        state.highlight_cache = Some(CachedSyntaxHighlight {
            path: path.to_path_buf(),
            lang,
            content_hash,
            theme_key,
            lines: Arc::clone(&arc),
        });
    });
    arc
}

pub fn save_text_file(path: &Path, root: &Path, content: &str) -> Result<(), String> {
    if !is_within_root(path, root) {
        return Err("路径不在当前工作区内。".to_owned());
    }
    let metadata = fs::metadata(path).map_err(|error| format!("保存文件失败：{error}"))?;
    if metadata.is_dir() {
        return Err("不能保存到目录。".to_owned());
    }
    fs::write(path, content.as_bytes()).map_err(|error| format!("保存文件失败：{error}"))
}

/// 另存为：目标可以尚不存在；父目录必须位于工作区内，拒绝覆盖符号链接。
pub fn save_text_file_as(path: &Path, root: &Path, content: &str) -> Result<(), String> {
    let parent_canon = canonical_parent_within_root(path, root)?;
    let name = path
        .file_name()
        .ok_or_else(|| "文件名不能为空。".to_owned())?;
    let target = parent_canon.join(name);
    if let Ok(metadata) = fs::symlink_metadata(&target) {
        if metadata.file_type().is_symlink() {
            return Err("不能保存到符号链接。".to_owned());
        }
        if metadata.is_dir() {
            return Err("不能保存到目录。".to_owned());
        }
    }
    fs::write(&target, content.as_bytes()).map_err(|error| format!("保存文件失败：{error}"))
}

const LINKABLE_FILE_EXTENSIONS: &[&str] = &[
    "md", "markdown", "html", "htm", "docx", "xlsx", "pptx", "pdf", "mp4", "mov", "webm", "m4v",
    "mp3", "wav", "m4a", "ogg", "opus", "flac", "weba", "png", "jpg", "jpeg", "webp", "gif", "bmp",
    "svg", "ico", "ts", "tsx", "js", "jsx", "mjs", "cjs", "rs", "py", "json", "toml", "yaml",
    "yml", "css", "scss", "sh", "bash", "zsh", "ps1", "sql", "go", "java", "c", "cc", "cpp", "h",
    "hpp", "cs", "rb", "php", "swift", "kt", "lua", "txt", "log", "csv", "tsv", "xml", "ini",
    "env",
];

fn token_has_linkable_path(core: &str) -> bool {
    if core.is_empty()
        || core.contains("://")
        || core.contains('`')
        || core.contains('[')
        || core.contains(']')
        || core.chars().any(char::is_whitespace)
    {
        return false;
    }
    if core.starts_with("www.") {
        return false;
    }
    let (path, ranges, column) = parse_file_link_target(core);
    if path.is_empty() || path.contains('[') || path.contains(']') || path.contains(')') {
        return false;
    }
    let path_ref = Path::new(&path);
    let extension = path_ref
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !LINKABLE_FILE_EXTENSIONS.contains(&extension.as_str()) {
        return false;
    }
    !ranges.is_empty()
        || column.is_some()
        || path.contains('/')
        || path.contains('\\')
        || matches!(
            extension.as_str(),
            "md" | "markdown" | "html" | "htm" | "docx" | "xlsx" | "pptx" | "pdf"
        )
}

/// 把会话 Markdown 里的裸本地文件路径（含 `:12`、`#L12-L15` 等行号后缀）转成
/// Markdown 链接，供 TextView 的链接点击处理器打开文件面板并定位行号。
/// 已经处于 Markdown 链接/行内代码/代码块中的内容保持原样。
pub fn linkify_file_references(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut in_fence = false;
    for line in markdown.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            out.push_str(line);
            continue;
        }
        if in_fence {
            out.push_str(line);
            continue;
        }
        let body = line.strip_suffix('\n').unwrap_or(line);
        let newline = if line.ends_with('\n') { "\n" } else { "" };
        let mut cursor = 0usize;
        while cursor < body.len() {
            let Some(character) = body[cursor..].chars().next() else {
                break;
            };
            if character.is_whitespace() || is_link_boundary(character) {
                out.push(character);
                cursor += character.len_utf8();
                continue;
            }
            let token_len = body[cursor..]
                .char_indices()
                .skip(1)
                .find(|(_, next)| next.is_whitespace() || is_link_boundary(*next))
                .map(|(index, _)| index)
                .unwrap_or(body.len() - cursor);
            out.push_str(&linkify_token(&body[cursor..cursor + token_len]));
            cursor += token_len;
        }
        out.push_str(newline);
    }
    out
}

fn is_link_boundary(character: char) -> bool {
    matches!(
        character,
        '（' | '）'
            | '，'
            | '。'
            | '；'
            | '：'
            | '！'
            | '？'
            | '、'
            | '【'
            | '】'
            | '《'
            | '》'
            | '「'
            | '」'
            | '『'
            | '』'
    )
}

fn linkify_token(token: &str) -> String {
    if token.is_empty() || token.contains("](") || token.contains("`") || token.contains("://") {
        return token.to_owned();
    }
    let leading_len = token
        .chars()
        .take_while(|character| {
            matches!(
                character,
                '(' | '['
                    | '{'
                    | '"'
                    | '\''
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
                    | '<'
                    | '（'
                    | '【'
                    | '《'
                    | '「'
                    | '『'
                    | '〈'
                    | '〔'
            )
        })
        .map(char::len_utf8)
        .sum::<usize>();
    let mut core_end = token.len();
    while core_end > leading_len {
        let Some(character) = token[leading_len..core_end].chars().next_back() else {
            break;
        };
        if matches!(
            character,
            ',' | '.'
                | ';'
                | '!'
                | '?'
                | ':'
                | ')'
                | ']'
                | '}'
                | '"'
                | '\''
                | '“'
                | '”'
                | '‘'
                | '’'
                | '，'
                | '。'
                | '；'
                | '：'
                | '！'
                | '？'
                | '、'
                | '）'
                | '】'
                | '》'
                | '」'
                | '』'
                | '>'
        ) {
            core_end -= character.len_utf8();
        } else {
            break;
        }
    }
    if core_end <= leading_len {
        return token.to_owned();
    }
    let leading = &token[..leading_len];
    let core = &token[leading_len..core_end];
    let trailing = &token[core_end..];
    if !token_has_linkable_path(core) {
        return token.to_owned();
    }
    format!("{leading}[{core}](<{core}>){trailing}")
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_TEXT_PREVIEW_BYTES, create_text_file, delete_path, is_within_root, list_directory,
        list_workspace_files, parent_directory, parse_file_link_target, read_file_preview,
        relative_label, rename_path, resolve_file_link, save_text_file, save_text_file_as,
        search_workspace_files,
    };
    use crate::attachments::AttachmentPreview;
    use gpui_kit::ImageFormat;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|time| time.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "nibi-gpui-files-{label}-{}-{suffix}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("create temp root");
        root
    }

    #[test]
    fn lists_directories_first_and_navigates_within_root() {
        let root = temp_root("list");
        fs::create_dir_all(root.join("sub")).expect("mkdir");
        fs::write(root.join("a.txt"), b"alpha").expect("write");
        fs::write(root.join("B.md"), b"# beta").expect("write");
        let entries = list_directory(&root, &root).expect("list");
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].name, "sub");
        assert!(entries[0].is_dir);
        assert_eq!(entries[1].name, "a.txt");
        assert_eq!(entries[1].size_label(), "5 B");
        assert_eq!(entries[2].name, "B.md");
        let sub = root.join("sub");
        assert!(is_within_root(&sub, &root));
        assert_eq!(
            parent_directory(&sub, &root).map(|path| fs::canonicalize(path).expect("canon")),
            Some(fs::canonicalize(&root).expect("canon"))
        );
        assert!(parent_directory(&root, &root).is_none());
        assert_eq!(relative_label(&root, &root), ".");
        assert_eq!(relative_label(&root.join("sub"), &root), "sub");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn creates_new_files_only_inside_root() {
        let root = temp_root("create");
        let target = root.join("new.md");
        create_text_file(&target, &root).expect("create");
        assert_eq!(fs::read_to_string(&target).expect("read"), "");
        assert!(create_text_file(&target, &root).is_err());
        assert!(create_text_file(&root.join("..").join("outside.txt"), &root).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn renames_and_deletes_inside_root_without_escape() {
        let root = temp_root("ops");
        fs::create_dir_all(root.join("dir")).expect("mkdir");
        fs::write(root.join("a.txt"), b"alpha").expect("write");
        let renamed = rename_path(&root.join("a.txt"), "b.txt", &root).expect("rename");
        assert_eq!(
            renamed,
            fs::canonicalize(&root).expect("canon").join("b.txt")
        );
        assert!(!root.join("a.txt").exists());
        fs::write(root.join("c.txt"), b"c").expect("write");
        assert!(rename_path(&root.join("b.txt"), "c.txt", &root).is_err());
        assert!(rename_path(&root.join("b.txt"), "../escape.txt", &root).is_err());
        assert!(rename_path(&root.join(".."), "escape", &root).is_err());
        delete_path(&root.join("b.txt"), &root).expect("delete file");
        assert!(!root.join("b.txt").exists());
        delete_path(&root.join("dir"), &root).expect("delete dir");
        assert!(!root.join("dir").exists());
        assert!(delete_path(&root, &root).is_err());
        assert!(delete_path(&root.join(".."), &root).is_err());
        save_text_file_as(&root.join("out.txt"), &root, "saved").expect("save as");
        assert_eq!(
            fs::read_to_string(root.join("out.txt")).expect("read"),
            "saved"
        );
        assert!(save_text_file_as(&root.join("..").join("x.txt"), &root, "x").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lists_workspace_mention_files_and_skips_ignored_dirs() {
        let root = temp_root("mentions");
        fs::create_dir_all(root.join("src")).expect("mkdir");
        fs::create_dir_all(root.join("node_modules/pkg")).expect("mkdir");
        fs::write(root.join("src/main.rs"), b"fn main() {}").expect("write");
        fs::write(root.join("README.md"), b"# readme").expect("write");
        let entries = list_workspace_files(&root, 100);
        let relative: Vec<&str> = entries
            .iter()
            .map(|entry| entry.relative.as_str())
            .collect();
        assert!(relative.contains(&"src"));
        assert!(relative.contains(&"src/main.rs"));
        assert!(relative.contains(&"README.md"));
        assert!(!relative.iter().any(|path| path.contains("node_modules")));
        assert!(
            entries
                .iter()
                .find(|entry| entry.relative == "src")
                .is_some_and(|entry| entry.is_dir)
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn searches_workspace_files_with_nibiignore_and_fuzzy_ranking() {
        let root = temp_root("search");
        fs::create_dir_all(root.join("src/app")).expect("mkdir");
        fs::create_dir_all(root.join("generated")).expect("mkdir");
        fs::write(root.join("src/app/main.rs"), b"fn main() {}").expect("write");
        fs::write(root.join("src/app/helper.rs"), b"fn helper() {}").expect("write");
        fs::write(root.join("README.md"), b"# readme").expect("write");
        fs::write(root.join("generated/skip.rs"), b"skip").expect("write");
        fs::write(root.join(".nibiignore"), "generated/\n").expect("write ignore");
        let results = search_workspace_files(&root, "main", 10);
        assert_eq!(results[0].relative, "src/app/main.rs");
        assert!(
            !results
                .iter()
                .any(|entry| entry.relative.contains("generated"))
        );
        let results = search_workspace_files(&root, "sm", 10);
        assert!(
            results
                .iter()
                .any(|entry| entry.relative == "src/app/main.rs")
        );
        let results = search_workspace_files(&root, "readme", 10);
        assert_eq!(results[0].relative, "README.md");
        assert!(search_workspace_files(&root, "readme", 0).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_and_resolves_file_links_with_line_ranges() {
        let (path, ranges, column) = parse_file_link_target("src/main.rs:12:3");
        assert_eq!(path, "src/main.rs");
        assert_eq!(ranges.len(), 1);
        assert_eq!((ranges[0].start_line, ranges[0].end_line), (12, 12));
        assert_eq!(column, Some(3));
        let (path, ranges, column) = parse_file_link_target("src/main.rs:30-35,40");
        assert_eq!(path, "src/main.rs");
        assert_eq!(column, None);
        assert_eq!(ranges.len(), 2);
        assert_eq!((ranges[0].start_line, ranges[0].end_line), (30, 35));
        assert_eq!((ranges[1].start_line, ranges[1].end_line), (40, 40));
        let (path, ranges, _) = parse_file_link_target("src/main.rs#L7-L9");
        assert_eq!(path, "src/main.rs");
        assert_eq!((ranges[0].start_line, ranges[0].end_line), (7, 9));

        let root = temp_root("links");
        fs::create_dir_all(root.join("src")).expect("mkdir");
        fs::write(root.join("src/main.rs"), b"line1\nline2\n").expect("write");
        let target = resolve_file_link(&root, "./src/main.rs:2-3").expect("resolve");
        assert_eq!(target.relative.as_deref(), Some("src/main.rs"));
        assert_eq!(target.line_ranges[0].start_line, 2);
        assert_eq!(target.line_ranges[0].end_line, 3);
        let encoded = format!(
            "file:///{}",
            root.join("src/main.rs")
                .to_string_lossy()
                .replace('\\', "/")
        );
        let target = resolve_file_link(&root, &encoded).expect("file url");
        assert_eq!(target.relative.as_deref(), Some("src/main.rs"));
        assert!(resolve_file_link(&root, "../outside.txt").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn linkifies_bare_file_references_without_touching_links_or_code() {
        let input = concat!(
            "看 src/main.rs:12 和 `src/main.rs:99` 与 [文档](README.md)\n",
            "```\n",
            "target/debug/app.rs:1\n",
            "```\n",
            "（src/app/home.rs#L3-L5）以及 https://example.com/a.ts:1",
        );
        let output = super::linkify_file_references(input);
        assert!(
            output.contains("[src/main.rs:12](<src/main.rs:12>)"),
            "{output}"
        );
        assert!(output.contains("`src/main.rs:99`"), "{output}");
        assert!(output.contains("[文档](README.md)"), "{output}");
        assert!(output.contains("target/debug/app.rs:1"), "{output}");
        assert!(
            output.contains("[src/app/home.rs#L3-L5](<src/app/home.rs#L3-L5>)"),
            "{output}"
        );
        assert!(output.contains("https://example.com/a.ts:1"), "{output}");
        assert!(!output.contains("[https://"), "{output}");
        // 第二次应用保持幂等，不重复包裹。
        assert_eq!(super::linkify_file_references(&output), output);
    }

    #[test]
    fn previews_text_images_binary_documents_and_saves_text() {
        let root = temp_root("preview");
        let text_path = root.join("note.md");
        fs::write(&text_path, b"# title\nbody").expect("write");
        let preview = read_file_preview(&text_path, &root).expect("preview");
        assert!(preview.editable);
        assert_eq!(preview.mime, "text/markdown");
        assert_eq!(preview.text_content(), Some("# title\nbody"));
        save_text_file(&text_path, &root, "# changed").expect("save");
        assert_eq!(fs::read_to_string(&text_path).expect("read"), "# changed");
        assert!(save_text_file(&root.join("..").join("outside.txt"), &root, "x").is_err());

        let binary_path = root.join("blob.bin");
        fs::write(&binary_path, [0u8, 1, 2, 3]).expect("write");
        let binary = read_file_preview(&binary_path, &root).expect("binary preview");
        assert!(!binary.editable);
        match binary.preview {
            AttachmentPreview::Unsupported { message } => assert!(message.contains("二进制")),
            other => panic!("unexpected preview: {other:?}"),
        }

        let image_path = root.join("pixel.png");
        fs::write(
            &image_path,
            [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
        )
        .expect("write");
        let image = read_file_preview(&image_path, &root).expect("image preview");
        assert!(!image.editable);
        match image.preview {
            AttachmentPreview::Image { image, mime, .. } => {
                assert_eq!(image.format, ImageFormat::Png);
                assert_eq!(mime, "image/png");
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let media_path = root.join("clip.mp4");
        fs::write(&media_path, b"not really a video").expect("write");
        let media = read_file_preview(&media_path, &root).expect("media preview");
        assert!(!media.editable);
        match media.preview {
            AttachmentPreview::Media { kind, mime, .. } => {
                assert_eq!(kind, "视频");
                assert_eq!(mime, "video/mp4");
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let pdf_path = root.join("broken.pdf");
        fs::write(&pdf_path, b"%PDF-1.4\nnot a valid pdf").expect("write");
        let pdf = read_file_preview(&pdf_path, &root).expect("pdf preview");
        assert!(!pdf.editable);
        assert_eq!(pdf.mime, "application/pdf");
        assert!(matches!(pdf.preview, AttachmentPreview::Unsupported { .. }));

        let big_path = root.join("big.txt");
        fs::write(&big_path, vec![b'a'; MAX_TEXT_PREVIEW_BYTES as usize + 16]).expect("write");
        let big = read_file_preview(&big_path, &root).expect("big preview");
        assert!(!big.editable);
        match big.preview {
            AttachmentPreview::Text {
                shown_bytes,
                truncated,
                ..
            } => {
                assert_eq!(shown_bytes, MAX_TEXT_PREVIEW_BYTES);
                assert!(truncated);
            }
            other => panic!("unexpected preview: {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn creates_directory_and_projects_multi_level_demo_tree() {
        let root = temp_root("tree");
        let sub = root.join("nested");
        super::create_directory(&sub, &root).expect("mkdir inside root");
        assert!(sub.is_dir());
        assert!(super::create_directory(&sub, &root).is_err());
        assert!(super::create_directory(&root.join("..").join("outside"), &root).is_err());

        super::set_demo_file_tree(&root, Some(super::demo_rust_workspace_tree()));
        assert!(super::has_demo_file_tree(&root));
        let rows = super::visible_file_tree_rows(&root, &[], &[]);
        assert!(rows.iter().any(|row| row.relative_path
            == "apps/nibi-desktop-gpui/src/app/render/inspector.rs"
            && row.depth == 5
            && row.git_status == Some(super::FileTreeGitStatus::Modified)));
        assert!(
            rows.iter()
                .any(|row| row.relative_path == "apps" && row.descendant_git_status.is_some())
        );

        let collapsed = super::toggle_tree_dir(&root, "apps", &root.join("apps")).expect("toggle");
        assert!(!collapsed);
        let rows_after = super::visible_file_tree_rows(&root, &[], &[]);
        assert!(
            !rows_after
                .iter()
                .any(|row| row.relative_path.starts_with("apps/"))
        );

        super::clear_file_tree_state(&root);
        assert!(!super::has_demo_file_tree(&root));

        let (demo_path, demo_preview) = super::set_demo_file_preview(
            root.join("lib.rs"),
            "fn main() {}\n".to_owned(),
            "text/plain",
        );
        assert_eq!(super::detect_syntax_language(&demo_path), ("rust", "Rust"));
        assert_eq!(
            super::detect_file_icon_kind(&demo_path),
            super::FileIconKind::Rust
        );
        assert_eq!(demo_preview.text_content(), Some("fn main() {}\n"));
        let virtual_nested = root
            .join("apps")
            .join("nibi-desktop-gpui")
            .join("src")
            .join("theme.rs");
        assert_eq!(
            super::relative_label(&virtual_nested, &root),
            "apps/nibi-desktop-gpui/src/theme.rs"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
