//! git 状态（`Git::git_status`，docs/specs/rust-cli/context.md §12）。
//!
//! 命令见 context.md §12：
//! 各命令并发执行，非零退出时该项输出为空（`preserveOutputOnError: false`），stdout 去掉首尾空白。
//! 进程经 `nibi-kernel-proc` 启动，环境是白名单投影加上受限的 git 变量。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use nibi_kernel_api::env::EnvError;
use nibi_kernel_api::env_git::{GitDiff, GitSnapshot, GitStatus};

use crate::host::git_root;

/// 命令的默认超时（10 分钟）。
const TIMEOUT: Duration = Duration::from_secs(600);

/// 读分支的命令不跑仓库的 hook 与 fsmonitor。
const NO_HOOKS: [&str; 4] = ["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor="];

/// 挡住 remote helper、hooks、fsmonitor 与默认 filter 的配置项（经 `GIT_CONFIG_PARAMETERS` 传入）。
const BASE_FILTER_AND_HOOK_GUARD: &str =
    "'alias.remote-none=version' 'alias.remote-none.command=version' \
     'alias.remote-/.command=version' 'fetch.bundleURI=' 'help.autocorrect=0' \
     'core.hooksPath=/dev/null' 'core.fsmonitor=' \
     'filter.lfs.clean=' 'filter.lfs.smudge=' 'filter.lfs.process=' \
     'filter.lfs.required=false' 'diff.lfs.textconv='";

/// git 不交互地要凭据（git 的安全环境里有；worktree 也用，F55：以前写了两次）。
pub(crate) const NO_TERMINAL_PROMPT: (&str, &str) = ("GIT_TERMINAL_PROMPT", "0");

/// 为 `cwd` 下任意仓库补充自定义 `filter.*` / `diff.*` 外部命令禁用项，供 `git` 与 `worktree` 共用。
pub(crate) async fn append_custom_driver_guards(
    cwd: &Path,
    env: &mut BTreeMap<String, String>,
) {
    env.entry("GIT_LFS_SKIP_SMUDGE".to_owned())
        .or_insert_with(|| "1".to_owned());
    env.entry("GIT_CONFIG_PARAMETERS".to_owned())
        .or_insert_with(|| BASE_FILTER_AND_HOOK_GUARD.to_owned());
    let mut command = nibi_kernel_proc::command("git");
    command
        .args([
            "config",
            "--null",
            "--get-regexp",
            r"^(filter|diff)\..*\.(clean|smudge|process|required|textconv|command)$",
        ])
        .current_dir(cwd)
        .env_clear()
        .envs(&*env)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let Ok(Ok(output)) = tokio::time::timeout(TIMEOUT, command.output()).await else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let mut extra = Vec::new();
    let mut seen_filters = std::collections::BTreeSet::new();
    let mut seen_diffs = std::collections::BTreeSet::new();
    for record in raw.split('\0') {
        let key = record.lines().next().unwrap_or("").trim();
        if key.is_empty() {
            continue;
        }
        let Some((section_and_driver, _field)) = key.rsplit_once('.') else {
            continue;
        };
        if let Some(driver) = section_and_driver.strip_prefix("filter.") {
            if driver.eq_ignore_ascii_case("lfs") || !seen_filters.insert(driver.to_owned()) {
                continue;
            }
            let esc = driver.replace('\'', "'\\''");
            extra.push(format!("'filter.{esc}.clean='"));
            extra.push(format!("'filter.{esc}.smudge='"));
            extra.push(format!("'filter.{esc}.process='"));
            extra.push(format!("'filter.{esc}.required=false'"));
        } else if let Some(driver) = section_and_driver.strip_prefix("diff.") {
            if driver.eq_ignore_ascii_case("lfs") || !seen_diffs.insert(driver.to_owned()) {
                continue;
            }
            let esc = driver.replace('\'', "'\\''");
            extra.push(format!("'diff.{esc}.textconv='"));
            extra.push(format!("'diff.{esc}.command='"));
        }
    }
    if !extra.is_empty()
        && let Some(base_params) = env.get_mut("GIT_CONFIG_PARAMETERS")
    {
        if !base_params.is_empty() {
            base_params.push(' ');
        }
        base_params.push_str(&extra.join(" "));
    }
}

/// 白名单投影后再加受限的变量：不提示输入、不走网络取对象、不用 ssh、
/// PATH 只留绝对路径。
fn restricted(projected: BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut env = projected;
    for (name, value) in [
        ("GIT_ALLOW_PROTOCOL", "/"),
        ("GIT_CONFIG_PARAMETERS", BASE_FILTER_AND_HOOK_GUARD),
        ("GIT_NO_LAZY_FETCH", "1"),
        ("GIT_NO_REPLACE_OBJECTS", "1"),
        NO_TERMINAL_PROMPT,
        ("GIT_LFS_SKIP_SMUDGE", "1"),
        ("GIT_SSH_COMMAND", "false"),
    ] {
        env.insert(name.to_owned(), value.to_owned());
    }
    if cfg!(unix)
        && let Some(path) = env.get_mut("PATH")
    {
        let kept: Vec<&str> = path
            .split(':')
            .filter(|entry| entry.starts_with('/'))
            .collect();
        *path = if kept.is_empty() {
            "/dev/null".to_owned()
        } else {
            kept.join(":")
        };
    }
    env
}

struct Git {
    cwd: PathBuf,
    env: BTreeMap<String, String>,
}

impl Git {
    /// 跑一条 git 命令：成功时为 stdout（去首尾空白），否则为 None。
    async fn run(&self, args: &[&str]) -> Option<String> {
        let mut command = nibi_kernel_proc::command("git");
        command
            .args(args)
            .current_dir(&self.cwd)
            .env_clear()
            .envs(&self.env)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        match tokio::time::timeout(TIMEOUT, command.output()).await {
            Ok(Ok(output)) if output.status.success() => {
                Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
            }
            Ok(Ok(_) | Err(_)) | Err(_) => None,
        }
    }

    async fn output(&self, args: &[&str]) -> String {
        self.run(args).await.unwrap_or_default()
    }

    async fn ref_exists(&self, name: &str) -> bool {
        let reference = format!("refs/remotes/origin/{name}");
        let args = [
            &NO_HOOKS[..],
            &["show-ref", "--verify", "--quiet", &reference],
        ]
        .concat();
        self.run(&args).await.is_some()
    }

    /// 当前分支；分离头或读不到时为 `HEAD`。用 symbolic-ref：没有提交的分支也有名字（与读 HEAD 文件
    /// 相同；`rev-parse --abbrev-ref` 在这种仓库上会失败）。
    async fn branch(&self) -> String {
        let args = [&NO_HOOKS[..], &["symbolic-ref", "--short", "-q", "HEAD"]].concat();
        self.run(&args)
            .await
            .filter(|branch| !branch.is_empty())
            .unwrap_or_else(|| "HEAD".to_owned())
    }

    /// `origin/HEAD` 指向且存在的分支，否则 main / master 中存在的一个，都没有为 main。
    async fn default_branch(&self) -> String {
        let args = [
            &NO_HOOKS[..],
            &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
        ]
        .concat();
        if let Some(target) = self.run(&args).await {
            let name = target.strip_prefix("origin/").unwrap_or(&target);
            if !name.is_empty() && self.ref_exists(name).await {
                return name.to_owned();
            }
        }
        for name in ["main", "master"] {
            if self.ref_exists(name).await {
                return name.to_owned();
            }
        }
        "main".to_owned()
    }
}

pub(crate) async fn status(
    cwd: &Path,
    projected: BTreeMap<String, String>,
) -> Result<GitStatus, EnvError> {
    let start = cwd.to_path_buf();
    let root = nibi_kernel_base::blocking(move || git_root(&start))
        .await
        .map_err(|error| EnvError::Io {
            message: error.to_string(),
        })?;
    if root.is_none() {
        return Ok(GitStatus::NotRepository);
    }
    let mut env = restricted(projected);
    append_custom_driver_guards(cwd, &mut env).await;
    let git = Git {
        cwd: cwd.to_path_buf(),
        env,
    };
    let (branch, default_branch, status, recent_commits, user_name) = tokio::join!(
        git.branch(),
        git.default_branch(),
        git.output(&[
            "--no-optional-locks",
            "status",
            "--short",
            "--ignore-submodules=dirty",
        ]),
        git.output(&["--no-optional-locks", "log", "--oneline", "-n", "5"]),
        git.output(&["config", "user.name"]),
    );
    Ok(GitStatus::Repository(GitSnapshot {
        branch,
        default_branch,
        status,
        recent_commits,
        user_name: (!user_name.is_empty()).then_some(user_name),
    }))
}

/// 未提交改动（`Git::git_diff`，docs/specs/rust-cli/tui-manage.md §4.1）：diff、hunk 与未跟踪文件
/// 三组命令并发执行，原始输出交给前端解析。
pub(crate) async fn diff(
    cwd: &Path,
    projected: BTreeMap<String, String>,
) -> Result<GitDiff, EnvError> {
    let start = cwd.to_path_buf();
    let root = nibi_kernel_base::blocking(move || git_root(&start))
        .await
        .map_err(|error| EnvError::Io {
            message: error.to_string(),
        })?;
    if root.is_none() {
        return Ok(GitDiff::NotRepository);
    }
    let mut env = restricted(projected);
    append_custom_driver_guards(cwd, &mut env).await;
    let git = Git {
        cwd: cwd.to_path_buf(),
        env,
    };
    let (numstat, patch, untracked) = tokio::join!(
        git.output(&[
            "--no-optional-locks",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "HEAD",
            "--numstat"
        ]),
        git.output(&[
            "--no-optional-locks",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "HEAD"
        ]),
        git.output(&[
            "--no-optional-locks",
            "ls-files",
            "--others",
            "--exclude-standard"
        ]),
    );
    Ok(GitDiff::Repository {
        numstat,
        patch,
        untracked,
    })
}

#[cfg(test)]
#[path = "git_tests.rs"]
pub(crate) mod tests;
