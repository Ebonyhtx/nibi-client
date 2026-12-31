# GPUI Phase 3 全纯 Rust 运行时与数据面闭环规格（Wave 5A–5C）

> - 状态：规格先行（实施中，Wave 5A–5C）
> - 分支：`feat/gpui-desktop`
> - 计划定位：Plan A（Full Pure-Rust Runtime & Data-Plane Closure）
> - 回滚基线：保留现有 `packages/*` 与 `apps/nibi-cli` 作为回滚与行为对拍基线；保留 `nibi-rs serve --web` 为零 Node 内嵌 HTML/CSS/JS 单页应用。
> - 关联文档：
>   - [`gpui-phase3-zero-node-rustification.md`](./gpui-phase3-zero-node-rustification.md)（Phase 3 总体架构与模块契约）
>   - [`gpui-desktop-migration-plan.md`](./gpui-desktop-migration-plan.md)（迁移总计划与门禁）
>   - [`../web-remote-control/web-remote-control-architecture.md`](../web-remote-control/web-remote-control-architecture.md)（Relay V2 现行契约）
>   - [`../../DESIGN.md`](../../DESIGN.md)（语义色板与设计规范）

本文档定义 Phase 3 既有纯 Rust 模块从「协议与数据结构就绪」收口到「端到端实时数据面闭环」的 8 项规则、唯一状态所有者、接口契约、安全/SSRF/脱敏不变式、三链路隔离、工作区身份隔离与验收场景。

## 1. 全局架构、状态所有者与不变式

### 1.1 唯一状态所有者与依赖方向

| 域                                                 | 唯一权威所有者                                                                      | 关键实现位置                                                                                | 禁区（不得重复持有的状态）                                    |
| -------------------------------------------------- | ----------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- | ------------------------------------------------------------- |
| 会话正文 / turn / 队列 / 审批 / Projection / usage | `nibi-rs` 内核（`CommandInbox` + `Session Runtime Owner`）                          | `kernel/crates/cli/src/`、`apps/nibi-desktop-gpui/src/kernel.rs`                            | Host、Relay、Bot 网关、Web UI 均不得复制会话权威或队列        |
| DWF 动态工作流执行与 journal                       | 内置 `RustWorkflowEngine`（默认）；显式覆盖时外部 `SidecarEngine`                   | `kernel/crates/cli/src/dwf_rust_engine.rs`、`apps/nibi-desktop-gpui/src/dwf_sidecar.rs`     | 原生壳不另起第二份 DWF sidecar 或自建 journal                 |
| 插件扩展裁决与沙箱进程                             | `PluginRuntimeHost` + `RustPluginHost` + `RustCapabilityBroker`                     | `apps/nibi-desktop-gpui/src/plugin_runtime.rs`、`plugin_host_rust.rs`、`plugin_security.rs` | 插件子进程输出绝不能自证授权；不得绕过撤销与付费门禁          |
| 进程内 HTTP/TLS、下载与 WS 传输                    | `ReqwestTransport`（兼容包装 `CurlTransport`）+ `ws_client::WsClient`               | `apps/nibi-desktop-gpui/src/http.rs`、`ws_client.rs`、`network.rs`                          | 上层模块不得直接 `Command::new("curl")` 或自建代理探测逻辑    |
| `nibi-rs serve` 网关、重放与守护                   | `ServerState` + `ReplayLog` + `kernel_bridge` + `--daemon` 监督父进程               | `kernel/crates/cli/src/serve/`                                                              | 外部调用方不伪造 `logEpoch`/`seq`；子进程不自改 `CrashBudget` |
| 窗口级连接、远程传输切换与事件世代                 | `Host`（窗口内连接注册表）+ `Arc<KernelClient>`                                     | `apps/nibi-desktop-gpui/src/host/mod.rs`、`remote_workspace.rs`                             | 不另建 Desktop Remote Host；丢弃旧 `generation` 迟到事件      |
| 手机远控 Relay V2 链路                             | `RelayWsPump` / `RelayPumpHandle`（复用窗口 `Arc<KernelClient>`）                   | `apps/nibi-desktop-gpui/src/relay_v2.rs`                                                    | 严禁为手机另起 `nibi-rs`、Local Host 或远程会话               |
| Bot 反向请求与定时投递                             | `ReverseRouter`（`BotReverseBridge` + `TopicResourceStore`）+ `AutomationScheduler` | `apps/nibi-desktop-gpui/src/reverse.rs`、`bots.rs`、`automation_scheduler.rs`               | Bot 适配器不跳过签名/重放窗口校验，不跨协议静默回退           |
| 多工作区标签、退出屏障与 OS 角标                   | `WorkspaceTabRegistry`（`ControllerProjection`）                                    | `apps/nibi-desktop-gpui/src/workspace_tabs.rs`、`app/state.rs`、`native_shell.rs`           | 不按 `workspacePath` 合并本地与远程标签；角标取 `max` 不求和  |

```mermaid
flowchart TD
    UI["GPUI 原生窗口 (desktop-continuous)"]
    Tabs["WorkspaceTabRegistry (ControllerProjection)"]
    Mobile["手机 Web /remote/v4 (web-remote-replayable)"]
    Relay["外部 Relay V2 (/api/v1/remote/ws2 透传)"]
    Bots["Bot 渠道 (飞书/Telegram/企微/Webhook)"]
    Net["http.rs (reqwest+rustls) & ws_client.rs (RFC 6455)"]

    subgraph HostLayer["Rust Host (apps/nibi-desktop-gpui)"]
        Host["Host + 窗口连接注册表 (generation 防旧帧)"]
        KC["KernelClient (Arc · call_rpc / V4 传输切换)"]
        Pump["RelayWsPump / RelayPumpHandle (zero-extra-runtime)"]
        Rev["ReverseRouter (BotReverseBridge + TopicResourceStore)"]
        Auto["AutomationScheduler (botDeliveryTarget 终态投递)"]
        PRH["PluginRuntimeHost -> RustPluginHost (RustCapabilityBroker)"]
        DwfCfg["dwf_sidecar.rs (默认不注入 NIBI_DWF_ENGINE_CMD)"]
    end

    subgraph LocalKernel["本地 nibi-rs 内核 (唯一权威)"]
        Inbox["CommandInbox (串行 admission)"]
        DwfRust["RustWorkflowEngine (内置默认)"]
    end

    subgraph RemoteNode["远端节点 / nibi-rs serve"]
        Sup["serve --daemon (CrashBudget 监督父进程)"]
        Worker["--daemon-worker (kernel_bridge + ReplayLog)"]
        WebUI["web_assets.rs (零 Node 内嵌 Folio Desk SPA)"]
    end

    UI --> Tabs
    UI --> Host
    Host --> KC
    Host --> Rev
    Host --> PRH
    DwfCfg --> LocalKernel
    KC -->|本地 stdio NDJSON| Inbox
    KC -->|"SSH/WSL/Docker stdio"| RemoteNode
    KC -->|"SourceServer HTTP/WS"| Net
    Pump -->|"复用同一 KernelClient (Arc)"| KC
    Pump --> Net
    Mobile --> Relay
    Relay --> Net
    Rev --> Net
    Auto --> Net
    Auto --> KC
    Inbox --> DwfRust
    Sup --> Worker
    Worker --> WebUI
    Net -->|"ws2 / api/v1/rpc"| Worker
    Net -->|"execute_no_redirect"| Bots
```

### 1.2 三链路隔离不变式

| 链路标识                 | 常量来源                                                                                      | 适用范围                                                          | 恢复与流式语义                                                | 隔离红线                                                      |
| ------------------------ | --------------------------------------------------------------------------------------------- | ----------------------------------------------------------------- | ------------------------------------------------------------- | ------------------------------------------------------------- |
| `desktop-continuous`     | `relay_v2::PROFILE_DESKTOP_CONTINUOUS`、`remote_workspace::DESKTOP_LINK_PROFILE`              | GPUI 桌面窗口（含本地、SSH、WSL、Docker、Source Server）          | 实时连续增量帧，按 `generation` 过滤旧连接迟到事件            | 不混入 `web-remote-replayable` 恢复包；远端断连不静默回退本地 |
| `web-remote-replayable`  | `relay_v2::PROFILE_WEB_REMOTE_REPLAYABLE`、`serve/protocol.rs::PROFILE_WEB_REMOTE_REPLAYABLE` | 手机 `/remote/v4` 经 Relay V2、或直连 `nibi-rs serve` 内嵌 Web UI | 水位游标（`logEpoch` + `seq`）重放、gap 检测与 `replay-reset` | 弱网重连仅影响手机 `connectionId`，不得打断桌面连续流         |
| `bot-channel-continuous` | `bots::BOT_LINK_PROFILE`                                                                      | 飞书/Lark、Telegram、企微、Webhook 的入站、反向回复与自动化投递   | 幂等卡片发送与受控附件读取，无浏览器游标重放协议              | 独立路由与失败语义，不复用桌面/手机订阅 profile               |

### 1.3 工作区身份隔离不变式

全链路唯一工作区键为 `workspaceIdentity?.trim() || workspacePath`：

- 统一复用既有纯函数：`workspace_tabs::resolve_workspace_key`、`remote_workspace::workspace_identity_key`、`relay_v2::canonical_workspace_key`、`TopicResourceReadRequest::workspace_key` 及 `AutomationRecord.workspace_key`。
- `workspaceIdentity` 负责去重、连接注册表绑定、标签页索引、缓存、队列、话题资源映射、持久化与请求关联。
- `workspacePath` 仅用于文件读写、命令 cwd、Git 操作与界面路径展示。
- 远程链路（SSH/WSL/Docker/Source Server、Relay 绑定、话题资源、自动化）必须贯穿传递 `workspaceIdentity` 与 `remoteSessionId`，严禁仅按 `workspacePath` 匹配或合并本地与远端会话。

### 1.4 全局安全、SSRF 与脱敏不变式

- **禁止静默重定向与协议逃逸**：所有携鉴权或指向用户配置目标的出站 HTTP 请求（`remote_workspace`、`relay_v2`、`bots`、后续统一 `cloud_config`）固定走 `HttpTransport::execute_no_redirect`；允许自动跳转的通用请求亦强制校验 `http`/`https` scheme（拒绝 `file://` 等非网络协议）。
- **零凭据泄漏**：Token、JWT、Webhook secret 与 Bearer header 严禁写入日志、错误消息、命令行参数、二维码 URL 或持久化明文配置；统一通过 `RedactedToken`、`RedactedString`、`redact_secrets`、`redact_ws2_url`、`redact_remote_text` 脱敏。
- **常量时间验签与抗重放**：`serve/args.rs::tokens_equal_constant_time` 使用 SHA-256 归一化后全量异或 + `black_box`；`bots.rs` 入站验签使用双层域分离 HMAC-SHA256 + `ring::hmac::verify` 及 `BOT_SIGNATURE_REPLAY_WINDOW_SECS = 300` 重放窗。
- **文件与沙箱边界**：插件清单与工作区文件读取校验符号链接（`symlink_metadata` / Unix `O_NOFOLLOW`）并施加有界读取（`Read::take`）；`plugin_host_rust.rs` 清洗子进程环境（仅 `ALLOWED_ENV_KEYS`）。
- **前端与文档卫生**：`web_assets.rs` 严格 CSP（`script-src 'self'; style-src 'self'`），严禁 `innerHTML`/`outerHTML`/`insertAdjacentHTML`，所有服务端文本走 `textContent`；设计文档只引用 `DESIGN.md` 语义色板名（如 `background`、`surface`/`panel`、`card`、`ink`/`foreground`、`border`、`primary`、`brand`、`success`、`warning`、`destructive`），不写原始十六进制色值。
- **遥测红线**：上报端点仅允许 NIBI 自有端点或空，未配置即静默关闭。
- **`serve/**`内核边界**：遵守`kernel/clippy.toml`禁用方法约束，统一走`nibi_kernel_net::tcp`、`nibi_kernel_fs`、`Clock`、`UuidSource`与`nibi_kernel_base::redact`。

---

## 2. 闭环域 1：纯 Rust DWF 默认化（`dwf_sidecar.rs`）

### 2.1 现状与变更目标

- **现状**：[`kernel/crates/cli/src/dwf_rust_engine.rs`](../../kernel/crates/cli/src/dwf_rust_engine.rs) 已提供内置 `RustWorkflowEngine` 并设为 `app-server` 缺省引擎；但 [`apps/nibi-desktop-gpui/src/dwf_sidecar.rs`](../../apps/nibi-desktop-gpui/src/dwf_sidecar.rs) 仍会在未配置 `NIBI_DWF_ENGINE_CMD` 时自动扫描 `node` 与 `nibi.cjs` 并注入 `NIBI_DWF_ENGINE_CMD`，无意中触发外部 Node `SidecarEngine`。
- **目标**：停止自动注入 `NIBI_DWF_ENGINE_CMD`，使原生壳在默认路径下 100% 走内核内置 `RustWorkflowEngine`；仅保留显式 opt-in 遗留 Node sidecar 回退通道。

### 2.2 产品规则与接口契约

| 输入条件                                                                                                | `engine_cmd_json` 注入结果                                                           | `bundled_skills_dir` 注入结果                                            | 实际内核引擎                                              |
| ------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------ | ------------------------------------------------------------------------ | --------------------------------------------------------- |
| 默认（均未设置）                                                                                        | `None`（不注入，不扫描/警告缺失 Node）                                               | 若找到 `packages/bundled-skills/skills` 则注入 `NIBI_BUNDLED_SKILLS_DIR` | `RustWorkflowEngine`                                      |
| 显式设置 `NIBI_DWF_ENGINE_CMD`（非空）                                                                  | `None`（原样保留用户/宿主值，不覆盖）                                                | 照常解析并注入                                                           | `SidecarEngine`（若内核检测命令可用）                     |
| 显式设置 `NIBI_DWF_LEGACY_NODE_SIDECAR=1` 或 `true`（大小写不敏感，去空白）且未设 `NIBI_DWF_ENGINE_CMD` | 若同时解析到 `node` 与 `nibi.cjs`，注入 `sidecar_command_json`；否则记录 warn 并留空 | 照常解析并注入                                                           | 找到组合时 `SidecarEngine`；否则回退 `RustWorkflowEngine` |
| `NIBI_DWF_LEGACY_NODE_SIDECAR` 为空 / `0` / `false` / 其他非真值                                        | `None`（忽略，不扫描 Node）                                                          | 照常解析并注入                                                           | `RustWorkflowEngine`                                      |

- `SidecarEnvInputs` 扩展显式字段 `legacy_node_sidecar: Option<String>`（读取环境变量 `DWF_LEGACY_NODE_SIDECAR_ENV = "NIBI_DWF_LEGACY_NODE_SIDECAR"`），保持 `resolve_child_env` 为纯函数以便单测注入。
- `BUNDLED_SKILLS_DIR_ENV`（`NIBI_BUNDLED_SKILLS_DIR`）的解析与 `resolve_bundle` 解耦，即使未存在 `nibi.cjs` 或未启用 legacy 模式，仍从可执行文件资源目录与源码树根探测随包技能目录。
- 日志语义：默认模式输出 `info` 表明使用内核内置纯 Rust DWF 引擎，不再因缺少 Node 输出 `warn`；显式开启 legacy opt-in 但找不到 Node/`nibi.cjs` 时才输出 `warn`。

### 2.3 验收场景

1. 环境中存在 `node` 与 `nibi.cjs` 但未设 `NIBI_DWF_ENGINE_CMD` 与 `NIBI_DWF_LEGACY_NODE_SIDECAR`：`resolve_child_env` 返回 `engine_cmd_json == None`、`bundled_skills_dir == Some(...)`。
2. 设置 `NIBI_DWF_LEGACY_NODE_SIDECAR=1` 或 `TRUE` 且具备 `node` + `nibi.cjs`：`engine_cmd_json` 为合法 `{command, args:[bundle, "__nibi-dwf-engine"]}` JSON。
3. 设置 `NIBI_DWF_LEGACY_NODE_SIDECAR=0` / `false` / `yes`：`engine_cmd_json == None`。
4. 同时设置 `NIBI_DWF_ENGINE_CMD` 与 `NIBI_DWF_LEGACY_NODE_SIDECAR=1`：不覆盖既有 `NIBI_DWF_ENGINE_CMD`。
5. 无 Node 且无 `nibi.cjs`：`bundled_skills_dir` 仍能命中随包 `resources` 或源码树技能目录。

---

## 3. 闭环域 2：纯 Rust 插件宿主直连执行（`plugin_runtime.rs` + `plugin_host_rust.rs`）

### 3.1 现状与变更目标

- **现状**：[`apps/nibi-desktop-gpui/src/plugin_host_rust.rs`](../../apps/nibi-desktop-gpui/src/plugin_host_rust.rs) 已完整实现 `RustPluginHost`、`RustCapabilityBroker`、`verify_plugin_security_gate`、`sanitize_plugin_env` 与 `select_host_backend`；但 [`apps/nibi-desktop-gpui/src/plugin_runtime.rs`](../../apps/nibi-desktop-gpui/src/plugin_runtime.rs) 的 `PluginRuntimeHost::start` 仍先按 T1/T2/T3 拉起 Node 组，失败时仅返回占位状态 `"rust-fallback"`，从未实例化 `RustPluginHost`。
- **目标**：`PluginRuntimeHost::start` 按 `select_host_backend` 主动分流：纯 Rust 形态直接由 `RustPluginHost` 实例化与运行（零 `node` 探测与依赖）；仅遗留 JS 插件在环境确有 `node` 时走受限 Node 组，否则返回结构化 `"unsupported"` 状态。

### 3.2 路由流程与状态所有权

```mermaid
flowchart LR
    Start["PluginRuntimeHost::start(specs)"]
    ReadM["读取插件清单 (symlink_metadata + O_NOFOLLOW + Read::take)"]
    Select["select_host_backend(has_node, manifest)"]
    RustPath["NativeBinary / McpStdio / DeclarativeSurface"]
    RustHost["RustPluginHost::start (内部唯一持有)"]
    Gate["verify_plugin_security_gate + RustCapabilityBroker"]
    NodeCheck{"存在可用 node?"}
    NodeGroup["遗留 T1/T2/T3 Node 组 (--permission)"]
    Unsup["status.state = unsupported (fail-closed)"]
    Active["status.state = active (收集 surfaces / logs)"]

    Start --> ReadM
    ReadM --> Select
    Select -->|"RustNative"| RustPath
    RustPath --> RustHost
    RustHost --> Gate
    Gate -->|"通过"| Active
    Gate -->|"拒绝"| Unsup
    Select -->|"LegacyNode / UnsupportedLegacyJs"| NodeCheck
    NodeCheck -->|"是 (且显式 JS)"| NodeGroup
    NodeCheck -->|"否"| Unsup
    NodeGroup --> Active
```

### 3.3 产品规则与接口契约

- `PluginRuntimeHost` 内部持有 `rust_host: Option<RustPluginHost>`（并在 `Drop`/`shutdown` 中先优雅关停 `rust_host.shutdown()` 再回收任何 Node 子进程组），统一聚合 `statuses()`、`active_count()`、`process_count()`、`logs()`，并透出 `surfaces(&self) -> &[PluginUiSurface]` 与 `call_mcp_tool(...)` 委托至 `rust_host`。
- **无 Node 先行判断**：对每个 `spec`，先以 `has_node = false` 调用 `select_host_backend(false, &manifest)`；凡命中 `HostBackendSelection::RustNative { execution, .. }`（即 `NativeBinary`、`McpStdio`、`DeclarativeSurface`），一律直接归入 `RustPluginHost` 队列，**绝不触发 Node 探测或 `spawn_group`**。
- **遗留 JS 插件策略**：仅当 manifest 属于遗留 JS（未具备纯 Rust 形态）时，探测 `options.node_binary` / `NIBI_NODE_BINARY` / `PATH` 上的 `node`；若存在则交既有 T1/T2/T3 `spawn_group`（保留 `--permission` 与 `--max-old-space-size=256`），若不存在则返回 `RuntimePluginStatus { state: "unsupported", detail: Some("<code>: <message>") }`（消除 `"rust-fallback"` 死状态与伪 `"failed"` 崩溃语义）。
- **清单读取加固**：`load_plugin_manifest_for_fallback`（重命名为语义清晰的清单加载函数）使用 `symlink_metadata` 拒绝符号链接，Unix 平台以 `O_NOFOLLOW` 打开并用 `Read::take(256 * 1024)` 限制字节数，防 TOCTOU 与超大文件 DoS。
- **安全与配额不变式**：`RustPluginHost` 继续强制执行 Ed25519 内容签名校验、`plugin-revocations.json` + `.sig` 成对验签、Paid License `plugins` 门禁、`plugin-grants.json` 敏感能力（`nibi.sessions.read`、`nibi.workspace.files.read`）逐版本授权、`ALLOWED_ENV_KEYS` 环境变量白名单、`hide_console`、5 项能力裁决、15s 激活超时、1 MiB 文件读取上限（`EXTENSION_MAX_FILE_BYTES`）、通知频控（1/min、20/24h）与 256 MiB 内存配额。

### 3.4 验收场景

1. **零 Node 声明式插件**：`node_binary` 指向不存在路径，`DeclarativeSurface` 插件经 `PluginRuntimeHost::start` 直接返回 `state == "active"`，`process_count() == 0`，`surfaces()` 可读出 `ui.surfaces[]`。
2. **零 Node `NativeBinary` / `McpStdio` 插件**：经 `RustPluginHost` 启动与 `RustCapabilityBroker` 裁决，未授权敏感能力被拒并写审计日志；环境变量不含 `NIBI_API_KEY`、`AWS_*`、`GITHUB_TOKEN`。
3. **无 Node 遗留 JS 插件**：仅含 `.js` 入口且无纯 Rust 形态，返回 `state == "unsupported"`，不崩溃且不冒充 `"active"`。
4. **撤销/签名篡改/包 hash 不匹配**：即使 `DeclarativeSurface` 也 fail-closed 拒绝激活。
5. **符号链接清单**：插件根目录内 `.nibi-plugin/plugin.json` 指向外部路径时被拒绝读取。
6. **`shutdown` 与 `Drop`**：同时关闭 `rust_host` 与遗留 Node 进程，无孤儿进程残留。

---

## 4. 闭环域 3：纯 Rust 进程内 HTTP/TLS、流式下载与 WebSocket（`http.rs` / `ws_client.rs` / `updater.rs` / `preinstalled_tools.rs`）

### 4.1 现状与变更目标

- **现状**：`apps/nibi-desktop-gpui/src/` 中仍存在 3 处 `Command::new("curl")`：`http.rs:190`、`updater.rs:1722`、`preinstalled_tools.rs:1319`；同时缺乏纯 Rust RFC 6455 WebSocket 客户端。
- **目标**：仅复用 `apps/nibi-desktop-gpui/Cargo.lock` 中**已锁定**的依赖（`reqwest 0.12.28`、`rustls 0.23.49`、`tokio`、`tokio-rustls`、`rustls-native-certs`、`rustls-pki-types`、`bytes`、`http`），**零新增第三方 crate**，彻底清零 `Command::new("curl")`，并提供 `ws_client.rs` 支撑后续远程 `SourceServer` 流与 Relay V2 后台泵。

### 4.2 关键接口与传输契约

- **`apps/nibi-desktop-gpui/src/http.rs`**：
  - 实现纯 Rust `ReqwestTransport`；保留 `CurlTransport` 作为零成本兼容壳（内部委托同一 `reqwest` 引擎），确保现有调用点自动纯 Rust 化。
  - 共享懒初始化后台单线程 Tokio 运行时（独立 `std::thread`，`Builder::new_current_thread().enable_all()`），通过同步通道桥接，避免在 GPUI UI 线程或已有运行时内嵌套 `block_on`。
  - 启动前幂等安装 `rustls::crypto::ring::default_provider().install_default()`（忽略已安装错误）。
  - **100% 保留 `network.rs` 出口语义**：
    - `manual` 且 `http_proxy` 非空：`reqwest::Proxy::all(normalized_proxy)` + `NoProxy::from_string(&network::merge_implicit_no_proxy(...))`（强制覆盖宿主环境代理变量）。
    - `manual` 且 `http_proxy` 为空：`.no_proxy()` 直连，绝不回落系统代理。
    - `system`：允许系统/环境代理探测；若配置 `http_proxy_no_proxy`，则按 `merge_implicit_no_proxy` 合并。
    - 自定义 CA（`settings.http_proxy_ca_cert_path`）：读取 PEM 并经 `reqwest::Certificate::from_pem_bundle` 挂载为根证书。
  - **重定向与 SSRF 门禁**：
    - `execute`：`reqwest::redirect::Policy::limited(10)`，并在 redirect 回调中复核目标 scheme 仅限 `http`/`https`。
    - `execute_no_redirect`：`reqwest::redirect::Policy::none()`（禁止任何 3xx 自动跳转，防 SSRF / https→http 降级与鉴权头泄漏）。
  - 纯 Rust 序列化 `multipart/form-data`，清洗 `filename`/`content_type` 中的 CR/LF/引号/分号；统一调用 `resource_monitor::record_http_request`。
  - 新增 `download_to_path_streaming(url, dest, max_bytes, timeout_secs, cancel, on_progress) -> Result<u64, StreamDownloadError>`：`response.chunk().await` 分块落盘，校验 `Content-Length` 与累计字节不超 `max_bytes`（否则返回 `TooLarge`），出错或 `AtomicBool` 取消时立即删除 `.part` 临时文件。
  - 后续统一收口备注：`cloud_config.rs` 的无凭据公开 GET 可一并收敛至 `execute_no_redirect`。
- **`updater.rs` 与 `preinstalled_tools.rs`**：
  - 全部切换至 `http::download_to_path_streaming`，移除 `Command::new("curl")`。
  - `updater.rs` 保留单调字节计数、速度/百分比进度回调、取消与 `.part` 清理，以及 `DownloadError` 映射。
  - `preinstalled_tools.rs` 保留 `CurlDownloadTransport` 名称兼容，映射 `StreamDownloadError` 至 `DownloadErrorKind`（`TooLarge` → `Checksum`、`DiskSpace`、`Interrupted`、`Network`）。
- **`apps/nibi-desktop-gpui/src/ws_client.rs`**：
  - 基于 `tokio::net::TcpStream` + `tokio_rustls::TlsConnector`（`rustls-native-certs` + 自定义 CA + `ring`）实现 RFC 6455 客户端，支持 `ws://`/`wss://` 及遵守 `No Proxy` 的 HTTP `CONNECT` 代理隧道。
  - 握手：16 字节 CSPRNG `Sec-WebSocket-Key`（`ring::rand::SystemRandom` + Base64），校验 HTTP `101` 与严格 `Sec-WebSocket-Accept`（SHA-1 + RFC 6455 GUID + Base64）。
  - 帧安全：客户端出站帧**必须**置位 `MASK`（`0x80`）并使用 4 字节 CSPRNG 掩码异或（RFC 6455 §5.3）；支持续帧重组、自动 `Ping -> Pong`、干净 `Close` 与可配置 `max_frame_bytes`（默认 16 MiB，Relay V2 收紧为 1 MiB = `1_048_576`）。
  - 公开接口：`WsConnectOptions`、`WsInbound`（`Text`/`Binary`/`Pong`/`Closed`/`Error`）、`WsSender`（`send_text`/`send_ping`/`close`）、`WsClient::connect(...) -> Result<(WsSender, smol::channel::Receiver<WsInbound>), String>`。

### 4.3 验收场景

1. `rg 'Command::new\("curl"\)' apps/nibi-desktop-gpui/src` 返回 0 匹配。
2. `git diff apps/nibi-desktop-gpui/Cargo.lock` 确认零新增 `[[package]]` 条目，`--locked` 构建/测试全绿。
3. 进程内 HTTP 回环测试覆盖 `GET`、`POST` JSON、`multipart`、`302`（`execute` 跟随、`execute_no_redirect` 停止并返 `302`）、流式进度回调、`max_bytes` 中止与中途 `AtomicBool` 取消及 `.part` 清理。
4. 进程内 WS 回环测试覆盖握手与 `Sec-WebSocket-Accept` 错值拒绝、掩码往返、分片消息重组、`Ping -> Pong` 自动回复、超大帧拒绝与干净 `Close`。
5. `network.rs` `manual` 空代理覆盖宿主 `HTTP_PROXY` 环境变量并直连回环地址。

---

## 5. 闭环域 4：`nibi-rs serve` 实时内核桥接、`--daemon` 监督与零 Node Web UI（`kernel/crates/cli/src/serve/*`）

### 5.1 现状与变更目标

- **现状**：[`kernel/crates/cli/src/serve/mod.rs`](../../kernel/crates/cli/src/serve/mod.rs) 已具备 HTTP/WS V4 监听、`ReplayLog`、`CrashBudget` 持久化、`stop.request` 跨平台关停与零 Node `web_assets.rs` 内嵌页面；但 `try_run` 仍注入 `UnavailableRpcDispatcher`（返回 HTTP 501 / `-32601`），`--daemon` 尚为单进程直接运行而非带 `CrashBudget` 退避的父子进程监督循环，`web_assets.rs` 尚未接通真实会话列表/消息发送/审批交互闭环。
- **目标**：新增 `kernel_bridge.rs` 接入真实 `LocalKernel` V4 RPC 并实时推送事件至 `ReplayLog::publish`；实现 `--daemon` 多进程 `CrashBudget` 监督器（内部 `--daemon-worker`）；在 `web_assets.rs` 接通零 Node Folio Desk Web UI 实时 RPC/WS 闭环。

### 5.2 状态所有权与时序

```mermaid
sequenceDiagram
    participant Sup as "serve --daemon (监督父进程)"
    participant W as "--daemon-worker (子进程)"
    participant Bridge as "kernel_bridge.rs (LocalKernel)"
    participant RLog as "ReplayLog (web-remote-replayable)"
    participant Web as "web_assets.rs (内嵌 Folio Desk SPA)"

    Sup->>Sup: 校验参数/持久化 0600 token 与 generation=1
    Sup->>W: 拉起 --daemon-worker (继承配置/state_dir)
    W->>Bridge: 挂载 LocalKernel (替换 UnavailableRpcDispatcher)
    W->>Sup: 写入 PersistedStatus(state=Ready, pid, port)
    Web->>W: GET /api/server-info (Bearer token)
    W-->>Web: engine=nibi-rs, logEpoch, latestSeq, workspaces
    Web->>W: WS /api/v1/remote/ws2?logEpoch&lastSeq
    W-->>Web: welcome / resume-ack / replay-reset
    Web->>W: POST /api/v1/rpc (发送消息/审批响应)
    W->>Bridge: RpcDispatcher::dispatch(method, params)
    Bridge->>RLog: 内核通知 -> ReplayLog::publish(kind, payload)
    RLog-->>Web: event(logEpoch, seq, crc32)
    Note over Sup,W: Worker 异常崩溃
    W-->>Sup: 非零退出 (stderr 经 redact_secrets 脱敏)
    Sup->>Sup: CrashBudget::record_crash(now_ms)
    alt 预算未耗尽
        Sup->>Sup: 按 1s/2s/4s/8s/16s 退避拉起 generation+1
    else 预算耗尽
        Sup->>Sup: 写入 state=Crashed 停机 (防止重启风暴)
    end
```

### 5.3 产品规则与接口契约

- **`kernel_bridge.rs`（替代 `UnavailableRpcDispatcher`）**：
  - 实现 `RpcDispatcher` trait，委托真实进程内 `LocalKernel` / `app-server` RPC 处理（工作区固定为 `parsed.workspace`，拒绝越界路径与未白名单方法）。
  - 订阅内核出站通知，经 `redact_secrets` 检查后调用 `ReplayLog::publish(kind, payload)`，为 `/api/v1/remote/ws2` 生成单调 `seq` 与 `crc32_ieee`。
  - 保留 `UnavailableRpcDispatcher` 仅供单元测试与显式无内核诊断模式；生产 `serve::try_run` 挂载 `kernel_bridge`。
  - 严格遵守 `kernel/clippy.toml` §4 约束：不直接调用被禁用的 `std`/`tokio` fs/env/process/net/time/uuid/reqwest API。
- **`--daemon` 多进程监督器（`--daemon-worker`）**：
  - `args.rs` 识别内部子模式 `--daemon-worker`（仅由 `--daemon` 父进程启动）。
  - 父进程独占 `CrashBudget`（`CRASH_WINDOW_MS = 5 * 60_000`，`CRASH_BACKOFF_MS = [1_000, 2_000, 4_000, 8_000, 16_000]`），维护递增 `generation` 并原子持久化 `PersistedStatus`（含 `last_exit_reason` 脱敏且截断至 500 字符）。
  - 响应 `stop.request` 时父进程向 worker 传递优雅关停信号并等待 `CORE_STOP_GRACE_TIMEOUT_MS`（5s），超时强杀（`CORE_KILL_TIMEOUT_MS = 10s`），不触发自动重启。
  - 空闲判定复用 `supervisor::is_idle(activity)`（`clients == 0 && calls == 0 && streams == 0`），活跃 MCP 事件流计入 `streams`。
- **零 Node 内嵌 Folio Desk Web UI（`web_assets.rs`）**：
  - 沿用 `nibi-light` / `nibi-mist` / `nibi-dark` / `nibi-obsidian` / `system` 语义纸墨主题与 `html[data-document-hidden]` / `prefers-reduced-motion` 暂停规则。
  - 维持 `DEFAULT_CSP`（`script-src 'self'; style-src 'self'; frame-ancestors 'none'`），**严禁**内联 `<script>`/`<style>` 与 `innerHTML`/`outerHTML`/`insertAdjacentHTML`（全部走 `textContent`）。
  - 接通 `/api/server-info`、`/api/v1/source-server/manifest`、`POST /api/v1/rpc`（加载会话、发送消息、提交审批）与 `/api/v1/remote/ws2`（断线指数退避重连，仅当 `replayedCount === 0` 时直接快进 `latestSeq`，其余按 `event.seq` 单调递增；`replay-reset` 清空去重表）。
  - Auth token 仅存 `sessionStorage`，不回显至日志或 URL 分享参数；非回环绑定无 `--no-token` 时继续强制生成 256-bit CSPRNG token 并以 `0600` 写入私有文件。

### 5.4 验收场景

1. **真实 RPC 与重放**：启动 `nibi-rs serve` 后，`POST /api/v1/rpc` 返回真实内核结果（非 501 stub），内核通知经 `ReplayLog::publish` 实时出现在 `/api/v1/remote/ws2`；断线重连携带旧 `lastSeq` 收到缺口补齐，过期或新 `logEpoch` 收到 `replay-reset`。
2. **崩溃预算退避**：`--daemon` 模式下人为杀死 worker 进程，父进程按 `1s -> 2s -> 4s -> 8s -> 16s` 退避拉起新 `generation`；5 分钟内超预算后写入 `state = "crashed"` 并停机，无重启风暴；`last_exit_reason` 不含 token。
3. **优雅关停**：执行 `nibi-rs serve stop --wait`，父子进程均干净退出，`state.json` 落为 `Stopped`。
4. **鉴权与 CSP 回归**：无 token 或错 token 请求 `/api/server-info`、`POST /api/v1/rpc`、`/api/v1/remote/ws2` 返回 `401`（常量时间比较）；静态检查 `web_assets.rs` 零 `innerHTML` 且不含内联脚本。

---

## 6. 闭环域 5：GPUI 远程工作区实时会话传输切换（`remote_workspace.rs` / `kernel.rs` / `host/mod.rs`）

### 6.1 现状与变更目标

- **现状**：[`apps/nibi-desktop-gpui/src/remote_workspace.rs`](../../apps/nibi-desktop-gpui/src/remote_workspace.rs) 已具备 profile 持久化校验、`posix_single_quote` 命令构造、`probe_source_server` / `probe_process_profile` 与版本兼容比对；[`apps/nibi-desktop-gpui/src/host/mod.rs`](../../apps/nibi-desktop-gpui/src/host/mod.rs) 的 `Host::spawn_kernel` 当前仅拉起本地 `nibi-rs` 进程。
- **目标**：在当前窗口的 `Host` + `KernelClient` 内实现远程会话传输切换（不另建 Desktop Remote Host），支持 `Ssh`/`Wsl`/`Docker` stdio 与 `SourceServer` HTTP RPC/WS 流，严格保持 `workspaceIdentity?.trim() || workspacePath` 隔离与 `desktop-continuous` 语义。

### 6.2 传输切换与重连边界

```mermaid
flowchart LR
    Switch["Host 切换活动 workspaceScope"]
    Key["key = workspaceIdentity || workspacePath"]
    Gen["递增 generation (丢弃旧传输迟到帧)"]
    Local["本地: stdio V4 NDJSON"]
    Proc["SSH / WSL / Docker: 校验后 command stdio V4 NDJSON"]
    SS["SourceServer: execute_no_redirect /api/v1/rpc + ws_client /api/v1/remote/ws2"]
    Event["HostEvent::Kernel { generation, event }"]
    Deg["能力不足/版本低于 4.0.0: 显式降级提示 (不回落本地)"]

    Switch --> Key
    Key --> Gen
    Gen --> Local
    Gen --> Proc
    Gen --> SS
    Local --> Event
    Proc --> Event
    SS --> Event
    Proc -.->|"远端缺失 nibi-rs"| Deg
    SS -.->|"版本未知/过旧"| Deg
```

### 6.3 产品规则与接口契约

- **单一窗口级连接注册表**：窗口共享单一 `Host`，按 `workspace_identity_key(workspace_identity, workspace_path)` 管理本地与远程传输句柄；切换工作区时递增 `generation`，旧传输迟到帧由窗口层按 `generation` 丢弃。
- **进程类传输（`Ssh` / `Wsl` / `Docker`）**：统一调用 `build_ssh_command`、`build_wsl_command`、`build_docker_command`（所有参数经 `validate_ssh_host`、`validate_remote_user`、`validate_wsl_distro`、`validate_docker_container`、`validate_remote_posix_path` 与 `posix_single_quote` 防注入）；子进程 stdio 仍走既有 V4 NDJSON `KernelClient` 协议与 `ReverseRouter`。
- **`SourceServer` 传输**：
  - HTTP RPC 走 `HttpTransport::execute_no_redirect` 指向 `normalize_source_server_url` 归一化地址（拒绝非 `http`/`https` 与要求 TLS 时的明文降级）；Bearer token 仅从 `resolve_profile_bearer_token` 解析，严禁入日志、配置明文或错误文案（经 `redact_remote_text` 脱敏）。
  - 流式事件订阅走 `ws_client::WsClient::connect` 连至 `<origin>/api/v1/remote/ws2`（携 `Authorization: Bearer ...`），将入站事件桥接为 `KernelEvent` 推入 `Host::events`；桌面侧对上层仍维持 `DESKTOP_LINK_PROFILE`（`desktop-continuous`）视图语义，同时底层断线恢复按 `logEpoch`/`lastSeq` 补齐。
- **显式降级与退避重连**：
  - 探测版本低于 `SOURCE_SERVER_LIFECYCLE_CONTROL_MIN_VERSION`（`4.0.0`）或未知时禁用生命周期菜单且不发未知命令试探。
  - 断连重连遵守 `RECONNECT_BASE_DELAY_MS = 1_000`、`RECONNECT_MAX_DELAY_MS = 30_000` 指数退避，连续失败上限 `DEFAULT_MAX_RECONNECT_FAILURES = 8` 后转入可手动重试错误态。
  - **禁止静默本地回退**：任何远程传输失败不得自动改在本地路径执行命令或打开会话。

### 6.4 验收场景

1. 本地 `/srv/app` 与 SSH 远端 `/srv/app`（`workspaceIdentity` 不同）同时存在：会话列表、缓存、请求路由与事件流互不串台。
2. SSH/WSL/Docker 命令构造拒绝包含 `;`、`$(...)`、选项注入的参数；远端缺失 `nibi-rs` 时明确提示失败且不回落本地。
3. `SourceServer` 传输通过回环 `nibi-rs serve` 完成 RPC 调用与 WS 事件流接收，且遇 `302` 重定向立即停止（`execute_no_redirect`），错误文本脱敏无 Bearer token。
4. 切换回本地或另一远端后，旧 `generation` 迟到事件被丢弃。
5. 模拟断连触发 `1s -> 2s -> ... -> 30s` 退避，重连后不丢失 `workspaceIdentity` 与 `remoteSessionId`。

---

## 7. 闭环域 6：GPUI 手机远控 Relay V2 后台 WebSocket 泵（`relay_v2.rs`）

### 7.1 现状与变更目标

- **现状**：[`apps/nibi-desktop-gpui/src/relay_v2.rs`](../../apps/nibi-desktop-gpui/src/relay_v2.rs) 已完整实现纯 Rust QR URL 校验、`build_ws2_url`、`encode_ws2_fragments`、`Ws2Reassembler`、`ReplayCursor`、`RelayReconnectPolicy`、`RelayAttachmentRegistry`、`RelayHttpClient`（全走 `execute_no_redirect`）与 `redact_ws2_url`；但尚未启动后台真实 `/api/v1/remote/ws2` WebSocket 收发循环。
- **目标**：新增 `RelayWsPump` / `RelayPumpHandle`，在后台线程使用 `ws_client::WsClient` 建立长连接并复用窗口既有的 `Arc<KernelClient>`（通过 `KernelClient::call_rpc`），严守 zero-extra-runtime 与 `web-remote-replayable` 隔离契约。

### 7.2 握手、分片、心跳与重连时序

```mermaid
sequenceDiagram
    participant UI as "GPUI 设置/配对弹窗"
    participant Pump as "RelayWsPump (后台线程)"
    participant HTTP as "RelayHttpClient (execute_no_redirect)"
    participant Relay as "外部 Relay V2 (/api/v1/remote/ws2)"
    participant KC as "既有窗口 KernelClient (Arc)"

    UI->>Pump: start(RelayPumpHandle, KernelClient Arc)
    Pump->>HTTP: register_device + issue_token(role=device)
    Note over Pump,Relay: URL 经 redact_ws2_url 脱敏；不发 X-Device-ID
    Pump->>Relay: WS connect (max_frame_bytes=1 MiB)
    Pump->>Relay: auth_init(sid, meta, client_ts_secs)
    Relay-->>Pump: auth_ack / pair_status

    loop 每 4-6s 重新抽样 (独立 15s ACK watchdog)
        Pump->>Relay: pair_status_query (不带 SID)
        Relay-->>Pump: pair_status_ack (刷新 watchdog)
    end

    Relay-->>Pump: 分片 data (CRC32 + Base64, 单片未压缩 <= 1 MiB)
    Pump->>Pump: Ws2Reassembler 重组并验 CRC32
    Pump->>Relay: rpc-frame-ack(messageSeq)
    Pump->>KC: call_rpc(method, params) (串行入 CommandInbox)
    KC-->>Pump: RPC result / replayable event
    Pump->>Relay: encode_ws2_fragments 发送响应 (<= 1 MiB/片)

    alt HTTP 401
        Pump->>UI: 停机并置 RelayAuthGate = auth-required
    else KICKED
        Pump->>Pump: 60s 内最多允许 1 次 2-5s 延迟恢复
    else 网络断开 / 5xx / 15s ACK 超时
        Pump->>Pump: 1s..30s 指数退避重连，携带 ReplayCursor
    end
```

### 7.3 产品规则与接口契约

- **Zero-extra-runtime 硬约束**：`RelayWsPump` 仅持有 `Arc<KernelClient>` 的引用（经 `call_rpc` 转发），**绝不**调用 `KernelClient::spawn`、**绝不**另起 Local Host 或远程会话；手机端选中的工作区与任务保存在 `RelayAttachmentRegistry` 中，独立于桌面窗口选中态。
- **配对二维码安全**：`build_pairing_qr_url` 仅含 `<origin>/remote/v4?app_version=<ver>&sid=<sid>&mid=<mid>&name=<hostname>`，**严禁**携带 `#`、JWT 或一次性 token。
- **帧上限与分片完整性**：
  - 向 `ws_client::WsConnectOptions::max_frame_bytes` 传入 `MAX_WS_FRAME_BYTES`（`1_048_576` = 1 MiB）。
  - 所有出站 JSON 经 `encode_ws2_fragments` 切分，确保含 `{type:"data",payload,client_ts,server_ts}` 外层未压缩 JSON 严格 `<= 1 MiB`；入站由 `Ws2Reassembler` 校验 `MAX_MESSAGE_BYTES`（16 MiB）、`MAX_FRAGMENTS`（64）、`MAX_STAGING_MESSAGES`（16）、`MAX_STAGED_BYTES`（32 MiB）、`ASSEMBLY_TIMEOUT_MS`（30s）与 `verify_ws2_crc32`。
- **心跳、Watchdog 与重连状态机**（严格复用 `RelayReconnectPolicy`）：
  - `pair_status_query`（不带 SID）每轮重新抽样 `HEARTBEAT_MIN_MS..=HEARTBEAT_MAX_MS`（`4–6s`，即 `5s ± 1s`）。
  - 独立 `ACK_WATCHDOG_MS`（`15s`）超时主动关闭旧连接并进入退避重连。
  - `401` 立即停机并报告 `auth-required`（不死循环刷 token）。
  - `KICKED` 在 `KICKED_WINDOW_MS`（`60s`）内最多允许 1 次 `KICKED_RETRY_MIN_MS..=KICKED_RETRY_MAX_MS`（`2–5s`）延迟重连。
  - 退避重连成功后发送 `ReplayCursor::build_resume_frame()` 走 `web-remote-replayable` 恢复，不影响桌面 `desktop-continuous` 流。
- **优雅停止**：`RelayPumpHandle::stop` 通知后台泵停止、发送 WS `Close`、注销 `RelayAttachmentRegistry` 中挂起的连接并等待线程回收（`Drop` 兜底幂等停止）。

### 7.4 验收场景

1. 回环 mock Relay 验证完整握手：`register_device` → `issue_token` → `ws2` 连接（无 `X-Device-ID`）→ `auth_init` → 心跳 `pair_status_query`（间隔落在 `4–6s`）。
2. 发送大于 1 MiB 的 RPC 响应时自动分片为多条 `<= 1 MiB` 物理片并带正确 CRC32/Base64；入站损坏 CRC32 或超 1 MiB 单片被拒绝且不崩溃。
3. 模拟 15s 不回心跳 ACK 触发 watchdog 重连；模拟 `401` 立即停机置 `auth-required`；模拟 60s 内连续 2 次 `KICKED`，仅重试 1 次后停止。
4. 通过泵投递的移动 RPC 复用同一 `Arc<KernelClient>`（无新 `nibi-rs` 进程），且桌面 `desktop-continuous` 会话无中断。
5. 日志与错误字符串经 `redact_ws2_url` / `redact_secret_in_text` 脱敏，零明文 token。

---

## 8. 闭环域 7：`ReverseRouter` 实时 Bot 桥接与 `AutomationScheduler` 出站投递（`reverse.rs` / `bots.rs` / `automation_scheduler.rs`）

### 8.1 现状与变更目标

- **现状**：[`apps/nibi-desktop-gpui/src/reverse.rs`](../../apps/nibi-desktop-gpui/src/reverse.rs) 中 `METHOD_CHANNEL_REPLY`（`bot/channel/reply`）与 `METHOD_TOPIC_READ`（`topic/resource/read`）已复用 `bots::parse_*` 做参数校验，但仍固定返回不可用错误；`METHOD_TOPIC_CANCEL` 恒返 `{"cancelled": false}`；[`apps/nibi-desktop-gpui/src/automation_scheduler.rs`](../../apps/nibi-desktop-gpui/src/automation_scheduler.rs) 在派发回合时透传 `botDeliveryTarget` 给内核，但在会话终态尚未调用 `BotDeliveryClient` 做宿主侧出站卡片投递。
- **目标**：在 `reverse.rs` 中接入 `BotReverseBridge` 与 `TopicResourceStore`，并在 `automation_scheduler.rs` 终态处理中接通 `botDeliveryTarget` 出站投递，全程走 `HttpTransport::execute_no_redirect` 与 `bot-channel-continuous` 语义。

### 8.2 数据流与组件协作

```mermaid
flowchart LR
    Kernel["nibi-rs 内核 (反向 RPC / 终态事件)"]
    Rev["ReverseRouter"]
    BRB["BotReverseBridge (解析/鉴权/路由)"]
    TRS["TopicResourceStore (按 workspace_key + request_id)"]
    Auto["AutomationScheduler (outcome_from_session_phase)"]
    Cfg["bot-channels.json (load_bot_channels_or_empty)"]
    Client["BotDeliveryClient (execute_no_redirect)"]
    Ext["飞书/Lark / Telegram / 企微 / Webhook"]

    Kernel -->|"bot/channel/reply"| Rev
    Kernel -->|"topic/resource/read & cancel"| Rev
    Rev --> BRB
    Rev --> TRS
    BRB --> Cfg
    BRB --> Client
    Kernel -->|"SessionSummary 终态"| Auto
    Auto -->|"get_bot_delivery_target"| Cfg
    Auto --> Client
    Client -->|"bot-channel-continuous"| Ext
```

### 8.3 产品规则与接口契约

- **`BotReverseBridge`**：
  - 通过 `Host` 注入 `ReverseRouter`（保持向后兼容构造函数；未装配时仍 fail-closed 返回明确不可用错误，绝不伪造成功）。
  - 处理 `bot/channel/reply`：先经 `bots::parse_channel_reply_request` 校验（限制 `MAX_CHANNEL_REPLY_TEXT_CHARS = 2000`、`MAX_CHANNEL_REPLY_PARTS = 50`），按渠道配置加载启用通道并严格匹配 provider/id（fail-closed，禁止跨协议静默回退），构造 `BotOutboundCard` 并经 `BotDeliveryClient::deliver_card`（底层 `execute_no_redirect`、`DEFAULT_BOT_HTTP_TIMEOUT_SECS = 15`）发送；按各平台字节/字符上限截断（飞书 `4000` 字符、Telegram `3900` 字符、企微 `2048` 字节、Webhook `8000` 字符）。
- **`TopicResourceStore`**：
  - 按 `(workspace_key, resource_id/request_id)` 存储与索引话题附件/资源（遵循 `workspaceIdentity?.trim() || workspacePath` 隔离）。
  - 处理 `topic/resource/read`：经 `bots::parse_topic_resource_read_request` 校验，登记可取消令牌与字节上限，严禁路径穿越与符号链接逃逸，跨工作区键读取一律拒绝。
  - 处理 `topic/resource/cancel`：按请求 ID 置位取消标志并移除 pending 项，返回 `{"cancelled": true/false}`，迟到结果不再回传。
- **`AutomationScheduler` `botDeliveryTarget` 出站投递**：
  - 在 `outcome_from_session_phase` 产生终态（`succeeded`/`stopped`/`failed`）后，按 `(automation_id, workspace_key)` 查询 `service.get_bot_delivery_target(...)`。
  - 经 `bots::parse_bot_delivery_target`、`bots::resolve_channel_for_delivery` 与 `bots::build_delivery_card_for_automation_result` 构造脱敏摘要卡片，通过 `BotDeliveryClient::deliver_card`（`execute_no_redirect`）投递；若目标渠道缺失、禁用或 HTTP 返回非 2xx/3xx，记录脱敏 warn 与投递失败状态，**不影响**调度 run 本身的 `succeeded`/`stopped`/`failed` 权威终态，也绝不重试跨协议渠道。
- **链路与验签不变式**：保持 `BOT_LINK_PROFILE`（`bot-channel-continuous`），入站 Webhook/事件继续走 `verify_inbound_signature`（常量时间双层 HMAC-SHA256 + 300s 重放窗）。

### 8.4 验收场景

1. `ReverseRouter` 注入 `BotReverseBridge` 后，合法 `bot/channel/reply` 通过回环 HTTP server 收到平台卡片 JSON（且 `302` 重定向不跟随）；禁用或未知渠道 fail-closed 返回错误。
2. `TopicResourceStore` 支持按 `workspace_key` 隔离读取：工作区 A 不可读取工作区 B 的资源；`topic/resource/cancel` 取消进行中读取并返回 `{"cancelled": true}`。
3. `AutomationScheduler` 运行到终态时，配置了 `botDeliveryTarget` 的任务自动调用一次 `BotDeliveryClient::deliver_card`；未配置时不发网络请求；投递返回 `500` 或 `302` 时脱敏日志告警且 run 终态不被篡改。
4. 全部出站请求均走 `execute_no_redirect`，错误文本与日志无 secret/bot token。

---

## 9. 闭环域 8：多工作区标签 UI、10 语种长尾 i18n 与 Windows ConPTY 测试同步

### 9.1 多工作区标签条、`QuitBarrier` 与 OS 未读角标（`workspace_tabs.rs` + `app/state.rs`）

- **现状**：`NibiDesktopApp::workspace_tabs` 已在 [`apps/nibi-desktop-gpui/src/app/state.rs`](../../apps/nibi-desktop-gpui/src/app/state.rs) 初始化主工作区，但带 `#[expect(dead_code)]` 尚未接入 UI、退出屏障与 OS 角标。
- **目标与规则**：
  - 移除 `workspace_tabs` 的 `#[expect(dead_code)]`，接入顶栏/标签条 live UI（渲染 `ControllerProjection::tabs`、切换 `set_active_tab`、关闭 `remove_tab`、区分本地与远程标签标识）。
  - **身份隔离**：以 `resolve_workspace_key(workspace_identity, workspace_path)` 为唯一键；同名路径的本地与远端工作区并存为两个独立标签。
  - **退出屏障**：受管 worktree 创建起止调用 `begin_worktree_creation` / `finish_worktree_creation`；远端 Source Server 清理挂起更新 `set_remote_cleanup_pending`。应用退出前检查 `QuitBarrier`：`Blocked` 时阻止直接退出并弹出本地化确认/等待提示（明确显示阻塞的工作区与计数）。
  - **OS 任务栏/Dock 未读角标**：严格使用 `global_unread_badge`（底层复用 `native_shell::max_window_unread_count`，同一 `(workspace_key, session_id)` 去重，**多窗口取 max 不求和**），同步推送原生壳角标 API。
  - **隐藏态降频与崩溃恢复**：窗口隐藏/最小化/入托盘时调用 `set_window_hidden(window_id, true)` → `RenderCadence::Paused`，暂停动画与高频轮询但保留 `(log_epoch, last_seq)` 水位，恢复可见时若 `needs_flush` 则合并刷一帧；内核崩溃重拉接通 `KernelRecoveryPolicy`（`1s -> 2s -> 4s -> 8s -> 16s -> max 30s`，5 分钟内最多 5 次滑窗熔断）。

### 9.2 10 语种长尾 i18n 收口（`i18n.rs` / `i18n_extra_locales.rs` / `topbar.rs` / `modals.rs`）

- **现状**：基线扫描显示 [`apps/nibi-desktop-gpui/src/app/render/topbar.rs`](../../apps/nibi-desktop-gpui/src/app/render/topbar.rs)（含注释共 41 行含汉字）与 [`apps/nibi-desktop-gpui/src/app/render/modals.rs`](../../apps/nibi-desktop-gpui/src/app/render/modals.rs)（含注释共 333 行含汉字）仍有若干硬编码 UI 中文文案（如顶栏 `会话 ⋯` 菜单项「压缩上下文」「重试」「编辑上一条」「分叉到 worktree」「重命名」「删除」及模态框「确认永久删除」「重新预检」等）。
- **规则**：
  - 将 `topbar.rs` 与 `modals.rs` 中全部用户可见硬编码字面量迁入 `self.tr(...)`（键名遵循现有 `topbar.*` / `modal.*` / `common.*` 命名规范）。
  - 覆盖全部 10 语种 `Locale::ALL`：`zh-CN`、`en-US`、`ja-JP`、`ko-KR`、`es-ES`、`pt-BR`、`ru-RU`、`id-ID`、`hi-IN`、`tr-TR`（主目录 `i18n.rs` + 8 个扩展语种懒加载 `i18n_extra_locales.rs`）。
  - 保持占位符集合严格一致，既有回退链为目标语种 → `en-US` → 键名本身；补齐单测校验 10 语种零缺失关键键与占位符一致。

### 9.3 Windows ConPTY 冷启动测试同步（`terminal.rs`）

- **根因**：Windows CI runner 运行 `pwsh.exe` 7.6.11 时，ConPTY 冷启动阶段在 PSReadLine 进入交互式读取循环前会发出 `\x1b[6n`（DSR 光标位置查询）与 `\x1b[?9001h`（Win32 输入模式），导致紧随 `spawn` 的 `echo NIBI_PTY_TEST\r` 被吞没或延迟，造成 `pty_service_spawns_writes_resizes_exits_and_lists_by_cwd`（[`terminal.rs:1877-1934`](../../apps/nibi-desktop-gpui/src/terminal.rs#L1877-L1934)）偶发超时。
- **规则**：
  - 在测试中以中文注释记录上述根因。
  - 增加冷启动就绪排空阶段：先排空初始输出并即时应答 `\x1b[6n` → `\x1b[1;1R`（上限 3s，或收到首块输出后静默 250ms 视为就绪）。
  - 再写入 `echo NIBI_PTY_TEST\r`，在 25s 总预算内持续应答 `\x1b[6n`，若每 3s 仍未见 `NIBI_PTY_TEST` 则重发一次。
  - 退出检测预算放宽至 20s，并按需周期性重发 `exit\r`（同时继续应答 DSR）。

### 9.4 验收场景

1. 新增/切换/关闭本地与同名远端标签，两者保持独立；模拟 worktree 创建中触发退出被 `QuitBarrier::Blocked` 拦下，完成后放行。
2. 两个窗口订阅同一 `(workspace_key, session_id)`（未读 5）与另一会话（未读 3）：OS 角标经 max 去重显示正确值而不重复叠加。
3. 切换 `en-US`、`ja-JP`、`ko-KR` 等 10 语种后，`topbar.rs` 与 `modals.rs` 核心菜单与删除确认弹窗无残留硬编码中文；i18n 一致性测试全绿。
4. `terminal::` 测试在 Linux 与 Windows CI 连续通过，无冷启动竞态超时。

---

## 10. 波次排期、验证门禁与未执行边界

### 10.1 波次切分

| 波次        | 涵盖闭环域                                                                                                                                                          | 主要文件面                                                                                                                                   |
| ----------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- |
| **Wave 5A** | 本规格（§1–§10）+ 域 3（`http.rs`/`ws_client.rs`/`updater.rs`/`preinstalled_tools.rs`）+ 域 8 ConPTY 测试（`terminal.rs`）+ `KernelClient::call_rpc`                | `docs/desktop/*`、`apps/nibi-desktop-gpui/{Cargo.toml,Cargo.lock}`、`src/{http,ws_client,updater,preinstalled_tools,terminal,kernel,lib}.rs` |
| **Wave 5B** | 域 1（`dwf_sidecar.rs`）+ 域 2（`plugin_runtime.rs`→`RustPluginHost`）+ 域 4（`serve/kernel_bridge.rs`、`--daemon-worker`、`web_assets.rs`）+ 域 6（`RelayWsPump`） | `src/{dwf_sidecar,plugin_runtime,relay_v2}.rs`、`kernel/crates/cli/src/serve/*`                                                              |
| **Wave 5C** | 域 5（远程传输切换）+ 域 7（`BotReverseBridge`/`TopicResourceStore`/`AutomationScheduler`）+ 域 8（`workspace_tabs` UI/屏障/角标、10 语种 i18n）                    | `src/{host/mod,remote_workspace,reverse,bots,automation_scheduler}.rs`、`src/app/*`、`src/i18n*.rs`                                          |

### 10.2 必过验证门禁

- `rg 'Command::new\("curl"\)' apps/nibi-desktop-gpui/src` → 0 匹配。
- `git diff apps/nibi-desktop-gpui/Cargo.lock` → 0 新增 `[[package]]`。
- `apps/nibi-desktop-gpui`：`cargo fmt --check`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked`、`cargo build --locked`。
- `kernel`：`cargo clippy`（遵守 `kernel/clippy.toml` §4）及 `nibi-kernel-cli` `serve::` / `dwf_rust_engine::` 测试全绿。
- 仓库门禁：`node scripts/check-public-repo.mjs`、`node --test scripts/gpui-desktop/package.test.mjs`、`git diff --check`。
- 静态审查：文档零十六进制色值与零凭据字面量；`web_assets.rs` 零 `innerHTML`；所有 Mermaid 标签括号正确加引号。
- **零 Node 总声明条件**：在完全移除 `node` 二进制的干净容器/VM 中，验证 `nibi-desktop-gpui` + `nibi-rs` + `nibi-rs serve` 完成 DWF、纯 Rust 插件、HTTP/WS、Relay V2、Remote Workspace、Bot 投递与 Web UI 核心冒烟。

### 10.3 需持续如实标注的外部边界

- 真实物理窗口人工点验（Windows / macOS / Linux）。
- 外部真实 Bot 平台（飞书/Telegram/企微）、外部 Relay 服务与生产 CDN 在线联调。
- macOS 安装包产物延期（见迁移计划 §0）。
- Windows Authenticode 代码签名证书购买与真签验证。
