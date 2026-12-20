//! 原生壳最小 i18n 基础（W1-12）：zh-CN / en-US 消息目录、占位符替换与键检查。
//!
//! 旧 Node 桌面的 8000+ 键文案表不在这里复制；本模块先覆盖原生壳已接入的壳层、
//! 设置与无障碍关键路径，其他文案随后续切片迁入目录。缺失键回退英文，再回退键名。

#[cfg(test)]
#[cfg(test)]
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Locale {
    ZhCn,
    EnUs,
}

impl Locale {
    #[cfg(test)]
    pub const ALL: [Locale; 2] = [Locale::ZhCn, Locale::EnUs];

    pub fn key(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }

    pub fn from_key(value: &str) -> Option<Self> {
        match value.trim() {
            "zh-CN" | "zh" | "zh_CN" => Some(Self::ZhCn),
            "en-US" | "en" | "en_US" => Some(Self::EnUs),
            _ => None,
        }
    }

    fn table(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::ZhCn => ZH_CN,
            Self::EnUs => EN_US,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LocalePreference {
    #[default]
    System,
    ZhCn,
    EnUs,
}

impl LocalePreference {
    pub fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }

    pub fn from_key(value: &str) -> Option<Self> {
        match value.trim() {
            "system" => Some(Self::System),
            other => Locale::from_key(other).map(|locale| match locale {
                Locale::ZhCn => Self::ZhCn,
                Locale::EnUs => Self::EnUs,
            }),
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::System => Self::ZhCn,
            Self::ZhCn => Self::EnUs,
            Self::EnUs => Self::System,
        }
    }

    pub fn resolve(self, system_locale: Locale) -> Locale {
        match self {
            Self::System => system_locale,
            Self::ZhCn => Locale::ZhCn,
            Self::EnUs => Locale::EnUs,
        }
    }

    pub fn legacy_key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }
}

/// 旧桌面与其他语言先统一回退英文；zh 前缀映射中文。
pub fn resolve_locale_from_language_tag(tag: Option<&str>) -> Locale {
    let lower = tag
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .replace('_', "-");
    if lower.split('-').next() == Some("zh") {
        Locale::ZhCn
    } else {
        Locale::EnUs
    }
}

pub fn system_locale() -> Locale {
    resolve_locale_from_language_tag(system_locale_tag().as_deref())
}

fn system_locale_tag() -> Option<String> {
    #[cfg(windows)]
    {
        let mut buffer = [0u16; 128];
        // SAFETY: buffer is a valid writable slice and its length fits in i32.
        let length = unsafe {
            windows_sys::Win32::Globalization::GetUserDefaultLocaleName(
                buffer.as_mut_ptr(),
                buffer.len() as i32,
            )
        };
        if length > 0 {
            let text = String::from_utf16_lossy(&buffer[..(length as usize).saturating_sub(1)]);
            if !text.trim().is_empty() {
                return Some(text);
            }
        }
    }
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|name| {
            std::env::var(name)
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        })
}

pub fn t(locale: Locale, key: &'static str) -> &'static str {
    lookup(locale.table(), key)
        .or_else(|| lookup(EN_US, key))
        .unwrap_or(key)
}

/// 占位符按 `{name}` 替换；未提供的占位符原样保留，便于缺参可见而不是静默吞掉。
pub fn format(locale: Locale, key: &'static str, args: &[(&str, &str)]) -> String {
    let mut text = t(locale, key).to_owned();
    for (name, value) in args {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

#[cfg(test)]
pub fn has_key(locale: Locale, key: &str) -> bool {
    lookup(locale.table(), key).is_some()
}

/// 键检查：重复键、zh/en 键集合差异与占位符集合差异都算失败。
#[cfg(test)]
pub fn validate_catalogs() -> Vec<String> {
    let mut issues = Vec::new();
    for (name, table) in [("zh-CN", ZH_CN), ("en-US", EN_US)] {
        let mut seen = BTreeSet::new();
        for (key, _) in table {
            if !seen.insert(*key) {
                issues.push(format!("{name}: duplicate key {key}"));
            }
        }
    }
    let zh: BTreeMap<&str, &str> = ZH_CN.iter().copied().collect();
    let en: BTreeMap<&str, &str> = EN_US.iter().copied().collect();
    for key in zh.keys() {
        if !en.contains_key(key) {
            issues.push(format!("en-US: missing key {key}"));
        }
    }
    for key in en.keys() {
        if !zh.contains_key(key) {
            issues.push(format!("zh-CN: missing key {key}"));
        }
    }
    for (key, zh_text) in &zh {
        if let Some(en_text) = en.get(key) {
            let zh_placeholders = placeholders(zh_text);
            let en_placeholders = placeholders(en_text);
            if zh_placeholders != en_placeholders {
                issues.push(format!(
                    "{key}: placeholder mismatch zh={zh_placeholders:?} en={en_placeholders:?}"
                ));
            }
        }
    }
    issues
}

fn lookup(table: &'static [(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    table
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, value)| *value)
}

#[cfg(test)]
fn placeholders(text: &str) -> BTreeSet<String> {
    let mut result = BTreeSet::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            break;
        };
        let name = after[..end].trim();
        if !name.is_empty() {
            result.insert(name.to_owned());
        }
        rest = &after[end + 1..];
    }
    result
}

pub const ZH_CN: &[(&str, &str)] = &[
    ("a11y.composer", "消息输入框"),
    ("a11y.conversation", "会话内容"),
    ("a11y.main", "主工作区"),
    ("a11y.settings", "设置面板"),
    ("a11y.session_search", "搜索会话"),
    ("a11y.sidebar", "侧边栏导航"),
    ("a11y.status", "状态提示"),
    ("a11y.theme_toggle", "切换主题"),
    ("a11y.topbar", "顶栏与会话操作"),
    ("common.cancel", "取消"),
    ("common.close", "收起"),
    ("common.save", "保存"),
    (
        "onboarding.description",
        "选择一个本地文件夹作为工作区，开始你的第一个任务。",
    ),
    (
        "onboarding.hint",
        "之后可从左下角工作区菜单打开其他文件夹，或从最近项目中移除条目。",
    ),
    ("onboarding.pick_folder", "选择文件夹…"),
    ("onboarding.skip", "暂不选择（本次使用默认目录）"),
    ("onboarding.skip_tooltip", "跳过引导，本次使用 {workspace}"),
    ("onboarding.title", "欢迎使用 NIBI"),
    ("settings.auto_resolution", "自动结束提问：{state}"),
    ("settings.code_font_size", "代码字号：{size} px"),
    ("settings.data_base_dir", "数据存储路径"),
    ("settings.data_base_dir.choose", "选择文件夹…"),
    ("settings.data_base_dir.confirm_action", "开始复制"),
    ("settings.data_base_dir.confirm_cancel", "取消"),
    (
        "settings.data_base_dir.confirm_description",
        "会复制 .nibi/v2、.nibi/workspace 与 .nibi/machine 到新位置；workspace 中的 node_modules、.venv、target 等依赖/构建缓存会跳过。复制期间请勿关闭应用，并确保没有任务在运行。",
    ),
    (
        "settings.data_base_dir.confirm_title",
        "切换数据根并复制数据？",
    ),
    (
        "settings.data_base_dir.copy_failed",
        "数据复制失败，路径未更改。",
    ),
    (
        "settings.data_base_dir.copying",
        "正在复制数据，请勿关闭应用…",
    ),
    (
        "settings.data_base_dir.description",
        "应用数据的根目录（默认为用户主目录），修改后会将现有数据复制到新位置。路径后缀 .nibi/v2 不可更改。",
    ),
    (
        "settings.data_base_dir.error.credential_verification_failed",
        "复制后的凭据校验失败，路径未更改。",
    ),
    (
        "settings.data_base_dir.error.forbidden_install_dir",
        "不能选择 NIBI 安装目录作为数据存储路径。请选择安装目录之外的文件夹。",
    ),
    (
        "settings.data_base_dir.error.invalid_target",
        "目标路径无效（例如位于当前数据目录内部）。请选择其他文件夹。",
    ),
    (
        "settings.data_base_dir.error.key_conflict",
        "目标文件夹已有其他 NIBI 安装的数据（密钥不一致），无法迁移。请选择空文件夹或当前安装创建过的目录。",
    ),
    (
        "settings.data_base_dir.error.target_not_empty",
        "目标文件夹已有无法安全合并的 NIBI 数据。请选择空文件夹。",
    ),
    (
        "settings.data_base_dir.restart_required",
        "数据已保存，重启应用后生效。",
    ),
    ("settings.data_base_dir.save", "保存"),
    ("settings.dynamic_workflow", "动态工作流：{value}"),
    ("settings.dynamic_workflow.alwaysOn", "始终开启"),
    ("settings.dynamic_workflow.disabled", "关闭"),
    ("settings.dynamic_workflow.onDemand", "按需"),
    ("settings.full_retention", "完整保留模型 I/O：{state}"),
    ("settings.locale.en-US", "English"),
    ("settings.locale.system", "系统默认"),
    ("settings.locale.zh-CN", "中文简体"),
    ("settings.locale_label", "界面语言：{value}"),
    ("settings.memory", "记忆开关：{state}"),
    ("settings.native_search", "增强搜索：{state}"),
    ("settings.off", "关"),
    ("settings.on", "开"),
    ("settings.reply_language", "回复语言"),
    (
        "settings.saved_hint",
        "写入 setting.json（统一数据目录）与 gpui-desktop.json（外观）；自动结束、完整保留模型 I/O 与动态工作流同时通知 Rust 内核刷新偏好。",
    ),
    ("settings.storage_cleanup", "存储清理…"),
    (
        "settings.dynamic_workflow_tooltip",
        "控制 /workflow 与动态工作流工具；对新会话生效",
    ),
    (
        "settings.task_auto_archive_tooltip",
        "由定时扫描归档超过保留时长且未置顶/未运行的旧会话",
    ),
    (
        "settings.full_retention_tooltip",
        "完整保留模型输入输出日志，便于排查问题，占用更多磁盘",
    ),
    ("settings.data_base_dir.current", "当前路径：{path}"),
    (
        "settings.data_base_dir.stop_tasks",
        "请先停止正在进行的任务，再迁移数据目录。",
    ),
    ("settings.data_base_dir.home_missing", "找不到用户目录。"),
    ("settings.save_theme_failed", "保存外观设置失败：{error}"),
    ("settings.save_locale_failed", "保存界面语言失败：{error}"),
    (
        "settings.save_terminal_font_failed",
        "保存终端字体失败：{error}",
    ),
    ("settings.task_auto_archive", "自动归档旧会话：{state}"),
    ("settings.task_auto_archive_days", "自动归档保留：{days} 天"),
    ("settings.terminal_font", "终端字体"),
    ("settings.terminal_font_save", "保存字体"),
    ("settings.theme.dark", "墨夜深"),
    ("settings.theme.label", "界面主题：{value}"),
    ("settings.theme.light", "宣纸浅"),
    ("settings.theme.mist", "雾色"),
    ("settings.theme.obsidian", "曜石"),
    ("settings.theme.system", "跟随系统"),
    ("settings.title", "设置"),
    ("settings.tool_search", "工具搜索：{value}"),
    ("settings.tool_search.auto", "自动"),
    ("settings.tool_search.local", "本地"),
    ("settings.tool_search.off", "关闭"),
    ("settings.ui_font_size", "界面字号：{size} px"),
    ("settings.zero_status", "未恢复运行实例"),
    ("sidebar.account", "NIBI 账号"),
    ("sidebar.artifacts", "本会话产物"),
    ("sidebar.attachments", "会话附件"),
    ("sidebar.native_shell", "原生桌面壳"),
    ("sidebar.new_task", "新建任务"),
    ("sidebar.subagents", "子代理"),
    ("sidebar.workflows", "工作流"),
    ("sidebar.workspace", "工作区"),
    ("sidebar.settings", "设置"),
    ("sidebar.terminal", "侧栏终端"),
    ("sidebar.workspace_switch", "切换工作区"),
    ("topbar.changes", "改动"),
    ("topbar.debug", "诊断"),
    ("topbar.files", "文件"),
    ("topbar.git", "Git"),
    ("topbar.plans", "计划"),
    ("topbar.provider", "Provider"),
    ("topbar.reconnect", "重连"),
    ("topbar.resources", "插件/MCP"),
    ("topbar.settings", "设置"),
    ("topbar.terminal", "终端"),
    ("topbar.theme_tooltip", "切换主题：{theme}"),
    ("topbar.usage", "用量"),
];

pub const EN_US: &[(&str, &str)] = &[
    ("a11y.composer", "Message composer"),
    ("a11y.conversation", "Conversation content"),
    ("a11y.main", "Main workspace"),
    ("a11y.settings", "Settings panel"),
    ("a11y.session_search", "Search sessions"),
    ("a11y.sidebar", "Sidebar navigation"),
    ("a11y.status", "Status notice"),
    ("a11y.theme_toggle", "Switch theme"),
    ("a11y.topbar", "Top bar and session actions"),
    ("common.cancel", "Cancel"),
    ("common.close", "Close"),
    ("common.save", "Save"),
    (
        "onboarding.description",
        "Choose a local folder as your workspace to start your first task.",
    ),
    (
        "onboarding.hint",
        "You can open other folders from the workspace menu at the bottom left, or remove entries from recent projects.",
    ),
    ("onboarding.pick_folder", "Choose folder…"),
    ("onboarding.skip", "Skip for now (use the default folder)"),
    (
        "onboarding.skip_tooltip",
        "Skip onboarding and use {workspace} this time",
    ),
    ("onboarding.title", "Welcome to NIBI"),
    ("settings.auto_resolution", "Auto-finish questions: {state}"),
    ("settings.code_font_size", "Code font size: {size} px"),
    ("settings.data_base_dir", "Data storage path"),
    ("settings.data_base_dir.choose", "Choose folder…"),
    ("settings.data_base_dir.confirm_action", "Start copying"),
    ("settings.data_base_dir.confirm_cancel", "Cancel"),
    (
        "settings.data_base_dir.confirm_description",
        "This copies .nibi/v2, .nibi/workspace and .nibi/machine to the new location; dependency and build caches such as node_modules, .venv and target under workspace are skipped. Do not close the app while copying, and make sure no task is running.",
    ),
    (
        "settings.data_base_dir.confirm_title",
        "Switch data root and copy data?",
    ),
    (
        "settings.data_base_dir.copy_failed",
        "Data copy failed. The path was not changed.",
    ),
    (
        "settings.data_base_dir.copying",
        "Copying data, please do not close the app…",
    ),
    (
        "settings.data_base_dir.description",
        "Root directory for app data (defaults to your home directory). Changing it copies existing data to the new location. The .nibi/v2 suffix cannot be changed.",
    ),
    (
        "settings.data_base_dir.error.credential_verification_failed",
        "The copied credentials could not be verified. The path was not changed.",
    ),
    (
        "settings.data_base_dir.error.forbidden_install_dir",
        "The data directory cannot be inside the NIBI installation folder. Choose a folder outside the app install location.",
    ),
    (
        "settings.data_base_dir.error.invalid_target",
        "The target path is invalid (for example, inside the current data directory). Choose another folder.",
    ),
    (
        "settings.data_base_dir.error.key_conflict",
        "The target folder contains data from another NIBI installation (the key does not match), so it cannot be migrated. Choose an empty folder or one created by this installation.",
    ),
    (
        "settings.data_base_dir.error.target_not_empty",
        "The target folder contains NIBI data that cannot be merged safely. Choose an empty folder.",
    ),
    (
        "settings.data_base_dir.restart_required",
        "Data saved. Restart the app to take effect.",
    ),
    ("settings.data_base_dir.save", "Save"),
    ("settings.dynamic_workflow", "Dynamic workflows: {value}"),
    ("settings.dynamic_workflow.alwaysOn", "Always on"),
    ("settings.dynamic_workflow.disabled", "Off"),
    ("settings.dynamic_workflow.onDemand", "On demand"),
    ("settings.full_retention", "Retain full model I/O: {state}"),
    ("settings.locale.en-US", "English"),
    ("settings.locale.system", "System default"),
    ("settings.locale.zh-CN", "中文简体"),
    ("settings.locale_label", "Interface language: {value}"),
    ("settings.memory", "Memory: {state}"),
    ("settings.native_search", "Enhanced search: {state}"),
    ("settings.off", "Off"),
    ("settings.on", "On"),
    ("settings.reply_language", "Reply language"),
    (
        "settings.saved_hint",
        "Saved to setting.json (unified data directory) and gpui-desktop.json (appearance); auto-finish, full model I/O and dynamic workflows also notify the Rust kernel to refresh preferences.",
    ),
    ("settings.storage_cleanup", "Storage cleanup…"),
    (
        "settings.dynamic_workflow_tooltip",
        "Controls /workflow and dynamic workflow tools; applies to new sessions",
    ),
    (
        "settings.task_auto_archive_tooltip",
        "Periodic scan archives old sessions past the retention window that are not pinned or running",
    ),
    (
        "settings.full_retention_tooltip",
        "Keep full model input/output logs for troubleshooting; uses more disk space",
    ),
    ("settings.data_base_dir.current", "Current path: {path}"),
    (
        "settings.data_base_dir.stop_tasks",
        "Stop running tasks before migrating the data directory.",
    ),
    (
        "settings.data_base_dir.home_missing",
        "Unable to locate the home directory.",
    ),
    (
        "settings.save_theme_failed",
        "Failed to save appearance settings: {error}",
    ),
    (
        "settings.save_locale_failed",
        "Failed to save interface language: {error}",
    ),
    (
        "settings.save_terminal_font_failed",
        "Failed to save terminal font: {error}",
    ),
    (
        "settings.task_auto_archive",
        "Auto-archive old sessions: {state}",
    ),
    (
        "settings.task_auto_archive_days",
        "Auto-archive retention: {days} days",
    ),
    ("settings.terminal_font", "Terminal font"),
    ("settings.terminal_font_save", "Save font"),
    ("settings.theme.dark", "Warm Ink"),
    ("settings.theme.label", "App theme: {value}"),
    ("settings.theme.light", "Paper Light"),
    ("settings.theme.mist", "Gypsum Mist"),
    ("settings.theme.obsidian", "Cool Obsidian"),
    ("settings.theme.system", "Follow system"),
    ("settings.title", "Settings"),
    ("settings.tool_search", "Tool search: {value}"),
    ("settings.tool_search.auto", "Auto"),
    ("settings.tool_search.local", "Local"),
    ("settings.tool_search.off", "Off"),
    ("settings.ui_font_size", "UI font size: {size} px"),
    ("settings.zero_status", "No lifecycle snapshot"),
    ("sidebar.account", "NIBI account"),
    ("sidebar.artifacts", "Session artifacts"),
    ("sidebar.attachments", "Conversation attachments"),
    ("sidebar.native_shell", "Native desktop shell"),
    ("sidebar.new_task", "New task"),
    ("sidebar.subagents", "Subagents"),
    ("sidebar.workflows", "Workflows"),
    ("sidebar.workspace", "Workspace"),
    ("sidebar.settings", "Settings"),
    ("sidebar.terminal", "Side terminal"),
    ("sidebar.workspace_switch", "Switch workspace"),
    ("topbar.changes", "Changes"),
    ("topbar.debug", "Debug"),
    ("topbar.files", "Files"),
    ("topbar.git", "Git"),
    ("topbar.plans", "Plans"),
    ("topbar.provider", "Provider"),
    ("topbar.reconnect", "Reconnect"),
    ("topbar.resources", "Plugins/MCP"),
    ("topbar.settings", "Settings"),
    ("topbar.terminal", "Terminal"),
    ("topbar.theme_tooltip", "Switch theme: {theme}"),
    ("topbar.usage", "Usage"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogs_are_complete_and_consistent() {
        assert_eq!(validate_catalogs(), Vec::<String>::new());
    }

    #[test]
    fn translates_with_fallback_and_placeholders() {
        assert_eq!(t(Locale::ZhCn, "settings.title"), "设置");
        assert_eq!(t(Locale::EnUs, "settings.title"), "Settings");
        assert_eq!(t(Locale::ZhCn, "missing.key"), "missing.key");
        assert_eq!(
            format(Locale::EnUs, "settings.ui_font_size", &[("size", "16")]),
            "UI font size: 16 px"
        );
        assert_eq!(
            format(Locale::ZhCn, "topbar.theme_tooltip", &[("theme", "雾色")]),
            "切换主题：雾色"
        );
        assert_eq!(
            format(Locale::EnUs, "settings.ui_font_size", &[]),
            "UI font size: {size} px"
        );
        for locale in Locale::ALL {
            assert!(has_key(locale, "settings.title"));
            assert!(!has_key(locale, "missing.key"));
        }
    }

    #[test]
    fn locale_preferences_cycle_and_resolve() {
        assert_eq!(
            LocalePreference::from_key("system"),
            Some(LocalePreference::System)
        );
        assert_eq!(
            LocalePreference::from_key("zh-CN"),
            Some(LocalePreference::ZhCn)
        );
        assert_eq!(
            LocalePreference::from_key("en-US"),
            Some(LocalePreference::EnUs)
        );
        assert_eq!(LocalePreference::from_key("ja-JP"), None);
        assert_eq!(LocalePreference::System.next(), LocalePreference::ZhCn);
        assert_eq!(LocalePreference::ZhCn.next(), LocalePreference::EnUs);
        assert_eq!(LocalePreference::EnUs.next(), LocalePreference::System);
        assert_eq!(LocalePreference::System.resolve(Locale::EnUs), Locale::EnUs);
        assert_eq!(LocalePreference::ZhCn.resolve(Locale::EnUs), Locale::ZhCn);
        assert_eq!(
            resolve_locale_from_language_tag(Some("zh_CN")),
            Locale::ZhCn
        );
        assert_eq!(
            resolve_locale_from_language_tag(Some("zh-Hant-TW")),
            Locale::ZhCn
        );
        assert_eq!(
            resolve_locale_from_language_tag(Some("en-GB")),
            Locale::EnUs
        );
        assert_eq!(resolve_locale_from_language_tag(None), Locale::EnUs);
    }
}
