//! 原生壳读取与写回 `setting.json`（路径由 `paths::ShellPaths` 解析）的设置结构（W1-12）。
//!
//! 结构覆盖旧桌面 P0 设置字段：记忆/提问自动结束/模型 I/O、搜索与动态工作流、界面语言、
//! 终端字体、代理/CA、托盘与保活、外观渲染开关、自动归档、更新与数据目录等。未建模字段
//! 在更新时原样保留；写盘使用唯一临时文件原子替换，坏 JSON 会被隔离备份（`corrupt-*`）。
//!
//! 反向请求每次都会重新读取 setting.json，因此写回后新会话与回复语言立即生效；
//! 部分偏好（AskUserQuestion 自动结束、完整模型 I/O、动态工作流）另外通知内核刷新。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::i18n::{Locale, LocalePreference, system_locale, to_zh_or_en_locale};

const MAX_SETTINGS_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowSizeSettings {
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

/// 旧桌面 `integratedTerminalShell`：`None` 视为 `auto`（移除覆盖）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegratedTerminalShellSelection {
    pub dialect: String,
    pub id: String,
    pub label: String,
    pub path: String,
}

impl IntegratedTerminalShellSelection {
    pub fn to_json(&self) -> Value {
        json!({
            "mode": "shell",
            "dialect": self.dialect,
            "id": self.id,
            "label": self.label,
            "path": self.path,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegratedTerminalShellOption {
    pub dialect: String,
    pub id: String,
    pub label: String,
    pub path: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeSettings {
    pub memory_enabled: bool,
    pub ask_auto_resolution: bool,
    pub full_retention_enabled: bool,
    pub native_search: bool,
    pub tool_search_mode: String,
    pub dynamic_workflow_mode: String,
    pub reply_language: String,
    pub task_auto_archive_enabled: bool,
    pub task_auto_archive_older_than_days: u32,
    pub locale: Locale,
    pub locale_preference: LocalePreference,
    pub shortcut_bindings: BTreeMap<String, Vec<String>>,
    pub terminal_inherit_system_profile: bool,
    pub terminal_font_family: Option<String>,
    pub integrated_terminal_shell: Option<IntegratedTerminalShellSelection>,
    pub http_proxy_mode: Option<String>,
    pub http_proxy: Option<String>,
    pub http_proxy_no_proxy: Option<String>,
    pub http_proxy_ca_cert_path: Option<String>,
    pub embedded_browser_allow_insecure_certificates: bool,
    pub file_tree_html_click_opens_browser: bool,
    pub embedded_browser_viewport_preference: crate::browser::BrowserViewportPreference,
    pub close_to_tray_on_windows: bool,
    pub close_to_tray_linux_migration_initialized: bool,
    pub keep_awake_while_running: bool,
    pub task_notification_enabled: bool,
    pub task_notification_sound_enabled: bool,
    pub desktop_zoom_level: Option<i32>,
    pub desktop_window_size: Option<WindowSizeSettings>,
    pub desktop_chromium_hardware_acceleration_enabled: bool,
    pub message_stream_show_reasoning: bool,
    pub message_stream_show_todos: bool,
    pub tool_grouping_explore_enabled: bool,
    pub tool_grouping_terminal_enabled: bool,
    pub tool_grouping_changes_enabled: bool,
    pub nibi_interaction_behavior: String,
    pub receive_preview_updates: bool,
    pub auto_download_and_install_updates: bool,
    pub skipped_electron_update_versions: BTreeMap<crate::updater::ReleaseChannel, String>,
    pub pending_post_update_release_notes: Option<crate::updater::PostUpdateReleaseNotes>,
    pub data_base_dir: Option<String>,
    pub last_settings_section: Option<String>,
    pub onboarding_occupation: Option<String>,
    pub proactive_suggestions_enabled: bool,
    pub computer_use_composer_entry_hidden: bool,
    pub computer_use_full_access_hint_dismissed: bool,
}

impl Default for NativeSettings {
    fn default() -> Self {
        Self {
            memory_enabled: false,
            ask_auto_resolution: true,
            full_retention_enabled: false,
            native_search: true,
            tool_search_mode: "off".to_owned(),
            dynamic_workflow_mode: "alwaysOn".to_owned(),
            reply_language: String::new(),
            task_auto_archive_enabled: false,
            task_auto_archive_older_than_days: 30,
            locale: Locale::ZhCn,
            locale_preference: LocalePreference::System,
            shortcut_bindings: BTreeMap::new(),
            terminal_inherit_system_profile: true,
            terminal_font_family: None,
            integrated_terminal_shell: None,
            http_proxy_mode: None,
            http_proxy: None,
            http_proxy_no_proxy: None,
            http_proxy_ca_cert_path: None,
            embedded_browser_allow_insecure_certificates: false,
            file_tree_html_click_opens_browser: false,
            embedded_browser_viewport_preference:
                crate::browser::BrowserViewportPreference::default(),
            close_to_tray_on_windows: true,
            close_to_tray_linux_migration_initialized: false,
            keep_awake_while_running: false,
            task_notification_enabled: true,
            task_notification_sound_enabled: true,
            desktop_zoom_level: None,
            desktop_window_size: None,
            desktop_chromium_hardware_acceleration_enabled: true,
            message_stream_show_reasoning: true,
            message_stream_show_todos: false,
            tool_grouping_explore_enabled: true,
            tool_grouping_terminal_enabled: true,
            tool_grouping_changes_enabled: false,
            nibi_interaction_behavior: "queue".to_owned(),
            receive_preview_updates: false,
            auto_download_and_install_updates: false,
            skipped_electron_update_versions: BTreeMap::new(),
            pending_post_update_release_notes: None,
            data_base_dir: None,
            last_settings_section: None,
            onboarding_occupation: None,
            proactive_suggestions_enabled: false,
            computer_use_composer_entry_hidden: true,
            computer_use_full_access_hint_dismissed: false,
        }
    }
}

impl NativeSettings {
    pub fn from_value(value: &Value) -> Self {
        let (locale, locale_preference) = parse_locale_fields(value);
        Self {
            memory_enabled: bool_field(value, "memoryEnabled", false),
            ask_auto_resolution: bool_field(value, "askUserQuestionAutoResolutionEnabled", true),
            full_retention_enabled: bool_field(value, "modelIoFullRetentionEnabled", false),
            native_search: bool_field(value, "nativeSearchEnhancementsEnabled", true),
            tool_search_mode: match value["toolSearchMode"].as_str() {
                Some(mode @ ("auto" | "local" | "off")) => mode.to_owned(),
                _ => "off".to_owned(),
            },
            dynamic_workflow_mode: match value["dynamicWorkflowMode"].as_str() {
                Some(mode @ ("disabled" | "onDemand" | "alwaysOn")) => mode.to_owned(),
                _ => "alwaysOn".to_owned(),
            },
            reply_language: value["replyLanguage"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .chars()
                .take(256)
                .collect(),
            task_auto_archive_enabled: bool_field(value, "taskAutoArchiveEnabled", false),
            task_auto_archive_older_than_days: value["taskAutoArchiveOlderThanDays"]
                .as_u64()
                .map(|days| days.clamp(1, 365) as u32)
                .unwrap_or(30),
            locale,
            locale_preference,
            shortcut_bindings: parse_shortcut_bindings(value.get("shortcutBindings")),
            terminal_inherit_system_profile: bool_field(
                value,
                "terminalInheritSystemProfile",
                true,
            ),
            terminal_font_family: optional_trimmed(value, "terminalFontFamily"),
            integrated_terminal_shell: parse_integrated_terminal_shell(
                value.get("integratedTerminalShell"),
            ),
            http_proxy_mode: match value["httpProxyMode"].as_str() {
                Some(mode @ ("system" | "manual")) => Some(mode.to_owned()),
                _ => None,
            },
            http_proxy: optional_trimmed(value, "httpProxy"),
            http_proxy_no_proxy: optional_trimmed(value, "httpProxyNoProxy"),
            http_proxy_ca_cert_path: optional_trimmed(value, "httpProxyCaCertPath"),
            embedded_browser_allow_insecure_certificates: bool_field(
                value,
                "embeddedBrowserAllowInsecureCertificates",
                false,
            ),
            file_tree_html_click_opens_browser: bool_field(
                value,
                "fileTreeHtmlClickOpensBrowser",
                false,
            ),
            embedded_browser_viewport_preference:
                crate::browser::BrowserViewportPreference::from_settings_value(
                    value.get("embeddedBrowserViewportPreference"),
                ),
            close_to_tray_on_windows: bool_field(value, "closeToTrayOnWindows", true),
            close_to_tray_linux_migration_initialized: bool_field(
                value,
                "closeToTrayLinuxMigrationInitialized",
                false,
            ),
            keep_awake_while_running: bool_field(value, "keepAwakeWhileRunning", false),
            task_notification_enabled: bool_field(value, "taskNotificationEnabled", true),
            task_notification_sound_enabled: bool_field(
                value,
                "taskNotificationSoundEnabled",
                true,
            ),
            desktop_zoom_level: value["desktopZoomLevel"]
                .as_i64()
                .filter(|level| (-3..=5).contains(level))
                .map(|level| level as i32),
            desktop_window_size: parse_window_size(value.get("desktopWindowSize")),
            desktop_chromium_hardware_acceleration_enabled: bool_field(
                value,
                "desktopChromiumHardwareAccelerationEnabled",
                true,
            ),
            message_stream_show_reasoning: bool_field(value, "messageStreamShowReasoning", true),
            message_stream_show_todos: bool_field(value, "messageStreamShowTodos", false),
            tool_grouping_explore_enabled: bool_field(value, "toolGroupingExploreEnabled", true),
            tool_grouping_terminal_enabled: bool_field(value, "toolGroupingTerminalEnabled", true),
            tool_grouping_changes_enabled: bool_field(value, "toolGroupingChangesEnabled", false),
            nibi_interaction_behavior: match value["nibiInteractionBehavior"].as_str() {
                Some(behavior @ ("queue" | "guide")) => behavior.to_owned(),
                _ => "queue".to_owned(),
            },
            receive_preview_updates: bool_field(value, "receivePreviewUpdates", false),
            auto_download_and_install_updates: bool_field(
                value,
                "autoDownloadAndInstallUpdates",
                false,
            ),
            skipped_electron_update_versions: parse_skipped_update_versions(
                value.get("skippedElectronUpdateVersions"),
            ),
            pending_post_update_release_notes: value
                .get("pendingPostUpdateReleaseNotes")
                .and_then(|v| serde_json::from_value(v.clone()).ok()),
            data_base_dir: optional_trimmed(value, "dataBaseDir"),
            last_settings_section: optional_trimmed(value, "lastSettingsSection"),
            onboarding_occupation: optional_trimmed(value, "onboardingOccupation"),
            proactive_suggestions_enabled: bool_field(value, "proactiveSuggestionsEnabled", false),
            computer_use_composer_entry_hidden: bool_field(
                value,
                "computerUseComposerEntryHidden",
                true,
            ),
            computer_use_full_access_hint_dismissed: bool_field(
                value,
                "computerUseFullAccessHintDismissed",
                false,
            ),
        }
    }

    pub fn resolved_locale(&self) -> Locale {
        self.locale_preference.resolve(system_locale())
    }

    pub fn next_tool_search_mode(&self) -> &'static str {
        match self.tool_search_mode.as_str() {
            "off" => "local",
            "local" => "auto",
            _ => "off",
        }
    }

    pub fn next_dynamic_workflow_mode(&self) -> &'static str {
        match self.dynamic_workflow_mode.as_str() {
            "alwaysOn" => "onDemand",
            "onDemand" => "disabled",
            _ => "alwaysOn",
        }
    }

    pub fn next_auto_archive_days(&self) -> u32 {
        match self.task_auto_archive_older_than_days {
            0..=3 => 7,
            4..=7 => 14,
            8..=14 => 30,
            _ => 3,
        }
    }

    /// 生效代理方式：显式值优先；缺失时按旧语义推断（填了地址 = manual，否则 system）。
    pub fn resolved_http_proxy_mode(&self) -> &'static str {
        match self.http_proxy_mode.as_deref() {
            Some("manual") => "manual",
            Some("system") => "system",
            _ => {
                if self
                    .http_proxy
                    .as_deref()
                    .is_some_and(|value| !value.trim().is_empty())
                {
                    "manual"
                } else {
                    "system"
                }
            }
        }
    }
}

/// 生效代理方式（供网络 env 构建复用）。
pub fn resolve_http_proxy_mode(settings: &NativeSettings) -> &'static str {
    settings.resolved_http_proxy_mode()
}

fn parse_integrated_terminal_shell(
    value: Option<&Value>,
) -> Option<IntegratedTerminalShellSelection> {
    let value = value?;
    if value["mode"].as_str() != Some("shell") {
        return None;
    }
    let dialect = value["dialect"].as_str()?.trim();
    if !matches!(dialect, "cmd" | "git-bash") {
        return None;
    }
    let id = value["id"].as_str()?.trim();
    let label = value["label"].as_str()?.trim();
    let path = value["path"].as_str()?.trim();
    if id.is_empty() || label.is_empty() || path.is_empty() {
        return None;
    }
    Some(IntegratedTerminalShellSelection {
        dialect: dialect.to_owned(),
        id: id.to_owned(),
        label: label.to_owned(),
        path: path.to_owned(),
    })
}

fn bool_field(value: &Value, key: &str, default: bool) -> bool {
    value[key].as_bool().unwrap_or(default)
}

fn optional_trimmed(value: &Value, key: &str) -> Option<String> {
    value[key]
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn parse_shortcut_bindings(value: Option<&Value>) -> BTreeMap<String, Vec<String>> {
    let Some(object) = value.and_then(Value::as_object) else {
        return BTreeMap::new();
    };
    let mut bindings = BTreeMap::new();
    for (command, entries) in object {
        let Some(entries) = entries.as_array() else {
            continue;
        };
        let valid: Vec<String> = entries
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        bindings.insert(command.clone(), valid);
    }
    bindings
}

fn parse_window_size(value: Option<&Value>) -> Option<WindowSizeSettings> {
    let value = value?;
    let width = value["width"].as_u64()?;
    let height = value["height"].as_u64()?;
    if width < 480 || height < 640 || width > 16_384 || height > 16_384 {
        return None;
    }
    Some(WindowSizeSettings {
        width: width as u32,
        height: height as u32,
        maximized: value["maximized"].as_bool().unwrap_or(false),
    })
}

/// 兼容旧字段 `locale`/`localePreference` 与新的 `uiLocale`/`uiLocalePreference`：
/// 与 `packages/shared/src/locale.ts` 对齐——新字段仅在旧字段缺失或降级值等于旧字段时采信，
/// 旧字段自身为新语言值（内部测试版本写入）时照常识别，下次写盘由 `update_locale` 迁移。
fn parse_locale_fields(value: &Value) -> (Locale, LocalePreference) {
    let raw_legacy_locale = value.get("locale").filter(|candidate| !candidate.is_null());
    let legacy_locale = raw_legacy_locale
        .and_then(Value::as_str)
        .and_then(Locale::from_key);
    let ui_locale = value["uiLocale"].as_str().and_then(Locale::from_key);
    let locale = match (ui_locale, raw_legacy_locale, legacy_locale) {
        (Some(ui), None, _) => ui,
        (Some(ui), Some(_), Some(legacy)) if to_zh_or_en_locale(ui) == legacy => ui,
        (_, _, Some(legacy)) => legacy,
        _ => Locale::ZhCn,
    };

    let raw_legacy_pref = value
        .get("localePreference")
        .filter(|candidate| !candidate.is_null());
    let legacy_pref = raw_legacy_pref
        .and_then(Value::as_str)
        .and_then(LocalePreference::from_key);
    let ui_pref = value["uiLocalePreference"]
        .as_str()
        .and_then(LocalePreference::from_key);
    let preference = match (ui_pref, raw_legacy_pref, legacy_pref) {
        (Some(ui), None, _) => ui,
        (Some(ui), Some(_), Some(legacy)) if ui.legacy_key() == legacy.key() => ui,
        (_, _, Some(legacy)) => legacy,
        _ => {
            // 旧 setting.json 只有 locale 时保留为显式偏好，避免升级后误切到 system。
            if raw_legacy_locale.is_some() {
                LocalePreference::from_locale(locale)
            } else {
                LocalePreference::System
            }
        }
    };
    (locale, preference)
}

pub fn load_settings() -> NativeSettings {
    raw_json()
        .map(|value| NativeSettings::from_value(&value))
        .unwrap_or_default()
}

/// 反向请求等协议路径使用的原始 `setting.json`（每次现读，≤4 MiB）。
pub(crate) fn raw_json() -> Option<Value> {
    let path = config_path()?;
    read_value(&path)
}

pub fn update_field(key: &str, value: Option<Value>) -> Result<(), String> {
    update_if_changed_at(
        &config_path().ok_or_else(|| "找不到用户目录".to_owned())?,
        |root| {
            let before = root.clone();
            apply_field(root, key, value);
            *root != before
        },
    )
    .map(|_| ())
}

/// 一次读改写写入多个字段，减少多处设置的中间状态。
pub fn update_fields(fields: &[(&str, Option<Value>)]) -> Result<bool, String> {
    let path = config_path().ok_or_else(|| "找不到用户目录".to_owned())?;
    update_if_changed_at(&path, |root| {
        let before = root.clone();
        for (key, value) in fields {
            apply_field(root, key, value.clone());
        }
        *root != before
    })
}

/// 写回界面语言：旧字段只写 `zh-CN`/`en-US`/`system` 防止旧版 4.1 校验失败重置整份配置，
/// 真实语种与偏好写入 `uiLocale`/`uiLocalePreference`。
pub fn update_locale(preference: LocalePreference, resolved: Locale) -> Result<bool, String> {
    let path = config_path().ok_or_else(|| "找不到用户目录".to_owned())?;
    update_locale_at(&path, preference, resolved)
}

fn update_locale_at(
    path: &Path,
    preference: LocalePreference,
    resolved: Locale,
) -> Result<bool, String> {
    let legacy_locale = to_zh_or_en_locale(resolved).key();
    let legacy_pref = preference.legacy_key();
    update_if_changed_at(path, |root| {
        let before = root.clone();
        apply_field(root, "locale", Some(json!(legacy_locale)));
        apply_field(root, "localePreference", Some(json!(legacy_pref)));
        apply_field(root, "uiLocale", Some(json!(resolved.key())));
        apply_field(root, "uiLocalePreference", Some(json!(preference.key())));
        *root != before
    })
}

pub fn update_terminal_font_family(font_family: Option<&str>) -> Result<bool, String> {
    let trimmed = font_family.map(str::trim).filter(|value| !value.is_empty());
    update_field(
        "terminalFontFamily",
        trimmed.map(|value| json!(value.chars().take(256).collect::<String>())),
    )
    .map(|_| true)
}

/// 写入/移除可空字符串字段（空串或纯空白等价于移除）。
pub fn update_optional_string_field(key: &str, value: Option<&str>) -> Result<(), String> {
    let trimmed = value.map(str::trim).filter(|value| !value.is_empty());
    update_field(
        key,
        trimmed.map(|value| json!(value.chars().take(1024).collect::<String>())),
    )
}

pub fn update_integrated_terminal_shell(
    selection: Option<&IntegratedTerminalShellSelection>,
) -> Result<(), String> {
    update_field(
        "integratedTerminalShell",
        selection.map(IntegratedTerminalShellSelection::to_json),
    )
}

fn parse_skipped_update_versions(
    value: Option<&Value>,
) -> BTreeMap<crate::updater::ReleaseChannel, String> {
    let mut out = BTreeMap::new();
    let Some(map) = value.and_then(Value::as_object) else {
        return out;
    };
    for (key, version_val) in map {
        let channel = match key.as_str() {
            "stable" => crate::updater::ReleaseChannel::Stable,
            "preview" => crate::updater::ReleaseChannel::Preview,
            _ => continue,
        };
        if let Some(version) = version_val
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            out.insert(channel, version.to_owned());
        }
    }
    out
}

pub fn update_skipped_update_version(
    channel: crate::updater::ReleaseChannel,
    version: Option<&str>,
) -> Result<(), String> {
    let path = config_path().ok_or_else(|| "找不到用户目录".to_owned())?;
    update_skipped_update_version_at(&path, channel, version)
}

pub fn update_skipped_update_version_at(
    path: &Path,
    channel: crate::updater::ReleaseChannel,
    version: Option<&str>,
) -> Result<(), String> {
    let normalized = version
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    update_if_changed_at(path, |root| {
        let before = root.clone();
        let mut entry = root
            .get("skippedElectronUpdateVersions")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        match &normalized {
            Some(ver) => {
                entry.insert(channel.as_str().to_owned(), json!(ver));
            }
            None => {
                entry.remove(channel.as_str());
            }
        }
        apply_field(
            root,
            "skippedElectronUpdateVersions",
            if entry.is_empty() {
                None
            } else {
                Some(Value::Object(entry))
            },
        );
        *root != before
    })
    .map(|_| ())
}

pub fn update_pending_post_update_release_notes(
    payload: Option<&crate::updater::PostUpdateReleaseNotes>,
) -> Result<(), String> {
    let value = match payload {
        Some(notes) => Some(
            serde_json::to_value(notes)
                .map_err(|error| format!("序列化安装后更新说明失败：{error}"))?,
        ),
        None => None,
    };
    update_field("pendingPostUpdateReleaseNotes", value)
}

/// Windows 集成终端 Shell 选项探测；非 Windows 返回空列表。
pub fn list_integrated_terminal_shell_options() -> Vec<IntegratedTerminalShellOption> {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    discover_integrated_terminal_shell_options(cfg!(target_os = "windows"), &env, &|path| {
        std::path::Path::new(path).is_file()
    })
}

/// 纯探测逻辑：按旧 `integratedTerminalShells.ts` 依次给出 CMD 与 Git Bash。
pub fn discover_integrated_terminal_shell_options(
    is_windows: bool,
    env: &BTreeMap<String, String>,
    is_executable: &dyn Fn(&str) -> bool,
) -> Vec<IntegratedTerminalShellOption> {
    if !is_windows {
        return Vec::new();
    }
    fn env_value(env: &BTreeMap<String, String>, key: &str) -> Option<String> {
        env.iter()
            .find(|(candidate, _)| candidate.eq_ignore_ascii_case(key))
            .map(|(_, value)| value.clone())
    }
    fn normalize_windows_path(raw: &str) -> String {
        let replaced = raw.replace('/', "\\");
        let (unc, rest) = match replaced.strip_prefix("\\\\") {
            Some(rest) => (true, rest),
            None => (false, replaced.as_str()),
        };
        let mut parts: Vec<&str> = Vec::new();
        for part in rest.split('\\') {
            match part {
                "" | "." => {}
                ".." => {
                    if parts.len() > 1 {
                        parts.pop();
                    }
                }
                segment => parts.push(segment),
            }
        }
        if parts.is_empty() {
            return String::new();
        }
        let joined = parts.join("\\");
        if unc { format!("\\\\{joined}") } else { joined }
    }
    fn windows_join(base: &str, name: &str) -> String {
        format!("{base}\\{name}")
    }

    let comspec = env_value(env, "ComSpec")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "cmd.exe".to_owned());
    let mut options = vec![IntegratedTerminalShellOption {
        dialect: "cmd".to_owned(),
        id: format!("cmd:{comspec}"),
        label: "CMD".to_owned(),
        path: comspec,
        source: "system".to_owned(),
    }];

    let mut git_bash: Option<(String, &'static str)> = None;
    for candidate in [
        "C:\\Program Files\\Git\\bin\\bash.exe",
        "C:\\Program Files (x86)\\Git\\bin\\bash.exe",
    ] {
        if is_executable(candidate) {
            git_bash = Some((candidate.to_owned(), "system"));
            break;
        }
    }
    if git_bash.is_none()
        && let Some(path_value) = env_value(env, "PATH")
    {
        let extensions: Vec<String> = {
            let raw = env_value(env, "PATHEXT").unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".to_owned());
            let mut normalized: Vec<String> = raw
                .split(';')
                .map(|extension| extension.trim().to_lowercase())
                .filter(|extension| !extension.is_empty())
                .collect();
            if !normalized.iter().any(|extension| extension == ".exe") {
                normalized.insert(0, ".exe".to_owned());
            }
            normalized
        };
        let git_exe = path_value
            .split(';')
            .filter(|entry| !entry.trim().is_empty())
            .flat_map(|entry| {
                extensions
                    .iter()
                    .map(move |extension| windows_join(entry.trim(), &format!("git{extension}")))
            })
            .find(|candidate| is_executable(candidate));
        if let Some(git_exe) = git_exe {
            let normalized = normalize_windows_path(&git_exe);
            let git_dir = normalized
                .rfind('\\')
                .map(|index| &normalized[..index])
                .unwrap_or(normalized.as_str());
            let candidates = [
                normalize_windows_path(&format!("{git_dir}\\..\\bin\\bash.exe")),
                normalize_windows_path(&format!("{git_dir}\\..\\..\\bin\\bash.exe")),
            ];
            if let Some(found) = candidates
                .into_iter()
                .find(|candidate| is_executable(candidate))
            {
                git_bash = Some((found, "path"));
            }
        }
    }
    if let Some((path, source)) = git_bash {
        options.push(IntegratedTerminalShellOption {
            dialect: "git-bash".to_owned(),
            id: format!("git-bash:{path}"),
            label: "Git Bash".to_owned(),
            path,
            source: source.to_owned(),
        });
    }
    options
}

/// 读-改-写 `setting.json`；仅当 `mutate` 返回 `true` 时原子替换落盘。
pub(crate) fn update_if_changed(mutate: impl FnOnce(&mut Value) -> bool) -> Result<bool, String> {
    let path = config_path().ok_or_else(|| "找不到用户目录".to_owned())?;
    update_if_changed_at(&path, mutate)
}

fn update_if_changed_at(
    path: &Path,
    mutate: impl FnOnce(&mut Value) -> bool,
) -> Result<bool, String> {
    let mut root = read_value(path)
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let changed = mutate(&mut root);
    if !changed {
        return Ok(false);
    }
    write_value(path, &root)?;
    Ok(true)
}

fn apply_field(root: &mut Value, key: &str, value: Option<Value>) {
    if let Some(map) = root.as_object_mut() {
        set_field(map, key, value);
    }
}

fn set_field(map: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    match value {
        Some(value) => {
            map.insert(key.to_owned(), value);
        }
        None => {
            map.remove(key);
        }
    }
}

fn config_path() -> Option<PathBuf> {
    crate::paths::ShellPaths::resolve().map(|paths| paths.settings_file())
}

fn read_value(path: &Path) -> Option<Value> {
    let metadata = std::fs::metadata(path).ok()?;
    if metadata.len() > MAX_SETTINGS_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(value) => Some(value),
        Err(error) => {
            // 坏 JSON（例如手动编辑写坏）保留备份并移走，后续更新重新从合法配置开始。
            let backup = path.with_extension(format!("json.corrupt-{}", unique_stamp()));
            match std::fs::rename(path, &backup) {
                Ok(()) => {
                    crate::logging::warn(
                        "settings",
                        &format!(
                            "setting.json 无法解析，已备份为 {}：{error}",
                            backup.display()
                        ),
                    );
                }
                Err(rename_error) => {
                    crate::logging::warn(
                        "settings",
                        &format!("setting.json 无法解析且备份失败：{rename_error}"),
                    );
                }
            }
            None
        }
    }
}

fn write_value(path: &Path, value: &Value) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("配置文件缺少父目录".to_owned());
    };
    std::fs::create_dir_all(parent).map_err(|error| format!("创建配置目录失败：{error}"))?;
    let serialized =
        serde_json::to_vec_pretty(value).map_err(|error| format!("序列化配置失败：{error}"))?;
    let temp = path.with_extension(format!("json.tmp-{}", unique_stamp()));
    if let Err(error) = std::fs::write(&temp, serialized) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("写入配置失败：{error}"));
    }
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("替换配置失败：{error}"));
    }
    Ok(())
}

fn unique_stamp() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_settings_path(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nibi-gpui-settings-{label}-{}", unique_stamp()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir.join("setting.json")
    }

    #[test]
    fn parses_native_settings_with_defaults() {
        let settings = NativeSettings::from_value(&json!({
            "memoryEnabled": true,
            "askUserQuestionAutoResolutionEnabled": false,
            "modelIoFullRetentionEnabled": true,
            "toolSearchMode": "local",
            "dynamicWorkflowMode": "onDemand",
            "replyLanguage": " 简体中文 ",
            "taskAutoArchiveEnabled": true,
            "taskAutoArchiveOlderThanDays": 14
        }));
        assert!(settings.memory_enabled);
        assert!(!settings.ask_auto_resolution);
        assert!(settings.full_retention_enabled);
        assert!(settings.native_search);
        assert_eq!(settings.tool_search_mode, "local");
        assert_eq!(settings.reply_language, "简体中文");
        assert_eq!(settings.next_tool_search_mode(), "auto");
        assert_eq!(settings.dynamic_workflow_mode, "onDemand");
        assert_eq!(settings.next_dynamic_workflow_mode(), "disabled");
        assert!(settings.task_auto_archive_enabled);
        assert_eq!(settings.task_auto_archive_older_than_days, 14);
        assert_eq!(settings.next_auto_archive_days(), 30);
        assert!(!NativeSettings::default().task_auto_archive_enabled);
        assert_eq!(
            NativeSettings::default().task_auto_archive_older_than_days,
            30
        );
        assert_eq!(
            NativeSettings::from_value(&json!({"taskAutoArchiveOlderThanDays": 0}))
                .task_auto_archive_older_than_days,
            1
        );
        assert_eq!(NativeSettings::default().next_auto_archive_days(), 3);
        assert_eq!(NativeSettings::default().next_tool_search_mode(), "local");
        assert_eq!(NativeSettings::default().dynamic_workflow_mode, "alwaysOn");
        assert_eq!(
            NativeSettings::from_value(&json!({"dynamicWorkflowMode": "bogus"}))
                .dynamic_workflow_mode,
            "alwaysOn"
        );
        assert_eq!(
            NativeSettings::from_value(&json!({})),
            NativeSettings::default()
        );
    }

    #[test]
    fn parses_extended_p0_settings_and_validates_bounds() {
        let settings = NativeSettings::from_value(&json!({
            "locale": "en-US",
            "uiLocale": "en-US",
            "localePreference": "en-US",
            "uiLocalePreference": "en-US",
            "terminalInheritSystemProfile": false,
            "terminalFontFamily": "  MesloLGS NF  ",
            "httpProxyMode": "manual",
            "httpProxy": " http://127.0.0.1:7890 ",
            "httpProxyNoProxy": "localhost",
            "httpProxyCaCertPath": "/tmp/ca.pem",
            "embeddedBrowserAllowInsecureCertificates": true,
            "fileTreeHtmlClickOpensBrowser": true,
            "closeToTrayOnWindows": false,
            "keepAwakeWhileRunning": true,
            "desktopZoomLevel": 5,
            "desktopWindowSize": {"width": 1280, "height": 800, "maximized": true},
            "desktopChromiumHardwareAccelerationEnabled": false,
            "messageStreamShowReasoning": false,
            "messageStreamShowTodos": true,
            "toolGroupingExploreEnabled": false,
            "toolGroupingTerminalEnabled": false,
            "toolGroupingChangesEnabled": true,
            "nibiInteractionBehavior": "guide",
            "receivePreviewUpdates": true,
            "autoDownloadAndInstallUpdates": true,
            "dataBaseDir": " /data/root ",
            "shortcutBindings": {
                "newTask": ["CmdOrCtrl+Shift+n", 42],
                "openSettings": [],
                "bogus": "not-an-array"
            },
            "closeToTrayLinuxMigrationInitialized": true,
            "taskNotificationEnabled": false,
            "taskNotificationSoundEnabled": false
        }));
        assert_eq!(settings.locale, Locale::EnUs);
        assert_eq!(settings.locale_preference, LocalePreference::EnUs);
        assert!(!settings.terminal_inherit_system_profile);
        assert_eq!(
            settings.terminal_font_family.as_deref(),
            Some("MesloLGS NF")
        );
        assert_eq!(settings.http_proxy_mode.as_deref(), Some("manual"));
        assert_eq!(
            settings.http_proxy.as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(settings.http_proxy_no_proxy.as_deref(), Some("localhost"));
        assert_eq!(
            settings.http_proxy_ca_cert_path.as_deref(),
            Some("/tmp/ca.pem")
        );
        assert!(settings.embedded_browser_allow_insecure_certificates);
        assert!(settings.file_tree_html_click_opens_browser);
        assert!(!settings.close_to_tray_on_windows);
        assert!(settings.keep_awake_while_running);
        assert_eq!(settings.desktop_zoom_level, Some(5));
        assert_eq!(
            settings.desktop_window_size,
            Some(WindowSizeSettings {
                width: 1280,
                height: 800,
                maximized: true,
            })
        );
        assert!(!settings.desktop_chromium_hardware_acceleration_enabled);
        assert!(!settings.message_stream_show_reasoning);
        assert!(settings.message_stream_show_todos);
        assert!(!settings.tool_grouping_explore_enabled);
        assert!(!settings.tool_grouping_terminal_enabled);
        assert!(settings.tool_grouping_changes_enabled);
        assert_eq!(settings.nibi_interaction_behavior, "guide");
        assert!(settings.receive_preview_updates);
        assert!(settings.auto_download_and_install_updates);
        assert_eq!(settings.data_base_dir.as_deref(), Some("/data/root"));
        assert_eq!(
            settings.shortcut_bindings.get("newTask"),
            Some(&vec!["CmdOrCtrl+Shift+n".to_owned()])
        );
        assert_eq!(
            settings.shortcut_bindings.get("openSettings"),
            Some(&Vec::<String>::new())
        );
        assert!(!settings.shortcut_bindings.contains_key("bogus"));
        assert!(settings.close_to_tray_linux_migration_initialized);
        assert!(!settings.task_notification_enabled);
        assert!(!settings.task_notification_sound_enabled);

        let clamped = NativeSettings::from_value(&json!({
            "desktopZoomLevel": 6,
            "desktopWindowSize": {"width": 479, "height": 640, "maximized": false},
            "httpProxyMode": "bogus",
            "nibiInteractionBehavior": "bogus",
            "toolSearchMode": "bogus",
            "taskAutoArchiveOlderThanDays": 999
        }));
        assert_eq!(clamped.desktop_zoom_level, None);
        assert_eq!(clamped.desktop_window_size, None);
        assert_eq!(clamped.http_proxy_mode, None);
        assert!(!clamped.close_to_tray_linux_migration_initialized);
        assert!(clamped.task_notification_enabled);
        assert!(clamped.task_notification_sound_enabled);
        assert_eq!(clamped.nibi_interaction_behavior, "queue");
        assert_eq!(clamped.tool_search_mode, "off");
        assert_eq!(clamped.task_auto_archive_older_than_days, 365);
    }

    #[test]
    fn resolves_persisted_locale_fields_and_legacy_migration() {
        let legacy_only = NativeSettings::from_value(&json!({"locale": "en-US"}));
        assert_eq!(legacy_only.locale, Locale::EnUs);
        assert_eq!(legacy_only.locale_preference, LocalePreference::EnUs);

        let default_pref = NativeSettings::from_value(&json!({"locale": "zh-CN"}));
        assert_eq!(default_pref.locale, Locale::ZhCn);
        assert_eq!(default_pref.locale_preference, LocalePreference::ZhCn);

        let new_pref = NativeSettings::from_value(&json!({
            "locale": "zh-CN",
            "localePreference": "system",
            "uiLocale": "zh-CN",
            "uiLocalePreference": "system"
        }));
        assert_eq!(new_pref.locale_preference, LocalePreference::System);

        // 降级兼容双写：ja-JP 降级值等于旧字段 en-US，因此采信真实语种 ja-JP。
        let ja_dual = NativeSettings::from_value(&json!({
            "locale": "en-US",
            "localePreference": "en-US",
            "uiLocale": "ja-JP",
            "uiLocalePreference": "ja-JP"
        }));
        assert_eq!(ja_dual.locale, Locale::JaJp);
        assert_eq!(ja_dual.locale_preference, LocalePreference::JaJp);

        // 跟随系统解析出 pt-BR 时，旧字段为 en-US / system，新字段正常采信。
        let system_pt = NativeSettings::from_value(&json!({
            "locale": "en-US",
            "localePreference": "system",
            "uiLocale": "pt-BR",
            "uiLocalePreference": "system"
        }));
        assert_eq!(system_pt.locale, Locale::PtBr);
        assert_eq!(system_pt.locale_preference, LocalePreference::System);

        // 旧字段缺失时直接采信新字段。
        let ui_only = NativeSettings::from_value(&json!({
            "uiLocale": "ko-KR",
            "uiLocalePreference": "ko-KR"
        }));
        assert_eq!(ui_only.locale, Locale::KoKr);
        assert_eq!(ui_only.locale_preference, LocalePreference::KoKr);

        // 旧字段自身为新语言值（内部测试版写入）时照常识别。
        let legacy_new_value = NativeSettings::from_value(&json!({
            "locale": "ru-RU",
            "localePreference": "ru-RU"
        }));
        assert_eq!(legacy_new_value.locale, Locale::RuRu);
        assert_eq!(legacy_new_value.locale_preference, LocalePreference::RuRu);

        // 旧写入者改了旧字段，新字段降级后不一致：以旧字段为准。
        let legacy_wins = NativeSettings::from_value(&json!({
            "locale": "en-US",
            "uiLocale": "zh-CN"
        }));
        assert_eq!(legacy_wins.locale, Locale::EnUs);
        assert_eq!(legacy_wins.locale_preference, LocalePreference::EnUs);

        let legacy_zh_wins_over_ja = NativeSettings::from_value(&json!({
            "locale": "zh-CN",
            "localePreference": "zh-CN",
            "uiLocale": "ja-JP",
            "uiLocalePreference": "ja-JP"
        }));
        assert_eq!(legacy_zh_wins_over_ja.locale, Locale::ZhCn);
        assert_eq!(
            legacy_zh_wins_over_ja.locale_preference,
            LocalePreference::ZhCn
        );

        assert_eq!(
            NativeSettings::from_value(&json!({})).locale_preference,
            LocalePreference::System
        );
    }

    #[test]
    fn updates_and_removes_fields_preserving_others() {
        let mut root = json!({"memoryEnabled": false, "recentProjects": ["x"]});
        apply_field(&mut root, "memoryEnabled", Some(json!(true)));
        apply_field(&mut root, "replyLanguage", Some(json!("简体中文")));
        assert_eq!(root["memoryEnabled"], true);
        assert_eq!(root["recentProjects"], json!(["x"]));
        apply_field(&mut root, "replyLanguage", None);
        assert!(root.get("replyLanguage").is_none());
    }

    #[test]
    fn atomic_update_preserves_unknown_and_quarantines_corrupt_file() {
        let path = temp_settings_path("atomic");
        let initial = json!({
            "memoryEnabled": false,
            "unknownField": {"keep": true}
        });
        write_value(&path, &initial).expect("write initial");
        let changed = update_if_changed_at(&path, |root| {
            root["memoryEnabled"] = json!(true);
            true
        })
        .expect("update");
        assert!(changed);
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
        assert_eq!(parsed["memoryEnabled"], true);
        assert_eq!(parsed["unknownField"], json!({"keep": true}));

        // no-op 不落盘（mtime 不变）。
        let before_modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let changed = update_if_changed_at(&path, |_| false).expect("noop");
        assert!(!changed);
        let after_modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        assert_eq!(before_modified, after_modified);

        std::fs::write(&path, "{not json").expect("write corrupt");
        assert!(read_value(&path).is_none());
        assert!(!path.exists());
        let backups: Vec<_> = std::fs::read_dir(path.parent().expect("parent"))
            .expect("read dir")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .contains("json.corrupt-")
            })
            .collect();
        assert_eq!(backups.len(), 1);
        let changed = update_if_changed_at(&path, |root| {
            root["memoryEnabled"] = json!(true);
            true
        })
        .expect("rebuild");
        assert!(changed);
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn locale_update_writes_both_legacy_and_ui_fields() {
        let path = temp_settings_path("locale");
        write_value(&path, &json!({"locale": "zh-CN", "keep": 1})).expect("seed");
        update_locale_at(&path, LocalePreference::JaJp, Locale::JaJp).expect("update ja-JP");
        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
        assert_eq!(raw["locale"], "en-US");
        assert_eq!(raw["localePreference"], "en-US");
        assert_eq!(raw["uiLocale"], "ja-JP");
        assert_eq!(raw["uiLocalePreference"], "ja-JP");
        assert_eq!(raw["keep"], 1);
        let parsed = NativeSettings::from_value(&raw);
        assert_eq!(parsed.locale, Locale::JaJp);
        assert_eq!(parsed.locale_preference, LocalePreference::JaJp);

        // system 偏好下解析为 tr-TR：旧字段写 en-US / system，新字段保留 tr-TR / system。
        update_locale_at(&path, LocalePreference::System, Locale::TrTr).expect("update system");
        let raw_sys: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
        assert_eq!(raw_sys["locale"], "en-US");
        assert_eq!(raw_sys["localePreference"], "system");
        assert_eq!(raw_sys["uiLocale"], "tr-TR");
        assert_eq!(raw_sys["uiLocalePreference"], "system");
        let parsed_sys = NativeSettings::from_value(&raw_sys);
        assert_eq!(parsed_sys.locale, Locale::TrTr);
        assert_eq!(parsed_sys.locale_preference, LocalePreference::System);

        // zh-CN 原样双写。
        update_locale_at(&path, LocalePreference::ZhCn, Locale::ZhCn).expect("update zh-CN");
        let raw_zh: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
        assert_eq!(raw_zh["locale"], "zh-CN");
        assert_eq!(raw_zh["localePreference"], "zh-CN");
        assert_eq!(raw_zh["uiLocale"], "zh-CN");
        assert_eq!(raw_zh["uiLocalePreference"], "zh-CN");
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn parses_terminal_shell_last_section_and_proxy_mode() {
        let settings = NativeSettings::from_value(&json!({
            "integratedTerminalShell": {
                "mode": "shell",
                "dialect": "git-bash",
                "id": "git-bash:C:\\Program Files\\Git\\bin\\bash.exe",
                "label": "Git Bash",
                "path": "C:\\Program Files\\Git\\bin\\bash.exe"
            },
            "lastSettingsSection": " agentBehavior ",
            "httpProxyMode": "system",
            "httpProxy": "http://127.0.0.1:7890"
        }));
        assert_eq!(
            settings.integrated_terminal_shell,
            Some(IntegratedTerminalShellSelection {
                dialect: "git-bash".to_owned(),
                id: "git-bash:C:\\Program Files\\Git\\bin\\bash.exe".to_owned(),
                label: "Git Bash".to_owned(),
                path: "C:\\Program Files\\Git\\bin\\bash.exe".to_owned(),
            })
        );
        assert_eq!(
            settings.last_settings_section.as_deref(),
            Some("agentBehavior")
        );
        // 显式 system 模式压过残留的 httpProxy 地址。
        assert_eq!(settings.resolved_http_proxy_mode(), "system");

        let auto =
            NativeSettings::from_value(&json!({"integratedTerminalShell": {"mode": "auto"}}));
        assert_eq!(auto.integrated_terminal_shell, None);
        let invalid = NativeSettings::from_value(&json!({
            "integratedTerminalShell": {"mode": "shell", "dialect": "powershell", "id": "x", "label": "x", "path": "x"}
        }));
        assert_eq!(invalid.integrated_terminal_shell, None);

        let legacy = NativeSettings::from_value(&json!({"httpProxy": "127.0.0.1:7890"}));
        assert_eq!(legacy.resolved_http_proxy_mode(), "manual");
        assert_eq!(
            NativeSettings::from_value(&json!({})).resolved_http_proxy_mode(),
            "system"
        );
    }

    #[test]
    fn discovers_windows_integrated_terminal_shell_options() {
        let mut env = BTreeMap::new();
        env.insert(
            "ComSpec".to_owned(),
            "C:\\Windows\\System32\\cmd.exe".to_owned(),
        );
        let no_git = discover_integrated_terminal_shell_options(true, &env, &|_| false);
        assert_eq!(no_git.len(), 1);
        assert_eq!(no_git[0].dialect, "cmd");
        assert_eq!(no_git[0].label, "CMD");
        assert_eq!(no_git[0].path, "C:\\Windows\\System32\\cmd.exe");
        assert_eq!(no_git[0].id, "cmd:C:\\Windows\\System32\\cmd.exe");

        let system_git = discover_integrated_terminal_shell_options(true, &env, &|path| {
            path == "C:\\Program Files\\Git\\bin\\bash.exe"
        });
        assert_eq!(system_git.len(), 2);
        assert_eq!(system_git[1].dialect, "git-bash");
        assert_eq!(system_git[1].source, "system");
        assert_eq!(system_git[1].path, "C:\\Program Files\\Git\\bin\\bash.exe");

        let mut path_env = env.clone();
        path_env.insert(
            "PATH".to_owned(),
            "C:\\Tools;D:\\Tools\\Git\\cmd".to_owned(),
        );
        path_env.insert("PATHEXT".to_owned(), ".EXE;.CMD".to_owned());
        let path_git = discover_integrated_terminal_shell_options(true, &path_env, &|path| {
            path == "D:\\Tools\\Git\\cmd\\git.exe" || path == "D:\\Tools\\Git\\bin\\bash.exe"
        });
        assert_eq!(path_git.len(), 2);
        assert_eq!(path_git[1].source, "path");
        assert_eq!(path_git[1].path, "D:\\Tools\\Git\\bin\\bash.exe");

        assert!(
            discover_integrated_terminal_shell_options(false, &env, &|_| true).is_empty(),
            "non-Windows returns no integrated shell options"
        );
    }

    #[test]
    fn computer_use_fields_default_and_parse() {
        let defaults = NativeSettings::default();
        assert!(defaults.computer_use_composer_entry_hidden);
        assert!(!defaults.computer_use_full_access_hint_dismissed);
        let parsed = NativeSettings::from_value(&json!({
            "computerUseComposerEntryHidden": false,
            "computerUseFullAccessHintDismissed": true
        }));
        assert!(!parsed.computer_use_composer_entry_hidden);
        assert!(parsed.computer_use_full_access_hint_dismissed);
        let missing = NativeSettings::from_value(&json!({}));
        assert!(missing.computer_use_composer_entry_hidden);
        assert!(!missing.computer_use_full_access_hint_dismissed);
    }

    #[test]
    fn terminal_shell_and_optional_fields_write_and_remove() {
        let path = temp_settings_path("terminal-shell");
        write_value(&path, &json!({"keep": true})).expect("seed");
        let selection = IntegratedTerminalShellSelection {
            dialect: "cmd".to_owned(),
            id: "cmd:cmd.exe".to_owned(),
            label: "CMD".to_owned(),
            path: "cmd.exe".to_owned(),
        };
        update_if_changed_at(&path, |root| {
            apply_field(root, "integratedTerminalShell", Some(selection.to_json()));
            apply_field(root, "lastSettingsSection", Some(json!("general")));
            true
        })
        .expect("write shell");
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
        assert_eq!(parsed["integratedTerminalShell"]["mode"], "shell");
        assert_eq!(parsed["integratedTerminalShell"]["dialect"], "cmd");
        assert_eq!(parsed["lastSettingsSection"], "general");

        update_if_changed_at(&path, |root| {
            apply_field(root, "integratedTerminalShell", None);
            apply_field(root, "lastSettingsSection", None);
            true
        })
        .expect("clear");
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
        assert!(parsed.get("integratedTerminalShell").is_none());
        assert!(parsed.get("lastSettingsSection").is_none());
        assert_eq!(parsed["keep"], true);
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn update_persistence_fields_round_trip_and_preserve_unknown_keys() {
        let path = temp_settings_path("updater-persist");
        write_value(&path, &json!({"keep": "yes"})).expect("seed");
        update_skipped_update_version_at(
            &path,
            crate::updater::ReleaseChannel::Stable,
            Some("4.3.1"),
        )
        .expect("write stable skip");
        update_skipped_update_version_at(
            &path,
            crate::updater::ReleaseChannel::Preview,
            Some("4.4.0-beta.1"),
        )
        .expect("write preview skip");
        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
        let settings = NativeSettings::from_value(&raw);
        assert_eq!(
            settings
                .skipped_electron_update_versions
                .get(&crate::updater::ReleaseChannel::Stable)
                .map(String::as_str),
            Some("4.3.1")
        );
        assert_eq!(
            settings
                .skipped_electron_update_versions
                .get(&crate::updater::ReleaseChannel::Preview)
                .map(String::as_str),
            Some("4.4.0-beta.1")
        );
        update_skipped_update_version_at(&path, crate::updater::ReleaseChannel::Stable, None)
            .expect("clear stable skip");
        let after: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
        assert_eq!(after["keep"], "yes");
        assert!(
            after["skippedElectronUpdateVersions"]
                .get("stable")
                .is_none()
        );
        assert_eq!(
            after["skippedElectronUpdateVersions"]["preview"],
            "4.4.0-beta.1"
        );
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }
}
