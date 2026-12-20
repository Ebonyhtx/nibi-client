//! 扩展管理动作（W2-03）：设置分区中的插件/市场/MCP/Skills/Commands/Subagents/Hooks/
//! Memory/Output Styles/Personalization 读写与异步快照刷新。

use crate::app::*;
use crate::extensions::{self, ExtensionKind, ExtensionPaths, ExtensionScope, PluginMutation};
use crate::settings_nav::SettingsSection;

impl NibiDesktopApp {
    pub(in crate::app) fn extension_kind_for_section(&self) -> Option<ExtensionKind> {
        match self.settings_section {
            SettingsSection::Plugin => Some(ExtensionKind::Plugin),
            SettingsSection::Mcp => Some(ExtensionKind::Mcp),
            SettingsSection::Skill => Some(ExtensionKind::Skill),
            SettingsSection::Commands => Some(ExtensionKind::Command),
            SettingsSection::Hooks => Some(ExtensionKind::Hook),
            SettingsSection::Subagents => Some(ExtensionKind::Subagent),
            SettingsSection::Memory => Some(ExtensionKind::Memory),
            SettingsSection::Personalization => Some(ExtensionKind::OutputStyle),
            _ => None,
        }
    }

    fn extension_paths(&self) -> Result<ExtensionPaths, String> {
        ExtensionPaths::resolve(&self.workspace)
            .ok_or_else(|| "无法解析用户目录（HOME/USERPROFILE 未设置）".to_owned())
    }

    pub(in crate::app) fn refresh_extensions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.extension_loading {
            return;
        }
        let workspace = self.workspace.clone();
        let catalog = self.resources.plugins.clone();
        let kernel = self.kernel.clone();
        let generation = self.kernel_generation;
        self.extension_loading = true;
        self.extension_error = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let paths = ExtensionPaths::resolve(&workspace)
                        .ok_or_else(|| "无法解析用户目录（HOME/USERPROFILE 未设置）".to_owned())?;
                    let catalog = if catalog.is_empty() {
                        kernel
                            .and_then(|client| {
                                client.plugin_reference_catalog(&workspace, None).ok()
                            })
                            .map(|value| crate::resources::parse_plugins(&value))
                            .unwrap_or_default()
                    } else {
                        catalog
                    };
                    extensions::load_snapshot(&paths, &catalog)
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
                    app.extension_loading = false;
                    match result {
                        Ok(snapshot) => {
                            app.extension_snapshot = snapshot;
                            app.extension_error = None;
                            app.seed_extension_editor_if_needed(window, cx);
                            app.sync_plugin_runtime(cx);
                        }
                        Err(error) => {
                            app.extension_error = Some(format!("读取扩展管理数据失败：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn clear_extension_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.extension_name_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.extension_description_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.extension_content_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.extension_config_input
            .update(cx, |state, cx| state.set_value("", window, cx));
    }

    pub(in crate::app) fn reset_extension_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.extension_editing_id = None;
        self.extension_editor_key = None;
        self.extension_confirm = None;
        self.clear_extension_inputs(window, cx);
    }

    fn seed_extension_editor_if_needed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.extension_editing_id.is_some() {
            return;
        }
        match self.settings_section {
            SettingsSection::Personalization => {
                if self.extension_editor_key.as_deref() == Some("personalization") {
                    return;
                }
                let content = self.extension_snapshot.personalization.clone();
                self.extension_content_input
                    .update(cx, |state, cx| state.set_value(content, window, cx));
                self.extension_editor_key = Some("personalization".to_owned());
            }
            SettingsSection::Memory => {
                if self.extension_editor_key.as_deref() == Some("memory") {
                    return;
                }
                let content = self
                    .extension_snapshot
                    .memory
                    .iter()
                    .find(|file| file.is_user_memory)
                    .map(|file| file.content.clone())
                    .unwrap_or_default();
                self.extension_content_input
                    .update(cx, |state, cx| state.set_value(content, window, cx));
                self.extension_name_input
                    .update(cx, |state, cx| state.set_value("MEMORY.md", window, cx));
                self.extension_config_input
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.extension_editor_key = Some("memory".to_owned());
            }
            _ => {}
        }
    }

    pub(in crate::app) fn extension_toggle_scope(&mut self, cx: &mut Context<Self>) {
        self.extension_scope = self.extension_scope.toggle();
        self.extension_confirm = None;
        cx.notify();
    }

    pub(in crate::app) fn cycle_extension_event(&mut self, cx: &mut Context<Self>) {
        let current = extensions::HOOK_EVENTS
            .iter()
            .position(|event| *event == self.extension_event)
            .unwrap_or(0);
        let next = extensions::HOOK_EVENTS
            .get((current + 1) % extensions::HOOK_EVENTS.len())
            .copied()
            .unwrap_or("PreToolUse");
        self.extension_event = next.to_owned();
        cx.notify();
    }

    pub(in crate::app) fn extension_begin_new(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.extension_editing_id = None;
        self.extension_editor_key = Some("new".to_owned());
        self.extension_confirm = None;
        self.clear_extension_inputs(window, cx);
        if self.settings_section == SettingsSection::Hooks {
            self.extension_event = "PreToolUse".to_owned();
        }
        cx.notify();
    }

    pub(in crate::app) fn extension_edit_item(
        &mut self,
        kind: ExtensionKind,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let snapshot = self.extension_snapshot.clone();
        let mut apply = |name: String,
                         description: String,
                         content: String,
                         config: String,
                         editing: String| {
            self.extension_editing_id = Some(editing.clone());
            self.extension_editor_key = Some(editing);
            self.extension_confirm = None;
            self.extension_name_input
                .update(cx, |state, cx| state.set_value(name, window, cx));
            self.extension_description_input
                .update(cx, |state, cx| state.set_value(description, window, cx));
            self.extension_content_input
                .update(cx, |state, cx| state.set_value(content, window, cx));
            self.extension_config_input
                .update(cx, |state, cx| state.set_value(config, window, cx));
        };
        match kind {
            ExtensionKind::Mcp => {
                for record in &snapshot.mcp_servers {
                    let selector = mcp_selector(record.scope, &record.name);
                    if selector != id {
                        continue;
                    }
                    self.extension_scope = record.scope;
                    let config = serde_json::to_string_pretty(&record.config)
                        .unwrap_or_else(|_| "{}".to_owned());
                    apply(
                        record.name.clone(),
                        String::new(),
                        String::new(),
                        config,
                        selector,
                    );
                    break;
                }
            }
            ExtensionKind::Skill => {
                if let Some(record) = snapshot.skills.iter().find(|record| record.id == id) {
                    self.extension_scope = record.scope;
                    apply(
                        record.name.clone(),
                        record.description.clone(),
                        record.content.clone(),
                        String::new(),
                        record.id.clone(),
                    );
                }
            }
            ExtensionKind::Command => {
                if let Some(record) = snapshot.commands.iter().find(|record| record.id == id) {
                    self.extension_scope = record.scope;
                    apply(
                        record.name.clone(),
                        record.description.clone(),
                        record.content.clone(),
                        record.argument_hint.clone(),
                        record.id.clone(),
                    );
                }
            }
            ExtensionKind::Subagent => {
                if let Some(record) = snapshot.subagents.iter().find(|record| record.id == id) {
                    self.extension_scope = record.scope;
                    apply(
                        record.name.clone(),
                        record.description.clone(),
                        record.system_prompt.clone(),
                        String::new(),
                        record.id.clone(),
                    );
                }
            }
            ExtensionKind::Hook => {
                if let Some(record) = snapshot.hooks.iter().find(|record| record.id == id) {
                    self.extension_scope = record.scope;
                    self.extension_event = record.event.clone();
                    apply(
                        record.matcher.clone(),
                        record.hook_type.clone(),
                        String::new(),
                        record.command.clone(),
                        record.id.clone(),
                    );
                }
            }
            ExtensionKind::Memory => {
                if let Some(record) = snapshot.memory.iter().find(|record| record.id == id) {
                    self.extension_editing_id = Some(record.id.clone());
                    self.extension_editor_key = Some(record.id.clone());
                    self.extension_confirm = None;
                    self.extension_name_input.update(cx, |state, cx| {
                        state.set_value(record.file_name.clone(), window, cx)
                    });
                    let workspace = record.workspace_id.clone().unwrap_or_default();
                    self.extension_config_input
                        .update(cx, |state, cx| state.set_value(workspace, window, cx));
                    self.extension_content_input.update(cx, |state, cx| {
                        state.set_value(record.content.clone(), window, cx)
                    });
                }
            }
            ExtensionKind::OutputStyle => {
                if let Some(record) = snapshot
                    .output_styles
                    .iter()
                    .find(|record| !record.is_builtin && record.id == id)
                {
                    self.extension_editing_id = Some(format!("style:{}", record.id));
                    self.extension_editor_key = Some(format!("style:{}", record.id));
                    self.extension_confirm = None;
                    self.extension_name_input.update(cx, |state, cx| {
                        state.set_value(record.name.clone(), window, cx)
                    });
                    self.extension_description_input.update(cx, |state, cx| {
                        state.set_value(record.description.clone(), window, cx)
                    });
                    self.extension_content_input.update(cx, |state, cx| {
                        state.set_value(record.content.clone(), window, cx)
                    });
                }
            }
            ExtensionKind::Plugin => {}
        }
        cx.notify();
    }

    pub(in crate::app) fn extension_save_current(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = self.extension_kind_for_section() else {
            return;
        };
        let name = self.extension_name_input.read(cx).value().trim().to_owned();
        let description = self
            .extension_description_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let content = self.extension_content_input.read(cx).value().to_owned();
        let config = self
            .extension_config_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let scope = self.extension_scope;
        let editing = self.extension_editing_id.clone();
        let event = self.extension_event.clone();
        let snapshot = self.extension_snapshot.clone();
        let result: Result<String, String> = (|| {
            let paths = self.extension_paths()?;
            match kind {
                ExtensionKind::Mcp => {
                    let parsed: Value = serde_json::from_str(&config)
                        .map_err(|error| format!("MCP 配置不是合法 JSON：{error}"))?;
                    let original = editing.as_deref().and_then(parse_mcp_selector);
                    let target_scope = original
                        .as_ref()
                        .map(|(original_scope, _)| *original_scope)
                        .unwrap_or(scope);
                    let original_name = original.as_ref().map(|(_, name)| name.as_str());
                    extensions::upsert_mcp_server(
                        &paths,
                        target_scope,
                        original_name,
                        &name,
                        &parsed,
                    )?;
                    Ok(format!("已保存 MCP 服务器：{name}"))
                }
                ExtensionKind::Skill => {
                    let original_path = editing
                        .as_deref()
                        .and_then(|id| snapshot.skills.iter().find(|record| record.id == id))
                        .map(|record| record.path.clone());
                    extensions::upsert_skill(
                        &paths,
                        scope,
                        original_path.as_deref(),
                        &name,
                        &description,
                        &content,
                    )?;
                    Ok(format!("已保存技能：{name}"))
                }
                ExtensionKind::Command => {
                    let original_path = editing
                        .as_deref()
                        .and_then(|id| snapshot.commands.iter().find(|record| record.id == id))
                        .map(|record| record.path.clone());
                    extensions::upsert_command(
                        &paths,
                        scope,
                        original_path.as_deref(),
                        &name,
                        &description,
                        &config,
                        &content,
                    )?;
                    Ok(format!("已保存命令：{name}"))
                }
                ExtensionKind::Subagent => {
                    let original_path = editing
                        .as_deref()
                        .and_then(|id| snapshot.subagents.iter().find(|record| record.id == id))
                        .map(|record| record.path.clone());
                    extensions::upsert_subagent(
                        &paths,
                        scope,
                        original_path.as_deref(),
                        &name,
                        &description,
                        &content,
                    )?;
                    Ok(format!("已保存子代理：{name}"))
                }
                ExtensionKind::Hook => {
                    let hook_type = if description.is_empty() {
                        "process"
                    } else {
                        description.as_str()
                    };
                    let original_id = editing
                        .as_deref()
                        .filter(|id| snapshot.hooks.iter().any(|record| record.id == *id));
                    extensions::upsert_hook(
                        &paths,
                        scope,
                        original_id,
                        &event,
                        &name,
                        hook_type,
                        &config,
                        true,
                    )?;
                    Ok(format!("已保存 Hook：{event}"))
                }
                ExtensionKind::Memory => {
                    if editing.as_deref() == Some("user:memory")
                        || name == "MEMORY.md"
                            && editing.is_none()
                            && self
                                .extension_config_input
                                .read(cx)
                                .value()
                                .trim()
                                .is_empty()
                    {
                        extensions::save_user_memory(&paths, &content)?;
                        Ok("已保存用户记忆 MEMORY.md".to_owned())
                    } else {
                        let workspace_id = self
                            .extension_config_input
                            .read(cx)
                            .value()
                            .trim()
                            .to_owned();
                        let (original_ws, original_file) = editing
                            .as_deref()
                            .and_then(|id| id.strip_prefix("project:"))
                            .and_then(|rest| rest.split_once('/'))
                            .map(|(ws, file)| (ws.to_owned(), file.to_owned()))
                            .unwrap_or_default();
                        let original_name =
                            (original_ws == workspace_id).then_some(original_file.as_str());
                        extensions::upsert_project_memory(
                            &paths,
                            &workspace_id,
                            original_name,
                            &name,
                            &content,
                        )?;
                        Ok(format!("已保存项目记忆：{workspace_id}/{name}"))
                    }
                }
                ExtensionKind::OutputStyle => {
                    let original_id = editing.as_deref().and_then(|id| id.strip_prefix("style:"));
                    extensions::upsert_output_style(
                        &paths,
                        original_id,
                        &name,
                        &description,
                        &content,
                    )?;
                    Ok(format!("已保存输出样式：{name}"))
                }
                ExtensionKind::Plugin => Err("插件请在列表中启停或通过市场安装".to_owned()),
            }
        })();
        match result {
            Ok(message) => {
                self.extension_notice = Some(message);
                self.extension_error = None;
                self.extension_editing_id = None;
                self.extension_confirm = None;
                if kind == ExtensionKind::Memory {
                    self.extension_editor_key = Some("memory".to_owned());
                }
                self.refresh_extensions(window, cx);
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn extension_toggle_enabled(
        &mut self,
        kind: ExtensionKind,
        id: &str,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let snapshot = self.extension_snapshot.clone();
        let result: Result<String, String> = (|| {
            let paths = self.extension_paths()?;
            match kind {
                ExtensionKind::Mcp => {
                    let (scope, name) =
                        parse_mcp_selector(id).ok_or_else(|| "MCP 标识不合法".to_owned())?;
                    extensions::set_mcp_enabled(&paths, scope, &name, enabled)?;
                    Ok(format!(
                        "{} MCP 服务器：{name}",
                        if enabled { "已启用" } else { "已停用" }
                    ))
                }
                ExtensionKind::Skill => {
                    let record = snapshot
                        .skills
                        .iter()
                        .find(|record| record.id == id)
                        .ok_or_else(|| "技能不存在".to_owned())?;
                    extensions::set_skill_enabled(&paths, &record.path, enabled)?;
                    Ok(format!(
                        "{} 技能：{}",
                        if enabled { "已启用" } else { "已停用" },
                        record.name
                    ))
                }
                ExtensionKind::Command => {
                    let record = snapshot
                        .commands
                        .iter()
                        .find(|record| record.id == id)
                        .ok_or_else(|| "命令不存在".to_owned())?;
                    extensions::set_command_enabled(&paths, &record.path, enabled)?;
                    Ok(format!(
                        "{} 命令：{}",
                        if enabled { "已启用" } else { "已停用" },
                        record.name
                    ))
                }
                ExtensionKind::Subagent => {
                    let record = snapshot
                        .subagents
                        .iter()
                        .find(|record| record.id == id)
                        .ok_or_else(|| "子代理不存在".to_owned())?;
                    extensions::set_subagent_enabled(&paths, record.scope, &record.name, enabled)?;
                    Ok(format!(
                        "{} 子代理：{}",
                        if enabled { "已启用" } else { "已停用" },
                        record.name
                    ))
                }
                ExtensionKind::Hook => {
                    let record = snapshot
                        .hooks
                        .iter()
                        .find(|record| record.id == id)
                        .ok_or_else(|| "Hook 不存在".to_owned())?;
                    extensions::set_hook_enabled(&paths, record.scope, &record.id, enabled)?;
                    Ok(format!(
                        "{} Hook：{} / {}",
                        if enabled { "已启用" } else { "已停用" },
                        record.event,
                        record.command
                    ))
                }
                _ => Err("该资源类型不支持启停".to_owned()),
            }
        })();
        match result {
            Ok(message) => {
                self.extension_notice = Some(message);
                self.extension_error = None;
                if kind == ExtensionKind::Mcp && self.kernel.is_some() {
                    self.refresh_resources(false, cx);
                }
                self.refresh_extensions(window, cx);
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn extension_delete_item(
        &mut self,
        kind: ExtensionKind,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = crate::app::extension_delete_key(kind, id);
        if self.extension_confirm.as_deref() != Some(key.as_str()) {
            self.extension_confirm = Some(key);
            self.extension_notice = Some("再次点击确认删除".to_owned());
            self.extension_error = None;
            cx.notify();
            return;
        }
        let snapshot = self.extension_snapshot.clone();
        let result: Result<String, String> = (|| {
            let paths = self.extension_paths()?;
            match kind {
                ExtensionKind::Mcp => {
                    let (scope, name) =
                        parse_mcp_selector(id).ok_or_else(|| "MCP 标识不合法".to_owned())?;
                    extensions::delete_mcp_server(&paths, scope, &name)?;
                    Ok(format!("已删除 MCP 服务器：{name}"))
                }
                ExtensionKind::Skill => {
                    let record = snapshot
                        .skills
                        .iter()
                        .find(|record| record.id == id)
                        .ok_or_else(|| "技能不存在".to_owned())?;
                    extensions::delete_skill(&paths, &record.path)?;
                    Ok(format!("已删除技能：{}", record.name))
                }
                ExtensionKind::Command => {
                    let record = snapshot
                        .commands
                        .iter()
                        .find(|record| record.id == id)
                        .ok_or_else(|| "命令不存在".to_owned())?;
                    extensions::delete_command(&paths, &record.path)?;
                    Ok(format!("已删除命令：{}", record.name))
                }
                ExtensionKind::Subagent => {
                    let record = snapshot
                        .subagents
                        .iter()
                        .find(|record| record.id == id)
                        .ok_or_else(|| "子代理不存在".to_owned())?;
                    extensions::delete_subagent(&paths, &record.path)?;
                    Ok(format!("已删除子代理：{}", record.name))
                }
                ExtensionKind::Hook => {
                    let record = snapshot
                        .hooks
                        .iter()
                        .find(|record| record.id == id)
                        .ok_or_else(|| "Hook 不存在".to_owned())?;
                    extensions::delete_hook(&paths, record.scope, &record.id)?;
                    Ok(format!("已删除 Hook：{}", record.event))
                }
                ExtensionKind::Memory => {
                    if id == "user:memory" {
                        extensions::save_user_memory(&paths, "")?;
                        Ok("已清空用户记忆 MEMORY.md".to_owned())
                    } else {
                        let (workspace_id, file_name) = id
                            .strip_prefix("project:")
                            .and_then(|rest| rest.split_once('/'))
                            .ok_or_else(|| "项目记忆标识不合法".to_owned())?;
                        extensions::delete_project_memory(&paths, workspace_id, file_name)?;
                        Ok(format!("已删除项目记忆：{workspace_id}/{file_name}"))
                    }
                }
                ExtensionKind::OutputStyle => {
                    extensions::delete_output_style(&paths, id)?;
                    Ok(format!("已删除输出样式：{id}"))
                }
                ExtensionKind::Plugin => Err("插件请在插件列表卸载".to_owned()),
            }
        })();
        self.extension_confirm = None;
        match result {
            Ok(message) => {
                self.extension_notice = Some(message);
                self.extension_error = None;
                if kind == ExtensionKind::Memory {
                    self.extension_editing_id = None;
                    self.extension_editor_key = None;
                    self.clear_extension_inputs(window, cx);
                }
                self.refresh_extensions(window, cx);
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn save_personalization_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let content = self.extension_content_input.read(cx).value().to_owned();
        let result = self
            .extension_paths()
            .and_then(|paths| extensions::save_personalization(&paths, &content));
        match result {
            Ok(()) => {
                self.extension_notice = Some("已保存用户级 AGENTS.md".to_owned());
                self.extension_error = None;
                self.refresh_extensions(window, cx);
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn save_user_memory_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let content = self.extension_content_input.read(cx).value().to_owned();
        let result = self
            .extension_paths()
            .and_then(|paths| extensions::save_user_memory(&paths, &content));
        match result {
            Ok(()) => {
                self.extension_notice = Some("已保存用户记忆 MEMORY.md".to_owned());
                self.extension_error = None;
                self.extension_editing_id = None;
                self.extension_editor_key = Some("memory".to_owned());
                self.refresh_extensions(window, cx);
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn save_project_memory_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace_id = self
            .extension_config_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let file_name = self.extension_name_input.read(cx).value().trim().to_owned();
        let content = self.extension_content_input.read(cx).value().to_owned();
        let editing = self.extension_editing_id.clone();
        let (original_ws, original_file) = editing
            .as_deref()
            .and_then(|id| id.strip_prefix("project:"))
            .and_then(|rest| rest.split_once('/'))
            .map(|(workspace, file)| (workspace.to_owned(), file.to_owned()))
            .unwrap_or_default();
        let original_name = (original_ws == workspace_id).then_some(original_file.as_str());
        let result = self.extension_paths().and_then(|paths| {
            extensions::upsert_project_memory(
                &paths,
                &workspace_id,
                original_name,
                &file_name,
                &content,
            )
        });
        match result {
            Ok(()) => {
                self.extension_notice = Some(format!("已保存项目记忆：{workspace_id}/{file_name}"));
                self.extension_error = None;
                self.extension_editing_id = None;
                self.extension_editor_key = Some("memory".to_owned());
                self.refresh_extensions(window, cx);
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn set_active_output_style_action(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self
            .extension_paths()
            .and_then(|paths| extensions::set_active_output_style(&paths, id));
        match result {
            Ok(()) => {
                self.extension_notice = Some(format!("已激活输出样式：{id}"));
                self.extension_error = None;
                self.refresh_extensions(window, cx);
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn toggle_plugin_enabled_action(
        &mut self,
        id: &str,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(plugin) = self
            .extension_snapshot
            .plugins
            .iter()
            .find(|plugin| plugin.id == id)
            .cloned()
        else {
            self.extension_error = Some(format!("插件不存在：{id}"));
            cx.notify();
            return;
        };
        let result = self
            .extension_paths()
            .and_then(|paths| extensions::set_plugin_enabled(&paths, &plugin, enabled, false));
        match result {
            Ok(PluginMutation::Applied) => {
                self.extension_confirm = None;
                self.extension_notice = Some(format!(
                    "{}插件：{id}",
                    if enabled { "已启用" } else { "已停用" }
                ));
                self.extension_error = None;
                if self.kernel.is_some() {
                    self.refresh_resources(false, cx);
                }
                self.refresh_extensions(window, cx);
            }
            Ok(PluginMutation::ConsentRequired {
                permissions,
                capabilities,
            }) => {
                self.extension_confirm = Some(format!("plugin-consent:{id}"));
                let mut detail = permissions.join(", ");
                if !capabilities.is_empty() {
                    detail.push_str(&format!("；能力：{}", capabilities.join(", ")));
                }
                self.extension_notice = Some(format!(
                    "启用 {id} 需要确认权限：{detail}（点击「同意并启用」继续）"
                ));
                self.extension_error = None;
                cx.notify();
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn confirm_plugin_consent_action(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(plugin) = self
            .extension_snapshot
            .plugins
            .iter()
            .find(|plugin| plugin.id == id)
            .cloned()
        else {
            self.extension_error = Some(format!("插件不存在：{id}"));
            cx.notify();
            return;
        };
        let result = self
            .extension_paths()
            .and_then(|paths| extensions::set_plugin_enabled(&paths, &plugin, true, true));
        match result {
            Ok(PluginMutation::Applied) => {
                self.extension_confirm = None;
                self.extension_notice = Some(format!("已同意权限并启用插件：{id}"));
                self.extension_error = None;
                if self.kernel.is_some() {
                    self.refresh_resources(false, cx);
                }
                self.refresh_extensions(window, cx);
            }
            Ok(PluginMutation::ConsentRequired { .. }) => {
                self.extension_error = Some("权限确认未生效，请重试".to_owned());
                cx.notify();
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn uninstall_plugin_action(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = format!("uninstall:{id}");
        if self.extension_confirm.as_deref() != Some(key.as_str()) {
            self.extension_confirm = Some(key);
            self.extension_notice = Some("再次点击确认卸载（同时清理插件缓存与数据）".to_owned());
            self.extension_error = None;
            cx.notify();
            return;
        }
        let Some(plugin) = self
            .extension_snapshot
            .plugins
            .iter()
            .find(|plugin| plugin.id == id)
            .cloned()
        else {
            self.extension_error = Some(format!("插件不存在：{id}"));
            cx.notify();
            return;
        };
        let result = self
            .extension_paths()
            .and_then(|paths| extensions::uninstall_plugin(&paths, &plugin, true));
        self.extension_confirm = None;
        match result {
            Ok(()) => {
                self.extension_notice = Some(format!("已卸载插件：{id}"));
                self.extension_error = None;
                if self.kernel.is_some() {
                    self.refresh_resources(false, cx);
                }
                self.refresh_extensions(window, cx);
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn restore_builtin_plugin_action(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(plugin) = self
            .extension_snapshot
            .plugins
            .iter()
            .find(|plugin| plugin.id == id)
            .cloned()
        else {
            self.extension_error = Some(format!("插件不存在：{id}"));
            cx.notify();
            return;
        };
        let result = self
            .extension_paths()
            .and_then(|paths| extensions::restore_builtin_plugin(&paths, &plugin));
        match result {
            Ok(()) => {
                self.extension_notice = Some(format!("已恢复内置插件：{id}"));
                self.extension_error = None;
                if self.kernel.is_some() {
                    self.refresh_resources(false, cx);
                }
                self.refresh_extensions(window, cx);
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn add_marketplace_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self
            .extension_marketplace_id_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let source = self
            .extension_marketplace_source_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let result = self
            .extension_paths()
            .and_then(|paths| extensions::add_marketplace(&paths, &id, &source));
        match result {
            Ok(()) => {
                self.extension_marketplace_id_input
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.extension_marketplace_source_input
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.extension_notice = Some(format!("已添加市场：{id}"));
                self.extension_error = None;
                self.refresh_extensions(window, cx);
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn remove_marketplace_action(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = format!("marketplace-remove:{id}");
        if self.extension_confirm.as_deref() != Some(key.as_str()) {
            self.extension_confirm = Some(key);
            self.extension_notice = Some("再次点击确认删除市场源".to_owned());
            self.extension_error = None;
            cx.notify();
            return;
        }
        let result = self
            .extension_paths()
            .and_then(|paths| extensions::remove_marketplace(&paths, id));
        self.extension_confirm = None;
        match result {
            Ok(()) => {
                self.extension_notice = Some(format!("已删除市场：{id}"));
                self.extension_error = None;
                self.refresh_extensions(window, cx);
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn refresh_marketplace_action(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self
            .extension_paths()
            .and_then(|paths| extensions::refresh_marketplace(&paths, id));
        match result {
            Ok(()) => {
                self.extension_notice = Some(format!("已刷新市场：{id}"));
                self.extension_error = None;
                self.refresh_extensions(window, cx);
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    fn cancel_plugin_runtime(&mut self) {
        if let Some(host) = self.plugin_runtime.take() {
            std::thread::spawn(move || drop(host));
        }
        self.plugin_runtime_statuses.clear();
        self.plugin_runtime_signature = None;
    }

    /// 按当前扩展快照对账插件扩展宿主：启用且声明 runtime 的插件集合/版本/授权变化时重启宿主。
    pub(in crate::app) fn sync_plugin_runtime(&mut self, cx: &mut Context<Self>) {
        if self.plugin_runtime_syncing {
            return;
        }
        let fingerprint =
            plugin_runtime_fingerprint(&self.workspace, &self.extension_snapshot.plugins);
        if self.plugin_runtime_signature.as_deref() == Some(fingerprint.as_str()) {
            return;
        }
        let runtime_plugins = self
            .extension_snapshot
            .plugins
            .iter()
            .filter(|plugin| plugin.enabled && plugin.runtime_entry.is_some())
            .cloned()
            .collect::<Vec<_>>();
        if runtime_plugins.is_empty() {
            if self.plugin_runtime.is_some() {
                self.cancel_plugin_runtime();
            }
            self.plugin_runtime_statuses.clear();
            self.plugin_runtime_signature = Some(fingerprint);
            return;
        }
        let Ok(paths) = self.extension_paths() else {
            self.extension_error = Some("无法解析插件目录，插件运行时未启动".to_owned());
            return;
        };
        let workspace = self.workspace.clone();
        let kernel = self.kernel.clone();
        self.plugin_runtime_syncing = true;
        cx.spawn(async move |this, cx| {
            let workspace_for_task = workspace.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let workspace_for_read = paths.workspace().to_path_buf();
                    let read_sessions =
                        kernel.map(|kernel| -> crate::plugin_runtime::ReadSessionsHandler {
                            let workspace_for_read = workspace_for_read.clone();
                            std::sync::Arc::new(move |limit| {
                                kernel.plugin_sessions_metadata(&workspace_for_read, limit)
                            })
                        });
                    let handlers = crate::plugin_runtime::RuntimeHandlers {
                        read_sessions,
                        ..Default::default()
                    };
                    let host = crate::plugin_runtime::PluginRuntimeHost::start(
                        paths.plugin_root(),
                        paths.workspace(),
                        &runtime_plugins,
                        handlers,
                        crate::plugin_runtime::RuntimeOptions::default(),
                    );
                    (host, fingerprint)
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.plugin_runtime_syncing = false;
                let (host, fingerprint) = result;
                if app.workspace != workspace_for_task {
                    std::thread::spawn(move || drop(host));
                    return;
                }
                if let Some(old) = app.plugin_runtime.take() {
                    std::thread::spawn(move || drop(old));
                }
                app.plugin_runtime_statuses = host.statuses().to_vec();
                app.plugin_runtime_signature = Some(fingerprint);
                app.plugin_runtime = Some(host);
                let latest =
                    plugin_runtime_fingerprint(&app.workspace, &app.extension_snapshot.plugins);
                let stale = app.plugin_runtime_signature.as_deref() != Some(latest.as_str());
                cx.notify();
                if stale {
                    app.sync_plugin_runtime(cx);
                }
            });
        })
        .detach();
    }

    pub(in crate::app) fn restart_plugin_runtime_action(&mut self, cx: &mut Context<Self>) {
        self.cancel_plugin_runtime();
        self.plugin_runtime_syncing = false;
        self.sync_plugin_runtime(cx);
        self.extension_notice = Some("正在重启插件运行时…".to_owned());
        self.extension_error = None;
        cx.notify();
    }

    pub(in crate::app) fn revoke_plugin_grants_action(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = format!("plugin-grants-revoke:{id}");
        if self.extension_confirm.as_deref() != Some(key.as_str()) {
            self.extension_confirm = Some(key);
            self.extension_notice =
                Some("再次点击确认撤销敏感能力授权（插件将停用，重新启用需再次同意）".to_owned());
            self.extension_error = None;
            cx.notify();
            return;
        }
        let result = self
            .extension_paths()
            .and_then(|paths| extensions::revoke_plugin_capability_grants(&paths, id));
        self.extension_confirm = None;
        match result {
            Ok(true) => {
                self.extension_notice = Some(format!("已撤销敏感能力授权：{id}"));
                self.extension_error = None;
                if self.kernel.is_some() {
                    self.refresh_resources(false, cx);
                }
                self.refresh_extensions(window, cx);
            }
            Ok(false) => {
                self.extension_error = Some(format!("插件没有可撤销的能力授权：{id}"));
                self.extension_notice = None;
                cx.notify();
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn decide_workspace_mcp_trust_action(
        &mut self,
        name: &str,
        declaration_digest: &str,
        trusted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = format!("mcp-trust-revoke:{name}");
        if !trusted && self.extension_confirm.as_deref() != Some(key.as_str()) {
            self.extension_confirm = Some(key);
            self.extension_notice = Some(format!(
                "再次点击确认撤销工作区 MCP「{name}」的信任（内核将拒绝执行该声明）"
            ));
            self.extension_error = None;
            cx.notify();
            return;
        }
        let result = self.extension_paths().and_then(|paths| {
            extensions::decide_workspace_mcp_trust(&paths, name, declaration_digest, trusted)
        });
        self.extension_confirm = None;
        match result {
            Ok(()) => {
                self.extension_notice = Some(if trusted {
                    format!("已信任工作区 MCP 声明：{name}")
                } else {
                    format!("已撤销工作区 MCP 信任：{name}")
                });
                self.extension_error = None;
                if self.kernel.is_some() {
                    self.refresh_resources(false, cx);
                }
                self.refresh_extensions(window, cx);
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn install_marketplace_plugin_action(
        &mut self,
        marketplace: &str,
        name: &str,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous_version = self
            .extension_snapshot
            .marketplace_plugins
            .iter()
            .find(|entry| entry.marketplace == marketplace && entry.name == name)
            .and_then(|entry| {
                entry
                    .installed_version
                    .clone()
                    .map(|installed| (installed, entry.version.clone()))
            });
        let result = self.extension_paths().and_then(|paths| {
            extensions::install_marketplace_plugin(&paths, marketplace, name, confirmed)
        });
        match result {
            Ok(PluginMutation::Applied) => {
                self.extension_confirm = None;
                let updated = previous_version
                    .as_ref()
                    .filter(|(installed, latest)| installed != latest);
                self.extension_notice = Some(match updated {
                    Some((installed, latest)) => {
                        format!("已更新插件：{name}@{marketplace}（{installed} → {latest}）")
                    }
                    None => format!("已安装插件：{name}@{marketplace}"),
                });
                self.extension_error = None;
                if self.kernel.is_some() {
                    self.refresh_resources(false, cx);
                }
                self.refresh_extensions(window, cx);
            }
            Ok(PluginMutation::ConsentRequired {
                permissions,
                capabilities,
            }) => {
                self.extension_confirm = Some(format!("marketplace-install:{marketplace}:{name}"));
                let mut detail = permissions.join(", ");
                if !capabilities.is_empty() {
                    detail.push_str(&format!("；能力：{}", capabilities.join(", ")));
                }
                self.extension_notice = Some(format!(
                    "安装 {name}@{marketplace} 需要确认权限：{detail}（点击「同意并安装」继续）"
                ));
                self.extension_error = None;
                cx.notify();
            }
            Err(error) => {
                self.extension_error = Some(error);
                self.extension_notice = None;
                cx.notify();
            }
        }
    }
}

fn plugin_runtime_fingerprint(
    workspace: &std::path::Path,
    plugins: &[crate::extensions::PluginRecord],
) -> String {
    let mut parts = vec![format!("workspace:{}", workspace.to_string_lossy())];
    let mut runtime_parts = plugins
        .iter()
        .filter(|plugin| plugin.enabled && plugin.runtime_entry.is_some())
        .map(|plugin| {
            format!(
                "{}|{}|{}|{}|{}|{}",
                plugin.id,
                plugin.version,
                plugin.trust,
                plugin.package_hash.as_deref().unwrap_or_default(),
                plugin.capabilities.join(","),
                plugin.runtime_entry.as_deref().unwrap_or_default(),
            )
        })
        .collect::<Vec<_>>();
    runtime_parts.sort();
    parts.extend(runtime_parts);
    parts.join("\n")
}

pub(in crate::app) fn mcp_selector(scope: ExtensionScope, name: &str) -> String {
    let prefix = match scope {
        ExtensionScope::User => "user",
        ExtensionScope::Workspace => "workspace",
    };
    format!("{prefix}:{name}")
}

pub(in crate::app) fn parse_mcp_selector(selector: &str) -> Option<(ExtensionScope, String)> {
    if let Some(name) = selector.strip_prefix("user:") {
        return (!name.is_empty()).then(|| (ExtensionScope::User, name.to_owned()));
    }
    if let Some(name) = selector.strip_prefix("workspace:") {
        return (!name.is_empty()).then(|| (ExtensionScope::Workspace, name.to_owned()));
    }
    None
}
