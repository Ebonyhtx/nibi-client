# GPUI Phase 3 远程、协作与全面零 Node Rust 化规格（W3-01～W3-08）

> 状态：核心模块与协议层已落地；实时数据面闭环与无 Node 端到端收口实施中（Wave 5A–5C）
> 分支：`feat/gpui-desktop`  
> 对应计划：Phase 3（`W3-01`、`W3-02`、`W3-03`、`W3-04`、`W3-05`、`W3-06`、`W3-07`、`W3-08a/b/c`）  
> 数据面闭环规格：[`gpui-phase3-data-plane-closure.md`](./gpui-phase3-data-plane-closure.md)（8 项运行时、传输与 UI 收口规则与验收）
> 前置依赖：Phase 2（G2）与 [`gpui-folio-desk-ui-overhaul.md`](./gpui-folio-desk-ui-overhaul.md)  
> 现行代码参照：
>
> - [`kernel/crates/cli/src/dwf_rust_engine.rs`](../../kernel/crates/cli/src/dwf_rust_engine.rs) / [`kernel/crates/cli/src/dwf_engine_client.rs`](../../kernel/crates/cli/src/dwf_engine_client.rs)
> - [`kernel/crates/tools/src/workflow_authoring.rs`](../../kernel/crates/tools/src/workflow_authoring.rs)
> - [`kernel/crates/exec-server/src/server.rs`](../../kernel/crates/exec-server/src/server.rs)
> - [`packages/shared/src/source-server/compatibility.ts`](../../packages/shared/src/source-server/compatibility.ts)
> - [`apps/nibi-desktop-gpui/src/plugin_runtime.rs`](../../apps/nibi-desktop-gpui/src/plugin_runtime.rs) / [`apps/nibi-desktop-gpui/src/plugin_host_rust.rs`](../../apps/nibi-desktop-gpui/src/plugin_host_rust.rs)
> - [`apps/nibi-desktop-gpui/src/force_update.rs`](../../apps/nibi-desktop-gpui/src/force_update.rs)
> - [`docs/web-remote-control/web-remote-control-architecture.md`](../web-remote-control/web-remote-control-architecture.md)

## 1. 总体架构、状态所有者与双链路不变式

### 1.1 状态所有者与零 Node 目标拓扑

- **`nibi-rs` 内核**：会话正文、turn、队列（`CommandInbox` 串行 admission）、交互审批、Projection 与 usage 的唯一权威所有者。
- **Rust Host（应用级共享服务 + 窗口级作用域）**：每个窗口共享一个 window-scoped Local Host 管理本地 workspace；远程 workspace 由窗口内的连接注册表管理，不另建 Desktop Remote Host。Host 负责平台 IO、凭据、连接注册表、attachment 调度与任务索引元数据（`tasks-index.sqlite`），不复制会话/队列权威状态。
- **外部 Relay 与 Bot 网关**：只做鉴权、配对、心跳与帧透传，不保存任务队列或快照。
- **零 Node 声明红线**：在 `W3-08a`（DWF 纯 Rust 引擎）、`W3-08b`（纯 Rust 插件沙箱宿主）与 `W3-08c`（`nibi-rs serve` 零 Node Source Server）三条轨道全部完成并通过无 Node 环境冒烟验证前，不得对外宣称「零 Node」。

```mermaid
flowchart TD
    GPUI["GPUI 原生多窗口壳 (desktop-continuous)"]
    Mobile["手机 Web /remote/v4 (web-remote-replayable)"]
    Relay["外部 Relay V2 (/api/v1/remote/ws2 仅透传)"]
    Bots["Bot 渠道 (飞书/Telegram/微信/Webhook · bot-channel-continuous)"]

    subgraph RustHost["Rust Host (应用级服务 + 窗口连接注册表)"]
        AppSvc["应用级共享服务: ControllerProjection / 遥测 / 云配置"]
        ConnReg["窗口连接注册表 (key = workspaceIdentity || workspacePath)"]
        PluginHost["W3-08b: plugin_host_rust.rs (能力裁决 + 沙箱)"]
        RelayBridge["W3-03: Relay V2 Bridge (分片/CRC32/ACK)"]
        BotAdapter["W3-04: Bot Ingress & 卡片投递"]
        TaskDB["tasks-index.sqlite (仅元数据)"]
    end

    subgraph Kernel["nibi-rs 内核 (唯一会话/队列权威)"]
        Inbox["CommandInbox (串行 admission)"]
        SessionOwner["Session Runtime Owner"]
        DwfRust["W3-08a: RustWorkflowEngine (内置默认)"]
        DwfExt["兼容回退: SidecarEngine (仅显式 NIBI_DWF_ENGINE_CMD)"]
    end

    subgraph Remote["W3-01 / W3-02 / W3-08c 远端执行节点"]
        Serve["nibi-rs serve --daemon (HTTP/WS V4 + 崩溃监督 + 内嵌前端)"]
        ExecSrv["ExecServer (kernel/crates/exec-server/src/server.rs)"]
    end

    Cloud["NIBI 云服务 (/api/v1/client/configs · client-scenes · 遥测仅 NIBI 或空)"]

    GPUI --> AppSvc
    GPUI --> ConnReg
    Mobile --> Relay
    Relay --> RelayBridge
    RelayBridge -->|复用既有 Host attachment| ConnReg
    Bots --> BotAdapter
    BotAdapter --> ConnReg
    ConnReg -->|本地 V4 stdio NDJSON| Inbox
    ConnReg -->|"SSH/WSL/Docker/Source Server"| Serve
    Serve --> ExecSrv
    Inbox --> SessionOwner
    SessionOwner --> DwfRust
    SessionOwner -.->|仅调试/覆盖| DwfExt
    AppSvc --> TaskDB
    AppSvc --> PluginHost
    AppSvc --> Cloud
```

### 1.2 `desktop-continuous` 与 `web-remote-replayable` 双链路区分

桌面窗口（含本地、SSH、WSL、Docker 与 Source Server 工作区）固定使用 `desktop-continuous`；手机 `/remote/v4` 固定使用 `web-remote-replayable`。两条链路可同时订阅同一 session，但由 Host 分配独立 `connectionId` 与独立 subscription registry，UI 侧订阅参数严禁覆盖 profile。

```mermaid
sequenceDiagram
    participant Desk as "GPUI 桌面 (desktop-continuous)"
    participant Mob as "手机 Web /remote/v4 (web-remote-replayable)"
    participant Relay as "外部 Relay V2 (无状态透传)"
    participant Host as "桌面既有 Host Attachment"
    participant Owner as "nibi-rs Session Runtime Owner"

    Desk->>Host: 绑定本地/远端 workspaceScope (conn_desk)
    Host->>Owner: subscribe(profile=desktop-continuous, base=logEpoch+seq)
    Mob->>Relay: 扫码后建立 ws2 (role=terminal)
    Relay->>Host: workspace-bridge-open (挂载同一 Host scope, 不另起内核)
    Host->>Owner: subscribe(profile=web-remote-replayable, conn_mob)

    Owner-->>Host: 流式帧 + revision/logEpoch/seq
    Host-->>Desk: continuous 实时增量帧 (不混入 replayable 恢复包)
    Host-->>Relay: rpc-frame 分片 (messageSeq/CRC32)
    Relay-->>Mob: 透传分片
    Mob-->>Relay: rpc-frame-ack
    Relay-->>Host: ACK

    Note over Mob,Host: 弱网断连重连仅影响 conn_mob
    Mob->>Host: 请求 gap/snapshot 恢复 (web-remote-replayable)
    Host-->>Mob: snapshot + 水位补齐 (不打断 Desk continuous 流)
    Mob->>Host: 提交输入 (经 CommandInbox 串行 admission)
    Host->>Owner: 同一队列顺序执行
```

## 2. `W3-08a`：纯 Rust DWF 引擎与 `workflow_authoring` 归一化

### 2.1 现状证据与目标架构

- **当前状态**：内置纯 Rust [`RustWorkflowEngine`](../../kernel/crates/cli/src/dwf_rust_engine.rs) 已在 `nibi-kernel-cli` 落地并作为 `app-server` 缺省引擎；但 [`apps/nibi-desktop-gpui/src/dwf_sidecar.rs`](../../apps/nibi-desktop-gpui/src/dwf_sidecar.rs) 仍会在未设 `NIBI_DWF_ENGINE_CMD` 时自动探测 `node` + `nibi.cjs` 并注入该变量。闭环目标见 [`gpui-phase3-data-plane-closure.md`](./gpui-phase3-data-plane-closure.md) §2（仅在显式 `NIBI_DWF_LEGACY_NODE_SIDECAR=1`/`true` 或既有 `NIBI_DWF_ENGINE_CMD` 时注入外部 sidecar，并始终保留 `NIBI_BUNDLED_SKILLS_DIR`）。
- **外部回退参照**：[`kernel/crates/cli/src/dwf_engine_client.rs`](../../kernel/crates/cli/src/dwf_engine_client.rs) 保留 `SidecarEngine`，以 LF-JSON 协议对接外部 Node CLI 的 `__nibi-dwf-engine` 子命令（`submit`、`author/prepare`、`author/execute`、`actor/create`、`world read`、`artifact/publish`、`ask/verdict` 与 `run/settled`），用于回归比对与故障回滚。
- **目标**：在 Rust 内核侧内置 `RustWorkflowEngine`，直接实现 `nibi_kernel_api::workflow::WorkflowEngine` trait（`kernel/crates/kernel-api/src/workflow.rs:1098`）：
  1. **引擎选择优先级**：显式设置环境变量 `NIBI_DWF_ENGINE_CMD` 时仍优先走既有外部 `SidecarEngine`（用于回归比对与故障回滚）；未设置时默认使用内置 `RustWorkflowEngine`，彻底免除 Node DWF sidecar 依赖。
  2. **内置执行职责**：工作流脚本解析与受限沙箱执行、run journal 持久化（支持恢复/修订与 `possiblyInterrupted` 检测）、actor 子会话 handle 管理（沿用 `sess_dwf_` 命名、`seed` 与 `model` 选择约束）、受控世界读取（`glob`/`read`/`grep`，维持 2000 条结果上限与工作区边界）、用户面产物落盘（复用 `ArtifactPurpose::Deliverable`，沿用 256 KiB markdown 与 20 MiB file 上限，返回 `nibi-artifact://` URI）。
  3. **模型引用解析**：复用 `resolve_model_reference` 三档边界语义（`providerId/modelId` 精确匹配、默认 provider 下裸名、禁止裸名跨 provider 悄悄计费，`$level` 校验或取默认末档）。
  4. **`workflow_authoring` 归一化**：补齐 `CreateWorkflow`/`AmendWorkflow`/`SaveWorkflow` 等工具在 `ToolOutput` 中的结构化 `display`（诊断信息、因果图摘要、步骤预览）与权限确认请求载荷（携带归一化入参、`display`、`adjustable_settings` 如 `subagentModel` 等 run 级选项），支持确认窗实时调整设置与 `workflowRefine` 闭环。

```mermaid
sequenceDiagram
    participant Agent as "父会话 Turn"
    participant Tool as "workflow_authoring.rs"
    participant Engine as "RustWorkflowEngine (或 SidecarEngine)"
    participant Kernel as "Kernel::run_workflow_actor"
    participant Store as "ArtifactStore & Journal"

    Agent->>Tool: 调用 CreateWorkflow / AmendWorkflow
    Tool->>Engine: author/prepare (携带模型目录)
    Engine-->>Tool: 归一化 input + display 摘要 + adjustable_settings + gate
    Tool-->>Agent: 请求权限确认 (展示结构化摘要与可调设置)
    Agent->>Engine: start_saved / submit (确认后启动 run)
    Engine->>Store: 写 journal 与注册 live_run_ids
    Engine->>Kernel: 驱动 actor 子会话回合
    Kernel-->>Engine: submit_result (typed ask)
    Engine-->>Kernel: ask/verdict (reject 时带 violations 重跑修复)
    Engine->>Store: artifact/publish (Deliverable)
    Engine-->>Agent: run/settled 终态通知与报告摘要
```

## 3. `W3-02 / W3-08c`：`nibi-rs serve`（Rust Source Server 与守护进程）

替代 [`packages/nibi-server-cli/`](../../packages/nibi-server-cli/) 中的 Node supervisor 与 server-core，与 `W3-01` 同步落地避免二次重写。

- **CLI 与平台守护**：提供 `nibi-rs serve`、`--daemon`、`status`、`stop`（含 `--wait`）、`restart`、`update`、`uninstall`。对接平台服务注册：Linux `systemd`、macOS `launchd`、Windows `schtasks`。
- **HTTP/WS V4 网关与执行器复用**：直接组合 [`kernel/crates/exec-server/src/server.rs`](../../kernel/crates/exec-server/src/server.rs) 的 `ExecServer`（含 `ServerConfig`、`Activity`、`sweep_abandoned` 24h 默认清理断开实例及其 MCP 流与环境变量）。HTTP/WS 对外端点受 ingress token 保护（fail-closed，缺失或无效拒绝请求）。
- **Source Server 兼容 manifest**：对齐 [`packages/shared/src/source-server/compatibility.ts`](../../packages/shared/src/source-server/compatibility.ts) 的 `NIBI_COMPATIBILITY_MANIFEST` 协议格式（`schemaVersion: 1`、`productVersion`、`minCompatibleVersion`）。客户端探测版本低于 `SOURCE_SERVER_LIFECYCLE_CONTROL_MIN_VERSION`（`4.0.0`）或未知时禁用生命周期菜单，不发未知命令试探。
- **崩溃预算监督器（`--daemon`）**：记录滚动时间窗内异常退出次数，按指数退避自动拉起；超出崩溃预算后进入故障停机态并留存脱敏诊断日志，防止重启风暴。空闲回收严格复用 `ExecServer::activity()`（仅当 `clients == 0 && calls == 0 && streams == 0` 时视为空闲；活跃 MCP 事件流计入 `streams`）。
- **内嵌零 Node 前端**：将 Folio Desk Web / Mobile `/remote/v4` 构建产物静态内嵌进二进制或随包只读资源目录，由 Rust HTTP 网关直接按 MIME/缓存策略响应，运行期无需 Node 进程。首批发行产物目标为 Linux x64/arm64（macOS/Windows Source Server 产物按迁移计划 §0 延期）。
- **当前闭环边界**：[`kernel/crates/cli/src/serve/`](../../kernel/crates/cli/src/serve/mod.rs) 已落地 HTTP/WS V4 监听、`ReplayLog`、`CrashBudget` 持久化与 `web_assets.rs` 零 Node 内嵌前端；但 `try_run` 仍挂载 `UnavailableRpcDispatcher`，`--daemon` 多进程 `--daemon-worker` 监督循环、`ReplayLog::publish` 实时内核事件桥接与 Web UI 实时 RPC/WS 闭环待按 [`gpui-phase3-data-plane-closure.md`](./gpui-phase3-data-plane-closure.md) §5 收口。

## 4. `W3-01`：远程工作区（SSH / WSL / Docker / Source Server）

- **全链路身份隔离（不变式）**：
  - 唯一身份 key 为 `workspaceIdentity?.trim() || workspacePath`（适用于去重、窗口注册表绑定、缓存、任务队列、持久化和请求关联）。
  - `workspacePath` 仅用于远端文件操作、命令 cwd、Git 操作与路径展示。
  - 远程链路贯穿透传 `workspaceIdentity` 与 `remoteSessionId`，严禁仅按路径匹配或合并本地与远端会话。
- **复用既有内核远端 crate**：`kernel/crates/ssh-connect/`（目标探测/连接/安装与校验）、`kernel/crates/executor-host/`（代理/常驻/日志/账本）与 `kernel/crates/exec-server/`（执行器服务）。
- **功能范围**：连接向导与设备 profile、主机指纹/身份校验、远端 `nibi-rs` 安装/升级/重装/停止、远端项目目录浏览、远端会话/文件/附件暂存/终端/Git、Provider Provisioning、自动重连与 Renderer 重挂、迁移报告导出/放弃/重试。
- **边界**：桌面远程工作区同样挂载在当前窗口的连接注册表内，保持 `desktop-continuous` 语义；未支持的能力显式降级提示，不静默回落到本地机器执行。
- **当前闭环边界**：[`remote_workspace.rs`](../../apps/nibi-desktop-gpui/src/remote_workspace.rs) 的 profile 持久化、防注入命令构造、探测与兼容比对已落地；窗口级 `Host` / `KernelClient` 实时传输切换（SSH/WSL/Docker stdio 与 `SourceServer` HTTP/WS 流）待按 [`gpui-phase3-data-plane-closure.md`](./gpui-phase3-data-plane-closure.md) §6 收口。

## 5. `W3-03`：手机远控 Relay V2

遵循 [`docs/web-remote-control/web-remote-control-architecture.md`](../web-remote-control/web-remote-control-architecture.md) 现行 V2 契约：

- **Zero-extra-runtime 约束**：手机远控复用桌面既有 Host attachment；严禁为手机另起 Agent、Local Host 或远程会话。手机端选中的工作区和任务独立于桌面选中态。
- **配对二维码（纯 Rust 生成）**：内容为 `<origin>/remote/v4?app_version=<ver>&sid=<sid>&mid=<mid>&name=<hostname>`；**严禁**携带 `#`/JWT/一次性 token。
- **建连、鉴权与心跳**：
  - 使用当前账号 JWT 懒注册设备，每次建连前申请一次性 `role=device` token，接入 `<endpoint-origin>/api/v1/remote/ws2?token&mid`（调试覆盖变量 `NIBI_WEB_REMOTE_CONTROL_RELAY_WS_URL`）。不发送 `X-Device-ID`；`auth_init` 携带 SID、meta 与秒级 `client_ts`。
  - 心跳为每轮重新抽样的 `4–6s` `pair_status_query`（不带 SID）+ 独立 `15s` ACK watchdog。网络/5xx 指数退避，`401` 停机并报 `auth-required`，`KICKED` 在 `60s` 内最多允许 1 次 `2–5s` 延迟恢复。
- **分片、CRC32 与 ACK**：raw Channel 消息经 shared acknowledged adapter 切分为带 `messageSeq` / `fragmentIndex` / `fragmentCount` / `messageBytes` / `CRC32` 的物理片；单片含 `{type:"data",payload,client_ts,server_ts}` 未压缩 JSON **必须 `<= 1 MiB`**；对端返回 `rpc-frame-ack`。`Relay` 不解析载荷内部业务。
- **移动端体验范围**：任务首页/时间线/聊天/新建任务/队列/交互审批/主题独立偏好/窄屏历史栈/PWA，弱网重连时走 `web-remote-replayable` gap/snapshot 恢复。
- **当前闭环边界**：[`relay_v2.rs`](../../apps/nibi-desktop-gpui/src/relay_v2.rs) 协议编解码、分片/CRC32、重连策略与 `RelayHttpClient`（`execute_no_redirect`）已落地；后台 `/api/v1/remote/ws2` 长连接客户端泵（`RelayWsPump` / `RelayPumpHandle`）与纯 Rust `ws_client.rs` 接线待按 [`gpui-phase3-data-plane-closure.md`](./gpui-phase3-data-plane-closure.md) §4 与 §7 收口。

## 6. `W3-04 / W3-05`：Bot 群协作与云配置/场景

### 6.1 `W3-04` Bot 与群协作

- 覆盖飞书/Lark、Telegram、微信与 Webhook ingress。
- **链路隔离**：Bot 固定使用 `bot-channel-continuous` 语义，不混入桌面 `desktop-continuous` 或手机 `web-remote-replayable` 的恢复语义；复用同一会话 runtime owner 与 `W2-06` 自动化投递入口。
- 核心契约：私聊与群协作、topic/`@` 路由、流式卡片可靠性（幂等更新与过期回退）、附件收发、Webhook 签名验真与 fail-closed。
- **当前闭环边界**：[`bots.rs`](../../apps/nibi-desktop-gpui/src/bots.rs) 的双层 HMAC 验签、卡片格式化、参数解析与 `BotDeliveryClient`（`execute_no_redirect`）已落地；`ReverseRouter` 的 `bot/channel/reply` / `topic/resource/read`（`BotReverseBridge` / `TopicResourceStore`）与 `AutomationScheduler` 终态出站投递待按 [`gpui-phase3-data-plane-closure.md`](./gpui-phase3-data-plane-closure.md) §8 收口。

### 6.2 `W3-05` 云配置、场景与云内容

| 能力                                | 端点/来源                                                                                                                                                                                                                                                             | 缓存与超时策略                                                                                                                                                                | 安全红线                                                  |
| ----------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------- |
| `client-config`（强更门禁）         | `/api/v1/client/configs`（[`force_update.rs`](../../apps/nibi-desktop-gpui/src/force_update.rs)）                                                                                                                                                                     | `2s` 超时，失败回退 7 天落盘 LKG `force-update-lkg.json`                                                                                                                      | **无凭据/不带 JWT**；仅数字 `code == 0` 响应可信          |
| `client-config`（常规配置）         | `/api/v1/client/configs`（对照 [`clientConfigService.ts`](../../packages/services/src/client-config/clientConfigService.ts)）                                                                                                                                         | 内存 TTL（1h，源地址变更立即失效防串源）；现有 Node `clientConfigService.ts:11` 超时 `15s`，与强更 `2s` 超时门禁解耦                                                          | **无凭据**；按 `endpointOrigin` 隔离缓存键                |
| `client-scenes`                     | `/api/v1/client/scenes`（常量 `NIBI_CLIENT_SCENES_URL`，见 [`apiEndpoints.ts:3`](../../packages/services/src/providers/api/apiEndpoints.ts#L3)；响应类型见 [`clientScenes.ts`](../../packages/services/src/client-scenes/clientScenes.ts) 的 `ClientScenesResponse`） | SWR（Stale-While-Revalidate）：先展示有效缓存，后台异步刷新并按 TTL / `updated_at` 或响应体差异更新（注：该响应无 `config_version` 字段，`config_version` 仅属发布接口 mock） | 不执行远端脚本，异常时保留可用旧缓存或空列表              |
| `cloud-content` / `marketing-touch` | 官方 NIBI 端点                                                                                                                                                                                                                                                        | 受控拉取与去重频控                                                                                                                                                            | 仅渲染受白名单约束的声明式卡片，禁止远端任意 HTML/JS 注入 |

## 7. `W3-08b`：纯 Rust 插件沙箱宿主（`plugin_host_rust.rs`）

- **当前状态**：[`apps/nibi-desktop-gpui/src/plugin_host_rust.rs`](../../apps/nibi-desktop-gpui/src/plugin_host_rust.rs) 已实现 `RustPluginHost`（支持 `NativeBinary`、`McpStdio`、`DeclarativeSurface`）、`RustCapabilityBroker` 与安全门禁；但 [`apps/nibi-desktop-gpui/src/plugin_runtime.rs`](../../apps/nibi-desktop-gpui/src/plugin_runtime.rs) 的 `PluginRuntimeHost::start` 仍先尝试启动 Node 组，失败时仅回写占位状态 `"rust-fallback"`。直接实例化 `RustPluginHost`、移除 `"rust-fallback"` 死状态、遗留 JS 插件无 Node 返回 `"unsupported"` 与清单 `O_NOFOLLOW` 加固待按 [`gpui-phase3-data-plane-closure.md`](./gpui-phase3-data-plane-closure.md) §3 收口。
- **核心设计与安全契约**（保留全部既有安全与授权模型）：
  - **父进程唯一裁决**：继续复用 [`plugin_security.rs`](../../apps/nibi-desktop-gpui/src/plugin_security.rs) 的 Ed25519 内容签名校验、`plugin-revocations.json` 与 `.sig` 成对验签撤销门禁（`REVOCATIONS_FILE` / `REVOCATIONS_SIGNATURE_FILE`，L35-36）、付费 License `plugins` 门禁，以及 [`plugin_runtime.rs`](../../apps/nibi-desktop-gpui/src/plugin_runtime.rs) 的 `plugin-grants.json` 敏感能力（`nibi.sessions.read`、`nibi.workspace.files.read`）按版本授权与撤销审计（`grants_updated`/`grants_revoked`/`capability_invoked`/`capability_denied`）。沙箱内代码输出**绝不能自证授权**。
  - **能力与配额不变**：保留 5 个能力 ID（`nibi.sessions.read`、`nibi.workspace.files.read`、`nibi.ui.view`、`nibi.settings.own`、`nibi.notifications.show`）、15s 激活超时、1 MiB 文件读取上限（`plugin_runtime.rs::EXTENSION_MAX_FILE_BYTES`，L40）、通知频控（1 分钟 1 条 / 24 小时 20 条）与 256 MiB 内存配额。
  - **沙箱隔离**：采用受控无 Node 沙箱后端（`NativeBinary`/`McpStdio`/`DeclarativeSurface` + 只读插件根/受限数据目录与环境变量白名单），按既有 T1/T2/T3 信任层级隔离故障域；所有无法在纯 Rust 沙箱运行的旧 Node 插件必须显式标记 `"unsupported"` 并 fail-closed，不得静默绕过权限门禁。

## 8. `W3-06 / W3-07`：多工作区标签协调、隐藏窗口降频与性能遥测

### 8.1 `W3-06` 多窗口与多工作区韧性

- **应用级共享服务**：内核客户端、远程连接注册表、更新器、任务索引写锁与遥测管道下沉为 application-level services，避免每开一个新窗口复制一份 `nibi-rs` 进程或订阅流。
- **`ControllerProjection`**：在多窗口/多工作区 tab 间同步 tab 列表、active session 与未读计数；任务栏/Dock 未读角标严格沿用 `native_shell.rs::max_window_unread_count` 口径（**多窗口取 max，不求和**）。
- **退出屏障与恢复**：扩展 `HostQuitBlocker` 与关停屏障覆盖多窗口、受管 worktree 创建中与远端 Source Server 清理；崩溃后依据 `logEpoch`/`seq` 与 `tasks-index.sqlite` 恢复。
- **隐藏窗口降频**：对齐 [`packages/ui/src/styles.css`](../../packages/ui/src/styles.css) 的 `html[data-document-hidden]` 策略。当窗口隐藏/最小化/关闭到托盘时，暂停高频流式动画、非关键轮询与图形重绘；保留底层事件水位与终态通知，恢复可见时合并 flush 一帧。
- **当前闭环边界**：[`workspace_tabs.rs`](../../apps/nibi-desktop-gpui/src/workspace_tabs.rs) 状态机已落地，但 `NibiDesktopApp::workspace_tabs` 尚带 `#[expect(dead_code)]`；标签条 UI、退出屏障、OS 角标与 `topbar.rs`/`modals.rs` 10 语种长尾 i18n 待按 [`gpui-phase3-data-plane-closure.md`](./gpui-phase3-data-plane-closure.md) §9 收口。

### 8.2 `W3-07` 性能预算与遥测红线

- 观测范围：启动关键路径、资源采样角色、TTFT/heap/action trace、长会话虚拟化与流式帧耗时基准。
- **遥测端点硬红线**（遵守 2026-11-05 决策与 [`AGENTS.md`](../../AGENTS.md)）：遥测上报端点**只允许 NIBI 自有端点或空**，禁止任何上游或第三方遥测端点；未配置时静默关闭。日志导出与诊断继续遵守敏感信息脱敏与 fail-closed。

## 9. Phase 3 退出门禁与零 Node 验收清单

完整 Wave 5A–5C 数据面闭环规则、状态机图与验收场景见 [`gpui-phase3-data-plane-closure.md`](./gpui-phase3-data-plane-closure.md)。

| 轨道 / 门禁                           | 验收标准                                                                                                                                                                                                                                        | 对应矩阵                           |
| ------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------- |
| `W3-08a`（纯 Rust DWF）               | 无 Node、未设 `NIBI_DWF_ENGINE_CMD` / `NIBI_DWF_LEGACY_NODE_SIDECAR` 时，`dwf_sidecar.rs` 不注入外部命令，内置 `RustWorkflowEngine` 跑通作者/执行/repair/产物落盘；显式覆盖仍可回退外部引擎                                                     | `AC-P1-05` 收口                    |
| `W3-08b`（纯 Rust 插件宿主）          | 无 Node 环境下 `PluginRuntimeHost` 直接运行 `RustPluginHost`（零 `"rust-fallback"` 死状态），遗留 JS 返回 `"unsupported"`，通过 5 类能力裁决/撤销/付费/包 hash/超时/内存配额与审计回归                                                          | `AC-P1-04` 收口                    |
| 传输去 `curl` 与纯 Rust WS            | `apps/nibi-desktop-gpui/src` 零 `Command::new("curl")`，零新增 `Cargo.lock` crate；`reqwest`+`rustls`、`download_to_path_streaming` 与 `ws_client.rs` 通过代理/CA/重定向/掩码回环测试                                                           | 闭环规格 §4                        |
| `W3-08c` + `W3-02`（`nibi-rs serve`） | 无 Node 环境下 Linux x64/arm64 跑通 `kernel_bridge` 真实 RPC、`ReplayLog::publish`、多进程 `--daemon` / `--daemon-worker` 崩溃预算退避、`status`/`stop --wait`/`restart` 与内嵌 Folio Desk Web UI                                               | `AC-P2-04`                         |
| `W3-01`（远程工作区）                 | `Host` / `KernelClient` 实时切换 SSH/WSL/Docker/Source Server，全链路透传 `workspaceIdentity` 与 `remoteSessionId`，断线重连不串目录、不丢状态                                                                                                  | `AC-P1-18`、`AC-P2-05`             |
| `W3-03`（手机远控 Relay V2）          | 纯 Rust 二维码不含凭据；`RelayWsPump` 复用同一 `Arc<KernelClient>`，`/api/v1/remote/ws2` 分片/CRC32/ACK（`<= 1 MiB`）与弱网恢复通过；不干扰桌面 `desktop-continuous`                                                                            | `AC-P2-01`                         |
| `W3-04 / W3-05`（Bot & 云配置）       | `ReverseRouter`（`BotReverseBridge`/`TopicResourceStore`）与 `AutomationScheduler` `botDeliveryTarget` 出站投递通过（`bot-channel-continuous`、`execute_no_redirect`）；`client-config` 2s/TTL 无凭据且按 origin 隔离；`client-scenes` SWR 生效 | `AC-P2-02`、`AC-P2-03`             |
| `W3-06 / W3-07`（多窗口与遥测）       | 标签条/退出屏障/未读取 max 实时接线；隐藏窗口降频暂停动画；10 语种长尾 i18n 与 ConPTY 冷启动测试通过；遥测仅 NIBI 自有端点或空                                                                                                                  | `AC-P2-08`、`AC-P2-09`、`AC-P2-10` |
| **零 Node 总声明条件**                | 在完全移除 `node` 二进制的干净容器/VM 内，`nibi-desktop-gpui` + `nibi-rs` + `nibi-rs serve` 完成以上核心用例冒烟                                                                                                                                | Phase 3 G3                         |
