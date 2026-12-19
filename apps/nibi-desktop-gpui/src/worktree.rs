//! 受管 worktree Git adapter、目录布局、孤儿回收与信任身份解析（W1-08）。
//!
//! 语义对齐 `packages/shared/src/managed-worktree`、
//! `packages/services/src/git/managed-worktree/gitWorktreeRepo.ts` 与
//! `packages/services/src/managed-worktree-tasks/reaper.ts`：
//! - 唯一事实源是 `git worktree list --porcelain -z` + 受管目录布局
//!   `<dataBaseDir>/.nibi/worktrees/<4 位小写 hex bucket>/<源仓库 basename>`；
//! - 不缓存、不持久化任何 worktree 副本；
//! - 只支持普通非 bare 仓库（common dir = `<toplevel>/.git`）。

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rusqlite::{Connection, TransactionBehavior};

use crate::project_storage::{
    ManagedWorktreeTaskRef, ProjectDirectories, ReleaseReservedTaskOutcome,
    ReserveCreatedTaskInput, TaskRef, VirtualProject, list_tasks_by_worktree_conn, read_projects,
    release_reserved_task_tx, reserve_created_task_tx, resolve_directories_conn,
};

pub const MANAGED_WORKTREE_HOME_SEGMENTS: [&str; 2] = [".nibi", "worktrees"];
pub const MANAGED_WORKTREE_BUCKET_LENGTH: usize = 4;
#[cfg(target_os = "macos")]
pub const MANAGED_WORKTREE_SPOTLIGHT_MARKER: &str = ".metadata_never_index";
pub const WORKTREE_INCLUDE_FILE: &str = ".worktreeinclude";
pub const MANAGED_WORKTREE_OUTPUT_LIMIT: usize = 32 * 1024;

const MAX_BUCKET_ATTEMPTS: usize = 64;
const STDERR_DETAIL_LIMIT: usize = 2_000;
const GIT_DIRNAME: &str = ".git";
const HEAD_REF: &str = "HEAD";
const WORKTREE_ADD_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const WORKTREE_REMOVE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const FILE_LIST_TIMEOUT: Duration = Duration::from_secs(2 * 60);
const DEFAULT_GIT_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_GIT_OUTPUT_BYTES: usize = 512 * 1024;
const FILE_LIST_OUTPUT_BYTES: usize = 32 * 1024 * 1024;
const CHECK_IGNORE_BATCH: usize = 100;
const CARRY_STAGED_PATCH: &str = ".nibi-carry-staged.patch";
const CARRY_UNSTAGED_PATCH: &str = ".nibi-carry-unstaged.patch";
const GIT_POINTER_PREFIX: &str = "gitdir:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedWorktreeError {
    pub code: String,
    pub detail: Option<String>,
}

impl ManagedWorktreeError {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            detail: None,
        }
    }

    pub fn with_detail(code: impl Into<String>, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self {
            code: code.into(),
            detail: (!detail.is_empty()).then_some(detail),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedWorktreeState {
    Ok,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedWorktreeInfo {
    pub path: String,
    pub bucket: String,
    pub source_root: String,
    pub head: Option<String>,
    pub branch_name: Option<String>,
    pub state: ManagedWorktreeState,
    pub dirty: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedWorktreeEntry {
    pub info: ManagedWorktreeInfo,
    pub creating: bool,
    pub tasks: Vec<ManagedWorktreeTaskRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedWorktreeGroup {
    pub source_root: String,
    pub worktrees: Vec<ManagedWorktreeEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedWorktreeStartHead {
    pub sha: String,
    pub branch_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedWorktreeStartRefs {
    pub head: Option<ManagedWorktreeStartHead>,
    pub local_branches: Vec<String>,
    pub remote_branches: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateManagedWorktreeResult {
    Ok {
        worktree: ManagedWorktreeInfo,
        cwd: String,
    },
    Err(ManagedWorktreeError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoveManagedWorktreeResult {
    Ok,
    Err(ManagedWorktreeError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedWorktreePathParts {
    pub managed_root: PathBuf,
    pub bucket: String,
    pub name: String,
    pub worktree_root: PathBuf,
    pub relative_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedManagedWorktree {
    pub worktree_root: PathBuf,
    pub source_root: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OrphanWorktreeReaperResult {
    pub removed: Vec<String>,
    pub pruned: Vec<String>,
    pub skipped: Vec<String>,
}

// ── 路径与布局 ──────────────────────────────────────────────────────────────

pub fn resolve_managed_worktree_root(data_base_dir: &Path) -> PathBuf {
    data_base_dir
        .join(MANAGED_WORKTREE_HOME_SEGMENTS[0])
        .join(MANAGED_WORKTREE_HOME_SEGMENTS[1])
}

pub fn is_managed_worktree_bucket(value: &str) -> bool {
    value.len() == MANAGED_WORKTREE_BUCKET_LENGTH
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
        path
    }
    #[cfg(not(windows))]
    {
        path
    }
}

pub fn realpath_or(path: &Path) -> PathBuf {
    if let Ok(real) = fs::canonicalize(path) {
        return strip_verbatim_prefix(real);
    }
    // 路径已不存在（例如刚被删除的 worktree 目录）时，规范化仍存在的最长祖先并接回剩余段，
    // 避免 `/var` vs `/private/var`（macOS）或 Windows 短路径别名导致布局解析与归属判断失配。
    let mut tail = Vec::new();
    let mut cursor = path.to_path_buf();
    while let Some(name) = cursor.file_name().map(|name| name.to_os_string()) {
        tail.push(name);
        let Some(parent) = cursor.parent().map(Path::to_path_buf) else {
            break;
        };
        if parent.as_os_str().is_empty() || parent == cursor {
            break;
        }
        if let Ok(real) = fs::canonicalize(&parent) {
            let mut joined = strip_verbatim_prefix(real);
            for part in tail.iter().rev() {
                joined.push(part);
            }
            return joined;
        }
        cursor = parent;
    }
    path.to_path_buf()
}

fn component_key(component: Component<'_>) -> String {
    match component {
        Component::Prefix(prefix) => {
            let text = prefix.as_os_str().to_string_lossy().into_owned();
            if cfg!(windows) {
                format!("prefix:{}", text.to_lowercase())
            } else {
                format!("prefix:{text}")
            }
        }
        Component::RootDir => "root".to_owned(),
        Component::CurDir => "cur".to_owned(),
        Component::ParentDir => "parent".to_owned(),
        Component::Normal(part) => {
            let text = part.to_string_lossy().into_owned();
            if cfg!(windows) {
                format!("normal:{}", text.to_lowercase())
            } else {
                format!("normal:{text}")
            }
        }
    }
}

fn normalized_components(path: &Path) -> Vec<(String, Option<String>)> {
    let mut stack: Vec<(String, Option<String>)> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                let can_pop = stack
                    .last()
                    .is_some_and(|(key, _)| key.starts_with("normal:"));
                if can_pop {
                    stack.pop();
                }
            }
            other => {
                let key = component_key(other);
                let original = match other {
                    Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
                    _ => None,
                };
                stack.push((key, original));
            }
        }
    }
    stack
}

pub fn is_same_path(left: &Path, right: &Path) -> bool {
    let left_components: Vec<String> = normalized_components(left)
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    let right_components: Vec<String> = normalized_components(right)
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    left_components == right_components
}

/// `to` 相对 `from` 的路径（与 Node `path.relative(from, to)` 相同的词法语义）；
/// 不在 `from` 之内或不在同一根时返回 `None`。
pub fn path_relative(from: &Path, to: &Path) -> Option<PathBuf> {
    let from_components = normalized_components(from);
    let to_components = normalized_components(to);
    if from_components.len() > to_components.len() {
        return None;
    }
    for ((from_key, _), (to_key, _)) in from_components.iter().zip(to_components.iter()) {
        if from_key != to_key {
            return None;
        }
    }
    let mut result = PathBuf::new();
    for (_, original) in to_components.iter().skip(from_components.len()) {
        result.push(original.as_deref()?);
    }
    Some(result)
}

/// `candidate` 是否位于 `parent` 之内（含相等）。
pub fn is_path_inside(parent: &Path, candidate: &Path) -> bool {
    path_relative(parent, candidate).is_some()
}

/// 词法或 realpath 别名（macOS `/var` → `/private/var`、Windows 短路径）下是否同一路径。
pub fn same_path_resolved(left: &Path, right: &Path) -> bool {
    is_same_path(left, right) || is_same_path(&realpath_or(left), &realpath_or(right))
}

/// 词法或 realpath 别名下 `candidate` 是否位于 `parent` 之内（含相等）。
pub fn is_path_inside_resolved(parent: &Path, candidate: &Path) -> bool {
    is_path_inside(parent, candidate)
        || is_path_inside(&realpath_or(parent), &realpath_or(candidate))
}

/// 解析 `<managedRoot>/<bucket>/<name>[/<relativePath>]`。调用方负责先 realpath。
pub fn parse_managed_worktree_path(
    managed_root: &Path,
    candidate_path: &Path,
) -> Option<ManagedWorktreePathParts> {
    let relative = path_relative(managed_root, candidate_path)?;
    let segments: Vec<String> = relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let bucket = segments.first()?.clone();
    let name = segments.get(1)?.clone();
    if name.is_empty() || !is_managed_worktree_bucket(&bucket) {
        return None;
    }
    let worktree_root = managed_root.join(&bucket).join(&name);
    let relative_path = segments[2..].join(std::path::MAIN_SEPARATOR_STR);
    Some(ManagedWorktreePathParts {
        managed_root: managed_root.to_path_buf(),
        bucket,
        name,
        worktree_root,
        relative_path,
    })
}

pub fn managed_worktree_directory_name(source_root: &Path) -> String {
    source_root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| source_root.to_string_lossy().into_owned())
}

/// 项目根目录映射进新 worktree：位于源仓库内的 root 映射为 worktree 内对应路径，
/// 其他 root 原样保留，并去掉 cwd 本身（避免把源仓库写权限交给 worktree 任务）。
pub fn map_project_roots_into_worktree(
    roots: &[String],
    source_root: &Path,
    worktree_root: &Path,
    cwd: &Path,
) -> Vec<String> {
    let real_source = realpath_or(source_root);
    let real_cwd = realpath_or(cwd);
    let mut mapped: Vec<String> = Vec::new();
    for root in roots {
        let root_path = Path::new(root);
        let real_root = realpath_or(root_path);
        let target = match path_relative(&real_source, &real_root)
            .or_else(|| path_relative(source_root, root_path))
        {
            Some(relative) if relative.as_os_str().is_empty() => worktree_root.to_path_buf(),
            Some(relative) => worktree_root.join(relative),
            None => root_path.to_path_buf(),
        };
        if is_same_path(&target, cwd) || is_same_path(&realpath_or(&target), &real_cwd) {
            continue;
        }
        let text = target.to_string_lossy().into_owned();
        if !mapped
            .iter()
            .any(|existing| same_path_resolved(Path::new(existing), &target))
        {
            mapped.push(text);
        }
    }
    mapped
}

fn path_exists(path: &Path) -> bool {
    fs::metadata(path).is_ok()
}

// ── Git 命令执行 ────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct GitCommandOutput {
    exit_code: i32,
    timed_out: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    stdout_truncated: bool,
}

impl GitCommandOutput {
    fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

    fn stdout_trimmed(&self) -> String {
        self.stdout_text().trim().to_owned()
    }

    fn stderr_detail(&self) -> String {
        let primary = if self.stderr.iter().any(|byte| !byte.is_ascii_whitespace()) {
            self.stderr_text()
        } else {
            self.stdout_text()
        };
        truncate_chars(primary.trim(), STDERR_DETAIL_LIMIT)
    }

    fn ok(&self) -> bool {
        self.exit_code == 0 && !self.timed_out
    }
}

fn truncate_chars(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        return value.to_owned();
    }
    value.chars().take(limit).collect()
}

fn read_capped<R: Read>(mut reader: R, limit: usize) -> (Vec<u8>, bool) {
    let mut data = Vec::new();
    let mut buffer = [0u8; 8192];
    let mut truncated = false;
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                if data.len() < limit {
                    let take = (limit - data.len()).min(read);
                    data.extend_from_slice(&buffer[..take]);
                    if take < read {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    (data, truncated)
}

fn run_git(
    cwd: &Path,
    args: &[&str],
    timeout: Duration,
    max_output: usize,
    stdin: Option<&str>,
) -> GitCommandOutput {
    let mut command = Command::new("git");
    command
        .arg("--no-pager")
        .arg("-C")
        .arg(cwd)
        .arg("-c")
        .arg("core.quotepath=false")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_QUARANTINE_PATH")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::platform::hide_console(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return GitCommandOutput {
                exit_code: 127,
                timed_out: false,
                stdout: Vec::new(),
                stderr: format!("无法运行 git：{error}").into_bytes(),
                stdout_truncated: false,
            };
        }
    };
    if let Some(input) = stdin
        && let Some(mut handle) = child.stdin.take()
    {
        let _ = handle.write_all(input.as_bytes());
    }
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_reader = thread::spawn(move || {
        stdout_pipe
            .map(|pipe| read_capped(pipe, max_output))
            .unwrap_or_default()
    });
    let stderr_reader = thread::spawn(move || {
        stderr_pipe
            .map(|pipe| read_capped(pipe, max_output))
            .unwrap_or_default()
    });
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    let _ = child.kill();
                    break child.wait().ok();
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                let _ = child.kill();
                break child.wait().ok();
            }
        }
    };
    let (stdout, stdout_truncated) = stdout_reader.join().unwrap_or_default();
    let (stderr, _) = stderr_reader.join().unwrap_or_default();
    GitCommandOutput {
        exit_code: if timed_out {
            -1
        } else {
            status.and_then(|status| status.code()).unwrap_or(-1)
        },
        timed_out,
        stdout,
        stderr,
        stdout_truncated,
    }
}

// ── 受管 worktree Git Adapter ───────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
struct PorcelainWorktree {
    path: String,
    head: Option<String>,
    branch_name: Option<String>,
    prunable: bool,
    bare: bool,
}

fn parse_porcelain_records(output: &str) -> Vec<PorcelainWorktree> {
    let mut records = Vec::new();
    let mut current: Option<PorcelainWorktree> = None;
    for field in output.split('\0') {
        if field.is_empty() {
            if let Some(record) = current.take() {
                records.push(record);
            }
            continue;
        }
        let (key, value) = match field.split_once(' ') {
            Some((key, value)) => (key, value),
            None => (field, ""),
        };
        if key == "worktree" {
            if let Some(record) = current.take() {
                records.push(record);
            }
            current = Some(PorcelainWorktree {
                path: value.to_owned(),
                head: None,
                branch_name: None,
                prunable: false,
                bare: false,
            });
            continue;
        }
        let Some(record) = current.as_mut() else {
            continue;
        };
        match key {
            "HEAD" => record.head = (!value.is_empty()).then(|| value.to_owned()),
            "branch" => {
                record.branch_name = Some(
                    value
                        .strip_prefix("refs/heads/")
                        .unwrap_or(value)
                        .to_owned(),
                );
            }
            "prunable" => record.prunable = true,
            "bare" => record.bare = true,
            _ => {}
        }
    }
    if let Some(record) = current {
        records.push(record);
    }
    records
}

#[derive(Debug, Clone)]
struct SourceRepository {
    checkout_root: PathBuf,
    source_root: PathBuf,
    relative_cwd: PathBuf,
}

#[derive(Debug, Clone)]
struct CarriedChanges {
    staged: Vec<u8>,
    unstaged: Vec<u8>,
    untracked: Vec<String>,
    count: usize,
}

#[derive(Debug, Clone)]
pub struct CreateManagedWorktreeRequest {
    pub source_path: PathBuf,
    pub start_ref: Option<String>,
    pub carry_changes: bool,
}

#[derive(Debug, Clone)]
pub struct RemoveManagedWorktreeRequest {
    pub path: PathBuf,
    pub force: bool,
}

#[derive(Clone)]
pub struct ManagedWorktreeGit {
    data_base_dir: PathBuf,
}

impl ManagedWorktreeGit {
    pub fn new(data_base_dir: PathBuf) -> Self {
        Self { data_base_dir }
    }

    pub fn data_base_dir(&self) -> &Path {
        &self.data_base_dir
    }

    fn managed_root(&self) -> PathBuf {
        resolve_managed_worktree_root(&self.data_base_dir)
    }

    fn resolve_source_repository(&self, source_path: &Path) -> Option<SourceRepository> {
        let real_source = realpath_or(source_path);
        let result = run_git(
            &real_source,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--show-toplevel",
                "--git-common-dir",
            ],
            DEFAULT_GIT_TIMEOUT,
            DEFAULT_GIT_OUTPUT_BYTES,
            None,
        );
        if !result.ok() {
            return None;
        }
        let stdout = result.stdout_text();
        let mut lines = stdout.lines().filter(|line| !line.trim().is_empty());
        let toplevel = lines.next()?.trim().to_owned();
        let common_dir = lines.next()?.trim().to_owned();
        if toplevel.is_empty() || common_dir.is_empty() {
            return None;
        }
        let checkout_root = realpath_or(Path::new(&toplevel));
        let real_common = realpath_or(Path::new(&common_dir));
        if real_common.file_name().and_then(|name| name.to_str()) != Some(GIT_DIRNAME) {
            return None;
        }
        let source_root = real_common.parent()?.to_path_buf();
        let relative_cwd = path_relative(&checkout_root, &real_source).unwrap_or_default();
        Some(SourceRepository {
            checkout_root,
            source_root,
            relative_cwd,
        })
    }

    fn list_porcelain(&self, source_root: &Path) -> Option<Vec<PorcelainWorktree>> {
        let result = run_git(
            source_root,
            &["worktree", "list", "--porcelain", "-z"],
            DEFAULT_GIT_TIMEOUT,
            DEFAULT_GIT_OUTPUT_BYTES,
            None,
        );
        result
            .ok()
            .then(|| parse_porcelain_records(&result.stdout_text()))
    }

    fn to_managed_info(
        &self,
        record: &PorcelainWorktree,
        source_root: &str,
        real_managed_root: &Path,
    ) -> Option<ManagedWorktreeInfo> {
        if record.bare {
            return None;
        }
        let record_path = PathBuf::from(&record.path);
        let exists = !record.prunable && path_exists(&record_path);
        let candidate = if exists {
            realpath_or(&record_path)
        } else {
            record_path.clone()
        };
        let parts = parse_managed_worktree_path(real_managed_root, &candidate)?;
        if !parts.relative_path.is_empty() {
            return None;
        }
        if exists {
            let dot_git = candidate.join(GIT_DIRNAME);
            if !fs::metadata(&dot_git).is_ok_and(|metadata| metadata.is_file()) {
                return None;
            }
        }
        let dirty = if exists {
            self.is_dirty(&candidate)
        } else {
            None
        };
        Some(ManagedWorktreeInfo {
            path: candidate.to_string_lossy().into_owned(),
            bucket: parts.bucket,
            source_root: source_root.to_owned(),
            head: exists.then(|| record.head.clone()).flatten(),
            branch_name: exists.then(|| record.branch_name.clone()).flatten(),
            state: if exists {
                ManagedWorktreeState::Ok
            } else {
                ManagedWorktreeState::Missing
            },
            dirty,
        })
    }

    pub fn list(&self, source_path: &Path) -> Result<ListManagedWorktreesResult, String> {
        let Some(source) = self.resolve_source_repository(source_path) else {
            return Ok(ListManagedWorktreesResult {
                source_root: None,
                worktrees: Vec::new(),
            });
        };
        let source_root_text = source.source_root.to_string_lossy().into_owned();
        let root = self.managed_root();
        if !path_exists(&root) {
            return Ok(ListManagedWorktreesResult {
                source_root: Some(source_root_text),
                worktrees: Vec::new(),
            });
        }
        let real_managed_root = realpath_or(&root);
        let records = self.list_porcelain(&source.source_root).unwrap_or_default();
        let mut worktrees = Vec::new();
        for record in &records {
            if let Some(info) = self.to_managed_info(record, &source_root_text, &real_managed_root)
            {
                worktrees.push(info);
            }
        }
        Ok(ListManagedWorktreesResult {
            source_root: Some(source_root_text),
            worktrees,
        })
    }

    pub fn is_dirty(&self, worktree_root: &Path) -> Option<bool> {
        let status = run_git(
            worktree_root,
            &["status", "--porcelain", "-z", "--untracked-files=normal"],
            DEFAULT_GIT_TIMEOUT,
            DEFAULT_GIT_OUTPUT_BYTES,
            None,
        );
        if status.ok() {
            Some(!status.stdout.is_empty())
        } else {
            None
        }
    }

    fn ensure_managed_root(&self) -> Result<PathBuf, String> {
        let root = self.managed_root();
        fs::create_dir_all(&root)
            .map_err(|error| format!("创建受管 worktree 根目录失败：{error}"))?;
        #[cfg(target_os = "macos")]
        {
            let marker = root.join(MANAGED_WORKTREE_SPOTLIGHT_MARKER);
            if !path_exists(&marker) {
                fs::write(&marker, b"")
                    .map_err(|error| format!("写入 Spotlight 标记失败：{error}"))?;
            }
        }
        Ok(realpath_or(&root))
    }

    fn allocate_bucket(&self, real_managed_root: &Path) -> Result<Option<PathBuf>, String> {
        let mut random = [0u8; 2];
        for _ in 0..MAX_BUCKET_ATTEMPTS {
            if ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut random)
                .is_err()
            {
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_nanos())
                    .unwrap_or_default();
                random[0] = (nanos & 0xff) as u8;
                random[1] = ((nanos >> 8) & 0xff) as u8;
            }
            let bucket = format!("{:02x}{:02x}", random[0], random[1]);
            let bucket_dir = real_managed_root.join(&bucket);
            match fs::create_dir(&bucket_dir) {
                Ok(()) => return Ok(Some(bucket_dir)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(format!(
                        "分配 worktree 目录失败（{}）：{error}",
                        bucket_dir.display()
                    ));
                }
            }
        }
        Ok(None)
    }

    fn read_carried_changes(
        &self,
        checkout_root: &Path,
        commit: &str,
    ) -> Result<CarriedChanges, String> {
        let read = |args: &[&str]| -> Result<GitCommandOutput, String> {
            let result = run_git(
                checkout_root,
                args,
                FILE_LIST_TIMEOUT,
                FILE_LIST_OUTPUT_BYTES,
                None,
            );
            if !result.ok() || result.stdout_truncated {
                let detail = if result.stdout_truncated {
                    "output too large".to_owned()
                } else {
                    result.stderr_detail()
                };
                let detail = if detail.is_empty() {
                    format!("exit code {}", result.exit_code)
                } else {
                    detail
                };
                return Err(format!(
                    "git {} failed: {detail}",
                    args.first().unwrap_or(&"")
                ));
            }
            Ok(result)
        };
        let staged = read(&["diff", "--cached", "--binary", commit])?.stdout;
        let unstaged = read(&["diff", "--binary"])?.stdout;
        let mut changed: BTreeSet<String> = BTreeSet::new();
        for raw in [
            read(&["diff", "--cached", "--name-only", "-z", commit])?.stdout,
            read(&["diff", "--name-only", "-z"])?.stdout,
            read(&["ls-files", "--others", "--exclude-standard", "-z"])?.stdout,
        ] {
            for path in String::from_utf8_lossy(&raw).split('\0') {
                if !path.is_empty() {
                    changed.insert(path.to_owned());
                }
            }
        }
        let untracked = read(&["ls-files", "--others", "--exclude-standard", "-z"])?
            .stdout_text()
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_owned)
            .collect();
        Ok(CarriedChanges {
            staged,
            unstaged,
            untracked,
            count: changed.len(),
        })
    }

    fn apply_carried_changes(
        &self,
        checkout_root: &Path,
        bucket_dir: &Path,
        worktree_root: &Path,
        changes: &CarriedChanges,
    ) -> Result<(), String> {
        let apply = |name: &str, patch: &[u8], args: &[&str]| -> Result<(), String> {
            if patch.is_empty() {
                return Ok(());
            }
            let file = bucket_dir.join(name);
            fs::write(&file, patch).map_err(|error| format!("{name}: {error}"))?;
            let file_text = file.to_string_lossy().into_owned();
            let mut command_args: Vec<&str> = vec!["apply"];
            command_args.extend_from_slice(args);
            command_args.push("--binary");
            command_args.push(&file_text);
            let applied = run_git(
                worktree_root,
                &command_args,
                DEFAULT_GIT_TIMEOUT,
                DEFAULT_GIT_OUTPUT_BYTES,
                None,
            );
            let result = if applied.ok() {
                Ok(())
            } else {
                let detail = applied.stderr_detail();
                Err(format!(
                    "git apply failed: {}",
                    if detail.is_empty() {
                        applied.exit_code.to_string()
                    } else {
                        detail
                    }
                ))
            };
            let _ = fs::remove_file(&file);
            result
        };
        apply(CARRY_STAGED_PATCH, &changes.staged, &["--index"])?;
        apply(CARRY_UNSTAGED_PATCH, &changes.unstaged, &[])?;
        for path in &changes.untracked {
            copy_one(checkout_root, worktree_root, path)?;
        }
        Ok(())
    }

    fn rollback(&self, source_root: &Path, bucket_dir: &Path, worktree_root: &Path) {
        let worktree_arg = worktree_root.to_string_lossy().into_owned();
        let _ = run_git(
            source_root,
            &["worktree", "remove", "--force", &worktree_arg],
            WORKTREE_REMOVE_TIMEOUT,
            DEFAULT_GIT_OUTPUT_BYTES,
            None,
        );
        let _ = fs::remove_dir_all(bucket_dir);
        let _ = run_git(
            source_root,
            &["worktree", "prune"],
            DEFAULT_GIT_TIMEOUT,
            DEFAULT_GIT_OUTPUT_BYTES,
            None,
        );
    }

    pub fn create(
        &self,
        request: &CreateManagedWorktreeRequest,
        mut on_output: impl FnMut(&str),
        mut on_path_allocated: impl FnMut(&Path),
    ) -> Result<CreateManagedWorktreeResult, String> {
        on_output("[info] Starting worktree creation\n");
        let Some(source) = self.resolve_source_repository(&request.source_path) else {
            return Ok(CreateManagedWorktreeResult::Err(ManagedWorktreeError::new(
                "not-repository",
            )));
        };
        let explicit_ref = request
            .start_ref
            .as_deref()
            .map(str::trim)
            .unwrap_or_default();
        if request.carry_changes && !explicit_ref.is_empty() {
            return Ok(CreateManagedWorktreeResult::Err(ManagedWorktreeError::new(
                "invalid-start-ref",
            )));
        }
        let start_ref = if explicit_ref.is_empty() {
            HEAD_REF
        } else {
            explicit_ref
        };
        let spec = format!("{start_ref}^{{commit}}");
        let resolved = run_git(
            &source.checkout_root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &spec,
            ],
            DEFAULT_GIT_TIMEOUT,
            DEFAULT_GIT_OUTPUT_BYTES,
            None,
        );
        let commit = resolved.stdout_trimmed();
        if !resolved.ok() || commit.is_empty() {
            return Ok(CreateManagedWorktreeResult::Err(
                ManagedWorktreeError::with_detail("invalid-start-ref", start_ref),
            ));
        }
        if !source.relative_cwd.as_os_str().is_empty() {
            let subdir = normalize_git_path(&source.relative_cwd.to_string_lossy());
            let tree_path = format!("{commit}:{subdir}");
            let kind = run_git(
                &source.checkout_root,
                &["cat-file", "-t", &tree_path],
                DEFAULT_GIT_TIMEOUT,
                DEFAULT_GIT_OUTPUT_BYTES,
                None,
            );
            if !kind.ok() || kind.stdout_trimmed() != "tree" {
                return Ok(CreateManagedWorktreeResult::Err(
                    ManagedWorktreeError::with_detail(
                        "start-ref-missing-subdir",
                        source.relative_cwd.to_string_lossy().into_owned(),
                    ),
                ));
            }
        }
        let carried = if request.carry_changes {
            match self.read_carried_changes(&source.checkout_root, &commit) {
                Ok(changes) => Some(changes),
                Err(detail) => {
                    on_output(&format!(
                        "[error] Failed to read uncommitted changes: {detail}\n"
                    ));
                    return Ok(CreateManagedWorktreeResult::Err(
                        ManagedWorktreeError::with_detail("carry-failed", detail),
                    ));
                }
            }
        } else {
            None
        };
        let real_managed_root = self.ensure_managed_root()?;
        let Some(bucket_dir) = self.allocate_bucket(&real_managed_root)? else {
            return Ok(CreateManagedWorktreeResult::Err(ManagedWorktreeError::new(
                "bucket-exhausted",
            )));
        };
        let directory_name = managed_worktree_directory_name(&source.source_root);
        let worktree_root = bucket_dir.join(directory_name);
        on_path_allocated(&worktree_root);
        let worktree_root_text = worktree_root.to_string_lossy().into_owned();
        let added = run_git(
            &source.checkout_root,
            &["worktree", "add", "--detach", &worktree_root_text, &commit],
            WORKTREE_ADD_TIMEOUT,
            DEFAULT_GIT_OUTPUT_BYTES,
            None,
        );
        let output_text = format!("{}{}", added.stdout_text(), added.stderr_text());
        if !output_text.is_empty() {
            on_output(&output_text);
        }
        if !added.ok() {
            let _ = fs::remove_dir_all(&bucket_dir);
            let _ = run_git(
                &source.source_root,
                &["worktree", "prune"],
                DEFAULT_GIT_TIMEOUT,
                DEFAULT_GIT_OUTPUT_BYTES,
                None,
            );
            crate::logging::warn(
                "worktree",
                &format!(
                    "worktree add 失败 source={} bucket={}",
                    source.source_root.display(),
                    bucket_dir
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                ),
            );
            return Ok(CreateManagedWorktreeResult::Err(
                ManagedWorktreeError::with_detail("git-failed", added.stderr_detail()),
            ));
        }
        let real_worktree_root = realpath_or(&worktree_root);
        on_output(&format!(
            "Worktree created at {}\n",
            real_worktree_root.display()
        ));
        if let Some(carried) = carried.as_ref() {
            if let Err(detail) = self.apply_carried_changes(
                &source.checkout_root,
                &bucket_dir,
                &real_worktree_root,
                carried,
            ) {
                on_output(&format!(
                    "[error] Failed to carry uncommitted changes: {detail}\n"
                ));
                self.rollback(&source.source_root, &bucket_dir, &real_worktree_root);
                return Ok(CreateManagedWorktreeResult::Err(
                    ManagedWorktreeError::with_detail("carry-failed", detail),
                ));
            }
            let plural = if carried.count == 1 { "" } else { "s" };
            on_output(&format!(
                "Carried {} changed file{plural} from {}\n",
                carried.count,
                source.checkout_root.display()
            ));
        }
        match copy_included_files(&source.source_root, &real_worktree_root) {
            Ok(copied) => {
                if copied > 0 {
                    let plural = if copied == 1 { "" } else { "s" };
                    on_output(&format!(
                        "Copied {copied} file{plural} from {WORKTREE_INCLUDE_FILE}\n"
                    ));
                }
            }
            Err(detail) => {
                on_output(&format!("[error] Failed to copy {detail}\n"));
                self.rollback(&source.source_root, &bucket_dir, &real_worktree_root);
                return Ok(CreateManagedWorktreeResult::Err(
                    ManagedWorktreeError::with_detail("copy-failed", detail),
                ));
            }
        }
        crate::logging::info(
            "worktree",
            &format!(
                "managed worktree created source={} path={}",
                source.source_root.display(),
                real_worktree_root.display()
            ),
        );
        let cwd = if source.relative_cwd.as_os_str().is_empty() {
            real_worktree_root.clone()
        } else {
            real_worktree_root.join(&source.relative_cwd)
        };
        Ok(CreateManagedWorktreeResult::Ok {
            worktree: ManagedWorktreeInfo {
                path: real_worktree_root.to_string_lossy().into_owned(),
                bucket: bucket_dir
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                source_root: source.source_root.to_string_lossy().into_owned(),
                head: Some(commit),
                branch_name: None,
                state: ManagedWorktreeState::Ok,
                dirty: Some(false),
            },
            cwd: cwd.to_string_lossy().into_owned(),
        })
    }

    pub fn resolve_managed_worktree(&self, path: &Path) -> Option<ResolvedManagedWorktree> {
        let root = self.managed_root();
        if !path_exists(&root) {
            return None;
        }
        let parts = parse_managed_worktree_path(&realpath_or(&root), &realpath_or(path))?;
        if !path_exists(&parts.worktree_root) {
            return None;
        }
        let source = self.resolve_source_repository(&parts.worktree_root)?;
        if !is_same_path(&source.checkout_root, &parts.worktree_root) {
            return None;
        }
        let records = self.list_porcelain(&source.source_root).unwrap_or_default();
        let registered = records.iter().any(|record| {
            is_same_path(&realpath_or(Path::new(&record.path)), &parts.worktree_root)
        });
        if !registered {
            return None;
        }
        Some(ResolvedManagedWorktree {
            worktree_root: parts.worktree_root,
            source_root: source.source_root,
        })
    }

    pub fn remove(&self, request: &RemoveManagedWorktreeRequest) -> RemoveManagedWorktreeResult {
        let Some(managed) = self.resolve_managed_worktree(&request.path) else {
            return RemoveManagedWorktreeResult::Err(ManagedWorktreeError::new("not-managed"));
        };
        if !is_same_path(&managed.worktree_root, &realpath_or(&request.path)) {
            return RemoveManagedWorktreeResult::Err(ManagedWorktreeError::new("not-managed"));
        }
        if !request.force {
            let status = run_git(
                &managed.worktree_root,
                &["status", "--porcelain", "-z", "--untracked-files=normal"],
                DEFAULT_GIT_TIMEOUT,
                DEFAULT_GIT_OUTPUT_BYTES,
                None,
            );
            if !status.ok() {
                return RemoveManagedWorktreeResult::Err(ManagedWorktreeError::with_detail(
                    "git-failed",
                    status.stderr_detail(),
                ));
            }
            if !status.stdout.is_empty() {
                return RemoveManagedWorktreeResult::Err(ManagedWorktreeError::new(
                    "worktree-dirty",
                ));
            }
        }
        let worktree_root_text = managed.worktree_root.to_string_lossy().into_owned();
        let mut args = vec!["worktree", "remove"];
        if request.force {
            args.push("--force");
        }
        args.push(&worktree_root_text);
        let removed = run_git(
            &managed.source_root,
            &args,
            WORKTREE_REMOVE_TIMEOUT,
            DEFAULT_GIT_OUTPUT_BYTES,
            None,
        );
        if !removed.ok() {
            return RemoveManagedWorktreeResult::Err(ManagedWorktreeError::with_detail(
                "git-failed",
                removed.stderr_detail(),
            ));
        }
        if let Some(bucket_dir) = managed.worktree_root.parent() {
            let _ = fs::remove_dir(bucket_dir);
        }
        crate::logging::info(
            "worktree",
            &format!(
                "managed worktree removed source={} path={}",
                managed.source_root.display(),
                managed.worktree_root.display()
            ),
        );
        RemoveManagedWorktreeResult::Ok
    }

    pub fn prune(&self, source_path: &Path) -> Result<(), String> {
        let Some(source) = self.resolve_source_repository(source_path) else {
            return Ok(());
        };
        let _ = run_git(
            &source.source_root,
            &["worktree", "prune"],
            DEFAULT_GIT_TIMEOUT,
            DEFAULT_GIT_OUTPUT_BYTES,
            None,
        );
        Ok(())
    }

    pub fn list_start_refs(&self, source_path: &Path) -> Option<ManagedWorktreeStartRefs> {
        let source = self.resolve_source_repository(source_path)?;
        let head_result = run_git(
            &source.checkout_root,
            &["rev-parse", "--verify", "--quiet", "HEAD"],
            DEFAULT_GIT_TIMEOUT,
            DEFAULT_GIT_OUTPUT_BYTES,
            None,
        );
        let branch_result = run_git(
            &source.checkout_root,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            DEFAULT_GIT_TIMEOUT,
            DEFAULT_GIT_OUTPUT_BYTES,
            None,
        );
        let refs_result = run_git(
            &source.checkout_root,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/heads",
                "refs/remotes",
            ],
            DEFAULT_GIT_TIMEOUT,
            DEFAULT_GIT_OUTPUT_BYTES,
            None,
        );
        let sha = if head_result.ok() {
            head_result.stdout_trimmed()
        } else {
            String::new()
        };
        let mut local_branches = Vec::new();
        let mut remote_branches = Vec::new();
        for reference in refs_result
            .stdout_text()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            if let Some(branch) = reference.strip_prefix("refs/heads/") {
                local_branches.push(branch.to_owned());
            } else if let Some(branch) = reference.strip_prefix("refs/remotes/")
                && !branch.ends_with("/HEAD")
            {
                remote_branches.push(branch.to_owned());
            }
        }
        Some(ManagedWorktreeStartRefs {
            head: (!sha.is_empty()).then(|| ManagedWorktreeStartHead {
                sha,
                branch_name: if branch_result.ok() {
                    let branch = branch_result.stdout_trimmed();
                    (!branch.is_empty()).then_some(branch)
                } else {
                    None
                },
            }),
            local_branches,
            remote_branches,
        })
    }

    /// Host 启动期的受管 worktree 孤儿回收（对齐 Node `reapOrphanedWorktrees`）。
    pub fn reap_orphaned_worktrees(
        &self,
        projects: &[VirtualProject],
        is_creating_at: impl Fn(&str) -> bool,
        list_tasks_by_worktree: impl Fn(&str) -> Vec<ManagedWorktreeTaskRef>,
    ) -> OrphanWorktreeReaperResult {
        let mut result = OrphanWorktreeReaperResult::default();
        let managed_root = self.managed_root();
        if !path_exists(&managed_root) {
            return result;
        }
        let mut source_roots: BTreeSet<String> = BTreeSet::new();
        for project in projects.iter().filter(|project| !project.deleted) {
            for root in &project.roots {
                source_roots.insert(root.root_path.clone());
            }
        }
        let mut known_source_roots: Vec<String> = Vec::new();
        let mut registered: HashMap<String, String> = HashMap::new();
        for root_path in &source_roots {
            let listed = match self.list(Path::new(root_path)) {
                Ok(listed) => listed,
                Err(_) => continue,
            };
            let Some(listed_source_root) = listed.source_root else {
                continue;
            };
            let real_source = realpath_or(Path::new(&listed_source_root))
                .to_string_lossy()
                .into_owned();
            if !known_source_roots
                .iter()
                .any(|known| same_path_resolved(Path::new(known), Path::new(&real_source)))
            {
                known_source_roots.push(real_source.clone());
            }
            for worktree in listed.worktrees {
                if worktree.state == ManagedWorktreeState::Missing {
                    if !result.pruned.iter().any(|root| {
                        same_path_resolved(Path::new(root), Path::new(&listed_source_root))
                    }) {
                        let _ = self.prune(Path::new(&listed_source_root));
                        result.pruned.push(listed_source_root.clone());
                    }
                    continue;
                }
                registered.insert(worktree.path, listed_source_root.clone());
            }
        }
        if registered.is_empty() && known_source_roots.is_empty() {
            return result;
        }
        let real_managed_root = realpath_or(&managed_root);
        let buckets = match fs::read_dir(&managed_root) {
            Ok(entries) => entries.flatten().collect::<Vec<_>>(),
            Err(_) => Vec::new(),
        };
        for bucket_entry in buckets {
            if !bucket_entry
                .file_type()
                .map(|file_type| file_type.is_dir())
                .unwrap_or(false)
            {
                continue;
            }
            let bucket_name = bucket_entry.file_name().to_string_lossy().into_owned();
            if !is_managed_worktree_bucket(&bucket_name) {
                continue;
            }
            let bucket_dir = managed_root.join(&bucket_name);
            let entries = match fs::read_dir(&bucket_dir) {
                Ok(entries) => entries.flatten().collect::<Vec<_>>(),
                Err(_) => Vec::new(),
            };
            if entries.is_empty() {
                let _ = fs::remove_dir(&bucket_dir);
                continue;
            }
            let mut removed_in_bucket = false;
            for entry in entries {
                if !entry
                    .file_type()
                    .map(|file_type| file_type.is_dir())
                    .unwrap_or(false)
                {
                    continue;
                }
                let candidate = bucket_dir.join(entry.file_name());
                let candidate_text = candidate.to_string_lossy().into_owned();
                if registered
                    .keys()
                    .any(|path| same_path_resolved(Path::new(path), &candidate))
                {
                    continue;
                }
                if is_creating_at(&candidate_text) {
                    continue;
                }
                let Some(parts) =
                    parse_managed_worktree_path(&real_managed_root, &realpath_or(&candidate))
                else {
                    continue;
                };
                if !parts.relative_path.is_empty() {
                    continue;
                }
                let worktree_text = parts.worktree_root.to_string_lossy().into_owned();
                if !list_tasks_by_worktree(&worktree_text).is_empty() {
                    continue;
                }
                let Some(source_root) = resolve_source_root_from_checkout(&parts.worktree_root)
                else {
                    result.skipped.push(worktree_text);
                    continue;
                };
                if !known_source_roots.iter().any(|known| {
                    same_path_resolved(Path::new(known.as_str()), Path::new(source_root.as_str()))
                }) {
                    result.skipped.push(worktree_text);
                    continue;
                }
                let _ = fs::remove_dir_all(&parts.worktree_root);
                result.removed.push(worktree_text);
                removed_in_bucket = true;
            }
            if removed_in_bucket {
                let _ = fs::remove_dir(&bucket_dir);
            }
        }
        result
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListManagedWorktreesResult {
    pub source_root: Option<String>,
    pub worktrees: Vec<ManagedWorktreeInfo>,
}

fn normalize_git_path(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches('/').to_owned()
}

fn resolve_source_root_from_checkout(worktree_root: &Path) -> Option<String> {
    let content = fs::read_to_string(worktree_root.join(GIT_DIRNAME)).ok()?;
    let line = content.lines().next().unwrap_or_default().trim();
    let value = line.strip_prefix(GIT_POINTER_PREFIX)?.trim();
    if value.is_empty() {
        return None;
    }
    let pointer = PathBuf::from(value);
    let admin_dir = strip_verbatim_prefix(
        fs::canonicalize(if pointer.is_absolute() {
            pointer
        } else {
            worktree_root.join(pointer)
        })
        .ok()?,
    );
    let worktrees_dir = admin_dir.parent()?;
    let common = worktrees_dir.parent()?;
    let source_root = common.parent()?;
    if !path_exists(&source_root.join(GIT_DIRNAME)) {
        return None;
    }
    Some(source_root.to_string_lossy().into_owned())
}

fn assert_no_symlink_parent(worktree_root: &Path, relative_path: &str) -> Result<(), String> {
    let relative = Path::new(relative_path);
    let Some(parent) = relative.parent() else {
        return Ok(());
    };
    let mut current = worktree_root.to_path_buf();
    for segment in parent.components() {
        let Component::Normal(part) = segment else {
            continue;
        };
        current = current.join(part);
        match fs::symlink_metadata(&current) {
            Ok(info) => {
                if info.file_type().is_symlink() {
                    return Err("path passes through a symbolic link".to_owned());
                }
            }
            Err(_) => return Ok(()),
        }
    }
    Ok(())
}

fn copy_one(source_root: &Path, worktree_root: &Path, relative_path: &str) -> Result<bool, String> {
    let from = source_root.join(relative_path);
    let info = match fs::symlink_metadata(&from) {
        Ok(info) if info.file_type().is_file() => info,
        _ => return Ok(false),
    };
    if let Err(error) = assert_no_symlink_parent(worktree_root, relative_path) {
        return Err(format!("{relative_path}: {error}"));
    }
    let to = worktree_root.join(relative_path);
    if let Some(parent) = to.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        return Err(format!("{relative_path}: {error}"));
    }
    let mut source = File::open(&from).map_err(|error| format!("{relative_path}: {error}"))?;
    let mut target = match OpenOptions::new().write(true).create_new(true).open(&to) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(error) => return Err(format!("{relative_path}: {error}")),
    };
    let copy_result = std::io::copy(&mut source, &mut target);
    drop(target);
    if let Err(error) = copy_result {
        let _ = fs::remove_file(&to);
        return Err(format!("{relative_path}: {error}"));
    }
    let _ = fs::set_permissions(&to, info.permissions());
    Ok(true)
}

fn list_included_ignored_files(source_root: &Path) -> Result<Vec<String>, String> {
    if !path_exists(&source_root.join(WORKTREE_INCLUDE_FILE)) {
        return Ok(Vec::new());
    }
    let candidates = run_git(
        source_root,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-from=.worktreeinclude",
            "-z",
        ],
        FILE_LIST_TIMEOUT,
        FILE_LIST_OUTPUT_BYTES,
        None,
    );
    if !candidates.ok() || candidates.stdout_truncated {
        return Err(format!(
            "{WORKTREE_INCLUDE_FILE}: {}",
            candidates.stderr_detail()
        ));
    }
    let paths: Vec<String> = candidates
        .stdout_text()
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect();
    let mut ignored = Vec::new();
    for batch in paths.chunks(CHECK_IGNORE_BATCH) {
        let mut input = String::new();
        for path in batch {
            input.push_str(path);
            input.push('\0');
        }
        let checked = run_git(
            source_root,
            &["check-ignore", "-z", "--stdin"],
            DEFAULT_GIT_TIMEOUT,
            FILE_LIST_OUTPUT_BYTES,
            Some(&input),
        );
        if checked.exit_code == 1 {
            continue;
        }
        if !checked.ok() {
            return Err(format!(
                "{WORKTREE_INCLUDE_FILE}: {}",
                checked.stderr_detail()
            ));
        }
        ignored.extend(
            checked
                .stdout_text()
                .split('\0')
                .filter(|path| !path.is_empty())
                .map(str::to_owned),
        );
    }
    Ok(ignored)
}

fn copy_included_files(source_root: &Path, worktree_root: &Path) -> Result<usize, String> {
    let paths = list_included_ignored_files(source_root)?;
    let mut copied = 0usize;
    for relative_path in paths {
        if copy_one(source_root, worktree_root, &relative_path)? {
            copied += 1;
        }
    }
    Ok(copied)
}

// ── WorktreeStore：worktree 服务使用独立 SQLite 连接（WAL + busy_timeout） ─────

#[derive(Debug, Clone)]
pub struct WorktreeStore {
    db_path: PathBuf,
}

impl WorktreeStore {
    pub fn new(db_path: PathBuf) -> Self {
        Self { db_path }
    }

    fn open(&self) -> Result<Connection, String> {
        let conn = Connection::open(&self.db_path)
            .map_err(|error| format!("打开任务索引失败（{}）：{error}", self.db_path.display()))?;
        conn.busy_timeout(Duration::from_millis(5_000))
            .map_err(|error| format!("设置任务索引忙等待失败：{error}"))?;
        Ok(conn)
    }

    pub fn projects(&self) -> Result<Vec<VirtualProject>, String> {
        let conn = self.open()?;
        read_projects(&conn, "local", false)
    }

    pub fn resolve_session_directories(
        &self,
        task: &TaskRef,
    ) -> Result<ProjectDirectories, String> {
        let conn = self.open()?;
        resolve_directories_conn(&conn, task, "local")
    }

    #[cfg(test)]
    pub fn read_task_cwd(&self, task: &TaskRef) -> Result<Option<String>, String> {
        let conn = self.open()?;
        crate::project_storage::read_task_cwd_conn(&conn, task, "local")
    }

    pub fn reserve_created_task(
        &self,
        input: &ReserveCreatedTaskInput<'_>,
    ) -> Result<ProjectDirectories, String> {
        let mut conn = self.open()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("开启任务预留事务失败：{error}"))?;
        let directories = reserve_created_task_tx(&tx, "local", input)?;
        tx.commit()
            .map_err(|error| format!("提交任务预留事务失败：{error}"))?;
        Ok(directories)
    }

    pub fn release_reserved_task(
        &self,
        task: &TaskRef,
    ) -> Result<ReleaseReservedTaskOutcome, String> {
        let mut conn = self.open()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("开启任务预留撤销事务失败：{error}"))?;
        let outcome = release_reserved_task_tx(&tx, "local", task)?;
        tx.commit()
            .map_err(|error| format!("提交任务预留撤销事务失败：{error}"))?;
        Ok(outcome)
    }

    pub fn list_tasks_by_worktree(
        &self,
        worktree_root: &str,
    ) -> Result<Vec<ManagedWorktreeTaskRef>, String> {
        let conn = self.open()?;
        list_tasks_by_worktree_conn(&conn, "local", worktree_root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_storage::ProjectRoot;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        let dir = std::env::temp_dir().join(format!(
            "nibi-worktree-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        realpath_or(&dir)
    }

    fn git_available() -> bool {
        run_git(
            Path::new("."),
            &["--version"],
            Duration::from_secs(5),
            DEFAULT_GIT_OUTPUT_BYTES,
            None,
        )
        .ok()
    }

    fn run_git_ok(cwd: &Path, args: &[&str]) -> String {
        let output = run_git(
            cwd,
            args,
            DEFAULT_GIT_TIMEOUT,
            DEFAULT_GIT_OUTPUT_BYTES,
            None,
        );
        assert!(
            output.ok(),
            "git {:?} failed: {}",
            args,
            output.stderr_text()
        );
        output.stdout_text()
    }

    fn init_repo(root: &Path) -> PathBuf {
        let repo = root.join("repo");
        fs::create_dir_all(&repo).expect("mkdir repo");
        run_git_ok(&repo, &["init", "-q"]);
        run_git_ok(&repo, &["config", "user.email", "test@example.com"]);
        run_git_ok(&repo, &["config", "user.name", "Test"]);
        run_git_ok(&repo, &["config", "core.autocrlf", "false"]);
        fs::write(repo.join("README.md"), "hello\n").expect("write readme");
        run_git_ok(&repo, &["add", "README.md"]);
        run_git_ok(&repo, &["commit", "-q", "-m", "init"]);
        realpath_or(&repo)
    }

    #[test]
    fn parses_managed_layout_and_maps_project_roots() {
        let managed = Path::new("/data/.nibi/worktrees");
        let parts = parse_managed_worktree_path(
            managed,
            Path::new("/data/.nibi/worktrees/0a1f/repo/sub/dir"),
        )
        .expect("parts");
        assert_eq!(parts.bucket, "0a1f");
        assert_eq!(parts.name, "repo");
        assert_eq!(parts.worktree_root, managed.join("0a1f").join("repo"));
        assert_eq!(
            parts.relative_path,
            format!("sub{}dir", std::path::MAIN_SEPARATOR)
        );
        assert!(parse_managed_worktree_path(managed, managed).is_none());
        assert!(parse_managed_worktree_path(managed, Path::new("/layout/0a1f/repo")).is_none());
        assert!(
            parse_managed_worktree_path(managed, Path::new("/data/.nibi/worktrees/0A1F/repo"))
                .is_none()
        );
        assert!(is_managed_worktree_bucket("0a1f"));
        assert!(!is_managed_worktree_bucket("0a1"));
        assert!(!is_managed_worktree_bucket("zzzz"));

        let roots = vec![
            "/repo".to_owned(),
            "/repo/packages/app".to_owned(),
            "/other".to_owned(),
        ];
        let mapped = map_project_roots_into_worktree(
            &roots,
            Path::new("/repo"),
            Path::new("/wt/repo"),
            Path::new("/wt/repo/packages/app"),
        );
        assert_eq!(mapped, vec!["/wt/repo".to_owned(), "/other".to_owned()]);
    }

    #[test]
    fn parses_porcelain_list_with_prunable_and_branch() {
        let output = "worktree /repo\0HEAD abc123\0branch refs/heads/main\0\0\
worktree /data/.nibi/worktrees/0a1f/repo\0HEAD def456\0branch refs/heads/feature/x\0\0\
worktree /missing/repo\0HEAD 000\0prunable gitdir file points to non-existent location\0\0";
        let records = parse_porcelain_records(output);
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].path, "/repo");
        assert_eq!(records[0].branch_name.as_deref(), Some("main"));
        assert_eq!(records[1].branch_name.as_deref(), Some("feature/x"));
        assert!(records[2].prunable);
        assert_eq!(records[2].head.as_deref(), Some("000"));
    }

    #[test]
    fn creates_lists_copies_and_removes_managed_worktree() {
        if !git_available() {
            return;
        }
        let root = temp_dir("create");
        let data_base = root.join("data");
        let repo = init_repo(&root);
        // .gitignore + .worktreeinclude：被忽略但列入白名单的文件应被拷贝。
        fs::write(repo.join(".gitignore"), "ignored.txt\nignored-dir/\n").expect("gitignore");
        fs::write(repo.join(".worktreeinclude"), "ignored.txt\n").expect("include");
        fs::write(repo.join("ignored.txt"), "secret\n").expect("ignored");
        fs::create_dir_all(repo.join("ignored-dir")).expect("dir");
        fs::write(repo.join("ignored-dir/a.txt"), "a\n").expect("ignored dir file");
        run_git_ok(&repo, &["add", ".gitignore", ".worktreeinclude"]);
        run_git_ok(&repo, &["commit", "-q", "-m", "ignore"]);

        let git = ManagedWorktreeGit::new(data_base.clone());
        let mut output = String::new();
        let created = git
            .create(
                &CreateManagedWorktreeRequest {
                    source_path: repo.clone(),
                    start_ref: None,
                    carry_changes: false,
                },
                |text| output.push_str(text),
                |_| {},
            )
            .expect("create result");
        let CreateManagedWorktreeResult::Ok { worktree, cwd } = created else {
            panic!("create failed: {created:?}");
        };
        assert!(output.contains("Starting worktree creation"));
        assert_eq!(worktree.state, ManagedWorktreeState::Ok);
        assert_eq!(worktree.dirty, Some(false));
        assert!(Path::new(&cwd).is_dir());
        let worktree_root = PathBuf::from(&worktree.path);
        assert!(worktree_root.join("README.md").is_file());
        assert!(worktree_root.join("ignored.txt").is_file());
        assert!(!worktree_root.join("ignored-dir/a.txt").exists());
        assert_eq!(worktree.source_root, repo.to_string_lossy());
        assert_eq!(worktree.head.as_deref().map(str::len), Some(40));

        let listed = git.list(&repo).expect("list");
        assert_eq!(
            listed.source_root.as_deref(),
            Some(repo.to_string_lossy().as_ref())
        );
        assert_eq!(listed.worktrees.len(), 1);
        assert_eq!(listed.worktrees[0].path, worktree.path);
        assert_eq!(listed.worktrees[0].bucket, worktree.bucket);

        // 修改 worktree 后 dirty 且非 force 删除被拒。
        fs::write(worktree_root.join("README.md"), "changed\n").expect("dirty edit");
        let dirty = git.is_dirty(&worktree_root);
        assert_eq!(dirty, Some(true));
        let entry = &git.list(&repo).expect("list").worktrees[0];
        assert_eq!(entry.dirty, Some(true));
        let refused = git.remove(&RemoveManagedWorktreeRequest {
            path: worktree_root.clone(),
            force: false,
        });
        assert!(matches!(
            refused,
            RemoveManagedWorktreeResult::Err(ManagedWorktreeError { ref code, .. }) if code == "worktree-dirty"
        ));
        let removed = git.remove(&RemoveManagedWorktreeRequest {
            path: worktree_root.clone(),
            force: true,
        });
        assert_eq!(removed, RemoveManagedWorktreeResult::Ok);
        assert!(!worktree_root.exists());

        // 删除后 list 为空，resolve 为 None。
        let after = git.list(&repo).expect("list after remove");
        assert!(after.worktrees.is_empty());
        assert!(git.resolve_managed_worktree(&worktree_root).is_none());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fork_carry_changes_applies_staged_unstaged_and_untracked() {
        if !git_available() {
            return;
        }
        let root = temp_dir("carry");
        let data_base = root.join("data");
        let repo = init_repo(&root);
        fs::write(repo.join("README.md"), "staged\n").expect("edit");
        run_git_ok(&repo, &["add", "README.md"]);
        fs::write(repo.join("README.md"), "unstaged\n").expect("edit2");
        fs::write(repo.join("new.txt"), "untracked\n").expect("new");
        let git = ManagedWorktreeGit::new(data_base);
        let created = git
            .create(
                &CreateManagedWorktreeRequest {
                    source_path: repo.clone(),
                    start_ref: None,
                    carry_changes: true,
                },
                |_| {},
                |_| {},
            )
            .expect("create");
        let CreateManagedWorktreeResult::Ok { worktree, .. } = created else {
            panic!("create failed: {created:?}");
        };
        let worktree_root = PathBuf::from(&worktree.path);
        assert_eq!(
            fs::read_to_string(worktree_root.join("README.md")).expect("read"),
            "unstaged\n"
        );
        assert_eq!(
            fs::read_to_string(worktree_root.join("new.txt")).expect("read new"),
            "untracked\n"
        );
        // 暂存区里也应带有 staged 版本。
        let status = run_git_ok(&worktree_root, &["status", "--porcelain"]);
        assert!(status.contains("MM README.md"), "{status}");
        assert!(status.contains("?? new.txt"), "{status}");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_non_repo_invalid_ref_and_missing_subdir() {
        if !git_available() {
            return;
        }
        let root = temp_dir("errors");
        let data_base = root.join("data");
        let git = ManagedWorktreeGit::new(data_base.clone());
        let not_repo = git
            .create(
                &CreateManagedWorktreeRequest {
                    source_path: root.clone(),
                    start_ref: None,
                    carry_changes: false,
                },
                |_| {},
                |_| {},
            )
            .expect("create");
        assert!(matches!(
            not_repo,
            CreateManagedWorktreeResult::Err(ManagedWorktreeError { ref code, .. }) if code == "not-repository"
        ));
        let repo = init_repo(&root);
        let bad_ref = git
            .create(
                &CreateManagedWorktreeRequest {
                    source_path: repo.clone(),
                    start_ref: Some("no-such-ref".to_owned()),
                    carry_changes: false,
                },
                |_| {},
                |_| {},
            )
            .expect("create");
        assert!(matches!(
            bad_ref,
            CreateManagedWorktreeResult::Err(ManagedWorktreeError { ref code, .. }) if code == "invalid-start-ref"
        ));
        let subdir = repo.join("missing-subdir");
        fs::create_dir_all(&subdir).expect("subdir");
        let missing_subdir = git
            .create(
                &CreateManagedWorktreeRequest {
                    source_path: subdir,
                    start_ref: None,
                    carry_changes: false,
                },
                |_| {},
                |_| {},
            )
            .expect("create");
        assert!(matches!(
            missing_subdir,
            CreateManagedWorktreeResult::Err(ManagedWorktreeError { ref code, .. }) if code == "start-ref-missing-subdir"
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn lists_start_refs_and_reaps_orphaned_worktrees() {
        if !git_available() {
            return;
        }
        let root = temp_dir("reaper");
        let data_base = root.join("data");
        let repo = init_repo(&root);
        let git = ManagedWorktreeGit::new(data_base.clone());
        let refs = git.list_start_refs(&repo).expect("refs");
        assert!(refs.head.is_some());
        assert!(!refs.local_branches.is_empty());
        let CreateManagedWorktreeResult::Ok { worktree, .. } = git
            .create(
                &CreateManagedWorktreeRequest {
                    source_path: repo.clone(),
                    start_ref: None,
                    carry_changes: false,
                },
                |_| {},
                |_| {},
            )
            .expect("create")
        else {
            panic!("create failed");
        };
        let worktree_root = PathBuf::from(&worktree.path);
        // 模拟崩溃后留下的未登记 worktree：git 登记移除但保留目录会变成 orphan。
        // 先直接创建受管目录下带 .git 指针但未登记的目录（不经过 git worktree add）。
        let managed_root = resolve_managed_worktree_root(&data_base);
        let orphan = managed_root.join("ffff").join("repo");
        fs::create_dir_all(&orphan).expect("orphan");
        // 复制 .git 指针让它能解析回源仓库。
        fs::copy(worktree_root.join(".git"), orphan.join(".git")).expect("copy .git");
        // 创建 projects 记录；任务表为空。
        let projects = vec![VirtualProject {
            project_id: "p1".to_owned(),
            host_id: "local".to_owned(),
            name: "repo".to_owned(),
            name_overridden: false,
            position: 0,
            pinned: false,
            deleted: false,
            roots: vec![ProjectRoot {
                root_path: repo.to_string_lossy().into_owned(),
                position: 0,
                is_primary: true,
            }],
            created_at: 0,
            updated_at: 0,
        }];
        let result = git.reap_orphaned_worktrees(&projects, |_| false, |_| Vec::new());
        // 已登记的 worktree 保留；未登记但来源可确认的残留目录被回收并清理空 bucket。
        assert!(worktree_root.exists());
        assert!(result.removed.iter().all(|path| path != &worktree.path));
        let orphan_text = orphan.to_string_lossy().into_owned();
        assert!(
            result
                .removed
                .iter()
                .any(|path| is_same_path(Path::new(path), Path::new(&orphan_text))),
            "orphan should be removed: {result:?}"
        );
        assert!(!orphan.exists());
        // 有任务引用的孤儿目录即使未登记也必须保留。
        let occupied = managed_root.join("eeee").join("repo");
        fs::create_dir_all(&occupied).expect("occupied");
        fs::copy(worktree_root.join(".git"), occupied.join(".git")).expect("copy occupied .git");
        let occupied_text = occupied.to_string_lossy().into_owned();
        let occupied_result = git.reap_orphaned_worktrees(
            &projects,
            |_| false,
            |worktree_root| {
                if is_same_path(Path::new(worktree_root), Path::new(&occupied_text)) {
                    vec![ManagedWorktreeTaskRef {
                        task_id: "task-1".to_owned(),
                        workspace_path: repo.to_string_lossy().into_owned(),
                        workspace_identity: None,
                        project_id: Some("p1".to_owned()),
                        title: "kept".to_owned(),
                        archived: false,
                    }]
                } else {
                    Vec::new()
                }
            },
        );
        assert!(occupied.exists());
        assert!(
            occupied_result
                .removed
                .iter()
                .all(|path| !is_same_path(Path::new(path), Path::new(&occupied_text)))
        );
        let _ = fs::remove_dir_all(occupied);
        // 再移除登记，使目录变成真正孤儿（git 仍登记，但目录删除会变 missing -> prune）。
        let _ = git.remove(&RemoveManagedWorktreeRequest {
            path: worktree_root.clone(),
            force: true,
        });
        let _ = fs::remove_dir_all(orphan);
        let _ = fs::remove_dir_all(root);
    }
}
