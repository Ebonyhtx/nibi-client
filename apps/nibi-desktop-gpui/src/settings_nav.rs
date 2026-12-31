//! 设置导航、搜索索引与分区/条目跳转纯逻辑（W2-02）。
//!
//! 对齐旧桌面 `settingsNavigation.ts` / `settingsPageConfig.ts` / `settingsSearchIndex.ts`：
//! 20 个可见分区按 5 组呈现；搜索覆盖分区入口与已迁入的设置行，按命中位置打分并截断 20 条。

use crate::i18n::{Locale, t};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SettingsSection {
    General,
    Appearance,
    Shortcuts,
    ModelProvider,
    Personalization,
    AgentBehavior,
    Memory,
    Subagents,
    Plugin,
    Mcp,
    Skill,
    Commands,
    Hooks,
    Browser,
    ComputerUse,
    RemoteDevices,
    Usage,
    Projects,
    Archives,
    DataSync,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsSectionGroup {
    Basics,
    AgentCapabilities,
    Extensions,
    Environment,
    DataAndStats,
}

impl SettingsSectionGroup {
    pub const ALL: [Self; 5] = [
        Self::Basics,
        Self::AgentCapabilities,
        Self::Extensions,
        Self::Environment,
        Self::DataAndStats,
    ];

    pub const fn title_key(self) -> &'static str {
        match self {
            Self::Basics => "settings.sidebar.group.basics",
            Self::AgentCapabilities => "settings.sidebar.group.agentCapabilities",
            Self::Extensions => "settings.sidebar.group.extensions",
            Self::Environment => "settings.sidebar.group.environment",
            Self::DataAndStats => "settings.sidebar.group.dataAndStats",
        }
    }

    pub fn title(self, locale: Locale) -> &'static str {
        t(locale, self.title_key())
    }
}

impl SettingsSection {
    pub const ALL: [Self; 20] = [
        Self::General,
        Self::Appearance,
        Self::Shortcuts,
        Self::ModelProvider,
        Self::Personalization,
        Self::AgentBehavior,
        Self::Memory,
        Self::Subagents,
        Self::Plugin,
        Self::Mcp,
        Self::Skill,
        Self::Commands,
        Self::Hooks,
        Self::Browser,
        Self::ComputerUse,
        Self::RemoteDevices,
        Self::Usage,
        Self::Projects,
        Self::Archives,
        Self::DataSync,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Appearance => "appearance",
            Self::Shortcuts => "shortcuts",
            Self::ModelProvider => "modelProvider",
            Self::Personalization => "personalization",
            Self::AgentBehavior => "agentBehavior",
            Self::Memory => "memory",
            Self::Subagents => "subagents",
            Self::Plugin => "plugin",
            Self::Mcp => "mcp",
            Self::Skill => "skill",
            Self::Commands => "commands",
            Self::Hooks => "hooks",
            Self::Browser => "browser",
            Self::ComputerUse => "computerUse",
            Self::RemoteDevices => "remoteDevices",
            Self::Usage => "usage",
            Self::Projects => "projects",
            Self::Archives => "archives",
            Self::DataSync => "dataSync",
        }
    }

    /// 读取持久化分区 ID；兼容旧值（`plugins` → `plugin`、`skills` → `skill`、
    /// `codePreview` → `appearance`），未知值返回 `None`。
    pub fn from_id(value: &str) -> Option<Self> {
        match value.trim() {
            "general" => Some(Self::General),
            "appearance" | "codePreview" => Some(Self::Appearance),
            "shortcuts" => Some(Self::Shortcuts),
            "modelProvider" => Some(Self::ModelProvider),
            "personalization" => Some(Self::Personalization),
            "agentBehavior" => Some(Self::AgentBehavior),
            "memory" => Some(Self::Memory),
            "subagents" => Some(Self::Subagents),
            "plugin" | "plugins" => Some(Self::Plugin),
            "mcp" => Some(Self::Mcp),
            "skill" | "skills" => Some(Self::Skill),
            "commands" => Some(Self::Commands),
            "hooks" => Some(Self::Hooks),
            "browser" => Some(Self::Browser),
            "computerUse" => Some(Self::ComputerUse),
            "remoteDevices" => Some(Self::RemoteDevices),
            "usage" => Some(Self::Usage),
            "projects" => Some(Self::Projects),
            "archives" => Some(Self::Archives),
            "dataSync" => Some(Self::DataSync),
            _ => None,
        }
    }

    /// 解析分区意图并回退；隐藏/未知分区回落到 `fallback`。
    pub fn resolve(value: &str, fallback: Self) -> Self {
        Self::from_id(value).unwrap_or(fallback)
    }

    pub const fn title_key(self) -> &'static str {
        match self {
            Self::General => "settings.systemTitle",
            Self::Appearance => "settings.appearanceTitle",
            Self::Shortcuts => "settings.shortcuts.title",
            Self::ModelProvider => "settings.modelProviderTitle",
            Self::Personalization => "settings.personalization.title",
            Self::AgentBehavior => "settings.agentBehavior.title",
            Self::Memory => "settings.memoryTitle",
            Self::Subagents => "settings.subagents.title",
            Self::Plugin => "settings.plugins.title",
            Self::Mcp => "settings.mcpTitle",
            Self::Skill => "settings.skills.title",
            Self::Commands => "settings.commands.title",
            Self::Hooks => "settings.hooks.title",
            Self::Browser => "settings.browser.title",
            Self::ComputerUse => "settings.computerUse.title",
            Self::RemoteDevices => "settings.remoteDevicesTitle",
            Self::Usage => "settings.usageTitle",
            Self::Projects => "settings.projects.title",
            Self::Archives => "archives.nav",
            Self::DataSync => "settings.dataSync.title",
        }
    }

    pub fn title(self, locale: Locale) -> &'static str {
        t(locale, self.title_key())
    }

    pub const fn group(self) -> SettingsSectionGroup {
        match self {
            Self::General | Self::Appearance | Self::Shortcuts => SettingsSectionGroup::Basics,
            Self::ModelProvider
            | Self::Personalization
            | Self::AgentBehavior
            | Self::Memory
            | Self::Subagents => SettingsSectionGroup::AgentCapabilities,
            Self::Plugin | Self::Mcp | Self::Skill | Self::Commands | Self::Hooks => {
                SettingsSectionGroup::Extensions
            }
            Self::Browser | Self::ComputerUse | Self::RemoteDevices => {
                SettingsSectionGroup::Environment
            }
            Self::Usage | Self::Projects | Self::Archives | Self::DataSync => {
                SettingsSectionGroup::DataAndStats
            }
        }
    }

    pub fn sections_in_group(group: SettingsSectionGroup) -> impl Iterator<Item = SettingsSection> {
        Self::ALL
            .into_iter()
            .filter(move |section| section.group() == group)
    }

    /// 分区级搜索关键词（中英双语，旧配置原样迁入）。
    pub const fn search_keywords(self) -> &'static [&'static str] {
        match self {
            Self::General => &["通用", "常规", "偏好", "general", "preferences"],
            Self::Appearance => &["外观", "显示", "appearance", "display", "theme", "font"],
            Self::Shortcuts => &["快捷键", "键盘", "shortcut", "keyboard", "keybinding"],
            Self::ModelProvider => &[
                "模型",
                "提供商",
                "连接",
                "密钥",
                "model",
                "provider",
                "api key",
            ],
            Self::Personalization => &[
                "个性化",
                "提示词",
                "instructions",
                "agents md",
                "personalization",
            ],
            Self::AgentBehavior => &["行为", "工具", "交互", "behavior", "tools", "interaction"],
            Self::Memory => &["记忆", "memory"],
            Self::Subagents => &["子代理", "子智能体", "subagent", "agent"],
            Self::Plugin => &["插件", "扩展", "plugin", "extension"],
            Self::Mcp => &["服务器", "工具", "mcp", "server", "tool"],
            Self::Skill => &["技能", "skill"],
            Self::Commands => &["命令", "斜杠", "command", "slash"],
            Self::Hooks => &["钩子", "脚本", "hook", "script"],
            Self::Browser => &["浏览器", "网页", "browser", "web"],
            Self::ComputerUse => &["电脑控制", "屏幕", "computer use", "cua", "screen"],
            Self::RemoteDevices => &["远程", "设备", "连接", "remote", "device", "connection"],
            Self::Usage => &["使用统计", "用量", "令牌", "usage", "token"],
            Self::Projects => &["项目", "项目管理", "project", "project management"],
            Self::Archives => &["归档", "自动归档", "archive", "auto archive"],
            Self::DataSync => &["同步", "设备", "sync", "device"],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsVisibility {
    All,
    Desktop,
    MacDesktop,
    WindowsDesktop,
    WindowsOrLinuxDesktop,
    NotWindowsDesktop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingsPlatform {
    pub desktop: bool,
    pub mac: bool,
    pub windows: bool,
    pub linux: bool,
}

impl SettingsPlatform {
    pub fn current() -> Self {
        Self {
            desktop: true,
            mac: cfg!(target_os = "macos"),
            windows: cfg!(target_os = "windows"),
            linux: cfg!(all(unix, not(target_os = "macos"))),
        }
    }

    fn visible(self, visibility: SettingsVisibility) -> bool {
        match visibility {
            SettingsVisibility::All => true,
            SettingsVisibility::Desktop => self.desktop,
            SettingsVisibility::MacDesktop => self.mac,
            SettingsVisibility::WindowsDesktop => self.windows,
            SettingsVisibility::WindowsOrLinuxDesktop => self.windows || self.linux,
            SettingsVisibility::NotWindowsDesktop => !self.windows,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingsSearchItemDef {
    pub id: &'static str,
    pub title_key: &'static str,
    pub keywords: &'static [&'static str],
    pub target_id: &'static str,
    pub visibility: SettingsVisibility,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsSearchEntry {
    pub id: String,
    pub section: SettingsSection,
    pub title: String,
    pub section_title: String,
    pub keywords: Vec<String>,
    pub target_id: String,
    pub is_section: bool,
}

pub const SETTINGS_SEARCH_RESULT_LIMIT: usize = 20;

const GENERAL_ITEMS: &[SettingsSearchItemDef] = &[
    SettingsSearchItemDef {
        id: "locale",
        title_key: "settings.locale",
        keywords: &["界面语言", "语言", "language", "locale"],
        target_id: "general.locale",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "integratedTerminalShell",
        title_key: "settings.integratedTerminalShell",
        keywords: &["集成终端", "shell", "integrated terminal shell"],
        target_id: "general.integratedTerminalShell",
        visibility: SettingsVisibility::WindowsDesktop,
    },
    SettingsSearchItemDef {
        id: "terminalFontFamily",
        title_key: "settings.terminal_font",
        keywords: &["终端字体", "字体", "terminal font", "font"],
        target_id: "general.terminalFontFamily",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "httpProxyFollowSystem",
        title_key: "settings.httpProxyFollowSystem",
        keywords: &[
            "跟随系统代理",
            "系统代理",
            "proxy",
            "system proxy",
            "follow system proxy",
        ],
        target_id: "general.httpProxyFollowSystem",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "httpProxy",
        title_key: "settings.httpProxy",
        keywords: &["网络", "代理", "proxy", "http proxy"],
        target_id: "general.httpProxy",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "httpProxyNoProxy",
        title_key: "settings.httpProxyNoProxy",
        keywords: &[
            "不使用代理",
            "代理例外",
            "no proxy",
            "proxy bypass",
            "bypass",
        ],
        target_id: "general.httpProxyNoProxy",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "httpProxyCaCertPath",
        title_key: "settings.httpProxyCaCertPath",
        keywords: &["自定义证书", "证书", "certificate", "ca certificate", "ca"],
        target_id: "general.httpProxyCaCertPath",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "desktopChromiumHardwareAcceleration",
        title_key: "settings.desktopChromiumHardwareAcceleration",
        keywords: &[
            "硬件加速",
            "chrome 硬件加速",
            "hardware acceleration",
            "chromium",
        ],
        target_id: "general.desktopChromiumHardwareAcceleration",
        visibility: SettingsVisibility::Desktop,
    },
    SettingsSearchItemDef {
        id: "updates",
        title_key: "settings.receivePreviewUpdates",
        keywords: &["更新", "预览版", "update", "preview", "preview updates"],
        target_id: "general.updates",
        visibility: SettingsVisibility::Desktop,
    },
    SettingsSearchItemDef {
        id: "autoDownloadUpdates",
        title_key: "settings.autoDownloadAndInstallUpdates",
        keywords: &["自动下载", "自动更新", "auto download", "auto update"],
        target_id: "general.autoDownloadUpdates",
        visibility: SettingsVisibility::Desktop,
    },
    SettingsSearchItemDef {
        id: "notification",
        title_key: "settings.notification",
        keywords: &["通知", "任务通知", "notification", "notifications"],
        target_id: "general.notification",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "notificationSound",
        title_key: "settings.notificationSound",
        keywords: &["通知声音", "提示音", "声音", "notification sound", "sound"],
        target_id: "general.notificationSound",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "closeToTray",
        title_key: "settings.closeToTrayOnWindows",
        keywords: &[
            "关闭到托盘",
            "最小化到托盘",
            "托盘",
            "close to tray",
            "tray",
        ],
        target_id: "general.closeToTray",
        visibility: SettingsVisibility::WindowsOrLinuxDesktop,
    },
    SettingsSearchItemDef {
        id: "keepAwake",
        title_key: "settings.keepAwakeWhileRunning",
        keywords: &[
            "保持唤醒",
            "保持电脑运行",
            "唤醒",
            "keep awake",
            "keep computer running",
            "awake",
        ],
        target_id: "general.keepAwake",
        visibility: SettingsVisibility::Desktop,
    },
    SettingsSearchItemDef {
        id: "dataBaseDir",
        title_key: "settings.dataBaseDir",
        keywords: &[
            "数据目录",
            "存储",
            "路径",
            "data directory",
            "storage",
            "path",
        ],
        target_id: "general.dataBaseDir",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "onboarding",
        title_key: "settings.onboarding",
        keywords: &["引导", "教程", "onboarding", "tutorial"],
        target_id: "general.onboarding",
        visibility: SettingsVisibility::All,
    },
];

const APPEARANCE_ITEMS: &[SettingsSearchItemDef] = &[
    SettingsSearchItemDef {
        id: "theme",
        title_key: "settings.themeMode",
        keywords: &["主题", "界面主题", "theme", "app theme"],
        target_id: "appearance.theme",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "uiFontSize",
        title_key: "settings.uiFontSize",
        keywords: &["界面字号", "字体大小", "font size"],
        target_id: "appearance.uiFontSize",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "codeFontSize",
        title_key: "settings.fontSize",
        keywords: &[
            "代码字号",
            "字号",
            "code font size",
            "code font",
            "font size",
        ],
        target_id: "appearance.codeFontSize",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "zoom",
        title_key: "settings.zoom_section",
        keywords: &["缩放", "窗口", "zoom", "window"],
        target_id: "appearance.zoom",
        visibility: SettingsVisibility::Desktop,
    },
];

const AGENT_BEHAVIOR_ITEMS: &[SettingsSearchItemDef] = &[
    SettingsSearchItemDef {
        id: "toolSearch",
        title_key: "settings.toolSearch",
        keywords: &["工具搜索", "工具", "tool search", "toolsearch", "tools"],
        target_id: "agentBehavior.toolSearch",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "nativeSearchEnhancements",
        title_key: "settings.nativeSearchEnhancements",
        keywords: &[
            "搜索增强",
            "增强搜索",
            "find",
            "grep",
            "native search",
            "search enhancement",
        ],
        target_id: "agentBehavior.nativeSearchEnhancements",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "replyLanguage",
        title_key: "settings.replyLanguage",
        keywords: &["回复语言", "语言", "reply language", "language"],
        target_id: "agentBehavior.replyLanguage",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "askUserQuestionAutoResolution",
        title_key: "settings.askUserQuestionAutoResolution",
        keywords: &[
            "提问",
            "自动继续",
            "ask user question",
            "auto resolution",
            "auto continue",
        ],
        target_id: "agentBehavior.askUserQuestionAutoResolution",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "dynamicWorkflows",
        title_key: "settings.dynamicWorkflow",
        keywords: &["动态工作流", "dynamic workflow", "workflow"],
        target_id: "agentBehavior.dynamicWorkflows",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "modelIoFullRetention",
        title_key: "settings.modelIoFullRetention",
        keywords: &["模型 io", "模型输入输出", "保留", "model io", "retention"],
        target_id: "agentBehavior.modelIoFullRetention",
        visibility: SettingsVisibility::All,
    },
];

const MEMORY_ITEMS: &[SettingsSearchItemDef] = &[SettingsSearchItemDef {
    id: "workspaceMemory",
    title_key: "settings.memory.workspaceMemory",
    keywords: &["工作区记忆", "记忆", "workspace memory", "memory"],
    target_id: "memory.workspaceMemory",
    visibility: SettingsVisibility::All,
}];

const ARCHIVE_ITEMS: &[SettingsSearchItemDef] = &[
    SettingsSearchItemDef {
        id: "taskAutoArchive",
        title_key: "settings.taskAutoArchive",
        keywords: &["旧会话", "自动归档", "old sessions", "auto archive"],
        target_id: "archives.taskAutoArchive",
        visibility: SettingsVisibility::All,
    },
    SettingsSearchItemDef {
        id: "taskAutoArchiveDays",
        title_key: "settings.taskAutoArchiveDays",
        keywords: &[
            "归档保留时长",
            "归档天数",
            "保留时长",
            "archive days",
            "retention",
        ],
        target_id: "archives.taskAutoArchiveDays",
        visibility: SettingsVisibility::All,
    },
];

const SECTION_ITEMS: &[(SettingsSection, &[SettingsSearchItemDef])] = &[
    (SettingsSection::General, GENERAL_ITEMS),
    (SettingsSection::Appearance, APPEARANCE_ITEMS),
    (SettingsSection::AgentBehavior, AGENT_BEHAVIOR_ITEMS),
    (SettingsSection::Memory, MEMORY_ITEMS),
    (SettingsSection::Archives, ARCHIVE_ITEMS),
];

pub fn search_items_for(section: SettingsSection) -> &'static [SettingsSearchItemDef] {
    SECTION_ITEMS
        .iter()
        .find(|(candidate, _)| *candidate == section)
        .map(|(_, items)| *items)
        .unwrap_or(&[])
}

pub fn build_search_index(locale: Locale, platform: SettingsPlatform) -> Vec<SettingsSearchEntry> {
    let mut entries = Vec::new();
    for section in SettingsSection::ALL {
        let section_title = section.title(locale).to_owned();
        let mut keywords = vec![t(locale, section.title_key()).to_owned()];
        keywords.extend(
            section
                .search_keywords()
                .iter()
                .map(|word| (*word).to_owned()),
        );
        entries.push(SettingsSearchEntry {
            id: format!("{}:__section", section.id()),
            section,
            title: section_title.clone(),
            section_title: section_title.clone(),
            keywords,
            target_id: format!("section:{}", section.id()),
            is_section: true,
        });
        for item in search_items_for(section) {
            if !platform.visible(item.visibility) {
                continue;
            }
            entries.push(SettingsSearchEntry {
                id: format!("{}:{}", section.id(), item.id),
                section,
                title: t(locale, item.title_key).to_owned(),
                section_title: section_title.clone(),
                keywords: item
                    .keywords
                    .iter()
                    .map(|word| (*word).to_owned())
                    .collect(),
                target_id: item.target_id.to_owned(),
                is_section: false,
            });
        }
    }
    entries
}

fn normalize_search_text(value: &str) -> String {
    value.trim().to_lowercase()
}

fn score_token(entry: &SettingsSearchEntry, token: &str) -> u32 {
    let title = normalize_search_text(&entry.title);
    let section_title = normalize_search_text(&entry.section_title);
    let keywords: Vec<String> = entry
        .keywords
        .iter()
        .map(|keyword| normalize_search_text(keyword))
        .collect();

    if title == token {
        return 1000;
    }
    if keywords.iter().any(|keyword| keyword == token) {
        return 950;
    }
    if title.starts_with(token) {
        return 900;
    }
    if keywords.iter().any(|keyword| keyword.starts_with(token)) {
        return 850;
    }
    if title.contains(token) {
        return 800;
    }
    if keywords.iter().any(|keyword| keyword.contains(token)) {
        return 700;
    }
    if section_title.contains(token) {
        return if entry.is_section { 300 } else { 200 };
    }
    0
}

pub fn score_settings_search_entry(entry: &SettingsSearchEntry, query: &str) -> u32 {
    let normalized = normalize_search_text(query);
    let tokens: Vec<&str> = normalized
        .split_whitespace()
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return 0;
    }
    let mut total = 0;
    for token in tokens {
        let score = score_token(entry, token);
        if score == 0 {
            return 0;
        }
        total += score;
    }
    total
}

pub fn search_settings_index<'a>(
    index: &'a [SettingsSearchEntry],
    query: &str,
) -> Vec<&'a SettingsSearchEntry> {
    if normalize_search_text(query).is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(u32, &SettingsSearchEntry)> = index
        .iter()
        .map(|entry| (score_settings_search_entry(entry, query), entry))
        .filter(|(score, _)| *score > 0)
        .collect();
    scored.sort_by(|(left_score, left), (right_score, right)| {
        right_score
            .cmp(left_score)
            .then_with(|| left.is_section.cmp(&right.is_section))
            .then_with(|| {
                normalize_search_text(&left.title).cmp(&normalize_search_text(&right.title))
            })
    });
    scored
        .into_iter()
        .take(SETTINGS_SEARCH_RESULT_LIMIT)
        .map(|(_, entry)| entry)
        .collect()
}

pub fn search_settings(
    query: &str,
    locale: Locale,
    platform: SettingsPlatform,
) -> Vec<SettingsSearchEntry> {
    let index = build_search_index(locale, platform);
    search_settings_index(&index, query)
        .into_iter()
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac_platform() -> SettingsPlatform {
        SettingsPlatform {
            desktop: true,
            mac: true,
            windows: false,
            linux: false,
        }
    }

    fn windows_platform() -> SettingsPlatform {
        SettingsPlatform {
            desktop: true,
            mac: false,
            windows: true,
            linux: false,
        }
    }

    fn linux_platform() -> SettingsPlatform {
        SettingsPlatform {
            desktop: true,
            mac: false,
            windows: false,
            linux: true,
        }
    }

    #[test]
    fn sections_cover_visible_settings_groups_in_order() {
        assert_eq!(SettingsSection::ALL.len(), 20);
        let grouped: Vec<Vec<&str>> = SettingsSectionGroup::ALL
            .into_iter()
            .map(|group| {
                SettingsSection::sections_in_group(group)
                    .map(SettingsSection::id)
                    .collect()
            })
            .collect();
        assert_eq!(
            grouped,
            vec![
                vec!["general", "appearance", "shortcuts"],
                vec![
                    "modelProvider",
                    "personalization",
                    "agentBehavior",
                    "memory",
                    "subagents"
                ],
                vec!["plugin", "mcp", "skill", "commands", "hooks"],
                vec!["browser", "computerUse", "remoteDevices"],
                vec!["usage", "projects", "archives", "dataSync"],
            ]
        );
        assert_eq!(
            SettingsSection::from_id("plugins"),
            Some(SettingsSection::Plugin)
        );
        assert_eq!(
            SettingsSection::from_id("skills"),
            Some(SettingsSection::Skill)
        );
        assert_eq!(
            SettingsSection::from_id("codePreview"),
            Some(SettingsSection::Appearance)
        );
        assert_eq!(
            SettingsSection::resolve("automations", SettingsSection::General),
            SettingsSection::General
        );
    }

    #[test]
    fn index_contains_section_entries_and_deep_link_items() {
        let index = build_search_index(Locale::ZhCn, mac_platform());
        let locale = index
            .iter()
            .find(|entry| entry.id == "general:locale")
            .expect("locale item");
        assert_eq!(locale.title, "界面语言");
        assert_eq!(locale.target_id, "general.locale");
        assert!(!locale.is_section);

        let projects = index
            .iter()
            .find(|entry| entry.id == "projects:__section")
            .expect("projects section");
        assert_eq!(projects.title, "项目管理");
        assert!(projects.is_section);
        assert_eq!(projects.target_id, "section:projects");
        assert!(projects.keywords.contains(&"项目".to_owned()));

        assert!(
            index
                .iter()
                .any(|entry| entry.id == "agentBehavior:toolSearch")
        );
        assert!(
            !index
                .iter()
                .any(|entry| entry.id == "agentBehavior:reasoning")
        );
        assert!(!index.iter().any(|entry| entry.id == "general:reasoning"));
    }

    #[test]
    fn platform_visibility_filters_windows_only_rows() {
        let windows = build_search_index(Locale::ZhCn, windows_platform());
        assert!(
            windows
                .iter()
                .any(|entry| entry.id == "general:integratedTerminalShell")
        );
        assert!(
            windows
                .iter()
                .any(|entry| entry.id == "general:closeToTray")
        );

        let linux = build_search_index(Locale::ZhCn, linux_platform());
        assert!(linux.iter().any(|entry| entry.id == "general:closeToTray"));
        assert!(
            !linux
                .iter()
                .any(|entry| entry.id == "general:integratedTerminalShell")
        );

        let mac = build_search_index(Locale::ZhCn, mac_platform());
        assert!(!mac.iter().any(|entry| entry.id == "general:closeToTray"));
        assert!(mac.iter().any(|entry| entry.id == "general:keepAwake"));
    }

    #[test]
    fn search_prefers_exact_title_and_alias_over_substring() {
        let results = search_settings("证书", Locale::ZhCn, mac_platform());
        assert_eq!(results[0].target_id, "general.httpProxyCaCertPath");
        let english = search_settings("certificate", Locale::ZhCn, mac_platform());
        assert_eq!(english[0].target_id, "general.httpProxyCaCertPath");

        let results = search_settings("动态工作流", Locale::ZhCn, mac_platform());
        assert_eq!(results[0].id, "agentBehavior:dynamicWorkflows");
        let english = search_settings("dynamic workflow", Locale::ZhCn, mac_platform());
        assert_eq!(english[0].id, "agentBehavior:dynamicWorkflows");

        let sound = search_settings("提示音", Locale::ZhCn, mac_platform());
        assert_eq!(sound[0].target_id, "general.notificationSound");
        let sound_en = search_settings("notification sound", Locale::ZhCn, mac_platform());
        assert_eq!(sound_en[0].target_id, "general.notificationSound");
    }

    #[test]
    fn search_handles_multi_token_queries_and_returns_section_entries() {
        let results = search_settings("自定义 证书", Locale::ZhCn, mac_platform());
        assert_eq!(results[0].target_id, "general.httpProxyCaCertPath");
        let empty = search_settings("   ", Locale::ZhCn, mac_platform());
        assert!(empty.is_empty());
        let none = search_settings("不存在的设置项zzzz", Locale::ZhCn, mac_platform());
        assert!(none.is_empty());
        let projects = search_settings("项目管理", Locale::ZhCn, mac_platform());
        assert!(
            projects
                .iter()
                .any(|entry| entry.id == "projects:__section")
        );
    }

    #[test]
    fn every_indexed_item_title_hits_its_own_target() {
        for platform in [mac_platform(), windows_platform(), linux_platform()] {
            let index = build_search_index(Locale::ZhCn, platform);
            let rows: Vec<&SettingsSearchEntry> =
                index.iter().filter(|entry| !entry.is_section).collect();
            assert!(!rows.is_empty());
            for row in rows {
                assert_ne!(row.target_id, format!("section:{}", row.section.id()));
                let results = search_settings_index(&index, &row.title);
                let first = results.first().expect("row title should match");
                assert_eq!(
                    first.target_id, row.target_id,
                    "{} ({}) hit wrong target",
                    row.title, row.id
                );
            }
        }
    }

    #[test]
    fn search_results_are_limited_and_ordered_by_score() {
        let index = build_search_index(Locale::ZhCn, mac_platform());
        let results = search_settings_index(&index, "通用");
        assert_eq!(results[0].id, "general:__section");
        assert!(results.len() <= SETTINGS_SEARCH_RESULT_LIMIT);
    }

    #[test]
    fn english_catalog_search_works_for_english_titles() {
        let results = search_settings("Interface language", Locale::EnUs, mac_platform());
        assert_eq!(results[0].target_id, "general.locale");
    }
}
