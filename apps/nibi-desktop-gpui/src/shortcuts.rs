//! 快捷键命令表、解析/生效表/冲突检测与 GPUI 按键互转（W2-01）。
//!
//! 命令表与绑定串格式对齐旧桌面 `packages/shared/src/shortcutCommands.ts`：
//! `CmdOrCtrl`/`Ctrl`/`Alt`/`Shift`/`AltGr` + 单字符白名单/命名键，持久化在
//! `setting.json.shortcutBindings`。本模块主要承载纯逻辑，GPUI action 定义放在
//! `shortcut_actions` 子模块，由窗口层登记全局处理器与动态重建 keymap。

use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::Keystroke;

pub mod shortcut_actions {
    use gpui_kit::actions;

    actions!(
        nibi_shortcuts,
        [
            OpenCommandCenter,
            OpenSettings,
            FindInTask,
            ToggleSidebar,
            SwitchTheme,
            ToggleTerminal,
            ToggleSidePane,
            ToggleSidePaneFullView,
            PreviousConversation,
            NextConversation,
            NavigateBack,
            NavigateForward,
            OpenModelMenu,
            CycleSessionMode,
            CycleThoughtLevel,
            NewTask,
            OpenWorkspace,
            CloseActiveContext,
            ZoomIn,
            ZoomOut,
            ResetZoom,
            ComposerSend,
            ComposerInsertNewline,
            ToggleInterfaceMode,
            OpenOnboarding
        ]
    );
}

pub mod shell_actions {
    use gpui_kit::actions;

    actions!(
        nibi_shell,
        [
            ShowAbout,
            CheckForUpdates,
            ShowPreinstalledTools,
            ShowModelTrajectory,
            ShowResourceManager,
            ShowFeedbackCenter,
            ExportLogs,
            ToggleFullScreen,
            MinimizeWindow,
            QuitNibi
        ]
    );
}

use shortcut_actions::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShortcutScope {
    Global,
    Composer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShortcutCommand {
    OpenCommandCenter,
    OpenSettings,
    FindInTask,
    ToggleSidebar,
    SwitchTheme,
    ToggleTerminal,
    ToggleSidePane,
    ToggleSidePaneFullView,
    PreviousConversation,
    NextConversation,
    NavigateBack,
    NavigateForward,
    OpenModelMenu,
    CycleSessionMode,
    CycleThoughtLevel,
    NewTask,
    OpenWorkspace,
    CloseActiveContext,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    ComposerSend,
    ComposerInsertNewline,
    ToggleInterfaceMode,
    OpenOnboarding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutPlatform {
    Apple,
    Other,
}

pub fn current_platform() -> ShortcutPlatform {
    if cfg!(target_os = "macos") {
        ShortcutPlatform::Apple
    } else {
        ShortcutPlatform::Other
    }
}

impl ShortcutCommand {
    pub const ALL: [ShortcutCommand; 25] = [
        Self::OpenCommandCenter,
        Self::OpenSettings,
        Self::FindInTask,
        Self::ToggleSidebar,
        Self::SwitchTheme,
        Self::ToggleTerminal,
        Self::ToggleSidePane,
        Self::ToggleSidePaneFullView,
        Self::PreviousConversation,
        Self::NextConversation,
        Self::NavigateBack,
        Self::NavigateForward,
        Self::OpenModelMenu,
        Self::CycleSessionMode,
        Self::CycleThoughtLevel,
        Self::NewTask,
        Self::OpenWorkspace,
        Self::CloseActiveContext,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ResetZoom,
        Self::ComposerSend,
        Self::ComposerInsertNewline,
        Self::ToggleInterfaceMode,
        Self::OpenOnboarding,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::OpenCommandCenter => "openCommandCenter",
            Self::OpenSettings => "openSettings",
            Self::FindInTask => "findInTask",
            Self::ToggleSidebar => "toggleSidebar",
            Self::SwitchTheme => "switchTheme",
            Self::ToggleTerminal => "toggleTerminal",
            Self::ToggleSidePane => "toggleSidePane",
            Self::ToggleSidePaneFullView => "toggleSidePaneFullView",
            Self::PreviousConversation => "previousConversation",
            Self::NextConversation => "nextConversation",
            Self::NavigateBack => "navigateBack",
            Self::NavigateForward => "navigateForward",
            Self::OpenModelMenu => "openModelMenu",
            Self::CycleSessionMode => "cycleSessionMode",
            Self::CycleThoughtLevel => "cycleThoughtLevel",
            Self::NewTask => "newTask",
            Self::OpenWorkspace => "openWorkspace",
            Self::CloseActiveContext => "closeActiveContext",
            Self::ZoomIn => "zoomIn",
            Self::ZoomOut => "zoomOut",
            Self::ResetZoom => "resetZoom",
            Self::ComposerSend => "composerSend",
            Self::ComposerInsertNewline => "composerInsertNewline",
            Self::ToggleInterfaceMode => "toggleInterfaceMode",
            Self::OpenOnboarding => "openOnboarding",
        }
    }

    pub fn scope(self) -> ShortcutScope {
        match self {
            Self::ComposerSend | Self::ComposerInsertNewline => ShortcutScope::Composer,
            _ => ShortcutScope::Global,
        }
    }

    pub fn default_bindings(self) -> &'static [&'static str] {
        match self {
            Self::OpenCommandCenter => &["CmdOrCtrl+k", "CmdOrCtrl+Shift+p"],
            Self::OpenSettings => &["CmdOrCtrl+,"],
            Self::FindInTask => &["CmdOrCtrl+f"],
            Self::ToggleSidebar => &["CmdOrCtrl+b"],
            Self::SwitchTheme => &["CmdOrCtrl+Shift+l"],
            Self::ToggleTerminal => &["CmdOrCtrl+j"],
            Self::ToggleSidePane => &["CmdOrCtrl+Alt+b"],
            Self::ToggleSidePaneFullView => &["CmdOrCtrl+Shift+f"],
            Self::PreviousConversation => &["CmdOrCtrl+Shift+["],
            Self::NextConversation => &["CmdOrCtrl+Shift+]"],
            Self::NavigateBack => &["CmdOrCtrl+["],
            Self::NavigateForward => &["CmdOrCtrl+]"],
            Self::OpenModelMenu => &["Ctrl+m"],
            Self::CycleSessionMode => &["Ctrl+Shift+m"],
            Self::CycleThoughtLevel => &["Ctrl+t"],
            Self::NewTask => &["CmdOrCtrl+n"],
            Self::OpenWorkspace => &["CmdOrCtrl+o"],
            Self::CloseActiveContext => &["CmdOrCtrl+w"],
            Self::ZoomIn => &["CmdOrCtrl+="],
            Self::ZoomOut => &["CmdOrCtrl+-"],
            Self::ResetZoom => &["CmdOrCtrl+0"],
            Self::ComposerSend => &["Enter"],
            Self::ComposerInsertNewline => &["Shift+Enter"],
            Self::ToggleInterfaceMode => &["CmdOrCtrl+Shift+u"],
            Self::OpenOnboarding => &["CmdOrCtrl+Shift+o"],
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::OpenCommandCenter => "settings.shortcuts.command.openCommandCenter",
            Self::OpenSettings => "settings.shortcuts.command.openSettings",
            Self::FindInTask => "settings.shortcuts.command.findInTask",
            Self::ToggleSidebar => "settings.shortcuts.command.toggleSidebar",
            Self::SwitchTheme => "settings.shortcuts.command.switchTheme",
            Self::ToggleTerminal => "settings.shortcuts.command.toggleTerminal",
            Self::ToggleSidePane => "settings.shortcuts.command.toggleSidePane",
            Self::ToggleSidePaneFullView => "settings.shortcuts.command.toggleSidePaneFullView",
            Self::PreviousConversation => "settings.shortcuts.command.previousConversation",
            Self::NextConversation => "settings.shortcuts.command.nextConversation",
            Self::NavigateBack => "settings.shortcuts.command.navigateBack",
            Self::NavigateForward => "settings.shortcuts.command.navigateForward",
            Self::OpenModelMenu => "settings.shortcuts.command.openModelMenu",
            Self::CycleSessionMode => "settings.shortcuts.command.cycleSessionMode",
            Self::CycleThoughtLevel => "settings.shortcuts.command.cycleThoughtLevel",
            Self::NewTask => "settings.shortcuts.command.newTask",
            Self::OpenWorkspace => "settings.shortcuts.command.openWorkspace",
            Self::CloseActiveContext => "settings.shortcuts.command.closeActiveContext",
            Self::ZoomIn => "settings.shortcuts.command.zoomIn",
            Self::ZoomOut => "settings.shortcuts.command.zoomOut",
            Self::ResetZoom => "settings.shortcuts.command.resetZoom",
            Self::ComposerSend => "settings.shortcuts.command.composerSend",
            Self::ComposerInsertNewline => "settings.shortcuts.command.composerInsertNewline",
            Self::ToggleInterfaceMode => "settings.shortcuts.command.toggleInterfaceMode",
            Self::OpenOnboarding => "settings.shortcuts.command.openOnboarding",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedShortcutBinding {
    pub cmd_or_ctrl: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub alt_gr: bool,
    pub key: String,
}

type ModifierFlagFn = fn(&ParsedShortcutBinding) -> bool;

const MODIFIER_ORDER: [(&str, ModifierFlagFn); 5] = [
    ("CmdOrCtrl", |parsed| parsed.cmd_or_ctrl),
    ("Ctrl", |parsed| parsed.ctrl),
    ("Alt", |parsed| parsed.alt),
    ("Shift", |parsed| parsed.shift),
    ("AltGr", |parsed| parsed.alt_gr),
];

fn normalize_shortcut_key(raw_key: &str) -> Option<String> {
    let aliased = match raw_key {
        "Plus" | "Equal" => "=",
        "Minus" => "-",
        other => other,
    };
    if is_single_char_key(aliased) {
        return Some(aliased.to_owned());
    }
    if is_named_key(aliased) {
        return Some(aliased.to_owned());
    }
    None
}

fn is_single_char_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    bytes.len() == 1
        && matches!(
            bytes[0],
            b'a'..=b'z'
                | b'0'..=b'9'
                | b'['
                | b']'
                | b'='
                | b'-'
                | b','
                | b'.'
                | b'/'
                | b';'
                | b'\''
                | b'\\'
                | b'`'
        )
}

fn is_named_key(key: &str) -> bool {
    matches!(
        key,
        "F1" | "F2"
            | "F3"
            | "F4"
            | "F5"
            | "F6"
            | "F7"
            | "F8"
            | "F9"
            | "F10"
            | "F11"
            | "F12"
            | "ArrowUp"
            | "ArrowDown"
            | "ArrowLeft"
            | "ArrowRight"
            | "Home"
            | "End"
            | "PageUp"
            | "PageDown"
            | "Delete"
            | "Insert"
            | "Enter"
    )
}

pub fn parse_shortcut_binding(binding: &str) -> Option<ParsedShortcutBinding> {
    let tokens: Vec<&str> = binding.split('+').collect();
    let key_token = *tokens.last()?;
    if key_token.is_empty() {
        return None;
    }
    let mut parsed = ParsedShortcutBinding {
        cmd_or_ctrl: false,
        ctrl: false,
        alt: false,
        shift: false,
        alt_gr: false,
        key: String::new(),
    };
    for token in &tokens[..tokens.len() - 1] {
        let slot = match *token {
            "CmdOrCtrl" => &mut parsed.cmd_or_ctrl,
            "Ctrl" => &mut parsed.ctrl,
            "Alt" => &mut parsed.alt,
            "Shift" => &mut parsed.shift,
            "AltGr" => &mut parsed.alt_gr,
            _ => return None,
        };
        if *slot {
            return None;
        }
        *slot = true;
    }
    parsed.key = normalize_shortcut_key(key_token)?;
    Some(parsed)
}

pub fn serialize_shortcut_binding(parsed: &ParsedShortcutBinding) -> Option<String> {
    let key = normalize_shortcut_key(&parsed.key)?;
    let mut parts = Vec::new();
    for (name, enabled) in MODIFIER_ORDER {
        if enabled(parsed) {
            parts.push(name);
        }
    }
    parts.push(&key);
    Some(parts.join("+"))
}

#[cfg(test)]
pub fn is_valid_shortcut_binding(binding: &str) -> bool {
    parse_shortcut_binding(binding)
        .and_then(|parsed| serialize_shortcut_binding(&parsed))
        .is_some_and(|canonical| canonical == binding)
}

pub fn resolve_effective_bindings(
    overrides: &BTreeMap<String, Vec<String>>,
) -> BTreeMap<ShortcutCommand, Vec<String>> {
    let mut effective = BTreeMap::new();
    for command in ShortcutCommand::ALL {
        let default_bindings: Vec<String> = command
            .default_bindings()
            .iter()
            .map(|binding| (*binding).to_owned())
            .collect();
        let Some(override_bindings) = overrides.get(command.id()) else {
            effective.insert(command, default_bindings);
            continue;
        };
        let valid: Vec<String> = override_bindings
            .iter()
            .filter(|binding| parse_shortcut_binding(binding).is_some())
            .cloned()
            .collect();
        if !override_bindings.is_empty() && valid.is_empty() {
            crate::logging::warn(
                "shortcuts",
                &format!(
                    "覆盖绑定全部非法，回退默认：command={} override={override_bindings:?}",
                    command.id()
                ),
            );
            effective.insert(command, default_bindings);
            continue;
        }
        if valid.len() != override_bindings.len() {
            crate::logging::warn(
                "shortcuts",
                &format!(
                    "忽略非法覆盖条目：command={} override={override_bindings:?}",
                    command.id()
                ),
            );
        }
        effective.insert(command, valid);
    }
    effective
}

fn canonical_binding_key(binding: &str, platform: ShortcutPlatform) -> Option<String> {
    let parsed = parse_shortcut_binding(binding)?;
    match platform {
        ShortcutPlatform::Apple => Some(format!(
            "{}{}{}{}:{}",
            u8::from(parsed.cmd_or_ctrl || parsed.alt_gr),
            u8::from(parsed.ctrl),
            u8::from(parsed.alt || parsed.alt_gr),
            u8::from(parsed.shift),
            parsed.key
        )),
        ShortcutPlatform::Other => Some(format!(
            "{}{}{}:{}",
            u8::from(parsed.cmd_or_ctrl || parsed.ctrl || parsed.alt_gr),
            u8::from(parsed.alt || parsed.alt_gr),
            u8::from(parsed.shift),
            parsed.key
        )),
    }
}

pub fn is_same_physical_binding(a: &str, b: &str, platform: ShortcutPlatform) -> bool {
    canonical_binding_key(a, platform)
        .zip(canonical_binding_key(b, platform))
        .is_some_and(|(left, right)| left == right)
}

fn reserved_bindings() -> Vec<String> {
    let mut reserved = Vec::new();
    for key in ["c", "v", "x", "z", "a", "y", "s", "p", "l"] {
        reserved.push(format!("CmdOrCtrl+{key}"));
    }
    reserved.push("CmdOrCtrl+Shift+z".to_owned());
    for binding in [
        "CmdOrCtrl+r",
        "CmdOrCtrl+Shift+r",
        "CmdOrCtrl+Shift+i",
        "CmdOrCtrl+Shift+j",
        "CmdOrCtrl+Shift+c",
    ] {
        reserved.push(binding.to_owned());
    }
    for index in 1..=12 {
        reserved.push(format!("F{index}"));
        reserved.push(format!("CmdOrCtrl+F{index}"));
        reserved.push(format!("CmdOrCtrl+Shift+F{index}"));
    }
    for arrow in ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"] {
        reserved.push(arrow.to_owned());
    }
    reserved.push("Enter".to_owned());
    reserved
}

fn reserved_canonical_keys(platform: ShortcutPlatform) -> BTreeSet<String> {
    reserved_bindings()
        .iter()
        .filter_map(|binding| canonical_binding_key(binding, platform))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShortcutConflict {
    Reserved {
        binding: String,
    },
    Occupied {
        owner: ShortcutCommand,
        binding: String,
    },
}

pub fn check_shortcut_binding_conflict(
    command: ShortcutCommand,
    new_binding: &str,
    overrides: &BTreeMap<String, Vec<String>>,
    platform: ShortcutPlatform,
) -> Option<ShortcutConflict> {
    let new_key = canonical_binding_key(new_binding, platform);
    if platform == ShortcutPlatform::Apple && new_binding == "CmdOrCtrl+m" {
        return Some(ShortcutConflict::Reserved {
            binding: new_binding.to_owned(),
        });
    }
    if command.scope() == ShortcutScope::Global
        && new_key
            .as_ref()
            .is_some_and(|key| reserved_canonical_keys(platform).contains(key))
    {
        return Some(ShortcutConflict::Reserved {
            binding: new_binding.to_owned(),
        });
    }
    let effective = resolve_effective_bindings(overrides);
    for entry in ShortcutCommand::ALL {
        if entry == command || entry.scope() != command.scope() {
            continue;
        }
        for binding in effective.get(&entry).into_iter().flatten() {
            let candidate = canonical_binding_key(binding, platform);
            if new_key.is_some() && candidate == new_key {
                return Some(ShortcutConflict::Occupied {
                    owner: entry,
                    binding: new_binding.to_owned(),
                });
            }
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutRecordMode {
    Replace { index: Option<usize> },
    Add,
}

pub fn build_overrides_after_steal(
    overrides: &BTreeMap<String, Vec<String>>,
    command: ShortcutCommand,
    new_binding: &str,
    mode: Option<ShortcutRecordMode>,
    platform: ShortcutPlatform,
) -> BTreeMap<String, Vec<String>> {
    let new_key = canonical_binding_key(new_binding, platform);
    let effective = resolve_effective_bindings(overrides);
    let mut next = overrides.clone();
    let current = effective.get(&command).cloned().unwrap_or_default();
    let written = match mode {
        Some(ShortcutRecordMode::Replace { index: Some(index) }) => current
            .iter()
            .enumerate()
            .map(|(position, binding)| {
                if position == index {
                    new_binding.to_owned()
                } else {
                    binding.clone()
                }
            })
            .collect::<Vec<_>>(),
        Some(ShortcutRecordMode::Add) | Some(ShortcutRecordMode::Replace { index: None }) => {
            let mut bindings = current;
            bindings.push(new_binding.to_owned());
            bindings
        }
        None => vec![new_binding.to_owned()],
    };
    next.insert(command.id().to_owned(), written);
    for entry in ShortcutCommand::ALL {
        if entry == command || entry.scope() != command.scope() {
            continue;
        }
        let Some(entry_bindings) = effective.get(&entry) else {
            continue;
        };
        let remaining: Vec<String> = entry_bindings
            .iter()
            .filter(|binding| {
                let candidate = canonical_binding_key(binding, platform);
                new_key.is_none() || candidate != new_key
            })
            .cloned()
            .collect();
        if remaining.len() != entry_bindings.len() {
            next.insert(entry.id().to_owned(), remaining);
        }
    }
    next
}

pub fn build_overrides_after_append(
    overrides: &BTreeMap<String, Vec<String>>,
    command: ShortcutCommand,
    new_binding: &str,
) -> BTreeMap<String, Vec<String>> {
    let effective = resolve_effective_bindings(overrides);
    let mut next = overrides.clone();
    let mut bindings = effective.get(&command).cloned().unwrap_or_default();
    bindings.push(new_binding.to_owned());
    next.insert(command.id().to_owned(), bindings);
    next
}

pub fn build_overrides_without_binding_at(
    overrides: &BTreeMap<String, Vec<String>>,
    command: ShortcutCommand,
    binding_index: usize,
) -> BTreeMap<String, Vec<String>> {
    let effective = resolve_effective_bindings(overrides);
    let mut next = overrides.clone();
    let bindings: Vec<String> = effective
        .get(&command)
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(index, _)| *index != binding_index)
        .map(|(_, binding)| binding.clone())
        .collect();
    next.insert(command.id().to_owned(), bindings);
    next
}

pub fn build_overrides_with_binding_at(
    overrides: &BTreeMap<String, Vec<String>>,
    command: ShortcutCommand,
    binding_index: usize,
    new_binding: &str,
) -> BTreeMap<String, Vec<String>> {
    let effective = resolve_effective_bindings(overrides);
    let mut next = overrides.clone();
    let bindings: Vec<String> = effective
        .get(&command)
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, binding)| {
            if index == binding_index {
                new_binding.to_owned()
            } else {
                binding.clone()
            }
        })
        .collect();
    next.insert(command.id().to_owned(), bindings);
    next
}

/// 清空该命令全部绑定 = 显式空数组（未分配，不回退默认）。
pub fn build_overrides_cleared(
    overrides: &BTreeMap<String, Vec<String>>,
    command: ShortcutCommand,
) -> BTreeMap<String, Vec<String>> {
    let mut next = overrides.clone();
    next.insert(command.id().to_owned(), Vec::new());
    next
}

/// 删除命令覆盖、恢复默认；默认键被同作用域其他命令占用时报冲突且不落盘。
pub fn build_overrides_restored_default(
    overrides: &BTreeMap<String, Vec<String>>,
    command: ShortcutCommand,
    platform: ShortcutPlatform,
) -> Result<BTreeMap<String, Vec<String>>, ShortcutConflict> {
    if !overrides.contains_key(command.id()) {
        return Ok(overrides.clone());
    }
    for default_binding in command.default_bindings() {
        if let Some(conflict) =
            check_shortcut_binding_conflict(command, default_binding, overrides, platform)
            && let ShortcutConflict::Occupied { .. } = conflict
        {
            return Err(conflict);
        }
    }
    let mut next = overrides.clone();
    next.remove(command.id());
    Ok(next)
}

pub fn format_binding_label_parts(binding: &str, platform: ShortcutPlatform) -> Vec<String> {
    let Some(parsed) = parse_shortcut_binding(binding) else {
        return vec![binding.to_owned()];
    };
    let display_key = if parsed.key == "=" {
        "+".to_owned()
    } else if parsed.key.len() == 1 {
        parsed.key.to_ascii_uppercase()
    } else {
        parsed.key.clone()
    };
    match platform {
        ShortcutPlatform::Apple => {
            let mut parts = Vec::new();
            if parsed.alt_gr {
                parts.push("⌃".to_owned());
                parts.push("⌥".to_owned());
            } else {
                if parsed.ctrl {
                    parts.push("⌃".to_owned());
                }
                if parsed.alt {
                    parts.push("⌥".to_owned());
                }
            }
            if parsed.shift {
                parts.push("⇧".to_owned());
            }
            if parsed.cmd_or_ctrl {
                parts.push("⌘".to_owned());
            }
            parts.push(display_key);
            parts
        }
        ShortcutPlatform::Other => {
            let mut parts = Vec::new();
            if parsed.cmd_or_ctrl || parsed.ctrl {
                parts.push("Ctrl".to_owned());
            }
            if parsed.alt_gr || parsed.alt {
                parts.push("Alt".to_owned());
            }
            if parsed.shift {
                parts.push("Shift".to_owned());
            }
            parts.push(display_key);
            parts
        }
    }
}

pub fn format_binding_label(binding: &str, platform: ShortcutPlatform) -> String {
    format_binding_label_parts(binding, platform).join(match platform {
        ShortcutPlatform::Apple => " ",
        ShortcutPlatform::Other => "+",
    })
}

pub fn is_shift_only_printable_binding(binding: &str) -> bool {
    parse_shortcut_binding(binding).is_some_and(|parsed| {
        !parsed.cmd_or_ctrl
            && !parsed.ctrl
            && !parsed.alt
            && !parsed.alt_gr
            && parsed.shift
            && parsed.key.len() == 1
    })
}

fn gpui_key_name(key: &str) -> Option<&'static str> {
    Some(match key {
        "ArrowUp" => "up",
        "ArrowDown" => "down",
        "ArrowLeft" => "left",
        "ArrowRight" => "right",
        "Home" => "home",
        "End" => "end",
        "PageUp" => "pageup",
        "PageDown" => "pagedown",
        "Delete" => "delete",
        "Insert" => "insert",
        "Enter" => "enter",
        "F1" => "f1",
        "F2" => "f2",
        "F3" => "f3",
        "F4" => "f4",
        "F5" => "f5",
        "F6" => "f6",
        "F7" => "f7",
        "F8" => "f8",
        "F9" => "f9",
        "F10" => "f10",
        "F11" => "f11",
        "F12" => "f12",
        other if is_single_char_key(other) => {
            // 单字符键返回自身；这里用动态泄露不现实，改为在调用处处理。
            let _ = other;
            return None;
        }
        _ => return None,
    })
}

/// 把持久化绑定串转换为 GPUI keymap keystroke 串（如 `CmdOrCtrl+Shift+p` → `secondary-shift-p`）。
pub fn to_gpui_keystroke(binding: &str, platform: ShortcutPlatform) -> Option<String> {
    let parsed = parse_shortcut_binding(binding)?;
    let mut parts: Vec<String> = Vec::new();
    let (primary, ctrl, alt, shift) = match platform {
        ShortcutPlatform::Apple => (
            parsed.cmd_or_ctrl || parsed.alt_gr,
            parsed.ctrl && !parsed.alt_gr,
            parsed.alt || parsed.alt_gr,
            parsed.shift,
        ),
        ShortcutPlatform::Other => (
            parsed.cmd_or_ctrl || parsed.ctrl || parsed.alt_gr,
            false,
            parsed.alt || parsed.alt_gr,
            parsed.shift,
        ),
    };
    if primary {
        parts.push("secondary".to_owned());
    }
    if ctrl {
        parts.push("ctrl".to_owned());
    }
    if alt {
        parts.push("alt".to_owned());
    }
    if shift {
        parts.push("shift".to_owned());
    }
    if parsed.key.len() == 1 {
        parts.push(parsed.key);
    } else {
        parts.push(gpui_key_name(&parsed.key)?.to_owned());
    }
    Some(parts.join("-"))
}

/// 录制输入（与 GPUI Keystroke 解耦，便于单测）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutKeyInput {
    pub key: String,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub platform: bool,
    pub function: bool,
    pub is_held: bool,
}

impl ShortcutKeyInput {
    pub fn from_gpui(keystroke: &Keystroke, is_held: bool) -> Self {
        Self {
            key: keystroke.key.clone(),
            control: keystroke.modifiers.control,
            alt: keystroke.modifiers.alt,
            shift: keystroke.modifiers.shift,
            platform: keystroke.modifiers.platform,
            function: keystroke.modifiers.function,
            is_held,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShortcutRecordResult {
    Pending,
    Binding(String),
    InvalidNoModifier,
    InvalidKey,
}

fn normalize_gpui_event_key(raw_key: &str) -> Option<String> {
    let lower = raw_key.to_ascii_lowercase();
    match lower.as_str() {
        "up" => Some("ArrowUp".to_owned()),
        "down" => Some("ArrowDown".to_owned()),
        "left" => Some("ArrowLeft".to_owned()),
        "right" => Some("ArrowRight".to_owned()),
        "home" => Some("Home".to_owned()),
        "end" => Some("End".to_owned()),
        "pageup" => Some("PageUp".to_owned()),
        "pagedown" => Some("PageDown".to_owned()),
        "delete" => Some("Delete".to_owned()),
        "insert" => Some("Insert".to_owned()),
        "enter" => Some("Enter".to_owned()),
        "f1" | "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11" | "f12" => {
            Some(format!("F{}", &lower[1..]))
        }
        _ => {
            if raw_key.len() == 1
                && raw_key
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric())
            {
                Some(lower)
            } else if raw_key.len() == 1 {
                let lowered = raw_key.to_ascii_lowercase();
                is_single_char_key(&lowered).then_some(lowered)
            } else {
                None
            }
        }
    }
}

pub fn record_shortcut_binding(
    input: &ShortcutKeyInput,
    platform: ShortcutPlatform,
) -> ShortcutRecordResult {
    if input.is_held {
        return ShortcutRecordResult::Pending;
    }
    if input.key.is_empty() || is_modifier_only_key(&input.key) {
        return ShortcutRecordResult::Pending;
    }
    if is_cancel_recording_key(&input.key) || input.key.eq_ignore_ascii_case("backspace") {
        return ShortcutRecordResult::InvalidKey;
    }
    let Some(key) = normalize_gpui_event_key(&input.key) else {
        return ShortcutRecordResult::InvalidKey;
    };
    let has_modifier = input.platform || input.control || input.alt || input.shift;
    let named = key.len() > 1;
    if !has_modifier && !named {
        return ShortcutRecordResult::InvalidNoModifier;
    }
    let parsed = match platform {
        ShortcutPlatform::Apple => ParsedShortcutBinding {
            cmd_or_ctrl: input.platform && !input.control,
            ctrl: input.control && !input.platform,
            alt: input.alt,
            shift: input.shift,
            alt_gr: false,
            key,
        },
        ShortcutPlatform::Other => ParsedShortcutBinding {
            cmd_or_ctrl: input.control && !input.platform,
            ctrl: false,
            alt: input.alt,
            shift: input.shift,
            alt_gr: false,
            key,
        },
    };
    if (input.platform || input.control) && !parsed.cmd_or_ctrl && !parsed.ctrl {
        return ShortcutRecordResult::InvalidKey;
    }
    match serialize_shortcut_binding(&parsed) {
        Some(binding) => ShortcutRecordResult::Binding(binding),
        None => ShortcutRecordResult::InvalidKey,
    }
}

/// 录制态判断是否为取消键（Esc / Escape）。
pub fn is_cancel_recording_key(key: &str) -> bool {
    key.eq_ignore_ascii_case("escape") || key.eq_ignore_ascii_case("esc")
}

/// 录制态判断是否为纯修饰键；单独按下不得产生快捷键绑定。
pub fn is_modifier_only_key(key: &str) -> bool {
    is_gpui_modifier_key(key)
}

fn is_gpui_modifier_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "shift"
            | "shiftleft"
            | "shiftright"
            | "shift_l"
            | "shift_r"
            | "control"
            | "controlleft"
            | "controlright"
            | "control_l"
            | "control_r"
            | "ctrl"
            | "alt"
            | "altleft"
            | "altright"
            | "alt_l"
            | "alt_r"
            | "altgr"
            | "meta"
            | "metaleft"
            | "metaright"
            | "meta_l"
            | "meta_r"
            | "super"
            | "superleft"
            | "superright"
            | "super_l"
            | "super_r"
            | "platform"
            | "command"
            | "cmd"
            | "option"
            | "opt"
            | "function"
    )
}

pub fn action_for(command: ShortcutCommand) -> Box<dyn gpui_kit::Action> {
    match command {
        ShortcutCommand::OpenCommandCenter => Box::new(OpenCommandCenter),
        ShortcutCommand::OpenSettings => Box::new(OpenSettings),
        ShortcutCommand::FindInTask => Box::new(FindInTask),
        ShortcutCommand::ToggleSidebar => Box::new(ToggleSidebar),
        ShortcutCommand::SwitchTheme => Box::new(SwitchTheme),
        ShortcutCommand::ToggleTerminal => Box::new(ToggleTerminal),
        ShortcutCommand::ToggleSidePane => Box::new(ToggleSidePane),
        ShortcutCommand::ToggleSidePaneFullView => Box::new(ToggleSidePaneFullView),
        ShortcutCommand::PreviousConversation => Box::new(PreviousConversation),
        ShortcutCommand::NextConversation => Box::new(NextConversation),
        ShortcutCommand::NavigateBack => Box::new(NavigateBack),
        ShortcutCommand::NavigateForward => Box::new(NavigateForward),
        ShortcutCommand::OpenModelMenu => Box::new(OpenModelMenu),
        ShortcutCommand::CycleSessionMode => Box::new(CycleSessionMode),
        ShortcutCommand::CycleThoughtLevel => Box::new(CycleThoughtLevel),
        ShortcutCommand::NewTask => Box::new(NewTask),
        ShortcutCommand::OpenWorkspace => Box::new(OpenWorkspace),
        ShortcutCommand::CloseActiveContext => Box::new(CloseActiveContext),
        ShortcutCommand::ZoomIn => Box::new(ZoomIn),
        ShortcutCommand::ZoomOut => Box::new(ZoomOut),
        ShortcutCommand::ResetZoom => Box::new(ResetZoom),
        ShortcutCommand::ComposerSend => Box::new(ComposerSend),
        ShortcutCommand::ComposerInsertNewline => Box::new(ComposerInsertNewline),
        ShortcutCommand::ToggleInterfaceMode => Box::new(ToggleInterfaceMode),
        ShortcutCommand::OpenOnboarding => Box::new(OpenOnboarding),
    }
}

pub fn is_shell_action(action: &dyn gpui_kit::Action) -> bool {
    ShortcutCommand::ALL
        .into_iter()
        .any(|command| action.partial_eq(&*action_for(command)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overrides(entries: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
        entries
            .iter()
            .map(|(id, bindings)| {
                (
                    (*id).to_owned(),
                    bindings
                        .iter()
                        .map(|binding| (*binding).to_owned())
                        .collect(),
                )
            })
            .collect()
    }

    #[test]
    fn parses_serializes_and_validates_bindings() {
        let parsed = parse_shortcut_binding("Shift+CmdOrCtrl+p").expect("parse");
        assert!(parsed.cmd_or_ctrl && parsed.shift && !parsed.ctrl);
        assert_eq!(parsed.key, "p");
        assert_eq!(
            serialize_shortcut_binding(&parsed).as_deref(),
            Some("CmdOrCtrl+Shift+p")
        );
        assert!(is_valid_shortcut_binding("CmdOrCtrl+Shift+p"));
        assert!(!is_valid_shortcut_binding("Shift+CmdOrCtrl+p"));
        assert!(parse_shortcut_binding("CmdOrCtrl++").is_none());
        assert!(parse_shortcut_binding("CmdOrCtrl+P").is_none());
        assert!(parse_shortcut_binding("Ctrl+Ctrl+p").is_none());
        assert!(parse_shortcut_binding("Meta+k").is_none());
        assert_eq!(normalize_shortcut_key("Plus").as_deref(), Some("="));
        assert_eq!(normalize_shortcut_key("Minus").as_deref(), Some("-"));
        assert!(is_valid_shortcut_binding("CmdOrCtrl+="));
        assert!(is_valid_shortcut_binding("CmdOrCtrl+-"));
        assert!(is_valid_shortcut_binding("CmdOrCtrl+Shift+["));
        assert!(is_valid_shortcut_binding("Enter"));
        assert!(is_valid_shortcut_binding("Shift+Enter"));
        assert!(is_valid_shortcut_binding("F12"));
        assert!(is_valid_shortcut_binding("CmdOrCtrl+Alt+ArrowUp"));
        assert!(!is_valid_shortcut_binding("cmdorctrl+k"));
    }

    #[test]
    fn command_table_matches_old_count_and_defaults() {
        assert_eq!(ShortcutCommand::ALL.len(), 25);
        assert_eq!(
            ShortcutCommand::OpenCommandCenter.default_bindings(),
            &["CmdOrCtrl+k", "CmdOrCtrl+Shift+p"]
        );
        assert_eq!(
            ShortcutCommand::ComposerSend.scope(),
            ShortcutScope::Composer
        );
        for command in ShortcutCommand::ALL {
            assert!(
                command
                    .default_bindings()
                    .iter()
                    .all(|binding| parse_shortcut_binding(binding).is_some())
            );
            assert!(!command.label_key().is_empty());
        }
    }

    #[test]
    fn resolves_effective_bindings_with_override_semantics() {
        let effective = resolve_effective_bindings(&overrides(&[
            ("openSettings", &["CmdOrCtrl+Shift+,"]),
            ("newTask", &[]),
            ("zoomIn", &["bogus"]),
        ]));
        assert_eq!(
            effective.get(&ShortcutCommand::OpenSettings),
            Some(&vec!["CmdOrCtrl+Shift+,".to_owned()])
        );
        assert_eq!(effective.get(&ShortcutCommand::NewTask), Some(&vec![]));
        assert_eq!(
            effective.get(&ShortcutCommand::ZoomIn),
            Some(&vec!["CmdOrCtrl+=".to_owned()])
        );
        let mixed =
            resolve_effective_bindings(&overrides(&[("findInTask", &["CmdOrCtrl+f", "bogus"])]));
        assert_eq!(
            mixed.get(&ShortcutCommand::FindInTask),
            Some(&vec!["CmdOrCtrl+f".to_owned()])
        );
    }

    #[test]
    fn enforces_reserved_bindings_and_scope_isolation() {
        let empty = BTreeMap::new();
        assert_eq!(
            check_shortcut_binding_conflict(
                ShortcutCommand::OpenSettings,
                "CmdOrCtrl+c",
                &empty,
                ShortcutPlatform::Other
            ),
            Some(ShortcutConflict::Reserved {
                binding: "CmdOrCtrl+c".to_owned()
            })
        );
        assert!(matches!(
            check_shortcut_binding_conflict(
                ShortcutCommand::OpenSettings,
                "Enter",
                &empty,
                ShortcutPlatform::Other
            ),
            Some(ShortcutConflict::Reserved { .. })
        ));
        // composer 作用域不受 global 保留键 Enter 限制
        assert_eq!(
            check_shortcut_binding_conflict(
                ShortcutCommand::ComposerSend,
                "Enter",
                &empty,
                ShortcutPlatform::Other
            ),
            None
        );
        // macOS 菜单保留键对所有作用域生效
        assert_eq!(
            check_shortcut_binding_conflict(
                ShortcutCommand::ComposerSend,
                "CmdOrCtrl+m",
                &empty,
                ShortcutPlatform::Apple
            ),
            Some(ShortcutConflict::Reserved {
                binding: "CmdOrCtrl+m".to_owned()
            })
        );
        // 同作用域占用 + 物理等价
        assert_eq!(
            check_shortcut_binding_conflict(
                ShortcutCommand::OpenSettings,
                "CmdOrCtrl+n",
                &empty,
                ShortcutPlatform::Other
            ),
            Some(ShortcutConflict::Occupied {
                owner: ShortcutCommand::NewTask,
                binding: "CmdOrCtrl+n".to_owned()
            })
        );
        assert_eq!(
            check_shortcut_binding_conflict(
                ShortcutCommand::OpenSettings,
                "CmdOrCtrl+m",
                &empty,
                ShortcutPlatform::Other
            ),
            Some(ShortcutConflict::Occupied {
                owner: ShortcutCommand::OpenModelMenu,
                binding: "CmdOrCtrl+m".to_owned()
            })
        );
        // 跨作用域同键不算冲突
        assert_eq!(
            check_shortcut_binding_conflict(
                ShortcutCommand::ComposerSend,
                "CmdOrCtrl+f",
                &empty,
                ShortcutPlatform::Other
            ),
            None
        );
        assert!(is_same_physical_binding(
            "Ctrl+m",
            "CmdOrCtrl+m",
            ShortcutPlatform::Other
        ));
        assert!(!is_same_physical_binding(
            "Ctrl+m",
            "CmdOrCtrl+m",
            ShortcutPlatform::Apple
        ));
    }

    #[test]
    fn steal_append_remove_replace_clear_and_restore() {
        let empty = BTreeMap::new();
        let stolen = build_overrides_after_steal(
            &empty,
            ShortcutCommand::OpenSettings,
            "CmdOrCtrl+n",
            None,
            ShortcutPlatform::Other,
        );
        assert_eq!(
            stolen.get("openSettings"),
            Some(&vec!["CmdOrCtrl+n".to_owned()])
        );
        assert_eq!(stolen.get("newTask"), Some(&vec![]));

        let row_replace = build_overrides_after_steal(
            &overrides(&[("openCommandCenter", &["CmdOrCtrl+k", "CmdOrCtrl+Shift+p"])]),
            ShortcutCommand::OpenSettings,
            "CmdOrCtrl+Shift+p",
            Some(ShortcutRecordMode::Replace { index: None }),
            ShortcutPlatform::Other,
        );
        assert_eq!(
            row_replace.get("openSettings"),
            Some(&vec![
                "CmdOrCtrl+,".to_owned(),
                "CmdOrCtrl+Shift+p".to_owned()
            ])
        );
        assert_eq!(
            row_replace.get("openCommandCenter"),
            Some(&vec!["CmdOrCtrl+k".to_owned()])
        );

        let appended = build_overrides_after_append(
            &empty,
            ShortcutCommand::OpenSettings,
            "CmdOrCtrl+Shift+,",
        );
        assert_eq!(
            appended.get("openSettings"),
            Some(&vec![
                "CmdOrCtrl+,".to_owned(),
                "CmdOrCtrl+Shift+,".to_owned()
            ])
        );
        let replaced = build_overrides_with_binding_at(
            &empty,
            ShortcutCommand::OpenSettings,
            0,
            "CmdOrCtrl+Shift+,",
        );
        assert_eq!(
            replaced.get("openSettings"),
            Some(&vec!["CmdOrCtrl+Shift+,".to_owned()])
        );
        let removed = build_overrides_without_binding_at(
            &overrides(&[("openCommandCenter", &["CmdOrCtrl+k", "CmdOrCtrl+Shift+p"])]),
            ShortcutCommand::OpenCommandCenter,
            0,
        );
        assert_eq!(
            removed.get("openCommandCenter"),
            Some(&vec!["CmdOrCtrl+Shift+p".to_owned()])
        );
        let cleared = build_overrides_cleared(&empty, ShortcutCommand::NewTask);
        assert_eq!(cleared.get("newTask"), Some(&vec![]));

        let blocked = build_overrides_restored_default(
            &overrides(&[
                ("newTask", &["CmdOrCtrl+Shift+n"]),
                ("openSettings", &["CmdOrCtrl+n"]),
            ]),
            ShortcutCommand::NewTask,
            ShortcutPlatform::Other,
        );
        assert!(matches!(blocked, Err(ShortcutConflict::Occupied { .. })));
        let restored = build_overrides_restored_default(
            &overrides(&[("newTask", &["CmdOrCtrl+Shift+n"])]),
            ShortcutCommand::NewTask,
            ShortcutPlatform::Other,
        )
        .expect("restore");
        assert!(!restored.contains_key("newTask"));
    }

    #[test]
    fn formats_binding_labels_per_platform() {
        assert_eq!(
            format_binding_label("CmdOrCtrl+Shift+p", ShortcutPlatform::Other),
            "Ctrl+Shift+P"
        );
        assert_eq!(
            format_binding_label("CmdOrCtrl+Shift+p", ShortcutPlatform::Apple),
            "⇧ ⌘ P"
        );
        assert_eq!(
            format_binding_label("CmdOrCtrl+Alt+b", ShortcutPlatform::Other),
            "Ctrl+Alt+B"
        );
        assert_eq!(
            format_binding_label("CmdOrCtrl+=", ShortcutPlatform::Other),
            "Ctrl++"
        );
        assert_eq!(
            format_binding_label("bogus", ShortcutPlatform::Other),
            "bogus"
        );
    }

    #[test]
    fn converts_bindings_to_gpui_keystrokes() {
        assert_eq!(
            to_gpui_keystroke("CmdOrCtrl+k", ShortcutPlatform::Other).as_deref(),
            Some("secondary-k")
        );
        assert_eq!(
            to_gpui_keystroke("CmdOrCtrl+Shift+p", ShortcutPlatform::Apple).as_deref(),
            Some("secondary-shift-p")
        );
        assert_eq!(
            to_gpui_keystroke("Ctrl+m", ShortcutPlatform::Apple).as_deref(),
            Some("ctrl-m")
        );
        assert_eq!(
            to_gpui_keystroke("Ctrl+m", ShortcutPlatform::Other).as_deref(),
            Some("secondary-m")
        );
        assert_eq!(
            to_gpui_keystroke("CmdOrCtrl+-", ShortcutPlatform::Other).as_deref(),
            Some("secondary--")
        );
        assert_eq!(
            to_gpui_keystroke("CmdOrCtrl+=", ShortcutPlatform::Other).as_deref(),
            Some("secondary-=")
        );
        assert_eq!(
            to_gpui_keystroke("CmdOrCtrl+Shift+[", ShortcutPlatform::Other).as_deref(),
            Some("secondary-shift-[")
        );
        assert_eq!(
            to_gpui_keystroke("CmdOrCtrl+Alt+ArrowUp", ShortcutPlatform::Other).as_deref(),
            Some("secondary-alt-up")
        );
        assert_eq!(
            to_gpui_keystroke("F5", ShortcutPlatform::Other).as_deref(),
            Some("f5")
        );
        assert!(is_shift_only_printable_binding("Shift+f"));
        assert!(!is_shift_only_printable_binding("Shift+F1"));
        assert!(!is_shift_only_printable_binding("Ctrl+Shift+f"));
    }

    #[test]
    fn records_gpui_keystrokes_into_canonical_bindings() {
        let input = |key: &str, control, alt, shift, platform| ShortcutKeyInput {
            key: key.to_owned(),
            control,
            alt,
            shift,
            platform,
            function: false,
            is_held: false,
        };
        assert_eq!(
            record_shortcut_binding(
                &input("k", true, false, true, false),
                ShortcutPlatform::Other
            ),
            ShortcutRecordResult::Binding("CmdOrCtrl+Shift+k".to_owned())
        );
        assert_eq!(
            record_shortcut_binding(
                &input("k", false, false, true, true),
                ShortcutPlatform::Apple
            ),
            ShortcutRecordResult::Binding("CmdOrCtrl+Shift+k".to_owned())
        );
        assert_eq!(
            record_shortcut_binding(
                &input("k", true, false, false, false),
                ShortcutPlatform::Apple
            ),
            ShortcutRecordResult::Binding("Ctrl+k".to_owned())
        );
        assert_eq!(
            record_shortcut_binding(
                &input("up", true, false, false, false),
                ShortcutPlatform::Other
            ),
            ShortcutRecordResult::Binding("CmdOrCtrl+ArrowUp".to_owned())
        );
        assert_eq!(
            record_shortcut_binding(
                &input("f5", false, false, false, false),
                ShortcutPlatform::Other
            ),
            ShortcutRecordResult::Binding("F5".to_owned())
        );
        assert_eq!(
            record_shortcut_binding(
                &input("k", false, false, false, false),
                ShortcutPlatform::Other
            ),
            ShortcutRecordResult::InvalidNoModifier
        );
        assert_eq!(
            record_shortcut_binding(
                &input("k", false, false, false, true),
                ShortcutPlatform::Other
            ),
            ShortcutRecordResult::InvalidKey
        );
        assert_eq!(
            record_shortcut_binding(
                &ShortcutKeyInput {
                    is_held: true,
                    ..input("k", true, false, false, false)
                },
                ShortcutPlatform::Other
            ),
            ShortcutRecordResult::Pending
        );
        assert_eq!(
            record_shortcut_binding(
                &input("shift", true, false, false, false),
                ShortcutPlatform::Other
            ),
            ShortcutRecordResult::Pending
        );
        assert_eq!(
            record_shortcut_binding(
                &input("escape", false, false, false, false),
                ShortcutPlatform::Other
            ),
            ShortcutRecordResult::InvalidKey
        );
        assert_eq!(
            record_shortcut_binding(
                &input("esc", false, false, false, false),
                ShortcutPlatform::Other
            ),
            ShortcutRecordResult::InvalidKey
        );
        assert!(is_cancel_recording_key("Escape"));
        assert!(is_cancel_recording_key("esc"));
        assert!(!is_cancel_recording_key("k"));

        // 所有纯修饰键（含左右键与 Meta/Super/Command/Option）单独按下不得产生绑定。
        for key in [
            "shift",
            "ShiftLeft",
            "Shift_R",
            "control",
            "ctrl",
            "Control_L",
            "alt",
            "AltGr",
            "alt_r",
            "meta",
            "MetaLeft",
            "super",
            "Super_R",
            "platform",
            "command",
            "cmd",
            "option",
            "opt",
            "function",
        ] {
            assert!(is_modifier_only_key(key), "{key} should be modifier-only");
            assert_eq!(
                record_shortcut_binding(
                    &input(key, false, false, false, false),
                    ShortcutPlatform::Other
                ),
                ShortcutRecordResult::Pending,
                "{key} alone should remain Pending"
            );
            assert_eq!(
                record_shortcut_binding(
                    &input(key, true, true, true, true),
                    ShortcutPlatform::Apple
                ),
                ShortcutRecordResult::Pending,
                "{key} with modifier flags should remain Pending"
            );
        }
    }

    #[test]
    fn identifies_shell_actions_for_keymap_preservation() {
        assert!(is_shell_action(&*action_for(ShortcutCommand::NewTask)));
        assert!(!is_shell_action(&gpui_kit::NoAction));
    }
}
