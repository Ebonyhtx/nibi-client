//! 外部 Agent 导入、插件创建器与 Onboarding Record 动作（W2-07 / H19 / H02）。
//!
//! - 外部导入：扫描 16 家 Agent 的 Skills/Commands/Plugins 与 MCP 来源，逐项勾选后按
//!   全局/项目目标作用域与软链/复制模式导入；导入完成后刷新扩展管理快照。
//! - 插件创建器：只信任官方 `plugin-creator@nibi-official` 且启用且无冲突的插件技能，
//!   新建任务草稿并预填 `[$plugin-creator](path) `，不自动发送。
//! - Onboarding Record：完成引导时写 settings 与记录；关闭时写 dismissed 决策；设置改动
//!   反向回写记录偏好（换号恢复依据）。

use std::collections::{BTreeMap, BTreeSet};

use crate::app::*;
use crate::extensions::ExtensionPaths;
use crate::external_import::{
    ExternalAgent, ImportCategory, ImportMode as ExternalImportMode, ImportScope, ImportSelection,
    ImportSummary, discover, import_selection,
};
use crate::onboarding_record::{ONBOARDING_OCCUPATIONS, OnboardingEntryInput};

const PLUGIN_CREATOR_PLUGIN_ID: &str = "plugin-creator@nibi-official";
const PLUGIN_CREATOR_SKILL_NAME: &str = "plugin-creator";

fn escape_markdown_label(label: &str) -> String {
    label
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

fn escape_markdown_destination(destination: &str) -> String {
    destination.replace('\\', "\\\\").replace('>', "\\>")
}

fn normalize_markdown_destination(destination: &str) -> String {
    if destination.starts_with('/')
        || destination.starts_with("./")
        || destination.starts_with("../")
        || destination.starts_with('#')
        || destination
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
            && destination.contains(':')
    {
        return destination.to_owned();
    }
    format!("./{destination}")
}

/// 与旧桌面 `buildSkillMentionMarkdown` 同口径：`[$<name>](<escaped path>)`。
pub(crate) fn build_plugin_creator_mention(path: &str) -> String {
    let label = escape_markdown_label(&format!("${PLUGIN_CREATOR_SKILL_NAME}"));
    let destination = escape_markdown_destination(&normalize_markdown_destination(path));
    format!("[{label}]({destination})")
}

/// 只认官方且启用的 `plugin-creator@nibi-official` 插件下的 `plugin-creator` 技能。
fn plugin_creator_prefill(plugin_catalog: &Value, skill_catalog: &Value) -> Option<String> {
    let official = plugin_catalog["plugins"].as_array()?.iter().any(|plugin| {
        plugin["pluginId"].as_str() == Some(PLUGIN_CREATOR_PLUGIN_ID)
            && plugin["enabled"].as_bool() == Some(true)
            && plugin["conflictingPluginIds"]
                .as_array()
                .is_none_or(|conflicts| conflicts.is_empty())
    });
    if !official {
        return None;
    }
    let path = skill_catalog["skills"]
        .as_array()?
        .iter()
        .find(|skill| {
            skill["name"].as_str() == Some(PLUGIN_CREATOR_SKILL_NAME)
                && skill["scope"].as_str() == Some("plugin")
                && skill["enabled"].as_bool() == Some(true)
                && skill["pluginName"].as_str() == Some(PLUGIN_CREATOR_SKILL_NAME)
                && skill["path"]
                    .as_str()
                    .map(str::trim)
                    .is_some_and(|path| !path.is_empty())
        })
        .and_then(|skill| skill["path"].as_str())
        .map(str::trim)?;
    Some(format!("{} ", build_plugin_creator_mention(path)))
}

impl NibiDesktopApp {
    pub(in crate::app) fn open_external_import(
        &mut self,
        category: ImportCategory,
        cx: &mut Context<Self>,
    ) {
        self.external_import_open = true;
        self.external_import_category = category;
        self.external_import_result = None;
        self.external_import_selected.clear();
        self.external_import_target_scope = None;
        self.external_import_mode = ExternalImportMode::Copy;
        self.external_import_summary = None;
        self.external_import_error = None;
        self.scan_external_import(false, cx);
        cx.notify();
    }

    pub(in crate::app) fn close_external_import(&mut self, cx: &mut Context<Self>) {
        if self.external_import_busy {
            return;
        }
        self.external_import_open = false;
        cx.notify();
    }

    fn scan_external_import(&mut self, keep_summary: bool, cx: &mut Context<Self>) {
        if self.external_import_busy {
            return;
        }
        let Some(paths) = ExtensionPaths::resolve(&self.workspace) else {
            self.external_import_error =
                Some("无法解析用户目录（HOME/USERPROFILE 未设置）。".to_owned());
            cx.notify();
            return;
        };
        let category = self.external_import_category;
        if !keep_summary {
            self.external_import_summary = None;
        }
        self.external_import_busy = true;
        self.external_import_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { discover(&paths, category) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.external_import_busy = false;
                match result {
                    Ok(discovery) => {
                        // 已选路径里不再存在或不可导入的项剔除。
                        let importable: BTreeSet<&str> = discovery
                            .agents
                            .iter()
                            .flat_map(|agent| agent.source_roots.iter())
                            .flat_map(|root| root.items.iter())
                            .filter(|item| item.importable)
                            .map(|item| item.path.as_str())
                            .collect();
                        app.external_import_selected
                            .retain(|path| importable.contains(path.as_str()));
                        app.external_import_result = Some(discovery);
                        app.external_import_error = None;
                    }
                    Err(error) => {
                        app.external_import_error =
                            Some(format!("扫描外部 Agent 配置失败：{error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn set_external_import_category(
        &mut self,
        category: ImportCategory,
        cx: &mut Context<Self>,
    ) {
        if self.external_import_busy || self.external_import_category == category {
            return;
        }
        self.external_import_category = category;
        self.external_import_result = None;
        self.external_import_selected.clear();
        self.external_import_summary = None;
        self.external_import_error = None;
        self.scan_external_import(false, cx);
        cx.notify();
    }

    pub(in crate::app) fn toggle_external_import_path(
        &mut self,
        path: String,
        cx: &mut Context<Self>,
    ) {
        if self.external_import_busy {
            return;
        }
        if !self.external_import_selected.remove(&path) {
            self.external_import_selected.insert(path);
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_external_import_select_all(&mut self, cx: &mut Context<Self>) {
        if self.external_import_busy {
            return;
        }
        let Some(result) = &self.external_import_result else {
            return;
        };
        let all: Vec<String> = result
            .agents
            .iter()
            .flat_map(|agent| agent.source_roots.iter())
            .flat_map(|root| root.items.iter())
            .filter(|item| item.importable)
            .map(|item| item.path.clone())
            .collect();
        let all_selected = !all.is_empty()
            && all
                .iter()
                .all(|path| self.external_import_selected.contains(path));
        if all_selected {
            self.external_import_selected.clear();
        } else {
            self.external_import_selected = all.into_iter().collect();
        }
        cx.notify();
    }

    pub(in crate::app) fn cycle_external_import_target_scope(&mut self, cx: &mut Context<Self>) {
        if self.external_import_busy {
            return;
        }
        self.external_import_target_scope = match self.external_import_target_scope {
            None => Some(ImportScope::Global),
            Some(ImportScope::Global) => Some(ImportScope::Project),
            Some(ImportScope::Project) => None,
        };
        cx.notify();
    }

    pub(in crate::app) fn cycle_external_import_mode(&mut self, cx: &mut Context<Self>) {
        if self.external_import_busy {
            return;
        }
        self.external_import_mode = match self.external_import_mode {
            ExternalImportMode::Copy => ExternalImportMode::Symlink,
            ExternalImportMode::Symlink => ExternalImportMode::Copy,
        };
        cx.notify();
    }

    pub(in crate::app) fn run_external_import(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.external_import_busy {
            return;
        }
        let Some(paths) = ExtensionPaths::resolve(&self.workspace) else {
            self.external_import_error =
                Some("无法解析用户目录（HOME/USERPROFILE 未设置）。".to_owned());
            cx.notify();
            return;
        };
        let Some(result) = self.external_import_result.clone() else {
            self.external_import_error = Some("请先扫描可导入项。".to_owned());
            cx.notify();
            return;
        };
        let mut groups: BTreeMap<(ExternalAgent, ImportScope), BTreeSet<String>> = BTreeMap::new();
        for agent in &result.agents {
            for root in &agent.source_roots {
                for item in &root.items {
                    if item.importable && self.external_import_selected.contains(&item.path) {
                        groups
                            .entry((agent.agent, root.scope))
                            .or_default()
                            .insert(item.path.clone());
                    }
                }
            }
        }
        if groups.is_empty() {
            self.external_import_error = Some("请至少勾选一个可导入项。".to_owned());
            cx.notify();
            return;
        }
        let selections: Vec<ImportSelection> = groups
            .into_iter()
            .map(|((agent, source_scope), paths)| ImportSelection {
                agent,
                category: self.external_import_category,
                source_scope: Some(source_scope),
                target_scope: self.external_import_target_scope,
                mode: self.external_import_mode,
                paths: Some(paths),
            })
            .collect();
        self.external_import_busy = true;
        self.external_import_error = None;
        self.external_import_summary = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { import_selection(&paths, &selections) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    app.external_import_busy = false;
                    let summary: ImportSummary = result;
                    app.external_import_error = if summary.failed_count > 0 {
                        Some(format!(
                            "{} 项导入失败，详见结果列表。",
                            summary.failed_count
                        ))
                    } else {
                        None
                    };
                    app.external_import_summary = Some(summary);
                    app.external_import_selected.clear();
                    app.refresh_extensions(window, cx);
                    app.scan_external_import(true, cx);
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn start_plugin_creator(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sending || self.deleting {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接，无法打开插件创建器。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        self.status_notice = Some("正在准备插件创建器…".to_owned());
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let plugins = client
                        .plugin_reference_catalog(&workspace, None)
                        .map_err(|error| format!("读取插件目录失败：{error}"))?;
                    let skills = client
                        .skill_reference_catalog(&workspace, None)
                        .map_err(|error| format!("读取技能目录失败：{error}"))?;
                    Ok::<Option<String>, String>(plugin_creator_prefill(&plugins, &skills))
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
                    match result {
                        Ok(Some(prompt)) => {
                            app.start_new_session(cx);
                            let end = prompt.len();
                            app.composer.update(cx, |state, cx| {
                                state.set_value(&prompt, window, cx);
                                state.set_selected_range(end..end, cx);
                            });
                            app.status_notice = None;
                        }
                        Ok(None) => {
                            app.status_notice = Some(
                                "插件创建器不可用：需要启用官方 plugin-creator 插件。".to_owned(),
                            );
                        }
                        Err(error) => {
                            app.status_notice = Some(error);
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    // ── Onboarding Record ────────────────────────────────────────────────

    pub(in crate::app) fn cycle_onboarding_occupation(&mut self, cx: &mut Context<Self>) {
        let current = self.onboarding_occupation.as_deref().unwrap_or("developer");
        let index = ONBOARDING_OCCUPATIONS
            .iter()
            .position(|value| *value == current)
            .unwrap_or(0);
        let next = ONBOARDING_OCCUPATIONS[(index + 1) % ONBOARDING_OCCUPATIONS.len()];
        self.onboarding_occupation = Some(next.to_owned());
        cx.notify();
    }

    pub(in crate::app) fn toggle_onboarding_memory(&mut self, cx: &mut Context<Self>) {
        self.onboarding_memory_enabled = !self.onboarding_memory_enabled;
        cx.notify();
    }

    pub(in crate::app) fn toggle_onboarding_proactive(&mut self, cx: &mut Context<Self>) {
        self.onboarding_proactive_suggestions_enabled =
            !self.onboarding_proactive_suggestions_enabled;
        cx.notify();
    }

    fn current_record_user_id(&self) -> Option<String> {
        account::current_user_id().or_else(|| self.onboarding_record_user_id.clone())
    }

    /// 手动修改「记忆」或「主动建议」时反向回写记录，换号恢复不会复活旧值。
    pub(in crate::app) fn write_record_preferences(
        &mut self,
        memory_enabled: Option<bool>,
        proactive_suggestions_enabled: Option<bool>,
    ) {
        let user_id = self.current_record_user_id();
        if let Err(error) = crate::onboarding_record::update_preferences_now(
            user_id.as_deref(),
            memory_enabled,
            proactive_suggestions_enabled,
        ) {
            crate::logging::warn("onboarding", &format!("回写引导记录偏好失败：{error}"));
        }
    }

    /// 引导页完成：保存 settings 三项并追加引导记录（记录写失败不打断用户）。
    pub(in crate::app) fn complete_onboarding_record(&mut self, cx: &mut Context<Self>) -> bool {
        let occupation = self
            .onboarding_occupation
            .clone()
            .unwrap_or_else(|| "other".to_owned());
        let memory = self.onboarding_memory_enabled;
        let proactive = self.onboarding_proactive_suggestions_enabled;
        match settings::update_fields(&[
            ("onboardingOccupation", Some(json!(occupation))),
            ("memoryEnabled", Some(json!(memory))),
            ("proactiveSuggestionsEnabled", Some(json!(proactive))),
        ]) {
            Ok(_) => {
                self.settings.onboarding_occupation = Some(occupation.clone());
                self.settings.memory_enabled = memory;
                self.settings.proactive_suggestions_enabled = proactive;
                self.onboarding_record_notice = None;
            }
            Err(error) => {
                self.onboarding_record_notice = Some(format!("保存引导偏好失败：{error}"));
                cx.notify();
                return false;
            }
        }
        let user_id = self.current_record_user_id();
        self.onboarding_record_user_id = user_id.clone();
        let input = OnboardingEntryInput {
            occupation: Some(occupation),
            interface_mode: None,
            memory_enabled: Some(memory),
            proactive_suggestions_enabled: Some(proactive),
        };
        if let Err(error) = crate::onboarding_record::append_record_now(user_id.as_deref(), &input)
        {
            crate::logging::warn("onboarding", &format!("写入引导记录失败：{error}"));
            self.onboarding_record_notice = Some(format!("写入引导记录失败：{error}"));
        }
        cx.notify();
        true
    }

    pub(in crate::app) fn dismiss_onboarding_record(&mut self, cx: &mut Context<Self>) {
        let user_id = self.current_record_user_id();
        if let Err(error) = crate::onboarding_record::dismiss_onboarding_now(user_id.as_deref()) {
            crate::logging::warn("onboarding", &format!("写入关闭引导决策失败：{error}"));
        }
        cx.notify();
    }

    /// 打开引导时按记录最近作答预填（跳过页的 null 字段落默认）。
    pub(in crate::app) fn prefill_onboarding_from_record(&mut self, cx: &mut Context<Self>) {
        let user_id = self.current_record_user_id();
        self.onboarding_record_user_id = user_id.clone();
        if let Some(entry) = crate::onboarding_record::get_latest_entry_now(user_id.as_deref()) {
            if let Some(occupation) = entry.occupation {
                self.onboarding_occupation = Some(occupation);
            }
            self.onboarding_memory_enabled = entry.memory_enabled.unwrap_or(false);
            self.onboarding_proactive_suggestions_enabled =
                entry.proactive_suggestions_enabled.unwrap_or(false);
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_proactive_suggestions(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.proactive_suggestions_enabled;
        match settings::update_field("proactiveSuggestionsEnabled", Some(json!(next))) {
            Ok(()) => {
                self.settings.proactive_suggestions_enabled = next;
                self.onboarding_proactive_suggestions_enabled = next;
                self.write_record_preferences(None, Some(next));
                self.status_notice = None;
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn onboarding_occupation_label(&self) -> &str {
        self.onboarding_occupation.as_deref().unwrap_or("developer")
    }
}

#[cfg(test)]
mod tests {
    use super::{build_plugin_creator_mention, plugin_creator_prefill};
    use serde_json::json;

    #[test]
    fn plugin_creator_prefill_requires_official_enabled_plugin_and_skill() {
        let plugins = json!({"plugins": [{
            "pluginId": "plugin-creator@nibi-official",
            "enabled": true,
            "conflictingPluginIds": []
        }]});
        let skills = json!({"skills": [{
            "name": "plugin-creator",
            "scope": "plugin",
            "enabled": true,
            "pluginName": "plugin-creator",
            "path": "/remote space/plugins/creator/SKILL.md"
        }]});
        let prompt = plugin_creator_prefill(&plugins, &skills).expect("prefill");
        assert_eq!(
            prompt,
            "[$plugin-creator](/remote space/plugins/creator/SKILL.md) "
        );
        assert!(plugin_creator_prefill(&json!({"plugins": []}), &skills).is_none());
        let disabled = json!({"plugins": [{
            "pluginId": "plugin-creator@nibi-official",
            "enabled": false,
            "conflictingPluginIds": []
        }]});
        assert!(plugin_creator_prefill(&disabled, &skills).is_none());
        let conflicting = json!({"plugins": [{
            "pluginId": "plugin-creator@nibi-official",
            "enabled": true,
            "conflictingPluginIds": ["plugin-creator@personal"]
        }]});
        assert!(plugin_creator_prefill(&conflicting, &skills).is_none());
        let user_skill = json!({"skills": [{
            "name": "plugin-creator",
            "scope": "user",
            "enabled": true,
            "path": "/tmp/SKILL.md"
        }]});
        assert!(plugin_creator_prefill(&plugins, &user_skill).is_none());
    }

    #[test]
    fn plugin_creator_mention_escapes_and_normalizes_destination() {
        assert_eq!(
            build_plugin_creator_mention("relative/SKILL.md"),
            "[$plugin-creator](./relative/SKILL.md)"
        );
        assert_eq!(
            build_plugin_creator_mention("C:\\Users\\a>b\\SKILL.md"),
            "[$plugin-creator](C:\\\\Users\\\\a\\>b\\\\SKILL.md)"
        );
    }
}
