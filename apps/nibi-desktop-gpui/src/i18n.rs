//! 原生壳多语言目录（W1-12 / W2-12）：10 语种（`zh-CN` / `en-US` 主目录 + 8 个扩展语种懒加载）、
//! 占位符替换与目录一致性校验。
//!
//! 未翻译的长尾键回退 `en-US`，再回退键名本身。

#[cfg(test)]
use std::collections::{BTreeMap, BTreeSet};

#[path = "i18n_extra_locales.rs"]
mod extra_locales;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Locale {
    ZhCn,
    EnUs,
    JaJp,
    KoKr,
    EsEs,
    PtBr,
    RuRu,
    IdId,
    HiIn,
    TrTr,
}

impl Locale {
    pub const ALL: [Locale; 10] = [
        Locale::ZhCn,
        Locale::EnUs,
        Locale::JaJp,
        Locale::KoKr,
        Locale::EsEs,
        Locale::PtBr,
        Locale::RuRu,
        Locale::IdId,
        Locale::HiIn,
        Locale::TrTr,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
            Self::JaJp => "ja-JP",
            Self::KoKr => "ko-KR",
            Self::EsEs => "es-ES",
            Self::PtBr => "pt-BR",
            Self::RuRu => "ru-RU",
            Self::IdId => "id-ID",
            Self::HiIn => "hi-IN",
            Self::TrTr => "tr-TR",
        }
    }

    /// 各语言本名（与 `packages/shared/src/locale.ts` 的 `LOCALE_NATIVE_NAMES` 一致），
    /// 任何界面语言下均显示本名。
    pub fn native_name(self) -> &'static str {
        match self {
            Self::ZhCn => "中文简体",
            Self::EnUs => "English",
            Self::JaJp => "日本語",
            Self::KoKr => "한국어",
            Self::EsEs => "Español",
            Self::PtBr => "Português (Brasil)",
            Self::RuRu => "Русский",
            Self::IdId => "Bahasa Indonesia",
            Self::HiIn => "हिन्दी",
            Self::TrTr => "Türkçe",
        }
    }

    pub fn from_key(value: &str) -> Option<Self> {
        match value.trim() {
            "zh-CN" | "zh" | "zh_CN" => Some(Self::ZhCn),
            "en-US" | "en" | "en_US" => Some(Self::EnUs),
            "ja-JP" | "ja" | "ja_JP" => Some(Self::JaJp),
            "ko-KR" | "ko" | "ko_KR" => Some(Self::KoKr),
            "es-ES" | "es" | "es_ES" => Some(Self::EsEs),
            "pt-BR" | "pt_BR" => Some(Self::PtBr),
            "ru-RU" | "ru" | "ru_RU" => Some(Self::RuRu),
            "id-ID" | "id" | "id_ID" | "in-ID" | "in_ID" => Some(Self::IdId),
            "hi-IN" | "hi" | "hi_IN" => Some(Self::HiIn),
            "tr-TR" | "tr" | "tr_TR" => Some(Self::TrTr),
            _ => None,
        }
    }

    fn lookup_direct(self, key: &str) -> Option<&'static str> {
        match self {
            Self::ZhCn => lookup(ZH_CN, key),
            Self::EnUs => lookup(EN_US, key),
            other => extra_locales::lookup(other, key),
        }
    }
}

/// 仅支持中英两套内容的场景（下载页链接、仅接收 zh/en 的服务端契约等）：
/// 中文返回 `ZhCn`，其余语种统一回退 `EnUs`。
pub fn to_zh_or_en_locale(locale: Locale) -> Locale {
    if locale == Locale::ZhCn {
        Locale::ZhCn
    } else {
        Locale::EnUs
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LocalePreference {
    #[default]
    System,
    ZhCn,
    EnUs,
    JaJp,
    KoKr,
    EsEs,
    PtBr,
    RuRu,
    IdId,
    HiIn,
    TrTr,
}

impl LocalePreference {
    pub const ALL: [LocalePreference; 11] = [
        LocalePreference::System,
        LocalePreference::ZhCn,
        LocalePreference::EnUs,
        LocalePreference::JaJp,
        LocalePreference::KoKr,
        LocalePreference::EsEs,
        LocalePreference::PtBr,
        LocalePreference::RuRu,
        LocalePreference::IdId,
        LocalePreference::HiIn,
        LocalePreference::TrTr,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            other => other.to_locale().map(Locale::key).unwrap_or("system"),
        }
    }

    pub fn to_locale(self) -> Option<Locale> {
        match self {
            Self::System => None,
            Self::ZhCn => Some(Locale::ZhCn),
            Self::EnUs => Some(Locale::EnUs),
            Self::JaJp => Some(Locale::JaJp),
            Self::KoKr => Some(Locale::KoKr),
            Self::EsEs => Some(Locale::EsEs),
            Self::PtBr => Some(Locale::PtBr),
            Self::RuRu => Some(Locale::RuRu),
            Self::IdId => Some(Locale::IdId),
            Self::HiIn => Some(Locale::HiIn),
            Self::TrTr => Some(Locale::TrTr),
        }
    }

    pub fn from_locale(locale: Locale) -> Self {
        match locale {
            Locale::ZhCn => Self::ZhCn,
            Locale::EnUs => Self::EnUs,
            Locale::JaJp => Self::JaJp,
            Locale::KoKr => Self::KoKr,
            Locale::EsEs => Self::EsEs,
            Locale::PtBr => Self::PtBr,
            Locale::RuRu => Self::RuRu,
            Locale::IdId => Self::IdId,
            Locale::HiIn => Self::HiIn,
            Locale::TrTr => Self::TrTr,
        }
    }

    pub fn from_key(value: &str) -> Option<Self> {
        match value.trim() {
            "system" => Some(Self::System),
            other => Locale::from_key(other).map(Self::from_locale),
        }
    }

    /// 语言选择 UI 展示标签：`System` 按当前界面语言翻译，具体语种始终显示本名。
    pub fn native_label(self, ui_locale: Locale) -> &'static str {
        match self.to_locale() {
            None => t(ui_locale, "settings.locale.system"),
            Some(target) => target.native_name(),
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::System => Self::ZhCn,
            Self::ZhCn => Self::EnUs,
            Self::EnUs => Self::JaJp,
            Self::JaJp => Self::KoKr,
            Self::KoKr => Self::EsEs,
            Self::EsEs => Self::PtBr,
            Self::PtBr => Self::RuRu,
            Self::RuRu => Self::IdId,
            Self::IdId => Self::HiIn,
            Self::HiIn => Self::TrTr,
            Self::TrTr => Self::System,
        }
    }

    pub fn resolve(self, system_locale: Locale) -> Locale {
        self.to_locale().unwrap_or(system_locale)
    }

    /// 写入旧版 `setting.json.localePreference` 时的降级值（与 `locale.ts` 一致）：
    /// `system` / `zh-CN` / `en-US` 照写，其余语言降级为 `en-US`。
    pub fn legacy_key(self) -> &'static str {
        match self {
            Self::System => "system",
            other => other
                .to_locale()
                .map(|locale| to_zh_or_en_locale(locale).key())
                .unwrap_or("system"),
        }
    }
}

/// 将系统语言标签映射为受支持的 10 语种之一（与 `packages/shared/src/locale.ts` 完全对齐）。
pub fn resolve_locale_from_language_tag(tag: Option<&str>) -> Locale {
    let lower = tag
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .replace('_', "-");
    let mut subtags = lower.split('-').filter(|part| !part.is_empty());
    let primary = subtags.next().unwrap_or_default();
    match primary {
        "zh" => Locale::ZhCn,
        "ja" => Locale::JaJp,
        "ko" => Locale::KoKr,
        "es" => Locale::EsEs,
        "pt" => {
            // 地区子标签为两位字母（跳过 Latn 等四位书写系统子标签）。
            let region = subtags
                .find(|part| part.len() == 2 && part.bytes().all(|byte| byte.is_ascii_lowercase()));
            match region {
                None | Some("br") => Locale::PtBr,
                _ => Locale::EnUs,
            }
        }
        "ru" => Locale::RuRu,
        "id" | "in" => Locale::IdId,
        "hi" => Locale::HiIn,
        "tr" => Locale::TrTr,
        _ => Locale::EnUs,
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
    locale
        .lookup_direct(key)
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
    locale.lookup_direct(key).is_some()
}

/// 键检查：zh/en 无重复键、键集合一致、占位符一致；8 个扩展语种无重复键、
/// 所有已提供键存在于 `en-US` 且占位符与 `en-US` 一致。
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
    for (locale, table) in extra_locales::EXTRA_TABLES {
        let mut seen = BTreeSet::new();
        for (key, text) in table {
            if !seen.insert(*key) {
                issues.push(format!("{}: duplicate key {key}", locale.key()));
                continue;
            }
            let Some(en_text) = en.get(key) else {
                issues.push(format!(
                    "{}: unknown key {key} (not in en-US)",
                    locale.key()
                ));
                continue;
            };
            let local_placeholders = placeholders(text);
            let en_placeholders = placeholders(en_text);
            if local_placeholders != en_placeholders {
                issues.push(format!(
                    "{}: {key} placeholder mismatch local={local_placeholders:?} en={en_placeholders:?}",
                    locale.key()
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
    ("settings.theme.dark", "暖墨暗"),
    ("settings.theme.label", "界面主题：{value}"),
    ("settings.theme.light", "宣纸浅"),
    ("settings.theme.mist", "石膏灰"),
    ("settings.theme.obsidian", "冷曜石"),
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
    ("sidebar.automations", "自动化"),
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
    ("menu.file", "文件"),
    ("menu.edit", "编辑"),
    ("menu.view", "视图"),
    ("menu.window", "窗口"),
    ("menu.help", "帮助"),
    ("menu.new_task", "新建任务"),
    ("menu.open_workspace", "打开工作区"),
    ("menu.close_window", "关闭窗口"),
    ("menu.undo", "撤销"),
    ("menu.redo", "重做"),
    ("menu.cut", "剪切"),
    ("menu.copy", "复制"),
    ("menu.paste", "粘贴"),
    ("menu.select_all", "全选"),
    ("menu.toggle_full_screen", "切换全屏"),
    ("menu.zoom_in", "放大"),
    ("menu.zoom_out", "缩小"),
    ("menu.actual_size", "实际大小"),
    ("menu.minimize", "最小化"),
    ("menu.check_for_updates", "检查更新"),
    ("menu.about", "关于 NIBI"),
    ("menu.preinstalled_tools", "预装工具"),
    ("menu.model_trajectory", "模型轨迹"),
    ("menu.resource_manager", "资源管理器"),
    ("menu.feedback", "反馈"),
    ("cua.banner.text", "NIBI 正在操作电脑"),
    ("menu.export_logs", "导出日志"),
    ("menu.services", "服务"),
    ("menu.quit", "退出 NIBI"),
    ("tray.tooltip", "NIBI"),
    ("tray.open_nibi", "打开 NIBI"),
    ("tray.quit", "退出"),
    ("about.title", "关于 NIBI"),
    ("about.version", "版本 {version}"),
    ("about.ok", "确定"),
    (
        "about.optimized_for_apple_silicon",
        "已针对 Apple Silicon 优化。",
    ),
    ("about.copyright", "版权所有 © {year} NIBI。"),
    ("about.commit", "提交：{commit}"),
    ("about.build_time", "构建时间：{time}"),
    ("about.environment", "环境：{env}"),
    ("notification.taskWithTitle", "任务：{title}"),
    ("notification.completed", "任务已完成"),
    ("notification.completedBody", "任务已完成"),
    ("notification.error", "任务出错"),
    ("notification.permissionRequired", "需要你的确认"),
    ("notification.inputRequired", "需要你的回复"),
    ("notification.planApprovalRequired", "计划等待确认"),
    ("notification.planApprovalBody", "请确认计划后继续执行"),
    ("settings.shortcuts.title", "键盘快捷键"),
    ("settings.shortcuts.reset_all", "全部恢复默认"),
    ("settings.shortcuts.not_set", "未分配"),
    ("settings.shortcuts.recording", "按下新组合…"),
    (
        "settings.shortcuts.recording_hint",
        "Esc 取消 · Backspace 恢复默认 · 冲突后直接重按新组合",
    ),
    (
        "settings.shortcuts.conflict_reserved",
        "该组合为系统保留键位",
    ),
    (
        "settings.shortcuts.conflict_occupied",
        "已被「{command}」占用",
    ),
    (
        "settings.shortcuts.clear_conflict",
        "默认键已被「{command}」占用，恢复默认会造成同键冲突，请先调整该命令",
    ),
    (
        "settings.shortcuts.steal_confirm",
        "仍要绑定（原命令将失效）",
    ),
    (
        "settings.shortcuts.invalid_no_modifier",
        "至少需要一个修饰键（Ctrl / Cmd / Alt）",
    ),
    ("settings.shortcuts.invalid_key", "不支持的按键"),
    (
        "settings.shortcuts.duplicate_binding",
        "该组合已绑定到此命令",
    ),
    ("settings.shortcuts.add", "添加"),
    ("settings.shortcuts.remove", "移除"),
    ("settings.shortcuts.restore_default", "恢复默认"),
    ("settings.shortcuts.clear", "清除"),
    ("settings.shortcuts.scope_composer", "输入框"),
    ("settings.shortcuts.scope_global", "全局"),
    ("settings.shortcuts.save_failed", "快捷键保存失败，请重试。"),
    (
        "settings.shortcuts.command.openCommandCenter",
        "打开命令中心",
    ),
    ("settings.shortcuts.command.openSettings", "打开设置"),
    ("settings.shortcuts.command.findInTask", "任务内查找"),
    ("settings.shortcuts.command.toggleSidebar", "切换左侧栏"),
    (
        "settings.shortcuts.command.switchTheme",
        "切换深色/浅色主题",
    ),
    ("settings.shortcuts.command.toggleTerminal", "切换终端"),
    ("settings.shortcuts.command.toggleSidePane", "切换右侧面板"),
    (
        "settings.shortcuts.command.toggleSidePaneFullView",
        "进入或退出完整视图",
    ),
    (
        "settings.shortcuts.command.previousConversation",
        "上一个任务",
    ),
    ("settings.shortcuts.command.nextConversation", "下一个任务"),
    ("settings.shortcuts.command.navigateBack", "后退"),
    ("settings.shortcuts.command.navigateForward", "前进"),
    ("settings.shortcuts.command.openModelMenu", "打开模型菜单"),
    (
        "settings.shortcuts.command.cycleSessionMode",
        "切换会话模式",
    ),
    (
        "settings.shortcuts.command.cycleThoughtLevel",
        "切换思考深度",
    ),
    ("settings.shortcuts.command.newTask", "新建任务"),
    ("settings.shortcuts.command.openWorkspace", "打开工作区"),
    (
        "settings.shortcuts.command.closeActiveContext",
        "关闭当前上下文",
    ),
    ("settings.shortcuts.command.zoomIn", "放大"),
    ("settings.shortcuts.command.zoomOut", "缩小"),
    ("settings.shortcuts.command.resetZoom", "恢复缩放"),
    ("settings.shortcuts.command.composerSend", "发送消息"),
    (
        "settings.shortcuts.command.composerInsertNewline",
        "输入框换行",
    ),
    (
        "settings.shortcuts.command.toggleInterfaceMode",
        "切换编程/办公模式",
    ),
    (
        "settings.shortcuts.command.openOnboarding",
        "显示/隐藏新用户引导",
    ),
    ("settings.native_shell.title", "系统与通知"),
    ("settings.close_to_tray", "关闭到托盘：{state}"),
    (
        "settings.close_to_tray_tooltip",
        "关闭窗口时隐藏到系统托盘（仅 Windows）；不支持的平台会直接退出",
    ),
    ("settings.keep_awake", "运行时保持唤醒：{state}"),
    ("settings.notifications", "任务通知：{state}"),
    ("settings.notification_sound", "通知提示音：{state}"),
    ("settings.zoom", "界面缩放：{zoom}"),
    ("settings.zoom_in", "放大"),
    ("settings.zoom_out", "缩小"),
    ("settings.zoom_reset", "重置"),
    (
        "settings.shortcuts_hint",
        "快捷键立即生效并写入 setting.json.shortcutBindings；输入框内 Enter/Shift+Enter 由输入框自身处理。",
    ),
    ("shortcuts.unavailable", "当前原生壳尚未迁移此命令。"),
    ("shortcuts.no_sessions", "没有可切换的任务。"),
    (
        "shortcuts.onboarding_unavailable",
        "当前原生壳尚未迁移该引导开关。",
    ),
    ("settings.sidebar.group.basics", "常规与外观"),
    ("settings.sidebar.group.agentCapabilities", "Agent 能力"),
    ("settings.sidebar.group.extensions", "扩展"),
    ("settings.sidebar.group.environment", "环境与设备"),
    ("settings.sidebar.group.dataAndStats", "数据与统计"),
    ("settings.systemTitle", "常规"),
    ("settings.appearanceTitle", "外观"),
    ("settings.modelProviderTitle", "模型与供应商"),
    ("settings.personalization.title", "个性化"),
    ("settings.agentBehavior.title", "行为与工具"),
    ("settings.agentBehavior.group.tools", "工具与搜索"),
    (
        "settings.tool_search_hint",
        "工具搜索与增强搜索对新会话或冷恢复会话生效。",
    ),
    ("settings.memoryTitle", "记忆"),
    ("settings.subagents.title", "子代理"),
    ("settings.plugins.title", "插件"),
    ("settings.mcpTitle", "MCP 服务器"),
    ("settings.skills.title", "技能"),
    ("settings.commands.title", "命令"),
    ("settings.hooks.title", "钩子"),
    ("settings.browser.title", "浏览器"),
    ("settings.computerUse.title", "电脑操控"),
    ("settings.remoteDevicesTitle", "远程设备"),
    ("settings.usageTitle", "使用统计"),
    ("settings.projects.title", "项目管理"),
    ("archives.nav", "归档"),
    ("settings.dataSync.title", "数据同步"),
    ("settings.search.placeholder", "搜索设置项…"),
    ("settings.search.no_results", "没有匹配的设置项"),
    ("settings.search.results_title", "搜索结果（{count}）"),
    ("settings.search.section_badge", "分区"),
    ("settings.search.item_badge", "设置项"),
    ("settings.general.group.workspace", "语言与工作区"),
    (
        "settings.general.group.workspaceDesc",
        "界面语言与基础工作区选项",
    ),
    (
        "settings.general.group.notificationsAndRuntime",
        "通知与桌面运行",
    ),
    (
        "settings.general.group.notificationsAndRuntimeDesc",
        "任务通知、关闭到托盘与保持唤醒",
    ),
    ("settings.general.group.terminal", "终端环境"),
    (
        "settings.general.group.terminalDesc",
        "集成终端字体与 Windows Bash 使用的 Shell",
    ),
    ("settings.general.group.network", "网络与代理"),
    (
        "settings.general.group.networkDesc",
        "代理、No Proxy 与自定义 CA 在下次启动应用或内核重启后生效",
    ),
    (
        "settings.general.group.systemAndStorage",
        "存储、更新与引导",
    ),
    (
        "settings.general.group.systemAndStorageDesc",
        "数据目录、更新偏好与首次引导",
    ),
    ("settings.locale", "界面语言"),
    ("settings.localeDescription", "选择界面显示语言"),
    ("settings.integratedTerminalShell", "集成终端 Shell"),
    (
        "settings.integratedTerminalShellDescription",
        "Windows 上 Bash 工具使用的本机 shell",
    ),
    ("settings.integratedTerminalShell.auto", "自动选择"),
    ("settings.notification", "任务通知"),
    (
        "settings.notificationDescription",
        "任务完成、需要确认或出错时发送系统通知",
    ),
    ("settings.notificationSound", "通知声音"),
    (
        "settings.notificationSoundDescription",
        "任务通知时播放系统提示音",
    ),
    ("settings.closeToTrayOnWindows", "关闭到托盘"),
    (
        "settings.closeToTrayOnWindowsDescription",
        "关闭窗口时隐藏到托盘继续运行；托盘不可用时直接退出",
    ),
    ("settings.keepAwakeWhileRunning", "保持唤醒"),
    (
        "settings.keepAwakeWhileRunningDescription",
        "有任务运行（含闲时任务）时阻止系统闲置休眠",
    ),
    (
        "settings.terminalFontFamilyDescription",
        "显式覆盖终端字体；留空继承系统 profile",
    ),
    ("settings.httpProxyFollowSystem", "跟随系统代理"),
    (
        "settings.httpProxyFollowSystemDescription",
        "开启时使用操作系统代理；关闭后只使用下方手填地址（留空即直连）",
    ),
    ("settings.httpProxy", "HTTP 代理地址"),
    (
        "settings.httpProxyDescription",
        "例如 http://127.0.0.1:7890；可省略 http://",
    ),
    ("settings.httpProxyNoProxy", "不使用代理的地址"),
    (
        "settings.httpProxyNoProxyDescription",
        "逗号分隔；localhost、127.0.0.1、::1 始终直连",
    ),
    ("settings.httpProxyCaCertPath", "自定义根证书（PEM）"),
    (
        "settings.httpProxyCaCertPathDescription",
        "为模型、MCP 与登录出口信任此证书；留空使用系统根证书",
    ),
    ("settings.httpProxyCaCertChoose", "选择证书…"),
    ("settings.proxy_save", "保存"),
    (
        "settings.proxy_saved_hint",
        "网络设置已写入；下次启动应用或重启内核后生效。",
    ),
    ("settings.save_proxy_failed", "保存代理设置失败：{error}"),
    (
        "settings.save_proxy_mode_failed",
        "保存代理模式失败：{error}",
    ),
    (
        "settings.save_terminal_shell_failed",
        "保存集成终端 Shell 失败：{error}",
    ),
    ("settings.save_settings_failed", "保存设置失败：{error}"),
    (
        "settings.desktopChromiumHardwareAcceleration",
        "Chrome 硬件加速",
    ),
    (
        "settings.desktopChromiumHardwareAccelerationDescription",
        "仅旧 Electron 桌面使用；GPUI 原生壳不使用 Chromium，此开关只保存兼容值",
    ),
    ("settings.receivePreviewUpdates", "接收预览版更新"),
    (
        "settings.receivePreviewUpdatesDescription",
        "开启后即时切换至 preview 通道并检查抢先体验版本",
    ),
    ("settings.autoDownloadAndInstallUpdates", "自动下载更新"),
    (
        "settings.autoDownloadAndInstallUpdatesDescription",
        "发现可用更新后自动在后台下载并校验，安装前仍需确认重启",
    ),
    ("settings.dataBaseDir", "数据存储路径"),
    ("settings.onboarding", "首次引导"),
    (
        "settings.onboardingDescription",
        "重新打开工作区与初始偏好引导",
    ),
    ("settings.onboardingOpen", "打开引导"),
    ("settings.themeMode", "界面主题"),
    (
        "settings.themeModeDescription",
        "宣纸浅、石膏灰、暖墨暗、冷曜石或跟随系统",
    ),
    ("settings.uiFontSize", "界面字号"),
    ("settings.uiFontSizeDescription", "12–20 px，默认 14 px"),
    ("settings.fontSize", "代码字号"),
    (
        "settings.fontSizeDescription",
        "文件预览与差异视图的等宽字号（12–20 px）",
    ),
    ("settings.zoom_section", "界面缩放与窗口"),
    (
        "settings.zoom_section_description",
        "缩放范围 -3..=5（1.1 步进），窗口尺寸与最大化状态会持久化",
    ),
    ("settings.window_size", "窗口恢复尺寸：{size}"),
    ("settings.window_size_reset", "恢复默认大小"),
    ("settings.toolSearch", "工具搜索"),
    (
        "settings.toolSearchDescription",
        "控制工具按需搜索模式；对新会话生效",
    ),
    (
        "settings.nativeSearchEnhancements",
        "增强搜索（Find / Grep）",
    ),
    (
        "settings.nativeSearchEnhancementsDescription",
        "新建或恢复会话时为 Bash 注入 bfs/ugrep 增强",
    ),
    ("settings.replyLanguage", "回复语言"),
    (
        "settings.replyLanguageDescription",
        "告诉 Agent 用哪种语言回复；留空不指定",
    ),
    ("settings.askUserQuestionAutoResolution", "提问自动继续"),
    (
        "settings.askUserQuestionAutoResolutionDescription",
        "Agent 提问五分钟无人回答时自动继续",
    ),
    ("settings.nibiInteractionBehavior", "运行中继续输入的交互"),
    (
        "settings.nibiInteractionBehaviorDescription",
        "排队到下一轮或引导到下一次工具调用后运行",
    ),
    ("settings.nibiInteractionBehavior.option.queue", "排队"),
    ("settings.nibiInteractionBehavior.option.guide", "引导"),
    ("settings.dynamicWorkflow", "动态工作流"),
    (
        "settings.dynamicWorkflowDescription",
        "控制 /workflow 与动态工作流工具；对新会话生效",
    ),
    ("settings.modelIoFullRetention", "完整保留模型 I/O"),
    (
        "settings.modelIoFullRetentionDescription",
        "不轮转、不限额重置、不压缩裁剪模型输入输出，便于排查问题",
    ),
    ("settings.memory.workspaceMemory", "工作区记忆"),
    (
        "settings.memoryDescription",
        "新建或恢复会话是否启用记忆；会话内可单独切换",
    ),
    ("settings.taskAutoArchive", "自动归档旧会话"),
    (
        "settings.taskAutoArchiveDescription",
        "由定时扫描归档超过保留天数且未置顶/未运行的旧会话",
    ),
    ("settings.taskAutoArchiveDays", "归档保留天数"),
    (
        "settings.taskAutoArchiveDaysDescription",
        "当前保留 {days} 天；可切换 3 / 7 / 14 / 30 天",
    ),
    ("settings.archives.open_storage", "打开存储清理…"),
    ("settings.placeholder.open_provider", "打开 Provider 面板"),
    (
        "settings.placeholder.modelProvider",
        "模型与供应商的完整配置在独立 Provider 面板中维护。",
    ),
    ("settings.placeholder.open_resources", "打开资源面板"),
    (
        "settings.placeholder.extensions",
        "插件、MCP、技能、命令与钩子的完整增删改与审计在 W2-03 迁移；当前可在资源面板查看已发现条目。",
    ),
    ("settings.placeholder.open_subagents", "打开子代理面板"),
    (
        "settings.placeholder.subagents",
        "子代理的创建与编辑在 W2-03 迁移；当前可查看会话子代理目录。",
    ),
    (
        "settings.placeholder.personalization",
        "用户级 AGENTS.md 与输出风格的编辑在 W2-03 迁移。",
    ),
    (
        "settings.placeholder.browser",
        "嵌入式浏览器、证书例外与 Chrome 数据导入在 W2-08 迁移。",
    ),
    (
        "settings.placeholder.computerUse",
        "电脑操控与预装工具在 W2-09 迁移。",
    ),
    (
        "settings.placeholder.remoteDevices",
        "远程工作区与 Source Server 连接在 W3-01 迁移。",
    ),
    ("settings.placeholder.open_usage", "打开用量面板"),
    (
        "settings.placeholder.usage",
        "使用统计在独立用量面板中查看。",
    ),
    (
        "settings.placeholder.projects",
        "项目新增、编辑、移除与恢复在侧栏项目管理中维护。",
    ),
    (
        "settings.placeholder.dataSync",
        "当前原生壳与旧桌面共享同一份 setting.json（字段兼容读写）。跨设备数据同步与外部 Agent 导入向导在 W2-07 迁移。",
    ),
    ("onboarding.step_indicator", "第 {step} / {total} 步"),
    ("onboarding.preferences_title", "初始偏好"),
    (
        "onboarding.preferences_description",
        "选择工作区后，可顺手确认通知与运行行为；这些设置随时能在设置中修改。",
    ),
    ("onboarding.back", "上一步"),
    ("onboarding.finish", "开始使用"),
    ("onboarding.close", "关闭引导"),
    ("onboarding.workspace_ready", "将使用工作区：{workspace}"),
    ("onboarding.summary_notifications", "任务通知：{state}"),
    ("onboarding.summary_keep_awake", "保持唤醒：{state}"),
    ("onboarding.summary_close_to_tray", "关闭到托盘：{state}"),
    ("onboarding.occupation_label", "职业/角色：{value}"),
    ("onboarding.memory_label", "记忆：{state}"),
    ("onboarding.proactive_label", "主动建议：{state}"),
    ("settings.proactiveSuggestions", "主动任务推荐"),
    (
        "settings.proactiveSuggestionsDescription",
        "在办公界面模式下根据当前上下文主动推荐可执行的任务（手动修改会同步回写引导记录）。",
    ),
    ("settings.proactive_suggestions", "主动建议：{state}"),
    ("common.back", "返回"),
    ("sidebar.browser", "内置浏览器"),
    ("topbar.browser", "浏览器"),
    ("browser.title", "浏览器"),
    ("browser.address", "地址栏"),
    ("browser.go", "打开"),
    ("browser.reload", "重新加载"),
    ("browser.open_in_browser", "在浏览器打开"),
    ("browser.new_tab.title", "新标签页"),
    ("browser.new_tab.empty", "暂无最近访问记录"),
    (
        "browser.new_tab.hint",
        "输入网址、打开本地 HTML 或选择文件开始浏览。",
    ),
    ("browser.new_tab.open_file", "打开本地 HTML…"),
    ("browser.new_tab.new", "新标签页"),
    ("browser.new_tab.recent", "最近访问"),
    ("browser.viewport.normal", "常规"),
    ("browser.viewport.responsive", "响应式"),
    ("browser.viewport.phone", "手机"),
    ("browser.viewport.tablet", "平板"),
    ("browser.viewport.desktop", "桌面"),
    ("browser.viewport.slide", "幻灯片"),
    ("browser.viewport.custom", "自定义"),
    ("browser.error.certificate", "证书无效或不受信任"),
    ("browser.error.certificate_title", "网站证书不受信任"),
    (
        "browser.error.certificate_hint",
        "可在 设置 → 浏览器 中临时允许不安全证书（默认关闭）。",
    ),
    ("browser.error.crashed", "页面进程异常退出"),
    ("browser.error.unresponsive", "页面无响应"),
    ("browser.error.guest_failed", "页面进程失败"),
    ("browser.error.load_failed", "页面加载失败"),
    ("browser.error.local_file", "无法定位该本地文件"),
    ("browser.error.no_tab", "没有可用的浏览器标签"),
    ("browser.error.no_window", "无法获取主窗口句柄"),
    ("browser.error.not_ready", "页面尚未就绪，暂不能导出"),
    ("browser.error.tab_limit", "标签页数量已达上限（32 个）"),
    (
        "browser.error.unsupported",
        "内置浏览器 WebView 宿主当前仅在 Windows 可用",
    ),
    ("browser.export.busy", "已有导出任务正在进行"),
    ("browser.export.done", "已导出"),
    ("browser.export.exporting", "正在导出…"),
    ("browser.export.failed", "导出失败"),
    ("browser.export.timeout", "导出超时"),
    ("browser.download.started", "开始下载"),
    ("browser.download.done", "下载完成"),
    ("browser.download.failed", "下载失败"),
    (
        "browser.download.blocked",
        "已阻止可执行文件下载（下载保护）",
    ),
    ("browser.permission.prompt_title", "网站请求权限"),
    ("browser.permission.requested", "请求使用"),
    (
        "browser.permission.prompt_hint",
        "允许后页面会自动刷新以重新发起请求（仅本次允许在重启后失效）。",
    ),
    ("browser.permission.allow_session", "仅本次允许"),
    ("browser.permission.allow_always", "始终允许"),
    ("browser.permission.block_always", "始终阻止"),
    ("browser.permission.dismiss", "关闭"),
    (
        "browser.permission.granted_reloading",
        "已授予权限，正在刷新页面",
    ),
    ("browser.permission.media", "摄像头/麦克风"),
    ("browser.permission.geolocation", "位置"),
    ("browser.permission.notifications", "通知"),
    ("browser.permission.clipboard_read", "读取剪贴板"),
    ("browser.permission.midi", "MIDI 设备"),
    ("browser.permission.window_management", "管理窗口"),
    ("browser.permission.file_system", "访问文件系统"),
    ("browser.sites.title", "站点权限"),
    ("browser.sites.empty", "还没有保存的站点权限"),
    ("browser.sites.reset", "重置"),
    ("browser.sites.clear_all", "清除全部"),
    ("browser.sites.cleared", "已清除全部站点权限"),
    ("browser.settings.importing", "正在导入…"),
    ("browser.settings.import_done", "导入完成"),
    ("browser.settings.import_failed", "导入失败"),
    ("browser.settings.clearing", "正在清理…"),
    (
        "browser.settings.cleared_all",
        "已清除全部浏览数据（含站点权限）",
    ),
    ("browser.settings.cleared_cache", "已清除浏览器缓存"),
    ("browser.design.on", "设计：开"),
    ("browser.design.off", "设计：关"),
    ("browser.design.title", "设计模式"),
    ("browser.design.select", "选择元素"),
    ("browser.design.parent", "选择父级"),
    ("browser.design.undo", "撤销"),
    ("browser.design.redo", "重做"),
    ("browser.design.undone", "已撤销"),
    ("browser.design.redone", "已重做"),
    ("browser.design.selected", "已选："),
    ("browser.design.no_selection", "点击页面元素开始编辑"),
    ("browser.design.saved", "已保存"),
    (
        "browser.design.saved_reloading",
        "已写回源文件，正在刷新页面",
    ),
    (
        "browser.design.source.pageUnavailable",
        "当前页面不是可写回的本地 HTML",
    ),
    (
        "browser.design.plugin_required",
        "需要启用官方 design 插件才能使用设计模式",
    ),
    ("browser.design.runtime_unavailable", "页面设计运行时不可用"),
    ("browser.design.style_value", "样式值"),
    ("browser.design.text_value", "元素文字"),
    ("browser.design.apply", "应用"),
    ("browser.design.apply_text", "应用文字"),
    ("browser.design.text.empty", "元素文字不能为空"),
    ("browser.design.capture_element", "截图选中元素"),
    (
        "browser.design.capture_unavailable",
        "选中的元素当前不可见，无法截图",
    ),
    ("browser.design.variables", "CSS 变量"),
    ("browser.design.variable_value", "CSS 变量值"),
    ("browser.design.variants", "变体"),
    ("browser.design.variant_default", "默认"),
    ("browser.design.slides", "幻灯片"),
    ("browser.design.save.changed", "源文件已被外部修改，未覆盖"),
    ("browser.design.save.readFailed", "读取源文件失败"),
    ("browser.design.save.notFound", "找不到源文件或元素"),
    ("browser.design.save.writeFailed", "写入源文件失败"),
    ("browser.design.save.stale", "源码结构与页面不一致"),
    ("browser.design.prop.color", "颜色"),
    ("browser.design.prop.background", "背景"),
    ("browser.design.prop.font_size", "字号"),
    ("browser.design.prop.font_weight", "字重"),
    ("browser.design.prop.text_align", "对齐"),
    ("browser.design.prop.border_radius", "圆角"),
    ("browser.design.prop.padding", "内边距"),
    ("browser.design.prop.opacity", "不透明度"),
    ("settings.browser.security", "安全与打开方式"),
    ("settings.browser.allow_insecure_certs", "允许不安全证书"),
    (
        "settings.browser.allow_insecure_certs_description",
        "仅对内置浏览器会话生效，默认关闭；开启后证书错误将被忽略。",
    ),
    (
        "settings.browser.html_click_opens_browser",
        "点击 HTML 时在内置浏览器打开",
    ),
    (
        "settings.browser.html_click_opens_browser_description",
        "在文件树/预览中点击 .html/.htm 时改用内置浏览器打开，默认关闭。",
    ),
    ("settings.browser.data", "数据"),
    ("settings.browser.chrome_import", "从 Chrome 导入"),
    (
        "settings.browser.import_description",
        "仅迁移 Cookie 与 LocalStorage（不读取历史、书签与密码）；v20 应用绑定加密 Cookie 会跳过并如实报告。",
    ),
    ("settings.browser.import_button", "导入 Chrome 数据"),
    ("settings.browser.importing", "正在导入…"),
    ("settings.browser.clear_cache", "清除缓存"),
    (
        "settings.browser.clear_cache_description",
        "只清除缓存、Service Worker 与缓存存储，保留登录态、站点数据与权限。",
    ),
    ("settings.browser.clear_all", "清除全部数据"),
    (
        "settings.browser.clear_all_description",
        "清除 Cookie、站点数据、缓存与站点权限，并清空最近访问。",
    ),
    ("settings.browser.clear_all_confirm", "再次点击确认清除"),
    ("settings.browser.sites", "站点权限与视口"),
    ("settings.browser.site_permissions", "站点权限"),
    ("settings.browser.site_permissions_count", "已保存项"),
    ("settings.browser.open_sites", "管理站点权限"),
    ("settings.browser.viewport_preference", "默认视口偏好"),
    ("settings.browser.reset_viewport", "恢复默认"),
    (
        "settings.browser.insecure_certs_on",
        "已允许不安全证书（仅内置浏览器会话）",
    ),
    (
        "settings.browser.insecure_certs_off",
        "已关闭不安全证书允许",
    ),
    ("update.menu.checking", "正在检查更新…"),
    ("update.menu.available", "发现新版本 v{version}"),
    ("update.menu.downloading", "正在下载更新 ({progress}%)"),
    ("update.menu.restart", "重启以更新至 v{version}"),
    ("update.pill.available", "有更新 v{version}"),
    ("update.pill.downloading", "下载中 {progress}%"),
    ("update.pill.ready", "重启以更新"),
    (
        "update.pill.tooltip_available",
        "发现新版本 v{version}，点击查看详情",
    ),
    (
        "update.pill.tooltip_downloading",
        "正在下载 v{version}，点击查看进度",
    ),
    (
        "update.pill.tooltip_ready",
        "v{version} 已就绪，点击重启以更新",
    ),
    ("update.release_notes.title", "v{version} 更新日志"),
    ("update.release_notes.show", "查看更新内容"),
    ("update.release_notes.hide", "收起更新内容"),
    ("update.dialog.available_title", "发现新版本 v{version}"),
    ("update.dialog.downloading_title", "正在下载 v{version}"),
    ("update.dialog.ready_title", "v{version} 已准备就绪"),
    ("update.dialog.download_progress", "下载进度"),
    ("update.dialog.verifying", "正在校验 SHA-512 完整性…"),
    (
        "update.dialog.verified_ready",
        "安装包已完成完整性校验，重启后将自动完成升级。",
    ),
    (
        "update.dialog.pending_reverify",
        "已从重启前记录恢复更新信息，请重新检查更新并校验本地安装包后再重启安装。",
    ),
    ("update.dialog.auto_download", "以后自动下载更新"),
    ("update.dialog.skip_version", "跳过此版本"),
    ("update.dialog.later", "稍后"),
    ("update.dialog.download", "下载更新"),
    ("update.dialog.cancel_download", "取消下载"),
    ("update.dialog.restart", "重启以更新"),
    ("update.dialog.installing", "正在准备安装…"),
    (
        "update.dialog.running_tasks_warning",
        "当前有 {count} 个正在运行的任务，重启更新将中断这些任务。确认立即重启？",
    ),
    ("update.dialog.confirm_restart", "确认重启并更新"),
    ("update.dialog.cancel_confirm", "暂不重启"),
    ("update.settings.title", "软件更新"),
    ("update.settings.current_version", "当前版本 v{version}"),
    ("update.settings.channel_stable", "正式通道"),
    ("update.settings.channel_preview", "预览通道"),
    ("update.settings.status_idle", "已是最新"),
    ("update.settings.status_checking", "正在检查更新…"),
    ("update.settings.status_available", "发现新版本 v{version}"),
    ("update.settings.status_downloading", "正在下载 {progress}%"),
    ("update.settings.status_ready", "v{version} 已就绪，待重启"),
    (
        "update.settings.status_pending_reverify",
        "v{version} 待重新校验",
    ),
    (
        "update.settings.status_dev_disabled",
        "开发态未启用自动更新（可设 NIBI_AUTO_UPDATE_DEV=1 调试）",
    ),
    ("update.settings.check_now", "检查更新"),
    ("update.settings.view_update", "查看更新"),
    ("update.settings.details_toggle_show", "展开更新详情"),
    ("update.settings.details_toggle_hide", "收起更新详情"),
    ("update.settings.platform_label", "发布平台"),
    ("update.settings.package_kind_label", "安装形态"),
    ("update.settings.feed_label", "更新清单来源"),
    ("update.settings.skipped_label", "当前通道已跳过版本"),
    ("update.settings.skipped_none", "无"),
    ("update.settings.clear_skipped", "清除跳过"),
    ("update.notice.up_to_date", "当前 v{version} 已是最新版本"),
    (
        "update.notice.dev_skipped",
        "当前 v{version} 处于开发态或非生产渠道，已跳过在线更新检查",
    ),
    ("update.notice.already_checking", "正在检查更新，请稍候"),
    (
        "update.notice.already_downloading",
        "正在下载更新（{progress}%）",
    ),
    (
        "update.notice.revealed_manual",
        "更新包已校验并定位到目录：{path}",
    ),
    ("update.notice.check_failed", "检查更新失败：{error}"),
    ("update.notice.skipped", "已跳过版本 v{version}"),
    ("update.force.title", "需要升级 NIBI"),
    (
        "update.force.message",
        "当前版本无法继续使用，请升级到受支持版本后再继续。",
    ),
    (
        "update.force.lkg_hint",
        "离线模式下依据最近一次可信策略（LKG）触发升级要求。",
    ),
    ("update.force.current_version", "当前版本：v{version}"),
    ("update.force.minimal_version", "最低可用版本：v{version}"),
    ("update.force.checking", "正在检查可用更新包…"),
    (
        "update.force.downloading",
        "正在自动下载升级包（{progress}%）…",
    ),
    (
        "update.force.ready",
        "v{version} 已下载并校验通过，请点击重启完成升级",
    ),
    ("update.force.manual_upgrade", "手动升级"),
    ("update.force.quit", "退出"),
    ("update.post.banner", "已更新至 NIBI v{version}"),
    ("update.post.view_notes", "查看更新日志"),
    ("update.post.dismiss", "知道了"),
    // 顶栏与分组菜单
    ("topbar.session_menu", "会话操作"),
    ("topbar.workbench_menu", "工作台"),
    ("topbar.share", "分享"),
    ("topbar.inspector.files", "文件"),
    ("topbar.inspector.git", "Git"),
    ("topbar.inspector.changes", "变更"),
    ("topbar.inspector.browser", "浏览器"),
    ("topbar.inspector.terminal", "终端"),
    ("topbar.group.turn", "轮次"),
    ("topbar.group.branch_context", "分支与上下文"),
    ("topbar.group.session_manage", "会话管理"),
    // 四阶段工作指示器
    ("chat.workingPhase.starting", "灵羽起笔"),
    ("chat.workingPhase.thinking", "深度思索中"),
    ("chat.workingPhase.tooling", "正在调阅工具"),
    ("chat.workingPhase.generating", "落笔编织中"),
    // 草稿欢迎台
    ("welcome.greeting", "今天想完成什么？"),
    (
        "welcome.subtitle",
        "选择一个起步方式，或直接在下方输入框描述任务。",
    ),
    ("welcome.card.code", "编写代码"),
    ("welcome.card.worktree", "Worktree 隔离"),
    ("welcome.card.workflow", "动态工作流"),
    ("welcome.card.automation", "自动化任务"),
    ("welcome.recent_sessions", "最近会话"),
    // 外观画廊与无障碍
    (
        "settings.theme.system.desc",
        "随操作系统外观自动切换宣纸浅与暖墨暗",
    ),
    (
        "settings.theme.light.desc",
        "暖宣纸底面、海军蓝墨与陶土橙强调色",
    ),
    (
        "settings.theme.mist.desc",
        "冷雾石膏底面、墨青文字与石青强调色",
    ),
    ("settings.theme.dark.desc", "中性炭黑纸面与奶油金强调色"),
    (
        "settings.theme.obsidian.desc",
        "曜石蓝黑底面、冷白文字与海沫青强调色",
    ),
    ("settings.high_contrast", "高对比度"),
    (
        "settings.high_contrast_desc",
        "增强文字、边框与焦点环对比度（达到 WCAG AAA 档）",
    ),
    ("settings.reduced_motion", "减少动效"),
    ("settings.reduced_motion_desc", "减弱界面动画与过渡效果"),
    ("settings.font_decrease", "减小字号"),
    ("settings.font_increase", "增大字号"),
    // Composer
    ("composer.plus_menu", "更多操作"),
    ("composer.attach", "添加附件"),
    ("composer.paste", "粘贴"),
    ("composer.extra_dir", "附加目录"),
    ("composer.enhance", "提示词优化"),
    ("composer.enhance_stop", "停止优化"),
    ("composer.model", "模型"),
    ("composer.thinking", "思考深度"),
    ("composer.followup", "继续追问"),
    ("composer.send", "发送"),
    ("composer.sending", "发送中…"),
    ("composer.stop", "停止"),
    ("composer.stopping", "停止中…"),
    ("composer.save_edit", "保存编辑"),
    ("composer.save_queue", "更新队列"),
    ("composer.cancel_edit", "取消编辑"),
    ("composer.hint_default", "Enter 发送 · Shift+Enter 换行"),
    ("composer.hint_edit", "正在编辑消息，保存后重新发送"),
    ("composer.hint_queue", "正在编辑排队中的消息"),
    ("composer.hint_attachments_pending", "正在处理附件…"),
    // 扩展 / 远程 / Relay / Bot
    ("settings.remote.title", "远程工作区"),
    ("settings.relay.title", "手机远控 Relay"),
    ("settings.bots.title", "Bot 与群协作"),
    // Wave 5C: tabs, topbar menu & modals
    ("tabs.strip_label", "工作区标签"),
    ("tabs.remote_badge", "远程"),
    ("tabs.worktree_creating", "创建 Worktree…"),
    ("tabs.close", "关闭工作区标签"),
    ("tabs.new_workspace", "打开新工作区"),
    ("tabs.cannot_close_last", "至少需要保留一个工作区标签。"),
    (
        "tabs.close_blocked",
        "该工作区有进行中的 worktree 创建或远端清理，暂时无法关闭。",
    ),
    (
        "tabs.remote_profile_missing",
        "对应的远程设备档案已不存在。",
    ),
    (
        "tabs.quit_blocked",
        "暂时无法退出：有 {worktrees} 个 worktree 正在创建、{remote} 项远端清理待完成（{workspaces}）。",
    ),
    ("topbar.menu.compact", "压缩上下文"),
    ("topbar.menu.retry", "重试"),
    ("topbar.menu.confirm_retry", "确认重试"),
    ("topbar.menu.retrying", "重试中…"),
    ("topbar.menu.edit_last_query", "编辑上一条"),
    ("topbar.menu.quote_selection", "引用选区"),
    ("topbar.menu.copy_reply", "复制回复"),
    ("topbar.menu.export_markdown", "导出 Markdown"),
    ("topbar.menu.like", "赞"),
    ("topbar.menu.liked", "已赞"),
    ("topbar.menu.dislike", "踩"),
    ("topbar.menu.disliked", "已踩"),
    ("topbar.menu.restart_session", "重启会话"),
    ("topbar.menu.confirm_restart", "确认重启"),
    ("topbar.menu.restarting", "重启中…"),
    ("topbar.menu.fork", "分叉"),
    ("topbar.menu.forking", "分叉中…"),
    ("topbar.menu.fork_worktree", "分叉到 worktree"),
    ("topbar.menu.pin", "置顶"),
    ("topbar.menu.unpin", "取消置顶"),
    ("topbar.menu.mark_read", "标记已读"),
    ("topbar.menu.mark_unread", "标记未读"),
    ("topbar.menu.archive", "归档"),
    ("topbar.menu.unarchive", "取消归档"),
    ("topbar.menu.rename", "重命名"),
    ("topbar.menu.delete", "删除"),
    ("topbar.menu.deleting", "删除中…"),
    ("modal.common.refresh", "刷新"),
    ("modal.common.refreshing", "刷新中…"),
    ("modal.common.loading", "加载中…"),
    ("modal.common.reading", "正在读取…"),
    ("modal.common.reading_short", "读取中…"),
    ("modal.common.processing", "处理中…"),
    ("modal.common.saving", "保存中…"),
    ("modal.common.save_changes", "保存修改"),
    ("modal.common.enabled", "已启用"),
    ("modal.common.disabled", "已停用"),
    ("modal.common.confirm_delete", "确认删除"),
    ("modal.common.open", "打开"),
    ("modal.common.edit", "编辑"),
    ("modal.common.view", "查看"),
    ("modal.common.current", "当前"),
    ("modal.common.selected", "已选"),
    ("modal.common.select", "选择"),
    ("modal.common.clear", "清空"),
    ("modal.common.apply", "应用"),
    ("modal.common.applying", "应用中…"),
    ("modal.common.yes", "是"),
    ("modal.common.no", "否"),
    ("modal.common.none", "无"),
    ("modal.common.dismiss_close", "关闭"),
    ("modal.common.notice_prefix", "提示：{warning}"),
    ("modal.common.scope_label", "范围：{scope}"),
    ("modal.common.open_session", "打开会话"),
    ("modal.common.name", "名称"),
    ("modal.common.description", "说明"),
    ("modal.common.project", "项目"),
    ("modal.common.global", "全局"),
    ("modal.deletion.loading", "正在预检永久删除…"),
    ("modal.deletion.heading", "永久删除预检 · {title}"),
    ("modal.deletion.blocked", "无法删除：{label}"),
    (
        "modal.deletion.incomplete",
        "上次删除未完成，将继续完成删除。",
    ),
    ("modal.deletion.completed", "删除已完成。"),
    (
        "modal.deletion.summary",
        "会话 {sessions} 个（含分支 {forks} 个）· 删除文件 {files} 个 · 保留附件引用 {retained} 个",
    ),
    ("modal.deletion.fork_row", "分支 · {title} · {id}"),
    (
        "modal.deletion.retained_row",
        "保留附件 · {name}（引用方 {referrers}）",
    ),
    ("modal.deletion.recheck", "重新预检"),
    ("modal.deletion.confirm", "确认永久删除"),
    ("modal.resources.title", "插件与 MCP"),
    ("modal.resources.mcp_heading", "MCP 服务器 · {count}"),
    (
        "modal.resources.mcp_empty",
        "当前工作区尚未发现 MCP 服务器。",
    ),
    ("modal.resources.unknown_transport", "未知传输"),
    ("modal.resources.mcp_tools", "{transport} · {count} 个工具"),
    ("modal.resources.failure_kind", "失败类型：{kind}"),
    (
        "modal.resources.plugins_heading",
        "插件 · {enabled} / {total}",
    ),
    ("modal.resources.plugins_empty", "当前工作区没有发现插件。"),
    ("modal.resources.skill_count", "技能 {count}"),
    ("modal.resources.subagent_count", "子代理 {count}"),
    ("modal.resources.plugin_conflict", "存在同名插件冲突"),
    (
        "modal.resources.skills_heading",
        "技能 · {enabled} / {total}",
    ),
    ("modal.resources.skills_empty", "当前工作区没有发现技能。"),
    ("modal.resources.from_plugin", "来自插件 {plugin}"),
    ("modal.resources.refresh_status", "刷新状态"),
    ("modal.resources.connect_mcp", "连接 MCP"),
    ("modal.usage.loading", "正在读取用量…"),
    ("modal.usage.models", "模型"),
    ("modal.usage.tools", "工具"),
    (
        "modal.provider.configured_heading",
        "已配置 Provider · {count}",
    ),
    ("modal.provider.loading", "正在读取 Provider 列表…"),
    (
        "modal.provider.empty",
        "尚未配置 Provider，可从下方内置模板添加。",
    ),
    ("modal.provider.no_models", "未配置模型"),
    ("modal.provider.more_models", "{joined} 等 {count} 个模型"),
    ("modal.provider.set_default", "设为默认"),
    ("modal.provider.testing", "测试中…"),
    ("modal.provider.test", "测试"),
    (
        "modal.provider.test_tooltip",
        "向该 Provider 的首个模型发送一次 1 token 探测请求",
    ),
    ("modal.provider.update_key", "更新密钥"),
    ("modal.provider.template_label", "模板：{template}"),
    (
        "modal.provider.api_key_note",
        "API Key（仅经 stdin 传给 provider CLI，不进入命令行参数）",
    ),
    (
        "modal.provider.template_meta",
        "{id} · {protocol} · {count} 个模型",
    ),
    ("modal.provider.key_page", " · 密钥页：{url}"),
    ("modal.provider.selected_template", "已选模板：{name}"),
    ("modal.provider.add_template", "添加所选模板"),
    ("modal.provider.default_url", "默认地址：{url}"),
    ("modal.provider.templates_heading", "内置模板 · {count}"),
    ("modal.provider.template_models", "{id} · {count} 个模型"),
    ("modal.context.title", "上下文"),
    ("modal.context.empty", "当前会话暂无上下文占用数据。"),
    ("modal.context.cache_hit_rate", "缓存命中率"),
    ("modal.account.title", "NIBI 账号"),
    (
        "modal.account.credentials_found",
        "本机检测到已保存的 NIBI 账号凭据（加密）。点击「登录 NIBI 账号」可刷新账号资料与会员状态。",
    ),
    ("modal.account.not_signed_in", "尚未登录 NIBI 账号。"),
    ("modal.account.device_login", "设备码登录"),
    (
        "modal.account.device_instructions",
        "在浏览器中打开以下链接，并输入设备码：",
    ),
    ("modal.account.copy_code", "复制设备码"),
    ("modal.account.copied_code", "已复制设备码。"),
    ("modal.account.open_browser", "打开浏览器"),
    ("modal.account.copy_link", "复制链接"),
    ("modal.account.copied_link", "已复制登录链接。"),
    ("modal.account.cancel_login", "取消登录"),
    ("modal.account.requesting_code", "正在请求设备码…"),
    ("modal.account.relogin", "重新登录"),
    ("modal.account.sign_in", "登录 NIBI 账号"),
    ("modal.account.signing_out", "退出中…"),
    ("modal.account.sign_out", "退出登录"),
    ("modal.subagents.title", "子代理"),
    ("modal.subagents.return_prev", "返回上一个会话"),
    ("modal.subagents.viewing_subagent", "当前查看的是子代理会话"),
    (
        "modal.subagents.open_session_first",
        "请先打开一个会话查看子代理。",
    ),
    ("modal.subagents.loading", "正在读取子代理…"),
    ("modal.subagents.empty", "当前会话还没有子代理。"),
    ("modal.subagents.running_heading", "运行中 · {count}"),
    ("modal.subagents.running_empty", "没有运行中的子代理。"),
    ("modal.subagents.started_at", "开始于 {time}"),
    (
        "modal.subagents.finished_heading",
        "已结束 · {shown}/{total}",
    ),
    ("modal.subagents.finished_empty", "没有已结束的子代理。"),
    ("modal.subagents.ended_at", "结束于 {time}"),
    ("modal.subagents.load_more", "加载更多已结束"),
    ("modal.attachments.empty", "当前会话还没有用户附件。"),
    ("modal.attachments.preview", "预览"),
    ("modal.attachments.loading", "正在读取附件…"),
    ("modal.attachments.heading", "附件 · {count}"),
    ("modal.debug.title", "会话诊断"),
    ("modal.debug.loading", "正在读取会话诊断…"),
    ("modal.debug.request_rounds", "请求轮次"),
    ("modal.debug.avg_cache_hit", "平均缓存命中"),
    ("modal.debug.input_tokens", "输入 Token"),
    ("modal.debug.cache_read_tokens", "缓存读取 Token"),
    ("modal.debug.lifecycle_none", "未收到生命周期通知"),
    ("modal.debug.lifecycle_heading", "会话生命周期"),
    ("modal.debug.telemetry_heading", "遥测通知 · {count}"),
    ("modal.debug.telemetry_empty", "暂无遥测通知。"),
    ("modal.debug.rounds_heading", "轮次 · {count}"),
    ("modal.debug.rounds_empty", "暂无轮次记录。"),
    ("modal.debug.tok_in", "输入 {val}"),
    ("modal.debug.tok_out", "输出 {val}"),
    ("modal.debug.tok_total", "总 {val}"),
    ("modal.debug.tok_reasoning", "思考 {val}"),
    ("modal.debug.tok_cache_read", "缓存读 {val}"),
    ("modal.debug.tok_cache_write", "缓存写 {val}"),
    ("modal.debug.tok_hit", "命中 {val}"),
    ("modal.debug.network_heading", "网络事件 · {count}"),
    ("modal.debug.network_empty", "暂无模型请求事件。"),
    ("modal.debug.net_model", "模型 {model}"),
    ("modal.debug.net_transport", "传输 {transport}"),
    ("modal.debug.net_attempt", "尝试 {attempt}"),
    ("modal.debug.net_duration", "耗时 {val}"),
    ("modal.debug.net_retry_delay", "重试延迟 {val}"),
    ("modal.debug.net_timeout", "超时 {val}"),
    ("modal.debug.net_retryable", "可重试 {val}"),
    ("modal.debug.net_source", "来源 {source}"),
    ("modal.debug.net_reason", "原因：{reason}"),
    ("modal.debug.req_header", "请求头 {key}: {value}"),
    ("modal.debug.resp_header", "响应头 {key}: {value}"),
    ("modal.debug.header_counts", "请求头 {req} · 响应头 {res}"),
    ("modal.debug.mcp_procs_heading", "MCP 子进程 · {count}"),
    ("modal.debug.mcp_procs_empty", "暂无运行中的 MCP 子进程。"),
    ("modal.debug.crash_dumps_heading", "崩溃留档 · {count}"),
    ("modal.debug.crash_dumps_empty", "暂无本地崩溃留档。"),
    ("modal.debug.trajectory", "模型轨迹"),
    ("modal.debug.resource_manager", "资源管理器"),
    ("modal.debug.feedback", "反馈"),
    ("modal.debug.export_logs", "导出日志"),
    ("modal.storage.title", "存储清理"),
    ("modal.storage.title_with_size", "存储清理 · {size}"),
    ("modal.storage.measuring", "正在测量存储占用…"),
    ("modal.storage.measure_busy", "测量中…"),
    ("modal.storage.remeasure", "重新测量"),
    (
        "modal.storage.result_summary",
        "已释放 {freed} · 删除 {sessions} 个会话 · 清理 {dirs} 个目录",
    ),
    ("modal.storage.retained", "保留：{items}"),
    ("modal.storage.failed", "失败：{items}"),
    ("modal.storage.sessions_heading", "会话存储 · {count}"),
    ("modal.storage.sessions_empty", "未发现可清理的会话存储。"),
    ("modal.storage.running_locked", "运行中，不可清理"),
    ("modal.storage.memory_heading", "工作区记忆 · {count}"),
    (
        "modal.storage.memory_empty",
        "未发现可清理的工作区记忆文件。",
    ),
    ("modal.storage.purging", "正在清理所选数据…"),
    (
        "modal.storage.confirm_prompt",
        "确认永久删除所选数据？共 {count} 项、{size}；此操作不可恢复。",
    ),
    ("modal.storage.confirm_purge", "确认清理"),
    (
        "modal.storage.purge_selected",
        "清理所选（{count} 项 · {size}）",
    ),
    (
        "modal.storage.retention_note",
        "运行中或被引用的会话由内核保留；清理不可恢复。",
    ),
    ("modal.plans.loading", "正在读取历史计划…"),
    ("modal.plans.empty", "当前会话还没有终态的计划。"),
    (
        "modal.plans.row_meta",
        "计划 {index} · {status} · {lines} 行",
    ),
    ("modal.plans.heading", "历史计划 · {count}"),
    ("modal.plans.body", "计划正文"),
    ("modal.workflows.title", "工作流"),
    ("modal.workflows.dir", "目录：{dir}"),
    ("modal.workflows.saved_heading", "已保存工作流 · {count}"),
    (
        "modal.workflows.saved_empty",
        "当前范围还没有已保存的工作流。",
    ),
    ("modal.workflows.details", "详情"),
    ("modal.workflows.no_desc", "（无描述）"),
    ("modal.workflows.when", "适用：{when}"),
    ("modal.workflows.run", "运行"),
    ("modal.workflows.detail_loading", "正在读取工作流详情…"),
    ("modal.workflows.when_to_use", "何时使用"),
    ("modal.workflows.args_json", "实参声明（JSON）"),
    ("modal.workflows.required", "必填"),
    ("modal.workflows.has_default", "有默认值"),
    ("modal.workflows.arg_line", "实参 · {parts}"),
    ("modal.workflows.script", "脚本"),
    (
        "modal.workflows.confirm_delete_prompt",
        "确认删除这个工作流？此操作不可恢复。",
    ),
    ("modal.workflows.move_to_project", "移到当前项目"),
    ("modal.workflows.run_title", "运行 · {name}"),
    ("modal.workflows.run_on", "运行于"),
    (
        "modal.workflows.run_in_new_session",
        "将在当前工作区的新会话中运行。",
    ),
    ("modal.workflows.no_args", "该工作流没有声明实参。"),
    ("modal.workflows.launching", "启动中…"),
    ("modal.workflows.launch", "启动工作流"),
    ("modal.workflows.invalid_heading", "无法解析 · {count}"),
    (
        "modal.workflows.runs_truncated",
        "运行历史 · {count}（仅显示最近 {shown} 条）",
    ),
    ("modal.workflows.runs_heading", "运行历史 · {count}"),
    ("modal.workflows.runs_empty", "当前范围还没有运行记录。"),
    ("modal.workflows.artifacts_count", "{count} 件产物"),
    ("modal.workflows.pending_questions", "{count} 个待答问题"),
    ("modal.workflows.waiting_holes", "{count} 处留白待补全"),
    ("modal.workflows.resuming", "恢复中…"),
    ("modal.workflows.resume", "恢复"),
    ("modal.workflows.hide_save", "收起保存"),
    ("modal.workflows.hide_debug", "收起调试"),
    ("modal.workflows.debug", "调试"),
    ("modal.workflows.hide_config", "收起配置"),
    ("modal.workflows.config", "配置"),
    ("modal.workflows.hide_artifacts", "收起产物"),
    ("modal.workflows.artifacts", "产物"),
    ("modal.workflows.hide_steps", "收起步骤"),
    ("modal.workflows.steps", "脚本步骤"),
    ("modal.workflows.hide_events", "收起事件"),
    ("modal.workflows.view_events", "查看事件"),
    ("modal.workflows.save_as_title", "保存为已保存工作流"),
    ("modal.workflows.overwrite_save", "覆盖并保存"),
    ("modal.workflows.configure_run", "配置工作流运行"),
    (
        "modal.workflows.subagent_model_label",
        "子代理模型（provider/model[$level]，留空回到会话模型）",
    ),
    (
        "modal.workflows.concurrency_label",
        "并发上限（留空回到默认）",
    ),
    ("modal.workflows.artifacts_loading", "正在读取运行产物…"),
    (
        "modal.workflows.artifacts_empty",
        "这个运行还没有用户面产物。",
    ),
    ("modal.workflows.hide_preview", "收起预览"),
    ("modal.workflows.preview_content", "预览内容"),
    (
        "modal.workflows.artifact_content_loading",
        "正在读取产物内容…",
    ),
    ("modal.workflows.hide_board", "收起看板"),
    ("modal.workflows.view_board", "查看看板"),
    ("modal.workflows.board_loading", "正在读取看板数据…"),
    ("modal.workflows.artifacts_heading", "运行产物 · {count}"),
    ("modal.workflows.events_loading", "正在读取运行事件…"),
    ("modal.workflows.events_empty", "这个运行还没有事件日志。"),
    ("modal.workflows.load_more_events", "加载更多事件"),
    ("modal.workflows.events_heading", "运行事件 · {count}"),
    ("modal.workflows.steps_loading", "正在读取脚本步骤…"),
    (
        "modal.workflows.steps_empty",
        "这个运行还没有脚本步骤记录（或当前内核不支持读取）。",
    ),
    (
        "modal.workflows.steps_truncated",
        "步骤列表过长，仅显示前 2000 条。",
    ),
    ("modal.workflows.step_args", "参数：{args}"),
    ("modal.workflows.step_summary", "摘要：{summary}"),
    ("modal.workflows.hide_node_body", "收起正文"),
    ("modal.workflows.view_node_body", "查看正文"),
    ("modal.workflows.node_body_loading", "正在读取节点正文…"),
    ("modal.workflows.steps_heading", "脚本步骤 · {count}"),
    ("modal.projects.title", "项目与分组"),
    ("modal.projects.section", "项目（多根工作区）"),
    ("modal.projects.add_current", "添加当前工作区"),
    ("modal.projects.new_project", "新建项目"),
    ("modal.projects.name_label", "项目名称"),
    (
        "modal.projects.roots_label",
        "根目录（每行一个，第一行为主根）",
    ),
    ("modal.projects.save_project", "保存项目"),
    (
        "modal.projects.empty",
        "暂无项目；可把当前工作区添加为项目，或新建多根项目。",
    ),
    ("modal.projects.roots_count", "{count} 个根"),
    ("modal.projects.no_roots", "（无根目录）"),
    (
        "modal.projects.groups_section",
        "分组（拖拽任务或分组调整顺序）",
    ),
    ("modal.projects.new_group", "新建分组"),
    ("modal.projects.group_name_label", "分组名称"),
    ("modal.projects.group_color", "颜色：{color}"),
    ("modal.projects.save_group", "保存分组"),
    ("modal.projects.group_drag", "分组：{title}"),
    ("modal.projects.rename_short", "改"),
    ("modal.projects.ungroup", "解除"),
    ("modal.projects.group_empty", "（空分组，可把任务拖到这里）"),
    ("modal.projects.task_drag", "任务：{title}"),
    ("modal.projects.remove_from_group", "移出"),
    (
        "modal.projects.groups_empty",
        "暂无分组；新建分组后可把会话拖入分组，或使用“移到分组”。",
    ),
    ("modal.projects.ungrouped_heading", "未分组任务（{count}）"),
    (
        "modal.projects.ungrouped_empty",
        "（没有未分组任务；把任务拖到这里可移出分组）",
    ),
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
    ("sidebar.automations", "Automations"),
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
    ("menu.file", "File"),
    ("menu.edit", "Edit"),
    ("menu.view", "View"),
    ("menu.window", "Window"),
    ("menu.help", "Help"),
    ("menu.new_task", "New task"),
    ("menu.open_workspace", "Open workspace"),
    ("menu.close_window", "Close window"),
    ("menu.undo", "Undo"),
    ("menu.redo", "Redo"),
    ("menu.cut", "Cut"),
    ("menu.copy", "Copy"),
    ("menu.paste", "Paste"),
    ("menu.select_all", "Select all"),
    ("menu.toggle_full_screen", "Toggle full screen"),
    ("menu.zoom_in", "Zoom in"),
    ("menu.zoom_out", "Zoom out"),
    ("menu.actual_size", "Actual size"),
    ("menu.minimize", "Minimize"),
    ("menu.check_for_updates", "Check for updates"),
    ("menu.about", "About NIBI"),
    ("menu.preinstalled_tools", "Preinstalled tools"),
    ("menu.model_trajectory", "Model trajectory"),
    ("menu.resource_manager", "Resource manager"),
    ("menu.feedback", "Feedback"),
    ("cua.banner.text", "NIBI is controlling your computer"),
    ("menu.export_logs", "Export logs"),
    ("menu.services", "Services"),
    ("menu.quit", "Quit NIBI"),
    ("tray.tooltip", "NIBI"),
    ("tray.open_nibi", "Open NIBI"),
    ("tray.quit", "Quit"),
    ("about.title", "About NIBI"),
    ("about.version", "version {version}"),
    ("about.ok", "OK"),
    (
        "about.optimized_for_apple_silicon",
        "Optimized for Apple Silicon.",
    ),
    ("about.copyright", "Copyright © {year} NIBI."),
    ("about.commit", "Commit: {commit}"),
    ("about.build_time", "Build time: {time}"),
    ("about.environment", "Environment: {env}"),
    ("notification.taskWithTitle", "Task: {title}"),
    ("notification.completed", "Task completed"),
    ("notification.completedBody", "Task completed"),
    ("notification.error", "Task error occurred"),
    (
        "notification.permissionRequired",
        "Your confirmation is needed",
    ),
    ("notification.inputRequired", "Your response is needed"),
    (
        "notification.planApprovalRequired",
        "Plan awaiting approval",
    ),
    (
        "notification.planApprovalBody",
        "Review the plan to continue.",
    ),
    ("settings.shortcuts.title", "Keyboard Shortcuts"),
    ("settings.shortcuts.reset_all", "Reset all to defaults"),
    ("settings.shortcuts.not_set", "Unassigned"),
    ("settings.shortcuts.recording", "Press new combination…"),
    (
        "settings.shortcuts.recording_hint",
        "Esc to cancel · Backspace restores default · Press another combination after a conflict",
    ),
    (
        "settings.shortcuts.conflict_reserved",
        "This combination is reserved by the system",
    ),
    (
        "settings.shortcuts.conflict_occupied",
        "Already used by \"{command}\"",
    ),
    (
        "settings.shortcuts.clear_conflict",
        "Default binding is already used by \"{command}\"; adjust that command before restoring the default",
    ),
    (
        "settings.shortcuts.steal_confirm",
        "Rebind anyway (current command loses it)",
    ),
    (
        "settings.shortcuts.invalid_no_modifier",
        "At least one modifier key is required (Ctrl / Cmd / Alt)",
    ),
    ("settings.shortcuts.invalid_key", "Unsupported key"),
    (
        "settings.shortcuts.duplicate_binding",
        "Already bound to this command",
    ),
    ("settings.shortcuts.add", "Add"),
    ("settings.shortcuts.remove", "Remove"),
    ("settings.shortcuts.restore_default", "Restore default"),
    ("settings.shortcuts.clear", "Clear"),
    ("settings.shortcuts.scope_composer", "Composer"),
    ("settings.shortcuts.scope_global", "Global"),
    (
        "settings.shortcuts.save_failed",
        "Failed to save shortcuts. Try again.",
    ),
    (
        "settings.shortcuts.command.openCommandCenter",
        "Open Command Center",
    ),
    ("settings.shortcuts.command.openSettings", "Open Settings"),
    ("settings.shortcuts.command.findInTask", "Find in Task"),
    ("settings.shortcuts.command.toggleSidebar", "Toggle Sidebar"),
    (
        "settings.shortcuts.command.switchTheme",
        "Toggle Light/Dark Theme",
    ),
    (
        "settings.shortcuts.command.toggleTerminal",
        "Toggle Terminal",
    ),
    (
        "settings.shortcuts.command.toggleSidePane",
        "Toggle Side Pane",
    ),
    (
        "settings.shortcuts.command.toggleSidePaneFullView",
        "Enter or Exit Full View",
    ),
    (
        "settings.shortcuts.command.previousConversation",
        "Previous Task",
    ),
    ("settings.shortcuts.command.nextConversation", "Next Task"),
    ("settings.shortcuts.command.navigateBack", "Navigate Back"),
    (
        "settings.shortcuts.command.navigateForward",
        "Navigate Forward",
    ),
    (
        "settings.shortcuts.command.openModelMenu",
        "Open Model Menu",
    ),
    (
        "settings.shortcuts.command.cycleSessionMode",
        "Cycle Session Mode",
    ),
    (
        "settings.shortcuts.command.cycleThoughtLevel",
        "Cycle Thought Level",
    ),
    ("settings.shortcuts.command.newTask", "New Task"),
    ("settings.shortcuts.command.openWorkspace", "Open Workspace"),
    (
        "settings.shortcuts.command.closeActiveContext",
        "Close Current Context",
    ),
    ("settings.shortcuts.command.zoomIn", "Zoom In"),
    ("settings.shortcuts.command.zoomOut", "Zoom Out"),
    ("settings.shortcuts.command.resetZoom", "Reset Zoom"),
    ("settings.shortcuts.command.composerSend", "Send Message"),
    (
        "settings.shortcuts.command.composerInsertNewline",
        "Insert Newline in Composer",
    ),
    (
        "settings.shortcuts.command.toggleInterfaceMode",
        "Toggle coding/office mode",
    ),
    (
        "settings.shortcuts.command.openOnboarding",
        "Toggle onboarding",
    ),
    ("settings.native_shell.title", "System & notifications"),
    ("settings.close_to_tray", "Close to tray: {state}"),
    (
        "settings.close_to_tray_tooltip",
        "Hide the window to the system tray on close (Windows only); unsupported platforms quit directly",
    ),
    ("settings.keep_awake", "Keep awake while running: {state}"),
    ("settings.notifications", "Task notifications: {state}"),
    (
        "settings.notification_sound",
        "Notification sounds: {state}",
    ),
    ("settings.zoom", "Interface zoom: {zoom}"),
    ("settings.zoom_in", "Zoom in"),
    ("settings.zoom_out", "Zoom out"),
    ("settings.zoom_reset", "Reset"),
    (
        "settings.shortcuts_hint",
        "Shortcuts apply immediately and persist to setting.json.shortcutBindings; Enter/Shift+Enter in the composer are handled by the input itself.",
    ),
    (
        "shortcuts.unavailable",
        "This command is not migrated in the native shell yet.",
    ),
    ("shortcuts.no_sessions", "No task to switch to."),
    (
        "shortcuts.onboarding_unavailable",
        "This onboarding toggle is not migrated in the native shell yet.",
    ),
    ("settings.sidebar.group.basics", "Basics & appearance"),
    (
        "settings.sidebar.group.agentCapabilities",
        "Agent capabilities",
    ),
    ("settings.sidebar.group.extensions", "Extensions"),
    (
        "settings.sidebar.group.environment",
        "Environment & devices",
    ),
    ("settings.sidebar.group.dataAndStats", "Data & stats"),
    ("settings.systemTitle", "General"),
    ("settings.appearanceTitle", "Appearance"),
    ("settings.modelProviderTitle", "Models & providers"),
    ("settings.personalization.title", "Personalization"),
    ("settings.agentBehavior.title", "Behavior & tools"),
    ("settings.agentBehavior.group.tools", "Tools & search"),
    (
        "settings.tool_search_hint",
        "Tool search and enhanced search apply to new or resumed sessions.",
    ),
    ("settings.memoryTitle", "Memory"),
    ("settings.subagents.title", "Subagents"),
    ("settings.plugins.title", "Plugins"),
    ("settings.mcpTitle", "MCP servers"),
    ("settings.skills.title", "Skills"),
    ("settings.commands.title", "Commands"),
    ("settings.hooks.title", "Hooks"),
    ("settings.browser.title", "Browser"),
    ("settings.computerUse.title", "Computer use"),
    ("settings.remoteDevicesTitle", "Remote devices"),
    ("settings.usageTitle", "Usage"),
    ("settings.projects.title", "Projects"),
    ("archives.nav", "Archives"),
    ("settings.dataSync.title", "Data sync"),
    ("settings.search.placeholder", "Search settings…"),
    ("settings.search.no_results", "No matching settings"),
    ("settings.search.results_title", "Search results ({count})"),
    ("settings.search.section_badge", "Section"),
    ("settings.search.item_badge", "Setting"),
    ("settings.general.group.workspace", "Language & workspace"),
    (
        "settings.general.group.workspaceDesc",
        "Interface language and workspace basics",
    ),
    (
        "settings.general.group.notificationsAndRuntime",
        "Notifications & desktop runtime",
    ),
    (
        "settings.general.group.notificationsAndRuntimeDesc",
        "Task notifications, close-to-tray and keep awake",
    ),
    ("settings.general.group.terminal", "Terminal environment"),
    (
        "settings.general.group.terminalDesc",
        "Integrated terminal font and the shell used by Bash on Windows",
    ),
    ("settings.general.group.network", "Network & proxy"),
    (
        "settings.general.group.networkDesc",
        "Proxy, no-proxy and custom CA take effect on the next app or kernel start",
    ),
    (
        "settings.general.group.systemAndStorage",
        "Storage, updates & onboarding",
    ),
    (
        "settings.general.group.systemAndStorageDesc",
        "Data directory, update preferences and onboarding",
    ),
    ("settings.locale", "Interface language"),
    (
        "settings.localeDescription",
        "Choose the interface language",
    ),
    (
        "settings.integratedTerminalShell",
        "Integrated terminal shell",
    ),
    (
        "settings.integratedTerminalShellDescription",
        "Shell used by the Bash tool on Windows",
    ),
    ("settings.integratedTerminalShell.auto", "Automatic"),
    ("settings.notification", "Task notifications"),
    (
        "settings.notificationDescription",
        "Send system notifications when tasks finish, need confirmation, or fail",
    ),
    ("settings.notificationSound", "Notification sound"),
    (
        "settings.notificationSoundDescription",
        "Play a system sound with task notifications",
    ),
    ("settings.closeToTrayOnWindows", "Close to tray"),
    (
        "settings.closeToTrayOnWindowsDescription",
        "Hide the window to the tray instead of quitting; quit directly when unavailable",
    ),
    ("settings.keepAwakeWhileRunning", "Keep awake"),
    (
        "settings.keepAwakeWhileRunningDescription",
        "Prevent idle sleep while tasks are running, including off-peak tasks",
    ),
    (
        "settings.terminalFontFamilyDescription",
        "Override the terminal font; leave empty to inherit the system profile",
    ),
    ("settings.httpProxyFollowSystem", "Follow system proxy"),
    (
        "settings.httpProxyFollowSystemDescription",
        "Use the operating system proxy; when off, only the manual address below is used (empty means direct)",
    ),
    ("settings.httpProxy", "HTTP proxy address"),
    (
        "settings.httpProxyDescription",
        "e.g. http://127.0.0.1:7890; http:// can be omitted",
    ),
    ("settings.httpProxyNoProxy", "No-proxy addresses"),
    (
        "settings.httpProxyNoProxyDescription",
        "Comma separated; localhost, 127.0.0.1 and ::1 are always direct",
    ),
    (
        "settings.httpProxyCaCertPath",
        "Custom root certificate (PEM)",
    ),
    (
        "settings.httpProxyCaCertPathDescription",
        "Trust this certificate for model, MCP and login egress; empty uses system roots",
    ),
    ("settings.httpProxyCaCertChoose", "Choose certificate…"),
    ("settings.proxy_save", "Save"),
    (
        "settings.proxy_saved_hint",
        "Network settings saved; takes effect on the next app or kernel start.",
    ),
    (
        "settings.save_proxy_failed",
        "Failed to save proxy settings: {error}",
    ),
    (
        "settings.save_proxy_mode_failed",
        "Failed to save proxy mode: {error}",
    ),
    (
        "settings.save_terminal_shell_failed",
        "Failed to save integrated terminal shell: {error}",
    ),
    (
        "settings.save_settings_failed",
        "Failed to save settings: {error}",
    ),
    (
        "settings.desktopChromiumHardwareAcceleration",
        "Chrome hardware acceleration",
    ),
    (
        "settings.desktopChromiumHardwareAccelerationDescription",
        "Only used by the legacy Electron desktop; the GPUI shell does not use Chromium and only persists this compatibility value",
    ),
    ("settings.receivePreviewUpdates", "Receive preview updates"),
    (
        "settings.receivePreviewUpdatesDescription",
        "Switch immediately to the preview channel and check for early builds",
    ),
    (
        "settings.autoDownloadAndInstallUpdates",
        "Automatically download updates",
    ),
    (
        "settings.autoDownloadAndInstallUpdatesDescription",
        "Download and verify updates in the background; restart still requires confirmation",
    ),
    ("settings.dataBaseDir", "Data storage path"),
    ("settings.onboarding", "Onboarding"),
    (
        "settings.onboardingDescription",
        "Reopen the workspace and initial preferences onboarding",
    ),
    ("settings.onboardingOpen", "Open onboarding"),
    ("settings.themeMode", "Interface theme"),
    (
        "settings.themeModeDescription",
        "Paper light, mist, ink dark, obsidian, or follow system",
    ),
    ("settings.uiFontSize", "Interface font size"),
    ("settings.uiFontSizeDescription", "12–20 px, default 14 px"),
    ("settings.fontSize", "Code font size"),
    (
        "settings.fontSizeDescription",
        "Monospace size for previews and diffs (12–20 px)",
    ),
    ("settings.zoom_section", "Zoom & window"),
    (
        "settings.zoom_section_description",
        "Zoom range -3..=5 (1.1 steps); window size and maximized state persist",
    ),
    ("settings.window_size", "Restored window size: {size}"),
    ("settings.window_size_reset", "Reset window size"),
    ("settings.toolSearch", "Tool search"),
    (
        "settings.toolSearchDescription",
        "Controls on-demand tool search mode; applies to new sessions",
    ),
    (
        "settings.nativeSearchEnhancements",
        "Enhanced search (Find / Grep)",
    ),
    (
        "settings.nativeSearchEnhancementsDescription",
        "Inject bfs/ugrep enhancements for Bash in new or resumed sessions",
    ),
    ("settings.replyLanguage", "Reply language"),
    (
        "settings.replyLanguageDescription",
        "Preferred reply language; empty leaves it unspecified",
    ),
    (
        "settings.askUserQuestionAutoResolution",
        "Auto-resolve questions",
    ),
    (
        "settings.askUserQuestionAutoResolutionDescription",
        "Continue automatically when a question is unanswered for five minutes",
    ),
    (
        "settings.nibiInteractionBehavior",
        "Interaction while running",
    ),
    (
        "settings.nibiInteractionBehaviorDescription",
        "Queue for the next turn or steer after the next tool call",
    ),
    ("settings.nibiInteractionBehavior.option.queue", "Queue"),
    ("settings.nibiInteractionBehavior.option.guide", "Guide"),
    ("settings.dynamicWorkflow", "Dynamic workflows"),
    (
        "settings.dynamicWorkflowDescription",
        "Controls /workflow and dynamic workflow tools; applies to new sessions",
    ),
    ("settings.modelIoFullRetention", "Retain full model I/O"),
    (
        "settings.modelIoFullRetentionDescription",
        "Do not rotate, reset, compact or trim model I/O, for troubleshooting",
    ),
    ("settings.memory.workspaceMemory", "Workspace memory"),
    (
        "settings.memoryDescription",
        "Enable memory in new or resumed sessions; can be toggled per session",
    ),
    ("settings.taskAutoArchive", "Auto-archive old sessions"),
    (
        "settings.taskAutoArchiveDescription",
        "Periodically archive old sessions past the retention window unless pinned or running",
    ),
    ("settings.taskAutoArchiveDays", "Archive retention days"),
    (
        "settings.taskAutoArchiveDaysDescription",
        "Currently {days} days; cycles 3 / 7 / 14 / 30 days",
    ),
    ("settings.archives.open_storage", "Open storage cleanup…"),
    ("settings.placeholder.open_provider", "Open Provider panel"),
    (
        "settings.placeholder.modelProvider",
        "Model and provider settings live in the Provider panel.",
    ),
    (
        "settings.placeholder.open_resources",
        "Open resources panel",
    ),
    (
        "settings.placeholder.extensions",
        "Full CRUD and audit for plugins, MCP, skills, commands and hooks arrive in W2-03; discovered entries are available in the resources panel.",
    ),
    (
        "settings.placeholder.open_subagents",
        "Open subagents panel",
    ),
    (
        "settings.placeholder.subagents",
        "Subagent create/edit arrives in W2-03; the session subagent directory is available now.",
    ),
    (
        "settings.placeholder.personalization",
        "User-level AGENTS.md and output style editing arrive in W2-03.",
    ),
    (
        "settings.placeholder.browser",
        "Embedded browser, certificate exceptions and Chrome import arrive in W2-08.",
    ),
    (
        "settings.placeholder.computerUse",
        "Computer use and bundled tools arrive in W2-09.",
    ),
    (
        "settings.placeholder.remoteDevices",
        "Remote workspaces and Source Server connections arrive in W3-01.",
    ),
    ("settings.placeholder.open_usage", "Open usage panel"),
    (
        "settings.placeholder.usage",
        "Usage stats are shown in the Usage panel.",
    ),
    (
        "settings.placeholder.projects",
        "Project add, edit, remove and restore are managed in the sidebar project manager.",
    ),
    (
        "settings.placeholder.dataSync",
        "The GPUI shell and legacy desktop share one setting.json with compatible fields. Cross-device data sync and the external agent import wizard arrive in W2-07.",
    ),
    ("onboarding.step_indicator", "Step {step} of {total}"),
    ("onboarding.preferences_title", "Initial preferences"),
    (
        "onboarding.preferences_description",
        "After choosing a workspace, confirm notifications and runtime behavior; you can change these any time in Settings.",
    ),
    ("onboarding.back", "Back"),
    ("onboarding.finish", "Get started"),
    ("onboarding.close", "Close onboarding"),
    (
        "onboarding.workspace_ready",
        "Workspace to use: {workspace}",
    ),
    (
        "onboarding.summary_notifications",
        "Task notifications: {state}",
    ),
    ("onboarding.summary_keep_awake", "Keep awake: {state}"),
    ("onboarding.summary_close_to_tray", "Close to tray: {state}"),
    ("onboarding.occupation_label", "Occupation: {value}"),
    ("onboarding.memory_label", "Memory: {state}"),
    (
        "onboarding.proactive_label",
        "Proactive suggestions: {state}",
    ),
    (
        "settings.proactiveSuggestions",
        "Proactive task suggestions",
    ),
    (
        "settings.proactiveSuggestionsDescription",
        "Suggest actionable tasks from the current context in office mode (changes are written back to the onboarding record).",
    ),
    (
        "settings.proactive_suggestions",
        "Proactive suggestions: {state}",
    ),
    ("common.back", "Back"),
    ("sidebar.browser", "Embedded browser"),
    ("topbar.browser", "Browser"),
    ("browser.title", "Browser"),
    ("browser.address", "Address bar"),
    ("browser.go", "Go"),
    ("browser.reload", "Reload"),
    ("browser.open_in_browser", "Open in browser"),
    ("browser.new_tab.title", "New tab"),
    ("browser.new_tab.empty", "No recent visits"),
    (
        "browser.new_tab.hint",
        "Enter an address, open local HTML, or pick a file to start browsing.",
    ),
    ("browser.new_tab.open_file", "Open local HTML…"),
    ("browser.new_tab.new", "New tab"),
    ("browser.new_tab.recent", "Recent visits"),
    ("browser.viewport.normal", "Normal"),
    ("browser.viewport.responsive", "Responsive"),
    ("browser.viewport.phone", "Phone"),
    ("browser.viewport.tablet", "Tablet"),
    ("browser.viewport.desktop", "Desktop"),
    ("browser.viewport.slide", "Slide"),
    ("browser.viewport.custom", "Custom"),
    (
        "browser.error.certificate",
        "Invalid or untrusted certificate",
    ),
    ("browser.error.certificate_title", "Certificate not trusted"),
    (
        "browser.error.certificate_hint",
        "You can temporarily allow insecure certificates in Settings → Browser (off by default).",
    ),
    ("browser.error.crashed", "Page process exited unexpectedly"),
    ("browser.error.unresponsive", "Page is unresponsive"),
    ("browser.error.guest_failed", "Page process failed"),
    ("browser.error.load_failed", "Failed to load page"),
    ("browser.error.local_file", "Cannot resolve the local file"),
    ("browser.error.no_tab", "No browser tab available"),
    (
        "browser.error.no_window",
        "Cannot access main window handle",
    ),
    ("browser.error.not_ready", "Page is not ready yet"),
    ("browser.error.tab_limit", "Tab limit reached (32)"),
    (
        "browser.error.unsupported",
        "Embedded browser WebView host is currently available on Windows only",
    ),
    ("browser.export.busy", "Another export is already running"),
    ("browser.export.done", "Exported"),
    ("browser.export.exporting", "Exporting…"),
    ("browser.export.failed", "Export failed"),
    ("browser.export.timeout", "Export timed out"),
    ("browser.download.started", "Download started"),
    ("browser.download.done", "Download completed"),
    ("browser.download.failed", "Download failed"),
    (
        "browser.download.blocked",
        "Blocked executable download (download protection)",
    ),
    ("browser.permission.prompt_title", "Site permission request"),
    ("browser.permission.requested", "requests"),
    (
        "browser.permission.prompt_hint",
        "Allowing refreshes the page to retry the request (session allowance expires on restart).",
    ),
    ("browser.permission.allow_session", "Allow once"),
    ("browser.permission.allow_always", "Always allow"),
    ("browser.permission.block_always", "Always block"),
    ("browser.permission.dismiss", "Close"),
    (
        "browser.permission.granted_reloading",
        "Permission granted, reloading page",
    ),
    ("browser.permission.media", "Camera / microphone"),
    ("browser.permission.geolocation", "Location"),
    ("browser.permission.notifications", "Notifications"),
    ("browser.permission.clipboard_read", "Clipboard read"),
    ("browser.permission.midi", "MIDI devices"),
    ("browser.permission.window_management", "Window management"),
    ("browser.permission.file_system", "File system access"),
    ("browser.sites.title", "Site permissions"),
    ("browser.sites.empty", "No saved site permissions"),
    ("browser.sites.reset", "Reset"),
    ("browser.sites.clear_all", "Clear all"),
    ("browser.sites.cleared", "All site permissions cleared"),
    ("browser.settings.importing", "Importing…"),
    ("browser.settings.import_done", "Import complete"),
    ("browser.settings.import_failed", "Import failed"),
    ("browser.settings.clearing", "Clearing…"),
    (
        "browser.settings.cleared_all",
        "All browsing data cleared (including site permissions)",
    ),
    ("browser.settings.cleared_cache", "Browser cache cleared"),
    ("browser.design.on", "Design: on"),
    ("browser.design.off", "Design: off"),
    ("browser.design.title", "Design mode"),
    ("browser.design.select", "Select element"),
    ("browser.design.parent", "Select parent"),
    ("browser.design.undo", "Undo"),
    ("browser.design.redo", "Redo"),
    ("browser.design.undone", "Undone"),
    ("browser.design.redone", "Redone"),
    ("browser.design.selected", "Selected:"),
    (
        "browser.design.no_selection",
        "Click an element on the page to edit",
    ),
    ("browser.design.saved", "Saved"),
    (
        "browser.design.saved_reloading",
        "Source updated, reloading page",
    ),
    (
        "browser.design.source.pageUnavailable",
        "Current page is not an editable local HTML file",
    ),
    (
        "browser.design.plugin_required",
        "Enable the official design plugin to use design mode",
    ),
    (
        "browser.design.runtime_unavailable",
        "Page design runtime unavailable",
    ),
    ("browser.design.style_value", "Style value"),
    ("browser.design.text_value", "Element text"),
    ("browser.design.apply", "Apply"),
    ("browser.design.apply_text", "Apply text"),
    ("browser.design.text.empty", "Element text cannot be empty"),
    ("browser.design.capture_element", "Capture element"),
    (
        "browser.design.capture_unavailable",
        "Selected element is not visible for capture",
    ),
    ("browser.design.variables", "CSS variables"),
    ("browser.design.variable_value", "CSS variable value"),
    ("browser.design.variants", "Variants"),
    ("browser.design.variant_default", "Default"),
    ("browser.design.slides", "Slides"),
    (
        "browser.design.save.changed",
        "Source file changed externally; not overwritten",
    ),
    (
        "browser.design.save.readFailed",
        "Failed to read source file",
    ),
    (
        "browser.design.save.notFound",
        "Source file or element not found",
    ),
    (
        "browser.design.save.writeFailed",
        "Failed to write source file",
    ),
    (
        "browser.design.save.stale",
        "Source structure does not match the page",
    ),
    ("browser.design.prop.color", "Color"),
    ("browser.design.prop.background", "Background"),
    ("browser.design.prop.font_size", "Font size"),
    ("browser.design.prop.font_weight", "Font weight"),
    ("browser.design.prop.text_align", "Text align"),
    ("browser.design.prop.border_radius", "Radius"),
    ("browser.design.prop.padding", "Padding"),
    ("browser.design.prop.opacity", "Opacity"),
    ("settings.browser.security", "Security & opening"),
    (
        "settings.browser.allow_insecure_certs",
        "Allow insecure certificates",
    ),
    (
        "settings.browser.allow_insecure_certs_description",
        "Applies only to the embedded browser session; off by default.",
    ),
    (
        "settings.browser.html_click_opens_browser",
        "Open HTML in embedded browser",
    ),
    (
        "settings.browser.html_click_opens_browser_description",
        "Open .html/.htm from the file tree in the embedded browser; off by default.",
    ),
    ("settings.browser.data", "Data"),
    ("settings.browser.chrome_import", "Import from Chrome"),
    (
        "settings.browser.import_description",
        "Imports cookies and localStorage only (no history, bookmarks, or passwords); v20 app-bound encrypted cookies are skipped and reported.",
    ),
    ("settings.browser.import_button", "Import Chrome data"),
    ("settings.browser.importing", "Importing…"),
    ("settings.browser.clear_cache", "Clear cache"),
    (
        "settings.browser.clear_cache_description",
        "Clears cache, service workers and cache storage; keeps sign-in state, site data and permissions.",
    ),
    ("settings.browser.clear_all", "Clear all data"),
    (
        "settings.browser.clear_all_description",
        "Clears cookies, site data, cache, site permissions and recent visits.",
    ),
    (
        "settings.browser.clear_all_confirm",
        "Click again to confirm",
    ),
    ("settings.browser.sites", "Site permissions & viewport"),
    ("settings.browser.site_permissions", "Site permissions"),
    ("settings.browser.site_permissions_count", "saved entries"),
    ("settings.browser.open_sites", "Manage site permissions"),
    (
        "settings.browser.viewport_preference",
        "Default viewport preference",
    ),
    ("settings.browser.reset_viewport", "Reset to default"),
    (
        "settings.browser.insecure_certs_on",
        "Insecure certificates allowed (embedded browser only)",
    ),
    (
        "settings.browser.insecure_certs_off",
        "Insecure certificates disallowed",
    ),
    ("update.menu.checking", "Checking for updates…"),
    ("update.menu.available", "Update available: v{version}"),
    (
        "update.menu.downloading",
        "Downloading update ({progress}%)",
    ),
    ("update.menu.restart", "Restart to update to v{version}"),
    ("update.pill.available", "Update v{version}"),
    ("update.pill.downloading", "Downloading {progress}%"),
    ("update.pill.ready", "Restart to update"),
    (
        "update.pill.tooltip_available",
        "New version v{version} is available; click for details",
    ),
    (
        "update.pill.tooltip_downloading",
        "Downloading v{version}; click to view progress",
    ),
    (
        "update.pill.tooltip_ready",
        "v{version} is ready; click to restart and update",
    ),
    ("update.release_notes.title", "v{version} Release Notes"),
    ("update.release_notes.show", "What's new"),
    ("update.release_notes.hide", "Hide release notes"),
    (
        "update.dialog.available_title",
        "NIBI v{version} is available",
    ),
    ("update.dialog.downloading_title", "Downloading v{version}"),
    ("update.dialog.ready_title", "NIBI v{version} is ready"),
    ("update.dialog.download_progress", "Download progress"),
    ("update.dialog.verifying", "Verifying SHA-512 integrity…"),
    (
        "update.dialog.verified_ready",
        "Package integrity verified. Restart NIBI to finish updating.",
    ),
    (
        "update.dialog.pending_reverify",
        "Restored update metadata from before restart. Check for updates to verify the package before installing.",
    ),
    (
        "update.dialog.auto_download",
        "Automatically download future updates",
    ),
    ("update.dialog.skip_version", "Skip this version"),
    ("update.dialog.later", "Later"),
    ("update.dialog.download", "Download update"),
    ("update.dialog.cancel_download", "Cancel download"),
    ("update.dialog.restart", "Restart to update"),
    ("update.dialog.installing", "Preparing update…"),
    (
        "update.dialog.running_tasks_warning",
        "{count} task(s) are currently running and will be interrupted by restarting. Restart now?",
    ),
    ("update.dialog.confirm_restart", "Restart and update"),
    ("update.dialog.cancel_confirm", "Keep working"),
    ("update.settings.title", "Software updates"),
    (
        "update.settings.current_version",
        "Current version v{version}",
    ),
    ("update.settings.channel_stable", "Stable"),
    ("update.settings.channel_preview", "Preview"),
    ("update.settings.status_idle", "Up to date"),
    ("update.settings.status_checking", "Checking for updates…"),
    ("update.settings.status_available", "v{version} available"),
    (
        "update.settings.status_downloading",
        "Downloading {progress}%",
    ),
    (
        "update.settings.status_ready",
        "v{version} ready to install",
    ),
    (
        "update.settings.status_pending_reverify",
        "v{version} pending verification",
    ),
    (
        "update.settings.status_dev_disabled",
        "Disabled in dev build (set NIBI_AUTO_UPDATE_DEV=1 to test)",
    ),
    ("update.settings.check_now", "Check for updates"),
    ("update.settings.view_update", "View update"),
    ("update.settings.details_toggle_show", "Show update details"),
    ("update.settings.details_toggle_hide", "Hide update details"),
    ("update.settings.platform_label", "Release platform"),
    ("update.settings.package_kind_label", "Package format"),
    ("update.settings.feed_label", "Manifest source"),
    (
        "update.settings.skipped_label",
        "Skipped version on this channel",
    ),
    ("update.settings.skipped_none", "None"),
    ("update.settings.clear_skipped", "Clear skip"),
    ("update.notice.up_to_date", "NIBI v{version} is up to date"),
    (
        "update.notice.dev_skipped",
        "NIBI v{version} is running in dev or non-production flavor; online update check skipped",
    ),
    (
        "update.notice.already_checking",
        "An update check is already in progress",
    ),
    (
        "update.notice.already_downloading",
        "Downloading update ({progress}%)",
    ),
    (
        "update.notice.revealed_manual",
        "Update package verified and revealed at: {path}",
    ),
    ("update.notice.check_failed", "Update check failed: {error}"),
    ("update.notice.skipped", "Skipped version v{version}"),
    ("update.force.title", "Update NIBI"),
    (
        "update.force.message",
        "The current version can no longer be used. Please upgrade to continue.",
    ),
    (
        "update.force.lkg_hint",
        "Enforced offline via last-known-good (LKG) policy.",
    ),
    (
        "update.force.current_version",
        "Current version: v{version}",
    ),
    (
        "update.force.minimal_version",
        "Minimum required: v{version}",
    ),
    (
        "update.force.checking",
        "Checking for an installable update…",
    ),
    (
        "update.force.downloading",
        "Downloading required update ({progress}%)…",
    ),
    (
        "update.force.ready",
        "v{version} downloaded and verified. Restart to complete the upgrade.",
    ),
    ("update.force.manual_upgrade", "Manual upgrade"),
    ("update.force.quit", "Quit"),
    ("update.post.banner", "Updated to NIBI v{version}"),
    ("update.post.view_notes", "View release notes"),
    ("update.post.dismiss", "Got it"),
    // Top bar & grouped menus
    ("topbar.session_menu", "Session actions"),
    ("topbar.workbench_menu", "Workbench"),
    ("topbar.share", "Share"),
    ("topbar.inspector.files", "Files"),
    ("topbar.inspector.git", "Git"),
    ("topbar.inspector.changes", "Changes"),
    ("topbar.inspector.browser", "Browser"),
    ("topbar.inspector.terminal", "Terminal"),
    ("topbar.group.turn", "Turn"),
    ("topbar.group.branch_context", "Branch & context"),
    ("topbar.group.session_manage", "Session management"),
    // Four-phase working indicator
    ("chat.workingPhase.starting", "Starting"),
    ("chat.workingPhase.thinking", "Thinking"),
    ("chat.workingPhase.tooling", "Running tools"),
    ("chat.workingPhase.generating", "Drafting"),
    // Draft welcome desk
    ("welcome.greeting", "What would you like to build today?"),
    (
        "welcome.subtitle",
        "Pick a starting mode or describe your task directly below.",
    ),
    ("welcome.card.code", "Write code"),
    ("welcome.card.worktree", "Worktree isolation"),
    ("welcome.card.workflow", "Dynamic workflow"),
    ("welcome.card.automation", "Automation"),
    ("welcome.recent_sessions", "Recent sessions"),
    // Appearance gallery & accessibility
    (
        "settings.theme.system.desc",
        "Follow OS appearance between Paper Light and Warm Ink",
    ),
    (
        "settings.theme.light.desc",
        "Warm paper, navy ink, and terracotta accent",
    ),
    (
        "settings.theme.mist.desc",
        "Cool gypsum surface, teal ink, and slate-teal accent",
    ),
    (
        "settings.theme.dark.desc",
        "Neutral charcoal surface with cream gold accent",
    ),
    (
        "settings.theme.obsidian.desc",
        "Deep obsidian blue, cool white ink, and seafoam accent",
    ),
    ("settings.high_contrast", "High contrast"),
    (
        "settings.high_contrast_desc",
        "Increase text, border, and focus ring contrast (WCAG AAA tier)",
    ),
    ("settings.reduced_motion", "Reduce motion"),
    (
        "settings.reduced_motion_desc",
        "Minimize interface animations and transitions",
    ),
    ("settings.font_decrease", "Decrease font size"),
    ("settings.font_increase", "Increase font size"),
    // Composer
    ("composer.plus_menu", "More actions"),
    ("composer.attach", "Attach files"),
    ("composer.paste", "Paste"),
    ("composer.extra_dir", "Add directory"),
    ("composer.enhance", "Enhance prompt"),
    ("composer.enhance_stop", "Stop enhancing"),
    ("composer.model", "Model"),
    ("composer.thinking", "Thinking depth"),
    ("composer.followup", "Follow up"),
    ("composer.send", "Send"),
    ("composer.sending", "Sending…"),
    ("composer.stop", "Stop"),
    ("composer.stopping", "Stopping…"),
    ("composer.save_edit", "Save edit"),
    ("composer.save_queue", "Update queue"),
    ("composer.cancel_edit", "Cancel edit"),
    (
        "composer.hint_default",
        "Enter to send · Shift+Enter for newline",
    ),
    ("composer.hint_edit", "Editing message; save to resend"),
    ("composer.hint_queue", "Editing queued message"),
    (
        "composer.hint_attachments_pending",
        "Processing attachments…",
    ),
    // Extensions / remote / relay / bots
    ("settings.remote.title", "Remote workspaces"),
    ("settings.relay.title", "Mobile relay"),
    ("settings.bots.title", "Bots & group collaboration"),
    // Wave 5C: tabs, topbar menu & modals
    ("tabs.strip_label", "Workspace tabs"),
    ("tabs.remote_badge", "Remote"),
    ("tabs.worktree_creating", "Creating worktree…"),
    ("tabs.close", "Close workspace tab"),
    ("tabs.new_workspace", "Open workspace"),
    (
        "tabs.cannot_close_last",
        "At least one workspace tab must remain open.",
    ),
    (
        "tabs.close_blocked",
        "This workspace has active worktree creation or pending remote cleanup and cannot be closed yet.",
    ),
    (
        "tabs.remote_profile_missing",
        "The associated remote device profile no longer exists.",
    ),
    (
        "tabs.quit_blocked",
        "Cannot quit yet: {worktrees} worktree creation(s) and {remote} pending remote cleanup(s) ({workspaces}).",
    ),
    ("topbar.menu.compact", "Compact context"),
    ("topbar.menu.retry", "Retry"),
    ("topbar.menu.confirm_retry", "Confirm retry"),
    ("topbar.menu.retrying", "Retrying…"),
    ("topbar.menu.edit_last_query", "Edit last message"),
    ("topbar.menu.quote_selection", "Quote selection"),
    ("topbar.menu.copy_reply", "Copy reply"),
    ("topbar.menu.export_markdown", "Export Markdown"),
    ("topbar.menu.like", "Like"),
    ("topbar.menu.liked", "Liked"),
    ("topbar.menu.dislike", "Dislike"),
    ("topbar.menu.disliked", "Disliked"),
    ("topbar.menu.restart_session", "Restart session"),
    ("topbar.menu.confirm_restart", "Confirm restart"),
    ("topbar.menu.restarting", "Restarting…"),
    ("topbar.menu.fork", "Fork"),
    ("topbar.menu.forking", "Forking…"),
    ("topbar.menu.fork_worktree", "Fork to worktree"),
    ("topbar.menu.pin", "Pin"),
    ("topbar.menu.unpin", "Unpin"),
    ("topbar.menu.mark_read", "Mark read"),
    ("topbar.menu.mark_unread", "Mark unread"),
    ("topbar.menu.archive", "Archive"),
    ("topbar.menu.unarchive", "Unarchive"),
    ("topbar.menu.rename", "Rename"),
    ("topbar.menu.delete", "Delete"),
    ("topbar.menu.deleting", "Deleting…"),
    ("modal.common.refresh", "Refresh"),
    ("modal.common.refreshing", "Refreshing…"),
    ("modal.common.loading", "Loading…"),
    ("modal.common.reading", "Reading…"),
    ("modal.common.reading_short", "Loading…"),
    ("modal.common.processing", "Processing…"),
    ("modal.common.saving", "Saving…"),
    ("modal.common.save_changes", "Save changes"),
    ("modal.common.enabled", "Enabled"),
    ("modal.common.disabled", "Disabled"),
    ("modal.common.confirm_delete", "Confirm delete"),
    ("modal.common.open", "Open"),
    ("modal.common.edit", "Edit"),
    ("modal.common.view", "View"),
    ("modal.common.current", "Current"),
    ("modal.common.selected", "Selected"),
    ("modal.common.select", "Select"),
    ("modal.common.clear", "Clear"),
    ("modal.common.apply", "Apply"),
    ("modal.common.applying", "Applying…"),
    ("modal.common.yes", "Yes"),
    ("modal.common.no", "No"),
    ("modal.common.none", "None"),
    ("modal.common.dismiss_close", "Close"),
    ("modal.common.notice_prefix", "Notice: {warning}"),
    ("modal.common.scope_label", "Scope: {scope}"),
    ("modal.common.open_session", "Open session"),
    ("modal.common.name", "Name"),
    ("modal.common.description", "Description"),
    ("modal.common.project", "Project"),
    ("modal.common.global", "Global"),
    ("modal.deletion.loading", "Checking permanent deletion…"),
    (
        "modal.deletion.heading",
        "Permanent deletion preview · {title}",
    ),
    ("modal.deletion.blocked", "Cannot delete: {label}"),
    (
        "modal.deletion.incomplete",
        "Previous deletion was incomplete and will continue.",
    ),
    ("modal.deletion.completed", "Deletion completed."),
    (
        "modal.deletion.summary",
        "{sessions} session(s) ({forks} fork(s)) · {files} file(s) deleted · {retained} attachment ref(s) retained",
    ),
    ("modal.deletion.fork_row", "Fork · {title} · {id}"),
    (
        "modal.deletion.retained_row",
        "Retained attachment · {name} (referenced by {referrers})",
    ),
    ("modal.deletion.recheck", "Recheck"),
    ("modal.deletion.confirm", "Delete permanently"),
    ("modal.resources.title", "Plugins & MCP"),
    ("modal.resources.mcp_heading", "MCP servers · {count}"),
    (
        "modal.resources.mcp_empty",
        "No MCP servers found in this workspace.",
    ),
    ("modal.resources.unknown_transport", "Unknown transport"),
    ("modal.resources.mcp_tools", "{transport} · {count} tool(s)"),
    ("modal.resources.failure_kind", "Failure kind: {kind}"),
    (
        "modal.resources.plugins_heading",
        "Plugins · {enabled} / {total}",
    ),
    (
        "modal.resources.plugins_empty",
        "No plugins found in this workspace.",
    ),
    ("modal.resources.skill_count", "Skills {count}"),
    ("modal.resources.subagent_count", "Subagents {count}"),
    (
        "modal.resources.plugin_conflict",
        "Conflicting plugin with the same name",
    ),
    (
        "modal.resources.skills_heading",
        "Skills · {enabled} / {total}",
    ),
    (
        "modal.resources.skills_empty",
        "No skills found in this workspace.",
    ),
    ("modal.resources.from_plugin", "From plugin {plugin}"),
    ("modal.resources.refresh_status", "Refresh status"),
    ("modal.resources.connect_mcp", "Connect MCP"),
    ("modal.usage.loading", "Loading usage…"),
    ("modal.usage.models", "Models"),
    ("modal.usage.tools", "Tools"),
    (
        "modal.provider.configured_heading",
        "Configured providers · {count}",
    ),
    ("modal.provider.loading", "Loading providers…"),
    (
        "modal.provider.empty",
        "No providers configured yet. Add one from the built-in templates below.",
    ),
    ("modal.provider.no_models", "No models configured"),
    ("modal.provider.more_models", "{joined} ({count} total)"),
    ("modal.provider.set_default", "Set default"),
    ("modal.provider.testing", "Testing…"),
    ("modal.provider.test", "Test"),
    (
        "modal.provider.test_tooltip",
        "Send a 1-token probe to this provider's first model",
    ),
    ("modal.provider.update_key", "Update key"),
    ("modal.provider.template_label", "Template: {template}"),
    (
        "modal.provider.api_key_note",
        "API Key (passed only via stdin to the provider CLI, never in argv)",
    ),
    (
        "modal.provider.template_meta",
        "{id} · {protocol} · {count} model(s)",
    ),
    ("modal.provider.key_page", " · Keys: {url}"),
    (
        "modal.provider.selected_template",
        "Selected template: {name}",
    ),
    ("modal.provider.add_template", "Add selected template"),
    ("modal.provider.default_url", "Default URL: {url}"),
    (
        "modal.provider.templates_heading",
        "Built-in templates · {count}",
    ),
    ("modal.provider.template_models", "{id} · {count} model(s)"),
    ("modal.context.title", "Context"),
    (
        "modal.context.empty",
        "No context usage data for this session yet.",
    ),
    ("modal.context.cache_hit_rate", "Cache hit rate"),
    ("modal.account.title", "NIBI Account"),
    (
        "modal.account.credentials_found",
        "Encrypted NIBI credentials were found on this device. Click Sign in to refresh profile and membership status.",
    ),
    (
        "modal.account.not_signed_in",
        "Not signed in to a NIBI account.",
    ),
    ("modal.account.device_login", "Device code sign-in"),
    (
        "modal.account.device_instructions",
        "Open this link in your browser and enter the device code:",
    ),
    ("modal.account.copy_code", "Copy code"),
    ("modal.account.copied_code", "Device code copied."),
    ("modal.account.open_browser", "Open browser"),
    ("modal.account.copy_link", "Copy link"),
    ("modal.account.copied_link", "Sign-in link copied."),
    ("modal.account.cancel_login", "Cancel sign-in"),
    ("modal.account.requesting_code", "Requesting device code…"),
    ("modal.account.relogin", "Sign in again"),
    ("modal.account.sign_in", "Sign in to NIBI"),
    ("modal.account.signing_out", "Signing out…"),
    ("modal.account.sign_out", "Sign out"),
    ("modal.subagents.title", "Subagents"),
    ("modal.subagents.return_prev", "Back to previous session"),
    (
        "modal.subagents.viewing_subagent",
        "Viewing a subagent session",
    ),
    (
        "modal.subagents.open_session_first",
        "Open a session first to view its subagents.",
    ),
    ("modal.subagents.loading", "Loading subagents…"),
    ("modal.subagents.empty", "No subagents in this session yet."),
    ("modal.subagents.running_heading", "Running · {count}"),
    ("modal.subagents.running_empty", "No running subagents."),
    ("modal.subagents.started_at", "Started {time}"),
    (
        "modal.subagents.finished_heading",
        "Finished · {shown}/{total}",
    ),
    ("modal.subagents.finished_empty", "No finished subagents."),
    ("modal.subagents.ended_at", "Ended {time}"),
    ("modal.subagents.load_more", "Load more finished"),
    (
        "modal.attachments.empty",
        "No user attachments in this session yet.",
    ),
    ("modal.attachments.preview", "Preview"),
    ("modal.attachments.loading", "Loading attachment…"),
    ("modal.attachments.heading", "Attachments · {count}"),
    ("modal.debug.title", "Diagnostics"),
    ("modal.debug.loading", "Loading diagnostics…"),
    ("modal.debug.request_rounds", "Request rounds"),
    ("modal.debug.avg_cache_hit", "Avg cache hit"),
    ("modal.debug.input_tokens", "Input tokens"),
    ("modal.debug.cache_read_tokens", "Cache read tokens"),
    (
        "modal.debug.lifecycle_none",
        "No lifecycle notification received",
    ),
    ("modal.debug.lifecycle_heading", "Session lifecycle"),
    (
        "modal.debug.telemetry_heading",
        "Telemetry notices · {count}",
    ),
    ("modal.debug.telemetry_empty", "No telemetry notices yet."),
    ("modal.debug.rounds_heading", "Rounds · {count}"),
    ("modal.debug.rounds_empty", "No round records yet."),
    ("modal.debug.tok_in", "In {val}"),
    ("modal.debug.tok_out", "Out {val}"),
    ("modal.debug.tok_total", "Total {val}"),
    ("modal.debug.tok_reasoning", "Think {val}"),
    ("modal.debug.tok_cache_read", "Cache R {val}"),
    ("modal.debug.tok_cache_write", "Cache W {val}"),
    ("modal.debug.tok_hit", "Hit {val}"),
    ("modal.debug.network_heading", "Network events · {count}"),
    ("modal.debug.network_empty", "No model request events yet."),
    ("modal.debug.net_model", "Model {model}"),
    ("modal.debug.net_transport", "Transport {transport}"),
    ("modal.debug.net_attempt", "Attempt {attempt}"),
    ("modal.debug.net_duration", "Duration {val}"),
    ("modal.debug.net_retry_delay", "Retry delay {val}"),
    ("modal.debug.net_timeout", "Timeout {val}"),
    ("modal.debug.net_retryable", "Retryable {val}"),
    ("modal.debug.net_source", "Source {source}"),
    ("modal.debug.net_reason", "Reason: {reason}"),
    ("modal.debug.req_header", "Req {key}: {value}"),
    ("modal.debug.resp_header", "Res {key}: {value}"),
    (
        "modal.debug.header_counts",
        "Req headers {req} · Res headers {res}",
    ),
    ("modal.debug.mcp_procs_heading", "MCP processes · {count}"),
    (
        "modal.debug.mcp_procs_empty",
        "No running MCP child processes.",
    ),
    ("modal.debug.crash_dumps_heading", "Crash dumps · {count}"),
    ("modal.debug.crash_dumps_empty", "No local crash dumps."),
    ("modal.debug.trajectory", "Model trajectory"),
    ("modal.debug.resource_manager", "Resources"),
    ("modal.debug.feedback", "Feedback"),
    ("modal.debug.export_logs", "Export logs"),
    ("modal.storage.title", "Storage cleanup"),
    ("modal.storage.title_with_size", "Storage cleanup · {size}"),
    ("modal.storage.measuring", "Measuring storage usage…"),
    ("modal.storage.measure_busy", "Measuring…"),
    ("modal.storage.remeasure", "Re-measure"),
    (
        "modal.storage.result_summary",
        "Freed {freed} · Deleted {sessions} session(s) · Cleaned {dirs} dir(s)",
    ),
    ("modal.storage.retained", "Retained: {items}"),
    ("modal.storage.failed", "Failed: {items}"),
    (
        "modal.storage.sessions_heading",
        "Session storage · {count}",
    ),
    (
        "modal.storage.sessions_empty",
        "No cleanable session storage found.",
    ),
    ("modal.storage.running_locked", "Running, cannot clean"),
    ("modal.storage.memory_heading", "Workspace memory · {count}"),
    (
        "modal.storage.memory_empty",
        "No cleanable workspace memory files found.",
    ),
    ("modal.storage.purging", "Purging selected data…"),
    (
        "modal.storage.confirm_prompt",
        "Permanently delete {count} selected item(s) ({size})? This cannot be undone.",
    ),
    ("modal.storage.confirm_purge", "Confirm cleanup"),
    (
        "modal.storage.purge_selected",
        "Clean selected ({count} · {size})",
    ),
    (
        "modal.storage.retention_note",
        "Running or referenced sessions are kept by the kernel; cleanup cannot be undone.",
    ),
    ("modal.plans.loading", "Loading plan history…"),
    (
        "modal.plans.empty",
        "No completed plans in this session yet.",
    ),
    (
        "modal.plans.row_meta",
        "Plan {index} · {status} · {lines} line(s)",
    ),
    ("modal.plans.heading", "Plan history · {count}"),
    ("modal.plans.body", "Plan body"),
    ("modal.workflows.title", "Workflows"),
    ("modal.workflows.dir", "Dir: {dir}"),
    ("modal.workflows.saved_heading", "Saved workflows · {count}"),
    (
        "modal.workflows.saved_empty",
        "No saved workflows in this scope yet.",
    ),
    ("modal.workflows.details", "Details"),
    ("modal.workflows.no_desc", "(no description)"),
    ("modal.workflows.when", "When: {when}"),
    ("modal.workflows.run", "Run"),
    (
        "modal.workflows.detail_loading",
        "Loading workflow details…",
    ),
    ("modal.workflows.when_to_use", "When to use"),
    ("modal.workflows.args_json", "Arguments schema (JSON)"),
    ("modal.workflows.required", "required"),
    ("modal.workflows.has_default", "has default"),
    ("modal.workflows.arg_line", "Arg · {parts}"),
    ("modal.workflows.script", "Script"),
    (
        "modal.workflows.confirm_delete_prompt",
        "Delete this workflow? This cannot be undone.",
    ),
    ("modal.workflows.move_to_project", "Move to current project"),
    ("modal.workflows.run_title", "Run · {name}"),
    ("modal.workflows.run_on", "Run in"),
    (
        "modal.workflows.run_in_new_session",
        "Will run in a new session in the current workspace.",
    ),
    (
        "modal.workflows.no_args",
        "This workflow declares no arguments.",
    ),
    ("modal.workflows.launching", "Starting…"),
    ("modal.workflows.launch", "Start workflow"),
    ("modal.workflows.invalid_heading", "Invalid · {count}"),
    (
        "modal.workflows.runs_truncated",
        "Run history · {count} (showing latest {shown})",
    ),
    ("modal.workflows.runs_heading", "Run history · {count}"),
    (
        "modal.workflows.runs_empty",
        "No run records in this scope yet.",
    ),
    ("modal.workflows.artifacts_count", "{count} artifact(s)"),
    (
        "modal.workflows.pending_questions",
        "{count} pending question(s)",
    ),
    ("modal.workflows.waiting_holes", "{count} open hole(s)"),
    ("modal.workflows.resuming", "Resuming…"),
    ("modal.workflows.resume", "Resume"),
    ("modal.workflows.hide_save", "Hide save"),
    ("modal.workflows.hide_debug", "Hide debug"),
    ("modal.workflows.debug", "Debug"),
    ("modal.workflows.hide_config", "Hide config"),
    ("modal.workflows.config", "Config"),
    ("modal.workflows.hide_artifacts", "Hide artifacts"),
    ("modal.workflows.artifacts", "Artifacts"),
    ("modal.workflows.hide_steps", "Hide steps"),
    ("modal.workflows.steps", "Script steps"),
    ("modal.workflows.hide_events", "Hide events"),
    ("modal.workflows.view_events", "View events"),
    ("modal.workflows.save_as_title", "Save as workflow"),
    ("modal.workflows.overwrite_save", "Overwrite & save"),
    ("modal.workflows.configure_run", "Configure workflow run"),
    (
        "modal.workflows.subagent_model_label",
        "Subagent model (provider/model[$level], empty = session model)",
    ),
    (
        "modal.workflows.concurrency_label",
        "Concurrency limit (empty = default)",
    ),
    (
        "modal.workflows.artifacts_loading",
        "Loading run artifacts…",
    ),
    (
        "modal.workflows.artifacts_empty",
        "No user-facing artifacts in this run yet.",
    ),
    ("modal.workflows.hide_preview", "Hide preview"),
    ("modal.workflows.preview_content", "Preview"),
    (
        "modal.workflows.artifact_content_loading",
        "Loading artifact content…",
    ),
    ("modal.workflows.hide_board", "Hide board"),
    ("modal.workflows.view_board", "View board"),
    ("modal.workflows.board_loading", "Loading board data…"),
    (
        "modal.workflows.artifacts_heading",
        "Run artifacts · {count}",
    ),
    ("modal.workflows.events_loading", "Loading run events…"),
    (
        "modal.workflows.events_empty",
        "No event logs for this run yet.",
    ),
    ("modal.workflows.load_more_events", "Load more events"),
    ("modal.workflows.events_heading", "Run events · {count}"),
    ("modal.workflows.steps_loading", "Loading script steps…"),
    (
        "modal.workflows.steps_empty",
        "No script step records for this run (or unsupported by current kernel).",
    ),
    (
        "modal.workflows.steps_truncated",
        "Step list too long; showing first 2000 entries.",
    ),
    ("modal.workflows.step_args", "Args: {args}"),
    ("modal.workflows.step_summary", "Summary: {summary}"),
    ("modal.workflows.hide_node_body", "Hide body"),
    ("modal.workflows.view_node_body", "View body"),
    ("modal.workflows.node_body_loading", "Loading node body…"),
    ("modal.workflows.steps_heading", "Script steps · {count}"),
    ("modal.projects.title", "Projects & groups"),
    ("modal.projects.section", "Projects (multi-root workspaces)"),
    ("modal.projects.add_current", "Add current workspace"),
    ("modal.projects.new_project", "New project"),
    ("modal.projects.name_label", "Project name"),
    (
        "modal.projects.roots_label",
        "Root directories (one per line, first is primary)",
    ),
    ("modal.projects.save_project", "Save project"),
    (
        "modal.projects.empty",
        "No projects yet. Add the current workspace or create a multi-root project.",
    ),
    ("modal.projects.roots_count", "{count} root(s)"),
    ("modal.projects.no_roots", "(no root directories)"),
    (
        "modal.projects.groups_section",
        "Groups (drag tasks or groups to reorder)",
    ),
    ("modal.projects.new_group", "New group"),
    ("modal.projects.group_name_label", "Group name"),
    ("modal.projects.group_color", "Color: {color}"),
    ("modal.projects.save_group", "Save group"),
    ("modal.projects.group_drag", "Group: {title}"),
    ("modal.projects.rename_short", "Edit"),
    ("modal.projects.ungroup", "Ungroup"),
    (
        "modal.projects.group_empty",
        "(empty group — drag tasks here)",
    ),
    ("modal.projects.task_drag", "Task: {title}"),
    ("modal.projects.remove_from_group", "Remove"),
    (
        "modal.projects.groups_empty",
        "No groups yet. Create one to drag sessions into it or use Move to group.",
    ),
    (
        "modal.projects.ungrouped_heading",
        "Ungrouped tasks ({count})",
    ),
    (
        "modal.projects.ungrouped_empty",
        "(no ungrouped tasks — drag tasks here to ungroup)",
    ),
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
        assert_eq!(t(Locale::JaJp, "settings.title"), "設定");
        assert_eq!(t(Locale::KoKr, "topbar.share"), "공유");
        // 未翻译的长尾键回退至 EN_US，再回退键名本身。
        assert_eq!(
            t(Locale::JaJp, "settings.data_base_dir.save"),
            t(Locale::EnUs, "settings.data_base_dir.save")
        );
        assert_eq!(t(Locale::ZhCn, "missing.key"), "missing.key");
        assert_eq!(t(Locale::TrTr, "missing.key"), "missing.key");
        assert_eq!(
            format(Locale::EnUs, "settings.ui_font_size", &[("size", "16")]),
            "UI font size: 16 px"
        );
        assert_eq!(
            format(Locale::ZhCn, "topbar.theme_tooltip", &[("theme", "石膏灰")]),
            "切换主题：石膏灰"
        );
        assert_eq!(
            format(Locale::EnUs, "settings.ui_font_size", &[]),
            "UI font size: {size} px"
        );
        for locale in Locale::ALL {
            assert!(has_key(locale, "settings.title"));
            assert!(has_key(locale, "chat.workingPhase.thinking"));
            assert!(has_key(locale, "composer.send"));
            assert!(has_key(locale, "welcome.greeting"));
            assert!(!has_key(locale, "missing.key"));
            assert!(extra_locales::is_initialized(locale));
        }
    }

    #[test]
    fn native_names_and_zh_or_en_fallback_match_contract() {
        assert_eq!(Locale::ALL.len(), 10);
        assert_eq!(LocalePreference::ALL.len(), 11);
        assert_eq!(Locale::ZhCn.native_name(), "中文简体");
        assert_eq!(Locale::EnUs.native_name(), "English");
        assert_eq!(Locale::JaJp.native_name(), "日本語");
        assert_eq!(Locale::KoKr.native_name(), "한국어");
        assert_eq!(Locale::EsEs.native_name(), "Español");
        assert_eq!(Locale::PtBr.native_name(), "Português (Brasil)");
        assert_eq!(Locale::RuRu.native_name(), "Русский");
        assert_eq!(Locale::IdId.native_name(), "Bahasa Indonesia");
        assert_eq!(Locale::HiIn.native_name(), "हिन्दी");
        assert_eq!(Locale::TrTr.native_name(), "Türkçe");
        assert_eq!(to_zh_or_en_locale(Locale::ZhCn), Locale::ZhCn);
        for locale in Locale::ALL {
            assert_eq!(Locale::from_key(locale.key()), Some(locale));
            if locale != Locale::ZhCn {
                assert_eq!(to_zh_or_en_locale(locale), Locale::EnUs);
            }
        }
        assert_eq!(
            LocalePreference::System.native_label(Locale::JaJp),
            "システムデフォルト"
        );
        assert_eq!(LocalePreference::JaJp.native_label(Locale::ZhCn), "日本語");
        assert_eq!(LocalePreference::JaJp.legacy_key(), "en-US");
        assert_eq!(LocalePreference::ZhCn.legacy_key(), "zh-CN");
        assert_eq!(LocalePreference::System.legacy_key(), "system");
    }

    #[test]
    fn locale_preferences_cycle_and_resolve() {
        for pref in LocalePreference::ALL {
            assert_eq!(LocalePreference::from_key(pref.key()), Some(pref));
        }
        assert_eq!(
            LocalePreference::from_key("ja-JP"),
            Some(LocalePreference::JaJp)
        );
        assert_eq!(LocalePreference::from_key("pt-PT"), None);
        let mut cursor = LocalePreference::System;
        let mut visited = Vec::new();
        for _ in 0..LocalePreference::ALL.len() {
            visited.push(cursor);
            cursor = cursor.next();
        }
        assert_eq!(cursor, LocalePreference::System);
        assert_eq!(visited.as_slice(), LocalePreference::ALL.as_slice());
        assert_eq!(LocalePreference::System.resolve(Locale::KoKr), Locale::KoKr);
        assert_eq!(LocalePreference::ZhCn.resolve(Locale::EnUs), Locale::ZhCn);

        for (tag, expected) in [
            (Some("zh_CN"), Locale::ZhCn),
            (Some("zh-Hant-TW"), Locale::ZhCn),
            (Some("en-GB"), Locale::EnUs),
            (Some("ja-JP"), Locale::JaJp),
            (Some("ko_KR"), Locale::KoKr),
            (Some("es-MX"), Locale::EsEs),
            (Some("pt"), Locale::PtBr),
            (Some("pt-BR"), Locale::PtBr),
            (Some("pt-Latn-BR"), Locale::PtBr),
            (Some("pt-PT"), Locale::EnUs),
            (Some("ru-RU"), Locale::RuRu),
            (Some("id-ID"), Locale::IdId),
            (Some("in-ID"), Locale::IdId),
            (Some("hi-IN"), Locale::HiIn),
            (Some("tr-TR"), Locale::TrTr),
            (Some("fr-FR"), Locale::EnUs),
            (None, Locale::EnUs),
        ] {
            assert_eq!(
                resolve_locale_from_language_tag(tag),
                expected,
                "tag={tag:?}"
            );
        }
    }
}
