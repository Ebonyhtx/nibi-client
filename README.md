# NIBI

<div align="center">
  <img src="public/logo/icons/1024x1024.png" alt="NIBI" width="120" height="120" />

  <p><strong>把长时间、高密度的开发工作，收进一个窗口。</strong></p>

  <p>
    <a href="README.en.md">English</a> ·
    <a href="docs/README.md">文档</a> ·
    <a href="CHANGELOG.md">更新日志</a> ·
    <a href="docs/release-process.md">发版流程</a>
  </p>
</div>

NIBI 是一个面向真实开发工作的 100% 纯 Rust AI 工作台。原生 GPUI 桌面端与 `nibi-rs` 内核直接协同，将对话、终端、文件、Git、插件、远程工作区和手机远控收进同一个低开销上下文，不需要在多个窗口或重型浏览器运行时之间反复搬运状态。

它适合长时间运行的编码任务，也适合需要同时处理多个项目、多个会话和多台机器的开发者。

## 下载与安装

- 官方下载：<https://nibistudio.cn>
- Windows：NSIS 安装包（纯 Rust 随包内核，零 Node.js 运行时）
- Linux：零 FUSE 纯 Rust AppImage、`.deb`、`.rpm`、`.pkg.tar.zst`（零 `curl`、零 Node.js 依赖）
- 命令行工具（Linux / macOS / Windows）：`npm install -g @nibi-studio/cli`（分发纯 Rust `nibi-rs` 预编译二进制）
- Android npm 平台包自 4.1.1 起停止发布（NIBI-GO 自建内核）。

版本变更见 [CHANGELOG.md](CHANGELOG.md)，历史版本见 [GitHub Releases](https://github.com/Ebonyhtx/nibi-client/releases)。

## 为什么是 NIBI

- **从对话直接进入工作**：读取文件、运行命令、查看 diff、预览产物，不必把结果复制到另一个工具里继续。
- **长时间会话不散**：任务、队列、子代理、后台执行、自动化调度和恢复都在同一个工作区里管理。
- **本地与远程同一套体验**：本地项目、SSH、WSL、Docker 和纯 Rust `nibi-rs serve` 远端工作区共享同一套会话与权限语义。
- **离开电脑也能继续**：手机扫码通过 Relay V2 连接桌面会话，查看进度、回复问题和处理等待中的任务。
- **按你的方式扩展**：纯 Rust 插件沙箱、内置 Host MCP 桥（`nibi-rs __internal-host-mcp`）、技能、Hook 和纯 Rust 动态工作流引擎（`RustWorkflowEngine`）。
- **全栈纯 Rust 架构**：GPUI 原生桌面壳 + `nibi-rs` 内核 + 零依赖 `tools/nibi-xtask` 构建与发布工具链，零 Electron / 零 Node.js 运行时开销。

## 你可以用它做什么

| 场景           | NIBI 能做什么                                      |
| -------------- | -------------------------------------------------- |
| 写代码与改 bug | 在对话里定位、修改、运行和验证，不用频繁切换上下文 |
| 维护大型代码库 | 多工作区标签、任务与会话并行，保留每一步的线索     |
| 处理长任务     | 队列、子代理、后台执行、定时自动化、恢复与通知     |
| 远程开发       | SSH、WSL、Docker 与纯 Rust `nibi-rs serve` 统一接入 |
| 随时接续       | 手机远控查看任务、回复问题和处理等待中的操作       |
| 扩展工作流     | 插件、MCP、技能、Hook、CUA 原生操控与动态工作流    |

## 产品原则

- **本地优先**：项目、会话和配置默认留在你的设备上；远程连接是明确动作。
- **结果要能被检查**：工具调用、文件变更和执行结果都可回看，不把“模型说完成了”当成完成。
- **能力有边界**：不可用的能力会明确说明，不伪造成功，也不偷偷换一条路径继续。
- **可恢复**：长任务、会话和子代理有恢复路径，不要求你从头再来。

## 仓库结构（100% 纯 Rust）

| 目录 / 文件 | 说明 | 工具链 |
| --- | --- | --- |
| `apps/nibi-desktop-gpui/` | GPUI + gpui-kit 原生桌面端（含纯 Rust CUA Broker、内嵌 WebView2 浏览器、零 Node 插件宿主） | Rust `1.100.0` |
| `kernel/` | 纯 Rust `nibi-rs` 内核（CLI / TUI / `app-server` / `serve` 零 Node 网关与 Web UI / `__internal-host-mcp` 内置 MCP 桥 / `RustWorkflowEngine`） | Rust `1.95.0` |
| `tools/nibi-xtask/` | 零外部依赖纯 `std` 构建、打包（NSIS / `.AppImage` / `.deb` / `.rpm` / `.pkg.tar.zst` / Source Server）、CycloneDX SBOM、合规、安装 E2E 与策略门禁 CLI | Rust `1.100.0` |
| `VERSION` | 仓库唯一产品版本号来源（当前 `4.3.0`） | — |
| `scripts/rust-cli/npm/` | `@nibi-studio/cli` npm OIDC 分发启动器模板与打包脚本 | npm 发布专用 |

> 历史 Electron / TypeScript / Node.js 桌面壳代码已按 `W4-07` 完成退役并归档至 `NIBI-Client-archive`，本公开仓库仅保留纯 Rust 架构及 `@nibi-studio/cli` npm OIDC 启动器。

## 平台

- Windows（x64）与 Linux（x64 / Source Server x64 & arm64）提供桌面与服务端构建。
- macOS 支持源码构建与 CI 校验，安装包发布暂缓。
- 公开源码构建未签名；正式分发以官方发布渠道为准。

## 从源码开始

环境要求：Rustup 与 Git。`kernel/` 固定 Rust `1.95.0`（`kernel/rust-toolchain.toml`），`apps/nibi-desktop-gpui/` 与 `tools/nibi-xtask/` 固定 Rust `1.100.0`。请先进入对应子目录执行 `cargo` 以自动切换工具链。

```bash
# 1. 构建纯 Rust 内核（Rust 1.95.0）
cd kernel
cargo build --locked -p nibi-kernel-cli --bin nibi-rs --release

# 2. 运行 GPUI 原生桌面端（Rust 1.100.0）
cd ../apps/nibi-desktop-gpui
cargo run --release
```

需要独立数据目录时（通过 `NIBI_*` / `ShellPaths` 隔离，见 [docs/desktop/gpui-shell-paths.md](docs/desktop/gpui-shell-paths.md)）：

```bash
NIBI_DATA_BASE_DIR="$HOME/.nibi-dev" cargo run --release
```

常用工程门禁与打包命令（均由纯 Rust `tools/nibi-xtask` 提供，零 Node.js）：

| 命令 | 用途 |
| --- | --- |
| `cd tools/nibi-xtask && cargo run --locked -- check-policy` | 公开仓安全、纯 Rust 洁净度、Action SHA 钉死与 CHANGELOG 节奏门禁 |
| `cd tools/nibi-xtask && cargo run --locked -- package-desktop --os linux --arch x64` | Linux 打包（零 FUSE `.AppImage` / `.deb` / `.rpm` / `.pkg.tar.zst` + SBOM + 合规） |
| `cd tools/nibi-xtask && cargo run --locked -- package-desktop --os windows --arch x64` | Windows NSIS 打包 + SBOM + 零 Node 合规门禁 |
| `cd tools/nibi-xtask && cargo run --locked -- package-server --target linux-x64 --kernel ../../kernel/target/release/nibi-rs --out ../../dist-server --smoke` | 纯 Rust `nibi-rs serve` Source Server 发行包与 manifest 冒烟 |
| `cd tools/nibi-xtask && cargo run --locked -- generate-notices --write ../../THIRD-PARTY-NOTICES.md` | 生成统一纯 Rust 第三方许可声明 |

Linux 从源码编译 GPUI 桌面端前需安装系统开发库：`libxkbcommon-dev libxkbcommon-x11-dev libx11-dev libxcb1-dev libwayland-dev libvulkan-dev libfontconfig1-dev pkg-config`。

详见 [apps/nibi-desktop-gpui/README.md](apps/nibi-desktop-gpui/README.md)、[GPUI 迁移实施计划](docs/desktop/gpui-desktop-migration-plan.md) 与 [本地交接与真机验收指南](docs/desktop/gpui-local-handoff.md)。

## 文档

- [开发文档](docs/README.md)
- [GPUI 桌面端说明](apps/nibi-desktop-gpui/README.md)
- [Phase 4 发布合规与产物门禁](docs/desktop/gpui-phase4-release-compliance.md)
- [发版流程](docs/release-process.md)

## 参与贡献

- 提交前阅读 [CONTRIBUTING.md](CONTRIBUTING.md) 与 [AGENTS.md](AGENTS.md)。
- 安全问题请按 [SECURITY.md](SECURITY.md) 私下报告，不要开公开 issue。
- 行为准则见 [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)。

## 许可证

第一方代码以 [Apache License 2.0](LICENSE) 发布。上游来源、第三方组件与再分发边界见 [LICENSING.md](LICENSING.md)、[NOTICE.md](NOTICE.md) 和 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)；NIBI 名称与标识的使用规则见 [TRADEMARKS.md](TRADEMARKS.md)。
