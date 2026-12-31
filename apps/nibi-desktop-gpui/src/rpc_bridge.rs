//! 纯 Rust 回环 WebSocket RPC 桥与本地媒体预览 HTTP 服务（零额外 WebSocket crate）。
//!
//! 复用进程内共享 Tokio 运行时（`crate::http::spawn_on_net_runtime`）与 `ring` SHA-1 /
//! `base64`，在 `127.0.0.1:0` 提供：
//! - `GET /rpc?token=<64-hex>`：RFC 6455 WebSocket 升级与常量时间 32 字节 CSPRNG 令牌校验；
//! - `GET /media?path=<enc>&token=<64-hex>`：受控本地图片/音视频/PDF 只读预览（含 `Range` 支持）；
//! - 完整 JSON-RPC 2.0 请求/响应帧与 `platform` / `service` 事件推送（含动态订阅 `__listen__` / `__unlisten__`）。

use std::collections::{BTreeMap, HashMap};
use std::net::TcpListener as StdTcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc as tokio_mpsc;

use crate::app_control::{
    APP_CONTROL_TIMEOUT, AppControlAction, AppControlBridge, AppControlCall, AppControlDispatcher,
    AppControlReceipts, OpenSessionCheck, UI_TARGET, list_projects_response, ok_result,
    open_session_check, session_archived_response, set_session_archived_response,
    set_session_pinned_response,
};
use crate::automation::AutomationService;
use crate::browser_preview::LocalPreviewKey;
use crate::embedded_assets::{extract_query_param, read_local_media_file};
use crate::host::{Host, HostEvent};
use crate::kernel::KernelEvent;
use crate::rpc_dispatch::RpcContext;
use crate::terminal::{TerminalEvent, TerminalService};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_WS_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;
const BROADCAST_CLAIM_TTL: Duration = Duration::from_secs(30);

static NEXT_BRIDGE_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

type ShutdownHook = Box<dyn FnOnce() + Send + 'static>;

/// 桥接层发往原生窗口壳（`tao` + `wry`）的窗口级命令。
#[derive(Debug, Clone, PartialEq)]
pub enum ShellCommand {
    StartDrag,
    Minimize,
    ToggleMaximize,
    ToggleFullscreen,
    CloseWindow,
    ResetWindowSize,
    SetZoom(i32),
    SetTitleBarTheme(String),
    ToggleDevTools,
    UpdateUnreadBadge(usize),
    RelaunchApp,
    OpenWorkspacePath(PathBuf),
    OpenChildWindow(String),
    ClearAllData,
    BrowserSyncSurface {
        tab_id: String,
        url: Option<String>,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        scale_factor: f64,
        visible: bool,
    },
    BrowserNavigate {
        tab_id: String,
        url: String,
    },
    BrowserReload {
        tab_id: String,
    },
    BrowserGoBack {
        tab_id: String,
    },
    BrowserGoForward {
        tab_id: String,
    },
    BrowserStop {
        tab_id: String,
    },
    BrowserCloseTab {
        tab_id: String,
    },
    BrowserSetZoom {
        tab_id: String,
        scale: f64,
    },
}

/// 主窗口壳同步给桥接层的窗口态快照。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WindowChromeSnapshot {
    pub is_maximized: bool,
    pub is_fullscreen: bool,
    pub zoom_level: i32,
}

/// BYO-Relay 当前远程控制状态（零中心化账号门禁）。
#[derive(Debug, Clone, Default)]
pub struct ByoRelayRuntimeState {
    pub status: String,
    pub session_id: Option<String>,
    pub relay_url: Option<String>,
    pub qr_url: Option<String>,
    pub connect_url: Option<String>,
    pub workspace_path: Option<String>,
    pub expires_at: Option<u64>,
    pub error: Option<String>,
}

/// RPC 桥初始化配置。
pub struct RpcBridgeConfig {
    pub initial_workspace: Option<PathBuf>,
    pub snapshot_mode: bool,
    pub snapshot_scene: Option<String>,
    pub app_version: String,
    pub device_id: String,
    pub shell_sender: Option<Arc<dyn Fn(ShellCommand) + Send + Sync>>,
}

#[derive(Debug, Clone)]
struct DynamicSubscription {
    service: String,
    event_name: String,
    key: Option<String>,
    sub_id: String,
}

#[derive(Default)]
struct ConnectionHub {
    next_conn_id: u64,
    clients: HashMap<u64, tokio_mpsc::UnboundedSender<String>>,
    subscriptions: HashMap<u64, Vec<DynamicSubscription>>,
}

impl ConnectionHub {
    fn register(&mut self, tx: tokio_mpsc::UnboundedSender<String>) -> u64 {
        self.next_conn_id = self.next_conn_id.saturating_add(1);
        let id = self.next_conn_id;
        self.clients.insert(id, tx);
        self.subscriptions.insert(id, Vec::new());
        id
    }

    fn unregister(&mut self, conn_id: u64) {
        self.clients.remove(&conn_id);
        self.subscriptions.remove(&conn_id);
    }

    fn add_subscription(&mut self, conn_id: u64, sub: DynamicSubscription) {
        if let Some(list) = self.subscriptions.get_mut(&conn_id) {
            list.retain(|existing| existing.sub_id != sub.sub_id);
            list.push(sub);
        }
    }

    fn remove_subscription(&mut self, conn_id: u64, sub_id: &str) {
        if let Some(list) = self.subscriptions.get_mut(&conn_id) {
            list.retain(|existing| existing.sub_id != sub_id);
        }
    }

    fn broadcast_text(&self, payload: &str) {
        for tx in self.clients.values() {
            let _ = tx.send(payload.to_owned());
        }
    }

    fn broadcast_service_event(
        &self,
        service: &str,
        event_name: &str,
        payload: &Value,
        key: Option<&str>,
    ) {
        for (conn_id, tx) in &self.clients {
            let matching_subs: Vec<String> = self
                .subscriptions
                .get(conn_id)
                .map(|subs| {
                    subs.iter()
                        .filter(|sub| {
                            sub.service == service
                                && sub.event_name == event_name
                                && match (&sub.key, key) {
                                    (Some(expected), Some(actual)) => expected == actual,
                                    (None, _) | (Some(_), None) => true,
                                }
                        })
                        .map(|sub| sub.sub_id.clone())
                        .collect()
                })
                .unwrap_or_default();

            if matching_subs.is_empty() {
                let mut frame = json!({
                    "event": true,
                    "domain": "service",
                    "service": service,
                    "name": event_name,
                    "payload": payload,
                });
                if let Some(key) = key
                    && let Some(obj) = frame.as_object_mut()
                {
                    obj.insert("key".to_owned(), Value::String(key.to_owned()));
                }
                let _ = tx.send(frame.to_string());
            } else {
                for sub_id in matching_subs {
                    let mut frame = json!({
                        "event": true,
                        "domain": "service",
                        "service": service,
                        "name": event_name,
                        "payload": payload,
                        "subId": sub_id,
                    });
                    if let Some(key) = key
                        && let Some(obj) = frame.as_object_mut()
                    {
                        obj.insert("key".to_owned(), Value::String(key.to_owned()));
                    }
                    let _ = tx.send(frame.to_string());
                }
            }
        }
    }
}

/// 可跨线程克隆的事件推送句柄，供后台监听/调度器异步向 WebView 广播事件。
#[derive(Clone)]
pub(crate) struct RpcEventEmitter {
    hub: Arc<Mutex<ConnectionHub>>,
    shutdown_flag: Arc<AtomicBool>,
}

impl RpcEventEmitter {
    pub(crate) fn is_shutting_down(&self) -> bool {
        self.shutdown_flag.load(Ordering::Acquire)
    }

    pub(crate) fn push_platform_event(&self, name: &str, payload: Value) {
        let frame = json!({
            "event": true,
            "domain": "platform",
            "service": "platform",
            "name": name,
            "payload": payload,
        })
        .to_string();
        self.hub
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .broadcast_text(&frame);
    }

    pub(crate) fn push_service_event(
        &self,
        service: &str,
        name: &str,
        payload: Value,
        key: Option<&str>,
    ) {
        self.hub
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .broadcast_service_event(service, name, &payload, key);
    }
}

enum BroadcastClaimEntry {
    Pending { token: String, expires_at: Instant },
    Committed,
}

/// 桥接实例内 `broadcast` 频道的跨窗口租约与提交注册表。
#[derive(Default)]
pub(crate) struct BroadcastClaimRegistry {
    next_token_id: u64,
    claims: HashMap<String, BroadcastClaimEntry>,
}

impl BroadcastClaimRegistry {
    fn evict_expired(&mut self, now: Instant) {
        self.claims.retain(|_, entry| match entry {
            BroadcastClaimEntry::Pending { expires_at, .. } => *expires_at > now,
            BroadcastClaimEntry::Committed => true,
        });
    }

    pub(crate) fn acquire(&mut self, key: &str) -> Value {
        let now = Instant::now();
        self.evict_expired(now);
        if let Some(existing) = self.claims.get(key) {
            return match existing {
                BroadcastClaimEntry::Committed => json!({ "status": "committed" }),
                BroadcastClaimEntry::Pending { expires_at, .. } => {
                    let remaining_ms = expires_at
                        .saturating_duration_since(now)
                        .as_millis()
                        .clamp(50, 1_000) as u64;
                    json!({
                        "status": "busy",
                        "retryAfterMs": remaining_ms,
                    })
                }
            };
        }
        self.next_token_id = self.next_token_id.saturating_add(1);
        let token = format!("claim-{}", self.next_token_id);
        self.claims.insert(
            key.to_owned(),
            BroadcastClaimEntry::Pending {
                token: token.clone(),
                expires_at: now + BROADCAST_CLAIM_TTL,
            },
        );
        json!({
            "status": "acquired",
            "lease": {
                "key": key,
                "token": token,
            },
        })
    }

    pub(crate) fn try_claim(&mut self, key: &str) -> bool {
        let now = Instant::now();
        self.evict_expired(now);
        if self.claims.contains_key(key) {
            return false;
        }
        self.claims
            .insert(key.to_owned(), BroadcastClaimEntry::Committed);
        true
    }

    pub(crate) fn commit(&mut self, key: &str, token: &str) {
        let now = Instant::now();
        self.evict_expired(now);
        let should_commit = matches!(
            self.claims.get(key),
            Some(BroadcastClaimEntry::Pending { token: current, .. }) if current == token
        );
        if should_commit {
            self.claims
                .insert(key.to_owned(), BroadcastClaimEntry::Committed);
        }
    }

    pub(crate) fn release(&mut self, key: &str, token: &str) {
        let should_remove = matches!(
            self.claims.get(key),
            Some(BroadcastClaimEntry::Pending { token: current, .. }) if current == token
        );
        if should_remove {
            self.claims.remove(key);
        }
    }
}

/// 纯 Rust 回环 WebSocket RPC 桥实例。
pub struct RpcBridge {
    instance_id: u64,
    port: u16,
    token: String,
    device_id: String,
    app_version: String,
    snapshot_mode: bool,
    snapshot_scene: Option<String>,
    shutdown_flag: Arc<AtomicBool>,
    shutdown_hooks: Mutex<Vec<ShutdownHook>>,
    hub: Arc<Mutex<ConnectionHub>>,
    chrome: Arc<Mutex<WindowChromeSnapshot>>,
    shell_sender: Option<Arc<dyn Fn(ShellCommand) + Send + Sync>>,
    terminal_service: Arc<TerminalService>,
    host: Arc<Mutex<Host>>,
    automation_service: Option<Arc<AutomationService>>,
    app_control_bridge: Arc<AppControlBridge>,
    broadcast_claims: Mutex<BroadcastClaimRegistry>,
    kernel_generation: AtomicU64,
    relay_state: Arc<Mutex<ByoRelayRuntimeState>>,
    preview_key: LocalPreviewKey,
    workspace: Arc<Mutex<PathBuf>>,
    active_task_session: Arc<Mutex<Option<String>>>,
    window_tabs: Arc<Mutex<Vec<String>>>,
    watchers: Arc<Mutex<BTreeMap<String, PathBuf>>>,
    next_watcher_id: AtomicU64,
    next_frame_ordinal: AtomicU64,
}

impl RpcBridge {
    /// 启动回环 TCP/WebSocket 服务与终端/内核事件泵。
    pub fn start(config: RpcBridgeConfig) -> Result<Arc<Self>, String> {
        let token = generate_csprng_token_hex()?;
        let std_listener = StdTcpListener::bind("127.0.0.1:0")
            .map_err(|error| format!("绑定回环 RPC 端口失败：{error}"))?;
        let port = std_listener
            .local_addr()
            .map_err(|error| format!("读取回环 RPC 端口失败：{error}"))?
            .port();
        std_listener
            .set_nonblocking(true)
            .map_err(|error| format!("配置回环监听非阻塞失败：{error}"))?;

        let workspace_path = config
            .initial_workspace
            .clone()
            .unwrap_or_else(crate::kernel::default_workspace);
        let initial_settings = crate::settings::load_settings();
        let initial_zoom =
            crate::window_state::normalized_zoom_level(initial_settings.desktop_zoom_level);

        let (term_tx, term_rx) = smol::channel::unbounded::<TerminalEvent>();
        let terminal_service = Arc::new(TerminalService::new(term_tx, Arc::new(|_| false)));
        let mut host = Host::new(workspace_path.clone());
        let automation_service = crate::paths::ShellPaths::resolve().and_then(|paths| {
            let db_path = paths.config_dir().join("automations.sqlite");
            match AutomationService::open(&db_path) {
                Ok(service) => Some(Arc::new(service)),
                Err(error) => {
                    crate::logging::warn(
                        "rpc-bridge",
                        &format!("初始化 automations.sqlite 失败：{error}"),
                    );
                    None
                }
            }
        });
        if let Some(service) = &automation_service {
            host.set_automation_service(Arc::clone(service));
        }
        let (app_control_bridge, app_control_rx) = AppControlBridge::channel(APP_CONTROL_TIMEOUT);
        let dispatcher: Arc<AppControlBridge> = Arc::clone(&app_control_bridge);
        let dispatcher: Arc<dyn AppControlDispatcher> = dispatcher;
        host.set_app_control_dispatcher(dispatcher);
        let host_events = host.subscribe_events();
        let instance_id = NEXT_BRIDGE_INSTANCE_ID.fetch_add(1, Ordering::Relaxed);

        let bridge = Arc::new(Self {
            instance_id,
            port,
            token,
            device_id: config.device_id,
            app_version: config.app_version,
            snapshot_mode: config.snapshot_mode,
            snapshot_scene: config.snapshot_scene,
            shutdown_flag: Arc::new(AtomicBool::new(false)),
            shutdown_hooks: Mutex::new(Vec::new()),
            hub: Arc::new(Mutex::new(ConnectionHub::default())),
            chrome: Arc::new(Mutex::new(WindowChromeSnapshot {
                is_maximized: false,
                is_fullscreen: false,
                zoom_level: initial_zoom,
            })),
            shell_sender: config.shell_sender,
            terminal_service,
            host: Arc::new(Mutex::new(host)),
            automation_service,
            app_control_bridge,
            broadcast_claims: Mutex::new(BroadcastClaimRegistry::default()),
            kernel_generation: AtomicU64::new(0),
            relay_state: Arc::new(Mutex::new(ByoRelayRuntimeState {
                status: "idle".to_owned(),
                ..Default::default()
            })),
            preview_key: LocalPreviewKey::generate()
                .unwrap_or_else(|_| LocalPreviewKey::from_key_bytes([0u8; 32])),
            workspace: Arc::new(Mutex::new(workspace_path)),
            active_task_session: Arc::new(Mutex::new(None)),
            window_tabs: Arc::new(Mutex::new(Vec::new())),
            watchers: Arc::new(Mutex::new(BTreeMap::new())),
            next_watcher_id: AtomicU64::new(1),
            next_frame_ordinal: AtomicU64::new(1),
        });

        // 1. 启动回环 TCP 监听循环（运行在共享 Tokio nibi-net-rt 运行时）
        let accept_bridge = Arc::clone(&bridge);
        crate::http::spawn_on_net_runtime(async move {
            let listener = match TcpListener::from_std(std_listener) {
                Ok(listener) => listener,
                Err(error) => {
                    crate::logging::warn(
                        "rpc-bridge",
                        &format!("转换 Tokio TcpListener 失败：{error}"),
                    );
                    return;
                }
            };
            while !accept_bridge.shutdown_flag.load(Ordering::Acquire) {
                match listener.accept().await {
                    Ok((stream, _addr)) => {
                        let conn_bridge = Arc::clone(&accept_bridge);
                        tokio::spawn(async move {
                            handle_tcp_connection(stream, conn_bridge).await;
                        });
                    }
                    Err(error) => {
                        if accept_bridge.shutdown_flag.load(Ordering::Acquire) {
                            break;
                        }
                        crate::logging::warn("rpc-bridge", &format!("accept 失败：{error}"));
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                }
            }
        })?;

        // 2. 启动终端 PTY 输出/退出事件转发线程
        let term_bridge = Arc::clone(&bridge);
        let _ = std::thread::Builder::new()
            .name("nibi-rpc-terminal-pump".to_owned())
            .spawn(move || {
                while !term_bridge.shutdown_flag.load(Ordering::Acquire) {
                    let Ok(event) = term_rx.recv_blocking() else {
                        break;
                    };
                    match event {
                        TerminalEvent::Data(id) => {
                            let bytes = term_bridge.terminal_service.drain_output(&id);
                            if !bytes.is_empty() {
                                let text = String::from_utf8_lossy(&bytes).into_owned();
                                term_bridge.push_service_event(
                                    "terminal",
                                    "onDynamicData",
                                    Value::String(text),
                                    Some(&id),
                                );
                            }
                        }
                        TerminalEvent::Exit { id, code } => {
                            term_bridge.push_service_event(
                                "terminal",
                                "onDynamicExit",
                                json!(code),
                                Some(&id),
                            );
                        }
                    }
                }
            });

        // 3. 启动内核事件转发线程
        let host_bridge = Arc::clone(&bridge);
        let _ = std::thread::Builder::new()
            .name("nibi-rpc-kernel-pump".to_owned())
            .spawn(move || {
                while !host_bridge.shutdown_flag.load(Ordering::Acquire) {
                    let Ok(event) = host_events.recv_blocking() else {
                        break;
                    };
                    let HostEvent::Kernel {
                        generation,
                        event: kernel_event,
                    } = event;
                    if generation != host_bridge.kernel_generation.load(Ordering::Acquire) {
                        continue;
                    }
                    forward_kernel_event(&host_bridge, kernel_event);
                }
            });

        // 4. 启动 ReverseRouter AppControl 反向控制工作线程
        let app_ctrl_bridge = Arc::clone(&bridge);
        let _ = std::thread::Builder::new()
            .name("nibi-rpc-app-control".to_owned())
            .spawn(move || {
                let mut receipts = AppControlReceipts::default();
                while !app_ctrl_bridge.shutdown_flag.load(Ordering::Acquire) {
                    let Ok(call) = app_control_rx.recv_blocking() else {
                        break;
                    };
                    handle_app_control_call(&app_ctrl_bridge, call, &mut receipts);
                }
            });

        Ok(bridge)
    }

    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutdown_flag.load(Ordering::Acquire)
    }

    pub fn register_shutdown_hook(&self, hook: impl FnOnce() + Send + 'static) {
        if self.is_shutting_down() {
            hook();
            return;
        }
        let mut hooks = self
            .shutdown_hooks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.is_shutting_down() {
            drop(hooks);
            hook();
            return;
        }
        hooks.push(Box::new(hook));
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn app_version(&self) -> &str {
        &self.app_version
    }

    pub fn snapshot_mode(&self) -> bool {
        self.snapshot_mode
    }

    pub fn ws_url(&self) -> String {
        format!("ws://127.0.0.1:{}/rpc?token={}", self.port, self.token)
    }

    pub fn media_origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn current_workspace(&self) -> PathBuf {
        self.workspace
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn set_current_workspace(&self, path: PathBuf) {
        *self
            .workspace
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = path.clone();
        if let Ok(mut host) = self.host().lock() {
            host.set_workspace(path);
        }
    }

    pub fn chrome_snapshot(&self) -> WindowChromeSnapshot {
        *self.chrome.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set_chrome_state(&self, is_maximized: bool, is_fullscreen: bool) {
        let mut guard = self.chrome.lock().unwrap_or_else(PoisonError::into_inner);
        let max_changed = guard.is_maximized != is_maximized;
        let fs_changed = guard.is_fullscreen != is_fullscreen;
        guard.is_maximized = is_maximized;
        guard.is_fullscreen = is_fullscreen;
        drop(guard);

        if max_changed {
            self.push_platform_event(
                "desktopWindowChromeStateChanged",
                json!({
                    "isMaximized": is_maximized,
                    "isTransforming": false,
                    "macOSMajorVersion": Value::Null,
                    "supportsNativeRoundedCorners": cfg!(target_os = "windows"),
                }),
            );
        }
        if fs_changed {
            self.push_platform_event("windowFullscreenChanged", json!(is_fullscreen));
        }
    }

    pub fn set_zoom_level(&self, level: i32) {
        let clamped = crate::window_state::clamp_zoom_level(level);
        {
            let mut guard = self.chrome.lock().unwrap_or_else(PoisonError::into_inner);
            guard.zoom_level = clamped;
        }
        self.push_platform_event("desktopZoomLevelChanged", json!({ "zoomLevel": clamped }));
    }

    pub fn send_shell_command(&self, command: ShellCommand) {
        if let Some(sender) = &self.shell_sender {
            sender(command);
        }
    }

    pub fn push_platform_event(&self, name: &str, payload: Value) {
        let frame = json!({
            "event": true,
            "domain": "platform",
            "service": "platform",
            "name": name,
            "payload": payload,
        })
        .to_string();
        self.hub
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .broadcast_text(&frame);
    }

    pub fn push_service_event(&self, service: &str, name: &str, payload: Value, key: Option<&str>) {
        self.hub
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .broadcast_service_event(service, name, &payload, key);
    }

    pub(crate) fn next_frame_ordinal(&self) -> u64 {
        self.next_frame_ordinal.fetch_add(1, Ordering::Relaxed)
    }

    /// 延迟推送服务事件（用于确保 subscribe/resync RPC ACK 先于 initial/recovery 帧抵达渲染器）。
    pub(crate) fn push_service_event_delayed(
        &self,
        delay_ms: u64,
        service: &'static str,
        name: &'static str,
        payload: Value,
        key: Option<String>,
    ) {
        let hub = Arc::clone(&self.hub);
        let shutdown = Arc::clone(&self.shutdown_flag);
        let _ = std::thread::Builder::new()
            .name("nibi-rpc-delayed-push".to_owned())
            .spawn(move || {
                if delay_ms > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                }
                if shutdown.load(Ordering::Acquire) {
                    return;
                }
                hub.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .broadcast_service_event(service, name, &payload, key.as_deref());
            });
    }

    /// 构造注入 WebView 主文档的初始化脚本（在任何页面模块执行之前运行）。
    pub fn build_initialization_script(&self) -> String {
        let platform_name = if cfg!(target_os = "windows") {
            "win32"
        } else {
            "linux"
        };
        let initial_workspace = self.current_workspace().to_string_lossy().into_owned();
        let host_payload = json!({
            "wsUrl": self.ws_url(),
            "mediaOrigin": self.media_origin(),
            "token": self.token,
            "platform": platform_name,
            "appVersion": self.app_version,
            "initialWorkspacePath": initial_workspace,
            "snapshotScene": self.snapshot_scene,
        });
        let device_id_json =
            serde_json::to_string(&self.device_id).unwrap_or_else(|_| "\"nibi-local\"".to_owned());
        let host_json = serde_json::to_string(&host_payload).unwrap_or_else(|_| "{}".to_owned());
        format!(
            "(() => {{\n\
             window.__NIBI_DEVICE_ID__ = {device_id_json};\n\
             window.__NIBI_RUST_HOST__ = Object.freeze({host_json});\n\
             }})();"
        )
    }

    pub(crate) fn event_emitter(&self) -> RpcEventEmitter {
        RpcEventEmitter {
            hub: Arc::clone(&self.hub),
            shutdown_flag: Arc::clone(&self.shutdown_flag),
        }
    }

    pub(crate) fn automation_service(&self) -> Option<Arc<AutomationService>> {
        self.automation_service.clone()
    }

    /// 统计当前已连接内核中正在运行/预热/后台执行的会话数量（绝不冷启动内核）。
    pub(crate) fn running_agent_session_count(&self) -> usize {
        let connected_kernel = self
            .host()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .kernel()
            .cloned();
        let Some(kernel) = connected_kernel else {
            return 0;
        };
        let ws = self.current_workspace();
        let Ok(sessions) = kernel.list_sessions(&ws) else {
            return 0;
        };
        sessions
            .into_iter()
            .filter(|session| {
                matches!(session.phase.as_str(), "running" | "prewarming")
                    || session.has_background_work
            })
            .count()
    }

    pub(crate) fn broadcast_claims(&self) -> &Mutex<BroadcastClaimRegistry> {
        &self.broadcast_claims
    }

    pub(crate) fn terminal_service(&self) -> &Arc<TerminalService> {
        &self.terminal_service
    }

    pub(crate) fn host(&self) -> &Arc<Mutex<Host>> {
        &self.host
    }

    pub(crate) fn relay_state(&self) -> &Arc<Mutex<ByoRelayRuntimeState>> {
        &self.relay_state
    }

    pub fn preview_key(&self) -> &LocalPreviewKey {
        &self.preview_key
    }

    pub(crate) fn active_task_session(&self) -> &Arc<Mutex<Option<String>>> {
        &self.active_task_session
    }

    pub(crate) fn window_tabs(&self) -> &Arc<Mutex<Vec<String>>> {
        &self.window_tabs
    }

    pub(crate) fn watchers_snapshot(&self) -> BTreeMap<String, PathBuf> {
        self.watchers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn register_watcher(&self, path: PathBuf) -> String {
        let id = self.next_watcher_id.fetch_add(1, Ordering::Relaxed);
        let key = format!("watch-{id}");
        self.watchers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.clone(), path);
        key
    }

    pub(crate) fn unregister_watcher(&self, id: &str) {
        self.watchers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
    }

    /// 确保当前工作区已连接本地 `nibi-rs` 内核；若快照模式且未提供真实内核则优雅返回 `None`。
    pub(crate) fn ensure_kernel(&self) -> Result<Option<Arc<crate::kernel::KernelClient>>, String> {
        let mut host = self.host().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = host.kernel() {
            return Ok(Some(Arc::clone(existing)));
        }
        let next_gen = self.kernel_generation.fetch_add(1, Ordering::AcqRel) + 1;
        match host.spawn_kernel(next_gen) {
            Ok(client) => Ok(Some(client)),
            Err(error) => {
                if self.snapshot_mode {
                    crate::logging::warn(
                        "rpc-bridge",
                        &format!("snapshot mode continuing with deterministic fixtures: {error}"),
                    );
                    Ok(None)
                } else {
                    Err(error)
                }
            }
        }
    }

    pub fn shutdown(&self) {
        self.shutdown_flag.store(true, Ordering::Release);
        self.app_control_bridge.cancel_all();
        self.terminal_service.dispose_all();
        let hooks = {
            let mut guard = self
                .shutdown_hooks
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *guard)
        };
        for hook in hooks {
            hook();
        }
        if let Ok(mut host) = self.host().lock() {
            host.shutdown_kernel_gracefully(Duration::from_millis(200));
        }
    }
}

fn handle_app_control_call(
    bridge: &RpcBridge,
    call: AppControlCall,
    receipts: &mut AppControlReceipts,
) {
    if call.is_cancelled() {
        return;
    }
    let req = call.request().clone();
    let ws_path = if req.envelope.workspace_path.trim().is_empty() {
        bridge.current_workspace()
    } else {
        PathBuf::from(&req.envelope.workspace_path)
    };
    let ws_str = ws_path.to_string_lossy().into_owned();
    let reply = match req.action {
        AppControlAction::ListProjects { query } => {
            let task_index = crate::task_index::load_task_index(&ws_path);
            list_projects_response(&task_index, &ws_path, query.as_deref())
        }
        AppControlAction::OpenSession { session_id } => {
            let task_index = crate::task_index::load_task_index(&ws_path);
            match open_session_check(&task_index, &session_id) {
                Ok(OpenSessionCheck::Open) => {
                    if ws_path.is_dir() && ws_path != bridge.current_workspace() {
                        bridge.set_current_workspace(ws_path.clone());
                        bridge.push_platform_event(
                            "openWorkspacePath",
                            Value::String(ws_str.clone()),
                        );
                    }
                    let mut event_payload = json!({
                        "requestId": req.envelope.call_id,
                        "sessionId": session_id,
                        "workspacePath": ws_str,
                    });
                    if let Some(identity) = req.envelope.workspace_identity.as_deref()
                        && let Some(obj) = event_payload.as_object_mut()
                    {
                        obj.insert(
                            "workspaceIdentity".to_owned(),
                            Value::String(identity.to_owned()),
                        );
                    }
                    bridge.push_service_event(
                        "app-control-navigation",
                        "onDidOpenSession",
                        event_payload,
                        None,
                    );
                    bridge.push_platform_event(
                        "focusTab",
                        json!({
                            "sessionId": session_id,
                            "workspacePath": ws_str,
                        }),
                    );
                    ok_result(json!({
                        "status": "opened",
                        "uiTarget": UI_TARGET,
                    }))
                }
                Ok(OpenSessionCheck::Archived) => ok_result(json!({
                    "status": "unavailable",
                    "reason": "project.task-not-found",
                })),
                Err(error) => error.into_reply(),
            }
        }
        AppControlAction::SetSessionArchived {
            session_id,
            archived,
            request_id,
        } => {
            let mut task_index = crate::task_index::load_task_index(&ws_path);
            set_session_archived_response(
                &mut task_index,
                receipts,
                &req.envelope.caller_session_id,
                &session_id,
                archived,
                &request_id,
            )
        }
        AppControlAction::SetSessionPinned {
            session_id,
            pinned,
            request_id,
        } => {
            let mut task_index = crate::task_index::load_task_index(&ws_path);
            set_session_pinned_response(
                &mut task_index,
                receipts,
                &req.envelope.caller_session_id,
                &session_id,
                pinned,
                &request_id,
            )
        }
        AppControlAction::SessionArchived { session_id } => {
            let task_index = crate::task_index::load_task_index(&ws_path);
            session_archived_response(&task_index, &session_id)
        }
        AppControlAction::SessionCreated { session_id } => {
            bridge.push_platform_event(
                "focusTab",
                json!({
                    "sessionId": session_id,
                    "workspacePath": ws_str,
                }),
            );
            ok_result(json!({ "accepted": true }))
        }
        AppControlAction::Cancel => ok_result(json!({})),
    };
    call.respond(reply);
}

fn forward_kernel_event(bridge: &RpcBridge, event: KernelEvent) {
    match event {
        KernelEvent::Frame {
            topic,
            subscription_id,
            from_seq,
            to_seq,
            payload,
        } => {
            let ordinal = bridge.next_frame_ordinal();
            let delivery_kind = if from_seq == 0 { "initial" } else { "online" };
            let sent_at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let wire_frame = json!({
                "wireVersion": 3,
                "kind": "complete",
                "deliveryKind": delivery_kind,
                "logicalFrameId": format!("kframe-{ordinal}"),
                "logicalFrameOrdinal": ordinal,
                "topic": topic,
                "subscriptionId": subscription_id,
                "frame": {
                    "topic": topic,
                    "subscriptionId": subscription_id,
                    "fromSeq": from_seq,
                    "toSeq": to_seq,
                    "sentAt": sent_at,
                    "payload": payload,
                },
            });
            if topic.starts_with("conversation/") {
                bridge.push_service_event(
                    "nibi-agent",
                    "onDynamicConversationFrame",
                    wire_frame,
                    None,
                );
            } else if topic.starts_with("sessions-index/") {
                bridge.push_service_event(
                    "nibi-agent",
                    "onDynamicSessionsIndexFrame",
                    wire_frame,
                    None,
                );
            } else {
                bridge.push_service_event(
                    "nibi-agent",
                    "onDynamicWorkspaceConfigFrame",
                    wire_frame,
                    None,
                );
            }
        }
        KernelEvent::Lifecycle {
            session_id,
            payload,
        } => {
            bridge.push_service_event(
                "nibi-agent",
                "onDynamicSessionEvent",
                json!({
                    "sessionId": session_id,
                    "type": "lifecycle",
                    "payload": payload,
                }),
                None,
            );
        }
        KernelEvent::StorageState { phase, error_code } => {
            bridge.push_service_event(
                "nibi-agent",
                "onDynamicStorageStartupState",
                json!({
                    "phase": phase,
                    "errorCode": error_code,
                }),
                None,
            );
        }
        KernelEvent::Telemetry { method, payload } => {
            bridge.push_service_event(
                "nibi-agent",
                "onDynamicConversationTelemetryFact",
                json!({
                    "method": method,
                    "payload": payload,
                }),
                None,
            );
        }
        KernelEvent::CuaOperation { payload } => {
            bridge.push_service_event("cua-permission", "onOperationEvent", payload, None);
        }
        KernelEvent::CuaPermissionObservation { payload } => {
            bridge.push_service_event("cua-permission", "onPermissionObservation", payload, None);
        }
        KernelEvent::Exited(reason) => {
            bridge.push_platform_event("kernelExited", json!({ "reason": reason }));
        }
    }
}

fn generate_csprng_token_hex() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "生成 RPC CSPRNG 令牌失败".to_owned())?;
    let mut hex = String::with_capacity(64);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

fn validate_token_constant_time(expected: &str, provided: Option<&str>) -> bool {
    let Some(provided) = provided else {
        return false;
    };
    let a = expected.as_bytes();
    let b = provided.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let diff = a
        .iter()
        .zip(b.iter())
        .fold(0u8, |acc, (&x, &y)| acc | (x ^ y));
    std::hint::black_box(diff) == 0
}

fn compute_ws_accept_key(client_key: &str) -> String {
    let mut combined = String::with_capacity(client_key.len() + WS_GUID.len());
    combined.push_str(client_key.trim());
    combined.push_str(WS_GUID);
    let hash = digest(&SHA1_FOR_LEGACY_USE_ONLY, combined.as_bytes());
    BASE64_STANDARD.encode(hash.as_ref())
}

struct ParsedHttpHead {
    method: String,
    target: String,
    headers: HashMap<String, String>,
    trailing: Vec<u8>,
}

async fn read_http_head(stream: &mut TcpStream) -> Result<ParsedHttpHead, String> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        if let Some(pos) = find_double_crlf(&buffer) {
            break pos;
        }
        if buffer.len() >= MAX_HTTP_HEADER_BYTES {
            return Err("HTTP 请求头过大".to_owned());
        }
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|error| format!("读取 HTTP 请求头失败：{error}"))?;
        if read == 0 {
            return Err("连接提前关闭".to_owned());
        }
        buffer.extend_from_slice(&chunk[..read]);
    };

    let head_bytes = &buffer[..header_end];
    let trailing = buffer[header_end + 4..].to_vec();
    let head_str = std::str::from_utf8(head_bytes).map_err(|_| "HTTP 请求头非 UTF-8".to_owned())?;
    let mut lines = head_str.split("\r\n");
    let request_line = lines.next().ok_or_else(|| "缺少 HTTP 请求行".to_owned())?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| "缺少 HTTP 方法".to_owned())?
        .to_owned();
    let target = parts
        .next()
        .ok_or_else(|| "缺少 HTTP 路径".to_owned())?
        .to_owned();

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    Ok(ParsedHttpHead {
        method,
        target,
        headers,
        trailing,
    })
}

fn find_double_crlf(data: &[u8]) -> Option<usize> {
    data.windows(4).position(|window| window == b"\r\n\r\n")
}

async fn write_http_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    extra_headers: &[(&str, String)],
    body: &[u8],
    head_only: bool,
) {
    let mut response = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n",
        body.len()
    );
    for (name, value) in extra_headers {
        response.push_str(name);
        response.push_str(": ");
        response.push_str(value);
        response.push_str("\r\n");
    }
    response.push_str("\r\n");
    let _ = stream.write_all(response.as_bytes()).await;
    if !head_only && !body.is_empty() {
        let _ = stream.write_all(body).await;
    }
    let _ = stream.flush().await;
}

async fn handle_tcp_connection(mut stream: TcpStream, bridge: Arc<RpcBridge>) {
    let head = match read_http_head(&mut stream).await {
        Ok(head) => head,
        Err(_) => return,
    };

    let (path, query) = head
        .target
        .split_once('?')
        .unwrap_or((head.target.as_str(), ""));

    if head.method.eq_ignore_ascii_case("OPTIONS") {
        write_http_response(
            &mut stream,
            "204 No Content",
            "text/plain",
            &[
                (
                    "Access-Control-Allow-Methods",
                    "GET, HEAD, OPTIONS".to_owned(),
                ),
                (
                    "Access-Control-Allow-Headers",
                    "Content-Type, Range".to_owned(),
                ),
            ],
            &[],
            true,
        )
        .await;
        return;
    }

    let provided_token = extract_query_param(query, "token");
    if !validate_token_constant_time(&bridge.token, provided_token.as_deref()) {
        write_http_response(
            &mut stream,
            "401 Unauthorized",
            "text/plain; charset=utf-8",
            &[],
            b"Unauthorized",
            head.method.eq_ignore_ascii_case("HEAD"),
        )
        .await;
        return;
    }

    if path == "/media" || path.starts_with("/media/") {
        handle_media_http(&mut stream, &head.method, query, &head.headers).await;
        return;
    }

    if path != "/rpc" {
        write_http_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            &[],
            b"Not Found",
            head.method.eq_ignore_ascii_case("HEAD"),
        )
        .await;
        return;
    }

    let is_ws = head
        .headers
        .get("upgrade")
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    let Some(ws_key) = head.headers.get("sec-websocket-key") else {
        write_http_response(
            &mut stream,
            "400 Bad Request",
            "text/plain; charset=utf-8",
            &[],
            b"Missing Sec-WebSocket-Key",
            false,
        )
        .await;
        return;
    };
    if !is_ws {
        write_http_response(
            &mut stream,
            "426 Upgrade Required",
            "text/plain; charset=utf-8",
            &[],
            b"WebSocket Upgrade Required",
            false,
        )
        .await;
        return;
    }

    let accept = compute_ws_accept_key(ws_key);
    let handshake = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    if stream.write_all(handshake.as_bytes()).await.is_err() || stream.flush().await.is_err() {
        return;
    }

    run_websocket_session(stream, head.trailing, bridge).await;
}

async fn handle_media_http(
    stream: &mut TcpStream,
    method: &str,
    query: &str,
    headers: &HashMap<String, String>,
) {
    let head_only = method.eq_ignore_ascii_case("HEAD");
    if !head_only && !method.eq_ignore_ascii_case("GET") {
        write_http_response(
            stream,
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            &[],
            b"Method Not Allowed",
            head_only,
        )
        .await;
        return;
    }
    let Some(file_path) = extract_query_param(query, "path") else {
        write_http_response(
            stream,
            "400 Bad Request",
            "text/plain; charset=utf-8",
            &[],
            b"missing path",
            head_only,
        )
        .await;
        return;
    };

    let (mime, bytes) = match read_local_media_file(&file_path) {
        Ok(ok) => ok,
        Err((code, msg)) => {
            let status = match code {
                400 => "400 Bad Request",
                403 => "403 Forbidden",
                404 => "404 Not Found",
                413 => "413 Payload Too Large",
                _ => "500 Internal Server Error",
            };
            write_http_response(
                stream,
                status,
                "text/plain; charset=utf-8",
                &[],
                msg.as_bytes(),
                head_only,
            )
            .await;
            return;
        }
    };

    let total = bytes.len();
    if let Some(range_header) = headers.get("range")
        && let Some((start, end)) = parse_byte_range(range_header, total)
    {
        let slice = &bytes[start..=end];
        let content_range = format!("bytes {start}-{end}/{total}");
        write_http_response(
            stream,
            "206 Partial Content",
            mime,
            &[
                ("Accept-Ranges", "bytes".to_owned()),
                ("Content-Range", content_range),
            ],
            slice,
            head_only,
        )
        .await;
        return;
    }

    write_http_response(
        stream,
        "200 OK",
        mime,
        &[("Accept-Ranges", "bytes".to_owned())],
        &bytes,
        head_only,
    )
    .await;
}

fn parse_byte_range(raw: &str, total: usize) -> Option<(usize, usize)> {
    if total == 0 {
        return None;
    }
    let spec = raw.trim().strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (start_s, end_s) = first.split_once('-')?;
    if start_s.is_empty() {
        let suffix: usize = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: usize = start_s.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if end_s.is_empty() {
        total - 1
    } else {
        end_s.parse::<usize>().ok()?.min(total - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

struct WsReader<R> {
    reader: R,
    buffered: Vec<u8>,
    offset: usize,
}

impl<R: AsyncReadExt + Unpin> WsReader<R> {
    fn new(reader: R, initial: Vec<u8>) -> Self {
        Self {
            reader,
            buffered: initial,
            offset: 0,
        }
    }

    async fn read_exact_bytes(&mut self, dest: &mut [u8]) -> Result<(), String> {
        let mut written = 0usize;
        while written < dest.len() {
            if self.offset < self.buffered.len() {
                let avail = self.buffered.len() - self.offset;
                let take = avail.min(dest.len() - written);
                dest[written..written + take]
                    .copy_from_slice(&self.buffered[self.offset..self.offset + take]);
                self.offset += take;
                written += take;
                if self.offset == self.buffered.len() {
                    self.buffered.clear();
                    self.offset = 0;
                }
            } else {
                let n = self
                    .reader
                    .read(&mut dest[written..])
                    .await
                    .map_err(|error| format!("ws read failed: {error}"))?;
                if n == 0 {
                    return Err("ws eof".to_owned());
                }
                written += n;
            }
        }
        Ok(())
    }

    async fn read_frame(&mut self) -> Result<(bool, u8, Vec<u8>), String> {
        let mut header = [0u8; 2];
        self.read_exact_bytes(&mut header).await?;
        let fin = (header[0] & 0x80) != 0;
        let opcode = header[0] & 0x0f;
        let masked = (header[1] & 0x80) != 0;
        let len_code = header[1] & 0x7f;

        let payload_len: usize = if len_code <= 125 {
            usize::from(len_code)
        } else if len_code == 126 {
            let mut ext = [0u8; 2];
            self.read_exact_bytes(&mut ext).await?;
            usize::from(u16::from_be_bytes(ext))
        } else {
            let mut ext = [0u8; 8];
            self.read_exact_bytes(&mut ext).await?;
            let raw = u64::from_be_bytes(ext);
            usize::try_from(raw).map_err(|_| "ws frame too large".to_owned())?
        };

        if payload_len > MAX_WS_PAYLOAD_BYTES {
            return Err("ws payload exceeds limit".to_owned());
        }

        let mask_key = if masked {
            let mut key = [0u8; 4];
            self.read_exact_bytes(&mut key).await?;
            Some(key)
        } else {
            None
        };

        let mut payload = vec![0u8; payload_len];
        if payload_len > 0 {
            self.read_exact_bytes(&mut payload).await?;
        }
        if let Some(key) = mask_key {
            for (index, byte) in payload.iter_mut().enumerate() {
                *byte ^= key[index & 3];
            }
        }
        Ok((fin, opcode, payload))
    }
}

fn encode_ws_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let len = payload.len();
    let mut frame = Vec::with_capacity(len + 10);
    frame.push(0x80 | (opcode & 0x0f));
    if len <= 125 {
        frame.push(len as u8);
    } else if len <= u16::MAX as usize {
        frame.push(126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    frame
}

async fn run_websocket_session(stream: TcpStream, initial: Vec<u8>, bridge: Arc<RpcBridge>) {
    let (read_half, mut write_half) = stream.into_split();
    let (out_tx, mut out_rx) = tokio_mpsc::unbounded_channel::<String>();
    let (ctrl_tx, mut ctrl_rx) = tokio_mpsc::unbounded_channel::<Vec<u8>>();

    let conn_id = bridge
        .hub
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .register(out_tx.clone());

    let writer_task = tokio::spawn(async move {
        loop {
            match crate::http::race2(ctrl_rx.recv(), out_rx.recv()).await {
                crate::http::Either::Left(Some(raw_frame)) => {
                    if write_half.write_all(&raw_frame).await.is_err()
                        || write_half.flush().await.is_err()
                    {
                        break;
                    }
                }
                crate::http::Either::Right(Some(text)) => {
                    let frame = encode_ws_frame(0x1, text.as_bytes());
                    if write_half.write_all(&frame).await.is_err()
                        || write_half.flush().await.is_err()
                    {
                        break;
                    }
                }
                _ => break,
            }
        }
    });

    let mut reader = WsReader::new(read_half, initial);
    let mut fragmented = Vec::new();
    let mut fragmented_opcode: Option<u8> = None;

    while !bridge.shutdown_flag.load(Ordering::Acquire) {
        let Ok((fin, opcode, payload)) = reader.read_frame().await else {
            break;
        };
        match opcode {
            0x8 => {
                // Close
                let _ = ctrl_tx.send(encode_ws_frame(0x8, &[]));
                break;
            }
            0x9 => {
                // Ping -> Pong
                let _ = ctrl_tx.send(encode_ws_frame(0xA, &payload));
            }
            0xA => {
                // Pong
            }
            0x1 | 0x2 => {
                if fin {
                    if opcode == 0x1
                        && let Ok(text) = String::from_utf8(payload)
                    {
                        spawn_rpc_request_worker(
                            conn_id,
                            text,
                            Arc::clone(&bridge),
                            out_tx.clone(),
                        );
                    }
                } else {
                    fragmented.clear();
                    fragmented.extend_from_slice(&payload);
                    fragmented_opcode = Some(opcode);
                }
            }
            0x0 if fragmented_opcode.is_some() => {
                if fragmented.len().saturating_add(payload.len()) > MAX_WS_PAYLOAD_BYTES {
                    break;
                }
                fragmented.extend_from_slice(&payload);
                if fin {
                    let op = fragmented_opcode.take();
                    let complete = std::mem::take(&mut fragmented);
                    if op != Some(0x1) {
                        continue;
                    }
                    if let Ok(text) = String::from_utf8(complete) {
                        spawn_rpc_request_worker(
                            conn_id,
                            text,
                            Arc::clone(&bridge),
                            out_tx.clone(),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    bridge
        .hub
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .unregister(conn_id);
    drop(out_tx);
    drop(ctrl_tx);
    let _ = writer_task.await;
}

fn spawn_rpc_request_worker(
    conn_id: u64,
    raw_text: String,
    bridge: Arc<RpcBridge>,
    reply_tx: tokio_mpsc::UnboundedSender<String>,
) {
    let parsed: Value = match serde_json::from_str(&raw_text) {
        Ok(value) => value,
        Err(error) => {
            let err_frame = json!({
                "id": 0,
                "ok": false,
                "error": {
                    "code": "INVALID_JSON",
                    "message": format!("Invalid JSON frame: {error}"),
                }
            })
            .to_string();
            let _ = reply_tx.send(err_frame);
            return;
        }
    };

    let id = parsed.get("id").cloned().unwrap_or_else(|| json!(0));
    let domain = parsed
        .get("domain")
        .and_then(Value::as_str)
        .unwrap_or("service")
        .to_owned();
    let service = parsed
        .get("service")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let method = parsed
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let args = parsed
        .get("args")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    // 动态事件订阅/退订在内存快速完成，不需要派生阻塞工作线程。
    if domain == "service" && (method == "__listen__" || method == "__unlisten__") {
        let canonical = crate::rpc_dispatch::canonical_service_name(&service).to_owned();
        if method == "__listen__" {
            let event_name = args
                .first()
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let key = args.get(1).and_then(|v| {
                v.as_str().map(str::to_owned).or_else(|| {
                    v.get("sessionId")
                        .or_else(|| v.get("taskId"))
                        .or_else(|| v.get("id"))
                        .or_else(|| v.get("workspacePath"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
            });
            let sub_id = args
                .get(2)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("sub-{conn_id}-{event_name}"));
            bridge
                .hub
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .add_subscription(
                    conn_id,
                    DynamicSubscription {
                        service: canonical,
                        event_name,
                        key,
                        sub_id,
                    },
                );
        } else {
            let sub_id = args
                .get(1)
                .or_else(|| args.first())
                .and_then(Value::as_str)
                .unwrap_or_default();
            bridge
                .hub
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove_subscription(conn_id, sub_id);
        }
        let ok_frame = json!({ "id": id, "ok": true, "result": Value::Null }).to_string();
        let _ = reply_tx.send(ok_frame);
        return;
    }

    // 阻塞型文件/Git/内核/对话框请求放到独立工作线程，绝不卡死单线程 Tokio 网络反应堆。
    let _ = std::thread::Builder::new()
        .name("nibi-rpc-worker".to_owned())
        .spawn(move || {
            let ctx = RpcContext {
                bridge: &bridge,
                args: &args,
            };
            let outcome = match domain.as_str() {
                "platform" => crate::rpc_dispatch::dispatch_platform(&ctx, &method),
                _ => crate::rpc_dispatch::dispatch_service(&ctx, &service, &method),
            };
            let response = match outcome {
                Ok(result) => json!({
                    "id": id,
                    "ok": true,
                    "result": result,
                }),
                Err(error) => json!({
                    "id": id,
                    "ok": false,
                    "error": {
                        "code": error.code,
                        "message": error.message,
                    }
                }),
            };
            let _ = reply_tx.send(response.to_string());
        });
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpStream as StdTcpStream;
    use std::time::Duration;

    use super::*;

    fn mask_client_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mask = [0x37u8, 0xfa, 0x21, 0x3d];
        let mut out = Vec::with_capacity(payload.len() + 14);
        out.push(0x80 | (opcode & 0x0f));
        let len = payload.len();
        if len <= 125 {
            out.push(0x80 | (len as u8));
        } else if len <= u16::MAX as usize {
            out.push(0x80 | 126);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            out.push(0x80 | 127);
            out.extend_from_slice(&(len as u64).to_be_bytes());
        }
        out.extend_from_slice(&mask);
        for (idx, b) in payload.iter().enumerate() {
            out.push(*b ^ mask[idx & 3]);
        }
        out
    }

    fn read_server_frame(stream: &mut StdTcpStream) -> (u8, Vec<u8>) {
        let mut hdr = [0u8; 2];
        stream.read_exact(&mut hdr).expect("read frame hdr");
        let opcode = hdr[0] & 0x0f;
        let len_code = hdr[1] & 0x7f;
        let len = if len_code <= 125 {
            usize::from(len_code)
        } else if len_code == 126 {
            let mut ext = [0u8; 2];
            stream.read_exact(&mut ext).expect("read ext16");
            usize::from(u16::from_be_bytes(ext))
        } else {
            let mut ext = [0u8; 8];
            stream.read_exact(&mut ext).expect("read ext64");
            u64::from_be_bytes(ext) as usize
        };
        let mut body = vec![0u8; len];
        if len > 0 {
            stream.read_exact(&mut body).expect("read frame body");
        }
        (opcode, body)
    }

    #[test]
    fn loopback_ws_rejects_bad_token_and_handles_rpc_roundtrip() {
        let bridge = RpcBridge::start(RpcBridgeConfig {
            initial_workspace: Some(std::env::temp_dir()),
            snapshot_mode: true,
            snapshot_scene: None,
            app_version: "4.3.0-test".to_owned(),
            device_id: "dev-unit-test".to_owned(),
            shell_sender: None,
        })
        .expect("start bridge");

        let init_js = bridge.build_initialization_script();
        assert!(init_js.contains("__NIBI_RUST_HOST__"));
        assert!(init_js.contains("dev-unit-test"));
        assert!(init_js.contains(&bridge.ws_url()));

        // 1. 拒绝错误 token
        let mut bad = StdTcpStream::connect(("127.0.0.1", bridge.port())).expect("connect");
        bad.set_read_timeout(Some(Duration::from_secs(3))).ok();
        write!(
            bad,
            "GET /rpc?token=wrong HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )
        .expect("write bad req");
        let mut resp = String::new();
        let _ = bad.read_to_string(&mut resp);
        assert!(resp.starts_with("HTTP/1.1 401"), "unexpected: {resp}");

        // 2. 合法 token 握手并往返 JSON-RPC + Ping/Pong
        let mut ok_stream = StdTcpStream::connect(("127.0.0.1", bridge.port())).expect("connect");
        ok_stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .ok();
        write!(
            ok_stream,
            "GET /rpc?token={} HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
            bridge.token()
        )
        .expect("write upgrade");
        let mut upgrade_buf = Vec::new();
        let mut byte = [0u8; 1];
        while !upgrade_buf.ends_with(b"\r\n\r\n") {
            ok_stream.read_exact(&mut byte).expect("read upgrade");
            upgrade_buf.push(byte[0]);
        }
        let upgrade_head = String::from_utf8(upgrade_buf).expect("utf8 head");
        assert!(upgrade_head.starts_with("HTTP/1.1 101"), "{upgrade_head}");
        assert!(
            upgrade_head.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="),
            "RFC 6455 Sec-WebSocket-Accept mismatch: {upgrade_head}"
        );

        // 发送 Ping 验证 Pong
        ok_stream
            .write_all(&mask_client_frame(0x9, b"hi"))
            .expect("send ping");
        let (op, body) = read_server_frame(&mut ok_stream);
        assert_eq!(op, 0xA);
        assert_eq!(body, b"hi");

        // 发送 platform getDesktopWindowChromeState RPC
        let req = json!({
            "id": 42,
            "domain": "platform",
            "service": "platform",
            "method": "getDesktopWindowChromeState",
            "args": []
        })
        .to_string();
        ok_stream
            .write_all(&mask_client_frame(0x1, req.as_bytes()))
            .expect("send rpc");
        let (op, body) = read_server_frame(&mut ok_stream);
        assert_eq!(op, 0x1);
        let parsed: Value = serde_json::from_slice(&body).expect("json reply");
        assert_eq!(parsed["id"], json!(42));
        assert_eq!(parsed["ok"], json!(true));
        assert_eq!(parsed["result"]["isMaximized"], json!(false));

        // 发送 service system.info RPC
        let sys_req = json!({
            "id": 43,
            "domain": "service",
            "service": "systemService",
            "method": "info",
            "args": []
        })
        .to_string();
        ok_stream
            .write_all(&mask_client_frame(0x1, sys_req.as_bytes()))
            .expect("send sys rpc");
        let (op, body) = read_server_frame(&mut ok_stream);
        assert_eq!(op, 0x1);
        let sys_parsed: Value = serde_json::from_slice(&body).expect("sys json");
        assert_eq!(sys_parsed["id"], json!(43));
        assert_eq!(sys_parsed["ok"], json!(true));
        assert!(sys_parsed["result"]["platform"].is_string());

        assert!(bridge.instance_id() > 0);
        assert!(!bridge.is_shutting_down());
        let hook_fired = Arc::new(AtomicBool::new(false));
        let hook_flag = Arc::clone(&hook_fired);
        bridge.register_shutdown_hook(move || {
            hook_flag.store(true, Ordering::Release);
        });
        let watcher_id = bridge.register_watcher(std::env::temp_dir());
        assert!(bridge.watchers_snapshot().contains_key(&watcher_id));
        bridge.unregister_watcher(&watcher_id);
        assert!(!bridge.watchers_snapshot().contains_key(&watcher_id));
        assert_eq!(bridge.running_agent_session_count(), 0);
        let emitter = bridge.event_emitter();
        assert!(!emitter.is_shutting_down());

        bridge.shutdown();
        assert!(bridge.is_shutting_down());
        assert!(emitter.is_shutting_down());
        assert!(hook_fired.load(Ordering::Acquire));
    }

    #[test]
    fn broadcast_claim_registry_enforces_lease_commit_and_try_claim() {
        let mut registry = BroadcastClaimRegistry::default();
        let first = registry.acquire("sync:daily");
        assert_eq!(first["status"], json!("acquired"));
        let token = first["lease"]["token"]
            .as_str()
            .expect("lease token")
            .to_owned();

        let busy = registry.acquire("sync:daily");
        assert_eq!(busy["status"], json!("busy"));
        assert!(busy["retryAfterMs"].as_u64().unwrap_or(0) >= 50);
        assert!(!registry.try_claim("sync:daily"));

        // Mismatched token must not release active lease
        registry.release("sync:daily", "wrong-token");
        assert_eq!(registry.acquire("sync:daily")["status"], json!("busy"));

        // Matching token releases lease so next caller acquires
        registry.release("sync:daily", &token);
        let second = registry.acquire("sync:daily");
        assert_eq!(second["status"], json!("acquired"));
        let second_token = second["lease"]["token"]
            .as_str()
            .expect("second token")
            .to_owned();
        registry.commit("sync:daily", &second_token);
        assert_eq!(registry.acquire("sync:daily")["status"], json!("committed"));
        assert!(!registry.try_claim("sync:daily"));

        // Atomic try_claim succeeds only once
        assert!(registry.try_claim("once:key"));
        assert!(!registry.try_claim("once:key"));
        assert_eq!(registry.acquire("once:key")["status"], json!("committed"));
    }
}
