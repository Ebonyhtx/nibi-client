//! Git checkpoint 底座（W1-10）：用临时 index + hidden ref 保存/比较/恢复 workspace 快照。
//!
//! 语义与旧桌面 `gitCheckpointService` 对齐：checkpoint 不污染用户 index 与分支历史，
//! 只操作当前 workspace scope；恢复前检查受影响路径是否仍等于 fromCheckpoint，
//! 有冲突时默认不覆盖，`force=true` 才强制恢复。

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ring::rand::SecureRandom as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::git::{
    GitNameStatus, GitNumstat, ensure_git_success, git_output_with_env, parse_name_status_records,
    parse_numstat_records, resolve_repository, run_git_with_env, workspace_relative_path,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCheckpointMeta {
    pub checkpoint_id: String,
    pub workspace_path: String,
    pub repo_root: String,
    pub workspace_in_repo_path: String,
    pub created_at: u64,
    pub ref_name: String,
    pub commit_oid: String,
    pub scope: String,
}

impl GitCheckpointMeta {
    fn to_json(&self) -> Value {
        json!({
            "checkpointId": self.checkpoint_id,
            "workspacePath": self.workspace_path,
            "repoRoot": self.repo_root,
            "workspaceInRepoPath": self.workspace_in_repo_path,
            "createdAt": self.created_at,
            "refName": self.ref_name,
            "commitOid": self.commit_oid,
            "scope": self.scope,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let scope = value.get("scope")?.as_str()?;
        if scope != "workspace" {
            return None;
        }
        let checkpoint_id = value.get("checkpointId")?.as_str()?.to_owned();
        let workspace_path = value.get("workspacePath")?.as_str()?.to_owned();
        let repo_root = value.get("repoRoot")?.as_str()?.to_owned();
        let workspace_in_repo_path = value.get("workspaceInRepoPath")?.as_str()?.to_owned();
        let created_at = value.get("createdAt")?.as_u64()?;
        let ref_name = value.get("refName")?.as_str()?.to_owned();
        let commit_oid = value.get("commitOid")?.as_str()?.to_owned();
        if checkpoint_id.is_empty()
            || workspace_path.is_empty()
            || repo_root.is_empty()
            || workspace_in_repo_path.is_empty()
            || ref_name.is_empty()
            || commit_oid.is_empty()
        {
            return None;
        }
        Some(Self {
            checkpoint_id,
            workspace_path,
            repo_root,
            workspace_in_repo_path,
            created_at,
            ref_name,
            commit_oid,
            scope: "workspace".to_owned(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCheckpointFileDiff {
    pub path: String,
    pub repo_relative_path: String,
    pub workspace_relative_path: String,
    pub original_path: Option<String>,
    pub original_repo_relative_path: Option<String>,
    pub kind: String,
    pub added: u64,
    pub removed: u64,
}

impl GitCheckpointFileDiff {
    #[allow(dead_code, reason = "检查点差异展示辅助，供后续逐轮回退 UI 接线")]
    pub fn display_path(&self) -> String {
        match &self.original_repo_relative_path {
            Some(original) if original != &self.repo_relative_path => {
                format!("{original} → {}", self.repo_relative_path)
            }
            _ => self.repo_relative_path.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCheckpointDiff {
    pub from_checkpoint_id: String,
    pub to_checkpoint_id: String,
    pub files: Vec<GitCheckpointFileDiff>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitCheckpointConflictReason {
    ContentMismatch,
    MissingInWorktree,
    UnexpectedFileInWorktree,
    TypeMismatch,
}

impl GitCheckpointConflictReason {
    #[allow(dead_code, reason = "冲突原因序列化辅助，供后续逐轮回退 UI 接线")]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ContentMismatch => "content-mismatch",
            Self::MissingInWorktree => "missing-in-worktree",
            Self::UnexpectedFileInWorktree => "unexpected-file-in-worktree",
            Self::TypeMismatch => "type-mismatch",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ContentMismatch => "内容已变化",
            Self::MissingInWorktree => "文件已不存在",
            Self::UnexpectedFileInWorktree => "存在基线之外的新文件",
            Self::TypeMismatch => "文件类型不匹配",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCheckpointConflict {
    pub path: PathBuf,
    pub repo_relative_path: String,
    pub workspace_relative_path: String,
    pub reason: GitCheckpointConflictReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCheckpointRestoreResult {
    pub success: bool,
    pub conflicts: Vec<GitCheckpointConflict>,
    pub restored_paths: Vec<String>,
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn workspace_hash(workspace_path: &str) -> String {
    let digest = Sha256::digest(workspace_path.as_bytes());
    let mut out = String::new();
    for byte in digest.iter().take(6) {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn new_checkpoint_id() -> String {
    let mut random = [0u8; 8];
    let _ = ring::rand::SystemRandom::new().fill(&mut random);
    let mut hex = String::new();
    for byte in random {
        let _ = write!(hex, "{byte:02x}");
    }
    format!("cp-{}-{hex}", now_millis())
}

fn is_safe_checkpoint_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '-' || character == '_'
        })
}

fn normalize_repo_relative(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_owned()
}

fn absolute_repo_path(repo_root: &Path, repo_relative: &str) -> PathBuf {
    repo_root.join(repo_relative.replace('/', std::path::MAIN_SEPARATOR_STR))
}

#[derive(Debug, Clone)]
pub struct GitCheckpointStore {
    root_dir: PathBuf,
}

impl GitCheckpointStore {
    pub fn new(root_dir: PathBuf) -> Self {
        Self { root_dir }
    }

    fn workspace_dir(&self, workspace: &str) -> PathBuf {
        self.root_dir.join(workspace_hash(workspace))
    }

    fn manifest_path(&self, workspace: &str, checkpoint_id: &str) -> Result<PathBuf, String> {
        if !is_safe_checkpoint_id(checkpoint_id) {
            return Err(format!("无效的检查点 ID：{checkpoint_id}"));
        }
        Ok(self
            .workspace_dir(workspace)
            .join(format!("{checkpoint_id}.json")))
    }

    pub fn save(&self, meta: &GitCheckpointMeta) -> Result<(), String> {
        let path = self.manifest_path(&meta.workspace_path, &meta.checkpoint_id)?;
        let dir = path.parent().ok_or_else(|| "检查点目录无效。".to_owned())?;
        fs::create_dir_all(dir).map_err(|error| format!("创建检查点目录失败：{error}"))?;
        let temp = dir.join(format!(
            ".{}.{}.tmp",
            meta.checkpoint_id,
            std::process::id()
        ));
        let content = format!(
            "{}\n",
            serde_json::to_string_pretty(&meta.to_json())
                .map_err(|error| format!("序列化检查点失败：{error}"))?
        );
        fs::write(&temp, content).map_err(|error| format!("写入检查点失败：{error}"))?;
        if let Err(error) = fs::rename(&temp, &path) {
            let _ = fs::remove_file(&temp);
            return Err(format!("保存检查点失败：{error}"));
        }
        Ok(())
    }

    pub fn load(
        &self,
        workspace: &str,
        checkpoint_id: &str,
    ) -> Result<Option<GitCheckpointMeta>, String> {
        let path = self.manifest_path(workspace, checkpoint_id)?;
        let Ok(raw) = fs::read_to_string(&path) else {
            return Ok(None);
        };
        let Ok(value) = serde_json::from_str::<Value>(&raw) else {
            return Ok(None);
        };
        let Some(meta) = GitCheckpointMeta::from_json(&value) else {
            return Ok(None);
        };
        if meta.workspace_path != workspace {
            return Ok(None);
        }
        Ok(Some(meta))
    }

    pub fn list(&self, workspace: &str) -> Result<Vec<GitCheckpointMeta>, String> {
        let dir = self.workspace_dir(workspace);
        let Ok(entries) = fs::read_dir(&dir) else {
            return Ok(Vec::new());
        };
        let mut metas = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let Some(meta) = GitCheckpointMeta::from_json(&value) else {
                continue;
            };
            if meta.workspace_path == workspace {
                metas.push(meta);
            }
        }
        metas.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| left.checkpoint_id.cmp(&right.checkpoint_id))
        });
        Ok(metas)
    }

    pub fn delete(&self, workspace: &str, checkpoint_id: &str) -> Result<(), String> {
        let path = self.manifest_path(workspace, checkpoint_id)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("删除检查点失败：{error}")),
        }
    }
}

#[derive(Debug, Clone)]
pub struct GitCheckpointService {
    store: GitCheckpointStore,
    index_root: PathBuf,
}

impl GitCheckpointService {
    pub fn open_default() -> Result<Self, String> {
        let paths = crate::paths::ShellPaths::resolve()
            .ok_or_else(|| "无法解析数据目录，无法使用 Git 检查点。".to_owned())?;
        Ok(Self {
            store: GitCheckpointStore::new(paths.config_dir().join("checkpoints")),
            index_root: paths.data_base().join(".nibi").join("git-checkpoint-index"),
        })
    }

    #[allow(dead_code, reason = "测试注入检查点存储根")]
    pub fn with_roots(store_root: PathBuf, index_root: PathBuf) -> Self {
        Self {
            store: GitCheckpointStore::new(store_root),
            index_root,
        }
    }

    pub fn list_checkpoints(&self, workspace: &Path) -> Result<Vec<GitCheckpointMeta>, String> {
        self.store.list(&workspace.to_string_lossy())
    }

    pub fn create_checkpoint(&self, workspace: &Path) -> Result<GitCheckpointMeta, String> {
        let id = new_checkpoint_id();
        let meta = self.create_snapshot(workspace, &id)?;
        self.store.save(&meta)?;
        Ok(meta)
    }

    fn create_snapshot(
        &self,
        workspace: &Path,
        checkpoint_id: &str,
    ) -> Result<GitCheckpointMeta, String> {
        if !is_safe_checkpoint_id(checkpoint_id) {
            return Err(format!("无效的检查点 ID：{checkpoint_id}"));
        }
        let resolution = resolve_repository(workspace)?;
        let workspace_path = workspace.to_string_lossy().into_owned();
        let repo_root = &resolution.repo_root;
        let scope = &resolution.workspace_in_repo_path;
        let pathspec = if scope == "." { "." } else { scope.as_str() };
        let ref_name = format!(
            "refs/nibi/checkpoints/{}/{checkpoint_id}",
            workspace_hash(&workspace_path)
        );
        fs::create_dir_all(&self.index_root)
            .map_err(|error| format!("创建检查点临时目录失败：{error}"))?;
        let temp_dir = self.index_root.join(format!("index-{checkpoint_id}"));
        if temp_dir.exists() {
            let _ = fs::remove_dir_all(&temp_dir);
        }
        fs::create_dir(&temp_dir).map_err(|error| format!("创建检查点临时目录失败：{error}"))?;
        let index_file = temp_dir.join("index");
        let index_env = index_file.to_string_lossy().into_owned();
        let env: Vec<(&str, &str)> = vec![
            ("GIT_INDEX_FILE", index_env.as_str()),
            ("GIT_AUTHOR_NAME", "NIBI Checkpoint"),
            ("GIT_AUTHOR_EMAIL", "checkpoint@nibi.local"),
            ("GIT_COMMITTER_NAME", "NIBI Checkpoint"),
            ("GIT_COMMITTER_EMAIL", "checkpoint@nibi.local"),
        ];

        let result = (|| -> Result<GitCheckpointMeta, String> {
            let mut primed = false;
            if let Ok(index_path_output) =
                run_git_with_env(repo_root, &["rev-parse", "--git-path", "index"], &[])
            {
                let raw = index_path_output.trim();
                if !raw.is_empty() {
                    let user_index = if Path::new(raw).is_absolute() {
                        PathBuf::from(raw)
                    } else {
                        repo_root.join(raw)
                    };
                    if fs::copy(&user_index, &index_file).is_ok() {
                        primed = true;
                    }
                }
            }
            if !primed {
                let _ = run_git_with_env(repo_root, &["read-tree", "HEAD"], &env);
            }
            let add_output = git_output_with_env(repo_root, &["add", "-A", "--", pathspec], &env)?;
            ensure_git_success(&["add", "-A", "--", pathspec], &add_output)?;
            let tree = run_git_with_env(repo_root, &["write-tree"], &env)?
                .trim()
                .to_owned();
            if tree.is_empty() {
                return Err("创建检查点失败：write-tree 没有返回 tree。".to_owned());
            }
            let message = format!("nibi checkpoint {checkpoint_id}");
            let commit_oid =
                run_git_with_env(repo_root, &["commit-tree", &tree, "-m", &message], &env)?
                    .trim()
                    .to_owned();
            if commit_oid.is_empty() {
                return Err("创建检查点失败：commit-tree 没有返回 commit。".to_owned());
            }
            run_git_with_env(repo_root, &["update-ref", &ref_name, &commit_oid], &[])?;
            Ok(GitCheckpointMeta {
                checkpoint_id: checkpoint_id.to_owned(),
                workspace_path: workspace_path.clone(),
                repo_root: repo_root.to_string_lossy().into_owned(),
                workspace_in_repo_path: scope.clone(),
                created_at: now_millis(),
                ref_name,
                commit_oid,
                scope: "workspace".to_owned(),
            })
        })();
        let _ = fs::remove_dir_all(&temp_dir);
        result
    }

    fn load_checkpoint(
        &self,
        workspace: &Path,
        checkpoint_id: &str,
    ) -> Result<GitCheckpointMeta, String> {
        let workspace_path = workspace.to_string_lossy();
        let meta = self
            .store
            .load(&workspace_path, checkpoint_id)?
            .ok_or_else(|| format!("检查点不存在：{checkpoint_id}"))?;
        if meta.workspace_path != workspace_path {
            return Err(format!("检查点 workspace 不匹配：{checkpoint_id}"));
        }
        Ok(meta)
    }

    fn ensure_comparable(
        left: &GitCheckpointMeta,
        right: &GitCheckpointMeta,
    ) -> Result<(), String> {
        if left.repo_root != right.repo_root {
            return Err("检查点 repoRoot 不一致。".to_owned());
        }
        if left.scope != right.scope {
            return Err("检查点 scope 不一致。".to_owned());
        }
        if left.workspace_in_repo_path != right.workspace_in_repo_path {
            return Err("检查点 workspace scope 不一致。".to_owned());
        }
        Ok(())
    }

    fn compute_diff(
        from: &GitCheckpointMeta,
        to: &GitCheckpointMeta,
    ) -> Result<GitCheckpointDiff, String> {
        let repo_root = Path::new(&from.repo_root);
        let scope_arg = if from.workspace_in_repo_path == "." {
            "."
        } else {
            from.workspace_in_repo_path.as_str()
        };
        let name_args = [
            "diff",
            "--name-status",
            "--find-renames",
            "-z",
            &from.commit_oid,
            &to.commit_oid,
            "--",
            scope_arg,
        ];
        let name_output = run_git_with_env(repo_root, &name_args, &[])?;
        let name_statuses: Vec<GitNameStatus> = parse_name_status_records(&name_output);
        let numstat_args = [
            "diff",
            "--numstat",
            "--find-renames",
            "-z",
            &from.commit_oid,
            &to.commit_oid,
            "--",
            scope_arg,
        ];
        let numstat_output = run_git_with_env(repo_root, &numstat_args, &[])?;
        let numstats: Vec<GitNumstat> = parse_numstat_records(&numstat_output);
        let stat_by_path: BTreeMap<&str, &GitNumstat> = numstats
            .iter()
            .map(|stat| (stat.path.as_str(), stat))
            .collect();
        let mut files = Vec::new();
        for entry in name_statuses {
            let stat = stat_by_path.get(entry.path.as_str()).copied().or_else(|| {
                entry
                    .original_path
                    .as_deref()
                    .and_then(|original| stat_by_path.get(original).copied())
            });
            let kind = match entry.kind {
                'A' => "added",
                'D' => "deleted",
                'R' | 'C' => "renamed",
                _ => "modified",
            };
            let workspace_relative =
                workspace_relative_path(repo_root, &from.workspace_in_repo_path, &entry.path);
            let _original_workspace_relative = entry.original_path.as_deref().map(|original| {
                workspace_relative_path(repo_root, &from.workspace_in_repo_path, original)
            });
            files.push(GitCheckpointFileDiff {
                path: absolute_repo_path(repo_root, &entry.path)
                    .to_string_lossy()
                    .into_owned(),
                repo_relative_path: entry.path.clone(),
                workspace_relative_path: workspace_relative,
                original_path: entry.original_path.as_deref().map(|original| {
                    absolute_repo_path(repo_root, original)
                        .to_string_lossy()
                        .into_owned()
                }),
                original_repo_relative_path: entry.original_path,
                kind: kind.to_owned(),
                added: stat.map(|stat| stat.added).unwrap_or(0),
                removed: stat.map(|stat| stat.removed).unwrap_or(0),
            });
        }
        Ok(GitCheckpointDiff {
            from_checkpoint_id: from.checkpoint_id.clone(),
            to_checkpoint_id: to.checkpoint_id.clone(),
            files,
        })
    }

    #[allow(
        dead_code,
        reason = "旧桌面 GitCheckpointService 同构 API，保留供后续逐轮回退接线"
    )]
    pub fn diff_checkpoints(
        &self,
        workspace: &Path,
        from_checkpoint_id: &str,
        to_checkpoint_id: &str,
    ) -> Result<GitCheckpointDiff, String> {
        let from = self.load_checkpoint(workspace, from_checkpoint_id)?;
        let to = self.load_checkpoint(workspace, to_checkpoint_id)?;
        Self::ensure_comparable(&from, &to)?;
        Self::compute_diff(&from, &to)
    }

    fn collect_workspace_conflicts(
        meta: &GitCheckpointMeta,
        affected_repo_paths: &[String],
    ) -> Result<Vec<GitCheckpointConflict>, String> {
        if affected_repo_paths.is_empty() {
            return Ok(Vec::new());
        }
        let repo_root = Path::new(&meta.repo_root);
        let mut args: Vec<&str> = vec!["ls-tree", "-r", "-z", &meta.commit_oid, "--"];
        for path in affected_repo_paths {
            args.push(path.as_str());
        }
        let tree_output = run_git_with_env(repo_root, &args, &[])?;
        let mut tree_entries: BTreeMap<String, (String, String)> = BTreeMap::new();
        for record in tree_output.split('\0').filter(|record| !record.is_empty()) {
            let Some((header, path)) = record.split_once('\t') else {
                continue;
            };
            let mut fields = header.split_whitespace();
            let mode = fields.next().unwrap_or("100644");
            let _kind = fields.next().unwrap_or("blob");
            let oid = fields.next().unwrap_or_default();
            if !oid.is_empty() {
                tree_entries.insert(
                    normalize_repo_relative(path),
                    (mode.to_owned(), oid.to_owned()),
                );
            }
        }
        let mut conflicts = BTreeMap::new();
        for repo_relative in affected_repo_paths {
            let normalized = normalize_repo_relative(repo_relative);
            let absolute = absolute_repo_path(repo_root, &normalized);
            let expected = tree_entries.get(&normalized);
            let Some((mode, expected_oid)) = expected else {
                if fs::symlink_metadata(&absolute).is_ok() {
                    conflicts.insert(
                        normalized.clone(),
                        GitCheckpointConflict {
                            path: absolute,
                            repo_relative_path: normalized.clone(),
                            workspace_relative_path: workspace_relative_path(
                                repo_root,
                                &meta.workspace_in_repo_path,
                                &normalized,
                            ),
                            reason: GitCheckpointConflictReason::UnexpectedFileInWorktree,
                        },
                    );
                }
                continue;
            };
            let Ok(stats) = fs::symlink_metadata(&absolute) else {
                conflicts.insert(
                    normalized.clone(),
                    GitCheckpointConflict {
                        path: absolute,
                        repo_relative_path: normalized.clone(),
                        workspace_relative_path: workspace_relative_path(
                            repo_root,
                            &meta.workspace_in_repo_path,
                            &normalized,
                        ),
                        reason: GitCheckpointConflictReason::MissingInWorktree,
                    },
                );
                continue;
            };
            let expects_symlink = mode == "120000";
            if stats.is_dir() || (expects_symlink && !stats.file_type().is_symlink()) {
                conflicts.insert(
                    normalized.clone(),
                    GitCheckpointConflict {
                        path: absolute,
                        repo_relative_path: normalized.clone(),
                        workspace_relative_path: workspace_relative_path(
                            repo_root,
                            &meta.workspace_in_repo_path,
                            &normalized,
                        ),
                        reason: GitCheckpointConflictReason::TypeMismatch,
                    },
                );
                continue;
            }
            let absolute_text = absolute.to_string_lossy().into_owned();
            let hash = run_git_with_env(
                repo_root,
                &["hash-object", "--no-filters", &absolute_text],
                &[],
            )?
            .trim()
            .to_owned();
            if hash == *expected_oid {
                continue;
            }
            conflicts.insert(
                normalized.clone(),
                GitCheckpointConflict {
                    path: absolute,
                    repo_relative_path: normalized.clone(),
                    workspace_relative_path: workspace_relative_path(
                        repo_root,
                        &meta.workspace_in_repo_path,
                        &normalized,
                    ),
                    reason: GitCheckpointConflictReason::ContentMismatch,
                },
            );
        }
        Ok(conflicts.into_values().collect())
    }

    fn affected_repo_paths(diff: &GitCheckpointDiff) -> Vec<String> {
        let mut set = std::collections::BTreeSet::new();
        for file in &diff.files {
            set.insert(normalize_repo_relative(&file.repo_relative_path));
            if let Some(original) = &file.original_repo_relative_path {
                set.insert(normalize_repo_relative(original));
            }
        }
        set.into_iter().collect()
    }

    fn restore_between_meta(
        &self,
        from: &GitCheckpointMeta,
        to: &GitCheckpointMeta,
        force: bool,
    ) -> Result<GitCheckpointRestoreResult, String> {
        let diff = Self::compute_diff(from, to)?;
        let affected = Self::affected_repo_paths(&diff);
        if affected.is_empty() {
            return Ok(GitCheckpointRestoreResult {
                success: true,
                conflicts: Vec::new(),
                restored_paths: Vec::new(),
            });
        }
        let conflicts = Self::collect_workspace_conflicts(from, &affected)?;
        if !conflicts.is_empty() && !force {
            return Ok(GitCheckpointRestoreResult {
                success: false,
                conflicts,
                restored_paths: Vec::new(),
            });
        }
        let repo_root = Path::new(&to.repo_root);
        let restore_paths: Vec<&str> = diff
            .files
            .iter()
            .filter(|file| file.kind != "deleted")
            .map(|file| file.repo_relative_path.as_str())
            .collect();
        if !restore_paths.is_empty() {
            let mut args = vec!["restore", "--source", &to.commit_oid, "--worktree", "--"];
            args.extend(restore_paths.iter().copied());
            run_git_with_env(repo_root, &args, &[])?;
        }
        for file in &diff.files {
            if file.kind == "deleted" {
                remove_file_if_exists(Path::new(&file.path))?;
            } else if file.kind == "renamed"
                && let Some(original) = &file.original_repo_relative_path
            {
                remove_file_if_exists(&absolute_repo_path(repo_root, original))?;
            }
        }
        let verify_conflicts = Self::collect_workspace_conflicts(to, &affected)?;
        if !verify_conflicts.is_empty() {
            return Err("检查点恢复校验失败。".to_owned());
        }
        Ok(GitCheckpointRestoreResult {
            success: true,
            conflicts: Vec::new(),
            restored_paths: diff.files.iter().map(|file| file.path.clone()).collect(),
        })
    }

    #[allow(
        dead_code,
        reason = "旧桌面 GitCheckpointService 同构 API，保留供后续逐轮回退接线"
    )]
    pub fn restore_between_checkpoints(
        &self,
        workspace: &Path,
        from_checkpoint_id: &str,
        to_checkpoint_id: &str,
        force: bool,
    ) -> Result<GitCheckpointRestoreResult, String> {
        let from = self.load_checkpoint(workspace, from_checkpoint_id)?;
        let to = self.load_checkpoint(workspace, to_checkpoint_id)?;
        Self::ensure_comparable(&from, &to)?;
        self.restore_between_meta(&from, &to, force)
    }

    /// 把当前 live workspace 恢复到指定检查点：先为当前状态拍一个临时快照作为
    /// `fromCheckpoint`，恢复后删除临时 hidden ref，不污染检查点列表。
    pub fn restore_to_checkpoint(
        &self,
        workspace: &Path,
        checkpoint_id: &str,
        force: bool,
    ) -> Result<GitCheckpointRestoreResult, String> {
        let target = self.load_checkpoint(workspace, checkpoint_id)?;
        let temp_id = new_checkpoint_id();
        let current = self.create_snapshot(workspace, &temp_id)?;
        Self::ensure_comparable(&current, &target)?;
        let result = self.restore_between_meta(&current, &target, force);
        let _ = run_git_with_env(
            Path::new(&current.repo_root),
            &["update-ref", "-d", &current.ref_name],
            &[],
        );
        result
    }

    pub fn delete_checkpoint(&self, workspace: &Path, checkpoint_id: &str) -> Result<(), String> {
        let checkpoint = self.load_checkpoint(workspace, checkpoint_id)?;
        let output = git_output_with_env(
            Path::new(&checkpoint.repo_root),
            &["update-ref", "-d", &checkpoint.ref_name],
            &[],
        )?;
        if !output.status.success() && output.status.code() != Some(1) {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("删除检查点引用失败：{}", stderr.trim()));
        }
        let workspace_path = workspace.to_string_lossy();
        self.store.delete(&workspace_path, checkpoint_id)
    }
}

fn remove_file_if_exists(path: &Path) -> Result<(), String> {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        fs::remove_dir_all(path).map_err(|error| format!("删除检查点路径失败：{error}"))
    } else {
        fs::remove_file(path).map_err(|error| format!("删除检查点路径失败：{error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let suffix = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-checkpoint-{label}-{}-{}-{suffix}",
            std::process::id(),
            now_millis()
        ));
        fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    fn git(cwd: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn git_available() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
    }

    fn create_repo() -> (PathBuf, PathBuf, PathBuf, GitCheckpointService) {
        let root = temp_dir("repo");
        let repo_path = root.join("repo");
        let data_base = root.join("data");
        fs::create_dir_all(&repo_path).expect("mkdir repo");
        let workspace_path = repo_path.join("packages").join("app");
        fs::create_dir_all(&workspace_path).expect("mkdir workspace");
        fs::create_dir_all(repo_path.join("packages").join("other")).expect("mkdir other");
        fs::write(workspace_path.join("tracked.txt"), "line 1\nline 2\n").expect("write");
        fs::write(workspace_path.join("delete-me.txt"), "delete me\n").expect("write");
        fs::write(workspace_path.join("rename-me.txt"), "rename me\n").expect("write");
        fs::write(workspace_path.join("stage-me.txt"), "stage base\n").expect("write");
        fs::write(
            repo_path.join("packages").join("other").join("skip.txt"),
            "skip\n",
        )
        .expect("write");
        git(&repo_path, &["init"]);
        git(&repo_path, &["branch", "-M", "main"]);
        git(&repo_path, &["config", "user.name", "Nibi Tester"]);
        git(&repo_path, &["config", "user.email", "tester@example.com"]);
        git(&repo_path, &["config", "commit.gpgsign", "false"]);
        git(&repo_path, &["config", "core.autocrlf", "false"]);
        git(&repo_path, &["add", "."]);
        git(&repo_path, &["commit", "-m", "chore: initial"]);
        let service = GitCheckpointService::with_roots(
            data_base.join("checkpoints"),
            data_base.join(".nibi").join("git-checkpoint-index"),
        );
        (repo_path, data_base, workspace_path, service)
    }

    #[test]
    fn creates_workspace_scoped_checkpoints_diffs_and_restores_without_touching_staged_state() {
        if !git_available() {
            return;
        }
        let (repo_path, data_base, workspace_path, service) = create_repo();
        let base = service
            .create_checkpoint(&workspace_path)
            .expect("base checkpoint");
        fs::write(
            workspace_path.join("tracked.txt"),
            "line 1\nline 2 changed\n",
        )
        .expect("write");
        fs::remove_file(workspace_path.join("delete-me.txt")).expect("delete");
        git(
            &repo_path,
            &[
                "mv",
                "packages/app/rename-me.txt",
                "packages/app/renamed.txt",
            ],
        );
        fs::write(workspace_path.join("new-file.txt"), "new file\n").expect("write");
        fs::write(workspace_path.join("stage-me.txt"), "stage changed\n").expect("write");
        fs::write(
            repo_path.join("packages").join("other").join("skip.txt"),
            "skip changed\n",
        )
        .expect("write");
        git(&repo_path, &["add", "packages/app/stage-me.txt"]);
        let staged_before = git(&repo_path, &["diff", "--cached", "--name-only"]);

        let changed = service
            .create_checkpoint(&workspace_path)
            .expect("changed checkpoint");
        let diff = service
            .diff_checkpoints(&workspace_path, &base.checkpoint_id, &changed.checkpoint_id)
            .expect("diff");
        let mut kinds: Vec<String> = diff
            .files
            .iter()
            .map(|file| format!("{}:{}", file.kind, file.workspace_relative_path))
            .collect();
        kinds.sort();
        assert_eq!(
            kinds,
            vec![
                "added:new-file.txt",
                "deleted:delete-me.txt",
                "modified:stage-me.txt",
                "modified:tracked.txt",
                "renamed:renamed.txt",
            ]
        );
        assert!(
            !diff
                .files
                .iter()
                .any(|file| file.repo_relative_path.contains("packages/other"))
        );

        let restored = service
            .restore_between_checkpoints(
                &workspace_path,
                &changed.checkpoint_id,
                &base.checkpoint_id,
                false,
            )
            .expect("restore");
        assert!(restored.success);
        assert_eq!(
            fs::read_to_string(workspace_path.join("tracked.txt")).expect("read"),
            "line 1\nline 2\n"
        );
        assert_eq!(
            fs::read_to_string(workspace_path.join("delete-me.txt")).expect("read"),
            "delete me\n"
        );
        assert!(!workspace_path.join("new-file.txt").exists());
        assert!(!workspace_path.join("renamed.txt").exists());
        assert_eq!(
            fs::read_to_string(workspace_path.join("rename-me.txt")).expect("read"),
            "rename me\n"
        );
        assert_eq!(
            fs::read_to_string(repo_path.join("packages").join("other").join("skip.txt"))
                .expect("read"),
            "skip changed\n"
        );
        assert_eq!(
            git(&repo_path, &["diff", "--cached", "--name-only"]),
            staged_before
        );
        let index_root = data_base.join(".nibi").join("git-checkpoint-index");
        assert_eq!(
            fs::read_dir(index_root).expect("read index root").count(),
            0
        );
    }

    #[test]
    fn reports_conflicts_and_supports_force_restore_and_restore_to_checkpoint() {
        if !git_available() {
            return;
        }
        let (_repo_path, _data_base, workspace_path, service) = create_repo();
        let base = service
            .create_checkpoint(&workspace_path)
            .expect("base checkpoint");
        fs::write(
            workspace_path.join("tracked.txt"),
            "line 1\nline 2 changed\n",
        )
        .expect("write");
        let changed = service
            .create_checkpoint(&workspace_path)
            .expect("changed checkpoint");
        fs::write(
            workspace_path.join("tracked.txt"),
            "line 1\nline 2 changed again\n",
        )
        .expect("write");
        let conflicted = service
            .restore_between_checkpoints(
                &workspace_path,
                &changed.checkpoint_id,
                &base.checkpoint_id,
                false,
            )
            .expect("restore");
        assert!(!conflicted.success);
        assert_eq!(conflicted.conflicts.len(), 1);
        assert_eq!(
            conflicted.conflicts[0].workspace_relative_path,
            "tracked.txt"
        );
        assert_eq!(
            conflicted.conflicts[0].reason,
            GitCheckpointConflictReason::ContentMismatch
        );

        let forced = service
            .restore_to_checkpoint(&workspace_path, &base.checkpoint_id, true)
            .expect("force restore");
        assert!(forced.success);
        assert_eq!(
            fs::read_to_string(workspace_path.join("tracked.txt")).expect("read"),
            "line 1\nline 2\n"
        );
        let listed = service.list_checkpoints(&workspace_path).expect("list");
        assert_eq!(listed.len(), 2);

        service
            .delete_checkpoint(&workspace_path, &changed.checkpoint_id)
            .expect("delete");
        assert!(
            service
                .diff_checkpoints(&workspace_path, &base.checkpoint_id, &changed.checkpoint_id)
                .is_err()
        );
        assert_eq!(
            service
                .list_checkpoints(&workspace_path)
                .expect("list")
                .len(),
            1
        );
    }
}
