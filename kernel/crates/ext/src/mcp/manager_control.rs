//! `/mcp reconnect|enable|disable`（docs/specs/rust-cli/tui-manage.md §6.1）：连接任务的唯一 owner 是
//! [`McpManager`]。重连与停用时代号加一、发取消消息并关闭旧客户端，旧任务之后的更新因代号不符被丢弃；
//! 等待用状态变化的 watch，不用超时。

use std::collections::BTreeSet;
use std::sync::{Arc, PoisonError};

use futures_util::StreamExt;
use nibi_kernel_api::env_registry::EnvironmentRegistry;
use nibi_kernel_api::manage::{McpAction, McpServerInfo};
use tokio_util::sync::CancellationToken;

use super::{McpManager, McpServer, McpStatus, Server};

impl super::Inner {
    /// 退役一个服务器的当前连接任务（换代）；`servers` 是调用方持有的锁。
    fn retire_in(
        servers: &mut std::collections::BTreeMap<String, Server>,
        name: &str,
        status: McpStatus,
        now: u64,
    ) -> Option<(
        McpServer,
        Option<Arc<super::Client>>,
        u64,
        CancellationToken,
    )> {
        let server = servers.get_mut(name)?;
        server.cancel.cancel();
        server.generation += 1;
        server.cancel = CancellationToken::new();
        server.status = status;
        server.updated_at_ms = now;
        server.tools.clear();
        server.model_tools.clear();
        server.prompts.clear();
        server.instructions = None;
        server.resources = false;
        server.reconnecting = false;
        server.era = None;
        let client = server.client.take();
        Some((
            server.config.clone(),
            client,
            server.generation,
            server.cancel.clone(),
        ))
    }

    fn retire(
        &self,
        name: &str,
        status: McpStatus,
    ) -> Option<(
        McpServer,
        Option<Arc<super::Client>>,
        u64,
        CancellationToken,
    )> {
        let mut servers = self.servers();
        let now = self.clock.now_ms();
        Self::retire_in(&mut servers, name, status, now)
    }

    /// 原子的「连接还挂在 `old` 上 → 退役」：并发重试同一服务器的调用者不会各自重启一次连接
    /// （第一个到的人换代，其余直接进等待）。
    fn retire_if_client_is(
        &self,
        name: &str,
        old: &Arc<super::Client>,
        status: McpStatus,
    ) -> Option<(
        McpServer,
        Option<Arc<super::Client>>,
        u64,
        CancellationToken,
    )> {
        let mut servers = self.servers();
        let held = servers.get(name).is_some_and(|server| {
            server.status == McpStatus::Connected
                && server
                    .client
                    .as_ref()
                    .is_some_and(|client| Arc::ptr_eq(client, old))
        });
        if !held {
            return None;
        }
        let now = self.clock.now_ms();
        Self::retire_in(&mut servers, name, status, now)
    }

    /// 换上退役时留下的新代号并起连接任务（`restart` 与重试重连共用的尾巴）。
    async fn revive(
        self: &Arc<Self>,
        config: McpServer,
        client: Option<Arc<super::Client>>,
        generation: u64,
        cancel: CancellationToken,
    ) {
        self.changed.send_modify(|version| *version += 1);
        if let Some(client) = client {
            client.close().await;
        }
        let workspace = self.workspace.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let Some(workspace) = workspace else {
            return;
        };
        let task = self.clone().run(workspace, config, generation, cancel);
        self.spawner.spawn_resident("mcp-connection", task);
    }

    /// 重新连一个服务器（重连与启用共用）。
    async fn restart(self: &Arc<Self>, name: &str) {
        let Some((config, client, generation, cancel)) = self.retire(name, McpStatus::Pending)
        else {
            return;
        };
        self.revive(config, client, generation, cancel).await;
    }

    /// 工具调用重试前的那一次重连（上游 `reconnectForRetry` 语义）：连接还挂在旧客户端上时换代
    /// 重启——传输判定的关闭不一定伴随连接任务自己的重连（服务器把关闭转成 JSON-RPC 错误回给
    /// 调用方时就是这样）；别的调用者已经重连（客户端已换）或连接任务已在退避重连（非
    /// Connected）就不重复动。之后等新客户端或重连落定。
    pub(crate) async fn reconnect_for_retry(
        self: &Arc<Self>,
        name: &str,
        old: &Arc<super::Client>,
    ) {
        if let Some((config, client, generation, cancel)) =
            self.retire_if_client_is(name, old, McpStatus::Pending)
        {
            self.revive(config, client, generation, cancel).await;
        }
        self.wait_reconnected(name, old).await;
    }

    /// App 打开等不到连接时的一次重连（上游 `reconnectMcpAppConnection` 语义）：stdio 崩溃后的
    /// failed 连接不会自行恢复，这里换代重启一次，预算内等它离开 connecting；预算内仍不可用由
    /// 调用方如实报“连接不可用”。停用的服务器不动（用户说了不用），不认识的名字也不动。
    pub(crate) async fn reconnect_for_app_open(self: &Arc<Self>, name: &str, budget_ms: u64) {
        match self.status_of(name) {
            None | Some(McpStatus::Disabled) => return,
            Some(_) => {}
        }
        self.restart(name).await;
        let deadline = self.clock.now_ms().saturating_add(budget_ms);
        self.wait_while_connecting(name, deadline).await;
    }

    fn status_of(&self, name: &str) -> Option<McpStatus> {
        self.servers()
            .get(name)
            .map(|server| server.status.clone())
    }
}

impl McpManager {
    /// 启动时停用的服务器（配置里 `enabled: false`）：登记为 disabled，不连接；`/mcp enable` 时才连。
    pub fn register_disabled(&self, servers: Vec<McpServer>) {
        {
            let now = self.0.clock.now_ms();
            let mut known = self.0.servers();
            for config in servers {
                known
                    .entry(config.name.clone())
                    .or_insert_with(|| Server::new(config, McpStatus::Disabled, now));
            }
        }
        self.0.changed.send_modify(|version| *version += 1);
    }

    /// App 打开等不到连接时的一次重连（见 [`super::Inner::reconnect_for_app_open`]）。
    pub(crate) async fn reconnect_for_app_open(&self, name: &str, budget_ms: u64) {
        self.0.reconnect_for_app_open(name, budget_ms).await;
    }

    /// 跟着注册表的连接变化（F98，remote-exec.md §25.5）：一台机器进注册表时（`/machines add` / `connect` 连上、失败之后
    /// 再连上），绑定到它、现在是失败状态的服务器重连一次（同 `/mcp reconnect`）。ssh 抖动时机器一直在注册表里，不触发。
    ///
    /// 缺陷修复（Docker 试用 L6）：以前机器后来连上时，启动时因为它不在清单里而失败的服务器一直是“未连接”，要手动
    /// `/mcp reconnect`。
    pub(super) async fn follow_machines(&self, registry: Arc<dyn EnvironmentRegistry>) {
        let names = |registry: &dyn EnvironmentRegistry| -> BTreeSet<String> {
            registry.machines().names().into_iter().collect()
        };
        let mut seen = names(registry.as_ref());
        let mut changes = registry.changes();
        while changes.next().await.is_some() {
            let now = names(registry.as_ref());
            let arrived: Vec<String> = now.difference(&seen).cloned().collect();
            seen = now;
            for machine in arrived {
                let failed: Vec<String> = self
                    .0
                    .servers()
                    .iter()
                    .filter(|(_, server)| {
                        server.config.machine.as_deref() == Some(machine.as_str())
                            && matches!(server.status, McpStatus::Failed { .. })
                    })
                    .map(|(name, _)| name.clone())
                    .collect();
                for name in failed {
                    tracing::info!(server = %name, %machine, "reconnecting an MCP server whose machine connected");
                    self.0.restart(&name).await;
                }
            }
        }
    }

    async fn stop(&self, name: &str) {
        let Some((_, client, _, _)) = self.0.retire(name, McpStatus::Disabled) else {
            return;
        };
        self.0.changed.send_modify(|version| *version += 1);
        if let Some(client) = client {
            client.close().await;
        }
    }

    /// 这套连接整个不用了（会话关闭，NIBI `createSession.mcpServers` 的会话级 manager）：取消每个连接任务、
    /// 关掉客户端、清空表。之后这个 manager 不再接服务器（它的会话已经走了）。
    pub async fn stop_all(&self) {
        let retired: Vec<Option<Arc<super::Client>>> = {
            let names: Vec<String> = self.0.servers().keys().cloned().collect();
            names
                .iter()
                .filter_map(|name| {
                    self.0
                        .retire(name, McpStatus::Disabled)
                        .map(|(_, client, _, _)| client)
                })
                .collect()
        };
        self.0.changed.send_modify(|version| *version += 1);
        for client in retired.into_iter().flatten() {
            client.close().await;
        }
        self.0.servers().clear();
    }

    /// 对这些服务器做一个动作，等重连与启用的服务器离开 connecting，返回它们改动后的状态。
    /// reconnect 跳过停用的；enable 只动停用的；disable 跳过已经停用的。不认识的名字不在结果里。
    pub async fn control(&self, action: McpAction, names: &[String]) -> Vec<McpServerInfo> {
        for name in names {
            let Some(status) = self.0.status_of(name) else {
                continue;
            };
            match (action, status) {
                (McpAction::Reconnect, McpStatus::Disabled)
                | (McpAction::Enable, McpStatus::Pending | McpStatus::Connected)
                | (McpAction::Enable, McpStatus::Failed { .. })
                | (McpAction::Disable, McpStatus::Disabled) => {}
                (McpAction::Reconnect | McpAction::Enable, _) => self.0.restart(name).await,
                (McpAction::Disable, _) => self.stop(name).await,
            }
        }
        let mut changes = self.0.changed.subscribe();
        loop {
            let pending = names
                .iter()
                .any(|name| self.0.status_of(name) == Some(McpStatus::Pending));
            if !pending || changes.changed().await.is_err() {
                break;
            }
        }
        self.server_infos()
            .into_iter()
            .filter(|info| names.contains(&info.name))
            .collect()
    }
}

#[cfg(test)]
#[path = "manager_control_tests.rs"]
mod tests;
