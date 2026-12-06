//! 会话级的 MCP（NIBI `createSession.mcpServers`）：每个会话一套连接，`isolation: "workspace"` 的
//! 服务器跨会话共享一条连接。
//!
//! Node 实现里 MCP 连接在进程级的 pool 里，会话经 lease 拿到自己那批服务器：缺省 `isolation: session`
//! 每个会话一条连接，`workspace` 才跨会话复用（`pool.ts` 的 `connectionKey()` 是
//! `[serverName, scope, stableStringify(config)]`，scope 是 workspace key）。
//!
//! 这里按同一判据实现：每个会话有一个自己的 [`McpManager`]（session 级服务器），会话集合里
//! `isolation: workspace` 的服务器按 `(工作区, 名字, 配置)` 进共享表，按会话数引用计数，最后一个会话
//! 关闭时释放。会话看到的连接面是两者的合并（[`SessionConnections`]）。
//!
//! 与会话无关的进程级配置（TUI、`-p`、配置文件里的 MCP）仍走 [`Ext`](crate::Ext) 上的那个 manager；
//! 两者不混：会话带了自己的服务器时，它的工具表就是自己那批（与 Node 的 runtimeConfig.mcp 相同）。

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use async_trait::async_trait;
use nibi_kernel_api::clock::Clock;
use nibi_kernel_api::env::WorkspaceRef;
use nibi_kernel_api::ids::SessionId;
use nibi_kernel_api::mcp::McpTransport;
use nibi_kernel_api::mcp_session::{McpIsolation, SessionMcpServer};
use nibi_kernel_api::mcp_state::{McpChildProcess, McpConnections, McpView};
use nibi_kernel_api::process_table::McpResourceTarget;
use nibi_kernel_api::tool::Tool;
use nibi_kernel_base::Spawner;

use super::telemetry::{McpTelemetry, McpTelemetrySlot};
use super::{McpManager, McpScope, McpServer, McpServerOptions, McpSettings};

/// 会话 MCP 配置的实时来源（P3 MCP 配置热重载；上游 skills-live-catalog.md 的同一合同落在 MCP
/// 配置面——改用户/项目配置的 mcpServers、插件启停/安装/卸载，在运行中会话的下一次普通模型请求
/// 生效，不需要新会话）：实现方按**当前**配置重新解析会话要连的完整配置面集合。
///
/// `identity` 是便宜的失效探针（合并后的 mcp 配置段 + 插件安装清单 + 官方缓存的指纹），与技能根
/// 的 `SessionSkillRootSource` 同一模式——不引入文件监视：每次装配清单只做探针，指纹没变就复用
/// 当前连接，变了才做一次全量解析并对账。`identity` 返回 None 表示探针不可用：按「有变化」处理，
/// 宁可多解析一次，也不把旧连接冻结在会话里。
#[async_trait]
pub trait SessionMcpConfigSource: Send + Sync {
    /// 当前 MCP 配置的版本身份；与上次解析时相同表示没有已知变化。
    async fn identity(&self, workspace: &WorkspaceRef) -> Option<String>;

    /// 按当前配置解析完整的配置面服务器集合（用户/项目配置的 MCP + 插件；不含 Host
    /// `createSession.mcpServers` 注入的与内置 `node_repl`，这两类在会话里不归配置面管）。
    /// 失败时会话保持上次解析的集合。
    async fn resolve(&self, workspace: &WorkspaceRef) -> Result<Vec<SessionMcpServer>, String>;
}

/// 会话配置面的失效状态：上次解析对应的身份与配置面服务器集合。
#[derive(Clone, Default)]
struct SessionConfigState {
    /// 上次解析对应的配置身份；None 表示还没经来源解析过（创建时装入的那份）。
    identity: Option<String>,
    /// 上次解析（或创建时装入）的配置面服务器，按名字。Host 注入的、内置 `node_repl` 等其他
    /// 来源的名字不在这里，对账不碰它们的连接。
    servers: BTreeMap<String, SessionMcpServer>,
}

/// 一个会话看到的连接面：自己的连接 + 从工作区共享表借来的连接。
pub(crate) struct SessionConnections {
    session: Arc<McpManager>,
    shared: Vec<Arc<McpManager>>,
}

impl SessionConnections {
    /// 只包一套 manager（会话没有自己的服务器时回落到进程级配置）。
    pub(crate) fn single(manager: Arc<McpManager>) -> Self {
        Self {
            session: manager,
            shared: Vec::new(),
        }
    }

    fn managers(&self) -> impl Iterator<Item = &Arc<McpManager>> {
        std::iter::once(&self.session).chain(self.shared.iter())
    }

    /// 这一时点的工具表与连接状态（合并；服务器按名字排序，与单个 manager 的快照同形）。
    pub(crate) fn snapshot(&self) -> (Vec<Arc<dyn Tool>>, McpView) {
        let mut tools = Vec::new();
        let mut view = McpView::default();
        for manager in self.managers() {
            let (own_tools, own_view) = manager.snapshot();
            tools.extend(own_tools);
            view.servers.extend(own_view.servers);
            view.instructions.extend(own_view.instructions);
        }
        view.servers
            .sort_by(|left, right| left.name.cmp(&right.name));
        (tools, view)
    }

    pub(crate) fn find(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.managers().find_map(|manager| manager.find(name))
    }

    pub(crate) fn has_servers(&self) -> bool {
        self.managers().any(|manager| manager.has_servers())
    }

    #[cfg(test)]
    pub(crate) fn tools(&self) -> Vec<Arc<dyn Tool>> {
        self.snapshot().0
    }

    /// 等到每一套连接都离开 Pending（测试与 `-p` 的启动等待共用）。
    pub(crate) async fn wait_ready(&self) {
        for manager in self.managers() {
            manager.wait_ready().await;
        }
    }

    /// 知道这个服务器的那个 manager（按名字找；自己的与工作区共享的都算）。
    fn owner(&self, server: &str) -> Option<&Arc<McpManager>> {
        self.managers()
            .find(|manager| manager.view().servers.iter().any(|row| row.name == server))
    }

    /// 页面绑定的连接（`mcp/uiOpenInstance`）。
    pub(crate) fn app_connection(
        &self,
        server: &str,
    ) -> Option<nibi_kernel_api::mcp_ui::McpAppConnection> {
        self.owner(server)?.app_connection(server)
    }

    /// App 打开等不到连接时的一次重连（知道这个服务器的那个 manager 做）。
    pub(crate) async fn reconnect_for_app_open(&self, server: &str, budget_ms: u64) {
        if let Some(manager) = self.owner(server) {
            manager.reconnect_for_app_open(server, budget_ms).await;
        }
    }

    pub(crate) fn app_tool_visibility(&self, server: &str, tool: &str) -> Option<Vec<String>> {
        self.owner(server)?.app_tool_visibility(server, tool)
    }

    pub(crate) fn ui_tool(&self, server: &str, tool: &str) -> Option<Arc<dyn Tool>> {
        self.owner(server)?.ui_tool(server, tool)
    }

    pub(crate) async fn call_tool_for_ui(
        &self,
        server: &str,
        tool: &str,
        arguments: serde_json::Value,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<serde_json::Value, nibi_kernel_api::mcp_ui::McpUiError> {
        let manager = self
            .owner(server)
            .ok_or_else(nibi_kernel_api::mcp_ui::McpUiError::app_unavailable)?;
        manager
            .call_tool_for_ui(server, tool, arguments, cancel)
            .await
    }

    pub(crate) async fn list_resources(
        &self,
        server: &str,
        cursor: Option<&str>,
    ) -> Result<nibi_kernel_api::mcp_ui::McpResourcePage, nibi_kernel_api::mcp_ui::McpUiError> {
        let manager = self
            .owner(server)
            .ok_or_else(nibi_kernel_api::mcp_ui::McpUiError::app_unavailable)?;
        manager.list_resources(server, cursor).await
    }

    pub(crate) async fn list_resource_templates(
        &self,
        server: &str,
        cursor: Option<&str>,
    ) -> Result<nibi_kernel_api::mcp_ui::McpResourceTemplatePage, nibi_kernel_api::mcp_ui::McpUiError>
    {
        let manager = self
            .owner(server)
            .ok_or_else(nibi_kernel_api::mcp_ui::McpUiError::app_unavailable)?;
        manager.list_resource_templates(server, cursor).await
    }

    pub(crate) async fn read_resource(
        &self,
        server: &str,
        uri: &str,
    ) -> Result<Vec<nibi_kernel_api::mcp_ui::McpResourceContent>, nibi_kernel_api::mcp_ui::McpUiError>
    {
        let manager = self
            .owner(server)
            .ok_or_else(nibi_kernel_api::mcp_ui::McpUiError::app_unavailable)?;
        manager.read_resource(server, uri).await
    }

    pub(crate) async fn subscribe_resource(
        &self,
        server: &str,
        uri: &str,
        key: &str,
        instance: &nibi_kernel_api::mcp_ui::McpAppInstance,
    ) -> Result<(), nibi_kernel_api::mcp_ui::McpUiError> {
        let manager = self
            .owner(server)
            .ok_or_else(nibi_kernel_api::mcp_ui::McpUiError::app_unavailable)?;
        manager.subscribe_resource(server, uri, key, instance).await
    }

    pub(crate) async fn unsubscribe_resource(
        &self,
        server: &str,
        uri: &str,
        key: &str,
    ) -> Result<(), nibi_kernel_api::mcp_ui::McpUiError> {
        let manager = self
            .owner(server)
            .ok_or_else(nibi_kernel_api::mcp_ui::McpUiError::app_unavailable)?;
        manager.unsubscribe_resource(server, uri, key).await
    }

    /// 退掉前缀匹配的资源订阅（前缀由会话与页面凭证组成：试每一套连接都安全）。
    pub(crate) async fn unsubscribe_resources_for(&self, prefix: &str) {
        for manager in self.managers() {
            manager.unsubscribe_resources_for(prefix).await;
        }
    }

    /// 这套连接面用到的 manager 指针（测试断言共享/独占用）。
    #[cfg(test)]
    pub(crate) fn identities(&self) -> Vec<*const ()> {
        self.managers()
            .map(|manager| Arc::as_ptr(manager) as *const ())
            .collect()
    }

    /// 只属于工作区共享表的那些 manager 指针。
    #[cfg(test)]
    pub(crate) fn shared_identities(&self) -> Vec<*const ()> {
        self.shared
            .iter()
            .map(|manager| Arc::as_ptr(manager) as *const ())
            .collect()
    }

    /// 这个会话的主线程请求带过 WaitForMcpServers（任一部分登记即算）。
    pub(crate) fn declared(&self, session: &SessionId) -> bool {
        self.managers().any(|manager| manager.declared(session))
    }
}

#[async_trait]
impl McpConnections for SessionConnections {
    fn view(&self) -> McpView {
        self.snapshot().1
    }

    async fn wait(
        &self,
        wait_ms: u64,
        done: &(dyn for<'v> Fn(&'v McpView) -> bool + Send + Sync),
    ) -> McpView {
        let started = std::time::Instant::now();
        let mut view = self.view();
        for manager in self.managers() {
            if done(&view) {
                break;
            }
            let elapsed = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
            view = manager.wait(wait_ms.saturating_sub(elapsed), done).await;
        }
        view
    }

    fn declare_wait_tool(&self, session: &SessionId) {
        for manager in self.managers() {
            manager.declare_wait_tool(session);
        }
    }

    fn tool_wait_ms(&self) -> u64 {
        self.managers()
            .map(|manager| manager.tool_wait_ms())
            .min()
            .unwrap_or(0)
    }

    fn processes(&self) -> Vec<McpChildProcess> {
        self.managers()
            .flat_map(|manager| manager.processes())
            .collect()
    }

    fn resource_targets(&self) -> Vec<McpResourceTarget> {
        self.managers()
            .flat_map(|manager| manager.resource_targets())
            .collect()
    }
}

/// 一个会话的 MCP 连接：`owned` 表示这套连接是这个会话自己的（关闭时释放）；子代理继承的是父
/// 会话的连接（`owned: false`），关闭子会话不能把父会话的连接关掉。
struct Entry {
    connections: Arc<SessionConnections>,
    owned: bool,
    /// 这个会话当前这批服务器（插件快照 + Host `createSession.mcpServers` 合并后的完整集合）。
    servers: Vec<SessionMcpServer>,
    /// 从共享表借来的键（`owned` 时关闭要归还引用）。
    borrowed: Vec<SharedKey>,
    /// 配置面的失效状态（装了 [`SessionMcpConfigSource`] 时 [`Self::refresh_config`] 用它做
    /// 失效对账）；None 表示还没有基线（Host 先装、配置面还没记录）。
    config: Option<SessionConfigState>,
}

/// 工作区共享连接的键：Node `connectionKey()` 的 `[serverName, scope, stableStringify(config)]`
/// （scope 是 workspace key：工作区身份优先，缺失时回退根路径，K3）。
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SharedKey {
    workspace: String,
    name: String,
    config: String,
}

struct SharedEntry {
    manager: Arc<McpManager>,
    refs: usize,
}

/// 会话 → 这个会话的 MCP 连接。管理器本身很小，重活在各服务器的连接任务里。
pub(crate) struct SessionMcp {
    transport: Arc<dyn McpTransport>,
    spawner: Spawner,
    settings: McpSettings,
    clock: Arc<dyn Clock>,
    /// 进程遥测的出口（`process/mcpTelemetry`）：会话级是 `session`，共享的是 `workspace`。
    telemetry: Option<Arc<McpTelemetry>>,
    /// MCP Apps 的事件出口（`pluginUi.*` 增量）：每套 manager 装同一份。
    ui_events: Option<tokio::sync::mpsc::UnboundedSender<nibi_kernel_api::mcp_ui::McpUiEvent>>,
    /// 令牌端口（Node 的 `AuthProvider`）：会话级服务器同样走它。
    oauth: Option<Arc<dyn nibi_kernel_api::mcp::McpOAuthPort>>,
    /// MCP Apps 的实例账本：连接断了时按（会话, 服务器）作废页面凭证。`Ext::new` 建好之后装上。
    app_instances: std::sync::OnceLock<Arc<super::McpAppInstances>>,
    /// 付费插件执行期门禁：每套会话/共享 manager 建好后装上。
    paid_gate: RwLock<Option<Arc<dyn nibi_kernel_api::paid_plugin::PaidPluginGate>>>,
    /// Elicitation 类 hooks 的执行器：每套 manager 建好后装上（`Ext::attach_hooks`）。
    hooks: RwLock<Option<Arc<dyn nibi_kernel_api::hooks::HookRunner>>>,
    /// 服务器 → 插件归属（与 Ext 共享）。
    paid_owners: std::sync::OnceLock<Arc<RwLock<HashMap<String, String>>>>,
    sessions: Mutex<BTreeMap<SessionId, Entry>>,
    /// 工作区共享的连接（`isolation: "workspace"`）。
    shared: Mutex<BTreeMap<SharedKey, SharedEntry>>,
    /// 会话 MCP 配置的实时来源（入口装上，CLI/TUI 与测试没有）：None 时会话保持创建时装入的集合。
    config_source: Mutex<Option<Arc<dyn SessionMcpConfigSource>>>,
}

impl SessionMcp {
    pub(crate) fn new(
        transport: Arc<dyn McpTransport>,
        spawner: Spawner,
        settings: McpSettings,
        clock: Arc<dyn Clock>,
        telemetry: Option<Arc<McpTelemetry>>,
        ui_events: Option<tokio::sync::mpsc::UnboundedSender<nibi_kernel_api::mcp_ui::McpUiEvent>>,
        oauth: Option<Arc<dyn nibi_kernel_api::mcp::McpOAuthPort>>,
    ) -> Self {
        Self {
            transport,
            spawner,
            settings,
            clock,
            telemetry,
            ui_events,
            oauth,
            app_instances: std::sync::OnceLock::new(),
            paid_gate: RwLock::new(None),
            hooks: RwLock::new(None),
            paid_owners: std::sync::OnceLock::new(),
            sessions: Mutex::default(),
            shared: Mutex::default(),
            config_source: Mutex::new(None),
        }
    }

    /// 装上会话 MCP 配置的实时来源（入口装上；None——CLI/TUI 与测试——保持创建时装入的集合）。
    pub(crate) fn set_config_source(&self, source: Arc<dyn SessionMcpConfigSource>) {
        *self
            .config_source
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(source);
    }

    fn config_source(&self) -> Option<Arc<dyn SessionMcpConfigSource>> {
        self.config_source
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 装上付费插件执行期门禁：之后新建的会话/共享 manager 都会带上。
    pub(crate) fn attach_paid_gate(
        &self,
        gate: Arc<dyn nibi_kernel_api::paid_plugin::PaidPluginGate>,
    ) {
        *self
            .paid_gate
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(gate);
    }

    /// 装上 Elicitation 类 hooks 的执行器：之后新建的会话/共享 manager 都会带上（ext.md §3.13.6）。
    pub(crate) fn attach_hooks(&self, hooks: Arc<dyn nibi_kernel_api::hooks::HookRunner>) {
        *self.hooks.write().unwrap_or_else(PoisonError::into_inner) = Some(hooks);
    }

    /// 装上服务器 → 插件归属表（与 Ext 共享，可更新）。
    pub(crate) fn attach_paid_owners(&self, owners: Arc<RwLock<HashMap<String, String>>>) {
        let _ = self.paid_owners.set(owners);
    }

    /// 装上 MCP Apps 的实例账本：连接断了时作废页面凭证。
    pub(crate) fn set_app_instances(&self, instances: Arc<super::McpAppInstances>) {
        let _ = self.app_instances.set(instances);
    }

    /// 当前所有会话级 manager（含工作区共享的；同一份只返回一次）。`process/childProcesses` 与
    /// 五分钟采样都要看到这条路径上的连接——NIBI 的桌面会话走的正是它。
    pub(crate) fn managers(&self) -> Vec<Arc<dyn McpConnections>> {
        let mut seen: Vec<*const ()> = Vec::new();
        let mut managers: Vec<Arc<dyn McpConnections>> = Vec::new();
        let mut push = |manager: &Arc<McpManager>, seen: &mut Vec<*const ()>| {
            let pointer = Arc::as_ptr(manager) as *const ();
            if seen.contains(&pointer) {
                return;
            }
            seen.push(pointer);
            managers.push(manager.clone());
        };
        for entry in self.sessions().values() {
            push(&entry.connections.session, &mut seen);
            for manager in &entry.connections.shared {
                push(manager, &mut seen);
            }
        }
        managers
    }

    fn sessions(&self) -> MutexGuard<'_, BTreeMap<SessionId, Entry>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn shared(&self) -> MutexGuard<'_, BTreeMap<SharedKey, SharedEntry>> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 给会话装上这批服务器并开始连接（不等待）。同一会话再给一次时**合并**：
    /// 插件快照先装、Host 的 `createSession.mcpServers` 后装，同名覆盖、新名字追加；
    /// 最后仍是一套完整集合（Node 一次给全量，这里分两次给的是同一事实）。
    pub(crate) fn start(
        &self,
        session: &SessionId,
        workspace: &WorkspaceRef,
        servers: Vec<SessionMcpServer>,
    ) -> Arc<SessionConnections> {
        self.install(
            session,
            workspace,
            self.settings.workspace_identity(),
            servers,
            true,
        )
    }

    /// 换掉这个会话的整套服务器（Node `connectConfiguredServers` 的“这次给的是完整集合”）。
    #[cfg(test)]
    pub(crate) fn replace(
        &self,
        session: &SessionId,
        workspace: &WorkspaceRef,
        servers: Vec<SessionMcpServer>,
    ) -> Arc<SessionConnections> {
        self.install(
            session,
            workspace,
            self.settings.workspace_identity(),
            servers,
            false,
        )
    }

    /// 测试入口：显式给工作区身份（生产路径从 [`McpSettings::workspace_identity`] 取）。
    #[cfg(test)]
    pub(crate) fn start_with_identity(
        &self,
        session: &SessionId,
        workspace: &WorkspaceRef,
        identity: Option<&str>,
        servers: Vec<SessionMcpServer>,
    ) -> Arc<SessionConnections> {
        self.install(session, workspace, identity, servers, true)
    }

    fn install(
        &self,
        session: &SessionId,
        workspace: &WorkspaceRef,
        identity: Option<&str>,
        servers: Vec<SessionMcpServer>,
        merge: bool,
    ) -> Arc<SessionConnections> {
        let previous = self.sessions().remove(session);
        // 继承来的条目不是自己的连接：不并进新集合，也不释放。
        let mut merged = if merge {
            previous
                .as_ref()
                .filter(|entry| entry.owned)
                .map(|entry| entry.servers.clone())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        for server in servers {
            match merged.iter_mut().find(|known| known.name == server.name) {
                Some(known) => *known = server,
                None => merged.push(server),
            }
        }
        let (workspace_servers, session_servers): (Vec<_>, Vec<_>) = merged
            .iter()
            .cloned()
            .partition(|server| server.isolation == McpIsolation::Workspace);
        let manager = self.manager(Some(session), "session");
        manager.start(workspace.clone(), to_servers(session_servers));
        let mut borrowed = Vec::new();
        let mut shared = Vec::new();
        for server in workspace_servers {
            // 工作区共享的 scope：优先 Host 注入的工作区身份（远程 / 别名工作区的稳定 key），缺失时
            // 回退根路径（Node `workspaceKey = workspaceIdentity?.trim() || workspacePath`，K3）：
            // worktree / 别名会话因此共享同一条连接，同一根路径、不同身份不串。
            let key = SharedKey {
                workspace: identity
                    .unwrap_or_else(|| workspace.root.as_str())
                    .to_owned(),
                name: server.name.clone(),
                config: config_fingerprint(&server),
            };
            let manager = self.borrow_shared(key.clone(), workspace, &server);
            borrowed.push(key);
            shared.push(manager);
        }
        let connections = Arc::new(SessionConnections {
            session: manager,
            shared,
        });
        self.sessions().insert(
            session.clone(),
            Entry {
                connections: connections.clone(),
                owned: true,
                servers: merged,
                borrowed,
                config: None,
            },
        );
        if let Some(previous) = previous.filter(|entry| entry.owned) {
            self.release(previous);
        }
        connections
    }

    /// 共享表里拿一条连接（没有就建），引用数加一。
    fn borrow_shared(
        &self,
        key: SharedKey,
        workspace: &WorkspaceRef,
        server: &SessionMcpServer,
    ) -> Arc<McpManager> {
        let mut table = self.shared();
        if let Some(entry) = table.get_mut(&key) {
            entry.refs += 1;
            return entry.manager.clone();
        }
        let manager = self.manager(None, "workspace");
        manager.start(workspace.clone(), to_servers(vec![server.clone()]));
        table.insert(
            key,
            SharedEntry {
                manager: manager.clone(),
                refs: 1,
            },
        );
        manager
    }

    /// 新的一套连接（会话级或工作区级），遥测与页面账本的隔离口径跟着传。
    fn manager(&self, session: Option<&SessionId>, isolation: &'static str) -> Arc<McpManager> {
        let manager = Arc::new(McpManager::new(
            self.transport.clone(),
            self.spawner.clone(),
            self.settings.clone(),
            self.clock.clone(),
        ));
        if let Some(telemetry) = self.telemetry.clone() {
            manager.attach_telemetry(McpTelemetrySlot {
                telemetry,
                isolation,
                session: session.cloned(),
            });
        }
        if let Some(oauth) = self.oauth.clone() {
            manager.attach_oauth(oauth);
        }
        if let Some(gate) = self
            .paid_gate
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            manager.attach_paid_gate(gate);
        }
        if let Some(hooks) = self
            .hooks
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            manager.attach_hooks(hooks);
        }
        if let Some(owners) = self.paid_owners.get() {
            manager.attach_paid_owners(owners.clone());
        }
        if let Some(events) = self.ui_events.clone() {
            manager.attach_ui_events(events);
        }
        if let Some(instances) = self.app_instances.get().cloned() {
            // 共享服务器断线时，所有会话的页面凭证都要作废（server 维度，不按会话过滤）。
            let session = session.cloned();
            manager.set_on_connection_lost(Arc::new(move |server| {
                instances.close_server(session.as_ref().map(SessionId::as_str), server);
            }));
        }
        manager
    }

    /// 会话现在的连接面；没带过服务器（或已关闭）时为 None，工具表回落到进程级配置。
    pub(crate) fn manager_of(&self, session: &SessionId) -> Option<Arc<SessionConnections>> {
        self.sessions()
            .get(session)
            .map(|entry| entry.connections.clone())
    }

    /// 子代理会话继承父会话的连接（NIBI `createSession.mcpServers`）：Node 的子代理 app 直接拿父的
    /// `config.mcp`，工具可见性相同。共用同一个连接面，不另建连接；父会话没有时什么都不做。
    pub(crate) fn inherit(&self, parent: &SessionId, child: &SessionId) {
        let inherited = self.sessions().get(parent).map(|entry| Entry {
            connections: entry.connections.clone(),
            owned: false,
            servers: entry.servers.clone(),
            borrowed: Vec::new(),
            // 继承的条目不参与失效对账：父会话刷新它自己的连接面，子会话跟着同一套。
            config: None,
        });
        if let Some(inherited) = inherited {
            self.sessions().insert(child.clone(), inherited);
        }
    }

    /// 会话关闭：取消连接任务、关掉客户端（在后台任务里做，关闭路径不等待 IO）。继承来的条目只是
    /// 从表里移掉，父会话的连接照常。
    pub(crate) fn stop(&self, session: &SessionId) {
        if let Some(entry) = self.sessions().remove(session)
            && entry.owned
        {
            self.release(entry);
        }
    }

    /// 释放一套连接：会话自己的 manager 停掉；共享的引用计数减一，减到 0 才停。
    fn release(&self, entry: Entry) {
        self.spawn_stop(entry.connections.session.clone());
        self.release_shared(entry.borrowed);
    }

    /// 归还一批共享连接的引用（失效对账与整个条目的释放共用）：引用计数减一，减到 0 才停。
    fn release_shared(&self, keys: Vec<SharedKey>) {
        if keys.is_empty() {
            return;
        }
        let mut stopping = Vec::new();
        {
            let mut table = self.shared();
            for key in keys {
                let unused = match table.get_mut(&key) {
                    Some(shared) => {
                        shared.refs = shared.refs.saturating_sub(1);
                        shared.refs == 0
                    }
                    None => false,
                };
                if unused && let Some(shared) = table.remove(&key) {
                    stopping.push(shared.manager);
                }
            }
        }
        for manager in stopping {
            self.spawn_stop(manager);
        }
    }

    /// 记录会话的配置面服务器集合（runtime 装会话插件 MCP 时调，[`SessionMcpConfigSource`] 装上后
    /// 这是失效对账的基线）：只有这里记录过的名字归配置面管；Host `createSession.mcpServers` 等
    /// 其他来源的名字不参与对账。
    pub(crate) fn note_config_servers(&self, session: &SessionId, servers: Vec<SessionMcpServer>) {
        let mut sessions = self.sessions();
        let Some(entry) = sessions.get_mut(session) else {
            return;
        };
        let state = entry.config.get_or_insert_with(SessionConfigState::default);
        for server in servers {
            state.servers.insert(server.name.clone(), server);
        }
    }

    /// 会话 MCP 配置的失效刷新（P3 配置热重载）：装了 [`SessionMcpConfigSource`] 的会话在每步的
    /// 清单装配时先做探针——指纹没变直接复用当前连接（普通请求路径上只有这次探针）；指纹变了按
    /// 当前配置重算服务器集合并与连接对账：新增的启动、移除的退役、配置变化的换代 restart
    /// （[`McpManager::reconcile`] 的完整集合语义，工作区信任闸门在 manager 里照走）。解析失败
    /// 保持上次集合、不前移身份（fail-soft，下次请求再试）；探针给不出身份（None）按「有变化」
    /// 处理（fail-open 向正确性）。
    pub(crate) async fn refresh_config(&self, session: &SessionId, workspace: &WorkspaceRef) {
        let Some(source) = self.config_source() else {
            return;
        };
        // 探针不持锁：取一份基线快照就放（继承来的条目不是自己的连接——父会话刷新它自己的
        // 连接面，子会话跟着同一套）。没有条目的会话（创建时零服务器）按「可以补装」处理。
        let (had_entry, owned, state) = {
            let sessions = self.sessions();
            match sessions.get(session) {
                Some(entry) => (true, entry.owned, entry.config.clone()),
                None => (false, true, None),
            }
        };
        if !owned {
            return;
        }
        let identity = source.identity(workspace).await;
        // 探针给出身份且与上次解析一致：配置没有已知变化，直接复用当前连接。
        if let Some(state) = &state
            && identity.is_some()
            && state.identity == identity
        {
            return;
        }
        let resolved = match source.resolve(workspace).await {
            Ok(resolved) => resolved,
            Err(error) => {
                tracing::warn!(
                    session = %session,
                    error,
                    "session mcp config refresh failed; keeping the previous servers"
                );
                return;
            }
        };
        // 探针期间会话可能已关闭：只更新还活着的条目（clear_session 与刷新并发时不插回已关闭的
        // 会话）。本来就没有条目的会话（创建时零服务器）在配置面出现服务器时按当前配置补装
        // （新增语义），与 [`Self::install`] 给新会话装的形状一致；解析为空就不建。
        let mut sessions = self.sessions();
        let Some(entry) = sessions.get_mut(session) else {
            drop(sessions);
            if had_entry || resolved.is_empty() {
                return;
            }
            self.start(session, workspace, resolved.clone());
            self.note_config_servers(session, resolved);
            return;
        };
        if !entry.owned {
            return;
        }
        let previous = entry.config.clone().unwrap_or_default();
        let desired: BTreeMap<String, SessionMcpServer> = resolved
            .into_iter()
            .map(|server| (server.name.clone(), server))
            .collect();
        // 不归配置面管的连接（Host `createSession.mcpServers` 注入的、内置 `node_repl`）：
        // 集合里保留、对账不主动动它们。
        let mut merged: Vec<SessionMcpServer> = entry
            .servers
            .iter()
            .filter(|server| !previous.servers.contains_key(&server.name))
            .cloned()
            .collect();
        for (name, server) in &desired {
            // 配置面与外部来源同名时以配置面为准（它按当前配置重算过）。
            match merged.iter_mut().find(|known| known.name == *name) {
                Some(known) => *known = server.clone(),
                None => merged.push(server.clone()),
            }
        }
        // 工作区共享连接的 scope：与 install 同一判据（Host 注入的工作区身份优先，缺失回退根路径）。
        let scope = self
            .settings
            .workspace_identity()
            .unwrap_or_else(|| workspace.root.as_str())
            .to_owned();
        let shared_key = |server: &SessionMcpServer| SharedKey {
            workspace: scope.clone(),
            name: server.name.clone(),
            config: config_fingerprint(server),
        };
        let (shared_servers, session_servers): (Vec<_>, Vec<_>) = merged
            .iter()
            .cloned()
            .partition(|server| server.isolation == McpIsolation::Workspace);
        // 会话级：完整集合收敛到会话 manager（缺席退役、新名连接、配置变化换代；`reconcile`
        // 同步返回，连接在后台任务里进行）。
        entry
            .connections
            .session
            .reconcile(workspace.clone(), to_servers(session_servers));
        // 工作区共享：按 (工作区, 名字, 配置指纹) 的键对账——缺席的键归还引用（减到 0 才停），
        // 新增的键借入；没变的键不动（连接保持，引用数不变）。连接面的 `shared` 列表在 install
        // 里是固定的：键有变化时照 install 的形状重建一个 [`SessionConnections`]。
        let next_keys: Vec<SharedKey> = shared_servers.iter().map(shared_key).collect();
        let stale: Vec<SharedKey> = entry
            .borrowed
            .iter()
            .filter(|key| !next_keys.contains(key))
            .cloned()
            .collect();
        self.release_shared(stale);
        let mut borrowed = Vec::new();
        let mut shared_managers = Vec::new();
        for (key, server) in next_keys.into_iter().zip(shared_servers) {
            // 外部来源借过的键（同名同配置）不再重复借：引用数会翻倍。
            if !entry.borrowed.contains(&key) {
                self.borrow_shared(key.clone(), workspace, &server);
            }
            if let Some(shared) = self.shared().get(&key) {
                shared_managers.push(shared.manager.clone());
            }
            borrowed.push(key);
        }
        entry.borrowed = borrowed;
        entry.connections = Arc::new(SessionConnections {
            session: entry.connections.session.clone(),
            shared: shared_managers,
        });
        entry.servers = merged;
        entry.config = Some(SessionConfigState {
            identity,
            servers: desired,
        });
    }

    fn spawn_stop(&self, manager: Arc<McpManager>) {
        let task = async move { manager.stop_all().await };
        self.spawner.spawn_resident("mcp-session-stop", task);
    }
}

/// 协议的类型换成 ext 的配置快照：作用域是 `Dynamic`（`--mcp-config` 那一档），不绑定远端机器。
fn to_servers(servers: Vec<SessionMcpServer>) -> Vec<McpServer> {
    servers.into_iter().map(to_server).collect()
}

/// 单个协议服务器换 ext 的配置快照（失效对账与整套安装共用）。
fn to_server(server: SessionMcpServer) -> McpServer {
    McpServer {
        name: server.name,
        scope: McpScope::Dynamic,
        transport: server.transport,
        options: McpServerOptions {
            timeout_ms: server.timeout_ms,
            always_load: server.always_load,
        },
        machine: None,
        oauth: server.oauth,
        protocol: server.protocol_version,
    }
}

/// 共享连接的配置指纹（Node `stableStringify(config)` 的同一用法）：配置变了就是另一条连接。
fn config_fingerprint(server: &SessionMcpServer) -> String {
    serde_json::json!({
        "transport": server.transport,
        "alwaysLoad": server.always_load,
        "timeoutMs": server.timeout_ms,
        "oauth": server.oauth,
        "protocolVersion": server.protocol_version,
    })
    .to_string()
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
mod tests;
