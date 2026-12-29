## 核心原则

- 新增或修改行为前，先更新对应 spec；目录不存在时按需创建。先明确产品规则、状态所有者、接口和验收场景，再实现代码。
- 以当前检出的源码、`package.json` 和架构策略为准。说明中只保留当前仓库提供的功能、命令和文件；删除功能时同步清理指令和技能中的引用。
- 定位问题时，未明确要求修改代码就先调查原因。结合源码、日志和运行时证据，区分已确认原因与待验证假设。
- 保留与任务无关的本地改动，不自行恢复已移除的模块或内部依赖。

## 命令与仓库结构

开工前运行 `node scripts/check-workspace-freshness.mjs` 检查基线。Node 版本以 `mise.toml` 为准。

以下命令从仓库根目录执行：

| 用途             | 命令                                                                                                                           |
| ---------------- | ------------------------------------------------------------------------------------------------------------------------------ |
| 类型检查         | `pnpm typecheck`                                                                                                               |
| Lint             | `pnpm lint` / `pnpm lint:fix`                                                                                                  |
| 格式检查         | `pnpm fmt:check`                                                                                                               |
| 桌面开发         | `pnpm dev:desktop`                                                                                                             |
| Web 开发         | `pnpm dev:web`                                                                                                                 |
| 提交前检查       | `pnpm verify:pre-push`（完整门禁清单见 `docs/testing/pre-push-hook.md`，含 lint/架构/格式与受影响单测）                        |
| 架构检查         | `pnpm architecture:check --changed`                                                                                            |
| 模块阅读包       | `pnpm architecture:context <module-id>`                                                                                        |
| 未使用依赖与导出 | `pnpm knip`                                                                                                                    |
| 导出引用查询     | `pnpm dep:refs --list-exports <file>`                                                                                          |
| 公开仓与门禁检查 | `pnpm check:public-repo`、`pnpm check:a11y`、`pnpm check:i18n-keys`、`pnpm check:dual-kernel-parity`、`pnpm test:architecture` |

affected 使用 Vitest 官方选择，只运行选中的根 UT；选中整个套件时脚本按「影响面裁剪失效」拒绝放行（exit 1）：先跑 `pnpm test:unit`，确认通过后再带 `NIBI_AFFECTED_UT_ACK=full` 重跑；不会静默跳过。affected 不替代 CLI 测试或桌面 E2E。全量 Vitest 入口是 `pnpm test:unit`（`pnpm test` 是旧的 `node --test` 收集入口，CI/pre-push 不使用）；全量测试仅在用户明确要求时调用。范围与输出合同见 [pre-push 说明](docs/testing/pre-push-hook.md)。

测试入口以目标包当前的 `package.json` 和实际测试文件为准，不假定存在统一的单测或 E2E 命令。

- `packages/desktop`：Electron main、host、renderer。
- `packages/web`、`packages/server`：Web 客户端与服务端。
- `packages/ui`：共享 React 组件、hooks 与 Zustand store。
- `packages/services`：业务服务；`packages/rpc`：RPC 框架。
- `packages/shared`：共享协议与类型；`packages/client`：Agent 客户端 SDK。
- `packages/computer-use`：Computer Use 运行时（`@nibi/cua`）；`packages/nibi-server-cli`：远端与服务端 CLI（`@nibi/server-cli`）。
- `apps/nibi-cli`：内部 Node agent 运行时（`nibi.cjs`，供 DWF sidecar/插件宿主/node_repl/远端；公开 CLI/TUI 是 Rust 内核）。
- `CONTEXT.md`：插件商店领域词汇；修改相关 UI 前阅读。
- `DESIGN.md`：UI 设计规范；修改 UI 前阅读。

## 桌面端与 GPUI 原生壳

- 旧 Electron/React 壳保持稳定，不再堆新功能；新桌面功能只落地 `apps/nibi-desktop-gpui/`（GPUI + gpui-kit 原生壳，`feat/gpui-desktop` 分支）。
- GPUI 原生壳已于 2026-12-28 完成 W0、W1-01～W1-12、W2-01～W2-12、Folio Desk 渐进式披露大改版（`src/app/render/*` 八模块拆分）、Phase 3 零 Node Rust 化（W3-01～W3-08a/b/c）与 Plan A 数据面闭环（`reqwest`/`rustls` 纯 Rust HTTP/流式下载与 RFC 6455 `ws_client.rs`、零 `Command::new("curl")`、`RustWorkflowEngine` 默认化、`PluginRuntimeHost` 直连 `RustPluginHost`、`nibi-rs serve` `kernel_bridge` 与 `--daemon` `CrashBudget` 监督父子进程、远程传输实时切换、Relay V2 `RelayWsPump` 与 `relay_kernel_slot` 动态重绑定、Bot `ReverseRouter`/`AutomationScheduler` 终态投递、多工作区标签条/`QuitBarrier`/`global_unread_badge`、10 语种 920 键收口与 Windows ConPTY 测试同步），并于 2026-12-29 落地 Phase 4 发布合规、自包含零 Node 化与云端全栈验收门禁：`apps/nibi-desktop-gpui/assets/icon.{ico,png}` 资产自包含、Linux `deb`/`rpm`/`pacman` 零 `curl` 依赖、`scripts/gpui-desktop/compliance.mjs`（CycloneDX 1.5 SBOM、顶层与内核统一 `LICENSE`/`THIRD-PARTY-NOTICES.txt`、fail-closed 零 Node 暂存门禁、三层发布说明与哈希一致性校验）、Windows 两段式签验钩子、纯 Rust `nibi-rs serve` Source Server 独立打包器（`scripts/gpui-desktop/package-source-server.mjs`）、纯 Rust 原生 CUA Broker（`src/cua_native_broker.rs`，`NIBI_CUA_NATIVE_RUST_BROKER=1`）、100% 活跃 V4 前向协议封装（`src/kernel.rs`）+ `H01` Window Host 门面（`src/host/mod.rs`）+ `H05` AppControl 幂等 `retryOf`/TTL/零泄漏取消收口（`src/app_control.rs`）、云端 CI `tests/real_kernel_e2e.rs`（覆盖 7 项非安装包 QA 域，含真实 `nibi-rs` 与 `nibi-rs serve`）与 `W4-03` 安装包 E2E（`scripts/gpui-desktop/verify-installer-e2e.mjs`），以及 `W4-06`/`W4-07` 并行灰度回滚与旧壳退役门禁规格 `docs/desktop/gpui-phase4-default-switchover.md` 和本地交接指南 `docs/desktop/gpui-local-handoff.md`。剩余边界：遗留 `packages/*` 与 `apps/nibi-cli`（`W4-07` 全部门禁签核退役前保留作回滚/对拍基线）、`node_repl`、WebView2 DOM 注入 JS、`nibi-rs serve` 内嵌 HTML/CSS/JS Web UI（刻意零 Node、非 WASM）、真实物理窗口人工点验、外部真实 Bot/Relay/CDN 在线联调、真机交互式安装向导与在线更新重启联调、macOS 安装包延期、Windows Authenticode 证书购买（`W4-04` 证书侧）、并行灰度发布（`W4-06`）与旧壳退役执行（`W4-07`），详见 `apps/nibi-desktop-gpui/README.md`、`docs/desktop/gpui-phase4-release-compliance.md`、`docs/desktop/gpui-phase4-default-switchover.md`、`docs/desktop/gpui-local-handoff.md` 与 `docs/desktop/gpui-desktop-migration-plan.md`。
- 桌面本地内核唯一且只走 Rust `nibi-rs`（缺失时 fail-closed），默认使用内置纯 Rust `RustWorkflowEngine`（W3-08a；仅显式设置 `NIBI_DWF_ENGINE_CMD` 或 `NIBI_DWF_LEGACY_NODE_SIDECAR` 时启用遗留 JS/TS 工作流 sidecar）、纯 Rust 原生 CUA Broker（`NIBI_CUA_NATIVE_RUST_BROKER=1`，`src/cua_native_broker.rs`），并提供 `nibi-rs serve` 零 Node 网关/Folio Desk Web UI（W3-02/W3-08c，附独立纯 Rust Source Server 打包脚本 `scripts/gpui-desktop/package-source-server.mjs`）及直连 `RustPluginHost` 的插件能力沙箱（W3-08b）。`nibi.cjs` 仅保留给显式遗留兼容与 `node_repl`；`@nibi/cua` 参考与既有 `packages/computer-use/` 在 `W4-07` 退役前保留。

## 实现与验证

- 代码改动遵循 `docs/architecture/architecture-governance.md`，先运行架构检查，再读取目标模块的受控上下文。
- 避免重复状态和多条写入路径。明确唯一所有者、接口、依赖方向、事件顺序与幂等边界，不能用超时掩盖同步问题。
- 有行为改动时先补充对应测试；交互改动需要 E2E 场景。检查测试与实现是否一致，并实际执行可用的验证。未执行或环境受限时如实说明。
- 修复 bug 时用中文注释说明原因和修复依据。发现设计缺陷时先与用户对齐，不不断增加兜底分支。
- PR 描述须说明背景、设计意图与修改前后行为；包含 bugfix 时逐项说明触发场景、根因证据、修复机制及回归验证，并尽量关联已有工单链接。未确认的根因或引入提交如实标注，不根据模块或时间接近推断归因。
- 涉及状态、时序、远端或异步同步的方案，用图展示所有者及事件顺序。
- 必须执行 `pnpm typecheck` 和 `pnpm lint`，报告真实结果，不将已有失败写成通过。
- **不要在 DEV 客户端运行时重建 `packages/desktop/out`**（`pnpm build:no-runtime-assets`、`bundle:desktop`，
  或为 pre-push 产物门禁做的打包构建）。DEV 主进程直接跑 `out/host/**` 并按需懒加载 chunk，产物被整份
  重写后旧进程会报 `Cannot find module ...out/host/chunk-*.js`；打包版是 asar 一致快照，不受影响。
  确实需要重建时：先关 DEV 客户端再构建，或构建后立刻重启 DEV。
- 使用异步文件和网络 IO；跨包导入使用公开入口，遵守现有路径别名。
- 禁止 UI 直接调用 Repo、Service 引用 Runtime 具体实现、跨域导入实现细节及循环依赖。

## UI 与平台边界

- 遵守 `DESIGN.md`，复用已有组件，兼顾桌面与手机 Web 的布局、交互、主题和国际化。
- 组件通过 `packages/ui/src/hooks/` 访问服务；平台操作通过 `IPlatformService`（`packages/shared/src/platform.ts`），不直接调用 `window.nibi`。
- 通过依赖注入处理 Desktop、Web、本地和远程环境的差异，并兼顾 Windows、macOS 和 Linux。
- Zustand 状态位于 `packages/ui/src/store/`。广播同步的主题、语言等字段需要防止回环；UI 局部状态不应被误当作服务端事实。
- hooks 中含 JSX 的文件使用 `.tsx`。

## 进程、协议与远程控制

- Desktop app 通过 stdio 与 Agent 通信。协议改动同步更新 `packages/shared/src/nibi-protocol/index.ts`，提供严格类型与运行时校验。
- Main 负责窗口、原生操作、进程调度和消息转发，不承载 task/session 业务状态。
- 每个窗口使用一个 window-scoped Local Host；本地 workspace 共享该 Host。远程 workspace 由窗口内的连接注册表管理，不另建 Desktop Remote Host。
- 手机远控连接桌面已有 Host attachment，复用会话运行时；不为手机另起 Agent、Local Host 或远程会话。
- Desktop 的 `desktop-continuous` 实时链路与手机的 `web-remote-replayable` 恢复链路必须明确区分。修改 stream、snapshot、queue 或重连时，同时验证两种语义。
- 外部 relay 与 Main 只做鉴权、配对、心跳、转发及 attachment 调度，不保存任务队列、快照等业务状态。
- 已接受的 busy/running 输入由 CLI/runtime `CommandInbox` 串行 admission；Renderer 只保留未提交草稿与 pending optimistic overlay，Host owner/lease 负责路由。
- 保留 owner/lease、跨 Host 路由和 stale run 防护，不能仅根据单一路径删除边界判断。

## Workspace Identity

- `workspaceIdentity` 用于身份隔离，`workspacePath` 用于文件操作、命令 cwd、Git 和路径展示。
- 身份 key 统一为 `workspaceIdentity?.trim() || workspacePath`，适用于去重、绑定、缓存、队列、持久化和请求关联。
- 远程链路贯穿传递 `workspaceIdentity` 与 `remoteSessionId`，不得仅按路径匹配。
- 新接口保留本地路径 fallback；远程 identity 复用现有构造和解析工具，不在业务代码中手写格式。

## 日志

- UI 使用 `packages/ui/src/logger.ts`，不直接使用 `console.log` 或 `window.nibi?.log`。
- Agent/session/runtime 相关服务日志使用 `createServiceLogger(scope)`（`packages/services/src/logger/serviceLogger.ts`）。
- `debug` 用于协议原始数据、流式 chunk 和逐条工具更新等高频诊断，生产环境不落盘。
- `info` 用于进程和会话生命周期、权限结果、一次性初始化等生产可用事件。
- `warn` 用于可恢复异常；`error` 用于崩溃、握手失败、鉴权丢失等不可恢复错误。
- 不在日志、示例或提交中写入凭据、真实用户数据和内部服务地址。
