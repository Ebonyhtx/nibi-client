//! 项目云同步（W2-07 / H23）：对齐旧桌面 `packages/services/src/project-sync/projectSyncClient.ts`。
//!
//! 工作副本清单（`.nibi-project.json`）、工作区扫描（排除缓存/临时/提交目录、不跟符号链接、单文件 50 MiB）、
//! 对象去重上传与快进提交（带 `baseVersion`，409 返回冲突且**不写清单、不改本地文件**）、拉取前把将被覆盖/
//! 删除的本地文件备份到 `.nibi-project-backups/<时间>/`、冲突草稿逐文件选边（ours=本地 / theirs=云端）。
//!
//! 传输由 `ProjectSyncTransport` 抽象：生产实现复用 Host 统一 `HttpTransport`（curl + 代理/CA）与登录凭据
//! `oauth:nibi:access_token`（令牌只留在宿主，不进日志）；测试使用内存假实现。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::http::{HttpRequest, HttpTransport};
use crate::share::{DEFAULT_API_ORIGIN, sha256_hex};

pub const PROJECT_MANIFEST_FILE: &str = ".nibi-project.json";
pub const PROJECT_BACKUP_DIR: &str = ".nibi-project-backups";
pub const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;

type WorkspaceScan = (BTreeMap<String, String>, BTreeMap<String, Vec<u8>>);
const EXCLUDED_DIRS: &[&str] = &[
    ".git",
    ".nibi",
    ".nibi-share",
    ".nibi-project-backups",
    "node_modules",
    "__pycache__",
    ".venv",
    "venv",
    "env",
    "提交",
    ".idea",
    ".vscode",
];
const EXCLUDED_NAMES: &[&str] = &[
    PROJECT_MANIFEST_FILE,
    ".DS_Store",
    "Thumbs.db",
    "desktop.ini",
];
const EXCLUDED_PREFIXES: &[&str] = &[".tmp-", "~$"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectManifest {
    pub project_id: String,
    pub server_url: String,
    pub base_version: u64,
    pub base_files: BTreeMap<String, String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeConflictDetail {
    pub path: String,
    pub reason: String,
    pub base_sha: Option<String>,
    pub head_sha: Option<String>,
    pub local_sha: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub role: String,
    pub head_version: u64,
    pub members: Option<u64>,
    pub head_kind: Option<String>,
    pub head_conflicts: Vec<MergeConflictDetail>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionFileSet {
    pub revision: u64,
    pub files: BTreeMap<String, String>,
    pub deleted: Vec<String>,
    pub message: Option<String>,
    pub parents: Vec<u64>,
    pub kind: Option<String>,
    pub conflicts: Vec<MergeConflictDetail>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadOutcome {
    Committed {
        revision: u64,
        uploaded_objects: u64,
        reused_objects: u64,
    },
    Merged {
        revision: u64,
        base_version: u64,
        parents: Vec<u64>,
        merged_paths: Vec<String>,
        taken_remote_paths: Vec<String>,
        taken_local_paths: Vec<String>,
        pulled: bool,
        pull_error: Option<String>,
    },
    UpToDate {
        head_version: u64,
        pulled: bool,
        pull_error: Option<String>,
    },
    Conflict {
        head_version: u64,
        draft_revision: Option<u64>,
        conflicting_paths: Vec<String>,
        conflicts: Vec<MergeConflictDetail>,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullResult {
    pub revision: u64,
    pub written: usize,
    pub removed: usize,
    pub backup_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolveConflictResult {
    pub kind: String,
    pub revision: u64,
    pub resolved: usize,
    pub conflicts_remaining: Vec<MergeConflictDetail>,
    pub pulled: bool,
    pub pull_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectStatus {
    pub project: ProjectSummary,
    pub head_version: u64,
    pub head_kind: Option<String>,
    pub head_conflicts: Vec<MergeConflictDetail>,
    pub members: Vec<Value>,
}

pub trait ProjectSyncTransport: Send + Sync {
    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), String>;
    fn upload_object(&self, path: &str, bytes: &[u8], sha256: &str)
    -> Result<(u16, Value), String>;
    fn download_object(&self, path: &str) -> Result<(u16, Vec<u8>), String>;
}

/// 基于 Host `HttpTransport` 的项目同步传输：令牌只作 `Authorization` 头，URL 固定 NIBI API origin。
pub struct HttpProjectTransport<'a> {
    pub http: &'a dyn HttpTransport,
    pub origin: String,
    pub token: String,
    pub timeout_secs: u64,
}

impl<'a> HttpProjectTransport<'a> {
    pub fn new(http: &'a dyn HttpTransport, origin: &str, token: String) -> Self {
        Self {
            http,
            origin: origin.trim_end_matches('/').to_owned(),
            token,
            timeout_secs: 60,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.origin, path)
    }
}

fn parse_body(response: &crate::http::HttpResponse) -> Value {
    response.json().unwrap_or_else(|_| json!({}))
}

impl ProjectSyncTransport for HttpProjectTransport<'_> {
    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), String> {
        let mut request = match body {
            Some(body) => HttpRequest::post_json(self.url(path), body),
            None => HttpRequest::get(self.url(path)),
        };
        request.method = method.to_owned();
        request.timeout_secs = self.timeout_secs;
        request = request.header("Authorization", format!("Bearer {}", self.token));
        let response = self.http.execute(&request)?;
        Ok((response.status, parse_body(&response)))
    }

    fn upload_object(
        &self,
        path: &str,
        bytes: &[u8],
        sha256: &str,
    ) -> Result<(u16, Value), String> {
        let mut request = HttpRequest {
            method: "PUT".to_owned(),
            url: self.url(path),
            headers: vec![
                ("Authorization".to_owned(), format!("Bearer {}", self.token)),
                (
                    "Content-Type".to_owned(),
                    "application/octet-stream".to_owned(),
                ),
                ("X-Nibi-Object-Sha256".to_owned(), sha256.to_owned()),
            ],
            body: Some(bytes.to_vec()),
            multipart: Vec::new(),
            timeout_secs: self.timeout_secs,
        };
        request.timeout_secs = request.timeout_secs.max(1);
        let response = self.http.execute(&request)?;
        Ok((response.status, parse_body(&response)))
    }

    fn download_object(&self, path: &str) -> Result<(u16, Vec<u8>), String> {
        let request = HttpRequest::get(self.url(path))
            .header("Authorization", format!("Bearer {}", self.token))
            .timeout(self.timeout_secs);
        let response = self.http.execute(&request)?;
        if response.status != 200 {
            return Ok((response.status, Vec::new()));
        }
        Ok((200, response.body))
    }
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis())
        .unwrap_or(0)
}

fn now_iso() -> String {
    crate::extensions::now_iso()
}

fn is_excluded(relative_path: &str) -> bool {
    let parts: Vec<&str> = relative_path.split('/').collect();
    if parts.iter().any(|part| EXCLUDED_DIRS.contains(part)) {
        return true;
    }
    let name = parts.last().copied().unwrap_or_default();
    if EXCLUDED_NAMES.contains(&name) {
        return true;
    }
    EXCLUDED_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

fn safe_relative_path(path: &str) -> Option<PathBuf> {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || path.contains(':') {
        return None;
    }
    let mut out = PathBuf::new();
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return None;
        }
        out.push(segment);
    }
    Some(out)
}

pub fn collect_workspace_files_limited(
    workspace_path: &Path,
    max_file_bytes: u64,
) -> Result<WorkspaceScan, String> {
    let root =
        fs::canonicalize(workspace_path).map_err(|error| format!("读取工作区失败：{error}"))?;
    let mut files = BTreeMap::new();
    let mut bytes = BTreeMap::new();
    let mut stack = vec![root.clone()];
    while let Some(directory) = stack.pop() {
        let entries = fs::read_dir(&directory).map_err(|error| format!("读取目录失败：{error}"))?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("读取目录项失败：{error}"))?;
            let absolute = entry.path();
            let relative = absolute
                .strip_prefix(&root)
                .unwrap_or(&absolute)
                .to_string_lossy()
                .replace('\\', "/");
            if is_excluded(&relative) {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                stack.push(absolute);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let metadata =
                fs::metadata(&absolute).map_err(|error| format!("读取文件元数据失败：{error}"))?;
            if metadata.len() > max_file_bytes {
                return Err(format!(
                    "文件超过单文件上限（{max_file_bytes} 字节）：{relative}"
                ));
            }
            let content = fs::read(&absolute)
                .map_err(|error| format!("读取文件失败（{relative}）：{error}"))?;
            files.insert(relative.clone(), sha256_hex(&content));
            bytes.insert(relative, content);
        }
    }
    Ok((files, bytes))
}

pub fn collect_workspace_files(workspace_path: &Path) -> Result<WorkspaceScan, String> {
    collect_workspace_files_limited(workspace_path, MAX_FILE_BYTES)
}

pub fn read_project_manifest(workspace_path: &Path) -> Option<ProjectManifest> {
    let text = fs::read_to_string(workspace_path.join(PROJECT_MANIFEST_FILE)).ok()?;
    let parsed: Value = serde_json::from_str(&text).ok()?;
    let object = parsed.as_object()?;
    let project_id = object.get("projectId")?.as_str()?.to_owned();
    let base_version = object.get("baseVersion")?.as_u64()?;
    let base_files = object
        .get("baseFiles")?
        .as_object()?
        .iter()
        .filter_map(|(path, sha)| Some((path.clone(), sha.as_str()?.to_owned())))
        .collect();
    Some(ProjectManifest {
        project_id,
        server_url: object
            .get("serverUrl")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        base_version,
        base_files,
        updated_at: object
            .get("updatedAt")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

pub fn write_project_manifest(
    workspace_path: &Path,
    manifest: &ProjectManifest,
) -> Result<(), String> {
    let path = workspace_path.join(PROJECT_MANIFEST_FILE);
    let bytes = serde_json::to_vec_pretty(&json!({
        "projectId": manifest.project_id,
        "serverUrl": manifest.server_url,
        "baseVersion": manifest.base_version,
        "baseFiles": manifest.base_files,
        "updatedAt": manifest.updated_at,
    }))
    .map_err(|error| error.to_string())?;
    let temp = workspace_path.join(format!(
        "{PROJECT_MANIFEST_FILE}.tmp-{}-{}",
        std::process::id(),
        now_ms()
    ));
    fs::write(&temp, bytes).map_err(|error| format!("写入项目清单失败：{error}"))?;
    if path.exists() {
        fs::remove_file(&path).map_err(|error| {
            let _ = fs::remove_file(&temp);
            format!("替换项目清单失败：{error}")
        })?;
    }
    fs::rename(&temp, &path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        format!("提交项目清单失败：{error}")
    })
}

fn api_error(status: u16, body: &Value, fallback: &str) -> String {
    let message = body["msg"]
        .as_str()
        .or_else(|| body["error"].as_str())
        .unwrap_or_default();
    if !message.is_empty() {
        format!("{fallback}：{message}")
    } else {
        format!("{fallback}（HTTP {status}）")
    }
}

fn parse_conflicts(value: Option<&Value>) -> Vec<MergeConflictDetail> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let path = item["path"].as_str()?.to_owned();
            let reason = item["reason"].as_str()?.to_owned();
            Some(MergeConflictDetail {
                path,
                reason,
                base_sha: item["baseSha"].as_str().map(str::to_owned),
                head_sha: item["headSha"].as_str().map(str::to_owned),
                local_sha: item["localSha"].as_str().map(str::to_owned),
            })
        })
        .collect()
}

fn parse_project_summary(value: &Value) -> Option<ProjectSummary> {
    let id = value["id"].as_str()?.to_owned();
    let name = value["name"].as_str().unwrap_or_default().to_owned();
    Some(ProjectSummary {
        id,
        name,
        role: value["role"].as_str().unwrap_or_default().to_owned(),
        head_version: value["headVersion"].as_u64().unwrap_or(0),
        members: value["members"].as_u64(),
        head_kind: value["headKind"].as_str().map(str::to_owned),
        head_conflicts: parse_conflicts(value.get("headConflicts")),
    })
}

fn string_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn number_array(value: Option<&Value>) -> Vec<u64> {
    value
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default()
}

pub struct ProjectSyncClient<'a> {
    transport: &'a dyn ProjectSyncTransport,
    server_url: String,
}

impl<'a> ProjectSyncClient<'a> {
    pub fn new(transport: &'a dyn ProjectSyncTransport) -> Self {
        Self {
            transport,
            server_url: String::new(),
        }
    }

    /// 指定写入 `.nibi-project.json` 的 `server_url`（生产客户端传 API origin）。
    pub fn with_server_url(
        transport: &'a dyn ProjectSyncTransport,
        server_url: impl Into<String>,
    ) -> Self {
        Self {
            transport,
            server_url: server_url.into(),
        }
    }

    pub fn create_project(&self, name: &str) -> Result<(ProjectSummary, String), String> {
        let (status, body) =
            self.transport
                .request("POST", "/api/v1/projects", Some(&json!({ "name": name })))?;
        if status != 200 {
            return Err(api_error(status, &body, "创建项目失败"));
        }
        let project = parse_project_summary(&body["data"]["project"])
            .ok_or_else(|| "创建项目响应无效".to_owned())?;
        let invite_code = body["data"]["inviteCode"]
            .as_str()
            .ok_or_else(|| "创建项目响应无效".to_owned())?
            .to_owned();
        Ok((project, invite_code))
    }

    pub fn join_project(&self, invite_code: &str) -> Result<ProjectSummary, String> {
        let (status, body) = self.transport.request(
            "POST",
            "/api/v1/projects/join",
            Some(&json!({ "inviteCode": invite_code })),
        )?;
        if status != 200 {
            return Err(api_error(status, &body, "加入项目失败"));
        }
        parse_project_summary(&body["data"]["project"]).ok_or_else(|| "加入项目响应无效".to_owned())
    }

    pub fn list_projects(&self) -> Result<Vec<ProjectSummary>, String> {
        let (status, body) = self.transport.request("GET", "/api/v1/projects", None)?;
        if status != 200 {
            return Err(api_error(status, &body, "读取项目列表失败"));
        }
        Ok(body["data"]["projects"]
            .as_array()
            .map(|items| items.iter().filter_map(parse_project_summary).collect())
            .unwrap_or_default())
    }

    pub fn project_status(&self, project_id: &str) -> Result<ProjectStatus, String> {
        let path = format!("/api/v1/projects/{project_id}");
        let (status, body) = self.transport.request("GET", &path, None)?;
        if status != 200 {
            return Err(api_error(status, &body, "读取项目失败"));
        }
        let data = &body["data"];
        let project =
            parse_project_summary(&data["project"]).ok_or_else(|| "项目响应无效".to_owned())?;
        let head_version = project.head_version;
        let head_kind = project.head_kind.clone();
        let head_conflicts = project.head_conflicts.clone();
        let members = data["members"].as_array().cloned().unwrap_or_default();
        Ok(ProjectStatus {
            project,
            head_version,
            head_kind,
            head_conflicts,
            members,
        })
    }

    pub fn get_version(&self, project_id: &str, revision: u64) -> Result<VersionFileSet, String> {
        let path = format!("/api/v1/projects/{project_id}/versions/{revision}");
        let (status, body) = self.transport.request("GET", &path, None)?;
        if status != 200 {
            return Err(api_error(status, &body, "读取版本失败"));
        }
        let data = &body["data"];
        if !data.is_object() {
            return Err("版本响应无效".to_owned());
        }
        let files = data["files"]
            .as_object()
            .map(|map| {
                map.iter()
                    .filter_map(|(path, sha)| Some((path.clone(), sha.as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        Ok(VersionFileSet {
            revision: data["revision"].as_u64().unwrap_or(0),
            files,
            deleted: string_array(data.get("deleted")),
            message: data["message"].as_str().map(str::to_owned),
            parents: number_array(data.get("parents")),
            kind: data["kind"].as_str().map(str::to_owned),
            conflicts: parse_conflicts(data.get("conflicts")),
        })
    }

    pub fn upload(
        &self,
        workspace_path: &Path,
        project_id: &str,
        message: &str,
    ) -> Result<UploadOutcome, String> {
        let manifest = read_project_manifest(workspace_path);
        if let Some(manifest) = &manifest
            && manifest.project_id != project_id
        {
            return Err(format!(
                "本地工作副本属于另一个项目：{}",
                manifest.project_id
            ));
        }
        let base_version = manifest.as_ref().map(|item| item.base_version).unwrap_or(0);
        let base_files = manifest
            .as_ref()
            .map(|item| item.base_files.clone())
            .unwrap_or_default();
        let (files, bytes) = collect_workspace_files(workspace_path)?;
        let deleted: Vec<String> = base_files
            .keys()
            .filter(|path| !files.contains_key(*path))
            .cloned()
            .collect();

        let mut uploaded = 0u64;
        let mut reused = 0u64;
        for (path, sha) in &files {
            if base_files.get(path) == Some(sha) {
                reused += 1;
                continue;
            }
            let Some(content) = bytes.get(path) else {
                continue;
            };
            let object_path = format!("/api/v1/projects/{project_id}/objects/{sha}");
            let (status, body) = self.transport.upload_object(&object_path, content, sha)?;
            if status != 200 {
                return Err(api_error(status, &body, &format!("上传对象失败：{path}")));
            }
            uploaded += 1;
        }

        let versions_path = format!("/api/v1/projects/{project_id}/versions");
        let (status, body) = self.transport.request(
            "POST",
            &versions_path,
            Some(&json!({
                "baseVersion": base_version,
                "files": files,
                "deleted": deleted,
                "message": message,
            })),
        )?;
        if status == 409 {
            let data = &body["data"];
            let conflicts = parse_conflicts(data.get("conflicts"));
            let conflicting_paths = if data["conflictingPaths"].as_array().is_some() {
                string_array(data.get("conflictingPaths"))
            } else {
                conflicts.iter().map(|item| item.path.clone()).collect()
            };
            let message = body["msg"]
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or("云端已更新，请先拉取最新版本")
                .to_owned();
            return Ok(UploadOutcome::Conflict {
                head_version: data["headVersion"].as_u64().unwrap_or(0),
                draft_revision: data["draftRevision"].as_u64(),
                conflicting_paths,
                conflicts,
                message,
            });
        }
        if status != 200 {
            return Err(api_error(status, &body, "提交版本失败"));
        }
        let data = body["data"].as_object().cloned().unwrap_or_default();
        let kind = data.get("kind").and_then(Value::as_str).unwrap_or_default();
        if kind == "merged" || kind == "up_to_date" {
            // 服务端已提交合并/快进结果：把本地同步到该版本；拉取失败不回滚云端，只带回错误。
            let (pulled, pull_error) = match self.pull(workspace_path, project_id) {
                Ok(_) => (true, None),
                Err(error) => (false, Some(error)),
            };
            if kind == "merged" {
                return Ok(UploadOutcome::Merged {
                    revision: data.get("revision").and_then(Value::as_u64).unwrap_or(0),
                    base_version: data.get("baseVersion").and_then(Value::as_u64).unwrap_or(0),
                    parents: number_array(data.get("parents")),
                    merged_paths: string_array(data.get("mergedPaths")),
                    taken_remote_paths: string_array(data.get("takenRemotePaths")),
                    taken_local_paths: string_array(data.get("takenLocalPaths")),
                    pulled,
                    pull_error,
                });
            }
            return Ok(UploadOutcome::UpToDate {
                head_version: data.get("headVersion").and_then(Value::as_u64).unwrap_or(0),
                pulled,
                pull_error,
            });
        }
        let revision = data.get("revision").and_then(Value::as_u64).unwrap_or(0);
        write_project_manifest(
            workspace_path,
            &ProjectManifest {
                project_id: project_id.to_owned(),
                server_url: self.server_url.clone(),
                base_version: revision,
                base_files: files,
                updated_at: Some(now_iso()),
            },
        )?;
        Ok(UploadOutcome::Committed {
            revision,
            uploaded_objects: uploaded,
            reused_objects: reused,
        })
    }

    pub fn pull(&self, workspace_path: &Path, project_id: &str) -> Result<PullResult, String> {
        let status = self.project_status(project_id)?;
        let head = status.head_version;
        if head == 0 {
            return Err("云端还没有版本".to_owned());
        }
        let version = self.get_version(project_id, head)?;
        let root =
            fs::canonicalize(workspace_path).map_err(|error| format!("读取工作区失败：{error}"))?;
        let backup_dir = root
            .join(PROJECT_BACKUP_DIR)
            .join(now_iso().replace([':', '.'], "-"));
        let mut backed_up = 0usize;
        let mut written = 0usize;
        let mut removed = 0usize;

        for (path, sha) in &version.files {
            let Some(relative) = safe_relative_path(path) else {
                return Err(format!("版本路径越界：{path}"));
            };
            let target = root.join(&relative);
            if !target.starts_with(&root) {
                return Err(format!("版本路径越界：{path}"));
            }
            let current = fs::read(&target).ok().map(|bytes| sha256_hex(&bytes));
            if current.as_deref() == Some(sha.as_str()) {
                continue;
            }
            if current.is_some() {
                let backup = backup_dir.join(&relative);
                if let Some(parent) = backup.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|error| format!("创建备份目录失败：{error}"))?;
                }
                fs::copy(&target, &backup).map_err(|error| format!("备份本地文件失败：{error}"))?;
                backed_up += 1;
            }
            let object_path = format!("/api/v1/projects/{project_id}/objects/{sha}");
            let (status, bytes) = self.transport.download_object(&object_path)?;
            if status != 200 {
                return Err(format!("下载对象失败（{status}）：{path}"));
            }
            if sha256_hex(&bytes) != *sha {
                return Err(format!("对象校验失败：{path}"));
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|error| format!("创建目标目录失败：{error}"))?;
            }
            let temp = target.with_file_name(format!(
                ".{}.tmp-{}-{}",
                target
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("file"),
                std::process::id(),
                now_ms()
            ));
            fs::write(&temp, &bytes).map_err(|error| format!("写入文件失败：{error}"))?;
            if target.exists() {
                fs::remove_file(&target).map_err(|error| format!("替换文件失败：{error}"))?;
            }
            fs::rename(&temp, &target).map_err(|error| format!("提交文件失败：{error}"))?;
            written += 1;
        }

        for path in &version.deleted {
            let Some(relative) = safe_relative_path(path) else {
                continue;
            };
            let target = root.join(&relative);
            if !target.starts_with(&root) || !target.is_file() {
                continue;
            }
            let backup = backup_dir.join(&relative);
            if let Some(parent) = backup.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if fs::copy(&target, &backup).is_ok() {
                backed_up += 1;
                if fs::remove_file(&target).is_ok() {
                    removed += 1;
                }
            }
        }

        write_project_manifest(
            workspace_path,
            &ProjectManifest {
                project_id: project_id.to_owned(),
                server_url: self.server_url.clone(),
                base_version: head,
                base_files: version.files,
                updated_at: Some(now_iso()),
            },
        )?;
        Ok(PullResult {
            revision: head,
            written,
            removed,
            backup_dir: (backed_up > 0).then_some(backup_dir),
        })
    }

    pub fn resolve_conflicts(
        &self,
        workspace_path: &Path,
        project_id: &str,
        revision: u64,
        choices: &BTreeMap<String, String>,
    ) -> Result<ResolveConflictResult, String> {
        let mut choice_object = Map::new();
        for (path, choice) in choices {
            if choice != "ours" && choice != "theirs" {
                return Err(format!("冲突选择无效：{path}"));
            }
            choice_object.insert(path.clone(), json!(choice));
        }
        let path = format!("/api/v1/projects/{project_id}/versions/{revision}/resolve");
        let (status, body) =
            self.transport
                .request("POST", &path, Some(&json!({ "choices": choice_object })))?;
        if status != 200 {
            return Err(api_error(status, &body, "解决冲突失败"));
        }
        let data = &body["data"];
        let kind = data["kind"].as_str().unwrap_or_default();
        if kind != "merge" && kind != "draft" {
            return Err("解决冲突响应无效".to_owned());
        }
        let (pulled, pull_error) = if kind == "merge" {
            match self.pull(workspace_path, project_id) {
                Ok(_) => (true, None),
                Err(error) => (false, Some(error)),
            }
        } else {
            (false, None)
        };
        Ok(ResolveConflictResult {
            kind: kind.to_owned(),
            revision: data["revision"].as_u64().unwrap_or(0),
            resolved: data["resolved"].as_u64().unwrap_or(0) as usize,
            conflicts_remaining: parse_conflicts(data.get("conflictsRemaining")),
            pulled,
            pull_error,
        })
    }
}

/// 读取当前登录令牌并构造生产同步客户端（令牌缺失返回登录提示）。
pub fn load_access_token() -> Result<String, String> {
    crate::credentials::load_credential("oauth:nibi:access_token")?
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "请先在 NIBI 客户端登录账号".to_owned())
}

pub fn default_origin() -> &'static str {
    DEFAULT_API_ORIGIN
}

#[cfg(test)]
mod tests {
    type FakeVersion = (BTreeMap<String, String>, Vec<String>);
    use super::*;
    use std::sync::Mutex;

    fn sha(bytes: &[u8]) -> String {
        sha256_hex(bytes)
    }

    struct MemoryServer {
        head: Mutex<u64>,
        versions: Mutex<BTreeMap<u64, FakeVersion>>,
        objects: Mutex<BTreeMap<String, Vec<u8>>>,
        project_id: String,
        uploads: Mutex<u32>,
        merge_response: Mutex<Option<Value>>,
        up_to_date: Mutex<bool>,
        resolve_response: Mutex<Option<Value>>,
    }

    impl MemoryServer {
        fn new() -> Self {
            let mut versions = BTreeMap::new();
            versions.insert(0, (BTreeMap::new(), Vec::new()));
            Self {
                head: Mutex::new(0),
                versions: Mutex::new(versions),
                objects: Mutex::new(BTreeMap::new()),
                project_id: "p-1".to_owned(),
                uploads: Mutex::new(0),
                merge_response: Mutex::new(None),
                up_to_date: Mutex::new(false),
                resolve_response: Mutex::new(None),
            }
        }

        fn put_version(
            &self,
            revision: u64,
            files: BTreeMap<String, String>,
            deleted: Vec<String>,
        ) {
            self.versions
                .lock()
                .unwrap()
                .insert(revision, (files, deleted));
        }
    }

    impl ProjectSyncTransport for MemoryServer {
        fn request(
            &self,
            method: &str,
            path: &str,
            body: Option<&Value>,
        ) -> Result<(u16, Value), String> {
            let status_path = format!("/api/v1/projects/{}", self.project_id);
            let versions_path = format!("/api/v1/projects/{}/versions", self.project_id);
            if method == "GET" && path == status_path {
                let head = *self.head.lock().unwrap();
                return Ok((
                    200,
                    json!({"code":0,"data":{"project":{"id":self.project_id,"name":"测试项目","role":"editor","headVersion":head},"members":[]}}),
                ));
            }
            if method == "POST" && path == versions_path {
                let body = body.unwrap();
                let base_version = body["baseVersion"].as_u64().unwrap_or(0);
                let head = *self.head.lock().unwrap();
                if base_version != head {
                    if let Some(merge) = self.merge_response.lock().unwrap().clone() {
                        let revision = merge["revision"].as_u64().unwrap();
                        let files: BTreeMap<String, String> = merge["files"]
                            .as_object()
                            .unwrap()
                            .iter()
                            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
                            .collect();
                        let deleted = string_array(merge.get("deleted"));
                        self.put_version(revision, files, deleted);
                        *self.head.lock().unwrap() = revision;
                        return Ok((
                            200,
                            json!({"code":0,"data":{
                                "kind":"merged","revision":revision,"baseVersion":base_version,
                                "headVersion":revision,"parents":merge["parents"],
                                "mergedPaths":merge["mergedPaths"],"takenRemotePaths":[],"takenLocalPaths":[]
                            }}),
                        ));
                    }
                    if *self.up_to_date.lock().unwrap() {
                        return Ok((
                            200,
                            json!({"code":0,"data":{"kind":"up_to_date","headVersion":head}}),
                        ));
                    }
                    return Ok((
                        409,
                        json!({"code":4009,"msg":"云端已更新，请先拉取最新版本","data":{"headVersion":head,"draftRevision":null,"conflictingPaths":["a.txt"],"conflicts":[{"path":"a.txt","reason":"both_modified"}]}}),
                    ));
                }
                let revision = head + 1;
                let files: BTreeMap<String, String> = body["files"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
                    .collect();
                let deleted = string_array(body.get("deleted"));
                self.put_version(revision, files, deleted);
                *self.head.lock().unwrap() = revision;
                return Ok((200, json!({"code":0,"data":{"revision":revision}})));
            }
            if let Some(rest) = path.strip_prefix("/api/v1/projects/") {
                if method == "GET" && rest.contains("/versions/") && !rest.contains("/resolve") {
                    let revision: u64 = rest
                        .split("/versions/")
                        .nth(1)
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(0);
                    let versions = self.versions.lock().unwrap();
                    if let Some((files, deleted)) = versions.get(&revision) {
                        return Ok((
                            200,
                            json!({"code":0,"data":{"revision":revision,"files":files,"deleted":deleted}}),
                        ));
                    }
                }
                if method == "POST"
                    && rest.contains("/resolve")
                    && let Some(response) = self.resolve_response.lock().unwrap().clone()
                {
                    let kind = response["kind"].as_str().unwrap();
                    if kind == "merge" {
                        let revision = response["revision"].as_u64().unwrap();
                        let files = response["files"]
                            .as_object()
                            .unwrap()
                            .iter()
                            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
                            .collect::<BTreeMap<_, _>>();
                        self.put_version(revision, files, Vec::new());
                        *self.head.lock().unwrap() = revision;
                    }
                    return Ok((200, json!({"code":0,"data":response})));
                }
            }
            Ok((404, json!({"code":404,"msg":"not found"})))
        }

        fn upload_object(
            &self,
            path: &str,
            bytes: &[u8],
            _sha256: &str,
        ) -> Result<(u16, Value), String> {
            let sha = path.rsplit('/').next().unwrap_or_default().to_owned();
            self.objects.lock().unwrap().insert(sha, bytes.to_vec());
            *self.uploads.lock().unwrap() += 1;
            Ok((200, json!({"code":0,"data":{}})))
        }

        fn download_object(&self, path: &str) -> Result<(u16, Vec<u8>), String> {
            let sha = path.rsplit('/').next().unwrap_or_default();
            match self.objects.lock().unwrap().get(sha) {
                Some(bytes) => Ok((200, bytes.clone())),
                None => Ok((404, Vec::new())),
            }
        }
    }

    fn temp_workspace(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nibi-project-sync-{label}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::canonicalize(&dir).unwrap()
    }

    #[test]
    fn upload_commits_with_dedup_and_conflict_keeps_manifest_untouched() {
        let workspace = temp_workspace("upload");
        fs::write(workspace.join("a.txt"), "one").unwrap();
        fs::create_dir_all(workspace.join(".git")).unwrap();
        fs::write(workspace.join(".git/HEAD"), "ignored").unwrap();
        fs::create_dir_all(workspace.join("sub")).unwrap();
        fs::write(workspace.join("sub/b.txt"), "two").unwrap();
        let server = MemoryServer::new();
        let client = ProjectSyncClient::new(&server);

        let outcome = client.upload(&workspace, "p-1", "first").unwrap();
        assert_eq!(
            outcome,
            UploadOutcome::Committed {
                revision: 1,
                uploaded_objects: 2,
                reused_objects: 0
            }
        );
        let manifest = read_project_manifest(&workspace).unwrap();
        assert_eq!(manifest.base_version, 1);
        assert_eq!(manifest.base_files.len(), 2);
        assert!(!manifest.base_files.contains_key(".git/HEAD"));

        // 无变化再次上传：全部复用对象，提交 revision 2。
        let outcome = client.upload(&workspace, "p-1", "").unwrap();
        assert_eq!(
            outcome,
            UploadOutcome::Committed {
                revision: 2,
                uploaded_objects: 0,
                reused_objects: 2
            }
        );
        let manifest_v2 = read_project_manifest(&workspace).unwrap();
        assert_eq!(manifest_v2.base_version, 2);

        // 云端被另一处推进 → 409 冲突且不写清单。
        fs::write(workspace.join("a.txt"), "local-change").unwrap();
        server.put_version(3, manifest_v2.base_files.clone(), Vec::new());
        *server.head.lock().unwrap() = 3;
        let outcome = client.upload(&workspace, "p-1", "conflict").unwrap();
        match outcome {
            UploadOutcome::Conflict {
                head_version,
                conflicting_paths,
                conflicts,
                ..
            } => {
                assert_eq!(head_version, 3);
                assert_eq!(conflicting_paths, vec!["a.txt"]);
                assert_eq!(conflicts[0].reason, "both_modified");
            }
            other => panic!("expected conflict, got {other:?}"),
        }
        let manifest_after = read_project_manifest(&workspace).unwrap();
        assert_eq!(manifest_after.base_version, 2);
        assert_eq!(manifest_after.base_files, manifest_v2.base_files);
        let _ = fs::remove_dir_all(&workspace);
    }

    #[test]
    fn pull_backs_up_overwritten_files_and_verifies_sha() {
        let workspace = temp_workspace("pull");
        fs::write(workspace.join("a.txt"), "local-old").unwrap();
        let server = MemoryServer::new();
        let new_a = b"remote-new".to_vec();
        let new_b = b"new-file".to_vec();
        server
            .objects
            .lock()
            .unwrap()
            .insert(sha(&new_a), new_a.clone());
        server
            .objects
            .lock()
            .unwrap()
            .insert(sha(&new_b), new_b.clone());
        let mut files = BTreeMap::new();
        files.insert("a.txt".to_owned(), sha(&new_a));
        files.insert("dir/b.txt".to_owned(), sha(&new_b));
        server.put_version(1, files.clone(), Vec::new());
        *server.head.lock().unwrap() = 1;
        let client = ProjectSyncClient::new(&server);
        let result = client.pull(&workspace, "p-1").unwrap();
        assert_eq!(result.revision, 1);
        assert_eq!(result.written, 2);
        assert!(result.backup_dir.is_some());
        assert_eq!(fs::read(workspace.join("a.txt")).unwrap(), new_a);
        assert_eq!(fs::read(workspace.join("dir/b.txt")).unwrap(), new_b);
        let backup = result.backup_dir.unwrap().join("a.txt");
        assert_eq!(fs::read(backup).unwrap(), b"local-old");
        let manifest = read_project_manifest(&workspace).unwrap();
        assert_eq!(manifest.base_version, 1);
        assert_eq!(manifest.base_files, files);

        // 下载对象与哈希不匹配：报错且不改本地文件。
        let mut bad_files = BTreeMap::new();
        let bogus_sha = "f".repeat(64);
        server
            .objects
            .lock()
            .unwrap()
            .insert(bogus_sha.clone(), b"tampered".to_vec());
        bad_files.insert("a.txt".to_owned(), bogus_sha);
        server.put_version(2, bad_files, Vec::new());
        *server.head.lock().unwrap() = 2;
        let error = client.pull(&workspace, "p-1").unwrap_err();
        assert!(error.contains("对象校验失败"));
        assert_eq!(fs::read(workspace.join("a.txt")).unwrap(), new_a);
        let _ = fs::remove_dir_all(&workspace);
    }

    #[test]
    fn merged_upload_pulls_and_resolve_conflicts_pulls_on_merge() {
        let workspace = temp_workspace("merge");
        fs::write(workspace.join("a.txt"), "local").unwrap();
        let server = MemoryServer::new();
        let client = ProjectSyncClient::new(&server);
        // 先提交版本 1。
        client.upload(&workspace, "p-1", "").unwrap();

        // 云端推进到 2，本地修改 a.txt；服务端返回 merged → 自动 pull 到 3。
        let remote = b"merged-content".to_vec();
        server
            .objects
            .lock()
            .unwrap()
            .insert(sha(&remote), remote.clone());
        let mut merged_files = BTreeMap::new();
        merged_files.insert("a.txt".to_owned(), sha(&remote));
        *server.merge_response.lock().unwrap() = Some(json!({
            "revision": 3,
            "files": merged_files,
            "deleted": [],
            "parents": [1, 2],
            "mergedPaths": ["a.txt"]
        }));
        *server.head.lock().unwrap() = 2;
        fs::write(workspace.join("a.txt"), "local-changed").unwrap();
        let outcome = client.upload(&workspace, "p-1", "merge").unwrap();
        match outcome {
            UploadOutcome::Merged {
                revision,
                pulled,
                merged_paths,
                ..
            } => {
                assert_eq!(revision, 3);
                assert!(pulled);
                assert_eq!(merged_paths, vec!["a.txt"]);
            }
            other => panic!("expected merged, got {other:?}"),
        }
        assert_eq!(fs::read(workspace.join("a.txt")).unwrap(), remote);

        // 冲突解读边：draft → 不 pull；merge → 自动 pull。
        *server.resolve_response.lock().unwrap() = Some(json!({
            "kind": "draft", "revision": 4, "resolved": 1,
            "conflictsRemaining": [{"path":"b.txt","reason":"both_modified"}]
        }));
        let mut choices = BTreeMap::new();
        choices.insert("a.txt".to_owned(), "ours".to_owned());
        let resolved = client
            .resolve_conflicts(&workspace, "p-1", 2, &choices)
            .unwrap();
        assert_eq!(resolved.kind, "draft");
        assert!(!resolved.pulled);
        assert_eq!(resolved.conflicts_remaining.len(), 1);
        let _ = fs::remove_dir_all(&workspace);
    }

    #[test]
    fn workspace_scan_skips_excluded_and_enforces_per_file_limit() {
        let workspace = temp_workspace("scan");
        fs::write(workspace.join("keep.txt"), "ok").unwrap();
        fs::write(workspace.join(".DS_Store"), "x").unwrap();
        fs::write(workspace.join("~$lock.docx"), "x").unwrap();
        fs::write(workspace.join(".tmp-123"), "x").unwrap();
        fs::create_dir_all(workspace.join("node_modules/pkg")).unwrap();
        fs::write(workspace.join("node_modules/pkg/index.js"), "x").unwrap();
        let (files, _) = collect_workspace_files_limited(&workspace, 1024).unwrap();
        assert_eq!(files.keys().collect::<Vec<_>>(), vec!["keep.txt"]);
        fs::write(workspace.join("big.bin"), vec![0u8; 2048]).unwrap();
        let error = collect_workspace_files_limited(&workspace, 1024).unwrap_err();
        assert!(error.contains("超过单文件上限"));
        let _ = fs::remove_dir_all(&workspace);
    }
}
