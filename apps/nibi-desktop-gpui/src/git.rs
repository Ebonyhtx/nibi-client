//! 工作区 Git 面板后端：直接调用本机 `git` CLI（不经过内核协议）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// 差异视图展示模式（Unified / Split）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffMode {
    #[default]
    Unified,
    Split,
}

/// 纯 Rust Unified Diff 解析摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDiffFile {
    pub path: String,
    pub additions: usize,
    pub deletions: usize,
    pub line_count: usize,
}

impl ParsedDiffFile {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn additions(&self) -> usize {
        self.additions
    }

    pub fn deletions(&self) -> usize {
        self.deletions
    }

    pub fn line_count(&self) -> usize {
        self.line_count
    }

    pub fn parse(raw: &str) -> Vec<Self> {
        let mut files: Vec<Self> = Vec::new();
        let mut current: Option<Self> = None;
        let mut in_hunk = false;

        let flush = |files: &mut Vec<Self>, current: &mut Option<Self>| {
            if let Some(file) = current.take()
                && (file.additions > 0 || file.deletions > 0 || file.line_count > 0)
            {
                files.push(file);
            }
        };

        for line in raw.lines() {
            if let Some(rest) = line.strip_prefix("diff --git ") {
                flush(&mut files, &mut current);
                in_hunk = false;
                let path = rest
                    .split_whitespace()
                    .nth(1)
                    .map(|p| p.strip_prefix("b/").unwrap_or(p))
                    .unwrap_or("")
                    .to_owned();
                current = Some(Self {
                    path,
                    additions: 0,
                    deletions: 0,
                    line_count: 0,
                });
                continue;
            }
            if let Some(rest) = line.strip_prefix("+++ ") {
                let cleaned = rest
                    .trim()
                    .strip_prefix("b/")
                    .unwrap_or(rest.trim())
                    .trim_matches('"');
                if current.is_none() {
                    current = Some(Self {
                        path: if cleaned == "/dev/null" {
                            String::new()
                        } else {
                            cleaned.to_owned()
                        },
                        additions: 0,
                        deletions: 0,
                        line_count: 0,
                    });
                } else if let Some(file) = current.as_mut()
                    && file.path.is_empty()
                    && cleaned != "/dev/null"
                {
                    file.path = cleaned.to_owned();
                }
                continue;
            }
            if line.starts_with("--- ") {
                if current.is_none() {
                    let rest = line.trim_start_matches("--- ").trim();
                    let cleaned = rest.strip_prefix("a/").unwrap_or(rest).trim_matches('"');
                    current = Some(Self {
                        path: if cleaned == "/dev/null" {
                            String::new()
                        } else {
                            cleaned.to_owned()
                        },
                        additions: 0,
                        deletions: 0,
                        line_count: 0,
                    });
                }
                continue;
            }
            if line.starts_with("@@ ") {
                in_hunk = true;
                if current.is_none() {
                    current = Some(Self {
                        path: String::new(),
                        additions: 0,
                        deletions: 0,
                        line_count: 0,
                    });
                }
                continue;
            }
            if in_hunk {
                let Some(file) = current.as_mut() else {
                    continue;
                };
                if line.starts_with('+') && !line.starts_with("+++") {
                    file.additions += 1;
                    file.line_count += 1;
                } else if line.starts_with('-') && !line.starts_with("---") {
                    file.deletions += 1;
                    file.line_count += 1;
                } else if line.starts_with(' ') || line.is_empty() {
                    file.line_count += 1;
                }
            }
        }
        flush(&mut files, &mut current);
        files
    }
}

const MAX_DIFF_BYTES: usize = 256 * 1024;
const MAX_DIFF_CHARS: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitChange {
    pub path: String,
    pub orig_path: Option<String>,
    pub index_status: char,
    pub worktree_status: char,
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
    pub conflict: bool,
}

impl GitChange {
    pub fn status_text(&self) -> String {
        if self.conflict {
            "冲突".to_owned()
        } else if self.untracked {
            "未跟踪".to_owned()
        } else {
            match (self.staged, self.unstaged) {
                (true, true) => "已暂存 + 工作区改动".to_owned(),
                (true, false) => "已暂存".to_owned(),
                (false, true) => "未暂存".to_owned(),
                (false, false) => "无改动".to_owned(),
            }
        }
    }

    pub fn display_path(&self) -> String {
        match &self.orig_path {
            Some(orig) if orig != &self.path => format!("{orig} → {}", self.path),
            _ => self.path.clone(),
        }
    }

    #[allow(dead_code)]
    pub fn can_stage(&self) -> bool {
        self.unstaged || self.untracked || self.conflict
    }

    #[allow(dead_code)]
    pub fn can_unstage(&self) -> bool {
        self.staged
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitStatus {
    pub branch: Option<String>,
    pub detached: bool,
    pub upstream: Option<String>,
    pub ahead: u64,
    pub behind: u64,
    pub changes: Vec<GitChange>,
}

impl GitStatus {
    pub fn branch_label(&self) -> String {
        if self.detached {
            "分离 HEAD".to_owned()
        } else {
            self.branch
                .clone()
                .filter(|branch| !branch.is_empty())
                .unwrap_or_else(|| "当前分支".to_owned())
        }
    }

    pub fn sync_label(&self) -> Option<String> {
        let upstream = self.upstream.as_deref()?;
        let mut text = format!("追踪 {upstream}");
        if self.ahead > 0 {
            text.push_str(&format!(" · 领先 {}", self.ahead));
        }
        if self.behind > 0 {
            text.push_str(&format!(" · 落后 {}", self.behind));
        }
        Some(text)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitBranch {
    pub name: String,
    pub current: bool,
}

pub fn load_status(workspace: &Path) -> Result<GitStatus, String> {
    let output = run_git(workspace, &["status", "--porcelain=v1", "--branch"])?;
    Ok(parse_status(&output))
}

pub fn parse_status(output: &str) -> GitStatus {
    let mut status = GitStatus::default();
    for line in output.lines() {
        if let Some(header) = line.strip_prefix("## ") {
            parse_branch_header(&mut status, header);
            continue;
        }
        if line.len() < 4 {
            continue;
        }
        let mut chars = line.chars();
        let index_status = chars.next().unwrap_or(' ');
        let worktree_status = chars.next().unwrap_or(' ');
        if index_status == '?' && worktree_status == '?' {
            let path = line.get(2..).unwrap_or_default().trim_start();
            if !path.is_empty() {
                status.changes.push(GitChange {
                    path: path.to_owned(),
                    orig_path: None,
                    index_status,
                    worktree_status,
                    staged: false,
                    unstaged: false,
                    untracked: true,
                    conflict: false,
                });
            }
            continue;
        }
        if index_status == '!' && worktree_status == '!' {
            continue;
        }
        let rest = line.get(3..).unwrap_or_default();
        let (orig_path, path) =
            if matches!(index_status, 'R' | 'C') || matches!(worktree_status, 'R' | 'C') {
                match rest.split_once(" -> ") {
                    Some((orig, path)) => (Some(orig.to_owned()), path.to_owned()),
                    None => (None, rest.to_owned()),
                }
            } else {
                (None, rest.to_owned())
            };
        let conflict = (index_status == 'U' || worktree_status == 'U')
            || (index_status == 'A' && worktree_status == 'A')
            || (index_status == 'D' && worktree_status == 'D');
        let staged = index_status != ' ' && !conflict;
        let unstaged = worktree_status != ' ' && !conflict;
        status.changes.push(GitChange {
            path,
            orig_path,
            index_status,
            worktree_status,
            staged,
            unstaged,
            untracked: false,
            conflict,
        });
    }
    status
}

fn parse_branch_header(status: &mut GitStatus, header: &str) {
    let header = header.trim();
    if header.is_empty() {
        return;
    }
    if header.starts_with("HEAD (no branch)") {
        status.detached = true;
        return;
    }
    let header = header.strip_prefix("No commits yet on ").unwrap_or(header);
    let (branch_part, rest) = match header.split_once("...") {
        Some((branch, rest)) => (branch.trim(), rest.trim()),
        None => (header, ""),
    };
    if !branch_part.is_empty() {
        status.branch = Some(branch_part.to_owned());
    }
    if let Some((upstream, tail)) = rest.split_once(' ') {
        let upstream = upstream.trim();
        if !upstream.is_empty() {
            status.upstream = Some(upstream.to_owned());
        }
        let tail = tail.trim().trim_start_matches('[').trim_end_matches(']');
        for part in tail.split(',') {
            let part = part.trim();
            if let Some(value) = part.strip_prefix("ahead ") {
                status.ahead = value.trim().parse().unwrap_or(0);
            } else if let Some(value) = part.strip_prefix("behind ") {
                status.behind = value.trim().parse().unwrap_or(0);
            }
        }
    } else if !rest.is_empty() {
        status.upstream = Some(rest.to_owned());
    }
}

pub fn load_branches(workspace: &Path) -> Result<Vec<GitBranch>, String> {
    let output = run_git(workspace, &["branch", "--format=%(HEAD)\t%(refname:short)"])?;
    Ok(parse_branches(&output))
}

pub fn parse_branches(output: &str) -> Vec<GitBranch> {
    output
        .lines()
        .filter_map(|line| {
            let (marker, name) = match line.split_once('\t') {
                Some((marker, name)) => (marker.trim(), name.trim()),
                None => ("", line.trim()),
            };
            if name.is_empty() {
                return None;
            }
            Some(GitBranch {
                name: name.to_owned(),
                current: marker == "*",
            })
        })
        .collect()
}

pub fn create_branch(workspace: &Path, name: &str) -> Result<String, String> {
    let name = validate_branch_name(name)?;
    run_git(workspace, &["check-ref-format", "--branch", name])?;
    let output = run_git(workspace, &["checkout", "-b", name])?;
    Ok(summarize_output(
        &output,
        &format!("已创建并切换到分支 {name}"),
    ))
}

fn validate_branch_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("分支名不能为空。".to_owned());
    }
    if name.starts_with('-') || name.chars().any(char::is_whitespace) {
        return Err("分支名不能以 - 开头或包含空白字符。".to_owned());
    }
    Ok(name)
}

pub fn stage_all(workspace: &Path) -> Result<(), String> {
    run_git(workspace, &["add", "-A"]).map(|_| ())
}

pub fn unstage_all(workspace: &Path) -> Result<(), String> {
    if run_git(workspace, &["reset", "-q", "HEAD"]).is_ok() {
        return Ok(());
    }
    run_git(workspace, &["rm", "--cached", "-r", "-q", "."]).map(|_| ())
}

pub fn checkout_branch(workspace: &Path, branch: &str) -> Result<String, String> {
    let branch = branch.trim();
    if branch.is_empty() {
        return Err("分支名不能为空。".to_owned());
    }
    let output = run_git(workspace, &["checkout", branch])?;
    Ok(summarize_output(&output, &format!("已切换到分支 {branch}")))
}

pub fn load_diff(workspace: &Path, change: &GitChange, staged: bool) -> Result<String, String> {
    if change.untracked {
        let path = workspace.join(&change.path);
        let metadata =
            std::fs::metadata(&path).map_err(|error| format!("读取未跟踪文件失败：{error}"))?;
        if metadata.len() > MAX_DIFF_BYTES as u64 {
            return Err("未跟踪文件过大，无法内嵌预览差异。".to_owned());
        }
        let bytes = std::fs::read(&path).map_err(|error| format!("读取未跟踪文件失败：{error}"))?;
        if bytes.contains(&0) {
            return Ok("（二进制文件，无文本差异预览）".to_owned());
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut diff = String::new();
        for line in text.lines() {
            diff.push('+');
            diff.push_str(line);
            diff.push('\n');
        }
        if diff.is_empty() {
            return Ok("（空文件）".to_owned());
        }
        return Ok(truncate_diff(diff));
    }
    let mut args = vec!["diff", "--no-color", "--no-ext-diff"];
    if staged {
        args.push("--cached");
    }
    args.push("--");
    args.push(&change.path);
    let output = run_git(workspace, &args)?;
    if output.trim().is_empty() {
        Ok("（没有可显示的文本差异）".to_owned())
    } else {
        Ok(truncate_diff(output))
    }
}

pub fn staged_diff_for_prompt(workspace: &Path) -> Result<String, String> {
    let output = run_git(
        workspace,
        &["diff", "--cached", "--no-color", "--no-ext-diff"],
    )?;
    if output.chars().count() <= 12_000 {
        return Ok(output);
    }
    let mut truncated: String = output.chars().take(12_000).collect();
    truncated.push_str("\n… diff truncated");
    Ok(truncated)
}

pub fn clean_generated_commit_message(raw: &str) -> String {
    let line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let line = line
        .trim_start_matches(['"', '\'', '`', '*'])
        .trim_end_matches(['"', '\'', '`', '*'])
        .trim();
    line.chars().take(1_000).collect()
}

pub fn stage(workspace: &Path, change: &GitChange) -> Result<(), String> {
    let mut args = vec!["add", "-A", "--"];
    args.push(&change.path);
    if let Some(orig) = change.orig_path.as_deref()
        && orig != change.path
    {
        args.push(orig);
    }
    run_git(workspace, &args).map(|_| ())
}

pub fn unstage(workspace: &Path, change: &GitChange) -> Result<(), String> {
    let mut paths: Vec<&str> = vec![change.path.as_str()];
    if let Some(orig) = change.orig_path.as_deref()
        && orig != change.path
    {
        paths.push(orig);
    }
    let mut reset_args = vec!["reset", "-q", "HEAD", "--"];
    reset_args.extend(paths.iter().copied());
    if run_git(workspace, &reset_args).is_ok() {
        return Ok(());
    }
    for path in paths {
        run_git(workspace, &["rm", "--cached", "-q", "--", path])?;
    }
    Ok(())
}

pub fn commit(workspace: &Path, message: &str) -> Result<String, String> {
    let message = message.trim();
    if message.is_empty() {
        return Err("提交信息不能为空。".to_owned());
    }
    let output = run_git(workspace, &["commit", "-m", message])?;
    Ok(summarize_output(&output, "已提交"))
}

fn summarize_output(output: &str, fallback: &str) -> String {
    let summary = output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(fallback);
    summary.to_owned()
}

fn truncate_diff(diff: String) -> String {
    if diff.chars().count() <= MAX_DIFF_CHARS {
        return diff;
    }
    let mut truncated: String = diff.chars().take(MAX_DIFF_CHARS).collect();
    truncated.push_str("\n… 差异过大，已截断");
    truncated
}

const GIT_LOCAL_ENV_VARS: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_CONFIG",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_DIR",
    "GIT_GRAFT_FILE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_INTERNAL_SUPER_PREFIX",
    "GIT_NAMESPACE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_WORK_TREE",
];

fn git_command(workspace: &Path, args: &[&str], extra_env: &[(&str, &str)]) -> Command {
    let mut command = Command::new("git");
    command
        .arg("--no-pager")
        .arg("-C")
        .arg(workspace)
        .arg("-c")
        .arg("core.quotepath=false")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env("PAGER", "cat")
        .env("TERM", "dumb")
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .env("GIT_OPTIONAL_LOCKS", "0");
    for variable in GIT_LOCAL_ENV_VARS {
        command.env_remove(variable);
    }
    for (key, value) in extra_env {
        command.env(key, value);
    }
    crate::platform::hide_console(&mut command);
    command
}

pub(crate) fn git_output_with_env(
    workspace: &Path,
    args: &[&str],
    extra_env: &[(&str, &str)],
) -> Result<Output, String> {
    git_command(workspace, args, extra_env)
        .output()
        .map_err(|error| format!("无法运行 git：{error}"))
}

pub(crate) fn ensure_git_success(args: &[&str], output: &Output) -> Result<String, String> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = stderr.trim();
        return Err(if message.is_empty() {
            format!("git {} 失败", args.join(" "))
        } else {
            message.to_owned()
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(crate) fn run_git_with_env(
    workspace: &Path,
    args: &[&str],
    extra_env: &[(&str, &str)],
) -> Result<String, String> {
    let output = git_output_with_env(workspace, args, extra_env)?;
    ensure_git_success(args, &output)
}

fn run_git(workspace: &Path, args: &[&str]) -> Result<String, String> {
    let output = git_output_with_env(workspace, args, &[])?;
    ensure_git_success(args, &output)
}

/// 解析 `git diff --name-status -z --find-renames` 输出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitNameStatus {
    pub kind: char,
    pub path: String,
    pub original_path: Option<String>,
}

pub(crate) fn parse_name_status_records(output: &str) -> Vec<GitNameStatus> {
    let records: Vec<&str> = output
        .split('\0')
        .filter(|record| !record.is_empty())
        .collect();
    let mut entries = Vec::new();
    let mut index = 0;
    while index < records.len() {
        let status = records[index].chars().next().unwrap_or('M');
        if matches!(status, 'R' | 'C') {
            let original = records.get(index + 1).copied();
            let path = records.get(index + 2).copied();
            index += 3;
            if let (Some(original), Some(path)) = (original, path) {
                entries.push(GitNameStatus {
                    kind: status,
                    path: normalize_git_relative_path(path),
                    original_path: Some(normalize_git_relative_path(original)),
                });
            }
            continue;
        }
        let path = records.get(index + 1).copied();
        index += 2;
        if let Some(path) = path {
            entries.push(GitNameStatus {
                kind: status,
                path: normalize_git_relative_path(path),
                original_path: None,
            });
        }
    }
    entries
}

/// 解析 `git diff --numstat -z --find-renames` 输出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitNumstat {
    pub path: String,
    pub original_path: Option<String>,
    pub added: u64,
    pub removed: u64,
    pub kind: Option<char>,
}

pub(crate) fn parse_numstat_records(output: &str) -> Vec<GitNumstat> {
    let records: Vec<&str> = output
        .split('\0')
        .filter(|record| !record.is_empty())
        .collect();
    let mut stats = Vec::new();
    let mut index = 0;
    while index < records.len() {
        let record = records[index];
        let fields: Vec<&str> = record.split('\t').collect();
        index += 1;
        if fields.len() < 3 {
            continue;
        }
        let added = fields[0].parse::<u64>().unwrap_or(0);
        let removed = fields[1].parse::<u64>().unwrap_or(0);
        let path_field = fields[2..].join("\t");
        if !path_field.is_empty() {
            stats.push(GitNumstat {
                path: normalize_git_relative_path(&path_field),
                original_path: None,
                added,
                removed,
                kind: None,
            });
            continue;
        }
        let original = records.get(index).copied().unwrap_or("");
        let path = records.get(index + 1).copied().unwrap_or("");
        index += 2;
        if path.is_empty() {
            continue;
        }
        stats.push(GitNumstat {
            path: normalize_git_relative_path(path),
            original_path: (!original.is_empty()).then(|| normalize_git_relative_path(original)),
            added,
            removed,
            kind: Some('R'),
        });
    }
    stats
}

fn normalize_git_relative_path(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_owned()
}

pub fn discard(workspace: &Path, change: &GitChange, staged: bool) -> Result<(), String> {
    let mut paths: Vec<&str> = vec![change.path.as_str()];
    if let Some(original) = change.orig_path.as_deref()
        && original != change.path
    {
        paths.push(original);
    }
    if change.untracked && !staged {
        for path in paths {
            let target = workspace.join(path);
            if std::fs::symlink_metadata(&target).is_ok() {
                crate::files::delete_path(&target, workspace)?;
            }
        }
        return Ok(());
    }
    let mut args = if staged {
        vec!["restore", "--source=HEAD", "--staged", "--worktree", "--"]
    } else {
        vec!["restore", "--worktree", "--"]
    };
    args.extend(paths.iter().copied());
    run_git(workspace, &args).map(|_| ())
}

pub fn push(workspace: &Path) -> Result<String, String> {
    let status = load_status(workspace)?;
    let branch = status.branch.clone().unwrap_or_default();
    if status.detached || branch.trim().is_empty() {
        return Err("分离 HEAD 状态下不能推送。".to_owned());
    }
    if let Some(upstream) = status.upstream.clone().filter(|name| !name.is_empty()) {
        run_git(workspace, &["push"])?;
        return Ok(format!("已推送到 {upstream}"));
    }
    let remotes_output = run_git(workspace, &["remote"])?;
    let remotes: Vec<&str> = remotes_output
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    let remote = remotes
        .iter()
        .find(|name| **name == "origin")
        .copied()
        .or_else(|| remotes.first().copied())
        .ok_or_else(|| "没有可推送的远程仓库。".to_owned())?;
    run_git(workspace, &["push", "--set-upstream", remote, &branch])?;
    Ok(format!("已推送到 {remote}/{branch}"))
}

pub fn pull(workspace: &Path) -> Result<String, String> {
    let status = load_status(workspace)?;
    if status.detached {
        return Err("分离 HEAD 状态下不能拉取。".to_owned());
    }
    if status.upstream.is_none() {
        return Err("当前分支没有上游分支，无法拉取。".to_owned());
    }
    match run_git(workspace, &["pull", "--ff-only", "--no-edit"]) {
        Ok(output) => Ok(summarize_output(&output, "已拉取")),
        Err(error) => {
            let lower = error.to_lowercase();
            if lower.contains("fast-forward")
                || lower.contains("not possible to fast-forward")
                || lower.contains("diverging")
            {
                Err(format!(
                    "拉取失败：当前分支无法快进，请先手动合并或变基。{error}"
                ))
            } else {
                Err(format!("拉取失败：{error}"))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitRefKind {
    Branch,
    Remote,
    Tag,
    Head,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommitRef {
    pub name: String,
    pub kind: GitRefKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommit {
    pub hash: String,
    pub parents: Vec<String>,
    pub refs: Vec<GitCommitRef>,
    pub subject: String,
    pub author_name: Option<String>,
    pub authored_at_ms: Option<u64>,
}

fn parse_decoration_ref(raw: &str) -> Option<GitCommitRef> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    if value == "HEAD" {
        return Some(GitCommitRef {
            name: "HEAD".to_owned(),
            kind: GitRefKind::Head,
        });
    }
    if let Some(tag) = value.strip_prefix("tag: ") {
        let tag = tag.trim().trim_start_matches("refs/tags/");
        return (!tag.is_empty()).then(|| GitCommitRef {
            name: tag.to_owned(),
            kind: GitRefKind::Tag,
        });
    }
    if let Some(name) = value.strip_prefix("refs/heads/") {
        return (!name.is_empty()).then(|| GitCommitRef {
            name: name.to_owned(),
            kind: GitRefKind::Branch,
        });
    }
    if let Some(name) = value.strip_prefix("refs/remotes/") {
        return (!name.is_empty()).then(|| GitCommitRef {
            name: name.to_owned(),
            kind: GitRefKind::Remote,
        });
    }
    if let Some(name) = value.strip_prefix("refs/tags/") {
        return (!name.is_empty()).then(|| GitCommitRef {
            name: name.to_owned(),
            kind: GitRefKind::Tag,
        });
    }
    Some(GitCommitRef {
        name: value.to_owned(),
        kind: if value.contains('/') {
            GitRefKind::Remote
        } else {
            GitRefKind::Branch
        },
    })
}

pub fn parse_commit_graph_records(output: &str) -> Vec<GitCommit> {
    let mut commits = Vec::new();
    for raw_record in output.split('\x1e') {
        let record = raw_record.trim();
        if record.is_empty() {
            continue;
        }
        let fields: Vec<&str> = record.split('\0').collect();
        let Some(hash) = fields.first().copied().filter(|hash| !hash.is_empty()) else {
            continue;
        };
        let parents = fields
            .get(1)
            .copied()
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let author_name = fields
            .get(2)
            .copied()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        let authored_at_ms = fields
            .get(3)
            .and_then(|seconds| seconds.trim().parse::<u64>().ok())
            .map(|seconds| seconds.saturating_mul(1000));
        let subject = fields.get(4).copied().unwrap_or_default().to_owned();
        let mut refs = Vec::new();
        for decoration in fields.get(5).copied().unwrap_or_default().split(',') {
            let decoration = decoration.trim();
            if let Some(target) = decoration.strip_prefix("HEAD -> ") {
                refs.push(GitCommitRef {
                    name: "HEAD".to_owned(),
                    kind: GitRefKind::Head,
                });
                if let Some(parsed) = parse_decoration_ref(target) {
                    refs.push(parsed);
                }
            } else if let Some(parsed) = parse_decoration_ref(decoration) {
                refs.push(parsed);
            }
        }
        commits.push(GitCommit {
            hash: hash.to_owned(),
            parents,
            refs,
            subject,
            author_name,
            authored_at_ms,
        });
    }
    commits
}

pub fn load_commit_graph(
    workspace: &Path,
    max_count: usize,
    skip: usize,
) -> Result<(Vec<GitCommit>, bool), String> {
    let max_count = max_count.clamp(1, 200);
    let skip_arg = format!("--skip={skip}");
    let max_arg = format!("--max-count={}", max_count + 1);
    let args = [
        "log",
        "HEAD",
        "--branches",
        "--tags",
        "--remotes",
        "--date-order",
        "--topo-order",
        skip_arg.as_str(),
        max_arg.as_str(),
        "--format=%H%x00%P%x00%an%x00%at%x00%s%x00%D%x1e",
    ];
    let output = match run_git(workspace, &args) {
        Ok(output) => output,
        Err(error) => {
            let lower = error.to_lowercase();
            if lower.contains("does not have any commits yet")
                || lower.contains("your current branch")
                || lower.contains("bad default revision")
                || lower.contains("ambiguous argument 'head'")
            {
                return Ok((Vec::new(), false));
            }
            return Err(error);
        }
    };
    let mut commits = parse_commit_graph_records(&output);
    let has_more = commits.len() > max_count;
    commits.truncate(max_count);
    Ok((commits, has_more))
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitComparison {
    pub base_ref: String,
    pub head_ref: String,
    pub label: String,
    pub files: Vec<GitComparisonFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitComparisonFile {
    pub path: String,
    pub original_path: Option<String>,
    pub kind: String,
    pub added: u64,
    pub removed: u64,
}

impl GitComparisonFile {
    pub fn kind_label(&self) -> &str {
        match self.kind.as_str() {
            "added" => "新增",
            "deleted" => "删除",
            "renamed" => "重命名",
            _ => "修改",
        }
    }
}

pub fn load_comparison(workspace: &Path) -> Result<Option<GitComparison>, String> {
    let status = load_status(workspace)?;
    let Some(base_ref) = status.upstream.clone().filter(|name| !name.is_empty()) else {
        return Ok(None);
    };
    let head_ref = status
        .branch
        .clone()
        .filter(|branch| !branch.is_empty())
        .unwrap_or_else(|| "HEAD".to_owned());
    let range = format!("{base_ref}...HEAD");
    let output = run_git(
        workspace,
        &["diff", "--numstat", "-z", "--find-renames", &range, "--"],
    )?;
    let files = parse_numstat_records(&output)
        .into_iter()
        .map(|stat| {
            let kind = match stat.kind {
                Some('R') => "renamed",
                _ if stat.original_path.is_some() => "renamed",
                _ if stat.added > 0 && stat.removed == 0 => "added",
                _ if stat.removed > 0 && stat.added == 0 => "deleted",
                _ => "modified",
            };
            GitComparisonFile {
                path: stat.path,
                original_path: stat.original_path,
                kind: kind.to_owned(),
                added: stat.added,
                removed: stat.removed,
            }
        })
        .collect();
    Ok(Some(GitComparison {
        label: format!("{head_ref} → {base_ref}"),
        base_ref,
        head_ref,
        files,
    }))
}

pub fn load_branch_diff(workspace: &Path, base_ref: &str, path: &str) -> Result<String, String> {
    let range = format!("{base_ref}...HEAD");
    let output = run_git(
        workspace,
        &["diff", "--no-color", "--no-ext-diff", &range, "--", path],
    )?;
    if output.trim().is_empty() {
        Ok("（没有可显示的文本差异）".to_owned())
    } else {
        Ok(truncate_diff(output))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRepository {
    pub repo_root: PathBuf,
    pub workspace_in_repo_path: String,
}

pub fn resolve_repository(workspace: &Path) -> Result<GitRepository, String> {
    let root = run_git(workspace, &["rev-parse", "--show-toplevel"])?;
    let root = root.trim();
    if root.is_empty() {
        return Err("无法解析 Git 仓库根目录。".to_owned());
    }
    let repo_root = PathBuf::from(root);
    let prefix = run_git(workspace, &["rev-parse", "--show-prefix"])?;
    let prefix = normalize_git_relative_path(prefix.trim());
    let workspace_in_repo_path = if prefix.is_empty() {
        ".".to_owned()
    } else {
        prefix.trim_matches('/').to_owned()
    };
    Ok(GitRepository {
        repo_root,
        workspace_in_repo_path,
    })
}

pub fn workspace_relative_path(repo_root: &Path, scope: &str, repo_relative: &str) -> String {
    let repo_relative = normalize_git_relative_path(repo_relative);
    if scope == "." || scope.is_empty() {
        return repo_relative;
    }
    if repo_relative == scope {
        return String::new();
    }
    repo_relative
        .strip_prefix(&format!("{scope}/"))
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let absolute = repo_root.join(&repo_relative);
            absolute.to_string_lossy().into_owned()
        })
}

// ── Git Diff 规范化、RefCell 面板折叠/视图模式状态与视觉快照夹具 ──

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitSectionKind {
    Staged,
    Unstaged,
    Comparison,
    Checkpoints,
    Log,
}

struct GitWorkspaceUiState {
    diff_mode: DiffMode,
    staged_collapsed: bool,
    unstaged_collapsed: bool,
    comparison_collapsed: bool,
    checkpoints_collapsed: bool,
    log_collapsed: bool,
}

impl Default for GitWorkspaceUiState {
    fn default() -> Self {
        Self {
            diff_mode: DiffMode::Unified,
            staged_collapsed: false,
            unstaged_collapsed: false,
            comparison_collapsed: false,
            checkpoints_collapsed: true,
            log_collapsed: true,
        }
    }
}

thread_local! {
    static GIT_PANEL_UI_STATE: RefCell<HashMap<PathBuf, GitWorkspaceUiState>> =
        RefCell::new(HashMap::new());
}

pub fn git_diff_mode(workspace: &Path) -> DiffMode {
    let key = workspace.to_path_buf();
    GIT_PANEL_UI_STATE.with(|map| {
        map.borrow()
            .get(&key)
            .map(|state| state.diff_mode)
            .unwrap_or(DiffMode::Unified)
    })
}

pub fn set_git_diff_mode(workspace: &Path, mode: DiffMode) {
    let key = workspace.to_path_buf();
    GIT_PANEL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        map.entry(key).or_default().diff_mode = mode;
    });
}

#[allow(dead_code)]
pub fn toggle_git_diff_mode(workspace: &Path) -> DiffMode {
    let next = match git_diff_mode(workspace) {
        DiffMode::Unified => DiffMode::Split,
        _ => DiffMode::Unified,
    };
    set_git_diff_mode(workspace, next);
    next
}

pub fn is_git_section_collapsed(workspace: &Path, section: GitSectionKind) -> bool {
    let key = workspace.to_path_buf();
    GIT_PANEL_UI_STATE.with(|map| {
        let map = map.borrow();
        let state = map.get(&key);
        match (state, section) {
            (Some(s), GitSectionKind::Staged) => s.staged_collapsed,
            (Some(s), GitSectionKind::Unstaged) => s.unstaged_collapsed,
            (Some(s), GitSectionKind::Comparison) => s.comparison_collapsed,
            (Some(s), GitSectionKind::Checkpoints) => s.checkpoints_collapsed,
            (Some(s), GitSectionKind::Log) => s.log_collapsed,
            (None, GitSectionKind::Checkpoints | GitSectionKind::Log) => true,
            (None, _) => false,
        }
    })
}

pub fn toggle_git_section_collapsed(workspace: &Path, section: GitSectionKind) -> bool {
    let key = workspace.to_path_buf();
    GIT_PANEL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        let state = map.entry(key).or_default();
        let slot = match section {
            GitSectionKind::Staged => &mut state.staged_collapsed,
            GitSectionKind::Unstaged => &mut state.unstaged_collapsed,
            GitSectionKind::Comparison => &mut state.comparison_collapsed,
            GitSectionKind::Checkpoints => &mut state.checkpoints_collapsed,
            GitSectionKind::Log => &mut state.log_collapsed,
        };
        *slot = !*slot;
        *slot
    })
}

#[allow(dead_code)]
pub fn clear_git_ui_state(workspace: &Path) {
    let key = workspace.to_path_buf();
    GIT_PANEL_UI_STATE.with(|map| {
        map.borrow_mut().remove(&key);
    });
}

fn strip_truncation_marker(raw: &str) -> String {
    let mut lines: Vec<&str> = raw.lines().collect();
    while lines
        .last()
        .is_some_and(|line| line.trim_start().starts_with('…'))
    {
        lines.pop();
    }
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn synthesize_unified_diff(path: &str, body_lines: &[&str]) -> Option<String> {
    let clean_path = normalize_git_relative_path(path);
    let safe_path = if clean_path.is_empty() {
        "file.txt"
    } else {
        clean_path.as_str()
    };
    let mut old_count = 0usize;
    let mut new_count = 0usize;
    let mut body = String::new();
    for line in body_lines {
        if line.starts_with("diff --git ")
            || line.starts_with("index ")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("@@ ")
            || line.starts_with("new file mode ")
            || line.starts_with("deleted file mode ")
            || line.starts_with("old mode ")
            || line.starts_with("new mode ")
            || line.starts_with("similarity index ")
            || line.starts_with("rename from ")
            || line.starts_with("rename to ")
            || line.starts_with("Binary files ")
        {
            continue;
        }
        if line.starts_with('+') {
            new_count += 1;
            body.push_str(line);
            body.push('\n');
        } else if line.starts_with('-') {
            old_count += 1;
            body.push_str(line);
            body.push('\n');
        } else if line.starts_with(' ') {
            old_count += 1;
            new_count += 1;
            body.push_str(line);
            body.push('\n');
        } else if line.starts_with("\\ No newline") {
            body.push_str(line);
            body.push('\n');
        }
    }
    if old_count == 0 && new_count == 0 {
        return None;
    }
    if old_count == 0 {
        Some(format!(
            "diff --git a/{safe_path} b/{safe_path}\nnew file mode 100644\n--- /dev/null\n+++ b/{safe_path}\n@@ -0,0 +1,{new_count} @@\n{body}"
        ))
    } else if new_count == 0 {
        Some(format!(
            "diff --git a/{safe_path} b/{safe_path}\ndeleted file mode 100644\n--- a/{safe_path}\n+++ /dev/null\n@@ -1,{old_count} +0,0 @@\n{body}"
        ))
    } else {
        Some(format!(
            "diff --git a/{safe_path} b/{safe_path}\n--- a/{safe_path}\n+++ b/{safe_path}\n@@ -1,{old_count} +1,{new_count} @@\n{body}"
        ))
    }
}

/// 将标准 `git diff`、仅含 hunk 的补丁或未跟踪文件的 `+` 行文本解析为 [`ParsedDiffFile`] 列表。
pub fn parse_diff_files(path: &str, raw_diff: &str) -> Option<Vec<ParsedDiffFile>> {
    let cleaned = strip_truncation_marker(raw_diff);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed.starts_with('（') {
        return None;
    }
    let direct = ParsedDiffFile::parse(&cleaned);
    if !direct.is_empty() {
        return Some(direct);
    }
    let lines: Vec<&str> = cleaned.lines().collect();
    if lines.iter().any(|line| line.starts_with("@@ ")) {
        let clean_path = normalize_git_relative_path(path);
        let safe_path = if clean_path.is_empty() {
            "file.txt"
        } else {
            clean_path.as_str()
        };
        let wrapped = format!("--- a/{safe_path}\n+++ b/{safe_path}\n{cleaned}");
        let parsed = ParsedDiffFile::parse(&wrapped);
        if !parsed.is_empty() {
            return Some(parsed);
        }
    }
    let synthesized = synthesize_unified_diff(path, &lines)?;
    let parsed = ParsedDiffFile::parse(&synthesized);
    (!parsed.is_empty()).then_some(parsed)
}

pub fn diff_estimated_lines(files: &[ParsedDiffFile]) -> usize {
    files
        .iter()
        .map(|file| file.line_count().max(4) + 2)
        .sum::<usize>()
        .max(4)
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct GitDemoFixture {
    pub status: GitStatus,
    pub branches: Vec<GitBranch>,
    pub selected_path: Option<String>,
    pub selected_staged: bool,
    pub diff_text: Option<String>,
    pub log: Vec<GitCommit>,
    pub comparison: Option<GitComparison>,
}

/// 构造纯数据 Git 面板与差异视图演示夹具（供视觉快照使用，不依赖本机 Git 进程）。
#[allow(dead_code)]
pub fn demo_git_fixture() -> GitDemoFixture {
    let status = GitStatus {
        branch: Some("feat/folio-desk-gpui".to_owned()),
        detached: false,
        upstream: Some("origin/feat/folio-desk-gpui".to_owned()),
        ahead: 2,
        behind: 0,
        changes: vec![
            GitChange {
                path: "apps/nibi-desktop-gpui/src/app/render/inspector.rs".to_owned(),
                orig_path: None,
                index_status: 'M',
                worktree_status: ' ',
                staged: true,
                unstaged: false,
                untracked: false,
                conflict: false,
            },
            GitChange {
                path: "apps/nibi-desktop-gpui/src/files.rs".to_owned(),
                orig_path: None,
                index_status: 'A',
                worktree_status: ' ',
                staged: true,
                unstaged: false,
                untracked: false,
                conflict: false,
            },
            GitChange {
                path: "apps/nibi-desktop-gpui/src/app/render/composer.rs".to_owned(),
                orig_path: None,
                index_status: ' ',
                worktree_status: 'M',
                staged: false,
                unstaged: true,
                untracked: false,
                conflict: false,
            },
            GitChange {
                path: "apps/nibi-desktop-gpui/src/app/render/sidebar.rs".to_owned(),
                orig_path: None,
                index_status: ' ',
                worktree_status: 'M',
                staged: false,
                unstaged: true,
                untracked: false,
                conflict: false,
            },
            GitChange {
                path: "apps/nibi-desktop-gpui/src/visual_snapshot.rs".to_owned(),
                orig_path: None,
                index_status: '?',
                worktree_status: '?',
                staged: false,
                unstaged: false,
                untracked: true,
                conflict: false,
            },
        ],
    };
    let branches = vec![
        GitBranch {
            name: "feat/folio-desk-gpui".to_owned(),
            current: true,
        },
        GitBranch {
            name: "dev".to_owned(),
            current: false,
        },
        GitBranch {
            name: "main".to_owned(),
            current: false,
        },
    ];
    let diff_text = concat!(
        "diff --git a/apps/nibi-desktop-gpui/src/app/render/inspector.rs b/apps/nibi-desktop-gpui/src/app/render/inspector.rs\n",
        "index 9b34a21..f02c8e4 100644\n",
        "--- a/apps/nibi-desktop-gpui/src/app/render/inspector.rs\n",
        "+++ b/apps/nibi-desktop-gpui/src/app/render/inspector.rs\n",
        "@@ -42,8 +42,18 @@ impl NibiDesktopApp {\n",
        "     pub(super) fn render_git_diff_surface(\n",
        "         &self,\n",
        "         palette: theme::Palette,\n",
        "-        diff_text: &str,\n",
        "+        path: &str,\n",
        "+        diff_text: &str,\n",
        "+        mode: DiffMode,\n",
        "+        window: &mut Window,\n",
        "+        cx: &mut Context<Self>,\n",
        "     ) -> AnyElement {\n",
        "-        div().text_color(rgb(palette.ink)).child(diff_text.to_owned()).into_any_element()\n",
        "+        let Some(files) = git::parse_diff_files(path, diff_text) else {\n",
        "+            return empty_diff_notice(palette, diff_text);\n",
        "+        };\n",
        "+        Diff::new(&state)\n",
        "+            .line_number(true)\n",
        "+            .syntax_highlight(true)\n",
        "+            .into_any_element()\n",
        "     }\n",
        " }\n",
    )
    .to_owned();
    let log = vec![
        GitCommit {
            hash: "f02c8e49b12a7d01".to_owned(),
            parents: vec!["9b34a218c30f4e12".to_owned()],
            refs: vec![
                GitCommitRef {
                    name: "HEAD".to_owned(),
                    kind: GitRefKind::Head,
                },
                GitCommitRef {
                    name: "feat/folio-desk-gpui".to_owned(),
                    kind: GitRefKind::Branch,
                },
            ],
            subject: "feat(gpui): add tree-sitter file tree and unified diff inspector".to_owned(),
            author_name: Some("NIBI Studio".to_owned()),
            authored_at_ms: Some(1_767_050_000_000),
        },
        GitCommit {
            hash: "9b34a218c30f4e12".to_owned(),
            parents: vec!["4a81d002ef71bc90".to_owned()],
            refs: vec![GitCommitRef {
                name: "origin/feat/folio-desk-gpui".to_owned(),
                kind: GitRefKind::Remote,
            }],
            subject: "feat(gpui): refine folio desk sidebar hover actions and composer".to_owned(),
            author_name: Some("NIBI Studio".to_owned()),
            authored_at_ms: Some(1_767_042_000_000),
        },
    ];
    let comparison = Some(GitComparison {
        base_ref: "origin/feat/folio-desk-gpui".to_owned(),
        head_ref: "feat/folio-desk-gpui".to_owned(),
        label: "feat/folio-desk-gpui → origin/feat/folio-desk-gpui".to_owned(),
        files: vec![
            GitComparisonFile {
                path: "apps/nibi-desktop-gpui/src/app/render/inspector.rs".to_owned(),
                original_path: None,
                kind: "modified".to_owned(),
                added: 148,
                removed: 62,
            },
            GitComparisonFile {
                path: "apps/nibi-desktop-gpui/src/files.rs".to_owned(),
                original_path: None,
                kind: "added".to_owned(),
                added: 214,
                removed: 0,
            },
        ],
    });
    GitDemoFixture {
        status,
        branches,
        selected_path: Some("apps/nibi-desktop-gpui/src/app/render/inspector.rs".to_owned()),
        selected_staged: true,
        diff_text: Some(diff_text),
        log,
        comparison,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        clean_generated_commit_message, discard, load_branch_diff, load_commit_graph,
        load_comparison, load_status, parse_branches, parse_commit_graph_records, parse_status,
        pull, push, run_git, validate_branch_name,
    };
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn git_available() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
    }

    fn temp_dir(label: &str) -> PathBuf {
        let suffix = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-git-{label}-{}-{stamp}-{suffix}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    fn init_repo(repo: &std::path::Path) {
        run_git(repo, &["init"]).expect("git init");
        run_git(repo, &["config", "user.name", "Test"]).expect("config name");
        run_git(repo, &["config", "user.email", "test@example.com"]).expect("config email");
        run_git(repo, &["config", "commit.gpgsign", "false"]).expect("config gpgsign");
        run_git(repo, &["config", "core.autocrlf", "false"]).expect("config autocrlf");
    }

    #[test]
    fn validates_new_branch_names() {
        assert_eq!(validate_branch_name(" feat/x ").expect("valid"), "feat/x");
        assert!(validate_branch_name("").is_err());
        assert!(validate_branch_name("  ").is_err());
        assert!(validate_branch_name("-bad").is_err());
        assert!(validate_branch_name("bad name").is_err());
    }

    #[test]
    fn cleans_generated_commit_message() {
        assert_eq!(
            clean_generated_commit_message("\n`feat(git): add panel`\n\nmore explanation"),
            "feat(git): add panel"
        );
        assert_eq!(
            clean_generated_commit_message("\"fix: quote\""),
            "fix: quote"
        );
        assert_eq!(clean_generated_commit_message("   \n\n"), "");
        assert_eq!(
            clean_generated_commit_message(&"x".repeat(1200))
                .chars()
                .count(),
            1000
        );
    }

    #[test]
    fn parses_branch_tracking_and_change_entries() {
        let status = parse_status(concat!(
            "## main...origin/main [ahead 2, behind 1]\n",
            "M  src/a.rs\n",
            " M src/b.rs\n",
            "MM src/c.rs\n",
            "?? notes/new.txt\n",
            "R  old name.rs -> new name.rs\n",
            "UU conflict.rs\n",
            "D  gone.rs\n",
        ));
        assert_eq!(status.branch.as_deref(), Some("main"));
        assert_eq!(status.upstream.as_deref(), Some("origin/main"));
        assert_eq!((status.ahead, status.behind), (2, 1));
        assert!(!status.detached);
        assert_eq!(status.changes.len(), 7);
        let staged = &status.changes[0];
        assert!(staged.staged && !staged.unstaged);
        assert_eq!(staged.status_text(), "已暂存");
        let unstaged = &status.changes[1];
        assert!(!unstaged.staged && unstaged.unstaged);
        assert_eq!(unstaged.status_text(), "未暂存");
        let both = &status.changes[2];
        assert!(both.staged && both.unstaged);
        let untracked = &status.changes[3];
        assert!(untracked.untracked && untracked.can_stage() && !untracked.can_unstage());
        assert_eq!(untracked.status_text(), "未跟踪");
        let renamed = &status.changes[4];
        assert_eq!(renamed.orig_path.as_deref(), Some("old name.rs"));
        assert_eq!(renamed.path, "new name.rs");
        assert_eq!(renamed.display_path(), "old name.rs → new name.rs");
        let conflict = &status.changes[5];
        assert!(conflict.conflict);
        assert!(!conflict.staged && !conflict.unstaged);
        assert_eq!(conflict.status_text(), "冲突");
        assert!(conflict.can_stage());
        let deleted = &status.changes[6];
        assert!(deleted.staged);
        assert_eq!(deleted.path, "gone.rs");
    }

    #[test]
    fn parses_detached_empty_and_plain_branches() {
        let detached = parse_status("## HEAD (no branch)\n");
        assert!(detached.detached);
        assert_eq!(detached.branch_label(), "分离 HEAD");
        let empty = parse_status("## No commits yet on trunk\n");
        assert_eq!(empty.branch.as_deref(), Some("trunk"));
        assert!(empty.sync_label().is_none());
        let plain = parse_status("## feature/x\n");
        assert_eq!(plain.branch_label(), "feature/x");
        assert_eq!(plain.changes.len(), 0);
        let branches = parse_branches("*\tmain\n \tfeature/x\n\n");
        assert_eq!(branches.len(), 2);
        assert!(branches[0].current);
        assert_eq!(branches[0].name, "main");
        assert!(!branches[1].current);
        assert_eq!(branches[1].name, "feature/x");
    }

    #[test]
    fn discards_unstaged_staged_and_untracked_changes_safely() {
        if !git_available() {
            return;
        }
        let root = temp_dir("discard");
        let repo = root.join("repo");
        fs::create_dir_all(&repo).expect("mkdir");
        init_repo(&repo);
        fs::write(repo.join("tracked.txt"), "base\n").expect("write");
        run_git(&repo, &["add", "."]).expect("add");
        run_git(&repo, &["commit", "-m", "init"]).expect("commit");

        fs::write(repo.join("tracked.txt"), "unstaged\n").expect("write");
        let status = load_status(&repo).expect("status");
        let change = status
            .changes
            .iter()
            .find(|change| change.path == "tracked.txt")
            .expect("change");
        discard(&repo, change, false).expect("discard unstaged");
        assert_eq!(
            fs::read_to_string(repo.join("tracked.txt")).expect("read"),
            "base\n"
        );

        fs::write(repo.join("untracked.txt"), "temp\n").expect("write");
        let status = load_status(&repo).expect("status");
        let change = status
            .changes
            .iter()
            .find(|change| change.path == "untracked.txt")
            .expect("untracked");
        discard(&repo, change, false).expect("discard untracked");
        assert!(!repo.join("untracked.txt").exists());

        fs::write(repo.join("new.txt"), "new\n").expect("write");
        run_git(&repo, &["add", "new.txt"]).expect("stage");
        let status = load_status(&repo).expect("status");
        let change = status
            .changes
            .iter()
            .find(|change| change.path == "new.txt")
            .expect("new");
        discard(&repo, change, true).expect("discard staged new");
        assert!(!repo.join("new.txt").exists());
        assert!(load_status(&repo).expect("status").changes.is_empty());

        fs::write(repo.join("tracked.txt"), "staged\n").expect("write");
        run_git(&repo, &["add", "tracked.txt"]).expect("stage");
        fs::write(repo.join("tracked.txt"), "worktree\n").expect("write");
        let status = load_status(&repo).expect("status");
        let change = status
            .changes
            .iter()
            .find(|change| change.path == "tracked.txt")
            .expect("change");
        discard(&repo, change, true).expect("discard staged");
        assert_eq!(
            fs::read_to_string(repo.join("tracked.txt")).expect("read"),
            "base\n"
        );
        assert!(load_status(&repo).expect("status").changes.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn pushes_pulls_and_reads_comparison_and_commit_graph() {
        if !git_available() {
            return;
        }
        let root = temp_dir("remote");
        let remote = root.join("remote.git");
        let repo = root.join("repo");
        fs::create_dir_all(&remote).expect("mkdir remote");
        fs::create_dir_all(&repo).expect("mkdir repo");
        run_git(&remote, &["init", "--bare"]).expect("init bare");
        run_git(&remote, &["symbolic-ref", "HEAD", "refs/heads/main"]).expect("bare head");
        init_repo(&repo);
        fs::write(repo.join("README.md"), "one\n").expect("write");
        run_git(&repo, &["add", "."]).expect("add");
        run_git(&repo, &["commit", "-m", "initial commit"]).expect("commit");
        run_git(&repo, &["branch", "-M", "main"]).expect("main");
        run_git(
            &repo,
            &["remote", "add", "origin", remote.to_string_lossy().as_ref()],
        )
        .expect("remote");
        assert!(pull(&repo).is_err(), "pull without upstream must fail");
        let pushed = push(&repo).expect("first push");
        assert!(pushed.contains("origin/main"), "{pushed}");
        let status = load_status(&repo).expect("status");
        assert_eq!(status.upstream.as_deref(), Some("origin/main"));

        let second = root.join("second");
        run_git(
            &root,
            &[
                "clone",
                remote.to_string_lossy().as_ref(),
                second.to_string_lossy().as_ref(),
            ],
        )
        .expect("clone");
        run_git(&second, &["config", "user.name", "Other"]).expect("config");
        run_git(&second, &["config", "user.email", "other@example.com"]).expect("config");
        fs::write(second.join("README.md"), "one\ntwo\n").expect("write");
        run_git(&second, &["add", "."]).expect("add");
        run_git(&second, &["commit", "-m", "second commit"]).expect("commit");
        push(&second).expect("second push");

        pull(&repo).expect("pull");
        assert_eq!(
            fs::read_to_string(repo.join("README.md")).expect("read"),
            "one\ntwo\n"
        );

        fs::write(repo.join("README.md"), "one\ntwo\nthree\n").expect("write");
        run_git(&repo, &["add", "."]).expect("add");
        run_git(&repo, &["commit", "-m", "local ahead"]).expect("commit");
        let comparison = load_comparison(&repo)
            .expect("comparison")
            .expect("upstream comparison");
        assert_eq!(comparison.base_ref, "origin/main");
        assert_eq!(comparison.head_ref, "main");
        assert_eq!(comparison.files.len(), 1);
        assert_eq!(comparison.files[0].path, "README.md");
        assert!(comparison.files[0].added >= 1);
        let diff = load_branch_diff(&repo, "origin/main", "README.md").expect("diff");
        assert!(diff.contains("+three"), "{diff}");

        let (commits, has_more) = load_commit_graph(&repo, 10, 0).expect("graph");
        assert!(!has_more);
        assert_eq!(commits.len(), 3);
        assert_eq!(commits[0].subject, "local ahead");
        assert!(commits[0].refs.iter().any(|r| r.name == "HEAD"));
        let (page, has_more) = load_commit_graph(&repo, 1, 0).expect("graph page");
        assert_eq!(page.len(), 1);
        assert!(has_more);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_commit_graph_records_with_decorations() {
        let record = concat!(
            "abc123\x00parent1 parent2\x00Alice\x001700000000\x00subject\x00",
            "HEAD -> main, tag: v1, origin/main\x1e"
        );
        let commits = parse_commit_graph_records(record);
        assert_eq!(commits.len(), 1);
        let commit = &commits[0];
        assert_eq!(commit.hash, "abc123");
        assert_eq!(commit.parents, vec!["parent1", "parent2"]);
        assert_eq!(commit.author_name.as_deref(), Some("Alice"));
        assert_eq!(commit.authored_at_ms, Some(1_700_000_000_000));
        assert_eq!(commit.subject, "subject");
        let names: Vec<&str> = commit.refs.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["HEAD", "main", "v1", "origin/main"]);
        assert_eq!(parse_commit_graph_records("   ").len(), 0);
    }

    #[test]
    fn parses_standard_untracked_and_demo_diffs() {
        let fixture = super::demo_git_fixture();
        let diff = fixture.diff_text.as_deref().expect("demo diff");
        let path = fixture.selected_path.as_deref().expect("demo path");
        let direct = super::ParsedDiffFile::parse(diff);
        assert_eq!(direct.len(), 1);
        assert_eq!(direct[0].additions(), 12);
        assert_eq!(direct[0].deletions(), 2);

        let files = super::parse_diff_files(path, diff).expect("parse demo diff");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].additions(), 12);
        assert_eq!(files[0].deletions(), 2);

        let malformed = concat!(
            "diff --git a/src/demo.rs b/src/demo.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/demo.rs\n",
            "+++ b/src/demo.rs\n",
            "@@ -1,99 +1,99 @@\n",
            "-let old = 1;\n",
            "+let new = 2;\n",
        );
        let fallback = super::parse_diff_files("src/demo.rs", malformed).expect("fallback diff");
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].additions(), 1);
        assert_eq!(fallback[0].deletions(), 1);

        let untracked = super::parse_diff_files("notes/new.rs", "+fn hi() {}\n+let x = 1;\n")
            .expect("parse untracked");
        assert_eq!(untracked.len(), 1);
        assert_eq!(untracked[0].additions(), 2);

        let truncated = format!("{diff}\n… 差异过大，已截断");
        assert!(super::parse_diff_files(path, &truncated).is_some());
        assert!(super::parse_diff_files(path, "（二进制文件，无文本差异预览）").is_none());

        let ws = temp_dir("git-ui-state");
        assert_eq!(super::git_diff_mode(&ws), super::DiffMode::Unified);
        assert_eq!(super::toggle_git_diff_mode(&ws), super::DiffMode::Split);
        assert!(!super::is_git_section_collapsed(
            &ws,
            super::GitSectionKind::Staged
        ));
        assert!(super::toggle_git_section_collapsed(
            &ws,
            super::GitSectionKind::Staged
        ));
        super::clear_git_ui_state(&ws);
        let _ = fs::remove_dir_all(&ws);
    }
}
