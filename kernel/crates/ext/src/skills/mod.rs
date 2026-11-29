//! skill（docs/specs/rust-cli/ext.md §2）：发现、frontmatter、清单、Skill 工具。
//!
//! 文件经执行环境端口读；解析结果按 SKILL.md 的路径与 `FileVersion` 缓存，每一步重新列目录、
//! `stat` 每个 SKILL.md，版本变了才重读（相当于文件监视 + memoize）。

mod args;
mod body;
mod builtin;
mod closest;
pub(crate) mod frontmatter;
pub(crate) mod inline;
mod invoked;
mod listing;
mod load;
mod mentions;
mod names;
mod paths;
mod tool;
mod unknown;
mod user;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use nibi_kernel_api::env::{EnvFacts, FileVersion, WorkspaceRef};
use nibi_kernel_api::ids::SessionId;
use nibi_kernel_api::listing::ListingEntry;
use nibi_kernel_api::machine::{EnvInfo, Files};
use nibi_kernel_api::message::Message;

pub use invoked::INVOKED_SKILLS_SOURCE;
pub use tool::{SKILL_MESSAGE_SOURCE, SkillTool};
pub use user::SkillCommands;

/// SKILL.md 的 frontmatter 原文（两条 `---` 之间的内容，不含 BOM 与分隔线）；没有 frontmatter 时
/// 为 None。`nibi skills inspect` 要展示原文，与解析用同一套切分（不复制一份规则）。
pub fn frontmatter_text(raw: &str) -> Option<String> {
    frontmatter::parts(raw).map(|(yaml, _)| yaml.to_owned())
}

/// `!` 命令的执行者：注册表里的 Bash 工具、判决链与 ID（ext.md §2.5）。
pub(crate) fn runner(
    bash: Arc<dyn nibi_kernel_api::tool::Tool>,
    gate: Arc<nibi_kernel_policy::PolicyGate>,
    ids: Arc<dyn nibi_kernel_api::clock::Ids>,
) -> inline::Runner {
    inline::Runner { bash, gate, ids }
}

/// skill 从哪里来（`source`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillSource {
    Managed,
    User,
    Project,
    Plugin {
        plugin: String,
    },
    /// 内置（bundled）：只有 `/loop`（tools-more.md §17.1）。
    Builtin,
    /// 随包内置的技能包（Node `bundled-skills`，例如 `dynamic-workflows`）：文件发现，排在插件之后。
    Bundled,
}

/// `!` 命令用的 shell（frontmatter `shell`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SkillShell {
    #[default]
    Bash,
    PowerShell,
}

/// 一个 skill（解析结果里本工程用到的部分）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    /// 调用名：目录名；插件 skill 为 `<插件名>:<目录名>`。
    pub name: String,
    /// frontmatter 的 `name`（面向用户的名字）。
    pub display: Option<String>,
    pub description: String,
    pub when_to_use: Option<String>,
    pub argument_hint: Option<String>,
    pub arg_names: Vec<String>,
    pub allowed_tools: Vec<String>,
    pub disallowed_tools: Vec<String>,
    pub disable_model_invocation: bool,
    pub user_invocable: bool,
    pub paths: Option<Vec<String>>,
    pub shell: SkillShell,
    pub has_hooks: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub fork: bool,
    pub agent: Option<String>,
    /// skill 目录（执行环境里的路径）。
    pub dir: String,
    /// frontmatter 之后的正文，原样。
    pub body: String,
    pub source: SkillSource,
}

impl Skill {
    /// 只有安全字段：没有 `allowed-tools`、`disallowed-tools`、`hooks`。这样的 skill
    /// 不经询问即可调用（ext.md §2.4）。
    pub fn is_safe(&self) -> bool {
        // 内置的 `/loop` 不算安全：bundled skill 带 `argsMayContainSlashCommands` 等不在安全名单里的
        // 字段，所以要询问，dontAsk 下拒绝。
        self.source != SkillSource::Builtin
            && self.allowed_tools.is_empty()
            && self.disallowed_tools.is_empty()
            && !self.has_hooks
    }
}

/// 插件提供的 skill 根目录（ext.md §4）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSkillRoot {
    pub plugin: String,
    /// `<插件>/skills` 一类的目录。
    pub dir: String,
}

/// 会话插件根的实时来源（上游 skills-live-catalog.md 的「插件启用、停用、安装、卸载都在下一次
/// 普通模型请求生效」）：实现方按**当前**插件配置重新解析根集合。
///
/// `identity` 是便宜的失效探针（配置文件与安装清单的版本指纹），与 skill 文件的 `FileVersion`
/// memoize 同一模式——不引入文件监视：每次 `skills_for` 只做探针，指纹没变就复用上次解析的根，
/// 变了才做一次全量解析并 memoize。`identity` 返回 None 表示探针不可用：按「有变化」处理，
/// 宁可多解析一次，也不把旧根冻结在会话里。
#[async_trait]
pub trait SessionSkillRootSource: Send + Sync {
    /// 当前插件配置的版本身份；与上次解析时相同表示没有已知变化。
    async fn identity(&self, workspace: &WorkspaceRef) -> Option<String>;
    /// 按当前配置解析全部插件的 skill 根；失败时目录保持上次解析的根。
    async fn skill_roots(&self, workspace: &WorkspaceRef) -> Result<Vec<PluginSkillRoot>, String>;
}

/// 会话的插件根：创建时装入一份，运行中经 [`SessionSkillRootSource`] 失效刷新。
#[derive(Debug, Clone)]
struct SessionRoots {
    /// 上次解析对应的配置身份；None 表示还没经来源解析过（创建时装入的那份）。
    identity: Option<String>,
    roots: Vec<PluginSkillRoot>,
}

#[derive(Default)]
struct Cache {
    /// SKILL.md 路径 → 解析时的版本与结果。
    parsed: HashMap<String, (FileVersion, Arc<Skill>)>,
}

/// skill 目录的发现与缓存。
pub struct SkillCatalog {
    /// 环境事实（skill 目录的层级、路径风格）与 skill 文件；都是本机的。
    info: Arc<dyn EnvInfo>,
    files: Arc<dyn Files>,
    plugins: Mutex<Vec<PluginSkillRoot>>,
    /// 会话级插件根（NIBI 一个 app-server 承载多个会话）：有会话快照时覆盖进程级根；
    /// 装了 [`SessionSkillRootSource`] 时运行中经探针失效刷新（插件启停在下次请求生效）。
    session_plugins: Mutex<HashMap<SessionId, SessionRoots>>,
    /// 会话插件根的实时来源（入口装上，CLI/TUI 与测试没有）：None 时会话保持创建时装入的根。
    source: Mutex<Option<Arc<dyn SessionSkillRootSource>>>,
    /// 随包内置技能包的根（`<root>/<名字>/SKILL.md`）；进程级，不随会话变化。
    extra: Mutex<Vec<String>>,
    /// `features.skill` / `skills.enabled`：为假时整层 skill 不出（Node 同一判据）。
    enabled: AtomicBool,
    /// `skill` 配置里 `enable: false` 的 SKILL.md 绝对路径（Node `collectDisabledPaths`）。
    disabled: Mutex<std::collections::HashSet<String>>,
    cache: Mutex<Cache>,
    /// 单次的 `-p`（`singleShotPrintSession`）：内置 `/loop` 的 Monitor 超时随它（tools-more.md §17.1）。
    print: AtomicBool,
}

impl SkillCatalog {
    pub fn new(info: Arc<dyn EnvInfo>, files: Arc<dyn Files>) -> Self {
        Self {
            info,
            files,
            plugins: Mutex::default(),
            session_plugins: Mutex::default(),
            source: Mutex::default(),
            extra: Mutex::default(),
            enabled: AtomicBool::new(true),
            disabled: Mutex::default(),
            cache: Mutex::default(),
            print: AtomicBool::new(false),
        }
    }

    /// 内核按形态设置：`-p` 是单次的打印会话。
    pub fn set_print_session(&self, print: bool) {
        self.print.store(print, Ordering::Relaxed);
    }

    pub(crate) fn print_session(&self) -> bool {
        self.print.load(Ordering::Relaxed)
    }

    /// 换上插件的 skill 根目录（插件加载完成后，ext.md §4）。
    pub fn set_plugin_roots(&self, roots: Vec<PluginSkillRoot>) {
        *self.plugins.lock().unwrap_or_else(PoisonError::into_inner) = roots;
    }

    /// 随包内置技能包的根（Node `bundledSkillRoots`；排在插件之后，同名时前面的生效）。
    pub fn set_extra_roots(&self, roots: Vec<String>) {
        *self.extra.lock().unwrap_or_else(PoisonError::into_inner) = roots;
    }

    /// `features.skill` / `skills.enabled`：为假时整层 skill 不出。
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    /// `skill` 配置里停用的 SKILL.md 路径。
    pub fn set_disabled_paths(&self, paths: Vec<String>) {
        *self.disabled.lock().unwrap_or_else(PoisonError::into_inner) = paths.into_iter().collect();
    }

    fn disabled_paths(&self) -> std::collections::HashSet<String> {
        self.disabled
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 会话级插件根（NIBI 会话创建时装入；装了实时来源时运行中经 [`Self::plugin_roots_for`]
    /// 失效刷新——插件启停/安装/卸载在下一次普通模型请求生效）。
    pub fn set_session_plugin_roots(&self, session: SessionId, roots: Vec<PluginSkillRoot>) {
        self.session_plugins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                session,
                SessionRoots {
                    identity: None,
                    roots,
                },
            );
    }

    /// 会话插件根的实时来源（入口装上；None——CLI/TUI 与测试——保持创建时装入的快照）。
    pub(crate) fn set_session_skill_root_source(&self, source: Arc<dyn SessionSkillRootSource>) {
        *self.source.lock().unwrap_or_else(PoisonError::into_inner) = Some(source);
    }

    fn session_skill_root_source(&self) -> Option<Arc<dyn SessionSkillRootSource>> {
        self.source
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn session_roots(&self, session: &SessionId) -> Option<SessionRoots> {
        self.session_plugins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(session)
            .cloned()
    }

    /// 会话关闭时释放它的插件根。
    pub fn clear_session(&self, session: &SessionId) {
        self.session_plugins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(session);
    }

    /// 子代理继承父会话的插件根（Node 子代理 app 继承父 app 的插件配置）。
    pub fn copy_session(&self, from: &SessionId, to: SessionId) {
        let roots = self
            .session_plugins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(from)
            .cloned();
        if let Some(roots) = roots {
            self.session_plugins
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(to, roots);
        }
    }

    fn plugin_roots(&self) -> Vec<PluginSkillRoot> {
        self.plugins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 这个会话现在的插件根：没有快照时回落到进程级根；有快照且装了实时来源时先做失效探针
    /// （指纹没变复用上次解析的根），指纹变了（或探针不可用）就重新解析一次并 memoize。
    /// 解析失败保持上次根（技能面不断），下次请求再试。并发请求最多重复解析，结果一致。
    async fn plugin_roots_for(
        &self,
        session: Option<&SessionId>,
        workspace: &WorkspaceRef,
    ) -> Vec<PluginSkillRoot> {
        let Some(session) = session else {
            return self.plugin_roots();
        };
        let Some(current) = self.session_roots(session) else {
            return self.plugin_roots();
        };
        let Some(source) = self.session_skill_root_source() else {
            return current.roots;
        };
        let identity = source.identity(workspace).await;
        // 探针给出身份且与上次解析一致：配置没有已知变化，直接复用（普通请求路径上只有这次探针）。
        if identity.is_some() && current.identity == identity {
            return current.roots;
        }
        let roots = match source.skill_roots(workspace).await {
            Ok(roots) => roots,
            Err(error) => {
                tracing::warn!(
                    session = %session,
                    error,
                    "session skill roots refresh failed; keeping the previous roots"
                );
                return current.roots;
            }
        };
        // 只更新还活着的会话：clear_session 与刷新并发时不把已关闭的会话重新插回来。
        if let Some(slot) = self
            .session_plugins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(session)
        {
            *slot = SessionRoots {
                identity: identity.clone(),
                roots: roots.clone(),
            };
        }
        roots
    }

    pub(crate) fn cached(&self, path: &str, version: &FileVersion) -> Option<Arc<Skill>> {
        let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache
            .parsed
            .get(path)
            .filter(|(known, _)| known == version)
            .map(|(_, skill)| skill.clone())
    }

    pub(crate) fn remember(&self, path: String, version: FileVersion, skill: Arc<Skill>) {
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache.parsed.insert(path, (version, skill));
    }

    /// 这一步发现的全部 skill，按优先级排好、同名只留第一个（ext.md §2.1）。
    pub async fn skills(&self, workspace: &WorkspaceRef) -> Vec<Arc<Skill>> {
        self.skills_for(None, workspace).await
    }

    /// 会话级版本：有该会话的插件快照时用它（装了实时来源时先失效刷新），否则回落到进程级根（CLI/TUI）。
    pub async fn skills_for(
        &self,
        session: Option<&SessionId>,
        workspace: &WorkspaceRef,
    ) -> Vec<Arc<Skill>> {
        let facts = match self.info.facts(workspace).await {
            Ok(facts) => facts,
            Err(error) => {
                tracing::debug!(%error, "skills are not available without environment facts");
                return Vec::new();
            }
        };
        let roots = self.plugin_roots_for(session, workspace).await;
        self.skills_with(workspace, &facts, &roots, &self.extra_roots())
            .await
    }

    fn extra_roots(&self) -> Vec<String> {
        self.extra
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    async fn skills_with(
        &self,
        workspace: &WorkspaceRef,
        facts: &EnvFacts,
        plugins: &[PluginSkillRoot],
        extra: &[String],
    ) -> Vec<Arc<Skill>> {
        if !self.enabled.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let mut found = load::discover(
            self,
            workspace,
            facts,
            plugins,
            extra,
            &self.disabled_paths(),
        )
        .await;
        // 内置 skill 排在文件与插件 skill 之后，同名时前面的生效。
        found.extend(builtin::skills());
        let mut seen = HashSet::new();
        found
            .into_iter()
            .filter(|skill| seen.insert(skill.name.clone()))
            .collect()
    }

    /// 这次会话调用过的 skill（compact.md §3.4）：`history` 是全部历史，最近的在前。
    pub async fn invoked(
        &self,
        workspace: &WorkspaceRef,
        history: &[Message],
    ) -> Vec<nibi_kernel_api::listing::InvokedSkill> {
        self.invoked_for(None, workspace, history).await
    }

    pub async fn invoked_for(
        &self,
        session: Option<&SessionId>,
        workspace: &WorkspaceRef,
        history: &[Message],
    ) -> Vec<nibi_kernel_api::listing::InvokedSkill> {
        let roots = self.plugin_roots_for(session, workspace).await;
        invoked::invoked(self, workspace, history, &roots).await
    }

    /// 按名字找（Skill 工具用）。
    pub async fn find(&self, workspace: &WorkspaceRef, name: &str) -> Option<Arc<Skill>> {
        self.find_for(None, workspace, name).await
    }

    pub async fn find_for(
        &self,
        session: Option<&SessionId>,
        workspace: &WorkspaceRef,
        name: &str,
    ) -> Option<Arc<Skill>> {
        self.skills_for(session, workspace)
            .await
            .into_iter()
            .find(|skill| skill.name == name)
    }

    /// 按显式插件根找（`invoked` 的历史来源判定用）。
    pub(crate) async fn find_with(
        &self,
        workspace: &WorkspaceRef,
        name: &str,
        plugins: &[PluginSkillRoot],
    ) -> Option<Arc<Skill>> {
        let facts = self.info.facts(workspace).await.ok()?;
        self.skills_with(workspace, &facts, plugins, &self.extra_roots())
            .await
            .into_iter()
            .find(|skill| skill.name == name)
    }

    /// 这一步给模型的 skill 清单（ext.md §2.3）：去掉禁止模型调用的与未激活的条件 skill。预算按 `model` 的上下文
    /// 窗口（模型卡片，没有时 200000）与每 token 字符数（没有模型时 4）。
    pub async fn listing(
        &self,
        workspace: &WorkspaceRef,
        history: &[Message],
        model: &str,
    ) -> Vec<ListingEntry> {
        self.listing_for(None, workspace, history, model).await
    }

    pub async fn listing_for(
        &self,
        session: Option<&SessionId>,
        workspace: &WorkspaceRef,
        history: &[Message],
        model: &str,
    ) -> Vec<ListingEntry> {
        let Ok(facts) = self.info.facts(workspace).await else {
            return Vec::new();
        };
        let roots = self.plugin_roots_for(session, workspace).await;
        let skills = self
            .skills_with(workspace, &facts, &roots, &self.extra_roots())
            .await;
        let touched = paths::touched(history, facts.cwd.as_str());
        let visible: Vec<Arc<Skill>> = skills
            .iter()
            .filter(|skill| !skill.disable_model_invocation)
            .filter(|skill| paths::active(skill, &touched))
            .cloned()
            .collect();
        let window = nibi_kernel_prompts::models::card(model).map(|card| card.context_window);
        let chars = nibi_kernel_prompts::models::chars_per_token(model);
        listing::entries(&visible, &skills, listing::budget(window, chars))
    }
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
