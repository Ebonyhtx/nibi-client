# NIBI

<div align="center">
  <img src="public/logo/icons/1024x1024.png" alt="NIBI" width="120" height="120" />

  <p><strong>本地优先、纯 Rust 宿主、零 Electron / 零 Node 运行时的开源通用桌面 AI 工作台。</strong></p>

  <p>
    <a href="README.en.md">English</a> ·
    <a href="SELF_HOSTING.md">自托管指南</a> ·
    <a href="ROADMAP.md">路线图</a> ·
    <a href="docs/README.md">文档</a> ·
    <a href="CHANGELOG.md">更新日志</a> ·
    <a href="docs/release-process.md">发版流程</a>
  </p>
</div>

NIBI 是一个独立开源的通用桌面 AI 工作台与智能体客户端。桌面端采用 **Route B 纯 Rust 宿主架构**：基于 `tao` + `wry`（Windows 原生 WebView2 / Linux `webkit2gtk-4.1`）直接内嵌编译期构建的纯前端 Folio Desk UI，并与纯 Rust `nibi-rs` 内核协同工作，将对话、代码编辑与 Diff 审查、终端、文件树、Git、MCP/插件、远程工作区和自建中继手机远控收进同一个低开销本地窗口——零 Electron、零 Node.js 运行时、零中心化官方服务器、零遥测上报、零付费插件锁。

所有模型请求均 100% 直连你自己配置的 API Key、自定义 OpenAI/Anthropic 兼容 Base URL 或本地模型（Ollama / vLLM / llama.cpp 等）。

## 下载与安装

- **开源发行渠道**：[GitHub Releases](https://github.com/Ebonyhtx/nibi-client/releases)（自动更新默认直连 GitHub Releases，并支持通过 `NIBI_UPDATE_FEED_URL` 指定自建镜像源）
- **Windows（x64）**：NSIS 安装包（内置纯 Rust `nibi-rs` 内核，零 Node.js 运行时）
- **Linux（x64）**：零 FUSE 纯 Rust `.AppImage`、`.deb`、`.rpm`、`.pkg.tar.zst`（零 `curl`、零 Node.js 依赖）
- **远端服务端 Source Server（Linux `x64` / `arm64`）**：独立 `nibi-rs serve` 发行归档，见 [SELF_HOSTING.md](SELF_HOSTING.md)
- **命令行工具（Linux `x64`/`arm64` 与 Windows `x64`）**：`npm install -g @nibi-studio/cli`（分发纯 Rust `nibi-rs` 预编译二进制；不再发布 macOS 与 Android 平台包）

版本变更见 [CHANGELOG.md](CHANGELOG.md)。

### 完整性校验（`SHA256SUMS.txt`）与 Windows SmartScreen 说明

作为独立开源项目，NIBI **已取消购买商业 Windows 代码签名证书计划（原 `W4-04` 证书采购项）**。所有公开安装包均由 GitHub Actions 公开工作流构建，并随 Release 一同发布 `SHA256SUMS.txt` 校验清单与 CycloneDX SBOM。下载后强烈建议先核对 SHA-256：

- **Windows（PowerShell）**：
  ```powershell
  Get-FileHash .\NIBI-*-windows-x64-setup.exe -Algorithm SHA256
  # 或使用 certutil：
  certutil -hashfile .\NIBI-*-windows-x64-setup.exe SHA256
  ```
  将输出的哈希值与对应 Release 页 `SHA256SUMS.txt` 中的记录逐字符比对。
- **Linux**：
  ```bash
  sha256sum -c SHA256SUMS.txt --ignore-missing
  ```
- **Windows SmartScreen 提示**：由于安装包未购买商业 EV/OV 代码签名证书，首次运行安装程序时 Windows Defender SmartScreen 可能弹出「Windows 已保护你的电脑 / Windows protected your PC」提示。确认 `SHA256SUMS.txt` 哈希完全一致后，点击 **「更多信息 / More info」→「仍要运行 / Run anyway」** 即可继续安装，或直接按下方指南从源码自行编译。

## 为什么是 NIBI

- **完全去中心化、本地优先**：无强制账号登录、无中心化云端轮询、无默认遥测上报；会话分享默认导出脱敏后的本地单文件 HTML / Markdown，问题反馈默认一键导出脱敏本地诊断包并跳转 GitHub Issues。
- **从对话直接进入工作**：读取文件、运行命令、查看带语法高亮的 Diff、预览产物，不必在多个窗口间来回搬运上下文。
- **长时间会话不散**：任务、队列、子代理、后台执行、定时自动化和中断恢复都在同一个工作区里管理。
- **本地与远程同一套体验**：本地项目、SSH、WSL、Docker 与纯 Rust `nibi-rs serve` 远端工作区共享同一套会话与权限语义。
- **BYO-Relay / 局域网 / Tailscale 手机远控**：零官方中继依赖，支持自建 `wss://` 中继、局域网 `ws://192.168.x.x` 与 Tailscale（`100.x.y.z` / `*.ts.net`）直连，扫码仅携带一次性 CSPRNG 配对票据（不含任何长期密钥）。详见 [SELF_HOSTING.md](SELF_HOSTING.md)。
- **开放且免费的扩展生态**：纯 Rust 插件沙箱、内置 Host MCP 桥（`nibi-rs __internal-host-mcp`）、技能、Hook 与纯 Rust 动态工作流引擎（`RustWorkflowEngine`）；免费内置技能与能力离线开箱即用，不内置中心化远端插件市场 URL，支持用户自由添加自定义 GitHub / HTTPS（`marketplace.json`）或本地目录插件源，并完整保留包 SHA-256 完整性校验、撤销列表与本地权限开关。
- **纯 Rust 宿主 + 编译期静态前端**：`tao` + `wry`（WebView2 / webkit2gtk）纯 Rust 桌面宿主内嵌 Vite 编译期纯前端 Folio Desk UI，搭配 `nibi-rs` 内核与零依赖 `tools/nibi-xtask` 构建发布工具链，分发产物零 Electron、零 Node.js 运行时。

## 你可以用它做什么

| 场景           | NIBI 能做什么                                                     |
| -------------- | ----------------------------------------------------------------- |
| 写代码与改 bug | 在对话里定位、修改、运行和验证，内联查看语法高亮 Diff             |
| 维护大型代码库 | 多工作区标签、多级文件树、Git 变更检查器与任务会话并行            |
| 处理长任务     | 队列、子代理、后台执行、定时自动化、恢复与通知                    |
| 远程与自托管   | SSH、WSL、Docker 与纯 Rust `nibi-rs serve` 统一接入               |
| 随时接续       | 通过自建中继 / 局域网 / Tailscale 扫码连接 NIBI-GO 手机远控       |
| 开放生态扩展   | 免费内置技能、自定义 GitHub/HTTPS/本地插件源、MCP、Hook、CUA 与工作流 |

## 产品原则

- **本地优先、数据自持**：项目、会话和配置默认留在你的设备上；所有远程连接、在线分享与自建端点均为显式自愿配置。
- **结果要能被检查**：工具调用、文件变更和执行结果都可回看，不把“模型说完成了”当成完成。
- **能力有边界**：不可用的能力会明确说明，不伪造成功，也不偷偷换一条路径继续。
- **可恢复**：长任务、会话和子代理有恢复路径，不要求你从头再来。

## 仓库结构（纯 Rust 宿主 + 编译期纯前端）

| 目录 / 文件 | 说明 | 工具链 |
| --- | --- | --- |
| `packages/*` | 编译期纯浏览器前端工作区（白名单化的 `@nibi/ui`、`@nibi/client`、`@nibi/rpc`、`@nibi/shared`、`@nibi/provider`、`@nibi/design-runtime`、`@nibi/model-option-map`、`@nibi/services` 纯浏览器子集、`@nibi/desktop` 纯渲染器子集；仅构建期经 Vite 打包为静态资源，零 Electron / 零 Node 后端） | Node 24 + `pnpm`（仅构建期） |
| `apps/nibi-desktop-gpui/` | 纯 Rust `tao` + `wry`（WebView2 / webkit2gtk-4.1）桌面宿主，编译期内嵌 `packages/desktop/out/renderer/` 静态资源，承载纯 Rust CUA Broker、内嵌浏览器、零 Node 插件宿主与本地 RPC 桥 | Rust `1.100.0` |
| `kernel/` | 纯 Rust `nibi-rs` 内核（CLI / TUI / `app-server` / `serve` 零 Node 网关与 Web UI / `__internal-host-mcp` 内置 MCP 桥 / `RustWorkflowEngine`） | Rust `1.95.0` |
| `tools/nibi-xtask/` | 零外部依赖纯 `std` 构建、打包（NSIS / `.AppImage` / `.deb` / `.rpm` / `.pkg.tar.zst` / Source Server）、CycloneDX SBOM、合规、安装 E2E 与策略门禁 CLI | Rust `1.100.0` |
| `VERSION` | 仓库唯一产品版本号来源（当前 `4.3.0`） | — |
| `scripts/rust-cli/npm/` | `@nibi-studio/cli` npm OIDC 分发启动器模板与打包脚本（`linux-x64` / `linux-arm64` / `win32-x64`） | npm 发布专用 |

> 历史 Electron 与 Node.js 桌面后端代码已彻底移除并由 `nibi-xtask check-policy` 持续阻断；分发二进制中不包含任何 Electron 或 Node.js 运行时。

## 支持平台

- **Windows（x64）**：桌面 NSIS 安装包与 `@nibi-studio/cli` CLI 预编译二进制。
- **Linux（x64 / arm64）**：桌面 `.AppImage` / `.deb` / `.rpm` / `.pkg.tar.zst`（x64）、`nibi-rs serve` Source Server 归档（x64 & arm64）与 `@nibi-studio/cli` CLI 预编译二进制（x64 & arm64）。
- **macOS**：当前开源版聚焦 Windows 与 Linux 平台，CI 矩阵与预编译分发不再包含 macOS/Darwin 构建。

## 从源码开始

环境要求：Rustup、Git，以及构建期纯前端编译所需的 Node.js 24 与 `pnpm`（运行阶段无需 Node.js）。`kernel/` 固定 Rust `1.95.0`（`kernel/rust-toolchain.toml`），`apps/nibi-desktop-gpui/` 与 `tools/nibi-xtask/` 固定 Rust `1.100.0`。请先进入对应子目录执行 `cargo` 以自动切换工具链。

```bash
# 1. 构建纯前端静态产物（构建期一次性输出至 packages/desktop/out/renderer/）
pnpm install --frozen-lockfile
pnpm run build:renderer

# 2. 构建纯 Rust 内核（Rust 1.95.0）
cd kernel
cargo build --locked -p nibi-kernel-cli --bin nibi-rs --release

# 3. 运行纯 Rust 桌面宿主（Rust 1.100.0，编译期内嵌静态前端）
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
| `cd tools/nibi-xtask && cargo run --locked -- check-policy` | 公开仓安全、Route B 纯前端白名单与零 Electron/Node 后端门禁、退役域名与私有仓名拦截、Action SHA 钉死与 CHANGELOG 节奏门禁 |
| `cd tools/nibi-xtask && cargo run --locked -- package-desktop --os linux --arch x64` | Linux 打包（零 FUSE `.AppImage` / `.deb` / `.rpm` / `.pkg.tar.zst` + `SHA256SUMS.txt` + SBOM + 合规） |
| `cd tools/nibi-xtask && cargo run --locked -- package-desktop --os windows --arch x64` | Windows NSIS 打包 + `SHA256SUMS.txt` + SBOM + 零 Node 合规门禁 |
| `cd tools/nibi-xtask && cargo run --locked -- package-server --target linux-x64 --kernel ../../kernel/target/release/nibi-rs --out ../../dist-server --smoke` | 纯 Rust `nibi-rs serve` Source Server 发行包与 manifest 冒烟 |
| `cd tools/nibi-xtask && cargo run --locked -- generate-notices --write ../../THIRD-PARTY-NOTICES.md` | 生成统一纯 Rust 第三方许可声明 |

Linux 从源码编译桌面宿主前需安装系统开发库：`libgtk-3-dev libwebkit2gtk-4.1-dev libjavascriptcoregtk-4.1-dev libsoup-3.0-dev libxkbcommon-dev libx11-dev libxcb1-dev libfontconfig1-dev pkg-config`。

## 文档

- [自托管与 BYO-Relay 指南](SELF_HOSTING.md)
- [开源演进路线图](ROADMAP.md)
- [开发文档索引](docs/README.md)
- [GPUI 桌面端说明](apps/nibi-desktop-gpui/README.md)
- [Phase 4 发布合规与产物门禁](docs/desktop/gpui-phase4-release-compliance.md)
- [发版流程](docs/release-process.md)

## 参与贡献

- 提交前阅读 [CONTRIBUTING.md](CONTRIBUTING.md) 与 [AGENTS.md](AGENTS.md)。
- 安全问题请按 [SECURITY.md](SECURITY.md) 通过 GitHub Security Advisories 私下报告，不要开公开 issue。
- 行为准则见 [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)。

## 许可证

第一方代码以 [Apache License 2.0](LICENSE) 发布。上游来源、第三方组件与再分发边界见 [LICENSING.md](LICENSING.md)、[NOTICE.md](NOTICE.md) 和 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)；NIBI 名称与标识的使用规则见 [TRADEMARKS.md](TRADEMARKS.md)。
