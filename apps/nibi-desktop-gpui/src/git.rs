//! 工作区 Git 面板后端：直接调用本机 `git` CLI（不经过内核协议）。

use std::path::Path;
use std::process::Command;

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

    pub fn can_stage(&self) -> bool {
        self.unstaged || self.untracked || self.conflict
    }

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

fn run_git(workspace: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    command
        .arg("--no-pager")
        .arg("-C")
        .arg(workspace)
        .arg("-c")
        .arg("core.quotepath=false")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000);
    }
    let output = command
        .output()
        .map_err(|error| format!("无法运行 git：{error}"))?;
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

#[cfg(test)]
mod tests {
    use super::{
        clean_generated_commit_message, parse_branches, parse_status, validate_branch_name,
    };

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
}
