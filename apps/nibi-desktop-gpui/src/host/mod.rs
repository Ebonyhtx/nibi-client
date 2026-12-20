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

use smol::channel::Receiver;

use crate::app_control::AppControlDispatcher;
use crate::host::bus::EventBus;
use crate::kernel::{KernelClient, KernelEvent};
use crate::paths::ShellPaths;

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
    kernel: Option<Arc<KernelClient>>,
    events: EventBus<HostEvent>,
    app_control: Option<Arc<dyn AppControlDispatcher>>,
    automation: Option<Arc<crate::automation::AutomationService>>,
}

impl Host {
    pub fn new(workspace: PathBuf) -> Self {
        Self::with_paths(ShellPaths::resolve(), workspace)
    }

    pub fn with_paths(paths: Option<ShellPaths>, workspace: PathBuf) -> Self {
        Self {
            paths,
            workspace,
            kernel: None,
            events: EventBus::new(),
            app_control: None,
            automation: None,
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

    /// 订阅 Host 事件（内核事件按 generation 包装广播）。
    pub fn subscribe_events(&self) -> Receiver<HostEvent> {
        self.events.subscribe()
    }

    /// 替换当前内核进程并把它的出站事件转发到事件总线。
    pub fn spawn_kernel(&mut self, generation: u64) -> Result<Arc<KernelClient>, String> {
        self.shutdown_kernel();
        let router = std::sync::Arc::new(
            crate::reverse::ReverseRouter::with_app_control_and_automation(
                self.app_control.clone(),
                self.automation.clone(),
            ),
        );
        let client = KernelClient::spawn_with_dispatcher_and_router(&self.workspace, router)?;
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

    /// 退出路径：关闭内核 stdin 等它自行退出，超时后强杀。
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
        assert!(host.kernel().is_none());

        host.set_workspace(PathBuf::from("/ws/two"));
        assert_eq!(host.workspace(), Path::new("/ws/two"));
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
}
