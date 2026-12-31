## 核心原则

- 新增或修改行为前，先更新对应 spec；目录不存在时按需创建。先明确产品规则、状态所有者、接口和验收场景，再实现代码。
- 以当前检出的源码、根目录 `VERSION`、各独立 Cargo workspace 的 `Cargo.toml` / `rust-toolchain.toml` 与 GitHub Actions 工作流为准。说明中只保留当前仓库提供的功能、命令和文件；删除功能时同步清理指令和文档中的引用。
- 定位问题时，未明确要求修改代码就先调查原因。结合源码、日志和运行时证据，区分已确认原因与待验证假设。
- 保留与任务无关的本地改动，严禁恢复已退役的 Electron 壳或任何 Node.js 桌面后端模块（`apps/nibi-cli/`、`packages/server/`、`packages/provider-node/`、`packages/desktop/src/{main,host,scheduler,preload}/` 等）。

## 仓库结构与 Route B 工具链

本仓库采用 **Route B 架构**：白名单化的编译期纯前端工作区（`packages/*`）经 Vite 构建为静态资源并内嵌进纯 Rust `tao` + `wry`（Windows WebView2 / Linux `webkit2gtk-4.1`）桌面宿主 `apps/nibi-desktop-gpui/`，分发二进制**零 Electron、零 Node.js 运行时**。仓内包含三个独立隔离的 Cargo workspace，**切勿混用 Rust 工具链**，执行 `cargo` 前先进入对应子目录：

| 路径 | 职责 | 固定工具链 |
| --- | --- | --- |
| `packages/*`（白名单） | 编译期纯浏览器前端工作区：`packages/ui`、`packages/client`、`packages/rpc`、`packages/shared`、`packages/provider`、`packages/design-runtime`、`packages/model-option-map`、`packages/services`（纯浏览器子集，禁 `src/node.ts`）、`packages/desktop`（仅渲染器与共享契约子集，输出 `packages/desktop/out/renderer/`） | Node 24 + `pnpm@10.33.2`（仅编译与单测期） |
| `apps/nibi-desktop-gpui/` | 纯 Rust `tao` + `wry`（WebView2 / webkit2gtk-4.1）桌面宿主，编译期内嵌 `packages/desktop/out/renderer/` 静态资源，承载本地 RPC 桥、纯 Rust CUA Native Broker、内嵌浏览器、零 Node 插件宿主、更新器与打包模板 | Rust `1.100.0` |
| `kernel/` | 纯 Rust `nibi-rs` 内核（CLI / TUI / `app-server --stdio` / `serve` 零 Node 网关与内嵌 Folio Desk Web UI / `__internal-host-mcp` 内置 CUA+Browser MCP 桥 / `RustWorkflowEngine`） | Rust `1.95.0` |
| `tools/nibi-xtask/` | 零外部依赖纯 `std` 构建、打包（NSIS / 零 FUSE `.AppImage` / `.deb` / `.rpm` / `.pkg.tar.zst` / Source Server）、CycloneDX 1.5 SBOM、合规门禁、安装 E2E、公开仓策略检查与发版状态 CLI | Rust `1.100.0` |
| `VERSION` | 仓库唯一产品版本号来源（当前 `4.3.0`） | — |
| `scripts/rust-cli/npm/` | 零依赖 npm OIDC 启动器打包模板（仅供 `@nibi-studio/cli` 全球 CLI 分发） | npm OIDC 发布专用 |

- `CONTEXT.md`：插件商店领域词汇；修改相关 UI 前阅读。
- `DESIGN.md`：UI 设计规范；修改 UI 前阅读。

## 常用验证与工程命令

```bash
# 1. 纯前端类型检查、单元测试与 Vite 静态产物构建（构建期，输出 packages/desktop/out/renderer/）
pnpm install --frozen-lockfile
pnpm run typecheck:renderer
pnpm run test:frontend
pnpm run build:renderer

# 2. 公开仓策略、Route B 白名单/禁令、私有仓名/退役域名拦截、Action SHA 与 CHANGELOG 节奏门禁（Rust 1.100.0）
cd tools/nibi-xtask
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo run --locked -- check-policy

# 3. 内核检查（Rust 1.95.0）
cd ../../kernel
cargo check --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked -p nibi-kernel-cli

# 4. 纯 Rust 桌面宿主检查与契约测试（Rust 1.100.0，需先执行 build:renderer）
cd ../apps/nibi-desktop-gpui
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked

# 5. 完整桌面与纯 Rust Source Server 打包 / 合规 / 安装 E2E（Rust 1.100.0）
cd ../../tools/nibi-xtask
cargo run --locked --release -- package-desktop --os linux --arch x64
cargo run --locked --release -- verify-compliance --os linux --arch x64 --dist ../../apps/nibi-desktop-gpui/dist --stage ../../apps/nibi-desktop-gpui/dist/stage-linux-x64 --smoke-kernel
cargo run --locked --release -- package-server --target linux-x64 --kernel ../../kernel/target/release/nibi-rs --out ../../dist-server --smoke
cargo run --locked --release -- verify-installer-e2e --os linux --dist ../../apps/nibi-desktop-gpui/dist --dpkg-e2e

# 6. @nibi-studio/cli npm OIDC 启动器自测（<1s）
node --test scripts/rust-cli/npm/package.test.mjs scripts/rust-cli/npm/meta-package.test.mjs
```

## 桌面端与内核能力边界

- **纯 Rust 宿主 + 零 Electron / 零 Node 运行时默认**：
  - 桌面界面由白名单化的 `packages/*` 在构建期经 Vite 编译为静态 HTML/CSS/JS 资源，内嵌进纯 Rust `tao` + `wry`（Windows WebView2 / Linux `webkit2gtk-4.1`）桌面二进制；运行时通过本机回环 WebSocket JSON-RPC 2.0 桥对接纯 Rust 桌面服务，绝不携带 Electron、`.asar`、Node.js 或 `.cjs` 宿主。
  - 桌面本地内核唯一且只走 Rust `nibi-rs`（缺失时 fail-closed），内置 `RustWorkflowEngine`（默认零 Node，仅显式设置 `NIBI_DWF_ENGINE_CMD` 时才允许外部 sidecar）。
  - 扩展宿主 `PluginRuntimeHost` 默认直连纯 Rust `RustPluginHost`，禁用自动回退 `PATH` 上的 `node`（仅当显式传入 `options.node_binary` 或 `NIBI_PLUGIN_LEGACY_NODE_HOST=1` 时才允许遗留 Node 扩展宿主）；无内置默认远端插件市场 URL，内置免费技能离线可用并支持自定义 GitHub/HTTPS/本地插件源。
  - CUA 与浏览器内置 MCP 工具由内核 `nibi-rs __internal-host-mcp`（纯 Rust stdio JSON-RPC 2.0 桥接）直接对接桌面宿主进程内启动的 `NativeCuaBrokerServer`（`NIBI_CUA_NATIVE_RUST_BROKER=1`，回环 TCP NDJSON + 常量时间 `pluginAuthority`）与 `BrowserBroker`（`nibi_kernel_net::local`），零 Node.js 依赖。
  - 远端工作区网关由纯 Rust `nibi-rs serve` 提供（HTTP/1.1 + RFC 6455 WebSocket + `CrashBudget` `--daemon` 监督 + 内嵌零 Node Folio Desk Web/Mobile SPA），并由 `nibi-xtask package-server` + `source-server-release.yml` 产出多架构 `nibi-server-{linux-x64,linux-arm64}.tar.gz` 与 `source-server-release.json`。
  - Linux 桌面分发由 `nibi-xtask package-desktop` 直接产出零 FUSE 纯 Rust `.AppImage`（内嵌编译期自检 SHA-256 启动器）、`.deb`、`.rpm`、`.pkg.tar.zst`（全部零 `curl`、零 Node、零 Electron）；Windows 产出 NSIS 安装包与两段式签验钩子（开源默认 unsigned beta，附 `SHA256SUMS.txt`）。
- **内核 `kernel/clippy.toml` 硬约束**：在 `kernel/` 内修改代码前必须先读 `kernel/clippy.toml` 与 `kernel/Cargo.toml`——workspace 级 `deny` 禁止 `unwrap()`、`expect()`、`unsafe`、`println!`/`eprintln!`、直接 `std::env::var*`、`std::fs::*`、`Path::exists/is_file/is_dir/metadata`、`SystemTime::now`、`Uuid::new_v4` 与直接 `std::net`/`tokio::net`（网络统一走 `nibi_kernel_net::{tcp,local}`，文件走 `nibi_kernel_fs`，时间走 `Clock`，随机走 `nibi_kernel_base::random`，环境变量通过 `EnvSnapshot` 传入）。
- **剩余边界**：构建期白名单纯前端 `packages/*`、WebView DOM 注入脚本（`apps/nibi-desktop-gpui/assets/{design_runtime,browser_bridge}.js`）、`nibi-rs serve` 内嵌零 Node HTML/CSS/JS Web UI、`scripts/rust-cli/npm/`（`@nibi-studio/cli` npm 入口启动器）、物理窗口人工点验、外部真实 Bot/Relay/CDN 在线联调、macOS 平台延期与 Windows 商业代码签名证书取消；详见 `apps/nibi-desktop-gpui/README.md`、`docs/desktop/gpui-phase4-release-compliance.md`、`docs/desktop/gpui-phase4-default-switchover.md`、`docs/desktop/gpui-local-handoff.md` 与 `docs/desktop/gpui-desktop-migration-plan.md`。

## 实现、状态所有权与验证

- 避免重复状态和多条写入路径。明确唯一所有者、接口、依赖方向、事件顺序与幂等边界，不能用超时掩盖同步问题。
- 有行为改动时先补充对应单元测试或集成测试（如 `apps/nibi-desktop-gpui/tests/{fake_kernel_contract,real_kernel_e2e}.rs`）；检查测试与实现是否一致，并报告真实执行结果（本地资源受限时可依托 GitHub Actions CI 验证并如实标注）。
- 修复 bug 时用中文注释说明原因和修复依据。发现设计缺陷时先与用户对齐，不不断增加兜底分支。
- PR 描述须说明背景、设计意图与修改前后行为；包含 bugfix 时逐项说明触发场景、根因证据、修复机制及回归验证，并尽量关联已有工单链接。未确认的根因或引入提交如实标注。
- 涉及状态、时序、远端或异步同步的方案，用图展示所有者及事件顺序。
- 严格遵守 `nibi-xtask check-policy` 公开仓规则：仅允许 Route B 白名单内的编译期纯前端路径与依赖（严禁 Electron / Node 后端包与源码），严禁泄露退役中心化域名、私有仓库名称、真实密钥、内部 IP 或本机绝对路径，GitHub Actions `uses:` 全量钉死 40 位 commit SHA 且禁止 `secrets.*` / `self-hosted` / `pull_request_target` / `write-all`。

## 进程、协议与远程控制

- GPUI 桌面端通过 stdio NDJSON V4 协议与 `nibi-rs app-server --stdio --surface desktop` 通信；内核持有会话正文、turn、队列、交互、Projection 与 usage 的权威状态，桌面 Host 不复制权威业务状态。
- 每个窗口使用窗口级 Host 服务与 `WorkspaceTabRegistry`；远程 workspace 由连接注册表按 `workspaceIdentity` 隔离管理，不与本地同路径会话混用。
- 手机远控（Relay V2 `/api/v1/remote/ws2`）复用桌面会话运行时；Desktop 的 `desktop-continuous` 实时链路与手机的 `web-remote-replayable` 恢复链路必须明确区分并做好工作区动态重绑定隔离。
- 所有 `v4/command` 须携带 `commandId`/`clientId` 与乐观并发字段（`baseRevision`/`baseLogEpoch`）；内核所有反向请求须由 `src/reverse.rs` 统一应答或显式拒绝，取消/超时路径不得泄漏 pending map、锁或子进程。

## Workspace Identity

- `workspaceIdentity` 用于身份隔离，`workspacePath` 用于文件操作、命令 cwd、Git 和路径展示。
- 身份 key 统一为 `workspaceIdentity?.trim() || workspacePath`，适用于去重、绑定、缓存、队列、持久化和请求关联。
- 远程链路贯穿传递 `workspaceIdentity` 与 `remoteSessionId`，不得仅按路径匹配；复用既有构造与解析函数，不在业务代码中手写格式。

## 日志与安全

- `src/logging.rs` 统一落盘 `<config_dir>/logs/YYYY-MM-DD.log`（14 天保留）并执行凭据、Bearer、PEM、连接串与用户目录脱敏；`nibi-rs` 侧使用 `tracing` 与 `nibi_kernel_base::redact::redact_secrets`。
- `debug` 用于协议原始数据、流式 chunk 等高频诊断；`info` 用于生命周期、权限与初始化；`warn` 用于可恢复异常；`error` 用于崩溃、握手失败、鉴权丢失等不可恢复错误。
- 严禁在日志、示例、文档或提交中写入凭据、真实用户数据、内部服务地址或本机绝对路径。
