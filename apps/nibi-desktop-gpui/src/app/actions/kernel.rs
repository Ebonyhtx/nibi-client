//! app 动作（W0-01）：从 `app/mod.rs` 拆出的 `impl NibiDesktopApp` 方法块。

use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn unsubscribe_conversation(&mut self, cx: &mut Context<Self>) {
        let Some(subscription) = self.conversation_subscription.take() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            return;
        };
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .spawn(async move {
                    let _ = client.unsubscribe_conversation(
                        &subscription.session_id,
                        &subscription.subscription_id,
                    );
                })
                .await;
        })
        .detach();
    }

    /// 订阅当前会话：先 `ensureReady` 幂等恢复运行实例，再以重连水位
    /// （`logEpoch + seq`）或当前会话水位带 `base` 订阅续传，最后 `getState` 校准生命周期快照。
    pub(in crate::app) fn subscribe_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        let gate_service = self.worktree_service.clone();
        let gate_cwd = self
            .task_index
            .read_task_cwd(&crate::project_storage::TaskRef {
                workspace_path: self.workspace.to_string_lossy().into_owned(),
                workspace_identity: None,
                task_id: session_id.clone(),
            })
            .ok()
            .flatten();
        let base = self
            .resume_watermark
            .as_ref()
            .and_then(|watermark| {
                watermark
                    .base_for(&session_id)
                    .map(|(epoch, seq)| (epoch.to_owned(), seq))
            })
            .or_else(|| {
                let state = &self.conversation_state;
                match state.log_epoch.as_deref().filter(|epoch| !epoch.is_empty()) {
                    Some(epoch) if state.seq > 0 => Some((epoch.to_owned(), state.seq)),
                    _ => None,
                }
            });
        cx.spawn(async move |this, cx| {
            let subscribe_workspace = workspace.clone();
            let subscribe_session = session_id.clone();
            let gate_session = session_id.clone();
            let client_for_subscribe = client.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let base_ref = base.as_ref().map(|(epoch, seq)| (epoch.as_str(), *seq));
                    gate_service.run_guarded_session_operation(&gate_session, gate_cwd, || {
                        client_for_subscribe.ensure_session_ready(&subscribe_session)?;
                        let ack = client_for_subscribe.subscribe_conversation(
                            &subscribe_workspace,
                            &subscribe_session,
                            base_ref,
                        )?;
                        let lifecycle = client_for_subscribe
                            .session_lifecycle_state(&subscribe_session)
                            .ok();
                        Ok::<_, String>((ack, lifecycle))
                    })
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            let mut stale_subscription: Option<String> = None;
            entity.update(cx, |app, cx| {
                if app.kernel_generation != generation {
                    return;
                }
                match result {
                    Ok((ack, lifecycle)) => {
                        if app.selected_session.as_deref() == Some(session_id.as_str()) {
                            if !ack.log_epoch.is_empty() {
                                app.conversation_state.log_epoch = Some(ack.log_epoch.clone());
                            }
                            app.conversation_subscription = Some(ConversationSubscription {
                                session_id: session_id.clone(),
                                subscription_id: ack.subscription_id.clone(),
                            });
                            app.resync_in_flight = false;
                            if app
                                .resume_watermark
                                .as_ref()
                                .is_some_and(|watermark| watermark.session_id == session_id)
                            {
                                app.resume_watermark = None;
                            }
                            if let Some(snapshot) = lifecycle {
                                app.apply_lifecycle_snapshot(snapshot);
                            }
                        } else {
                            stale_subscription = Some(ack.subscription_id);
                        }
                    }
                    Err(error) => {
                        if app.selected_session.as_deref() == Some(session_id.as_str()) {
                            app.resync_in_flight = false;
                            let label = if error == "worktree.removing" {
                                super::worktree::worktree_error_label("removing")
                            } else {
                                error
                            };
                            app.status_notice = Some(format!("订阅会话失败：{label}"));
                        }
                    }
                }
                cx.notify();
            });
            if let Some(subscription_id) = stale_subscription {
                cx.background_executor()
                    .spawn(async move {
                        let _ = client.unsubscribe_conversation(&session_id, &subscription_id);
                    })
                    .await;
            }
        })
        .detach();
    }

    /// 应用生命周期快照：只接受当前选中会话，并按 revision 丢弃迟到的旧观察。
    pub(in crate::app) fn apply_lifecycle_snapshot(&mut self, snapshot: LifecycleSnapshot) -> bool {
        if self.selected_session.as_deref() != Some(snapshot.session_id.as_str()) {
            return false;
        }
        if let Some(existing) = &self.session_lifecycle
            && existing.session_id == snapshot.session_id
            && snapshot.revision < existing.revision
        {
            return false;
        }
        let was_faulted = self
            .session_lifecycle
            .as_ref()
            .is_some_and(LifecycleSnapshot::is_faulted);
        if snapshot.is_faulted() {
            self.status_notice = Some(format!("会话运行实例异常：{}", snapshot.label()));
        } else if snapshot.is_ready() && was_faulted {
            self.status_notice = Some("会话运行实例已恢复。".to_owned());
        }
        self.session_lifecycle = Some(snapshot);
        true
    }

    pub(in crate::app) fn refresh_session_lifecycle(&mut self, cx: &mut Context<Self>) {
        if self.session_lifecycle_loading || self.draft_mode {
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
        self.session_lifecycle_loading = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.session_lifecycle_state(&session_id) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.kernel_generation != generation {
                    return;
                }
                app.session_lifecycle_loading = false;
                match result {
                    Ok(snapshot) => {
                        app.apply_lifecycle_snapshot(snapshot);
                    }
                    Err(error) => {
                        app.status_notice = Some(format!("读取会话生命周期失败：{error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn handle_window_state_changed(
        &mut self,
        active: bool,
        visible: bool,
        cx: &mut Context<Self>,
    ) {
        self.window_active = active;
        self.window_visible = visible;
        let effects = self.unread_tracker.window_state_changed(
            active,
            visible,
            self.selected_session.as_deref(),
            self.draft_mode,
        );
        if !effects.is_empty() {
            self.apply_unread_effects(effects, cx);
        }
        self.handle_cua_window_focus(active);
    }

    fn apply_unread_effects(
        &mut self,
        effects: Vec<crate::session_lifecycle::UnreadEffect>,
        cx: &mut Context<Self>,
    ) {
        use crate::session_lifecycle::UnreadEffect;
        for effect in effects {
            match effect {
                UnreadEffect::MarkUnread {
                    session_id,
                    clear_on_return,
                } => match self.task_index.set_unread(&session_id, true) {
                    Ok(Some(marker)) => {
                        self.unread_tracker
                            .record_marker(&session_id, marker, clear_on_return);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        crate::logging::warn(
                            "task-unread",
                            &format!("标记未读失败（{session_id}）：{error}"),
                        );
                    }
                },
                UnreadEffect::ClearUnread {
                    session_id,
                    expected_marker,
                } => {
                    if let Err(error) = self
                        .task_index
                        .clear_unread_if_matches(&session_id, expected_marker)
                    {
                        crate::logging::warn(
                            "task-unread",
                            &format!("自动清除未读失败（{session_id}）：{error}"),
                        );
                    }
                }
            }
        }
        cx.notify();
    }

    fn schedule_session_idle_reclaim(&mut self, session_id: String, cx: &mut Context<Self>) {
        if session_id.trim().is_empty() {
            return;
        }
        let generation = self.kernel_generation;
        let workspace = self.workspace.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(crate::session_lifecycle::SESSION_IDLE_RECLAIM_DELAY)
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.kernel_generation != generation || app.workspace != workspace {
                    return;
                }
                app.reclaim_idle_session(session_id, cx);
            });
        })
        .detach();
    }

    fn reclaim_idle_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        if !crate::session_lifecycle::should_reclaim_idle_session(
            &session_id,
            self.selected_session.as_deref(),
            self.draft_mode,
            &self.sessions,
        ) {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let generation = self.kernel_generation;
        cx.spawn(async move |this, cx| {
            let io_session_id = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let snapshot = client.session_lifecycle_state(&io_session_id)?;
                    if !crate::session_lifecycle::lifecycle_needs_stop(&snapshot) {
                        return Ok(false);
                    }
                    client.stop_session_runtime(&io_session_id)?;
                    Ok::<bool, String>(true)
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.kernel_generation != generation {
                    return;
                }
                match result {
                    Ok(true) => {
                        crate::logging::info(
                            "session-lifecycle",
                            &format!("已释放空闲会话运行实例：{session_id}"),
                        );
                        if app.selected_session.as_deref() == Some(session_id.as_str())
                            && app
                                .session_lifecycle
                                .as_ref()
                                .is_some_and(|snapshot| snapshot.session_id == session_id)
                        {
                            app.session_lifecycle = None;
                            cx.notify();
                        }
                    }
                    Ok(false) => {}
                    Err(error) => {
                        crate::logging::warn(
                            "session-lifecycle",
                            &format!("检查空闲会话失败（{session_id}）：{error}"),
                        );
                    }
                }
            });
        })
        .detach();
    }

    /// 帧序号断档时请求 `v4/conversation/resync`；失败回退为重新订阅。
    pub(in crate::app) fn request_session_resync(&mut self, cx: &mut Context<Self>) {
        if self.resync_in_flight {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(subscription) = self
            .conversation_subscription
            .clone()
            .filter(|subscription| subscription.session_id == session_id)
        else {
            self.subscribe_session(session_id, cx);
            return;
        };
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let generation = self.kernel_generation;
        let base = self
            .conversation_state
            .log_epoch
            .clone()
            .filter(|epoch| !epoch.is_empty())
            .map(|epoch| (epoch, self.conversation_state.seq));
        self.resync_in_flight = true;
        cx.spawn(async move |this, cx| {
            let resync_session = subscription.session_id.clone();
            let resync_subscription = subscription.subscription_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let base_ref = base.as_ref().map(|(epoch, seq)| (epoch.as_str(), *seq));
                    client.resync_conversation(
                        &resync_session,
                        &resync_subscription,
                        base_ref,
                        false,
                    )
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.kernel_generation != generation {
                    return;
                }
                app.resync_in_flight = false;
                match result {
                    Ok(ack) => {
                        if !ack.log_epoch.is_empty() {
                            app.conversation_state.log_epoch = Some(ack.log_epoch);
                        }
                    }
                    Err(error) => {
                        app.status_notice = Some(format!("会话同步失败，正在重新订阅：{error}"));
                        app.conversation_subscription = None;
                        if let Some(session_id) = app.selected_session.clone() {
                            app.subscribe_session(session_id, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 按内核 `v4/sessionsIndex/reconcile` 对账，移除已删除或不存在的会话。
    pub(in crate::app) fn reconcile_session_index(&mut self, cx: &mut Context<Self>) {
        let session_ids: Vec<String> = self
            .sessions
            .iter()
            .take(200)
            .map(|session| session.id.clone())
            .collect();
        if session_ids.is_empty() {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.reconcile_sessions(&workspace, &session_ids) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.kernel_generation != generation {
                    return;
                }
                match result {
                    Ok(entries) => {
                        let removed: BTreeSet<String> = entries
                            .into_iter()
                            .filter(|entry| !entry.exists || entry.deleted)
                            .map(|entry| entry.session_id)
                            .collect();
                        if removed.is_empty() {
                            return;
                        }
                        let before = app.sessions.len();
                        app.sessions
                            .retain(|session| !removed.contains(&session.id));
                        if app.sessions.len() != before {
                            app.reconcile_selected_session_after_removal(cx);
                            cx.notify();
                        }
                    }
                    Err(error) => {
                        app.status_notice = Some(format!("会话列表对账失败：{error}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(in crate::app) fn cancel_inflight_prompt_enhance(&mut self, cx: &mut Context<Self>) {
        if let Some(operation_id) = self.prompt_enhance_operation_id.take()
            && let Some(client) = self.kernel.clone()
        {
            cx.spawn(async move |_this, cx| {
                cx.background_executor()
                    .spawn(async move {
                        let _ = client.cancel_generate_text(&operation_id);
                    })
                    .await;
            })
            .detach();
        }
        self.prompt_enhancing = false;
        self.prompt_enhance_cancelled = None;
    }

    pub(in crate::app) fn cancel_inflight_git_generation(&mut self, cx: &mut Context<Self>) {
        if let Some(operation_id) = self.git_generate_operation_id.take()
            && let Some(client) = self.kernel.clone()
        {
            cx.spawn(async move |_this, cx| {
                cx.background_executor()
                    .spawn(async move {
                        let _ = client.cancel_generate_text(&operation_id);
                    })
                    .await;
            })
            .detach();
        }
        self.git_generating_message = false;
        self.git_generate_cancelled = None;
    }

    pub(in crate::app) fn reconnect_kernel(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.kernel_status, KernelStatus::Error(_)) {
            return;
        }
        let previous_selected = self.selected_session.clone();
        let was_draft = self.draft_mode;
        self.resume_watermark = crate::session_lifecycle::ResumeWatermark::from_state(
            previous_selected.as_deref(),
            self.conversation_state.log_epoch.as_deref(),
            self.conversation_state.seq,
        );
        self.pending_session_to_open = if was_draft { None } else { previous_selected };
        self.session_lifecycle_loading = false;
        self.unread_tracker = crate::session_lifecycle::SessionUnreadTracker::new(
            self.window_active,
            self.window_visible,
        );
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
        self.clear_attachments();
        self.additional_directories.clear();
        self.clear_pending_quotes();
        self.conversation_state = ConversationState::default();
        self.reset_conversation_render_queue(true);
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
        self.workflow_debug_run_id = None;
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
        self.cancel_inflight_prompt_enhance(cx);
        self.cancel_inflight_git_generation(cx);
        self.kernel_status = KernelStatus::Starting;
        self.set_markdown("正在重新连接 Rust 内核…", cx);
        self.start_kernel(cx);
        cx.notify();
    }

    pub(in crate::app) fn start_kernel(&mut self, cx: &mut Context<Self>) {
        self.conversation_subscription = None;
        self.resync_in_flight = false;
        self.session_lifecycle = None;
        self.session_lifecycle_loading = false;
        self.telemetry_notices.clear();
        self.host.set_workspace(self.workspace.clone());
        if let Some(scheduler) = &self.automation_scheduler {
            scheduler.set_kernel(None);
        }
        if let Some(service) = &self.automation_service {
            service.set_active_workspace(self.workspace.to_string_lossy().into_owned(), None);
        }
        self.host.shutdown_kernel();
        self.kernel = None;
        self.worktree_service.kernel_slot().set(None);
        self.slash_commands.clear();
        self.kernel_generation = self.kernel_generation.wrapping_add(1);
        let generation = self.kernel_generation;
        self.clear_cua_runtime_state();
        let workspace = self.workspace.clone();
        let dynamic_workflow_mode = self.settings.dynamic_workflow_mode.clone();
        let events = self.host.subscribe_events();
        match self.host.spawn_kernel(generation) {
            Ok(client) => {
                client.set_dynamic_workflow_mode(&dynamic_workflow_mode);
                self.kernel = Some(client.clone());
                if let Some(scheduler) = &self.automation_scheduler {
                    scheduler.set_kernel(Some(client.clone()));
                }
                self.worktree_service.kernel_slot().set(Some(
                    client.clone() as Arc<dyn crate::worktree_service::WorktreeKernel>
                ));
                cx.spawn(async move |this, cx| {
                    while let Ok(host_event) = events.recv().await {
                        let HostEvent::Kernel {
                            generation: event_generation,
                            event,
                        } = host_event;
                        let Some(entity) = this.upgrade() else {
                            break;
                        };
                        let keep_running = entity.update(cx, |app, cx| {
                            if app.kernel_generation != generation {
                                return false;
                            }
                            if event_generation != generation {
                                return true;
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

                // 启动后异步加载启用插件的 runtime 声明并对账扩展宿主（不阻塞首屏）。
                let runtime_workspace = workspace.clone();
                cx.spawn(async move |this, cx| {
                    let task_workspace = runtime_workspace.clone();
                    let plugins = cx
                        .background_executor()
                        .spawn(async move {
                            let paths =
                                crate::extensions::ExtensionPaths::resolve(&task_workspace)?;
                            crate::extensions::load_plugin_list(&paths, &[]).ok()
                        })
                        .await;
                    if let (Some(plugins), Some(entity)) = (plugins, this.upgrade()) {
                        entity.update(cx, |app, cx| {
                            if app.workspace != runtime_workspace
                                || app.kernel_generation != generation
                            {
                                return;
                            }
                            app.extension_snapshot.plugins = plugins;
                            app.sync_plugin_runtime(cx);
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            Err(error) => {
                self.kernel_status = KernelStatus::Error(error.clone());
                let markdown = format!(
                    "# 无法启动 Rust 内核\n\n{error}\n\n请先在 `kernel/` 目录构建内核二进制（`cargo build -p nibi-kernel-cli --bin nibi-rs --release`），或设置 `NIBI_KERNEL_BIN` 与 `NIBI_WORKSPACE`；发布包应随包提供 `resources/rust-kernel/nibi-rs` 与 `resources/rust-kernel/nibi-rs.exe`。\n\n当前工作区：`{}`",
                    workspace.display()
                );
                self.set_markdown(&markdown, cx);
            }
        }
    }

    pub(in crate::app) fn switch_workspace(&mut self, workspace: PathBuf, cx: &mut Context<Self>) {
        self.workspace_menu_open = false;
        self.model_menu_open = false;
        if workspace == self.workspace {
            cx.notify();
            return;
        }
        let Some(workspace) = crate::workspace::valid_workspace(&workspace) else {
            self.status_notice = Some(format!(
                "无法打开工作区（需要本机存在的绝对目录）：{}",
                workspace.display()
            ));
            cx.notify();
            return;
        };
        self.workspace = workspace;
        self.clear_cua_runtime_state();
        self.reload_prompt_history();
        self.workspace_onboarding = false;
        self.task_index = crate::task_index::load_task_index(&self.workspace);
        self.refresh_task_views();
        self.delete_archived_confirm = false;
        self.delete_archived_busy = false;
        self.file_current_dir = self.workspace.clone();
        self.file_selected = None;
        self.file_line_focus = None;
        self.file_search_results = None;
        self.file_search_loading = false;
        self.file_search_request = self.file_search_request.wrapping_add(1);
        self.file_rename_path = None;
        self.file_delete_confirm_path = None;
        let persistence_error = match crate::workspace::record_workspace_opened(&self.workspace) {
            Ok(_) => None,
            Err(error) => {
                crate::logging::warn("workspace", &format!("保存工作区历史失败：{error}"));
                Some(error)
            }
        };
        self.workspaces = crate::workspace::recent_workspaces(
            &self.workspace,
            crate::settings::raw_json().as_ref(),
        );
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
        self.clear_attachments();
        self.additional_directories.clear();
        self.clear_pending_quotes();
        self.pending_composer_restore = None;
        self.pending_session_to_open = None;
        self.resume_watermark = None;
        self.session_lifecycle_loading = false;
        self.pending_interaction_tracker.reset();
        self.session_phase_baseline = None;
        self.unread_tracker = crate::session_lifecycle::SessionUnreadTracker::new(
            self.window_active,
            self.window_visible,
        );
        self.worktree_active_creation = None;
        self.worktree_action_busy = None;
        self.worktree_creation_action_error = None;
        self.worktree_output_expanded = false;
        self.draft_worktree_enabled = false;
        self.draft_worktree_ref = None;
        self.worktree_support_available = false;
        self.worktree_start_refs = None;
        self.worktree_start_refs_loading = false;
        self.worktree_ref_menu_open = false;
        self.worktree_panel_open = false;
        self.worktree_panel_project_id = None;
        self.worktree_panel_groups.clear();
        self.worktree_panel_error = None;
        self.worktree_panel_confirm_delete = None;
        self.worktree_panel_row_errors.clear();
        self.worktree_quit_confirm = false;
        self.selected_worktree_root = None;
        self.selected_worktree_available = true;
        self.dispose_workspace_terminals();
        self.editing_query = None;
        self.editing_queue_item = None;
        self.held_queue_confirm = None;
        self.forking = false;
        self.feedback_busy = false;
        self.conversation_state = ConversationState::default();
        self.reset_conversation_render_queue(true);
        self.status_notice = persistence_error.map(|error| format!("保存工作区历史失败：{error}"));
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
        self.workflow_debug_run_id = None;
        self.reset_workflow_events();
        self.reset_workflow_detail();
        self.provider_loading = false;
        self.provider_mutating = false;
        self.provider_testing = None;
        self.cancel_inflight_prompt_enhance(cx);
        self.cancel_inflight_git_generation(cx);
        self.kernel_status = KernelStatus::Starting;
        self.set_markdown("正在连接 Rust 内核…", cx);
        self.start_kernel(cx);
        cx.notify();
    }

    /// 会话列表变化后把可见会话的基础元数据同步进 `tasks-index.sqlite`（W1-04）。
    pub(in crate::app) fn sync_task_index(&mut self) {
        if let Err(error) = self.task_index.sync_sessions(&self.sessions) {
            crate::logging::warn("task-index", &format!("同步任务索引失败：{error}"));
        }
        if let Some(service) = &self.automation_service {
            let scope = crate::automation::service::WorkspaceScope::new(
                self.workspace.to_string_lossy().into_owned(),
                None,
            );
            if let Err(error) = service.sync_task_bindings(Some(&scope)) {
                crate::logging::warn("automation", &format!("同步任务 cron 绑定失败：{error}"));
            }
        }
        self.refresh_task_views();
    }

    /// 合并内核会话列表快照：保留内存里较新的 phase/交互/标题/活动时间，再同步任务索引。
    pub(in crate::app) fn apply_loaded_sessions(&mut self, mut sessions: Vec<SessionSummary>) {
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
                if summary.title == "未命名任务" && existing.title != "未命名任务" {
                    summary.title = existing.title.clone();
                }
                if existing.last_activity_at > summary.last_activity_at {
                    summary.last_activity_at = existing.last_activity_at;
                }
            }
        }
        self.sessions = sessions;
        self.sync_task_index();
    }

    pub(in crate::app) fn handle_sessions_loaded(
        &mut self,
        result: Result<Vec<SessionSummary>, String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(sessions) => {
                self.kernel_status = KernelStatus::Ready;
                self.apply_loaded_sessions(sessions);
                self.reconcile_session_index(cx);
                self.refresh_worktree_support(cx);
                if let Some(pending) = self.pending_session_to_open.take()
                    && self.sessions.iter().any(|session| session.id == pending)
                {
                    self.activate_session(pending, cx);
                    self.consume_pending_share_imports(cx);
                    cx.notify();
                    return;
                }
                if let Some(first) = self.sessions.first() {
                    let session_id = first.id.clone();
                    self.activate_session(session_id, cx);
                } else {
                    self.start_new_session(cx);
                }
                self.consume_pending_share_imports(cx);
            }
            Err(error) => {
                self.kernel_status = KernelStatus::Error(error.clone());
                self.set_markdown(&format!("无法读取会话列表：{error}"), cx);
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn activate_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        let previous_session = self.selected_session.clone();
        if self.selected_session.as_deref() != Some(session_id.as_str()) {
            self.release_editing_queue_lock(cx);
            self.cancel_inflight_prompt_enhance(cx);
            if let Some(previous) = previous_session
                && previous != session_id
            {
                let effects = self.unread_tracker.session_left(&previous);
                if !effects.is_empty() {
                    self.apply_unread_effects(effects, cx);
                }
                self.schedule_session_idle_reclaim(previous, cx);
            }
            if self
                .resume_watermark
                .as_ref()
                .is_some_and(|watermark| watermark.session_id != session_id)
            {
                self.resume_watermark = None;
            }
        }
        self.unread_tracker.session_selected(&session_id);
        self.pending_interaction_tracker.reset();
        self.unsubscribe_conversation(cx);
        self.resync_in_flight = false;
        self.session_lifecycle = None;
        self.session_lifecycle_loading = false;
        self.clear_deletion_state();
        self.draft_mode = false;
        self.model_menu_open = false;
        self.draft_model = None;
        self.worktree_active_creation = None;
        self.draft_worktree_enabled = false;
        self.draft_worktree_ref = None;
        self.worktree_ref_menu_open = false;
        self.worktree_start_refs = None;
        self.worktree_start_refs_loading = false;
        self.worktree_creation_action_error = None;
        self.selected_worktree_root = None;
        self.selected_worktree_available = true;
        self.loading_older = false;
        self.rename_mode = false;
        self.delete_confirm = false;
        self.restart_confirm = false;
        self.restarting = false;
        self.retry_confirm = false;
        self.retrying_turn = false;
        self.selected_session = Some(session_id.clone());
        self.clear_session_unread(&session_id);
        self.conversation_state.reset_for(&session_id);
        self.reset_conversation_render_queue(true);
        self.config_busy = false;
        self.interaction_busy = None;
        self.interaction_answers.clear();
        self.snoozed_interactions.clear();
        self.clear_attachments();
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
        if self.kernel.is_none() {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        }
        self.subscribe_session(session_id.clone(), cx);
        self.refresh_selected_worktree_placement(session_id, cx);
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

    pub(in crate::app) fn handle_kernel_event(
        &mut self,
        event: KernelEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        match event {
            KernelEvent::StorageState { phase, error_code } => {
                if phase == "failed" {
                    let detail = error_code.unwrap_or_else(|| "unknown".to_owned());
                    self.kernel_status = KernelStatus::Error(format!("存储启动失败：{detail}"));
                    self.status_notice = Some(format!("内核存储启动失败：{detail}"));
                    cx.notify();
                }
            }
            KernelEvent::CuaOperation { payload } => {
                self.handle_cua_operation_event(&payload, cx);
            }
            KernelEvent::CuaPermissionObservation { payload } => {
                self.handle_cua_permission_observation(&payload, cx);
            }
            KernelEvent::Frame {
                topic,
                subscription_id,
                from_seq,
                to_seq,
                payload,
            } => {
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
                if let Some(subscription) = &self.conversation_subscription
                    && subscription.session_id == session_id
                    && !subscription_id.is_empty()
                    && subscription.subscription_id != subscription_id
                {
                    return true;
                }
                match payload["kind"].as_str().unwrap_or_default() {
                    "snapshot" => {
                        if let Some(snapshot) = payload.get("snapshot") {
                            self.conversation_state.apply_snapshot(snapshot);
                            self.conversation_state.seq = self.conversation_state.seq.max(to_seq);
                            self.sync_pending_interaction_state();
                            self.handle_pending_interaction_notifications(cx);
                            self.sync_selected_title();
                            self.sync_searchable_text();
                            let scroll_to_bottom = self.conversation_force_bottom
                                || self.conversation_sticks_to_bottom();
                            self.conversation_force_bottom = false;
                            self.schedule_conversation_refresh(scroll_to_bottom, cx);
                        }
                    }
                    "deltas" => {
                        if from_seq > self.conversation_state.seq {
                            self.request_session_resync(cx);
                            return true;
                        }
                        let changed = payload
                            .get("deltas")
                            .is_some_and(|deltas| self.conversation_state.apply_deltas(deltas));
                        self.conversation_state.seq = self.conversation_state.seq.max(to_seq);
                        if changed {
                            self.sync_pending_interaction_state();
                            self.handle_pending_interaction_notifications(cx);
                            self.sync_selected_title();
                            if self.conversation_state.phase != "running" {
                                self.sync_searchable_text();
                            }
                            let scroll_to_bottom = self.conversation_scroll_to_bottom
                                || self.conversation_sticks_to_bottom();
                            self.schedule_conversation_refresh(scroll_to_bottom, cx);
                        }
                    }
                    _ => {}
                }
            }
            KernelEvent::Lifecycle {
                session_id,
                payload,
            } => {
                if self.selected_session.as_deref() == Some(session_id.as_str())
                    && let Some(snapshot) = LifecycleSnapshot::parse(&payload)
                    && self.apply_lifecycle_snapshot(snapshot)
                {
                    cx.notify();
                }
            }
            KernelEvent::Telemetry { method, payload } => {
                if method == "process/networkRequests" {
                    let ingested = crate::resource_monitor::ingest_kernel_network_batch(&payload);
                    if ingested > 0
                        && self.resource_manager.open
                        && self.resource_manager.tab
                            == crate::app::resource_manager_view::ResourceManagerTab::Network
                    {
                        if let Ok(snapshot) = crate::resource_monitor::network_capture_snapshot() {
                            self.resource_manager.network_snapshot = Some(snapshot);
                        }
                        cx.notify();
                    }
                }
                let notice = TelemetryNotice::from_payload(&method, &payload, now_millis());
                push_bounded(&mut self.telemetry_notices, notice);
                if self.debug_panel_open {
                    cx.notify();
                }
            }
            KernelEvent::Exited(reason) => {
                if let Some(scheduler) = &self.automation_scheduler {
                    scheduler.set_kernel(None);
                }
                self.kernel_status = KernelStatus::Error(reason.clone());
                self.status_notice = Some(reason);
                cx.notify();
            }
        }
        true
    }

    pub(in crate::app) fn reset_conversation_render_queue(&mut self, force_bottom: bool) {
        self.conversation_render_dirty = false;
        self.conversation_scroll_to_bottom = false;
        self.conversation_force_bottom = force_bottom;
    }

    fn conversation_sticks_to_bottom(&self) -> bool {
        let offset = self.scroll_handle.offset();
        let max_offset = self.scroll_handle.max_offset();
        should_stick_to_bottom(f32::from(offset.y), f32::from(max_offset.y))
    }

    /// 合并同一帧内的多个会话 delta：只标记脏并预约一次 16ms 后的刷新/渲染。
    pub(in crate::app) fn schedule_conversation_refresh(
        &mut self,
        scroll_to_bottom: bool,
        cx: &mut Context<Self>,
    ) {
        self.conversation_render_dirty = true;
        if scroll_to_bottom {
            self.conversation_scroll_to_bottom = true;
        }
        if self.conversation_render_scheduled {
            return;
        }
        self.conversation_render_scheduled = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RENDER_COALESCE_DELAY).await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| app.flush_conversation_render(cx));
        })
        .detach();
    }

    pub(in crate::app) fn flush_conversation_render(&mut self, cx: &mut Context<Self>) {
        self.conversation_render_scheduled = false;
        if !self.conversation_render_dirty {
            return;
        }
        self.conversation_render_dirty = false;
        self.refresh_markdown(cx);
        if self.conversation_scroll_to_bottom {
            self.scroll_handle.scroll_to_bottom();
            self.conversation_scroll_to_bottom = false;
        }
        cx.notify();
    }

    pub(in crate::app) fn handle_sessions_index_frame(
        &mut self,
        payload: &Value,
        cx: &mut Context<Self>,
    ) {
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
                let previous_ids: Vec<String> = self
                    .sessions
                    .iter()
                    .map(|session| session.id.clone())
                    .collect();
                self.sessions = sessions;
                for session_id in previous_ids {
                    if !self.sessions.iter().any(|session| session.id == session_id) {
                        self.unread_tracker.remove_session(&session_id);
                    }
                }
                self.sync_task_index();
                if !self.draft_mode && self.selected_session.is_some() {
                    self.refresh_markdown(cx);
                }
                self.reconcile_selected_session_after_removal(cx);
                self.reconcile_session_index(cx);
                self.emit_terminal_notifications(cx);
                cx.notify();
            }
            "deltas" => {
                let Some(deltas) = payload["deltas"].as_array() else {
                    return;
                };
                let mut changed = false;
                let mut titles_changed = false;
                let mut completions: Vec<String> = Vec::new();
                let mut removed_ids: Vec<String> = Vec::new();
                for delta in deltas {
                    match delta["op"].as_str().unwrap_or_default() {
                        "session.upserted" => {
                            if let Some(summary) = SessionSummary::from_value(&delta["session"]) {
                                let previous = self
                                    .sessions
                                    .iter()
                                    .find(|session| session.id == summary.id)
                                    .cloned();
                                if crate::session_lifecycle::is_completion_transition(
                                    previous.as_ref(),
                                    &summary,
                                ) {
                                    completions.push(summary.id.clone());
                                }
                                if previous
                                    .as_ref()
                                    .is_none_or(|previous| previous.title != summary.title)
                                {
                                    titles_changed = true;
                                }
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
                                    titles_changed = true;
                                    removed_ids.push(session_id.to_owned());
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
                    self.sync_task_index();
                    for session_id in &removed_ids {
                        self.unread_tracker.remove_session(session_id);
                    }
                    if titles_changed && !self.draft_mode && self.selected_session.is_some() {
                        self.refresh_markdown(cx);
                    }
                    for session_id in completions {
                        let already_unread = self.task_index.unread_at(&session_id).is_some();
                        let effects = self.unread_tracker.session_completed(
                            &session_id,
                            self.selected_session.as_deref(),
                            self.draft_mode,
                            already_unread,
                        );
                        if !effects.is_empty() {
                            self.apply_unread_effects(effects, cx);
                        }
                    }
                    cx.notify();
                }
                self.emit_terminal_notifications(cx);
            }
            _ => {}
        }
        self.settle_automation_outcomes_from_sessions();
    }

    pub(in crate::app) fn reconcile_selected_session_after_removal(
        &mut self,
        cx: &mut Context<Self>,
    ) {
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

    pub(in crate::app) fn select_session(&mut self, index: usize, cx: &mut Context<Self>) {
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

    pub(in crate::app) fn toggle_pin_session(&mut self, cx: &mut Context<Self>) {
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

    pub(in crate::app) fn toggle_archive_session(&mut self, cx: &mut Context<Self>) {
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

    pub(in crate::app) fn start_new_session(&mut self, cx: &mut Context<Self>) {
        if self.sending || self.deleting {
            return;
        }
        if let Some(previous) = self.selected_session.clone() {
            let effects = self.unread_tracker.session_left(&previous);
            if !effects.is_empty() {
                self.apply_unread_effects(effects, cx);
            }
            self.schedule_session_idle_reclaim(previous, cx);
        }
        self.resume_watermark = None;
        self.pending_session_to_open = None;
        self.pending_interaction_tracker.reset();
        self.session_lifecycle_loading = false;
        self.release_editing_queue_lock(cx);
        self.cancel_inflight_prompt_enhance(cx);
        self.unsubscribe_conversation(cx);
        self.resync_in_flight = false;
        self.session_lifecycle = None;
        self.clear_deletion_state();
        self.draft_mode = true;
        self.model_menu_open = false;
        self.draft_model = None;
        self.pending_composer_restore = None;
        self.worktree_active_creation = None;
        self.worktree_action_busy = None;
        self.worktree_creation_action_error = None;
        self.worktree_output_expanded = false;
        self.draft_worktree_enabled = false;
        self.draft_worktree_ref = None;
        self.worktree_start_refs = None;
        self.worktree_start_refs_loading = false;
        self.worktree_ref_menu_open = false;
        self.selected_worktree_root = None;
        self.selected_worktree_available = true;
        self.loading_older = false;
        self.rename_mode = false;
        self.delete_confirm = false;
        self.restart_confirm = false;
        self.restarting = false;
        self.retry_confirm = false;
        self.retrying_turn = false;
        self.selected_session = None;
        self.conversation_state = ConversationState::default();
        self.reset_conversation_render_queue(true);
        self.config_busy = false;
        self.interaction_busy = None;
        self.interaction_answers.clear();
        self.snoozed_interactions.clear();
        self.clear_attachments();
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

    /// 退出前同步清理：停掉登录子进程，清空连接状态，再关闭内核 stdin 并等待其退出。
    /// 不在此路径发新的 RPC（内核马上关闭，避免阻塞超过 GPUI 的退出预算）。
    pub(in crate::app) fn shutdown_for_quit(&mut self) {
        self.cancel_active_update_download_for_quit();
        self.shutdown_native_shell();
        self.terminal_service.dispose_all();
        self.terminal_tabs.clear();
        self.terminal_active_tab = None;
        self.terminal_side_tab = None;
        self.cancel_login_process();
        self.prompt_enhance_operation_id = None;
        self.prompt_enhancing = false;
        self.git_generate_operation_id = None;
        self.git_generating_message = false;
        self.conversation_subscription = None;
        if let Some(scheduler) = &self.automation_scheduler {
            scheduler.dispose();
            scheduler.set_kernel(None);
        }
        self.kernel = None;
        self.worktree_service.kernel_slot().set(None);
        self.kernel_status = KernelStatus::Starting;
        self.host.shutdown_kernel_gracefully(QUIT_KERNEL_GRACE);
    }
}
