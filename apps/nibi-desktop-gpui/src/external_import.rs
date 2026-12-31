//! 从外部 Agent（Claude Code / Codex CLI / OpenCode 等）导入 Skills、Commands、Plugins 与 MCP 服务器（W2-07）。
//!
//! 对齐旧桌面 `packages/services/src/settings-sync/settingsSyncService.ts` 的扫描、去重与导入语义：
//! - 来源表按类别独立维护（skills / commands / plugins / mcpServers），不扫描 Gemini，也不扫描 `.agents` 的
//!   skills / commands / plugins（这些目录本来就参与普通发现，只用于 MCP 的 `.agents/mcp.json`）。
//! - 目标：Global 写用户级目录（`~/.nibi/skills|commands|plugins` 与 `cli/config.json`），Project 写工作区
//!   `.nibi/...` 与 `.nibi/config.json`；同名目标目录/文件、同名 skill/命令/slash 名、已配置插件 id 或同名
//!   MCP server 跳过不覆盖。
//! - 导入方式：软链（目录 Windows 用 junction，Unix 用 symlink；命令文件 Windows 用硬链接，失败回退复制）或直接复制。
//! - MCP 只合并配置（`mcp.servers`），保留目标文件其它字段；损坏配置拒绝写入，插件登记失败回滚本次放入的目录。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::extensions::ExtensionPaths;

const SKILL_FILE_NAME: &str = "SKILL.md";
const MAX_SKILL_SCAN_DEPTH: usize = 8;
const SKILL_SCAN_EXCLUDED_DIRECTORIES: &[&str] = &[
    "node_modules",
    "dist",
    "build",
    "out",
    "target",
    "vendor",
    "coverage",
    ".cache",
    ".next",
    ".turbo",
    ".venv",
    "__pycache__",
];
const PLUGIN_MANIFEST_PATHS: &[&str] = &[
    "plugin.json",
    ".claude-plugin/plugin.json",
    ".codex-plugin/plugin.json",
    ".zcode-plugin/plugin.json",
];
const INLINE_PLUGIN_MARKETPLACE: &str = "inline";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ImportCategory {
    Skills,
    Commands,
    Plugins,
    McpServers,
}

impl ImportCategory {
    pub const ALL: [Self; 4] = [
        Self::Skills,
        Self::Commands,
        Self::Plugins,
        Self::McpServers,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Skills => "skills",
            Self::Commands => "commands",
            Self::Plugins => "plugins",
            Self::McpServers => "mcpServers",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Skills => "技能",
            Self::Commands => "命令",
            Self::Plugins => "插件",
            Self::McpServers => "MCP 服务器",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "skills" => Some(Self::Skills),
            "commands" => Some(Self::Commands),
            "plugins" => Some(Self::Plugins),
            "mcpServers" | "mcp" => Some(Self::McpServers),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ExternalAgent {
    ClaudeCode,
    CodexCli,
    OpenCode,
    OpenClaw,
    Augment,
    Continue,
    Goose,
    QwenCode,
    Qoder,
    QoderCn,
    Windsurf,
    Trae,
    TraeCn,
    KiroCli,
    RooCode,
    CodeBuddy,
    Agents,
}

impl ExternalAgent {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claudeCode",
            Self::CodexCli => "codexCli",
            Self::OpenCode => "openCode",
            Self::OpenClaw => "openClaw",
            Self::Augment => "augment",
            Self::Continue => "continue",
            Self::Goose => "goose",
            Self::QwenCode => "qwenCode",
            Self::Qoder => "qode",
            Self::QoderCn => "qodeCn",
            Self::Windsurf => "windsurf",
            Self::Trae => "trae",
            Self::TraeCn => "traeCn",
            Self::KiroCli => "kiroCli",
            Self::RooCode => "roo",
            Self::CodeBuddy => "codeBuddy",
            Self::Agents => "agents",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::CodexCli => "Codex CLI",
            Self::OpenCode => "OpenCode",
            Self::OpenClaw => "OpenClaw",
            Self::Augment => "Augment",
            Self::Continue => "Continue",
            Self::Goose => "Goose",
            Self::QwenCode => "Qwen Code",
            Self::Qoder => "Qoder",
            Self::QoderCn => "Qoder CN",
            Self::Windsurf => "Windsurf",
            Self::Trae => "Trae",
            Self::TraeCn => "Trae CN",
            Self::KiroCli => "Kiro CLI",
            Self::RooCode => "Roo Code",
            Self::CodeBuddy => "CodeBuddy",
            Self::Agents => "通用 .agents",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ImportScope {
    Global,
    Project,
}

impl ImportScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Global => "全局",
            Self::Project => "项目",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    Symlink,
    Copy,
}

impl ImportMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Symlink => "symlink",
            Self::Copy => "copy",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Symlink => "软链",
            Self::Copy => "直接复制",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryItem {
    pub name: String,
    pub path: String,
    pub scope: ImportScope,
    pub importable: bool,
    pub skip_reason: Option<&'static str>,
    pub version: Option<String>,
    pub description: Option<String>,
    pub argument_hint: Option<String>,
    pub plugin_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRootDiscovery {
    pub scope: ImportScope,
    pub path: String,
    pub items: Vec<DiscoveryItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDiscovery {
    pub agent: ExternalAgent,
    pub category: ImportCategory,
    pub source_roots: Vec<SourceRootDiscovery>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryResult {
    pub category: ImportCategory,
    pub agents: Vec<AgentDiscovery>,
}

impl DiscoveryResult {
    pub fn importable_count(&self, scope: Option<ImportScope>) -> usize {
        self.agents
            .iter()
            .flat_map(|agent| agent.source_roots.iter())
            .filter(|root| scope.is_none_or(|scope| root.scope == scope))
            .flat_map(|root| root.items.iter())
            .filter(|item| item.importable)
            .count()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSelection {
    pub agent: ExternalAgent,
    pub category: ImportCategory,
    pub source_scope: Option<ImportScope>,
    pub target_scope: Option<ImportScope>,
    pub mode: ImportMode,
    /// 选中的来源绝对路径；`None` 表示该 agent 下全部候选。
    pub paths: Option<BTreeSet<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportItemResult {
    pub name: String,
    pub path: String,
    pub source_scope: ImportScope,
    pub status: &'static str,
    pub skip_reason: Option<&'static str>,
    pub version: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportTaskResult {
    pub agent: ExternalAgent,
    pub category: ImportCategory,
    pub status: &'static str,
    pub imported_count: usize,
    pub skipped_count: usize,
    pub failed_count: usize,
    pub items: Vec<ImportItemResult>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub success_count: usize,
    pub skipped_count: usize,
    pub failed_count: usize,
    pub task_results: Vec<ImportTaskResult>,
}

struct PathSource {
    agent: ExternalAgent,
    project: &'static [&'static str],
    global: &'static [&'static str],
}

const SKILL_SOURCES: &[PathSource] = &[
    PathSource {
        agent: ExternalAgent::ClaudeCode,
        project: &[".claude", "skills"],
        global: &[".claude", "skills"],
    },
    PathSource {
        agent: ExternalAgent::CodexCli,
        project: &[".codex", "skills"],
        global: &[".codex", "skills"],
    },
    PathSource {
        agent: ExternalAgent::OpenCode,
        project: &[".opencode", "skills"],
        global: &[".config", "opencode", "skills"],
    },
    PathSource {
        agent: ExternalAgent::OpenClaw,
        project: &["skills"],
        global: &[".openclaw", "skills"],
    },
    PathSource {
        agent: ExternalAgent::Augment,
        project: &[".augment", "skills"],
        global: &[".augment", "skills"],
    },
    PathSource {
        agent: ExternalAgent::Continue,
        project: &[".continue", "skills"],
        global: &[".continue", "skills"],
    },
    PathSource {
        agent: ExternalAgent::Goose,
        project: &[".goose", "skills"],
        global: &[".config", "goose", "skills"],
    },
    PathSource {
        agent: ExternalAgent::QwenCode,
        project: &[".qwen", "skills"],
        global: &[".qwen", "skills"],
    },
    PathSource {
        agent: ExternalAgent::Qoder,
        project: &[".qoder", "skills"],
        global: &[".qoder", "skills"],
    },
    PathSource {
        agent: ExternalAgent::QoderCn,
        project: &[".qoder", "skills"],
        global: &[".qoder-cn", "skills"],
    },
    PathSource {
        agent: ExternalAgent::Windsurf,
        project: &[".windsurf", "skills"],
        global: &[".codeium", "windsurf", "skills"],
    },
    PathSource {
        agent: ExternalAgent::Trae,
        project: &[".trae", "skills"],
        global: &[".trae", "skills"],
    },
    PathSource {
        agent: ExternalAgent::TraeCn,
        project: &[".trae", "skills"],
        global: &[".trae-cn", "skills"],
    },
    PathSource {
        agent: ExternalAgent::KiroCli,
        project: &[".kiro", "skills"],
        global: &[".kiro", "skills"],
    },
    PathSource {
        agent: ExternalAgent::RooCode,
        project: &[".roo", "skills"],
        global: &[".roo", "skills"],
    },
    PathSource {
        agent: ExternalAgent::CodeBuddy,
        project: &[".codebuddy", "skills"],
        global: &[".codebuddy", "skills"],
    },
];

const COMMAND_SOURCES: &[PathSource] = &[
    PathSource {
        agent: ExternalAgent::ClaudeCode,
        project: &[".claude", "commands"],
        global: &[".claude", "commands"],
    },
    PathSource {
        agent: ExternalAgent::CodexCli,
        project: &[".codex", "commands"],
        global: &[".codex", "commands"],
    },
    PathSource {
        agent: ExternalAgent::OpenCode,
        project: &[".opencode", "commands"],
        global: &[".config", "opencode", "commands"],
    },
    PathSource {
        agent: ExternalAgent::OpenClaw,
        project: &["commands"],
        global: &[".openclaw", "commands"],
    },
    PathSource {
        agent: ExternalAgent::Augment,
        project: &[".augment", "commands"],
        global: &[".augment", "commands"],
    },
    PathSource {
        agent: ExternalAgent::Continue,
        project: &[".continue", "commands"],
        global: &[".continue", "commands"],
    },
    PathSource {
        agent: ExternalAgent::Goose,
        project: &[".goose", "commands"],
        global: &[".config", "goose", "commands"],
    },
    PathSource {
        agent: ExternalAgent::QwenCode,
        project: &[".qwen", "commands"],
        global: &[".qwen", "commands"],
    },
    PathSource {
        agent: ExternalAgent::Qoder,
        project: &[".qoder", "commands"],
        global: &[".qoder", "commands"],
    },
    PathSource {
        agent: ExternalAgent::QoderCn,
        project: &[".qoder", "commands"],
        global: &[".qoder-cn", "commands"],
    },
    PathSource {
        agent: ExternalAgent::Windsurf,
        project: &[".windsurf", "commands"],
        global: &[".codeium", "windsurf", "commands"],
    },
    PathSource {
        agent: ExternalAgent::Trae,
        project: &[".trae", "commands"],
        global: &[".trae", "commands"],
    },
    PathSource {
        agent: ExternalAgent::KiroCli,
        project: &[".kiro", "commands"],
        global: &[".kiro", "commands"],
    },
    PathSource {
        agent: ExternalAgent::RooCode,
        project: &[".roo", "commands"],
        global: &[".roo", "commands"],
    },
    PathSource {
        agent: ExternalAgent::CodeBuddy,
        project: &[".codebuddy", "commands"],
        global: &[".codebuddy", "commands"],
    },
];

const PLUGIN_SOURCES: &[PathSource] = &[
    PathSource {
        agent: ExternalAgent::ClaudeCode,
        project: &[".claude", "plugins"],
        global: &[".claude", "plugins"],
    },
    PathSource {
        agent: ExternalAgent::CodexCli,
        project: &[".codex", "plugins"],
        global: &[".codex", "plugins"],
    },
    PathSource {
        agent: ExternalAgent::OpenCode,
        project: &[".opencode", "plugins"],
        global: &[".config", "opencode", "plugins"],
    },
    PathSource {
        agent: ExternalAgent::OpenClaw,
        project: &["plugins"],
        global: &[".openclaw", "plugins"],
    },
    PathSource {
        agent: ExternalAgent::Augment,
        project: &[".augment", "plugins"],
        global: &[".augment", "plugins"],
    },
    PathSource {
        agent: ExternalAgent::Continue,
        project: &[".continue", "plugins"],
        global: &[".continue", "plugins"],
    },
    PathSource {
        agent: ExternalAgent::Goose,
        project: &[".goose", "plugins"],
        global: &[".config", "goose", "plugins"],
    },
    PathSource {
        agent: ExternalAgent::QwenCode,
        project: &[".qwen", "plugins"],
        global: &[".qwen", "plugins"],
    },
    PathSource {
        agent: ExternalAgent::Qoder,
        project: &[".qoder", "plugins"],
        global: &[".qoder", "plugins"],
    },
    PathSource {
        agent: ExternalAgent::QoderCn,
        project: &[".qoder", "plugins"],
        global: &[".qoder-cn", "plugins"],
    },
    PathSource {
        agent: ExternalAgent::Windsurf,
        project: &[".windsurf", "plugins"],
        global: &[".codeium", "windsurf", "plugins"],
    },
    PathSource {
        agent: ExternalAgent::Trae,
        project: &[".trae", "plugins"],
        global: &[".trae", "plugins"],
    },
    PathSource {
        agent: ExternalAgent::KiroCli,
        project: &[".kiro", "plugins"],
        global: &[".kiro", "plugins"],
    },
    PathSource {
        agent: ExternalAgent::RooCode,
        project: &[".roo", "plugins"],
        global: &[".roo", "plugins"],
    },
    PathSource {
        agent: ExternalAgent::CodeBuddy,
        project: &[".codebuddy", "plugins"],
        global: &[".codebuddy", "plugins"],
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpFormat {
    McpServersJson,
    McpJson,
    CodexToml,
}

struct McpPathSource {
    agent: ExternalAgent,
    project_files: &'static [&'static [&'static str]],
    global_files: &'static [&'static [&'static str]],
    format: McpFormat,
}

const MCP_SOURCES: &[McpPathSource] = &[
    McpPathSource {
        agent: ExternalAgent::ClaudeCode,
        project_files: &[&[".claude", "settings.json"], &[".mcp.json"]],
        global_files: &[&[".claude", "settings.json"]],
        format: McpFormat::McpServersJson,
    },
    McpPathSource {
        agent: ExternalAgent::CodexCli,
        project_files: &[&[".codex", "config.toml"]],
        global_files: &[&[".codex", "config.toml"]],
        format: McpFormat::CodexToml,
    },
    McpPathSource {
        agent: ExternalAgent::OpenCode,
        project_files: &[&[".opencode", "opencode.json"]],
        global_files: &[&[".config", "opencode", "opencode.json"]],
        format: McpFormat::McpJson,
    },
    McpPathSource {
        agent: ExternalAgent::OpenClaw,
        project_files: &[&["settings.json"]],
        global_files: &[&[".openclaw", "settings.json"]],
        format: McpFormat::McpServersJson,
    },
    McpPathSource {
        agent: ExternalAgent::QwenCode,
        project_files: &[&[".qwen", "settings.json"]],
        global_files: &[&[".qwen", "settings.json"]],
        format: McpFormat::McpServersJson,
    },
    McpPathSource {
        agent: ExternalAgent::Qoder,
        project_files: &[&[".qoder", "settings.json"]],
        global_files: &[&[".qoder", "settings.json"]],
        format: McpFormat::McpServersJson,
    },
    McpPathSource {
        agent: ExternalAgent::QoderCn,
        project_files: &[&[".qoder", "settings.json"]],
        global_files: &[&[".qoder-cn", "settings.json"]],
        format: McpFormat::McpServersJson,
    },
    McpPathSource {
        agent: ExternalAgent::Trae,
        project_files: &[&[".trae", "settings.json"]],
        global_files: &[&[".trae", "settings.json"]],
        format: McpFormat::McpServersJson,
    },
    McpPathSource {
        agent: ExternalAgent::KiroCli,
        project_files: &[&[".kiro", "settings.json"]],
        global_files: &[&[".kiro", "settings.json"]],
        format: McpFormat::McpServersJson,
    },
    McpPathSource {
        agent: ExternalAgent::RooCode,
        project_files: &[&[".roo", "settings.json"]],
        global_files: &[&[".roo", "settings.json"]],
        format: McpFormat::McpServersJson,
    },
    McpPathSource {
        agent: ExternalAgent::CodeBuddy,
        project_files: &[&[".codebuddy", "settings.json"]],
        global_files: &[&[".codebuddy", "settings.json"]],
        format: McpFormat::McpServersJson,
    },
    McpPathSource {
        agent: ExternalAgent::Agents,
        project_files: &[&[".agents", "mcp.json"]],
        global_files: &[&[".agents", "mcp.json"]],
        format: McpFormat::McpServersJson,
    },
];

fn path_sources(category: ImportCategory) -> &'static [PathSource] {
    match category {
        ImportCategory::Skills => SKILL_SOURCES,
        ImportCategory::Commands => COMMAND_SOURCES,
        ImportCategory::Plugins => PLUGIN_SOURCES,
        ImportCategory::McpServers => &[],
    }
}

fn now_stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0)
}

fn exists_dir(path: &Path) -> bool {
    fs::read_dir(path).is_ok()
}

fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn normalized_key(value: &str) -> String {
    value.trim().to_lowercase()
}

fn relative_slash(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn user_skill_root(paths: &ExtensionPaths) -> PathBuf {
    paths.home().join(".nibi").join("skills")
}

fn workspace_skill_root(paths: &ExtensionPaths) -> PathBuf {
    paths.workspace().join(".nibi").join("skills")
}

fn user_command_root(paths: &ExtensionPaths) -> PathBuf {
    paths.home().join(".nibi").join("commands")
}

fn workspace_command_root(paths: &ExtensionPaths) -> PathBuf {
    paths.workspace().join(".nibi").join("commands")
}

fn user_plugin_root(paths: &ExtensionPaths) -> PathBuf {
    paths.home().join(".nibi").join("plugins")
}

fn workspace_plugin_root(paths: &ExtensionPaths) -> PathBuf {
    paths.workspace().join(".nibi").join("plugins")
}

fn target_config_path(paths: &ExtensionPaths, scope: ImportScope) -> PathBuf {
    match scope {
        ImportScope::Global => paths.user_config_path(),
        ImportScope::Project => paths.workspace().join(".nibi").join("config.json"),
    }
}

fn target_root(paths: &ExtensionPaths, category: ImportCategory, scope: ImportScope) -> PathBuf {
    match (category, scope) {
        (ImportCategory::Skills, ImportScope::Global) => user_skill_root(paths),
        (ImportCategory::Skills, ImportScope::Project) => workspace_skill_root(paths),
        (ImportCategory::Commands, ImportScope::Global) => user_command_root(paths),
        (ImportCategory::Commands, ImportScope::Project) => workspace_command_root(paths),
        (ImportCategory::Plugins, ImportScope::Global) => user_plugin_root(paths),
        (ImportCategory::Plugins, ImportScope::Project) => workspace_plugin_root(paths),
        (ImportCategory::McpServers, ImportScope::Global) => paths.user_config_path(),
        (ImportCategory::McpServers, ImportScope::Project) => {
            paths.workspace().join(".nibi").join("config.json")
        }
    }
}

// ── 元数据解析 ───────────────────────────────────────────────────────────────

fn strip_yaml_scalar_quotes(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.len() >= 2 {
        let bytes = trimmed.as_bytes();
        let quoted = (bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'');
        if quoted {
            return trimmed[1..trimmed.len() - 1].trim().to_owned();
        }
    }
    trimmed.to_owned()
}

fn frontmatter_block(content: &str) -> Option<String> {
    let normalized = content.replace("\r\n", "\n").replace('\r', "\n");
    let rest = normalized.strip_prefix("---\n")?;
    let end = rest.find("\n---")?;
    Some(rest[..end].to_owned())
}

fn frontmatter_scalar(frontmatter: &str, key: &str) -> Option<String> {
    for line in frontmatter.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(&format!("{key}:")) {
            let value = strip_yaml_scalar_quotes(rest);
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

/// `CommandFileParser.readFrontmatterMultilineValue`：`key: value` 与跟随的缩进行合并。
fn frontmatter_multiline(frontmatter: &str, target_key: &str) -> Option<String> {
    let mut collected: Vec<String> = Vec::new();
    let mut collecting = false;
    for line in frontmatter.lines() {
        let trimmed = line.trim();
        let key = if line.starts_with(' ') || line.starts_with('\t') {
            None
        } else {
            trimmed
                .split_once(':')
                .map(|(name, _)| name.trim().to_ascii_lowercase())
        };
        if let Some(key) = key {
            if collecting && key != target_key {
                break;
            }
            collecting = key == target_key;
            if collecting && let Some((_, value)) = trimmed.split_once(':') {
                let value = value.trim();
                // YAML 块标量标记（`>` / `|`）本身不是正文。
                if !value.is_empty()
                    && value != ">"
                    && value != "|"
                    && value != ">-"
                    && value != "|-"
                {
                    collected.push(value.to_owned());
                }
            }
            continue;
        }
        if collecting && (line.starts_with(' ') || line.starts_with('\t')) {
            collected.push(trimmed.to_owned());
        }
    }
    let value = collected.join(" ").trim().to_owned();
    (!value.is_empty()).then_some(value)
}

fn read_skill_metadata(skill_path: &Path) -> (String, Option<String>) {
    let fallback = skill_path
        .parent()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Ok(content) = fs::read_to_string(skill_path) else {
        return (fallback, None);
    };
    let Some(frontmatter) = frontmatter_block(&content) else {
        return (fallback, None);
    };
    let name = frontmatter_scalar(&frontmatter, "name").unwrap_or_else(|| fallback.clone());
    let version = frontmatter_scalar(&frontmatter, "version");
    (name, version)
}

fn collect_skill_markdown_paths(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    let mut visited_links: BTreeSet<PathBuf> = BTreeSet::new();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut has_skill = false;
        let mut children: Vec<PathBuf> = Vec::new();
        let mut links: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(_) => continue,
            };
            if name == SKILL_FILE_NAME && !file_type.is_dir() {
                has_skill = true;
                continue;
            }
            if !should_walk_skill_dir_entry(&name) {
                continue;
            }
            let path = entry.path();
            if file_type.is_dir() {
                children.push(path);
            } else if file_type.is_symlink() {
                links.push(path);
            }
        }
        if has_skill {
            found.push(dir.join(SKILL_FILE_NAME));
        }
        if depth >= MAX_SKILL_SCAN_DEPTH {
            continue;
        }
        for child in children {
            stack.push((child, depth + 1));
        }
        for link in links {
            let Ok(target) = fs::metadata(&link) else {
                continue;
            };
            if !target.is_dir() {
                continue;
            }
            let canonical = fs::canonicalize(&link).unwrap_or_else(|_| link.clone());
            if visited_links.insert(canonical) {
                stack.push((link, depth + 1));
            }
        }
    }
    found.sort();
    found
}

fn should_walk_skill_dir_entry(name: &str) -> bool {
    if SKILL_SCAN_EXCLUDED_DIRECTORIES.contains(&name) {
        return false;
    }
    if !name.starts_with('.') {
        return true;
    }
    name == ".system"
}

fn collect_command_files(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if file_type.is_dir() {
                stack.push(path);
            } else if file_type.is_file() && name.to_ascii_lowercase().ends_with(".md") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

fn command_name_from_path(root: &Path, file_path: &Path) -> String {
    let relative = relative_slash(root, file_path);
    let relative = relative
        .strip_suffix(".md")
        .or_else(|| relative.strip_suffix(".MD"))
        .unwrap_or(&relative);
    let pieces: Vec<&str> = relative
        .split('/')
        .filter(|piece| !piece.is_empty())
        .collect();
    format!("/{}", pieces.join("/"))
}

fn find_manifest_path(plugin_path: &Path) -> Option<PathBuf> {
    for relative in PLUGIN_MANIFEST_PATHS {
        let candidate = plugin_path.join(relative);
        if path_exists(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn read_plugin_metadata(plugin_path: &Path) -> Option<(String, String, Option<String>)> {
    let manifest = find_manifest_path(plugin_path)?;
    let text = fs::read_to_string(&manifest).ok()?;
    let parsed: Value = serde_json::from_str(&text).ok()?;
    let object = parsed.as_object()?;
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())?
        .to_owned();
    let version = object
        .get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let id = format!("{name}@{INLINE_PLUGIN_MARKETPLACE}");
    Some((id, name, version))
}

fn collect_plugin_paths(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() && !file_type.is_symlink() {
            continue;
        }
        let plugin_path = entry.path();
        if find_manifest_path(&plugin_path).is_some() {
            found.push(plugin_path);
        }
    }
    found.sort();
    found
}

// ── 目标端去重键 ─────────────────────────────────────────────────────────────

fn existing_skill_names(root: &Path) -> BTreeSet<String> {
    if !exists_dir(root) {
        return BTreeSet::new();
    }
    collect_skill_markdown_paths(root)
        .iter()
        .map(|path| normalized_key(&read_skill_metadata(path).0))
        .collect()
}

fn existing_command_names(root: &Path) -> BTreeSet<String> {
    if !exists_dir(root) {
        return BTreeSet::new();
    }
    collect_command_files(root)
        .iter()
        .map(|path| normalized_key(&command_name_from_path(root, path)))
        .collect()
}

fn read_config_object_strict(path: &Path) -> Result<Map<String, Value>, String> {
    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(map)) => Ok(map),
            Ok(_) => Err(format!("配置文件不是 JSON 对象：{}", path.display())),
            Err(error) => Err(format!("配置文件不是合法 JSON：{error}")),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(error) => Err(format!("读取配置文件失败：{error}")),
    }
}

fn write_config_atomic(path: &Path, object: &Map<String, Value>) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("目标配置路径缺少父目录".to_owned());
    };
    fs::create_dir_all(parent).map_err(|error| format!("创建配置目录失败：{error}"))?;
    let bytes = serde_json::to_vec_pretty(&Value::Object(object.clone()))
        .map_err(|error| format!("序列化配置失败：{error}"))?;
    let temp = parent.join(format!(
        ".{}.tmp-{}-{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("config"),
        std::process::id(),
        now_stamp()
    ));
    fs::write(&temp, bytes).map_err(|error| format!("写入配置临时文件失败：{error}"))?;
    if path.exists() {
        fs::remove_file(path).map_err(|error| {
            let _ = fs::remove_file(&temp);
            format!("替换旧配置失败：{error}")
        })?;
    }
    fs::rename(&temp, path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        format!("提交配置失败：{error}")
    })
}

fn configured_plugin_ids(config_path: &Path) -> Result<BTreeSet<String>, String> {
    let object = read_config_object_strict(config_path)?;
    let mut ids = BTreeSet::new();
    let dirs = object
        .get("plugins")
        .and_then(Value::as_object)
        .and_then(|plugins| plugins.get("dirs"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for dir in dirs.iter().filter_map(Value::as_str) {
        if let Some((id, _, _)) = read_plugin_metadata(Path::new(dir)) {
            ids.insert(id.to_lowercase());
        }
    }
    Ok(ids)
}

fn configured_mcp_servers(config_path: &Path) -> Result<BTreeSet<String>, String> {
    let object = read_config_object_strict(config_path)?;
    let servers = object
        .get("mcp")
        .and_then(Value::as_object)
        .and_then(|mcp| mcp.get("servers"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    Ok(servers
        .keys()
        .map(|name| normalized_key(name))
        .filter(|name| !name.is_empty())
        .collect())
}

// ── MCP 来源解析 ─────────────────────────────────────────────────────────────

fn normalize_mcp_server_map(value: Option<&Value>) -> BTreeMap<String, Value> {
    let Some(Value::Object(map)) = value else {
        return BTreeMap::new();
    };
    map.iter()
        .filter(|(name, config)| !name.trim().is_empty() && config.is_object())
        .map(|(name, config)| (name.clone(), config.clone()))
        .collect()
}

fn strip_external_mcp_fields(mut config: Value) -> Value {
    if let Some(object) = config.as_object_mut() {
        object.remove("timeout");
        object.remove("startup_timeout_sec");
    }
    config
}

fn normalize_open_code_mcp(config: Value) -> Value {
    let Some(object) = config.as_object() else {
        return config;
    };
    if let Some(Value::Array(command)) = object.get("command") {
        let mut strings: Vec<String> = command
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if !strings.is_empty() {
            let first = strings.remove(0);
            let mut next = object.clone();
            next.remove("command");
            let kind = next.remove("type");
            next.insert("command".into(), json!(first));
            next.insert("args".into(), json!(strings));
            match kind.as_ref().and_then(Value::as_str) {
                Some("local") => {
                    next.insert("type".into(), json!("stdio"));
                }
                Some("remote") => {
                    next.insert("type".into(), json!("http"));
                }
                _ => {}
            }
            return Value::Object(next);
        }
    }
    if object.get("type").and_then(Value::as_str) == Some("local")
        && let Some(command) = object
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    {
        let mut next = object.clone();
        next.insert("type".into(), json!("stdio"));
        next.insert("command".into(), json!(command));
        return Value::Object(next);
    }
    config
}

fn parse_toml_scalar(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        let inner = &trimmed[1..trimmed.len() - 1];
        let unescaped = inner
            .replace("\\\"", "\"")
            .replace("\\n", "\n")
            .replace("\\t", "\t")
            .replace("\\\\", "\\");
        return Some(Value::String(unescaped));
    }
    if trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2 {
        return Some(Value::String(trimmed[1..trimmed.len() - 1].to_owned()));
    }
    if trimmed == "true" {
        return Some(Value::Bool(true));
    }
    if trimmed == "false" {
        return Some(Value::Bool(false));
    }
    if let Ok(number) = trimmed.parse::<i64>() {
        return Some(Value::Number(number.into()));
    }
    if let Ok(number) = trimmed.parse::<f64>()
        && number.is_finite()
    {
        return Some(Value::Number(
            serde_json::Number::from_f64(number).unwrap_or_else(|| 0.into()),
        ));
    }
    None
}

fn parse_toml_array(raw: &str) -> Option<Value> {
    let inner = raw.trim().strip_prefix('[')?.strip_suffix(']')?;
    let mut items = Vec::new();
    let mut current = String::new();
    let mut in_string = false;
    let mut quote = '"';
    let mut escaped = false;
    for ch in inner.chars() {
        if in_string {
            current.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                in_string = true;
                quote = ch;
                current.push(ch);
            }
            ',' => {
                if let Some(value) = parse_toml_scalar(&current) {
                    items.push(value);
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if let Some(value) = parse_toml_scalar(&current) {
        items.push(value);
    }
    Some(Value::Array(items))
}

fn split_toml_table_path(header: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in header.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '.' if !in_quotes => {
                parts.push(current.trim().to_owned());
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        parts.push(current.trim().to_owned());
    }
    parts
}

/// 外部 TOML 只读解析：覆盖 `[mcp_servers.<name>]` 的 command/args/url/type/enabled/env/headers 等常见字段。
fn parse_mcp_servers_toml(text: &str) -> BTreeMap<String, Value> {
    let mut servers: BTreeMap<String, Value> = BTreeMap::new();
    let mut table: Vec<String> = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut index = 0usize;
    while index < lines.len() {
        let line = lines[index].trim();
        index += 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && !line.starts_with("[[") {
            let header = &line[1..line.len() - 1];
            table = split_toml_table_path(header);
            if table.len() == 2
                && (table[0] == "mcp_servers" || table[0] == "mcpServers")
                && !servers.contains_key(&table[1])
            {
                servers.insert(table[1].clone(), json!({}));
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().trim_matches('"').to_owned();
        let mut raw = value.trim().to_owned();
        if raw.starts_with('[') && !raw.ends_with(']') {
            while index < lines.len() {
                let next = lines[index].trim();
                index += 1;
                raw.push(' ');
                raw.push_str(next);
                if next.ends_with(']') {
                    break;
                }
            }
        }
        let parsed = if raw.starts_with('[') {
            parse_toml_array(&raw)
        } else {
            parse_toml_scalar(&raw)
        };
        let Some(parsed) = parsed else {
            continue;
        };
        if table.len() >= 2 && (table[0] == "mcp_servers" || table[0] == "mcpServers") {
            let Some(server) = servers.get_mut(&table[1]) else {
                continue;
            };
            let Some(object) = server.as_object_mut() else {
                continue;
            };
            if table.len() == 2 {
                object.insert(key, parsed);
            } else {
                let subgroup = table[2..].join(".");
                let nested = object
                    .entry(subgroup)
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(nested) = nested.as_object_mut() {
                    nested.insert(key, parsed);
                }
            }
        }
    }
    servers
}

fn read_mcp_servers_from_file(path: &Path, format: McpFormat) -> BTreeMap<String, Value> {
    let Ok(text) = fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    match format {
        McpFormat::CodexToml => parse_mcp_servers_toml(&text),
        McpFormat::McpServersJson => {
            let Ok(Value::Object(object)) = serde_json::from_str::<Value>(&text) else {
                return BTreeMap::new();
            };
            normalize_mcp_server_map(object.get("mcpServers"))
        }
        McpFormat::McpJson => {
            let Ok(Value::Object(object)) = serde_json::from_str::<Value>(&text) else {
                return BTreeMap::new();
            };
            normalize_mcp_server_map(object.get("mcp"))
                .into_iter()
                .map(|(name, config)| (name, normalize_open_code_mcp(config)))
                .collect()
        }
    }
}

// ── 发现 ─────────────────────────────────────────────────────────────────────

struct Candidate {
    agent: ExternalAgent,
    name: String,
    name_key: String,
    source_scope: ImportScope,
    source_root: PathBuf,
    source_path: PathBuf,
    source_relative: String,
    version: Option<String>,
    description: Option<String>,
    argument_hint: Option<String>,
    plugin_id: Option<String>,
    mcp_config: Option<Value>,
}

fn root_paths(home: &Path, workspace: &Path, source: &PathSource) -> Vec<(ImportScope, PathBuf)> {
    let mut roots = vec![(
        ImportScope::Global,
        home.join(
            source
                .global
                .iter()
                .fold(PathBuf::new(), |acc, part| acc.join(part)),
        ),
    )];
    roots.push((
        ImportScope::Project,
        workspace.join(
            source
                .project
                .iter()
                .fold(PathBuf::new(), |acc, part| acc.join(part)),
        ),
    ));
    roots
}

fn collect_candidates(paths: &ExtensionPaths, category: ImportCategory) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    let home = paths.home();
    let workspace = paths.workspace();
    if category == ImportCategory::McpServers {
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for source in MCP_SOURCES {
            let mut roots: Vec<(ImportScope, Vec<PathBuf>)> = vec![(
                ImportScope::Global,
                source
                    .global_files
                    .iter()
                    .map(|parts| {
                        parts
                            .iter()
                            .fold(home.to_path_buf(), |acc, part| acc.join(part))
                    })
                    .collect(),
            )];
            roots.push((
                ImportScope::Project,
                source
                    .project_files
                    .iter()
                    .map(|parts| {
                        parts
                            .iter()
                            .fold(workspace.to_path_buf(), |acc, part| acc.join(part))
                    })
                    .collect(),
            ));
            for (scope, files) in roots {
                for file in files {
                    if !path_exists(&file) {
                        continue;
                    }
                    let servers = read_mcp_servers_from_file(&file, source.format);
                    for (name, config) in servers {
                        let source_path = format!("{}#{name}", file.display());
                        let seen_key = format!("{}:{source_path}", source.agent.as_str());
                        if !seen.insert(seen_key) {
                            continue;
                        }
                        candidates.push(Candidate {
                            agent: source.agent,
                            name: name.clone(),
                            name_key: normalized_key(&name),
                            source_scope: scope,
                            source_root: file.clone(),
                            source_path: PathBuf::from(&source_path),
                            source_relative: source_path.to_string(),
                            version: None,
                            description: None,
                            argument_hint: None,
                            plugin_id: None,
                            mcp_config: Some(strip_external_mcp_fields(config)),
                        });
                    }
                }
            }
        }
        return candidates;
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for source in path_sources(category) {
        for (scope, root) in root_paths(home, workspace, source) {
            if !exists_dir(&root) {
                continue;
            }
            match category {
                ImportCategory::Skills => {
                    for skill_path in collect_skill_markdown_paths(&root) {
                        let Some(source_dir) = skill_path.parent() else {
                            continue;
                        };
                        let key = source_dir.to_string_lossy().into_owned();
                        if !seen.insert(key) {
                            continue;
                        }
                        let (name, version) = read_skill_metadata(&skill_path);
                        let dir_name = source_dir
                            .file_name()
                            .map(|value| value.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        candidates.push(Candidate {
                            agent: source.agent,
                            name: name.clone(),
                            name_key: normalized_key(&name),
                            source_scope: scope,
                            source_root: root.clone(),
                            source_path: source_dir.to_path_buf(),
                            source_relative: dir_name.clone(),
                            version,
                            description: None,
                            argument_hint: None,
                            plugin_id: None,
                            mcp_config: None,
                        });
                    }
                }
                ImportCategory::Commands => {
                    for command_path in collect_command_files(&root) {
                        let key = command_path.to_string_lossy().into_owned();
                        if !seen.insert(key) {
                            continue;
                        }
                        let relative = relative_slash(&root, &command_path);
                        let name = command_name_from_path(&root, &command_path);
                        let (description, argument_hint) = fs::read_to_string(&command_path)
                            .ok()
                            .and_then(|content| frontmatter_block(&content))
                            .map(|frontmatter| {
                                (
                                    frontmatter_multiline(&frontmatter, "description"),
                                    frontmatter_multiline(&frontmatter, "argument-hint"),
                                )
                            })
                            .unwrap_or((None, None));
                        candidates.push(Candidate {
                            agent: source.agent,
                            name: name.clone(),
                            name_key: normalized_key(&name),
                            source_scope: scope,
                            source_root: root.clone(),
                            source_path: command_path.clone(),
                            source_relative: relative.clone(),
                            version: None,
                            description,
                            argument_hint,
                            plugin_id: None,
                            mcp_config: None,
                        });
                    }
                }
                ImportCategory::Plugins => {
                    for plugin_path in collect_plugin_paths(&root) {
                        let key = plugin_path.to_string_lossy().into_owned();
                        if !seen.insert(key) {
                            continue;
                        }
                        let Some((id, name, version)) = read_plugin_metadata(&plugin_path) else {
                            continue;
                        };
                        let dir_name = plugin_path
                            .file_name()
                            .map(|value| value.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        candidates.push(Candidate {
                            agent: source.agent,
                            name: name.clone(),
                            name_key: normalized_key(&name),
                            source_scope: scope,
                            source_root: root.clone(),
                            source_path: plugin_path,
                            source_relative: dir_name.clone(),
                            version,
                            description: None,
                            argument_hint: None,
                            plugin_id: Some(id),
                            mcp_config: None,
                        });
                    }
                }
                ImportCategory::McpServers => unreachable!(),
            }
        }
    }
    candidates
}

fn skip_reason_for_candidate(
    paths: &ExtensionPaths,
    category: ImportCategory,
    candidate: &Candidate,
    target_scope: ImportScope,
    cache: &mut DiscoveryCache,
) -> Result<Option<&'static str>, String> {
    let target_root = target_root(paths, category, target_scope);
    match category {
        ImportCategory::Skills => {
            let target_path = target_root.join(&candidate.source_relative);
            if path_exists(&target_path) {
                return Ok(Some("targetExists"));
            }
            let names = cache.skill_names(&target_root);
            Ok(names
                .contains(&candidate.name_key)
                .then_some("sameNameExists"))
        }
        ImportCategory::Commands => {
            let target_path =
                target_root.join(candidate.source_relative.split('/').collect::<PathBuf>());
            if path_exists(&target_path) {
                return Ok(Some("targetExists"));
            }
            let names = cache.command_names(&target_root);
            Ok(names
                .contains(&candidate.name_key)
                .then_some("sameNameExists"))
        }
        ImportCategory::Plugins => {
            let target_path = target_root.join(&candidate.source_relative);
            if path_exists(&target_path) {
                return Ok(Some("targetExists"));
            }
            let config_path = target_config_path(paths, target_scope);
            if !path_exists(&config_path) {
                return Ok(None);
            }
            let ids = cache.plugin_ids(&config_path)?;
            Ok(candidate
                .plugin_id
                .as_ref()
                .is_some_and(|id| ids.contains(&id.to_lowercase()))
                .then_some("sameNameExists"))
        }
        ImportCategory::McpServers => {
            let config_path = target_config_path(paths, target_scope);
            if !path_exists(&config_path) {
                return Ok(None);
            }
            let names = cache.mcp_names(&config_path)?;
            Ok(names
                .contains(&candidate.name_key)
                .then_some("sameNameExists"))
        }
    }
}

#[derive(Default)]
struct DiscoveryCache {
    skill_names: BTreeMap<PathBuf, BTreeSet<String>>,
    command_names: BTreeMap<PathBuf, BTreeSet<String>>,
    plugin_ids: BTreeMap<PathBuf, BTreeSet<String>>,
    mcp_names: BTreeMap<PathBuf, BTreeSet<String>>,
}

impl DiscoveryCache {
    fn skill_names(&mut self, root: &Path) -> &BTreeSet<String> {
        self.skill_names
            .entry(root.to_path_buf())
            .or_insert_with(|| existing_skill_names(root))
    }

    fn command_names(&mut self, root: &Path) -> &BTreeSet<String> {
        self.command_names
            .entry(root.to_path_buf())
            .or_insert_with(|| existing_command_names(root))
    }

    fn plugin_ids(&mut self, config: &Path) -> Result<&BTreeSet<String>, String> {
        if !self.plugin_ids.contains_key(config) {
            let ids = configured_plugin_ids(config)?;
            self.plugin_ids.insert(config.to_path_buf(), ids);
        }
        Ok(&self.plugin_ids[config])
    }

    fn mcp_names(&mut self, config: &Path) -> Result<&BTreeSet<String>, String> {
        if !self.mcp_names.contains_key(config) {
            let names = configured_mcp_servers(config)?;
            self.mcp_names.insert(config.to_path_buf(), names);
        }
        Ok(&self.mcp_names[config])
    }
}

pub fn discover(
    paths: &ExtensionPaths,
    category: ImportCategory,
) -> Result<DiscoveryResult, String> {
    let candidates = collect_candidates(paths, category);
    let mut cache = DiscoveryCache::default();
    let mut agents: Vec<AgentDiscovery> = Vec::new();
    let agent_order: Vec<ExternalAgent> = if category == ImportCategory::McpServers {
        MCP_SOURCES.iter().map(|source| source.agent).collect()
    } else {
        path_sources(category)
            .iter()
            .map(|source| source.agent)
            .collect()
    };
    for agent in agent_order {
        let agent_candidates: Vec<&Candidate> = candidates
            .iter()
            .filter(|candidate| candidate.agent == agent)
            .collect();
        if agent_candidates.is_empty() {
            continue;
        }
        let mut roots: BTreeMap<(ImportScope, String), SourceRootDiscovery> = BTreeMap::new();
        for candidate in agent_candidates {
            let reason = skip_reason_for_candidate(
                paths,
                category,
                candidate,
                candidate.source_scope,
                &mut cache,
            )?;
            let root_entry = roots
                .entry((
                    candidate.source_scope,
                    candidate.source_root.to_string_lossy().into_owned(),
                ))
                .or_insert_with(|| SourceRootDiscovery {
                    scope: candidate.source_scope,
                    path: candidate.source_root.to_string_lossy().into_owned(),
                    items: Vec::new(),
                });
            root_entry.items.push(DiscoveryItem {
                name: candidate.name.clone(),
                path: candidate.source_path.to_string_lossy().into_owned(),
                scope: candidate.source_scope,
                importable: reason.is_none(),
                skip_reason: reason,
                version: candidate.version.clone(),
                description: candidate.description.clone(),
                argument_hint: candidate.argument_hint.clone(),
                plugin_id: candidate.plugin_id.clone(),
            });
        }
        let mut source_roots: Vec<SourceRootDiscovery> = roots.into_values().collect();
        source_roots.sort_by(|left, right| {
            left.scope
                .as_str()
                .cmp(right.scope.as_str())
                .then_with(|| left.path.cmp(&right.path))
        });
        agents.push(AgentDiscovery {
            agent,
            category,
            source_roots,
        });
    }
    Ok(DiscoveryResult { category, agents })
}

// ── 导入 ─────────────────────────────────────────────────────────────────────

fn copy_directory(source: &Path, target: &Path) -> Result<(), String> {
    fs::create_dir_all(target).map_err(|error| format!("创建目标目录失败：{error}"))?;
    for entry in fs::read_dir(source).map_err(|error| format!("读取来源目录失败：{error}"))?
    {
        let entry = entry.map_err(|error| format!("读取来源目录项失败：{error}"))?;
        let from = entry.path();
        let to = target.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|error| format!("读取来源目录项类型失败：{error}"))?;
        if file_type.is_dir() {
            copy_directory(&from, &to)?;
        } else if file_type.is_file() {
            fs::copy(&from, &to).map_err(|error| format!("复制文件失败：{error}"))?;
        } else if file_type.is_symlink() {
            let metadata = fs::metadata(&from).map_err(|error| format!("读取软链失败：{error}"))?;
            if metadata.is_dir() {
                copy_directory(&from, &to)?;
            } else {
                fs::copy(&from, &to).map_err(|error| format!("复制软链文件失败：{error}"))?;
            }
        }
    }
    Ok(())
}

fn create_directory_link(source: &Path, target: &Path) -> Result<(), String> {
    let absolute = fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
    #[cfg(windows)]
    {
        // Windows 目录软链需要管理员/开发者模式；旧桌面用 junction，无需提权。
        let mut command = std::process::Command::new("cmd");
        crate::platform::hide_console(&mut command);
        command
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(target)
            .arg(&absolute);
        match command.output() {
            Ok(output) if output.status.success() => Ok(()),
            _ => std::os::windows::fs::symlink_dir(&absolute, target)
                .map_err(|error| format!("创建目录链接失败：{error}")),
        }
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(&absolute, target)
            .map_err(|error| format!("创建目录软链失败：{error}"))
    }
}

fn create_file_link(source: &Path, target: &Path) -> Result<(), String> {
    let absolute = fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
    #[cfg(windows)]
    {
        // Windows 文件级 symlink 需要管理员权限；优先硬链接（不需要提权且双向同步），失败回退复制。
        if fs::hard_link(&absolute, target).is_ok() {
            return Ok(());
        }
        fs::copy(&absolute, target)
            .map(|_| ())
            .map_err(|error| format!("创建命令链接失败：{error}"))
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(&absolute, target)
            .map_err(|error| format!("创建命令软链失败：{error}"))
    }
}

fn import_directory(source: &Path, target: &Path, mode: ImportMode) -> Result<(), String> {
    match mode {
        ImportMode::Symlink => create_directory_link(source, target),
        ImportMode::Copy => {
            fs::create_dir_all(target).map_err(|error| format!("创建目标目录失败：{error}"))?;
            // 失败时清理部分复制产物，避免留下半截目录。
            if let Err(error) = copy_directory(source, target) {
                let _ = fs::remove_dir_all(target);
                return Err(error);
            }
            Ok(())
        }
    }
}

fn import_command_file(source: &Path, target: &Path, mode: ImportMode) -> Result<(), String> {
    match mode {
        ImportMode::Symlink => create_file_link(source, target),
        ImportMode::Copy => fs::copy(source, target)
            .map(|_| ())
            .map_err(|error| format!("复制命令文件失败：{error}")),
    }
}

fn update_config_object(
    path: &Path,
    mutate: impl FnOnce(&mut Map<String, Value>),
) -> Result<(), String> {
    let mut object = read_config_object_strict(path)?;
    mutate(&mut object);
    write_config_atomic(path, &object)
}

fn add_mcp_server_to_config(path: &Path, name: &str, config: &Value) -> Result<(), String> {
    update_config_object(path, |object| {
        let mcp = object
            .entry("mcp")
            .or_insert_with(|| Value::Object(Map::new()));
        if !mcp.is_object() {
            *mcp = Value::Object(Map::new());
        }
        let mcp_object = mcp.as_object_mut().expect("mcp object");
        let servers = mcp_object
            .entry("servers")
            .or_insert_with(|| Value::Object(Map::new()));
        if !servers.is_object() {
            *servers = Value::Object(Map::new());
        }
        servers
            .as_object_mut()
            .expect("mcp servers object")
            .insert(name.to_owned(), config.clone());
    })
}

fn normalized_config_path(path: &Path) -> String {
    let raw = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    raw.to_string_lossy().to_lowercase().replace('\\', "/")
}

fn add_plugin_dir_to_config(path: &Path, plugin_path: &Path) -> Result<(), String> {
    let absolute = fs::canonicalize(plugin_path).unwrap_or_else(|_| plugin_path.to_path_buf());
    let wanted = normalized_config_path(plugin_path);
    update_config_object(path, |object| {
        let plugins = object
            .entry("plugins")
            .or_insert_with(|| Value::Object(Map::new()));
        if !plugins.is_object() {
            *plugins = Value::Object(Map::new());
        }
        let plugins_object = plugins.as_object_mut().expect("plugins object");
        let dirs = plugins_object
            .entry("dirs")
            .or_insert_with(|| Value::Array(Vec::new()));
        if !dirs.is_array() {
            *dirs = Value::Array(Vec::new());
        }
        let dirs = dirs.as_array_mut().expect("plugin dirs array");
        let already = dirs
            .iter()
            .filter_map(Value::as_str)
            .any(|existing| normalized_config_path(Path::new(existing)) == wanted);
        if !already {
            dirs.push(json!(absolute.to_string_lossy().into_owned()));
        }
    })
}

fn task_status(imported: usize, failed: usize) -> &'static str {
    if failed > 0 {
        "failed"
    } else if imported > 0 {
        "success"
    } else {
        "skipped"
    }
}

pub fn import_selection(paths: &ExtensionPaths, selections: &[ImportSelection]) -> ImportSummary {
    let mut summary = ImportSummary::default();
    let mut cache = DiscoveryCache::default();
    for selection in selections {
        let candidates: Vec<Candidate> = collect_candidates(paths, selection.category)
            .into_iter()
            .filter(|candidate| {
                candidate.agent == selection.agent
                    && selection
                        .source_scope
                        .is_none_or(|scope| candidate.source_scope == scope)
                    && selection.paths.as_ref().is_none_or(|selected| {
                        selected.is_empty()
                            || selected
                                .contains(&candidate.source_path.to_string_lossy().into_owned())
                    })
            })
            .collect();
        if candidates.is_empty() {
            continue;
        }
        let mut imported = 0usize;
        let mut skipped = 0usize;
        let mut failed = 0usize;
        let mut results = Vec::new();
        for candidate in candidates {
            let scope = selection.target_scope.unwrap_or(candidate.source_scope);
            let root = target_root(paths, selection.category, scope);
            let skip_reason = match skip_reason_for_candidate(
                paths,
                selection.category,
                &candidate,
                scope,
                &mut cache,
            ) {
                Ok(reason) => reason,
                Err(error) => {
                    failed += 1;
                    results.push(ImportItemResult {
                        name: candidate.name.clone(),
                        path: candidate.source_path.to_string_lossy().into_owned(),
                        source_scope: candidate.source_scope,
                        status: "failed",
                        skip_reason: None,
                        version: candidate.version.clone(),
                        error: Some(error),
                    });
                    continue;
                }
            };
            if let Some(reason) = skip_reason {
                skipped += 1;
                results.push(ImportItemResult {
                    name: candidate.name.clone(),
                    path: candidate.source_path.to_string_lossy().into_owned(),
                    source_scope: candidate.source_scope,
                    status: "skipped",
                    skip_reason: Some(reason),
                    version: candidate.version.clone(),
                    error: None,
                });
                continue;
            }
            let outcome = (|| -> Result<PathBuf, String> {
                match selection.category {
                    ImportCategory::Skills | ImportCategory::Plugins => {
                        let target_path = root.join(&candidate.source_relative);
                        if let Some(parent) = target_path.parent() {
                            fs::create_dir_all(parent)
                                .map_err(|error| format!("创建目标目录失败：{error}"))?;
                        }
                        import_directory(&candidate.source_path, &target_path, selection.mode)?;
                        if selection.category == ImportCategory::Plugins {
                            let config_path = target_config_path(paths, scope);
                            if let Err(error) = add_plugin_dir_to_config(&config_path, &target_path)
                            {
                                // 登记失败时回滚本次放入的目录/链接，避免修好配置重试时卡在 targetExists。
                                let _ = remove_link_or_dir(&target_path);
                                return Err(error);
                            }
                        }
                        Ok(target_path)
                    }
                    ImportCategory::Commands => {
                        let target_path =
                            root.join(candidate.source_relative.split('/').collect::<PathBuf>());
                        if let Some(parent) = target_path.parent() {
                            fs::create_dir_all(parent)
                                .map_err(|error| format!("创建命令目录失败：{error}"))?;
                        }
                        import_command_file(&candidate.source_path, &target_path, selection.mode)?;
                        Ok(target_path)
                    }
                    ImportCategory::McpServers => {
                        let config_path = target_config_path(paths, scope);
                        let config = candidate
                            .mcp_config
                            .clone()
                            .ok_or_else(|| "MCP 配置缺失".to_owned())?;
                        add_mcp_server_to_config(&config_path, &candidate.name, &config)?;
                        Ok(config_path)
                    }
                }
            })();
            match outcome {
                Ok(_) => {
                    imported += 1;
                    // 新导入项立即计入目标去重缓存（同批后续同名项跳过）。
                    match selection.category {
                        ImportCategory::Skills => {
                            cache
                                .skill_names
                                .entry(root.clone())
                                .or_insert_with(|| existing_skill_names(&root))
                                .insert(candidate.name_key.clone());
                        }
                        ImportCategory::Commands => {
                            cache
                                .command_names
                                .entry(root.clone())
                                .or_insert_with(|| existing_command_names(&root))
                                .insert(candidate.name_key.clone());
                        }
                        ImportCategory::Plugins => {
                            if let Some(id) = &candidate.plugin_id
                                && cache
                                    .plugin_ids
                                    .contains_key(&target_config_path(paths, scope))
                            {
                                cache
                                    .plugin_ids
                                    .get_mut(&target_config_path(paths, scope))
                                    .expect("plugin id cache")
                                    .insert(id.to_lowercase());
                            }
                        }
                        ImportCategory::McpServers => {
                            if cache
                                .mcp_names
                                .contains_key(&target_config_path(paths, scope))
                            {
                                cache
                                    .mcp_names
                                    .get_mut(&target_config_path(paths, scope))
                                    .expect("mcp name cache")
                                    .insert(candidate.name_key.clone());
                            }
                        }
                    }
                    results.push(ImportItemResult {
                        name: candidate.name.clone(),
                        path: candidate.source_path.to_string_lossy().into_owned(),
                        source_scope: candidate.source_scope,
                        status: "imported",
                        skip_reason: None,
                        version: candidate.version.clone(),
                        error: None,
                    });
                }
                Err(error) => {
                    failed += 1;
                    results.push(ImportItemResult {
                        name: candidate.name.clone(),
                        path: candidate.source_path.to_string_lossy().into_owned(),
                        source_scope: candidate.source_scope,
                        status: "failed",
                        skip_reason: None,
                        version: candidate.version.clone(),
                        error: Some(error),
                    });
                }
            }
        }
        summary.success_count += imported;
        summary.skipped_count += skipped;
        summary.failed_count += failed;
        summary.task_results.push(ImportTaskResult {
            agent: selection.agent,
            category: selection.category,
            status: task_status(imported, failed),
            imported_count: imported,
            skipped_count: skipped,
            failed_count: failed,
            items: results,
        });
    }
    summary
}

fn remove_link_or_dir(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| format!("读取目标失败：{error}"))?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        fs::remove_dir_all(path).map_err(|error| format!("删除目录失败：{error}"))
    } else {
        fs::remove_file(path).map_err(|error| format!("删除链接失败：{error}"))
    }
}

// ── Claude Code 原生会话扫描与解析 ──────────────────────────────────────────

const MAX_CLAUDE_SESSION_JSONL_BYTES: u64 = 32 * 1024 * 1024;
const PREVIEW_TITLE_MAX_CHARS: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeImportableSession {
    pub session_id: String,
    pub workspace_path: String,
    pub source_path: PathBuf,
    pub updated_at: u64,
    pub created_at: Option<u64>,
    pub preview_title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeImportedMessage {
    pub role: String,
    pub content: String,
    pub timestamp: Option<u64>,
}

fn normalize_workspace_match(path: &str) -> String {
    let trimmed = path.trim().replace('\\', "/");
    let trimmed = trimmed.trim_end_matches('/');
    if cfg!(windows) {
        trimmed.to_lowercase()
    } else {
        trimmed.to_owned()
    }
}

fn extract_claude_message_text(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.trim().to_owned();
    }
    if let Some(items) = value.as_array() {
        let mut parts = Vec::new();
        for item in items {
            if let Some(text) = item.as_str() {
                let t = text.trim();
                if !t.is_empty() {
                    parts.push(t.to_owned());
                }
            } else if item.get("type").and_then(Value::as_str) == Some("text")
                && let Some(text) = item.get("text").and_then(Value::as_str)
            {
                let t = text.trim();
                if !t.is_empty() {
                    parts.push(t.to_owned());
                }
            }
        }
        return parts.join("\n");
    }
    String::new()
}

fn parse_timestamp_ms(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(ms) = value.as_u64() {
        return Some(ms);
    }
    let text = value.as_str()?.trim();
    if let Ok(ms) = text.parse::<u64>() {
        return Some(ms);
    }
    // 简化解析 RFC3339 `YYYY-MM-DDTHH:MM:SS(.sss)?Z`
    let core = text.strip_suffix('Z').unwrap_or(text);
    let (date, time) = core.split_once('T')?;
    let mut d = date.split('-');
    let year: i64 = d.next()?.parse().ok()?;
    let month: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    let time_main = time.split(['+', '-']).next().unwrap_or(time);
    let (hms, frac) = match time_main.split_once('.') {
        Some((hms, f)) => (hms, Some(f)),
        None => (time_main, None),
    };
    let mut t = hms.split(':');
    let hour: i64 = t.next()?.parse().ok()?;
    let minute: i64 = t.next()?.parse().ok()?;
    let second: i64 = t.next()?.parse().ok()?;
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + hour * 3_600 + minute * 60 + second;
    if secs < 0 {
        return None;
    }
    let ms_part = frac
        .and_then(|f| {
            let digits: String = f.chars().take(3).collect();
            let padded = format!("{digits:0<3}");
            padded.parse::<u64>().ok()
        })
        .unwrap_or(0);
    Some((secs as u64).saturating_mul(1000).saturating_add(ms_part))
}

fn collect_jsonl_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_jsonl_files(&path, depth + 1, out);
        } else if meta.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
        {
            out.push(path);
        }
    }
}

fn inspect_claude_session_file(path: &Path) -> Option<ClaudeImportableSession> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_CLAUDE_SESSION_JSONL_BYTES {
        return None;
    }
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let text = fs::read_to_string(path).ok()?;
    let fallback_id = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut session_id: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut created_at: Option<u64> = None;
    let mut updated_at: Option<u64> = None;
    let mut preview_title: Option<String> = None;
    let mut has_message = false;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if record
            .get("isSidechain")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            continue;
        }
        if session_id.is_none()
            && let Some(id) = record
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            session_id = Some(id.to_owned());
        }
        if cwd.is_none()
            && let Some(dir) = record
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            cwd = Some(dir.to_owned());
        }
        if let Some(ts) = parse_timestamp_ms(record.get("timestamp")) {
            created_at = Some(created_at.map_or(ts, |prev| prev.min(ts)));
            updated_at = Some(updated_at.map_or(ts, |prev| prev.max(ts)));
        }
        let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
        if matches!(kind, "user" | "assistant") {
            let content = record
                .get("message")
                .and_then(|m| m.get("content"))
                .map(extract_claude_message_text)
                .unwrap_or_default();
            if !content.is_empty() {
                has_message = true;
                if kind == "user" && preview_title.is_none() {
                    let single_line = content.lines().next().unwrap_or("").trim();
                    if !single_line.is_empty() {
                        preview_title =
                            Some(single_line.chars().take(PREVIEW_TITLE_MAX_CHARS).collect());
                    }
                }
            }
        }
    }
    if !has_message {
        return None;
    }
    let resolved_id = session_id.unwrap_or(fallback_id);
    if resolved_id.trim().is_empty() {
        return None;
    }
    let workspace_path = cwd.unwrap_or_else(|| {
        path.parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    Some(ClaudeImportableSession {
        session_id: resolved_id,
        workspace_path,
        source_path: path.to_path_buf(),
        updated_at: updated_at.unwrap_or(mtime_ms),
        created_at,
        preview_title,
    })
}

/// 扫描 `{HOME}/.claude/projects/**/*.jsonl` 中的可导入 Claude Code 原生会话。
pub fn scan_importable_claude_sessions(
    home_dirs: &[PathBuf],
    workspace_filter: Option<&Path>,
    modified_since: Option<u64>,
    limit: Option<usize>,
) -> Vec<ClaudeImportableSession> {
    let ws_match = workspace_filter.map(|p| normalize_workspace_match(&p.to_string_lossy()));
    let mut seen_roots = BTreeSet::new();
    let mut files = Vec::new();
    for home in home_dirs {
        let projects_root = home.join(".claude").join("projects");
        if !projects_root.is_dir() {
            continue;
        }
        let key = normalize_workspace_match(&projects_root.to_string_lossy());
        if seen_roots.insert(key) {
            collect_jsonl_files(&projects_root, 0, &mut files);
        }
    }
    let mut seen_ids = BTreeSet::new();
    let mut candidates = Vec::new();
    for file in files {
        let Some(candidate) = inspect_claude_session_file(&file) else {
            continue;
        };
        if let Some(since) = modified_since
            && candidate.updated_at < since
        {
            continue;
        }
        if let Some(expected_ws) = &ws_match
            && !expected_ws.is_empty()
            && normalize_workspace_match(&candidate.workspace_path) != *expected_ws
        {
            continue;
        }
        if seen_ids.insert(candidate.session_id.clone()) {
            candidates.push(candidate);
        }
    }
    candidates.sort_by(|left, right| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| left.session_id.cmp(&right.session_id))
    });
    if let Some(max) = limit {
        candidates.truncate(max);
    }
    candidates
}

/// 读取并归一单份 Claude Code 原生 `.jsonl` 会话消息（过滤 sidechain / synthetic 记录）。
pub fn parse_claude_session_messages(path: &Path) -> Result<Vec<ClaudeImportedMessage>, String> {
    let meta = fs::metadata(path).map_err(|error| format!("读取会话文件失败：{error}"))?;
    if meta.len() > MAX_CLAUDE_SESSION_JSONL_BYTES {
        return Err("会话文件超过体积上限".to_owned());
    }
    let text = fs::read_to_string(path).map_err(|error| format!("读取会话文件失败：{error}"))?;
    let mut messages: Vec<ClaudeImportedMessage> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if record
            .get("isSidechain")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            continue;
        }
        let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
        if !matches!(kind, "user" | "assistant") {
            continue;
        }
        if record
            .get("message")
            .and_then(|m| m.get("model"))
            .and_then(Value::as_str)
            == Some("<synthetic>")
        {
            continue;
        }
        let content = record
            .get("message")
            .and_then(|m| m.get("content"))
            .map(extract_claude_message_text)
            .unwrap_or_default();
        if content.is_empty() {
            continue;
        }
        let ts = parse_timestamp_ms(record.get("timestamp"));
        if kind == "assistant"
            && let Some(last) = messages.last_mut()
            && last.role == "assistant"
        {
            last.content.push_str("\n\n");
            last.content.push_str(&content);
            if ts.is_some() {
                last.timestamp = ts;
            }
            continue;
        }
        messages.push(ClaudeImportedMessage {
            role: kind.to_owned(),
            content,
            timestamp: ts,
        });
    }
    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestEnv {
        dir: PathBuf,
        paths: ExtensionPaths,
    }

    impl TestEnv {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "nibi-external-import-{label}-{}-{}",
                std::process::id(),
                now_stamp()
            ));
            let home = dir.join("home");
            let storage = home.join(".nibi");
            let workspace = dir.join("workspace");
            fs::create_dir_all(&home).unwrap();
            fs::create_dir_all(&workspace).unwrap();
            fs::create_dir_all(storage.join("cli")).unwrap();
            Self {
                dir,
                paths: ExtensionPaths::from_roots(&home, &storage, &workspace),
            }
        }
    }

    impl Drop for TestEnv {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn write(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    #[test]
    fn discovers_skills_commands_plugins_and_mcp_from_external_agents() {
        let env = TestEnv::new("discover");
        let home = env.paths.home();
        let workspace = env.paths.workspace();
        write(
            &home.join(".claude/skills/deploy/SKILL.md"),
            "---\nname: Deploy Helper\nversion: 1.2.0\n---\nbody",
        );
        write(
            &workspace.join(".codex/skills/review/SKILL.md"),
            "---\nname: review\n---\nbody",
        );
        // 已存在同名技能：应标为 sameNameExists 且不可导入。
        write(
            &home.join(".nibi/skills/existing/SKILL.md"),
            "---\nname: Deploy Helper\n---\nbody",
        );
        write(
            &home.join(".claude/commands/review/code.md"),
            "---\ndescription: >\n  Review code\n  carefully\nargument-hint: <path>\n---\nbody",
        );
        write(
            &workspace.join(".claude/plugins/demo/plugin.json"),
            r#"{"name":"demo","version":"0.2.0"}"#,
        );
        write(
            &home.join(".codex/config.toml"),
            "[mcp_servers.fetch]\ncommand = \"npx\"\nargs = [\"-y\", \"fetch-mcp\"]\ntimeout = 30\n[mcp_servers.fetch.env]\nTOKEN = \"x\"\n",
        );
        write(
            &home.join(".claude/settings.json"),
            r#"{"mcpServers":{"fetch":{"command":"node","args":["fetch.js"]}}}"#,
        );
        write(
            &workspace.join(".opencode/opencode.json"),
            r#"{"mcp":{"local":{"type":"local","command":["bun","run","server.ts"]}}}"#,
        );

        let skills = discover(&env.paths, ImportCategory::Skills).unwrap();
        let claude = skills
            .agents
            .iter()
            .find(|agent| agent.agent == ExternalAgent::ClaudeCode)
            .unwrap();
        let item = &claude.source_roots[0].items[0];
        assert_eq!(item.name, "Deploy Helper");
        assert_eq!(item.version.as_deref(), Some("1.2.0"));
        assert!(!item.importable);
        assert_eq!(item.skip_reason, Some("sameNameExists"));
        let codex = skills
            .agents
            .iter()
            .find(|agent| agent.agent == ExternalAgent::CodexCli)
            .unwrap();
        assert!(codex.source_roots[0].items[0].importable);

        let commands = discover(&env.paths, ImportCategory::Commands).unwrap();
        let command = commands
            .agents
            .iter()
            .find(|agent| agent.agent == ExternalAgent::ClaudeCode)
            .unwrap()
            .source_roots[0]
            .items[0]
            .clone();
        assert_eq!(command.name, "/review/code");
        assert_eq!(
            command.description.as_deref(),
            Some("Review code carefully")
        );
        assert_eq!(command.argument_hint.as_deref(), Some("<path>"));

        let plugins = discover(&env.paths, ImportCategory::Plugins).unwrap();
        let plugin = plugins
            .agents
            .iter()
            .find(|agent| agent.agent == ExternalAgent::ClaudeCode)
            .unwrap()
            .source_roots[0]
            .items[0]
            .clone();
        assert_eq!(plugin.name, "demo");
        assert_eq!(plugin.plugin_id.as_deref(), Some("demo@inline"));

        let mcp = discover(&env.paths, ImportCategory::McpServers).unwrap();
        let codex_mcp = mcp
            .agents
            .iter()
            .find(|agent| agent.agent == ExternalAgent::CodexCli)
            .unwrap()
            .source_roots[0]
            .items[0]
            .clone();
        assert_eq!(codex_mcp.name, "fetch");
        let open_code = mcp
            .agents
            .iter()
            .find(|agent| agent.agent == ExternalAgent::OpenCode)
            .unwrap()
            .source_roots[0]
            .items[0]
            .clone();
        assert_eq!(open_code.name, "local");
    }

    #[test]
    fn imports_skills_and_commands_with_copy_and_symlink() {
        let env = TestEnv::new("import-skill");
        let home = env.paths.home();
        let workspace = env.paths.workspace();
        write(
            &home.join(".claude/skills/alpha/SKILL.md"),
            "---\nname: alpha\n---\nbody",
        );
        write(
            &workspace.join(".claude/commands/review/code.md"),
            "---\ndescription: review\n---\nbody",
        );
        let selection = ImportSelection {
            agent: ExternalAgent::ClaudeCode,
            category: ImportCategory::Skills,
            source_scope: Some(ImportScope::Global),
            target_scope: Some(ImportScope::Global),
            mode: ImportMode::Copy,
            paths: None,
        };
        let summary = import_selection(&env.paths, &[selection]);
        assert_eq!(summary.success_count, 1);
        assert_eq!(summary.failed_count, 0);
        let target = home.join(".nibi/skills/alpha/SKILL.md");
        assert!(target.is_file());
        assert!(
            fs::symlink_metadata(home.join(".nibi/skills/alpha"))
                .unwrap()
                .file_type()
                .is_dir()
        );

        // 再导入一次：同名目标跳过。
        let again = import_selection(
            &env.paths,
            &[ImportSelection {
                agent: ExternalAgent::ClaudeCode,
                category: ImportCategory::Skills,
                source_scope: Some(ImportScope::Global),
                target_scope: Some(ImportScope::Global),
                mode: ImportMode::Copy,
                paths: None,
            }],
        );
        assert_eq!(again.success_count, 0);
        assert_eq!(again.skipped_count, 1);
        assert_eq!(again.task_results[0].status, "skipped");
        assert_eq!(
            again.task_results[0].items[0].skip_reason,
            Some("targetExists")
        );

        // 项目级命令导入：保留相对层级，供 slash 名称解析。
        let command_summary = import_selection(
            &env.paths,
            &[ImportSelection {
                agent: ExternalAgent::ClaudeCode,
                category: ImportCategory::Commands,
                source_scope: Some(ImportScope::Project),
                target_scope: Some(ImportScope::Project),
                mode: ImportMode::Copy,
                paths: None,
            }],
        );
        assert_eq!(command_summary.success_count, 1);
        assert!(workspace.join(".nibi/commands/review/code.md").is_file());
    }

    #[test]
    fn imports_plugins_and_registers_dirs_and_mcp_merges_config() {
        let env = TestEnv::new("import-plugin");
        let home = env.paths.home();
        write(
            &home.join(".claude/plugins/demo/plugin.json"),
            r#"{"name":"demo","version":"1.0.0"}"#,
        );
        write(
            &home.join(".claude/settings.json"),
            r#"{"mcpServers":{"fetch":{"command":"node","args":["x.js"],"timeout":5}},"keep":true}"#,
        );
        // 预置目标配置里的其他字段，确认合并保留。
        write(
            &env.paths.user_config_path(),
            r#"{"theme":"dark","plugins":{"enabledPlugins":{"x@inline":true}}}"#,
        );
        let plugin_summary = import_selection(
            &env.paths,
            &[ImportSelection {
                agent: ExternalAgent::ClaudeCode,
                category: ImportCategory::Plugins,
                source_scope: Some(ImportScope::Global),
                target_scope: Some(ImportScope::Global),
                mode: ImportMode::Copy,
                paths: None,
            }],
        );
        assert_eq!(plugin_summary.success_count, 1);
        let plugin_target = home.join(".nibi/plugins/demo");
        assert!(plugin_target.join("plugin.json").is_file());
        let config: Value =
            serde_json::from_str(&fs::read_to_string(env.paths.user_config_path()).unwrap())
                .unwrap();
        assert_eq!(config["theme"], json!("dark"));
        assert_eq!(config["plugins"]["enabledPlugins"]["x@inline"], json!(true));
        let dirs = config["plugins"]["dirs"].as_array().unwrap();
        assert_eq!(dirs.len(), 1);
        assert!(dirs[0].as_str().unwrap().ends_with("demo"));

        // 同名插件再次导入跳过（依据 config plugins.dirs 的 plugin id）。
        let plugin_again = import_selection(
            &env.paths,
            &[ImportSelection {
                agent: ExternalAgent::ClaudeCode,
                category: ImportCategory::Plugins,
                source_scope: Some(ImportScope::Global),
                target_scope: Some(ImportScope::Global),
                mode: ImportMode::Copy,
                paths: None,
            }],
        );
        assert_eq!(plugin_again.success_count, 0);
        assert_eq!(plugin_again.skipped_count, 1);

        let mcp_summary = import_selection(
            &env.paths,
            &[ImportSelection {
                agent: ExternalAgent::ClaudeCode,
                category: ImportCategory::McpServers,
                source_scope: Some(ImportScope::Global),
                target_scope: Some(ImportScope::Global),
                mode: ImportMode::Copy,
                paths: None,
            }],
        );
        assert_eq!(mcp_summary.success_count, 1);
        let config: Value =
            serde_json::from_str(&fs::read_to_string(env.paths.user_config_path()).unwrap())
                .unwrap();
        assert_eq!(config["mcp"]["servers"]["fetch"]["command"], json!("node"));
        assert!(config["mcp"]["servers"]["fetch"].get("timeout").is_none());
        assert_eq!(config["theme"], json!("dark"));
    }

    #[test]
    fn corrupt_plugin_config_rolls_back_imported_directory() {
        let env = TestEnv::new("corrupt-config");
        let home = env.paths.home();
        write(
            &home.join(".claude/plugins/demo/plugin.json"),
            r#"{"name":"demo"}"#,
        );
        write(&env.paths.user_config_path(), "{not json");
        let summary = import_selection(
            &env.paths,
            &[ImportSelection {
                agent: ExternalAgent::ClaudeCode,
                category: ImportCategory::Plugins,
                source_scope: Some(ImportScope::Global),
                target_scope: Some(ImportScope::Global),
                mode: ImportMode::Copy,
                paths: None,
            }],
        );
        assert_eq!(summary.failed_count, 1);
        assert!(!home.join(".nibi/plugins/demo").exists());
        // 损坏配置保持原样。
        assert_eq!(
            fs::read_to_string(env.paths.user_config_path()).unwrap(),
            "{not json"
        );
    }
}
