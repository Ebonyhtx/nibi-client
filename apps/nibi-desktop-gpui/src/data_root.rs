//! 数据根迁移（W1-12）：按清单先复制到 `<目标>/.nibi/.migrating-<stamp>/` 暂存区，
//! 校验暂存区凭据可解密，再发布 `.nibi/machine`、`.nibi/v2` 与 `.nibi/workspace`。
//!
//! 不变量：
//! - `machine`（per-install 凭据密钥）永不放进 `v2`；目标已有不同安装密钥时拒绝；
//! - 目标已有非空数据时只允许同一安装密钥的非覆盖合并（已有文件不覆盖，源新增文件补入）；
//! - `v2` 排除 bootstrap `setting.json`/瞬时文件与符号链接；`workspace` 只跳过符号链接与依赖缓存；
//! - 复制/校验失败不改目标正式目录；成功后发布失败会撤销本次新建的正式目录/文件；
//! - 权限/凭据写在发布之后，写失败会回滚本次发布，`setting.json` 保持旧指针。

use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(test)]
use std::collections::HashSet;

use serde_json::Value;

use crate::credentials::{CredentialVerification, verify_credentials_file};

pub const DATA_ROOT_STAGING_PREFIX: &str = ".migrating-";
pub const DATA_ROOT_APP_DATA_DIR_NAME: &str = "v2";
pub const DATA_ROOT_WORKSPACE_DIR_NAME: &str = "workspace";
pub const DATA_ROOT_MACHINE_DIR_NAME: &str = "machine";
pub const DATA_ROOT_STAGED_WORKSPACE_SKIPPED_DIRS: &[&str] = &[
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".cache",
    ".next",
    ".nuxt",
    "target",
];
const MAX_COPY_DEPTH: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataRootErrorCode {
    InvalidTarget,
    KeyConflict,
    TargetNotEmpty,
    CredentialVerificationFailed,
    ForbiddenInstallDir,
    Io,
}

impl DataRootErrorCode {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidTarget => "DATA_ROOT_RELOCATION_INVALID_TARGET",
            Self::KeyConflict => "DATA_ROOT_RELOCATION_KEY_CONFLICT",
            Self::TargetNotEmpty => "DATA_ROOT_RELOCATION_TARGET_NOT_EMPTY",
            Self::CredentialVerificationFailed => "DATA_ROOT_RELOCATION_CREDENTIAL_VERIFY_FAILED",
            Self::ForbiddenInstallDir => "DATA_BASE_DIR_FORBIDDEN_WINDOWS_INSTALL_DIR",
            Self::Io => "DATA_ROOT_RELOCATION_IO",
        }
    }

    pub fn message_key(self) -> &'static str {
        match self {
            Self::InvalidTarget => "settings.data_base_dir.error.invalid_target",
            Self::KeyConflict => "settings.data_base_dir.error.key_conflict",
            Self::TargetNotEmpty => "settings.data_base_dir.error.target_not_empty",
            Self::CredentialVerificationFailed => {
                "settings.data_base_dir.error.credential_verification_failed"
            }
            Self::ForbiddenInstallDir => "settings.data_base_dir.error.forbidden_install_dir",
            Self::Io => "settings.data_base_dir.copy_failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRootError {
    pub code: DataRootErrorCode,
    pub message: String,
}

impl DataRootError {
    fn new(code: DataRootErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for DataRootError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code.code(), self.message)
    }
}

impl std::error::Error for DataRootError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetInstallKeyState {
    Absent,
    Same,
    TargetOnly,
}

impl TargetInstallKeyState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Same => "same",
            Self::TargetOnly => "target-only",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRootMigrationPlan {
    pub from_base_dir: PathBuf,
    pub to_base_dir: PathBuf,
    pub same_root: bool,
    pub target_occupied: bool,
    pub target_key_state: TargetInstallKeyState,
    pub entries: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelocateDataRootResult {
    pub from_base_dir: PathBuf,
    pub to_base_dir: PathBuf,
    pub staging_dir: PathBuf,
    pub copied_data: bool,
    pub copied_workspace: bool,
    pub copied_machine: bool,
    pub target_key_state: TargetInstallKeyState,
    pub verification: CredentialVerification,
}

#[derive(Debug, Clone, Default)]
pub struct RelocateOptions {
    pub staging_stamp: Option<String>,
    pub credential_secret: Option<String>,
    pub home: Option<PathBuf>,
    pub username: Option<String>,
}

impl RelocateOptions {
    pub fn from_env() -> Self {
        let credential_secret = std::env::var("NIBI_CREDENTIAL_SECRET")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let home = crate::paths::ShellPaths::resolve().map(|paths| paths.home().to_path_buf());
        let username = if cfg!(windows) {
            std::env::var("USERNAME").ok()
        } else {
            std::env::var("USER").ok()
        };
        Self {
            staging_stamp: None,
            credential_secret,
            home,
            username,
        }
    }
}

pub fn nibi_root(base_dir: &Path) -> PathBuf {
    base_dir.join(".nibi")
}

pub fn manifest_entry_dir(base_dir: &Path, entry: &str) -> PathBuf {
    nibi_root(base_dir).join(entry)
}

#[cfg(test)]
pub fn app_data_dir(base_dir: &Path) -> PathBuf {
    manifest_entry_dir(base_dir, DATA_ROOT_APP_DATA_DIR_NAME)
}

pub fn machine_dir(base_dir: &Path) -> PathBuf {
    manifest_entry_dir(base_dir, DATA_ROOT_MACHINE_DIR_NAME)
}

fn install_key_path(base_dir: &Path) -> PathBuf {
    machine_dir(base_dir).join("credential-v2.key")
}

fn normalize_for_comparison(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    if cfg!(windows) {
        PathBuf::from(
            normalized
                .to_string_lossy()
                .replace('/', "\\")
                .to_lowercase(),
        )
    } else {
        normalized
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    normalize_for_comparison(left) == normalize_for_comparison(right)
}

fn is_same_or_inside(candidate: &Path, parent: &Path) -> bool {
    let candidate = normalize_for_comparison(candidate);
    let parent = normalize_for_comparison(parent);
    candidate == parent || candidate.starts_with(&parent)
}

/// 目标不能落在源 `.nibi/{v2,workspace,machine}` 内部，否则暂存目录会被递归复制。
fn assert_target_outside_source_data(from: &Path, to: &Path) -> Result<(), DataRootError> {
    for entry in [
        DATA_ROOT_APP_DATA_DIR_NAME,
        DATA_ROOT_WORKSPACE_DIR_NAME,
        DATA_ROOT_MACHINE_DIR_NAME,
    ] {
        let source_dir = manifest_entry_dir(from, entry);
        if is_same_or_inside(to, &source_dir) {
            return Err(DataRootError::new(
                DataRootErrorCode::InvalidTarget,
                format!("目标数据根不能位于源数据目录内部：{}", to.display()),
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathKind {
    Missing,
    File,
    Directory,
    Other,
}

fn path_kind(path: &Path) -> Result<PathKind, DataRootError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                Ok(PathKind::Other)
            } else if metadata.is_dir() {
                Ok(PathKind::Directory)
            } else if metadata.is_file() {
                Ok(PathKind::File)
            } else {
                Ok(PathKind::Other)
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(PathKind::Missing),
        Err(error) => Err(DataRootError::new(
            DataRootErrorCode::Io,
            format!("读取路径失败（{}）：{error}", path.display()),
        )),
    }
}

fn inspect_target_occupied(to: &Path) -> Result<bool, DataRootError> {
    let mut saw_occupied = false;
    for entry in [DATA_ROOT_APP_DATA_DIR_NAME, DATA_ROOT_WORKSPACE_DIR_NAME] {
        let path = manifest_entry_dir(to, entry);
        match path_kind(&path)? {
            PathKind::Missing => {}
            PathKind::Directory => {
                let mut entries = std::fs::read_dir(&path).map_err(|error| {
                    DataRootError::new(
                        DataRootErrorCode::Io,
                        format!("读取目标目录失败（{}）：{error}", path.display()),
                    )
                })?;
                if entries.next().is_some() {
                    saw_occupied = true;
                }
            }
            _ => {
                return Err(DataRootError::new(
                    DataRootErrorCode::TargetNotEmpty,
                    format!("目标数据条目不是目录：{}", path.display()),
                ));
            }
        }
    }
    Ok(saw_occupied)
}

fn inspect_target_key(from: &Path, to: &Path) -> Result<TargetInstallKeyState, DataRootError> {
    let target_key = install_key_path(to);
    match path_kind(&target_key)? {
        PathKind::Missing => return Ok(TargetInstallKeyState::Absent),
        PathKind::File => {}
        _ => {
            return Err(DataRootError::new(
                DataRootErrorCode::KeyConflict,
                format!("目标安装密钥不是普通文件：{}", target_key.display()),
            ));
        }
    }
    let source_key = install_key_path(from);
    match path_kind(&source_key)? {
        PathKind::Missing => Ok(TargetInstallKeyState::TargetOnly),
        PathKind::File => {
            let source = std::fs::read(&source_key).map_err(|error| {
                DataRootError::new(
                    DataRootErrorCode::Io,
                    format!("读取源安装密钥失败（{}）：{error}", source_key.display()),
                )
            })?;
            let target = std::fs::read(&target_key).map_err(|error| {
                DataRootError::new(
                    DataRootErrorCode::Io,
                    format!("读取目标安装密钥失败（{}）：{error}", target_key.display()),
                )
            })?;
            if source == target {
                Ok(TargetInstallKeyState::Same)
            } else {
                Err(DataRootError::new(
                    DataRootErrorCode::KeyConflict,
                    format!(
                        "目标已存在不同的凭据安装密钥，拒绝迁移：{}",
                        target_key.display()
                    ),
                ))
            }
        }
        _ => Err(DataRootError::new(
            DataRootErrorCode::KeyConflict,
            format!("源安装密钥不是普通文件：{}", source_key.display()),
        )),
    }
}

/// 迁移前计划/确认：只读检查目标状态、安装密钥冲突与非空合并许可。
pub fn plan_data_root_migration(
    from_base_dir: &Path,
    to_base_dir: &Path,
) -> Result<DataRootMigrationPlan, DataRootError> {
    let from = absolute_lexical(from_base_dir);
    let to = absolute_lexical(to_base_dir);
    let entries = vec![
        DATA_ROOT_MACHINE_DIR_NAME,
        DATA_ROOT_APP_DATA_DIR_NAME,
        DATA_ROOT_WORKSPACE_DIR_NAME,
    ];
    if same_path(&from, &to) {
        return Ok(DataRootMigrationPlan {
            from_base_dir: from,
            to_base_dir: to,
            same_root: true,
            target_occupied: false,
            target_key_state: TargetInstallKeyState::Same,
            entries,
        });
    }
    assert_target_outside_source_data(&from, &to)?;
    match path_kind(&to)? {
        PathKind::Missing | PathKind::Directory => {}
        _ => {
            return Err(DataRootError::new(
                DataRootErrorCode::InvalidTarget,
                format!("目标数据根不是目录：{}", to.display()),
            ));
        }
    }
    let target_occupied = inspect_target_occupied(&to)?;
    let target_key_state = inspect_target_key(&from, &to)?;
    if target_occupied && target_key_state != TargetInstallKeyState::Same {
        return Err(DataRootError::new(
            DataRootErrorCode::TargetNotEmpty,
            format!(
                "目标已有数据且无法证明为同一安装（安装密钥：{}），拒绝迁移：{}",
                target_key_state.as_str(),
                nibi_root(&to).display()
            ),
        ));
    }
    Ok(DataRootMigrationPlan {
        from_base_dir: from,
        to_base_dir: to,
        same_root: false,
        target_occupied,
        target_key_state,
        entries,
    })
}

fn absolute_lexical(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

/// Windows 安装目录黑名单：数据目录不能落在 NIBI / NIBI Preview 安装目录内。
pub fn windows_forbidden_install_dirs() -> Vec<PathBuf> {
    let read_env = |key: &str| {
        std::env::var(key)
            .ok()
            .map(|value| value.trim().trim_matches(['"', '\'']).to_owned())
            .filter(|value| !value.is_empty())
    };
    let mut dirs = Vec::new();
    if let Some(install) = read_env("NIBI_WINDOWS_APP_INSTALL_DIR") {
        dirs.push(PathBuf::from(install));
    }
    for base in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Some(root) = read_env(base) {
            for name in ["NIBI", "NIBI Preview"] {
                dirs.push(PathBuf::from(&root).join(name));
            }
        }
    }
    if let Some(local) = read_env("LOCALAPPDATA") {
        for name in ["NIBI", "NIBI Preview"] {
            dirs.push(PathBuf::from(&local).join("Programs").join(name));
        }
    }
    dirs
}

pub fn validate_data_base_dir_target(
    target_base_dir: &Path,
    forbidden_dirs: &[PathBuf],
) -> Result<(), DataRootError> {
    for forbidden in forbidden_dirs {
        if is_same_or_inside(target_base_dir, forbidden) {
            return Err(DataRootError::new(
                DataRootErrorCode::ForbiddenInstallDir,
                format!(
                    "不能选择 NIBI 安装目录作为数据存储路径：{}",
                    forbidden.display()
                ),
            ));
        }
    }
    Ok(())
}

/// 清理 `<base>/.nibi` 下的 `.migrating-*` 残留；当前进程正使用的外部暂存目录应跳过。
pub fn cleanup_stale_relocation_staging(base_dir: &Path) -> usize {
    let root = nibi_root(base_dir);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(DATA_ROOT_STAGING_PREFIX) {
            continue;
        }
        if entry.file_type().is_ok_and(|kind| kind.is_dir())
            && std::fs::remove_dir_all(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopyRule {
    AppData,
    Workspace,
    Machine,
}

fn should_skip_v2_entry(name: &str) -> bool {
    name == "setting.json" || name.starts_with("setting.json.")
}

fn copy_tree(
    source: &Path,
    destination: &Path,
    rule: CopyRule,
    depth: usize,
) -> Result<(), DataRootError> {
    if depth > MAX_COPY_DEPTH {
        return Err(DataRootError::new(
            DataRootErrorCode::Io,
            format!("目录层级过深，停止迁移：{}", source.display()),
        ));
    }
    let metadata = std::fs::symlink_metadata(source).map_err(|error| {
        DataRootError::new(
            DataRootErrorCode::Io,
            format!("读取源文件失败（{}）：{error}", source.display()),
        )
    })?;
    if metadata.file_type().is_symlink() {
        return Ok(());
    }
    let file_name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    match rule {
        CopyRule::AppData | CopyRule::Machine => {
            if should_skip_v2_entry(&file_name) {
                return Ok(());
            }
        }
        CopyRule::Workspace => {
            if metadata.is_dir()
                && DATA_ROOT_STAGED_WORKSPACE_SKIPPED_DIRS.contains(&file_name.as_str())
            {
                return Ok(());
            }
        }
    }
    if metadata.is_dir() {
        std::fs::create_dir_all(destination).map_err(|error| {
            DataRootError::new(
                DataRootErrorCode::Io,
                format!("创建目标目录失败（{}）：{error}", destination.display()),
            )
        })?;
        let entries = std::fs::read_dir(source).map_err(|error| {
            DataRootError::new(
                DataRootErrorCode::Io,
                format!("读取源目录失败（{}）：{error}", source.display()),
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                DataRootError::new(
                    DataRootErrorCode::Io,
                    format!("读取源目录项失败（{}）：{error}", source.display()),
                )
            })?;
            copy_tree(
                &entry.path(),
                &destination.join(entry.file_name()),
                rule,
                depth + 1,
            )?;
        }
        return Ok(());
    }
    if !metadata.is_file() {
        return Ok(());
    }
    std::fs::copy(source, destination).map_err(|error| {
        DataRootError::new(
            DataRootErrorCode::Io,
            format!("复制文件失败（{}）：{error}", source.display()),
        )
    })?;
    Ok(())
}

fn copy_manifest_entry(
    from: &Path,
    staging: &Path,
    entry: &str,
    rule: CopyRule,
) -> Result<bool, DataRootError> {
    let source = manifest_entry_dir(from, entry);
    match path_kind(&source)? {
        PathKind::Missing => Ok(false),
        PathKind::Directory => {
            copy_tree(&source, &staging.join(entry), rule, 0)?;
            Ok(true)
        }
        PathKind::Other if entry == DATA_ROOT_WORKSPACE_DIR_NAME => Ok(false),
        _ => Err(DataRootError::new(
            DataRootErrorCode::Io,
            format!("数据根迁移源条目不是目录：{}", source.display()),
        )),
    }
}

/// 非覆盖合并：目标已有文件保留；本次新建的文件/目录记入 `created` 以便失败回滚。
fn merge_without_overwrite(
    source: &Path,
    destination: &Path,
    created: &mut Vec<PathBuf>,
) -> Result<(), DataRootError> {
    let metadata = std::fs::symlink_metadata(source).map_err(|error| {
        DataRootError::new(
            DataRootErrorCode::Io,
            format!("读取暂存文件失败（{}）：{error}", source.display()),
        )
    })?;
    if metadata.file_type().is_symlink() {
        return Ok(());
    }
    if metadata.is_dir() {
        match path_kind(destination)? {
            PathKind::Missing => {
                std::fs::create_dir_all(destination).map_err(|error| {
                    DataRootError::new(
                        DataRootErrorCode::Io,
                        format!("创建目标目录失败（{}）：{error}", destination.display()),
                    )
                })?;
                created.push(destination.to_path_buf());
            }
            PathKind::Directory => {}
            _ => {
                return Err(DataRootError::new(
                    DataRootErrorCode::TargetNotEmpty,
                    format!("目标密钥目录结构冲突：{}", destination.display()),
                ));
            }
        }
        for entry in std::fs::read_dir(source).map_err(|error| {
            DataRootError::new(
                DataRootErrorCode::Io,
                format!("读取暂存目录失败（{}）：{error}", source.display()),
            )
        })? {
            let entry = entry.map_err(|error| {
                DataRootError::new(
                    DataRootErrorCode::Io,
                    format!("读取暂存目录项失败（{}）：{error}", source.display()),
                )
            })?;
            merge_without_overwrite(&entry.path(), &destination.join(entry.file_name()), created)?;
        }
        return Ok(());
    }
    if !metadata.is_file() {
        return Ok(());
    }
    match path_kind(destination)? {
        PathKind::File => return Ok(()),
        PathKind::Missing => {}
        _ => {
            return Err(DataRootError::new(
                DataRootErrorCode::TargetNotEmpty,
                format!("目标结构冲突：{}", destination.display()),
            ));
        }
    }
    std::fs::copy(source, destination).map_err(|error| {
        DataRootError::new(
            DataRootErrorCode::Io,
            format!("复制暂存文件失败（{}）：{error}", source.display()),
        )
    })?;
    created.push(destination.to_path_buf());
    Ok(())
}

#[derive(Debug, Default)]
struct PublishUndo {
    created_dirs: Vec<PathBuf>,
    created_files: Vec<PathBuf>,
    removed_empty_dirs: Vec<PathBuf>,
}

impl PublishUndo {
    fn rollback(&mut self) {
        for path in self.created_files.iter().rev() {
            let _ = std::fs::remove_file(path);
        }
        for path in self.created_dirs.iter().rev() {
            let _ = std::fs::remove_dir_all(path);
        }
        for path in self.removed_empty_dirs.iter().rev() {
            let _ = std::fs::create_dir_all(path);
        }
    }
}

fn publish_directory(
    staged: &Path,
    target: &Path,
    undo: &mut PublishUndo,
) -> Result<(), DataRootError> {
    match path_kind(target)? {
        PathKind::Missing => {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|error| {
                    DataRootError::new(
                        DataRootErrorCode::Io,
                        format!("创建目标父目录失败（{}）：{error}", parent.display()),
                    )
                })?;
            }
            std::fs::rename(staged, target).map_err(|error| {
                DataRootError::new(
                    DataRootErrorCode::Io,
                    format!("发布暂存数据失败（{}）：{error}", target.display()),
                )
            })?;
            undo.created_dirs.push(target.to_path_buf());
        }
        PathKind::Directory => {
            let mut entries = std::fs::read_dir(target).map_err(|error| {
                DataRootError::new(
                    DataRootErrorCode::Io,
                    format!("读取目标目录失败（{}）：{error}", target.display()),
                )
            })?;
            if entries.next().is_none() {
                std::fs::remove_dir(target).map_err(|error| {
                    DataRootError::new(
                        DataRootErrorCode::Io,
                        format!("移除空目标目录失败（{}）：{error}", target.display()),
                    )
                })?;
                undo.removed_empty_dirs.push(target.to_path_buf());
                std::fs::rename(staged, target).map_err(|error| {
                    DataRootError::new(
                        DataRootErrorCode::Io,
                        format!("发布暂存数据失败（{}）：{error}", target.display()),
                    )
                })?;
                undo.created_dirs.push(target.to_path_buf());
                return Ok(());
            }
            let mut created = Vec::new();
            let result = merge_without_overwrite(staged, target, &mut created);
            for path in &created {
                if path.is_dir() {
                    undo.created_dirs.push(path.clone());
                } else {
                    undo.created_files.push(path.clone());
                }
            }
            result?;
        }
        _ => {
            return Err(DataRootError::new(
                DataRootErrorCode::TargetNotEmpty,
                format!("目标数据条目不是目录：{}", target.display()),
            ));
        }
    }
    Ok(())
}

fn create_staging_stamp() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

fn relocate_inner(
    from: &Path,
    to: &Path,
    options: &RelocateOptions,
    plan: DataRootMigrationPlan,
) -> Result<(RelocateDataRootResult, PublishUndo), DataRootError> {
    if plan.same_root {
        return Ok((
            RelocateDataRootResult {
                from_base_dir: plan.from_base_dir,
                to_base_dir: plan.to_base_dir,
                staging_dir: PathBuf::new(),
                copied_data: false,
                copied_workspace: false,
                copied_machine: false,
                target_key_state: TargetInstallKeyState::Same,
                verification: CredentialVerification {
                    credentials_present: false,
                    v1_value_count: 0,
                    v2_value_count: 0,
                    verified_v1_key: None,
                    verified_v2_key: None,
                    key_source: "none",
                    skip_reason: Some("credentials-missing"),
                },
            },
            PublishUndo::default(),
        ));
    }

    let _ = cleanup_stale_relocation_staging(to);
    let staging_dir = nibi_root(to).join(format!(
        "{DATA_ROOT_STAGING_PREFIX}{}",
        options
            .staging_stamp
            .clone()
            .unwrap_or_else(create_staging_stamp)
    ));
    if let Err(error) = std::fs::create_dir_all(staging_dir.parent().unwrap_or(to))
        .and_then(|_| std::fs::create_dir(&staging_dir))
    {
        return Err(DataRootError::new(
            DataRootErrorCode::Io,
            format!("创建迁移暂存目录失败（{}）：{error}", staging_dir.display()),
        ));
    }

    let result = (|| -> Result<(RelocateDataRootResult, PublishUndo), DataRootError> {
        let copied_machine = copy_manifest_entry(
            from,
            &staging_dir,
            DATA_ROOT_MACHINE_DIR_NAME,
            CopyRule::Machine,
        )?;
        let copied_v2 = copy_manifest_entry(
            from,
            &staging_dir,
            DATA_ROOT_APP_DATA_DIR_NAME,
            CopyRule::AppData,
        )?;
        let copied_workspace = copy_manifest_entry(
            from,
            &staging_dir,
            DATA_ROOT_WORKSPACE_DIR_NAME,
            CopyRule::Workspace,
        )?;

        let staged_credentials = staging_dir
            .join(DATA_ROOT_APP_DATA_DIR_NAME)
            .join("credentials.json");
        let home = options.home.as_deref().unwrap_or_else(|| Path::new(""));
        let verification = verify_credentials_file(
            &staged_credentials,
            options.credential_secret.as_deref(),
            home,
            options.username.as_deref(),
        )
        .map_err(|message| {
            DataRootError::new(DataRootErrorCode::CredentialVerificationFailed, message)
        })?;

        let mut undo = PublishUndo::default();
        let publish_result = (|| -> Result<(), DataRootError> {
            for entry in [
                DATA_ROOT_MACHINE_DIR_NAME,
                DATA_ROOT_APP_DATA_DIR_NAME,
                DATA_ROOT_WORKSPACE_DIR_NAME,
            ] {
                let staged_entry = staging_dir.join(entry);
                if path_kind(&staged_entry)? != PathKind::Directory {
                    continue;
                }
                publish_directory(&staged_entry, &manifest_entry_dir(to, entry), &mut undo)?;
            }
            Ok(())
        })();
        if let Err(error) = publish_result {
            undo.rollback();
            return Err(error);
        }

        Ok((
            RelocateDataRootResult {
                from_base_dir: plan.from_base_dir,
                to_base_dir: plan.to_base_dir,
                staging_dir: staging_dir.clone(),
                copied_data: copied_v2,
                copied_workspace,
                copied_machine,
                target_key_state: plan.target_key_state,
                verification,
            },
            undo,
        ))
    })();

    // 发布成功后暂存区只剩空壳；失败时清理半成品，正式目录由撤销器恢复。
    let _ = std::fs::remove_dir_all(&staging_dir);
    result
}

/// 完整切根：计划确认 → 复制/校验/发布 → 原子改写 bootstrap `setting.json` 的 `dataBaseDir`。
/// 任何一步失败都不改 `setting.json`；发布后写设置失败会回滚本次新建的正式目录/文件。
pub fn migrate_data_base_dir(
    settings_file: &Path,
    from_base_dir: &Path,
    to_base_dir: &Path,
    options: &RelocateOptions,
) -> Result<RelocateDataRootResult, DataRootError> {
    validate_data_base_dir_target(to_base_dir, &windows_forbidden_install_dirs())?;
    let from = absolute_lexical(from_base_dir);
    let to = absolute_lexical(to_base_dir);
    let plan = plan_data_root_migration(&from, &to)?;
    let (result, mut undo) = relocate_inner(&from, &to, options, plan)?;
    let pointer = Value::String(to.to_string_lossy().into_owned());
    if let Err(error) = update_bootstrap_data_base_dir(settings_file, pointer) {
        undo.rollback();
        return Err(DataRootError::new(DataRootErrorCode::Io, error));
    }
    Ok(result)
}

fn update_bootstrap_data_base_dir(settings_file: &Path, value: Value) -> Result<(), String> {
    let parent = settings_file
        .parent()
        .ok_or_else(|| "setting.json 缺少父目录".to_owned())?;
    std::fs::create_dir_all(parent).map_err(|error| format!("创建设置目录失败：{error}"))?;
    let mut root = match std::fs::read_to_string(settings_file) {
        Ok(text) => serde_json::from_str::<Value>(&text)
            .ok()
            .filter(Value::is_object)
            .unwrap_or_else(|| Value::Object(serde_json::Map::new())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Value::Object(serde_json::Map::new())
        }
        Err(error) => return Err(format!("读取设置失败：{error}")),
    };
    root["dataBaseDir"] = value;
    let serialized =
        serde_json::to_vec_pretty(&root).map_err(|error| format!("序列化设置失败：{error}"))?;
    let temp = settings_file.with_extension(format!("json.tmp-{}", create_staging_stamp()));
    if let Err(error) = std::fs::write(&temp, serialized) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("写入设置失败：{error}"));
    }
    if let Err(error) = std::fs::rename(&temp, settings_file) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("替换设置失败：{error}"));
    }
    Ok(())
}

/// 迁移过程中用于去重的路径集合（测试与诊断辅助）。
#[cfg(test)]
pub fn collect_manifest_entries() -> Vec<&'static str> {
    let mut seen = HashSet::new();
    vec![
        DATA_ROOT_MACHINE_DIR_NAME,
        DATA_ROOT_APP_DATA_DIR_NAME,
        DATA_ROOT_WORKSPACE_DIR_NAME,
    ]
    .into_iter()
    .filter(|entry| seen.insert(*entry))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const V2_GOLDEN: &str = "enc:v2:AQIDBAUGBwgJCgsM.BvlaWOS5hq9NzTOeoYdfQQ.3UWB-1kTV5gd2NXAeEc";
    const V2_KEY: [u8; 32] = [
        1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
        26, 27, 28, 29, 30, 31, 32,
    ];

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-dataroot-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn base64url(bytes: &[u8]) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    }

    fn seed_installation(root: &Path) {
        let v2 = app_data_dir(root);
        let machine = machine_dir(root);
        fs::create_dir_all(&v2).expect("mkdir v2");
        fs::create_dir_all(&machine).expect("mkdir machine");
        fs::write(
            machine.join("credential-v2.key"),
            format!("{}\n", base64url(&V2_KEY)),
        )
        .expect("write key");
        fs::write(
            v2.join("credentials.json"),
            format!(r#"{{"oauth:nibi:access_token":"{V2_GOLDEN}"}}"#),
        )
        .expect("write creds");
        fs::write(v2.join("app-canary.txt"), "app-data").expect("write canary");
        fs::write(v2.join("setting.json"), r#"{"dataBaseDir":"stale"}"#).expect("write stale");
    }

    fn options() -> RelocateOptions {
        RelocateOptions {
            staging_stamp: Some("test".to_owned()),
            credential_secret: None,
            home: Some(PathBuf::from("/home/test")),
            username: Some("tester".to_owned()),
        }
    }

    fn staging_dirs(base: &Path) -> Vec<String> {
        let Ok(entries) = fs::read_dir(nibi_root(base)) else {
            return Vec::new();
        };
        entries
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(DATA_ROOT_STAGING_PREFIX))
            .collect()
    }

    #[test]
    fn migrates_data_verifies_credentials_and_excludes_bootstrap() {
        let root = temp_dir("success");
        let source = root.join("source");
        let target = root.join("target");
        seed_installation(&source);
        fs::write(
            machine_dir(&source).join("machine-extra.txt"),
            "machine-extra",
        )
        .expect("extra");
        let workspace = manifest_entry_dir(&source, DATA_ROOT_WORKSPACE_DIR_NAME).join("default");
        fs::create_dir_all(workspace.join("node_modules").join("pkg")).expect("mkdir cache");
        fs::write(
            workspace.join("node_modules").join("pkg").join("cache.bin"),
            "cache",
        )
        .expect("cache");
        fs::create_dir_all(workspace.join("notes")).expect("mkdir notes");
        fs::write(workspace.join("notes").join("index.txt"), "index").expect("notes");
        fs::write(workspace.join("setting.json"), r#"{"user":"data"}"#).expect("workspace setting");
        let settings_dir = root.join("settings");
        let settings_file = settings_dir.join("setting.json");
        fs::create_dir_all(&settings_dir).expect("settings dir");
        fs::write(&settings_file, r#"{"dataBaseDir":null,"keep":1}"#).expect("settings");

        let result =
            migrate_data_base_dir(&settings_file, &source, &target, &options()).expect("migrate");
        assert!(result.copied_data);
        assert!(result.copied_workspace);
        assert!(result.copied_machine);
        assert_eq!(result.target_key_state, TargetInstallKeyState::Absent);
        assert_eq!(result.verification.v2_value_count, 1);
        assert_eq!(
            result.verification.verified_v2_key.as_deref(),
            Some("oauth:nibi:access_token")
        );
        assert_eq!(result.verification.skip_reason, None);
        assert_eq!(staging_dirs(&target), Vec::<String>::new());

        assert_eq!(
            fs::read_to_string(app_data_dir(&target).join("app-canary.txt")).expect("canary"),
            "app-data"
        );
        assert!(!app_data_dir(&target).join("setting.json").exists());
        assert!(machine_dir(&target).join("credential-v2.key").exists());
        assert!(!app_data_dir(&target).join("credential-v2.key").exists());
        assert_eq!(
            fs::read_to_string(machine_dir(&target).join("machine-extra.txt")).expect("extra"),
            "machine-extra"
        );
        let target_workspace =
            manifest_entry_dir(&target, DATA_ROOT_WORKSPACE_DIR_NAME).join("default");
        assert_eq!(
            fs::read_to_string(target_workspace.join("notes").join("index.txt")).expect("notes"),
            "index"
        );
        assert_eq!(
            fs::read_to_string(target_workspace.join("setting.json")).expect("workspace setting"),
            r#"{"user":"data"}"#
        );
        assert!(!target_workspace.join("node_modules").exists());
        // 源数据保留（复制不是移动）。
        assert!(app_data_dir(&source).join("app-canary.txt").exists());
        let settings: Value =
            serde_json::from_str(&fs::read_to_string(&settings_file).expect("read settings"))
                .expect("json");
        assert_eq!(
            settings["dataBaseDir"],
            json_str(target.to_string_lossy().as_ref())
        );
        assert_eq!(settings["keep"], 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_conflicts_invalid_targets_and_nonempty_targets() {
        let root = temp_dir("conflicts");
        let source = root.join("source");
        seed_installation(&source);

        let other_key_target = root.join("other-key");
        let target_machine = machine_dir(&other_key_target);
        fs::create_dir_all(&target_machine).expect("mkdir machine");
        fs::write(
            target_machine.join("credential-v2.key"),
            format!("{}\n", base64url(&[9u8; 32])),
        )
        .expect("key");
        let error = plan_data_root_migration(&source, &other_key_target).expect_err("conflict");
        assert_eq!(error.code, DataRootErrorCode::KeyConflict);
        assert!(!app_data_dir(&other_key_target).exists());

        let occupied_target = root.join("occupied");
        let occupied_v2 = app_data_dir(&occupied_target);
        fs::create_dir_all(&occupied_v2).expect("occupied");
        fs::write(occupied_v2.join("existing.txt"), "keep").expect("existing");
        let error = plan_data_root_migration(&source, &occupied_target).expect_err("occupied");
        assert_eq!(error.code, DataRootErrorCode::TargetNotEmpty);
        assert_eq!(
            fs::read_to_string(occupied_v2.join("existing.txt")).expect("keep"),
            "keep"
        );

        let inside_source = app_data_dir(&source).join("nested-target");
        let error = plan_data_root_migration(&source, &inside_source).expect_err("inside");
        assert_eq!(error.code, DataRootErrorCode::InvalidTarget);

        let same = plan_data_root_migration(&source, &source).expect("same");
        assert!(same.same_root);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn same_key_allows_non_overwriting_merge_for_restore() {
        let root = temp_dir("same-key");
        let old_root = root.join("old");
        let new_root = root.join("new");
        seed_installation(&old_root);
        migrate_data_base_dir(
            &root.join("settings.json"),
            &old_root,
            &new_root,
            &options(),
        )
        .expect("first migrate");
        fs::write(
            app_data_dir(&new_root).join("app-canary.txt"),
            "new-version",
        )
        .expect("edit");
        fs::write(app_data_dir(&new_root).join("new-only.txt"), "new-only").expect("new");
        // 恢复回旧根：旧根已有同名文件不覆盖，新根新增文件补入。
        let result = migrate_data_base_dir(
            &root.join("settings.json"),
            &new_root,
            &old_root,
            &options(),
        )
        .expect("restore");
        assert_eq!(result.target_key_state, TargetInstallKeyState::Same);
        assert_eq!(
            fs::read_to_string(app_data_dir(&old_root).join("app-canary.txt")).expect("old"),
            "app-data"
        );
        assert_eq!(
            fs::read_to_string(app_data_dir(&old_root).join("new-only.txt")).expect("new"),
            "new-only"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn failed_credential_verification_and_settings_write_roll_back_target() {
        let root = temp_dir("rollback");
        let source = root.join("source");
        seed_installation(&source);
        // 密钥缺失或损坏导致暂存区 v2 无法解密：目标正式目录与设置都不产生。
        fs::remove_file(machine_dir(&source).join("credential-v2.key")).expect("remove key");
        let target = root.join("target");
        let settings_file = root.join("settings").join("setting.json");
        let error =
            migrate_data_base_dir(&settings_file, &source, &target, &options()).expect_err("fail");
        assert_eq!(error.code, DataRootErrorCode::CredentialVerificationFailed);
        assert!(!app_data_dir(&target).exists());
        assert!(!manifest_entry_dir(&target, DATA_ROOT_WORKSPACE_DIR_NAME).exists());
        assert!(!machine_dir(&target).exists());
        assert_eq!(staging_dirs(&target), Vec::<String>::new());
        assert!(!settings_file.exists());

        // 恢复有效密钥；把设置路径的父目录做成普通文件，发布后写设置失败必须回滚目标。
        let source2 = root.join("source2");
        seed_installation(&source2);
        let target2 = root.join("target2");
        let blocker = root.join("blocker");
        fs::write(&blocker, "not a dir").expect("blocker");
        let settings_file2 = blocker.join("setting.json");
        let error =
            migrate_data_base_dir(&settings_file2, &source2, &target2, &options()).expect_err("io");
        assert_eq!(error.code, DataRootErrorCode::Io);
        assert!(!app_data_dir(&target2).exists());
        assert!(!machine_dir(&target2).exists());
        assert_eq!(staging_dirs(&target2), Vec::<String>::new());
        assert!(app_data_dir(&source2).join("app-canary.txt").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn validates_windows_install_dirs_and_collects_manifest() {
        let target = Path::new("C:/Program Files/NIBI/Data");
        let error =
            validate_data_base_dir_target(target, &[PathBuf::from("C:/Program Files/NIBI")])
                .expect_err("forbidden");
        assert_eq!(error.code, DataRootErrorCode::ForbiddenInstallDir);
        assert_eq!(
            validate_data_base_dir_target(
                Path::new("C:/Users/test/nibi-data"),
                &[PathBuf::from("C:/Program Files/NIBI")]
            ),
            Ok(())
        );
        let entries = collect_manifest_entries();
        assert_eq!(entries.len(), 3);
        for entry in &entries {
            assert!(
                entry == &DATA_ROOT_MACHINE_DIR_NAME
                    || entry == &DATA_ROOT_APP_DATA_DIR_NAME
                    || entry == &DATA_ROOT_WORKSPACE_DIR_NAME
            );
        }
        assert_eq!(
            DataRootErrorCode::CredentialVerificationFailed.message_key(),
            "settings.data_base_dir.error.credential_verification_failed"
        );
    }

    fn json_str(value: &str) -> Value {
        Value::String(value.to_owned())
    }
}
