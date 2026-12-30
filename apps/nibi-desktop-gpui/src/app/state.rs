//! app 状态：`NibiDesktopApp` 结构与构造（W0-01）。
//!
//! 字段只对 `crate::app` 子树可见；业务状态权威仍在 `nibi-rs` 内核，这里只保存窗口级 UI 与
//! Host 连接状态。

use super::*;

pub struct NibiDesktopApp {
    pub(super) workspace: PathBuf,
    pub(super) workspaces: Vec<PathBuf>,
    pub(super) workspace_menu_open: bool,
    pub(super) workspace_onboarding: bool,
    pub(super) models: Vec<ModelOption>,
    pub(super) model_menu_open: bool,
    pub(super) draft_model: Option<ModelOption>,
    pub(super) settings: NativeSettings,
    pub(super) appearance: crate::appearance::AppearanceSettings,
    pub(super) locale: crate::i18n::Locale,
    pub(super) system_dark: bool,
    pub(super) settings_menu_open: bool,
    pub(super) session_actions_menu_open: bool,
    pub(super) workbench_menu_open: bool,
    pub(super) composer_plus_menu_open: bool,
    pub(super) inspector_width_px: f32,
    pub(super) inspector_resizing: bool,
    pub(super) inspector_drag_origin_x: f32,
    pub(super) inspector_drag_origin_width: f32,
    pub(super) settings_section: crate::settings_nav::SettingsSection,
    pub(super) settings_highlight: Option<String>,
    pub(super) settings_search_input: Entity<TextareaState>,
    pub(super) http_proxy_input: Entity<TextareaState>,
    pub(super) http_proxy_no_proxy_input: Entity<TextareaState>,
    pub(super) http_proxy_ca_cert_path_input: Entity<TextareaState>,
    pub(super) terminal_shell_options: Vec<settings::IntegratedTerminalShellOption>,
    pub(super) onboarding_step: u8,
    pub(super) onboarding_pending_workspace: Option<PathBuf>,
    pub(super) data_base_dir_pending: Option<PathBuf>,
    pub(super) data_base_dir_busy: bool,
    pub(super) data_base_dir_status: Option<String>,
    pub(super) resource_panel_open: bool,
    pub(super) resource_loading: bool,
    pub(super) resource_error: Option<String>,
    pub(super) resources: ResourceSnapshot,
    pub(super) extension_snapshot: crate::extensions::ExtensionSnapshot,
    pub(super) extension_loading: bool,
    pub(super) extension_error: Option<String>,
    pub(super) extension_notice: Option<String>,
    pub(super) extension_scope: crate::extensions::ExtensionScope,
    pub(super) extension_editing_id: Option<String>,
    pub(super) extension_editor_key: Option<String>,
    pub(super) extension_event: String,
    pub(super) extension_confirm: Option<String>,
    pub(super) plugin_runtime: Option<crate::plugin_runtime::PluginRuntimeHost>,
    pub(super) plugin_runtime_statuses: Vec<crate::plugin_runtime::RuntimePluginStatus>,
    pub(super) plugin_runtime_signature: Option<String>,
    pub(super) plugin_runtime_syncing: bool,
    pub(super) extension_name_input: Entity<TextareaState>,
    pub(super) extension_description_input: Entity<TextareaState>,
    pub(super) extension_content_input: Entity<TextareaState>,
    pub(super) extension_config_input: Entity<TextareaState>,
    pub(super) extension_marketplace_id_input: Entity<TextareaState>,
    pub(super) extension_marketplace_source_input: Entity<TextareaState>,
    pub(super) usage_panel_open: bool,
    pub(super) usage_loading: bool,
    pub(super) usage_error: Option<String>,
    pub(super) usage_range: UsageRange,
    pub(super) usage_view: Option<UsageView>,
    pub(super) context_panel_open: bool,
    pub(super) attachment_panel_open: bool,
    pub(super) attachment_selected: Option<(u64, usize)>,
    pub(super) attachment_request_id: u64,
    pub(super) attachment_loading: bool,
    pub(super) attachment_error: Option<String>,
    pub(super) attachment_preview: Option<AttachmentPreview>,
    pub(super) plans_panel_open: bool,
    pub(super) plans_loading: bool,
    pub(super) plans_error: Option<String>,
    pub(super) plan_history: PlanHistory,
    pub(super) plan_history_selected: Option<u64>,
    pub(super) debug_panel_open: bool,
    pub(super) debug_loading: bool,
    pub(super) debug_error: Option<String>,
    pub(super) debug_snapshot: SessionDebug,
    pub(super) debug_processes: Vec<ChildProcessEntry>,
    pub(super) storage_panel_open: bool,
    pub(super) storage_loading: bool,
    pub(super) storage_purging: bool,
    pub(super) storage_error: Option<String>,
    pub(super) storage_measure: Option<StorageMeasure>,
    pub(super) storage_selected_sessions: BTreeSet<String>,
    pub(super) storage_selected_directories: BTreeSet<String>,
    pub(super) storage_confirm: bool,
    pub(super) storage_result: Option<StoragePurgeResult>,
    pub(super) artifact_panel_open: bool,
    pub(super) subagent_panel_open: bool,
    pub(super) subagent_loading: bool,
    pub(super) subagent_loading_more: bool,
    pub(super) subagent_error: Option<String>,
    pub(super) subagent_directory: SubagentDirectory,
    pub(super) subagent_return_session: Option<String>,
    pub(super) account_panel_open: bool,
    pub(super) account_outcome: Option<LoginOutcome>,
    pub(super) account_credentials_present: bool,
    pub(super) login_pending: bool,
    pub(super) login_id: u64,
    pub(super) login_code: Option<(String, String)>,
    pub(super) login_error: Option<String>,
    pub(super) login_notice: Option<String>,
    pub(super) login_process: Option<LoginProcess>,
    pub(super) logging_out: bool,
    pub(super) changes_panel_open: bool,
    pub(super) changes_loading: bool,
    pub(super) changes_error: Option<String>,
    pub(super) changes_selected: Option<u64>,
    pub(super) changes_report: Vec<FileChangeDetail>,
    pub(super) rewind_preview: Option<RewindPreviewView>,
    pub(super) rewind_error: Option<String>,
    pub(super) rewind_confirm: bool,
    pub(super) rewinding: bool,
    pub(super) rewind_notice: Option<String>,
    pub(super) background_output_work_id: Option<String>,
    pub(super) background_output_loading: bool,
    pub(super) background_output_error: Option<String>,
    pub(super) background_output: Option<BackgroundOutputView>,
    pub(super) workflow_panel_open: bool,
    pub(super) workflow_loading: bool,
    pub(super) workflow_error: Option<String>,
    pub(super) workflow_scope: WorkflowScope,
    pub(super) workflow_list: WorkflowList,
    pub(super) workflow_runs: WorkflowRuns,
    pub(super) workflow_debug_run_id: Option<String>,
    pub(super) workflow_run_busy: bool,
    pub(super) workflow_run_notice: Option<String>,
    pub(super) workflow_save_run_id: Option<String>,
    pub(super) workflow_save_scope: String,
    pub(super) workflow_save_overwrite: bool,
    pub(super) workflow_save_busy: bool,
    pub(super) workflow_save_error: Option<String>,
    pub(super) workflow_save_name: Entity<TextareaState>,
    pub(super) workflow_save_description: Entity<TextareaState>,
    pub(super) workflow_amend_run_id: Option<String>,
    pub(super) workflow_amend_initial_model: String,
    pub(super) workflow_amend_initial_bound: String,
    pub(super) workflow_amend_busy: bool,
    pub(super) workflow_amend_error: Option<String>,
    pub(super) workflow_amend_model: Entity<TextareaState>,
    pub(super) workflow_amend_concurrency: Entity<TextareaState>,
    pub(super) workflow_events_run_id: Option<String>,
    pub(super) workflow_events_session_id: Option<String>,
    pub(super) workflow_events: WorkflowRunEvents,
    pub(super) workflow_events_loading: bool,
    pub(super) workflow_events_more_loading: bool,
    pub(super) workflow_events_error: Option<String>,
    pub(super) workflow_artifacts_run_id: Option<String>,
    pub(super) workflow_artifacts_session_id: Option<String>,
    pub(super) workflow_artifacts: Vec<WorkflowArtifact>,
    pub(super) workflow_artifacts_loading: bool,
    pub(super) workflow_artifacts_error: Option<String>,
    pub(super) artifact_preview_selected: Option<String>,
    pub(super) artifact_preview_request_id: u64,
    pub(super) artifact_preview_loading: bool,
    pub(super) artifact_preview_error: Option<String>,
    pub(super) artifact_preview: Option<AttachmentPreview>,
    pub(super) artifact_preset_selected: Option<String>,
    pub(super) artifact_preset_request_id: u64,
    pub(super) artifact_preset_loading: bool,
    pub(super) artifact_preset_error: Option<String>,
    pub(super) artifact_preset_model: Option<ArtifactPresetModel>,
    pub(super) workflow_workspace_run_id: Option<String>,
    pub(super) workflow_workspace_session_id: Option<String>,
    pub(super) workflow_workspace: WorkflowRunWorkspace,
    pub(super) workflow_workspace_loading: bool,
    pub(super) workflow_workspace_error: Option<String>,
    pub(super) workflow_node_selected: Option<(String, u64)>,
    pub(super) workflow_node_request_id: u64,
    pub(super) workflow_node_loading: bool,
    pub(super) workflow_node_error: Option<String>,
    pub(super) workflow_node_result: Option<WorkflowNodeResult>,
    pub(super) workflow_detail_name: Option<String>,
    pub(super) workflow_detail_scope: Option<String>,
    pub(super) workflow_detail: Option<SavedWorkflowDetail>,
    pub(super) workflow_detail_loading: bool,
    pub(super) workflow_detail_error: Option<String>,
    pub(super) workflow_detail_notice: Option<String>,
    pub(super) workflow_detail_busy: bool,
    pub(super) workflow_delete_confirm: bool,
    pub(super) workflow_launch_open: bool,
    pub(super) workflow_launch_fields: Vec<WorkflowArgInput>,
    pub(super) workflow_launch_target: PathBuf,
    pub(super) workflow_launch_error: Option<String>,
    pub(super) workflow_launch_field_errors: BTreeMap<String, String>,
    pub(super) workflow_launching: bool,
    pub(super) workflow_meta_editing: bool,
    pub(super) workflow_meta_description: Entity<TextareaState>,
    pub(super) workflow_meta_when: Entity<TextareaState>,
    pub(super) workflow_meta_args: Entity<TextareaState>,
    pub(super) file_panel_open: bool,
    pub(super) file_current_dir: PathBuf,
    pub(super) file_entries: Vec<FileEntry>,
    pub(super) file_error: Option<String>,
    pub(super) file_selected: Option<(PathBuf, FilePreview)>,
    pub(super) file_line_focus: Option<(usize, usize)>,
    pub(super) file_preview_scroll: UniformListScrollHandle,
    pub(super) file_search_results: Option<Vec<files::WorkspaceMentionFile>>,
    pub(super) file_search_loading: bool,
    pub(super) file_search_request: u64,
    pub(super) file_rename_path: Option<PathBuf>,
    pub(super) file_rename_input: Entity<TextareaState>,
    pub(super) file_delete_confirm_path: Option<PathBuf>,
    pub(super) file_editing: bool,
    pub(super) file_notice: Option<String>,
    pub(super) file_editor: Entity<TextareaState>,
    pub(super) git_panel_open: bool,
    pub(super) git_loading: bool,
    pub(super) git_busy: bool,
    pub(super) git_error: Option<String>,
    pub(super) git_notice: Option<String>,
    pub(super) git_status: Option<git::GitStatus>,
    pub(super) git_branches: Vec<git::GitBranch>,
    pub(super) git_branch_menu_open: bool,
    pub(super) git_comparison: Option<git::GitComparison>,
    pub(super) git_log: Vec<git::GitCommit>,
    pub(super) git_checkpoints: Vec<git_checkpoint::GitCheckpointMeta>,
    pub(super) git_checkpoint_busy: bool,
    pub(super) git_checkpoint_restore_confirm: Option<String>,
    pub(super) git_checkpoint_force_target: Option<String>,
    pub(super) git_checkpoint_delete_confirm: Option<String>,
    pub(super) git_discard_confirm: Option<(String, bool)>,
    pub(super) git_selected: Option<(String, GitDiffMode)>,
    pub(super) git_diff_loading: bool,
    pub(super) git_diff_error: Option<String>,
    pub(super) git_diff: Option<String>,
    pub(super) git_commit_message: Entity<TextareaState>,
    pub(super) git_generating_message: bool,
    pub(super) git_generate_operation_id: Option<String>,
    pub(super) git_generate_cancelled: Option<String>,
    pub(super) git_new_branch_input: Entity<TextareaState>,
    pub(super) prompt_enhancing: bool,
    pub(super) prompt_enhance_operation_id: Option<String>,
    pub(super) prompt_enhance_cancelled: Option<String>,
    pub(super) provider_panel_open: bool,
    pub(super) provider_loading: bool,
    pub(super) provider_mutating: bool,
    pub(super) provider_testing: Option<String>,
    pub(super) provider_error: Option<String>,
    pub(super) provider_notice: Option<String>,
    pub(super) providers: Vec<ProviderEntry>,
    pub(super) provider_templates: Vec<ProviderTemplate>,
    pub(super) provider_template_selected: Option<String>,
    pub(super) provider_confirm_remove: Option<String>,
    pub(super) provider_key_input: Entity<InputState>,
    pub(super) slash_commands: Vec<SlashCommand>,
    pub(super) host: Host,
    pub(super) kernel: Option<Arc<KernelClient>>,
    pub(super) kernel_generation: u64,
    pub(super) kernel_status: KernelStatus,
    pub(super) conversation_subscription: Option<ConversationSubscription>,
    pub(super) resync_in_flight: bool,
    pub(super) session_lifecycle: Option<LifecycleSnapshot>,
    pub(super) session_lifecycle_loading: bool,
    pub(super) resume_watermark: Option<crate::session_lifecycle::ResumeWatermark>,
    pub(super) unread_tracker: crate::session_lifecycle::SessionUnreadTracker,
    pub(super) window_active: bool,
    pub(super) window_visible: bool,
    pub(super) telemetry_notices: VecDeque<TelemetryNotice>,
    pub(super) window_handle: AnyWindowHandle,
    #[allow(dead_code, reason = "主实例单实例锁与 IPC 端点守卫：保持到窗口销毁")]
    pub(super) launch_guard: Option<LaunchGuard>,
    #[allow(dead_code, reason = "OAuth 回调路由暂存：账号模块接入后消费")]
    pub(super) pending_oauth_callback: Option<String>,
    #[allow(dead_code, reason = "支付回调路由暂存：会员购买接入后消费")]
    pub(super) pending_payment_callback: Option<String>,
    /// 深链收到的分享导入码队列（内核就绪 / 空闲时消费）。
    pub(super) pending_share_imports: Vec<String>,
    // ── W2-07：会话分享发布与导入 ──
    pub(super) share_panel_open: bool,
    pub(super) share_turns: Vec<ShareTurnChoice>,
    pub(super) share_selected_turns: BTreeSet<String>,
    pub(super) share_access_mode: crate::share::AccessMode,
    pub(super) share_busy: bool,
    pub(super) share_phase: Option<String>,
    pub(super) share_error: Option<String>,
    pub(super) share_notice: Option<String>,
    pub(super) share_result: Option<crate::share::ShareRecord>,
    pub(super) share_capabilities: Option<crate::share::ShareCapabilities>,
    pub(super) share_title_input: Entity<TextareaState>,
    pub(super) share_import_code_input: Entity<TextareaState>,
    pub(super) share_import_busy: bool,
    pub(super) share_import_error: Option<String>,
    pub(super) share_import_notice: Option<String>,
    // ── W2-07：外部 Agent 导入 ──
    pub(super) external_import_open: bool,
    pub(super) external_import_category: crate::external_import::ImportCategory,
    pub(super) external_import_result: Option<crate::external_import::DiscoveryResult>,
    pub(super) external_import_selected: BTreeSet<String>,
    pub(super) external_import_target_scope: Option<crate::external_import::ImportScope>,
    pub(super) external_import_mode: crate::external_import::ImportMode,
    pub(super) external_import_busy: bool,
    pub(super) external_import_error: Option<String>,
    pub(super) external_import_summary: Option<crate::external_import::ImportSummary>,
    // ── W2-07：六类数据同步 ──
    pub(super) data_sync_categories: BTreeSet<crate::data_sync::SyncCategory>,
    pub(super) data_sync_mode: crate::data_sync::ImportMode,
    pub(super) data_sync_busy: bool,
    pub(super) data_sync_error: Option<String>,
    pub(super) data_sync_notice: Option<String>,
    pub(super) data_sync_export: Option<crate::data_sync::ExportSummary>,
    pub(super) data_sync_import: Option<crate::data_sync::ImportSummary>,
    // ── W2-07：项目云同步 ──
    pub(super) project_sync_logged_in: bool,
    pub(super) project_sync_loading: bool,
    pub(super) project_sync_action: Option<String>,
    pub(super) project_sync_error: Option<String>,
    pub(super) project_sync_notice: Option<String>,
    pub(super) project_sync_projects: Vec<crate::project_sync::ProjectSummary>,
    pub(super) project_sync_selected: Option<String>,
    pub(super) project_sync_status: Option<crate::project_sync::ProjectStatus>,
    pub(super) project_sync_manifest: Option<crate::project_sync::ProjectManifest>,
    pub(super) project_sync_conflicts: Vec<crate::project_sync::MergeConflictDetail>,
    pub(super) project_sync_conflict_revision: Option<u64>,
    pub(super) project_sync_conflict_project: Option<String>,
    pub(super) project_sync_conflict_choices: BTreeMap<String, String>,
    pub(super) project_sync_name_input: Entity<TextareaState>,
    pub(super) project_sync_join_input: Entity<TextareaState>,
    pub(super) project_sync_message_input: Entity<TextareaState>,
    // ── W2-07：Onboarding Record ──
    pub(super) onboarding_occupation: Option<String>,
    pub(super) onboarding_memory_enabled: bool,
    pub(super) onboarding_proactive_suggestions_enabled: bool,
    pub(super) onboarding_record_user_id: Option<String>,
    pub(super) onboarding_record_notice: Option<String>,
    pub(super) sessions: Vec<SessionSummary>,
    pub(super) session_filter: SessionFilter,
    pub(super) task_index: TaskIndex,
    pub(super) automation_service: Option<Arc<crate::automation::AutomationService>>,
    pub(super) automation_scheduler: Option<Arc<crate::automation_scheduler::AutomationScheduler>>,
    pub(super) automations_view_open: bool,
    pub(super) automations_error: Option<String>,
    pub(super) automations_notice: Option<String>,
    pub(super) automations: Vec<crate::automation::AutomationRecord>,
    pub(super) automation_filter: String,
    pub(super) automation_editor_open: bool,
    pub(super) automation_editing_id: Option<String>,
    pub(super) automation_editor_history_tab: bool,
    pub(super) automation_editor_runs: Vec<crate::automation::AutomationRun>,
    pub(super) automation_runs_error: Option<String>,
    pub(super) automation_delete_confirm: Option<String>,
    pub(super) automation_action_busy: bool,
    pub(super) automation_form_error: Option<String>,
    pub(super) automation_form_use_rule: bool,
    pub(super) automation_form_unit: crate::automation::ScheduleUnit,
    pub(super) automation_form_monthly_weekday: bool,
    pub(super) automation_form_recurring: bool,
    pub(super) automation_form_mode: Option<String>,
    pub(super) automation_form_anchor_at: Option<i64>,
    pub(super) automation_form_initial_cron: String,
    pub(super) automation_form_initial_rule: Option<crate::automation::ScheduleRule>,
    pub(super) automation_form_target_task_id: Option<String>,
    pub(super) automation_form_has_bot_target: bool,
    pub(super) automations_last_run_session: Option<String>,
    pub(super) automations_last_refresh_bucket: i64,
    pub(super) automation_title_input: Entity<TextareaState>,
    pub(super) automation_prompt_input: Entity<TextareaState>,
    pub(super) automation_cron_input: Entity<TextareaState>,
    pub(super) automation_interval_input: Entity<TextareaState>,
    pub(super) automation_hour_input: Entity<TextareaState>,
    pub(super) automation_minute_input: Entity<TextareaState>,
    pub(super) automation_weekdays_input: Entity<TextareaState>,
    pub(super) automation_monthdays_input: Entity<TextareaState>,
    pub(super) automation_months_input: Entity<TextareaState>,
    pub(super) automation_model_input: Entity<TextareaState>,
    pub(super) automation_end_at_input: Entity<TextareaState>,
    pub(super) automation_max_runs_input: Entity<TextareaState>,
    pub(super) auto_archive_scheduler_started: bool,
    pub(super) projects_panel_open: bool,
    pub(super) projects: Vec<crate::project_storage::VirtualProject>,
    pub(super) groups: crate::task_groups::TaskGroupStructure,
    pub(super) organization_error: Option<String>,
    pub(super) organization_notice: Option<String>,
    pub(super) project_editing_id: Option<String>,
    pub(super) project_name_input: Entity<TextareaState>,
    pub(super) project_roots_input: Entity<TextareaState>,
    pub(super) group_editing_id: Option<String>,
    pub(super) group_title_input: Entity<TextareaState>,
    pub(super) group_color: String,
    pub(super) grouped_view_enabled: bool,
    pub(super) delete_archived_confirm: bool,
    pub(super) delete_archived_busy: bool,
    pub(super) app_control_receipts: crate::app_control::AppControlReceipts,
    pub(super) selected_session: Option<String>,
    pub(super) conversation_state: ConversationState,
    pub(super) conversation_render_dirty: bool,
    pub(super) conversation_render_scheduled: bool,
    pub(super) conversation_scroll_to_bottom: bool,
    pub(super) conversation_force_bottom: bool,
    pub(super) sidebar_collapsed: bool,
    pub(super) theme: theme::ThemeKind,
    pub(super) draft_mode: bool,
    pub(super) sending: bool,
    pub(super) stopping: bool,
    pub(super) deleting: bool,
    pub(super) deletion_preview: Option<DeletionPreviewView>,
    pub(super) deletion_loading: bool,
    pub(super) deletion_busy: bool,
    pub(super) deletion_error: Option<String>,
    pub(super) deletion_request_seq: u64,
    pub(super) loading_older: bool,
    pub(super) forking: bool,
    pub(super) feedback_busy: bool,
    pub(super) editing_query: Option<EditableQuery>,
    pub(super) editing_queue_item: Option<String>,
    pub(super) editor_id: String,
    pub(super) held_queue_confirm: Option<Vec<String>>,
    pub(super) held_queue_confirm_delivery: Option<String>,
    pub(super) rename_mode: bool,
    pub(super) delete_confirm: bool,
    pub(super) restart_confirm: bool,
    pub(super) restarting: bool,
    pub(super) retry_confirm: bool,
    pub(super) retrying_turn: bool,
    pub(super) config_busy: bool,
    pub(super) interaction_busy: Option<String>,
    pub(super) hook_review_busy: bool,
    pub(super) hook_banner_dismissed: BTreeSet<String>,
    pub(super) shared_context_busy: bool,
    pub(super) shared_context_error: Option<String>,
    pub(super) interaction_answers: BTreeMap<String, Vec<String>>,
    pub(super) snoozed_interactions: BTreeSet<String>,
    pub(super) attachments: Vec<PendingAttachment>,
    pub(super) attachment_upload_tx: smol::channel::Sender<crate::attachment_upload::UploadEvent>,
    pub(super) attachment_upload_queue: VecDeque<String>,
    pub(super) active_attachment_uploads: usize,
    pub(super) prompt_history: Vec<String>,
    pub(super) prompt_history_index: Option<usize>,
    pub(super) pending_composer_restore: Option<String>,
    pub(super) pending_session_to_open: Option<String>,
    pub(super) worktree_service: Arc<WorktreeService>,
    pub(super) worktree_creations: Vec<ManagedWorktreeCreation>,
    pub(super) worktree_active_creation: Option<String>,
    pub(super) worktree_action_busy: Option<String>,
    pub(super) worktree_creation_action_error: Option<String>,
    pub(super) worktree_output_expanded: bool,
    pub(super) draft_worktree_enabled: bool,
    pub(super) draft_worktree_ref: Option<String>,
    pub(super) worktree_support_available: bool,
    pub(super) worktree_start_refs: Option<ManagedWorktreeStartRefs>,
    pub(super) worktree_start_refs_loading: bool,
    pub(super) worktree_ref_menu_open: bool,
    pub(super) worktree_panel_open: bool,
    pub(super) worktree_panel_project_id: Option<String>,
    pub(super) worktree_panel_project_name: String,
    pub(super) worktree_panel_groups: Vec<crate::worktree::ManagedWorktreeGroup>,
    pub(super) worktree_panel_loading: bool,
    pub(super) worktree_panel_error: Option<String>,
    pub(super) worktree_panel_busy_path: Option<String>,
    pub(super) worktree_panel_prune_busy: bool,
    pub(super) worktree_panel_confirm_delete: Option<String>,
    pub(super) worktree_panel_row_errors: BTreeMap<String, String>,
    pub(super) worktree_quit_confirm: bool,
    pub(super) worktree_quit_allow: bool,
    pub(super) selected_worktree_root: Option<String>,
    pub(super) selected_worktree_available: bool,
    pub(super) terminal_service: Arc<crate::terminal::TerminalService>,
    pub(super) terminal_focus: FocusHandle,
    pub(super) terminal_side_focus: FocusHandle,
    pub(super) terminal_panel_open: bool,
    pub(super) terminal_panel_height: f32,
    pub(super) terminal_resizing: bool,
    pub(super) terminal_drag_start_y: f32,
    pub(super) terminal_drag_start_height: f32,
    pub(super) terminal_scroll_remainder: f32,
    pub(super) terminal_tabs: Vec<crate::terminal::TerminalTab>,
    pub(super) terminal_active_tab: Option<String>,
    pub(super) terminal_side_open: bool,
    pub(super) terminal_side_tab: Option<crate::terminal::TerminalTab>,
    pub(super) terminal_error: Option<String>,
    pub(super) terminal_bottom_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub(super) terminal_side_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    // W2-08 内置浏览器（WebView2 宿主 + 标签/权限/设计模式 UI 状态）
    pub(super) browser_host: crate::browser_host::BrowserHost,
    pub(super) browser_shared: crate::browser_host::BrowserHostShared,
    pub(super) browser_permissions: crate::browser::SitePermissionStore,
    pub(super) browser_recent_visits: crate::browser::BrowserRecentVisits,
    pub(super) browser_panel_open: bool,
    pub(super) browser_tabs: Vec<BrowserTab>,
    pub(super) browser_active_tab_id: Option<String>,
    pub(super) browser_next_tab_id: u64,
    pub(super) browser_address_input: Entity<TextareaState>,
    pub(super) browser_style_input: Entity<TextareaState>,
    pub(super) browser_text_input: Entity<TextareaState>,
    pub(super) browser_variable_input: Entity<TextareaState>,
    pub(super) browser_selected_variable: Option<String>,
    pub(super) browser_sites_open: bool,
    pub(super) browser_error: Option<String>,
    pub(super) browser_notice: Option<String>,
    pub(super) browser_permission_prompt: Option<BrowserPermissionPrompt>,
    pub(super) browser_permission_queue: VecDeque<BrowserPermissionPrompt>,
    pub(super) browser_script_requests: BTreeMap<String, BrowserScriptRequest>,
    pub(super) browser_request_seq: u64,
    pub(super) browser_pending_export: Option<BrowserPendingExport>,
    pub(super) browser_import_busy: bool,
    pub(super) browser_import_status: Option<String>,
    pub(super) browser_clear_busy: bool,
    pub(super) browser_clear_all_confirm: bool,
    pub(super) additional_directories: Vec<PathBuf>,
    pub(super) pending_quotes: Vec<PendingQuote>,
    pub(super) quote_comment_input: Entity<TextareaState>,
    pub(super) quote_comment_index: Option<usize>,
    pub(super) mention_catalog_key: Option<String>,
    pub(super) mention_catalog_loading: Option<String>,
    pub(super) mention_plugin_catalog: Vec<PluginCatalogEntry>,
    pub(super) mention_files: Vec<files::WorkspaceMentionFile>,
    pub(super) mention_catalog_error: Option<String>,
    pub(super) countdown_ticking: bool,
    pub(super) status_notice: Option<String>,
    pub(super) composer: Entity<TextareaState>,
    pub(super) interaction_reply: Entity<TextareaState>,
    pub(super) permission_feedback: Entity<TextareaState>,
    pub(super) rename_input: Entity<TextareaState>,
    pub(super) reply_language_input: Entity<TextareaState>,
    pub(super) terminal_font_input: Entity<TextareaState>,
    pub(super) session_search: Entity<TextareaState>,
    pub(super) model_search: Entity<TextareaState>,
    pub(super) file_search: Entity<TextareaState>,
    pub(super) conversation: Entity<TextViewState>,
    pub(super) plan_detail: Entity<TextViewState>,
    pub(super) scroll_handle: ScrollHandle,
    pub(super) zoom_level: i32,
    pub(super) about_open: bool,
    pub(super) about_info: crate::about::AboutInfo,
    pub(super) app_menu_bar: Entity<gpui_kit::component::menu::AppMenuBar>,
    pub(super) tray: Option<crate::native_shell::Tray>,
    pub(super) taskbar_badge: Option<crate::native_shell::TaskbarBadge>,
    pub(super) hidden_to_tray: bool,
    pub(super) explicit_quit: bool,
    pub(super) window_closing: bool,
    pub(super) last_window_maximized: bool,
    pub(super) window_size_persist_generation: u64,
    pub(super) keep_awake_guard: Option<ActivityGuard>,
    pub(super) keep_awake_pending: bool,
    pub(super) shortcut_recording: Option<ShortcutRecording>,
    pub(super) pending_interaction_tracker: crate::task_notifications::PendingInteractionTracker,
    pub(super) task_notification_deduper: crate::task_notifications::NotificationDeduper,
    pub(super) session_phase_baseline:
        Option<BTreeMap<String, crate::task_notifications::SessionPhaseSnapshot>>,
    pub(super) notification_targets: BTreeMap<String, String>,
    pub(super) active_notification_tags: VecDeque<String>,
    pub(super) notification_sequence: u64,
    // ── W2-09 预装工具与电脑操控 ──────────────────────────────────────────
    pub(super) preinstalled_tools_open: bool,
    pub(super) preinstalled_tools_state: Option<crate::preinstalled_tools::ToolsState>,
    pub(super) preinstalled_tools_loading: bool,
    pub(super) preinstalled_tools_error: Option<String>,
    pub(super) preinstalled_tools_notice: Option<String>,
    pub(super) preinstalled_tools_task_errors: BTreeMap<String, String>,
    pub(super) preinstalled_tools_busy: Option<String>,
    pub(super) preinstalled_tools_progress: Option<Value>,
    pub(super) preinstalled_tools_remove_confirm: Option<String>,
    pub(super) preinstalled_tools_show_diagnostics: bool,
    pub(super) preinstalled_tools_show_licenses: bool,
    pub(super) preinstalled_tools_generation: u64,
    pub(super) cua_operation_tracker: crate::cua::CuaOperationTracker,
    pub(super) cua_indicator: crate::cua::CuaIndicatorState,
    pub(super) cua_pip_router: crate::cua::CuaPipFocusRouter,
    pub(super) cua_indicator_ticking: bool,
    pub(super) cua_last_activity_poll: u64,
    pub(super) cua_activity_inflight: bool,
    pub(super) cua_last_active_session: Option<String>,
    pub(super) cua_permission_manager: crate::cua::CuaPermissionOnboardingManager,
    pub(super) cua_permission_status: Option<crate::cua::CuaPermissionStatus>,
    pub(super) cua_permission_querying: bool,
    pub(super) cua_permission_error: Option<String>,
    pub(super) cua_onboarding_stage: Option<(String, crate::cua::CuaPermissionKind)>,
    pub(super) cua_onboarding_result: Option<crate::cua::CuaPermissionOnboardingResult>,
    pub(super) cua_onboarding_error: Option<String>,
    pub(super) cua_onboarding_notice: Option<String>,
    pub(super) cua_observation: Option<crate::cua::CuaPermissionObservation>,
    pub(super) cua_observation_dismissed: Option<String>,
    pub(super) cua_settings_notice: Option<String>,
    pub(super) cua_settings_error: Option<String>,
    // ── W2-10 观测/反馈/存储/资源 ────────────────────────────────────────
    pub(super) resource_manager: crate::app::resource_manager_view::ResourceManagerUi,
    pub(super) trajectory_viewer: crate::app::trajectory_view::TrajectoryViewerUi,
    pub(super) feedback_center: crate::app::feedback_view::FeedbackUi,
    // ── W2-11 自动更新与强制升级 ──────────────────────────────────────────
    pub(super) updater_ui: crate::app::update_view::UpdaterUi,
    // ── W3 远程工作区 / Relay V2 / Bot 与云场景 / 多工作区协调 / 启动遥测 ─
    pub(super) remote_ui: crate::app::remote_view::RemoteWorkspaceUi,
    pub(super) active_remote_profile: Option<crate::remote_workspace::RemoteProfile>,
    pub(super) relay_v2: crate::app::relay_view::RelayV2Ui,
    pub(super) bots_cloud: Entity<crate::app::bots_view::BotsCloudUi>,
    pub(super) workspace_tabs: crate::workspace_tabs::WorkspaceTabRegistry,
    pub(super) workspace_tab_profiles: BTreeMap<String, crate::remote_workspace::RemoteProfile>,
    pub(super) relay_kernel_slot: Arc<std::sync::Mutex<Option<Arc<KernelClient>>>>,
    pub(super) startup_timeline: crate::perf_telemetry::StartupTimeline,
    pub(super) self_weak: WeakEntity<Self>,
    pub(super) _subscriptions: Vec<Subscription>,
}

impl NibiDesktopApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, launch: AppLaunch) -> Self {
        let AppLaunch {
            initial: pending_launch,
            receiver: launch_receiver,
            guard: launch_guard,
        } = launch;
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
        let terminal_font_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("MesloLGS NF, monospace")
                .auto_grow(1, 2)
        });
        let settings_search_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("搜索设置项…")
                .auto_grow(1, 1)
        });
        let browser_address_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("输入网址或本机 HTML 路径…")
                .auto_grow(1, 1)
                .submit_on_enter(true)
        });
        let browser_style_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("样式值，如 #2563eb / 16px…")
                .auto_grow(1, 1)
        });
        let browser_text_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("元素文字…")
                .auto_grow(1, 1)
        });
        let browser_variable_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("CSS 变量值…")
                .auto_grow(1, 1)
        });
        let http_proxy_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("http://127.0.0.1:7890")
                .auto_grow(1, 1)
        });
        let http_proxy_no_proxy_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("localhost, .example.com")
                .auto_grow(1, 1)
        });
        let http_proxy_ca_cert_path_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("/path/to/root-ca.pem")
                .auto_grow(1, 1)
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
                .placeholder("搜索工作区文件（.nibiignore 生效）…")
                .auto_grow(1, 1)
        });
        let file_rename_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("新名称…")
                .auto_grow(1, 1)
                .submit_on_enter(true)
        });
        let project_name_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("项目名称（留空使用根目录名）…")
                .auto_grow(1, 1)
        });
        let project_roots_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("根目录（每行一个绝对路径，第一行为主根）…")
                .auto_grow(2, 5)
        });
        let group_title_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("分组名称…")
                .auto_grow(1, 1)
        });
        let provider_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("粘贴 API Key（仅通过 stdin 传给 provider CLI）…")
                .masked(true)
        });
        let automation_title_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("定时任务标题…")
                .auto_grow(1, 1)
        });
        let automation_prompt_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("每次运行时发送给 Agent 的指令…")
                .auto_grow(2, 8)
        });
        let automation_cron_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("5 段 cron（本地时区），例如 0 9 * * *…")
                .auto_grow(1, 1)
        });
        let automation_interval_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("重复间隔（1-200，月度最多 1200）…")
                .auto_grow(1, 1)
        });
        let automation_hour_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("小时 0-23…")
                .auto_grow(1, 1)
        });
        let automation_minute_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("分钟 0-59…")
                .auto_grow(1, 1)
        });
        let automation_weekdays_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("星期（0-6，逗号分隔，0=周日）…")
                .auto_grow(1, 1)
        });
        let automation_monthdays_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("日期（1-31，逗号分隔）…")
                .auto_grow(1, 1)
        });
        let automation_months_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("月份（1-12，逗号分隔）…")
                .auto_grow(1, 1)
        });
        let automation_model_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("provider/model$thought（留空跟随工作区默认）…")
                .auto_grow(1, 1)
        });
        let automation_end_at_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("截止日期 YYYY-MM-DD（留空=永不结束）…")
                .auto_grow(1, 1)
        });
        let automation_max_runs_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("最大运行次数（有限任务）…")
                .auto_grow(1, 1)
        });
        let extension_name_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("名称 / matcher / 文件名…")
                .auto_grow(1, 1)
        });
        let extension_description_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("描述…")
                .auto_grow(1, 2)
        });
        let extension_content_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("正文 / 提示词 / 记忆内容…")
                .auto_grow(2, 8)
        });
        let extension_config_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("JSON 配置 / 参数提示 / 命令…")
                .auto_grow(2, 6)
        });
        let extension_marketplace_id_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("市场 id（小写字母/数字/._-）…")
                .auto_grow(1, 1)
        });
        let extension_marketplace_source_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("本地市场目录或 marketplace.json 路径…")
                .auto_grow(1, 2)
        });
        let share_title_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("分享标题（留空使用当前会话标题）…")
                .auto_grow(1, 1)
        });
        let share_import_code_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("粘贴分享链接或分享码…")
                .auto_grow(1, 1)
        });
        let project_sync_name_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("新项目名称…")
                .auto_grow(1, 1)
        });
        let project_sync_join_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("邀请码…")
                .auto_grow(1, 1)
        });
        let project_sync_message_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("版本说明（可选）…")
                .auto_grow(1, 1)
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
                    InputEvent::PressEnter {
                        shift: false,
                        secondary,
                    } => {
                        let delivery = secondary.then(|| this.modified_enter_delivery());
                        this.send_message_with_delivery(delivery, window, cx);
                    }
                    InputEvent::Change => {
                        this.handle_composer_change(cx);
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
            cx.subscribe_in(&file_search, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.file_search_changed(window, cx);
                }
            });
        let file_rename_subscription =
            cx.subscribe_in(&file_rename_input, window, |this, _, event, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event {
                    this.submit_rename_file(window, cx);
                }
            });
        let settings_search_subscription = cx.subscribe_in(
            &settings_search_input,
            window,
            |this, _, event, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { shift: false, .. } => {
                    this.submit_settings_search(window, cx);
                }
                _ => {}
            },
        );

        let browser_address_subscription = cx.subscribe_in(
            &browser_address_input,
            window,
            |this, _, event, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event {
                    this.submit_browser_address(window, cx);
                }
            },
        );
        let quit_subscription = cx.on_app_quit(|this, _cx| {
            this.shutdown_for_quit();
            async {}
        });
        let activation_subscription = cx.observe_window_activation(window, |this, window, cx| {
            this.handle_window_state_changed(window.is_window_active(), window.is_visible(), cx);
        });
        let visibility_subscription =
            cx.observe_window_visibility(window, |this, _, window, cx| {
                this.handle_window_state_changed(
                    window.is_window_active(),
                    window.is_visible(),
                    cx,
                );
            });
        let appearance_subscription = cx.observe_window_appearance(window, |this, window, cx| {
            this.handle_system_appearance_changed(window.appearance(), cx);
        });
        let window_bounds_subscription = cx.observe_window_bounds(window, |this, window, cx| {
            this.handle_window_bounds_changed(window, cx);
        });
        let feedback_center = crate::app::feedback_view::FeedbackUi::new(window, cx);
        let trajectory_viewer = crate::app::trajectory_view::TrajectoryViewerUi::new(window, cx);
        let feedback_description_subscription = cx.subscribe_in(
            &feedback_center.description_input,
            window,
            |this, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.feedback_form_changed(cx);
                }
            },
        );
        let feedback_contact_subscription = cx.subscribe_in(
            &feedback_center.contact_input,
            window,
            |this, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.feedback_form_changed(cx);
                }
            },
        );
        let feedback_comment_subscription = cx.subscribe_in(
            &feedback_center.comment_input,
            window,
            |this, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.feedback_form_changed(cx);
                }
            },
        );
        let trajectory_search_subscription = cx.subscribe_in(
            &trajectory_viewer.search_input,
            window,
            |this, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let query = this
                        .trajectory_viewer
                        .search_input
                        .read(cx)
                        .value()
                        .to_string();
                    this.set_trajectory_query(query, cx);
                }
            },
        );

        let mut requested_workspace = match pending_launch.route() {
            Some(LaunchRoute::OpenWorkspace(path)) => Some(PathBuf::from(path)),
            Some(LaunchRoute::DeepLink(DeepLinkRoute::WorkspaceOpen {
                path: Some(path), ..
            })) => Some(PathBuf::from(path)),
            _ => None,
        };
        if requested_workspace.is_none() {
            requested_workspace = std::env::var_os("NIBI_WORKSPACE").map(PathBuf::from);
        }
        let settings_json = settings::raw_json();
        let startup = workspace::resolve_startup_workspace(
            settings_json.as_ref(),
            requested_workspace.as_deref(),
            &default_workspace(),
        );
        let workspace_onboarding = startup.onboarding;
        let workspace = if workspace_onboarding {
            workspace::default_conversation_workspace().unwrap_or(startup.workspace)
        } else {
            startup.workspace
        };
        let (app_control_bridge, app_control_inbox) =
            crate::app_control::AppControlBridge::channel(crate::app_control::APP_CONTROL_TIMEOUT);
        let mut host = Host::new(workspace.clone());
        host.set_app_control_dispatcher(app_control_bridge);
        if !workspace_onboarding && let Err(error) = workspace::record_workspace_opened(&workspace)
        {
            crate::logging::warn("workspace", &format!("保存工作区历史失败：{error}"));
        }
        let workspaces = workspace::recent_workspaces(&workspace, settings::raw_json().as_ref());
        let task_index = task_index::load_task_index(&workspace);
        let prompt_history = crate::prompt_history::load_entries(&workspace);
        let (attachment_upload_tx, attachment_upload_rx) = smol::channel::unbounded();
        let shell_paths = crate::paths::ShellPaths::resolve();
        let worktree_data_base = shell_paths
            .as_ref()
            .map(|paths| paths.data_base().to_path_buf())
            .unwrap_or_else(|| workspace.clone());
        let worktree_db_path = shell_paths
            .as_ref()
            .map(|paths| paths.tasks_index_sqlite())
            .unwrap_or_else(|| workspace.join("tasks-index.sqlite"));
        let automation_service = match crate::automation::AutomationService::open(&worktree_db_path)
        {
            Ok(service) => {
                service.set_active_workspace(workspace.to_string_lossy().into_owned(), None);
                let service = Arc::new(service);
                host.set_automation_service(service.clone());
                Some(service)
            }
            Err(error) => {
                crate::logging::warn("automation", &format!("初始化自动化服务失败：{error}"));
                None
            }
        };
        let automation_scheduler = automation_service.as_ref().map(|service| {
            let scheduler =
                crate::automation_scheduler::AutomationScheduler::start(service.clone());
            // 与 Host::spawn_kernel 的 ReverseRouter 共享同一 BotReverseBridge，
            // 确保自动化派发前注册的回复目标对 bot/channel/reply 反向 RPC 实时可见。
            scheduler.set_bot_bridge(Some(host.bot_bridge().clone()));
            scheduler
        });
        let worktree_kernel_slot = crate::worktree_service::KernelSlot::new();
        let (worktree_event_tx, worktree_event_rx) = smol::channel::unbounded();
        let worktree_service = WorktreeService::new(
            worktree_data_base,
            worktree_db_path,
            worktree_kernel_slot,
            worktree_event_tx,
            true,
        );
        let (terminal_event_tx, terminal_event_rx) = smol::channel::unbounded();
        let terminal_service = Arc::new(crate::terminal::TerminalService::new(
            terminal_event_tx,
            Arc::new({
                let worktree_service = Arc::downgrade(&worktree_service);
                move |cwd: &str| {
                    worktree_service
                        .upgrade()
                        .is_some_and(|service| service.is_removing_path(Path::new(cwd)))
                }
            }),
        ));
        worktree_service.set_terminal_checker(Arc::new({
            let terminal_service = Arc::downgrade(&terminal_service);
            move |path: &str| {
                terminal_service
                    .upgrade()
                    .is_some_and(|service| service.has_terminals_under_path(path))
            }
        }));
        let terminal_focus = cx.focus_handle();
        let terminal_side_focus = cx.focus_handle();
        let terminal_bottom_bounds = Rc::new(Cell::new(None));
        let terminal_side_bounds = Rc::new(Cell::new(None));
        let browser_config_dir = crate::paths::ShellPaths::resolve()
            .map(|paths| paths.config_dir().join("browser"))
            .unwrap_or_else(|| std::env::temp_dir().join("nibi-gpui-browser"));
        let browser_permissions = crate::browser::SitePermissionStore::new(Some(
            browser_config_dir.join(crate::browser::SITE_PERMISSIONS_FILE),
        ));
        let browser_recent_visits = crate::browser::BrowserRecentVisits::new(Some(
            browser_config_dir.join(crate::browser::RECENT_VISITS_FILE),
        ));
        let browser_preview_key = crate::browser_preview::LocalPreviewKey::generate()
            .unwrap_or_else(|_| {
                let nanos = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos();
                let mut seed = [0u8; 32];
                seed[..16].copy_from_slice(&nanos.to_le_bytes());
                seed[16..24].copy_from_slice(&(std::process::id() as u64).to_le_bytes());
                crate::browser_preview::LocalPreviewKey::from_key_bytes(seed)
            });
        let browser_shared = crate::browser_host::BrowserHostShared::new();
        browser_shared.sync_permissions(&browser_permissions);
        let initial_file_dir = workspace.clone();
        let window_active = window.is_window_active();
        let window_visible = window.is_visible();
        let mut settings_snapshot = settings::load_settings();
        if crate::native_shell::linux_close_to_tray_migration_needed(
            crate::native_shell::current_platform(),
            settings_snapshot.close_to_tray_linux_migration_initialized,
        ) {
            if let Err(error) = settings::update_fields(&[
                ("closeToTrayOnWindows", Some(json!(false))),
                ("closeToTrayLinuxMigrationInitialized", Some(json!(true))),
            ]) {
                crate::logging::warn(
                    "native-shell",
                    &format!("保存 Linux 托盘迁移偏好失败：{error}"),
                );
            }
            settings_snapshot.close_to_tray_on_windows = false;
            settings_snapshot.close_to_tray_linux_migration_initialized = true;
        }
        let browser_host = crate::browser_host::BrowserHost::new(
            browser_config_dir.join("webview2-profile"),
            browser_preview_key,
            browser_shared.clone(),
            settings_snapshot.embedded_browser_allow_insecure_certificates,
        );
        let locale = settings_snapshot.resolved_locale();
        // Onboarding Record（H02）：NIBI 不做首启问卷（旧桌面 NIBI_ONBOARDING_DISABLED=true），
        // 判定链路保留：认领匿名记录 → shouldOnboard 落盘决策；失败保守不打扰，不阻塞启动。
        let onboarding_record_user_id = account::current_user_id();
        let _ = crate::onboarding_record::claim_anonymous_now(onboarding_record_user_id.as_deref());
        let _ = crate::onboarding_record::should_onboard_now(onboarding_record_user_id.as_deref());
        let latest_onboarding =
            crate::onboarding_record::get_latest_entry_now(onboarding_record_user_id.as_deref());
        let onboarding_occupation = latest_onboarding
            .as_ref()
            .and_then(|entry| entry.occupation.clone())
            .or_else(|| settings_snapshot.onboarding_occupation.clone())
            .or_else(|| Some("developer".to_owned()));
        let onboarding_memory_enabled = settings_snapshot.memory_enabled;
        let onboarding_proactive_suggestions_enabled =
            settings_snapshot.proactive_suggestions_enabled;
        let settings_section = settings_snapshot
            .last_settings_section
            .as_deref()
            .and_then(crate::settings_nav::SettingsSection::from_id)
            .unwrap_or(crate::settings_nav::SettingsSection::General);
        let terminal_shell_options = settings::list_integrated_terminal_shell_options();
        let zoom_level =
            crate::window_state::normalized_zoom_level(settings_snapshot.desktop_zoom_level);
        let last_window_maximized = settings_snapshot
            .desktop_window_size
            .as_ref()
            .is_some_and(|size| size.maximized);
        let about_info = crate::about::AboutInfo::current();
        let app_menu_bar = gpui_kit::component::menu::AppMenuBar::new(cx);
        let self_weak = cx.weak_entity();
        let appearance = theme::load_appearance();
        let system_dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let resolved_theme = appearance.theme.resolve(system_dark);
        let updater_ui = crate::app::update_view::UpdaterUi::new(&settings_snapshot, cx);
        let mut startup_timeline = crate::perf_telemetry::StartupTimeline::new();
        startup_timeline.mark_now(crate::perf_telemetry::StartupStage::Launch);
        let remote_ui = crate::app::remote_view::RemoteWorkspaceUi::new(window, cx);
        let relay_v2 = crate::app::relay_view::RelayV2Ui::new();
        let self_weak_for_scenes = self_weak.clone();
        let bots_cloud = cx.new(|cx| {
            let mut ui = crate::app::bots_view::BotsCloudUi::new(window, cx);
            ui.on_select_scene = Some(std::rc::Rc::new(
                move |prompt, navigate_automations, window, app_cx| {
                    if let Some(entity) = self_weak_for_scenes.upgrade() {
                        entity.update(app_cx, |this, cx| {
                            if navigate_automations {
                                if !this.automations_view_open {
                                    this.toggle_automations_view(cx);
                                }
                                return;
                            }
                            if !this.draft_mode && this.selected_session.is_none() {
                                this.start_new_session(cx);
                            }
                            let len = prompt.len();
                            this.composer.update(cx, |state, cx| {
                                state.set_value(&prompt, window, cx);
                                state.set_selected_range(len..len, cx);
                            });
                            let handle = this.composer.read(cx).focus_handle(cx);
                            handle.focus(window, cx);
                            cx.notify();
                        });
                    }
                },
            ));
            ui
        });
        bots_cloud.update(cx, |ui, ui_cx| ui.load_initial(ui_cx));
        let bots_cloud_subscription = cx.observe(&bots_cloud, |_, _, cx| cx.notify());
        let mut workspace_tabs = crate::workspace_tabs::WorkspaceTabRegistry::new();
        let initial_ws_path = workspace.to_string_lossy().into_owned();
        if let Ok(initial_key) = workspace_tabs.upsert_tab(None, &initial_ws_path, Some("main")) {
            let _ = workspace_tabs.set_active_tab("main", &initial_key);
        }
        let mut app = Self {
            workspace,
            workspaces,
            workspace_menu_open: false,
            workspace_onboarding,
            models: load_model_catalog(),
            model_menu_open: false,
            draft_model: None,
            settings: settings_snapshot,
            appearance,
            locale,
            system_dark,
            settings_menu_open: false,
            session_actions_menu_open: false,
            workbench_menu_open: false,
            composer_plus_menu_open: false,
            inspector_width_px: 420.0,
            inspector_resizing: false,
            inspector_drag_origin_x: 0.0,
            inspector_drag_origin_width: 420.0,
            settings_section,
            settings_highlight: None,
            settings_search_input,
            http_proxy_input,
            http_proxy_no_proxy_input,
            http_proxy_ca_cert_path_input,
            terminal_shell_options,
            onboarding_step: 0,
            onboarding_pending_workspace: None,
            data_base_dir_pending: None,
            data_base_dir_busy: false,
            data_base_dir_status: None,
            resource_panel_open: false,
            resource_loading: false,
            resource_error: None,
            resources: ResourceSnapshot::default(),
            extension_snapshot: crate::extensions::ExtensionSnapshot::default(),
            extension_loading: false,
            extension_error: None,
            extension_notice: None,
            extension_scope: crate::extensions::ExtensionScope::User,
            extension_editing_id: None,
            extension_editor_key: None,
            extension_event: "PreToolUse".to_owned(),
            extension_confirm: None,
            plugin_runtime: None,
            plugin_runtime_statuses: Vec::new(),
            plugin_runtime_signature: None,
            plugin_runtime_syncing: false,
            extension_name_input,
            extension_description_input,
            extension_content_input,
            extension_config_input,
            extension_marketplace_id_input,
            extension_marketplace_source_input,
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
            workflow_debug_run_id: None,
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
            file_line_focus: None,
            file_preview_scroll: UniformListScrollHandle::new(),
            file_search_results: None,
            file_search_loading: false,
            file_search_request: 0,
            file_rename_path: None,
            file_rename_input,
            file_delete_confirm_path: None,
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
            git_comparison: None,
            git_log: Vec::new(),
            git_checkpoints: Vec::new(),
            git_checkpoint_busy: false,
            git_checkpoint_restore_confirm: None,
            git_checkpoint_force_target: None,
            git_checkpoint_delete_confirm: None,
            git_discard_confirm: None,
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
            host,
            kernel: None,
            kernel_generation: 0,
            kernel_status: KernelStatus::Starting,
            conversation_subscription: None,
            resync_in_flight: false,
            session_lifecycle: None,
            session_lifecycle_loading: false,
            resume_watermark: None,
            unread_tracker: crate::session_lifecycle::SessionUnreadTracker::new(
                window_active,
                window_visible,
            ),
            window_active,
            window_visible,
            telemetry_notices: VecDeque::new(),
            window_handle: window.window_handle(),
            launch_guard,
            pending_oauth_callback: None,
            pending_payment_callback: None,
            pending_share_imports: Vec::new(),
            share_panel_open: false,
            share_turns: Vec::new(),
            share_selected_turns: BTreeSet::new(),
            share_access_mode: crate::share::AccessMode::Private,
            share_busy: false,
            share_phase: None,
            share_error: None,
            share_notice: None,
            share_result: None,
            share_capabilities: None,
            share_title_input,
            share_import_code_input,
            share_import_busy: false,
            share_import_error: None,
            share_import_notice: None,
            external_import_open: false,
            external_import_category: crate::external_import::ImportCategory::Skills,
            external_import_result: None,
            external_import_selected: BTreeSet::new(),
            external_import_target_scope: None,
            external_import_mode: crate::external_import::ImportMode::Copy,
            external_import_busy: false,
            external_import_error: None,
            external_import_summary: None,
            data_sync_categories: crate::data_sync::SyncCategory::ALL.into_iter().collect(),
            data_sync_mode: crate::data_sync::ImportMode::CreateOnly,
            data_sync_busy: false,
            data_sync_error: None,
            data_sync_notice: None,
            data_sync_export: None,
            data_sync_import: None,
            project_sync_logged_in: false,
            project_sync_loading: false,
            project_sync_action: None,
            project_sync_error: None,
            project_sync_notice: None,
            project_sync_projects: Vec::new(),
            project_sync_selected: None,
            project_sync_status: None,
            project_sync_manifest: None,
            project_sync_conflicts: Vec::new(),
            project_sync_conflict_revision: None,
            project_sync_conflict_project: None,
            project_sync_conflict_choices: BTreeMap::new(),
            project_sync_name_input,
            project_sync_join_input,
            project_sync_message_input,
            onboarding_occupation,
            onboarding_memory_enabled,
            onboarding_proactive_suggestions_enabled,
            onboarding_record_user_id,
            onboarding_record_notice: None,
            sessions: Vec::new(),
            session_filter: SessionFilter::All,
            task_index,
            automation_service,
            automation_scheduler,
            automations_view_open: false,
            automations_error: None,
            automations_notice: None,
            automations: Vec::new(),
            automation_filter: "all".to_owned(),
            automation_editor_open: false,
            automation_editing_id: None,
            automation_editor_history_tab: false,
            automation_editor_runs: Vec::new(),
            automation_runs_error: None,
            automation_delete_confirm: None,
            automation_action_busy: false,
            automation_form_error: None,
            automation_form_use_rule: false,
            automation_form_unit: crate::automation::ScheduleUnit::Daily,
            automation_form_monthly_weekday: false,
            automation_form_recurring: true,
            automation_form_mode: None,
            automation_form_anchor_at: None,
            automation_form_initial_cron: String::new(),
            automation_form_initial_rule: None,
            automation_form_target_task_id: None,
            automation_form_has_bot_target: false,
            automations_last_run_session: None,
            automations_last_refresh_bucket: 0,
            automation_title_input,
            automation_prompt_input,
            automation_cron_input,
            automation_interval_input,
            automation_hour_input,
            automation_minute_input,
            automation_weekdays_input,
            automation_monthdays_input,
            automation_months_input,
            automation_model_input,
            automation_end_at_input,
            automation_max_runs_input,
            auto_archive_scheduler_started: false,
            projects_panel_open: false,
            projects: Vec::new(),
            groups: crate::task_groups::TaskGroupStructure::default(),
            organization_error: None,
            organization_notice: None,
            project_editing_id: None,
            project_name_input,
            project_roots_input,
            group_editing_id: None,
            group_title_input,
            group_color: "gray".to_owned(),
            grouped_view_enabled: true,
            delete_archived_confirm: false,
            delete_archived_busy: false,
            app_control_receipts: crate::app_control::AppControlReceipts::default(),
            selected_session: None,
            conversation_state: ConversationState::default(),
            conversation_render_dirty: false,
            conversation_render_scheduled: false,
            conversation_scroll_to_bottom: false,
            conversation_force_bottom: false,
            sidebar_collapsed: false,
            theme: resolved_theme,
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
            held_queue_confirm_delivery: None,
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
            attachment_upload_tx,
            attachment_upload_queue: VecDeque::new(),
            active_attachment_uploads: 0,
            prompt_history,
            prompt_history_index: None,
            pending_composer_restore: None,
            pending_session_to_open: None,
            worktree_service,
            worktree_creations: Vec::new(),
            worktree_active_creation: None,
            worktree_action_busy: None,
            worktree_creation_action_error: None,
            worktree_output_expanded: false,
            draft_worktree_enabled: false,
            draft_worktree_ref: None,
            worktree_support_available: false,
            worktree_start_refs: None,
            worktree_start_refs_loading: false,
            worktree_ref_menu_open: false,
            worktree_panel_open: false,
            worktree_panel_project_id: None,
            worktree_panel_project_name: String::new(),
            worktree_panel_groups: Vec::new(),
            worktree_panel_loading: false,
            worktree_panel_error: None,
            worktree_panel_busy_path: None,
            worktree_panel_prune_busy: false,
            worktree_panel_confirm_delete: None,
            worktree_panel_row_errors: BTreeMap::new(),
            worktree_quit_confirm: false,
            worktree_quit_allow: false,
            selected_worktree_root: None,
            selected_worktree_available: true,
            terminal_service,
            terminal_focus,
            terminal_side_focus,
            terminal_panel_open: false,
            terminal_panel_height: 260.0,
            terminal_resizing: false,
            terminal_drag_start_y: 0.0,
            terminal_drag_start_height: 260.0,
            terminal_scroll_remainder: 0.0,
            terminal_tabs: Vec::new(),
            terminal_active_tab: None,
            terminal_side_open: false,
            terminal_side_tab: None,
            terminal_error: None,
            terminal_bottom_bounds,
            terminal_side_bounds,
            browser_host,
            browser_shared,
            browser_permissions,
            browser_recent_visits,
            browser_panel_open: false,
            browser_tabs: Vec::new(),
            browser_active_tab_id: None,
            browser_next_tab_id: 1,
            browser_address_input,
            browser_style_input,
            browser_text_input,
            browser_variable_input,
            browser_selected_variable: None,
            browser_sites_open: false,
            browser_error: None,
            browser_notice: None,
            browser_permission_prompt: None,
            browser_permission_queue: VecDeque::new(),
            browser_script_requests: BTreeMap::new(),
            browser_request_seq: 1,
            browser_pending_export: None,
            browser_import_busy: false,
            browser_import_status: None,
            browser_clear_busy: false,
            browser_clear_all_confirm: false,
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
            terminal_font_input,
            session_search,
            model_search,
            file_search,
            provider_key_input,
            conversation,
            plan_detail,
            scroll_handle: ScrollHandle::new(),
            zoom_level,
            about_open: false,
            about_info,
            app_menu_bar,
            tray: None,
            taskbar_badge: None,
            hidden_to_tray: false,
            explicit_quit: false,
            window_closing: false,
            last_window_maximized,
            window_size_persist_generation: 0,
            keep_awake_guard: None,
            keep_awake_pending: false,
            shortcut_recording: None,
            pending_interaction_tracker:
                crate::task_notifications::PendingInteractionTracker::default(),
            task_notification_deduper: crate::task_notifications::NotificationDeduper::default(),
            session_phase_baseline: None,
            notification_targets: BTreeMap::new(),
            active_notification_tags: VecDeque::new(),
            notification_sequence: 0,
            preinstalled_tools_open: false,
            preinstalled_tools_state: None,
            preinstalled_tools_loading: false,
            preinstalled_tools_error: None,
            preinstalled_tools_notice: None,
            preinstalled_tools_task_errors: BTreeMap::new(),
            preinstalled_tools_busy: None,
            preinstalled_tools_progress: None,
            preinstalled_tools_remove_confirm: None,
            preinstalled_tools_show_diagnostics: false,
            preinstalled_tools_show_licenses: false,
            preinstalled_tools_generation: 0,
            cua_operation_tracker: crate::cua::CuaOperationTracker::new(),
            cua_indicator: crate::cua::CuaIndicatorState::new(),
            cua_pip_router: crate::cua::CuaPipFocusRouter::new(),
            cua_indicator_ticking: false,
            cua_last_activity_poll: 0,
            cua_activity_inflight: false,
            cua_last_active_session: None,
            cua_permission_manager: crate::cua::CuaPermissionOnboardingManager::new(),
            cua_permission_status: None,
            cua_permission_querying: false,
            cua_permission_error: None,
            cua_onboarding_stage: None,
            cua_onboarding_result: None,
            cua_onboarding_error: None,
            cua_onboarding_notice: None,
            cua_observation: None,
            cua_observation_dismissed: None,
            cua_settings_notice: None,
            cua_settings_error: None,
            resource_manager: crate::app::resource_manager_view::ResourceManagerUi::default(),
            trajectory_viewer,
            feedback_center,
            updater_ui,
            remote_ui,
            active_remote_profile: None,
            relay_v2,
            bots_cloud,
            workspace_tabs,
            workspace_tab_profiles: BTreeMap::new(),
            relay_kernel_slot: Arc::new(std::sync::Mutex::new(None)),
            startup_timeline,
            self_weak,
            _subscriptions: vec![
                subscription,
                reply_subscription,
                rename_subscription,
                search_subscription,
                model_search_subscription,
                file_search_subscription,
                file_rename_subscription,
                settings_search_subscription,
                browser_address_subscription,
                quit_subscription,
                activation_subscription,
                visibility_subscription,
                appearance_subscription,
                window_bounds_subscription,
                feedback_description_subscription,
                feedback_contact_subscription,
                feedback_comment_subscription,
                trajectory_search_subscription,
                bots_cloud_subscription,
            ],
        };
        app.ensure_countdown_timer(cx);
        app.ensure_cua_indicator_timer(cx);
        app.refresh_task_views();
        app.ensure_auto_archive_scheduler(cx);
        app.start_kernel(cx);
        if let Some(receiver) = launch_receiver {
            app.spawn_launch_listener(receiver, cx);
        }
        app.spawn_app_control_listener(app_control_inbox, cx);
        app.spawn_attachment_upload_listener(attachment_upload_rx, cx);
        app.spawn_worktree_listener(worktree_event_rx, cx);
        app.spawn_terminal_listener(terminal_event_rx, cx);
        app.spawn_browser_event_listener(window, cx);
        app.spawn_worktree_reaper(cx);
        app.install_worktree_quit_guard(window, cx);
        app.initialize_native_shell(window, cx);
        app.initialize_updater(cx);
        app.handle_launch_request(pending_launch, cx);
        app.startup_timeline
            .mark_now(crate::perf_telemetry::StartupStage::ShellInit);
        app
    }
}

impl NibiDesktopApp {
    /// 供视觉回归测试退出窗口前解除托盘拦截与 Worktree 退出确认，避免测试进程挂起。
    pub fn shutdown_for_visual_snapshot_exit(&mut self) {
        self.explicit_quit = true;
        self.worktree_quit_allow = true;
        self.worktree_quit_confirm = false;
        self.relay_v2.stop_pump();
        self.shutdown_native_shell();
    }

    /// 供 `tests/visual_snapshots.rs` 注入确定性演示场景与主题（纯内存，零磁盘写盘与网络请求）。
    pub fn apply_visual_snapshot_scene(
        &mut self,
        scene: crate::visual_snapshot::VisualSnapshotScene,
        theme_kind: theme::ThemeKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::visual_snapshot::{
            DEMO_BYO_RELAY_TOKEN_HINT, DEMO_BYO_RELAY_URL, DEMO_QUESTION_ID,
            DEMO_QUESTION_SELECTED_VALUE, DEMO_QUESTION_TEXT, DEMO_REASONING_COLLAPSED_ID,
            DEMO_REASONING_EXPANDED_ID, DEMO_SESSION_DIFF_ID, DEMO_SESSION_PINNED_ID,
            DEMO_SESSION_UNREAD_ID, DEMO_SESSION_WORKING_ID, DEMO_TOOL_BASH_ID,
            DEMO_TOOL_EDIT_DIFF_ID, DEMO_WORKING_REASONING_ID, VisualSnapshotScene,
            demo_conversation_diff_snapshot, demo_conversation_working_snapshot, demo_models,
            demo_rust_preview_source, demo_sessions, demo_task_groups, demo_worktree_creations,
            theme_preference_for,
        };

        // 1. 清理所有模态、抽屉、浮层与菜单状态，防止跨场景残留。
        self.workspace_onboarding = false;
        self.about_open = false;
        self.settings_menu_open = false;
        self.session_actions_menu_open = false;
        self.workbench_menu_open = false;
        self.composer_plus_menu_open = false;
        self.model_menu_open = false;
        self.workspace_menu_open = false;
        self.worktree_ref_menu_open = false;
        self.git_branch_menu_open = false;
        self.file_panel_open = false;
        self.git_panel_open = false;
        self.changes_panel_open = false;
        self.terminal_panel_open = false;
        self.terminal_side_open = false;
        self.browser_panel_open = false;
        self.automations_view_open = false;
        self.provider_panel_open = false;
        self.usage_panel_open = false;
        self.resource_panel_open = false;
        self.plans_panel_open = false;
        self.debug_panel_open = false;
        self.storage_panel_open = false;
        self.projects_panel_open = false;
        self.workflow_panel_open = false;
        self.artifact_panel_open = false;
        self.attachment_panel_open = false;
        self.subagent_panel_open = false;
        self.account_panel_open = false;
        self.context_panel_open = false;
        self.share_panel_open = false;
        self.external_import_open = false;
        self.worktree_panel_open = false;
        self.preinstalled_tools_open = false;
        self.relay_v2.stop_pump();
        self.relay_v2.dialog_open = false;
        self.updater_ui.dialog_open = false;
        self.updater_ui.post_update_notes_open = false;
        self.updater_ui.force_update = None;
        self.resource_manager.open = false;
        self.trajectory_viewer.open = false;
        self.feedback_center.open = false;
        self.status_notice = None;
        self.rename_mode = false;
        self.delete_confirm = false;
        self.restart_confirm = false;
        self.retry_confirm = false;
        self.worktree_active_creation = None;
        self.interaction_answers.clear();
        self.snoozed_interactions.clear();
        self.pending_quotes.clear();
        self.attachments.clear();

        // 2. 固定语种、内核就绪态、字体缩放与宣纸主题（全站同步至 gpui_component::Theme）。
        self.locale = crate::i18n::Locale::ZhCn;
        crate::i18n::set_active_ui_locale(crate::i18n::Locale::ZhCn);
        self.kernel_status = KernelStatus::Ready;
        self.zoom_level = 0;
        self.sidebar_collapsed = false;
        self.grouped_view_enabled = true;
        self.session_filter = SessionFilter::All;

        self.appearance.theme = theme_preference_for(theme_kind);
        self.appearance.high_contrast = false;
        self.appearance.reduced_motion = false;
        self.theme = theme_kind;
        let palette = self
            .theme
            .palette_with_contrast(self.appearance.high_contrast);
        theme::sync_gpui_component_theme(self.theme, &palette, &self.appearance, Some(window), cx);

        // 3. 注入多分组侧边栏（含置顶、运行中、未读、Worktree）与模型目录。
        let models = demo_models();
        self.draft_model = models.first().cloned();
        self.models = models;
        self.sessions = demo_sessions();
        let _ = self.task_index.sync_sessions(&self.sessions);
        let _ = self.task_index.set_pinned(DEMO_SESSION_PINNED_ID, true);
        let _ = self.task_index.set_unread(DEMO_SESSION_UNREAD_ID, true);

        let workspace_path = self.workspace.to_string_lossy().into_owned();
        let workspace_key = {
            let key = self.task_index.workspace_path();
            if key.is_empty() {
                workspace_path.clone()
            } else {
                key.to_owned()
            }
        };
        self.groups = demo_task_groups(&workspace_key, &workspace_path);
        self.worktree_creations = demo_worktree_creations(&workspace_path);

        // 4. 清理文件树与 Git 面板缓存，按目标场景精确注入。
        files::clear_file_tree_state(&self.workspace);
        git::clear_git_ui_state(&self.workspace);
        self.file_selected = None;
        self.file_line_focus = None;
        self.file_error = None;
        self.git_status = None;
        self.git_branches.clear();
        self.git_selected = None;
        self.git_diff = None;
        self.git_log.clear();
        self.git_comparison = None;
        self.git_error = None;
        self.conversation_scroll_to_bottom = false;
        self.conversation_force_bottom = false;
        self.scroll_handle.set_offset(point(px(0.0), px(0.0)));
        self.composer.update(cx, |state, cx| {
            state.set_value("", window, cx);
        });

        match scene {
            VisualSnapshotScene::WelcomeDesk => {
                self.draft_mode = true;
                self.selected_session = None;
                self.conversation_state = ConversationState::default();
            }
            VisualSnapshotScene::ConversationDiffFiletree
            | VisualSnapshotScene::Responsive960pxDrawer => {
                self.draft_mode = false;
                self.selected_session = Some(DEMO_SESSION_DIFF_ID.to_owned());
                self.conversation_state = ConversationState::default();
                self.conversation_state
                    .apply_snapshot(&demo_conversation_diff_snapshot());
                self.conversation_state
                    .set_reasoning_expanded(DEMO_REASONING_COLLAPSED_ID, false);
                self.conversation_state
                    .set_reasoning_expanded(DEMO_REASONING_EXPANDED_ID, true);
                self.conversation_state
                    .set_tool_expanded(DEMO_TOOL_EDIT_DIFF_ID, true);
                self.conversation_state.set_tool_diff_mode(
                    DEMO_TOOL_EDIT_DIFF_ID,
                    gpui_kit::component::diff::DiffMode::Unified,
                );
                self.conversation_state
                    .set_tool_expanded(DEMO_TOOL_BASH_ID, false);
                self.interaction_answers.insert(
                    interaction_answer_key(DEMO_QUESTION_ID, DEMO_QUESTION_TEXT),
                    vec![DEMO_QUESTION_SELECTED_VALUE.to_owned()],
                );

                self.file_panel_open = true;
                self.inspector_width_px = 460.0;
                files::set_demo_file_tree(&self.workspace, Some(files::demo_rust_workspace_tree()));
                let preview_path = self
                    .workspace
                    .join("apps")
                    .join("nibi-desktop-gpui")
                    .join("src")
                    .join("theme.rs");
                self.file_selected = Some(files::set_demo_file_preview(
                    preview_path,
                    demo_rust_preview_source().to_owned(),
                    "text/x-rust",
                ));
                self.file_line_focus = Some((12, 22));
            }
            VisualSnapshotScene::InspectorGitWorking => {
                self.draft_mode = false;
                self.selected_session = Some(DEMO_SESSION_WORKING_ID.to_owned());
                self.conversation_state = ConversationState::default();
                self.conversation_state
                    .apply_snapshot(&demo_conversation_working_snapshot());
                self.conversation_state
                    .set_reasoning_expanded(DEMO_WORKING_REASONING_ID, false);

                self.git_panel_open = true;
                self.inspector_width_px = 500.0;
                let fixture = git::demo_git_fixture();
                self.git_status = Some(fixture.status);
                self.git_branches = fixture.branches;
                self.git_selected = fixture.selected_path.map(|path| {
                    let mode = if fixture.selected_staged {
                        GitDiffMode::Staged
                    } else {
                        GitDiffMode::Unstaged
                    };
                    (path, mode)
                });
                self.git_diff = fixture.diff_text;
                self.git_log = fixture.log;
                self.git_comparison = fixture.comparison;
                git::set_git_diff_mode(
                    &self.workspace,
                    gpui_kit::component::diff::DiffMode::Unified,
                );
            }
            VisualSnapshotScene::SettingsThemeGallery => {
                self.draft_mode = true;
                self.selected_session = None;
                self.conversation_state = ConversationState::default();
                self.settings_menu_open = true;
                self.settings_section = crate::settings_nav::SettingsSection::Appearance;
                self.settings_highlight = None;
            }
            VisualSnapshotScene::ByoRelayPairing => {
                self.draft_mode = true;
                self.selected_session = None;
                self.conversation_state = ConversationState::default();
                self.relay_v2.apply_demo_byo_relay_state(
                    DEMO_BYO_RELAY_URL,
                    Some(DEMO_BYO_RELAY_TOKEN_HINT),
                );
            }
        }

        cx.notify();
    }
}
