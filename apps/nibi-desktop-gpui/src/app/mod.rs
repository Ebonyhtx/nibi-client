//! NibiDesktopApp 组合根（W0-01）：状态/动作/渲染已拆分到 `app/{state,actions/*,render}`。

mod actions;
mod automations_view;
mod bots_view;
mod browser_view;
mod cua_view;
pub(crate) use browser_view::{
    BrowserPendingExport, BrowserPermissionPrompt, BrowserScriptRequest, BrowserTab,
};
mod extensions_view;
mod feedback_view;
mod import_view;
mod menus;
mod preinstalled_tools_view;
mod relay_view;
mod remote_view;
mod render;
mod resource_manager_view;
mod settings_view;
mod share_view;
mod state;
mod trajectory_view;
mod update_view;

pub use state::NibiDesktopApp;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::component::StyledExt as _;
use gpui_kit::component::{
    Disableable as _, Icon, IconName,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    sidebar::{
        Sidebar, SidebarCollapsible, SidebarFooter, SidebarGroup, SidebarHeader, SidebarMenu,
        SidebarMenuItem, SidebarToggleButton,
    },
    text::{TextView, TextViewState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use crate::account::{self, LoginOutcome};
use crate::artifact_data::{
    ArtifactPresetModel, ChartModel, ChartScale, ChartType, is_preset_kind,
    load_preset_artifact_model,
};
use crate::artifact_preview::load_artifact_preview as load_workflow_artifact_preview;
use crate::attachments::{AttachmentPreview, load_preview as load_attachment_preview};
use crate::commands::{
    SlashCommand, VisibleSlashCommand, filter_slash_commands, parse_slash_commands,
    parse_visible_slash_command, slash_query,
};
use crate::debug::{ChildProcessEntry, SessionDebug, parse_child_processes, parse_session_debug};
use crate::deletion::{self, DeletionPreviewView};
use crate::files::{self, FileEntry, FilePreview};
use crate::git;
use crate::git_checkpoint;
use crate::hooks::{HookReviewRequest, parse_hook_review_request, parse_workspace_hook_admission};
use crate::host::{Host, HostEvent};
use crate::kernel::{
    KernelClient, KernelEvent, LoginEvent, LoginProcess, SendTextExtras, default_workspace,
};
use crate::launch::{DeepLinkRoute, LaunchRequest, LaunchRoute};
use crate::mentions;
use crate::model::{
    BackgroundOutputView, ConversationState, EditableQuery, FileChangeDetail, RewindPreviewView,
    SessionFilter, SessionSummary, TurnChangeEntry, compact_tokens, format_attachment_bytes,
    format_elapsed, parse_background_bash_output, parse_file_changes_report, parse_rewind_preview,
};
use crate::models::{ModelOption, default_thought_for, load_model_catalog};
use crate::notifications::{LifecycleSnapshot, TelemetryNotice, push_bounded};
use crate::plans::{PlanHistory, parse_plan_history};
use crate::providers::{self, ProviderEntry, ProviderTemplate};
use crate::resources::{
    PluginCatalogEntry, ResourceSnapshot, parse_mcp_servers, parse_plugins, parse_skills,
};
use crate::settings::{self, NativeSettings};
use crate::single_instance::LaunchGuard;
use crate::storage::{
    StorageMeasure, StoragePurgeResult, default_storage_selection, parse_storage_measure,
    parse_storage_purge,
};
use crate::subagents::{SubagentDirectory, parse_subagent_directory};
use crate::task_index::{self, TaskIndex};
use crate::theme;
use crate::usage::{
    UsageRange, UsageView, format_app_usage, format_duration_ms, format_rate, format_session_usage,
};
use crate::workflows::{
    SavedWorkflowArgField, SavedWorkflowArgType, SavedWorkflowDetail, WorkflowArtifact,
    WorkflowList, WorkflowNodeResult, WorkflowRunEntry, WorkflowRunEvents, WorkflowRunWorkspace,
    WorkflowRuns, WorkflowScope, build_saved_workflow_arg_fields, check_workflow_ok,
    collect_saved_workflow_args, format_relative_time, parse_live_workflow_debugger,
    parse_saved_workflow_args_json, parse_saved_workflow_detail, parse_workflow_artifacts,
    parse_workflow_list, parse_workflow_node_result, parse_workflow_run_events,
    parse_workflow_run_workspace, parse_workflow_runs, saved_workflow_args_to_json,
};
use crate::workspace;
use crate::worktree::{
    ManagedWorktreeError, ManagedWorktreeStartRefs, RemoveManagedWorktreeResult,
};
use crate::worktree_service::{
    CreationPhase, ForkToWorktreeRequest, ManagedWorktreeCreation,
    ManagedWorktreeCreationSettlement, StartNewTaskRequest, WorktreeService, WorktreeServiceEvent,
};
use smol::channel::Receiver;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GitDiffMode {
    Staged,
    Unstaged,
    Branch,
}

#[derive(Debug, Clone)]
enum KernelStatus {
    Starting,
    Ready,
    Error(String),
}

/// 分享面板中的可选轮次（已完成轮次，旧到新或新到旧由构造方决定）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ShareTurnChoice {
    pub id: String,
    pub label: String,
}

/// 扩展管理删除动作的二次确认键（视图与动作共用同一字符串）。
pub(in crate::app) fn extension_delete_key(
    kind: crate::extensions::ExtensionKind,
    id: &str,
) -> String {
    format!("delete:{kind:?}:{id}")
}

/// 传给窗口层的启动上下文：冷启动参数、主实例 IPC 接收端与单实例锁守卫。
pub struct AppLaunch {
    pub initial: LaunchRequest,
    pub receiver: Option<Receiver<LaunchRequest>>,
    pub guard: Option<LaunchGuard>,
}

#[derive(Clone)]
struct ConversationSubscription {
    session_id: String,
    subscription_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalFocusTarget {
    Bottom,
    Side,
}

struct WorkflowArgInput {
    name: String,
    arg_type: SavedWorkflowArgType,
    description: Option<String>,
    required: bool,
    has_default: bool,
    flag: bool,
    text: Option<Entity<TextareaState>>,
}

/// GPUI 的 `on_app_quit` 清理 future 只有约 200ms 预算；给内核 EOF 收尾留出余量，
/// 超时立即强杀，避免壳进程挂着无法退出。
const QUIT_KERNEL_GRACE: Duration = Duration::from_millis(150);

/// 流式帧合并窗口：同一帧内到达的多个 delta 只刷新一次 Markdown 与通知。
const RENDER_COALESCE_DELAY: Duration = Duration::from_millis(16);
/// 会话区距底部不超过该像素数时视为“贴底”，自动滚动；用户上翻后保持当前位置。
const SCROLL_BOTTOM_THRESHOLD_PX: f32 = 24.0;

thread_local! {
    /// 界面字号缩放（以 14px 为 1.0）；渲染前由 `NibiDesktopApp::render` 写入。
    static UI_FONT_SCALE_BITS: Cell<u32> = const { Cell::new(1.0_f32.to_bits()) };
    /// 代码字号缩放（以 12px 为 1.0），用于文件预览与 Git 差异等代码视图。
    static CODE_FONT_SCALE_BITS: Cell<u32> = const { Cell::new(1.0_f32.to_bits()) };
    /// 窗口缩放因子（W2-01，1.1^level）；渲染前写入并作用于壳内全部 px 字面量。
    static ZOOM_FACTOR_BITS: Cell<u32> = const { Cell::new(1.0_f32.to_bits()) };
}

pub(super) fn set_ui_and_code_font_scale(ui_scale: f32, code_scale: f32) {
    UI_FONT_SCALE_BITS.with(|cell| cell.set(ui_scale.to_bits()));
    CODE_FONT_SCALE_BITS.with(|cell| cell.set(code_scale.to_bits()));
}

pub(super) fn set_zoom_factor(zoom: f32) {
    let zoom = if zoom.is_finite() && zoom > 0.0 {
        zoom
    } else {
        1.0
    };
    ZOOM_FACTOR_BITS.with(|cell| cell.set(zoom.to_bits()));
}

pub(super) fn current_zoom_factor() -> f32 {
    ZOOM_FACTOR_BITS.with(|cell| f32::from_bits(cell.get()))
}

/// 应用窗口缩放后的像素值：壳内所有 `px(...)` 字面量、`ui_px`/`code_px` 与 rem 基准共用。
pub(super) fn px(base: f32) -> Pixels {
    gpui_kit::px(base * current_zoom_factor())
}

pub(super) fn ui_px(base: f32) -> Pixels {
    let scale = UI_FONT_SCALE_BITS.with(|cell| f32::from_bits(cell.get()));
    px(base * scale)
}

pub(super) fn code_px(base: f32) -> Pixels {
    let scale = CODE_FONT_SCALE_BITS.with(|cell| f32::from_bits(cell.get()));
    px(base * scale)
}

/// 主窗口启动 bounds：读取 `setting.json.desktopWindowSize` 并按主显示器工作区 clamp。
pub fn startup_window_bounds(cx: &mut gpui_kit::App) -> gpui_kit::WindowBounds {
    let settings = crate::settings::load_settings();
    crate::window_state::startup_window_bounds(&settings, cx)
}

pub fn min_window_size() -> gpui_kit::Size<Pixels> {
    crate::window_state::min_window_size()
}

#[derive(Debug, Clone)]
pub(super) struct ShortcutRecording {
    pub(super) command: crate::shortcuts::ShortcutCommand,
    pub(super) mode: crate::shortcuts::ShortcutRecordMode,
    pub(super) preview: Option<String>,
    pub(super) error: Option<String>,
    pub(super) conflict_binding: Option<String>,
    pub(super) conflict_owner: Option<crate::shortcuts::ShortcutCommand>,
}

pub(super) fn scroll_distance_from_bottom(offset_y: f32, max_offset_y: f32) -> f32 {
    (max_offset_y + offset_y).max(0.0)
}

pub(super) fn should_stick_to_bottom(offset_y: f32, max_offset_y: f32) -> bool {
    scroll_distance_from_bottom(offset_y, max_offset_y) <= SCROLL_BOTTOM_THRESHOLD_PX
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttachmentStatus {
    Ready,
    Queued,
    Uploading,
    Committing,
    Failed,
}

pub(super) struct PendingAttachment {
    pub(super) id: String,
    pub(super) path: Option<PathBuf>,
    pub(super) inline_bytes: Option<Arc<Vec<u8>>>,
    pub(super) name: String,
    pub(super) mime: String,
    pub(super) bytes: u64,
    pub(super) kind: crate::attachment_upload::AttachmentKind,
    pub(super) status: AttachmentStatus,
    pub(super) progress: u32,
    pub(super) error: Option<String>,
    pub(super) retryable: bool,
    pub(super) auto_retry_count: u8,
    pub(super) uploaded_ref: Option<String>,
    pub(super) source_kind: Option<String>,
    pub(super) attempt: u64,
    pub(super) cancel: Arc<std::sync::atomic::AtomicBool>,
    pub(super) session_id: Option<String>,
}

impl Drop for PendingAttachment {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl PendingAttachment {
    fn from_path(path: PathBuf) -> Result<Self, String> {
        let path = std::path::absolute(&path).unwrap_or(path);
        let metadata = std::fs::metadata(&path)
            .map_err(|error| format!("无法读取附件：{}（{error}）", path.display()))?;
        if !metadata.is_file() {
            return Err("只能附加文件".to_owned());
        }
        let bytes = metadata.len();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
            .unwrap_or_else(|| path.display().to_string());
        let mime = crate::attachment_upload::normalize_mime_type(guess_mime(&path), &name);
        let kind = crate::attachment_upload::validate_path_attachment(&path, &mime, bytes)?;
        Ok(Self {
            id: crate::project_storage::new_uuid(),
            path: Some(path),
            inline_bytes: None,
            name,
            mime,
            bytes,
            kind,
            status: AttachmentStatus::Ready,
            progress: 100,
            error: None,
            retryable: false,
            auto_retry_count: 0,
            uploaded_ref: None,
            source_kind: None,
            attempt: 0,
            cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            session_id: None,
        })
    }

    fn from_inline(
        name: String,
        mime: &str,
        bytes: Vec<u8>,
        session_id: Option<String>,
    ) -> Result<Self, String> {
        crate::attachment_upload::validate_upload_bytes(&bytes)?;
        let mime = crate::attachment_upload::normalize_mime_type(mime, &name);
        let kind = crate::attachment_upload::kind_for(&mime, &name);
        if kind == crate::attachment_upload::AttachmentKind::Pdf && !bytes.starts_with(b"%PDF-") {
            return Err(format!("文件不是有效的 PDF（缺少 %PDF- 文件头）：{name}"));
        }
        let size = bytes.len() as u64;
        Ok(Self {
            id: crate::project_storage::new_uuid(),
            path: None,
            inline_bytes: Some(Arc::new(bytes)),
            name,
            mime,
            bytes: size,
            kind,
            status: if session_id.is_some() {
                AttachmentStatus::Queued
            } else {
                AttachmentStatus::Failed
            },
            progress: 0,
            error: None,
            retryable: false,
            auto_retry_count: 0,
            uploaded_ref: None,
            source_kind: None,
            attempt: 0,
            cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            session_id,
        })
    }

    pub(super) fn is_ready(&self) -> bool {
        self.status == AttachmentStatus::Ready && self.to_ref().is_some()
    }

    pub(super) fn to_ref(&self) -> Option<Value> {
        if self.status != AttachmentStatus::Ready {
            return None;
        }
        let mut value = if let Some(reference) = &self.uploaded_ref {
            json!({
                "ref": reference,
                "fileName": self.name,
                "mime": self.mime,
                "bytes": self.bytes,
            })
        } else {
            let path = self.path.as_ref()?;
            json!({
                "ref": path.to_string_lossy(),
                "fileName": self.name,
                "mime": self.mime,
                "bytes": self.bytes,
            })
        };
        if let Some(source_kind) = &self.source_kind {
            value["sourceKind"] = json!(source_kind);
        }
        Some(value)
    }

    pub(super) fn display_label(&self) -> String {
        let kind_label = if self.source_kind.as_deref() == Some("clipboard-text") {
            "剪贴板文本"
        } else {
            self.kind.label()
        };
        format!(
            "{kind_label} · {} · {}",
            self.name,
            format_bytes(self.bytes)
        )
    }
}

struct PendingQuote {
    text: String,
    comment: String,
}

impl PendingQuote {
    fn to_ref(&self) -> Value {
        let mut value = json!({"text": self.text});
        if !self.comment.is_empty() {
            value["comment"] = json!(self.comment);
        }
        value
    }

    fn preview(&self) -> String {
        let collapsed = self.text.split_whitespace().collect::<Vec<_>>().join(" ");
        truncate_chars(&collapsed, 96)
    }
}

fn sanitize_export_filename(title: &str) -> String {
    let cleaned: String = title
        .trim()
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
                )
            {
                '_'
            } else {
                character
            }
        })
        .take(60)
        .collect();
    let cleaned = cleaned.trim_matches(['.', ' ']);
    if cleaned.is_empty() {
        "conversation".to_owned()
    } else {
        cleaned.to_owned()
    }
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    text.chars().take(limit).collect()
}

fn guess_mime(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" | "md" | "json" | "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "toml" | "yaml"
        | "yml" | "html" | "css" | "csv" | "log" | "sh" => "text/plain",
        _ => "application/octet-stream",
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn session_title_from_input(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    if line.is_empty() {
        return "新任务".to_owned();
    }
    let mut chars = line.chars();
    let title: String = chars.by_ref().take(32).collect();
    if chars.next().is_some() {
        format!("{title}…")
    } else {
        title
    }
}

fn interaction_answer_key(interaction_id: &str, question: &str) -> String {
    format!("{interaction_id}\u{0}{question}")
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn auto_resolution_countdown(interaction: &Value, now: u64) -> Option<u64> {
    let auto = interaction.get("autoResolution")?;
    if auto.is_null() || auto["state"].as_str() == Some("snoozed") {
        return None;
    }
    let deadline = auto["deadlineAt"].as_u64()?;
    let remaining = deadline.checked_sub(now)?;
    if remaining == 0 || remaining >= 60_000 {
        return None;
    }
    Some((remaining / 1_000).max(1))
}

fn build_question_content(
    interaction_id: &str,
    questions: &[Value],
    answers: &BTreeMap<String, Vec<String>>,
) -> Value {
    let mut content = serde_json::Map::new();
    let mut answer_map = serde_json::Map::new();
    for (index, question) in questions.iter().enumerate() {
        let Some(question_text) = question["question"].as_str() else {
            continue;
        };
        let selected = answers
            .get(&interaction_answer_key(interaction_id, question_text))
            .cloned()
            .unwrap_or_default();
        if selected.is_empty() {
            continue;
        }
        answer_map.insert(question_text.to_owned(), Value::String(selected.join(", ")));
        let multi_select = question["multiSelect"].as_bool() == Some(true);
        let indexed = if multi_select {
            json!(selected)
        } else {
            json!(selected[0])
        };
        content.insert(format!("answer_{index}"), indexed.clone());
        if questions.len() == 1 {
            content.insert("answer".to_owned(), indexed);
        }
    }
    content.insert("answers".to_owned(), Value::Object(answer_map));
    Value::Object(content)
}

fn format_permission_detail(detail: &Value) -> Option<String> {
    if detail.is_null() {
        return None;
    }
    let text = if let Some(text) = detail.as_str() {
        text.trim().to_owned()
    } else {
        serde_json::to_string_pretty(detail).unwrap_or_default()
    };
    if text.is_empty() {
        return None;
    }
    let preview: String = text.chars().take(800).collect();
    if preview.chars().count() < text.chars().count() {
        Some(format!("{preview}…"))
    } else {
        Some(preview)
    }
}

fn mention_catalog_key(workspace: &Path, session_id: Option<&str>, generation: u64) -> String {
    format!(
        "{}|{}|{generation}",
        workspace.display(),
        session_id.unwrap_or_default()
    )
}

fn workspace_display_name(workspace: &Path) -> String {
    workspace
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .unwrap_or_else(|| workspace.display().to_string())
}

static EDITOR_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn new_editor_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let sequence = EDITOR_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("gpui-{}-{nanos}-{sequence}", std::process::id())
}

const FOLLOWUP_MODES: [(&str, &str); 2] = [("queue", "排队"), ("guide", "插话")];

const COLLABORATION_MODES: [(&str, &str); 5] = [
    ("build", "变更前确认"),
    ("edit", "自动编辑"),
    ("plan", "计划模式"),
    ("guarded", "自主模式"),
    ("yolo", "完全访问"),
];

fn thought_label(level: &str) -> &str {
    match level {
        "minimal" => "极简",
        "low" => "低",
        "medium" => "中",
        "high" => "高",
        "xhigh" => "超高",
        "max" => "最高",
        _ => level,
    }
}

fn interaction_option_button(
    palette: theme::Palette,
    label: String,
    primary: bool,
    disabled: bool,
    id: String,
) -> Button {
    let button = Button::new(id).label(label).disabled(disabled);
    if primary {
        button
            .primary()
            .bg(rgb(palette.primary))
            .text_color(rgb(palette.primary_foreground))
    } else {
        button.secondary()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use serde_json::json;

    use super::{
        PendingQuote, auto_resolution_countdown, build_question_content, format_bytes, guess_mime,
        interaction_answer_key, sanitize_export_filename, scroll_distance_from_bottom,
        should_stick_to_bottom, truncate_chars,
    };

    #[test]
    fn builds_pending_quote_refs_and_previews() {
        assert_eq!(truncate_chars("你好世界", 2), "你好");
        let quote = PendingQuote {
            text: "第一行\n第二行".to_owned(),
            comment: "重点".to_owned(),
        };
        assert_eq!(
            quote.to_ref(),
            json!({"text": "第一行\n第二行", "comment": "重点"})
        );
        assert_eq!(quote.preview(), "第一行 第二行");
        let bare = PendingQuote {
            text: "只有正文".to_owned(),
            comment: String::new(),
        };
        assert_eq!(bare.to_ref(), json!({"text": "只有正文"}));
    }

    #[test]
    fn sanitizes_export_file_names() {
        assert_eq!(
            sanitize_export_filename("修复: 队列/编辑?"),
            "修复_ 队列_编辑_"
        );
        assert_eq!(sanitize_export_filename("  ..  "), "conversation");
        assert_eq!(sanitize_export_filename(""), "conversation");
    }

    #[test]
    fn attachment_metadata_helpers() {
        assert_eq!(guess_mime(Path::new("photo.PNG")), "image/png");
        assert_eq!(guess_mime(Path::new("notes.md")), "text/plain");
        assert_eq!(
            guess_mime(Path::new("archive.bin")),
            "application/octet-stream"
        );
        assert_eq!(format_bytes(999), "999 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MB");
    }

    #[test]
    fn builds_multi_select_question_content() {
        let questions = vec![json!({
            "question": "选哪些？",
            "multiSelect": true,
            "options": [{"value": "alpha"}, {"value": "beta"}]
        })];
        let mut answers = BTreeMap::new();
        answers.insert(
            interaction_answer_key("i1", "选哪些？"),
            vec!["alpha".to_owned(), "beta".to_owned()],
        );
        let content = build_question_content("i1", &questions, &answers);
        assert_eq!(content["answers"]["选哪些？"], "alpha, beta");
        assert_eq!(content["answer_0"], json!(["alpha", "beta"]));
        assert_eq!(content["answer"], json!(["alpha", "beta"]));
    }

    #[test]
    fn builds_single_select_question_content_with_fallback() {
        let questions = vec![json!({"question": "继续吗？", "options": [{"value": "yes"}]})];
        let mut answers = BTreeMap::new();
        answers.insert(
            interaction_answer_key("i2", "继续吗？"),
            vec!["yes".to_owned()],
        );
        let content = build_question_content("i2", &questions, &answers);
        assert_eq!(content["answers"]["继续吗？"], "yes");
        assert_eq!(content["answer_0"], "yes");
        assert_eq!(content["answer"], "yes");
    }

    #[test]
    fn countdown_only_shows_last_minute() {
        let now = 1_000_000;
        let with_deadline = |deadline: u64, state: &str| json!({"autoResolution": {"state": state, "deadlineAt": deadline}});
        assert_eq!(
            auto_resolution_countdown(&with_deadline(now + 61_000, "visibleCountdown"), now),
            None
        );
        assert_eq!(
            auto_resolution_countdown(&with_deadline(now + 30_000, "visibleCountdown"), now),
            Some(30)
        );
        assert_eq!(
            auto_resolution_countdown(&with_deadline(now + 500, "visibleCountdown"), now),
            Some(1)
        );
        assert_eq!(
            auto_resolution_countdown(&with_deadline(now + 30_000, "snoozed"), now),
            None
        );
        assert_eq!(auto_resolution_countdown(&json!({}), now), None);
    }

    #[test]
    fn scroll_sticks_to_bottom_only_within_threshold() {
        assert!(should_stick_to_bottom(0.0, 0.0));
        assert!(should_stick_to_bottom(-1000.0, 1000.0));
        assert!(should_stick_to_bottom(-985.0, 1000.0));
        assert!(!should_stick_to_bottom(-900.0, 1000.0));
        assert_eq!(scroll_distance_from_bottom(-900.0, 1000.0), 100.0);
        assert_eq!(scroll_distance_from_bottom(-50.0, 0.0), 0.0);
    }
}
