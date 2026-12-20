//! app 动作（W0-01）：从 `app/mod.rs` 拆出的 `impl NibiDesktopApp` 方法块。

use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn toggle_workflow_panel(&mut self, cx: &mut Context<Self>) {
        self.workflow_panel_open = !self.workflow_panel_open;
        if self.workflow_panel_open {
            self.refresh_workflows(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn cycle_workflow_scope(&mut self, cx: &mut Context<Self>) {
        self.workflow_scope = self.workflow_scope.next();
        self.workflow_list = WorkflowList::default();
        self.workflow_runs = WorkflowRuns::default();
        self.reset_workflow_events();
        self.reset_workflow_detail();
        self.refresh_workflows(cx);
    }

    pub(in crate::app) fn reset_workflow_detail(&mut self) {
        self.workflow_detail_name = None;
        self.workflow_detail_scope = None;
        self.workflow_detail = None;
        self.workflow_detail_loading = false;
        self.workflow_detail_error = None;
        self.workflow_detail_notice = None;
        self.workflow_detail_busy = false;
        self.workflow_delete_confirm = false;
        self.workflow_meta_editing = false;
        self.workflow_debug_run_id = None;
        self.workflow_run_busy = false;
        self.workflow_run_notice = None;
        self.reset_workflow_save();
        self.reset_workflow_amend();
        self.reset_workflow_launch();
    }

    pub(in crate::app) fn reset_workflow_amend(&mut self) {
        self.workflow_amend_run_id = None;
        self.workflow_amend_initial_model.clear();
        self.workflow_amend_initial_bound.clear();
        self.workflow_amend_busy = false;
        self.workflow_amend_error = None;
    }

    pub(in crate::app) fn open_workflow_amend(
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

    pub(in crate::app) fn submit_workflow_amend(&mut self, cx: &mut Context<Self>) {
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

    pub(in crate::app) fn reset_workflow_save(&mut self) {
        self.workflow_save_run_id = None;
        self.workflow_save_scope = "project".to_owned();
        self.workflow_save_overwrite = false;
        self.workflow_save_busy = false;
        self.workflow_save_error = None;
    }

    pub(in crate::app) fn open_workflow_save(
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

    pub(in crate::app) fn submit_workflow_save(&mut self, cx: &mut Context<Self>) {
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

    pub(in crate::app) fn reset_workflow_launch(&mut self) {
        self.workflow_launch_open = false;
        self.workflow_launch_fields.clear();
        self.workflow_launch_target = self.workspace.clone();
        self.workflow_launch_error = None;
        self.workflow_launch_field_errors.clear();
        self.workflow_launching = false;
    }

    pub(in crate::app) fn open_workflow_detail(&mut self, name: String, cx: &mut Context<Self>) {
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

    pub(in crate::app) fn begin_edit_workflow_meta(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    pub(in crate::app) fn save_workflow_meta(&mut self, cx: &mut Context<Self>) {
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

    pub(in crate::app) fn delete_saved_workflow(&mut self, cx: &mut Context<Self>) {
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

    pub(in crate::app) fn move_saved_workflow(&mut self, cx: &mut Context<Self>) {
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

    pub(in crate::app) fn open_workflow_launch(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    pub(in crate::app) fn submit_workflow_launch(&mut self, cx: &mut Context<Self>) {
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

    pub(in crate::app) fn reset_workflow_events(&mut self) {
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

    pub(in crate::app) fn reset_workflow_workspace(&mut self) {
        self.workflow_workspace_run_id = None;
        self.workflow_workspace_session_id = None;
        self.workflow_workspace = WorkflowRunWorkspace::default();
        self.workflow_workspace_loading = false;
        self.workflow_workspace_error = None;
        self.reset_workflow_node_result();
    }

    pub(in crate::app) fn reset_workflow_node_result(&mut self) {
        self.workflow_node_request_id = self.workflow_node_request_id.wrapping_add(1);
        self.workflow_node_selected = None;
        self.workflow_node_loading = false;
        self.workflow_node_error = None;
        self.workflow_node_result = None;
    }

    pub(in crate::app) fn reset_workflow_artifact_preview(&mut self) {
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

    pub(in crate::app) fn toggle_workflow_run_artifacts(
        &mut self,
        run: WorkflowRunEntry,
        cx: &mut Context<Self>,
    ) {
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

    pub(in crate::app) fn load_workflow_artifacts(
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

    pub(in crate::app) fn toggle_workflow_artifact_preview(
        &mut self,
        artifact_id: String,
        cx: &mut Context<Self>,
    ) {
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

    pub(in crate::app) fn toggle_workflow_artifact_preset(
        &mut self,
        artifact_id: String,
        cx: &mut Context<Self>,
    ) {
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

    pub(in crate::app) fn toggle_workflow_run_events(
        &mut self,
        run: WorkflowRunEntry,
        cx: &mut Context<Self>,
    ) {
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

    pub(in crate::app) fn load_workflow_events(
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

    pub(in crate::app) fn toggle_workflow_run_workspace(
        &mut self,
        run: WorkflowRunEntry,
        cx: &mut Context<Self>,
    ) {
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

    pub(in crate::app) fn load_workflow_workspace(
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

    pub(in crate::app) fn toggle_workflow_node_result(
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

    pub(in crate::app) fn toggle_workflow_debugger(
        &mut self,
        run_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.workflow_debug_run_id.as_deref() == Some(run_id.as_str()) {
            self.workflow_debug_run_id = None;
        } else {
            self.workflow_debug_run_id = Some(run_id);
        }
        cx.notify();
    }

    pub(in crate::app) fn refresh_workflows(&mut self, cx: &mut Context<Self>) {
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

    pub(in crate::app) fn resume_workflow_run(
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
}
