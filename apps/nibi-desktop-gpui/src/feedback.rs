//! 反馈中心（W2-10 / AC-P1-11, H22）：反馈 v2 协议客户端、设备快照、提交载荷、
//! 本地工单缓存、草稿与联系方式偏好、附件上传（含 OSS 私有桶表单直传）。
//!
//! 契约来源：`packages/shared/src/feedback.ts`、`packages/services/src/feedback/{feedbackHttpClient,
//! feedbackLocalTicketStore,feedbackService}.ts` 与 `packages/ui/src/feedback/*`。
//! - 仅 NIBI 登录令牌（`oauth:nibi:access_token`）可用；未登录统一返回
//!   `FEEDBACK_LOGIN_REQUIRED_MESSAGE`，不回退匿名或上游凭据。
//! - 本地 `tickets.json` 只作历史缓存；列表/详情以服务端为准（登录账号维度）。
//! - 标题/描述/环境字段/评论在出站前按 `redact_feedback_text` 脱敏；联系方式按用户填写原样发送。
//! - OSS 上传只走 `HttpTransport`（系统 curl + 统一代理出口），不把 NIBI Bearer 带给 OSS host。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::http::{HttpRequest, HttpResponse, HttpTransport, MultipartPart};
use crate::logging::{redact_feedback_diagnostic_text, redact_feedback_text};

pub const NIBI_ACCESS_TOKEN_KEY: &str = "oauth:nibi:access_token";
pub const FEEDBACK_LOGIN_REQUIRED_MESSAGE: &str = "请先登录自建反馈服务账号后再提交或查看工单";
pub const DEFAULT_API_ORIGIN: &str = "";
pub const TEST_API_ORIGIN: &str = "";
pub const GITHUB_NEW_ISSUE_URL: &str = "https://github.com/Ebonyhtx/nibi-client/issues/new";
pub const DEFAULT_FEEDBACK_TITLE_FALLBACK: &str = "用户反馈";
pub const DEFAULT_FEEDBACK_TYPE: TicketType = TicketType::Bug;
pub const DEFAULT_FEEDBACK_SEVERITY: Severity = Severity::P2Medium;
pub const DEFAULT_FEEDBACK_MODULE: Module = Module::Other;
pub const FEEDBACK_FRAMEWORK: &str = "nibi-agent";
pub const FEEDBACK_AGENT_PROVIDER: &str = "NIBI Agent";
pub const FEEDBACK_SOURCE: &str = "desktop-app";

pub const MAX_IMAGE_ATTACHMENT_BYTES: u64 = 5 * 1024 * 1024;
pub const MAX_LOG_ATTACHMENT_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_OTHER_ATTACHMENT_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_DESCRIPTION_CHARS: usize = 4000;
pub const MAX_CONTACT_CHARS: usize = 200;
pub const MAX_SCREENSHOT_ATTACHMENTS: usize = 5;
pub const MAX_SUPPLEMENT_ATTACHMENTS: usize = 6;
pub const MAX_SCREENSHOT_SOURCE_BYTES: u64 = 20 * 1024 * 1024;
pub const MAX_SCREENSHOT_OUTPUT_BYTES: u64 = 5 * 1024 * 1024;
pub const MAX_DRAFT_SCREENSHOT_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
pub const MAX_TITLE_CHARS: usize = 80;
pub const LOCAL_TICKET_STORE_CAP: usize = 200;
pub const FEEDBACK_CREATE_TIMEOUT_SECS: u64 = 30;
pub const FEEDBACK_UPLOAD_TIMEOUT_SECS: u64 = 120;
const MODEL_OPTIONS_PREVIEW_LIMIT: usize = 12;

// ── 协议枚举 ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum TicketType {
    #[default]
    Bug,
    Usage,
    Feature,
    Performance,
}

impl TicketType {
    pub const ALL: [Self; 4] = [Self::Bug, Self::Usage, Self::Feature, Self::Performance];

    pub fn as_api(self) -> &'static str {
        match self {
            Self::Bug => "bug",
            Self::Usage => "usage",
            Self::Feature => "feature",
            Self::Performance => "performance",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "bug" => Some(Self::Bug),
            "usage" => Some(Self::Usage),
            "feature" => Some(Self::Feature),
            "performance" => Some(Self::Performance),
            _ => None,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Bug => "遇到 Bug",
            Self::Usage => "不会使用",
            Self::Feature => "想提建议",
            Self::Performance => "运行很慢",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::Bug => "Bug report",
            Self::Usage => "How to use",
            Self::Feature => "Feature request",
            Self::Performance => "Performance",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Severity {
    #[serde(rename = "P1-高")]
    P1High,
    #[serde(rename = "P2-中")]
    P2Medium,
    #[serde(rename = "P3-低")]
    P3Low,
}

impl Severity {
    pub const ALL: [Self; 3] = [Self::P1High, Self::P2Medium, Self::P3Low];

    pub fn as_api(self) -> &'static str {
        match self {
            Self::P1High => "P1-高",
            Self::P2Medium => "P2-中",
            Self::P3Low => "P3-低",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "P1-高" => Some(Self::P1High),
            "P2-中" => Some(Self::P2Medium),
            "P3-低" => Some(Self::P3Low),
            _ => None,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::P1High => "P1",
            Self::P2Medium => "P2",
            Self::P3Low => "P3",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Module {
    #[serde(rename = "Plugin / MCP")]
    PluginMcp,
    #[serde(rename = "Agent任务执行失败")]
    AgentTaskFailed,
    #[serde(rename = "模型配置 / API Key")]
    ModelConfigApiKey,
    #[serde(rename = "模型调用报错")]
    ModelCallError,
    #[serde(rename = "权限 / 配置保存")]
    PermissionConfigSave,
    #[serde(rename = "SSH连接失败")]
    SshConnectionFailed,
    #[serde(rename = "WSL连接失败")]
    WslConnectionFailed,
    #[serde(rename = "UI布局 / 交互")]
    UiLayoutInteraction,
    #[serde(rename = "模型响应慢 / 额度")]
    ModelSlowQuota,
    #[serde(rename = "崩溃 / Internal Error")]
    CrashInternalError,
    #[serde(rename = "文档 / 使用咨询")]
    DocsUsage,
    #[serde(rename = "其它")]
    Other,
}

impl Module {
    pub const ALL: [Self; 12] = [
        Self::PluginMcp,
        Self::AgentTaskFailed,
        Self::ModelConfigApiKey,
        Self::ModelCallError,
        Self::PermissionConfigSave,
        Self::SshConnectionFailed,
        Self::WslConnectionFailed,
        Self::UiLayoutInteraction,
        Self::ModelSlowQuota,
        Self::CrashInternalError,
        Self::DocsUsage,
        Self::Other,
    ];

    pub fn as_api(self) -> &'static str {
        match self {
            Self::PluginMcp => "Plugin / MCP",
            Self::AgentTaskFailed => "Agent任务执行失败",
            Self::ModelConfigApiKey => "模型配置 / API Key",
            Self::ModelCallError => "模型调用报错",
            Self::PermissionConfigSave => "权限 / 配置保存",
            Self::SshConnectionFailed => "SSH连接失败",
            Self::WslConnectionFailed => "WSL连接失败",
            Self::UiLayoutInteraction => "UI布局 / 交互",
            Self::ModelSlowQuota => "模型响应慢 / 额度",
            Self::CrashInternalError => "崩溃 / Internal Error",
            Self::DocsUsage => "文档 / 使用咨询",
            Self::Other => "其它",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|module| module.as_api() == value.trim())
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::PluginMcp => "Plugin / MCP",
            Self::AgentTaskFailed => "Agent task failure",
            Self::ModelConfigApiKey => "Model config / API key",
            Self::ModelCallError => "Model call error",
            Self::PermissionConfigSave => "Permissions / settings",
            Self::SshConnectionFailed => "SSH connection",
            Self::WslConnectionFailed => "WSL connection",
            Self::UiLayoutInteraction => "UI layout / interaction",
            Self::ModelSlowQuota => "Slow model / quota",
            Self::CrashInternalError => "Crash / internal error",
            Self::DocsUsage => "Docs / usage question",
            Self::Other => "Other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TicketStatus {
    #[serde(rename = "已提交")]
    Submitted,
    #[serde(rename = "信息不足")]
    NeedInfo,
    #[serde(rename = "已采纳")]
    Accepted,
    #[serde(rename = "答复关闭")]
    ClosedByReply,
    #[serde(rename = "已归档")]
    Archived,
    #[serde(rename = "已拒绝")]
    Rejected,
    #[serde(rename = "开发中")]
    InDevelopment,
    #[serde(rename = "已解决")]
    Resolved,
    #[serde(rename = "已上线")]
    Released,
}

impl TicketStatus {
    pub const ALL: [Self; 9] = [
        Self::Submitted,
        Self::NeedInfo,
        Self::Accepted,
        Self::ClosedByReply,
        Self::Archived,
        Self::Rejected,
        Self::InDevelopment,
        Self::Resolved,
        Self::Released,
    ];

    pub fn as_api(self) -> &'static str {
        match self {
            Self::Submitted => "已提交",
            Self::NeedInfo => "信息不足",
            Self::Accepted => "已采纳",
            Self::ClosedByReply => "答复关闭",
            Self::Archived => "已归档",
            Self::Rejected => "已拒绝",
            Self::InDevelopment => "开发中",
            Self::Resolved => "已解决",
            Self::Released => "已上线",
        }
    }

    /// 后端英文状态 -> 客户端中文状态；未知值一律回落「已提交」。
    pub fn from_api(value: &str) -> Self {
        match value.trim() {
            "in_progress" => Self::InDevelopment,
            "resolved" => Self::Resolved,
            "closed" => Self::ClosedByReply,
            "已归档" => Self::Archived,
            "submitted" | "open" | "待评估" | "已提交" => Self::Submitted,
            "信息不足" => Self::NeedInfo,
            "已采纳" => Self::Accepted,
            "答复关闭" => Self::ClosedByReply,
            "已拒绝" => Self::Rejected,
            "开发中" => Self::InDevelopment,
            "已解决" => Self::Resolved,
            "已上线" => Self::Released,
            _ => Self::Submitted,
        }
    }

    pub fn parse_stored(value: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|status| status.as_api() == value)
            .unwrap_or(Self::Submitted)
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Archived => "已完成",
            other => other.as_api(),
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::Submitted => "Submitted",
            Self::NeedInfo => "Need info",
            Self::Accepted => "Accepted",
            Self::ClosedByReply => "Closed",
            Self::Archived => "Completed",
            Self::Rejected => "Rejected",
            Self::InDevelopment => "In progress",
            Self::Resolved => "Resolved",
            Self::Released => "Released",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttachmentKind {
    Log,
    Image,
    Other,
}

impl AttachmentKind {
    pub fn as_api(self) -> &'static str {
        match self {
            Self::Log => "log",
            Self::Image => "image",
            Self::Other => "other",
        }
    }

    pub fn max_bytes(self) -> u64 {
        match self {
            Self::Log => MAX_LOG_ATTACHMENT_BYTES,
            Self::Image => MAX_IMAGE_ATTACHMENT_BYTES,
            Self::Other => MAX_OTHER_ATTACHMENT_BYTES,
        }
    }

    pub fn infer(filename: &str, content_type: Option<&str>) -> Self {
        if content_type.is_some_and(|value| value.starts_with("image/")) {
            return Self::Image;
        }
        let lower = filename.to_ascii_lowercase();
        if lower.ends_with(".zip") {
            return Self::Log;
        }
        if [".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"]
            .iter()
            .any(|extension| lower.ends_with(extension))
        {
            return Self::Image;
        }
        Self::Other
    }
}

// ── 协议数据 ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackReporter {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackDeviceInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_commit_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub electron_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os_platform: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os_release: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os_arch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_framework: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_model_display: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_model_option_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_model_options_preview: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_mid: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedbackAgentModelContext {
    pub model: Option<String>,
    pub display: Option<String>,
    pub option_count: Option<u32>,
    pub options_preview: Vec<String>,
}

impl FeedbackAgentModelContext {
    pub fn from_options(current_value: Option<&str>, options: &[(String, String)]) -> Self {
        let normalized: Vec<(String, String)> = options
            .iter()
            .map(|(value, name)| (value.trim().to_owned(), name.trim().to_owned()))
            .filter(|(value, name)| !value.is_empty() || !name.is_empty())
            .collect();
        let raw_model = current_value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let matched = raw_model.as_ref().and_then(|raw| {
            normalized
                .iter()
                .find(|(value, _)| value == raw)
                .map(|(_, name)| name.clone())
        });
        let display = matched
            .or_else(|| raw_model.clone())
            .filter(|value| !value.is_empty());
        Self {
            model: raw_model,
            display,
            option_count: Some(normalized.len() as u32),
            options_preview: normalized
                .iter()
                .take(MODEL_OPTIONS_PREVIEW_LIMIT)
                .map(|(value, name)| {
                    if name.is_empty() {
                        value.clone()
                    } else {
                        name.clone()
                    }
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CreateFeedbackInput {
    pub title: String,
    pub description: String,
    pub ticket_type: TicketType,
    pub severity: Option<Severity>,
    pub module: Option<Module>,
    pub framework: Option<String>,
    pub source: Option<String>,
    pub reporter: Option<FeedbackReporter>,
    pub device: Option<FeedbackDeviceInfo>,
    pub contact: Option<String>,
    pub locale: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedbackTicketSummary {
    pub id: String,
    pub title: String,
    #[serde(rename = "type")]
    pub ticket_type: TicketType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<Severity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<Module>,
    pub status: TicketStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reporter_display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_user_activity_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedbackEventType {
    Created,
    StatusChanged,
    AssigneeChanged,
    StaffReplied,
    UserReplied,
}

impl FeedbackEventType {
    pub fn as_api(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::StatusChanged => "status_changed",
            Self::AssigneeChanged => "assignee_changed",
            Self::StaffReplied => "staff_replied",
            Self::UserReplied => "user_replied",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FeedbackTicketEvent {
    pub id: i64,
    pub event_type: FeedbackEventType,
    pub summary: String,
    pub actor_display_name: Option<String>,
    pub payload: Option<Value>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackAttachment {
    pub id: i64,
    pub kind: AttachmentKind,
    pub filename: String,
    pub size: u64,
    pub sha256: Option<String>,
    pub redacted: bool,
    pub content_type: Option<String>,
    pub download_url: Option<String>,
    pub preview_url: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackCommentAttachment {
    pub id: i64,
    pub filename: String,
    pub size: u64,
    pub content_type: Option<String>,
    pub download_url: Option<String>,
    pub preview_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackComment {
    pub id: i64,
    pub message_id: Option<String>,
    pub author_user_id: Option<String>,
    pub author_display_name: Option<String>,
    pub body: String,
    pub attachments: Vec<FeedbackCommentAttachment>,
    pub is_staff: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FeedbackTicketDetail {
    pub summary: FeedbackTicketSummary,
    pub description: String,
    pub framework: Option<String>,
    pub reporter: Option<FeedbackReporter>,
    pub device: Option<FeedbackDeviceInfo>,
    pub attachments: Vec<FeedbackAttachment>,
    pub comments: Vec<FeedbackComment>,
    pub events: Vec<FeedbackTicketEvent>,
    pub lark_record_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedbackListQuery {
    pub mine: Option<bool>,
    pub status: Option<TicketStatus>,
    pub ticket_type: Option<TicketType>,
    pub offset: Option<u32>,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedbackListResult {
    pub items: Vec<FeedbackTicketSummary>,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackUploadCallback {
    pub url: String,
    pub body: String,
    pub content_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackOssCredential {
    pub host: String,
    pub path: String,
    pub policy: String,
    pub x_oss_signature: String,
    pub x_oss_signature_version: String,
    pub x_oss_credential: String,
    pub x_oss_security_token: String,
    pub x_oss_date: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackUploadCredential {
    pub attachment_id: String,
    pub max_size: u64,
    pub callback: FeedbackUploadCallback,
    pub oss: FeedbackOssCredential,
}

// ── 错误 ────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackError {
    pub kind: &'static str,
    pub message: String,
    pub status: Option<u16>,
    pub code: Option<i64>,
}

impl FeedbackError {
    pub fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            status: None,
            code: None,
        }
    }

    pub fn login_required() -> Self {
        Self::new("login_required", FEEDBACK_LOGIN_REQUIRED_MESSAGE)
    }

    pub fn canceled() -> Self {
        Self::new("canceled", "Feedback upload canceled")
    }

    pub fn is_login_required(&self) -> bool {
        self.kind == "login_required"
    }

    pub fn is_canceled(&self) -> bool {
        self.kind == "canceled"
    }

    fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    fn with_code(mut self, code: Option<i64>) -> Self {
        self.code = code;
        self
    }
}

impl std::fmt::Display for FeedbackError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.message)
    }
}

impl std::error::Error for FeedbackError {}

// ── 端点、设备快照、提交载荷 ────────────────────────────────────────────────

fn normalized_env(get: impl Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    get(name)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// 解析自建反馈服务端点；开源版默认返回空字符串（默认走本地脱敏诊断包导出 + GitHub Issues，
/// 仅当用户显式配置 `NIBI_FEEDBACK_API_BASE` / `NIBI_BASE_URL` / `NIBI_ENDPOINT_ORIGIN` 时启用在线工单）。
pub fn resolve_feedback_api_base_url() -> String {
    resolve_feedback_api_base_url_with(|name| std::env::var(name).ok())
}

pub fn has_custom_feedback_endpoint() -> bool {
    !resolve_feedback_api_base_url().is_empty()
}

fn percent_encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.as_bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// 构造指向公开 GitHub 仓库的问题反馈链接（附带脱敏后的版本号与平台模板）。
pub fn build_github_issue_url(version: &str, os: &str, arch: &str) -> String {
    let body = format!(
        "### Environment\n- NIBI version: {version}\n- OS / Arch: {os} / {arch}\n\n### Description\n\n### Steps to reproduce\n1. \n\n### Diagnostics\n(Optional: attach the locally exported redacted diagnostic `.zip` bundle if helpful.)\n"
    );
    format!(
        "{GITHUB_NEW_ISSUE_URL}?labels=bug&body={}",
        percent_encode_query_component(&body)
    )
}

pub fn resolve_feedback_api_base_url_with(get: impl Fn(&str) -> Option<String>) -> String {
    if let Some(explicit) = normalized_env(&get, "NIBI_FEEDBACK_API_BASE") {
        return explicit.trim_end_matches('/').to_owned();
    }
    let is_test =
        normalized_env(&get, "NIBI_ENV").is_some_and(|value| value.eq_ignore_ascii_case("test"));
    let origin = normalized_env(&get, "NIBI_BASE_URL")
        .or_else(|| normalized_env(&get, "NIBI_ENDPOINT_ORIGIN"))
        .or_else(|| {
            if is_test {
                normalized_env(&get, "NIBI_TEST_BASE_URL")
            } else {
                normalized_env(&get, "NIBI_PRODUCTION_BASE_URL")
            }
        })
        .unwrap_or_else(|| {
            if is_test {
                TEST_API_ORIGIN.to_owned()
            } else {
                DEFAULT_API_ORIGIN.to_owned()
            }
        });
    let trimmed = origin.trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.ends_with("/api/v1") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}/api/v1")
    }
}

pub fn feedback_root_dir(config_dir: &Path) -> PathBuf {
    config_dir
        .parent()
        .map(|parent| parent.join("feedback"))
        .unwrap_or_else(|| config_dir.join("feedback"))
}

fn current_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn iso_utc_from_ms(ms: i64) -> String {
    let seconds = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let seconds_in_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        seconds_in_day / 3600,
        (seconds_in_day % 3600) / 60,
        seconds_in_day % 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year, month as u32, day as u32)
}

fn now_iso() -> String {
    iso_utc_from_ms(current_unix_ms())
}

fn os_type_name() -> String {
    match std::env::consts::OS {
        "windows" => "Windows_NT",
        "macos" => "Darwin",
        "linux" => "Linux",
        other => other,
    }
    .to_owned()
}

fn node_os_platform() -> String {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        "linux" => "linux",
        other => other,
    }
    .to_owned()
}

fn node_os_arch() -> String {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    }
    .to_owned()
}

#[cfg(windows)]
fn os_release_string() -> String {
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    // SAFETY: OSVERSIONINFOW 是纯 POD 结构；dwOSVersionInfoSize 按 Win32 约定填写。
    unsafe {
        let mut info: OSVERSIONINFOW = std::mem::zeroed();
        info.dwOSVersionInfoSize = std::mem::size_of::<OSVERSIONINFOW>() as u32;
        if RtlGetVersion(&mut info) == windows::Win32::Foundation::NTSTATUS(0) {
            return format!(
                "{}.{}.{}",
                info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
            );
        }
    }
    "unknown".to_owned()
}

#[cfg(unix)]
fn os_release_string() -> String {
    // SAFETY: uname 写入调用方提供的 utsname 缓冲区；release 字段是 NUL 结尾 C 字符串。
    unsafe {
        let mut name: libc::utsname = std::mem::zeroed();
        if libc::uname(&mut name) == 0 {
            let bytes = std::ffi::CStr::from_ptr(name.release.as_ptr())
                .to_string_lossy()
                .trim()
                .to_owned();
            if !bytes.is_empty() {
                return bytes;
            }
        }
    }
    "unknown".to_owned()
}

#[cfg(not(any(windows, unix)))]
fn os_release_string() -> String {
    "unknown".to_owned()
}

/// 当前设备快照；与旧 `buildDeviceSnapshot` 对齐，但 GPUI 壳没有 Node 运行时，
/// `node_version` 诚实留空（不再伪造版本）。
pub fn current_device_snapshot() -> FeedbackDeviceInfo {
    let about = crate::about::AboutInfo::current();
    let release = os_release_string();
    FeedbackDeviceInfo {
        app_version: Some(about.version),
        build_commit_id: Some(about.commit),
        build_time: Some(about.build_time),
        electron_version: None,
        node_version: None,
        os_type: Some(os_type_name()),
        os_platform: Some(node_os_platform()),
        os_release: Some(release.clone()),
        os_version: Some(release),
        os_arch: Some(node_os_arch()),
        ..FeedbackDeviceInfo::default()
    }
}

fn resolve_release_target(platform: &str) -> String {
    match platform {
        "darwin" => "darwin".to_owned(),
        "linux" => "linux".to_owned(),
        "win32" | "windows" => "windows".to_owned(),
        other => other.to_owned(),
    }
}

fn resolve_release_arch(arch: &str) -> String {
    match arch {
        "x64" | "x86_64" => "x86_64".to_owned(),
        "arm64" | "aarch64" => "aarch64".to_owned(),
        other => other.to_owned(),
    }
}

pub fn resolve_client_config_platform(
    platform: Option<&str>,
    arch: Option<&str>,
) -> Option<String> {
    let platform = platform.map(str::trim).filter(|value| !value.is_empty())?;
    let arch = arch.map(str::trim).filter(|value| !value.is_empty())?;
    Some(format!(
        "{}-{}",
        resolve_release_target(platform),
        resolve_release_arch(arch)
    ))
}

fn assign_redacted(target: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
        target.insert(key.to_owned(), json!(redact_feedback_text(value)));
    }
}

pub fn to_feedback_environment(input: &CreateFeedbackInput) -> Value {
    let device = input.device.clone().unwrap_or_default();
    let mut environment = Map::new();
    assign_redacted(
        &mut environment,
        "app_version",
        device.app_version.as_deref(),
    );
    assign_redacted(
        &mut environment,
        "platform",
        resolve_client_config_platform(device.os_platform.as_deref(), device.os_arch.as_deref())
            .as_deref(),
    );
    let release_channel = std::env::var("NIBI_ENV")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "stable".to_owned());
    environment.insert("release_channel".to_owned(), json!(release_channel));
    assign_redacted(
        &mut environment,
        "os_category",
        device.os_platform.as_deref().or(Some(std::env::consts::OS)),
    );
    assign_redacted(
        &mut environment,
        "os_version",
        device
            .os_version
            .as_deref()
            .or(device.os_release.as_deref()),
    );
    assign_redacted(
        &mut environment,
        "build_commit_id",
        device.build_commit_id.as_deref(),
    );
    assign_redacted(&mut environment, "build_time", device.build_time.as_deref());
    assign_redacted(
        &mut environment,
        "electron_version",
        device.electron_version.as_deref(),
    );
    assign_redacted(
        &mut environment,
        "node_version",
        device.node_version.as_deref(),
    );
    assign_redacted(&mut environment, "os_type", device.os_type.as_deref());
    assign_redacted(
        &mut environment,
        "os_platform",
        device.os_platform.as_deref(),
    );
    assign_redacted(&mut environment, "os_release", device.os_release.as_deref());
    assign_redacted(&mut environment, "os_arch", device.os_arch.as_deref());
    assign_redacted(
        &mut environment,
        "agent_provider",
        device.agent_provider.as_deref(),
    );
    assign_redacted(
        &mut environment,
        "agent_framework",
        device
            .agent_framework
            .as_deref()
            .or(input.framework.as_deref()),
    );
    assign_redacted(
        &mut environment,
        "agent_model",
        device.agent_model.as_deref(),
    );
    assign_redacted(
        &mut environment,
        "agent_model_display",
        device.agent_model_display.as_deref(),
    );
    if let Some(count) = device.agent_model_option_count {
        environment.insert("agent_model_option_count".to_owned(), json!(count));
    }
    if !device.agent_model_options_preview.is_empty() {
        environment.insert(
            "agent_model_options_preview".to_owned(),
            json!(
                device
                    .agent_model_options_preview
                    .iter()
                    .map(|item| redact_feedback_text(item))
                    .collect::<Vec<_>>()
            ),
        );
    }
    assign_redacted(&mut environment, "source", input.source.as_deref());
    Value::Object(environment)
}

pub fn build_feedback_title(description: &str) -> String {
    let normalized = description
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| description.split_whitespace().collect::<Vec<_>>().join(" "));
    let title: String = normalized.chars().take(MAX_TITLE_CHARS).collect();
    if title.is_empty() {
        DEFAULT_FEEDBACK_TITLE_FALLBACK.to_owned()
    } else {
        title
    }
}

pub fn build_developer_facing_description(
    raw: &str,
    model_context: &FeedbackAgentModelContext,
    ticket_type: TicketType,
    ticket_module: Module,
    ticket_severity: Severity,
    not_reported: &str,
) -> String {
    let model = model_context
        .display
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .or(model_context.model.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(not_reported);
    [
        "原始反馈",
        "",
        &format!("反馈类型: {}", ticket_type.as_api()),
        &format!("产品模块: {}", ticket_module.as_api()),
        &format!("严重程度: {}", ticket_severity.as_api()),
        "Agent 框架: nibi-agent",
        &format!("当前 Agent: {FEEDBACK_AGENT_PROVIDER}"),
        &format!("当前模型型号: {}", redact_feedback_text(model)),
        "处理方式: 用户提交轻量表单，客户端自动补齐上下文，后端可异步生成 AI 分析",
        "",
        "用户原始描述",
        raw.trim(),
    ]
    .join("\n")
}

/// 构造服务端工单入参（尚未脱敏；由 `FeedbackClient::create` 按旧客户端规则脱敏）。
#[allow(clippy::too_many_arguments)]
pub fn build_feedback_ticket_input(
    title_hint: Option<&str>,
    raw_description: &str,
    contact: &str,
    ticket_type: TicketType,
    ticket_severity: Severity,
    ticket_module: Module,
    model_context: &FeedbackAgentModelContext,
    locale: &str,
    device: FeedbackDeviceInfo,
) -> CreateFeedbackInput {
    let normalized_description = raw_description.trim();
    let title = title_hint
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(MAX_TITLE_CHARS).collect::<String>())
        .unwrap_or_else(|| build_feedback_title(normalized_description));
    let contact = contact.trim();
    let mut device = device;
    device.agent_provider = Some(FEEDBACK_AGENT_PROVIDER.to_owned());
    device.agent_framework = Some(FEEDBACK_FRAMEWORK.to_owned());
    if let Some(model) = model_context
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        device.agent_model = Some(model.to_owned());
    }
    if let Some(display) = model_context
        .display
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        device.agent_model_display = Some(display.to_owned());
    }
    if let Some(count) = model_context.option_count {
        device.agent_model_option_count = Some(count);
    }
    device.agent_model_options_preview = model_context.options_preview.clone();
    CreateFeedbackInput {
        title,
        description: build_developer_facing_description(
            normalized_description,
            model_context,
            ticket_type,
            ticket_module,
            ticket_severity,
            "未上报",
        ),
        ticket_type,
        severity: Some(ticket_severity),
        module: Some(ticket_module),
        framework: Some(FEEDBACK_FRAMEWORK.to_owned()),
        source: Some(FEEDBACK_SOURCE.to_owned()),
        reporter: None,
        device: Some(device),
        contact: if contact.is_empty() {
            None
        } else {
            Some(contact.to_owned())
        },
        locale: Some(if locale.eq_ignore_ascii_case("en-US") {
            "en-US".to_owned()
        } else {
            "zh-CN".to_owned()
        }),
    }
}

// ── 反馈客户端 ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct CreateTicketOptions {
    pub idempotency_key: Option<String>,
}

fn read_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn normalize_feedback_time(value: Option<&Value>, fallback: Option<&str>) -> String {
    if let Some(seconds) = value
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
    {
        return iso_utc_from_ms((seconds * 1000.0).round() as i64);
    }
    if let Some(text) = read_string(value) {
        if text.bytes().all(|byte| byte.is_ascii_digit())
            && let Ok(seconds) = text.parse::<i64>()
        {
            return iso_utc_from_ms(seconds.saturating_mul(1000));
        }
        let looks_like_iso = text.len() >= 19
            && text.as_bytes().get(4) == Some(&b'-')
            && text.as_bytes().get(7) == Some(&b'-')
            && text.as_bytes().get(10) == Some(&b'T');
        let has_zone = text.ends_with('Z')
            || text
                .get(19..)
                .is_some_and(|tail| tail.contains('+') || tail.contains('-'));
        if looks_like_iso && !has_zone {
            return format!("{text}Z");
        }
        return text;
    }
    fallback.map(str::to_owned).unwrap_or_else(now_iso)
}

fn stable_numeric_id(value: Option<&Value>, fallback: i64) -> i64 {
    if let Some(number) = value
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
    {
        return number as i64;
    }
    let Some(text) = value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return fallback;
    };
    let mut hash: u32 = 0;
    for unit in text.encode_utf16() {
        hash = hash.wrapping_mul(31).wrapping_add(unit as u32);
    }
    if hash == 0 { fallback } else { i64::from(hash) }
}

fn map_ticket_summary(value: &Value) -> FeedbackTicketSummary {
    let id = read_string(value.get("ticket_id"))
        .or_else(|| read_string(value.get("id")))
        .unwrap_or_default();
    let created_at = normalize_feedback_time(value.get("created_at"), None);
    let updated_at = normalize_feedback_time(value.get("updated_at"), Some(&created_at));
    FeedbackTicketSummary {
        title: read_string(value.get("title")).unwrap_or_else(|| id.clone()),
        id,
        ticket_type: TicketType::Bug,
        severity: None,
        module: None,
        status: TicketStatus::from_api(
            value
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        ),
        assignee_id: read_string(value.get("assignee_id")),
        assignee_display: read_string(value.get("assignee_display")),
        reporter_display: read_string(value.get("reporter_display")),
        unread: value.get("unread").and_then(Value::as_bool),
        last_user_activity_at: read_string(value.get("last_user_activity_at")),
        created_at,
        updated_at,
    }
}

fn map_attachment(value: &Value, fallback_id: i64) -> FeedbackAttachment {
    let filename = read_string(value.get("file_name"))
        .or_else(|| read_string(value.get("filename")))
        .unwrap_or_else(|| "attachment".to_owned());
    let content_type = read_string(value.get("content_type"));
    FeedbackAttachment {
        id: stable_numeric_id(
            value.get("attachment_id").or_else(|| value.get("id")),
            fallback_id,
        ),
        kind: AttachmentKind::infer(&filename, content_type.as_deref()),
        filename,
        size: value
            .get("size")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        sha256: read_string(value.get("sha256")),
        redacted: value
            .get("redacted")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        content_type,
        download_url: read_string(value.get("download_url")),
        preview_url: read_string(value.get("preview_url")),
        created_at: normalize_feedback_time(value.get("created_at"), None),
    }
}

fn map_comment_attachment(value: &Value, fallback_id: i64) -> FeedbackCommentAttachment {
    let mapped = map_attachment(value, fallback_id);
    FeedbackCommentAttachment {
        id: mapped.id,
        filename: mapped.filename,
        size: mapped.size,
        content_type: mapped.content_type,
        download_url: mapped.download_url,
        preview_url: mapped.preview_url,
    }
}

fn map_message_to_comment(value: &Value, fallback_id: i64) -> FeedbackComment {
    let message_id = read_string(value.get("message_id"));
    let sender_type = read_string(value.get("sender_type"));
    let attachments = value
        .get("attachments")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .enumerate()
                .map(|(index, item)| map_comment_attachment(item, (index + 1) as i64))
                .collect()
        })
        .unwrap_or_default();
    FeedbackComment {
        id: stable_numeric_id(
            value.get("message_id").or_else(|| value.get("id")),
            fallback_id,
        ),
        message_id,
        author_user_id: read_string(value.get("author_user_id")),
        author_display_name: read_string(value.get("author_display_name")),
        body: value
            .get("content")
            .and_then(|content| read_string(content.get("text")))
            .unwrap_or_default(),
        attachments,
        is_staff: matches!(sender_type.as_deref(), Some("staff" | "admin")),
        created_at: normalize_feedback_time(value.get("created_at"), None),
    }
}

fn build_detail_events(created_at: &str, comments: &[FeedbackComment]) -> Vec<FeedbackTicketEvent> {
    let mut events = vec![FeedbackTicketEvent {
        id: 1,
        event_type: FeedbackEventType::Created,
        summary: "已提交".to_owned(),
        actor_display_name: None,
        payload: None,
        created_at: created_at.to_owned(),
    }];
    for (index, comment) in comments.iter().enumerate() {
        events.push(FeedbackTicketEvent {
            id: (index + 2) as i64,
            event_type: if comment.is_staff {
                FeedbackEventType::StaffReplied
            } else {
                FeedbackEventType::UserReplied
            },
            summary: if comment.is_staff {
                "客服已回复".to_owned()
            } else {
                "用户补充了反馈".to_owned()
            },
            actor_display_name: comment.author_display_name.clone(),
            payload: Some(json!({ "comment_id": comment.id })),
            created_at: comment.created_at.clone(),
        });
    }
    events
}

fn environment_to_device_info(environment: Option<&Value>) -> Option<FeedbackDeviceInfo> {
    let environment = environment?.as_object()?;
    let mut device = FeedbackDeviceInfo::default();
    let assign = |field: &mut Option<String>, key: &str| {
        if let Some(value) = environment
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            *field = Some(value.to_owned());
        }
    };
    assign(&mut device.app_version, "app_version");
    assign(&mut device.build_commit_id, "build_commit_id");
    assign(&mut device.build_time, "build_time");
    assign(&mut device.electron_version, "electron_version");
    assign(&mut device.node_version, "node_version");
    assign(&mut device.os_type, "os_type");
    if let Some(platform) = environment
        .get("os_platform")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            environment
                .get("os_category")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
    {
        device.os_platform = Some(platform.to_owned());
    }
    assign(&mut device.os_release, "os_release");
    assign(&mut device.os_version, "os_version");
    assign(&mut device.os_arch, "os_arch");
    assign(&mut device.agent_provider, "agent_provider");
    assign(&mut device.agent_framework, "agent_framework");
    assign(&mut device.agent_model, "agent_model");
    assign(&mut device.agent_model_display, "agent_model_display");
    device.agent_model_option_count = environment
        .get("agent_model_option_count")
        .and_then(Value::as_u64)
        .map(|value| value as u32);
    device.agent_model_options_preview = environment
        .get("agent_model_options_preview")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let has_any = device != FeedbackDeviceInfo::default();
    has_any.then_some(device)
}

fn map_created_ticket(
    value: &Value,
    input: &CreateFeedbackInput,
    redacted: &Value,
) -> FeedbackTicketDetail {
    let created_at = normalize_feedback_time(value.get("created_at"), None);
    let updated_at = normalize_feedback_time(value.get("updated_at"), Some(&created_at));
    let id = read_string(value.get("ticket_id"))
        .or_else(|| read_string(value.get("id")))
        .unwrap_or_default();
    let title =
        read_string(redacted.get("title")).unwrap_or_else(|| redact_feedback_text(&input.title));
    let description = redacted
        .get("content")
        .and_then(|content| read_string(content.get("description")))
        .unwrap_or_else(|| redact_feedback_text(&input.description));
    FeedbackTicketDetail {
        summary: FeedbackTicketSummary {
            id,
            title,
            ticket_type: input.ticket_type,
            severity: input.severity,
            module: input.module,
            status: TicketStatus::from_api(
                value
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("submitted"),
            ),
            assignee_id: None,
            assignee_display: None,
            reporter_display: None,
            unread: None,
            last_user_activity_at: None,
            created_at,
            updated_at,
        },
        description,
        framework: input.framework.clone(),
        reporter: input.reporter.clone(),
        device: input.device.clone(),
        attachments: Vec::new(),
        comments: Vec::new(),
        events: Vec::new(),
        lark_record_id: None,
    }
}

fn map_ticket_detail(value: &Value) -> FeedbackTicketDetail {
    let summary = map_ticket_summary(value);
    let content = value.get("content");
    let ticket_type = content
        .and_then(|content| content.get("category"))
        .and_then(Value::as_str)
        .and_then(TicketType::parse)
        .unwrap_or(summary.ticket_type);
    let severity = content
        .and_then(|content| content.get("severity"))
        .and_then(Value::as_str)
        .and_then(Severity::parse);
    let comments: Vec<FeedbackComment> = value
        .get("messages")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .enumerate()
                .map(|(index, item)| map_message_to_comment(item, (index + 1) as i64))
                .collect()
        })
        .unwrap_or_default();
    let attachments = value
        .get("attachments")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .enumerate()
                .map(|(index, item)| map_attachment(item, (index + 1) as i64))
                .collect()
        })
        .unwrap_or_default();
    let mut detail = FeedbackTicketDetail {
        summary,
        description: content
            .and_then(|content| read_string(content.get("description")))
            .unwrap_or_default(),
        framework: None,
        reporter: None,
        device: environment_to_device_info(value.get("environment")),
        attachments,
        events: Vec::new(),
        comments,
        lark_record_id: read_string(value.get("lark_record_id")),
    };
    detail.summary.ticket_type = ticket_type;
    detail.summary.severity = severity;
    detail.events = build_detail_events(&detail.summary.created_at, &detail.comments);
    detail
}

fn parse_upload_credential(value: &Value) -> Result<FeedbackUploadCredential, FeedbackError> {
    let attachment_id = read_string(value.get("attachment_id"))
        .ok_or_else(|| FeedbackError::new("invalid_response", "上传凭证缺少 attachment_id"))?;
    let max_size = value
        .get("max_size")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let callback = &value["callback"];
    let oss = &value["oss"];
    Ok(FeedbackUploadCredential {
        attachment_id,
        max_size,
        callback: FeedbackUploadCallback {
            url: read_string(callback.get("url")).unwrap_or_default(),
            body: read_string(callback.get("body")).unwrap_or_default(),
            content_type: read_string(callback.get("content_type")).unwrap_or_default(),
        },
        oss: FeedbackOssCredential {
            host: read_string(oss.get("host")).unwrap_or_default(),
            path: read_string(oss.get("path")).unwrap_or_default(),
            policy: read_string(oss.get("policy")).unwrap_or_default(),
            x_oss_signature: read_string(oss.get("x_oss_signature")).unwrap_or_default(),
            x_oss_signature_version: read_string(oss.get("x_oss_signature_version"))
                .unwrap_or_default(),
            x_oss_credential: read_string(oss.get("x_oss_credential")).unwrap_or_default(),
            x_oss_security_token: read_string(oss.get("x_oss_security_token")).unwrap_or_default(),
            x_oss_date: read_string(oss.get("x_oss_date")).unwrap_or_default(),
        },
    })
}

fn parse_error_message(response: &HttpResponse) -> String {
    let text = String::from_utf8_lossy(&response.body);
    if let Ok(value) = serde_json::from_str::<Value>(&text) {
        if let Some(message) = read_string(value.get("msg")) {
            return message;
        }
        if let Some(message) = value
            .get("detail")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return message.to_owned();
        }
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        format!("HTTP {}", response.status)
    } else {
        trimmed.to_owned()
    }
}

fn unwrap_feedback_response(value: Value) -> Result<Value, FeedbackError> {
    let Some(object) = value.as_object() else {
        return Ok(value);
    };
    let Some(code_value) = object.get("code") else {
        return Ok(value);
    };
    let code = code_value.as_i64().or_else(|| {
        code_value
            .as_f64()
            .filter(|value| value.fract() == 0.0)
            .map(|value| value as i64)
    });
    let Some(code) = code else {
        return Ok(value);
    };
    if code == 0 {
        return Ok(object.get("data").cloned().unwrap_or(Value::Null));
    }
    let message = object
        .get("msg")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Feedback API error {code}"));
    Err(FeedbackError::new("api", message).with_code(Some(code)))
}

pub struct FeedbackClient<'a> {
    transport: &'a dyn HttpTransport,
    api_base_url: String,
    config_dir: PathBuf,
    app_version: String,
    token_override: Option<String>,
    retry_attempts: usize,
}

impl<'a> FeedbackClient<'a> {
    pub fn new(transport: &'a dyn HttpTransport, config_dir: impl Into<PathBuf>) -> Self {
        Self {
            transport,
            api_base_url: resolve_feedback_api_base_url(),
            config_dir: config_dir.into(),
            app_version: crate::about::AboutInfo::current().version,
            token_override: None,
            retry_attempts: 3,
        }
    }

    pub fn with_api_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.api_base_url = base_url.into().trim_end_matches('/').to_owned();
        self
    }

    pub fn with_token(mut self, token: Option<String>) -> Self {
        self.token_override = token;
        self
    }

    pub fn with_app_version(mut self, version: impl Into<String>) -> Self {
        self.app_version = version.into();
        self
    }

    pub fn with_retry_attempts(mut self, attempts: usize) -> Self {
        self.retry_attempts = attempts.max(1);
        self
    }

    fn effective_token(&self) -> Option<String> {
        if let Some(token) = &self.token_override {
            let trimmed = token.trim();
            return (!trimmed.is_empty()).then(|| trimmed.to_owned());
        }
        crate::credentials::load_credential(NIBI_ACCESS_TOKEN_KEY)
            .ok()
            .flatten()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    }

    pub fn is_logged_in(&self) -> bool {
        self.effective_token().is_some()
    }

    pub fn device_mid(&self) -> String {
        crate::onboarding_record::ensure_device_mid(&self.config_dir)
    }

    fn auth_headers(&self) -> Result<Vec<(String, String)>, FeedbackError> {
        let token = self
            .effective_token()
            .ok_or_else(FeedbackError::login_required)?;
        let device_mid = self.device_mid();
        Ok(vec![
            ("Authorization".to_owned(), format!("Bearer {token}")),
            ("X-Device-Mid".to_owned(), device_mid),
            ("X-Nibi-Client-Version".to_owned(), self.app_version.clone()),
            ("x-request-id".to_owned(), crate::share::client_request_id()),
        ])
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_json(
        &self,
        method: &str,
        path: &str,
        extra_headers: &[(String, String)],
        body: Option<&Value>,
        timeout_secs: u64,
        cancel: Option<&AtomicBool>,
        include_auth: bool,
    ) -> Result<Value, FeedbackError> {
        if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            return Err(FeedbackError::canceled());
        }
        if self.api_base_url.trim().is_empty() {
            return Err(FeedbackError::new(
                "unconfigured",
                "未配置自建反馈服务，请使用「导出脱敏诊断包」与 GitHub Issues。",
            ));
        }
        let mut headers = if include_auth {
            self.auth_headers()?
        } else {
            vec![("x-request-id".to_owned(), crate::share::client_request_id())]
        };
        for (name, value) in extra_headers {
            if let Some(existing) = headers
                .iter_mut()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
            {
                existing.1 = value.clone();
            } else {
                headers.push((name.clone(), value.clone()));
            }
        }
        let url = format!("{}{}", self.api_base_url, path);
        let body_bytes = body.and_then(|value| serde_json::to_vec(value).ok());
        let mut attempts = 0usize;
        let response = loop {
            attempts += 1;
            let mut request = HttpRequest {
                method: method.to_owned(),
                url: url.clone(),
                headers: headers.clone(),
                body: body_bytes.clone(),
                multipart: Vec::new(),
                timeout_secs,
            };
            if body_bytes.is_some()
                && !headers
                    .iter()
                    .any(|(key, _)| key.eq_ignore_ascii_case("content-type"))
            {
                request
                    .headers
                    .push(("Content-Type".to_owned(), "application/json".to_owned()));
            }
            match self.transport.execute(&request) {
                Ok(response) => break response,
                Err(message) => {
                    if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                        return Err(FeedbackError::canceled());
                    }
                    if attempts >= self.retry_attempts {
                        return Err(FeedbackError::new("network", message));
                    }
                    std::thread::sleep(Duration::from_millis(300 * attempts as u64));
                }
            }
        };
        if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            return Err(FeedbackError::canceled());
        }
        if self.api_base_url.trim().is_empty() {
            return Err(FeedbackError::new(
                "unconfigured",
                "未配置自建反馈服务，请使用「导出脱敏诊断包」与 GitHub Issues。",
            ));
        }
        if !(200..300).contains(&response.status) {
            return Err(FeedbackError::new("http", parse_error_message(&response))
                .with_status(response.status));
        }
        if response.status == 204 || response.body.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        let parsed: Value = serde_json::from_slice(&response.body).map_err(|error| {
            FeedbackError::new(
                "invalid_response",
                format!("反馈响应不是合法 JSON：{error}"),
            )
        })?;
        unwrap_feedback_response(parsed)
    }

    pub fn create(
        &self,
        input: &CreateFeedbackInput,
        options: &CreateTicketOptions,
        cancel: Option<&AtomicBool>,
    ) -> Result<FeedbackTicketDetail, FeedbackError> {
        let device_mid = self.device_mid();
        if device_mid.is_empty() {
            return Err(FeedbackError::new("invalid", "Missing feedback device_mid"));
        }
        let title = redact_feedback_text(&input.title);
        let description = redact_feedback_text(&input.description);
        let mut content = Map::new();
        content.insert("description".to_owned(), json!(description));
        content.insert("category".to_owned(), json!(input.ticket_type.as_api()));
        if let Some(module) = input.module {
            content.insert("function".to_owned(), json!(module.as_api()));
        }
        if let Some(severity) = input.severity {
            content.insert("severity".to_owned(), json!(severity.as_api()));
        }
        let mut body = Map::new();
        body.insert("title".to_owned(), json!(title));
        body.insert("device_mid".to_owned(), json!(device_mid));
        body.insert("content".to_owned(), Value::Object(content));
        if let Some(contact) = input
            .contact
            .as_deref()
            .map(str::trim)
            .filter(|contact| !contact.is_empty())
        {
            body.insert("contact".to_owned(), json!(contact));
        }
        body.insert("environment".to_owned(), to_feedback_environment(input));
        let body = Value::Object(body);
        let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
        if let Some(locale) = input
            .locale
            .as_deref()
            .map(str::trim)
            .filter(|locale| !locale.is_empty())
        {
            headers.push(("Accept-Language".to_owned(), locale.to_owned()));
        }
        if let Some(key) = options
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
        {
            headers.push(("Idempotency-Key".to_owned(), key.to_owned()));
        }
        let data = self.execute_json(
            "POST",
            "/feedback/ticket",
            &headers,
            Some(&body),
            FEEDBACK_CREATE_TIMEOUT_SECS,
            cancel,
            true,
        )?;
        let ticket_id = read_string(data.get("ticket_id"))
            .or_else(|| read_string(data.get("id")))
            .ok_or_else(|| FeedbackError::new("invalid_response", "创建反馈响应缺少 ticket_id"))?;
        let mut summary_value = data.clone();
        summary_value["ticket_id"] = json!(ticket_id);
        Ok(map_created_ticket(&summary_value, input, &body))
    }

    pub fn list(&self, query: &FeedbackListQuery) -> Result<FeedbackListResult, FeedbackError> {
        let mut params = Vec::new();
        if let Some(limit) = query.limit {
            params.push(format!("limit={limit}"));
        }
        if let Some(offset) = query.offset {
            params.push(format!("offset={offset}"));
        }
        let path = if params.is_empty() {
            "/feedback/ticket".to_owned()
        } else {
            format!("/feedback/ticket?{}", params.join("&"))
        };
        let data = self.execute_json("GET", &path, &[], None, 30, None, true)?;
        let items = data
            .get("items")
            .and_then(Value::as_array)
            .map(|items| items.iter().map(map_ticket_summary).collect::<Vec<_>>())
            .unwrap_or_default();
        let filtered: Vec<FeedbackTicketSummary> = items
            .into_iter()
            .filter(|item| {
                query.status.is_none_or(|status| item.status == status)
                    && query
                        .ticket_type
                        .is_none_or(|ticket_type| item.ticket_type == ticket_type)
            })
            .collect();
        Ok(FeedbackListResult {
            total: filtered.len(),
            items: filtered,
        })
    }

    pub fn get(&self, id: &str) -> Result<FeedbackTicketDetail, FeedbackError> {
        let data = self.execute_json(
            "GET",
            &format!("/feedback/ticket/{}", encode_path_segment(id)),
            &[],
            None,
            30,
            None,
            true,
        )?;
        Ok(map_ticket_detail(&data))
    }

    pub fn comment(&self, id: &str, body: &str) -> Result<FeedbackComment, FeedbackError> {
        let payload = json!({ "content": { "text": redact_feedback_text(body) } });
        let data = self.execute_json(
            "POST",
            &format!("/feedback/ticket/{}/message", encode_path_segment(id)),
            &[("Content-Type".to_owned(), "application/json".to_owned())],
            Some(&payload),
            30,
            None,
            true,
        )?;
        Ok(map_message_to_comment(&data, 1))
    }

    pub fn upload_credential(
        &self,
        ticket_id: &str,
        filename: &str,
        size: u64,
        content_type: &str,
        message_id: Option<&str>,
    ) -> Result<FeedbackUploadCredential, FeedbackError> {
        let mut body = Map::new();
        body.insert("ticket_id".to_owned(), json!(ticket_id));
        if let Some(message_id) = message_id.map(str::trim).filter(|value| !value.is_empty()) {
            body.insert("message_id".to_owned(), json!(message_id));
        }
        body.insert("file_name".to_owned(), json!(filename));
        body.insert("size".to_owned(), json!(size));
        body.insert("content_type".to_owned(), json!(content_type));
        let data = self.execute_json(
            "POST",
            "/feedback/attachment/upload-credential",
            &[("Content-Type".to_owned(), "application/json".to_owned())],
            Some(&Value::Object(body)),
            30,
            None,
            true,
        )?;
        parse_upload_credential(&data)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upload_file(
        &self,
        ticket_id: &str,
        kind: AttachmentKind,
        filename: &str,
        content_type: &str,
        data: &[u8],
        message_id: Option<&str>,
        cancel: Option<&AtomicBool>,
    ) -> Result<FeedbackAttachment, FeedbackError> {
        if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            return Err(FeedbackError::canceled());
        }
        if self.api_base_url.trim().is_empty() {
            return Err(FeedbackError::new(
                "unconfigured",
                "未配置自建反馈服务，请使用「导出脱敏诊断包」与 GitHub Issues。",
            ));
        }
        let size = data.len() as u64;
        let max_bytes = kind.max_bytes();
        if size > max_bytes {
            return Err(FeedbackError::new(
                "invalid",
                format!("Feedback attachment exceeds max size {max_bytes}"),
            ));
        }
        let credential =
            self.upload_credential(ticket_id, filename, size, content_type, message_id)?;
        if size > credential.max_size {
            return Err(FeedbackError::new(
                "invalid",
                format!(
                    "Feedback attachment exceeds max size {}",
                    credential.max_size
                ),
            ));
        }
        if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            return Err(FeedbackError::canceled());
        }
        if self.api_base_url.trim().is_empty() {
            return Err(FeedbackError::new(
                "unconfigured",
                "未配置自建反馈服务，请使用「导出脱敏诊断包」与 GitHub Issues。",
            ));
        }
        upload_oss_form(
            self.transport,
            &credential,
            filename,
            content_type,
            data,
            cancel,
        )?;
        self.execute_json(
            "POST",
            &format!(
                "/feedback/attachment/{}/complete",
                encode_path_segment(&credential.attachment_id)
            ),
            &[],
            None,
            FEEDBACK_UPLOAD_TIMEOUT_SECS,
            cancel,
            true,
        )?;
        Ok(FeedbackAttachment {
            id: stable_numeric_id(Some(&json!(credential.attachment_id)), 1),
            kind,
            filename: filename.to_owned(),
            size,
            sha256: None,
            redacted: false,
            content_type: Some(content_type.to_owned()),
            download_url: None,
            preview_url: None,
            created_at: now_iso(),
        })
    }
}

fn encode_path_segment(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*byte as char)
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

fn escape_multipart_value(value: &str) -> String {
    value
        .chars()
        .map(|ch| match ch {
            '"' | '\r' | '\n' => '_',
            other => other,
        })
        .collect()
}

fn build_oss_form_fields(credential: &FeedbackUploadCredential) -> Vec<(String, String)> {
    let callback = json!({
        "callbackUrl": credential.callback.url,
        "callbackBody": credential.callback.body,
        "callbackBodyType": credential.callback.content_type,
    });
    let encoded_callback = BASE64.encode(callback.to_string().as_bytes());
    [
        ("key", credential.oss.path.clone()),
        ("policy", credential.oss.policy.clone()),
        ("x-oss-signature", credential.oss.x_oss_signature.clone()),
        (
            "x-oss-signature-version",
            credential.oss.x_oss_signature_version.clone(),
        ),
        ("x-oss-credential", credential.oss.x_oss_credential.clone()),
        (
            "x-oss-security-token",
            credential.oss.x_oss_security_token.clone(),
        ),
        ("x-oss-date", credential.oss.x_oss_date.clone()),
        ("callback", encoded_callback),
        ("success_action_status", "200".to_owned()),
    ]
    .into_iter()
    .filter(|(_, value)| !value.is_empty())
    .map(|(name, value)| (name.to_owned(), value))
    .collect()
}

fn upload_oss_form(
    transport: &dyn HttpTransport,
    credential: &FeedbackUploadCredential,
    filename: &str,
    content_type: &str,
    data: &[u8],
    cancel: Option<&AtomicBool>,
) -> Result<(), FeedbackError> {
    if credential.oss.host.trim().is_empty() {
        return Err(FeedbackError::new(
            "invalid_response",
            "上传凭证缺少 OSS host",
        ));
    }
    let mut multipart: Vec<MultipartPart> = build_oss_form_fields(credential)
        .into_iter()
        .map(|(name, value)| MultipartPart {
            name,
            filename: None,
            content_type: None,
            data: value.into_bytes(),
        })
        .collect();
    multipart.push(MultipartPart {
        name: "file".to_owned(),
        filename: Some(escape_multipart_value(filename)),
        content_type: Some(escape_multipart_value(content_type)),
        data: data.to_vec(),
    });
    let request = HttpRequest {
        method: "POST".to_owned(),
        url: credential.oss.host.clone(),
        headers: Vec::new(),
        body: None,
        multipart,
        timeout_secs: FEEDBACK_UPLOAD_TIMEOUT_SECS,
    };
    let response = transport
        .execute(&request)
        .map_err(|message| FeedbackError::new("network", message))?;
    if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
        return Err(FeedbackError::canceled());
    }
    if !(200..300).contains(&response.status) {
        let text = String::from_utf8_lossy(&response.body);
        let suffix = text.trim();
        return Err(FeedbackError::new(
            "http",
            if suffix.is_empty() {
                format!("OSS upload failed: HTTP {}", response.status)
            } else {
                format!("OSS upload failed: HTTP {}: {suffix}", response.status)
            },
        )
        .with_status(response.status));
    }
    Ok(())
}

// ── 本地工单缓存（历史兼容） ────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredFeedbackTicket {
    #[serde(flatten)]
    summary: FeedbackTicketSummary,
    #[serde(rename = "deviceMid")]
    device_mid: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct FeedbackTicketStoreFile {
    #[serde(default)]
    tickets: Vec<Value>,
}

pub struct FeedbackTicketStore {
    path: PathBuf,
}

impl FeedbackTicketStore {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            path: feedback_root_dir(config_dir).join("tickets.json"),
        }
    }

    pub fn with_path(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read(&self) -> Vec<StoredFeedbackTicket> {
        let Ok(text) = fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        let Ok(file) = serde_json::from_str::<FeedbackTicketStoreFile>(&text) else {
            return Vec::new();
        };
        file.tickets
            .into_iter()
            .filter_map(|value| parse_stored_ticket(&value))
            .collect()
    }

    fn write(&self, tickets: &[StoredFeedbackTicket]) -> Result<(), String> {
        let body = serde_json::to_string_pretty(&json!({
            "tickets": tickets.iter().map(stored_ticket_to_json).collect::<Vec<_>>(),
        }))
        .map_err(|error| format!("序列化反馈缓存失败：{error}"))?;
        write_atomic(&self.path, format!("{body}\n").as_bytes())
    }

    pub fn list(&self, device_mid: &str, query: &FeedbackListQuery) -> Vec<FeedbackTicketSummary> {
        let mut tickets: Vec<StoredFeedbackTicket> = self
            .read()
            .into_iter()
            .filter(|ticket| ticket.device_mid == device_mid)
            .filter(|ticket| {
                query
                    .status
                    .is_none_or(|status| ticket.summary.status == status)
                    && query
                        .ticket_type
                        .is_none_or(|ticket_type| ticket.summary.ticket_type == ticket_type)
            })
            .collect();
        tickets.sort_by(|left, right| right.summary.updated_at.cmp(&left.summary.updated_at));
        let offset = query.offset.unwrap_or(0) as usize;
        let limit = query.limit.map(|value| value as usize);
        tickets
            .into_iter()
            .skip(offset)
            .take(limit.unwrap_or(usize::MAX))
            .map(|ticket| ticket.summary)
            .collect()
    }

    pub fn upsert(&self, device_mid: &str, summary: &FeedbackTicketSummary) -> Result<(), String> {
        let mut existing = self.read();
        existing
            .retain(|ticket| !(ticket.device_mid == device_mid && ticket.summary.id == summary.id));
        let mut next = Vec::with_capacity(existing.len() + 1);
        next.push(StoredFeedbackTicket {
            summary: summary.clone(),
            device_mid: device_mid.to_owned(),
        });
        next.extend(existing);
        next.truncate(LOCAL_TICKET_STORE_CAP);
        self.write(&next)
    }

    pub fn record_detail(
        &self,
        device_mid: &str,
        detail: &FeedbackTicketDetail,
    ) -> Result<(), String> {
        self.upsert(device_mid, &detail.summary)
    }
}

fn parse_stored_ticket(value: &Value) -> Option<StoredFeedbackTicket> {
    let object = value.as_object()?;
    let device_mid = object.get("deviceMid")?.as_str()?.to_owned();
    let id = read_string(object.get("id"))?;
    let title = read_string(object.get("title"))?;
    let ticket_type = TicketType::parse(object.get("type")?.as_str()?)?;
    let status_raw = object.get("status")?.as_str()?;
    let created_at = read_string(object.get("created_at"))?;
    let updated_at = read_string(object.get("updated_at"))?;
    let status = if status_raw == "待评估" {
        TicketStatus::Submitted
    } else {
        TicketStatus::parse_stored(status_raw)
    };
    let summary = FeedbackTicketSummary {
        id,
        title,
        ticket_type,
        severity: object
            .get("severity")
            .and_then(Value::as_str)
            .and_then(Severity::parse),
        module: object
            .get("module")
            .and_then(Value::as_str)
            .and_then(Module::parse),
        status,
        assignee_id: read_string(object.get("assignee_id")),
        assignee_display: read_string(object.get("assignee_display")),
        reporter_display: read_string(object.get("reporter_display")),
        unread: object.get("unread").and_then(Value::as_bool),
        last_user_activity_at: read_string(object.get("last_user_activity_at")),
        created_at,
        updated_at,
    };
    Some(StoredFeedbackTicket {
        summary,
        device_mid,
    })
}

fn stored_ticket_to_json(ticket: &StoredFeedbackTicket) -> Value {
    let mut value = serde_json::to_value(&ticket.summary).unwrap_or_else(|_| json!({}));
    if let Some(object) = value.as_object_mut() {
        object.insert("deviceMid".to_owned(), json!(ticket.device_mid));
    }
    value
}

// ── 草稿、联系方式偏好与附件草稿 ────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenshotAttachmentDraft {
    pub id: String,
    pub filename: String,
    pub content_type: String,
    pub data: Vec<u8>,
    pub size: u64,
}

impl ScreenshotAttachmentDraft {
    pub fn new(
        filename: impl Into<String>,
        content_type: impl Into<String>,
        data: Vec<u8>,
    ) -> Self {
        let size = data.len() as u64;
        Self {
            id: next_local_id("shot"),
            filename: filename.into(),
            content_type: content_type.into(),
            data,
            size,
        }
    }

    pub fn data_base64(&self) -> String {
        BASE64.encode(&self.data)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupplementAttachmentDraft {
    pub id: String,
    pub filename: String,
    pub content_type: String,
    pub data: Vec<u8>,
    pub size: u64,
    pub kind: AttachmentKind,
}

impl SupplementAttachmentDraft {
    pub fn new(
        filename: impl Into<String>,
        content_type: impl Into<String>,
        data: Vec<u8>,
    ) -> Self {
        let filename = filename.into();
        let content_type = content_type.into();
        let size = data.len() as u64;
        Self {
            id: next_local_id("att"),
            kind: AttachmentKind::infer(&filename, Some(&content_type)),
            filename,
            content_type,
            data,
            size,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackSubmitDraft {
    pub title: Option<String>,
    pub description: String,
    pub contact: String,
    pub ticket_type: TicketType,
    pub module: Module,
    pub severity: Severity,
    pub include_logs: bool,
    pub screenshots: Vec<ScreenshotAttachmentDraft>,
}

impl Default for FeedbackSubmitDraft {
    fn default() -> Self {
        Self {
            title: None,
            description: String::new(),
            contact: String::new(),
            ticket_type: DEFAULT_FEEDBACK_TYPE,
            module: DEFAULT_FEEDBACK_MODULE,
            severity: DEFAULT_FEEDBACK_SEVERITY,
            include_logs: true,
            screenshots: Vec::new(),
        }
    }
}

impl FeedbackSubmitDraft {
    pub fn is_empty(&self) -> bool {
        self.title
            .as_deref()
            .is_none_or(|value| value.trim().is_empty())
            && self.description.trim().is_empty()
            && self.contact.trim().is_empty()
            && self.screenshots.is_empty()
    }

    pub fn screenshot_total_bytes(&self) -> u64 {
        self.screenshots.iter().map(|item| item.size).sum()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedTextDraft {
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    contact: Option<String>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    ticket_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    module: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    severity: Option<String>,
    #[serde(rename = "includeLogs", skip_serializing_if = "Option::is_none")]
    include_logs: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedScreenshotManifest {
    #[serde(default)]
    screenshots: Vec<PersistedScreenshotMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedScreenshotMeta {
    filename: String,
    #[serde(rename = "contentType")]
    content_type: String,
    size: u64,
}

pub struct FeedbackDraftStore {
    root: PathBuf,
}

impl FeedbackDraftStore {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            root: feedback_root_dir(config_dir).join("draft"),
        }
    }

    pub fn with_root(root: PathBuf) -> Self {
        Self { root }
    }

    fn text_path(&self) -> PathBuf {
        self.root.join("draft.json")
    }

    fn contact_path(&self) -> PathBuf {
        feedback_root_dir_from_draft(&self.root).join("contact.txt")
    }

    fn screenshots_dir(&self) -> PathBuf {
        self.root.join("screenshots")
    }

    fn manifest_path(&self) -> PathBuf {
        self.screenshots_dir().join("manifest.json")
    }

    pub fn load_contact_preference(&self) -> String {
        fs::read_to_string(self.contact_path())
            .map(|value| value.trim().to_owned())
            .unwrap_or_default()
    }

    pub fn save_contact_preference(&self, contact: &str) -> Result<(), String> {
        self.write_contact(contact)
    }

    fn read_contact(&self) -> String {
        self.load_contact_preference()
    }

    fn write_contact(&self, contact: &str) -> Result<(), String> {
        let normalized = contact.trim();
        if normalized.is_empty() {
            let _ = fs::remove_file(self.contact_path());
            return Ok(());
        }
        write_atomic(&self.contact_path(), normalized.as_bytes())
    }

    fn read_screenshots(&self) -> Vec<ScreenshotAttachmentDraft> {
        let Ok(text) = fs::read_to_string(self.manifest_path()) else {
            return Vec::new();
        };
        let Ok(manifest) = serde_json::from_str::<PersistedScreenshotManifest>(&text) else {
            return Vec::new();
        };
        let mut screenshots = Vec::new();
        let mut total = 0u64;
        for (index, meta) in manifest
            .screenshots
            .into_iter()
            .take(MAX_SCREENSHOT_ATTACHMENTS)
            .enumerate()
        {
            let path = self.screenshots_dir().join(format!("{index}.bin"));
            let Ok(data) = fs::read(&path) else {
                continue;
            };
            let size = data.len() as u64;
            if size > MAX_SCREENSHOT_OUTPUT_BYTES || total + size > MAX_DRAFT_SCREENSHOT_TOTAL_BYTES
            {
                continue;
            }
            total += size;
            screenshots.push(ScreenshotAttachmentDraft {
                id: format!("draft-{index}"),
                filename: meta.filename,
                content_type: meta.content_type,
                data,
                size,
            });
        }
        screenshots
    }

    fn write_screenshots(&self, screenshots: &[ScreenshotAttachmentDraft]) -> Result<(), String> {
        let total: u64 = screenshots.iter().map(|item| item.size).sum();
        if total > MAX_DRAFT_SCREENSHOT_TOTAL_BYTES {
            // 与旧 localStorage/IndexedDB 行为一致：截图总计超限时跳过截图持久化，
            // 文本草稿仍然保存。
            return Ok(());
        }
        let dir = self.screenshots_dir();
        if screenshots.is_empty() {
            let _ = fs::remove_file(self.manifest_path());
            let _ = fs::remove_dir_all(&dir);
            return Ok(());
        }
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|error| format!("创建截图草稿目录失败：{error}"))?;
        let mut manifest = PersistedScreenshotManifest::default();
        for (index, screenshot) in screenshots
            .iter()
            .take(MAX_SCREENSHOT_ATTACHMENTS)
            .enumerate()
        {
            fs::write(dir.join(format!("{index}.bin")), &screenshot.data)
                .map_err(|error| format!("写入截图草稿失败：{error}"))?;
            manifest.screenshots.push(PersistedScreenshotMeta {
                filename: screenshot.filename.clone(),
                content_type: screenshot.content_type.clone(),
                size: screenshot.size,
            });
        }
        let body = serde_json::to_string_pretty(&manifest)
            .map_err(|error| format!("序列化截图草稿失败：{error}"))?;
        write_atomic(&self.manifest_path(), body.as_bytes())
    }

    pub fn load(&self) -> Option<FeedbackSubmitDraft> {
        let text = fs::read_to_string(self.text_path()).ok();
        let screenshots = self.read_screenshots();
        let saved_contact = self.read_contact();
        if text.is_none() && screenshots.is_empty() && saved_contact.is_empty() {
            return None;
        }
        let persisted = text
            .as_deref()
            .and_then(|value| serde_json::from_str::<PersistedTextDraft>(value).ok())
            .unwrap_or(PersistedTextDraft {
                title: None,
                description: None,
                contact: None,
                ticket_type: None,
                module: None,
                severity: None,
                include_logs: None,
            });
        Some(FeedbackSubmitDraft {
            title: persisted.title.filter(|value| !value.trim().is_empty()),
            description: persisted.description.unwrap_or_default(),
            contact: persisted
                .contact
                .filter(|value| !value.trim().is_empty())
                .unwrap_or(saved_contact),
            ticket_type: persisted
                .ticket_type
                .as_deref()
                .and_then(TicketType::parse)
                .unwrap_or(DEFAULT_FEEDBACK_TYPE),
            module: persisted
                .module
                .as_deref()
                .and_then(Module::parse)
                .unwrap_or(DEFAULT_FEEDBACK_MODULE),
            severity: persisted
                .severity
                .as_deref()
                .and_then(Severity::parse)
                .unwrap_or(DEFAULT_FEEDBACK_SEVERITY),
            include_logs: persisted.include_logs.unwrap_or(true),
            screenshots,
        })
    }

    fn write_text_draft(&self, draft: &FeedbackSubmitDraft) -> Result<(), String> {
        let persisted = PersistedTextDraft {
            title: draft
                .title
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            description: (!draft.description.is_empty()).then(|| draft.description.clone()),
            contact: (!draft.contact.trim().is_empty()).then(|| draft.contact.trim().to_owned()),
            ticket_type: Some(draft.ticket_type.as_api().to_owned()),
            module: Some(draft.module.as_api().to_owned()),
            severity: Some(draft.severity.as_api().to_owned()),
            include_logs: Some(draft.include_logs),
        };
        let body = serde_json::to_string_pretty(&persisted)
            .map_err(|error| format!("序列化反馈草稿失败：{error}"))?;
        write_atomic(
            &self.text_path(),
            format!(
                "{body}
"
            )
            .as_bytes(),
        )?;
        self.write_contact(&draft.contact)?;
        Ok(())
    }

    /// 仅保存文本与联系方式（输入防抖用，避免每次击键重写截图文件）。
    pub fn save_text_only(&self, draft: &FeedbackSubmitDraft) -> Result<(), String> {
        self.write_text_draft(draft)
    }

    pub fn save(&self, draft: &FeedbackSubmitDraft) -> Result<(), String> {
        self.write_text_draft(draft)?;
        self.write_screenshots(&draft.screenshots)?;
        Ok(())
    }

    pub fn clear(&self) -> Result<(), String> {
        let _ = fs::remove_file(self.text_path());
        let _ = fs::remove_file(self.contact_path());
        let _ = fs::remove_file(self.manifest_path());
        let _ = fs::remove_dir_all(self.screenshots_dir());
        Ok(())
    }
}

fn feedback_root_dir_from_draft(draft_root: &Path) -> PathBuf {
    draft_root
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| draft_root.to_path_buf())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("创建目录失败：{error}"))?;
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    let temp = path.with_extension(format!("tmp-{}-{stamp}", std::process::id()));
    fs::write(&temp, bytes).map_err(|error| format!("写入临时文件失败：{error}"))?;
    match fs::rename(&temp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            let _ = fs::remove_file(path);
            fs::rename(&temp, path).map_err(|error| {
                let _ = fs::remove_file(&temp);
                format!("替换文件失败：{error}")
            })
        }
    }
}

fn next_local_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    let count = COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
    format!("{prefix}-{stamp}-{count}")
}

/// 读取反馈提交时格式化后的模型上下文：调用方把当前模型值与可选项传入。
pub fn build_model_context(
    current_value: Option<&str>,
    options: &[(String, String)],
) -> FeedbackAgentModelContext {
    FeedbackAgentModelContext::from_options(current_value, options)
}

/// 诊断用：反馈描述脱敏使用正文模式；供 UI 在预览/日志中避免泄露。
pub fn redact_feedback_description_for_display(text: &str) -> String {
    redact_feedback_diagnostic_text(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct FakeTransport {
        requests: Mutex<Vec<HttpRequest>>,
        responses: Mutex<VecDeque<Result<HttpResponse, String>>>,
    }

    impl FakeTransport {
        fn new(responses: Vec<Result<HttpResponse, String>>) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                responses: Mutex::new(responses.into()),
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
                .unwrap_or_else(|| Err("no fake response".to_owned()))
        }
    }

    fn json_response(status: u16, body: Value) -> Result<HttpResponse, String> {
        Ok(HttpResponse {
            status,
            headers: Vec::new(),
            body: serde_json::to_vec(&body).unwrap(),
        })
    }

    fn temp_config(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "nibi-gpui-feedback-{label}-{}-{nanos}",
            std::process::id()
        ));
        let config = root.join(".nibi").join("v2");
        fs::create_dir_all(&config).unwrap();
        config
    }

    fn test_root(config: &Path) -> PathBuf {
        config
            .parent()
            .and_then(Path::parent)
            .expect("test root")
            .to_path_buf()
    }

    fn header<'a>(request: &'a HttpRequest, name: &str) -> Option<&'a str> {
        request
            .headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn sample_input() -> CreateFeedbackInput {
        let mut device = current_device_snapshot();
        device.agent_provider = Some(FEEDBACK_AGENT_PROVIDER.to_owned());
        device.agent_framework = Some(FEEDBACK_FRAMEWORK.to_owned());
        device.agent_model = Some("glm-5".to_owned());
        CreateFeedbackInput {
            title: "登录失败 api_key=sk-secret".to_owned(),
            description: "无法登录 access_tokens=nope".to_owned(),
            ticket_type: TicketType::Bug,
            severity: Some(Severity::P2Medium),
            module: Some(Module::Other),
            framework: Some(FEEDBACK_FRAMEWORK.to_owned()),
            source: Some(FEEDBACK_SOURCE.to_owned()),
            reporter: None,
            device: Some(device),
            contact: Some("me@example.com".to_owned()),
            locale: Some("zh-CN".to_owned()),
        }
    }

    #[test]
    fn resolves_feedback_endpoint_from_env_like_old_shared_rules() {
        let resolve = |values: &[(&str, &str)]| {
            resolve_feedback_api_base_url_with(|name| {
                values
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            })
        };
        assert_eq!(resolve(&[]), "");
        assert_eq!(resolve(&[("NIBI_ENV", "test")]), "");
        assert_eq!(
            resolve(&[
                ("NIBI_ENV", "test"),
                ("NIBI_TEST_BASE_URL", "https://test.example/")
            ]),
            "https://test.example/api/v1"
        );
        let issue_url = build_github_issue_url("4.3.0", "linux", "x86_64");
        assert!(issue_url.starts_with(GITHUB_NEW_ISSUE_URL));
        assert!(issue_url.contains("4.3.0"));
        assert!(issue_url.contains("linux"));
        assert_eq!(
            resolve(&[("NIBI_BASE_URL", "https://base.example/api/v1/")]),
            "https://base.example/api/v1"
        );
        assert_eq!(
            resolve(&[("NIBI_FEEDBACK_API_BASE", "https://fb.example/api/v1")]),
            "https://fb.example/api/v1"
        );
        assert_eq!(
            resolve_client_config_platform(Some("win32"), Some("x64")).as_deref(),
            Some("windows-x86_64")
        );
        assert_eq!(
            resolve_client_config_platform(Some("darwin"), Some("arm64")).as_deref(),
            Some("darwin-aarch64")
        );
    }

    #[test]
    fn builds_title_description_environment_and_device_snapshot() {
        assert_eq!(build_feedback_title("\n  第一行  \n第二行"), "第一行");
        let long = "中".repeat(100);
        assert_eq!(build_feedback_title(&long).chars().count(), 80);
        assert_eq!(build_feedback_title("   "), DEFAULT_FEEDBACK_TITLE_FALLBACK);
        let context = FeedbackAgentModelContext::from_options(
            Some("custom:my-model"),
            &[("custom:my-model".to_owned(), "My Model".to_owned())],
        );
        let description = build_developer_facing_description(
            "原始问题",
            &context,
            TicketType::Bug,
            Module::Other,
            Severity::P2Medium,
            "未上报",
        );
        assert!(description.starts_with("原始反馈\n\n反馈类型: bug"));
        assert!(description.contains("当前模型型号: My Model"));
        assert!(description.contains("用户原始描述\n原始问题"));
        let snapshot = current_device_snapshot();
        assert!(
            snapshot
                .app_version
                .as_deref()
                .is_some_and(|value| !value.is_empty())
        );
        assert_eq!(
            snapshot.os_platform.as_deref(),
            Some(node_os_platform().as_str())
        );
        assert_eq!(snapshot.os_arch.as_deref(), Some(node_os_arch().as_str()));
        assert!(snapshot.os_version.is_some());
        let input = build_feedback_ticket_input(
            None,
            "问题描述",
            " me@example.com ",
            TicketType::Bug,
            Severity::P2Medium,
            Module::Other,
            &context,
            "en-US",
            snapshot,
        );
        assert_eq!(input.title, "问题描述");
        assert_eq!(input.contact.as_deref(), Some("me@example.com"));
        assert_eq!(input.locale.as_deref(), Some("en-US"));
        let environment = to_feedback_environment(&input);
        assert_eq!(environment["agent_provider"], "NIBI Agent");
        assert_eq!(environment["agent_framework"], "nibi-agent");
        assert_eq!(environment["agent_model"], "custom:my-model");
        assert_eq!(environment["source"], "desktop-app");
        assert!(environment["platform"].as_str().unwrap().contains('-'));
    }

    #[test]
    fn creates_ticket_with_auth_headers_redaction_and_idempotency() {
        let config = temp_config("create");
        let transport = FakeTransport::new(vec![json_response(
            200,
            json!({"code": 0, "data": {"ticket_id": "fbk_1", "status": "submitted", "created_at": 1_700_000_000, "updated_at": 1_700_000_010}}),
        )]);
        let client = FeedbackClient::new(&transport, &config)
            .with_api_base_url("https://api.example.test/api/v1")
            .with_token(Some("secret-token".to_owned()))
            .with_app_version("9.9.9");
        let detail = client
            .create(
                &sample_input(),
                &CreateTicketOptions {
                    idempotency_key: Some("op-123".to_owned()),
                },
                None,
            )
            .expect("create");
        assert_eq!(detail.summary.id, "fbk_1");
        assert_eq!(detail.summary.status, TicketStatus::Submitted);
        assert_eq!(detail.summary.created_at, "2023-11-14T22:13:20.000Z");
        assert!(!detail.summary.title.contains("sk-secret"));
        assert!(!detail.description.contains("nope"));
        let requests = transport.requests();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.method, "POST");
        assert_eq!(
            request.url,
            "https://api.example.test/api/v1/feedback/ticket"
        );
        assert_eq!(
            header(request, "Authorization"),
            Some("Bearer secret-token")
        );
        assert_eq!(header(request, "X-Nibi-Client-Version"), Some("9.9.9"));
        assert!(header(request, "X-Device-Mid").is_some_and(|value| !value.is_empty()));
        assert_eq!(header(request, "Idempotency-Key"), Some("op-123"));
        assert_eq!(header(request, "Accept-Language"), Some("zh-CN"));
        assert_eq!(request.timeout_secs, 30);
        let body: Value = serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
        assert!(!body["title"].as_str().unwrap().contains("sk-secret"));
        assert_eq!(body["content"]["category"], "bug");
        assert_eq!(body["content"]["severity"], "P2-中");
        assert_eq!(body["contact"], "me@example.com");
        assert_eq!(body["environment"]["agent_framework"], "nibi-agent");
        // 未登录时拒绝，不发 HTTP。
        let logged_out = FeedbackClient::new(&transport, &config)
            .with_api_base_url("https://api.example.test/api/v1")
            .with_token(Some(String::new()));
        assert!(!logged_out.is_logged_in());
        let error = logged_out
            .create(&sample_input(), &CreateTicketOptions::default(), None)
            .unwrap_err();
        assert!(error.is_login_required());
        assert_eq!(error.message, FEEDBACK_LOGIN_REQUIRED_MESSAGE);
        assert_eq!(transport.requests().len(), 1);
        let _ = fs::remove_dir_all(test_root(&config));
    }

    #[test]
    fn lists_gets_comments_and_surfaces_business_errors() {
        let config = temp_config("read");
        let transport = FakeTransport::new(vec![
            json_response(
                200,
                json!({"code": 0, "data": {"items": [
                    {"ticket_id": "fbk_2", "title": "第二条", "status": "in_progress", "created_at": "2026-01-01T00:00:00", "updated_at": "2026-01-02T00:00:00"},
                    {"ticket_id": "fbk_1", "title": "第一条", "status": "closed", "created_at": "2025-12-01T00:00:00", "updated_at": "2025-12-02T00:00:00"}
                ]}}),
            ),
            json_response(
                200,
                json!({"code": 0, "data": {
                    "ticket_id": "fbk_2",
                    "title": "第二条",
                    "status": "resolved",
                    "created_at": 1_700_000_000,
                    "updated_at": 1_700_000_100,
                    "content": {"description": "描述", "category": "feature", "severity": "P1-高", "function": "其它"},
                    "environment": {"app_version": "1.2.3", "os_platform": "win32", "agent_model": "m"},
                    "attachments": [{"attachment_id": "a1", "file_name": "screen.jpg", "size": 12, "content_type": "image/jpeg", "download_url": "https://x/y"}],
                    "messages": [
                        {"message_id": "m1", "sender_type": "staff", "content": {"text": "已收到"}, "created_at": 1_700_000_050},
                        {"message_id": "m2", "sender_type": "user", "content": {"text": "补充"}, "attachments": [{"attachment_id": 5, "filename": "a.zip", "size": 9}]}
                    ]
                }}),
            ),
            json_response(
                200,
                json!({"code": 0, "data": {"message_id": "m3", "content": {"text": "已脱敏"}, "sender_type": "user", "created_at": 1_700_000_200}}),
            ),
            json_response(200, json!({"code": 4001, "msg": "工单不存在"})),
        ]);
        let client = FeedbackClient::new(&transport, &config)
            .with_api_base_url("https://api.example.test/api/v1")
            .with_token(Some("token".to_owned()));
        let list = client
            .list(&FeedbackListQuery {
                mine: Some(true),
                limit: Some(50),
                offset: Some(10),
                ..FeedbackListQuery::default()
            })
            .expect("list");
        assert_eq!(list.items.len(), 2);
        assert_eq!(list.items[0].status, TicketStatus::InDevelopment);
        assert_eq!(list.items[1].status, TicketStatus::ClosedByReply);
        let detail = client.get("fbk_2").expect("detail");
        assert_eq!(detail.summary.ticket_type, TicketType::Feature);
        assert_eq!(detail.summary.severity, Some(Severity::P1High));
        assert_eq!(detail.summary.status, TicketStatus::Resolved);
        assert_eq!(
            detail.device.as_ref().unwrap().app_version.as_deref(),
            Some("1.2.3")
        );
        assert_eq!(detail.attachments[0].kind, AttachmentKind::Image);
        assert_eq!(detail.comments.len(), 2);
        assert!(detail.comments[0].is_staff);
        assert_eq!(detail.comments[0].message_id.as_deref(), Some("m1"));
        assert_eq!(detail.events.len(), 3);
        let comment = client.comment("fbk_2", "token=abc").expect("comment");
        assert_eq!(comment.id, stable_numeric_id(Some(&json!("m3")), 1));
        assert_eq!(
            transport.requests()[2].url,
            "https://api.example.test/api/v1/feedback/ticket/fbk_2/message"
        );
        let body: Value =
            serde_json::from_slice(transport.requests()[2].body.as_ref().unwrap()).unwrap();
        assert!(!body["content"]["text"].as_str().unwrap().contains("abc"));
        let error = client.get("missing").unwrap_err();
        assert_eq!(error.kind, "api");
        assert_eq!(error.message, "工单不存在");
        assert_eq!(error.code, Some(4001));
        assert_eq!(
            transport.requests()[0].url,
            "https://api.example.test/api/v1/feedback/ticket?limit=50&offset=10"
        );
        let _ = fs::remove_dir_all(test_root(&config));
    }

    #[test]
    fn uploads_attachment_via_oss_prefixed_form_then_completes() {
        let config = temp_config("upload");
        let credential = json!({
            "attachment_id": "att_1",
            "max_size": 32 * 1024 * 1024,
            "callback": {"url": "https://cb.example/x", "body": "ok", "content_type": "application/json"},
            "oss": {
                "host": "https://bucket.oss-cn.example/",
                "path": "feedback/att_1/archive.zip",
                "policy": "cG9saWN5",
                "x_oss_signature": "sig",
                "x_oss_signature_version": "OSS4-HMAC-SHA256",
                "x_oss_credential": "cred",
                "x_oss_security_token": "sts",
                "x_oss_date": "2026-01-01T00:00:00Z"
            }
        });
        let transport = FakeTransport::new(vec![
            json_response(200, json!({"code": 0, "data": credential})),
            Ok(HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: b"{\"code\":0}".to_vec(),
            }),
            json_response(200, json!({"code": 0, "data": {"attachment_id": "att_1"}})),
        ]);
        let client = FeedbackClient::new(&transport, &config)
            .with_api_base_url("https://api.example.test/api/v1")
            .with_token(Some("token".to_owned()));
        let data = b"zip-bytes";
        let attachment = client
            .upload_file(
                "fbk_1",
                AttachmentKind::Log,
                "logs.zip",
                "application/zip",
                data,
                None,
                None,
            )
            .expect("upload");
        assert_eq!(attachment.filename, "logs.zip");
        assert_eq!(attachment.size, 9);
        let requests = transport.requests();
        assert_eq!(requests.len(), 3);
        let credential_request = &requests[0];
        assert_eq!(credential_request.method, "POST");
        assert_eq!(
            header(credential_request, "Authorization"),
            Some("Bearer token")
        );
        let credential_body: Value =
            serde_json::from_slice(credential_request.body.as_ref().unwrap()).unwrap();
        assert_eq!(credential_body["ticket_id"], "fbk_1");
        assert_eq!(credential_body["file_name"], "logs.zip");
        assert_eq!(credential_body["size"], 9);
        let oss_request = &requests[1];
        assert_eq!(oss_request.url, "https://bucket.oss-cn.example/");
        assert_eq!(header(oss_request, "Authorization"), None);
        assert_eq!(oss_request.timeout_secs, 120);
        let names: Vec<&str> = oss_request
            .multipart
            .iter()
            .map(|part| part.name.as_str())
            .collect();
        assert_eq!(
            names,
            vec![
                "key",
                "policy",
                "x-oss-signature",
                "x-oss-signature-version",
                "x-oss-credential",
                "x-oss-security-token",
                "x-oss-date",
                "callback",
                "success_action_status",
                "file"
            ]
        );
        let callback = oss_request
            .multipart
            .iter()
            .find(|part| part.name == "callback")
            .unwrap();
        let decoded = BASE64.decode(&callback.data).unwrap();
        let callback_json: Value = serde_json::from_slice(&decoded).unwrap();
        assert_eq!(callback_json["callbackUrl"], "https://cb.example/x");
        assert_eq!(callback_json["callbackBodyType"], "application/json");
        let file_part = oss_request
            .multipart
            .iter()
            .find(|part| part.name == "file")
            .unwrap();
        assert_eq!(file_part.filename.as_deref(), Some("logs.zip"));
        assert_eq!(file_part.content_type.as_deref(), Some("application/zip"));
        assert_eq!(file_part.data, data);
        let complete = &requests[2];
        assert_eq!(
            complete.url,
            "https://api.example.test/api/v1/feedback/attachment/att_1/complete"
        );
        assert_eq!(header(complete, "Authorization"), Some("Bearer token"));
        // 本地大小限制在发起请求前拦截。
        let oversized = vec![0u8; (MAX_IMAGE_ATTACHMENT_BYTES + 1) as usize];
        let error = client
            .upload_file(
                "fbk_1",
                AttachmentKind::Image,
                "big.png",
                "image/png",
                &oversized,
                None,
                None,
            )
            .unwrap_err();
        assert_eq!(error.kind, "invalid");
        assert_eq!(transport.requests().len(), 3);
        let _ = fs::remove_dir_all(test_root(&config));
    }

    #[test]
    fn local_ticket_store_migrates_old_status_and_caps_entries() {
        let config = temp_config("store");
        let store = FeedbackTicketStore::new(&config);
        assert_eq!(
            store.path(),
            test_root(&config)
                .join(".nibi")
                .join("feedback")
                .join("tickets.json")
        );
        fs::create_dir_all(store.path().parent().unwrap()).unwrap();
        fs::write(
            store.path(),
            json!({"tickets": [
                {"deviceMid": "dev1", "id": "old", "title": "旧状态", "type": "bug", "status": "待评估", "created_at": "2025-01-01T00:00:00.000Z", "updated_at": "2025-01-01T00:00:00.000Z"},
                {"deviceMid": "dev1", "id": "unknown", "title": "未知", "type": "feature", "status": "weird", "created_at": "2025-01-03T00:00:00.000Z", "updated_at": "2025-01-03T00:00:00.000Z"},
                {"deviceMid": "dev2", "id": "other", "title": "别人的", "type": "bug", "status": "已提交", "created_at": "2025-01-02T00:00:00.000Z", "updated_at": "2025-01-02T00:00:00.000Z"},
                {"deviceMid": "dev1", "id": "bad"}
            ]})
            .to_string(),
        )
        .unwrap();
        let list = store.list("dev1", &FeedbackListQuery::default());
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "unknown");
        assert_eq!(list[0].status, TicketStatus::Submitted);
        assert_eq!(list[1].status, TicketStatus::Submitted);
        store
            .upsert(
                "dev1",
                &FeedbackTicketSummary {
                    id: "new".to_owned(),
                    title: "新".to_owned(),
                    ticket_type: TicketType::Bug,
                    severity: None,
                    module: None,
                    status: TicketStatus::Submitted,
                    assignee_id: None,
                    assignee_display: None,
                    reporter_display: None,
                    unread: None,
                    last_user_activity_at: None,
                    created_at: "2026-01-01T00:00:00.000Z".to_owned(),
                    updated_at: "2026-01-01T00:00:00.000Z".to_owned(),
                },
            )
            .unwrap();
        let list = store.list("dev1", &FeedbackListQuery::default());
        assert_eq!(list[0].id, "new");
        assert_eq!(list.len(), 3);
        // 预置 200 条后 upsert 仍保持 200 上限。
        let mut tickets = Vec::new();
        for index in 0..200 {
            tickets.push(json!({
                "deviceMid": "dev1",
                "id": format!("t{index}"),
                "title": format!("t{index}"),
                "type": "bug",
                "status": "已提交",
                "created_at": "2025-01-01T00:00:00.000Z",
                "updated_at": format!("2025-01-01T00:00:{:02}.000Z", index % 60),
            }));
        }
        fs::write(store.path(), json!({"tickets": tickets}).to_string()).unwrap();
        store
            .upsert(
                "dev1",
                &FeedbackTicketSummary {
                    id: "cap".to_owned(),
                    title: "cap".to_owned(),
                    ticket_type: TicketType::Bug,
                    severity: None,
                    module: None,
                    status: TicketStatus::Submitted,
                    assignee_id: None,
                    assignee_display: None,
                    reporter_display: None,
                    unread: None,
                    last_user_activity_at: None,
                    created_at: "2026-01-02T00:00:00.000Z".to_owned(),
                    updated_at: "2026-01-02T00:00:00.000Z".to_owned(),
                },
            )
            .unwrap();
        let stored: Value =
            serde_json::from_str(&fs::read_to_string(store.path()).unwrap()).unwrap();
        assert_eq!(stored["tickets"].as_array().unwrap().len(), 200);
        assert_eq!(stored["tickets"][0]["id"], "cap");
        let _ = fs::remove_dir_all(test_root(&config));
    }

    #[test]
    fn draft_store_roundtrips_text_and_screenshots_and_skips_oversized_screenshots() {
        let config = temp_config("draft");
        let store = FeedbackDraftStore::new(&config);
        assert!(store.load().is_none());
        let mut draft = FeedbackSubmitDraft {
            title: Some("标题".to_owned()),
            description: "描述".to_owned(),
            contact: " me@example.com ".to_owned(),
            ticket_type: TicketType::Feature,
            module: Module::UiLayoutInteraction,
            severity: Severity::P3Low,
            include_logs: false,
            screenshots: vec![
                ScreenshotAttachmentDraft::new("a.png", "image/png", vec![1, 2, 3]),
                ScreenshotAttachmentDraft::new("b.jpg", "image/jpeg", vec![4, 5]),
            ],
        };
        store.save(&draft).unwrap();
        let loaded = store.load().expect("draft");
        assert_eq!(loaded.title.as_deref(), Some("标题"));
        assert_eq!(loaded.description, "描述");
        assert_eq!(loaded.contact, "me@example.com");
        assert_eq!(loaded.ticket_type, TicketType::Feature);
        assert_eq!(loaded.module, Module::UiLayoutInteraction);
        assert_eq!(loaded.severity, Severity::P3Low);
        assert!(!loaded.include_logs);
        assert_eq!(loaded.screenshots.len(), 2);
        assert_eq!(loaded.screenshots[0].filename, "a.png");
        assert_eq!(loaded.screenshots[0].data, vec![1, 2, 3]);
        // 截图超 20MiB 时不写截图，但文本仍落盘。
        draft.screenshots = vec![ScreenshotAttachmentDraft::new(
            "huge.png",
            "image/png",
            vec![0u8; (MAX_DRAFT_SCREENSHOT_TOTAL_BYTES + 1) as usize],
        )];
        draft.description = "更新后的描述".to_owned();
        store.save(&draft).unwrap();
        let loaded = store.load().expect("draft after big");
        assert_eq!(loaded.description, "更新后的描述");
        // 旧的截图还在（与旧 localStorage 行为一致：超限跳过写入，不主动清空）。
        assert_eq!(loaded.screenshots.len(), 2);
        store.clear().unwrap();
        assert!(store.load().is_none());
        assert!(store.read_contact().is_empty());
        let _ = fs::remove_dir_all(test_root(&config));
    }

    #[test]
    fn classifies_attachment_kinds_and_limits() {
        assert_eq!(AttachmentKind::infer("a.zip", None), AttachmentKind::Log);
        assert_eq!(AttachmentKind::infer("a.PNG", None), AttachmentKind::Image);
        assert_eq!(
            AttachmentKind::infer("a.bin", Some("image/webp")),
            AttachmentKind::Image
        );
        assert_eq!(
            AttachmentKind::infer("a.txt", Some("text/plain")),
            AttachmentKind::Other
        );
        assert_eq!(
            AttachmentKind::Image.max_bytes(),
            MAX_IMAGE_ATTACHMENT_BYTES
        );
        assert_eq!(AttachmentKind::Log.max_bytes(), MAX_LOG_ATTACHMENT_BYTES);
    }
}
