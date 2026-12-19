use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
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
use crate::hooks::{HookReviewRequest, parse_hook_review_request, parse_workspace_hook_admission};
use crate::kernel::{
    KernelClient, KernelEvent, LoginEvent, LoginProcess, SendTextExtras, default_workspace,
    recent_workspaces,
};
use crate::mentions;
use crate::model::{
    BackgroundOutputView, ConversationState, EditableQuery, FileChangeDetail, RewindPreviewView,
    SessionFilter, SessionSummary, TurnChangeEntry, compact_tokens, format_attachment_bytes,
    format_elapsed, parse_background_bash_output, parse_file_changes_report, parse_rewind_preview,
};
use crate::models::{ModelOption, default_thought_for, load_model_catalog};
use crate::plans::{PlanHistory, parse_plan_history};
use crate::providers::{self, ProviderEntry, ProviderTemplate};
use crate::resources::{
    PluginCatalogEntry, ResourceSnapshot, parse_mcp_servers, parse_plugins, parse_skills,
};
use crate::settings::{self, NativeSettings};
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
    collect_saved_workflow_args, format_relative_time, parse_saved_workflow_args_json,
    parse_saved_workflow_detail, parse_workflow_artifacts, parse_workflow_list,
    parse_workflow_node_result, parse_workflow_run_events, parse_workflow_run_workspace,
    parse_workflow_runs, saved_workflow_args_to_json,
};

#[derive(Debug, Clone)]
enum KernelStatus {
    Starting,
    Ready,
    Error(String),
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

pub struct NibiDesktopApp {
    workspace: PathBuf,
    workspaces: Vec<PathBuf>,
    workspace_menu_open: bool,
    models: Vec<ModelOption>,
    model_menu_open: bool,
    draft_model: Option<ModelOption>,
    settings: NativeSettings,
    settings_menu_open: bool,
    resource_panel_open: bool,
    resource_loading: bool,
    resource_error: Option<String>,
    resources: ResourceSnapshot,
    usage_panel_open: bool,
    usage_loading: bool,
    usage_error: Option<String>,
    usage_range: UsageRange,
    usage_view: Option<UsageView>,
    context_panel_open: bool,
    attachment_panel_open: bool,
    attachment_selected: Option<(u64, usize)>,
    attachment_request_id: u64,
    attachment_loading: bool,
    attachment_error: Option<String>,
    attachment_preview: Option<AttachmentPreview>,
    plans_panel_open: bool,
    plans_loading: bool,
    plans_error: Option<String>,
    plan_history: PlanHistory,
    plan_history_selected: Option<u64>,
    debug_panel_open: bool,
    debug_loading: bool,
    debug_error: Option<String>,
    debug_snapshot: SessionDebug,
    debug_processes: Vec<ChildProcessEntry>,
    storage_panel_open: bool,
    storage_loading: bool,
    storage_purging: bool,
    storage_error: Option<String>,
    storage_measure: Option<StorageMeasure>,
    storage_selected_sessions: BTreeSet<String>,
    storage_selected_directories: BTreeSet<String>,
    storage_confirm: bool,
    storage_result: Option<StoragePurgeResult>,
    artifact_panel_open: bool,
    subagent_panel_open: bool,
    subagent_loading: bool,
    subagent_loading_more: bool,
    subagent_error: Option<String>,
    subagent_directory: SubagentDirectory,
    subagent_return_session: Option<String>,
    account_panel_open: bool,
    account_outcome: Option<LoginOutcome>,
    account_credentials_present: bool,
    login_pending: bool,
    login_id: u64,
    login_code: Option<(String, String)>,
    login_error: Option<String>,
    login_notice: Option<String>,
    login_process: Option<LoginProcess>,
    logging_out: bool,
    changes_panel_open: bool,
    changes_loading: bool,
    changes_error: Option<String>,
    changes_selected: Option<u64>,
    changes_report: Vec<FileChangeDetail>,
    rewind_preview: Option<RewindPreviewView>,
    rewind_error: Option<String>,
    rewind_confirm: bool,
    rewinding: bool,
    rewind_notice: Option<String>,
    background_output_work_id: Option<String>,
    background_output_loading: bool,
    background_output_error: Option<String>,
    background_output: Option<BackgroundOutputView>,
    workflow_panel_open: bool,
    workflow_loading: bool,
    workflow_error: Option<String>,
    workflow_scope: WorkflowScope,
    workflow_list: WorkflowList,
    workflow_runs: WorkflowRuns,
    workflow_run_busy: bool,
    workflow_run_notice: Option<String>,
    workflow_save_run_id: Option<String>,
    workflow_save_scope: String,
    workflow_save_overwrite: bool,
    workflow_save_busy: bool,
    workflow_save_error: Option<String>,
    workflow_save_name: Entity<TextareaState>,
    workflow_save_description: Entity<TextareaState>,
    workflow_amend_run_id: Option<String>,
    workflow_amend_initial_model: String,
    workflow_amend_initial_bound: String,
    workflow_amend_busy: bool,
    workflow_amend_error: Option<String>,
    workflow_amend_model: Entity<TextareaState>,
    workflow_amend_concurrency: Entity<TextareaState>,
    workflow_events_run_id: Option<String>,
    workflow_events_session_id: Option<String>,
    workflow_events: WorkflowRunEvents,
    workflow_events_loading: bool,
    workflow_events_more_loading: bool,
    workflow_events_error: Option<String>,
    workflow_artifacts_run_id: Option<String>,
    workflow_artifacts_session_id: Option<String>,
    workflow_artifacts: Vec<WorkflowArtifact>,
    workflow_artifacts_loading: bool,
    workflow_artifacts_error: Option<String>,
    artifact_preview_selected: Option<String>,
    artifact_preview_request_id: u64,
    artifact_preview_loading: bool,
    artifact_preview_error: Option<String>,
    artifact_preview: Option<AttachmentPreview>,
    artifact_preset_selected: Option<String>,
    artifact_preset_request_id: u64,
    artifact_preset_loading: bool,
    artifact_preset_error: Option<String>,
    artifact_preset_model: Option<ArtifactPresetModel>,
    workflow_workspace_run_id: Option<String>,
    workflow_workspace_session_id: Option<String>,
    workflow_workspace: WorkflowRunWorkspace,
    workflow_workspace_loading: bool,
    workflow_workspace_error: Option<String>,
    workflow_node_selected: Option<(String, u64)>,
    workflow_node_request_id: u64,
    workflow_node_loading: bool,
    workflow_node_error: Option<String>,
    workflow_node_result: Option<WorkflowNodeResult>,
    workflow_detail_name: Option<String>,
    workflow_detail_scope: Option<String>,
    workflow_detail: Option<SavedWorkflowDetail>,
    workflow_detail_loading: bool,
    workflow_detail_error: Option<String>,
    workflow_detail_notice: Option<String>,
    workflow_detail_busy: bool,
    workflow_delete_confirm: bool,
    workflow_launch_open: bool,
    workflow_launch_fields: Vec<WorkflowArgInput>,
    workflow_launch_target: PathBuf,
    workflow_launch_error: Option<String>,
    workflow_launch_field_errors: BTreeMap<String, String>,
    workflow_launching: bool,
    workflow_meta_editing: bool,
    workflow_meta_description: Entity<TextareaState>,
    workflow_meta_when: Entity<TextareaState>,
    workflow_meta_args: Entity<TextareaState>,
    file_panel_open: bool,
    file_current_dir: PathBuf,
    file_entries: Vec<FileEntry>,
    file_error: Option<String>,
    file_selected: Option<(PathBuf, FilePreview)>,
    file_editing: bool,
    file_notice: Option<String>,
    file_editor: Entity<TextareaState>,
    git_panel_open: bool,
    git_loading: bool,
    git_busy: bool,
    git_error: Option<String>,
    git_notice: Option<String>,
    git_status: Option<git::GitStatus>,
    git_branches: Vec<git::GitBranch>,
    git_branch_menu_open: bool,
    git_selected: Option<(String, bool)>,
    git_diff_loading: bool,
    git_diff_error: Option<String>,
    git_diff: Option<String>,
    git_commit_message: Entity<TextareaState>,
    git_generating_message: bool,
    git_generate_operation_id: Option<String>,
    git_generate_cancelled: Option<String>,
    git_new_branch_input: Entity<TextareaState>,
    prompt_enhancing: bool,
    prompt_enhance_operation_id: Option<String>,
    prompt_enhance_cancelled: Option<String>,
    provider_panel_open: bool,
    provider_loading: bool,
    provider_mutating: bool,
    provider_testing: Option<String>,
    provider_error: Option<String>,
    provider_notice: Option<String>,
    providers: Vec<ProviderEntry>,
    provider_templates: Vec<ProviderTemplate>,
    provider_template_selected: Option<String>,
    provider_confirm_remove: Option<String>,
    provider_key_input: Entity<InputState>,
    slash_commands: Vec<SlashCommand>,
    kernel: Option<Arc<KernelClient>>,
    kernel_generation: u64,
    kernel_status: KernelStatus,
    sessions: Vec<SessionSummary>,
    session_filter: SessionFilter,
    task_index: TaskIndex,
    selected_session: Option<String>,
    conversation_state: ConversationState,
    sidebar_collapsed: bool,
    theme: theme::ThemeKind,
    draft_mode: bool,
    sending: bool,
    stopping: bool,
    deleting: bool,
    deletion_preview: Option<DeletionPreviewView>,
    deletion_loading: bool,
    deletion_busy: bool,
    deletion_error: Option<String>,
    deletion_request_seq: u64,
    loading_older: bool,
    forking: bool,
    feedback_busy: bool,
    editing_query: Option<EditableQuery>,
    editing_queue_item: Option<String>,
    editor_id: String,
    held_queue_confirm: Option<Vec<String>>,
    rename_mode: bool,
    delete_confirm: bool,
    restart_confirm: bool,
    restarting: bool,
    retry_confirm: bool,
    retrying_turn: bool,
    config_busy: bool,
    interaction_busy: Option<String>,
    hook_review_busy: bool,
    hook_banner_dismissed: BTreeSet<String>,
    shared_context_busy: bool,
    shared_context_error: Option<String>,
    interaction_answers: BTreeMap<String, Vec<String>>,
    snoozed_interactions: BTreeSet<String>,
    attachments: Vec<PendingAttachment>,
    additional_directories: Vec<PathBuf>,
    pending_quotes: Vec<PendingQuote>,
    quote_comment_input: Entity<TextareaState>,
    quote_comment_index: Option<usize>,
    mention_catalog_key: Option<String>,
    mention_catalog_loading: Option<String>,
    mention_plugin_catalog: Vec<PluginCatalogEntry>,
    mention_files: Vec<files::WorkspaceMentionFile>,
    mention_catalog_error: Option<String>,
    countdown_ticking: bool,
    status_notice: Option<String>,
    composer: Entity<TextareaState>,
    interaction_reply: Entity<TextareaState>,
    permission_feedback: Entity<TextareaState>,
    rename_input: Entity<TextareaState>,
    reply_language_input: Entity<TextareaState>,
    session_search: Entity<TextareaState>,
    model_search: Entity<TextareaState>,
    file_search: Entity<TextareaState>,
    conversation: Entity<TextViewState>,
    plan_detail: Entity<TextViewState>,
    scroll_handle: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl NibiDesktopApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("描述你想完成的任务…")
                .auto_grow(1, 5)
                .submit_on_enter(true)
        });
        let interaction_reply = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("输入回答…")
                .auto_grow(1, 3)
                .submit_on_enter(true)
        });
        let permission_feedback = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("补充反馈（可选）…")
                .auto_grow(1, 2)
        });
        let rename_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("输入新的会话标题…")
                .auto_grow(1, 2)
                .submit_on_enter(true)
        });
        let reply_language_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("例如：简体中文（留空表示不指定）")
                .auto_grow(1, 2)
        });
        let session_search = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("搜索会话…")
                .auto_grow(1, 1)
        });
        let model_search = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("搜索模型或 Provider…")
                .auto_grow(1, 1)
        });
        let file_search = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("过滤当前目录…")
                .auto_grow(1, 1)
        });
        let provider_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("粘贴 API Key（仅通过 stdin 传给 provider CLI）…")
                .masked(true)
        });
        let conversation = cx.new(|cx| TextViewState::markdown("正在连接 Rust 内核…", cx));
        let plan_detail = cx.new(|cx| TextViewState::markdown("", cx));
        let file_editor = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("编辑文件内容…")
                .auto_grow(1, 10)
        });
        let git_commit_message = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("提交信息…")
                .auto_grow(1, 2)
        });
        let git_new_branch_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("新分支名…")
                .auto_grow(1, 1)
        });
        let workflow_meta_description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("工作流说明（必填）…")
                .auto_grow(1, 2)
        });
        let workflow_meta_when = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("何时使用（可选）…")
                .auto_grow(1, 2)
        });
        let workflow_meta_args = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("实参声明 JSON（可选）…")
                .auto_grow(1, 6)
        });
        let workflow_save_name = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("工作流名称…")
                .auto_grow(1, 1)
        });
        let workflow_save_description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("工作流说明（留空则使用名称）…")
                .auto_grow(1, 2)
        });
        let workflow_amend_model = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("provider/model[$level]（留空 = 会话模型）…")
                .auto_grow(1, 1)
        });
        let workflow_amend_concurrency = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("并发上限（留空 = 默认）…")
                .auto_grow(1, 1)
        });
        let quote_comment_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("引用批注（可选），随选区一起发送…")
                .auto_grow(1, 2)
        });
        let subscription =
            cx.subscribe_in(
                &composer,
                window,
                |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => this.send_message(window, cx),
                    InputEvent::Change => {
                        this.maybe_load_mention_catalog(cx);
                        cx.notify();
                    }
                    _ => {}
                },
            );
        let reply_subscription =
            cx.subscribe_in(&interaction_reply, window, |this, _, event, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event {
                    this.submit_interaction_reply(window, cx);
                }
            });
        let rename_subscription =
            cx.subscribe_in(&rename_input, window, |this, _, event, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event {
                    this.submit_rename(window, cx);
                }
            });
        let search_subscription = cx.subscribe_in(&session_search, window, |_, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let model_search_subscription =
            cx.subscribe_in(&model_search, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
        let file_search_subscription =
            cx.subscribe_in(&file_search, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });

        let workspace = default_workspace();
        let workspaces = recent_workspaces(&workspace);
        let initial_file_dir = workspace.clone();
        let mut app = Self {
            workspace,
            workspaces,
            workspace_menu_open: false,
            models: load_model_catalog(),
            model_menu_open: false,
            draft_model: None,
            settings: settings::load_settings(),
            settings_menu_open: false,
            resource_panel_open: false,
            resource_loading: false,
            resource_error: None,
            resources: ResourceSnapshot::default(),
            usage_panel_open: false,
            usage_loading: false,
            usage_error: None,
            usage_range: UsageRange::Session,
            usage_view: None,
            context_panel_open: false,
            attachment_panel_open: false,
            attachment_selected: None,
            attachment_request_id: 0,
            attachment_loading: false,
            attachment_error: None,
            attachment_preview: None,
            plans_panel_open: false,
            plans_loading: false,
            plans_error: None,
            plan_history: PlanHistory::default(),
            plan_history_selected: None,
            debug_panel_open: false,
            debug_loading: false,
            debug_error: None,
            debug_snapshot: SessionDebug::default(),
            debug_processes: Vec::new(),
            storage_panel_open: false,
            storage_loading: false,
            storage_purging: false,
            storage_error: None,
            storage_measure: None,
            storage_selected_sessions: BTreeSet::new(),
            storage_selected_directories: BTreeSet::new(),
            storage_confirm: false,
            storage_result: None,
            artifact_panel_open: false,
            subagent_panel_open: false,
            subagent_loading: false,
            subagent_loading_more: false,
            subagent_error: None,
            subagent_directory: SubagentDirectory::default(),
            subagent_return_session: None,
            account_panel_open: false,
            account_outcome: None,
            account_credentials_present: account::local_credentials_present(),
            login_pending: false,
            login_id: 0,
            login_code: None,
            login_error: None,
            login_notice: None,
            login_process: None,
            logging_out: false,
            changes_panel_open: false,
            changes_loading: false,
            changes_error: None,
            changes_selected: None,
            changes_report: Vec::new(),
            rewind_preview: None,
            rewind_error: None,
            rewind_confirm: false,
            rewinding: false,
            rewind_notice: None,
            background_output_work_id: None,
            background_output_loading: false,
            background_output_error: None,
            background_output: None,
            workflow_panel_open: false,
            workflow_loading: false,
            workflow_error: None,
            workflow_scope: WorkflowScope::Project,
            workflow_list: WorkflowList::default(),
            workflow_runs: WorkflowRuns::default(),
            workflow_run_busy: false,
            workflow_run_notice: None,
            workflow_save_run_id: None,
            workflow_save_scope: "project".to_owned(),
            workflow_save_overwrite: false,
            workflow_save_busy: false,
            workflow_save_error: None,
            workflow_save_name,
            workflow_save_description,
            workflow_amend_run_id: None,
            workflow_amend_initial_model: String::new(),
            workflow_amend_initial_bound: String::new(),
            workflow_amend_busy: false,
            workflow_amend_error: None,
            workflow_amend_model,
            workflow_amend_concurrency,
            workflow_events_run_id: None,
            workflow_events_session_id: None,
            workflow_events: WorkflowRunEvents::default(),
            workflow_events_loading: false,
            workflow_events_more_loading: false,
            workflow_events_error: None,
            workflow_artifacts_run_id: None,
            workflow_artifacts_session_id: None,
            workflow_artifacts: Vec::new(),
            workflow_artifacts_loading: false,
            workflow_artifacts_error: None,
            artifact_preview_selected: None,
            artifact_preview_request_id: 0,
            artifact_preview_loading: false,
            artifact_preview_error: None,
            artifact_preview: None,
            artifact_preset_selected: None,
            artifact_preset_request_id: 0,
            artifact_preset_loading: false,
            artifact_preset_error: None,
            artifact_preset_model: None,
            workflow_workspace_run_id: None,
            workflow_workspace_session_id: None,
            workflow_workspace: WorkflowRunWorkspace::default(),
            workflow_workspace_loading: false,
            workflow_workspace_error: None,
            workflow_node_selected: None,
            workflow_node_request_id: 0,
            workflow_node_loading: false,
            workflow_node_error: None,
            workflow_node_result: None,
            workflow_detail_name: None,
            workflow_detail_scope: None,
            workflow_detail: None,
            workflow_detail_loading: false,
            workflow_detail_error: None,
            workflow_detail_notice: None,
            workflow_detail_busy: false,
            workflow_delete_confirm: false,
            workflow_launch_open: false,
            workflow_launch_fields: Vec::new(),
            workflow_launch_target: initial_file_dir.clone(),
            workflow_launch_error: None,
            workflow_launch_field_errors: BTreeMap::new(),
            workflow_launching: false,
            workflow_meta_editing: false,
            workflow_meta_description,
            workflow_meta_when,
            workflow_meta_args,
            file_panel_open: false,
            file_current_dir: initial_file_dir,
            file_entries: Vec::new(),
            file_error: None,
            file_selected: None,
            file_editing: false,
            file_notice: None,
            file_editor,
            git_panel_open: false,
            git_loading: false,
            git_busy: false,
            git_error: None,
            git_notice: None,
            git_status: None,
            git_branches: Vec::new(),
            git_branch_menu_open: false,
            git_selected: None,
            git_diff_loading: false,
            git_diff_error: None,
            git_diff: None,
            git_commit_message,
            git_generating_message: false,
            git_generate_operation_id: None,
            git_generate_cancelled: None,
            git_new_branch_input,
            prompt_enhancing: false,
            prompt_enhance_operation_id: None,
            prompt_enhance_cancelled: None,
            provider_panel_open: false,
            provider_loading: false,
            provider_mutating: false,
            provider_testing: None,
            provider_error: None,
            provider_notice: None,
            providers: Vec::new(),
            provider_templates: providers::load_provider_templates(),
            provider_template_selected: None,
            provider_confirm_remove: None,
            slash_commands: Vec::new(),
            kernel: None,
            kernel_generation: 0,
            kernel_status: KernelStatus::Starting,
            sessions: Vec::new(),
            session_filter: SessionFilter::All,
            task_index: task_index::load_task_index(),
            selected_session: None,
            conversation_state: ConversationState::default(),
            sidebar_collapsed: false,
            theme: theme::load_theme(),
            draft_mode: false,
            sending: false,
            stopping: false,
            deleting: false,
            deletion_preview: None,
            deletion_loading: false,
            deletion_busy: false,
            deletion_error: None,
            deletion_request_seq: 0,
            loading_older: false,
            forking: false,
            feedback_busy: false,
            editing_query: None,
            editing_queue_item: None,
            editor_id: new_editor_id(),
            held_queue_confirm: None,
            rename_mode: false,
            delete_confirm: false,
            restart_confirm: false,
            restarting: false,
            retry_confirm: false,
            retrying_turn: false,
            config_busy: false,
            interaction_busy: None,
            hook_review_busy: false,
            hook_banner_dismissed: BTreeSet::new(),
            shared_context_busy: false,
            shared_context_error: None,
            interaction_answers: BTreeMap::new(),
            snoozed_interactions: BTreeSet::new(),
            attachments: Vec::new(),
            additional_directories: Vec::new(),
            pending_quotes: Vec::new(),
            quote_comment_input,
            quote_comment_index: None,
            mention_catalog_key: None,
            mention_catalog_loading: None,
            mention_plugin_catalog: Vec::new(),
            mention_files: Vec::new(),
            mention_catalog_error: None,
            countdown_ticking: false,
            status_notice: None,
            composer,
            interaction_reply,
            permission_feedback,
            rename_input,
            reply_language_input,
            session_search,
            model_search,
            file_search,
            provider_key_input,
            conversation,
            plan_detail,
            scroll_handle: ScrollHandle::new(),
            _subscriptions: vec![
                subscription,
                reply_subscription,
                rename_subscription,
                search_subscription,
                model_search_subscription,
                file_search_subscription,
            ],
        };
        app.ensure_countdown_timer(cx);
        app.start_kernel(cx);
        app
    }

    fn reconnect_kernel(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.kernel_status, KernelStatus::Error(_)) {
            return;
        }
        self.release_editing_queue_lock(cx);
        self.sessions.clear();
        self.session_filter = SessionFilter::All;
        self.selected_session = None;
        self.draft_mode = false;
        self.sending = false;
        self.stopping = false;
        self.deleting = false;
        self.loading_older = false;
        self.forking = false;
        self.feedback_busy = false;
        self.editing_query = None;
        self.editing_queue_item = None;
        self.held_queue_confirm = None;
        self.config_busy = false;
        self.interaction_busy = None;
        self.interaction_answers.clear();
        self.snoozed_interactions.clear();
        self.attachments.clear();
        self.additional_directories.clear();
        self.clear_pending_quotes();
        self.conversation_state = ConversationState::default();
        self.status_notice = None;
        self.resource_loading = false;
        self.resource_error = None;
        self.usage_loading = false;
        self.usage_error = None;
        self.usage_view = None;
        self.changes_panel_open = false;
        self.changes_loading = false;
        self.changes_error = None;
        self.changes_selected = None;
        self.changes_report.clear();
        self.rewind_preview = None;
        self.rewind_error = None;
        self.rewind_confirm = false;
        self.rewinding = false;
        self.rewind_notice = None;
        self.background_output_work_id = None;
        self.background_output_loading = false;
        self.background_output_error = None;
        self.background_output = None;
        self.workflow_panel_open = false;
        self.workflow_loading = false;
        self.workflow_error = None;
        self.workflow_scope = WorkflowScope::Project;
        self.workflow_list = WorkflowList::default();
        self.workflow_runs = WorkflowRuns::default();
        self.reset_workflow_events();
        self.reset_workflow_detail();
        self.reset_storage_panel();
        self.reset_file_panel();
        self.reset_git_panel();
        self.subagent_panel_open = false;
        self.subagent_loading = false;
        self.subagent_loading_more = false;
        self.subagent_error = None;
        self.subagent_directory = SubagentDirectory::default();
        self.subagent_return_session = None;
        self.cancel_login_process();
        self.provider_loading = false;
        self.provider_mutating = false;
        self.provider_testing = None;
        self.kernel_status = KernelStatus::Starting;
        self.set_markdown("正在重新连接 Rust 内核…", cx);
        self.start_kernel(cx);
        cx.notify();
    }

    fn start_kernel(&mut self, cx: &mut Context<Self>) {
        if let Some(previous) = self.kernel.take() {
            previous.shutdown();
        }
        self.slash_commands.clear();
        self.kernel_generation = self.kernel_generation.wrapping_add(1);
        let generation = self.kernel_generation;
        let workspace = self.workspace.clone();
        let dynamic_workflow_mode = self.settings.dynamic_workflow_mode.clone();
        match KernelClient::spawn(&workspace) {
            Ok(client) => {
                client.set_dynamic_workflow_mode(&dynamic_workflow_mode);
                self.kernel = Some(client.clone());
                let events = client.events();
                cx.spawn(async move |this, cx| {
                    while let Ok(event) = events.recv().await {
                        let Some(entity) = this.upgrade() else {
                            break;
                        };
                        let keep_running = entity.update(cx, |app, cx| {
                            if app.kernel_generation != generation {
                                return false;
                            }
                            app.handle_kernel_event(event, cx)
                        });
                        if !keep_running {
                            break;
                        }
                    }
                })
                .detach();

                let index_client = client.clone();
                let index_workspace = workspace.clone();
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(
                            async move { index_client.subscribe_sessions_index(&index_workspace) },
                        )
                        .await;
                    if let Err(error) = result
                        && let Some(entity) = this.upgrade()
                    {
                        entity.update(cx, |app, cx| {
                            if app.kernel_generation == generation {
                                app.status_notice = Some(format!("订阅会话列表失败：{error}"));
                                cx.notify();
                            }
                        });
                    }
                })
                .detach();

                let startup_client = client.clone();
                let startup_workspace = workspace.clone();
                let startup_mode = dynamic_workflow_mode;
                cx.spawn(async move |this, cx| {
                    let (policy, presentation, sessions) = cx
                        .background_executor()
                        .spawn(async move {
                            let policy = startup_client
                                .update_dynamic_workflow_policy(&startup_workspace, &startup_mode);
                            let presentation =
                                startup_client.read_workspace_presentation(&startup_workspace);
                            let sessions = startup_client.list_sessions(&startup_workspace);
                            (policy, presentation, sessions)
                        })
                        .await;
                    if let Some(entity) = this.upgrade() {
                        entity.update(cx, |app, cx| {
                            if app.kernel_generation != generation {
                                return;
                            }
                            if let Ok(presentation) = presentation {
                                app.slash_commands = parse_slash_commands(&presentation);
                            }
                            app.handle_sessions_loaded(sessions, cx);
                            if let Err(error) = policy {
                                app.status_notice =
                                    Some(format!("同步动态工作流策略失败：{error}"));
                            }
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            Err(error) => {
                self.kernel_status = KernelStatus::Error(error.clone());
                let markdown = format!(
                    "# 无法启动 Rust 内核\n\n{error}\n\n请先构建内核二进制（`cargo build -p nibi-rs --release`），或设置 `NIBI_KERNEL_BIN` 与 `NIBI_WORKSPACE`。\n\n当前工作区：`{}`",
                    workspace.display()
                );
                self.set_markdown(&markdown, cx);
            }
        }
    }

    fn switch_workspace(&mut self, workspace: PathBuf, cx: &mut Context<Self>) {
        self.workspace_menu_open = false;
        self.model_menu_open = false;
        if workspace == self.workspace {
            cx.notify();
            return;
        }
        self.workspace = workspace;
        self.workspaces = recent_workspaces(&self.workspace);
        self.models = load_model_catalog();
        self.draft_model = None;
        self.deleting = false;
        self.clear_deletion_state();
        self.loading_older = false;
        self.rename_mode = false;
        self.delete_confirm = false;
        self.restart_confirm = false;
        self.restarting = false;
        self.retry_confirm = false;
        self.retrying_turn = false;
        self.release_editing_queue_lock(cx);
        self.reset_git_panel();
        self.sessions.clear();
        self.session_filter = SessionFilter::All;
        self.selected_session = None;
        self.draft_mode = false;
        self.sending = false;
        self.stopping = false;
        self.config_busy = false;
        self.interaction_busy = None;
        self.interaction_answers.clear();
        self.snoozed_interactions.clear();
        self.attachments.clear();
        self.additional_directories.clear();
        self.clear_pending_quotes();
        self.editing_query = None;
        self.editing_queue_item = None;
        self.held_queue_confirm = None;
        self.forking = false;
        self.feedback_busy = false;
        self.conversation_state = ConversationState::default();
        self.status_notice = None;
        self.resource_panel_open = false;
        self.resource_loading = false;
        self.resource_error = None;
        self.resources = ResourceSnapshot::default();
        self.usage_panel_open = false;
        self.usage_loading = false;
        self.usage_error = None;
        self.usage_view = None;
        self.context_panel_open = false;
        self.account_panel_open = false;
        self.attachment_panel_open = false;
        self.reset_attachment_preview();
        self.plans_panel_open = false;
        self.reset_plan_history(cx);
        self.debug_panel_open = false;
        self.reset_debug();
        self.artifact_panel_open = false;
        self.subagent_panel_open = false;
        self.subagent_loading = false;
        self.subagent_loading_more = false;
        self.subagent_error = None;
        self.subagent_directory = SubagentDirectory::default();
        self.subagent_return_session = None;
        self.cancel_login_process();
        self.changes_panel_open = false;
        self.changes_loading = false;
        self.changes_error = None;
        self.changes_selected = None;
        self.changes_report.clear();
        self.rewind_preview = None;
        self.rewind_error = None;
        self.rewind_confirm = false;
        self.rewinding = false;
        self.rewind_notice = None;
        self.background_output_work_id = None;
        self.background_output_loading = false;
        self.background_output_error = None;
        self.background_output = None;
        self.workflow_panel_open = false;
        self.workflow_loading = false;
        self.workflow_error = None;
        self.workflow_scope = WorkflowScope::Project;
        self.workflow_list = WorkflowList::default();
        self.workflow_runs = WorkflowRuns::default();
        self.reset_workflow_events();
        self.reset_workflow_detail();
        self.provider_loading = false;
        self.provider_mutating = false;
        self.provider_testing = None;
        self.kernel_status = KernelStatus::Starting;
        self.set_markdown("正在连接 Rust 内核…", cx);
        self.start_kernel(cx);
        cx.notify();
    }

    fn handle_sessions_loaded(
        &mut self,
        result: Result<Vec<SessionSummary>, String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(mut sessions) => {
                self.kernel_status = KernelStatus::Ready;
                for summary in &mut sessions {
                    if let Some(existing) = self
                        .sessions
                        .iter()
                        .find(|session| session.id == summary.id)
                    {
                        if summary.phase == "idle" && existing.phase != "idle" {
                            summary.phase = existing.phase.clone();
                        }
                        if summary.pending_kind.is_none() {
                            summary.pending_kind = existing.pending_kind.clone();
                            summary.pending_tool = existing.pending_tool.clone();
                        }
                        if summary.title == "未命名任务" && existing.title != "未命名任务"
                        {
                            summary.title = existing.title.clone();
                        }
                        if existing.last_activity_at > summary.last_activity_at {
                            summary.last_activity_at = existing.last_activity_at;
                        }
                    }
                }
                self.sessions = sessions;
                if let Some(first) = self.sessions.first() {
                    let session_id = first.id.clone();
                    self.activate_session(session_id, cx);
                } else {
                    self.start_new_session(cx);
                }
            }
            Err(error) => {
                self.kernel_status = KernelStatus::Error(error.clone());
                self.set_markdown(&format!("无法读取会话列表：{error}"), cx);
                cx.notify();
            }
        }
    }

    fn activate_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        if self.selected_session.as_deref() != Some(session_id.as_str()) {
            self.release_editing_queue_lock(cx);
        }
        self.clear_deletion_state();
        self.draft_mode = false;
        self.model_menu_open = false;
        self.draft_model = None;
        self.loading_older = false;
        self.rename_mode = false;
        self.delete_confirm = false;
        self.restart_confirm = false;
        self.restarting = false;
        self.retry_confirm = false;
        self.retrying_turn = false;
        self.selected_session = Some(session_id.clone());
        self.conversation_state.reset_for(&session_id);
        self.config_busy = false;
        self.interaction_busy = None;
        self.interaction_answers.clear();
        self.snoozed_interactions.clear();
        self.attachments.clear();
        self.additional_directories.clear();
        self.clear_pending_quotes();
        self.editing_query = None;
        self.editing_queue_item = None;
        self.held_queue_confirm = None;
        self.forking = false;
        self.feedback_busy = false;
        self.status_notice = None;
        self.shared_context_busy = false;
        self.shared_context_error = None;
        self.changes_panel_open = false;
        self.changes_loading = false;
        self.changes_error = None;
        self.changes_selected = None;
        self.changes_report.clear();
        self.rewind_preview = None;
        self.rewind_error = None;
        self.rewind_confirm = false;
        self.rewinding = false;
        self.rewind_notice = None;
        self.background_output_work_id = None;
        self.background_output_loading = false;
        self.background_output_error = None;
        self.background_output = None;
        self.subagent_return_session = None;
        self.subagent_loading_more = false;
        self.reset_attachment_preview();
        self.reset_plan_history(cx);
        self.reset_debug();
        self.set_markdown("正在加载会话…", cx);
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        cx.spawn(async move |this, cx| {
            let workspace = workspace;
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { client.subscribe_conversation(&workspace, &session_for_call) })
                .await;
            if let Err(error) = result
                && let Some(entity) = this.upgrade()
            {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation == generation
                        && app.selected_session.as_deref() == Some(session_id.as_str())
                    {
                        app.status_notice = Some(format!("订阅会话失败：{error}"));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        if self.usage_panel_open && self.usage_range == UsageRange::Session {
            self.refresh_usage(cx);
        }
        if self.subagent_panel_open {
            self.refresh_subagents(cx);
        }
        if self.plans_panel_open {
            self.refresh_plans(cx);
        }
        if self.debug_panel_open {
            self.refresh_debug(cx);
        }
        cx.notify();
    }

    fn handle_kernel_event(&mut self, event: KernelEvent, cx: &mut Context<Self>) -> bool {
        match event {
            KernelEvent::StorageState { phase, error_code } => {
                if phase == "failed" {
                    let detail = error_code.unwrap_or_else(|| "unknown".to_owned());
                    self.kernel_status = KernelStatus::Error(format!("存储启动失败：{detail}"));
                    self.status_notice = Some(format!("内核存储启动失败：{detail}"));
                    cx.notify();
                }
            }
            KernelEvent::Frame { topic, payload } => {
                if topic.starts_with("sessions-index/") {
                    self.handle_sessions_index_frame(&payload, cx);
                    return true;
                }
                let Some(session_id) = topic.strip_prefix("conversation/") else {
                    return true;
                };
                if self.selected_session.as_deref() != Some(session_id) {
                    return true;
                }
                match payload["kind"].as_str().unwrap_or_default() {
                    "snapshot" => {
                        if let Some(snapshot) = payload.get("snapshot") {
                            self.conversation_state.apply_snapshot(snapshot);
                            self.sync_pending_interaction_state();
                            self.sync_selected_title();
                            self.refresh_markdown(cx);
                            self.scroll_handle.scroll_to_bottom();
                            cx.notify();
                        }
                    }
                    "deltas" => {
                        if let Some(deltas) = payload.get("deltas")
                            && self.conversation_state.apply_deltas(deltas)
                        {
                            self.sync_pending_interaction_state();
                            self.sync_selected_title();
                            self.refresh_markdown(cx);
                            self.scroll_handle.scroll_to_bottom();
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            }
            KernelEvent::Exited(reason) => {
                self.kernel_status = KernelStatus::Error(reason.clone());
                self.status_notice = Some(reason);
                cx.notify();
            }
        }
        true
    }

    fn handle_sessions_index_frame(&mut self, payload: &Value, cx: &mut Context<Self>) {
        match payload["kind"].as_str().unwrap_or_default() {
            "snapshot" => {
                let Some(items) = payload["snapshot"]["sessions"].as_array() else {
                    return;
                };
                let mut sessions: Vec<SessionSummary> = items
                    .iter()
                    .filter_map(SessionSummary::from_value)
                    .collect();
                sessions.sort_by_key(|session| std::cmp::Reverse(session.last_activity_at));
                self.sessions = sessions;
                self.reconcile_selected_session_after_removal(cx);
                cx.notify();
            }
            "deltas" => {
                let Some(deltas) = payload["deltas"].as_array() else {
                    return;
                };
                let mut changed = false;
                for delta in deltas {
                    match delta["op"].as_str().unwrap_or_default() {
                        "session.upserted" => {
                            if let Some(summary) = SessionSummary::from_value(&delta["session"]) {
                                if let Some(existing) = self
                                    .sessions
                                    .iter_mut()
                                    .find(|session| session.id == summary.id)
                                {
                                    *existing = summary;
                                } else {
                                    self.sessions.insert(0, summary);
                                }
                                self.sessions.sort_by_key(|session| {
                                    std::cmp::Reverse(session.last_activity_at)
                                });
                                changed = true;
                            }
                        }
                        "session.removed" => {
                            if let Some(session_id) = delta["sessionId"].as_str() {
                                let before = self.sessions.len();
                                self.sessions.retain(|session| session.id != session_id);
                                if self.sessions.len() != before {
                                    changed = true;
                                    if self.selected_session.as_deref() == Some(session_id)
                                        && !self.draft_mode
                                    {
                                        self.reconcile_selected_session_after_removal(cx);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if changed {
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn reconcile_selected_session_after_removal(&mut self, cx: &mut Context<Self>) {
        let selected_missing = self
            .selected_session
            .as_ref()
            .is_some_and(|id| !self.sessions.iter().any(|session| &session.id == id));
        if !selected_missing || self.draft_mode {
            return;
        }
        let next = self
            .sessions
            .iter()
            .find(|session| !self.task_index.is_archived(&session.id))
            .map(|session| session.id.clone());
        if let Some(next) = next {
            self.activate_session(next, cx);
        } else {
            self.start_new_session(cx);
        }
    }

    fn select_session(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.deleting {
            return;
        }
        let Some(session) = self.sessions.get(index) else {
            return;
        };
        let session_id = session.id.clone();
        if self.selected_session.as_deref() == Some(session_id.as_str()) && !self.draft_mode {
            return;
        }
        self.activate_session(session_id, cx);
    }

    fn toggle_pin_session(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        if self.draft_mode {
            return;
        }
        let pinned = self.task_index.is_pinned(&session_id);
        match self.task_index.set_pinned(&session_id, !pinned) {
            Ok(()) => {
                self.status_notice = Some(if pinned {
                    "已取消置顶会话。".to_owned()
                } else {
                    "已置顶会话。".to_owned()
                });
            }
            Err(error) => {
                self.status_notice = Some(format!("更新置顶状态失败：{error}"));
            }
        }
        cx.notify();
    }

    fn toggle_archive_session(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        if self.draft_mode || self.deleting {
            return;
        }
        let archived = self.task_index.is_archived(&session_id);
        let next = !archived;
        match self.task_index.set_archived(&session_id, next) {
            Ok(()) => {
                let still_visible = match self.session_filter {
                    SessionFilter::Archived => next,
                    _ => !next,
                };
                let notice = if next {
                    "已归档会话。"
                } else {
                    "已取消归档会话。"
                };
                if still_visible {
                    self.status_notice = Some(notice.to_owned());
                    cx.notify();
                } else {
                    self.start_new_session(cx);
                    self.status_notice = Some(notice.to_owned());
                    cx.notify();
                }
            }
            Err(error) => {
                self.status_notice = Some(format!("更新归档状态失败：{error}"));
                cx.notify();
            }
        }
    }

    fn start_new_session(&mut self, cx: &mut Context<Self>) {
        if self.sending || self.deleting {
            return;
        }
        self.release_editing_queue_lock(cx);
        self.clear_deletion_state();
        self.draft_mode = true;
        self.model_menu_open = false;
        self.draft_model = None;
        self.loading_older = false;
        self.rename_mode = false;
        self.delete_confirm = false;
        self.restart_confirm = false;
        self.restarting = false;
        self.retry_confirm = false;
        self.retrying_turn = false;
        self.selected_session = None;
        self.conversation_state = ConversationState::default();
        self.config_busy = false;
        self.interaction_busy = None;
        self.interaction_answers.clear();
        self.snoozed_interactions.clear();
        self.attachments.clear();
        self.additional_directories.clear();
        self.clear_pending_quotes();
        self.editing_query = None;
        self.editing_queue_item = None;
        self.held_queue_confirm = None;
        self.forking = false;
        self.feedback_busy = false;
        self.status_notice = None;
        self.shared_context_busy = false;
        self.shared_context_error = None;
        self.changes_panel_open = false;
        self.changes_loading = false;
        self.changes_error = None;
        self.changes_selected = None;
        self.changes_report.clear();
        self.rewind_preview = None;
        self.rewind_error = None;
        self.rewind_confirm = false;
        self.rewinding = false;
        self.rewind_notice = None;
        self.background_output_work_id = None;
        self.background_output_loading = false;
        self.background_output_error = None;
        self.background_output = None;
        self.subagent_loading = false;
        self.subagent_loading_more = false;
        self.subagent_error = None;
        self.subagent_directory = SubagentDirectory::default();
        self.subagent_return_session = None;
        self.reset_attachment_preview();
        self.reset_plan_history(cx);
        self.reset_debug();
        let markdown = format!(
            "### 新任务\n\n在下方输入第一条任务，发送后会创建会话。\n\n工作区：`{}`",
            self.workspace.display()
        );
        self.set_markdown(&markdown, cx);
        if self.usage_panel_open && self.usage_range == UsageRange::Session {
            self.refresh_usage(cx);
        }
        cx.notify();
    }

    fn sync_pending_interaction_state(&mut self) {
        if let Some(busy) = self.interaction_busy.clone()
            && !self
                .conversation_state
                .pending_interactions
                .iter()
                .any(|interaction| interaction["interactionId"].as_str() == Some(busy.as_str()))
        {
            self.interaction_busy = None;
        }
    }

    fn ensure_countdown_timer(&mut self, cx: &mut Context<Self>) {
        if self.countdown_ticking {
            return;
        }
        self.countdown_ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Some(entity) = this.upgrade() else {
                    break;
                };
                entity.update(cx, |app, cx| {
                    let now = now_millis();
                    if app
                        .conversation_state
                        .pending_interactions
                        .iter()
                        .any(|interaction| auto_resolution_countdown(interaction, now).is_some())
                    {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn snooze_interaction(&mut self, interaction_id: &str, cx: &mut Context<Self>) {
        let Some(interaction) = self
            .conversation_state
            .pending_interactions
            .iter()
            .find(|interaction| interaction["interactionId"].as_str() == Some(interaction_id))
            .cloned()
        else {
            return;
        };
        let has_active_countdown = interaction
            .get("autoResolution")
            .is_some_and(|auto| !auto.is_null() && auto["state"].as_str() != Some("snoozed"));
        if !has_active_countdown || !self.snoozed_interactions.insert(interaction_id.to_owned()) {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.snoozed_interactions.remove(interaction_id);
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.snoozed_interactions.remove(interaction_id);
            return;
        };
        let generation = self.kernel_generation;
        let interaction_for_call = interaction_id.to_owned();
        let snoozed_key = interaction_id.to_owned();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.snooze_interaction_auto_resolution(&session_id, &interaction_for_call)
                })
                .await;
            if result.is_err()
                && let Some(entity) = this.upgrade()
            {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation == generation
                        && app.snoozed_interactions.remove(&snoozed_key)
                    {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn respond_permission(
        &mut self,
        interaction_id: String,
        option_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let feedback = self.permission_feedback.read(cx).value().trim().to_owned();
        let mut answer = json!({"optionId": option_id});
        if !feedback.is_empty() {
            self.permission_feedback
                .update(cx, |state, cx| state.set_value("", window, cx));
            let feedback: String = feedback.chars().take(4096).collect();
            answer["freeText"] = json!(feedback);
        }
        self.respond_interaction(interaction_id, answer, cx);
    }

    fn request_workspace_hook_review(&mut self, cx: &mut Context<Self>) {
        let Some(admission) =
            parse_workspace_hook_admission(&self.conversation_state.workspace_hook_admission)
        else {
            return;
        };
        let Some(session_id) = self.selected_session.clone() else {
            self.status_notice = Some("请先打开一个会话。".to_owned());
            cx.notify();
            return;
        };
        let workspace_identity = self.workspace.to_string_lossy().into_owned();
        let payload = admission.request_payload(&session_id, &workspace_identity);
        self.send_hook_command(
            "requestWorkspaceHookReview",
            "请求工作区 Hook 审核",
            payload,
            cx,
        );
    }

    fn trust_hook_items(
        &mut self,
        request: &HookReviewRequest,
        item_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if item_ids.is_empty() {
            return;
        }
        let payload = request.trust_payload(&item_ids);
        self.send_hook_command("respondWorkspaceHookReview", "信任工作区 Hook", payload, cx);
    }

    fn toggle_hook_item(
        &mut self,
        request: &HookReviewRequest,
        item_id: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let payload = request.toggle_payload(item_id, enabled);
        self.send_hook_command(
            "toggleWorkspaceHookReviewItem",
            if enabled {
                "启用工作区 Hook"
            } else {
                "禁用工作区 Hook"
            },
            payload,
            cx,
        );
    }

    fn revoke_hook_items(
        &mut self,
        request: &HookReviewRequest,
        item_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if item_ids.is_empty() {
            return;
        }
        let payload = request.revoke_payload(&item_ids);
        self.send_hook_command(
            "revokeWorkspaceHookTrust",
            "撤销工作区 Hook 信任",
            payload,
            cx,
        );
    }

    fn send_hook_command(
        &mut self,
        kind: &'static str,
        action: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
    ) {
        if self.hook_review_busy {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.status_notice = Some("请先打开一个会话。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.hook_review_busy = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(
                    async move { client.workspace_hook_command(&session_for_call, kind, payload) },
                )
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.hook_review_busy = false;
                    if let Err(error) = result {
                        app.status_notice = Some(format!("{action}失败：{error}"));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn respond_interaction(
        &mut self,
        interaction_id: String,
        answer: Value,
        cx: &mut Context<Self>,
    ) {
        if self.interaction_busy.as_deref() == Some(interaction_id.as_str()) {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let generation = self.kernel_generation;
        self.interaction_busy = Some(interaction_id.clone());
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let interaction_for_call = interaction_id.clone();
            let session_for_call = session_id;
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.resolve_interaction(&session_for_call, &interaction_for_call, answer)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    if app.interaction_busy.as_deref() == Some(interaction_id.as_str()) {
                        app.interaction_busy = None;
                    }
                    if let Err(error) = result {
                        app.status_notice = Some(format!("提交交互应答失败：{error}"));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn answer_question_option(
        &mut self,
        interaction_id: String,
        question: String,
        value: String,
        questions: Vec<Value>,
        multi_select: bool,
        cx: &mut Context<Self>,
    ) {
        if self.interaction_busy.as_deref() == Some(interaction_id.as_str()) {
            return;
        }
        self.snooze_interaction(&interaction_id, cx);
        let key = interaction_answer_key(&interaction_id, &question);
        if multi_select {
            let selected = self.interaction_answers.entry(key).or_default();
            if let Some(position) = selected.iter().position(|entry| entry == &value) {
                selected.remove(position);
            } else {
                selected.push(value);
            }
            cx.notify();
            return;
        }
        self.interaction_answers.insert(key, vec![value]);
        let has_multi = questions
            .iter()
            .any(|entry| entry["multiSelect"].as_bool() == Some(true));
        let answer = if has_multi {
            None
        } else if questions.len() <= 1 {
            let content =
                build_question_content(&interaction_id, &questions, &self.interaction_answers);
            Some(json!({"action": "accept", "content": content}))
        } else {
            let complete = questions.iter().all(|entry| {
                entry["question"]
                    .as_str()
                    .map(|text| {
                        self.interaction_answers
                            .get(&interaction_answer_key(&interaction_id, text))
                            .is_some_and(|selected| !selected.is_empty())
                    })
                    .unwrap_or(true)
            });
            complete.then(|| {
                let content =
                    build_question_content(&interaction_id, &questions, &self.interaction_answers);
                json!({"action": "accept", "content": content})
            })
        };
        if let Some(answer) = answer {
            self.respond_interaction(interaction_id, answer, cx);
        } else {
            cx.notify();
        }
    }

    fn submit_question_answers(
        &mut self,
        interaction_id: String,
        questions: Vec<Value>,
        cx: &mut Context<Self>,
    ) {
        if self.interaction_busy.as_deref() == Some(interaction_id.as_str()) {
            return;
        }
        self.snooze_interaction(&interaction_id, cx);
        let content =
            build_question_content(&interaction_id, &questions, &self.interaction_answers);
        self.respond_interaction(
            interaction_id,
            json!({"action": "accept", "content": content}),
            cx,
        );
    }

    fn submit_interaction_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.interaction_reply.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some(interaction) = self
            .conversation_state
            .pending_interactions
            .iter()
            .find(|interaction| {
                interaction["kind"].as_str() == Some("userInput")
                    && interaction["payload"]["freeText"].as_bool() == Some(true)
            })
            .cloned()
        else {
            return;
        };
        let Some(interaction_id) = interaction["interactionId"].as_str().map(str::to_owned) else {
            return;
        };
        if self.interaction_busy.as_deref() == Some(interaction_id.as_str()) {
            return;
        }
        self.snooze_interaction(&interaction_id, cx);
        self.interaction_reply
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.respond_interaction(
            interaction_id,
            json!({"action": "accept", "content": {"answer": text}}),
            cx,
        );
    }

    fn stop_session(&mut self, cx: &mut Context<Self>) {
        if self.stopping {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let generation = self.kernel_generation;
        self.stopping = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id;
            let result = cx
                .background_executor()
                .spawn(async move { client.stop_session(&session_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.stopping = false;
                    if let Err(error) = result {
                        app.status_notice = Some(format!("停止任务失败：{error}"));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn begin_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        if self.draft_mode {
            return;
        }
        let title = self
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.title.clone())
            .unwrap_or_else(|| self.conversation_state.title.clone());
        self.rename_input
            .update(cx, |state, cx| state.set_value(title, window, cx));
        self.rename_mode = true;
        self.delete_confirm = false;
        self.restart_confirm = false;
        self.restarting = false;
        self.retry_confirm = false;
        self.retrying_turn = false;
        self.status_notice = None;
        cx.notify();
    }

    fn submit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.rename_mode {
            return;
        }
        let title = self.rename_input.read(cx).value().trim().to_owned();
        if title.is_empty() {
            self.status_notice = Some("会话标题不能为空。".to_owned());
            cx.notify();
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.rename_mode = false;
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.rename_mode = false;
        self.status_notice = None;
        self.rename_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let title_for_call = title.clone();
            let result = cx
                .background_executor()
                .spawn(async move { client.rename_session(&session_for_call, &title_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    match result {
                        Ok(_) => {
                            if let Some(session) = app
                                .sessions
                                .iter_mut()
                                .find(|session| session.id == session_id)
                            {
                                session.title = title.clone();
                            }
                            if app.selected_session.as_deref() == Some(session_id.as_str()) {
                                app.conversation_state.title = title;
                            }
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("重命名会话失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn clear_deletion_state(&mut self) {
        self.deletion_preview = None;
        self.deletion_loading = false;
        self.deletion_busy = false;
        self.deletion_error = None;
        self.deletion_request_seq = self.deletion_request_seq.wrapping_add(1);
    }

    fn preview_session_deletion(&mut self, cx: &mut Context<Self>) {
        if self.deletion_loading || self.deletion_busy {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        if self.draft_mode {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.deletion_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        self.delete_confirm = false;
        self.deletion_loading = true;
        self.deletion_error = None;
        self.deletion_preview = None;
        self.deletion_request_seq = self.deletion_request_seq.wrapping_add(1);
        let request_id = self.deletion_request_seq;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let workspace_for_call = workspace.clone();
            let result = cx
                .background_executor()
                .spawn(
                    async move { client.deletion_preview(&workspace_for_call, &session_for_call) },
                )
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.deletion_request_seq != request_id
                        || app.workspace != workspace
                    {
                        return;
                    }
                    app.deletion_loading = false;
                    match result {
                        Ok(value) => match deletion::parse_deletion_preview(&value) {
                            Ok(preview) => {
                                app.deletion_preview = Some(preview);
                                app.deletion_error = None;
                            }
                            Err(error) => {
                                app.deletion_preview = None;
                                app.deletion_error = Some(error);
                            }
                        },
                        Err(error) => {
                            app.deletion_preview = None;
                            app.deletion_error = Some(format!("删除预检失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn execute_permanent_deletion(&mut self, cx: &mut Context<Self>) {
        if self.deletion_busy {
            return;
        }
        let Some(preview) = self.deletion_preview.clone() else {
            return;
        };
        if !preview.can_execute() {
            return;
        }
        let session_id = if preview.session_id.is_empty() {
            self.selected_session.clone().unwrap_or_default()
        } else {
            preview.session_id.clone()
        };
        let Some(client) = self.kernel.clone() else {
            self.deletion_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        let request_id = self.deletion_request_seq;
        let operation_id = format!("gpui-delete-{}", now_millis());
        self.deletion_busy = true;
        self.deletion_error = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let workspace_for_call = workspace.clone();
            let revision = preview.revision.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.deletion_execute(
                        &workspace_for_call,
                        &session_for_call,
                        &revision,
                        &operation_id,
                    )
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.deletion_request_seq != request_id
                        || app.workspace != workspace
                    {
                        return;
                    }
                    app.deletion_busy = false;
                    match result {
                        Ok(value) => {
                            let executed = deletion::parse_deletion_execute(&value);
                            if executed.status == "deleted" {
                                let mut ids = executed.session_ids.clone();
                                if ids.is_empty() {
                                    ids.push(session_id.clone());
                                }
                                for id in &ids {
                                    let _ = app.task_index.forget(id);
                                }
                                app.sessions.retain(|session| !ids.contains(&session.id));
                                app.deletion_preview = None;
                                app.deletion_error = None;
                                app.delete_confirm = false;
                                let selected_removed = app
                                    .selected_session
                                    .as_deref()
                                    .is_some_and(|selected| ids.iter().any(|id| id == selected));
                                if selected_removed {
                                    app.select_next_after_deletion(cx);
                                }
                                app.status_notice = Some(format!(
                                    "已永久删除 {} 个会话（保留 {} 个附件引用）。",
                                    ids.len(),
                                    executed.retained_artifacts
                                ));
                            } else {
                                let reason = executed
                                    .reason
                                    .clone()
                                    .unwrap_or_else(|| "未知原因".to_owned());
                                app.deletion_error = Some(format!(
                                    "永久删除未完成（{}）：{reason}",
                                    executed.status
                                ));
                            }
                        }
                        Err(error) => {
                            app.deletion_error = Some(format!("永久删除失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn select_next_after_deletion(&mut self, cx: &mut Context<Self>) {
        let next = self
            .sessions
            .iter()
            .find(|session| {
                if self.session_filter == SessionFilter::Archived {
                    self.task_index.is_archived(&session.id)
                } else {
                    !self.task_index.is_archived(&session.id)
                }
            })
            .map(|session| session.id.clone());
        if let Some(next) = next {
            self.activate_session(next, cx);
        } else {
            self.start_new_session(cx);
        }
    }

    fn delete_selected_session(&mut self, cx: &mut Context<Self>) {
        if self.deleting || self.sending || self.stopping || self.draft_mode {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.delete_confirm = false;
        self.restart_confirm = false;
        self.restarting = false;
        self.retry_confirm = false;
        self.retrying_turn = false;
        self.rename_mode = false;
        self.deleting = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { client.delete_session(&session_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.deleting = false;
                    match result {
                        Ok(_) => {
                            let _ = app.task_index.forget(&session_id);
                            app.sessions.retain(|session| session.id != session_id);
                            if app.selected_session.as_deref() == Some(session_id.as_str()) {
                                let next = app
                                    .sessions
                                    .iter()
                                    .find(|session| !app.task_index.is_archived(&session.id))
                                    .map(|session| session.id.clone());
                                if let Some(next) = next {
                                    app.activate_session(next, cx);
                                } else {
                                    app.start_new_session(cx);
                                }
                            }
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("删除会话失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn run_config_command<F>(&mut self, action: &'static str, cx: &mut Context<Self>, send: F)
    where
        F: FnOnce(Arc<KernelClient>, String, u64) -> Result<Value, String> + Send + 'static,
    {
        if self.config_busy {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.status_notice = Some("请先打开一个会话，再切换模型或模式。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let generation = self.kernel_generation;
        let revision = self.conversation_state.revision;
        self.config_busy = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { send(client, session_id, revision) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.config_busy = false;
                    if let Err(error) = result {
                        app.status_notice = Some(format!("{action}失败：{error}"));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn set_collaboration_mode(&mut self, mode: &str, cx: &mut Context<Self>) {
        let mode = mode.to_owned();
        self.run_config_command("切换模式", cx, move |client, session_id, revision| {
            client.switch_collaboration_mode(&session_id, &mode, revision)
        });
    }

    fn set_followup_mode(&mut self, mode: &str, cx: &mut Context<Self>) {
        let mode = mode.to_owned();
        self.run_config_command(
            "切换跟进方式",
            cx,
            move |client, session_id, revision| {
                client.set_followup_mode(&session_id, &mode, revision)
            },
        );
    }

    fn set_thought_level(&mut self, thought: &str, cx: &mut Context<Self>) {
        let provider = self.conversation_state.provider().to_owned();
        let model = self.conversation_state.model().to_owned();
        if provider.is_empty() || model.is_empty() {
            self.status_notice = Some("当前会话还没有选择模型。".to_owned());
            cx.notify();
            return;
        }
        let thought = thought.to_owned();
        self.run_config_command(
            "切换思考强度",
            cx,
            move |client, session_id, revision| {
                client.switch_model_config(&session_id, &provider, &model, &thought, revision)
            },
        );
    }

    fn select_model(&mut self, option: ModelOption, cx: &mut Context<Self>) {
        self.model_menu_open = false;
        if self.draft_mode || self.selected_session.is_none() {
            if self.draft_mode {
                self.draft_model = Some(option);
            }
            cx.notify();
            return;
        }
        let current_provider = self.conversation_state.provider().to_owned();
        let current_model = self.conversation_state.model().to_owned();
        if current_provider == option.provider && current_model == option.model {
            cx.notify();
            return;
        }
        let thought =
            default_thought_for(&option.thought_levels, self.conversation_state.thought());
        let provider = option.provider.clone();
        let model = option.model.clone();
        self.run_config_command("切换模型", cx, move |client, session_id, revision| {
            client.switch_model_config(&session_id, &provider, &model, &thought, revision)
        });
        cx.notify();
    }

    fn compact_session(&mut self, cx: &mut Context<Self>) {
        self.run_config_command("压缩上下文", cx, |client, session_id, _revision| {
            client.compact_session(&session_id)
        });
    }

    fn pause_goal(&mut self, cx: &mut Context<Self>) {
        self.run_config_command("暂停目标", cx, |client, session_id, revision| {
            client.pause_goal(&session_id, revision)
        });
    }

    fn resume_goal(&mut self, cx: &mut Context<Self>) {
        self.run_config_command("恢复目标", cx, |client, session_id, revision| {
            client.resume_goal(&session_id, revision)
        });
    }

    fn send_queued_now(&mut self, queue_item_id: String, cx: &mut Context<Self>) {
        self.run_config_command(
            "立即发送队列项",
            cx,
            move |client, session_id, revision| {
                client.send_queued_now(&session_id, &queue_item_id, revision)
            },
        );
    }

    fn delete_queue_item(&mut self, queue_item_id: String, cx: &mut Context<Self>) {
        self.run_config_command(
            "删除队列项",
            cx,
            move |client, session_id, revision| {
                client.delete_queue_item(&session_id, &queue_item_id, revision)
            },
        );
    }

    fn reorder_queue_item(
        &mut self,
        queue_item_id: String,
        before_queue_item_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.run_config_command(
            "调整队列顺序",
            cx,
            move |client, session_id, revision| {
                client.reorder_queue_item(
                    &session_id,
                    &queue_item_id,
                    before_queue_item_id.as_deref(),
                    revision,
                )
            },
        );
    }

    fn set_auto_drain(&mut self, auto_drain: bool, cx: &mut Context<Self>) {
        self.run_config_command(
            "切换自动发送",
            cx,
            move |client, session_id, revision| {
                client.set_auto_drain(&session_id, auto_drain, revision)
            },
        );
    }

    fn cancel_background_work(&mut self, work_id: String, cx: &mut Context<Self>) {
        self.run_config_command(
            "取消后台任务",
            cx,
            move |client, session_id, _revision| {
                client.cancel_background_work(&session_id, &work_id)
            },
        );
    }

    fn load_background_output(&mut self, work_id: String, cx: &mut Context<Self>) {
        let same_work = self.background_output_work_id.as_deref() == Some(work_id.as_str());
        if same_work && self.background_output.is_some() {
            self.background_output = None;
            self.background_output_work_id = None;
            self.background_output_error = None;
            self.background_output_loading = false;
            cx.notify();
            return;
        }
        if self.draft_mode {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.background_output_error = Some("Rust 内核未连接。".to_owned());
            self.background_output_loading = false;
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let selected_work = work_id.clone();
        let work_for_call = work_id.clone();
        let selected_session = session_id.clone();
        self.background_output_work_id = Some(work_id);
        self.background_output = None;
        self.background_output_error = None;
        self.background_output_loading = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.background_bash_output(&session_id, &work_for_call)?;
                    Ok::<_, String>(parse_background_bash_output(&value))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session != Some(selected_session)
                        || app.background_output_work_id.as_deref() != Some(selected_work.as_str())
                    {
                        return;
                    }
                    app.background_output_loading = false;
                    match result {
                        Ok(view) => {
                            app.background_output = Some(view);
                            app.background_output_error = None;
                        }
                        Err(error) => {
                            app.background_output = None;
                            app.background_output_error =
                                Some(format!("读取后台输出失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn toggle_settings_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_menu_open = !self.settings_menu_open;
        if self.settings_menu_open {
            self.settings = settings::load_settings();
            let language = self.settings.reply_language.clone();
            self.reply_language_input
                .update(cx, |state, cx| state.set_value(language, window, cx));
        }
        cx.notify();
    }

    fn toggle_auto_resolution(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.ask_auto_resolution;
        match settings::update_field("askUserQuestionAutoResolutionEnabled", Some(json!(next))) {
            Ok(()) => {
                self.settings.ask_auto_resolution = next;
                self.status_notice = None;
                if let Some(client) = self.kernel.clone() {
                    let workspace = self.workspace.clone();
                    let generation = self.kernel_generation;
                    cx.spawn(async move |this, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                client.update_interaction_preferences(&workspace, next)
                            })
                            .await;
                        if let Err(error) = result
                            && let Some(entity) = this.upgrade()
                        {
                            entity.update(cx, |app, cx| {
                                if app.kernel_generation == generation {
                                    app.status_notice =
                                        Some(format!("同步自动结束偏好失败：{error}"));
                                    cx.notify();
                                }
                            });
                        }
                    })
                    .detach();
                }
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    fn toggle_full_retention(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.full_retention_enabled;
        match settings::update_field("modelIoFullRetentionEnabled", Some(json!(next))) {
            Ok(()) => {
                self.settings.full_retention_enabled = next;
                self.status_notice = None;
                if let Some(client) = self.kernel.clone() {
                    let workspace = self.workspace.clone();
                    let generation = self.kernel_generation;
                    cx.spawn(async move |this, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(
                                async move { client.update_model_io_preferences(&workspace, next) },
                            )
                            .await;
                        if let Err(error) = result
                            && let Some(entity) = this.upgrade()
                        {
                            entity.update(cx, |app, cx| {
                                if app.kernel_generation == generation {
                                    app.status_notice =
                                        Some(format!("同步模型 I/O 偏好失败：{error}"));
                                    cx.notify();
                                }
                            });
                        }
                    })
                    .detach();
                }
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    fn toggle_memory_enabled(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.memory_enabled;
        match settings::update_field("memoryEnabled", Some(json!(next))) {
            Ok(()) => {
                self.settings.memory_enabled = next;
                self.status_notice = None;
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    fn toggle_native_search(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.native_search;
        match settings::update_field("nativeSearchEnhancementsEnabled", Some(json!(next))) {
            Ok(()) => {
                self.settings.native_search = next;
                self.status_notice = None;
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    fn cycle_tool_search_mode(&mut self, cx: &mut Context<Self>) {
        let next = self.settings.next_tool_search_mode();
        match settings::update_field("toolSearchMode", Some(json!(next))) {
            Ok(()) => {
                self.settings.tool_search_mode = next.to_owned();
                self.status_notice = None;
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    fn cycle_dynamic_workflow_mode(&mut self, cx: &mut Context<Self>) {
        let next = self.settings.next_dynamic_workflow_mode();
        match settings::update_field("dynamicWorkflowMode", Some(json!(next))) {
            Ok(()) => {
                self.settings.dynamic_workflow_mode = next.to_owned();
                self.status_notice = None;
                if let Some(client) = self.kernel.clone() {
                    client.set_dynamic_workflow_mode(next);
                    let workspace = self.workspace.clone();
                    let mode = next.to_owned();
                    let generation = self.kernel_generation;
                    cx.spawn(async move |this, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                let policy =
                                    client.update_dynamic_workflow_policy(&workspace, &mode);
                                let presentation = client.read_workspace_presentation(&workspace);
                                (policy, presentation)
                            })
                            .await;
                        if let Some(entity) = this.upgrade() {
                            entity.update(cx, |app, cx| {
                                if app.kernel_generation != generation {
                                    return;
                                }
                                match result {
                                    (Ok(_), presentation) => {
                                        if let Ok(presentation) = presentation {
                                            app.slash_commands =
                                                parse_slash_commands(&presentation);
                                        }
                                    }
                                    (Err(error), _) => {
                                        app.status_notice =
                                            Some(format!("同步动态工作流策略失败：{error}"));
                                    }
                                }
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                }
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    fn save_reply_language(&mut self, cx: &mut Context<Self>) {
        let text = self.reply_language_input.read(cx).value().trim().to_owned();
        let stored = if text.is_empty() {
            None
        } else {
            let trimmed: String = text.chars().take(256).collect();
            Some(json!(trimmed))
        };
        match settings::update_field("replyLanguage", stored) {
            Ok(()) => {
                self.settings.reply_language = text.chars().take(256).collect();
                self.status_notice = None;
            }
            Err(error) => {
                self.status_notice = Some(format!("保存回复语言失败：{error}"));
            }
        }
        cx.notify();
    }

    fn toggle_provider_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.provider_panel_open = !self.provider_panel_open;
        if self.provider_panel_open {
            self.refresh_providers(cx);
        } else {
            self.provider_confirm_remove = None;
            self.provider_key_input
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        cx.notify();
    }

    fn test_provider_connectivity(
        &mut self,
        provider_id: String,
        model_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.provider_testing.is_some() {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.provider_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        let provider_for_check = provider_id.clone();
        self.provider_testing = Some(provider_id.clone());
        self.provider_error = None;
        self.provider_notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.test_model_connectivity(&workspace, &provider_id, &model_id)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.provider_testing.as_deref() != Some(provider_for_check.as_str())
                    {
                        return;
                    }
                    app.provider_testing = None;
                    match result {
                        Ok(_) => {
                            app.provider_notice =
                                Some(format!("{provider_for_check} 连通性测试通过。"));
                            app.provider_error = None;
                        }
                        Err(error) => {
                            app.provider_error =
                                Some(format!("{provider_for_check} 连通性测试失败：{error}"));
                            app.provider_notice = None;
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn refresh_providers(&mut self, cx: &mut Context<Self>) {
        if self.provider_loading || self.provider_mutating {
            return;
        }
        let generation = self.kernel_generation;
        self.provider_loading = true;
        self.provider_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { providers::fetch_providers() })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.provider_loading = false;
                    match result {
                        Ok(items) => {
                            app.providers = items;
                            app.provider_error = None;
                        }
                        Err(error) => {
                            app.provider_error = Some(format!("读取 Provider 列表失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn select_provider_template(&mut self, id: String, cx: &mut Context<Self>) {
        self.provider_template_selected = Some(id);
        self.provider_notice = None;
        cx.notify();
    }

    fn add_selected_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.provider_loading || self.provider_mutating {
            return;
        }
        let Some(template) = self.provider_template_selected.as_deref().and_then(|id| {
            self.provider_templates
                .iter()
                .find(|template| template.id == id)
                .cloned()
        }) else {
            self.provider_error = Some("请先选择一个内置模板。".to_owned());
            cx.notify();
            return;
        };
        let key = self.provider_key_input.read(cx).value().trim().to_owned();
        let template_name = template.name.clone();
        let generation = self.kernel_generation;
        self.provider_mutating = true;
        self.provider_error = None;
        self.provider_notice = None;
        cx.spawn_in(window, async move |this, cx| {
            let key_for_call = if key.is_empty() { None } else { Some(key) };
            let result = cx
                .background_executor()
                .spawn(async move {
                    providers::add_provider_from_template(
                        &template,
                        &template.name,
                        key_for_call.as_deref(),
                    )
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.provider_mutating = false;
                    match result {
                        Ok(_) => {
                            app.provider_key_input
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            app.provider_notice = Some(format!("已添加 Provider：{template_name}"));
                            app.provider_error = None;
                            app.models = load_model_catalog();
                            app.refresh_providers(cx);
                        }
                        Err(error) => {
                            app.provider_error = Some(format!("添加 Provider 失败：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn update_provider_key(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.provider_loading || self.provider_mutating {
            return;
        }
        let key = self.provider_key_input.read(cx).value().trim().to_owned();
        if key.is_empty() {
            self.provider_error = Some("请先在 API Key 输入框填入密钥。".to_owned());
            cx.notify();
            return;
        }
        let generation = self.kernel_generation;
        self.provider_mutating = true;
        self.provider_error = None;
        self.provider_notice = None;
        cx.spawn_in(window, async move |this, cx| {
            let id_for_call = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { providers::set_provider_key(&id_for_call, &key) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.provider_mutating = false;
                    match result {
                        Ok(_) => {
                            app.provider_key_input
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            app.provider_notice = Some(format!("已更新密钥：{id}"));
                            app.provider_error = None;
                            app.models = load_model_catalog();
                            app.refresh_providers(cx);
                        }
                        Err(error) => {
                            app.provider_error = Some(format!("更新密钥失败：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn set_default_provider(&mut self, id: String, cx: &mut Context<Self>) {
        if self.provider_loading || self.provider_mutating {
            return;
        }
        let generation = self.kernel_generation;
        self.provider_mutating = true;
        self.provider_error = None;
        self.provider_notice = None;
        cx.spawn(async move |this, cx| {
            let id_for_call = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { providers::use_provider(&id_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.provider_mutating = false;
                    match result {
                        Ok(_) => {
                            app.provider_notice = Some(format!("已设为默认 Provider：{id}"));
                            app.provider_error = None;
                            app.models = load_model_catalog();
                            app.refresh_providers(cx);
                        }
                        Err(error) => {
                            app.provider_error = Some(format!("设为默认失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn request_remove_provider(&mut self, id: String, cx: &mut Context<Self>) {
        if self.provider_loading || self.provider_mutating {
            return;
        }
        if self.provider_confirm_remove.as_deref() != Some(id.as_str()) {
            self.provider_confirm_remove = Some(id);
            self.provider_notice = None;
            cx.notify();
            return;
        }
        self.provider_confirm_remove = None;
        let generation = self.kernel_generation;
        self.provider_mutating = true;
        self.provider_error = None;
        self.provider_notice = None;
        cx.spawn(async move |this, cx| {
            let id_for_call = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { providers::remove_provider(&id_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.provider_mutating = false;
                    match result {
                        Ok(_) => {
                            app.provider_notice = Some(format!("已删除 Provider：{id}"));
                            app.provider_error = None;
                            app.models = load_model_catalog();
                            app.refresh_providers(cx);
                        }
                        Err(error) => {
                            app.provider_error = Some(format!("删除 Provider 失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn toggle_usage_panel(&mut self, cx: &mut Context<Self>) {
        self.usage_panel_open = !self.usage_panel_open;
        if self.usage_panel_open {
            self.refresh_usage(cx);
        }
        cx.notify();
    }

    fn cycle_usage_range(&mut self, cx: &mut Context<Self>) {
        self.usage_range = self.usage_range.next();
        self.usage_view = None;
        self.refresh_usage(cx);
    }

    fn refresh_usage(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.kernel.clone() else {
            self.usage_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let range = self.usage_range;
        let session_id = if range == UsageRange::Session {
            self.selected_session.clone().filter(|_| !self.draft_mode)
        } else {
            None
        };
        if range == UsageRange::Session && session_id.is_none() {
            self.usage_loading = false;
            self.usage_view = None;
            self.usage_error = Some("请先打开一个会话查看本会话用量。".to_owned());
            cx.notify();
            return;
        }
        let generation = self.kernel_generation;
        self.usage_loading = true;
        self.usage_error = None;
        cx.spawn(async move |this, cx| {
            let requested_session = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    match range.stats_range() {
                        Some(key) => client
                            .usage_stats(key)
                            .map(|value| format_app_usage(range.label(), &value)),
                        None => {
                            let sid = requested_session.unwrap_or_default();
                            client
                                .conversation_usage(&sid)
                                .map(|value| format_session_usage(&sid, &value))
                        }
                    }
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation || app.usage_range != range {
                        return;
                    }
                    if range == UsageRange::Session {
                        let current = if app.draft_mode {
                            None
                        } else {
                            app.selected_session.clone()
                        };
                        if current != session_id {
                            return;
                        }
                    }
                    app.usage_loading = false;
                    match result {
                        Ok(view) => {
                            app.usage_view = Some(view);
                        }
                        Err(error) => {
                            app.usage_error = Some(format!("读取用量失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn toggle_artifact_panel(&mut self, cx: &mut Context<Self>) {
        self.artifact_panel_open = !self.artifact_panel_open;
        cx.notify();
    }

    fn reset_attachment_preview(&mut self) {
        self.attachment_request_id = self.attachment_request_id.wrapping_add(1);
        self.attachment_selected = None;
        self.attachment_loading = false;
        self.attachment_error = None;
        self.attachment_preview = None;
    }

    fn toggle_attachment_panel(&mut self, cx: &mut Context<Self>) {
        self.attachment_panel_open = !self.attachment_panel_open;
        cx.notify();
    }

    fn select_attachment(&mut self, key: (u64, usize), cx: &mut Context<Self>) {
        let Some(entry) = self
            .conversation_state
            .user_attachments()
            .into_iter()
            .find(|entry| entry.key() == key)
        else {
            return;
        };
        self.attachment_request_id = self.attachment_request_id.wrapping_add(1);
        let request_id = self.attachment_request_id;
        self.attachment_selected = Some(key);
        self.attachment_loading = true;
        self.attachment_error = None;
        self.attachment_preview = None;
        let Some(session_id) = self.selected_session.clone() else {
            self.attachment_loading = false;
            self.attachment_error = Some("请先打开一个会话查看附件。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.attachment_loading = false;
            self.attachment_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { load_attachment_preview(&client, &session_for_call, &entry) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.attachment_request_id != request_id
                        || app.selected_session.as_deref() != Some(session_id.as_str())
                    {
                        return;
                    }
                    app.attachment_loading = false;
                    match result {
                        Ok(preview) => {
                            app.attachment_preview = Some(preview);
                            app.attachment_error = None;
                        }
                        Err(error) => {
                            app.attachment_preview = None;
                            app.attachment_error = Some(error);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn reset_plan_history(&mut self, cx: &mut Context<Self>) {
        self.plans_loading = false;
        self.plans_error = None;
        self.plan_history = PlanHistory::default();
        self.plan_history_selected = None;
        self.plan_detail
            .update(cx, |state, cx| state.set_text("", cx));
    }

    fn toggle_plans_panel(&mut self, cx: &mut Context<Self>) {
        self.plans_panel_open = !self.plans_panel_open;
        if self.plans_panel_open {
            self.refresh_plans(cx);
        }
        cx.notify();
    }

    fn refresh_plans(&mut self, cx: &mut Context<Self>) {
        if self.plans_loading {
            return;
        }
        if self.draft_mode {
            self.plan_history = PlanHistory::default();
            self.plan_history_selected = None;
            self.plan_detail
                .update(cx, |state, cx| state.set_text("", cx));
            self.plans_error = Some("请先打开一个会话查看历史计划。".to_owned());
            cx.notify();
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.plans_error = Some("请先打开一个会话查看历史计划。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.plans_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let selected_session = session_id.clone();
        self.plans_loading = true;
        self.plans_error = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.conversation_plans(&session_for_call)?;
                    Ok::<_, String>(parse_plan_history(&value))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session.as_deref() != Some(selected_session.as_str())
                    {
                        return;
                    }
                    app.plans_loading = false;
                    match result {
                        Ok(history) => {
                            let selected = app
                                .plan_history_selected
                                .filter(|row_id| history.entry(*row_id).is_some())
                                .or_else(|| history.plans.first().map(|entry| entry.row_id));
                            app.plan_history = history;
                            app.plan_history_selected = selected;
                            let markdown = selected
                                .and_then(|row_id| {
                                    app.plan_history
                                        .entry(row_id)
                                        .map(|entry| entry.markdown.clone())
                                })
                                .unwrap_or_default();
                            app.plan_detail
                                .update(cx, |state, cx| state.set_text(&markdown, cx));
                            app.plans_error = None;
                        }
                        Err(error) => {
                            app.plans_error = Some(format!("读取历史计划失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn select_plan_history(&mut self, row_id: u64, cx: &mut Context<Self>) {
        let Some(markdown) = self
            .plan_history
            .entry(row_id)
            .map(|entry| entry.markdown.clone())
        else {
            return;
        };
        self.plan_history_selected = Some(row_id);
        self.plan_detail
            .update(cx, |state, cx| state.set_text(&markdown, cx));
        cx.notify();
    }

    fn reset_debug(&mut self) {
        self.debug_loading = false;
        self.debug_error = None;
        self.debug_snapshot = SessionDebug::default();
        self.debug_processes.clear();
    }

    fn toggle_debug_panel(&mut self, cx: &mut Context<Self>) {
        self.debug_panel_open = !self.debug_panel_open;
        if self.debug_panel_open {
            self.refresh_debug(cx);
        }
        cx.notify();
    }

    fn refresh_debug(&mut self, cx: &mut Context<Self>) {
        if self.debug_loading {
            return;
        }
        if self.draft_mode {
            self.reset_debug();
            self.debug_error = Some("请先打开一个会话查看诊断。".to_owned());
            cx.notify();
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.debug_error = Some("请先打开一个会话查看诊断。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.debug_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let selected_session = session_id.clone();
        self.debug_loading = true;
        self.debug_error = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.session_debug(&session_for_call)?;
                    let snapshot = parse_session_debug(&value);
                    let processes = client
                        .child_processes()
                        .map(|value| parse_child_processes(&value))
                        .unwrap_or_default();
                    Ok::<_, String>((snapshot, processes))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session.as_deref() != Some(selected_session.as_str())
                    {
                        return;
                    }
                    app.debug_loading = false;
                    match result {
                        Ok((snapshot, processes)) => {
                            app.debug_snapshot = snapshot;
                            app.debug_processes = processes;
                            app.debug_error = None;
                        }
                        Err(error) => {
                            app.debug_error = Some(format!("读取会话诊断失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn reset_storage_panel(&mut self) {
        self.storage_panel_open = false;
        self.storage_loading = false;
        self.storage_purging = false;
        self.storage_error = None;
        self.storage_measure = None;
        self.storage_selected_sessions.clear();
        self.storage_selected_directories.clear();
        self.storage_confirm = false;
        self.storage_result = None;
    }

    fn toggle_storage_panel(&mut self, cx: &mut Context<Self>) {
        self.storage_panel_open = !self.storage_panel_open;
        if self.storage_panel_open {
            self.storage_confirm = false;
            self.storage_result = None;
            self.storage_error = None;
            self.refresh_storage(cx);
        } else {
            self.storage_confirm = false;
        }
        cx.notify();
    }

    fn refresh_storage(&mut self, cx: &mut Context<Self>) {
        if self.storage_loading || self.storage_purging {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.storage_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let mut session_ids: Vec<String> = self
            .sessions
            .iter()
            .map(|session| session.id.clone())
            .collect();
        if let Some(selected) = &self.selected_session
            && !session_ids.contains(selected)
        {
            session_ids.push(selected.clone());
        }
        let running: BTreeSet<String> = self
            .sessions
            .iter()
            .filter(|session| session.is_running())
            .map(|session| session.id.clone())
            .collect();
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        self.storage_loading = true;
        self.storage_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.storage_measure(&session_ids, &workspace)?;
                    Ok::<_, String>(parse_storage_measure(&value))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.storage_loading = false;
                    match result {
                        Ok(measure) => {
                            let (sessions, directories) =
                                default_storage_selection(&measure, &running);
                            app.storage_selected_sessions = sessions;
                            app.storage_selected_directories = directories;
                            app.storage_measure = Some(measure);
                            app.storage_error = None;
                            app.storage_confirm = false;
                        }
                        Err(error) => {
                            app.storage_error = Some(format!("测量存储占用失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn storage_selection(&self) -> (Vec<String>, Vec<String>, u64) {
        let sessions: Vec<String> = self.storage_selected_sessions.iter().cloned().collect();
        let directories: Vec<String> = self.storage_selected_directories.iter().cloned().collect();
        let bytes = self
            .storage_measure
            .as_ref()
            .map(|measure| {
                let session_bytes: u64 = measure
                    .sessions
                    .iter()
                    .filter(|entry| self.storage_selected_sessions.contains(&entry.session_id))
                    .map(|entry| entry.bytes)
                    .sum();
                let memory_bytes: u64 = measure
                    .memory
                    .iter()
                    .filter(|entry| {
                        self.storage_selected_directories
                            .contains(&entry.workspace_path)
                    })
                    .map(|entry| entry.bytes)
                    .sum();
                session_bytes + memory_bytes
            })
            .unwrap_or(0);
        (sessions, directories, bytes)
    }

    fn execute_storage_purge(&mut self, cx: &mut Context<Self>) {
        if self.storage_purging || self.storage_loading {
            return;
        }
        let (sessions, directories, _) = self.storage_selection();
        if sessions.is_empty() && directories.is_empty() {
            self.storage_confirm = false;
            self.storage_error = Some("请先选择要清理的会话或目录。".to_owned());
            cx.notify();
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.storage_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.storage_purging = true;
        self.storage_confirm = false;
        self.storage_error = None;
        cx.spawn(async move |this, cx| {
            let session_ids_for_call = sessions.clone();
            let directories_for_call = directories.clone();
            let result =
                cx.background_executor()
                    .spawn(async move {
                        client.storage_purge(&session_ids_for_call, &directories_for_call)
                    })
                    .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.storage_purging = false;
                    match result {
                        Ok(value) => {
                            let parsed = parse_storage_purge(&value);
                            for deleted in &parsed.deleted {
                                app.sessions
                                    .retain(|session| session.id != deleted.session_id);
                                app.storage_selected_sessions.remove(&deleted.session_id);
                            }
                            if let Some(selected) = app.selected_session.clone()
                                && parsed
                                    .deleted
                                    .iter()
                                    .any(|entry| entry.session_id == selected)
                            {
                                if let Some(next) = app.sessions.first().map(|s| s.id.clone()) {
                                    app.activate_session(next, cx);
                                } else {
                                    app.start_new_session(cx);
                                }
                            }
                            app.storage_result = Some(parsed);
                            app.storage_error = None;
                            app.refresh_storage(cx);
                        }
                        Err(error) => {
                            app.storage_error = Some(format!("清理存储失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn reset_file_panel(&mut self) {
        self.file_panel_open = false;
        self.file_current_dir = self.workspace.clone();
        self.file_entries.clear();
        self.file_error = None;
        self.file_selected = None;
        self.file_editing = false;
        self.file_notice = None;
    }

    fn reset_git_panel(&mut self) {
        self.git_panel_open = false;
        self.git_loading = false;
        self.git_busy = false;
        self.git_error = None;
        self.git_notice = None;
        self.git_status = None;
        self.git_branches.clear();
        self.git_branch_menu_open = false;
        self.git_selected = None;
        self.git_diff_loading = false;
        self.git_diff_error = None;
        self.git_diff = None;
        self.git_generating_message = false;
        self.git_generate_operation_id = None;
        self.git_generate_cancelled = None;
    }

    fn toggle_git_panel(&mut self, cx: &mut Context<Self>) {
        self.git_panel_open = !self.git_panel_open;
        if self.git_panel_open {
            self.refresh_git(cx);
        } else {
            self.git_branch_menu_open = false;
        }
        cx.notify();
    }

    fn refresh_git(&mut self, cx: &mut Context<Self>) {
        if self.git_loading {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_loading = true;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let status = git::load_status(&workspace)?;
                    let branches = git::load_branches(&workspace).unwrap_or_default();
                    Ok::<_, String>((status, branches))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_loading = false;
                    match result {
                        Ok((status, branches)) => {
                            let selected_still_exists =
                                app.git_selected.as_ref().is_some_and(|(path, _)| {
                                    status.changes.iter().any(|change| &change.path == path)
                                });
                            if !selected_still_exists {
                                app.git_selected = None;
                                app.git_diff = None;
                                app.git_diff_error = None;
                            }
                            app.git_status = Some(status);
                            app.git_branches = branches;
                            app.git_error = None;
                        }
                        Err(error) => {
                            app.git_status = None;
                            app.git_branches.clear();
                            app.git_error = Some(format!("读取 Git 状态失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn git_stage(&mut self, change: git::GitChange, cx: &mut Context<Self>) {
        if self.git_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::stage(&workspace, &change) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(()) => app.refresh_git(cx),
                        Err(error) => {
                            app.git_error = Some(format!("暂存失败：{error}"));
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn git_unstage(&mut self, change: git::GitChange, cx: &mut Context<Self>) {
        if self.git_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::unstage(&workspace, &change) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(()) => app.refresh_git(cx),
                        Err(error) => {
                            app.git_error = Some(format!("取消暂存失败：{error}"));
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn git_checkout(&mut self, branch: String, cx: &mut Context<Self>) {
        if self.git_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let branch_for_call = branch.clone();
            let result = cx
                .background_executor()
                .spawn(async move { git::checkout_branch(&workspace, &branch_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(summary) => {
                            app.git_branch_menu_open = false;
                            app.git_notice = Some(summary);
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(format!("切换分支失败：{error}"));
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn git_select_diff(&mut self, change: git::GitChange, staged: bool, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        let selected = (change.path.clone(), staged);
        self.git_selected = Some(selected.clone());
        self.git_diff = None;
        self.git_diff_error = None;
        self.git_diff_loading = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::load_diff(&workspace, &change, staged) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check
                        || app.git_selected.as_ref() != Some(&selected)
                    {
                        return;
                    }
                    app.git_diff_loading = false;
                    match result {
                        Ok(diff) => {
                            app.git_diff = Some(diff);
                            app.git_diff_error = None;
                        }
                        Err(error) => {
                            app.git_diff = None;
                            app.git_diff_error = Some(format!("读取差异失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn git_stage_all(&mut self, cx: &mut Context<Self>) {
        if self.git_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::stage_all(&workspace) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(()) => {
                            app.git_notice = Some("已暂存全部更改。".to_owned());
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(format!("暂存全部更改失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn git_unstage_all(&mut self, cx: &mut Context<Self>) {
        if self.git_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::unstage_all(&workspace) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(()) => {
                            app.git_notice = Some("已取消暂存全部更改。".to_owned());
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(format!("取消暂存全部更改失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn git_create_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.git_busy {
            return;
        }
        let name = self.git_new_branch_input.read(cx).value().trim().to_owned();
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::create_branch(&workspace, &name) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(_) => {
                            app.git_new_branch_input
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            app.git_branch_menu_open = false;
                            app.git_notice = Some("已创建并切换到新分支。".to_owned());
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(format!("创建分支失败：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn utility_model_selection(&self) -> Option<(String, String, Option<String>)> {
        if self.selected_session.is_some()
            && !self.draft_mode
            && !self.conversation_state.provider().is_empty()
            && !self.conversation_state.model().is_empty()
        {
            let thought = self.conversation_state.thought().to_owned();
            Some((
                self.conversation_state.provider().to_owned(),
                self.conversation_state.model().to_owned(),
                (!thought.is_empty()).then_some(thought),
            ))
        } else {
            self.models.first().map(|option| {
                (
                    option.provider.clone(),
                    option.model.clone(),
                    Some(default_thought_for(&option.thought_levels, "medium")),
                )
            })
        }
    }

    fn start_prompt_enhance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt_enhancing || self.sending || self.stopping {
            return;
        }
        let draft = self.composer.read(cx).value().trim().to_owned();
        if draft.is_empty() {
            self.status_notice = Some("请先输入要增强的提示词。".to_owned());
            cx.notify();
            return;
        }
        let Some((provider, model, thought)) = self.utility_model_selection() else {
            self.status_notice = Some("没有可用模型，请先配置 Provider。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        let context_session = if self.draft_mode {
            None
        } else {
            self.selected_session.clone()
        };
        let operation_id = format!("gpui-prompt-enhance-{}", now_millis());
        self.prompt_enhancing = true;
        self.prompt_enhance_operation_id = Some(operation_id.clone());
        self.prompt_enhance_cancelled = None;
        self.status_notice = Some("正在增强提示词…".to_owned());
        let operation_for_update = operation_id.clone();
        let draft_for_compare = draft.clone();
        let prompt = format!(
            "Rewrite the user's draft prompt so it is clearer, more specific and actionable, \
             while preserving its original intent and language. Do not add new requirements, \
             do not answer the task, and return only the rewritten prompt text without quotes \
             or explanations.\n\nUser draft:\n{draft}"
        );
        cx.spawn_in(window, async move |this, cx| {
            let operation_id = operation_for_update;
            let operation_for_compare = operation_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.generate_text(
                        &workspace,
                        (&provider, &model, thought.as_deref()),
                        &prompt,
                        "prompt_enhance",
                        &operation_id,
                    )
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    let current_session = if app.draft_mode {
                        None
                    } else {
                        app.selected_session.clone()
                    };
                    if current_session != context_session {
                        if app.prompt_enhance_operation_id.as_deref()
                            == Some(operation_for_compare.as_str())
                        {
                            app.prompt_enhancing = false;
                            app.prompt_enhance_operation_id = None;
                            app.prompt_enhance_cancelled = None;
                        }
                        cx.notify();
                        return;
                    }
                    if app.prompt_enhance_operation_id.as_deref()
                        != Some(operation_for_compare.as_str())
                    {
                        return;
                    }
                    app.prompt_enhancing = false;
                    app.prompt_enhance_operation_id = None;
                    let cancelled = app.prompt_enhance_cancelled.as_deref()
                        == Some(operation_for_compare.as_str());
                    if cancelled {
                        app.prompt_enhance_cancelled = None;
                    }
                    if cancelled {
                        app.status_notice = Some("已取消增强提示词。".to_owned());
                    } else {
                        match result {
                            Ok(raw) => {
                                let enhanced = raw.trim().to_owned();
                                if enhanced.is_empty() {
                                    app.status_notice =
                                        Some("模型没有返回可用的提示词。".to_owned());
                                } else {
                                    let current = app.composer.read(cx).value().trim().to_owned();
                                    if current == draft_for_compare {
                                        app.composer.update(cx, |state, cx| {
                                            let cursor = enhanced.len();
                                            state.set_value(enhanced, window, cx);
                                            state.set_selected_range(cursor..cursor, cx);
                                        });
                                        app.status_notice =
                                            Some("已增强提示词，可继续编辑后发送。".to_owned());
                                    } else {
                                        app.status_notice =
                                            Some("草稿已修改，未覆盖当前输入。".to_owned());
                                    }
                                }
                            }
                            Err(error) => {
                                app.status_notice = Some(format!("增强提示词失败：{error}"));
                            }
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn cancel_prompt_enhance(&mut self, cx: &mut Context<Self>) {
        let Some(operation_id) = self.prompt_enhance_operation_id.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            return;
        };
        self.prompt_enhance_cancelled = Some(operation_id.clone());
        self.status_notice = Some("正在取消增强提示词…".to_owned());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.cancel_generate_text(&operation_id) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    match result {
                        Ok(value) if value["cancelled"].as_bool() == Some(true) => {}
                        Ok(_) => {
                            if app.prompt_enhancing {
                                app.prompt_enhance_cancelled = None;
                            }
                        }
                        Err(_) => {
                            if app.prompt_enhancing {
                                app.prompt_enhance_cancelled = None;
                                app.status_notice = Some("取消增强提示词失败。".to_owned());
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn generate_git_commit_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.git_busy || self.git_generating_message {
            return;
        }
        let Some(status) = self.git_status.clone() else {
            self.git_error = Some("尚未读取 Git 状态。".to_owned());
            cx.notify();
            return;
        };
        let staged_files: Vec<String> = status
            .changes
            .iter()
            .filter(|change| change.staged)
            .take(20)
            .map(|change| format!("{} {}", change.status_text(), change.display_path()))
            .collect();
        if staged_files.is_empty() {
            self.git_error = Some("请先暂存要提交的更改。".to_owned());
            cx.notify();
            return;
        }
        let Some((provider, model, thought)) = self.utility_model_selection() else {
            self.git_error = Some("没有可用模型，请先配置 Provider。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.git_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        let branch = status.branch_label();
        let operation_id = format!("gpui-git-commit-{}", now_millis());
        self.git_generating_message = true;
        self.git_generate_operation_id = Some(operation_id.clone());
        self.git_generate_cancelled = None;
        self.git_error = None;
        self.git_notice = None;
        let operation_for_update = operation_id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let operation_id = operation_for_update;
            let operation_for_compare = operation_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let diff = git::staged_diff_for_prompt(&workspace)?;
                    let prompt = format!(
                        "You are generating a git commit message for staged changes.\n\
                         Return ONLY a single Conventional Commit subject line in English \
                         (feat/fix/docs/refactor/perf/test/chore/build/ci/style/revert), \
                         at most 72 characters. No quotes, no markdown, no explanation.\n\n\
                         Branch: {branch}\nStaged files:\n- {}\n\nStaged diff:\n{diff}",
                        staged_files.join("\n- ")
                    );
                    client.generate_text(
                        &workspace,
                        (&provider, &model, thought.as_deref()),
                        &prompt,
                        "git_commit_message",
                        &operation_id,
                    )
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_generating_message = false;
                    if app.git_generate_operation_id.as_deref()
                        == Some(operation_for_compare.as_str())
                    {
                        app.git_generate_operation_id = None;
                    }
                    let cancelled = app.git_generate_cancelled.as_deref()
                        == Some(operation_for_compare.as_str());
                    if cancelled {
                        app.git_generate_cancelled = None;
                    }
                    if cancelled {
                        app.git_notice = Some("已取消生成提交信息。".to_owned());
                    } else {
                        match result {
                            Ok(raw) => {
                                let message = git::clean_generated_commit_message(&raw);
                                if message.is_empty() {
                                    app.git_error = Some("模型没有返回可用的提交信息。".to_owned());
                                } else {
                                    app.git_commit_message.update(cx, |state, cx| {
                                        state.set_value(message, window, cx)
                                    });
                                    app.git_error = None;
                                }
                            }
                            Err(error) => {
                                app.git_error = Some(format!("生成提交信息失败：{error}"));
                            }
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn cancel_git_commit_message(&mut self, cx: &mut Context<Self>) {
        let Some(operation_id) = self.git_generate_operation_id.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            return;
        };
        self.git_generate_cancelled = Some(operation_id.clone());
        self.git_notice = Some("正在取消生成提交信息…".to_owned());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.cancel_generate_text(&operation_id) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    match result {
                        Ok(value) if value["cancelled"].as_bool() == Some(true) => {
                            app.git_notice = Some("已取消生成提交信息。".to_owned());
                        }
                        Ok(_) => {
                            if app.git_generating_message {
                                app.git_generate_cancelled = None;
                            }
                            app.git_notice = Some("生成已结束，无需取消。".to_owned());
                        }
                        Err(error) => {
                            if app.git_generating_message {
                                app.git_generate_cancelled = None;
                            }
                            app.git_error = Some(format!("取消生成提交信息失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn submit_git_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.git_busy {
            return;
        }
        let message = self.git_commit_message.read(cx).value().trim().to_owned();
        if message.is_empty() {
            self.git_error = Some("提交信息不能为空。".to_owned());
            cx.notify();
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::commit(&workspace, &message) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(summary) => {
                            app.git_notice = Some(summary);
                            app.git_commit_message
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(format!("提交失败：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn toggle_file_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_panel_open = !self.file_panel_open;
        if self.file_panel_open {
            self.file_current_dir = self.workspace.clone();
            self.file_selected = None;
            self.file_editing = false;
            self.file_error = None;
            self.file_notice = None;
            self.file_search
                .update(cx, |state, cx| state.set_value("", window, cx));
            self.refresh_file_directory(cx);
        } else {
            self.file_editing = false;
        }
        let _ = window;
        cx.notify();
    }

    fn refresh_file_directory(&mut self, cx: &mut Context<Self>) {
        let dir = self.file_current_dir.clone();
        let root = self.workspace.clone();
        match files::list_directory(&dir, &root) {
            Ok(entries) => {
                self.file_entries = entries;
                self.file_error = None;
            }
            Err(error) => {
                self.file_entries.clear();
                self.file_error = Some(error);
            }
        }
        cx.notify();
    }

    fn enter_file_directory(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !files::is_within_root(&path, &self.workspace) {
            self.file_error = Some("路径不在当前工作区内。".to_owned());
            cx.notify();
            return;
        }
        self.file_current_dir = path;
        self.file_selected = None;
        self.file_editing = false;
        self.file_notice = None;
        self.refresh_file_directory(cx);
    }

    fn go_up_file_directory(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = files::parent_directory(&self.file_current_dir, &self.workspace) {
            self.file_current_dir = parent;
            self.file_selected = None;
            self.file_editing = false;
            self.file_notice = None;
            self.refresh_file_directory(cx);
        }
    }

    fn create_new_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_new_path(&self.file_current_dir, Some("untitled.md"));
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = receiver.await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| match result {
                    Ok(Ok(Some(path))) => match files::create_text_file(&path, &workspace) {
                        Ok(()) => {
                            if let Some(parent) = path.parent() {
                                app.file_current_dir = parent.to_path_buf();
                            }
                            app.file_error = None;
                            app.file_notice = Some(format!(
                                "已创建 {}",
                                files::relative_label(&path, &workspace)
                            ));
                            app.refresh_file_directory(cx);
                            app.select_file(path, window, cx);
                        }
                        Err(error) => {
                            app.file_error = Some(error);
                            cx.notify();
                        }
                    },
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        app.file_error = Some(format!("打开保存对话框失败：{error}"));
                        cx.notify();
                    }
                    Err(_) => {}
                })
                .ok();
        })
        .detach();
    }

    fn select_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match files::read_file_preview(&path, &self.workspace) {
            Ok(preview) => {
                self.file_editing = false;
                self.file_notice = None;
                self.file_error = None;
                self.file_selected = Some((path, preview));
            }
            Err(error) => {
                self.file_selected = None;
                self.file_editing = false;
                self.file_error = Some(error);
            }
        }
        let _ = window;
        cx.notify();
    }

    fn begin_edit_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, preview)) = self.file_selected.clone() else {
            return;
        };
        if !preview.editable {
            return;
        }
        let Some(text) = preview.text_content().map(str::to_owned) else {
            return;
        };
        self.file_editor
            .update(cx, |state, cx| state.set_value(text, window, cx));
        self.file_editing = true;
        self.file_error = None;
        self.file_notice = None;
        cx.notify();
    }

    fn cancel_edit_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_editing = false;
        self.file_notice = None;
        if let Some((_, preview)) = self.file_selected.clone()
            && let Some(text) = preview.text_content().map(str::to_owned)
        {
            self.file_editor
                .update(cx, |state, cx| state.set_value(text, window, cx));
        }
        cx.notify();
    }

    fn save_file(&mut self, cx: &mut Context<Self>) {
        let Some((path, _)) = self.file_selected.clone() else {
            return;
        };
        if !self.file_editing {
            return;
        }
        let content = self.file_editor.read(cx).value().to_string();
        match files::save_text_file(&path, &self.workspace, &content) {
            Ok(()) => {
                self.file_editing = false;
                match files::read_file_preview(&path, &self.workspace) {
                    Ok(preview) => {
                        self.file_error = None;
                        self.file_selected = Some((path.clone(), preview));
                    }
                    Err(error) => {
                        self.file_error = Some(error);
                    }
                }
                self.file_notice = Some(format!(
                    "已保存 {}",
                    files::relative_label(&path, &self.workspace)
                ));
                let dir = self.file_current_dir.clone();
                let root = self.workspace.clone();
                if let Ok(entries) = files::list_directory(&dir, &root) {
                    self.file_entries = entries;
                }
            }
            Err(error) => {
                self.file_error = Some(error);
            }
        }
        cx.notify();
    }

    fn toggle_account_panel(&mut self, cx: &mut Context<Self>) {
        self.account_panel_open = !self.account_panel_open;
        if self.account_panel_open {
            self.account_credentials_present = account::local_credentials_present();
        }
        cx.notify();
    }

    fn cancel_login_process(&mut self) {
        if let Some(process) = self.login_process.take() {
            process.cancel();
        }
        self.login_id = self.login_id.wrapping_add(1);
        self.login_pending = false;
        self.login_code = None;
    }

    fn start_nibi_login(&mut self, cx: &mut Context<Self>) {
        if self.login_pending {
            return;
        }
        match crate::kernel::start_login_process() {
            Ok(process) => {
                let events = process.events();
                self.login_id = self.login_id.wrapping_add(1);
                let login_id = self.login_id;
                self.login_process = Some(process);
                self.login_pending = true;
                self.login_code = None;
                self.login_error = None;
                self.login_notice = None;
                cx.spawn(async move |this, cx| {
                    while let Ok(event) = events.recv().await {
                        let Some(entity) = this.upgrade() else {
                            break;
                        };
                        let keep_going = entity.update(cx, |app, cx| {
                            if app.login_id != login_id {
                                return false;
                            }
                            match event {
                                LoginEvent::Prompt { url, code } => {
                                    app.login_code = Some((url, code));
                                    app.login_pending = true;
                                    cx.notify();
                                    true
                                }
                                LoginEvent::Finished(result) => {
                                    app.login_pending = false;
                                    app.login_process = None;
                                    app.login_code = None;
                                    match result {
                                        Ok(stdout) => match account::parse_login_result(&stdout) {
                                            Ok(outcome) => {
                                                app.account_outcome = Some(outcome);
                                                app.account_credentials_present = true;
                                                app.login_notice =
                                                    Some("已登录 NIBI 账号。".to_owned());
                                                app.login_error = None;
                                            }
                                            Err(error) => {
                                                app.login_error = Some(error);
                                            }
                                        },
                                        Err(error) => {
                                            app.login_error = Some(format!("登录失败：{error}"));
                                        }
                                    }
                                    cx.notify();
                                    false
                                }
                            }
                        });
                        if !keep_going {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(error) => {
                self.login_error = Some(error);
            }
        }
        cx.notify();
    }

    fn cancel_nibi_login(&mut self, cx: &mut Context<Self>) {
        if !self.login_pending {
            return;
        }
        self.cancel_login_process();
        self.login_error = None;
        self.login_notice = Some("已取消登录。".to_owned());
        cx.notify();
    }

    fn logout_nibi(&mut self, cx: &mut Context<Self>) {
        if self.logging_out || self.login_pending {
            return;
        }
        self.logging_out = true;
        self.login_error = None;
        self.login_notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::kernel::logout_nibi_cli() })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    app.logging_out = false;
                    match result {
                        Ok(stdout) => match account::parse_logout_result(&stdout) {
                            Ok(_) => {
                                app.account_outcome = None;
                                app.account_credentials_present = false;
                                app.login_notice = Some("已退出 NIBI 账号。".to_owned());
                                app.login_error = None;
                            }
                            Err(error) => {
                                app.login_error = Some(error);
                            }
                        },
                        Err(error) => {
                            app.login_error = Some(format!("退出登录失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn toggle_subagent_panel(&mut self, cx: &mut Context<Self>) {
        self.subagent_panel_open = !self.subagent_panel_open;
        if self.subagent_panel_open {
            self.refresh_subagents(cx);
        }
        cx.notify();
    }

    fn refresh_subagents(&mut self, cx: &mut Context<Self>) {
        if self.subagent_loading {
            return;
        }
        if self.draft_mode {
            self.subagent_loading = false;
            self.subagent_loading_more = false;
            self.subagent_directory = SubagentDirectory::default();
            self.subagent_error = Some("请先打开一个会话查看子代理。".to_owned());
            cx.notify();
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.subagent_loading = false;
            self.subagent_loading_more = false;
            self.subagent_directory = SubagentDirectory::default();
            self.subagent_error = Some("请先打开一个会话查看子代理。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.subagent_loading = false;
            self.subagent_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let selected_session = session_id.clone();
        self.subagent_loading = true;
        self.subagent_loading_more = false;
        self.subagent_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.list_subagents(&session_id, 20, None)?;
                    Ok::<_, String>(parse_subagent_directory(&value))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session != Some(selected_session)
                    {
                        return;
                    }
                    app.subagent_loading = false;
                    match result {
                        Ok(directory) => {
                            app.subagent_directory = directory;
                            app.subagent_error = None;
                        }
                        Err(error) => {
                            app.subagent_directory = SubagentDirectory::default();
                            app.subagent_error = Some(format!("读取子代理失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn load_more_subagents(&mut self, cx: &mut Context<Self>) {
        if self.subagent_loading || self.subagent_loading_more {
            return;
        }
        let Some(cursor) = self.subagent_directory.next_cursor.clone() else {
            return;
        };
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.subagent_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let selected_session = session_id.clone();
        self.subagent_loading_more = true;
        self.subagent_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.list_subagents(&session_id, 20, Some(cursor.as_str()))?;
                    Ok::<_, String>(parse_subagent_directory(&value))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session != Some(selected_session)
                    {
                        return;
                    }
                    app.subagent_loading_more = false;
                    match result {
                        Ok(page) => {
                            app.subagent_directory.append_page(page);
                            app.subagent_error = None;
                        }
                        Err(error) => {
                            app.subagent_error = Some(format!("加载更多子代理失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn open_subagent_session(&mut self, child_session_id: String, cx: &mut Context<Self>) {
        if child_session_id.trim().is_empty() {
            return;
        }
        let parent = if self.draft_mode {
            None
        } else {
            self.selected_session.clone()
        };
        self.activate_session(child_session_id, cx);
        self.subagent_return_session = parent;
        cx.notify();
    }

    fn return_from_subagent(&mut self, cx: &mut Context<Self>) {
        let Some(parent) = self.subagent_return_session.take() else {
            return;
        };
        self.activate_session(parent, cx);
    }

    fn toggle_workflow_panel(&mut self, cx: &mut Context<Self>) {
        self.workflow_panel_open = !self.workflow_panel_open;
        if self.workflow_panel_open {
            self.refresh_workflows(cx);
        }
        cx.notify();
    }

    fn cycle_workflow_scope(&mut self, cx: &mut Context<Self>) {
        self.workflow_scope = self.workflow_scope.next();
        self.workflow_list = WorkflowList::default();
        self.workflow_runs = WorkflowRuns::default();
        self.reset_workflow_events();
        self.reset_workflow_detail();
        self.refresh_workflows(cx);
    }

    fn reset_workflow_detail(&mut self) {
        self.workflow_detail_name = None;
        self.workflow_detail_scope = None;
        self.workflow_detail = None;
        self.workflow_detail_loading = false;
        self.workflow_detail_error = None;
        self.workflow_detail_notice = None;
        self.workflow_detail_busy = false;
        self.workflow_delete_confirm = false;
        self.workflow_meta_editing = false;
        self.workflow_run_busy = false;
        self.workflow_run_notice = None;
        self.reset_workflow_save();
        self.reset_workflow_amend();
        self.reset_workflow_launch();
    }

    fn reset_workflow_amend(&mut self) {
        self.workflow_amend_run_id = None;
        self.workflow_amend_initial_model.clear();
        self.workflow_amend_initial_bound.clear();
        self.workflow_amend_busy = false;
        self.workflow_amend_error = None;
    }

    fn open_workflow_amend(
        &mut self,
        run: &WorkflowRunEntry,
        live: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workflow_amend_run_id.as_deref() == Some(run.run_id.as_str()) {
            self.reset_workflow_amend();
            cx.notify();
            return;
        }
        self.reset_workflow_amend();
        let initial_model = live["subagentModel"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let initial_bound = live["concurrency"]["limit"]
            .as_u64()
            .map(|limit| limit.to_string())
            .unwrap_or_default();
        self.workflow_amend_run_id = Some(run.run_id.clone());
        self.workflow_amend_initial_model = initial_model.clone();
        self.workflow_amend_initial_bound = initial_bound.clone();
        self.workflow_amend_model.update(cx, |state, cx| {
            state.set_value(initial_model, window, cx);
        });
        self.workflow_amend_concurrency.update(cx, |state, cx| {
            state.set_value(initial_bound, window, cx);
        });
        cx.notify();
    }

    fn submit_workflow_amend(&mut self, cx: &mut Context<Self>) {
        if self.workflow_amend_busy {
            return;
        }
        let Some(run_id) = self.workflow_amend_run_id.clone() else {
            return;
        };
        let model_text = self.workflow_amend_model.read(cx).value().trim().to_owned();
        let bound_text = self
            .workflow_amend_concurrency
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let mut subagent_model: Option<Value> = None;
        if model_text != self.workflow_amend_initial_model {
            subagent_model = Some(if model_text.is_empty() {
                Value::Null
            } else {
                json!(model_text)
            });
        }
        let mut max_concurrency: Option<Value> = None;
        if bound_text != self.workflow_amend_initial_bound {
            if bound_text.is_empty() {
                max_concurrency = Some(Value::Null);
            } else {
                match bound_text.parse::<u64>() {
                    Ok(limit) if limit >= 1 => max_concurrency = Some(json!(limit)),
                    _ => {
                        self.workflow_amend_error =
                            Some("并发上限必须是大于等于 1 的整数。".to_owned());
                        cx.notify();
                        return;
                    }
                }
            }
        }
        if subagent_model.is_none() && max_concurrency.is_none() {
            self.workflow_amend_error = Some("没有修改设置。".to_owned());
            cx.notify();
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.workflow_amend_error = Some("请先选择一个会话。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.workflow_amend_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.workflow_amend_busy = true;
        self.workflow_amend_error = None;
        cx.spawn(async move |this, cx| {
            let run_for_call = run_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.amend_workflow_run_settings(
                        &session_id,
                        &run_for_call,
                        subagent_model.as_ref(),
                        max_concurrency.as_ref(),
                    )
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.workflow_amend_busy = false;
                    match result {
                        Ok(value) => {
                            let new_run = value["runId"]
                                .as_str()
                                .unwrap_or(run_id.as_str())
                                .to_owned();
                            let mut notice = format!("已配置工作流运行：{new_run}");
                            if let Some(superseded) = value["supersededRunId"].as_str() {
                                notice.push_str(&format!("（替代 {superseded}）"));
                            }
                            app.workflow_run_notice = Some(notice);
                            app.reset_workflow_amend();
                            app.refresh_workflows(cx);
                        }
                        Err(error) => {
                            app.workflow_amend_error = Some(format!("配置工作流运行失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn reset_workflow_save(&mut self) {
        self.workflow_save_run_id = None;
        self.workflow_save_scope = "project".to_owned();
        self.workflow_save_overwrite = false;
        self.workflow_save_busy = false;
        self.workflow_save_error = None;
    }

    fn open_workflow_save(
        &mut self,
        run: &WorkflowRunEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workflow_save_run_id.as_deref() == Some(run.run_id.as_str()) {
            self.reset_workflow_save();
            cx.notify();
            return;
        }
        self.reset_workflow_save();
        self.workflow_save_run_id = Some(run.run_id.clone());
        self.workflow_save_scope = "project".to_owned();
        self.workflow_save_name.update(cx, |state, cx| {
            state.set_value(run.title().to_owned(), window, cx);
        });
        self.workflow_save_description
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    fn submit_workflow_save(&mut self, cx: &mut Context<Self>) {
        if self.workflow_save_busy {
            return;
        }
        let Some(run_id) = self.workflow_save_run_id.clone() else {
            return;
        };
        let name = self.workflow_save_name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.workflow_save_error = Some("请填写工作流名称。".to_owned());
            cx.notify();
            return;
        }
        let description = self
            .workflow_save_description
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let description = if description.is_empty() {
            name.clone()
        } else {
            description
        };
        let scope = self.workflow_save_scope.clone();
        let overwrite = self.workflow_save_overwrite;
        let Some(client) = self.kernel.clone() else {
            self.workflow_save_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        let name_for_notice = name.clone();
        self.workflow_save_busy = true;
        self.workflow_save_error = None;
        cx.spawn(async move |this, cx| {
            let run_for_call = run_id.clone();
            let name_for_call = name.clone();
            let scope_for_call = scope.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.save_workflow_from_run(
                        &workspace,
                        &run_for_call,
                        &name_for_call,
                        &description,
                        &scope_for_call,
                        overwrite,
                    )
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.workflow_save_busy = false;
                    match result {
                        Ok(value) if value["ok"].as_bool() == Some(true) => {
                            let saved_name =
                                value["name"].as_str().unwrap_or(name_for_notice.as_str());
                            let saved_scope = value["scope"].as_str().unwrap_or(scope.as_str());
                            let mut notice = format!(
                                "已保存工作流 {}（{}）",
                                saved_name,
                                if saved_scope == "global" {
                                    "全局"
                                } else {
                                    "项目"
                                }
                            );
                            if value["overwritten"].as_bool() == Some(true) {
                                notice.push_str(" · 已覆盖");
                            }
                            if let Some(shadowing) = value["shadowing"].as_str() {
                                notice.push_str(match shadowing {
                                    "hides_global" => " · 遮蔽全局同名",
                                    "hidden_by_project" => " · 被项目同名遮蔽",
                                    other => other,
                                });
                            }
                            app.workflow_run_notice = Some(notice);
                            app.reset_workflow_save();
                            app.refresh_workflows(cx);
                        }
                        Ok(value) => {
                            let reason = value["reason"].as_str().unwrap_or("unknown");
                            let detail = value["detail"].as_str().unwrap_or_default();
                            if reason == "target_exists" {
                                app.workflow_save_overwrite = true;
                                app.workflow_save_error =
                                    Some("目标位置已有同名工作流；再次保存将覆盖。".to_owned());
                            } else {
                                let label = match reason {
                                    "invalid_name" => "名称不合法",
                                    "run_not_found" => "找不到该运行",
                                    "script_missing" => "该运行没有可保存的脚本",
                                    "compile_failed" => "脚本类型检查失败",
                                    "write_error" => "写入失败",
                                    other => other,
                                };
                                app.workflow_save_error = Some(if detail.is_empty() {
                                    format!("保存工作流失败：{label}")
                                } else {
                                    format!("保存工作流失败：{label}（{detail}）")
                                });
                            }
                        }
                        Err(error) => {
                            app.workflow_save_error = Some(format!("保存工作流失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn reset_workflow_launch(&mut self) {
        self.workflow_launch_open = false;
        self.workflow_launch_fields.clear();
        self.workflow_launch_target = self.workspace.clone();
        self.workflow_launch_error = None;
        self.workflow_launch_field_errors.clear();
        self.workflow_launching = false;
    }

    fn open_workflow_detail(&mut self, name: String, cx: &mut Context<Self>) {
        let scope = self.workflow_scope.param().to_owned();
        if self.workflow_detail_name.as_deref() == Some(name.as_str())
            && self.workflow_detail_scope.as_deref() == Some(scope.as_str())
            && self.workflow_detail_error.is_none()
            && !self.workflow_detail_loading
        {
            self.reset_workflow_detail();
            cx.notify();
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.workflow_detail_name = Some(name);
            self.workflow_detail_scope = Some(scope);
            self.workflow_detail = None;
            self.workflow_detail_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.workflow_detail_name = Some(name.clone());
        self.workflow_detail_scope = Some(scope.clone());
        self.workflow_detail = None;
        self.workflow_detail_loading = true;
        self.workflow_detail_error = None;
        self.workflow_detail_notice = None;
        self.workflow_detail_busy = false;
        self.workflow_delete_confirm = false;
        self.reset_workflow_launch();
        let workspace = self.workspace.clone();
        cx.spawn(async move |this, cx| {
            let workspace_for_call = workspace.clone();
            let name_for_call = name.clone();
            let scope_for_call = scope.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.get_workflow(
                        &workspace_for_call,
                        &name_for_call,
                        &scope_for_call,
                    )?;
                    parse_saved_workflow_detail(&value)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.workflow_detail_name.as_deref() != Some(name.as_str())
                        || app.workflow_detail_scope.as_deref() != Some(scope.as_str())
                    {
                        return;
                    }
                    app.workflow_detail_loading = false;
                    match result {
                        Ok(detail) => {
                            app.workflow_detail = Some(detail);
                            app.workflow_detail_error = None;
                        }
                        Err(error) => {
                            app.workflow_detail = None;
                            app.workflow_detail_error =
                                Some(format!("读取工作流详情失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn begin_edit_workflow_meta(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.workflow_detail.clone() else {
            return;
        };
        self.workflow_meta_description.update(cx, |state, cx| {
            state.set_value(detail.meta.description.clone(), window, cx)
        });
        self.workflow_meta_when.update(cx, |state, cx| {
            state.set_value(
                detail.meta.when_to_use.clone().unwrap_or_default(),
                window,
                cx,
            )
        });
        let args_text =
            serde_json::to_string_pretty(&saved_workflow_args_to_json(&detail.meta.args))
                .unwrap_or_else(|_| "{}".to_owned());
        self.workflow_meta_args.update(cx, |state, cx| {
            state.set_value(args_text, window, cx);
        });
        self.workflow_meta_editing = true;
        self.workflow_detail_error = None;
        self.workflow_detail_notice = None;
        cx.notify();
    }

    fn save_workflow_meta(&mut self, cx: &mut Context<Self>) {
        if self.workflow_detail_busy {
            return;
        }
        let Some(detail) = self.workflow_detail.clone() else {
            return;
        };
        let description = self
            .workflow_meta_description
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if description.is_empty() {
            self.workflow_detail_error = Some("工作流说明不能为空。".to_owned());
            cx.notify();
            return;
        }
        let when_raw = self.workflow_meta_when.read(cx).value().trim().to_owned();
        let args_raw = self.workflow_meta_args.read(cx).value().trim().to_owned();
        let args_value = if args_raw.is_empty() {
            json!({})
        } else {
            match serde_json::from_str::<Value>(&args_raw) {
                Ok(value) => value,
                Err(error) => {
                    self.workflow_detail_error = Some(format!("实参声明 JSON 解析失败：{error}"));
                    cx.notify();
                    return;
                }
            }
        };
        let args = match parse_saved_workflow_args_json(&args_value) {
            Ok(args) => args,
            Err(error) => {
                self.workflow_detail_error = Some(error);
                cx.notify();
                return;
            }
        };
        let mut meta = detail.meta.clone();
        meta.description = description;
        meta.when_to_use = if when_raw.is_empty() {
            None
        } else {
            Some(when_raw)
        };
        meta.args = args;
        let meta_json = meta.to_json();
        let meta_for_ui = meta.clone();
        let Some(client) = self.kernel.clone() else {
            self.workflow_detail_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let workspace = self.workspace.clone();
        let name = detail.name.clone();
        let scope = if detail.scope.is_empty() {
            self.workflow_scope.param().to_owned()
        } else {
            detail.scope.clone()
        };
        let target_name = self.workflow_detail_name.clone().unwrap_or_default();
        let target_scope = self.workflow_detail_scope.clone().unwrap_or_default();
        self.workflow_detail_busy = true;
        self.workflow_detail_error = None;
        self.workflow_detail_notice = None;
        cx.spawn(async move |this, cx| {
            let workspace_for_call = workspace.clone();
            let name_for_call = name.clone();
            let scope_for_call = scope.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.update_workflow_meta(
                        &workspace_for_call,
                        &name_for_call,
                        &meta_json,
                        &scope_for_call,
                    )?;
                    check_workflow_ok(&value)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.workflow_detail_name.as_deref() != Some(target_name.as_str())
                        || app.workflow_detail_scope.as_deref() != Some(target_scope.as_str())
                    {
                        return;
                    }
                    app.workflow_detail_busy = false;
                    match result {
                        Ok(()) => {
                            app.workflow_meta_editing = false;
                            if let Some(current) = app.workflow_detail.as_mut() {
                                current.meta = meta_for_ui.clone();
                            }
                            if let Some(entry) = app
                                .workflow_list
                                .workflows
                                .iter_mut()
                                .find(|entry| entry.name == name)
                            {
                                entry.description = meta_for_ui.description.clone();
                                entry.when_to_use = meta_for_ui.when_to_use.clone();
                            }
                            app.workflow_detail_notice = Some("已保存工作流信息".to_owned());
                        }
                        Err(error) => {
                            app.workflow_detail_error =
                                Some(format!("保存工作流信息失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn delete_saved_workflow(&mut self, cx: &mut Context<Self>) {
        if self.workflow_detail_busy {
            return;
        }
        let Some(name) = self.workflow_detail_name.clone() else {
            return;
        };
        let scope = self
            .workflow_detail_scope
            .clone()
            .unwrap_or_else(|| self.workflow_scope.param().to_owned());
        let Some(client) = self.kernel.clone() else {
            self.workflow_detail_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let workspace = self.workspace.clone();
        self.workflow_detail_busy = true;
        self.workflow_delete_confirm = false;
        self.workflow_detail_error = None;
        self.workflow_detail_notice = None;
        cx.spawn(async move |this, cx| {
            let workspace_for_call = workspace.clone();
            let name_for_call = name.clone();
            let scope_for_call = scope.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.delete_workflow(
                        &workspace_for_call,
                        &name_for_call,
                        &scope_for_call,
                    )?;
                    check_workflow_ok(&value)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.workflow_detail_name.as_deref() != Some(name.as_str())
                        || app.workflow_detail_scope.as_deref() != Some(scope.as_str())
                    {
                        return;
                    }
                    app.workflow_detail_busy = false;
                    match result {
                        Ok(()) => {
                            app.reset_workflow_detail();
                            app.refresh_workflows(cx);
                        }
                        Err(error) => {
                            app.workflow_detail_error = Some(format!("删除工作流失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn move_saved_workflow(&mut self, cx: &mut Context<Self>) {
        if self.workflow_detail_busy {
            return;
        }
        let Some(name) = self.workflow_detail_name.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.workflow_detail_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let workspace = self.workspace.clone();
        self.workflow_detail_busy = true;
        self.workflow_detail_error = None;
        self.workflow_detail_notice = None;
        cx.spawn(async move |this, cx| {
            let workspace_for_call = workspace.clone();
            let name_for_call = name.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.move_workflow(&workspace_for_call, &name_for_call)?;
                    check_workflow_ok(&value)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.workflow_detail_name.as_deref() != Some(name.as_str())
                    {
                        return;
                    }
                    app.workflow_detail_busy = false;
                    match result {
                        Ok(()) => {
                            app.reset_workflow_detail();
                            app.refresh_workflows(cx);
                        }
                        Err(error) => {
                            app.workflow_detail_error = Some(format!("移动工作流失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn open_workflow_launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.workflow_detail.clone() else {
            return;
        };
        let built = build_saved_workflow_arg_fields(&detail.meta, None);
        let mut inputs = Vec::with_capacity(built.len());
        for field in built {
            if field.arg_type == SavedWorkflowArgType::Boolean {
                inputs.push(WorkflowArgInput {
                    name: field.name,
                    arg_type: field.arg_type,
                    description: field.description,
                    required: field.required,
                    has_default: field.has_default,
                    flag: field.value == "true",
                    text: None,
                });
                continue;
            }
            let initial_value = field.value.clone();
            let placeholder = match field.arg_type {
                SavedWorkflowArgType::Json => "JSON 值",
                _ => "值",
            };
            let entity = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder(placeholder)
                    .auto_grow(1, 4)
            });
            entity.update(cx, |state, cx| {
                state.set_value(initial_value, window, cx);
            });
            inputs.push(WorkflowArgInput {
                name: field.name,
                arg_type: field.arg_type,
                description: field.description,
                required: field.required,
                has_default: field.has_default,
                flag: false,
                text: Some(entity),
            });
        }
        self.workflow_launch_open = true;
        self.workflow_launch_fields = inputs;
        self.workflow_launch_error = None;
        self.workflow_launch_field_errors.clear();
        self.workflow_launching = false;
        if detail.scope != "global" || !self.workspaces.contains(&self.workflow_launch_target) {
            self.workflow_launch_target = self.workspace.clone();
        }
        cx.notify();
    }

    fn submit_workflow_launch(&mut self, cx: &mut Context<Self>) {
        if self.workflow_launching {
            return;
        }
        let Some(detail) = self.workflow_detail.clone() else {
            return;
        };
        let mut fields = Vec::with_capacity(self.workflow_launch_fields.len());
        for input in &self.workflow_launch_fields {
            let value = if let Some(text) = &input.text {
                text.read(cx).value().to_string()
            } else if input.flag {
                "true".to_owned()
            } else {
                "false".to_owned()
            };
            fields.push(SavedWorkflowArgField {
                name: input.name.clone(),
                arg_type: input.arg_type,
                description: input.description.clone(),
                required: input.required,
                has_default: input.has_default,
                value,
            });
        }
        let args = match collect_saved_workflow_args(&fields) {
            Ok(args) => args,
            Err(errors) => {
                self.workflow_launch_field_errors = errors
                    .into_iter()
                    .map(|(name, error)| (name, error.label().to_owned()))
                    .collect();
                self.workflow_launch_error = Some("请修正实参表单中的错误。".to_owned());
                cx.notify();
                return;
            }
        };
        let scope = if detail.scope.is_empty() {
            self.workflow_scope.param().to_owned()
        } else {
            detail.scope.clone()
        };
        let target_workspace = if scope == "global" {
            self.workflow_launch_target.clone()
        } else {
            self.workspace.clone()
        };
        let Some(client) = self.kernel.clone() else {
            self.workflow_launch_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let name = detail.name.clone();
        let detail_name = self.workflow_detail_name.clone().unwrap_or_default();
        let detail_scope = self.workflow_detail_scope.clone().unwrap_or_default();
        self.workflow_launching = true;
        self.workflow_launch_error = None;
        self.workflow_launch_field_errors.clear();
        cx.spawn(async move |this, cx| {
            let client_for_call = client.clone();
            let name_for_call = name.clone();
            let scope_for_call = scope.clone();
            let target_for_call = target_workspace.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let session_id = client_for_call.create_empty_session(&target_for_call, &[])?;
                    match client_for_call.start_saved_workflow(
                        &session_id,
                        &name_for_call,
                        &scope_for_call,
                        Some(&args),
                    ) {
                        Ok(_) => Ok(session_id),
                        Err(error) => {
                            let _ = client_for_call.delete_session(&session_id);
                            Err(error)
                        }
                    }
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || !app.workflow_launching
                        || app.workflow_detail_name.as_deref() != Some(detail_name.as_str())
                        || app.workflow_detail_scope.as_deref() != Some(detail_scope.as_str())
                    {
                        return;
                    }
                    app.workflow_launching = false;
                    match result {
                        Ok(session_id) => {
                            app.workflow_launch_open = false;
                            app.workflow_launch_error = None;
                            app.workflow_launch_field_errors.clear();
                            app.workflow_panel_open = false;
                            app.activate_session(session_id, cx);
                        }
                        Err(error) => {
                            app.workflow_launch_error = Some(format!("启动工作流失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn reset_workflow_events(&mut self) {
        self.workflow_events_run_id = None;
        self.workflow_events_session_id = None;
        self.workflow_events = WorkflowRunEvents::default();
        self.workflow_events_loading = false;
        self.workflow_events_more_loading = false;
        self.workflow_events_error = None;
        self.workflow_artifacts_run_id = None;
        self.workflow_artifacts_session_id = None;
        self.workflow_artifacts.clear();
        self.workflow_artifacts_loading = false;
        self.workflow_artifacts_error = None;
        self.reset_workflow_artifact_preview();
        self.reset_workflow_workspace();
    }

    fn reset_workflow_workspace(&mut self) {
        self.workflow_workspace_run_id = None;
        self.workflow_workspace_session_id = None;
        self.workflow_workspace = WorkflowRunWorkspace::default();
        self.workflow_workspace_loading = false;
        self.workflow_workspace_error = None;
        self.reset_workflow_node_result();
    }

    fn reset_workflow_node_result(&mut self) {
        self.workflow_node_request_id = self.workflow_node_request_id.wrapping_add(1);
        self.workflow_node_selected = None;
        self.workflow_node_loading = false;
        self.workflow_node_error = None;
        self.workflow_node_result = None;
    }

    fn reset_workflow_artifact_preview(&mut self) {
        self.artifact_preview_request_id = self.artifact_preview_request_id.wrapping_add(1);
        self.artifact_preview_selected = None;
        self.artifact_preview_loading = false;
        self.artifact_preview_error = None;
        self.artifact_preview = None;
        self.artifact_preset_request_id = self.artifact_preset_request_id.wrapping_add(1);
        self.artifact_preset_selected = None;
        self.artifact_preset_loading = false;
        self.artifact_preset_error = None;
        self.artifact_preset_model = None;
    }

    fn toggle_workflow_run_artifacts(&mut self, run: WorkflowRunEntry, cx: &mut Context<Self>) {
        if self.workflow_artifacts_run_id.as_deref() == Some(run.run_id.as_str())
            && self.workflow_artifacts_error.is_none()
            && !self.workflow_artifacts_loading
        {
            self.workflow_artifacts_run_id = None;
            self.workflow_artifacts_session_id = None;
            self.workflow_artifacts.clear();
            self.workflow_artifacts_error = None;
            self.reset_workflow_artifact_preview();
            cx.notify();
            return;
        }
        let session_id = run
            .parent_session_id
            .clone()
            .or_else(|| self.selected_session.clone());
        let Some(session_id) = session_id else {
            self.workflow_artifacts_run_id = Some(run.run_id.clone());
            self.workflow_artifacts_session_id = None;
            self.workflow_artifacts.clear();
            self.reset_workflow_artifact_preview();
            self.workflow_artifacts_error =
                Some("该运行没有关联会话，无法读取产物清单。".to_owned());
            cx.notify();
            return;
        };
        self.load_workflow_artifacts(run.run_id.clone(), session_id, cx);
    }

    fn load_workflow_artifacts(
        &mut self,
        run_id: String,
        session_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.workflow_artifacts_loading {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.workflow_artifacts_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.workflow_artifacts_run_id = Some(run_id.clone());
        self.workflow_artifacts_session_id = Some(session_id.clone());
        self.workflow_artifacts.clear();
        self.workflow_artifacts_loading = true;
        self.workflow_artifacts_error = None;
        self.reset_workflow_artifact_preview();
        cx.spawn(async move |this, cx| {
            let run_for_call = run_id.clone();
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.workflow_run_artifacts(&session_for_call, &run_for_call)?;
                    Ok::<_, String>(parse_workflow_artifacts(&value))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.workflow_artifacts_run_id.as_deref() != Some(run_id.as_str())
                    {
                        return;
                    }
                    app.workflow_artifacts_loading = false;
                    match result {
                        Ok(artifacts) => {
                            app.workflow_artifacts = artifacts;
                            app.workflow_artifacts_error = None;
                        }
                        Err(error) => {
                            app.workflow_artifacts_error =
                                Some(format!("读取运行产物失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn toggle_workflow_artifact_preview(&mut self, artifact_id: String, cx: &mut Context<Self>) {
        if self.artifact_preview_selected.as_deref() == Some(artifact_id.as_str())
            && self.artifact_preview_error.is_none()
            && !self.artifact_preview_loading
        {
            self.reset_workflow_artifact_preview();
            cx.notify();
            return;
        }
        let Some(run_id) = self.workflow_artifacts_run_id.clone() else {
            return;
        };
        let Some(session_id) = self.workflow_artifacts_session_id.clone() else {
            self.artifact_preview_selected = Some(artifact_id);
            self.artifact_preview = None;
            self.artifact_preview_error = Some("缺少关联会话，无法读取产物内容。".to_owned());
            cx.notify();
            return;
        };
        let Some(artifact) = self
            .workflow_artifacts
            .iter()
            .find(|artifact| artifact.id == artifact_id)
            .cloned()
        else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.artifact_preview_selected = Some(artifact_id);
            self.artifact_preview = None;
            self.artifact_preview_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        self.artifact_preview_request_id = self.artifact_preview_request_id.wrapping_add(1);
        let request_id = self.artifact_preview_request_id;
        self.artifact_preview_selected = Some(artifact_id);
        self.artifact_preview_loading = true;
        self.artifact_preview_error = None;
        self.artifact_preview = None;
        let generation = self.kernel_generation;
        cx.spawn(async move |this, cx| {
            let run_for_call = run_id.clone();
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    load_workflow_artifact_preview(
                        &client,
                        &session_for_call,
                        &run_for_call,
                        &artifact,
                    )
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.artifact_preview_request_id != request_id
                        || app.workflow_artifacts_run_id.as_deref() != Some(run_id.as_str())
                    {
                        return;
                    }
                    app.artifact_preview_loading = false;
                    match result {
                        Ok(preview) => {
                            app.artifact_preview = Some(preview);
                            app.artifact_preview_error = None;
                        }
                        Err(error) => {
                            app.artifact_preview = None;
                            app.artifact_preview_error = Some(error);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn toggle_workflow_artifact_preset(&mut self, artifact_id: String, cx: &mut Context<Self>) {
        if self.artifact_preset_selected.as_deref() == Some(artifact_id.as_str())
            && self.artifact_preset_error.is_none()
            && !self.artifact_preset_loading
        {
            self.reset_workflow_artifact_preview();
            cx.notify();
            return;
        }
        let Some(run_id) = self.workflow_artifacts_run_id.clone() else {
            return;
        };
        let Some(session_id) = self.workflow_artifacts_session_id.clone() else {
            self.reset_workflow_artifact_preview();
            self.artifact_preset_selected = Some(artifact_id);
            self.artifact_preset_error = Some("缺少关联会话，无法读取看板数据。".to_owned());
            cx.notify();
            return;
        };
        let Some(artifact) = self
            .workflow_artifacts
            .iter()
            .find(|artifact| artifact.id == artifact_id)
            .cloned()
        else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.reset_workflow_artifact_preview();
            self.artifact_preset_selected = Some(artifact_id);
            self.artifact_preset_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        self.reset_workflow_artifact_preview();
        self.artifact_preset_request_id = self.artifact_preset_request_id.wrapping_add(1);
        let request_id = self.artifact_preset_request_id;
        self.artifact_preset_selected = Some(artifact_id);
        self.artifact_preset_loading = true;
        self.artifact_preset_error = None;
        self.artifact_preset_model = None;
        let generation = self.kernel_generation;
        cx.spawn(async move |this, cx| {
            let run_for_call = run_id.clone();
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    load_preset_artifact_model(&client, &session_for_call, &run_for_call, &artifact)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.artifact_preset_request_id != request_id
                        || app.workflow_artifacts_run_id.as_deref() != Some(run_id.as_str())
                    {
                        return;
                    }
                    app.artifact_preset_loading = false;
                    match result {
                        Ok(model) => {
                            app.artifact_preset_model = Some(model);
                            app.artifact_preset_error = None;
                        }
                        Err(error) => {
                            app.artifact_preset_model = None;
                            app.artifact_preset_error = Some(format!("读取看板数据失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn toggle_workflow_run_events(&mut self, run: WorkflowRunEntry, cx: &mut Context<Self>) {
        if self.workflow_events_run_id.as_deref() == Some(run.run_id.as_str())
            && self.workflow_events_error.is_none()
            && !self.workflow_events_loading
            && !self.workflow_events_more_loading
        {
            self.reset_workflow_events();
            cx.notify();
            return;
        }
        let session_id = run
            .parent_session_id
            .clone()
            .or_else(|| self.selected_session.clone());
        let Some(session_id) = session_id else {
            self.reset_workflow_events();
            self.workflow_events_run_id = Some(run.run_id.clone());
            self.workflow_events_error = Some("该运行没有关联会话，无法读取事件日志。".to_owned());
            cx.notify();
            return;
        };
        self.load_workflow_events(run.run_id.clone(), session_id, None, cx);
    }

    fn load_workflow_events(
        &mut self,
        run_id: String,
        session_id: String,
        after_sequence: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        if self.workflow_events_loading || self.workflow_events_more_loading {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.workflow_events_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        if after_sequence.is_some() {
            self.workflow_events_more_loading = true;
        } else {
            self.workflow_events_run_id = Some(run_id.clone());
            self.workflow_events_session_id = Some(session_id.clone());
            self.workflow_events = WorkflowRunEvents::default();
            self.workflow_events_loading = true;
        }
        self.workflow_events_error = None;
        cx.spawn(async move |this, cx| {
            let run_for_call = run_id.clone();
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.workflow_run_events(
                        &session_for_call,
                        &run_for_call,
                        after_sequence,
                        100,
                    )?;
                    Ok::<_, String>(parse_workflow_run_events(&value))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.workflow_events_run_id.as_deref() != Some(run_id.as_str())
                    {
                        return;
                    }
                    app.workflow_events_loading = false;
                    app.workflow_events_more_loading = false;
                    match result {
                        Ok(page) => {
                            if after_sequence.is_some() {
                                app.workflow_events.events.extend(page.events);
                                app.workflow_events.has_more = page.has_more;
                            } else {
                                app.workflow_events = page;
                            }
                            app.workflow_events_error = None;
                        }
                        Err(error) => {
                            app.workflow_events_error = Some(format!("读取运行事件失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn toggle_workflow_run_workspace(&mut self, run: WorkflowRunEntry, cx: &mut Context<Self>) {
        if self.workflow_workspace_run_id.as_deref() == Some(run.run_id.as_str())
            && self.workflow_workspace_error.is_none()
            && !self.workflow_workspace_loading
        {
            self.reset_workflow_workspace();
            cx.notify();
            return;
        }
        let session_id = run
            .parent_session_id
            .clone()
            .or_else(|| self.selected_session.clone());
        let Some(session_id) = session_id else {
            self.reset_workflow_workspace();
            self.workflow_workspace_run_id = Some(run.run_id.clone());
            self.workflow_workspace_error =
                Some("该运行没有关联会话，无法读取脚本步骤。".to_owned());
            cx.notify();
            return;
        };
        self.load_workflow_workspace(run.run_id.clone(), session_id, cx);
    }

    fn load_workflow_workspace(
        &mut self,
        run_id: String,
        session_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.workflow_workspace_loading {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.workflow_workspace_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.workflow_workspace_run_id = Some(run_id.clone());
        self.workflow_workspace_session_id = Some(session_id.clone());
        self.workflow_workspace = WorkflowRunWorkspace::default();
        self.workflow_workspace_loading = true;
        self.workflow_workspace_error = None;
        self.reset_workflow_node_result();
        cx.spawn(async move |this, cx| {
            let run_for_call = run_id.clone();
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.workflow_run_workspace(&session_for_call, &run_for_call)?;
                    Ok::<_, String>(parse_workflow_run_workspace(&value))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.workflow_workspace_run_id.as_deref() != Some(run_id.as_str())
                    {
                        return;
                    }
                    app.workflow_workspace_loading = false;
                    match result {
                        Ok(workspace) => {
                            app.workflow_workspace = workspace;
                            app.workflow_workspace_error = None;
                        }
                        Err(error) => {
                            app.workflow_workspace_error =
                                Some(format!("读取脚本步骤失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn toggle_workflow_node_result(
        &mut self,
        site_id: String,
        ordinal: u64,
        cx: &mut Context<Self>,
    ) {
        let key = (site_id.clone(), ordinal);
        if self.workflow_node_selected.as_ref() == Some(&key)
            && self.workflow_node_error.is_none()
            && !self.workflow_node_loading
        {
            self.reset_workflow_node_result();
            cx.notify();
            return;
        }
        let Some(run_id) = self.workflow_workspace_run_id.clone() else {
            return;
        };
        let Some(session_id) = self
            .workflow_workspace_session_id
            .clone()
            .or_else(|| self.selected_session.clone())
        else {
            self.workflow_node_selected = Some(key);
            self.workflow_node_result = None;
            self.workflow_node_error = Some("缺少关联会话，无法读取节点正文。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.workflow_node_selected = Some(key);
            self.workflow_node_result = None;
            self.workflow_node_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        self.workflow_node_request_id = self.workflow_node_request_id.wrapping_add(1);
        let request_id = self.workflow_node_request_id;
        self.workflow_node_selected = Some(key);
        self.workflow_node_loading = true;
        self.workflow_node_error = None;
        self.workflow_node_result = None;
        let generation = self.kernel_generation;
        cx.spawn(async move |this, cx| {
            let run_for_call = run_id.clone();
            let session_for_call = session_id.clone();
            let site_for_call = site_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.workflow_run_node_result(
                        &session_for_call,
                        &run_for_call,
                        &site_for_call,
                        ordinal,
                    )?;
                    Ok::<_, String>(parse_workflow_node_result(&value))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.workflow_node_request_id != request_id
                        || app.workflow_workspace_run_id.as_deref() != Some(run_id.as_str())
                    {
                        return;
                    }
                    app.workflow_node_loading = false;
                    match result {
                        Ok(node_result) => {
                            app.workflow_node_result = Some(node_result);
                            app.workflow_node_error = None;
                        }
                        Err(error) => {
                            app.workflow_node_result = None;
                            app.workflow_node_error = Some(format!("读取节点正文失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn refresh_workflows(&mut self, cx: &mut Context<Self>) {
        if self.workflow_loading {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.workflow_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        let scope = self.workflow_scope;
        let generation = self.kernel_generation;
        self.workflow_loading = true;
        self.workflow_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let list = client.list_workflows(&workspace, scope.param())?;
                    let runs = client.list_workflow_runs(&workspace, scope.param(), 30)?;
                    Ok::<_, String>((parse_workflow_list(&list), parse_workflow_runs(&runs)))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.workflow_scope != scope
                        || app.workspace != workspace_for_check
                    {
                        return;
                    }
                    app.workflow_loading = false;
                    match result {
                        Ok((list, runs)) => {
                            app.workflow_list = list;
                            app.workflow_runs = runs;
                            app.workflow_error = None;
                        }
                        Err(error) => {
                            app.workflow_error = Some(format!("读取工作流失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn resume_workflow_run(
        &mut self,
        run_id: String,
        name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.workflow_run_busy {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.workflow_run_notice = Some("请先选择一个会话，再恢复工作流运行。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.workflow_run_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.workflow_run_busy = true;
        self.workflow_run_notice = None;
        cx.spawn(async move |this, cx| {
            let run_for_call = run_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.resume_workflow_run(&session_id, &run_for_call, name.as_deref())
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.workflow_run_busy = false;
                    match result {
                        Ok(_) => {
                            app.workflow_run_notice = Some(format!("已恢复工作流运行：{run_id}"));
                            app.refresh_workflows(cx);
                        }
                        Err(error) => {
                            app.workflow_run_notice = Some(format!("恢复工作流运行失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn toggle_changes_panel(&mut self, cx: &mut Context<Self>) {
        self.changes_panel_open = !self.changes_panel_open;
        self.rewind_confirm = false;
        if self.changes_panel_open {
            self.changes_error = None;
            self.refresh_changes(None, cx);
        }
        cx.notify();
    }

    fn selected_change_entry(&self) -> Option<TurnChangeEntry> {
        let selected = self.changes_selected?;
        self.conversation_state
            .turn_change_entries()
            .into_iter()
            .find(|entry| entry.row_id == selected)
    }

    fn refresh_changes(&mut self, row_id: Option<u64>, cx: &mut Context<Self>) {
        self.rewind_confirm = false;
        self.rewind_preview = None;
        self.rewind_error = None;
        self.rewind_notice = None;
        if self.draft_mode {
            self.changes_loading = false;
            self.changes_selected = None;
            self.changes_report.clear();
            self.changes_error = Some("请先打开一个会话查看文件改动。".to_owned());
            cx.notify();
            return;
        }
        let entries = self.conversation_state.turn_change_entries();
        let desired = row_id
            .or(self.changes_selected)
            .and_then(|row_id| entries.iter().find(|entry| entry.row_id == row_id).cloned())
            .or_else(|| entries.first().cloned());
        let Some(entry) = desired else {
            self.changes_loading = false;
            self.changes_selected = None;
            self.changes_report.clear();
            self.changes_error = None;
            cx.notify();
            return;
        };
        let Some(session_id) = self.selected_session.clone() else {
            self.changes_loading = false;
            self.changes_report.clear();
            self.changes_error = Some("请先打开一个会话查看文件改动。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.changes_loading = false;
            self.changes_report.clear();
            self.changes_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let epoch = self
            .conversation_state
            .log_epoch
            .clone()
            .unwrap_or_default();
        if epoch.is_empty() {
            self.changes_loading = false;
            self.changes_report.clear();
            self.changes_error = Some("会话日志代际未知，请刷新后再查看改动。".to_owned());
            cx.notify();
            return;
        }
        let revision = self.conversation_state.revision;
        let generation = self.kernel_generation;
        let target_row_id = entry.row_id;
        let target_entity_id = entry.entity_id.clone();
        let can_rewind = entry.can_rewind;
        let selected_session = session_id.clone();
        self.changes_selected = Some(target_row_id);
        self.changes_loading = true;
        self.changes_error = None;
        self.changes_report.clear();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.conversation_file_changes(
                        &session_id,
                        (target_row_id, target_entity_id.as_str()),
                        revision,
                        &epoch,
                    )?;
                    let report = parse_file_changes_report(&value);
                    let mut preview = None;
                    let mut preview_error = None;
                    if can_rewind {
                        match client.conversation_file_rewind_preview(
                            &session_id,
                            (target_row_id, target_entity_id.as_str()),
                            revision,
                            &epoch,
                        ) {
                            Ok(value) => preview = Some(parse_rewind_preview(&value)),
                            Err(error) => {
                                preview_error = Some(format!("读取回退预览失败：{error}"));
                            }
                        }
                    }
                    Ok::<_, String>((report, preview, preview_error))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session != Some(selected_session)
                        || app.changes_selected != Some(target_row_id)
                    {
                        return;
                    }
                    app.changes_loading = false;
                    match result {
                        Ok((report, preview, preview_error)) => {
                            app.changes_report = report;
                            app.rewind_preview = preview;
                            app.rewind_error = preview_error;
                            app.changes_error = None;
                        }
                        Err(error) => {
                            app.changes_report.clear();
                            app.changes_error = Some(format!("读取文件改动失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn request_rewind_files(&mut self, cx: &mut Context<Self>) {
        if self.rewinding {
            return;
        }
        let Some(preview) = self.rewind_preview.as_ref() else {
            return;
        };
        if !preview.can_apply || preview.safe_files.is_empty() {
            return;
        }
        let safe_count = preview.safe_files.len();
        if !self.rewind_confirm {
            self.rewind_confirm = true;
            cx.notify();
            return;
        }
        let Some(entry) = self
            .selected_change_entry()
            .filter(|entry| entry.can_rewind)
        else {
            self.rewind_confirm = false;
            self.rewind_error = Some("当前选中的轮次不可回退，请刷新后重试。".to_owned());
            cx.notify();
            return;
        };
        let Some(session_id) = self.selected_session.clone() else {
            self.rewind_confirm = false;
            self.rewind_error = Some("请先打开一个会话。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.rewind_confirm = false;
            self.rewind_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let epoch = self
            .conversation_state
            .log_epoch
            .clone()
            .unwrap_or_default();
        if epoch.is_empty() {
            self.rewind_confirm = false;
            self.rewind_error = Some("会话日志代际未知，请刷新后再试。".to_owned());
            cx.notify();
            return;
        }
        let revision = self.conversation_state.revision;
        let generation = self.kernel_generation;
        let target_row_id = entry.row_id;
        let target_entity_id = entry.entity_id;
        let selected_session = session_id.clone();
        self.rewind_confirm = false;
        self.rewinding = true;
        self.rewind_error = None;
        self.rewind_notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.apply_file_rewind(
                        &session_id,
                        (target_row_id, target_entity_id.as_str()),
                        revision,
                        &epoch,
                    )
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session != Some(selected_session)
                        || app.changes_selected != Some(target_row_id)
                    {
                        return;
                    }
                    app.rewinding = false;
                    match result {
                        Ok(value) => {
                            if value["applied"].as_bool() == Some(true) {
                                app.rewind_preview = None;
                                app.rewind_error = None;
                                app.rewind_notice = Some(format!(
                                    "已回退 {safe_count} 个文件，可点击刷新查看最新状态。"
                                ));
                            } else {
                                let response = value["response"]
                                    .as_str()
                                    .map(str::trim)
                                    .unwrap_or_default();
                                app.rewind_error = Some(if response.is_empty() {
                                    "未应用回退：存在无法安全回退的文件。".to_owned()
                                } else {
                                    format!("未应用回退：{response}")
                                });
                                if !value["preview"].is_null() {
                                    app.rewind_preview =
                                        Some(parse_rewind_preview(&value["preview"]));
                                }
                            }
                        }
                        Err(error) => {
                            app.rewind_error = Some(format!("回退文件失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn toggle_resource_panel(&mut self, cx: &mut Context<Self>) {
        self.resource_panel_open = !self.resource_panel_open;
        if self.resource_panel_open {
            self.refresh_resources(false, cx);
        }
        cx.notify();
    }

    fn refresh_resources(&mut self, connect: bool, cx: &mut Context<Self>) {
        if self.resource_loading {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.resource_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let session_id = if self.draft_mode {
            None
        } else {
            self.selected_session.clone()
        };
        let generation = self.kernel_generation;
        self.resource_loading = true;
        self.resource_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mcp = client.mcp_list(&workspace, connect)?;
                    let plugins = match session_id.as_deref() {
                        Some(id) => client
                            .plugin_reference_catalog(&workspace, Some(id))
                            .or_else(|_| client.plugin_reference_catalog(&workspace, None))?,
                        None => client.plugin_reference_catalog(&workspace, None)?,
                    };
                    let skills = match session_id.as_deref() {
                        Some(id) => client
                            .skill_reference_catalog(&workspace, Some(id))
                            .or_else(|_| client.skill_reference_catalog(&workspace, None))?,
                        None => client.skill_reference_catalog(&workspace, None)?,
                    };
                    Ok::<_, String>((mcp, plugins, skills))
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.kernel_generation != generation {
                    return;
                }
                app.resource_loading = false;
                match result {
                    Ok((mcp, plugins, skills)) => {
                        app.resources = ResourceSnapshot {
                            mcp_servers: parse_mcp_servers(&mcp),
                            plugins: parse_plugins(&plugins),
                            skills: parse_skills(&skills),
                        };
                        app.resource_error = None;
                    }
                    Err(error) => {
                        app.resource_error = Some(format!("读取插件与 MCP 失败：{error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn sync_selected_title(&mut self) {
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let title = self.conversation_state.title.trim();
        if title.is_empty() {
            return;
        }
        if let Some(session) = self
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            && session.title != title
        {
            session.title = title.to_owned();
        }
    }

    fn set_markdown(&mut self, markdown: &str, cx: &mut Context<Self>) {
        self.conversation
            .update(cx, |state, cx| state.set_text(markdown, cx));
    }

    fn refresh_markdown(&mut self, cx: &mut Context<Self>) {
        let markdown = self.conversation_state.markdown();
        self.set_markdown(&markdown, cx);
    }

    fn set_assistant_feedback(&mut self, next: &str, cx: &mut Context<Self>) {
        if self.feedback_busy {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some((target, current)) = self.conversation_state.latest_assistant_feedback_target()
        else {
            self.status_notice = Some("当前没有可反馈的助手回复。".to_owned());
            cx.notify();
            return;
        };
        let log_epoch = self
            .conversation_state
            .log_epoch
            .clone()
            .unwrap_or_default();
        if log_epoch.is_empty() {
            self.status_notice = Some("会话日志代际未知，请刷新后再反馈。".to_owned());
            cx.notify();
            return;
        }
        let desired = if current.as_deref() == Some(next) {
            None
        } else {
            Some(next.to_owned())
        };
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let base_revision = self.conversation_state.revision;
        let row_id = target.row_id;
        let entity_id = target.entity_id;
        let desired_for_call = desired.clone();
        self.feedback_busy = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client
                        .set_assistant_feedback(
                            &session_for_call,
                            (row_id, &entity_id),
                            desired_for_call.as_deref(),
                            base_revision,
                            &log_epoch,
                        )
                        .map(|_| ())
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session.as_deref() != Some(session_id.as_str())
                    {
                        return;
                    }
                    app.feedback_busy = false;
                    match result {
                        Ok(()) => {
                            if let Some(row) = app.conversation_state.rows.get_mut(&row_id) {
                                row["feedback"] = desired.map(Value::String).unwrap_or(Value::Null);
                            }
                            app.status_notice = None;
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("提交反馈失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn restart_session(&mut self, cx: &mut Context<Self>) {
        if self.restarting || self.sending || self.stopping {
            return;
        }
        if !self.restart_confirm {
            self.restart_confirm = true;
            self.status_notice = Some(
                "再次点击「重启会话」确认重启当前会话运行实例（会中断正在进行的生成）。".to_owned(),
            );
            cx.notify();
            return;
        }
        self.restart_confirm = false;
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        self.restarting = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(
                    async move { client.restart_session_lifecycle(&session_for_call, &workspace) },
                )
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.restarting = false;
                    match result {
                        Ok(_) => {
                            app.activate_session(session_id, cx);
                            app.status_notice = Some("已重启会话运行实例。".to_owned());
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("重启会话失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn fork_session(&mut self, cx: &mut Context<Self>) {
        if self.forking || self.config_busy || self.draft_mode {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(target) = self.conversation_state.latest_assistant_target() else {
            self.status_notice = Some("当前会话没有可分叉的助手回复。".to_owned());
            cx.notify();
            return;
        };
        let epoch = self
            .conversation_state
            .log_epoch
            .clone()
            .unwrap_or_default();
        if epoch.is_empty() {
            self.status_notice = Some("会话日志代际未知，请刷新后再分叉。".to_owned());
            cx.notify();
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let revision = self.conversation_state.revision;
        self.forking = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let source_session = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.fork_assistant(
                        &source_session,
                        (target.row_id, target.entity_id.as_str()),
                        revision,
                        &epoch,
                    )
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.forking = false;
                    match result {
                        Ok(child_id) => {
                            if !app.sessions.iter().any(|session| session.id == child_id) {
                                app.sessions.insert(
                                    0,
                                    SessionSummary {
                                        id: child_id.clone(),
                                        title: "分叉会话".to_owned(),
                                        phase: "idle".to_owned(),
                                        pending_kind: None,
                                        pending_tool: None,
                                        last_activity_at: now_millis(),
                                    },
                                );
                            }
                            if app.selected_session.as_deref() == Some(session_id.as_str()) {
                                app.activate_session(child_id, cx);
                            }
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("分叉失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn export_conversation_markdown(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        if self.draft_mode {
            return;
        }
        let title = self
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.title.clone())
            .unwrap_or_else(|| "conversation".to_owned());
        let body = self.conversation_state.markdown();
        let markdown = format!(
            "# {title}

{body}
"
        );
        let suggested = format!("{}.md", sanitize_export_filename(&title));
        let receiver = cx.prompt_for_new_path(&self.workspace, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                match result {
                    Ok(Ok(Some(path))) => match std::fs::write(&path, markdown.as_bytes()) {
                        Ok(()) => {
                            app.status_notice = Some(format!("已导出会话到 {}", path.display()));
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("导出会话失败：{error}"));
                        }
                    },
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        app.status_notice = Some(format!("打开保存对话框失败：{error}"));
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn copy_latest_reply(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.status_notice = Some("已复制最后一条助手回复。".to_owned());
        cx.notify();
    }

    fn retry_last_turn(&mut self, cx: &mut Context<Self>) {
        if self.retrying_turn || self.forking || self.config_busy || self.draft_mode {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        if self.sending || self.stopping || self.conversation_state.can_stop() {
            return;
        }
        let Some(target) = self.conversation_state.latest_assistant_target() else {
            self.status_notice = Some("当前会话没有可重试的助手回复。".to_owned());
            cx.notify();
            return;
        };
        if !self.retry_confirm {
            self.retry_confirm = true;
            self.status_notice =
                Some("再次点击「重试」确认：会回退最后一条助手回复并用原输入重新生成。".to_owned());
            cx.notify();
            return;
        }
        self.retry_confirm = false;
        let epoch = self
            .conversation_state
            .log_epoch
            .clone()
            .unwrap_or_default();
        if epoch.is_empty() {
            self.status_notice = Some("会话日志代际未知，请刷新后再重试。".to_owned());
            cx.notify();
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let revision = self.conversation_state.revision;
        self.retrying_turn = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.retry_turn(
                        &session_for_call,
                        (target.row_id, target.entity_id.as_str()),
                        revision,
                        &epoch,
                    )
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.retrying_turn = false;
                    match result {
                        Ok(()) => {
                            app.status_notice = Some("已请求重试上一轮。".to_owned());
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("重试失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn begin_edit_last_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.conversation_state.latest_user_query() else {
            self.status_notice = Some("当前会话没有可编辑的用户输入。".to_owned());
            cx.notify();
            return;
        };
        self.composer.update(cx, |state, cx| {
            state.set_value(query.text.clone(), window, cx)
        });
        let handle = self.composer.read(cx).focus_handle(cx);
        handle.focus(window, cx);
        self.attachments.clear();
        self.release_editing_queue_lock(cx);
        self.clear_pending_quotes();
        self.editing_query = Some(query);
        self.editing_queue_item = None;
        self.held_queue_confirm = None;
        self.status_notice = None;
        cx.notify();
    }

    fn enter_queue_item_edit(
        &mut self,
        queue_item_id: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer
            .update(cx, |state, cx| state.set_value(text, window, cx));
        let handle = self.composer.read(cx).focus_handle(cx);
        handle.focus(window, cx);
        self.attachments.clear();
        self.clear_pending_quotes();
        self.editing_query = None;
        self.editing_queue_item = Some(queue_item_id);
        self.held_queue_confirm = None;
        self.status_notice = None;
        cx.notify();
    }

    fn release_queue_lock_request(
        &self,
        session_id: String,
        queue_item_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.kernel.clone() else {
            return;
        };
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .spawn(async move {
                    let _ = client.release_queue_item_edit(&session_id, &queue_item_id);
                })
                .await;
        })
        .detach();
    }

    fn release_editing_queue_lock(&mut self, cx: &mut Context<Self>) {
        if let Some(queue_item_id) = self.editing_queue_item.clone()
            && let Some(session_id) = self.selected_session.clone()
        {
            self.release_queue_lock_request(session_id, queue_item_id, cx);
        }
    }

    fn begin_edit_queue_item(
        &mut self,
        queue_item_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.config_busy {
            return;
        }
        let Some(text) = self.conversation_state.queue_item_text(&queue_item_id) else {
            self.status_notice = Some("队列项已不在队列中。".to_owned());
            cx.notify();
            return;
        };
        let Some(session_id) = self.selected_session.clone() else {
            self.status_notice = Some("请先选择一个会话，再编辑队列项。".to_owned());
            cx.notify();
            return;
        };
        let existing_lock = self.conversation_state.queue_item_edit_lock(&queue_item_id);
        if let Some(lock) = &existing_lock
            && lock.editor_id != self.editor_id
        {
            self.status_notice = Some(format!(
                "该队列项正在由{}编辑，无法锁定。",
                lock.origin_label()
            ));
            cx.notify();
            return;
        }
        if self.editing_queue_item.as_deref() == Some(queue_item_id.as_str()) {
            let handle = self.composer.read(cx).focus_handle(cx);
            handle.focus(window, cx);
            cx.notify();
            return;
        }
        if existing_lock.is_some() {
            if let Some(previous) = self.editing_queue_item.clone()
                && previous != queue_item_id
            {
                self.release_queue_lock_request(session_id, previous, cx);
            }
            self.enter_queue_item_edit(queue_item_id, text, window, cx);
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let previous_for_call = self
            .editing_queue_item
            .clone()
            .filter(|previous| previous != &queue_item_id);
        let editor_id = self.editor_id.clone();
        let generation = self.kernel_generation;
        let session_for_call = session_id.clone();
        let session_for_check = session_id;
        let item_for_call = queue_item_id.clone();
        self.config_busy = true;
        self.status_notice = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.lock_queue_item_edit(&session_for_call, &item_for_call, &editor_id)
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.config_busy = false;
                    match result {
                        Ok(_) => {
                            if app.selected_session.as_deref() != Some(session_for_check.as_str()) {
                                app.release_queue_lock_request(
                                    session_for_check,
                                    queue_item_id,
                                    cx,
                                );
                            } else {
                                if let Some(previous) = previous_for_call {
                                    app.release_queue_lock_request(session_for_check, previous, cx);
                                }
                                let text = app
                                    .conversation_state
                                    .queue_item_text(&queue_item_id)
                                    .unwrap_or(text);
                                app.enter_queue_item_edit(queue_item_id, text, window, cx);
                                return;
                            }
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("锁定队列项编辑失败：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn release_queue_item_edit_lock(&mut self, queue_item_id: String, cx: &mut Context<Self>) {
        if self.config_busy {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let generation = self.kernel_generation;
        let item_for_check = queue_item_id.clone();
        self.config_busy = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.release_queue_item_edit(&session_id, &queue_item_id) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.config_busy = false;
                    match result {
                        Ok(_) => {
                            if app.editing_queue_item.as_deref() == Some(item_for_check.as_str()) {
                                app.editing_queue_item = None;
                            }
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("释放队列项编辑锁失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn cancel_edit_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.release_editing_queue_lock(cx);
        self.editing_query = None;
        self.editing_queue_item = None;
        self.held_queue_confirm = None;
        self.composer
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.attachments.clear();
        self.clear_pending_quotes();
        cx.notify();
    }

    fn load_older_messages(&mut self, cx: &mut Context<Self>) {
        if self.loading_older || self.draft_mode {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let before = self.conversation_state.rows.keys().next().copied();
        let generation = self.kernel_generation;
        self.loading_older = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { client.rows_range(&session_for_call, before, 80) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session.as_deref() != Some(session_id.as_str())
                    {
                        return;
                    }
                    app.loading_older = false;
                    match result {
                        Ok(value) => {
                            if app.conversation_state.prepend_rows(&value) {
                                app.refresh_markdown(cx);
                            }
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("加载更早消息失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn apply_slash_command(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = format!("/{name} ");
        self.composer
            .update(cx, |state, cx| state.set_value(text, window, cx));
        let handle = self.composer.read(cx).focus_handle(cx);
        handle.focus(window, cx);
        cx.notify();
    }

    fn dispatch_visible_slash_command(
        &mut self,
        text: String,
        action: VisibleSlashCommand,
        held_queue_disposition: Option<String>,
        expected_held_queue_ids: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_session = self.selected_session.clone();
        match &action {
            VisibleSlashCommand::EmptyGoal => {
                self.status_notice = Some("请在 /goal 后填写目标文本。".to_owned());
                cx.notify();
                return;
            }
            VisibleSlashCommand::UnsupportedGoal { action } => {
                self.status_notice = Some(format!(
                    "暂不支持 /goal {action}；可使用目标暂停/恢复按钮。"
                ));
                cx.notify();
                return;
            }
            VisibleSlashCommand::Compact | VisibleSlashCommand::ResumeGoal
                if target_session.is_none() =>
            {
                self.status_notice =
                    Some("请先打开发送过消息的会话，再执行该斜杠命令。".to_owned());
                cx.notify();
                return;
            }
            VisibleSlashCommand::SelectionSide { .. } if target_session.is_none() => {
                self.status_notice = Some("请先打开一个已有会话，再创建辅助对话。".to_owned());
                cx.notify();
                return;
            }
            _ => {}
        }
        if target_session.is_none() && !self.draft_mode {
            self.status_notice = Some("请先选择一个会话，或新建任务。".to_owned());
            cx.notify();
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        if !matches!(self.kernel_status, KernelStatus::Ready) {
            self.status_notice = Some("Rust 内核尚未就绪。".to_owned());
            cx.notify();
            return;
        }
        let generation = self.kernel_generation;
        let base_revision = self.conversation_state.revision;
        let workspace = self.workspace.clone();
        let failure_prefix = match &action {
            VisibleSlashCommand::Compact => "压缩上下文",
            VisibleSlashCommand::SelectionSide { .. } => "创建辅助对话",
            VisibleSlashCommand::ResumeGoal => "恢复目标",
            _ => "发送目标",
        };
        let additional_dirs_for_call: Vec<String> = if target_session.is_none() {
            self.additional_directories
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect()
        } else {
            Vec::new()
        };
        let text_for_clear = text;
        self.sending = true;
        self.status_notice = None;
        cx.spawn_in(window, async move |this, cx| {
            let text_for_call = text_for_clear.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    match action {
                        VisibleSlashCommand::Compact => {
                            let session_id = target_session
                                .ok_or_else(|| "缺少会话，无法压缩上下文。".to_owned())?;
                            client.compact_session(&session_id)?;
                            Ok::<_, String>(None)
                        }
                        VisibleSlashCommand::SelectionSide { text } => {
                            let session_id =
                                target_session.ok_or_else(|| "缺少父会话。".to_owned())?;
                            let prompt = text.trim();
                            let child = client.create_selection_side_session(
                                &session_id,
                                (!prompt.is_empty()).then_some(prompt),
                            )?;
                            Ok(Some(child))
                        }
                        VisibleSlashCommand::ResumeGoal => {
                            let session_id =
                                target_session.ok_or_else(|| "缺少会话。".to_owned())?;
                            client.resume_goal(&session_id, base_revision)?;
                            Ok(None)
                        }
                        VisibleSlashCommand::SendGoal {
                            objective,
                            display_text,
                        } => {
                            if let Some(session_id) = target_session {
                                client.send_goal_command(
                                    &session_id,
                                    &objective,
                                    &display_text,
                                    held_queue_disposition.as_deref(),
                                    expected_held_queue_ids.as_deref(),
                                )?;
                                Ok(None)
                            } else {
                                let session_id = client
                                    .create_empty_session(&workspace, &additional_dirs_for_call)?;
                                if let Err(error) = client.send_goal_command(
                                    &session_id,
                                    &objective,
                                    &display_text,
                                    held_queue_disposition.as_deref(),
                                    expected_held_queue_ids.as_deref(),
                                ) {
                                    let _ = client.delete_session(&session_id);
                                    return Err(error);
                                }
                                Ok(Some(session_id))
                            }
                        }
                        VisibleSlashCommand::EmptyGoal
                        | VisibleSlashCommand::UnsupportedGoal { .. } => Ok(None),
                    }
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity
                    .update_in(cx, |app, window, cx| {
                        if app.kernel_generation != generation {
                            return;
                        }
                        app.sending = false;
                        match result {
                            Ok(created_session) => {
                                let current = app.composer.read(cx).value().trim().to_string();
                                if current == text_for_call {
                                    app.composer.update(cx, |state, cx| {
                                        state.set_value("", window, cx);
                                    });
                                }
                                app.status_notice = None;
                                app.held_queue_confirm = None;
                                if let Some(session_id) = created_session {
                                    app.activate_session(session_id, cx);
                                }
                            }
                            Err(error) => {
                                app.status_notice = Some(format!("{failure_prefix}失败：{error}"));
                            }
                        }
                        cx.notify();
                    })
                    .ok();
            }
        })
        .detach();
        cx.notify();
    }

    fn attach_files(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择要附加的文件".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| match result {
                Ok(Ok(Some(paths))) => {
                    let mut changed = false;
                    for path in paths {
                        let attachment = PendingAttachment::from_path(path);
                        if !app
                            .attachments
                            .iter()
                            .any(|existing| existing.path == attachment.path)
                        {
                            app.attachments.push(attachment);
                            changed = true;
                        }
                    }
                    if changed {
                        app.status_notice = None;
                        cx.notify();
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => {
                    app.status_notice = Some(format!("打开文件选择器失败：{error}"));
                    cx.notify();
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    fn paste_clipboard_attachments(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            self.status_notice = Some("无法读取剪贴板。".to_owned());
            cx.notify();
            return;
        };
        let mut added = 0usize;
        let mut failed = 0usize;
        for (index, entry) in item.entries().iter().enumerate() {
            match entry {
                ClipboardEntry::Image(image) => {
                    let extension = match image.format {
                        gpui_kit::ImageFormat::Png | gpui_kit::ImageFormat::Pnm => "png",
                        gpui_kit::ImageFormat::Jpeg => "jpg",
                        gpui_kit::ImageFormat::Webp => "webp",
                        gpui_kit::ImageFormat::Gif => "gif",
                        gpui_kit::ImageFormat::Svg => "svg",
                        gpui_kit::ImageFormat::Bmp => "bmp",
                        gpui_kit::ImageFormat::Tiff => "tiff",
                        gpui_kit::ImageFormat::Ico => "ico",
                    };
                    let dir = std::env::temp_dir().join("nibi-gpui-clipboard");
                    if std::fs::create_dir_all(&dir).is_err() {
                        failed += 1;
                        continue;
                    }
                    let path = dir.join(format!("pasted-{}-{index}.{extension}", now_millis()));
                    if std::fs::write(&path, &image.bytes).is_err() {
                        failed += 1;
                        continue;
                    }
                    self.push_pending_attachment(path);
                    added += 1;
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    for path in &paths.0 {
                        let path = std::path::absolute(path).unwrap_or_else(|_| path.clone());
                        if path.is_file() {
                            self.push_pending_attachment(path);
                            added += 1;
                        }
                    }
                }
                ClipboardEntry::String(_) => {}
            }
        }
        if added > 0 {
            self.status_notice = None;
        } else if failed > 0 {
            self.status_notice = Some("粘贴剪贴板图片失败。".to_owned());
        } else {
            self.status_notice = Some("剪贴板里没有可粘贴的图片或文件。".to_owned());
        }
        cx.notify();
    }

    fn push_pending_attachment(&mut self, path: PathBuf) {
        let attachment = PendingAttachment::from_path(path);
        if !self
            .attachments
            .iter()
            .any(|existing| existing.path == attachment.path)
        {
            self.attachments.push(attachment);
        }
    }

    fn attach_directories(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("选择附加工作目录".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| match result {
                Ok(Ok(Some(paths))) => {
                    let mut changed = false;
                    let mut skipped = false;
                    for path in paths {
                        let path = std::fs::canonicalize(&path).unwrap_or(path);
                        if path.starts_with(&app.workspace) {
                            skipped = true;
                            continue;
                        }
                        if app.additional_directories.contains(&path) {
                            continue;
                        }
                        if app.additional_directories.len() >= 256 {
                            app.status_notice = Some("附加目录最多 256 个。".to_owned());
                            break;
                        }
                        app.additional_directories.push(path);
                        changed = true;
                    }
                    if changed {
                        app.status_notice = None;
                    } else if skipped {
                        app.status_notice =
                            Some("已忽略工作区内的目录（无需重复添加）。".to_owned());
                    }
                    cx.notify();
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => {
                    app.status_notice = Some(format!("打开目录选择器失败：{error}"));
                    cx.notify();
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    fn clear_pending_quotes(&mut self) {
        self.pending_quotes.clear();
        self.quote_comment_index = None;
    }

    fn sync_quote_comment(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.quote_comment_index else {
            return;
        };
        let Some(quote) = self.pending_quotes.get_mut(index) else {
            return;
        };
        let comment = self.quote_comment_input.read(cx).value().trim().to_owned();
        quote.comment = truncate_chars(&comment, 2000);
    }

    fn quote_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = truncate_chars(self.conversation.read(cx).selected_text().trim(), 8000);
        if selected.is_empty() {
            self.status_notice = Some("请先在会话中选中要引用的文字。".to_owned());
            cx.notify();
            return;
        }
        self.sync_quote_comment(cx);
        self.pending_quotes.push(PendingQuote {
            text: selected,
            comment: String::new(),
        });
        self.quote_comment_index = Some(self.pending_quotes.len() - 1);
        self.quote_comment_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.conversation
            .update(cx, |view, cx| view.clear_selection(cx));
        self.status_notice = None;
        cx.notify();
    }

    fn select_quote_comment(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.pending_quotes.len() {
            return;
        }
        self.sync_quote_comment(cx);
        self.quote_comment_index = Some(index);
        let comment = self.pending_quotes[index].comment.clone();
        self.quote_comment_input
            .update(cx, |state, cx| state.set_value(comment, window, cx));
        cx.notify();
    }

    fn remove_pending_quote(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.pending_quotes.len() {
            return;
        }
        self.sync_quote_comment(cx);
        self.pending_quotes.remove(index);
        match self.quote_comment_index {
            Some(current) if current == index => {
                self.quote_comment_index = None;
            }
            Some(current) if current > index => {
                self.quote_comment_index = Some(current - 1);
            }
            _ => {}
        }
        cx.notify();
    }

    fn maybe_load_mention_catalog(&mut self, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
        if mentions::find_mention_trigger(&text).is_none() {
            return;
        }
        let key = mention_catalog_key(
            &self.workspace,
            if self.draft_mode {
                None
            } else {
                self.selected_session.as_deref()
            },
            self.kernel_generation,
        );
        if self.mention_catalog_key.as_deref() == Some(key.as_str())
            || self.mention_catalog_loading.as_deref() == Some(key.as_str())
        {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let workspace = self.workspace.clone();
        let session_id = if self.draft_mode {
            None
        } else {
            self.selected_session.clone()
        };
        self.mention_catalog_loading = Some(key.clone());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let plugins = match session_id.as_deref() {
                        Some(id) => client
                            .plugin_reference_catalog(&workspace, Some(id))
                            .or_else(|_| client.plugin_reference_catalog(&workspace, None)),
                        None => client.plugin_reference_catalog(&workspace, None),
                    };
                    let files = crate::files::list_workspace_files(&workspace, 1500);
                    (plugins, files)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.mention_catalog_loading.as_deref() == Some(key.as_str()) {
                        app.mention_catalog_loading = None;
                    }
                    app.mention_catalog_key = Some(key);
                    let (plugins, files) = result;
                    app.mention_files = files;
                    match plugins {
                        Ok(value) => {
                            app.mention_plugin_catalog = parse_plugins(&value);
                            app.mention_catalog_error = None;
                        }
                        Err(error) => {
                            app.mention_plugin_catalog.clear();
                            app.mention_catalog_error = Some(format!("读取引用目录失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn apply_mention(&mut self, canonical: String, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
        let Some(trigger) = mentions::find_mention_trigger(&text) else {
            return;
        };
        let (next, cursor) = mentions::apply_mention(&text, &trigger, &canonical);
        self.composer.update(cx, |state, cx| {
            state.set_value(next, window, cx);
            state.set_selected_range(cursor..cursor, cx);
        });
        let handle = self.composer.read(cx).focus_handle(cx);
        handle.focus(window, cx);
        self.status_notice = None;
        cx.notify();
    }

    fn send_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        let edit_target = self.editing_query.clone();
        let queue_edit_id = self.editing_queue_item.clone();
        let is_queue_edit = queue_edit_id.is_some();
        let has_original_edit_attachments = edit_target
            .as_ref()
            .is_some_and(|target| !target.attachments.is_empty());
        if (text.is_empty()
            && self.attachments.is_empty()
            && !has_original_edit_attachments
            && !is_queue_edit
            && self
                .conversation_state
                .pending_shared_context_id()
                .is_none())
            || self.sending
        {
            return;
        }
        if self.held_queue_confirm.is_some() {
            return;
        }
        if self.selected_session.is_some()
            && !self.draft_mode
            && edit_target.is_none()
            && queue_edit_id.is_none()
            && self.conversation_state.input_routing_mode() == "choice"
        {
            let slash_action = if self.attachments.is_empty()
                && self
                    .conversation_state
                    .pending_shared_context_id()
                    .is_none()
            {
                parse_visible_slash_command(&text, false)
            } else {
                None
            };
            let needs_confirmation = match slash_action {
                None | Some(VisibleSlashCommand::SendGoal { .. }) => true,
                Some(_) => false,
            };
            if needs_confirmation {
                self.held_queue_confirm = Some(self.conversation_state.queue_item_ids());
                cx.notify();
                return;
            }
        }
        self.submit_message(None, None, window, cx);
    }

    fn submit_message(
        &mut self,
        held_queue_disposition: Option<String>,
        expected_held_queue_ids: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.composer.read(cx).value().trim().to_string();
        let edit_target = self.editing_query.clone();
        let queue_edit_id = self.editing_queue_item.clone();
        let is_queue_edit = queue_edit_id.is_some();
        let has_original_edit_attachments = edit_target
            .as_ref()
            .is_some_and(|target| !target.attachments.is_empty());
        if (text.is_empty()
            && self.attachments.is_empty()
            && !has_original_edit_attachments
            && !is_queue_edit
            && self
                .conversation_state
                .pending_shared_context_id()
                .is_none())
            || self.sending
        {
            return;
        }
        if edit_target.is_none()
            && queue_edit_id.is_none()
            && self.attachments.is_empty()
            && self
                .conversation_state
                .pending_shared_context_id()
                .is_none()
            && let Some(action) = parse_visible_slash_command(&text, false)
        {
            self.dispatch_visible_slash_command(
                text,
                action,
                held_queue_disposition,
                expected_held_queue_ids,
                window,
                cx,
            );
            return;
        }
        let target_session = self.selected_session.clone();
        if target_session.is_none() && !self.draft_mode {
            self.status_notice = Some("请先选择一个会话，或新建任务。".to_owned());
            cx.notify();
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        if !matches!(self.kernel_status, KernelStatus::Ready) {
            self.status_notice = Some("Rust 内核尚未就绪。".to_owned());
            cx.notify();
            return;
        }
        if is_queue_edit {
            if text.is_empty() {
                self.status_notice = Some("队列项内容不能为空。".to_owned());
                cx.notify();
                return;
            }
            if !self.attachments.is_empty() {
                self.status_notice = Some("编辑队列项不支持更改附件。".to_owned());
                cx.notify();
                return;
            }
        }
        if edit_target.is_some()
            && self
                .conversation_state
                .log_epoch
                .as_deref()
                .unwrap_or_default()
                .is_empty()
        {
            self.status_notice = Some("会话日志代际未知，请刷新后再编辑。".to_owned());
            cx.notify();
            return;
        }

        let generation = self.kernel_generation;
        let base_revision = self.conversation_state.revision;
        let base_log_epoch = self
            .conversation_state
            .log_epoch
            .clone()
            .unwrap_or_default();
        let is_user_edit = edit_target.is_some();
        let is_edit = is_user_edit || is_queue_edit;
        self.sending = true;
        self.status_notice = None;
        let text_for_clear = text.clone();
        let mut attachment_refs: Vec<Value> = edit_target
            .as_ref()
            .map(|target| target.attachments.clone())
            .unwrap_or_default();
        for pending in &self.attachments {
            let value = pending.to_ref();
            if !attachment_refs
                .iter()
                .any(|existing| existing["ref"] == value["ref"])
            {
                attachment_refs.push(value);
            }
        }
        let workspace = self.workspace.clone();
        let shared_context_id = self
            .conversation_state
            .pending_shared_context_id()
            .map(str::to_owned);
        let held_disposition_for_call = held_queue_disposition.clone();
        let expected_ids_for_call = expected_held_queue_ids.clone();
        let editor_id_for_call = self.editor_id.clone();
        let draft_model = if target_session.is_none() {
            self.draft_model.as_ref().map(|option| {
                (
                    option.provider.clone(),
                    option.model.clone(),
                    default_thought_for(&option.thought_levels, "medium"),
                )
            })
        } else {
            None
        };
        let additional_dirs_for_call: Vec<String> = if target_session.is_none() {
            self.additional_directories
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect()
        } else {
            Vec::new()
        };
        self.sync_quote_comment(cx);
        let quotes_for_call: Vec<Value> =
            if target_session.is_some() && edit_target.is_none() && queue_edit_id.is_none() {
                self.pending_quotes
                    .iter()
                    .map(PendingQuote::to_ref)
                    .collect()
            } else {
                Vec::new()
            };
        cx.spawn_in(window, async move |this, cx| {
            let text_for_call = text;
            let workspace_for_call = workspace;
            let result = cx
                .background_executor()
                .spawn(async move {
                    match (queue_edit_id, edit_target, target_session) {
                        (Some(queue_item_id), _, Some(session_id)) => client
                            .edit_queue_item(
                                &session_id,
                                &queue_item_id,
                                &text_for_call,
                                &editor_id_for_call,
                            )
                            .map(|_| None),
                        (Some(_), _, None) => Err("编辑队列项缺少会话".to_owned()),
                        (None, Some(target), Some(session_id)) => client
                            .edit_user_query(
                                &session_id,
                                (target.row_id, target.entity_id.as_str()),
                                &text_for_call,
                                &attachment_refs,
                                base_revision,
                                &base_log_epoch,
                            )
                            .map(|_| None),
                        (None, Some(_), None) => Err("编辑重发缺少会话".to_owned()),
                        (None, None, Some(session_id)) => client
                            .send_text(
                                &session_id,
                                &text_for_call,
                                &attachment_refs,
                                SendTextExtras {
                                    shared_context_id: shared_context_id.as_deref(),
                                    held_queue_disposition: held_disposition_for_call.as_deref(),
                                    expected_held_queue_item_ids: expected_ids_for_call.as_deref(),
                                    conversation_quotes: &quotes_for_call,
                                },
                            )
                            .map(|_| None),
                        (None, None, None) => {
                            let selection =
                                draft_model.as_ref().map(|(provider, model, thought)| {
                                    (provider.as_str(), model.as_str(), thought.as_str())
                                });
                            client
                                .create_session(
                                    &workspace_for_call,
                                    &text_for_call,
                                    selection,
                                    &attachment_refs,
                                    &additional_dirs_for_call,
                                )
                                .map(Some)
                        }
                    }
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.sending = false;
                    match result {
                        Ok(created_session) => {
                            let current = app.composer.read(cx).value().trim().to_string();
                            if current == text_for_clear {
                                app.composer
                                    .update(cx, |state, cx| state.set_value("", window, cx));
                            }
                            app.status_notice = None;
                            app.held_queue_confirm = None;
                            app.attachments.clear();
                            app.clear_pending_quotes();
                            app.quote_comment_input
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            if is_edit {
                                app.editing_query = None;
                                app.editing_queue_item = None;
                            }
                            if let Some(session_id) = created_session {
                                let title = session_title_from_input(&text_for_clear);
                                if !app.sessions.iter().any(|session| session.id == session_id) {
                                    app.sessions.insert(
                                        0,
                                        SessionSummary {
                                            id: session_id.clone(),
                                            title,
                                            phase: "running".to_owned(),
                                            pending_kind: None,
                                            pending_tool: None,
                                            last_activity_at: now_millis(),
                                        },
                                    );
                                }
                                app.activate_session(session_id, cx);
                            }
                        }
                        Err(error) => {
                            let prefix = if is_queue_edit {
                                "保存队列修改失败"
                            } else if is_user_edit {
                                "编辑重发失败"
                            } else {
                                "发送失败"
                            };
                            app.status_notice = Some(format!("{prefix}：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn discard_pending_shared_context(&mut self, cx: &mut Context<Self>) {
        if self.shared_context_busy {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(shared) = self
            .conversation_state
            .shared_context_import
            .clone()
            .filter(|state| state.is_pending())
        else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.shared_context_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.shared_context_busy = true;
        self.shared_context_error = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let context_for_call = shared.context_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client
                        .discard_shared_context(&session_for_call, &context_for_call)
                        .map(|_| ())
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session.as_deref() != Some(session_id.as_str())
                    {
                        return;
                    }
                    app.shared_context_busy = false;
                    match result {
                        Ok(()) => {
                            if let Some(current) =
                                app.conversation_state.shared_context_import.as_mut()
                                && current.context_id == shared.context_id
                            {
                                current.status = "discarded".to_owned();
                            }
                            app.shared_context_error = None;
                        }
                        Err(error) => {
                            app.shared_context_error = Some(format!("忽略共享上下文失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}

#[derive(Debug, Clone)]
struct PendingAttachment {
    path: PathBuf,
    name: String,
    mime: String,
    bytes: u64,
}

impl PendingAttachment {
    fn from_path(path: PathBuf) -> Self {
        let path = std::path::absolute(&path).unwrap_or(path);
        let bytes = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
            .unwrap_or_else(|| path.display().to_string());
        let mime = guess_mime(&path).to_owned();
        Self {
            path,
            name,
            mime,
            bytes,
        }
    }

    fn to_ref(&self) -> Value {
        json!({
            "ref": self.path.to_string_lossy(),
            "fileName": self.name,
            "mime": self.mime,
            "bytes": self.bytes,
        })
    }

    fn display_label(&self) -> String {
        format!("{} · {}", self.name, format_bytes(self.bytes))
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

impl Render for NibiDesktopApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.theme.palette();
        let theme_tooltip = format!("切换主题：{}", self.theme.label());
        let render_now = now_millis();
        let sidebar_collapsed = self.sidebar_collapsed;
        let draft_mode = self.draft_mode;
        let selected_title = if draft_mode {
            "新任务".to_owned()
        } else {
            self.selected_session
                .as_ref()
                .and_then(|id| self.sessions.iter().find(|session| &session.id == id))
                .map(|session| session.title.clone())
                .unwrap_or_else(|| "未选择会话".to_owned())
        };
        let delete_title = selected_title.clone();
        let status_notice = self.status_notice.clone();
        let sending = self.sending;
        let stopping = self.stopping;
        let deleting = self.deleting;
        let loading_older = self.loading_older;
        let has_older_rows = self.conversation_state.has_older_rows();
        let editing_query_active = self.editing_query.is_some();
        let editing_queue_active = self.editing_queue_item.is_some();
        let editing_composer_active = editing_query_active || editing_queue_active;
        let rename_mode = self.rename_mode;
        let delete_confirm = self.delete_confirm;
        let show_session_actions = self.selected_session.is_some() && !draft_mode;
        let can_edit_session = show_session_actions && !deleting && !self.config_busy;
        let can_delete_session = can_edit_session && !sending && !stopping;
        let selected_archived = show_session_actions
            && self
                .selected_session
                .as_deref()
                .is_some_and(|id| self.task_index.is_archived(id));
        let selected_pinned = show_session_actions
            && self
                .selected_session
                .as_deref()
                .is_some_and(|id| self.task_index.is_pinned(id));
        let deletion_panel: Option<AnyElement> = if self.deletion_loading
            || self.deletion_preview.is_some()
            || self.deletion_error.is_some()
        {
            let mut rows: Vec<AnyElement> = Vec::new();
            if self.deletion_loading {
                rows.push(
                    div()
                        .text_size(px(12.))
                        .child("正在预检永久删除…")
                        .into_any_element(),
                );
            }
            if let Some(error) = self.deletion_error.clone() {
                rows.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(preview) = self.deletion_preview.clone() {
                let title = if preview.session_id.is_empty() {
                    delete_title.clone()
                } else {
                    preview.session_id.clone()
                };
                rows.push(
                    div()
                        .font_bold()
                        .text_size(px(12.))
                        .child(format!("永久删除预检 · {title}"))
                        .into_any_element(),
                );
                if let Some(label) = preview.blocked_label() {
                    rows.push(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(palette.error))
                            .child(format!("无法删除：{label}"))
                            .into_any_element(),
                    );
                }
                if preview.incomplete {
                    rows.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("上次删除未完成，将继续完成删除。")
                            .into_any_element(),
                    );
                }
                if preview.completed {
                    rows.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("删除已完成。")
                            .into_any_element(),
                    );
                }
                rows.push(
                    div()
                        .text_size(px(12.))
                        .child(format!(
                            "会话 {} 个（含分支 {} 个）· 删除文件 {} 个 · 保留附件引用 {} 个",
                            preview.session_ids.len(),
                            preview.forks.len(),
                            preview.deleted_files,
                            preview.retained_artifacts.len()
                        ))
                        .into_any_element(),
                );
                for fork in preview.forks.iter().take(5) {
                    rows.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("分支 · {} · {}", fork.title, fork.session_id))
                            .into_any_element(),
                    );
                }
                for retained in preview.retained_artifacts.iter().take(5) {
                    let referrers: Vec<String> = retained
                        .referrers
                        .iter()
                        .map(|referrer| referrer.title.clone())
                        .collect();
                    rows.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!(
                                "保留附件 · {}（引用方 {}）",
                                if retained.file_name.is_empty() {
                                    &retained.artifact_id
                                } else {
                                    &retained.file_name
                                },
                                if referrers.is_empty() {
                                    "无".to_owned()
                                } else {
                                    referrers.join("、")
                                }
                            ))
                            .into_any_element(),
                    );
                }
                let busy = self.deletion_busy;
                let can_execute = preview.can_execute() && !busy;
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("deletion-cancel")
                                .secondary()
                                .compact()
                                .label("取消")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_deletion_state();
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("deletion-refresh")
                                .ghost()
                                .compact()
                                .label("重新预检")
                                .disabled(busy || self.deletion_loading)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.preview_session_deletion(cx);
                                })),
                        )
                        .child(
                            Button::new("deletion-execute")
                                .secondary()
                                .compact()
                                .label(if busy {
                                    "删除中…"
                                } else {
                                    "确认永久删除"
                                })
                                .disabled(!can_execute)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.execute_permanent_deletion(cx);
                                })),
                        )
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .px_5()
                    .py_3()
                    .bg(rgb(palette.error_bg))
                    .border_b_1()
                    .border_color(rgb(palette.border))
                    .children(rows)
                    .into_any_element(),
            )
        } else {
            None
        };
        let restarting = self.restarting;
        let restart_confirm = self.restart_confirm;
        let can_restart_session = can_edit_session && !sending && !stopping && !restarting;
        let can_edit_query = can_edit_session
            && !sending
            && !stopping
            && !self.conversation_state.can_stop()
            && self.conversation_state.latest_user_query().is_some();
        let forking = self.forking;
        let can_fork = can_edit_session
            && !sending
            && !stopping
            && !forking
            && self.conversation_state.latest_assistant_target().is_some();
        let selected_quote_ready = show_session_actions
            && self.editing_query.is_none()
            && self.editing_queue_item.is_none()
            && !self.conversation.read(cx).selected_text().trim().is_empty();
        let can_quote_selection = can_edit_session && !sending && !stopping && selected_quote_ready;
        let latest_reply = if show_session_actions {
            self.conversation_state.latest_assistant_text()
        } else {
            None
        };
        let latest_reply_for_copy = latest_reply.clone();
        let can_copy_reply = can_edit_session && !sending && latest_reply.is_some();
        let retrying_turn = self.retrying_turn;
        let retry_confirm = self.retry_confirm;
        let can_retry_turn = can_edit_session
            && !sending
            && !stopping
            && !retrying_turn
            && !forking
            && !self.conversation_state.can_stop()
            && self.conversation_state.latest_assistant_target().is_some();
        let feedback_target = if show_session_actions {
            self.conversation_state.latest_assistant_feedback_target()
        } else {
            None
        };
        let has_feedback_target = feedback_target.is_some();
        let feedback_current = feedback_target.and_then(|(_, feedback)| feedback);
        let feedback_busy = self.feedback_busy;
        let can_feedback = can_edit_session
            && !sending
            && !stopping
            && !feedback_busy
            && !self.conversation_state.can_stop()
            && has_feedback_target;
        let can_stop =
            self.selected_session.is_some() && self.conversation_state.can_stop() && !stopping;
        let can_send = matches!(self.kernel_status, KernelStatus::Ready)
            && (self.selected_session.is_some() || draft_mode)
            && !sending
            && !stopping;
        let kernel_failed = matches!(self.kernel_status, KernelStatus::Error(_));

        let (dot_color, status_text) = match &self.kernel_status {
            KernelStatus::Starting => (palette.brand, "正在连接 Rust 内核…".to_owned()),
            KernelStatus::Error(reason) => (palette.error, format!("内核未连接：{reason}")),
            KernelStatus::Ready => {
                if draft_mode {
                    (palette.brand, "新任务 · 草稿".to_owned())
                } else if self.selected_session.is_some() {
                    let color = if self.conversation_state.phase == "running" {
                        palette.brand
                    } else {
                        palette.success
                    };
                    (
                        color,
                        format!("{} · GPUI 原生壳", self.conversation_state.phase_label()),
                    )
                } else {
                    (palette.success, "GPUI 原生壳 · 无会话".to_owned())
                }
            }
        };
        let kernel_footer = match &self.kernel_status {
            KernelStatus::Starting => "Rust 内核 · 连接中",
            KernelStatus::Ready => "Rust 内核 · 已连接",
            KernelStatus::Error(_) => "Rust 内核 · 未连接",
        };
        let workspace_name = self
            .workspace
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("本地工作区")
            .to_owned();

        let config_controls_enabled = self.selected_session.is_some()
            && !draft_mode
            && !self.config_busy
            && !sending
            && !stopping;
        let thought_controls_enabled =
            config_controls_enabled && self.conversation_state.can_switch_model_config();
        let followup_controls_enabled =
            config_controls_enabled && self.conversation_state.can_set_followup_mode();
        let model_picker_enabled = matches!(self.kernel_status, KernelStatus::Ready)
            && (self.selected_session.is_some() || draft_mode)
            && (draft_mode || self.conversation_state.can_switch_model_config())
            && !self.config_busy
            && !sending
            && !stopping;
        let can_compact_session =
            can_edit_session && !sending && !stopping && self.conversation_state.can_compact();
        let goal_action: Option<(&'static str, &'static str, bool)> =
            match self.conversation_state.goal_status() {
                Some("active") => Some((
                    "pause-goal",
                    "暂停目标",
                    self.conversation_state.can_pause_goal(),
                )),
                Some("paused") => Some((
                    "resume-goal",
                    "恢复目标",
                    self.conversation_state.can_resume_goal(),
                )),
                _ => None,
            };
        let model_label = if draft_mode {
            self.draft_model
                .as_ref()
                .map(|option| format!("{}/{}", option.provider, option.model))
                .unwrap_or_else(|| "跟随默认模型".to_owned())
        } else {
            self.conversation_state.model_label()
        };
        let current_provider = if draft_mode {
            self.draft_model
                .as_ref()
                .map(|option| option.provider.clone())
                .unwrap_or_default()
        } else {
            self.conversation_state.provider().to_owned()
        };
        let current_model = if draft_mode {
            self.draft_model
                .as_ref()
                .map(|option| option.model.clone())
                .unwrap_or_default()
        } else {
            self.conversation_state.model().to_owned()
        };
        let model_picker_panel: Option<AnyElement> = if self.model_menu_open {
            let model_query = self.model_search.read(cx).value().trim().to_lowercase();
            let mut rows: Vec<AnyElement> = Vec::new();
            let mut last_provider: Option<String> = None;
            for (index, option) in self.models.iter().enumerate() {
                if !model_query.is_empty()
                    && !option.model.to_lowercase().contains(model_query.as_str())
                    && !option
                        .provider_name
                        .to_lowercase()
                        .contains(model_query.as_str())
                    && !option
                        .provider
                        .to_lowercase()
                        .contains(model_query.as_str())
                {
                    continue;
                }
                if last_provider.as_deref() != Some(option.provider.as_str()) {
                    rows.push(
                        div()
                            .px_1()
                            .pt_1()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(option.provider_name.clone())
                            .into_any_element(),
                    );
                    last_provider = Some(option.provider.clone());
                }
                let active = option.provider == current_provider && option.model == current_model;
                let label = if active {
                    format!("✓ {}", option.model)
                } else {
                    option.model.clone()
                };
                let option_for_click = option.clone();
                let button = Button::new(format!("model-option-{index}"))
                    .compact()
                    .label(label);
                let button = if active {
                    button
                        .secondary()
                        .bg(rgb(palette.accent))
                        .text_color(rgb(palette.ink))
                } else {
                    button.ghost()
                };
                rows.push(
                    div()
                        .child(button.on_click(cx.listener(move |this, _, _, cx| {
                            this.select_model(option_for_click.clone(), cx);
                        })))
                        .into_any_element(),
                );
            }
            if rows.is_empty() {
                rows.push(
                    div()
                        .px_1()
                        .text_size(px(12.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if self.models.is_empty() {
                            "未找到已配置的模型（provider_config.json）"
                        } else {
                            "没有匹配的模型。"
                        })
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.card))
                            .px_2()
                            .py_1()
                            .child(
                                Textarea::new(&self.model_search)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(30.)),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("model-picker-list")
                            .max_h(px(240.))
                            .overflow_y_scroll()
                            .gap_1()
                            .children(rows),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let attachment_chips: Vec<AnyElement> = self
            .attachments
            .iter()
            .enumerate()
            .map(|(index, attachment)| {
                let remove_id = format!("remove-attachment-{index}");
                h_flex()
                    .gap_1()
                    .items_center()
                    .px_2()
                    .py_1()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .child(
                        div()
                            .max_w(px(260.))
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(px(11.))
                            .child(attachment.display_label()),
                    )
                    .child(
                        Button::new(remove_id)
                            .ghost()
                            .compact()
                            .label("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if index < this.attachments.len() {
                                    this.attachments.remove(index);
                                    cx.notify();
                                }
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let additional_directory_chips: Vec<AnyElement> = self
            .additional_directories
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let remove_id = format!("remove-additional-dir-{index}");
                let label = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| path.display().to_string());
                h_flex()
                    .gap_1()
                    .items_center()
                    .px_2()
                    .py_1()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        div()
                            .max_w(px(260.))
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(px(11.))
                            .child(format!("目录 · {label}")),
                    )
                    .child(
                        Button::new(remove_id)
                            .ghost()
                            .compact()
                            .label("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if index < this.additional_directories.len() {
                                    this.additional_directories.remove(index);
                                    cx.notify();
                                }
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let quote_chips: Vec<AnyElement> = self
            .pending_quotes
            .iter()
            .enumerate()
            .map(|(index, quote)| {
                let active = self.quote_comment_index == Some(index);
                let comment = if quote.comment.is_empty() {
                    String::new()
                } else {
                    format!(" · 批注：{}", truncate_chars(&quote.comment, 32))
                };
                h_flex()
                    .gap_1()
                    .items_center()
                    .px_2()
                    .py_1()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .child(
                        div()
                            .max_w(px(360.))
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(px(11.))
                            .child(format!("“{}”{comment}", quote.preview())),
                    )
                    .child(
                        Button::new(format!("quote-comment-{index}"))
                            .ghost()
                            .compact()
                            .label(if active { "批注中" } else { "批注" })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_quote_comment(index, window, cx);
                            })),
                    )
                    .child(
                        Button::new(format!("remove-quote-{index}"))
                            .ghost()
                            .compact()
                            .label("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_pending_quote(index, cx);
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let quote_comment_editor: Option<AnyElement> = if self.quote_comment_index.is_some() {
            Some(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("引用批注（可选）"),
                    )
                    .child(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.card))
                            .px_2()
                            .py_1()
                            .child(
                                Textarea::new(&self.quote_comment_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(44.)),
                            ),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let thought_levels = self.conversation_state.thought_levels();
        let current_thought = self.conversation_state.thought().to_owned();
        let current_mode = self.conversation_state.collaboration_mode();
        let current_followup = self.conversation_state.followup_mode().to_owned();
        let usage_label = self.conversation_state.context_usage_label();
        let goal_label = self.conversation_state.goal_label();
        let plan_label = self.conversation_state.plan_progress_label();
        let goal_panel: Option<AnyElement> = self.conversation_state.goal_summary().map(|goal| {
            let mut meta = format!("目标 · {}", goal.status_label);
            if goal.iteration > 0 {
                meta.push_str(&format!(" · 第 {} 轮", goal.iteration));
            }
            if goal.time_used_seconds > 0 {
                meta.push_str(&format!(
                    " · 用时 {}",
                    format_elapsed(goal.time_used_seconds)
                ));
            }
            v_flex()
                .gap_1()
                .p_2()
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(meta),
                )
                .child(div().text_size(px(12.)).child(goal.objective))
                .into_any_element()
        });
        let plan_items = self.conversation_state.plan_items();
        let plan_panel: Option<AnyElement> = if plan_items.is_empty() {
            None
        } else {
            let completed = plan_items
                .iter()
                .filter(|item| item.status == "completed")
                .count();
            let rows: Vec<AnyElement> = plan_items
                .iter()
                .map(|item| {
                    let color = match item.status.as_str() {
                        "completed" => palette.success,
                        "inProgress" => palette.brand,
                        _ => palette.ink_subtle,
                    };
                    h_flex()
                        .gap_2()
                        .items_start()
                        .child(
                            div()
                                .w(px(44.))
                                .flex_shrink_0()
                                .text_size(px(11.))
                                .text_color(rgb(color))
                                .child(item.status_label().to_owned()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .child(item.content.clone()),
                        )
                        .into_any_element()
                })
                .collect();
            Some(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("计划 · {completed}/{}", plan_items.len())),
                    )
                    .children(rows)
                    .into_any_element(),
            )
        };
        let queued_items = self.conversation_state.queued_items();
        let auto_drain = self.conversation_state.auto_drain_enabled();
        let queue_panel: Option<AnyElement> = if queued_items.is_empty() {
            None
        } else {
            let mut rows: Vec<AnyElement> = Vec::new();
            for (index, (queue_item_id, text)) in queued_items.iter().enumerate() {
                let send_id = queue_item_id.clone();
                let delete_id = queue_item_id.clone();
                let edit_id = queue_item_id.clone();
                let up_id = queue_item_id.clone();
                let up_before = if index > 0 {
                    Some(queued_items[index - 1].0.clone())
                } else {
                    None
                };
                let down_id = queue_item_id.clone();
                let down_before = if index + 2 < queued_items.len() {
                    Some(queued_items[index + 2].0.clone())
                } else {
                    None
                };
                let can_move_up = index > 0;
                let can_move_down = index + 1 < queued_items.len();
                let lock = self.conversation_state.queue_item_edit_lock(queue_item_id);
                let locked_by_self = lock
                    .as_ref()
                    .is_some_and(|lock| lock.editor_id == self.editor_id)
                    || (lock.is_none()
                        && self.editing_queue_item.as_deref() == Some(queue_item_id.as_str()));
                let locked_by_other = lock
                    .as_ref()
                    .is_some_and(|lock| lock.editor_id != self.editor_id);
                let locked = locked_by_self || locked_by_other;
                let lock_suffix = if locked_by_self {
                    " · 编辑中".to_owned()
                } else if let Some(lock) = &lock {
                    format!(" · {}编辑中", lock.origin_label())
                } else {
                    String::new()
                };
                let release_id = queue_item_id.clone();
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(px(12.))
                                .child(format!("{}. {text}{lock_suffix}", index + 1)),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .items_center()
                                .child(
                                    Button::new(format!("queue-edit-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("编辑")
                                        .disabled(self.config_busy || locked_by_other)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.begin_edit_queue_item(edit_id.clone(), window, cx);
                                        })),
                                )
                                .child(
                                    Button::new(format!("queue-up-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("上移")
                                        .disabled(self.config_busy || !can_move_up || locked)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.reorder_queue_item(
                                                up_id.clone(),
                                                up_before.clone(),
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    Button::new(format!("queue-down-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("下移")
                                        .disabled(self.config_busy || !can_move_down || locked)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.reorder_queue_item(
                                                down_id.clone(),
                                                down_before.clone(),
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    Button::new(format!("queue-send-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("立即发送")
                                        .disabled(self.config_busy || locked)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.send_queued_now(send_id.clone(), cx);
                                        })),
                                )
                                .child(
                                    Button::new(format!("queue-delete-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("删除")
                                        .disabled(self.config_busy || locked)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.delete_queue_item(delete_id.clone(), cx);
                                        })),
                                )
                                .when(locked_by_other, |this| {
                                    this.child(
                                        Button::new(format!("queue-release-lock-{index}"))
                                            .ghost()
                                            .compact()
                                            .label("释放锁")
                                            .disabled(self.config_busy)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.release_queue_item_edit_lock(
                                                    release_id.clone(),
                                                    cx,
                                                );
                                            })),
                                    )
                                }),
                        )
                        .into_any_element(),
                );
            }
            let header = if auto_drain {
                format!("发送队列 · {}", queued_items.len())
            } else {
                format!("发送队列 · {} · 自动发送已暂停", queued_items.len())
            };
            Some(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(header),
                            )
                            .child(
                                Button::new("queue-toggle-drain")
                                    .ghost()
                                    .compact()
                                    .label(if auto_drain {
                                        "暂停自动发送"
                                    } else {
                                        "恢复自动发送"
                                    })
                                    .disabled(self.config_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_auto_drain(!auto_drain, cx);
                                    })),
                            ),
                    )
                    .children(rows)
                    .into_any_element(),
            )
        };
        let background_works = self.conversation_state.background_works();
        let background_panel: Option<AnyElement> = if background_works.is_empty() {
            None
        } else {
            let busy = self.config_busy;
            let mut rows: Vec<AnyElement> = Vec::new();
            for (index, work) in background_works.iter().enumerate() {
                let work_id = work.work_id.clone();
                let title = if work.title.is_empty() {
                    work.kind_label().to_owned()
                } else {
                    format!("{} · {}", work.kind_label(), work.title)
                };
                let status_color = match work.status.as_str() {
                    "running" => palette.brand,
                    "failed" => palette.error,
                    _ => palette.ink_subtle,
                };
                let status_text = if work.stalled {
                    format!("{} · 无进展", work.status_label())
                } else {
                    work.status_label().to_owned()
                };
                let showing_output = self.background_output_work_id.as_deref()
                    == Some(work.work_id.as_str())
                    && self.background_output.is_some();
                let output_work_id = work.work_id.clone();
                let row = h_flex()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(px(12.))
                            .child(format!("{}. {title}", index + 1)),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(status_color))
                                    .child(status_text),
                            )
                            .when(work.kind == "bash", |this| {
                                this.child(
                                    Button::new(format!("background-output-{index}"))
                                        .ghost()
                                        .compact()
                                        .label(if showing_output {
                                            "收起输出"
                                        } else {
                                            "输出"
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.load_background_output(output_work_id.clone(), cx);
                                        })),
                                )
                            })
                            .when(work.cancellable, |this| {
                                this.child(
                                    Button::new(format!("background-cancel-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("取消")
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.cancel_background_work(work_id.clone(), cx);
                                        })),
                                )
                            }),
                    )
                    .into_any_element();
                rows.push(row);
            }
            let mut output_rows: Vec<AnyElement> = Vec::new();
            if self.background_output_work_id.is_some() {
                if self.background_output_loading {
                    output_rows.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("正在读取后台输出…")
                            .into_any_element(),
                    );
                }
                if let Some(error) = self.background_output_error.clone() {
                    output_rows.push(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(palette.error))
                            .child(error)
                            .into_any_element(),
                    );
                }
                if let Some(view) = &self.background_output {
                    if let Some(message) = view.message() {
                        output_rows.push(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(message)
                                .into_any_element(),
                        );
                    } else {
                        let mut heading = "后台输出".to_owned();
                        if let Some(status) = view.status_label() {
                            heading = format!("{heading} · {status}");
                        }
                        if view.truncated {
                            heading = format!("{heading} · 仅显示尾部");
                        }
                        output_rows.push(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(heading)
                                .into_any_element(),
                        );
                        let output_text = if view.output.trim().is_empty() {
                            "（暂无输出）".to_owned()
                        } else {
                            view.output.clone()
                        };
                        output_rows.push(
                            div()
                                .id("background-output-scroll")
                                .max_h(px(200.))
                                .overflow_y_scroll()
                                .p_2()
                                .rounded(px(6.))
                                .bg(rgb(palette.sidebar))
                                .child(div().text_size(px(11.)).child(output_text))
                                .into_any_element(),
                        );
                        if let Some(path) = &view.output_path {
                            output_rows.push(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("输出文件：{path}"))
                                    .into_any_element(),
                            );
                        }
                    }
                }
            }
            Some(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("后台任务 · {}", background_works.len())),
                    )
                    .children(rows)
                    .children(output_rows)
                    .into_any_element(),
            )
        };
        let conversation_error = self.conversation_state.last_error();
        let api_retry_label = self.conversation_state.api_retry_label();
        let mut status_banners: Vec<AnyElement> = Vec::new();
        if let Some((message, code)) = conversation_error {
            let text = if code.is_empty() {
                format!("会话错误：{message}")
            } else {
                format!("会话错误：{message}（{code}）")
            };
            status_banners.push(
                div()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.error_bg))
                    .text_size(px(12.))
                    .text_color(rgb(palette.error))
                    .child(text)
                    .into_any_element(),
            );
        }
        if let Some(label) = api_retry_label {
            status_banners.push(
                div()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .text_size(px(12.))
                    .text_color(rgb(palette.ink))
                    .child(label)
                    .into_any_element(),
            );
        }
        if let Some(admission) =
            parse_workspace_hook_admission(&self.conversation_state.workspace_hook_admission)
            && let Some(session_id) = self.selected_session.as_deref()
        {
            let dismiss_key = admission.dismiss_key(session_id);
            if !self.hook_banner_dismissed.contains(&dismiss_key) {
                let pending_count = admission.pending_count;
                let dismiss_key_for_click = dismiss_key.clone();
                status_banners.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .p_3()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.accent))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .text_color(rgb(palette.ink))
                                .child(format!(
                                    "当前工作区有 {pending_count} 个工作区 Hook 待审核；信任后才会执行。"
                                )),
                        )
                        .child(
                            Button::new("hook-admission-review")
                                .secondary()
                                .compact()
                                .label("审核")
                                .disabled(self.hook_review_busy || self.draft_mode)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request_workspace_hook_review(cx);
                                })),
                        )
                        .child(
                            Button::new("hook-admission-dismiss")
                                .ghost()
                                .compact()
                                .label("忽略")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.hook_banner_dismissed
                                        .insert(dismiss_key_for_click.clone());
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                );
            }
        }
        if let Some(expected_ids) = self.held_queue_confirm.clone() {
            let count = expected_ids.len();
            let keep_ids = expected_ids.clone();
            let clear_ids = expected_ids;
            status_banners.push(
                h_flex()
                    .gap_2()
                    .items_center()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(rgb(palette.ink))
                            .child(format!(
                                "当前队列有 {count} 条待发送消息；新消息要如何处理？"
                            )),
                    )
                    .child(
                        Button::new("held-queue-keep")
                            .secondary()
                            .compact()
                            .label("保留队列并发送")
                            .disabled(self.sending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.held_queue_confirm = None;
                                this.submit_message(
                                    Some("keepQueueAndSend".to_owned()),
                                    Some(keep_ids.clone()),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("held-queue-clear")
                            .secondary()
                            .compact()
                            .label("清空队列并发送")
                            .disabled(self.sending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.held_queue_confirm = None;
                                this.submit_message(
                                    Some("clearQueueAndSend".to_owned()),
                                    Some(clear_ids.clone()),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("held-queue-cancel")
                            .ghost()
                            .compact()
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.held_queue_confirm = None;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        if let Some(shared) = self.conversation_state.shared_context_import.clone()
            && shared.status != "discarded"
        {
            let pending = shared.is_pending();
            let mut banner_children: Vec<AnyElement> = vec![
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_bold()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(format!("共享会话：{}", shared.title)),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(if pending {
                                format!(
                                    "状态：{} · 下一条消息将附加该共享上下文",
                                    shared.status_label()
                                )
                            } else {
                                format!("状态：{}", shared.status_label())
                            }),
                    )
                    .into_any_element(),
            ];
            if let Some(error) = self.shared_context_error.clone() {
                banner_children.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if pending {
                banner_children.push(
                    Button::new("shared-context-discard")
                        .ghost()
                        .compact()
                        .label(if self.shared_context_busy {
                            "忽略中…"
                        } else {
                            "忽略"
                        })
                        .disabled(self.shared_context_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.discard_pending_shared_context(cx);
                        }))
                        .into_any_element(),
                );
            }
            status_banners.push(
                h_flex()
                    .gap_2()
                    .items_center()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .children(banner_children)
                    .into_any_element(),
            );
        }
        let settings_panel: Option<AnyElement> = if self.settings_menu_open {
            let ask_auto = self.settings.ask_auto_resolution;
            let full_retention = self.settings.full_retention_enabled;
            let memory = self.settings.memory_enabled;
            let native_search = self.settings.native_search;
            let tool_search_label = match self.settings.tool_search_mode.as_str() {
                "auto" => "自动",
                "local" => "本地",
                _ => "关闭",
            };
            let dynamic_workflow_label = match self.settings.dynamic_workflow_mode.as_str() {
                "alwaysOn" => "始终开启",
                "onDemand" => "按需",
                _ => "关闭",
            };
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(div().font_bold().child("设置"))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        Button::new("settings-open-storage")
                                            .secondary()
                                            .compact()
                                            .label("存储清理…")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.settings_menu_open = false;
                                                if !this.storage_panel_open {
                                                    this.toggle_storage_panel(cx);
                                                } else {
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new("settings-close")
                                            .ghost()
                                            .compact()
                                            .label("收起")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.settings_menu_open = false;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("setting-auto-resolution")
                                    .secondary()
                                    .compact()
                                    .label(format!(
                                        "自动结束提问：{}",
                                        if ask_auto { "开" } else { "关" }
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_auto_resolution(cx);
                                    })),
                            )
                            .child(
                                Button::new("setting-full-retention")
                                    .secondary()
                                    .compact()
                                    .label(format!(
                                        "完整保留模型 I/O：{}",
                                        if full_retention { "开" } else { "关" }
                                    ))
                                    .tooltip("完整保留模型输入输出日志，便于排查问题，占用更多磁盘")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_full_retention(cx);
                                    })),
                            )
                            .child(
                                Button::new("setting-memory")
                                    .secondary()
                                    .compact()
                                    .label(format!(
                                        "记忆开关：{}",
                                        if memory { "开" } else { "关" }
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_memory_enabled(cx);
                                    })),
                            )
                            .child(
                                Button::new("setting-native-search")
                                    .secondary()
                                    .compact()
                                    .label(format!(
                                        "增强搜索：{}",
                                        if native_search { "开" } else { "关" }
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_native_search(cx);
                                    })),
                            )
                            .child(
                                Button::new("setting-tool-search")
                                    .secondary()
                                    .compact()
                                    .label(format!("工具搜索：{tool_search_label}"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cycle_tool_search_mode(cx);
                                    })),
                            )
                            .child(
                                Button::new("setting-dynamic-workflow")
                                    .secondary()
                                    .compact()
                                    .label(format!("动态工作流：{dynamic_workflow_label}"))
                                    .tooltip("控制 /workflow 与动态工作流工具；对新会话生效")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cycle_dynamic_workflow_mode(cx);
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("回复语言"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.paper))
                                    .px_2()
                                    .py_1()
                                    .child(
                                        Textarea::new(&self.reply_language_input)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(34.)),
                                    ),
                            )
                            .child(
                                Button::new("setting-save-language")
                                    .primary()
                                    .compact()
                                    .bg(rgb(palette.primary))
                                    .text_color(rgb(palette.primary_foreground))
                                    .label("保存")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.save_reply_language(cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("写入 ~/.nibi/v2/setting.json；自动结束与完整保留模型 I/O 同时通知 Rust 内核刷新偏好。"),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let resources_panel: Option<AnyElement> = if self.resource_panel_open {
            let loading = self.resource_loading;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.resource_error.clone() {
                sections.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(px(12.))
                    .child(format!("MCP 服务器 · {}", self.resources.mcp_servers.len()))
                    .into_any_element(),
            );
            if self.resources.mcp_servers.is_empty() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前工作区尚未发现 MCP 服务器。")
                        .into_any_element(),
                );
            }
            for server in &self.resources.mcp_servers {
                let status_color = match server.status.as_str() {
                    "connected" => palette.success,
                    "failed" | "needs_auth" | "needsAuth" => palette.error,
                    _ => palette.ink_subtle,
                };
                let transport = if server.transport.is_empty() {
                    "未知传输"
                } else {
                    server.transport.as_str()
                };
                let mut row = v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().font_bold().child(server.name.clone()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(status_color))
                                    .child(server.status_label().to_owned()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("{transport} · {} 个工具", server.tool_count)),
                    );
                if let Some(error) = &server.error {
                    row = row.child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.error))
                            .child(error.clone()),
                    );
                }
                if let Some(kind) = &server.failure_kind {
                    row = row.child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("失败类型：{kind}")),
                    );
                }
                sections.push(row.into_any_element());
            }
            sections.push(
                div()
                    .pt_1()
                    .font_bold()
                    .text_size(px(12.))
                    .child(format!(
                        "插件 · {} / {}",
                        self.resources.enabled_plugin_count(),
                        self.resources.plugins.len()
                    ))
                    .into_any_element(),
            );
            if self.resources.plugins.is_empty() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前工作区没有发现插件。")
                        .into_any_element(),
                );
            }
            for plugin in &self.resources.plugins {
                let mut meta = vec![plugin.plugin_id.clone()];
                if !plugin.category.is_empty() {
                    meta.push(plugin.category.clone());
                }
                meta.push(format!("技能 {}", plugin.skill_names.len()));
                meta.push(format!("MCP {}", plugin.mcp_servers.len()));
                meta.push(format!("子代理 {}", plugin.subagent_names.len()));
                let mut row = v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().font_bold().child(plugin.title().to_owned()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(if plugin.enabled {
                                        palette.success
                                    } else {
                                        palette.ink_subtle
                                    }))
                                    .child(if plugin.enabled {
                                        "已启用"
                                    } else {
                                        "已停用"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(meta.join(" · ")),
                    );
                if !plugin.description.is_empty() {
                    row = row.child(div().text_size(px(12.)).child(plugin.description.clone()));
                }
                if plugin.conflicting {
                    row = row.child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.error))
                            .child("存在同名插件冲突"),
                    );
                }
                sections.push(row.into_any_element());
            }
            sections.push(
                div()
                    .pt_1()
                    .font_bold()
                    .text_size(px(12.))
                    .child(format!(
                        "技能 · {} / {}",
                        self.resources.enabled_skill_count(),
                        self.resources.skills.len()
                    ))
                    .into_any_element(),
            );
            if self.resources.skills.is_empty() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前工作区没有发现技能。")
                        .into_any_element(),
                );
            }
            for skill in &self.resources.skills {
                let mut meta = vec![skill.scope_label().to_owned()];
                if let Some(plugin) = &skill.plugin_name {
                    meta.push(format!("来自插件 {plugin}"));
                }
                let mut row = v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().font_bold().child(skill.name.clone()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(if skill.enabled {
                                        palette.success
                                    } else {
                                        palette.ink_subtle
                                    }))
                                    .child(if skill.enabled {
                                        "已启用"
                                    } else {
                                        "已停用"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(meta.join(" · ")),
                    );
                if !skill.description.is_empty() {
                    row = row.child(div().text_size(px(12.)).child(skill.description.clone()));
                }
                sections.push(row.into_any_element());
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("插件与 MCP"))
                            .child(div().flex_1())
                            .child(
                                Button::new("resource-refresh")
                                    .secondary()
                                    .compact()
                                    .label(if loading {
                                        "读取中…"
                                    } else {
                                        "刷新状态"
                                    })
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_resources(false, cx);
                                    })),
                            )
                            .child(
                                Button::new("resource-connect-mcp")
                                    .secondary()
                                    .compact()
                                    .label("连接 MCP")
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_resources(true, cx);
                                    })),
                            )
                            .child(
                                Button::new("resource-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resource_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("resource-panel-scroll")
                            .max_h(px(300.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let usage_panel: Option<AnyElement> = if self.usage_panel_open {
            let loading = self.usage_loading;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.usage_error.clone() {
                sections.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if loading {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取用量…")
                        .into_any_element(),
                );
            }
            if let Some(view) = &self.usage_view {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(view.heading.clone())
                        .into_any_element(),
                );
                let metrics: Vec<AnyElement> = view
                    .metrics
                    .iter()
                    .map(|(label, value)| {
                        h_flex()
                            .gap_3()
                            .items_start()
                            .child(
                                div()
                                    .w(px(150.))
                                    .flex_shrink_0()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(label.clone()),
                            )
                            .child(div().text_size(px(12.)).child(value.clone()))
                            .into_any_element()
                    })
                    .collect();
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .children(metrics)
                        .into_any_element(),
                );
                if !view.models.is_empty() {
                    sections.push(
                        div()
                            .pt_1()
                            .font_bold()
                            .text_size(px(12.))
                            .child("模型")
                            .into_any_element(),
                    );
                    let rows: Vec<AnyElement> = view
                        .models
                        .iter()
                        .map(|(name, detail)| {
                            h_flex()
                                .gap_3()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(px(12.))
                                        .child(name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(detail.clone()),
                                )
                                .into_any_element()
                        })
                        .collect();
                    sections.push(v_flex().gap_1().children(rows).into_any_element());
                }
                if !view.tools.is_empty() {
                    sections.push(
                        div()
                            .pt_1()
                            .font_bold()
                            .text_size(px(12.))
                            .child("工具")
                            .into_any_element(),
                    );
                    let rows: Vec<AnyElement> = view
                        .tools
                        .iter()
                        .map(|(name, detail)| {
                            h_flex()
                                .gap_3()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(px(12.))
                                        .child(name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(detail.clone()),
                                )
                                .into_any_element()
                        })
                        .collect();
                    sections.push(v_flex().gap_1().children(rows).into_any_element());
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("用量"))
                            .child(div().flex_1())
                            .child(
                                Button::new("usage-cycle-range")
                                    .secondary()
                                    .compact()
                                    .label(format!("范围：{}", self.usage_range.label()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cycle_usage_range(cx);
                                    })),
                            )
                            .child(
                                Button::new("usage-refresh")
                                    .secondary()
                                    .compact()
                                    .label("刷新")
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_usage(cx);
                                    })),
                            )
                            .child(
                                Button::new("usage-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.usage_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("usage-panel-scroll")
                            .max_h(px(300.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let provider_panel: Option<AnyElement> = if self.provider_panel_open {
            let loading = self.provider_loading;
            let mutating = self.provider_mutating;
            let busy = loading || mutating;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.provider_error.clone() {
                sections.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(notice) = self.provider_notice.clone() {
                sections.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.success))
                        .child(notice)
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(px(12.))
                    .child(format!("已配置 Provider · {}", self.providers.len()))
                    .into_any_element(),
            );
            if loading {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取 Provider 列表…")
                        .into_any_element(),
                );
            }
            if self.providers.is_empty() && !loading {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("尚未配置 Provider，可从下方内置模板添加。")
                        .into_any_element(),
                );
            }
            for provider in &self.providers {
                let use_id = provider.id.clone();
                let key_id = provider.id.clone();
                let remove_id = provider.id.clone();
                let test_id = provider.id.clone();
                let test_model = provider.models.first().cloned();
                let can_test = test_model.is_some();
                let testing = self.provider_testing.as_deref() == Some(provider.id.as_str());
                let confirming =
                    self.provider_confirm_remove.as_deref() == Some(provider.id.as_str());
                let title = if provider.name.is_empty() {
                    provider.id.clone()
                } else {
                    provider.name.clone()
                };
                let meta = format!(
                    "{} · {} · {}",
                    if provider.enabled {
                        "已启用"
                    } else {
                        "已停用"
                    },
                    provider.key_label(),
                    provider.protocol_label()
                );
                let models_preview = if provider.models.is_empty() {
                    "未配置模型".to_owned()
                } else {
                    let joined = provider
                        .models
                        .iter()
                        .take(3)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ");
                    if provider.models.len() > 3 {
                        format!("{joined} 等 {} 个模型", provider.models.len())
                    } else {
                        joined
                    }
                };
                let mut row = v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_start()
                            .gap_2()
                            .child(
                                v_flex()
                                    .gap_0()
                                    .min_w_0()
                                    .child(div().font_bold().child(title))
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(format!(
                                                "{} · {}",
                                                provider.id, provider.base_url
                                            )),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(meta),
                                    )
                                    .when(provider.personal && !provider.account, |this| {
                                        this.child(
                                            Button::new(format!("provider-use-{}", provider.id))
                                                .ghost()
                                                .compact()
                                                .label("设为默认")
                                                .disabled(busy)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.set_default_provider(use_id.clone(), cx);
                                                })),
                                        )
                                        .child(
                                            Button::new(format!("provider-test-{}", provider.id))
                                                .ghost()
                                                .compact()
                                                .label(if testing { "测试中…" } else { "测试" })
                                                .tooltip("向该 Provider 的首个模型发送一次 1 token 探测请求")
                                                .disabled(busy || testing || !can_test)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(model_id) = test_model.clone() {
                                                        this.test_provider_connectivity(
                                                            test_id.clone(),
                                                            model_id,
                                                            cx,
                                                        );
                                                    }
                                                })),
                                        )
                                        .child(
                                            Button::new(format!("provider-key-{}", provider.id))
                                                .ghost()
                                                .compact()
                                                .label("更新密钥")
                                                .disabled(busy)
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.update_provider_key(
                                                            key_id.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                        )
                                        .child(
                                            Button::new(format!("provider-remove-{}", provider.id))
                                                .ghost()
                                                .compact()
                                                .label(if confirming {
                                                    "确认删除"
                                                } else {
                                                    "删除"
                                                })
                                                .disabled(busy)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.request_remove_provider(
                                                        remove_id.clone(),
                                                        cx,
                                                    );
                                                })),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(models_preview),
                    );
                if let Some(template) = &provider.template {
                    row = row.child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("模板：{template}")),
                    );
                }
                sections.push(row.into_any_element());
            }
            sections.push(
                div()
                    .pt_1()
                    .text_size(px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("API Key（仅经 stdin 传给 provider CLI，不进入命令行参数）")
                    .into_any_element(),
            );
            sections.push(
                div()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .px_2()
                    .py_1()
                    .child(
                        Input::new(&self.provider_key_input)
                            .appearance(false)
                            .bordered(false)
                            .h(px(34.)),
                    )
                    .into_any_element(),
            );
            let selected_template = self.provider_template_selected.as_deref().and_then(|id| {
                self.provider_templates
                    .iter()
                    .find(|template| template.id == id)
            });
            if let Some(template) = selected_template {
                let mut info = format!(
                    "{} · {} · {} 个模型",
                    template.id,
                    template.protocol_label(),
                    template.models.len()
                );
                if let Some(url) = &template.api_key_url {
                    info.push_str(&format!(" · 密钥页：{url}"));
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.accent))
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .font_bold()
                                        .child(format!("已选模板：{}", template.name)),
                                )
                                .child(
                                    Button::new("provider-add-template")
                                        .primary()
                                        .compact()
                                        .bg(rgb(palette.primary))
                                        .text_color(rgb(palette.primary_foreground))
                                        .label(if mutating {
                                            "处理中…"
                                        } else {
                                            "添加所选模板"
                                        })
                                        .disabled(busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.add_selected_provider(window, cx);
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.ink))
                                .child(info),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.ink))
                                .child(format!("默认地址：{}", template.base_url)),
                        )
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .pt_1()
                    .font_bold()
                    .text_size(px(12.))
                    .child(format!("内置模板 · {}", self.provider_templates.len()))
                    .into_any_element(),
            );
            for template in &self.provider_templates {
                let select_id = template.id.clone();
                let selected_here =
                    self.provider_template_selected.as_deref() == Some(template.id.as_str());
                sections.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(
                            v_flex()
                                .gap_0()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .child(format!("{} · {}", template.name, template.id)),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!(
                                            "{} · {} 个模型",
                                            template.protocol_label(),
                                            template.models.len()
                                        )),
                                ),
                        )
                        .child(
                            Button::new(format!("provider-template-{}", template.id))
                                .ghost()
                                .compact()
                                .label(if selected_here { "已选" } else { "选择" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_provider_template(select_id.clone(), cx);
                                })),
                        )
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("Provider"))
                            .child(div().flex_1())
                            .child(
                                Button::new("provider-refresh")
                                    .secondary()
                                    .compact()
                                    .label(if loading { "读取中…" } else { "刷新" })
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_providers(cx);
                                    })),
                            )
                            .child(
                                Button::new("provider-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.provider_panel_open = false;
                                        this.provider_confirm_remove = None;
                                        this.provider_key_input.update(cx, |state, cx| {
                                            state.set_value("", window, cx);
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("provider-panel-scroll")
                            .max_h(px(360.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let context_breakdown = self.conversation_state.context_breakdown();
        let context_cache_hit_rate = self.conversation_state.context_cache_hit_rate();
        let context_panel: Option<AnyElement> = if self.context_panel_open {
            let mut rows: Vec<AnyElement> = Vec::new();
            if let Some(label) = &usage_label {
                rows.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(label.clone())
                        .into_any_element(),
                );
            } else {
                rows.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前会话暂无上下文占用数据。")
                        .into_any_element(),
                );
            }
            for item in &context_breakdown {
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.))
                                .child(item.source_label().to_owned()),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format_rate(item.percent)),
                        )
                        .into_any_element(),
                );
            }
            if let Some(rate) = context_cache_hit_rate {
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(div().text_size(px(12.)).child("缓存命中率"))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format_rate(rate)),
                        )
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("上下文"))
                            .child(div().flex_1())
                            .child(
                                Button::new("context-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.context_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(v_flex().gap_1().children(rows))
                    .into_any_element(),
            )
        } else {
            None
        };
        let account_panel: Option<AnyElement> = if self.account_panel_open {
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.login_error.clone() {
                sections.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(notice) = self.login_notice.clone() {
                sections.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.success))
                        .child(notice)
                        .into_any_element(),
                );
            }
            if let Some(outcome) = &self.account_outcome {
                let mut rows: Vec<AnyElement> = Vec::new();
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .font_bold()
                                .text_size(px(13.))
                                .child(outcome.user_label.clone()),
                        )
                        .when_some(outcome.email.clone(), |this, email| {
                            this.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(email),
                            )
                        })
                        .into_any_element(),
                );
                rows.push(
                    div()
                        .text_size(px(12.))
                        .child(outcome.membership_label())
                        .into_any_element(),
                );
                if let Some(expiry) = outcome.expiry_label() {
                    rows.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(expiry)
                            .into_any_element(),
                    );
                }
                for warning in &outcome.warnings {
                    rows.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.error))
                            .child(format!("提示：{warning}"))
                            .into_any_element(),
                    );
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .children(rows)
                        .into_any_element(),
                );
            } else if self.account_credentials_present {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(
                            "本机检测到已保存的 NIBI 账号凭据（加密）。点击「登录 NIBI 账号」可刷新账号资料与会员状态。",
                        )
                        .into_any_element(),
                );
            } else {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("尚未登录 NIBI 账号。")
                        .into_any_element(),
                );
            }
            if self.login_pending {
                if let Some((url, code)) = &self.login_code {
                    let url_for_open = url.clone();
                    let url_for_copy = url.clone();
                    let code_for_copy = code.clone();
                    let mut rows: Vec<AnyElement> = Vec::new();
                    rows.push(
                        div()
                            .font_bold()
                            .text_size(px(12.))
                            .child("设备码登录")
                            .into_any_element(),
                    );
                    rows.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("在浏览器中打开以下链接，并输入设备码：")
                            .into_any_element(),
                    );
                    rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(6.))
                                    .bg(rgb(palette.sidebar))
                                    .font_bold()
                                    .child(code.clone()),
                            )
                            .child(
                                Button::new("login-copy-code")
                                    .ghost()
                                    .compact()
                                    .label("复制设备码")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            code_for_copy.clone(),
                                        ));
                                        this.login_notice = Some("已复制设备码。".to_owned());
                                        cx.notify();
                                    })),
                            )
                            .into_any_element(),
                    );
                    rows.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(url.clone())
                            .into_any_element(),
                    );
                    rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("login-open-browser")
                                    .secondary()
                                    .compact()
                                    .label("打开浏览器")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Err(error) = account::open_url(&url_for_open) {
                                            this.login_error = Some(error);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new("login-copy-url")
                                    .ghost()
                                    .compact()
                                    .label("复制链接")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            url_for_copy.clone(),
                                        ));
                                        this.login_notice = Some("已复制登录链接。".to_owned());
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("login-cancel")
                                    .ghost()
                                    .compact()
                                    .label("取消登录")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_nibi_login(cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                    sections.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .children(rows)
                            .into_any_element(),
                    );
                } else {
                    sections.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("正在请求设备码…"),
                            )
                            .child(
                                Button::new("login-cancel-pending")
                                    .ghost()
                                    .compact()
                                    .label("取消登录")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_nibi_login(cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                }
            } else {
                let signed_in = self.account_outcome.is_some();
                let credentials_present = self.account_credentials_present;
                let logging_out = self.logging_out;
                sections.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("login-start")
                                .secondary()
                                .compact()
                                .label(if signed_in {
                                    "重新登录"
                                } else {
                                    "登录 NIBI 账号"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.start_nibi_login(cx);
                                })),
                        )
                        .when(signed_in || credentials_present, |this| {
                            this.child(
                                Button::new("logout-nibi")
                                    .ghost()
                                    .compact()
                                    .label(if logging_out {
                                        "退出中…"
                                    } else {
                                        "退出登录"
                                    })
                                    .disabled(logging_out)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.logout_nibi(cx);
                                    })),
                            )
                        })
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("NIBI 账号"))
                            .child(div().flex_1())
                            .child(
                                Button::new("account-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.account_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(v_flex().gap_2().children(sections))
                    .into_any_element(),
            )
        } else {
            None
        };
        let subagent_panel: Option<AnyElement> = if self.subagent_panel_open {
            let loading = self.subagent_loading;
            let loading_more = self.subagent_loading_more;
            let now = now_millis();
            let directory = self.subagent_directory.clone();
            let mut sections: Vec<AnyElement> = Vec::new();
            if self.subagent_return_session.is_some() {
                sections.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("subagent-return")
                                .secondary()
                                .compact()
                                .label("返回上一个会话")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.return_from_subagent(cx);
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("当前查看的是子代理会话"),
                        )
                        .into_any_element(),
                );
            }
            if let Some(error) = self.subagent_error.clone() {
                sections.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if self.draft_mode || self.selected_session.is_none() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("请先打开一个会话查看子代理。")
                        .into_any_element(),
                );
            } else if loading
                && directory.running.is_empty()
                && directory.ended.is_empty()
                && directory.ended_total == 0
            {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取子代理…")
                        .into_any_element(),
                );
            } else if directory.running.is_empty()
                && directory.ended.is_empty()
                && directory.ended_total == 0
            {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前会话还没有子代理。")
                        .into_any_element(),
                );
            } else {
                sections.push(
                    div()
                        .font_bold()
                        .text_size(px(12.))
                        .child(format!("运行中 · {}", directory.running.len()))
                        .into_any_element(),
                );
                if directory.running.is_empty() {
                    sections.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("没有运行中的子代理。")
                            .into_any_element(),
                    );
                } else {
                    for entry in &directory.running {
                        let title = entry.display_title().to_owned();
                        let kind = match (
                            entry.subagent_type.trim().is_empty(),
                            entry.agent_id.trim().is_empty(),
                        ) {
                            (false, false) => {
                                format!("{} · {}", entry.subagent_type, entry.agent_id)
                            }
                            (false, true) => entry.subagent_type.clone(),
                            (true, false) => entry.agent_id.clone(),
                            (true, true) => String::new(),
                        };
                        let status_color = match entry.status.as_str() {
                            "running" | "waiting" => palette.brand,
                            "failed" => palette.error,
                            "success" => palette.success,
                            _ => palette.ink_subtle,
                        };
                        let child_id = entry.child_session_id.clone();
                        let mut rows: Vec<AnyElement> = vec![
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(px(12.))
                                        .font_bold()
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(status_color))
                                        .child(entry.status_label().to_owned()),
                                )
                                .child(
                                    Button::new(format!(
                                        "subagent-open-{}",
                                        entry.child_session_id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label("打开")
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.open_subagent_session(child_id.clone(), cx);
                                        },
                                    )),
                                )
                                .into_any_element(),
                        ];
                        let mut meta: Vec<String> = Vec::new();
                        if !kind.is_empty() {
                            meta.push(kind);
                        }
                        if entry.started_at > 0 {
                            meta.push(format!(
                                "开始于 {}",
                                format_relative_time(entry.started_at, now)
                            ));
                        }
                        if !meta.is_empty() {
                            rows.push(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(meta.join(" · "))
                                    .into_any_element(),
                            );
                        }
                        if let Some(summary) = &entry.summary {
                            rows.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(summary.clone())
                                    .into_any_element(),
                            );
                        }
                        sections.push(
                            v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .children(rows)
                                .into_any_element(),
                        );
                    }
                }
                sections.push(
                    div()
                        .font_bold()
                        .text_size(px(12.))
                        .child(format!(
                            "已结束 · {}/{}",
                            directory.ended.len(),
                            directory.ended_total.max(directory.ended.len() as u64)
                        ))
                        .into_any_element(),
                );
                if directory.ended.is_empty() {
                    sections.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("没有已结束的子代理。")
                            .into_any_element(),
                    );
                } else {
                    for entry in &directory.ended {
                        let title = entry.display_title().to_owned();
                        let kind = match (
                            entry.subagent_type.trim().is_empty(),
                            entry.agent_id.trim().is_empty(),
                        ) {
                            (false, false) => {
                                format!("{} · {}", entry.subagent_type, entry.agent_id)
                            }
                            (false, true) => entry.subagent_type.clone(),
                            (true, false) => entry.agent_id.clone(),
                            (true, true) => String::new(),
                        };
                        let status_color = match entry.status.as_str() {
                            "success" => palette.success,
                            "failed" => palette.error,
                            "cancelled" => palette.ink_subtle,
                            _ => palette.brand,
                        };
                        let child_id = entry.child_session_id.clone();
                        let mut rows: Vec<AnyElement> = vec![
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(px(12.))
                                        .font_bold()
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(status_color))
                                        .child(entry.status_label().to_owned()),
                                )
                                .child(
                                    Button::new(format!(
                                        "subagent-open-{}",
                                        entry.child_session_id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label("打开")
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.open_subagent_session(child_id.clone(), cx);
                                        },
                                    )),
                                )
                                .into_any_element(),
                        ];
                        let mut meta: Vec<String> = Vec::new();
                        if !kind.is_empty() {
                            meta.push(kind);
                        }
                        if let Some(ended_at) = entry.ended_at {
                            meta.push(format!("结束于 {}", format_relative_time(ended_at, now)));
                        }
                        if !meta.is_empty() {
                            rows.push(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(meta.join(" · "))
                                    .into_any_element(),
                            );
                        }
                        if let Some(summary) = &entry.summary {
                            rows.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(summary.clone())
                                    .into_any_element(),
                            );
                        }
                        sections.push(
                            v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .children(rows)
                                .into_any_element(),
                        );
                    }
                }
                if directory.next_cursor.is_some() {
                    sections.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("subagent-load-more")
                                    .secondary()
                                    .compact()
                                    .label(if loading_more {
                                        "加载中…"
                                    } else {
                                        "加载更多已结束"
                                    })
                                    .disabled(loading || loading_more)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.load_more_subagents(cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("子代理"))
                            .child(div().flex_1())
                            .child(
                                Button::new("subagent-refresh")
                                    .secondary()
                                    .compact()
                                    .label("刷新")
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_subagents(cx);
                                    })),
                            )
                            .child(
                                Button::new("subagent-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.subagent_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("subagent-panel-scroll")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let attachment_panel: Option<AnyElement> = if self.attachment_panel_open {
            let attachments = self.conversation_state.user_attachments();
            let selected = self.attachment_selected;
            let mut rows: Vec<AnyElement> = Vec::new();
            if attachments.is_empty() {
                rows.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前会话还没有用户附件。")
                        .into_any_element(),
                );
            } else {
                for attachment in &attachments {
                    let key = attachment.key();
                    let is_selected = selected == Some(key);
                    rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(if is_selected {
                                palette.primary
                            } else {
                                palette.border
                            }))
                            .when(is_selected, |this| this.bg(rgb(palette.accent)))
                            .child(
                                Icon::new(IconName::FileText)
                                    .size_4()
                                    .text_color(rgb(palette.ink_subtle)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_size(px(12.))
                                            .font_bold()
                                            .child(attachment.file_name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(attachment.meta_label()),
                                    ),
                            )
                            .child(
                                Button::new(format!(
                                    "attachment-select-{}-{}",
                                    attachment.row_id, attachment.index
                                ))
                                .ghost()
                                .compact()
                                .label(if is_selected { "已选" } else { "预览" })
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.select_attachment(key, cx);
                                    },
                                )),
                            )
                            .into_any_element(),
                    );
                }
            }
            let mut preview_sections: Vec<AnyElement> = Vec::new();
            if self.attachment_loading {
                preview_sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取附件…")
                        .into_any_element(),
                );
            }
            if let Some(error) = self.attachment_error.clone() {
                preview_sections.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(preview) = self.attachment_preview.clone() {
                if let Some(caption) = preview.caption() {
                    preview_sections.push(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(caption)
                            .into_any_element(),
                    );
                }
                match preview {
                    AttachmentPreview::Image { image, .. } => {
                        preview_sections.push(
                            img(image)
                                .w_full()
                                .max_h(px(320.))
                                .rounded(px(8.))
                                .into_any_element(),
                        );
                    }
                    AttachmentPreview::Text { text, .. } => {
                        preview_sections.push(
                            div()
                                .id("attachment-text-preview")
                                .max_h(px(260.))
                                .overflow_y_scroll()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .p_2()
                                .child(div().text_size(px(11.)).child(text))
                                .into_any_element(),
                        );
                    }
                    AttachmentPreview::Unsupported { .. } => {}
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_bold()
                                    .child(format!("附件 · {}", attachments.len())),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("attachment-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.attachment_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("attachment-panel-scroll")
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows)),
                    )
                    .when(!preview_sections.is_empty(), |this| {
                        this.child(
                            v_flex()
                                .gap_2()
                                .pt_1()
                                .border_t_1()
                                .border_color(rgb(palette.border))
                                .children(preview_sections),
                        )
                    })
                    .into_any_element(),
            )
        } else {
            None
        };
        let debug_panel: Option<AnyElement> = if self.debug_panel_open {
            let snapshot = &self.debug_snapshot;
            let now = now_millis();
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.debug_error.clone() {
                sections.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if self.debug_loading
                && snapshot.rounds.is_empty()
                && snapshot.network_entries.is_empty()
                && self.debug_error.is_none()
            {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取会话诊断…")
                        .into_any_element(),
                );
            }
            let cache = snapshot.cache.as_ref();
            let metrics = [
                (
                    "请求轮次",
                    cache
                        .map(|cache| cache.request_count.to_string())
                        .unwrap_or_else(|| "-".to_owned()),
                ),
                (
                    "平均缓存命中",
                    cache
                        .and_then(|cache| cache.hit_rate)
                        .map(format_rate)
                        .unwrap_or_else(|| "-".to_owned()),
                ),
                (
                    "输入 Token",
                    cache
                        .map(|cache| compact_tokens(cache.total_input_tokens))
                        .unwrap_or_else(|| "-".to_owned()),
                ),
                (
                    "缓存读取 Token",
                    cache
                        .map(|cache| compact_tokens(cache.total_cache_read_tokens))
                        .unwrap_or_else(|| "-".to_owned()),
                ),
            ];
            sections.push(
                h_flex()
                    .gap_4()
                    .children(metrics.into_iter().map(|(label, value)| {
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(label),
                            )
                            .child(div().text_size(px(12.)).font_bold().child(value))
                            .into_any_element()
                    }))
                    .into_any_element(),
            );
            sections.push(
                div()
                    .font_bold()
                    .text_size(px(12.))
                    .child(format!("轮次 · {}", snapshot.rounds.len()))
                    .into_any_element(),
            );
            if snapshot.rounds.is_empty() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("暂无轮次记录。")
                        .into_any_element(),
                );
            } else {
                let round_rows: Vec<AnyElement> = snapshot
                    .rounds
                    .iter()
                    .rev()
                    .map(|round| {
                        let usage = &round.usage;
                        let mut parts = vec![
                            format!(
                                "输入 {}",
                                usage
                                    .input_tokens
                                    .map(compact_tokens)
                                    .unwrap_or_else(|| "-".to_owned())
                            ),
                            format!(
                                "输出 {}",
                                usage
                                    .output_tokens
                                    .map(compact_tokens)
                                    .unwrap_or_else(|| "-".to_owned())
                            ),
                            format!(
                                "总 {}",
                                usage
                                    .total_tokens
                                    .map(compact_tokens)
                                    .unwrap_or_else(|| "-".to_owned())
                            ),
                        ];
                        if let Some(reasoning) = usage.reasoning_tokens {
                            parts.push(format!("思考 {}", compact_tokens(reasoning)));
                        }
                        if let Some(cached) = usage.cached_input_tokens {
                            parts.push(format!("缓存读 {}", compact_tokens(cached)));
                        }
                        if let Some(write) = usage.cached_write_input_tokens {
                            parts.push(format!("缓存写 {}", compact_tokens(write)));
                        }
                        if let Some(rate) = round.hit_rate {
                            parts.push(format!("命中 {}", format_rate(rate)));
                        }
                        if let Some(tps) = round.tokens_per_second {
                            parts.push(format!("{tps:.1} t/s"));
                        }
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("#{}  {}", round.request_index, parts.join(" · ")))
                            .into_any_element()
                    })
                    .collect();
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .children(round_rows)
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(px(12.))
                    .child(format!("网络事件 · {}", snapshot.network_entries.len()))
                    .into_any_element(),
            );
            if snapshot.network_entries.is_empty() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("暂无模型请求事件。")
                        .into_any_element(),
                );
            } else {
                let cards: Vec<AnyElement> = snapshot
                    .network_entries
                    .iter()
                    .rev()
                    .map(|entry| {
                        let mut detail = Vec::new();
                        if let Some(model) = &entry.model_id {
                            detail.push(format!("模型 {model}"));
                        }
                        if let Some(provider) = entry.provider() {
                            detail.push(format!("Provider {provider}"));
                        }
                        if let Some(transport) = &entry.transport {
                            detail.push(format!("传输 {transport}"));
                        }
                        if let Some(attempt) = entry.attempt_label() {
                            detail.push(format!("尝试 {attempt}"));
                        }
                        if let Some(code) = entry.status_code {
                            detail.push(format!("HTTP {code}"));
                        }
                        if let Some(duration) = entry.duration_ms() {
                            detail.push(format!("耗时 {}", format_duration_ms(duration)));
                        }
                        if let Some(delay) = entry.delay_ms {
                            detail.push(format!("重试延迟 {}", format_duration_ms(delay)));
                        }
                        if let Some(timeout) = entry.timeout_ms {
                            detail.push(format!("超时 {}", format_duration_ms(timeout)));
                        }
                        if let Some(retryable) = entry.retryable {
                            detail.push(format!("可重试 {}", if retryable { "是" } else { "否" }));
                        }
                        if let Some(source) = &entry.query_source {
                            detail.push(format!("来源 {source}"));
                        }
                        let mut lines: Vec<AnyElement> = vec![
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_bold()
                                        .child(entry.status_label().to_owned()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(entry.identity().to_owned()),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format_relative_time(entry.recorded_at, now)),
                                )
                                .into_any_element(),
                        ];
                        if !detail.is_empty() {
                            lines.push(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(detail.join(" · "))
                                    .into_any_element(),
                            );
                        }
                        if let Some(reason) = &entry.reason {
                            lines.push(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("原因：{reason}"))
                                    .into_any_element(),
                            );
                        }
                        if let Some(message) = &entry.message {
                            lines.push(
                                div()
                                    .text_size(px(11.))
                                    .child(message.clone())
                                    .into_any_element(),
                            );
                        }
                        let mut header_lines: Vec<String> = Vec::new();
                        for (key, value) in &entry.request_headers {
                            header_lines.push(format!("请求头 {key}: {value}"));
                        }
                        for (key, value) in &entry.response_headers {
                            header_lines.push(format!("响应头 {key}: {value}"));
                        }
                        if header_lines.is_empty() {
                            lines.push(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "请求头 {} · 响应头 {}",
                                        entry.request_header_count, entry.response_header_count
                                    ))
                                    .into_any_element(),
                            );
                        } else {
                            for line in header_lines {
                                lines.push(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(line)
                                        .into_any_element(),
                                );
                            }
                        }
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .children(lines)
                            .into_any_element()
                    })
                    .collect();
                sections.push(v_flex().gap_2().children(cards).into_any_element());
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(px(12.))
                    .child(format!("MCP 子进程 · {}", self.debug_processes.len()))
                    .into_any_element(),
            );
            if self.debug_processes.is_empty() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("暂无运行中的 MCP 子进程。")
                        .into_any_element(),
                );
            } else {
                let process_cards: Vec<AnyElement> = self
                    .debug_processes
                    .iter()
                    .map(|process| {
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_bold()
                                    .child(process.server_name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(process.label()),
                            )
                            .into_any_element()
                    })
                    .collect();
                sections.push(v_flex().gap_2().children(process_cards).into_any_element());
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("会话诊断"))
                            .child(div().flex_1())
                            .child(
                                Button::new("debug-refresh")
                                    .ghost()
                                    .compact()
                                    .label(if self.debug_loading {
                                        "刷新中…"
                                    } else {
                                        "刷新"
                                    })
                                    .disabled(self.debug_loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_debug(cx);
                                    })),
                            )
                            .child(
                                Button::new("debug-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.debug_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("debug-panel-scroll")
                            .max_h(px(420.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let storage_panel: Option<AnyElement> = if self.storage_panel_open {
            let busy = self.storage_loading || self.storage_purging;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.storage_error.clone() {
                sections.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if self.storage_loading && self.storage_measure.is_none() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在测量存储占用…")
                        .into_any_element(),
                );
            }
            if let Some(result) = self.storage_result.clone() {
                let mut detail_lines = vec![format!(
                    "已释放 {} · 删除 {} 个会话 · 清理 {} 个目录",
                    result.freed_label(),
                    result.deleted.len(),
                    result.memory.len()
                )];
                if !result.kept.is_empty() {
                    detail_lines.push(format!(
                        "保留：{}",
                        result
                            .kept
                            .iter()
                            .map(|entry| format!(
                                "{}（{}）",
                                entry.session_id,
                                entry.reason_label()
                            ))
                            .collect::<Vec<_>>()
                            .join("；")
                    ));
                }
                if !result.failed.is_empty() {
                    detail_lines.push(format!(
                        "失败：{}",
                        result
                            .failed
                            .iter()
                            .map(|entry| format!("{}（{}）", entry.target_label(), entry.code))
                            .collect::<Vec<_>>()
                            .join("；")
                    ));
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.accent))
                        .children(
                            detail_lines.into_iter().map(|line| {
                                div().text_size(px(11.)).child(line).into_any_element()
                            }),
                        )
                        .into_any_element(),
                );
            }
            if let Some(measure) = self.storage_measure.as_ref() {
                sections.push(
                    div()
                        .font_bold()
                        .text_size(px(12.))
                        .child(format!("会话存储 · {}", measure.sessions.len()))
                        .into_any_element(),
                );
                if measure.sessions.is_empty() {
                    sections.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("未发现可清理的会话存储。")
                            .into_any_element(),
                    );
                } else {
                    let mut rows: Vec<AnyElement> = Vec::new();
                    for entry in &measure.sessions {
                        let session_id = entry.session_id.clone();
                        let toggle_id = session_id.clone();
                        let title = self
                            .sessions
                            .iter()
                            .find(|session| session.id == session_id)
                            .map(|session| session.title.clone())
                            .unwrap_or_else(|| session_id.clone());
                        let running = self
                            .sessions
                            .iter()
                            .any(|session| session.id == session_id && session.is_running());
                        let selected = self.storage_selected_sessions.contains(&session_id);
                        rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(if selected {
                                    palette.primary
                                } else {
                                    palette.border
                                }))
                                .when(selected, |this| this.bg(rgb(palette.accent)))
                                .child(
                                    Button::new(format!("storage-session-{session_id}"))
                                        .ghost()
                                        .compact()
                                        .label(if selected { "☑" } else { "☐" })
                                        .disabled(running || busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.storage_selected_sessions.contains(&toggle_id) {
                                                this.storage_selected_sessions.remove(&toggle_id);
                                            } else {
                                                this.storage_selected_sessions
                                                    .insert(toggle_id.clone());
                                            }
                                            this.storage_confirm = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(px(12.))
                                                .font_bold()
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(format!(
                                                    "{} · {}",
                                                    session_id,
                                                    entry.size_label()
                                                )),
                                        ),
                                )
                                .when(running, |this| {
                                    this.child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child("运行中，不可清理"),
                                    )
                                })
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        div()
                            .id("storage-sessions-scroll")
                            .max_h(px(180.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows))
                            .into_any_element(),
                    );
                }
                sections.push(
                    div()
                        .font_bold()
                        .text_size(px(12.))
                        .child(format!("工作区记忆 · {}", measure.memory.len()))
                        .into_any_element(),
                );
                if measure.memory.is_empty() {
                    sections.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("未发现可清理的工作区记忆文件。")
                            .into_any_element(),
                    );
                } else {
                    let mut rows: Vec<AnyElement> = Vec::new();
                    for (index, entry) in measure.memory.iter().enumerate() {
                        let path = entry.workspace_path.clone();
                        let toggle_path = path.clone();
                        let selected = self
                            .storage_selected_directories
                            .contains(&entry.workspace_path);
                        rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(if selected {
                                    palette.primary
                                } else {
                                    palette.border
                                }))
                                .when(selected, |this| this.bg(rgb(palette.accent)))
                                .child(
                                    Button::new(format!("storage-dir-{index}"))
                                        .ghost()
                                        .compact()
                                        .label(if selected { "☑" } else { "☐" })
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this
                                                .storage_selected_directories
                                                .contains(&toggle_path)
                                            {
                                                this.storage_selected_directories
                                                    .remove(&toggle_path);
                                            } else {
                                                this.storage_selected_directories
                                                    .insert(toggle_path.clone());
                                            }
                                            this.storage_confirm = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(px(12.))
                                                .child(path),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(entry.size_label()),
                                        ),
                                )
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        div()
                            .id("storage-directories-scroll")
                            .max_h(px(120.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows))
                            .into_any_element(),
                    );
                }
                let (_, _, selected_bytes) = self.storage_selection();
                let selected_count =
                    self.storage_selected_sessions.len() + self.storage_selected_directories.len();
                let has_selection = selected_count > 0;
                if self.storage_purging {
                    sections.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("正在清理所选数据…")
                            .into_any_element(),
                    );
                } else if self.storage_confirm {
                    sections.push(
                        v_flex()
                            .gap_2()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.error))
                            .bg(rgb(palette.error_bg))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(palette.error))
                                    .child(format!(
                                        "确认永久删除所选数据？共 {selected_count} 项、{}；此操作不可恢复。",
                                        format_attachment_bytes(selected_bytes)
                                    )),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("storage-confirm-execute")
                                            .secondary()
                                            .compact()
                                            .label("确认清理")
                                            .disabled(busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.execute_storage_purge(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("storage-confirm-cancel")
                                            .ghost()
                                            .compact()
                                            .label("取消")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.storage_confirm = false;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .into_any_element(),
                    );
                } else {
                    sections.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("storage-purge-request")
                                    .secondary()
                                    .compact()
                                    .label(format!(
                                        "清理所选（{selected_count} 项 · {}）",
                                        format_attachment_bytes(selected_bytes)
                                    ))
                                    .disabled(busy || !has_selection)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.storage_selected_sessions.is_empty()
                                            && this.storage_selected_directories.is_empty()
                                        {
                                            return;
                                        }
                                        this.storage_confirm = true;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("运行中或被引用的会话由内核保留；清理不可恢复。"),
                            )
                            .into_any_element(),
                    );
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_bold()
                                    .child(match self.storage_measure.as_ref() {
                                        Some(measure) => format!(
                                            "存储清理 · {}",
                                            format_attachment_bytes(measure.total_bytes())
                                        ),
                                        None => "存储清理".to_owned(),
                                    }),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("storage-refresh")
                                    .ghost()
                                    .compact()
                                    .label(if self.storage_loading {
                                        "测量中…"
                                    } else {
                                        "重新测量"
                                    })
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_storage(cx);
                                    })),
                            )
                            .child(
                                Button::new("storage-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .disabled(self.storage_purging)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.storage_panel_open = false;
                                        this.storage_confirm = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("storage-panel-scroll")
                            .max_h(px(420.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let file_panel: Option<AnyElement> = if self.file_panel_open {
            let relative_dir = files::relative_label(&self.file_current_dir, &self.workspace);
            let can_go_up =
                files::parent_directory(&self.file_current_dir, &self.workspace).is_some();
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.file_error.clone() {
                sections.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(notice) = self.file_notice.clone() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.success))
                        .child(notice)
                        .into_any_element(),
                );
            }
            let file_query = self.file_search.read(cx).value().trim().to_lowercase();
            let mut rows: Vec<AnyElement> = Vec::new();
            if self.file_entries.is_empty() {
                rows.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前目录为空。")
                        .into_any_element(),
                );
            } else {
                let visible_entries: Vec<(usize, &FileEntry)> = self
                    .file_entries
                    .iter()
                    .enumerate()
                    .filter(|(_, entry)| {
                        file_query.is_empty()
                            || entry.name.to_lowercase().contains(file_query.as_str())
                    })
                    .collect();
                if visible_entries.is_empty() {
                    rows.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("没有匹配的文件或目录。")
                            .into_any_element(),
                    );
                }
                for (index, entry) in visible_entries {
                    let is_selected = self
                        .file_selected
                        .as_ref()
                        .is_some_and(|(selected, _)| selected == &entry.path);
                    let path = entry.path.clone();
                    let button_label = if entry.is_dir { "进入" } else { "预览" };
                    rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(if is_selected {
                                palette.primary
                            } else {
                                palette.border
                            }))
                            .when(is_selected, |this| this.bg(rgb(palette.accent)))
                            .child(
                                Icon::new(if entry.is_dir {
                                    IconName::Folder
                                } else {
                                    IconName::File
                                })
                                .size_4()
                                .text_color(rgb(palette.ink_subtle)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_size(px(12.))
                                            .font_bold()
                                            .child(entry.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(entry.size_label()),
                                    ),
                            )
                            .child(
                                Button::new(format!("file-entry-{index}"))
                                    .ghost()
                                    .compact()
                                    .label(button_label)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if path.is_dir() {
                                            this.enter_file_directory(path.clone(), cx);
                                        } else {
                                            this.select_file(path.clone(), window, cx);
                                        }
                                    })),
                            )
                            .into_any_element(),
                    );
                }
            }
            sections.push(
                div()
                    .id("file-entries-scroll")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .child(v_flex().gap_2().children(rows))
                    .into_any_element(),
            );
            if let Some((path, preview)) = self.file_selected.clone() {
                let relative_path = files::relative_label(&path, &self.workspace);
                let caption = preview.preview.caption();
                let can_edit = preview.editable && !self.file_editing;
                let mut preview_sections: Vec<AnyElement> = Vec::new();
                if let Some(caption) = caption {
                    preview_sections.push(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(caption)
                            .into_any_element(),
                    );
                }
                if self.file_editing {
                    preview_sections.push(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .p_2()
                            .child(
                                Textarea::new(&self.file_editor)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(180.)),
                            )
                            .into_any_element(),
                    );
                    preview_sections.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("file-save")
                                    .secondary()
                                    .compact()
                                    .label("保存")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.save_file(cx);
                                    })),
                            )
                            .child(
                                Button::new("file-cancel-edit")
                                    .ghost()
                                    .compact()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_edit_file(window, cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                } else {
                    match preview.preview.clone() {
                        AttachmentPreview::Image { image, .. } => {
                            preview_sections.push(
                                img(image)
                                    .w_full()
                                    .max_h(px(260.))
                                    .rounded(px(8.))
                                    .into_any_element(),
                            );
                        }
                        AttachmentPreview::Text { text, .. } => {
                            preview_sections.push(
                                div()
                                    .id("file-preview-text")
                                    .max_h(px(220.))
                                    .overflow_y_scroll()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.paper))
                                    .p_2()
                                    .child(div().text_size(px(11.)).child(text))
                                    .into_any_element(),
                            );
                        }
                        AttachmentPreview::Unsupported { .. } => {}
                    }
                }
                sections.push(
                    v_flex()
                        .gap_2()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .font_bold()
                                        .text_size(px(12.))
                                        .child(relative_path),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!(
                                            "{} · {}",
                                            preview.mime,
                                            preview.size_label()
                                        )),
                                )
                                .when(can_edit, |this| {
                                    this.child(
                                        Button::new("file-begin-edit")
                                            .ghost()
                                            .compact()
                                            .label("编辑")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.begin_edit_file(window, cx);
                                            })),
                                    )
                                })
                                .when(!self.file_editing, |this| {
                                    let path_for_copy = path.clone();
                                    let path_for_open = path.clone();
                                    this.child(
                                        Button::new("file-copy-path")
                                            .ghost()
                                            .compact()
                                            .label("复制路径")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    path_for_copy.to_string_lossy().into_owned(),
                                                ));
                                                this.file_notice =
                                                    Some("已复制文件路径。".to_owned());
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("file-open-system")
                                            .ghost()
                                            .compact()
                                            .label("系统打开")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let _ = this;
                                                cx.open_with_system(&path_for_open);
                                            })),
                                    )
                                }),
                        )
                        .children(preview_sections)
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_bold()
                                    .child(format!("工作区文件 · {relative_dir}")),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("file-new")
                                    .ghost()
                                    .compact()
                                    .label("新建文件")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.create_new_file(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("file-go-up")
                                    .ghost()
                                    .compact()
                                    .label("上级")
                                    .disabled(!can_go_up)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.go_up_file_directory(cx);
                                    })),
                            )
                            .child(
                                Button::new("file-refresh")
                                    .ghost()
                                    .compact()
                                    .label("刷新")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_file_directory(cx);
                                    })),
                            )
                            .child(
                                Button::new("file-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.file_panel_open = false;
                                        this.file_editing = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.card))
                            .px_2()
                            .py_1()
                            .child(
                                Textarea::new(&self.file_search)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(30.)),
                            ),
                    )
                    .child(
                        div()
                            .id("file-panel-scroll")
                            .max_h(px(460.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let git_panel: Option<AnyElement> = if self.git_panel_open {
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.git_error.clone() {
                sections.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(notice) = self.git_notice.clone() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.success))
                        .child(notice)
                        .into_any_element(),
                );
            }
            if let Some(status) = self.git_status.clone() {
                let mut header_children: Vec<AnyElement> = vec![
                    div()
                        .font_bold()
                        .text_size(px(12.))
                        .child(format!("Git · {}", status.branch_label()))
                        .into_any_element(),
                ];
                if let Some(sync) = status.sync_label() {
                    header_children.push(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(sync)
                            .into_any_element(),
                    );
                }
                header_children.push(div().flex_1().into_any_element());
                header_children.push(
                    Button::new("git-branch-toggle")
                        .ghost()
                        .compact()
                        .label(if self.git_branch_menu_open {
                            "收起分支"
                        } else {
                            "分支"
                        })
                        .disabled(self.git_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git_branch_menu_open = !this.git_branch_menu_open;
                            cx.notify();
                        }))
                        .into_any_element(),
                );
                sections.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .children(header_children)
                        .into_any_element(),
                );
                if self.git_branch_menu_open {
                    let mut branch_rows: Vec<AnyElement> = Vec::new();
                    if self.git_branches.is_empty() {
                        branch_rows.push(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("没有可切换的分支。")
                                .into_any_element(),
                        );
                    }
                    for (index, branch) in self.git_branches.iter().enumerate() {
                        let name = branch.name.clone();
                        let current = branch.current;
                        branch_rows.push(
                            Button::new(format!("git-branch-{index}"))
                                .ghost()
                                .compact()
                                .label(if current {
                                    format!("✓ {}", branch.name)
                                } else {
                                    branch.name.clone()
                                })
                                .disabled(current || self.git_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_checkout(name.clone(), cx);
                                }))
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("切换分支"),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .rounded(px(8.))
                                            .border_1()
                                            .border_color(rgb(palette.border))
                                            .bg(rgb(palette.card))
                                            .px_2()
                                            .py_1()
                                            .child(
                                                Textarea::new(&self.git_new_branch_input)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .h(px(34.)),
                                            ),
                                    )
                                    .child(
                                        Button::new("git-create-branch")
                                            .ghost()
                                            .compact()
                                            .label("新建分支")
                                            .disabled(self.git_busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.git_create_branch(window, cx);
                                            })),
                                    ),
                            )
                            .children(branch_rows)
                            .into_any_element(),
                    );
                }
                let staged_count = status.changes.iter().filter(|change| change.staged).count();
                let has_staged = staged_count > 0;
                let has_unstaged = status.changes.iter().any(|change| change.can_stage());
                if status.changes.is_empty() {
                    sections.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("工作区干净，没有待处理的更改。")
                            .into_any_element(),
                    );
                } else {
                    sections.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "更改 · {} · 已暂存 {staged_count}",
                                        status.changes.len()
                                    )),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("git-stage-all")
                                    .ghost()
                                    .compact()
                                    .label("全部暂存")
                                    .disabled(self.git_busy || !has_unstaged)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git_stage_all(cx);
                                    })),
                            )
                            .child(
                                Button::new("git-unstage-all")
                                    .ghost()
                                    .compact()
                                    .label("全部取消暂存")
                                    .disabled(self.git_busy || !has_staged)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git_unstage_all(cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                    for (index, change) in status.changes.iter().enumerate() {
                        let selected_path = self
                            .git_selected
                            .as_ref()
                            .is_some_and(|(path, _)| path == &change.path);
                        let mut actions: Vec<AnyElement> = Vec::new();
                        if change.staged {
                            let change_for_click = change.clone();
                            let selected_staged = self
                                .git_selected
                                .as_ref()
                                .is_some_and(|(path, staged)| path == &change.path && *staged);
                            actions.push(
                                Button::new(format!("git-diff-staged-{index}"))
                                    .ghost()
                                    .compact()
                                    .label(if selected_staged {
                                        "暂存差异 ✓"
                                    } else {
                                        "暂存差异"
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_select_diff(change_for_click.clone(), true, cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                        if change.unstaged || change.untracked {
                            let change_for_click = change.clone();
                            let selected_unstaged = self
                                .git_selected
                                .as_ref()
                                .is_some_and(|(path, staged)| path == &change.path && !*staged);
                            actions.push(
                                Button::new(format!("git-diff-unstaged-{index}"))
                                    .ghost()
                                    .compact()
                                    .label(if selected_unstaged {
                                        "差异 ✓"
                                    } else {
                                        "差异"
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_select_diff(change_for_click.clone(), false, cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                        if change.can_stage() {
                            let change_for_click = change.clone();
                            actions.push(
                                Button::new(format!("git-stage-{index}"))
                                    .ghost()
                                    .compact()
                                    .label("暂存")
                                    .disabled(self.git_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_stage(change_for_click.clone(), cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                        if change.can_unstage() {
                            let change_for_click = change.clone();
                            actions.push(
                                Button::new(format!("git-unstage-{index}"))
                                    .ghost()
                                    .compact()
                                    .label("取消暂存")
                                    .disabled(self.git_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_unstage(change_for_click.clone(), cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                        sections.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(if selected_path {
                                    palette.primary
                                } else {
                                    palette.border
                                }))
                                .when(selected_path, |this| this.bg(rgb(palette.accent)))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(px(12.))
                                                .font_bold()
                                                .child(change.display_path()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(format!(
                                                    "{} · {}{}",
                                                    change.status_text(),
                                                    change.index_status,
                                                    change.worktree_status
                                                )),
                                        ),
                                )
                                .children(actions)
                                .into_any_element(),
                        );
                    }
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("提交信息"),
                        )
                        .child(
                            div()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .px_2()
                                .py_1()
                                .child(
                                    Textarea::new(&self.git_commit_message)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(44.)),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new("git-commit")
                                        .primary()
                                        .compact()
                                        .label(if self.git_busy {
                                            "处理中…"
                                        } else {
                                            "提交"
                                        })
                                        .disabled(self.git_busy || !has_staged)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.submit_git_commit(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("git-generate-commit")
                                        .ghost()
                                        .compact()
                                        .label(if self.git_generating_message {
                                            "取消生成"
                                        } else {
                                            "生成提交信息"
                                        })
                                        .disabled(
                                            self.git_busy
                                                || (!self.git_generating_message && !has_staged),
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            if this.git_generating_message {
                                                this.cancel_git_commit_message(cx);
                                            } else {
                                                this.generate_git_commit_message(window, cx);
                                            }
                                        })),
                                ),
                        )
                        .into_any_element(),
                );
            } else if self.git_loading {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取 Git 状态…")
                        .into_any_element(),
                );
            } else if self.git_error.is_none() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("尚未读取 Git 状态，点击刷新重试。")
                        .into_any_element(),
                );
            }
            if let Some((path, staged)) = self.git_selected.clone() {
                let mut diff_children: Vec<AnyElement> = vec![
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .font_bold()
                                .text_size(px(12.))
                                .child(path.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(if staged {
                                    "暂存差异"
                                } else {
                                    "工作区差异"
                                }),
                        )
                        .into_any_element(),
                ];
                if self.git_diff_loading {
                    diff_children.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("正在读取差异…")
                            .into_any_element(),
                    );
                } else if let Some(error) = self.git_diff_error.clone() {
                    diff_children.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.error))
                            .child(error)
                            .into_any_element(),
                    );
                } else if let Some(diff) = self.git_diff.clone() {
                    let mut rows: Vec<AnyElement> = Vec::new();
                    let mut truncated = false;
                    for (index, line) in diff.lines().enumerate() {
                        if index >= 400 {
                            truncated = true;
                            break;
                        }
                        let color = if line.starts_with("+++") || line.starts_with("---") {
                            palette.ink_subtle
                        } else if line.starts_with('+') {
                            palette.success
                        } else if line.starts_with('-') {
                            palette.error
                        } else if line.starts_with("@@") {
                            palette.brand
                        } else {
                            palette.ink
                        };
                        rows.push(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(color))
                                .child(line.to_owned())
                                .into_any_element(),
                        );
                    }
                    if truncated {
                        rows.push(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("… 其余差异未显示")
                                .into_any_element(),
                        );
                    }
                    diff_children.push(
                        div()
                            .id("git-diff-scroll")
                            .max_h(px(260.))
                            .overflow_y_scroll()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .p_2()
                            .child(v_flex().gap_0().children(rows))
                            .into_any_element(),
                    );
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .children(diff_children)
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("Git"))
                            .child(div().flex_1())
                            .child(
                                Button::new("git-refresh")
                                    .ghost()
                                    .compact()
                                    .label(if self.git_loading {
                                        "刷新中…"
                                    } else {
                                        "刷新"
                                    })
                                    .disabled(self.git_loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_git(cx);
                                    })),
                            )
                            .child(
                                Button::new("git-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git_panel_open = false;
                                        this.git_branch_menu_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("git-panel-scroll")
                            .max_h(px(520.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let plans_panel: Option<AnyElement> = if self.plans_panel_open {
            let plans = &self.plan_history;
            let selected = self
                .plan_history_selected
                .filter(|row_id| plans.entry(*row_id).is_some());
            let mut rows: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.plans_error.clone() {
                rows.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if plans.plans.is_empty() && self.plans_loading {
                rows.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取历史计划…")
                        .into_any_element(),
                );
            } else if plans.plans.is_empty() && self.plans_error.is_none() {
                rows.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前会话还没有终态的计划。")
                        .into_any_element(),
                );
            }
            for (index, entry) in plans.plans.iter().enumerate() {
                let row_id = entry.row_id;
                let is_selected = selected == Some(row_id);
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(if is_selected {
                            palette.primary
                        } else {
                            palette.border
                        }))
                        .when(is_selected, |this| this.bg(rgb(palette.accent)))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(px(12.))
                                        .font_bold()
                                        .child(entry.title()),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!(
                                            "计划 {} · {} · {} 行",
                                            index + 1,
                                            entry.status_label(),
                                            entry.line_count()
                                        )),
                                ),
                        )
                        .child(
                            Button::new(format!("plan-history-select-{row_id}"))
                                .ghost()
                                .compact()
                                .label(if is_selected { "当前" } else { "查看" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_plan_history(row_id, cx);
                                })),
                        )
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_bold()
                                    .child(format!("历史计划 · {}", plans.plans.len())),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("plans-refresh")
                                    .ghost()
                                    .compact()
                                    .label(if self.plans_loading {
                                        "刷新中…"
                                    } else {
                                        "刷新"
                                    })
                                    .disabled(self.plans_loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_plans(cx);
                                    })),
                            )
                            .child(
                                Button::new("plans-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.plans_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("plans-panel-scroll")
                            .max_h(px(180.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows)),
                    )
                    .when(selected.is_some(), |this| {
                        this.child(
                            v_flex()
                                .gap_1()
                                .pt_1()
                                .border_t_1()
                                .border_color(rgb(palette.border))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child("计划正文"),
                                )
                                .child(
                                    div()
                                        .id("plan-history-preview")
                                        .max_h(px(280.))
                                        .overflow_y_scroll()
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(rgb(palette.border))
                                        .bg(rgb(palette.paper))
                                        .p_3()
                                        .child(TextView::new(&self.plan_detail).selectable(true)),
                                ),
                        )
                    })
                    .into_any_element(),
            )
        } else {
            None
        };
        let artifact_panel: Option<AnyElement> = if self.artifact_panel_open {
            let artifacts = self.conversation_state.artifacts();
            let mut rows: Vec<AnyElement> = Vec::new();
            if artifacts.is_empty() {
                rows.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前会话还没有产物。")
                        .into_any_element(),
                );
            } else {
                for artifact in &artifacts {
                    let mut detail: Vec<AnyElement> = vec![
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .text_size(px(12.))
                                    .font_bold()
                                    .child(artifact.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(artifact.meta_label()),
                            )
                            .into_any_element(),
                    ];
                    if !artifact.reference.is_empty() {
                        detail.push(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(format!("引用：{}", artifact.reference))
                                .into_any_element(),
                        );
                    }
                    rows.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .children(detail)
                            .into_any_element(),
                    );
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_bold()
                                    .child(format!("产物 · {}", artifacts.len())),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("artifact-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.artifact_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("artifact-panel-scroll")
                            .max_h(px(280.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let workflow_panel: Option<AnyElement> = if self.workflow_panel_open {
            let loading = self.workflow_loading;
            let now = now_millis();
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.workflow_error.clone() {
                sections.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if !self.workflow_list.dir.is_empty() {
                sections.push(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(format!("目录：{}", self.workflow_list.dir))
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(px(12.))
                    .child(format!(
                        "已保存工作流 · {}",
                        self.workflow_list.workflows.len()
                    ))
                    .into_any_element(),
            );
            if self.workflow_list.workflows.is_empty() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if loading {
                            "正在读取…"
                        } else {
                            "当前范围还没有已保存的工作流。"
                        })
                        .into_any_element(),
                );
            } else {
                for (index, item) in self.workflow_list.workflows.iter().enumerate() {
                    let name_for_detail = item.name.clone();
                    let detail_open = self.workflow_detail_name.as_deref()
                        == Some(item.name.as_str())
                        && self.workflow_detail_scope.as_deref()
                            == Some(self.workflow_scope.param());
                    let mut rows: Vec<AnyElement> = vec![
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(px(12.))
                                    .child(item.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(item.scope.clone()),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new(format!("workflow-detail-open-{index}"))
                                    .ghost()
                                    .compact()
                                    .label(if detail_open { "收起" } else { "详情" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_workflow_detail(name_for_detail.clone(), cx);
                                    })),
                            )
                            .into_any_element(),
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(if item.description.is_empty() {
                                "（无描述）".to_owned()
                            } else {
                                item.description.clone()
                            })
                            .into_any_element(),
                    ];
                    if let Some(when) = &item.when_to_use {
                        rows.push(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!("适用：{when}"))
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .children(rows)
                            .into_any_element(),
                    );
                }
            }
            if let Some(detail_name) = self.workflow_detail_name.clone() {
                let detail_scope = self
                    .workflow_detail_scope
                    .clone()
                    .unwrap_or_else(|| self.workflow_scope.param().to_owned());
                let detail_busy = self.workflow_detail_busy;
                let mut detail_children: Vec<AnyElement> = Vec::new();
                detail_children.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .font_bold()
                                .text_size(px(12.))
                                .child(detail_name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(detail_scope.clone()),
                        )
                        .child(div().flex_1())
                        .when(
                            self.workflow_detail.is_some() && !self.workflow_meta_editing,
                            |this| {
                                this.child(
                                    Button::new("workflow-meta-edit")
                                        .ghost()
                                        .compact()
                                        .label("编辑")
                                        .disabled(detail_busy || self.workflow_launching)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.begin_edit_workflow_meta(window, cx);
                                        })),
                                )
                            },
                        )
                        .child(
                            Button::new("workflow-detail-run")
                                .secondary()
                                .compact()
                                .label("运行")
                                .disabled(
                                    self.workflow_detail.is_none()
                                        || self.workflow_detail_loading
                                        || detail_busy
                                        || self.workflow_launching,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_workflow_launch(window, cx);
                                })),
                        )
                        .child(
                            Button::new("workflow-detail-close")
                                .ghost()
                                .compact()
                                .label("收起")
                                .disabled(self.workflow_launching)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reset_workflow_detail();
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                );
                if let Some(error) = self.workflow_detail_error.clone() {
                    detail_children.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.error))
                            .child(error)
                            .into_any_element(),
                    );
                }
                if let Some(notice) = self.workflow_detail_notice.clone() {
                    detail_children.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.success))
                            .child(notice)
                            .into_any_element(),
                    );
                }
                if self.workflow_detail_loading {
                    detail_children.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("正在读取工作流详情…")
                            .into_any_element(),
                    );
                }
                if let Some(detail) = self.workflow_detail.clone() {
                    if !detail.path.is_empty() {
                        detail_children.push(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(detail.path.clone())
                                .into_any_element(),
                        );
                    }
                    if self.workflow_meta_editing {
                        detail_children.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .child(
                                    v_flex()
                                        .gap_1()
                                        .child(div().text_size(px(10.)).child("说明"))
                                        .child(
                                            div()
                                                .rounded(px(6.))
                                                .border_1()
                                                .border_color(rgb(palette.border))
                                                .bg(rgb(palette.paper))
                                                .p_1()
                                                .child(
                                                    Textarea::new(&self.workflow_meta_description)
                                                        .appearance(false)
                                                        .bordered(false),
                                                ),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .gap_1()
                                        .child(div().text_size(px(10.)).child("何时使用"))
                                        .child(
                                            div()
                                                .rounded(px(6.))
                                                .border_1()
                                                .border_color(rgb(palette.border))
                                                .bg(rgb(palette.paper))
                                                .p_1()
                                                .child(
                                                    Textarea::new(&self.workflow_meta_when)
                                                        .appearance(false)
                                                        .bordered(false),
                                                ),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .gap_1()
                                        .child(div().text_size(px(10.)).child("实参声明（JSON）"))
                                        .child(
                                            div()
                                                .rounded(px(6.))
                                                .border_1()
                                                .border_color(rgb(palette.border))
                                                .bg(rgb(palette.paper))
                                                .p_1()
                                                .child(
                                                    Textarea::new(&self.workflow_meta_args)
                                                        .appearance(false)
                                                        .bordered(false),
                                                ),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            Button::new("workflow-meta-save")
                                                .secondary()
                                                .compact()
                                                .label(if detail_busy {
                                                    "保存中…"
                                                } else {
                                                    "保存"
                                                })
                                                .disabled(detail_busy)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.save_workflow_meta(cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("workflow-meta-cancel")
                                                .ghost()
                                                .compact()
                                                .label("取消")
                                                .disabled(detail_busy)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.workflow_meta_editing = false;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .into_any_element(),
                        );
                    } else {
                        if !detail.meta.description.trim().is_empty() {
                            detail_children.push(
                                div()
                                    .text_size(px(11.))
                                    .child(detail.meta.description.clone())
                                    .into_any_element(),
                            );
                        }
                        if let Some(when) = detail.meta.when_to_use.clone() {
                            detail_children.push(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("适用：{when}"))
                                    .into_any_element(),
                            );
                        }
                    }
                    if !detail.meta.args.is_empty() {
                        let mut arg_lines: Vec<AnyElement> = Vec::new();
                        for (name, decl) in &detail.meta.args {
                            let mut parts = vec![name.clone(), decl.arg_type.label().to_owned()];
                            if decl.required {
                                parts.push("必填".to_owned());
                            }
                            if decl.default.is_some() {
                                parts.push("有默认值".to_owned());
                            }
                            let mut line = format!("实参 · {}", parts.join(" · "));
                            if let Some(description) = &decl.description
                                && !description.trim().is_empty()
                            {
                                line.push_str(&format!(" — {}", description.trim()));
                            }
                            arg_lines.push(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(line)
                                    .into_any_element(),
                            );
                        }
                        detail_children
                            .push(v_flex().gap_1().children(arg_lines).into_any_element());
                    }
                    if !detail.script.is_empty() {
                        detail_children.push(
                            div()
                                .text_size(px(11.))
                                .font_bold()
                                .child("脚本")
                                .into_any_element(),
                        );
                        detail_children.push(
                            div()
                                .id("workflow-detail-script")
                                .max_h(px(180.))
                                .overflow_y_scroll()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .p_2()
                                .child(div().text_size(px(10.)).child(detail.script.clone()))
                                .into_any_element(),
                        );
                    }
                    let mut actions: Vec<AnyElement> = Vec::new();
                    if detail_busy {
                        actions.push(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("正在处理…")
                                .into_any_element(),
                        );
                    } else if self.workflow_delete_confirm {
                        actions.push(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.error))
                                .child("确认删除这个工作流？此操作不可恢复。")
                                .into_any_element(),
                        );
                        actions.push(
                            Button::new("workflow-delete-confirm")
                                .secondary()
                                .compact()
                                .label("确认删除")
                                .disabled(detail_busy || self.workflow_launching)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.delete_saved_workflow(cx);
                                }))
                                .into_any_element(),
                        );
                        actions.push(
                            Button::new("workflow-delete-cancel")
                                .ghost()
                                .compact()
                                .label("取消")
                                .disabled(self.workflow_launching)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workflow_delete_confirm = false;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    } else {
                        actions.push(
                            Button::new("workflow-delete-request")
                                .ghost()
                                .compact()
                                .label("删除")
                                .disabled(detail_busy || self.workflow_launching)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workflow_delete_confirm = true;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                        if detail.scope == "global" {
                            actions.push(
                                Button::new("workflow-move-request")
                                    .ghost()
                                    .compact()
                                    .label("移到当前项目")
                                    .disabled(detail_busy || self.workflow_launching)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.move_saved_workflow(cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                    }
                    detail_children.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .flex_wrap()
                            .children(actions)
                            .into_any_element(),
                    );
                    if self.workflow_launch_open {
                        let mut launch_children: Vec<AnyElement> = Vec::new();
                        launch_children.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .font_bold()
                                        .text_size(px(11.))
                                        .child(format!("运行 · {}", detail.name)),
                                )
                                .child(div().flex_1())
                                .child(
                                    Button::new("workflow-launch-cancel-header")
                                        .ghost()
                                        .compact()
                                        .label("关闭")
                                        .disabled(self.workflow_launching)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.workflow_launch_open = false;
                                            this.workflow_launch_error = None;
                                            this.workflow_launch_field_errors.clear();
                                            cx.notify();
                                        })),
                                )
                                .into_any_element(),
                        );
                        let launch_scope = if detail.scope.is_empty() {
                            self.workflow_scope.param().to_owned()
                        } else {
                            detail.scope.clone()
                        };
                        if launch_scope == "global" {
                            let mut target_buttons: Vec<AnyElement> = Vec::new();
                            for (index, path) in self.workspaces.iter().enumerate() {
                                let target_path = path.clone();
                                let active = *path == self.workflow_launch_target;
                                let label = path
                                    .file_name()
                                    .map(|name| name.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| path.display().to_string());
                                let button = Button::new(format!("workflow-launch-target-{index}"))
                                    .label(label)
                                    .compact()
                                    .disabled(self.workflow_launching)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workflow_launch_target = target_path.clone();
                                        cx.notify();
                                    }));
                                target_buttons.push(if active {
                                    button.secondary().into_any_element()
                                } else {
                                    button.ghost().into_any_element()
                                });
                            }
                            launch_children.push(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child("运行于"),
                                    )
                                    .child(h_flex().gap_1().flex_wrap().children(target_buttons))
                                    .into_any_element(),
                            );
                        } else {
                            launch_children.push(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("将在当前工作区的新会话中运行。")
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_launch_fields.is_empty() {
                            launch_children.push(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("该工作流没有声明实参。")
                                    .into_any_element(),
                            );
                        }
                        for (index, input) in self.workflow_launch_fields.iter().enumerate() {
                            let error = self.workflow_launch_field_errors.get(&input.name).cloned();
                            let mut parts =
                                vec![input.name.clone(), input.arg_type.label().to_owned()];
                            if input.required {
                                parts.push("必填".to_owned());
                            }
                            if input.has_default {
                                parts.push("有默认值".to_owned());
                            }
                            let mut field_children: Vec<AnyElement> = vec![
                                div()
                                    .text_size(px(11.))
                                    .font_bold()
                                    .child(parts.join(" · "))
                                    .into_any_element(),
                            ];
                            if let Some(description) = &input.description
                                && !description.trim().is_empty()
                            {
                                field_children.push(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(description.clone())
                                        .into_any_element(),
                                );
                            }
                            if let Some(text) = &input.text {
                                field_children.push(
                                    div()
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(rgb(palette.border))
                                        .bg(rgb(palette.paper))
                                        .p_1()
                                        .child(
                                            Textarea::new(text).appearance(false).bordered(false),
                                        )
                                        .into_any_element(),
                                );
                            } else {
                                let flag = input.flag;
                                field_children.push(
                                    Button::new(format!("workflow-launch-toggle-{index}"))
                                        .secondary()
                                        .compact()
                                        .label(if flag { "true" } else { "false" })
                                        .disabled(self.workflow_launching)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(input) =
                                                this.workflow_launch_fields.get_mut(index)
                                            {
                                                input.flag = !input.flag;
                                            }
                                            cx.notify();
                                        }))
                                        .into_any_element(),
                                );
                            }
                            if let Some(error) = error {
                                field_children.push(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.error))
                                        .child(error)
                                        .into_any_element(),
                                );
                            }
                            launch_children.push(
                                v_flex()
                                    .gap_1()
                                    .p_2()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .children(field_children)
                                    .into_any_element(),
                            );
                        }
                        if let Some(error) = self.workflow_launch_error.clone() {
                            launch_children.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error)
                                    .into_any_element(),
                            );
                        }
                        launch_children.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new("workflow-launch-submit")
                                        .secondary()
                                        .compact()
                                        .label(if self.workflow_launching {
                                            "启动中…"
                                        } else {
                                            "启动工作流"
                                        })
                                        .disabled(self.workflow_launching)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.submit_workflow_launch(cx);
                                        })),
                                )
                                .child(
                                    Button::new("workflow-launch-cancel")
                                        .ghost()
                                        .compact()
                                        .label("取消")
                                        .disabled(self.workflow_launching)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.workflow_launch_open = false;
                                            this.workflow_launch_error = None;
                                            this.workflow_launch_field_errors.clear();
                                            cx.notify();
                                        })),
                                )
                                .into_any_element(),
                        );
                        detail_children.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .children(launch_children)
                                .into_any_element(),
                        );
                    }
                }
                sections.push(
                    v_flex()
                        .gap_2()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .children(detail_children)
                        .into_any_element(),
                );
            }
            if !self.workflow_list.invalid.is_empty() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.error))
                        .child(format!("无法解析 · {}", self.workflow_list.invalid.len()))
                        .into_any_element(),
                );
                for item in &self.workflow_list.invalid {
                    sections.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.error))
                            .child(format!("{} · {}", item.path, item.reason))
                            .into_any_element(),
                    );
                }
            }
            let run_heading = if self.workflow_runs.truncated {
                format!(
                    "运行历史 · {}（仅显示最近 {} 条）",
                    self.workflow_runs.runs.len(),
                    self.workflow_runs.runs.len()
                )
            } else {
                format!("运行历史 · {}", self.workflow_runs.runs.len())
            };
            sections.push(
                div()
                    .font_bold()
                    .text_size(px(12.))
                    .child(run_heading)
                    .into_any_element(),
            );
            if let Some(notice) = self.workflow_run_notice.clone() {
                let error = notice.starts_with("恢复工作流运行失败");
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(if error {
                            palette.error
                        } else {
                            palette.ink_subtle
                        }))
                        .child(notice)
                        .into_any_element(),
                );
            }
            if self.workflow_runs.runs.is_empty() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if loading {
                            "正在读取…"
                        } else {
                            "当前范围还没有运行记录。"
                        })
                        .into_any_element(),
                );
            } else {
                for run in &self.workflow_runs.runs {
                    let status_color = match run.status.as_str() {
                        "running" => palette.brand,
                        "completed" => palette.success,
                        "errored" => palette.error,
                        _ => palette.ink_subtle,
                    };
                    let mut meta_parts: Vec<String> = vec![format_relative_time(
                        run.updated_at.max(run.created_at),
                        now,
                    )];
                    if run.spent_tokens > 0 {
                        meta_parts.push(format!("{} tokens", run.spent_tokens));
                    }
                    if run.artifact_count > 0 {
                        meta_parts.push(format!("{} 件产物", run.artifact_count));
                    }
                    if let Some(stop) = run.stop_label() {
                        meta_parts.push(stop.to_owned());
                    }
                    if self.workflow_scope == WorkflowScope::Global
                        && let Some(cwd) = &run.cwd
                    {
                        meta_parts.push(cwd.clone());
                    }
                    let showing_events =
                        self.workflow_events_run_id.as_deref() == Some(run.run_id.as_str());
                    let run_for_events = run.clone();
                    let showing_artifacts =
                        self.workflow_artifacts_run_id.as_deref() == Some(run.run_id.as_str());
                    let run_for_artifacts = run.clone();
                    let showing_workspace =
                        self.workflow_workspace_run_id.as_deref() == Some(run.run_id.as_str());
                    let run_for_workspace = run.clone();
                    let resumable = self.conversation_state.workflow_run_resumable(&run.run_id);
                    let resume_id = run.run_id.clone();
                    let resume_name = run.name.clone();
                    let showing_save =
                        self.workflow_save_run_id.as_deref() == Some(run.run_id.as_str());
                    let save_run = run.clone();
                    let same_workspace = run
                        .cwd
                        .as_deref()
                        .is_none_or(|cwd| Path::new(cwd) == self.workspace.as_path());
                    let live_run = self
                        .conversation_state
                        .workflow_run_live(&run.run_id)
                        .cloned();
                    let configurable = live_run.as_ref().is_some_and(|live| {
                        match live["status"].as_str().unwrap_or_default() {
                            "pending" | "running" | "errored" => true,
                            "stopped" => {
                                live.get("supersededBy").is_none()
                                    && live["stopReason"].as_str() != Some("superseded")
                            }
                            _ => false,
                        }
                    });
                    let showing_amend =
                        self.workflow_amend_run_id.as_deref() == Some(run.run_id.as_str());
                    let amend_run = run.clone();
                    let amend_live = live_run.clone().unwrap_or(Value::Null);
                    let mut head: Vec<AnyElement> = vec![
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(px(12.))
                            .font_bold()
                            .child(run.title().to_owned())
                            .into_any_element(),
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(status_color))
                            .child(run.status_label().to_owned())
                            .into_any_element(),
                    ];
                    if resumable {
                        head.push(
                            Button::new(format!("workflow-run-resume-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if self.workflow_run_busy {
                                    "恢复中…"
                                } else {
                                    "恢复"
                                })
                                .disabled(self.workflow_run_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.resume_workflow_run(
                                        resume_id.clone(),
                                        resume_name.clone(),
                                        cx,
                                    );
                                }))
                                .into_any_element(),
                        );
                    }
                    if same_workspace {
                        head.push(
                            Button::new(format!("workflow-run-save-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_save {
                                    "收起保存"
                                } else {
                                    "保存"
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_workflow_save(&save_run.clone(), window, cx);
                                }))
                                .into_any_element(),
                        );
                    }
                    if configurable {
                        head.push(
                            Button::new(format!("workflow-run-configure-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_amend {
                                    "收起配置"
                                } else {
                                    "配置"
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_workflow_amend(
                                        &amend_run.clone(),
                                        &amend_live,
                                        window,
                                        cx,
                                    );
                                }))
                                .into_any_element(),
                        );
                    }
                    let known_session = run
                        .parent_session_id
                        .clone()
                        .filter(|id| self.sessions.iter().any(|session| session.id == *id));
                    if let Some(session_id) = known_session {
                        head.push(
                            Button::new(format!("workflow-run-open-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label("打开会话")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.workflow_panel_open = false;
                                    this.activate_session(session_id.clone(), cx);
                                }))
                                .into_any_element(),
                        );
                    }
                    if run.parent_session_id.is_some() || self.selected_session.is_some() {
                        head.push(
                            Button::new(format!("workflow-run-artifacts-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_artifacts {
                                    "收起产物"
                                } else {
                                    "产物"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_workflow_run_artifacts(
                                        run_for_artifacts.clone(),
                                        cx,
                                    );
                                }))
                                .into_any_element(),
                        );
                        head.push(
                            Button::new(format!("workflow-run-workspace-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_workspace {
                                    "收起步骤"
                                } else {
                                    "脚本步骤"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_workflow_run_workspace(
                                        run_for_workspace.clone(),
                                        cx,
                                    );
                                }))
                                .into_any_element(),
                        );
                        head.push(
                            Button::new(format!("workflow-run-events-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_events {
                                    "收起事件"
                                } else {
                                    "查看事件"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_workflow_run_events(run_for_events.clone(), cx);
                                }))
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .child(h_flex().gap_2().items_center().children(head))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(meta_parts.join(" · ")),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("runId: {}", run.run_id)),
                            )
                            .into_any_element(),
                    );
                    if showing_save {
                        let project_scope = self.workflow_save_scope == "project";
                        let mut save_form = v_flex()
                            .gap_2()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(px(11.))
                                    .child("保存为已保存工作流"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("名称"),
                            )
                            .child(
                                div()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .px_2()
                                    .py_1()
                                    .child(
                                        Textarea::new(&self.workflow_save_name)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(34.)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("说明"),
                            )
                            .child(
                                div()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .px_2()
                                    .py_1()
                                    .child(
                                        Textarea::new(&self.workflow_save_description)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(44.)),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        Button::new("workflow-save-scope-project")
                                            .compact()
                                            .label("项目")
                                            .when(project_scope, |button| {
                                                button.secondary().bg(rgb(palette.accent))
                                            })
                                            .disabled(self.workflow_save_busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.workflow_save_scope = "project".to_owned();
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("workflow-save-scope-global")
                                            .compact()
                                            .label("全局")
                                            .when(!project_scope, |button| {
                                                button.secondary().bg(rgb(palette.accent))
                                            })
                                            .disabled(self.workflow_save_busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.workflow_save_scope = "global".to_owned();
                                                cx.notify();
                                            })),
                                    ),
                            );
                        if let Some(error) = self.workflow_save_error.clone() {
                            save_form = save_form.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error),
                            );
                        }
                        save_form = save_form.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new(format!("workflow-save-submit-{}", run.run_id))
                                        .primary()
                                        .compact()
                                        .label(if self.workflow_save_busy {
                                            "保存中…"
                                        } else if self.workflow_save_overwrite {
                                            "覆盖并保存"
                                        } else {
                                            "保存"
                                        })
                                        .disabled(self.workflow_save_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.submit_workflow_save(cx);
                                        })),
                                )
                                .child(
                                    Button::new("workflow-save-cancel")
                                        .ghost()
                                        .compact()
                                        .label("取消")
                                        .disabled(self.workflow_save_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_workflow_save();
                                            cx.notify();
                                        })),
                                ),
                        );
                        sections.push(save_form.into_any_element());
                    }
                    if showing_amend {
                        let mut amend_form = v_flex()
                            .gap_2()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .child(div().font_bold().text_size(px(11.)).child("配置工作流运行"))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(
                                        "子代理模型（provider/model[$level]，留空回到会话模型）",
                                    ),
                            )
                            .child(
                                div()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .px_2()
                                    .py_1()
                                    .child(
                                        Textarea::new(&self.workflow_amend_model)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(34.)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("并发上限（留空回到默认）"),
                            )
                            .child(
                                div()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .px_2()
                                    .py_1()
                                    .child(
                                        Textarea::new(&self.workflow_amend_concurrency)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(34.)),
                                    ),
                            );
                        if let Some(error) = self.workflow_amend_error.clone() {
                            amend_form = amend_form.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error),
                            );
                        }
                        amend_form = amend_form.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new(format!("workflow-amend-submit-{}", run.run_id))
                                        .primary()
                                        .compact()
                                        .label(if self.workflow_amend_busy {
                                            "应用中…"
                                        } else {
                                            "应用"
                                        })
                                        .disabled(self.workflow_amend_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.submit_workflow_amend(cx);
                                        })),
                                )
                                .child(
                                    Button::new("workflow-amend-cancel")
                                        .ghost()
                                        .compact()
                                        .label("取消")
                                        .disabled(self.workflow_amend_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_workflow_amend();
                                            cx.notify();
                                        })),
                                ),
                        );
                        sections.push(amend_form.into_any_element());
                    }
                    if showing_artifacts {
                        let mut artifact_lines: Vec<AnyElement> = Vec::new();
                        if let Some(error) = self.workflow_artifacts_error.clone() {
                            artifact_lines.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error)
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_artifacts_loading {
                            artifact_lines.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("正在读取运行产物…")
                                    .into_any_element(),
                            );
                        } else if self.workflow_artifacts.is_empty()
                            && self.workflow_artifacts_error.is_none()
                        {
                            artifact_lines.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("这个运行还没有用户面产物。")
                                    .into_any_element(),
                            );
                        }
                        for artifact in &self.workflow_artifacts {
                            let mut detail: Vec<String> = Vec::new();
                            if let Some(content_type) = &artifact.content_type {
                                detail.push(content_type.clone());
                            }
                            if let Some(source_path) = &artifact.source_path {
                                detail.push(source_path.clone());
                            }
                            let mut card = v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(px(11.))
                                                .font_bold()
                                                .child(artifact.display_title().to_owned()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(artifact.meta_label()),
                                        ),
                                );
                            if let Some(description) = &artifact.description {
                                card = card.child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(description.clone()),
                                );
                            }
                            if !detail.is_empty() {
                                card = card.child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(detail.join(" · ")),
                                );
                            }
                            if artifact.kind == "file" || artifact.kind == "markdown" {
                                let artifact_id = artifact.id.clone();
                                let selected = self.artifact_preview_selected.as_deref()
                                    == Some(artifact.id.as_str());
                                card = card.child(
                                    Button::new(format!(
                                        "workflow-artifact-preview-{}",
                                        artifact.id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label(if selected {
                                        "收起预览"
                                    } else {
                                        "预览内容"
                                    })
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.toggle_workflow_artifact_preview(
                                                artifact_id.clone(),
                                                cx,
                                            );
                                        },
                                    )),
                                );
                                if selected {
                                    let mut preview_children: Vec<AnyElement> = Vec::new();
                                    if let Some(error) = self.artifact_preview_error.clone() {
                                        preview_children.push(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(rgb(palette.error))
                                                .child(error)
                                                .into_any_element(),
                                        );
                                    }
                                    if self.artifact_preview_loading {
                                        preview_children.push(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child("正在读取产物内容…")
                                                .into_any_element(),
                                        );
                                    }
                                    if let Some(preview) = self.artifact_preview.clone() {
                                        if let Some(caption) = preview.caption() {
                                            preview_children.push(
                                                div()
                                                    .text_size(px(10.))
                                                    .text_color(rgb(palette.ink_subtle))
                                                    .child(caption)
                                                    .into_any_element(),
                                            );
                                        }
                                        match preview {
                                            AttachmentPreview::Image { image, .. } => {
                                                preview_children.push(
                                                    img(image)
                                                        .w_full()
                                                        .max_h(px(260.))
                                                        .rounded(px(8.))
                                                        .into_any_element(),
                                                );
                                            }
                                            AttachmentPreview::Text { text, .. } => {
                                                preview_children.push(
                                                    div()
                                                        .id(format!(
                                                            "workflow-artifact-text-{}",
                                                            artifact.id
                                                        ))
                                                        .max_h(px(220.))
                                                        .overflow_y_scroll()
                                                        .rounded(px(8.))
                                                        .border_1()
                                                        .border_color(rgb(palette.border))
                                                        .bg(rgb(palette.card))
                                                        .p_2()
                                                        .child(div().text_size(px(11.)).child(text))
                                                        .into_any_element(),
                                                );
                                            }
                                            AttachmentPreview::Unsupported { .. } => {}
                                        }
                                    }
                                    if !preview_children.is_empty() {
                                        card =
                                            card.child(v_flex().gap_1().children(preview_children));
                                    }
                                }
                            } else if is_preset_kind(&artifact.kind) {
                                let artifact_id = artifact.id.clone();
                                let selected = self.artifact_preset_selected.as_deref()
                                    == Some(artifact.id.as_str());
                                card = card.child(
                                    Button::new(format!(
                                        "workflow-artifact-preset-{}",
                                        artifact.id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label(if selected {
                                        "收起看板"
                                    } else {
                                        "查看看板"
                                    })
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.toggle_workflow_artifact_preset(
                                                artifact_id.clone(),
                                                cx,
                                            );
                                        },
                                    )),
                                );
                                if selected {
                                    let mut preset_children: Vec<AnyElement> = Vec::new();
                                    if let Some(error) = self.artifact_preset_error.clone() {
                                        preset_children.push(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(rgb(palette.error))
                                                .child(error)
                                                .into_any_element(),
                                        );
                                    }
                                    if self.artifact_preset_loading {
                                        preset_children.push(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child("正在读取看板数据…")
                                                .into_any_element(),
                                        );
                                    }
                                    if let Some(model) = self.artifact_preset_model.as_ref() {
                                        preset_children.push(render_artifact_preset_model(
                                            model,
                                            &palette,
                                            artifact.id.as_str(),
                                        ));
                                    }
                                    if !preset_children.is_empty() {
                                        card =
                                            card.child(v_flex().gap_1().children(preset_children));
                                    }
                                }
                            }
                            artifact_lines.push(card.into_any_element());
                        }
                        sections.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .child(
                                    div().text_size(px(11.)).font_bold().child(format!(
                                        "运行产物 · {}",
                                        self.workflow_artifacts.len()
                                    )),
                                )
                                .children(artifact_lines)
                                .into_any_element(),
                        );
                    }
                    if showing_events {
                        let mut event_lines: Vec<AnyElement> = Vec::new();
                        if let Some(error) = self.workflow_events_error.clone() {
                            event_lines.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error)
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_events_loading {
                            event_lines.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("正在读取运行事件…")
                                    .into_any_element(),
                            );
                        } else if self.workflow_events.events.is_empty()
                            && self.workflow_events_error.is_none()
                        {
                            event_lines.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("这个运行还没有事件日志。")
                                    .into_any_element(),
                            );
                        }
                        for event in &self.workflow_events.events {
                            event_lines.push(
                                v_flex()
                                    .gap_1()
                                    .p_2()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.paper))
                                    .child(
                                        div().text_size(px(10.)).font_bold().child(event.label()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(event.payload_label()),
                                    )
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_events.has_more && !self.workflow_events_loading {
                            let session_for_more = self
                                .workflow_events_session_id
                                .clone()
                                .or_else(|| run.parent_session_id.clone())
                                .or_else(|| self.selected_session.clone());
                            let last_sequence = self
                                .workflow_events
                                .events
                                .last()
                                .map(|event| event.sequence)
                                .unwrap_or(0);
                            if let Some(session_id) = session_for_more
                                && last_sequence > 0
                            {
                                let run_id_for_more = run.run_id.clone();
                                event_lines.push(
                                    Button::new(format!("workflow-run-events-more-{}", run.run_id))
                                        .secondary()
                                        .compact()
                                        .label(if self.workflow_events_more_loading {
                                            "加载中…"
                                        } else {
                                            "加载更多事件"
                                        })
                                        .disabled(self.workflow_events_more_loading)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.load_workflow_events(
                                                run_id_for_more.clone(),
                                                session_id.clone(),
                                                Some(last_sequence),
                                                cx,
                                            );
                                        }))
                                        .into_any_element(),
                                );
                            }
                        }
                        sections.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .child(div().text_size(px(11.)).font_bold().child(format!(
                                    "运行事件 · {}",
                                    self.workflow_events.events.len()
                                )))
                                .children(event_lines)
                                .into_any_element(),
                        );
                    }
                    if showing_workspace {
                        let mut workspace_lines: Vec<AnyElement> = Vec::new();
                        if let Some(error) = self.workflow_workspace_error.clone() {
                            workspace_lines.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error)
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_workspace_loading {
                            workspace_lines.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("正在读取脚本步骤…")
                                    .into_any_element(),
                            );
                        } else if self.workflow_workspace.nodes.is_empty()
                            && self.workflow_workspace_error.is_none()
                        {
                            workspace_lines.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("这个运行还没有脚本步骤记录（或当前内核不支持读取）。")
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_workspace.truncated {
                            workspace_lines.push(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("步骤列表过长，仅显示前 2000 条。")
                                    .into_any_element(),
                            );
                        }
                        for (index, node) in self.workflow_workspace.nodes.iter().enumerate() {
                            let status_color = match node.status.as_str() {
                                "running" => palette.brand,
                                "completed" => palette.success,
                                "failed" => palette.error,
                                _ => palette.ink_subtle,
                            };
                            let mut meta_parts =
                                vec![node.node_ref(), node.kind_label().to_owned()];
                            if let Some(duration) = node.duration_label() {
                                meta_parts.push(duration);
                            }
                            let mut card = v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(px(11.))
                                                .font_bold()
                                                .child(node.display_title()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(rgb(status_color))
                                                .child(node.status_label().to_owned()),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(meta_parts.join(" · ")),
                                );
                            let args = node.args_label();
                            if !args.is_empty() {
                                card = card.child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!("参数：{args}")),
                                );
                            }
                            if let Some(summary) = &node.summary {
                                card = card.child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!("摘要：{}", summary.label())),
                                );
                            }
                            if let Some(error) = &node.error {
                                card = card.child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.error))
                                        .child(error.label()),
                                );
                            }
                            if node.status != "running" {
                                let selected = self.workflow_node_selected.as_ref().is_some_and(
                                    |(site_id, ordinal)| {
                                        site_id == &node.site_id && *ordinal == node.ordinal
                                    },
                                );
                                let site_for_click = node.site_id.clone();
                                let node_ordinal = node.ordinal;
                                card = card.child(
                                    Button::new(format!("workflow-node-result-{index}"))
                                        .ghost()
                                        .compact()
                                        .label(if selected {
                                            "收起正文"
                                        } else {
                                            "查看正文"
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_workflow_node_result(
                                                site_for_click.clone(),
                                                node_ordinal,
                                                cx,
                                            );
                                        })),
                                );
                                if selected {
                                    let mut result_lines: Vec<AnyElement> = Vec::new();
                                    if let Some(error) = self.workflow_node_error.clone() {
                                        result_lines.push(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(rgb(palette.error))
                                                .child(error)
                                                .into_any_element(),
                                        );
                                    }
                                    if self.workflow_node_loading {
                                        result_lines.push(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child("正在读取节点正文…")
                                                .into_any_element(),
                                        );
                                    }
                                    if let Some(node_result) = self.workflow_node_result.clone() {
                                        result_lines.push(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(format!(
                                                    "{} · {}",
                                                    node_result.status_label(),
                                                    node_result.footer_label()
                                                ))
                                                .into_any_element(),
                                        );
                                        if let Some(body) = node_result.body_text() {
                                            result_lines.push(
                                                div()
                                                    .id(format!(
                                                        "workflow-node-result-body-{index}"
                                                    ))
                                                    .max_h(px(220.))
                                                    .overflow_y_scroll()
                                                    .rounded(px(6.))
                                                    .border_1()
                                                    .border_color(rgb(palette.border))
                                                    .bg(rgb(palette.card))
                                                    .p_2()
                                                    .child(div().text_size(px(11.)).child(body))
                                                    .into_any_element(),
                                            );
                                        }
                                    }
                                    if !result_lines.is_empty() {
                                        card = card.child(v_flex().gap_1().children(result_lines));
                                    }
                                }
                            }
                            workspace_lines.push(card.into_any_element());
                        }
                        sections.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .child(div().text_size(px(11.)).font_bold().child(format!(
                                    "脚本步骤 · {}",
                                    self.workflow_workspace.nodes.len()
                                )))
                                .children(workspace_lines)
                                .into_any_element(),
                        );
                    }
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("工作流"))
                            .child(div().flex_1())
                            .child(
                                Button::new("workflow-cycle-scope")
                                    .secondary()
                                    .compact()
                                    .label(format!("范围：{}", self.workflow_scope.label()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cycle_workflow_scope(cx);
                                    })),
                            )
                            .child(
                                Button::new("workflow-refresh")
                                    .secondary()
                                    .compact()
                                    .label("刷新")
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_workflows(cx);
                                    })),
                            )
                            .child(
                                Button::new("workflow-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.workflow_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("workflow-panel-scroll")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let changes_panel: Option<AnyElement> = if self.changes_panel_open {
            let turn_changes = self.conversation_state.turn_change_entries();
            let selected = self.changes_selected;
            let selected_entry = selected
                .and_then(|row_id| turn_changes.iter().find(|entry| entry.row_id == row_id));
            let loading = self.changes_loading;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.changes_error.clone() {
                sections.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if self.draft_mode || turn_changes.is_empty() {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前会话还没有可展示的文件改动。")
                        .into_any_element(),
                );
            } else {
                let mut turn_buttons: Vec<AnyElement> = Vec::new();
                for entry in &turn_changes {
                    let active = selected == Some(entry.row_id);
                    let row_id = entry.row_id;
                    let label = format!("#{} · {}", entry.row_id, entry.summary());
                    let button = Button::new(format!("changes-turn-{row_id}"))
                        .compact()
                        .label(label);
                    let button = if active {
                        button
                            .secondary()
                            .bg(rgb(palette.accent))
                            .text_color(rgb(palette.ink))
                    } else {
                        button.ghost()
                    };
                    turn_buttons.push(
                        button
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.refresh_changes(Some(row_id), cx);
                            }))
                            .into_any_element(),
                    );
                }
                sections.push(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .children(turn_buttons)
                        .into_any_element(),
                );
            }
            if loading {
                sections.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取改动明细…")
                        .into_any_element(),
                );
            }
            for file in &self.changes_report {
                let mut lines: Vec<AnyElement> = Vec::new();
                lines.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(px(12.))
                                .font_bold()
                                .child(file.path.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.success))
                                .child(format!("+{}", file.additions)),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.error))
                                .child(format!("−{}", file.deletions)),
                        )
                        .into_any_element(),
                );
                lines.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(file.tools_label())
                        .into_any_element(),
                );
                if !file.patch_lines.is_empty() {
                    let mut diff_rows: Vec<AnyElement> = Vec::new();
                    for line in file.patch_lines.iter().take(80) {
                        let color = if line.starts_with('+') {
                            palette.success
                        } else if line.starts_with('-') {
                            palette.error
                        } else {
                            palette.ink_subtle
                        };
                        diff_rows.push(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(color))
                                .child(line.clone())
                                .into_any_element(),
                        );
                    }
                    if file.patch_lines.len() > 80 {
                        diff_rows.push(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!("… 其余 {} 行未显示", file.patch_lines.len() - 80))
                                .into_any_element(),
                        );
                    }
                    lines.push(
                        div()
                            .id(format!("changes-diff-{}", file.path))
                            .p_2()
                            .rounded(px(6.))
                            .bg(rgb(palette.sidebar))
                            .child(v_flex().gap_0().children(diff_rows))
                            .into_any_element(),
                    );
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .children(lines)
                        .into_any_element(),
                );
            }
            if let Some(entry) = selected_entry {
                if !entry.can_rewind {
                    sections.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("此轮改动当前不可回退（运行中或已回退）。")
                            .into_any_element(),
                    );
                } else {
                    if let Some(error) = self.rewind_error.clone() {
                        sections.push(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(palette.error))
                                .child(error)
                                .into_any_element(),
                        );
                    }
                    if let Some(notice) = self.rewind_notice.clone() {
                        sections.push(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(palette.success))
                                .child(notice)
                                .into_any_element(),
                        );
                    }
                    if let Some(preview) = &self.rewind_preview {
                        let rewinding = self.rewinding;
                        let confirm = self.rewind_confirm;
                        let mut rewind_rows: Vec<AnyElement> = Vec::new();
                        let status = if preview.can_apply {
                            "可应用"
                        } else {
                            "存在冲突"
                        };
                        rewind_rows.push(
                            div()
                                .font_bold()
                                .text_size(px(12.))
                                .child(format!("文件回退 · {status}"))
                                .into_any_element(),
                        );
                        if !preview.safe_files.is_empty() {
                            rewind_rows.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("可安全回退 · {}", preview.safe_files.len()))
                                    .into_any_element(),
                            );
                            for item in &preview.safe_files {
                                rewind_rows.push(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(px(12.))
                                                .child(item.path.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(rgb(palette.success))
                                                .child(item.action_label().to_owned()),
                                        )
                                        .into_any_element(),
                                );
                            }
                        }
                        if !preview.unsafe_files.is_empty() {
                            rewind_rows.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("无法安全回退 · {}", preview.unsafe_files.len()))
                                    .into_any_element(),
                            );
                            for item in &preview.unsafe_files {
                                let reason = item.reason_label().unwrap_or("无法回退").to_owned();
                                let detail = match &item.message {
                                    Some(message) if !message.trim().is_empty() => {
                                        format!("{reason} · {}", message.trim())
                                    }
                                    _ => reason,
                                };
                                rewind_rows.push(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(px(12.))
                                                .child(item.path.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(rgb(palette.error))
                                                .child(detail),
                                        )
                                        .into_any_element(),
                                );
                            }
                        }
                        if !preview.ignored_files.is_empty() {
                            rewind_rows.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("将忽略 · {}", preview.ignored_files.len()))
                                    .into_any_element(),
                            );
                            for item in &preview.ignored_files {
                                let reason = item.reason_label().unwrap_or("已忽略").to_owned();
                                rewind_rows.push(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(px(12.))
                                                .child(item.path.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(reason),
                                        )
                                        .into_any_element(),
                                );
                            }
                        }
                        if !preview.can_apply {
                            rewind_rows.push(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("存在不安全或冲突项，无法直接应用回退。")
                                    .into_any_element(),
                            );
                        }
                        let apply_disabled =
                            rewinding || !preview.can_apply || preview.safe_files.is_empty();
                        let apply_label = if rewinding {
                            "回退中…".to_owned()
                        } else if confirm {
                            format!("确认回退 {} 个文件", preview.safe_files.len())
                        } else {
                            format!("回退 {} 个文件", preview.safe_files.len())
                        };
                        let mut controls: Vec<AnyElement> = vec![
                            Button::new("rewind-apply")
                                .secondary()
                                .compact()
                                .label(apply_label)
                                .disabled(apply_disabled)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request_rewind_files(cx);
                                }))
                                .into_any_element(),
                        ];
                        if confirm {
                            controls.push(
                                Button::new("rewind-cancel")
                                    .ghost()
                                    .compact()
                                    .label("取消")
                                    .disabled(rewinding)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.rewind_confirm = false;
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                            );
                        }
                        rewind_rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .children(controls)
                                .into_any_element(),
                        );
                        sections.push(
                            v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .children(rewind_rows)
                                .into_any_element(),
                        );
                    }
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("改动"))
                            .child(div().flex_1())
                            .child(
                                Button::new("changes-refresh")
                                    .secondary()
                                    .compact()
                                    .label("刷新")
                                    .disabled(loading || self.rewinding)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_changes(None, cx);
                                    })),
                            )
                            .child(
                                Button::new("changes-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.changes_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("changes-panel-scroll")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let composer_value = self.composer.read(cx).value().to_string();
        let prompt_enhancing = self.prompt_enhancing;
        let slash_panel: Option<AnyElement> = if let Some(query) = slash_query(&composer_value) {
            let mut available_slash_commands = self.slash_commands.clone();
            if self.selected_session.is_some() && !self.draft_mode {
                for (name, hint, description) in [
                    ("side", "/side [首条输入]", "创建辅助对话"),
                    ("btw", "/btw [首条输入]", "创建辅助对话（同 /side）"),
                ] {
                    if !available_slash_commands
                        .iter()
                        .any(|command| command.name.eq_ignore_ascii_case(name))
                    {
                        available_slash_commands.push(SlashCommand {
                            name: name.to_owned(),
                            description: description.to_owned(),
                            input_hint: Some(hint.to_owned()),
                            source: Some("local".to_owned()),
                        });
                    }
                }
            }
            let matches = filter_slash_commands(&available_slash_commands, query);
            if matches.is_empty() {
                None
            } else {
                let mut rows: Vec<AnyElement> = Vec::new();
                for (index, command) in matches.iter().enumerate() {
                    let name_for_click = command.name.clone();
                    let button = Button::new(format!("slash-command-{index}"))
                        .ghost()
                        .compact()
                        .label(format!("/{}", command.name))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_slash_command(&name_for_click, window, cx);
                        }));
                    let button = if let Some(hint) = &command.input_hint {
                        button.tooltip(hint.clone())
                    } else {
                        button
                    };
                    let mut row = h_flex().gap_2().items_center().child(button);
                    if !command.description.is_empty() {
                        row = row.child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(command.description.clone()),
                        );
                    }
                    rows.push(row.into_any_element());
                }
                Some(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .children(rows)
                        .into_any_element(),
                )
            }
        } else {
            None
        };
        let mention_panel: Option<AnyElement> =
            if let Some(trigger) = mentions::find_mention_trigger(&composer_value) {
                let key = mention_catalog_key(
                    &self.workspace,
                    if self.draft_mode {
                        None
                    } else {
                        self.selected_session.as_deref()
                    },
                    self.kernel_generation,
                );
                let loaded = self.mention_catalog_key.as_deref() == Some(key.as_str());
                let mut rows: Vec<AnyElement> = Vec::new();
                if loaded {
                    for (index, plugin) in self
                        .mention_plugin_catalog
                        .iter()
                        .filter(|plugin| {
                            mentions::matches_query(
                                &trigger.query,
                                &[
                                    plugin.name.as_str(),
                                    plugin.display_name.as_str(),
                                    plugin.plugin_id.as_str(),
                                ],
                            )
                        })
                        .take(8)
                        .enumerate()
                    {
                        let canonical = mentions::plugin_mention(plugin);
                        let disabled = !plugin.enabled || plugin.conflicting;
                        let detail = if plugin.conflicting {
                            "同名冲突，不可引用".to_owned()
                        } else if !plugin.enabled {
                            "已停用".to_owned()
                        } else if plugin.description.is_empty() {
                            format!("插件 · {}", plugin.marketplace)
                        } else {
                            format!("插件 · {}", truncate_chars(&plugin.description, 48))
                        };
                        let mut button = Button::new(format!("mention-plugin-{index}"))
                            .ghost()
                            .compact()
                            .label(format!("@{}", plugin.name))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.apply_mention(canonical.clone(), window, cx);
                            }));
                        if disabled {
                            button = button.disabled(true);
                        }
                        rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(button)
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(detail),
                                )
                                .into_any_element(),
                        );
                    }
                    for (index, file) in self
                        .mention_files
                        .iter()
                        .filter(|file| {
                            mentions::matches_query(&trigger.query, &[file.relative.as_str()])
                        })
                        .take(8)
                        .enumerate()
                    {
                        let canonical = mentions::file_mention(&file.relative);
                        let label = truncate_chars(&file.relative, 48);
                        rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new(format!("mention-file-{index}"))
                                        .ghost()
                                        .compact()
                                        .label(format!("@{label}"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.apply_mention(canonical.clone(), window, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(if file.is_dir { "目录" } else { "文件" }),
                                )
                                .into_any_element(),
                        );
                    }
                    for (index, session) in self
                        .sessions
                        .iter()
                        .filter(|session| {
                            self.selected_session.as_deref() != Some(session.id.as_str())
                                && mentions::matches_query(
                                    &trigger.query,
                                    &[session.title.as_str(), session.id.as_str()],
                                )
                        })
                        .take(8)
                        .enumerate()
                    {
                        let canonical = mentions::session_mention(session);
                        let title = truncate_chars(session.title.trim(), 32);
                        rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new(format!("mention-session-{index}"))
                                        .ghost()
                                        .compact()
                                        .label(format!("#{title}"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.apply_mention(canonical.clone(), window, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child("对话"),
                                )
                                .into_any_element(),
                        );
                    }
                }
                if rows.is_empty() {
                    let hint = if !loaded {
                        "正在加载引用目录…".to_owned()
                    } else if let Some(error) = &self.mention_catalog_error {
                        error.clone()
                    } else {
                        "没有匹配的 Plugin、文件或对话。".to_owned()
                    };
                    rows.push(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(hint)
                            .into_any_element(),
                    );
                }
                Some(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("引用 Plugin、文件或对话（@）"),
                        )
                        .children(rows)
                        .into_any_element(),
                )
            } else {
                None
            };
        let mut thought_buttons: Vec<AnyElement> = Vec::new();
        for (index, level) in thought_levels.iter().enumerate() {
            let active = level == &current_thought;
            let level_for_click = level.clone();
            let button = Button::new(format!("thought-{index}"))
                .compact()
                .label(thought_label(level));
            let button = if active {
                button
                    .primary()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
            } else {
                button.ghost()
            };
            thought_buttons.push(
                button
                    .disabled(!thought_controls_enabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_thought_level(&level_for_click, cx);
                    }))
                    .into_any_element(),
            );
        }
        let mut mode_buttons: Vec<AnyElement> = Vec::new();
        for (mode, label) in COLLABORATION_MODES {
            let active = current_mode == mode;
            let button = Button::new(format!("mode-{mode}")).compact().label(label);
            let button = if active {
                button
                    .secondary()
                    .bg(rgb(palette.accent))
                    .text_color(rgb(palette.ink))
            } else {
                button.ghost()
            };
            mode_buttons.push(
                button
                    .disabled(!config_controls_enabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_collaboration_mode(mode, cx);
                    }))
                    .into_any_element(),
            );
        }

        let mut followup_buttons: Vec<AnyElement> = Vec::new();
        for (mode, label) in FOLLOWUP_MODES {
            let active = current_followup == mode;
            let button = Button::new(format!("followup-{mode}"))
                .compact()
                .label(label);
            let button = if active {
                button
                    .secondary()
                    .bg(rgb(palette.accent))
                    .text_color(rgb(palette.ink))
            } else {
                button.ghost()
            };
            followup_buttons.push(
                button
                    .disabled(!followup_controls_enabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_followup_mode(mode, cx);
                    }))
                    .into_any_element(),
            );
        }

        let pending_interactions = self.conversation_state.pending_interactions.clone();
        let interaction_busy = self.interaction_busy.clone();
        let hook_review_busy = self.hook_review_busy;
        let interaction_answers = self.interaction_answers.clone();
        let mut interaction_panels: Vec<AnyElement> = Vec::new();
        for (index, interaction) in pending_interactions.iter().enumerate() {
            let interaction_id = interaction["interactionId"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if interaction_id.is_empty() {
                continue;
            }
            let kind = interaction["kind"].as_str().unwrap_or_default();
            let payload = &interaction["payload"];
            let busy = interaction_busy.as_deref() == Some(interaction_id.as_str());
            let mut panel = v_flex()
                .gap_2()
                .w_full()
                .rounded(px(12.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .p_3();

            match kind {
                "permission" => {
                    let tool = payload["toolName"].as_str().unwrap_or("工具");
                    panel = panel.child(
                        div()
                            .font_bold()
                            .text_color(rgb(palette.primary))
                            .child(format!("权限请求 · {tool}")),
                    );
                    if let Some(summary) = payload["summary"].as_str().map(str::trim)
                        && !summary.is_empty()
                    {
                        panel = panel.child(div().text_size(px(12.)).child(summary.to_owned()));
                    }
                    if let Some(detail) = format_permission_detail(&payload["detail"]) {
                        panel = panel.child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(detail),
                        );
                    }
                    let permission_feedback_enabled = payload["freeText"].as_bool() == Some(true);
                    if permission_feedback_enabled {
                        panel = panel.child(
                            div()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .px_2()
                                .py_1()
                                .child(
                                    Textarea::new(&self.permission_feedback)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(36.)),
                                ),
                        );
                    }
                    let mut options: Vec<&Value> = payload["options"]
                        .as_array()
                        .map(|options| options.iter().collect())
                        .unwrap_or_default();
                    if let Some(full) = payload
                        .get("fullAccessOption")
                        .filter(|value| value.is_object())
                    {
                        let full_id = full["optionId"].as_str();
                        if !options
                            .iter()
                            .any(|option| option["optionId"].as_str() == full_id)
                        {
                            options.push(full);
                        }
                    }
                    let mut buttons = Vec::new();
                    for (option_index, option) in options.into_iter().enumerate() {
                        let option_id = option["optionId"].as_str().unwrap_or_default().to_owned();
                        if option_id.is_empty() {
                            continue;
                        }
                        let label = option["label"].as_str().unwrap_or("选项").to_owned();
                        let primary = option["kind"].as_str() != Some("deny");
                        let id_for_click = interaction_id.clone();
                        let button = interaction_option_button(
                            palette,
                            label,
                            primary,
                            busy,
                            format!("perm-{index}-{option_index}"),
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.respond_permission(
                                    id_for_click.clone(),
                                    option_id.clone(),
                                    window,
                                    cx,
                                );
                            },
                        ));
                        buttons.push(button.into_any_element());
                    }
                    if !buttons.is_empty() {
                        panel = panel.child(h_flex().gap_2().children(buttons));
                    }
                }
                "userInput" => {
                    let tool = payload["toolName"].as_str().unwrap_or_default();
                    let prompt = payload["prompt"].as_str().unwrap_or("需要你的回答");
                    let title = if tool.eq_ignore_ascii_case("exitplanmode") {
                        "计划审批"
                    } else if tool.eq_ignore_ascii_case("askuserquestion") {
                        "需要你的回答"
                    } else {
                        "需要你的输入"
                    };
                    panel = panel.child(
                        div()
                            .font_bold()
                            .text_color(rgb(palette.primary))
                            .child(title),
                    );
                    if let Some(seconds) = auto_resolution_countdown(interaction, render_now) {
                        panel = panel.child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!(
                                    "将在 {seconds} 秒后自动继续 · 点击选项或提交即暂停"
                                )),
                        );
                    }
                    let questions = payload["questions"].as_array().cloned().unwrap_or_default();
                    if questions.is_empty() {
                        panel = panel.child(div().text_size(px(12.)).child(prompt.to_owned()));
                    } else if tool.eq_ignore_ascii_case("exitplanmode")
                        && let Some(plan) = payload["input"]["plan"].as_str()
                    {
                        let preview: String = plan.chars().take(600).collect();
                        panel = panel.child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(preview),
                        );
                    }
                    for (question_index, question) in questions.iter().enumerate() {
                        let Some(question_text) = question["question"].as_str() else {
                            continue;
                        };
                        let header = question["header"].as_str().unwrap_or("问题");
                        panel = panel.child(
                            v_flex()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(header.to_owned()),
                                )
                                .child(div().text_size(px(13.)).child(question_text.to_owned())),
                        );
                        let multi_select = question["multiSelect"].as_bool() == Some(true);
                        let selected_values = interaction_answers
                            .get(&interaction_answer_key(&interaction_id, question_text))
                            .cloned()
                            .unwrap_or_default();
                        let mut buttons = Vec::new();
                        if let Some(options) = question["options"].as_array() {
                            for (option_index, option) in options.iter().enumerate() {
                                let value = option["value"]
                                    .as_str()
                                    .or_else(|| option["label"].as_str())
                                    .unwrap_or_default()
                                    .to_owned();
                                if value.is_empty() {
                                    continue;
                                }
                                let mut label_base =
                                    option["label"].as_str().unwrap_or(&value).to_owned();
                                if let Some(description) =
                                    option["description"].as_str().map(str::trim)
                                    && !description.is_empty()
                                {
                                    label_base = format!("{label_base} · {description}");
                                }
                                let is_selected =
                                    selected_values.iter().any(|entry| entry == &value);
                                let label = if is_selected {
                                    format!("✓ {label_base}")
                                } else {
                                    label_base
                                };
                                let id_for_click = interaction_id.clone();
                                let question_for_click = question_text.to_owned();
                                let questions_for_click = questions.clone();
                                let button = interaction_option_button(
                                    palette,
                                    label,
                                    is_selected,
                                    busy,
                                    format!("input-{index}-{question_index}-{option_index}"),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.answer_question_option(
                                        id_for_click.clone(),
                                        question_for_click.clone(),
                                        value.clone(),
                                        questions_for_click.clone(),
                                        multi_select,
                                        cx,
                                    );
                                }));
                                buttons.push(button.into_any_element());
                            }
                        }
                        if !buttons.is_empty() {
                            panel = panel.child(h_flex().gap_2().children(buttons));
                        }
                    }
                    let mut actions = Vec::new();
                    let id_for_decline = interaction_id.clone();
                    actions.push(
                        interaction_option_button(
                            palette,
                            "拒绝 / 跳过".to_owned(),
                            false,
                            busy,
                            format!("input-decline-{index}"),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.respond_interaction(
                                id_for_decline.clone(),
                                json!({"action": "decline"}),
                                cx,
                            );
                        }))
                        .into_any_element(),
                    );
                    if !questions.is_empty() {
                        let id_for_submit = interaction_id.clone();
                        let questions_for_submit = questions.clone();
                        let has_selection = questions.iter().any(|question| {
                            question["question"]
                                .as_str()
                                .and_then(|text| {
                                    interaction_answers
                                        .get(&interaction_answer_key(&interaction_id, text))
                                })
                                .is_some_and(|selected| !selected.is_empty())
                        });
                        actions.push(
                            interaction_option_button(
                                palette,
                                "提交回答".to_owned(),
                                has_selection,
                                busy,
                                format!("input-submit-{index}"),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.submit_question_answers(
                                    id_for_submit.clone(),
                                    questions_for_submit.clone(),
                                    cx,
                                );
                            }))
                            .into_any_element(),
                        );
                    }
                    if payload["freeText"].as_bool() == Some(true) {
                        actions.push(
                            interaction_option_button(
                                palette,
                                "发送下方输入".to_owned(),
                                true,
                                busy,
                                format!("input-reply-{index}"),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_interaction_reply(window, cx);
                            }))
                            .into_any_element(),
                        );
                    }
                    panel = panel.child(h_flex().gap_2().children(actions));
                    if payload["freeText"].as_bool() == Some(true) {
                        panel = panel.child(
                            div()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .px_2()
                                .py_1()
                                .child(
                                    Textarea::new(&self.interaction_reply)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(40.)),
                                ),
                        );
                    }
                }
                "workspaceHookReview" => {
                    if let Some(request) = parse_hook_review_request(payload) {
                        panel = panel.child(
                            div()
                                .font_bold()
                                .text_color(rgb(palette.primary))
                                .child(format!("工作区 Hook 审核 · {}", request.workspace_label)),
                        );
                        panel = panel.child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.error))
                                .child(
                                    "工作区 Hook 会在本机会话中执行命令；请核对来源、触发事件与完整命令后再信任。",
                                ),
                        );
                        panel = panel.child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!(
                                    "事件 {} · Hook {} · 待审 {} · 第 {} 代",
                                    request.event_count,
                                    request.hook_count,
                                    request.pending_count,
                                    request.generation
                                )),
                        );
                        if !request.source_files.is_empty() {
                            panel = panel.child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(format!("来源：{}", request.source_files.join("、"))),
                            );
                        }
                        let mut item_cards: Vec<AnyElement> = Vec::new();
                        for (item_index, item) in request.items.iter().enumerate() {
                            let mut card = v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(px(12.))
                                                .font_bold()
                                                .child(item.display_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(rgb(if item.can_trust() {
                                                    palette.error
                                                } else {
                                                    palette.ink_subtle
                                                }))
                                                .child(item.trust_label().to_owned()),
                                        ),
                                )
                                .child(div().text_size(px(11.)).child(item.display_command.clone()))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(item.meta_label()),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(format!("来源：{}", item.source_path)),
                                );
                            let mut actions: Vec<AnyElement> = Vec::new();
                            if item.can_trust() {
                                let request_for_click = request.clone();
                                let item_id = item.review_item_id.clone();
                                actions.push(
                                    Button::new(format!(
                                        "hook-trust-{}-{item_index}",
                                        request.interaction_id
                                    ))
                                    .secondary()
                                    .compact()
                                    .label("信任")
                                    .disabled(hook_review_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trust_hook_items(
                                            &request_for_click,
                                            vec![item_id.clone()],
                                            cx,
                                        );
                                    }))
                                    .into_any_element(),
                                );
                            }
                            if item.editable {
                                let request_for_click = request.clone();
                                let item_id = item.review_item_id.clone();
                                let enabled = !item.configured_enabled;
                                actions.push(
                                    Button::new(format!(
                                        "hook-toggle-{}-{item_index}",
                                        request.interaction_id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label(if item.configured_enabled {
                                        "禁用"
                                    } else {
                                        "启用"
                                    })
                                    .disabled(hook_review_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_hook_item(
                                            &request_for_click,
                                            &item_id,
                                            enabled,
                                            cx,
                                        );
                                    }))
                                    .into_any_element(),
                                );
                            }
                            if item.can_revoke() {
                                let request_for_click = request.clone();
                                let item_id = item.review_item_id.clone();
                                actions.push(
                                    Button::new(format!(
                                        "hook-revoke-{}-{item_index}",
                                        request.interaction_id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label("撤销信任")
                                    .disabled(hook_review_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.revoke_hook_items(
                                            &request_for_click,
                                            vec![item_id.clone()],
                                            cx,
                                        );
                                    }))
                                    .into_any_element(),
                                );
                            }
                            if !actions.is_empty() {
                                card = card.child(h_flex().gap_2().children(actions));
                            }
                            item_cards.push(card.into_any_element());
                        }
                        panel = panel.child(v_flex().gap_2().children(item_cards));
                        let trustable = request.trustable_item_ids();
                        if trustable.len() > 1 {
                            let request_for_click = request.clone();
                            panel = panel.child(
                                h_flex().gap_2().child(
                                    Button::new(format!(
                                        "hook-trust-all-{}",
                                        request.interaction_id
                                    ))
                                    .secondary()
                                    .compact()
                                    .label(format!("信任全部待审（{}）", trustable.len()))
                                    .disabled(hook_review_busy)
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            let ids = request_for_click.trustable_item_ids();
                                            this.trust_hook_items(&request_for_click, ids, cx);
                                        },
                                    )),
                                ),
                            );
                        }
                    } else {
                        panel = panel.child(
                            div()
                                .font_bold()
                                .text_color(rgb(palette.primary))
                                .child("工作区 Hook 审核"),
                        );
                        panel =
                            panel.child(div().text_size(px(12.)).child(
                                "工作区 Hook 审核载荷无法解析；请刷新会话或重启内核后重试。",
                            ));
                    }
                }
                _ => {}
            }
            interaction_panels.push(panel.into_any_element());
        }

        let search_query = self.session_search.read(cx).value().trim().to_lowercase();
        let mut display_indices: Vec<usize> = self
            .sessions
            .iter()
            .enumerate()
            .filter_map(|(index, session)| {
                let archived = self.task_index.is_archived(&session.id);
                let matches_filter = if self.session_filter == SessionFilter::Archived {
                    archived
                } else {
                    !archived && self.session_filter.matches(session)
                };
                if !matches_filter {
                    return None;
                }
                if !search_query.is_empty()
                    && !session.title.to_lowercase().contains(search_query.as_str())
                {
                    return None;
                }
                Some(index)
            })
            .collect();
        display_indices
            .sort_by_key(|&index| (!self.task_index.is_pinned(&self.sessions[index].id), index));
        let mut session_items = Vec::with_capacity(display_indices.len());
        let mut visible_session_count = 0;
        for index in display_indices {
            let session = &self.sessions[index];
            visible_session_count += 1;
            let active = self.selected_session.as_deref() == Some(session.id.as_str());
            let pinned = self.task_index.is_pinned(&session.id);
            let mut title = if session.pending_kind.is_some() {
                format!("● {}", session.title)
            } else if session.is_running() {
                format!("◐ {}", session.title)
            } else {
                session.title.clone()
            };
            if pinned {
                title = format!("★ {title}");
            }
            session_items.push(
                SidebarMenuItem::new(title)
                    .icon(IconName::Inbox)
                    .active(active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_session(index, cx);
                    })),
            );
        }

        let mut workspace_items = Vec::new();
        if self.workspace_menu_open {
            for workspace in &self.workspaces {
                let active = workspace == &self.workspace;
                let target = workspace.clone();
                workspace_items.push(
                    SidebarMenuItem::new(workspace_display_name(workspace))
                        .icon(IconName::Folder)
                        .active(active)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.switch_workspace(target.clone(), cx);
                        })),
                );
            }
        }

        let mut filter_buttons: Vec<AnyElement> = Vec::new();
        for filter in SessionFilter::ALL {
            let active = self.session_filter == filter;
            let button = Button::new(format!("session-filter-{}", filter.label()))
                .compact()
                .label(filter.label());
            let button = if active {
                button
                    .secondary()
                    .bg(rgb(palette.accent))
                    .text_color(rgb(palette.ink))
            } else {
                button.ghost()
            };
            filter_buttons.push(
                button
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.session_filter = filter;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }

        let mut sidebar = Sidebar::new("nibi-sidebar")
            .collapsible(SidebarCollapsible::Icon)
            .collapsed(sidebar_collapsed)
            .w(px(256.))
            .bg(rgb(palette.sidebar))
            .header(
                SidebarHeader::new().child(
                    v_flex()
                        .w_full()
                        .gap_2()
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size_7()
                                        .flex_shrink_0()
                                        .rounded(px(7.))
                                        .bg(rgb(palette.brand))
                                        .text_color(rgb(palette.primary_foreground))
                                        .child(Icon::new(IconName::GalleryVerticalEnd)),
                                )
                                .when(!sidebar_collapsed, |this| {
                                    this.child(
                                        v_flex()
                                            .flex_1()
                                            .overflow_hidden()
                                            .child(div().font_bold().child("NIBI"))
                                            .child(
                                                div()
                                                    .text_size(px(11.))
                                                    .text_color(rgb(palette.ink_subtle))
                                                    .child("原生桌面壳"),
                                            ),
                                    )
                                    .child(
                                        Button::new("new-session")
                                            .ghost()
                                            .icon(IconName::Plus)
                                            .tooltip("新建任务")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.start_new_session(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("subagent-panel-toggle")
                                            .ghost()
                                            .icon(IconName::Bot)
                                            .tooltip("子代理")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_subagent_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("attachment-panel-toggle")
                                            .ghost()
                                            .icon(IconName::FileText)
                                            .tooltip("会话附件")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_attachment_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("artifact-panel-toggle")
                                            .ghost()
                                            .icon(IconName::File)
                                            .tooltip("本会话产物")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_artifact_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("workflow-panel-toggle")
                                            .ghost()
                                            .icon(IconName::Network)
                                            .tooltip("工作流")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_workflow_panel(cx);
                                            })),
                                    )
                                }),
                        )
                        .when(!sidebar_collapsed, |this| {
                            this.child(
                                div()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .px_2()
                                    .py_1()
                                    .child(
                                        Textarea::new(&self.session_search)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(30.)),
                                    ),
                            )
                            .child(h_flex().w_full().gap_1().children(filter_buttons))
                        }),
                ),
            );
        if !workspace_items.is_empty() {
            sidebar = sidebar.child(
                SidebarGroup::new("工作区").child(SidebarMenu::new().children(workspace_items)),
            );
        }
        let session_header = if self.session_filter != SessionFilter::All {
            format!(
                "会话 · {} · {visible_session_count}/{}",
                self.session_filter.label(),
                self.sessions.len()
            )
        } else if search_query.is_empty() {
            format!("会话 · {}", self.sessions.len())
        } else {
            format!("会话 · {visible_session_count}/{}", self.sessions.len())
        };
        let sidebar = sidebar
            .child(
                SidebarGroup::new(session_header).child(SidebarMenu::new().children(session_items)),
            )
            .footer(
                SidebarFooter::new().child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("account-panel-toggle")
                                .ghost()
                                .compact()
                                .icon(IconName::CircleUser)
                                .tooltip("NIBI 账号")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_account_panel(cx);
                                })),
                        )
                        .when(!sidebar_collapsed, |this| {
                            this.child(
                                v_flex()
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(
                                        Button::new("workspace-switcher")
                                            .ghost()
                                            .icon(IconName::Folder)
                                            .label(workspace_name)
                                            .tooltip("切换工作区")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.workspace_menu_open =
                                                    !this.workspace_menu_open;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(kernel_footer),
                                    ),
                            )
                        }),
                ),
            );

        h_flex()
            .size_full()
            .bg(rgb(palette.paper))
            .text_color(rgb(palette.ink))
            .child(sidebar)
            .child(
                v_flex()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .h(px(56.))
                            .flex_shrink_0()
                            .items_center()
                            .gap_3()
                            .px_5()
                            .border_b_1()
                            .border_color(rgb(palette.border))
                            .child(
                                SidebarToggleButton::new()
                                    .collapsed(sidebar_collapsed)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sidebar_collapsed = !this.sidebar_collapsed;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .min_w_0()
                                    .child(div().font_bold().child("NIBI-Client"))
                                    .child(div().text_color(rgb(palette.ink_subtle)).child("/"))
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(selected_title),
                                    ),
                            )
                            .child(div().flex_1())
                            .when(show_session_actions, |this| {
                                this.child(
                                    Button::new("compact-session")
                                        .ghost()
                                        .compact()
                                        .label("压缩")
                                        .tooltip("压缩上下文")
                                        .disabled(!can_compact_session)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.compact_session(cx);
                                        })),
                                )
                                .child(
                                    Button::new("retry-last-turn")
                                        .ghost()
                                        .compact()
                                        .label(if retrying_turn {
                                            "重试中…"
                                        } else if retry_confirm {
                                            "确认重试"
                                        } else {
                                            "重试"
                                        })
                                        .tooltip("回退最后一条助手回复并用原输入重试")
                                        .disabled(!can_retry_turn)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.retry_last_turn(cx);
                                        })),
                                )
                                .child(
                                    Button::new("edit-last-query")
                                        .ghost()
                                        .compact()
                                        .label("编辑上一条")
                                        .tooltip("把最后一条用户输入载入输入框并重发")
                                        .disabled(!can_edit_query)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.begin_edit_last_query(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("quote-selection")
                                        .ghost()
                                        .compact()
                                        .label("引用选区")
                                        .tooltip("把会话中选中的文字作为引用加入下一条消息")
                                        .disabled(!can_quote_selection)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.quote_selection(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("copy-latest-reply")
                                        .ghost()
                                        .compact()
                                        .label("复制回复")
                                        .tooltip("复制最后一条助手回复")
                                        .disabled(!can_copy_reply)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(text) = latest_reply_for_copy.clone() {
                                                this.copy_latest_reply(text, cx);
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("export-conversation")
                                        .ghost()
                                        .compact()
                                        .label("导出")
                                        .tooltip("导出会话为 Markdown 文件")
                                        .disabled(!can_edit_session || sending)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.export_conversation_markdown(cx);
                                        })),
                                )
                                .child(
                                    Button::new("restart-session")
                                        .ghost()
                                        .compact()
                                        .label(if restarting {
                                            "重启中…"
                                        } else if restart_confirm {
                                            "确认重启"
                                        } else {
                                            "重启"
                                        })
                                        .tooltip("重启当前会话运行实例")
                                        .disabled(!can_restart_session)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.restart_session(cx);
                                        })),
                                )
                                .child(
                                    Button::new("fork-assistant")
                                        .ghost()
                                        .compact()
                                        .label(if forking { "分叉中…" } else { "分叉" })
                                        .tooltip("从最后一条助手回复分叉新会话")
                                        .disabled(!can_fork)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.fork_session(cx);
                                        })),
                                )
                                .when(has_feedback_target, |this| {
                                    let liked = feedback_current.as_deref() == Some("like");
                                    let disliked =
                                        feedback_current.as_deref() == Some("dislike");
                                    this.child(
                                        Button::new("assistant-feedback-like")
                                            .ghost()
                                            .compact()
                                            .label(if liked { "已赞" } else { "赞" })
                                            .tooltip("赞这条助手回复")
                                            .disabled(!can_feedback)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_assistant_feedback("like", cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("assistant-feedback-dislike")
                                            .ghost()
                                            .compact()
                                            .label(if disliked { "已踩" } else { "踩" })
                                            .tooltip("踩这条助手回复")
                                            .disabled(!can_feedback)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_assistant_feedback("dislike", cx);
                                            })),
                                    )
                                })
                                .when_some(goal_action, |this, (id, label, allowed)| {
                                    let toggle_goal = can_edit_session
                                        && allowed
                                        && !sending
                                        && !stopping;
                                    let pause = id == "pause-goal";
                                    this.child(
                                        Button::new(id)
                                            .ghost()
                                            .compact()
                                            .label(label)
                                            .disabled(!toggle_goal)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if pause {
                                                    this.pause_goal(cx);
                                                } else {
                                                    this.resume_goal(cx);
                                                }
                                            })),
                                    )
                                })
                                .child(
                                    Button::new("pin-session")
                                        .ghost()
                                        .compact()
                                        .label(if selected_pinned {
                                            "取消置顶"
                                        } else {
                                            "置顶"
                                        })
                                        .disabled(!can_edit_session || sending || stopping)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_pin_session(cx);
                                        })),
                                )
                                .child(
                                    Button::new("archive-session")
                                        .ghost()
                                        .compact()
                                        .label(if selected_archived {
                                            "取消归档"
                                        } else {
                                            "归档"
                                        })
                                        .disabled(!can_edit_session || sending || stopping)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_archive_session(cx);
                                        })),
                                )
                                .child(
                                    Button::new("rename-session")
                                        .ghost()
                                        .compact()
                                        .label("重命名")
                                        .disabled(!can_edit_session)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.begin_rename(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("delete-session")
                                        .ghost()
                                        .compact()
                                        .label(if deleting { "删除中…" } else { "删除" })
                                        .disabled(!can_delete_session)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.rename_mode = false;
                                            this.delete_confirm = !this.delete_confirm;
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                Button::new("provider-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label("Provider")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_provider_panel(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("usage-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label("用量")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_usage_panel(cx);
                                    })),
                            )
                            .child(
                                Button::new("debug-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label("诊断")
                                    .tooltip("会话诊断")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_debug_panel(cx);
                                    })),
                            )
                            .child(
                                Button::new("plans-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label("计划")
                                    .tooltip("历史计划")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_plans_panel(cx);
                                    })),
                            )
                            .child(
                                Button::new("file-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label("文件")
                                    .tooltip("工作区文件")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_file_panel(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("git-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label("Git")
                                    .tooltip("工作区 Git 仓库")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_git_panel(cx);
                                    })),
                            )
                            .child(
                                Button::new("changes-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label("改动")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_changes_panel(cx);
                                    })),
                            )
                            .child(
                                Button::new("resource-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label("插件/MCP")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_resource_panel(cx);
                                    })),
                            )
                            .child(
                                Button::new("settings-toggle")
                                    .ghost()
                                    .compact()
                                    .label("设置")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_settings_menu(window, cx);
                                    })),
                            )
                            .when(kernel_failed, |this| {
                                this.child(
                                    Button::new("reconnect-kernel")
                                        .secondary()
                                        .compact()
                                        .label("重连")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reconnect_kernel(cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new("theme-toggle")
                                    .ghost()
                                    .compact()
                                    .icon(IconName::Palette)
                                    .tooltip(theme_tooltip)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.theme = this.theme.next();
                                        theme::save_theme(this.theme);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(999.))
                                    .bg(rgb(palette.accent))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .child(div().size_2().rounded(px(999.)).bg(rgb(dot_color)))
                                    .child(
                                        div()
                                            .max_w(px(420.))
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_size(px(11.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(status_text),
                                    ),
                            ),
                    )
                    .when(rename_mode, |this| {
                        this.child(
                            h_flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap_2()
                                .px_5()
                                .py_2()
                                .bg(rgb(palette.accent))
                                .border_b_1()
                                .border_color(rgb(palette.border))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(rgb(palette.border))
                                        .bg(rgb(palette.card))
                                        .px_2()
                                        .py_1()
                                        .child(
                                            Textarea::new(&self.rename_input)
                                                .appearance(false)
                                                .bordered(false)
                                                .h(px(34.)),
                                        ),
                                )
                                .child(
                                    Button::new("rename-save")
                                        .primary()
                                        .compact()
                                        .bg(rgb(palette.primary))
                                        .text_color(rgb(palette.primary_foreground))
                                        .label("保存")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.submit_rename(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("rename-cancel")
                                        .secondary()
                                        .compact()
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.rename_mode = false;
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .when(delete_confirm, |this| {
                        let confirm_archived = selected_archived;
                        this.child(
                            h_flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap_2()
                                .px_5()
                                .py_2()
                                .bg(rgb(palette.error_bg))
                                .border_b_1()
                                .border_color(rgb(palette.border))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(12.))
                                        .text_color(rgb(palette.error))
                                        .child(if confirm_archived {
                                            format!(
                                                "确认永久删除归档会话「{delete_title}」？此操作会删除会话数据与文件且不可恢复。"
                                            )
                                        } else {
                                            format!(
                                                "确认删除会话「{delete_title}」？此操作会关闭会话并将其软删除。"
                                            )
                                        }),
                                )
                                .child(
                                    Button::new("delete-cancel")
                                        .secondary()
                                        .compact()
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.delete_confirm = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("delete-confirm")
                                        .secondary()
                                        .compact()
                                        .label(if confirm_archived {
                                            "预览并永久删除"
                                        } else {
                                            "确认删除"
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if confirm_archived {
                                                this.preview_session_deletion(cx);
                                            } else {
                                                this.delete_selected_session(cx);
                                            }
                                        })),
                                ),
                        )
                    })
                    .when_some(deletion_panel, |this, panel| this.child(panel))
                    .when_some(status_notice, |this, notice| {
                        this.child(
                            div()
                                .flex_shrink_0()
                                .px_5()
                                .py_2()
                                .bg(rgb(palette.error_bg))
                                .border_b_1()
                                .border_color(rgb(palette.border))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(palette.error))
                                        .child(notice),
                                ),
                        )
                    })
                    .when_some(settings_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(resources_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(usage_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(account_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(subagent_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(attachment_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(file_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(git_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(storage_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(debug_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(plans_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(artifact_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(workflow_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(changes_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(provider_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(context_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .child(
                        div()
                            .id("conversation-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .child(
                                div()
                                    .max_w(px(820.))
                                    .w_full()
                                    .mx_auto()
                                    .px_6()
                                    .py_8()
                                    .when(has_older_rows || loading_older, |this| {
                                        this.child(
                                            h_flex()
                                                .justify_center()
                                                .pb_4()
                                                .child(
                                                    Button::new("load-older-messages")
                                                        .secondary()
                                                        .compact()
                                                        .label(if loading_older {
                                                            "加载中…"
                                                        } else {
                                                            "加载更早消息"
                                                        })
                                                        .disabled(loading_older)
                                                        .on_click(cx.listener(
                                                            |this, _, _, cx| {
                                                                this.load_older_messages(cx);
                                                            },
                                                        )),
                                                ),
                                        )
                                    })
                                    .child(
                                        TextView::new(&self.conversation)
                                            .selectable(true)
                                            .stream_fade(true),
                                    ),
                            ),
                    )
                    .when(!interaction_panels.is_empty(), |this| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                v_flex()
                                    .gap_2()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .children(interaction_panels),
                            ),
                        )
                    })
                    .when_some(goal_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(plan_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(queue_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(background_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when(!status_banners.is_empty(), |this| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                v_flex()
                                    .gap_2()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .children(status_banners),
                            ),
                        )
                    })
                    .child(
                        div().flex_shrink_0().px_6().pb_5().pt_3().child(
                            div()
                                .w_full()
                                .max_w(px(820.))
                                .mx_auto()
                                .rounded(px(14.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .p_3()
                                .child(
                                    v_flex()
                                        .gap_2()
                                        .when(editing_composer_active, |this| {
                                            let edit_banner = if editing_queue_active {
                                                "正在编辑队列项 · 发送后将更新排队内容"
                                            } else {
                                                "正在编辑上一条输入 · 发送后将回退该轮并重发"
                                            };
                                            this.child(
                                                h_flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .p_2()
                                                    .rounded(px(8.))
                                                    .bg(rgb(palette.accent))
                                                    .child(
                                                        div()
                                                            .text_size(px(11.))
                                                            .text_color(rgb(palette.ink))
                                                            .child(edit_banner),
                                                    )
                                                    .child(
                                                        Button::new("edit-cancel")
                                                            .ghost()
                                                            .compact()
                                                            .label("取消编辑")
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.cancel_edit_query(
                                                                        window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    ),
                                            )
                                        })
                                        .when_some(slash_panel, |this, panel| {
                                            this.child(panel)
                                        })
                                        .when_some(mention_panel, |this, panel| {
                                            this.child(panel)
                                        })
                                        .when_some(model_picker_panel, |this, panel| {
                                            this.child(panel)
                                        })
                                        .when(!attachment_chips.is_empty(), move |this| {
                                            this.child(
                                                h_flex()
                                                    .flex_wrap()
                                                    .gap_2()
                                                    .children(attachment_chips),
                                            )
                                        })
                                        .when(!additional_directory_chips.is_empty(), move |this| {
                                            this.child(
                                                h_flex()
                                                    .flex_wrap()
                                                    .gap_2()
                                                    .children(additional_directory_chips),
                                            )
                                        })
                                        .when(!quote_chips.is_empty(), move |this| {
                                            this.child(
                                                h_flex()
                                                    .flex_wrap()
                                                    .gap_2()
                                                    .children(quote_chips),
                                            )
                                        })
                                        .when_some(quote_comment_editor, |this, editor| {
                                            this.child(editor)
                                        })
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_2()
                                                .child(
                                                    h_flex()
                                                        .gap_1()
                                                        .items_center()
                                                        .min_w_0()
                                                        .child(
                                                            Button::new("attach-files")
                                                                .ghost()
                                                                .compact()
                                                                .label("附件")
                                                                .tooltip("添加附件")
                                                                .disabled(sending || stopping)
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.attach_files(cx);
                                                                    },
                                                                )),
                                                        )
                                                        .child(
                                                            Button::new("paste-clipboard")
                                                                .ghost()
                                                                .compact()
                                                                .label("粘贴")
                                                                .tooltip("粘贴剪贴板中的图片或文件")
                                                                .disabled(sending || stopping)
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.paste_clipboard_attachments(
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                        )
                                                        .when(draft_mode, |this| {
                                                            this.child(
                                                                Button::new("attach-directories")
                                                                    .ghost()
                                                                    .compact()
                                                                    .label("附加目录")
                                                                    .tooltip("为新会话添加附加工作目录")
                                                                    .disabled(sending || stopping)
                                                                    .on_click(cx.listener(
                                                                        |this, _, _, cx| {
                                                                            this.attach_directories(
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                            )
                                                        })
                                                        .child(
                                                            Button::new("prompt-enhance")
                                                                .ghost()
                                                                .compact()
                                                                .label(if prompt_enhancing {
                                                                    "停止增强"
                                                                } else {
                                                                    "增强提示"
                                                                })
                                                                .tooltip("用模型润色当前草稿")
                                                                .disabled(
                                                                    sending
                                                                        || stopping
                                                                        || (!prompt_enhancing
                                                                            && composer_value
                                                                                .trim()
                                                                                .is_empty()),
                                                                )
                                                                .on_click(cx.listener(
                                                                    |this, _, window, cx| {
                                                                        if this.prompt_enhancing {
                                                                            this.cancel_prompt_enhance(cx);
                                                                        } else {
                                                                            this.start_prompt_enhance(
                                                                                window, cx,
                                                                            );
                                                                        }
                                                                    },
                                                                )),
                                                        )
                                                        .child(
                                                            Button::new("model-picker")
                                                                .ghost()
                                                                .compact()
                                                                .label(format!(
                                                                    "模型 · {model_label}"
                                                                ))
                                                                .tooltip("切换模型")
                                                                .disabled(!model_picker_enabled)
                                                                .on_click(cx.listener(
                                                                    |this, _, window, cx| {
                                                                        this.models =
                                                                            load_model_catalog();
                                                                        this.model_menu_open =
                                                                            !this.model_menu_open;
                                                                        if this.model_menu_open {
                                                                            this.model_search.update(
                                                                                cx,
                                                                                |state, cx| {
                                                                                    state.set_value(
                                                                                        "", window, cx,
                                                                                    )
                                                                                },
                                                                            );
                                                                        }
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                        )
                                                        .when(
                                                            !thought_buttons.is_empty(),
                                                            |this| {
                                                                this.child(
                                                                    div()
                                                                        .text_size(px(11.))
                                                                        .text_color(rgb(
                                                                            palette.ink_subtle
                                                                        ))
                                                                        .child("思考"),
                                                                )
                                                                .children(thought_buttons)
                                                            },
                                                        ),
                                                )
                                                .child(
                                                    h_flex()
                                                        .gap_1()
                                                        .items_center()
                                                        .child(
                                                            div()
                                                                .text_size(px(11.))
                                                                .text_color(rgb(
                                                                    palette.ink_subtle,
                                                                ))
                                                                .child("跟进"),
                                                        )
                                                        .children(followup_buttons)
                                                        .children(mode_buttons),
                                                ),
                                        )
                                        .child(
                                            Textarea::new(&self.composer)
                                                .appearance(false)
                                                .bordered(false)
                                                .h(px(64.)),
                                        )
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    h_flex()
                                                        .gap_3()
                                                        .items_center()
                                                        .min_w_0()
                                                        .child(
                                                            div()
                                                                .text_size(px(11.))
                                                                .text_color(rgb(
                                                                    palette.ink_subtle,
                                                                ))
                                                                .child(if sending {
                                                                    "正在发送…"
                                                                } else if editing_queue_active {
                                                                    "Enter 保存队列修改 · Shift+Enter 换行"
                                                                } else if editing_query_active {
                                                                    "Enter 保存并重发 · Shift+Enter 换行"
                                                                } else {
                                                                    "Enter 发送 · Shift+Enter 换行"
                                                                }),
                                                        )
                                                        .when_some(goal_label, |this, label| {
                                                            this.child(
                                                                div()
                                                                    .max_w(px(240.))
                                                                    .overflow_hidden()
                                                                    .text_ellipsis()
                                                                    .text_size(px(11.))
                                                                    .text_color(rgb(
                                                                        palette.ink_subtle,
                                                                    ))
                                                                    .child(label),
                                                            )
                                                        })
                                                        .when_some(plan_label, |this, label| {
                                                            this.child(
                                                                div()
                                                                    .text_size(px(11.))
                                                                    .text_color(rgb(
                                                                        palette.ink_subtle,
                                                                    ))
                                                                    .child(label),
                                                            )
                                                        })
                                                        .when_some(usage_label, |this, label| {
                                                            this.child(
                                                                Button::new(
                                                                    "context-panel-toggle",
                                                                )
                                                                .ghost()
                                                                .compact()
                                                                .label(label)
                                                                .tooltip("查看上下文占用明细")
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.context_panel_open =
                                                                            !this.context_panel_open;
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            )
                                                        }),
                                                )
                                                .child(
                                                    h_flex()
                                                        .gap_2()
                                                        .items_center()
                                                        .when(can_stop, |this| {
                                                            this.child(
                                                                Button::new("stop")
                                                                    .secondary()
                                                                    .label(if stopping {
                                                                        "停止中…"
                                                                    } else {
                                                                        "停止"
                                                                    })
                                                                    .disabled(stopping)
                                                                    .on_click(cx.listener(
                                                                        |this, _, _, cx| {
                                                                            this.stop_session(cx);
                                                                        },
                                                                    )),
                                                            )
                                                        })
                                                        .child(
                                                            Button::new("send")
                                                                .primary()
                                                                .bg(rgb(palette.primary))
                                                                .text_color(rgb(
                                                                    palette.primary_foreground
                                                                ))
                                                                .disabled(!can_send)
                                                                .label(if sending {
                                                                    "发送中…"
                                                                } else if editing_queue_active {
                                                                    "保存队列修改"
                                                                } else if editing_query_active {
                                                                    "保存并重发"
                                                                } else {
                                                                    "发送"
                                                                })
                                                                .on_click(cx.listener(
                                                                    |this, _, window, cx| {
                                                                        this.send_message(
                                                                            window, cx,
                                                                        );
                                                                    },
                                                                )),
                                                        ),
                                                ),
                                        ),
                                ),
                        ),
                    ),
            )
    }
}

const ARTIFACT_SERIES_COLORS: [u32; 8] = [
    0x2563eb, 0x16a34a, 0xd97706, 0xdc2626, 0x7c3aed, 0x0891b2, 0xdb2777, 0x4d7c0f,
];

fn artifact_series_color(index: usize) -> u32 {
    ARTIFACT_SERIES_COLORS[index % ARTIFACT_SERIES_COLORS.len()]
}

fn artifact_preset_heading(
    title: Option<&str>,
    description: Option<&str>,
    trailing: Option<String>,
    palette: &theme::Palette,
) -> Option<AnyElement> {
    if title.is_none() && description.is_none() && trailing.is_none() {
        return None;
    }
    Some(
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .when_some(title.map(str::to_owned), |this, title| {
                        this.child(div().font_bold().text_size(px(12.)).child(title))
                    })
                    .when_some(trailing, |this, trailing| {
                        this.child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(trailing),
                        )
                    }),
            )
            .when_some(description.map(str::to_owned), |this, description| {
                this.child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(description),
                )
            })
            .into_any_element(),
    )
}

fn render_artifact_chart(model: &ChartModel, palette: &theme::Palette, key: &str) -> AnyElement {
    let mut children: Vec<AnyElement> = Vec::new();
    if let Some(heading) = artifact_preset_heading(
        model.title.as_deref(),
        model.description.as_deref(),
        Some(format!(
            "{} · {} 轴",
            model.chart_type.label(),
            model.scale.label()
        )),
        palette,
    ) {
        children.push(heading);
    }
    if !model.series.is_empty() {
        let mut legend_items: Vec<AnyElement> = Vec::new();
        for series in &model.series {
            let color = artifact_series_color(series.color_index);
            legend_items.push(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(div().w(px(8.)).h(px(8.)).rounded(px(4.)).bg(rgb(color)))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(match series.unit.as_deref() {
                                Some(unit) => format!("{}（{unit}）", series.label),
                                None => series.label.clone(),
                            }),
                    )
                    .into_any_element(),
            );
        }
        children.push(
            h_flex()
                .flex_wrap()
                .gap_2()
                .children(legend_items)
                .into_any_element(),
        );
    }
    let Some(domain) = model.domain.clone() else {
        children.push(
            div()
                .text_size(px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child("暂无数据。")
                .into_any_element(),
        );
        return v_flex()
            .gap_2()
            .p_2()
            .rounded(px(6.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .children(children)
            .into_any_element();
    };
    let mut summary_parts = vec![format!(
        "y {} ~ {}（{}）",
        domain.y_min,
        domain.y_max,
        model.scale.label()
    )];
    if let Some(baseline) = &model.baseline {
        summary_parts.push(format!("参考线 {} = {}", baseline.label, baseline.value));
    }
    summary_parts.push(format!("{} 个点", model.points.len()));
    children.push(
        div()
            .text_size(px(10.))
            .text_color(rgb(palette.ink_subtle))
            .child(summary_parts.join(" · "))
            .into_any_element(),
    );
    let plot_model = model.clone();
    let grid_color = palette.border;
    let baseline_color = palette.error;
    children.push(
        div()
            .w_full()
            .h(px(220.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let left = f32::from(bounds.origin.x) + 12.0;
                        let top = f32::from(bounds.origin.y) + 12.0;
                        let right = f32::from(bounds.origin.x + bounds.size.width) - 12.0;
                        let bottom = f32::from(bounds.origin.y + bounds.size.height) - 20.0;
                        if right <= left || bottom <= top {
                            return;
                        }
                        let plot_w = right - left;
                        let plot_h = bottom - top;
                        for step in 0..=4 {
                            let t = step as f32 / 4.0;
                            let y = bottom - t * plot_h;
                            window.paint_quad(fill(
                                Bounds::new(point(px(left), px(y)), size(px(plot_w), px(1.0))),
                                rgb(grid_color),
                            ));
                        }
                        let x_span = (domain.x_max - domain.x_min) as f32;
                        let map_x = |x: f64| -> f32 {
                            if x_span.abs() < f32::EPSILON {
                                left + plot_w / 2.0
                            } else {
                                left + ((x - domain.x_min) as f32 / x_span) * plot_w
                            }
                        };
                        let y_transform = |value: f64| -> f32 {
                            if matches!(plot_model.scale, ChartScale::Log) {
                                value.log10() as f32
                            } else {
                                value as f32
                            }
                        };
                        let y_min = y_transform(domain.y_min);
                        let y_max = y_transform(domain.y_max);
                        let y_span = y_max - y_min;
                        let map_y = |value: f64| -> f32 {
                            let t = if y_span.abs() < 1e-6 {
                                0.5
                            } else {
                                (y_transform(value) - y_min) / y_span
                            };
                            bottom - t.clamp(0.0, 1.0) * plot_h
                        };
                        if let Some(baseline) = &plot_model.baseline {
                            let y = map_y(baseline.value);
                            window.paint_quad(fill(
                                Bounds::new(point(px(left), px(y)), size(px(plot_w), px(1.0))),
                                rgb(baseline_color),
                            ));
                        }
                        if plot_model.chart_type == ChartType::Bar {
                            let count = plot_model.points.len().max(1) as f32;
                            let group_w = plot_w / count;
                            let series_count = plot_model.series.len().max(1) as f32;
                            let bar_w = (group_w * 0.7 / series_count).max(1.0);
                            for (point_index, chart_point) in plot_model.points.iter().enumerate() {
                                let group_left =
                                    left + point_index as f32 * group_w + group_w * 0.15;
                                for (series_index, value) in chart_point.values.iter().enumerate() {
                                    let Some(value) = value else {
                                        continue;
                                    };
                                    let x = group_left + series_index as f32 * bar_w;
                                    let y = map_y(*value);
                                    let height = (bottom - y).max(0.5);
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(px(x), px(y)),
                                            size(px((bar_w - 1.0).max(1.0)), px(height)),
                                        ),
                                        rgb(artifact_series_color(series_index)),
                                    ));
                                }
                            }
                        } else {
                            for (series_index, series) in plot_model.series.iter().enumerate() {
                                let color = artifact_series_color(series.color_index);
                                if plot_model.chart_type == ChartType::Line {
                                    let mut builder = PathBuilder::stroke(px(2.0));
                                    if series_index % 2 == 1 {
                                        builder = builder.dash_array(&[px(6.), px(4.)]);
                                    }
                                    let mut started = false;
                                    for chart_point in &plot_model.points {
                                        let Some(value) =
                                            chart_point.values.get(series_index).and_then(|v| *v)
                                        else {
                                            started = false;
                                            continue;
                                        };
                                        let x = map_x(chart_point.x);
                                        let y = map_y(value);
                                        if started {
                                            builder.line_to(point(px(x), px(y)));
                                        } else {
                                            builder.move_to(point(px(x), px(y)));
                                            started = true;
                                        }
                                    }
                                    if let Ok(path) = builder.build() {
                                        window.paint_path(path, rgb(color));
                                    }
                                }
                                if plot_model.chart_type == ChartType::Scatter
                                    || plot_model.points.len() <= 60
                                {
                                    let radius = if plot_model.chart_type == ChartType::Scatter {
                                        4.0
                                    } else {
                                        3.0
                                    };
                                    for chart_point in &plot_model.points {
                                        let Some(value) =
                                            chart_point.values.get(series_index).and_then(|v| *v)
                                        else {
                                            continue;
                                        };
                                        let x = map_x(chart_point.x);
                                        let y = map_y(value);
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                point(px(x - radius), px(y - radius)),
                                                size(px(radius * 2.0), px(radius * 2.0)),
                                            ),
                                            rgb(color),
                                        ));
                                    }
                                }
                            }
                        }
                    },
                )
                .size_full(),
            )
            .into_any_element(),
    );
    let first_label = model
        .points
        .first()
        .map(|point| point.x_label.clone())
        .unwrap_or_default();
    let last_label = model
        .points
        .last()
        .map(|point| point.x_label.clone())
        .unwrap_or_default();
    children.push(
        h_flex()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(first_label),
            )
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!(
                        "{} · {}",
                        model.x_label,
                        if model.x_numeric {
                            "数值轴"
                        } else {
                            "到达顺序"
                        }
                    )),
            )
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(last_label),
            )
            .into_any_element(),
    );
    let _ = key;
    v_flex()
        .gap_2()
        .p_2()
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.paper))
        .children(children)
        .into_any_element()
}

fn render_artifact_preset_model(
    model: &ArtifactPresetModel,
    palette: &theme::Palette,
    key: &str,
) -> AnyElement {
    match model {
        ArtifactPresetModel::Chart(chart) => render_artifact_chart(chart, palette, key),
        ArtifactPresetModel::Table(table) => {
            let mut children: Vec<AnyElement> = Vec::new();
            if let Some(heading) = artifact_preset_heading(
                table.title.as_deref(),
                table.description.as_deref(),
                Some(format!("{} 行", table.rows.len())),
                palette,
            ) {
                children.push(heading);
            }
            if table.rows.is_empty() {
                children.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("暂无数据。")
                        .into_any_element(),
                );
            } else {
                let mut header_cells: Vec<AnyElement> = Vec::new();
                for column in &table.columns {
                    header_cells.push(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(px(10.))
                            .font_bold()
                            .child(column.label.clone())
                            .into_any_element(),
                    );
                }
                let mut row_elements: Vec<AnyElement> = Vec::new();
                row_elements.push(
                    h_flex()
                        .gap_2()
                        .p_1()
                        .rounded(px(4.))
                        .bg(rgb(palette.accent))
                        .children(header_cells)
                        .into_any_element(),
                );
                for row in table.rows.iter().take(200) {
                    let cells: Vec<AnyElement> = row
                        .cells
                        .iter()
                        .map(|cell| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(px(10.))
                                .child(cell.clone())
                                .into_any_element()
                        })
                        .collect();
                    row_elements.push(
                        h_flex()
                            .gap_2()
                            .p_1()
                            .border_b_1()
                            .border_color(rgb(palette.border))
                            .children(cells)
                            .into_any_element(),
                    );
                }
                children.push(
                    div()
                        .id(format!("artifact-preset-table-{key}"))
                        .max_h(px(280.))
                        .overflow_y_scroll()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .child(v_flex().children(row_elements))
                        .into_any_element(),
                );
                if table.rows.len() > 200 {
                    children.push(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("仅显示前 200 行，共 {} 行。", table.rows.len()))
                            .into_any_element(),
                    );
                }
            }
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .children(children)
                .into_any_element()
        }
        ArtifactPresetModel::Metrics(metrics) => {
            let mut children: Vec<AnyElement> = Vec::new();
            if let Some(heading) = artifact_preset_heading(
                metrics.title.as_deref(),
                metrics.description.as_deref(),
                None,
                palette,
            ) {
                children.push(heading);
            }
            let tiles: Vec<AnyElement> = metrics
                .metrics
                .iter()
                .map(|tile| {
                    let value = tile.value.clone().unwrap_or_else(|| "—".to_owned());
                    v_flex()
                        .gap_1()
                        .p_2()
                        .w(px(150.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.card))
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(tile.label.clone()),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .items_baseline()
                                .child(div().text_size(px(16.)).font_bold().child(value))
                                .when_some(tile.unit.clone(), |this, unit| {
                                    this.child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(unit),
                                    )
                                }),
                        )
                        .into_any_element()
                })
                .collect();
            children.push(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(tiles)
                    .into_any_element(),
            );
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .children(children)
                .into_any_element()
        }
        ArtifactPresetModel::Board(board) => {
            let mut children: Vec<AnyElement> = Vec::new();
            if let Some(heading) = artifact_preset_heading(
                board.title.as_deref(),
                board.description.as_deref(),
                Some(format!("{} 张卡片", board.card_count)),
                palette,
            ) {
                children.push(heading);
            }
            if board.card_count == 0 {
                children.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("暂无数据。")
                        .into_any_element(),
                );
            } else {
                let columns: Vec<AnyElement> = board
                    .columns
                    .iter()
                    .map(|column| {
                        let mut column_children: Vec<AnyElement> = Vec::new();
                        for card in &column.cards {
                            let mut card_children: Vec<AnyElement> = vec![
                                div()
                                    .text_size(px(11.))
                                    .font_bold()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(card.title.clone())
                                    .into_any_element(),
                            ];
                            for detail in &card.details {
                                card_children.push(
                                    h_flex()
                                        .gap_1()
                                        .items_baseline()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(detail.label.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_right()
                                                .text_size(px(10.))
                                                .child(match detail.unit.as_deref() {
                                                    Some(unit) => {
                                                        format!("{} {}", detail.value, unit)
                                                    }
                                                    None => detail.value.clone(),
                                                }),
                                        )
                                        .into_any_element(),
                                );
                            }
                            column_children.push(
                                v_flex()
                                    .gap_1()
                                    .p_2()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .children(card_children)
                                    .into_any_element(),
                            );
                        }
                        v_flex()
                            .w(px(180.))
                            .flex_none()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .bg(rgb(palette.accent))
                            .child(
                                h_flex()
                                    .justify_between()
                                    .items_baseline()
                                    .child(div().text_size(px(11.)).font_bold().child(
                                        if column.other {
                                            "其他".to_owned()
                                        } else {
                                            column.id.clone()
                                        },
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(column.cards.len().to_string()),
                                    ),
                            )
                            .children(column_children)
                            .into_any_element()
                    })
                    .collect();
                children.push(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .children(columns)
                        .into_any_element(),
                );
            }
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .children(children)
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use serde_json::json;

    use super::{
        PendingQuote, auto_resolution_countdown, build_question_content, format_bytes, guess_mime,
        interaction_answer_key, sanitize_export_filename, truncate_chars,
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
}
