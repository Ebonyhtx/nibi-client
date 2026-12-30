//! 会话分享（W2-07 / H13）：公开投影、完整性哈希、HTTP 客户端、预览与 `.nibi-share` 导入。
//!
//! 契约来源：`docs/conversation-share-v1.md` 与 `packages/shared/src/conversation-share*.ts`。
//! - 出站严格、入站宽容：未知 row kind / content block 只降级计数，不拒绝整份分享。
//! - 完整性只对服务端原样 rows / artifacts 计算（去下载 URL 后按 artifact_id 排序）；
//!   不重新序列化解析产物。
//! - 公开投影按 allow-list 重建闭合 ID（`share-*`），不透传本地 ref/path；工具输出只保留
//!   `text`，运行中/streaming/活跃工具拒绝分享；内联图片展示载荷被丢弃（不进公开面）。
//! - 导入写入 `<workspace>/.nibi-share/<share_id>/`（marker 阶段 + staging 原子换入），
//!   下载先检查 Content-Length、字节数与 SHA-256，路径净化并限制在目录内。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::http::{HttpRequest, HttpResponse, HttpTransport, MultipartPart};

pub const SHARE_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_API_ORIGIN: &str = "";
pub const DEFAULT_SHARE_ORIGIN: &str = "";
pub const SHARE_API_ORIGIN_ENV: &str = "NIBI_SHARE_API_ORIGIN";
pub const SHARE_WEB_ORIGIN_ENV: &str = "NIBI_SHARE_WEB_ORIGIN";
pub const SHARE_CONTENT_LIMIT_BLOCKS: usize = 200;
pub const SHARE_ARTIFACT_LIMIT: usize = 32;
pub const SHARE_IMPORT_MARKER: &str = ".nibi-share-import.json";
pub const SHARE_IMPORT_INDEX: &str = ".nibi-share-imports.json";
pub const SHARE_DIR: &str = ".nibi-share";
pub const SHARE_CONTEXT_FORMATTER_VERSION: u32 = 1;

const PUBLIC_ROW_KINDS: &[&str] = &[
    "turnHeader",
    "userInput",
    "assistantText",
    "reasoning",
    "toolCall",
    "artifact",
    "timelineMarker",
];
const ARTIFACT_TYPES: &[&str] = &["pdf", "pptx", "docx", "xlsx", "image", "html", "md", "text"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareError {
    pub kind: &'static str,
    pub message: String,
    pub code: Option<i64>,
    pub status: Option<u16>,
}

impl ShareError {
    pub fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            code: None,
            status: None,
        }
    }

    fn with_code(mut self, code: Option<i64>) -> Self {
        self.code = code;
        self
    }

    fn with_status(mut self, status: Option<u16>) -> Self {
        self.status = status;
        self
    }
}

impl std::fmt::Display for ShareError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.message)
    }
}

impl std::error::Error for ShareError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccessMode {
    Private,
    PublicReadonly,
    PublicImportable,
}

impl AccessMode {
    pub const ALL: [Self; 3] = [Self::Private, Self::PublicReadonly, Self::PublicImportable];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::PublicReadonly => "public_readonly",
            Self::PublicImportable => "public_importable",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "private" => Some(Self::Private),
            "public_readonly" => Some(Self::PublicReadonly),
            "public_importable" => Some(Self::PublicImportable),
            _ => None,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Private => "仅自己（登录后查看与导入）",
            Self::PublicReadonly => "公开只读（匿名可看，不可导入）",
            Self::PublicImportable => "公开可导入（匿名可看，可在 NIBI 继续）",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareCapabilities {
    pub schema_version: u32,
    pub access_modes: Vec<AccessMode>,
    pub allowed_artifacts: Vec<Value>,
    pub content_block_versions: BTreeMap<String, u32>,
    pub ttl_ms: u64,
    pub max_rows: u64,
    pub max_payload_bytes: u64,
    pub max_artifact_count: u64,
    pub max_artifact_bytes: u64,
    pub max_total_artifact_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareMeta {
    pub title: String,
    pub access_mode: AccessMode,
    pub created_at: i64,
    pub expires_at: i64,
    pub share_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareRecord {
    pub share_code: String,
    pub share_url: String,
    pub access_mode: AccessMode,
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SharePreparation {
    Preparing {
        preparation_id: String,
        access_mode: AccessMode,
        expires_at: i64,
    },
    Confirmed {
        preparation_id: String,
        access_mode: AccessMode,
        expires_at: i64,
        share: ShareRecord,
    },
}

impl SharePreparation {
    pub fn preparation_id(&self) -> &str {
        match self {
            Self::Preparing { preparation_id, .. } | Self::Confirmed { preparation_id, .. } => {
                preparation_id
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareArtifactUpload {
    pub artifact_id: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub safety_status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareIntegrity {
    pub projection_sha256: String,
    pub artifact_set_sha256: String,
    pub content_blocks_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SharePreview {
    pub schema_version: u32,
    pub share: ShareMeta,
    pub rows: Vec<Value>,
    pub raw_rows: Vec<Value>,
    pub content_blocks: Option<Vec<Value>>,
    pub artifacts: Vec<Value>,
    pub integrity: ShareIntegrity,
    pub unsupported_row_count: usize,
    pub unsupported_kinds: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShareContinuation {
    pub schema_version: u32,
    pub import_grant_id: String,
    pub import_grant_expires_at: i64,
    pub share: ShareMeta,
    pub rows: Vec<Value>,
    pub raw_rows: Vec<Value>,
    pub content_blocks: Option<Vec<Value>>,
    pub artifacts: Vec<Value>,
    pub integrity: ShareIntegrity,
    pub unsupported_row_count: usize,
    pub unsupported_kinds: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharePublishLimits {
    pub max_rows: usize,
    pub max_payload_bytes: usize,
    pub max_artifact_count: usize,
    pub max_artifact_bytes: u64,
    pub max_total_artifact_bytes: u64,
}

impl Default for SharePublishLimits {
    fn default() -> Self {
        Self {
            max_rows: 2000,
            max_payload_bytes: 2 * 1024 * 1024,
            max_artifact_count: SHARE_ARTIFACT_LIMIT,
            max_artifact_bytes: 20 * 1024 * 1024,
            max_total_artifact_bytes: 80 * 1024 * 1024,
        }
    }
}

impl From<&ShareCapabilities> for SharePublishLimits {
    fn from(capabilities: &ShareCapabilities) -> Self {
        Self {
            max_rows: capabilities.max_rows as usize,
            max_payload_bytes: capabilities.max_payload_bytes as usize,
            max_artifact_count: capabilities.max_artifact_count as usize,
            max_artifact_bytes: capabilities.max_artifact_bytes,
            max_total_artifact_bytes: capabilities.max_total_artifact_bytes,
        }
    }
}

// ── 纯函数：canonical JSON / 哈希 / 错误映射 ───────────────────────────────

pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical_json(value, &mut out);
    out
}

fn write_canonical_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => {
            out.push_str(&serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned()))
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical_json(item, out);
            }
            out.push(']');
        }
        Value::Object(object) => {
            let mut keys: Vec<&String> = object.keys().collect();
            keys.sort();
            out.push('{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_owned()));
                out.push(':');
                write_canonical_json(&object[key], out);
            }
            out.push('}');
        }
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub fn sha256_json(value: &Value) -> String {
    sha256_hex(canonical_json(value).as_bytes())
}

pub fn strip_artifact_urls(artifact: &Value) -> Value {
    let Some(object) = artifact.as_object() else {
        return artifact.clone();
    };
    let mut copy = object.clone();
    for key in [
        "url",
        "url_expires_at",
        "download_url",
        "download_url_expires_at",
    ] {
        copy.remove(key);
    }
    Value::Object(copy)
}

pub fn projection_sha256(rows: &[Value]) -> String {
    sha256_json(&Value::Array(rows.to_vec()))
}

pub fn artifact_set_sha256(artifacts: &[Value]) -> String {
    let mut stripped: Vec<Value> = artifacts.iter().map(strip_artifact_urls).collect();
    stripped.sort_by(|left, right| {
        let left_id = left["artifact_id"].as_str().unwrap_or_default();
        let right_id = right["artifact_id"].as_str().unwrap_or_default();
        left_id.cmp(right_id)
    });
    sha256_json(&Value::Array(stripped))
}

pub fn content_blocks_sha256(blocks: &[Value]) -> String {
    sha256_json(&Value::Array(blocks.to_vec()))
}

pub fn verify_integrity(
    rows: &[Value],
    content_blocks: Option<&[Value]>,
    artifacts: &[Value],
    integrity: &ShareIntegrity,
) -> Result<(), ShareError> {
    if projection_sha256(rows) != integrity.projection_sha256 {
        return Err(ShareError::new(
            "share_integrity_mismatch",
            "分享正文完整性校验失败。",
        ));
    }
    if artifact_set_sha256(artifacts) != integrity.artifact_set_sha256 {
        return Err(ShareError::new(
            "share_integrity_mismatch",
            "分享产物完整性校验失败。",
        ));
    }
    match (content_blocks, integrity.content_blocks_sha256.as_deref()) {
        (Some(blocks), Some(expected)) if content_blocks_sha256(blocks) != expected => {
            return Err(ShareError::new(
                "share_integrity_mismatch",
                "分享内容块完整性校验失败。",
            ));
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err(ShareError::new(
                "share_integrity_mismatch",
                "分享内容块与完整性摘要不一致。",
            ));
        }
        _ => {}
    }
    Ok(())
}

fn error_for_business_code(code: i64, message: Option<&str>) -> ShareError {
    let kind = match code {
        3001 | 3204 => "invalid_contract",
        3002 => "rate_limited",
        3200 => "feature_disabled",
        3201 | 3213 => "authentication_required",
        3203 => "unsupported_schema_version",
        3205 => "invalid_conversation",
        3206 => "disclosure_required",
        3207 => "unsafe_structure",
        3208 => "artifact_not_allowed",
        3209 => "limit_exceeded",
        3210 => "upload_incomplete",
        3211 => "not_found",
        3212 => "expired",
        3214 => "import_not_allowed",
        3215 => "safety_check_pending",
        3216 => "safety_check_rejected",
        3217 => "unavailable",
        _ => "unknown",
    };
    let message = message
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("分享服务返回错误（code {code}）"));
    ShareError::new(kind, message).with_code(Some(code))
}

fn error_for_http_status(status: u16, message: Option<&str>, code: Option<i64>) -> ShareError {
    let kind = match status {
        401 => "authentication_required",
        429 => "rate_limited",
        403 | 404 => "not_found",
        410 => "expired",
        413 => "limit_exceeded",
        500..=599 => "unavailable",
        _ => "invalid_contract",
    };
    let message = message
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("分享服务请求失败（HTTP {status}）"));
    ShareError::new(kind, message)
        .with_status(Some(status))
        .with_code(code)
}

fn envelope_data(response: HttpResponse) -> Result<Value, ShareError> {
    let parsed = serde_json::from_slice::<Value>(&response.body).ok();
    let business_code = parsed
        .as_ref()
        .and_then(|value| value.get("code"))
        .and_then(Value::as_i64);
    let message = parsed
        .as_ref()
        .and_then(|value| value.get("msg").or_else(|| value.get("error")))
        .and_then(Value::as_str)
        .map(str::to_owned);
    if !(200..300).contains(&response.status) {
        if let Some(code) = business_code
            && code != 0
        {
            return Err(error_for_business_code(code, message.as_deref())
                .with_status(Some(response.status)));
        }
        return Err(error_for_http_status(
            response.status,
            message.as_deref(),
            business_code,
        ));
    }
    let Some(parsed) = parsed else {
        return Err(ShareError::new(
            "invalid_contract",
            "分享服务响应不是合法 JSON。",
        ));
    };
    if let Some(code) = business_code
        && code != 0
    {
        return Err(error_for_business_code(code, message.as_deref()));
    }
    if let Some(data) = parsed.get("data") {
        return Ok(data.clone());
    }
    if parsed.get("code").is_some() {
        return Err(ShareError::new(
            "invalid_contract",
            "分享服务响应缺少 data。",
        ));
    }
    Ok(parsed)
}

// ── HTTP 客户端 ───────────────────────────────────────────────────────────

pub struct ShareApi<'a> {
    pub transport: &'a dyn HttpTransport,
    pub api_origin: String,
    pub token: Option<String>,
}

impl<'a> ShareApi<'a> {
    pub fn new(
        transport: &'a dyn HttpTransport,
        api_origin: impl Into<String>,
        token: Option<String>,
    ) -> Self {
        Self {
            transport,
            api_origin: normalize_api_origin(&api_origin.into()),
            token: token
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.api_origin, path)
    }

    fn require_token(&self) -> Result<&str, ShareError> {
        self.token.as_deref().ok_or_else(|| {
            ShareError::new(
                "authentication_required",
                "需要登录 NIBI 账号后才能发布分享。",
            )
        })
    }

    fn with_bearer(
        &self,
        mut request: HttpRequest,
        required: bool,
    ) -> Result<HttpRequest, ShareError> {
        if required {
            let token = self.require_token()?;
            request = request.header("Authorization", format!("Bearer {token}"));
        } else if let Some(token) = &self.token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        Ok(request)
    }

    fn execute(&self, request: HttpRequest) -> Result<Value, ShareError> {
        if self.api_origin.trim().is_empty() {
            return Err(ShareError::new(
                "unconfigured",
                "未配置自建在线分享服务，请使用本地 HTML/Markdown 导出，或通过 NIBI_SHARE_API_ORIGIN 配置自建端点。",
            ));
        }
        let response = self
            .transport
            .execute(&request)
            .map_err(|error| ShareError::new("unavailable", error))?;
        envelope_data(response)
    }

    pub fn capabilities(&self) -> Result<ShareCapabilities, ShareError> {
        let request = self.with_bearer(
            HttpRequest::get(self.url("/shares/capabilities"))
                .header("Accept", "application/json")
                .header("x-request-id", client_request_id()),
            true,
        )?;
        let data = self.execute(request)?;
        parse_capabilities(&data)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &self,
        client_request_id: &str,
        title: &str,
        access_mode: AccessMode,
        payload_sha256: &str,
        artifact_count: usize,
    ) -> Result<SharePreparation, ShareError> {
        let body = json!({
            "client_request_id": client_request_id,
            "title": title,
            "schema_version": SHARE_SCHEMA_VERSION,
            "access_mode": access_mode.as_str(),
            "payload_sha256": payload_sha256,
            "artifact_count": artifact_count,
        });
        let request = self.with_bearer(
            HttpRequest::post_json(self.url("/shares/preparations"), &body)
                .header("Accept", "application/json")
                .header("x-request-id", client_request_id),
            true,
        )?;
        let data = self.execute(request)?;
        parse_preparation(&data)
    }

    pub fn upload_artifact(
        &self,
        preparation_id: &str,
        descriptor: &Value,
        bytes: &[u8],
        timeout_secs: u64,
    ) -> Result<ShareArtifactUpload, ShareError> {
        let artifact_id = descriptor["artifact_id"]
            .as_str()
            .ok_or_else(|| ShareError::new("invalid_contract", "产物缺少 artifact_id。"))?
            .to_owned();
        let sha256 = descriptor["sha256"]
            .as_str()
            .ok_or_else(|| ShareError::new("invalid_contract", "产物缺少 sha256。"))?
            .to_owned();
        let expected_size = descriptor["size_bytes"]
            .as_u64()
            .unwrap_or(bytes.len() as u64);
        let filename = descriptor["display_name"]
            .as_str()
            .unwrap_or("artifact.bin")
            .to_owned();
        let mime = descriptor["mime_type"]
            .as_str()
            .unwrap_or("application/octet-stream")
            .to_owned();
        let descriptor_bytes = serde_json::to_vec(descriptor)
            .map_err(|error| ShareError::new("invalid_contract", error.to_string()))?;
        let request = self.with_bearer(
            HttpRequest {
                method: "POST".to_owned(),
                url: self.url(&format!("/shares/preparations/{preparation_id}/artifacts")),
                headers: vec![
                    ("Accept".to_owned(), "application/json".to_owned()),
                    ("x-request-id".to_owned(), client_request_id()),
                ],
                body: None,
                multipart: vec![
                    MultipartPart {
                        name: "descriptor".to_owned(),
                        filename: None,
                        content_type: Some("application/json".to_owned()),
                        data: descriptor_bytes,
                    },
                    MultipartPart {
                        name: "file".to_owned(),
                        filename: Some(filename),
                        content_type: Some(mime),
                        data: bytes.to_vec(),
                    },
                ],
                timeout_secs: timeout_secs.max(30),
            },
            true,
        )?;
        let data = self.execute(request)?;
        let uploaded_id = data["artifact_id"].as_str().unwrap_or_default();
        let uploaded_size = data["size_bytes"].as_u64().unwrap_or(u64::MAX);
        let uploaded_sha = data["sha256"].as_str().unwrap_or_default();
        let status = data["status"].as_str().unwrap_or_default();
        if uploaded_id != artifact_id
            || uploaded_size != expected_size
            || uploaded_sha != sha256
            || status != "uploaded"
        {
            return Err(ShareError::new(
                "upload_incomplete",
                "产物上传回执与本地清单不一致。",
            ));
        }
        Ok(ShareArtifactUpload {
            artifact_id: uploaded_id.to_owned(),
            size_bytes: uploaded_size,
            sha256: uploaded_sha.to_owned(),
            safety_status: data["safety_status"]
                .as_str()
                .unwrap_or("unknown")
                .to_owned(),
        })
    }

    pub fn confirm_once(
        &self,
        preparation_id: &str,
        confirm_request: &Value,
    ) -> Result<ShareRecord, ShareError> {
        match self.confirm_once_raw(preparation_id, confirm_request) {
            Ok(record) => Ok(record),
            Err(RawConfirmError::Pending { message, .. }) => {
                Err(ShareError::new("safety_check_pending", message))
            }
            Err(RawConfirmError::Error(error)) => Err(error),
        }
    }

    pub fn confirm(
        &self,
        preparation_id: &str,
        confirm_request: &Value,
    ) -> Result<ShareRecord, ShareError> {
        let mut sleep = |ms: u64| std::thread::sleep(Duration::from_millis(ms));
        self.confirm_with_sleeper(preparation_id, confirm_request, 120_000, &mut sleep)
    }

    pub(crate) fn confirm_with_sleeper(
        &self,
        preparation_id: &str,
        confirm_request: &Value,
        budget_ms: u64,
        sleep: &mut dyn FnMut(u64),
    ) -> Result<ShareRecord, ShareError> {
        let started = Instant::now();
        let mut attempt = 0u32;
        loop {
            let response = self.confirm_once_raw(preparation_id, confirm_request);
            match response {
                Ok(record) => return Ok(record),
                Err(RawConfirmError::Pending {
                    retry_hint_ms,
                    message,
                }) => {
                    let elapsed = started.elapsed().as_millis() as u64;
                    if elapsed >= budget_ms {
                        return Err(ShareError::new(
                            "safety_check_timeout",
                            format!("分享安全检测超时：{message}"),
                        ));
                    }
                    let delay = retry_hint_ms.unwrap_or(5_000);
                    let delay = delay.min(budget_ms.saturating_sub(elapsed));
                    sleep(delay);
                    attempt = attempt.saturating_add(1);
                    if attempt > 1000 {
                        return Err(ShareError::new(
                            "safety_check_timeout",
                            "分享安全检测重试次数过多。",
                        ));
                    }
                }
                Err(RawConfirmError::Error(error)) => return Err(error),
            }
        }
    }

    fn confirm_once_raw(
        &self,
        preparation_id: &str,
        confirm_request: &Value,
    ) -> Result<ShareRecord, RawConfirmError> {
        if self.api_origin.trim().is_empty() {
            return Err(RawConfirmError::Error(ShareError::new(
                "unconfigured",
                "未配置自建在线分享服务，请使用本地 HTML/Markdown 导出，或通过 NIBI_SHARE_API_ORIGIN 配置自建端点。",
            )));
        }
        let request = match self.with_bearer(
            HttpRequest::post_json(
                self.url(&format!("/shares/preparations/{preparation_id}/confirm")),
                confirm_request,
            )
            .header("Accept", "application/json")
            .header("x-request-id", client_request_id())
            .timeout(120),
            true,
        ) {
            Ok(request) => request,
            Err(error) => return Err(RawConfirmError::Error(error)),
        };
        let response = match self.transport.execute(&request) {
            Ok(response) => response,
            Err(error) => {
                return Err(RawConfirmError::Error(ShareError::new(
                    "unavailable",
                    error,
                )));
            }
        };
        let parsed = serde_json::from_slice::<Value>(&response.body).ok();
        let business_code = parsed
            .as_ref()
            .and_then(|value| value.get("code"))
            .and_then(Value::as_i64);
        let message = parsed
            .as_ref()
            .and_then(|value| value.get("msg"))
            .and_then(Value::as_str);
        if business_code == Some(3215) {
            let retry_hint_ms = response
                .header("Retry-After-Ms")
                .and_then(|value| value.parse::<u64>().ok())
                .or_else(|| {
                    response
                        .header("Retry-After")
                        .and_then(|value| value.parse::<u64>().ok())
                        .map(|seconds| seconds * 1000)
                });
            return Err(RawConfirmError::Pending {
                retry_hint_ms,
                message: message.unwrap_or("safety_check_pending").to_owned(),
            });
        }
        if !(200..300).contains(&response.status) {
            return Err(RawConfirmError::Error(error_for_http_status(
                response.status,
                message,
                business_code,
            )));
        }
        match envelope_data(response) {
            Ok(data) => parse_share_record(&data).map_err(RawConfirmError::Error),
            Err(error) => Err(RawConfirmError::Error(error)),
        }
    }

    pub fn preview(&self, code: &str) -> Result<SharePreview, ShareError> {
        let request = self.with_bearer(
            HttpRequest::get(self.url(&format!("/shares/{code}/preview")))
                .header("Accept", "application/json")
                .header("x-request-id", client_request_id()),
            false,
        )?;
        let data = self.execute(request)?;
        parse_preview(&data)
    }

    pub fn continuation(
        &self,
        code: &str,
        client_request_id: &str,
    ) -> Result<ShareContinuation, ShareError> {
        let body = json!({
            "schema_version": SHARE_SCHEMA_VERSION,
            "client_request_id": client_request_id,
        });
        let request = self.with_bearer(
            HttpRequest::post_json(self.url(&format!("/shares/{code}/continuation")), &body)
                .header("Accept", "application/json")
                .header("x-request-id", client_request_id),
            false,
        )?;
        let data = self.execute(request)?;
        parse_continuation(&data)
    }
}

enum RawConfirmError {
    Pending {
        retry_hint_ms: Option<u64>,
        message: String,
    },
    Error(ShareError),
}

pub fn resolve_share_api_origin_with(get: impl Fn(&str) -> Option<String>) -> String {
    let pick = |name: &str| {
        get(name)
            .map(|value| value.trim().trim_end_matches('/').to_owned())
            .filter(|value| !value.is_empty())
    };
    pick(SHARE_API_ORIGIN_ENV)
        .or_else(|| pick("NIBI_BASE_URL"))
        .or_else(|| pick("NIBI_ENDPOINT_ORIGIN"))
        .unwrap_or_else(|| DEFAULT_API_ORIGIN.to_owned())
}

pub fn resolve_share_api_origin() -> String {
    resolve_share_api_origin_with(|name| std::env::var(name).ok())
}

pub fn resolve_share_web_origin_with(get: impl Fn(&str) -> Option<String>) -> String {
    let explicit = get(SHARE_WEB_ORIGIN_ENV)
        .map(|value| value.trim().trim_end_matches('/').to_owned())
        .filter(|value| !value.is_empty());
    explicit
        .or_else(|| {
            let api = resolve_share_api_origin_with(&get);
            (!api.is_empty()).then(|| {
                api.strip_suffix("/api/v1")
                    .unwrap_or(&api)
                    .trim_end_matches('/')
                    .to_owned()
            })
        })
        .unwrap_or_else(|| DEFAULT_SHARE_ORIGIN.to_owned())
}

pub fn resolve_share_web_origin() -> String {
    resolve_share_web_origin_with(|name| std::env::var(name).ok())
}

pub(crate) fn normalize_api_origin(origin: &str) -> String {
    let trimmed = origin.trim().trim_end_matches('/');
    let base = if trimmed.is_empty() {
        DEFAULT_API_ORIGIN
    } else {
        trimmed
    };
    if base.is_empty() {
        return String::new();
    }
    if base.ends_with("/api/v1") {
        base.to_owned()
    } else {
        format!("{base}/api/v1")
    }
}

pub fn client_request_id() -> String {
    uuid_token()
}

pub(crate) fn uuid_token() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mixed = stamp ^ ((count as u128) << 64) ^ ((std::process::id() as u128) << 32);
    let a = (mixed & 0xffff_ffff) as u32;
    let b = ((mixed >> 32) & 0xffff) as u16;
    let c = (((mixed >> 48) & 0x0fff) as u16) | 0x4000;
    let d = (((mixed >> 60) & 0x3fff) as u16) | 0x8000;
    let e = ((mixed >> 74) & 0xffff_ffff_ffff) as u64;
    format!("{a:08x}-{b:04x}-{c:04x}-{d:04x}-{e:012x}")
}

fn parse_capabilities(data: &Value) -> Result<ShareCapabilities, ShareError> {
    let schema_version = req_u64(data, "schema_version")? as u32;
    if schema_version == 0 {
        return Err(ShareError::new(
            "invalid_contract",
            "capabilities.schema_version 非法。",
        ));
    }
    let access_modes = data["access_modes"]
        .as_array()
        .ok_or_else(|| ShareError::new("invalid_contract", "capabilities 缺少 access_modes。"))?
        .iter()
        .filter_map(Value::as_str)
        .filter_map(AccessMode::parse)
        .collect::<Vec<_>>();
    let allowed_artifacts = data["allowed_artifacts"]
        .as_array()
        .cloned()
        .ok_or_else(|| {
            ShareError::new("invalid_contract", "capabilities 缺少 allowed_artifacts。")
        })?
        .into_iter()
        .filter(|entry| {
            entry["type"]
                .as_str()
                .is_some_and(|kind| ARTIFACT_TYPES.contains(&kind))
                && entry["extensions"].is_array()
                && entry["mime_types"].is_array()
        })
        .collect::<Vec<_>>();
    let mut content_block_versions = BTreeMap::new();
    if let Some(versions) = data
        .get("content_block_versions")
        .and_then(Value::as_object)
    {
        for (key, value) in versions {
            if let Some(version) = value.as_u64().filter(|version| *version > 0) {
                content_block_versions.insert(key.clone(), version as u32);
            }
        }
    }
    Ok(ShareCapabilities {
        schema_version,
        access_modes,
        allowed_artifacts,
        content_block_versions,
        ttl_ms: req_u64(data, "ttl_ms")?,
        max_rows: req_u64(data, "max_rows")?,
        max_payload_bytes: req_u64(data, "max_payload_bytes")?,
        max_artifact_count: req_u64(data, "max_artifact_count")?,
        max_artifact_bytes: req_u64(data, "max_artifact_bytes")?,
        max_total_artifact_bytes: req_u64(data, "max_total_artifact_bytes")?,
    })
}

fn req_u64(data: &Value, key: &str) -> Result<u64, ShareError> {
    data.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| ShareError::new("invalid_contract", format!("响应缺少整数字段 {key}。")))
}

fn req_i64(data: &Value, key: &str) -> Result<i64, ShareError> {
    data.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| ShareError::new("invalid_contract", format!("响应缺少整数字段 {key}。")))
}

fn req_str<'a>(data: &'a Value, key: &str) -> Result<&'a str, ShareError> {
    data.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ShareError::new("invalid_contract", format!("响应缺少字段 {key}。")))
}

fn parse_access_mode(data: &Value, key: &str) -> Result<AccessMode, ShareError> {
    let value = req_str(data, key)?;
    AccessMode::parse(value)
        .ok_or_else(|| ShareError::new("invalid_contract", format!("未知 access_mode：{value}")))
}

fn parse_share_meta(data: &Value) -> Result<ShareMeta, ShareError> {
    Ok(ShareMeta {
        title: data["title"].as_str().unwrap_or_default().to_owned(),
        access_mode: parse_access_mode(data, "access_mode")?,
        created_at: req_i64(data, "created_at")?,
        expires_at: req_i64(data, "expires_at")?,
        share_id: data
            .get("share_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
    })
}

fn parse_share_record(data: &Value) -> Result<ShareRecord, ShareError> {
    Ok(ShareRecord {
        share_code: req_str(data, "share_code")?.to_owned(),
        share_url: req_str(data, "share_url")?.to_owned(),
        access_mode: parse_access_mode(data, "access_mode")?,
        expires_at: req_i64(data, "expires_at")?,
    })
}

fn parse_preparation(data: &Value) -> Result<SharePreparation, ShareError> {
    let preparation_id = req_str(data, "preparation_id")?.to_owned();
    let access_mode = parse_access_mode(data, "access_mode")?;
    let expires_at = req_i64(data, "expires_at")?;
    match data["status"].as_str().unwrap_or_default() {
        "preparing" => Ok(SharePreparation::Preparing {
            preparation_id,
            access_mode,
            expires_at,
        }),
        "confirmed" => Ok(SharePreparation::Confirmed {
            preparation_id,
            access_mode,
            expires_at,
            share: parse_share_record(&data["share"])?,
        }),
        other => Err(ShareError::new(
            "invalid_contract",
            format!("未知 preparation 状态：{other}"),
        )),
    }
}

fn parse_integrity(data: &Value) -> Result<ShareIntegrity, ShareError> {
    Ok(ShareIntegrity {
        projection_sha256: req_str(data, "projection_sha256")?.to_owned(),
        artifact_set_sha256: req_str(data, "artifact_set_sha256")?.to_owned(),
        content_blocks_sha256: data
            .get("content_blocks_sha256")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn decode_share_rows(raw_rows: &[Value]) -> (Vec<Value>, usize, Vec<String>) {
    let mut rows = Vec::new();
    let mut unsupported_count = 0usize;
    let mut unsupported_kinds = Vec::new();
    for row in raw_rows {
        let kind = row["kind"].as_str().unwrap_or("unknown");
        if PUBLIC_ROW_KINDS.contains(&kind) {
            rows.push(row.clone());
        } else {
            unsupported_count += 1;
            if !unsupported_kinds.iter().any(|existing| existing == kind) {
                unsupported_kinds.push(kind.to_owned());
            }
        }
    }
    (rows, unsupported_count, unsupported_kinds)
}

fn validate_schema_version(data: &Value) -> Result<u32, ShareError> {
    let version = req_u64(data, "schema_version")? as u32;
    if version > SHARE_SCHEMA_VERSION {
        return Err(ShareError::new(
            "unsupported_schema_version",
            "分享格式版本较新，请升级 NIBI 后再打开。",
        ));
    }
    Ok(version)
}

fn parse_preview(data: &Value) -> Result<SharePreview, ShareError> {
    let schema_version = validate_schema_version(data)?;
    let raw_rows = data["rows"]
        .as_array()
        .cloned()
        .ok_or_else(|| ShareError::new("invalid_contract", "预览响应缺少 rows。"))?;
    let artifacts = data["artifacts"]
        .as_array()
        .cloned()
        .ok_or_else(|| ShareError::new("invalid_contract", "预览响应缺少 artifacts。"))?;
    let content_blocks = data
        .get("content_blocks")
        .and_then(Value::as_array)
        .cloned();
    let integrity = parse_integrity(&data["integrity"])?;
    verify_integrity(&raw_rows, content_blocks.as_deref(), &artifacts, &integrity)?;
    let (rows, unsupported_row_count, unsupported_kinds) = decode_share_rows(&raw_rows);
    Ok(SharePreview {
        schema_version,
        share: parse_share_meta(&data["share"])?,
        rows,
        raw_rows,
        content_blocks,
        artifacts,
        integrity,
        unsupported_row_count,
        unsupported_kinds,
    })
}

fn parse_continuation(data: &Value) -> Result<ShareContinuation, ShareError> {
    let schema_version = validate_schema_version(data)?;
    let raw_rows = data["rows"]
        .as_array()
        .cloned()
        .ok_or_else(|| ShareError::new("invalid_contract", "导入响应缺少 rows。"))?;
    let artifacts = data["artifacts"]
        .as_array()
        .cloned()
        .ok_or_else(|| ShareError::new("invalid_contract", "导入响应缺少 artifacts。"))?;
    let content_blocks = data
        .get("content_blocks")
        .and_then(Value::as_array)
        .cloned();
    let integrity = parse_integrity(&data["integrity"])?;
    verify_integrity(&raw_rows, content_blocks.as_deref(), &artifacts, &integrity)?;
    let (rows, unsupported_row_count, unsupported_kinds) = decode_share_rows(&raw_rows);
    Ok(ShareContinuation {
        schema_version,
        import_grant_id: req_str(data, "import_grant_id")?.to_owned(),
        import_grant_expires_at: req_i64(data, "import_grant_expires_at")?,
        share: parse_share_meta(&data["share"])?,
        rows,
        raw_rows,
        content_blocks,
        artifacts,
        integrity,
        unsupported_row_count,
        unsupported_kinds,
    })
}

// ── 公开投影 ──────────────────────────────────────────────────────────────

pub trait ArtifactBytesReader {
    fn read_attachment(
        &mut self,
        row: &Value,
        attachment: &Value,
        index: usize,
    ) -> Result<Vec<u8>, String>;

    fn read_artifact(&mut self, row: &Value) -> Result<Vec<u8>, String>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShareDescriptorWithBytes {
    pub descriptor: Value,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PublicProjection {
    pub rows: Vec<Value>,
    pub content_blocks: Option<Vec<Value>>,
    pub artifacts: Vec<Value>,
    pub artifact_payloads: Vec<ShareDescriptorWithBytes>,
    pub selected_product_turn_ids: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn available_product_turns(rows: &[Value]) -> Vec<String> {
    let mut turns = Vec::new();
    for row in rows {
        if row["kind"].as_str() != Some("turnHeader") {
            continue;
        }
        if row["state"].as_str() == Some("running") {
            continue;
        }
        if let Some(turn_id) = row["productTurnId"].as_str()
            && !turns.iter().any(|existing| existing == turn_id)
        {
            turns.push(turn_id.to_owned());
        }
    }
    turns
}

fn allocate_ids<'a>(
    values: impl IntoIterator<Item = &'a str>,
    prefix: &str,
) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for value in values {
        if !map.contains_key(value) {
            let id = format!("{prefix}-{}", map.len() + 1);
            map.insert(value.to_owned(), id);
        }
    }
    map
}

fn mapped_id(
    map: &BTreeMap<String, String>,
    source: &str,
    label: &str,
) -> Result<String, ShareError> {
    map.get(source).cloned().ok_or_else(|| {
        ShareError::new(
            "invalid_conversation",
            format!("会话 {label} 引用超出分享范围：{source}"),
        )
    })
}

#[derive(Debug, Clone)]
struct PublicArtifactRef {
    artifact_id: String,
    logical_key: String,
    reference: String,
}

pub fn build_public_projection(
    raw_rows: &[Value],
    selected_product_turn_ids: &[String],
    reader: &mut dyn ArtifactBytesReader,
    limits: &SharePublishLimits,
) -> Result<PublicProjection, ShareError> {
    if selected_product_turn_ids.is_empty() {
        return Err(ShareError::new(
            "invalid_conversation",
            "至少选择一个已完成的轮次。",
        ));
    }
    let mut selected_unique = Vec::new();
    for id in selected_product_turn_ids {
        let id = id.trim();
        if id.is_empty() {
            return Err(ShareError::new(
                "invalid_conversation",
                "轮次标识不能为空。",
            ));
        }
        if !selected_unique.iter().any(|existing| existing == id) {
            selected_unique.push(id.to_owned());
        }
    }
    let product_turn_ids = allocate_ids(
        selected_unique.iter().map(String::as_str),
        "share-product-turn",
    );

    let mut selected_rows: Vec<Value> = Vec::new();
    for row in raw_rows {
        let Some(product_turn_id) = row["productTurnId"].as_str() else {
            return Err(ShareError::new(
                "invalid_conversation",
                "会话行缺少 productTurnId，无法生成公开投影。",
            ));
        };
        if !product_turn_ids.contains_key(product_turn_id) {
            continue;
        }
        let kind = row["kind"].as_str().unwrap_or_default();
        if kind == "subagent" || kind == "hookInvocation" {
            continue;
        }
        if !PUBLIC_ROW_KINDS.contains(&kind) {
            continue;
        }
        assert_row_terminal(row)?;
        selected_rows.push(row.clone());
    }
    if selected_rows.is_empty() {
        return Err(ShareError::new(
            "invalid_conversation",
            "所选轮次没有可分享的内容。",
        ));
    }
    if selected_rows.len() > limits.max_rows {
        return Err(ShareError::new("limit_exceeded", "分享内容行数超过上限。"));
    }

    let turn_ids = allocate_ids(
        selected_rows
            .iter()
            .filter_map(|row| row["turnId"].as_str()),
        "share-turn",
    );
    let entity_ids = allocate_ids(
        selected_rows
            .iter()
            .filter_map(|row| row["entityId"].as_str()),
        "share-entity",
    );
    let tool_ids = allocate_ids(
        selected_rows
            .iter()
            .filter(|row| row["kind"].as_str() == Some("toolCall"))
            .filter_map(|row| row["toolCallId"].as_str()),
        "share-tool-call",
    );

    let mut artifact_descriptors: Vec<Value> = Vec::new();
    let mut artifact_payloads: Vec<ShareDescriptorWithBytes> = Vec::new();
    let mut attachment_refs: BTreeMap<String, PublicArtifactRef> = BTreeMap::new();
    let mut artifact_row_refs: BTreeMap<String, PublicArtifactRef> = BTreeMap::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut total_artifact_bytes = 0u64;
    let mut next_artifact_number = 1usize;
    let mut next_key_number = 1usize;

    for row in &selected_rows {
        match row["kind"].as_str().unwrap_or_default() {
            "artifact" => {
                let local_version = row["artifactVersionId"].as_str().unwrap_or_default();
                if artifact_row_refs.contains_key(local_version) {
                    continue;
                }
                let local_key = row["logicalArtifactKey"].as_str().unwrap_or_default();
                let bytes = reader
                    .read_artifact(row)
                    .map_err(|error| ShareError::new("invalid_conversation", error))?;
                let sha = sha256_hex(&bytes);
                if let Some(declared_sha) = row["sha256"].as_str()
                    && !declared_sha.is_empty()
                    && declared_sha != sha
                {
                    return Err(ShareError::new(
                        "invalid_conversation",
                        format!("产物内容在分享前发生变化：{local_version}"),
                    ));
                }
                if let Some(size) = row["sizeBytes"].as_u64()
                    && size != bytes.len() as u64
                {
                    return Err(ShareError::new(
                        "invalid_conversation",
                        format!("产物体积在分享前发生变化：{local_version}"),
                    ));
                }
                let display_name = row["displayName"]
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or("artifact");
                let mime = row["mimeType"]
                    .as_str()
                    .unwrap_or("application/octet-stream");
                let extension = artifact_extension(display_name, Some(mime));
                let artifact_type = row["artifactType"]
                    .as_str()
                    .filter(|value| ARTIFACT_TYPES.contains(value))
                    .map(str::to_owned)
                    .unwrap_or_else(|| artifact_type_for(&extension, Some(mime)));
                let public_id = format!("share-artifact-{next_artifact_number}");
                next_artifact_number += 1;
                let public_key = format!("share-artifact-key-{next_key_number}");
                next_key_number += 1;
                let public_ref = format!("nibi-artifact://share/{public_id}");
                let public_ref_info = PublicArtifactRef {
                    artifact_id: public_id.clone(),
                    logical_key: public_key.clone(),
                    reference: public_ref.clone(),
                };
                let producer = mapped_id(
                    &product_turn_ids,
                    row["productTurnId"].as_str().unwrap_or_default(),
                    "product turn",
                )?;
                let descriptor = json!({
                    "artifact_id": public_id,
                    "logical_artifact_key": public_key,
                    "producer_product_turn_id": producer,
                    "artifact_version": 1,
                    "state": "current",
                    "ref": public_ref,
                    "artifact_type": artifact_type,
                    "display_name": display_name,
                    "extension": extension,
                    "mime_type": mime,
                    "size_bytes": bytes.len() as u64,
                    "sha256": sha,
                });
                let _ = local_key;
                artifact_payloads.push(ShareDescriptorWithBytes {
                    descriptor: descriptor.clone(),
                    bytes,
                });
                artifact_descriptors.push(descriptor);
                artifact_row_refs.insert(local_version.to_owned(), public_ref_info);
            }
            "userInput" => {
                if let Some(attachments) = row["attachments"].as_array() {
                    for (attachment_index, attachment) in attachments.iter().enumerate() {
                        let Some(local_ref) = attachment["ref"].as_str() else {
                            continue;
                        };
                        if attachment_refs.contains_key(local_ref) {
                            continue;
                        }
                        let bytes = reader
                            .read_attachment(row, attachment, attachment_index)
                            .map_err(|error| ShareError::new("invalid_conversation", error))?;
                        let sha = sha256_hex(&bytes);
                        let display_name = attachment["fileName"]
                            .as_str()
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                            .unwrap_or("attachment");
                        let mime = attachment["mime"]
                            .as_str()
                            .unwrap_or("application/octet-stream");
                        let extension = artifact_extension(display_name, Some(mime));
                        let artifact_type = artifact_type_for(&extension, Some(mime));
                        let public_id = format!("share-artifact-{next_artifact_number}");
                        next_artifact_number += 1;
                        let public_key = format!("share-artifact-key-{next_key_number}");
                        next_key_number += 1;
                        let public_ref = format!("nibi-artifact://share/{public_id}");
                        let public_ref_info = PublicArtifactRef {
                            artifact_id: public_id.clone(),
                            logical_key: public_key.clone(),
                            reference: public_ref.clone(),
                        };
                        let producer = mapped_id(
                            &product_turn_ids,
                            row["productTurnId"].as_str().unwrap_or_default(),
                            "product turn",
                        )?;
                        let descriptor = json!({
                            "artifact_id": public_id,
                            "logical_artifact_key": public_key,
                            "producer_product_turn_id": producer,
                            "artifact_version": 1,
                            "state": "current",
                            "ref": public_ref,
                            "artifact_type": artifact_type,
                            "display_name": display_name,
                            "extension": extension,
                            "mime_type": mime,
                            "size_bytes": bytes.len() as u64,
                            "sha256": sha,
                        });
                        artifact_payloads.push(ShareDescriptorWithBytes {
                            descriptor: descriptor.clone(),
                            bytes,
                        });
                        artifact_descriptors.push(descriptor);
                        attachment_refs.insert(local_ref.to_owned(), public_ref_info);
                    }
                }
            }
            _ => {}
        }
    }

    if artifact_descriptors.len() > limits.max_artifact_count {
        return Err(ShareError::new("limit_exceeded", "分享产物数量超过上限。"));
    }
    for item in &artifact_payloads {
        let size = item.bytes.len() as u64;
        if size > limits.max_artifact_bytes {
            return Err(ShareError::new(
                "limit_exceeded",
                "单个分享产物体积超过上限。",
            ));
        }
        total_artifact_bytes = total_artifact_bytes.saturating_add(size);
    }
    if total_artifact_bytes > limits.max_total_artifact_bytes {
        return Err(ShareError::new(
            "limit_exceeded",
            "分享产物总体积超过上限。",
        ));
    }

    let mut projected_rows: Vec<Value> = Vec::with_capacity(selected_rows.len());
    for (index, row) in selected_rows.iter().enumerate() {
        let projected = project_row(
            row,
            index,
            &product_turn_ids,
            &turn_ids,
            &entity_ids,
            &tool_ids,
            &artifact_row_refs,
            &attachment_refs,
            &mut warnings,
        )?;
        projected_rows.push(projected);
    }
    if projected_rows.is_empty() {
        return Err(ShareError::new(
            "invalid_conversation",
            "分享投影不能为空。",
        ));
    }
    let payload_size = serde_json::to_vec(&projected_rows)
        .map(|bytes| bytes.len())
        .unwrap_or(0);
    if payload_size > limits.max_payload_bytes {
        return Err(ShareError::new("limit_exceeded", "分享正文载荷超过上限。"));
    }
    Ok(PublicProjection {
        rows: projected_rows,
        content_blocks: None,
        artifacts: artifact_descriptors,
        artifact_payloads,
        selected_product_turn_ids: selected_unique,
        warnings,
    })
}

fn assert_row_terminal(row: &Value) -> Result<(), ShareError> {
    let kind = row["kind"].as_str().unwrap_or_default();
    match kind {
        "turnHeader" if row["state"].as_str() == Some("running") => Err(ShareError::new(
            "invalid_conversation",
            "运行中的轮次不能分享。",
        )),
        "assistantText" | "reasoning" if matches!(row["state"].as_str(), Some("streaming")) => Err(
            ShareError::new("invalid_conversation", "流式回复尚未完成，不能分享。"),
        ),
        "toolCall"
            if matches!(
                row["status"].as_str(),
                Some("inputStreaming" | "pendingApproval" | "running")
            ) =>
        {
            Err(ShareError::new(
                "invalid_conversation",
                "活跃工具调用不能分享。",
            ))
        }
        "timelineMarker" => {
            let marker_type = row["marker"]["type"].as_str().unwrap_or_default();
            if matches!(
                marker_type,
                "forkNotice" | "forkCreated" | "checkpointRestored"
            ) {
                return Err(ShareError::new(
                    "invalid_conversation",
                    "时间线中的分叉/检查点引用不在分享范围内。",
                ));
            }
            if marker_type == "compact" && row["marker"]["status"].as_str() == Some("running") {
                return Err(ShareError::new(
                    "invalid_conversation",
                    "压缩尚未完成，不能分享。",
                ));
            }
            if marker_type == "goalVerify" && row["marker"]["outcome"].as_str() == Some("running") {
                return Err(ShareError::new(
                    "invalid_conversation",
                    "目标验证尚未完成，不能分享。",
                ));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

#[allow(clippy::too_many_arguments)]
fn project_row(
    row: &Value,
    index: usize,
    product_turn_ids: &BTreeMap<String, String>,
    turn_ids: &BTreeMap<String, String>,
    entity_ids: &BTreeMap<String, String>,
    tool_ids: &BTreeMap<String, String>,
    artifact_row_refs: &BTreeMap<String, PublicArtifactRef>,
    attachment_refs: &BTreeMap<String, PublicArtifactRef>,
    warnings: &mut Vec<String>,
) -> Result<Value, ShareError> {
    let kind = row["kind"].as_str().unwrap_or_default();
    let product_turn = mapped_id(
        product_turn_ids,
        row["productTurnId"].as_str().unwrap_or_default(),
        "product turn",
    )?;
    let turn = mapped_id(turn_ids, row["turnId"].as_str().unwrap_or_default(), "turn")?;
    let mut base = Map::new();
    base.insert("rowId".to_owned(), json!(index + 1));
    base.insert("turnId".to_owned(), json!(turn));
    if let Some(entity) = row["entityId"].as_str() {
        base.insert(
            "entityId".to_owned(),
            json!(mapped_id(entity_ids, entity, "entity")?),
        );
    }
    base.insert("productTurnId".to_owned(), json!(product_turn));
    if row["visibility"].as_str() == Some("visible") {
        base.insert("visibility".to_owned(), json!("visible"));
    }
    base.insert("createdAt".to_owned(), row["createdAt"].clone());
    base.insert("createdAtSeq".to_owned(), row["createdAtSeq"].clone());

    let mut object = base;
    match kind {
        "turnHeader" => {
            object.insert("kind".to_owned(), json!("turnHeader"));
            copy_optional(row, &mut object, "origin");
            copy_optional(row, &mut object, "executionKind");
            object.insert("state".to_owned(), row["state"].clone());
            object.insert("startedAt".to_owned(), row["startedAt"].clone());
            for key in [
                "endedAt",
                "activeMs",
                "outputTokens",
                "modelDurationMs",
                "toolDurationMs",
                "otherDurationMs",
                "fileChanges",
            ] {
                copy_optional(row, &mut object, key);
            }
            if let Some(segments) = row["workSegments"].as_array() {
                let mut mapped = Vec::new();
                for segment in segments {
                    let mut item = Map::new();
                    if let Some(id) = segment["segmentId"].as_str() {
                        item.insert("segmentId".to_owned(), json!(id));
                    }
                    if let Some(trigger) = segment["triggerEntityId"].as_str() {
                        item.insert(
                            "triggerEntityId".to_owned(),
                            json!(mapped_id(entity_ids, trigger, "work segment entity")?),
                        );
                    }
                    item.insert("startedAt".to_owned(), segment["startedAt"].clone());
                    if let Some(ended) = segment.get("endedAt") {
                        item.insert("endedAt".to_owned(), ended.clone());
                    }
                    if let Some(active) = segment.get("activeMs") {
                        item.insert("activeMs".to_owned(), active.clone());
                    }
                    mapped.push(Value::Object(item));
                }
                object.insert("workSegments".to_owned(), Value::Array(mapped));
            }
        }
        "userInput" => {
            object.insert("kind".to_owned(), json!("userInput"));
            let text = row["text"].as_str().unwrap_or_default();
            ensure_public_text(text)?;
            object.insert("text".to_owned(), json!(text));
            object.insert(
                "origin".to_owned(),
                json!(row["origin"].as_str().unwrap_or("realUser")),
            );
            if let Some(meta) = row.get("originMeta").and_then(Value::as_object) {
                let mut mapped = Map::new();
                for key in ["backgroundSource", "senderLabel"] {
                    if let Some(value) = meta.get(key) {
                        mapped.insert(key.to_owned(), value.clone());
                    }
                }
                if !mapped.is_empty() {
                    object.insert("originMeta".to_owned(), Value::Object(mapped));
                }
            }
            if row["guided"].as_bool() == Some(true) {
                object.insert("guided".to_owned(), json!(true));
            }
            if let Some(attachments) = row["attachments"].as_array() {
                let mut mapped = Vec::new();
                for attachment in attachments {
                    let Some(reference) = attachment["ref"].as_str() else {
                        continue;
                    };
                    let Some(public_ref) = attachment_refs.get(reference) else {
                        continue;
                    };
                    let mut item = Map::new();
                    item.insert("ref".to_owned(), json!(public_ref.reference));
                    for key in ["fileName", "mime", "bytes"] {
                        if let Some(value) = attachment.get(key) {
                            item.insert(key.to_owned(), value.clone());
                        }
                    }
                    mapped.push(Value::Object(item));
                }
                if !mapped.is_empty() {
                    object.insert("attachments".to_owned(), Value::Array(mapped));
                }
            }
        }
        "assistantText" => {
            object.insert("kind".to_owned(), json!("assistantText"));
            let text = row["text"].as_str().unwrap_or_default();
            ensure_public_text(text)?;
            object.insert("text".to_owned(), json!(text));
            object.insert("state".to_owned(), row["state"].clone());
            copy_optional(row, &mut object, "model");
        }
        "reasoning" => {
            object.insert("kind".to_owned(), json!("reasoning"));
            let text = row["text"].as_str().unwrap_or_default();
            ensure_public_text(text)?;
            object.insert("text".to_owned(), json!(text));
            object.insert("state".to_owned(), row["state"].clone());
            copy_optional(row, &mut object, "durationMs");
        }
        "toolCall" => {
            object.insert("kind".to_owned(), json!("toolCall"));
            object.insert(
                "toolCallId".to_owned(),
                json!(mapped_id(
                    tool_ids,
                    row["toolCallId"].as_str().unwrap_or_default(),
                    "tool call"
                )?),
            );
            object.insert("toolName".to_owned(), row["toolName"].clone());
            object.insert("status".to_owned(), row["status"].clone());
            let input_text = row["inputText"].as_str().unwrap_or_default();
            ensure_public_text(input_text)?;
            object.insert("inputText".to_owned(), json!(input_text));
            if let Some(input) = row.get("input") {
                ensure_public_value(input)?;
                object.insert("input".to_owned(), input.clone());
            }
            if let Some(output) = row.get("output") {
                let text = output["text"].as_str().unwrap_or_default();
                ensure_public_text(text)?;
                object.insert("output".to_owned(), json!({"text": text}));
            }
            // 工具展示装饰载荷（含内联图片/本地路径/插件 UI）不进入公开投影。
            if row.get("display").is_some() {
                warnings.push("tool_display_omitted".to_owned());
            }
            if let Some(error) = row.get("error").and_then(Value::as_object) {
                let mut item = Map::new();
                for key in ["code", "message"] {
                    if let Some(value) = error.get(key) {
                        item.insert(key.to_owned(), value.clone());
                    }
                }
                object.insert("error".to_owned(), Value::Object(item));
            }
            if row["backgrounded"].as_bool() == Some(true) {
                object.insert("backgrounded".to_owned(), json!(true));
            }
            for key in ["startedAt", "endedAt"] {
                copy_optional(row, &mut object, key);
            }
        }
        "artifact" => {
            let local_version = row["artifactVersionId"].as_str().unwrap_or_default();
            let public_ref = artifact_row_refs.get(local_version).ok_or_else(|| {
                ShareError::new("invalid_conversation", "产物引用不在公开投影中。")
            })?;
            object.insert("kind".to_owned(), json!("artifact"));
            object.insert(
                "artifactVersionId".to_owned(),
                json!(public_ref.artifact_id),
            );
            object.insert(
                "logicalArtifactKey".to_owned(),
                json!(public_ref.logical_key),
            );
            object.insert("displayName".to_owned(), row["displayName"].clone());
            let mime = row["mimeType"]
                .as_str()
                .unwrap_or("application/octet-stream");
            let display_name = row["displayName"].as_str().unwrap_or("artifact");
            let extension = artifact_extension(display_name, Some(mime));
            let artifact_type = row["artifactType"]
                .as_str()
                .filter(|value| ARTIFACT_TYPES.contains(value))
                .map(str::to_owned)
                .unwrap_or_else(|| artifact_type_for(&extension, Some(mime)));
            object.insert("artifactType".to_owned(), json!(artifact_type));
            object.insert("mimeType".to_owned(), json!(mime));
            object.insert(
                "sizeBytes".to_owned(),
                json!(row["sizeBytes"].as_u64().unwrap_or(0)),
            );
            object.insert(
                "sha256".to_owned(),
                json!(row["sha256"].as_str().unwrap_or_default()),
            );
            object.insert("ref".to_owned(), json!(public_ref.reference));
            object.insert("state".to_owned(), json!("current"));
        }
        "timelineMarker" => {
            object.insert("kind".to_owned(), json!("timelineMarker"));
            copy_optional(row, &mut object, "lane");
            let marker = &row["marker"];
            let marker_type = marker["type"].as_str().unwrap_or_default();
            let mut projected = Map::new();
            projected.insert("type".to_owned(), json!(marker_type));
            match marker_type {
                "compact" => {
                    for key in ["origin", "status", "tokensBefore", "tokensAfter"] {
                        if let Some(value) = marker.get(key) {
                            projected.insert(key.to_owned(), value.clone());
                        }
                    }
                }
                "modelChange" | "goalSet" | "goalVerify" | "retryNotice" => {
                    for (key, value) in marker.as_object().into_iter().flatten() {
                        if key == "type" {
                            continue;
                        }
                        projected.insert(key.clone(), value.clone());
                    }
                }
                "worktreeCreated" => {
                    for key in ["path", "sha", "ref", "output"] {
                        if let Some(value) = marker.get(key) {
                            projected.insert(key.to_owned(), value.clone());
                        }
                    }
                }
                _ => {
                    return Err(ShareError::new(
                        "invalid_conversation",
                        format!("不支持的时间线标记：{marker_type}"),
                    ));
                }
            }
            object.insert("marker".to_owned(), Value::Object(projected));
        }
        _ => {
            return Err(ShareError::new(
                "invalid_conversation",
                format!("不支持的会话行类型：{kind}"),
            ));
        }
    }
    Ok(Value::Object(object))
}

fn copy_optional(source: &Value, target: &mut Map<String, Value>, key: &str) {
    if let Some(value) = source.get(key)
        && !value.is_null()
    {
        target.insert(key.to_owned(), value.clone());
    }
}

fn ensure_public_text(text: &str) -> Result<(), ShareError> {
    let lower = text.trim_start().to_ascii_lowercase();
    if lower.starts_with("data:") || lower.starts_with("file:") || lower.starts_with("javascript:")
    {
        return Err(ShareError::new(
            "unsafe_structure",
            "分享内容包含本地引用或数据 URI。",
        ));
    }
    Ok(())
}

fn ensure_public_value(value: &Value) -> Result<(), ShareError> {
    match value {
        Value::String(text) => ensure_public_text(text),
        Value::Array(items) => {
            for item in items {
                ensure_public_value(item)?;
            }
            Ok(())
        }
        Value::Object(object) => {
            for (key, item) in object {
                if matches!(key.as_str(), "__proto__" | "prototype" | "constructor") {
                    return Err(ShareError::new(
                        "unsafe_structure",
                        "分享内容包含不安全字段。",
                    ));
                }
                ensure_public_value(item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn artifact_extension(display_name: &str, mime: Option<&str>) -> String {
    if let Some((_, extension)) = display_name.rsplit_once('.') {
        let extension = extension
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase();
        if !extension.is_empty() && extension.len() <= 16 {
            return extension;
        }
    }
    match mime.unwrap_or_default() {
        "application/pdf" => "pdf".to_owned(),
        "image/png" => "png".to_owned(),
        "image/jpeg" => "jpg".to_owned(),
        "image/webp" => "webp".to_owned(),
        "text/markdown" => "md".to_owned(),
        "text/html" => "html".to_owned(),
        "text/plain" => "txt".to_owned(),
        _ => "bin".to_owned(),
    }
}

fn artifact_type_for(extension: &str, mime: Option<&str>) -> String {
    let mime = mime.unwrap_or_default();
    if matches!(extension, "pdf") || mime == "application/pdf" {
        "pdf".to_owned()
    } else if matches!(extension, "pptx") {
        "pptx".to_owned()
    } else if matches!(extension, "docx") {
        "docx".to_owned()
    } else if matches!(extension, "xlsx") {
        "xlsx".to_owned()
    } else if matches!(
        extension,
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg"
    ) || mime.starts_with("image/")
    {
        "image".to_owned()
    } else if matches!(extension, "html" | "htm") || mime.starts_with("text/html") {
        "html".to_owned()
    } else if matches!(extension, "md" | "markdown") {
        "md".to_owned()
    } else {
        "text".to_owned()
    }
}

pub fn build_confirm_request(
    projection: &PublicProjection,
    limits: &SharePublishLimits,
    accepted_at: i64,
) -> Result<Value, ShareError> {
    let integrity = json!({
        "projection_sha256": projection_sha256(&projection.rows),
        "artifact_set_sha256": artifact_set_sha256(&projection.artifacts),
    });
    let confirm = json!({
        "selected_product_turn_ids": projection.selected_product_turn_ids,
        "projection": {
            "rows": projection.rows,
        },
        "integrity": integrity,
        "disclosure_confirmation": {
            "version": 1,
            "accepted_at": accepted_at,
            "acknowledged_no_secret_detection": true,
        },
    });
    let size = serde_json::to_vec(&confirm)
        .map(|bytes| bytes.len())
        .unwrap_or(0);
    if size > limits.max_payload_bytes {
        return Err(ShareError::new("limit_exceeded", "分享确认载荷超过上限。"));
    }
    Ok(confirm)
}

pub fn publish_projection(
    api: &ShareApi<'_>,
    title: &str,
    access_mode: AccessMode,
    projection: &PublicProjection,
    limits: &SharePublishLimits,
    accepted_at: i64,
) -> Result<ShareRecord, ShareError> {
    publish_projection_with_progress(
        api,
        title,
        access_mode,
        projection,
        limits,
        accepted_at,
        &mut |_| {},
    )
}

/// 同 [`publish_projection`]，但把准备/上传/确认阶段通过回调反馈给 UI（上传进度）。
pub fn publish_projection_with_progress(
    api: &ShareApi<'_>,
    title: &str,
    access_mode: AccessMode,
    projection: &PublicProjection,
    limits: &SharePublishLimits,
    accepted_at: i64,
    progress: &mut dyn FnMut(&str),
) -> Result<ShareRecord, ShareError> {
    let title = title.trim();
    if title.is_empty() {
        return Err(ShareError::new("invalid_contract", "分享标题不能为空。"));
    }
    progress("正在读取分享能力…");
    let capabilities = api.capabilities()?;
    if !capabilities.access_modes.contains(&access_mode) {
        return Err(ShareError::new(
            "feature_disabled",
            "当前服务端不支持所选分享权限模式。",
        ));
    }
    progress("正在创建分享上传会话…");
    let confirm_request = build_confirm_request(projection, limits, accepted_at)?;
    let payload_sha256 = sha256_json(&confirm_request);
    let preparation = api.prepare(
        &client_request_id(),
        title,
        access_mode,
        &payload_sha256,
        projection.artifact_payloads.len(),
    )?;
    let preparation_id = preparation.preparation_id().to_owned();
    if let SharePreparation::Confirmed { share, .. } = preparation {
        return Ok(share);
    }
    let total = projection.artifact_payloads.len();
    for (index, item) in projection.artifact_payloads.iter().enumerate() {
        progress(&format!("正在上传产物 {}/{}…", index + 1, total));
        let size = item.bytes.len() as u64;
        let timeout = 30 + size.div_ceil(128 * 1024);
        api.upload_artifact(&preparation_id, &item.descriptor, &item.bytes, timeout)?;
    }
    progress("正在确认发布…");
    api.confirm(&preparation_id, &confirm_request)
}

// ── 分享导入（.nibi-share） ────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedShareEntry {
    pub share_id: String,
    pub share_code: String,
    pub session_id: String,
    pub share_url: String,
    pub imported_at: i64,
}

#[derive(Debug, Clone)]
pub struct StagedShareImport {
    pub share_id: String,
    pub share_code: String,
    pub context_id: String,
    pub share_url: String,
    pub title: String,
    pub markdown: String,
    pub markdown_sha256: String,
    pub format_version: u32,
    pub rows: Vec<Value>,
    pub raw_rows: Vec<Value>,
    pub artifacts: Vec<Value>,
    pub integrity: ShareIntegrity,
    pub unsupported_row_count: usize,
    pub unsupported_kinds: Vec<String>,
    pub directory: PathBuf,
}

impl StagedShareImport {
    pub fn marker_path(&self) -> PathBuf {
        self.directory.join(SHARE_IMPORT_MARKER)
    }

    pub fn legacy_create_params(&self, workspace_path: &str, session_id: &str) -> Value {
        self.import_create_params(workspace_path, session_id, true)
    }

    /// 旧桌面导入会话的 `session/create` 参数：标题带来源前缀（zh/en 两套）、完整 provenance
    /// （contextId / markdownSha256 / installedArtifacts）与 canonical `shareUrl`（`/cn/share/<code>`）。
    pub fn import_create_params(&self, workspace_path: &str, session_id: &str, zh: bool) -> Value {
        let prefix = if zh {
            "来自分享："
        } else {
            "From Share: "
        };
        let installed: Vec<Value> = self
            .artifacts
            .iter()
            .filter_map(|artifact| {
                let artifact_id = artifact["artifact_id"].as_str()?;
                let relative = artifact["workspaceRelativePath"].as_str()?;
                Some(json!({
                    "artifactId": artifact_id,
                    "workspaceRelativePath": relative,
                }))
            })
            .collect();
        let mut params = json!({
            "sessionId": session_id,
            "workspace": {"workspacePath": workspace_path},
            "importedHistory": {
                "source": "sharedContext",
                "title": format!("{prefix}{}", self.title),
                "markdown": self.markdown,
                "provenance": {
                    "shareId": self.share_id,
                    "contextId": self.context_id,
                    "shareUrl": self.share_url,
                    "status": "pending",
                    "projectionSha256": self.integrity.projection_sha256,
                    "artifactSetSha256": self.integrity.artifact_set_sha256,
                    "formatterVersion": SHARE_CONTEXT_FORMATTER_VERSION,
                    "markdownSha256": self.markdown_sha256,
                    "installedArtifacts": installed,
                }
            }
        });
        if session_id.trim().is_empty()
            && let Some(object) = params.as_object_mut()
        {
            object.remove("sessionId");
        }
        params
    }
}

pub fn localize_share_url(share_url: &str, zh: bool) -> String {
    let Some(scheme_end) = share_url.find("://") else {
        return share_url.to_owned();
    };
    let after_scheme = &share_url[scheme_end + 3..];
    let Some(path_start) = after_scheme.find('/') else {
        return share_url.to_owned();
    };
    let origin = &share_url[..scheme_end + 3 + path_start];
    let path = &after_scheme[path_start..];
    let trimmed = path.trim_end_matches('/');
    let code = if let Some(rest) = trimmed.strip_prefix("/cn/share/") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("/share/") {
        rest
    } else {
        return share_url.to_owned();
    };
    if code.is_empty() || code.contains('/') {
        return share_url.to_owned();
    }
    if zh {
        format!("{origin}/cn/share/{code}")
    } else {
        format!("{origin}/share/{code}")
    }
}

pub fn valid_share_code(code: &str) -> bool {
    let len = code.chars().count();
    (1..=512).contains(&len)
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'~' | b'-'))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledShareArtifact {
    pub artifact_id: String,
    pub workspace_relative_path: String,
    pub display_name: String,
    pub mime_type: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedContextDocument {
    pub markdown: String,
    pub markdown_sha256: String,
    pub unsupported_kinds: Vec<String>,
}

fn fenced_block(value: &str) -> String {
    let fence = if value.contains("```") { "````" } else { "```" };
    format!("{fence}\n{value}\n{fence}")
}

/// 对齐旧桌面 `sharedContextFormatter.ts` 的 `formatSharedContextV1`：分享上下文正文（模型侧）的
/// 唯一格式来源；未知 row kind 不阻断导入但记入 `unsupported_kinds`，`subagent`/`hookInvocation`
/// 与缺失安装产物属于契约错误。
pub fn format_shared_context_v1(
    share_title: &str,
    rows: &[Value],
    installed: &[InstalledShareArtifact],
) -> Result<SharedContextDocument, ShareError> {
    let by_id: BTreeMap<&str, &InstalledShareArtifact> = installed
        .iter()
        .map(|artifact| (artifact.artifact_id.as_str(), artifact))
        .collect();
    let mut sections: Vec<String> = vec![format!("# Shared conversation: {share_title}")];
    let mut unsupported: BTreeSet<String> = BTreeSet::new();
    for row in rows {
        let kind = row["kind"].as_str().unwrap_or_default();
        match kind {
            "turnHeader" => {}
            "userInput" => {
                let text = row["text"].as_str().unwrap_or_default();
                let mut attachment_lines: Vec<String> = Vec::new();
                if let Some(attachments) = row["attachments"].as_array() {
                    for attachment in attachments {
                        let reference = attachment["ref"].as_str().unwrap_or_default();
                        let artifact_id = reference.strip_prefix("nibi-artifact://share/");
                        if let Some(artifact) = artifact_id.and_then(|id| by_id.get(id).copied()) {
                            attachment_lines.push(format!("- {}", artifact.display_name));
                            attachment_lines
                                .push(format!("  - Path: {}", artifact.workspace_relative_path));
                            attachment_lines.push(format!("  - MIME: {}", artifact.mime_type));
                            attachment_lines.push(format!("  - SHA-256: {}", artifact.sha256));
                        }
                    }
                }
                let mut section = format!("## User\n\n{text}");
                if !attachment_lines.is_empty() {
                    section.push_str(&format!(
                        "\n\n### Attachments\n\n{}",
                        attachment_lines.join("\n")
                    ));
                }
                sections.push(section);
            }
            "assistantText" => sections.push(format!(
                "## Assistant\n\n{}",
                row["text"].as_str().unwrap_or_default()
            )),
            "reasoning" => sections.push(format!(
                "## Reasoning\n\n{}",
                row["text"].as_str().unwrap_or_default()
            )),
            "toolCall" => {
                let tool_name = row["toolName"].as_str().unwrap_or("tool");
                let input = row["inputText"].as_str().unwrap_or_default();
                let mut section = format!(
                    "## Tool: {tool_name}\n\n### Input\n\n{}",
                    fenced_block(input)
                );
                if let Some(output) = row["output"]["text"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                {
                    section.push_str(&format!("\n\n### Output\n\n{}", fenced_block(output)));
                }
                sections.push(section);
            }
            "timelineMarker" => {
                let marker = row.get("marker").cloned().unwrap_or(Value::Null);
                sections.push(format!(
                    "## Timeline\n\n{}",
                    fenced_block(
                        &serde_json::to_string(&marker).unwrap_or_else(|_| "null".to_owned())
                    )
                ));
            }
            "artifact" => {
                let artifact_version = row["artifactVersionId"].as_str().unwrap_or_default();
                let Some(artifact) = by_id.get(artifact_version).copied() else {
                    return Err(ShareError::new(
                        "invalid_contract",
                        "Shared context artifact was not installed",
                    ));
                };
                sections.push(
                    [
                        format!("## Artifact: {}", artifact.display_name),
                        format!("- Path: {}", artifact.workspace_relative_path),
                        format!("- MIME: {}", artifact.mime_type),
                        format!("- SHA-256: {}", artifact.sha256),
                    ]
                    .join("\n"),
                );
            }
            "subagent" | "hookInvocation" => {
                return Err(ShareError::new(
                    "invalid_contract",
                    format!("Unsupported shared context row: {kind}"),
                ));
            }
            other => {
                unsupported.insert(other.to_owned());
            }
        }
    }
    let markdown = format!("{}\n", sections.join("\n\n"));
    let markdown_sha256 = sha256_hex(markdown.as_bytes());
    Ok(SharedContextDocument {
        markdown,
        markdown_sha256,
        unsupported_kinds: unsupported.into_iter().collect(),
    })
}

fn installed_from_artifact_values(artifacts: &[Value]) -> Vec<InstalledShareArtifact> {
    artifacts
        .iter()
        .filter_map(|artifact| {
            let artifact_id = artifact["artifact_id"]
                .as_str()
                .or_else(|| artifact["artifactId"].as_str())?
                .to_owned();
            Some(InstalledShareArtifact {
                artifact_id,
                workspace_relative_path: artifact["workspaceRelativePath"]
                    .as_str()
                    .or_else(|| artifact["local_path"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                display_name: artifact["display_name"]
                    .as_str()
                    .or_else(|| artifact["displayName"].as_str())
                    .unwrap_or("artifact")
                    .to_owned(),
                mime_type: artifact["mime_type"]
                    .as_str()
                    .or_else(|| artifact["mimeType"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                sha256: artifact["sha256"].as_str().unwrap_or_default().to_owned(),
            })
        })
        .collect()
}

/// 本地独立单文件导出格式（开源版默认分享模式：零登录、零中心化服务器）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalExportFormat {
    Html,
    Markdown,
}

impl LocalExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Markdown => "md",
        }
    }
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// 将脱敏后的公开投影导出为本地独立 Markdown 文档（不依赖任何远端服务）。
pub fn export_projection_markdown(title: &str, projection: &PublicProjection) -> String {
    let safe_title = if title.trim().is_empty() {
        "NIBI Conversation"
    } else {
        title.trim()
    };
    let artifact_by_id: BTreeMap<&str, &Value> = projection
        .artifacts
        .iter()
        .filter_map(|artifact| Some((artifact["artifact_id"].as_str()?, artifact)))
        .collect();
    let mut sections: Vec<String> = vec![format!("# {safe_title}")];
    for row in &projection.rows {
        let kind = row["kind"].as_str().unwrap_or_default();
        match kind {
            "turnHeader" => {}
            "userInput" => {
                let text = row["text"].as_str().unwrap_or_default();
                let mut block = format!("## User\n\n{text}");
                if let Some(attachments) = row["attachments"].as_array() {
                    let mut names = Vec::new();
                    for attachment in attachments {
                        let reference = attachment["ref"].as_str().unwrap_or_default();
                        if let Some(id) = reference.strip_prefix("nibi-artifact://share/")
                            && let Some(meta) = artifact_by_id.get(id)
                        {
                            let name = meta["display_name"].as_str().unwrap_or("attachment");
                            let mime = meta["mime_type"].as_str().unwrap_or("");
                            names.push(format!("- {name} ({mime})"));
                        }
                    }
                    if !names.is_empty() {
                        block.push_str(&format!("\n\n### Attachments\n\n{}", names.join("\n")));
                    }
                }
                sections.push(block);
            }
            "reasoning" => {
                let text = row["text"].as_str().unwrap_or_default();
                sections.push(format!("## Reasoning\n\n{text}"));
            }
            "assistantText" => {
                let text = row["text"].as_str().unwrap_or_default();
                sections.push(format!("## Assistant\n\n{text}"));
            }
            "toolCall" => {
                let tool_name = row["toolName"].as_str().unwrap_or("tool");
                let input = row["inputText"].as_str().unwrap_or_default();
                let mut block = format!(
                    "## Tool: {tool_name}\n\n### Input\n\n{}",
                    fenced_block(input)
                );
                if let Some(output) = row["output"]["text"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                {
                    block.push_str(&format!("\n\n### Output\n\n{}", fenced_block(output)));
                }
                sections.push(block);
            }
            "artifact" => {
                let version_id = row["artifactVersionId"].as_str().unwrap_or_default();
                if let Some(meta) = artifact_by_id.get(version_id) {
                    let name = meta["display_name"].as_str().unwrap_or("artifact");
                    let mime = meta["mime_type"].as_str().unwrap_or("");
                    let sha = meta["sha256"].as_str().unwrap_or("");
                    sections.push(format!(
                        "## Artifact: {name}\n\n- MIME: {mime}\n- SHA-256: {sha}"
                    ));
                }
            }
            "timelineMarker" => {
                let marker = row.get("marker").cloned().unwrap_or(Value::Null);
                let json_str = serde_json::to_string(&marker).unwrap_or_else(|_| "null".to_owned());
                sections.push(format!("## Timeline\n\n{}", fenced_block(&json_str)));
            }
            _ => {}
        }
    }
    format!("{}\n", sections.join("\n\n"))
}

/// 将脱敏后的公开投影导出为本地单文件 HTML（零外链脚本/字体，宣纸书案纸墨排版，全字段转义）。
pub fn export_projection_html(title: &str, projection: &PublicProjection) -> String {
    let safe_title = if title.trim().is_empty() {
        "NIBI Conversation"
    } else {
        title.trim()
    };
    let artifact_by_id: BTreeMap<&str, &Value> = projection
        .artifacts
        .iter()
        .filter_map(|artifact| Some((artifact["artifact_id"].as_str()?, artifact)))
        .collect();
    let mut cards = String::new();
    for row in &projection.rows {
        let kind = row["kind"].as_str().unwrap_or_default();
        match kind {
            "turnHeader" => {}
            "userInput" => {
                let text = escape_html(row["text"].as_str().unwrap_or_default());
                cards.push_str(
                    "<section class=\"card user\"><header>User</header><pre class=\"body\">",
                );
                cards.push_str(&text);
                cards.push_str("</pre>");
                if let Some(attachments) = row["attachments"].as_array() {
                    let mut list = String::new();
                    for attachment in attachments {
                        let reference = attachment["ref"].as_str().unwrap_or_default();
                        if let Some(id) = reference.strip_prefix("nibi-artifact://share/")
                            && let Some(meta) = artifact_by_id.get(id)
                        {
                            let name =
                                escape_html(meta["display_name"].as_str().unwrap_or("attachment"));
                            let mime = escape_html(meta["mime_type"].as_str().unwrap_or(""));
                            list.push_str(&format!(
                                "<li>{name} <span class=\"muted\">({mime})</span></li>"
                            ));
                        }
                    }
                    if !list.is_empty() {
                        cards.push_str("<ul class=\"attachments\">");
                        cards.push_str(&list);
                        cards.push_str("</ul>");
                    }
                }
                cards.push_str("</section>\n");
            }
            "reasoning" => {
                let text = escape_html(row["text"].as_str().unwrap_or_default());
                cards.push_str("<details class=\"card reasoning\"><summary>Reasoning</summary><pre class=\"body\">");
                cards.push_str(&text);
                cards.push_str("</pre></details>\n");
            }
            "assistantText" => {
                let text = escape_html(row["text"].as_str().unwrap_or_default());
                cards.push_str("<section class=\"card assistant\"><header>Assistant</header><pre class=\"body\">");
                cards.push_str(&text);
                cards.push_str("</pre></section>\n");
            }
            "toolCall" => {
                let tool_name = escape_html(row["toolName"].as_str().unwrap_or("tool"));
                let input = escape_html(row["inputText"].as_str().unwrap_or_default());
                cards.push_str(&format!(
                    "<details class=\"card tool\"><summary>Tool: {tool_name}</summary><pre class=\"code\">{input}</pre>"
                ));
                if let Some(output) = row["output"]["text"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                {
                    cards.push_str("<pre class=\"code output\">");
                    cards.push_str(&escape_html(output));
                    cards.push_str("</pre>");
                }
                cards.push_str("</details>\n");
            }
            "artifact" => {
                let version_id = row["artifactVersionId"].as_str().unwrap_or_default();
                if let Some(meta) = artifact_by_id.get(version_id) {
                    let name = escape_html(meta["display_name"].as_str().unwrap_or("artifact"));
                    let mime = escape_html(meta["mime_type"].as_str().unwrap_or(""));
                    let sha = escape_html(meta["sha256"].as_str().unwrap_or(""));
                    cards.push_str(&format!(
                        "<section class=\"card artifact\"><header>Artifact: {name}</header><div class=\"muted\">MIME: {mime} · SHA-256: <code>{sha}</code></div></section>\n"
                    ));
                }
            }
            "timelineMarker" => {
                let marker = row.get("marker").cloned().unwrap_or(Value::Null);
                let json_str = escape_html(
                    &serde_json::to_string(&marker).unwrap_or_else(|_| "null".to_owned()),
                );
                cards.push_str(&format!(
                    "<section class=\"card timeline\"><header>Timeline</header><pre class=\"code\">{json_str}</pre></section>\n"
                ));
            }
            _ => {}
        }
    }
    let escaped_title = escape_html(safe_title);
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>{escaped_title} · NIBI Export</title>\n<style>\n:root{{--paper:#F6F2EB;--card:#FCF9F4;--ink:#231F1B;--muted:#787066;--border:#E5DDD0;--accent:#C2572A;}}\nbody{{margin:0;background:var(--paper);color:var(--ink);font:14px/1.65 -apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;}}\nmain{{max-width:860px;margin:0 auto;padding:32px 20px 64px;}}\nh1{{font-size:22px;margin:0 0 6px;letter-spacing:-0.01em;}}\n.meta{{color:var(--muted);font-size:12px;margin-bottom:24px;}}\n.card{{background:var(--card);border:1px solid var(--border);border-radius:10px;padding:14px 16px;margin-bottom:14px;}}\n.card.user{{border-left:3px solid var(--accent);}}\n.card header,.card summary{{font-weight:600;font-size:12px;color:var(--muted);text-transform:uppercase;letter-spacing:0.04em;margin-bottom:8px;cursor:pointer;}}\npre.body{{margin:0;white-space:pre-wrap;word-break:break-word;font-family:inherit;}}\npre.code{{margin:8px 0 0;padding:10px 12px;background:var(--paper);border:1px solid var(--border);border-radius:6px;overflow-x:auto;font:12px/1.5 ui-monospace,SFMono-Regular,Consolas,monospace;}}\n.muted{{color:var(--muted);font-size:12px;}}\n.attachments{{margin:10px 0 0;padding-left:18px;font-size:12px;}}\n</style>\n</head>\n<body>\n<main>\n<h1>{escaped_title}</h1>\n<div class=\"meta\">Exported locally by NIBI (open-source standalone archive)</div>\n{cards}</main>\n</body>\n</html>\n"
    )
}

fn sanitize_export_stem(title: &str) -> String {
    let cleaned: String = title
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '-'
            } else if ch.is_whitespace() {
                '-'
            } else {
                ch
            }
        })
        .take(48)
        .collect();
    let trimmed = cleaned.trim_matches(['-', '.']);
    if trimmed.is_empty() {
        "nibi-conversation".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// 将独立单文件分享产物写入 `<base_dir>/nibi-exports/<title>-<ts>.{html|md}`。
pub fn write_local_share_export(
    base_dir: &Path,
    title: &str,
    format: LocalExportFormat,
    content: &str,
) -> Result<PathBuf, String> {
    let export_dir = base_dir.join("nibi-exports");
    fs::create_dir_all(&export_dir).map_err(|error| format!("创建本地导出目录失败：{error}"))?;
    let stem = sanitize_export_stem(title);
    let filename = format!("{stem}-{}.{}", now_ms(), format.extension());
    let target = export_dir.join(filename);
    fs::write(&target, content.as_bytes())
        .map_err(|error| format!("写入本地导出文件失败：{error}"))?;
    Ok(target)
}

/// 兼容只读摘要调用：按 V1 格式输出，单行契约错误时跳过该行而不丢整段。
pub fn format_shared_context_markdown(
    title: &str,
    rows: &[Value],
    artifacts: &[Value],
    _share_url: &str,
) -> String {
    let installed = installed_from_artifact_values(artifacts);
    match format_shared_context_v1(title, rows, &installed) {
        Ok(document) => document.markdown,
        Err(_) => {
            let filtered: Vec<Value> = rows
                .iter()
                .filter(|row| {
                    !matches!(
                        row["kind"].as_str().unwrap_or_default(),
                        "subagent" | "hookInvocation"
                    )
                })
                .cloned()
                .collect();
            format_shared_context_v1(title, &filtered, &installed)
                .map(|document| document.markdown)
                .unwrap_or_default()
        }
    }
}

pub fn share_import_root(workspace: &Path) -> PathBuf {
    workspace.join(SHARE_DIR)
}

pub fn load_import_index(workspace: &Path) -> BTreeMap<String, ImportedShareEntry> {
    let path = workspace.join(SHARE_IMPORT_INDEX);
    let Ok(text) = fs::read_to_string(&path) else {
        return BTreeMap::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return BTreeMap::new();
    };
    let mut entries = BTreeMap::new();
    if let Some(map) = value.get("imports").and_then(Value::as_object) {
        for (code, item) in map {
            if let (Some(share_id), Some(session_id)) =
                (item["shareId"].as_str(), item["sessionId"].as_str())
            {
                entries.insert(
                    code.clone(),
                    ImportedShareEntry {
                        share_id: share_id.to_owned(),
                        share_code: code.clone(),
                        session_id: session_id.to_owned(),
                        share_url: item["shareUrl"].as_str().unwrap_or_default().to_owned(),
                        imported_at: item["importedAt"].as_i64().unwrap_or(0),
                    },
                );
            }
        }
    }
    entries
}

pub fn load_import_index_entry(workspace: &Path, share_code: &str) -> Option<ImportedShareEntry> {
    load_import_index(workspace).get(share_code).cloned()
}

pub fn write_import_index_entry(
    workspace: &Path,
    entry: &ImportedShareEntry,
) -> Result<(), String> {
    let path = workspace.join(SHARE_IMPORT_INDEX);
    let mut map = load_import_index(workspace)
        .into_iter()
        .map(|(code, item)| {
            (
                code,
                json!({
                    "shareId": item.share_id,
                    "sessionId": item.session_id,
                    "shareUrl": item.share_url,
                    "importedAt": item.imported_at,
                }),
            )
        })
        .collect::<Map<String, Value>>();
    map.insert(
        entry.share_code.clone(),
        json!({
            "shareId": entry.share_id,
            "sessionId": entry.session_id,
            "shareUrl": entry.share_url,
            "importedAt": entry.imported_at,
        }),
    );
    let payload = json!({"version": 1, "imports": Value::Object(map)});
    write_json_atomic(&path, &payload)
}

pub fn stage_share_import(
    api: &ShareApi<'_>,
    share_code: &str,
    workspace: &Path,
    client_request_id: &str,
    default_share_origin: &str,
) -> Result<StagedShareImport, ShareError> {
    if !valid_share_code(share_code) {
        return Err(ShareError::new("invalid_contract", "分享码格式无效。"));
    }
    let continuation = api.continuation(share_code, client_request_id)?;
    if continuation.share.share_id.is_none() {
        return Err(ShareError::new(
            "invalid_contract",
            "导入响应缺少 share_id。",
        ));
    }
    let share_id = continuation.share.share_id.clone().unwrap_or_default();
    let share_id = sanitize_segment(&share_id);
    if share_id.is_empty() {
        return Err(ShareError::new("invalid_contract", "share_id 非法。"));
    }
    // canonical 分享地址（provenance 持久化与 sharedContextImport 校验要求 `/cn/share/<code>`）。
    let share_url = format!(
        "{}/cn/share/{}",
        default_share_origin.trim_end_matches('/'),
        share_code
    );
    let context_id = format!("shared-context-{}", uuid_token());
    let root = share_import_root(workspace);
    fs::create_dir_all(&root)
        .map_err(|error| ShareError::new("unavailable", format!("创建分享目录失败：{error}")))?;
    let staging = root.join(format!(".staging-{}", uuid_token()));
    let artifacts_dir = staging.join("shared-artifacts");
    fs::create_dir_all(&artifacts_dir).map_err(|error| {
        ShareError::new("unavailable", format!("创建分享暂存目录失败：{error}"))
    })?;
    let _ = write_marker(&staging, "downloading", share_code, &share_id, &share_url);

    let result = (|| -> Result<StagedShareImport, ShareError> {
        let mut used_names: BTreeSet<String> = BTreeSet::new();
        let mut staged_artifacts: Vec<Value> = Vec::new();
        for artifact in &continuation.artifacts {
            let descriptor = artifact_descriptor_from_inbound(artifact);
            let download_url = artifact["download_url"]
                .as_str()
                .or_else(|| artifact["url"].as_str())
                .ok_or_else(|| ShareError::new("invalid_contract", "产物缺少下载地址。"))?;
            if !download_url.starts_with("http://") && !download_url.starts_with("https://") {
                return Err(ShareError::new(
                    "invalid_contract",
                    "产物下载地址协议不受支持。",
                ));
            }
            let expected_size = descriptor["size_bytes"].as_u64().unwrap_or(0);
            let expected_sha = descriptor["sha256"].as_str().unwrap_or_default().to_owned();
            let response = api
                .transport
                .execute(&HttpRequest::get(download_url).timeout(120))
                .map_err(|error| ShareError::new("unavailable", error))?;
            if !(200..300).contains(&response.status) {
                return Err(error_for_http_status(response.status, None, None));
            }
            if let Some(length) = response
                .header("Content-Length")
                .and_then(|value| value.parse::<u64>().ok())
                && length > expected_size
            {
                return Err(ShareError::new(
                    "limit_exceeded",
                    "产物响应长度超过清单声明。",
                ));
            }
            if response.body.len() as u64 != expected_size {
                return Err(ShareError::new(
                    "share_integrity_mismatch",
                    "产物下载长度与清单不一致。",
                ));
            }
            if sha256_hex(&response.body) != expected_sha {
                return Err(ShareError::new(
                    "share_integrity_mismatch",
                    "产物下载内容校验失败。",
                ));
            }
            let file_name = sanitized_artifact_filename(artifact, &mut used_names);
            let path = artifacts_dir.join(&file_name);
            fs::write(&path, &response.body).map_err(|error| {
                ShareError::new("unavailable", format!("写入分享产物失败：{error}"))
            })?;
            let workspace_relative_path =
                format!(".nibi-share/{share_id}/shared-artifacts/{file_name}");
            let mut item = descriptor;
            if let Some(object) = item.as_object_mut() {
                object.insert(
                    "local_path".to_owned(),
                    json!(format!("shared-artifacts/{file_name}")),
                );
                object.insert(
                    "workspaceRelativePath".to_owned(),
                    json!(workspace_relative_path),
                );
                // 旧桌面只读副本 schema 的 camelCase 别名（兼容同工作区的 Electron 读者）。
                let artifact_id = object.get("artifact_id").cloned().unwrap_or(Value::Null);
                let display_name = object.get("display_name").cloned().unwrap_or(Value::Null);
                let mime_type = object.get("mime_type").cloned().unwrap_or(Value::Null);
                object.insert("artifactId".to_owned(), artifact_id);
                object.insert("displayName".to_owned(), display_name);
                object.insert("mimeType".to_owned(), mime_type);
            }
            staged_artifacts.push(item);
        }
        let title = if continuation.share.title.trim().is_empty() {
            "共享会话".to_owned()
        } else {
            continuation.share.title.clone()
        };
        let installed = installed_from_artifact_values(&staged_artifacts);
        let document = format_shared_context_v1(&title, &continuation.rows, &installed)?;
        let markdown = document.markdown;
        let conversation = json!({
            "formatVersion": 1,
            "shareId": share_id,
            "shareCode": share_code,
            "contextId": context_id,
            "shareUrl": share_url,
            "title": title,
            "markdown": markdown,
            "formatterVersion": SHARE_CONTEXT_FORMATTER_VERSION,
            "rawRows": continuation.raw_rows,
            "rows": continuation.raw_rows,
            "content_blocks": continuation.content_blocks,
            "artifacts": staged_artifacts,
            "integrity": {
                "projection_sha256": continuation.integrity.projection_sha256,
                "artifact_set_sha256": continuation.integrity.artifact_set_sha256,
                "content_blocks_sha256": continuation.integrity.content_blocks_sha256,
            },
            "importGrantId": continuation.import_grant_id,
            "importGrantExpiresAt": continuation.import_grant_expires_at,
        });
        write_json_atomic(&staging.join("shared-conversation.json"), &conversation)
            .map_err(ShareError::new_from_string)?;
        write_marker(&staging, "committing", share_code, &share_id, &share_url)
            .map_err(ShareError::new_from_string)?;
        let final_dir = root.join(&share_id);
        if final_dir.exists() {
            fs::remove_dir_all(&final_dir).map_err(|error| {
                ShareError::new("unavailable", format!("清理旧分享目录失败：{error}"))
            })?;
        }
        fs::rename(&staging, &final_dir).map_err(|error| {
            ShareError::new("unavailable", format!("提交分享导入目录失败：{error}"))
        })?;
        let mut unsupported_kinds = continuation.unsupported_kinds;
        unsupported_kinds.extend(document.unsupported_kinds);
        unsupported_kinds.sort();
        unsupported_kinds.dedup();
        Ok(StagedShareImport {
            share_id,
            share_code: share_code.to_owned(),
            context_id,
            share_url,
            title,
            markdown,
            markdown_sha256: document.markdown_sha256,
            format_version: SHARE_CONTEXT_FORMATTER_VERSION,
            rows: continuation.rows,
            raw_rows: continuation.raw_rows,
            artifacts: staged_artifacts,
            integrity: continuation.integrity,
            unsupported_row_count: continuation.unsupported_row_count,
            unsupported_kinds,
            directory: final_dir,
        })
    })();
    match result {
        Ok(staged) => Ok(staged),
        Err(error) => {
            let _ = fs::remove_dir_all(&staging);
            Err(error)
        }
    }
}

impl ShareError {
    fn new_from_string(message: String) -> Self {
        ShareError::new("unavailable", message)
    }
}

fn write_marker(
    directory: &Path,
    stage: &str,
    share_code: &str,
    share_id: &str,
    share_url: &str,
) -> Result<(), String> {
    write_json_atomic(
        &directory.join(SHARE_IMPORT_MARKER),
        &json!({
            "stage": stage,
            "shareCode": share_code,
            "shareId": share_id,
            "shareUrl": share_url,
            "updatedAt": now_ms(),
        }),
    )
}

pub fn complete_share_import(
    workspace: &Path,
    staged: &StagedShareImport,
    session_id: &str,
) -> Result<(), String> {
    let marker = staged.marker_path();
    match fs::remove_file(&marker) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("移除导入 marker 失败：{error}")),
    }
    write_import_index_entry(
        workspace,
        &ImportedShareEntry {
            share_id: staged.share_id.clone(),
            share_code: staged.share_code.clone(),
            session_id: session_id.to_owned(),
            share_url: staged.share_url.clone(),
            imported_at: now_ms(),
        },
    )
}

pub fn cleanup_failed_import(staged: &StagedShareImport) {
    let _ = fs::remove_dir_all(&staged.directory);
}

pub fn read_staged_shared_context(
    workspace: &Path,
    share_id: &str,
) -> Option<(String, Vec<Value>, Vec<Value>)> {
    let root = share_import_root(workspace).join(share_id);
    let text = fs::read_to_string(root.join("shared-conversation.json")).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let markdown = value["markdown"].as_str()?.to_owned();
    let rows = value["rawRows"]
        .as_array()
        .or_else(|| value["rows"].as_array())
        .cloned()
        .unwrap_or_default();
    let artifacts = value["artifacts"].as_array().cloned().unwrap_or_default();
    Some((markdown, rows, artifacts))
}

fn artifact_descriptor_from_inbound(artifact: &Value) -> Value {
    let mut copy = artifact.clone();
    if let Some(object) = copy.as_object_mut() {
        object.remove("download_url");
        object.remove("download_url_expires_at");
        object.remove("url");
        object.remove("url_expires_at");
    }
    copy
}

fn sanitized_artifact_filename(artifact: &Value, used: &mut BTreeSet<String>) -> String {
    let mut name = artifact["display_name"]
        .as_str()
        .unwrap_or("artifact")
        .to_owned();
    if let Some(extension) = artifact["extension"].as_str() {
        let extension = extension
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase();
        if !extension.is_empty()
            && !name
                .to_ascii_lowercase()
                .ends_with(&format!(".{extension}"))
            && extension.len() <= 16
            && extension.chars().all(|ch| ch.is_ascii_alphanumeric())
        {
            name.push('.');
            name.push_str(&extension);
        }
    }
    let mut sanitized: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    sanitized = sanitized.trim_matches('.').to_owned();
    if sanitized.is_empty() {
        sanitized = "artifact".to_owned();
    }
    if sanitized.chars().count() > 180 {
        sanitized = sanitized.chars().take(180).collect();
    }
    let mut candidate = sanitized.clone();
    let mut index = 2usize;
    while used.contains(&candidate.to_ascii_lowercase()) {
        let (stem, ext) = match sanitized.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() => (stem.to_owned(), format!(".{ext}")),
            _ => (sanitized.clone(), String::new()),
        };
        candidate = format!("{stem}-{index}{ext}");
        index += 1;
    }
    used.insert(candidate.to_ascii_lowercase());
    candidate
}

fn sanitize_segment(value: &str) -> String {
    value
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis() as i64)
        .unwrap_or(0)
}

fn write_json_atomic(path: &Path, value: &Value) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("目标路径缺少父目录".to_owned());
    };
    fs::create_dir_all(parent).map_err(|error| format!("创建目录失败：{error}"))?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    let temp = parent.join(format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("json"),
        uuid_token()
    ));
    fs::write(&temp, bytes).map_err(|error| format!("写入临时文件失败：{error}"))?;
    if path.exists() {
        fs::remove_file(path).map_err(|error| format!("替换旧文件失败：{error}"))?;
    }
    fs::rename(&temp, path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        format!("提交文件失败：{error}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct FakeTransport {
        responses: Mutex<VecDeque<HttpResponse>>,
        requests: Mutex<Vec<HttpRequest>>,
    }

    impl FakeTransport {
        fn new(responses: Vec<HttpResponse>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
                requests: Mutex::new(Vec::new()),
            }
        }

        fn requests(&self) -> Vec<HttpRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl HttpTransport for FakeTransport {
        fn execute(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
            self.requests.lock().unwrap().push(request.clone());
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| "no fake response".to_owned())
        }
    }

    fn json_response(status: u16, body: Value) -> HttpResponse {
        HttpResponse {
            status,
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: serde_json::to_vec(&body).unwrap(),
        }
    }

    fn ok(data: Value) -> HttpResponse {
        json_response(200, json!({"code": 0, "msg": "ok", "data": data}))
    }

    fn row(row_id: u64, kind: &str, product_turn: &str) -> Value {
        json!({
            "rowId": row_id,
            "turnId": "turn-1",
            "entityId": format!("entity-{row_id}"),
            "productTurnId": product_turn,
            "createdAt": 1000 + row_id,
            "createdAtSeq": row_id,
            "kind": kind,
        })
    }

    fn sample_rows() -> Vec<Value> {
        let mut header = row(1, "turnHeader", "pt-1");
        header["origin"] = json!("userInput");
        header["state"] = json!("completedSuccess");
        header["startedAt"] = json!(1001);
        let mut user = row(2, "userInput", "pt-1");
        user["text"] = json!("hello");
        user["origin"] = json!("realUser");
        user["attachments"] = json!([{
            "ref": "nibi-attachment://local/1",
            "fileName": "note.md",
            "mime": "text/markdown",
            "bytes": 5
        }]);
        let mut tool = row(3, "toolCall", "pt-1");
        tool["toolCallId"] = json!("tool-1");
        tool["toolName"] = json!("Bash");
        tool["status"] = json!("success");
        tool["inputText"] = json!("echo hi");
        tool["output"] = json!({"text": "hi", "truncated": {"ref": "file:///secret"}});
        tool["display"] = json!({"kind": "node_repl_images"});
        tool["progress"] = json!({"elapsedMs": 10});
        let mut assistant = row(4, "assistantText", "pt-1");
        assistant["text"] = json!("done");
        assistant["state"] = json!("complete");
        vec![header, user, tool, assistant]
    }

    struct BytesReader;

    impl ArtifactBytesReader for BytesReader {
        fn read_attachment(
            &mut self,
            _row: &Value,
            _attachment: &Value,
            _index: usize,
        ) -> Result<Vec<u8>, String> {
            Ok(b"hello".to_vec())
        }

        fn read_artifact(&mut self, _row: &Value) -> Result<Vec<u8>, String> {
            Ok(b"artifact-bytes".to_vec())
        }
    }

    #[test]
    fn canonical_json_sorts_nested_keys_and_hashes_match() {
        let left = json!({"b": 1, "a": {"z": [3, {"y": true, "x": null}]}});
        let right = json!({"a": {"z": [3, {"x": null, "y": true}]}, "b": 1});
        assert_eq!(
            canonical_json(&left),
            r#"{"a":{"z":[3,{"x":null,"y":true}]},"b":1}"#
        );
        assert_eq!(sha256_json(&left), sha256_json(&right));
        assert_eq!(sha256_hex(b"hello").len(), 64);
    }

    #[test]
    fn public_projection_maps_ids_strips_tool_payload_and_collects_attachment() {
        let rows = sample_rows();
        let limits = SharePublishLimits::default();
        let projection =
            build_public_projection(&rows, &["pt-1".to_owned()], &mut BytesReader, &limits)
                .expect("projection");
        assert_eq!(projection.rows.len(), 4);
        assert_eq!(projection.selected_product_turn_ids, vec!["pt-1"]);
        let tool = &projection.rows[2];
        assert_eq!(tool["toolCallId"], json!("share-tool-call-1"));
        assert_eq!(tool["output"], json!({"text": "hi"}));
        assert!(tool.get("display").is_none());
        assert!(tool.get("progress").is_none());
        let user = &projection.rows[1];
        let public_ref = user["attachments"][0]["ref"].as_str().unwrap();
        assert!(public_ref.starts_with("nibi-artifact://share/share-artifact-"));
        assert_eq!(projection.artifacts.len(), 1);
        assert_eq!(projection.artifacts[0]["artifact_type"], json!("md"));
        assert_eq!(projection.artifacts[0]["size_bytes"], json!(5));
        assert_eq!(
            projection.artifacts[0]["sha256"],
            json!(sha256_hex(b"hello"))
        );
        assert!(
            projection
                .warnings
                .iter()
                .any(|w| w == "tool_display_omitted")
        );
        let confirm = build_confirm_request(&projection, &limits, 42).unwrap();
        assert_eq!(
            confirm["disclosure_confirmation"]["acknowledged_no_secret_detection"],
            json!(true)
        );
        assert_eq!(confirm["selected_product_turn_ids"], json!(["pt-1"]));
    }

    #[test]
    fn projection_rejects_running_constraints_and_tampered_artifact() {
        let mut rows = sample_rows();
        rows[3]["state"] = json!("streaming");
        let error = build_public_projection(
            &rows,
            &["pt-1".to_owned()],
            &mut BytesReader,
            &SharePublishLimits::default(),
        )
        .unwrap_err();
        assert_eq!(error.kind, "invalid_conversation");
        let mut rows = sample_rows();
        rows[2]["status"] = json!("running");
        assert!(
            build_public_projection(
                &rows,
                &["pt-1".to_owned()],
                &mut BytesReader,
                &SharePublishLimits::default()
            )
            .is_err()
        );
        let mut rows = sample_rows();
        rows.push(json!({
            "rowId": 9,
            "turnId": "turn-1",
            "productTurnId": "pt-1",
            "createdAt": 9,
            "createdAtSeq": 9,
            "kind": "artifact",
            "artifactVersionId": "v1",
            "logicalArtifactKey": "k1",
            "displayName": "report.pdf",
            "artifactType": "pdf",
            "mimeType": "application/pdf",
            "sizeBytes": 14,
            "sha256": "0".repeat(64),
            "ref": "file:///secret.pdf",
            "state": "current"
        }));
        let error = build_public_projection(
            &rows,
            &["pt-1".to_owned()],
            &mut BytesReader,
            &SharePublishLimits::default(),
        )
        .unwrap_err();
        assert_eq!(error.kind, "invalid_conversation");
    }

    #[test]
    fn integrity_ignores_download_urls_and_detects_tamper() {
        let rows = vec![json!({"b": 2, "a": 1})];
        let descriptors = vec![
            json!({"artifact_id": "a2", "sha256": "b", "url": "https://x/1", "url_expires_at": 1}),
            json!({"artifact_id": "a1", "sha256": "a", "download_url": "https://x/2"}),
        ];
        let integrity = ShareIntegrity {
            projection_sha256: projection_sha256(&rows),
            artifact_set_sha256: artifact_set_sha256(&descriptors),
            content_blocks_sha256: None,
        };
        let tampered = vec![rows[0].clone(), json!({"a": 2})];
        assert!(verify_integrity(&rows, None, &descriptors, &integrity).is_ok());
        assert_eq!(
            verify_integrity(&tampered, None, &descriptors, &integrity)
                .unwrap_err()
                .kind,
            "share_integrity_mismatch"
        );
        let mut changed = integrity.clone();
        changed.artifact_set_sha256 = "0".repeat(64);
        assert!(verify_integrity(&rows, None, &descriptors, &changed).is_err());
        let with_urls = vec![
            json!({"artifact_id": "a2", "sha256": "b", "url": "https://y/2"}),
            json!({"artifact_id": "a1", "sha256": "a"}),
        ];
        assert_eq!(
            artifact_set_sha256(&with_urls),
            integrity.artifact_set_sha256
        );
    }

    #[test]
    fn api_publish_flow_prepare_upload_confirm_retry_and_preview() {
        let descriptor = json!({
            "artifact_id": "share-artifact-1",
            "logical_artifact_key": "share-artifact-key-1",
            "producer_product_turn_id": "share-product-turn-1",
            "artifact_version": 1,
            "state": "current",
            "ref": "nibi-artifact://share/share-artifact-1",
            "artifact_type": "md",
            "display_name": "note.md",
            "extension": "md",
            "mime_type": "text/markdown",
            "size_bytes": 5,
            "sha256": sha256_hex(b"hello"),
        });
        let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
        headers.push(("Retry-After-Ms".to_owned(), "10".to_owned()));
        let transport = FakeTransport::new(vec![
            ok(json!({
                "schema_version": 1,
                "access_modes": ["private", "public_readonly", "public_importable", "future"],
                "allowed_artifacts": [{"type": "md", "extensions": ["md"], "mime_types": ["text/markdown"]}],
                "content_block_versions": {"workflow": 2},
                "ttl_ms": 1000,
                "max_rows": 100,
                "max_payload_bytes": 100000,
                "max_artifact_count": 31,
                "max_artifact_bytes": 1000000,
                "max_total_artifact_bytes": 2000000
            })),
            ok(json!({
                "preparation_id": "prep-1",
                "access_mode": "public_importable",
                "expires_at": 2000,
                "status": "preparing"
            })),
            ok(json!({
                "artifact_id": "share-artifact-1",
                "size_bytes": 5,
                "sha256": sha256_hex(b"hello"),
                "status": "uploaded",
                "safety_status": "clean"
            })),
            HttpResponse {
                status: 200,
                headers: headers.clone(),
                body: serde_json::to_vec(&json!({"code": 3215, "msg": "pending"})).unwrap(),
            },
            ok(json!({
                "share_code": "abc",
                "share_url": "https://share.example.com/share/abc",
                "access_mode": "public_importable",
                "expires_at": 9999
            })),
        ]);
        let api = ShareApi::new(
            &transport,
            "https://api.example.test",
            Some("token-1".to_owned()),
        );
        let caps = api.capabilities().unwrap();
        assert_eq!(
            caps.access_modes,
            vec![
                AccessMode::Private,
                AccessMode::PublicReadonly,
                AccessMode::PublicImportable
            ]
        );
        assert_eq!(caps.max_artifact_count, 31);
        let preparation = api
            .prepare(
                "req-1",
                "标题",
                AccessMode::PublicImportable,
                &"a".repeat(64),
                1,
            )
            .unwrap();
        assert_eq!(preparation.preparation_id(), "prep-1");
        let upload = api
            .upload_artifact("prep-1", &descriptor, b"hello", 60)
            .unwrap();
        assert_eq!(upload.artifact_id, "share-artifact-1");
        assert_eq!(upload.safety_status, "clean");
        let request = &transport.requests()[2];
        assert_eq!(request.multipart.len(), 2);
        assert_eq!(request.multipart[0].name, "descriptor");
        assert_eq!(request.multipart[1].name, "file");
        assert!(
            request
                .headers
                .iter()
                .any(|(k, v)| k == "Authorization" && v == "Bearer token-1")
        );

        let confirm_body = json!({
            "selected_product_turn_ids": ["t"],
            "projection": {"rows": [{}]},
            "integrity": {"projection_sha256": "x", "artifact_set_sha256": "y"},
            "disclosure_confirmation": {
                "version": 1,
                "accepted_at": 1,
                "acknowledged_no_secret_detection": true
            }
        });
        let mut delays = Vec::new();
        let record = api
            .confirm_with_sleeper("prep-1", &confirm_body, 1000, &mut |ms| delays.push(ms))
            .expect("confirmed after retry");
        assert_eq!(delays, vec![10]);
        assert_eq!(record.share_code, "abc");

        let preview_rows = vec![json!({"rowId": 1, "kind": "userInput", "text": "hi"})];
        let preview_artifacts =
            vec![json!({"artifact_id": "a", "sha256": "x", "url": "https://x/a"})];
        let integrity = json!({
            "projection_sha256": projection_sha256(&preview_rows),
            "artifact_set_sha256": artifact_set_sha256(&preview_artifacts)
        });
        let transport2 = FakeTransport::new(vec![ok(json!({
            "schema_version": 1,
            "share": {"title": "T", "access_mode": "public_importable", "created_at": 1, "expires_at": 2},
            "rows": preview_rows,
            "artifacts": preview_artifacts,
            "integrity": integrity
        }))]);
        let api2 = ShareApi::new(&transport2, "https://api.example.test/api/v1", None);
        let preview = api2.preview("abc").unwrap();
        assert_eq!(preview.share.title, "T");
        assert_eq!(preview.rows.len(), 1);
        assert_eq!(
            transport2.requests()[0].url,
            "https://api.example.test/api/v1/shares/abc/preview"
        );
    }

    #[test]
    fn error_codes_map_to_stable_kinds_and_unauthenticated_publish() {
        let transport = FakeTransport::new(vec![
            json_response(401, json!({"code": 3201, "msg": "login required"})),
            json_response(200, json!({"code": 3209, "msg": "too big"})),
        ]);
        // 开源版默认不配置官方在线分享端点，直接返回 unconfigured 且零网络请求。
        let unconfigured = ShareApi::new(&transport, DEFAULT_API_ORIGIN, Some("t".into()));
        assert_eq!(
            unconfigured.capabilities().unwrap_err().kind,
            "unconfigured"
        );
        assert!(transport.requests().is_empty());

        let api = ShareApi::new(&transport, "https://api.example.test", Some("t".into()));
        let error = api.capabilities().unwrap_err();
        assert_eq!(error.kind, "authentication_required");
        assert_eq!(error.code, Some(3201));
        let error = api.capabilities().unwrap_err();
        assert_eq!(error.kind, "limit_exceeded");
        let no_token = ShareApi::new(&transport, "https://api.example.test", None);
        let error = no_token.capabilities().unwrap_err();
        assert_eq!(error.kind, "authentication_required");
    }

    #[test]
    fn local_export_generates_escaped_standalone_html_and_markdown() {
        let projection = PublicProjection {
            rows: vec![
                json!({"kind": "userInput", "text": "Hello <script>alert(1)</script> & \"world\""}),
                json!({"kind": "reasoning", "text": "check <a>"}),
                json!({"kind": "assistantText", "text": "Done!"}),
                json!({"kind": "toolCall", "toolName": "Bash", "inputText": "echo 1", "output": {"text": "1\n"}}),
            ],
            content_blocks: None,
            artifacts: Vec::new(),
            artifact_payloads: Vec::new(),
            selected_product_turn_ids: vec!["pt-1".to_owned()],
            warnings: Vec::new(),
        };
        let md = export_projection_markdown("Test <Title>", &projection);
        assert!(md.starts_with("# Test <Title>"));
        assert!(md.contains("## User"));
        assert!(md.contains("## Assistant"));
        assert!(md.contains("## Tool: Bash"));

        let html = export_projection_html("Test <Title>", &projection);
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("Test &lt;Title&gt;"));

        let dir = std::env::temp_dir().join(format!(
            "nibi-local-share-export-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let saved = write_local_share_export(&dir, "My:Chat/Title", LocalExportFormat::Html, &html)
            .expect("write html");
        assert!(saved.is_file());
        assert_eq!(saved.extension().and_then(|s| s.to_str()), Some("html"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_import_downloads_verifies_and_writes_shared_conversation() {
        let raw_rows = vec![json!({
            "rowId": 1,
            "turnId": "t1",
            "productTurnId": "p1",
            "createdAt": 1,
            "createdAtSeq": 1,
            "kind": "userInput",
            "origin": "realUser",
            "text": "shared hello"
        })];
        let bytes = b"artifact-bytes";
        let descriptor = json!({
            "artifact_id": "art-1",
            "logical_artifact_key": "key-1",
            "producer_product_turn_id": "share-product-turn-1",
            "artifact_version": 1,
            "state": "current",
            "ref": "nibi-artifact://share/art-1",
            "artifact_type": "text",
            "display_name": "../evil/report.txt",
            "extension": "txt",
            "mime_type": "text/plain",
            "size_bytes": bytes.len(),
            "sha256": sha256_hex(bytes),
            "download_url": "https://files.example/art-1",
            "download_url_expires_at": 999
        });
        let inbound_artifacts = vec![descriptor.clone()];
        let integrity = json!({
            "projection_sha256": projection_sha256(&raw_rows),
            "artifact_set_sha256": artifact_set_sha256(&inbound_artifacts)
        });
        let transport = FakeTransport::new(vec![
            ok(json!({
                "schema_version": 1,
                "import_grant_id": "grant-1",
                "import_grant_expires_at": 9999,
                "share": {"share_id": "share_1", "title": "Shared", "access_mode": "public_importable", "created_at": 1, "expires_at": 2},
                "rows": raw_rows,
                "artifacts": inbound_artifacts,
                "integrity": integrity
            })),
            HttpResponse {
                status: 200,
                headers: vec![("Content-Length".to_owned(), bytes.len().to_string())],
                body: bytes.to_vec(),
            },
        ]);
        let api = ShareApi::new(&transport, "https://api.example.test", None);
        let workspace = std::env::temp_dir().join(format!(
            "nibi-share-import-test-{}-{}",
            std::process::id(),
            now_ms()
        ));
        std::fs::create_dir_all(&workspace).unwrap();
        let staged = stage_share_import(
            &api,
            "code_1",
            &workspace,
            "req-import",
            "https://share.example.com",
        )
        .expect("staged");
        assert_eq!(staged.share_id, "share_1");
        assert_eq!(
            staged.share_url,
            "https://share.example.com/cn/share/code_1"
        );
        assert!(staged.context_id.starts_with("shared-context-"));
        assert!(staged.markdown.contains("shared hello"));
        assert!(
            staged
                .markdown
                .starts_with("# Shared conversation: Shared\n")
        );
        assert_eq!(
            staged.markdown_sha256,
            sha256_hex(staged.markdown.as_bytes())
        );
        let artifact = &staged.artifacts[0];
        let local = artifact["local_path"].as_str().unwrap();
        assert!(!local.contains(".."));
        assert_eq!(
            artifact["workspaceRelativePath"].as_str().unwrap(),
            format!(".nibi-share/share_1/{local}")
        );
        assert_eq!(artifact["artifactId"], artifact["artifact_id"]);
        assert_eq!(std::fs::read(staged.directory.join(local)).unwrap(), bytes);
        assert!(staged.marker_path().is_file());
        let conversation: Value = serde_json::from_str(
            &std::fs::read_to_string(staged.directory.join("shared-conversation.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(conversation["formatVersion"], json!(1));
        assert_eq!(conversation["rawRows"][0]["text"], json!("shared hello"));
        assert_eq!(conversation["rows"][0]["text"], json!("shared hello"));
        assert_eq!(conversation["contextId"], json!(staged.context_id));
        assert_eq!(conversation["shareUrl"], json!(staged.share_url));
        let params = staged.legacy_create_params("/workspace", "sess-1");
        assert_eq!(params["sessionId"], json!("sess-1"));
        assert_eq!(params["importedHistory"]["source"], json!("sharedContext"));
        assert_eq!(
            params["importedHistory"]["title"],
            json!("来自分享：Shared")
        );
        assert_eq!(
            params["importedHistory"]["provenance"]["contextId"],
            json!(staged.context_id)
        );
        assert_eq!(
            params["importedHistory"]["provenance"]["shareUrl"],
            json!("https://share.example.com/cn/share/code_1")
        );
        assert_eq!(
            params["importedHistory"]["provenance"]["markdownSha256"],
            json!(staged.markdown_sha256)
        );
        assert_eq!(
            params["importedHistory"]["provenance"]["installedArtifacts"][0]["artifactId"],
            json!("art-1")
        );
        assert_eq!(
            params["importedHistory"]["provenance"]["installedArtifacts"][0]["workspaceRelativePath"],
            json!(format!(".nibi-share/share_1/{local}"))
        );
        let en = staged.import_create_params("/workspace", "", false);
        assert_eq!(en["importedHistory"]["title"], json!("From Share: Shared"));
        assert!(en.get("sessionId").is_none());
        assert!(
            params["importedHistory"]["markdown"]
                .as_str()
                .unwrap()
                .contains("shared hello")
        );
        complete_share_import(&workspace, &staged, "sess-1").unwrap();
        assert!(!staged.marker_path().exists());
        let index = load_import_index(&workspace);
        assert_eq!(index.get("code_1").unwrap().session_id, "sess-1");
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn stage_import_rejects_artifact_hash_mismatch_and_cleans_staging() {
        let raw_rows = vec![json!({"kind": "userInput", "text": "x"})];
        let descriptor = json!({
            "artifact_id": "art-1",
            "logical_artifact_key": "k",
            "producer_product_turn_id": "p",
            "artifact_version": 1,
            "state": "current",
            "ref": "nibi-artifact://share/art-1",
            "artifact_type": "text",
            "display_name": "a.txt",
            "extension": "txt",
            "mime_type": "text/plain",
            "size_bytes": 3,
            "sha256": "0".repeat(64),
            "download_url": "https://files.example/a",
            "download_url_expires_at": 1
        });
        let artifacts = vec![descriptor];
        let integrity = json!({
            "projection_sha256": projection_sha256(&raw_rows),
            "artifact_set_sha256": artifact_set_sha256(&artifacts)
        });
        let transport = FakeTransport::new(vec![
            ok(json!({
                "schema_version": 1,
                "import_grant_id": "g",
                "import_grant_expires_at": 1,
                "share": {"share_id": "s", "title": "T", "access_mode": "public_importable", "created_at": 1, "expires_at": 2},
                "rows": raw_rows,
                "artifacts": artifacts,
                "integrity": integrity
            })),
            HttpResponse {
                status: 200,
                headers: vec![],
                body: b"bad".to_vec(),
            },
        ]);
        let api = ShareApi::new(&transport, "https://api.example.test", None);
        let workspace = std::env::temp_dir().join(format!(
            "nibi-share-import-bad-{}-{}",
            std::process::id(),
            now_ms()
        ));
        std::fs::create_dir_all(&workspace).unwrap();
        let error =
            stage_share_import(&api, "code_1", &workspace, "r", "https://share.example.com")
                .unwrap_err();
        assert_eq!(error.kind, "share_integrity_mismatch");
        let root = share_import_root(&workspace);
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .map(|entries| entries.flatten().collect())
            .unwrap_or_default();
        assert!(leftovers.is_empty(), "staging not cleaned: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn v1_formatter_matches_legacy_shared_context_format() {
        let rows = vec![
            json!({"kind": "turnHeader"}),
            json!({
                "kind": "userInput",
                "text": "问题",
                "attachments": [
                    {"ref": "nibi-artifact://share/art-1"},
                    {"ref": "nibi-artifact://local/other"}
                ]
            }),
            json!({"kind": "reasoning", "text": "思考"}),
            json!({"kind": "assistantText", "text": "回答"}),
            json!({
                "kind": "toolCall",
                "toolName": "Bash",
                "inputText": "echo hi",
                "output": {"text": "hi\n"}
            }),
            json!({"kind": "timelineMarker", "marker": {"type": "compact", "status": "done"}}),
            json!({"kind": "artifact", "artifactVersionId": "art-1"}),
            json!({"kind": "futureKind"}),
        ];
        let installed = vec![InstalledShareArtifact {
            artifact_id: "art-1".to_owned(),
            workspace_relative_path: ".nibi-share/s1/shared-artifacts/a.txt".to_owned(),
            display_name: "a.txt".to_owned(),
            mime_type: "text/plain".to_owned(),
            sha256: "abc".to_owned(),
        }];
        let document = format_shared_context_v1("标题", &rows, &installed).expect("format");
        let expected = "# Shared conversation: 标题\n\n\
## User\n\n问题\n\n### Attachments\n\n- a.txt\n  - Path: .nibi-share/s1/shared-artifacts/a.txt\n  - MIME: text/plain\n  - SHA-256: abc\n\n\
## Reasoning\n\n思考\n\n\
## Assistant\n\n回答\n\n\
## Tool: Bash\n\n### Input\n\n```\necho hi\n```\n\n### Output\n\n```\nhi\n\n```\n\n\
## Timeline\n\n```\n{\"type\":\"compact\",\"status\":\"done\"}\n```\n\n\
## Artifact: a.txt\n- Path: .nibi-share/s1/shared-artifacts/a.txt\n- MIME: text/plain\n- SHA-256: abc\n";
        assert_eq!(document.markdown, expected);
        assert_eq!(document.markdown_sha256, sha256_hex(expected.as_bytes()));
        assert_eq!(document.unsupported_kinds, vec!["futureKind".to_owned()]);
        let unsupported =
            format_shared_context_v1("T", &[json!({"kind": "subagent"})], &installed).unwrap_err();
        assert_eq!(unsupported.kind, "invalid_contract");
        let missing_artifact = format_shared_context_v1(
            "T",
            &[json!({"kind": "artifact", "artifactVersionId": "x"})],
            &installed,
        )
        .unwrap_err();
        assert_eq!(missing_artifact.kind, "invalid_contract");
        let fenced = format_shared_context_v1(
            "T",
            &[json!({"kind": "toolCall", "toolName": "X", "inputText": "```", "output": null})],
            &installed,
        )
        .expect("fenced");
        assert!(fenced.markdown.contains("````\n```\n````"));
    }

    #[test]
    fn share_url_and_code_helpers_match_contract() {
        assert!(valid_share_code("Ab_1-2.~"));
        assert!(!valid_share_code(""));
        assert!(!valid_share_code("bad/code"));
        assert!(!valid_share_code(&"a".repeat(513)));
        assert_eq!(
            localize_share_url("https://share.example.com/share/abc", true),
            "https://share.example.com/cn/share/abc"
        );
        assert_eq!(
            localize_share_url("https://share.example.com/cn/share/abc", false),
            "https://share.example.com/share/abc"
        );
        assert_eq!(
            localize_share_url("https://share.example.com/other", true),
            "https://share.example.com/other"
        );
        assert_eq!(available_product_turns(&sample_rows()), vec!["pt-1"]);
    }
}
