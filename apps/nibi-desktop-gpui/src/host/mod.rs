//! Host 服务门面（W0-01）：窗口级平台状态与内核进程监督的唯一装配点。
//!
//! 第一阶段只收口三件事：
//! - 统一路径解析结果（`ShellPaths`）与当前工作区；
//! - 内核进程的启动、替换与关闭（`KernelClient` 仍负责 V4 NDJSON 传输）；
//! - 把内核事件按 generation 包装后广播到事件总线，供当前与未来多窗口订阅。
//!
//! 业务权威（会话正文/turn/队列/Projection/usage）仍在 `nibi-rs` 内核；Host 不复制。

pub mod bus;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde_json::Value;
use smol::channel::Receiver;

use crate::app_control::AppControlDispatcher;
use crate::host::bus::EventBus;
use crate::http::ReqwestTransport;
use crate::kernel::{KernelClient, KernelEvent};
use crate::model::SessionSummary;
use crate::paths::ShellPaths;
use crate::remote_workspace::{
    RemoteProfile, RemoteTransportKind, redact_remote_text, resolve_profile_bearer_token,
};

/// Host 向窗口层发布的事件。`generation` 与窗口的 `kernel_generation` 对齐，
/// 旧内核进程的迟到事件会被窗口层丢弃。
#[derive(Debug, Clone)]
pub enum HostEvent {
    Kernel { generation: u64, event: KernelEvent },
}

#[derive(Clone)]
pub struct Host {
    paths: Option<ShellPaths>,
    workspace: PathBuf,
    remote_profile: Option<RemoteProfile>,
    kernel: Option<Arc<KernelClient>>,
    events: EventBus<HostEvent>,
    app_control: Option<Arc<dyn AppControlDispatcher>>,
    automation: Option<Arc<crate::automation::AutomationService>>,
    bot_bridge: Arc<crate::bots::BotReverseBridge>,
}

impl Host {
    pub fn new(workspace: PathBuf) -> Self {
        Self::with_paths(ShellPaths::resolve(), workspace)
    }

    pub fn with_paths(paths: Option<ShellPaths>, workspace: PathBuf) -> Self {
        Self {
            paths,
            workspace,
            remote_profile: None,
            kernel: None,
            events: EventBus::new(),
            app_control: None,
            automation: None,
            bot_bridge: Arc::new(crate::bots::BotReverseBridge::with_defaults()),
        }
    }

    /// 装配 AppControl 反向请求桥（窗口层创建后、启动内核前调用）。
    pub fn set_app_control_dispatcher(&mut self, dispatcher: Arc<dyn AppControlDispatcher>) {
        self.app_control = Some(dispatcher);
    }

    /// 装配自动化服务：`automation/*` 反向请求与调度器共用同一 SQLite 连接。
    pub fn set_automation_service(&mut self, service: Arc<crate::automation::AutomationService>) {
        self.automation = Some(service);
    }

    pub fn automation_service(&self) -> Option<&Arc<crate::automation::AutomationService>> {
        self.automation.as_ref()
    }

    /// 返回窗口级共享的 Bot 反向桥接器，供调度器与 `ReverseRouter` 共享回复目标注册表。
    pub fn bot_bridge(&self) -> &Arc<crate::bots::BotReverseBridge> {
        &self.bot_bridge
    }

    /// 替换窗口级共享的 Bot 反向桥接器（用于宿主自定义装配或测试 mock）。
    #[allow(dead_code, reason = "Host 门面装配器：供自定义宿主装配与测试注入 mock")]
    pub fn set_bot_bridge(&mut self, bridge: Arc<crate::bots::BotReverseBridge>) {
        self.bot_bridge = bridge;
    }

    /// 设置当前窗口绑定的远程工作区档案（`None` 表示本地工作区）。
    pub fn set_remote_profile(&mut self, profile: Option<RemoteProfile>) {
        self.remote_profile = profile;
    }

    #[allow(dead_code, reason = "Host 门面访问器：供远端诊断与测试使用")]
    pub fn remote_profile(&self) -> Option<&RemoteProfile> {
        self.remote_profile.as_ref()
    }

    #[allow(dead_code, reason = "Host 门面访问器：供后续 Host 模块与测试使用")]
    pub fn paths(&self) -> Option<&ShellPaths> {
        self.paths.as_ref()
    }

    #[allow(dead_code, reason = "Host 门面访问器：供后续 Host 模块与测试使用")]
    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    #[allow(dead_code, reason = "Host 门面访问器：供后续 Host 模块与测试使用")]
    pub fn set_workspace(&mut self, workspace: PathBuf) {
        self.workspace = workspace;
    }

    #[allow(dead_code, reason = "Host 门面访问器：供后续 Host 模块与测试使用")]
    pub fn kernel(&self) -> Option<&Arc<KernelClient>> {
        self.kernel.as_ref()
    }

    /// 返回当前窗口是否已挂载活动内核客户端。
    pub fn is_kernel_connected(&self) -> bool {
        self.kernel.is_some()
    }

    fn active_kernel(&self, operation: &str) -> Result<&Arc<KernelClient>, String> {
        self.kernel
            .as_ref()
            .ok_or_else(|| format!("当前窗口未连接内核，无法执行{operation}"))
    }

    /// 查询当前活动内核的真实协议能力面（`runtime/capabilities`）；未连接内核时 fail-closed。
    pub fn runtime_capabilities(&self) -> Result<Value, String> {
        self.active_kernel("内核能力查询")?.runtime_capabilities()
    }

    /// 查询当前工作区的会话列表（`session/list`）；未连接内核时 fail-closed。
    pub fn list_workspace_sessions(&self) -> Result<Vec<SessionSummary>, String> {
        self.active_kernel("工作区会话列表查询")?
            .list_sessions(&self.workspace)
    }

    /// 通知当前活动内核刷新 Provider 注册表（`provider/refreshRegistry`）；未连接内核时 fail-closed。
    pub fn refresh_provider_registry(&self) -> Result<Value, String> {
        self.active_kernel("模型提供方注册表刷新")?
            .refresh_provider_registry()
    }

    /// 向当前活动内核同步无 Secret 的账户 Provider 配置（`provider/updateAccountConfig`）；未连接内核时 fail-closed。
    pub fn update_provider_account_config(
        &self,
        revision: u64,
        providers: &Value,
    ) -> Result<Value, String> {
        self.active_kernel("账户提供方配置同步")?
            .update_provider_account_config(revision, providers)
    }

    /// 为当前工作区授予钩子信任（`workspace/hooks/trustGrant`）；未连接内核时 fail-closed。
    pub fn grant_workspace_hook_trust(&self, extra: Option<&Value>) -> Result<Value, String> {
        self.active_kernel("工作区钩子信任授权")?
            .grant_workspace_hook_trust(&self.workspace, extra)
    }

    /// 订阅 Host 事件（内核事件按 generation 包装广播）。
    pub fn subscribe_events(&self) -> Receiver<HostEvent> {
        self.events.subscribe()
    }

    /// 替换当前内核传输（本地 `nibi-rs` / 远端 SSH·WSL·Docker stdio / Source Server）
    /// 并把出站事件按 `generation` 转发到事件总线；远端失败严禁静默回落到本地。
    pub fn spawn_kernel(&mut self, generation: u64) -> Result<Arc<KernelClient>, String> {
        self.shutdown_kernel();
        let router = std::sync::Arc::new(
            crate::reverse::ReverseRouter::with_app_control_and_automation(
                self.app_control.clone(),
                self.automation.clone(),
            )
            .with_bot_bridge(self.bot_bridge.clone()),
        );
        let client = if let Some(profile) = self.remote_profile.clone() {
            match profile.kind {
                RemoteTransportKind::SourceServer => {
                    let bearer_token = resolve_profile_bearer_token(&profile)
                        .map_err(|error| redact_remote_text(&error))?;
                    KernelClient::connect_source_server(
                        &profile,
                        bearer_token,
                        Arc::new(ReqwestTransport),
                        router,
                    )
                    .map_err(|error| redact_remote_text(&error))?
                }
                RemoteTransportKind::Ssh
                | RemoteTransportKind::Wsl
                | RemoteTransportKind::Docker => {
                    KernelClient::spawn_remote_process(&profile, router)
                        .map_err(|error| redact_remote_text(&error))?
                }
            }
        } else {
            KernelClient::spawn_with_dispatcher_and_router(&self.workspace, router)?
        };
        let kernel_events = client.events();
        let bus = self.events.clone();
        let forwarder = thread::Builder::new()
            .name("nibi-host-kernel-events".to_owned())
            .spawn(move || {
                while let Ok(event) = kernel_events.recv_blocking() {
                    bus.publish(HostEvent::Kernel { generation, event });
                }
            });
        if let Err(error) = forwarder {
            client.shutdown();
            return Err(format!("无法启动 Host 内核事件线程：{error}"));
        }
        self.kernel = Some(client.clone());
        Ok(client)
    }

    pub fn shutdown_kernel(&mut self) {
        if let Some(kernel) = self.kernel.take() {
            kernel.shutdown();
        }
    }

    /// 退出路径：关闭内核 stdin 等它自行退出，超时后强杀（SourceServer 关闭 WS 连接）。
    pub fn shutdown_kernel_gracefully(&mut self, grace: Duration) {
        if let Some(kernel) = self.kernel.take() {
            kernel.shutdown_gracefully(grace);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::PathEnv;
    use crate::remote_workspace::{DESKTOP_LINK_PROFILE, RemoteConnectionStatus};

    #[test]
    fn host_tracks_workspace_and_paths() {
        let paths = ShellPaths::resolve_with(
            &PathEnv {
                home: Some("/home/nibi".to_owned()),
                ..Default::default()
            },
            None,
        )
        .expect("paths");
        let mut host = Host::with_paths(Some(paths.clone()), PathBuf::from("/ws/one"));
        assert_eq!(host.workspace(), Path::new("/ws/one"));
        assert_eq!(host.paths(), Some(&paths));
        assert!(host.remote_profile().is_none());
        assert!(host.kernel().is_none());

        host.set_workspace(PathBuf::from("/ws/two"));
        assert_eq!(host.workspace(), Path::new("/ws/two"));
    }

    #[test]
    fn host_remote_profile_fails_closed_without_local_fallback() {
        let mut host = Host::with_paths(None, PathBuf::from("/ws/local"));
        let bad_profile = RemoteProfile {
            id: "bad-ss".to_owned(),
            label: "Bad SS".to_owned(),
            kind: RemoteTransportKind::SourceServer,
            host: "file:///tmp/not-a-server".to_owned(),
            port: None,
            user: None,
            remote_path: "/srv/app".to_owned(),
            auth_ref_key: None,
            tls_enabled: false,
            last_connected_at_ms: None,
            status: RemoteConnectionStatus::Disconnected,
            last_error: None,
            last_server_version: None,
            last_min_compatible_version: None,
            lifecycle_control_supported: false,
            host_fingerprint: None,
            link_profile: DESKTOP_LINK_PROFILE.to_owned(),
            remote_session_id: None,
        };
        host.set_remote_profile(Some(bad_profile));
        assert_eq!(host.remote_profile().map(|p| p.id.as_str()), Some("bad-ss"));
        assert!(host.spawn_kernel(1).is_err());
        assert!(host.kernel().is_none());

        host.set_remote_profile(None);
        assert!(host.remote_profile().is_none());
    }

    #[test]
    fn host_events_broadcast_with_generation() {
        let host = Host::with_paths(None, PathBuf::from("/ws"));
        let first = host.subscribe_events();
        let second = host.subscribe_events();
        host.events.publish(HostEvent::Kernel {
            generation: 3,
            event: KernelEvent::Exited("done".to_owned()),
        });
        for receiver in [first, second] {
            match receiver.try_recv().expect("host event") {
                HostEvent::Kernel { generation, event } => {
                    assert_eq!(generation, 3);
                    assert!(matches!(event, KernelEvent::Exited(_)));
                }
            }
        }
    }

    #[test]
    fn host_shares_and_replaces_bot_bridge() {
        let mut host = Host::with_paths(None, PathBuf::from("/ws/bot"));
        let original = host.bot_bridge().clone();
        let cloned = host.clone();
        assert!(Arc::ptr_eq(&original, cloned.bot_bridge()));

        let custom = Arc::new(crate::bots::BotReverseBridge::with_defaults());
        host.set_bot_bridge(custom.clone());
        assert!(Arc::ptr_eq(host.bot_bridge(), &custom));
        assert!(!Arc::ptr_eq(host.bot_bridge(), &original));
    }

    #[test]
    fn host_facade_fails_closed_with_chinese_errors_when_kernel_disconnected() {
        let host = Host::with_paths(None, PathBuf::from("/ws/disconnected"));
        assert!(!host.is_kernel_connected());

        let errors = [
            host.runtime_capabilities()
                .expect_err("runtime_capabilities disconnected"),
            host.list_workspace_sessions()
                .expect_err("list_workspace_sessions disconnected"),
            host.refresh_provider_registry()
                .expect_err("refresh_provider_registry disconnected"),
            host.update_provider_account_config(1, &serde_json::json!({}))
                .expect_err("update_provider_account_config disconnected"),
            host.grant_workspace_hook_trust(None)
                .expect_err("grant_workspace_hook_trust disconnected"),
        ];
        for error in errors {
            assert!(
                error.contains("未连接内核"),
                "expected Chinese fail-closed error, got: {error}"
            );
        }
    }

    #[test]
    fn host_facade_delegates_typed_requests_to_active_kernel() {
        use std::sync::{Mutex, PoisonError};

        use serde_json::json;

        use crate::http::{HttpRequest, HttpResponse, HttpTransport};

        struct MockKernelRpc {
            calls: Mutex<Vec<(String, Value)>>,
        }

        impl HttpTransport for MockKernelRpc {
            fn execute(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
                let body = request.body.as_deref().unwrap_or_default();
                let parsed: Value = serde_json::from_slice(body).map_err(|err| err.to_string())?;
                let method = parsed["method"].as_str().unwrap_or_default().to_owned();
                let params = parsed["params"].clone();
                self.calls
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((method.clone(), params.clone()));
                let result = match method.as_str() {
                    "runtime/capabilities" => {
                        json!({"independentPlanState": true, "worktreeCwd": true})
                    }
                    "session/list" => json!({
                        "sessions": [
                            {"sessionId": "s1", "title": "First", "phase": "idle", "lastActivityAt": 10},
                            {"sessionId": "s2", "title": "Second", "phase": "running", "lastActivityAt": 20},
                        ]
                    }),
                    "provider/refreshRegistry" => json!({"refreshed": true}),
                    "provider/updateAccountConfig" => json!({
                        "receivedRevision": params["revision"],
                        "providerCount": params["providers"].as_object().map_or(0, serde_json::Map::len),
                        "status": "received",
                    }),
                    "workspace/hooks/trustGrant" => json!({"accepted": true}),
                    _ => json!({}),
                };
                let reply = json!({"jsonrpc": "2.0", "id": parsed["id"], "result": result});
                Ok(HttpResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: serde_json::to_vec(&reply).unwrap_or_default(),
                })
            }
        }

        let rpc = Arc::new(MockKernelRpc {
            calls: Mutex::new(Vec::new()),
        });
        let mut host = Host::with_paths(None, PathBuf::from("/ws/facade"));
        host.kernel = Some(KernelClient::mock_http_client(rpc.clone(), None));
        assert!(host.is_kernel_connected());

        let caps = host.runtime_capabilities().expect("runtime capabilities");
        assert_eq!(caps["independentPlanState"], json!(true));
        assert_eq!(caps["worktreeCwd"], json!(true));

        let sessions = host
            .list_workspace_sessions()
            .expect("list workspace sessions");
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].id, "s1");
        assert_eq!(sessions[1].title, "Second");

        let refreshed = host
            .refresh_provider_registry()
            .expect("refresh provider registry");
        assert_eq!(refreshed["refreshed"], json!(true));

        let providers = json!({"openai": {"enabled": true}});
        let updated = host
            .update_provider_account_config(7, &providers)
            .expect("update provider account config");
        assert_eq!(updated["receivedRevision"], json!("7"));
        assert_eq!(updated["providerCount"], json!(1));
        assert_eq!(updated["status"], json!("received"));

        let grant = host
            .grant_workspace_hook_trust(Some(&json!({
                "bundleDigest": "b".repeat(64),
                "hookDeclarationDigest": "a".repeat(64),
            })))
            .expect("grant workspace hook trust");
        assert_eq!(grant["accepted"], json!(true));

        let recorded = rpc
            .calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        assert_eq!(recorded.len(), 5);
        assert_eq!(recorded[0].0, "runtime/capabilities");
        assert_eq!(recorded[1].0, "session/list");
        assert_eq!(
            recorded[1].1["workspace"]["workspacePath"],
            json!("/ws/facade")
        );
        assert_eq!(recorded[2].0, "provider/refreshRegistry");
        assert_eq!(recorded[3].0, "provider/updateAccountConfig");
        assert_eq!(recorded[4].0, "workspace/hooks/trustGrant");
        assert_eq!(
            recorded[4].1["workspace"]["workspacePath"],
            json!("/ws/facade")
        );

        host.shutdown_kernel();
        assert!(!host.is_kernel_connected());
        assert!(host.runtime_capabilities().is_err());
    }
}
