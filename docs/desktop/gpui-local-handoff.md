# GPUI 原生桌面壳本地交接与真机验收指南

> 分支：`feat/gpui-desktop`
> 更新时间：2026-12-30
> 用途：在 Windows / macOS / Linux 真机上拉取 100% 纯 Rust 仓库、构建运行与打包 GPUI 原生桌面壳，并逐项完成无头云环境无法替代的物理窗口与在线联调验收。

## 1. 当前状态与 100% 纯 Rust 架构摘要

- **全栈纯 Rust 架构（零 Electron / 零 Node.js / 零 pnpm）**：
  - `apps/nibi-desktop-gpui/`（Rust `1.100.0`）：GPUI + gpui-kit 原生桌面壳，含自包含图标 `assets/icon.{ico,png}`、纯 Rust `NativeCuaBrokerServer`、WebView2 嵌入浏览器、零 Node 默认的 `PluginRuntimeHost`（仅显式配置 `options.node_binary` 或 `NIBI_PLUGIN_LEGACY_NODE_HOST=1` 才允许旧 Node 扩展宿主）；
  - `kernel/`（Rust `1.95.0`）：纯 Rust `nibi-rs` 内核，含 `app-server --stdio`、内置 `RustWorkflowEngine`、`nibi-rs serve` 零 Node 网关/Folio Desk Web UI 与内置纯 Rust Host MCP 桥 `nibi-rs __internal-host-mcp`（对接 CUA 10 工具与 Browser 2 工具，零 Node）；
  - `tools/nibi-xtask/`（Rust `1.100.0`，零外部依赖纯 `std`）：策略门禁（`check-policy`、`check-commit-msg`）、统一声明生成（`generate-notices`）、Windows NSIS 与 Linux 零 FUSE `.AppImage` / `.deb` / `.rpm` / `.pkg.tar.zst` 打包（`package-desktop`）、CycloneDX 1.5 SBOM 与 `--smoke-kernel` 合规校验（`verify-compliance`）、多架构 Source Server 打包与组装（`package-server`、`assemble-server-descriptor`）、`W4-03` 安装 E2E（`verify-installer-e2e`）及发版状态（`release-status`）；
  - 根目录 `VERSION`（`4.3.0`）为唯一产品版本源；仅保留 `scripts/rust-cli/npm/`（6 个零依赖文件）用于 `@nibi-studio/cli` npm OIDC 全局 CLI 启动器分发；旧 Electron / TS / Node / pnpm 代码库已按 `W4-07` 归档至 `NIBI-Client-archive`。
- **云端 CI 自动化覆盖**：
  - `apps/nibi-desktop-gpui/tests/real_kernel_e2e.rs` 在 Linux 与 Windows 上以 `NIBI_REQUIRE_REAL_KERNEL=1` 强制运行全部 8 项非安装包 QA 域（QA1–QA7 + `qa8_pure_rust_host_mcp_bridge_cua_roundtrip_without_node`，以空 `PATH=""` 实证 `nibi-rs __internal-host-mcp` 零 Node 往返真实 PNG 截图与 CUA 控制）；
  - `tools/nibi-xtask verify-installer-e2e` 自动化验证 Windows NSIS 静默安装/升级/卸载与 Linux 零 FUSE `.AppImage` + `deb`/`rpm`/`pacman`/`dpkg` 安装升级卸载；
  - `source-server-release.yml` 原生构建并验证 `linux-x64` 与 `linux-arm64` 纯 Rust `nibi-server-*.tar.gz` 与 `source-server-release.json`。
- **诚实待办（无头云端 CI 无法替代的物理窗口与外部联调项）**：
  - 真实物理窗口 GUI 人工点验（主题观感、跨 DPI 渲染、字体、CJK IME 候选窗、OS 拖放、WebView2 airspace 视觉穿透）；
  - 真实外部第三方服务在线联调（真实飞书/Telegram/企微测试群、公网 Relay V2 手机扫码、真实外部 SSH/WSL/Source Server 主机、真实生产更新 CDN）；
  - 真机交互式 NSIS 安装向导与在线更新重启安装手验；
  - macOS 安装包与 Squirrel.Mac（按迁移计划 §0 延期）；
  - Windows EV/OV 代码签名证书购买与正式双段签（`W4-04` 证书侧，当前默认 unsigned beta）及 `W4-06` 线上灰度放量。

## 2. 本地拉取、构建、运行与打包命令

> 提示：`kernel/` 固定 Rust `1.95.0`，`apps/nibi-desktop-gpui/` 与 `tools/nibi-xtask/` 固定 Rust `1.100.0`；`rustup` 按当前目录查找 `rust-toolchain.toml`，**请务必先进入对应子目录执行 `cargo`**，不要混用工具链。

### 2.1 Windows PowerShell

```powershell
# 1. 切换分支并同步最新提交
git fetch origin
git checkout feat/gpui-desktop
git pull --ff-only origin feat/gpui-desktop
git log -n 5 --oneline

# 2. 构建纯 Rust 内核 nibi-rs.exe（Rust 1.95.0）
Push-Location kernel
cargo build --locked --release -p nibi-kernel-cli --bin nibi-rs
Pop-Location

# 3. 运行 GPUI 原生桌面壳（Rust 1.100.0）
Push-Location apps\nibi-desktop-gpui
cargo run --release
Pop-Location

# 4. 使用纯 Rust nibi-xtask 打包 Windows NSIS 安装包并复核合规（Rust 1.100.0，需本机安装 NSIS）
$env:NIBI_RELEASE_VERSION = (Get-Content VERSION -Raw).Trim()
Push-Location tools\nibi-xtask
cargo build --locked --release
.\target\release\nibi-xtask.exe package-desktop --os windows --arch x64
.\target\release\nibi-xtask.exe verify-compliance --os windows --arch x64 --dist ..\..\apps\nibi-desktop-gpui\dist --stage ..\..\apps\nibi-desktop-gpui\dist\stage-windows-x64 --smoke-kernel
Pop-Location
```

### 2.2 macOS / Linux 终端

```bash
# 1. 切换分支并同步最新提交
git fetch origin
git checkout feat/gpui-desktop
git pull --ff-only origin feat/gpui-desktop
git log -n 5 --oneline

# 2. 构建纯 Rust 内核 nibi-rs（Rust 1.95.0）
(cd kernel && cargo build --locked --release -p nibi-kernel-cli --bin nibi-rs)

# 3. 运行 GPUI 原生桌面壳（Rust 1.100.0）
(cd apps/nibi-desktop-gpui && cargo run --release)

# 4. 使用纯 Rust nibi-xtask 打包 Linux 产物（零 FUSE .AppImage / deb / rpm / pacman）并复核合规
export NIBI_RELEASE_VERSION="$(tr -d '[:space:]' < VERSION)"
(cd tools/nibi-xtask && cargo build --locked --release)
./tools/nibi-xtask/target/release/nibi-xtask package-desktop --os linux --arch x64
./tools/nibi-xtask/target/release/nibi-xtask verify-compliance --os linux --arch x64 --dist apps/nibi-desktop-gpui/dist --stage apps/nibi-desktop-gpui/dist/stage-linux-x64 --smoke-kernel
```

> 若在 Linux 上从源码编译 GPUI 窗口，请确保系统已安装 `libxkbcommon-dev libxkbcommon-x11-dev libx11-dev libxcb1-dev libwayland-dev libvulkan-dev libfontconfig1-dev pkg-config`；打包原生包按需安装 `dpkg-dev libarchive-tools zstd rpm`。

### 2.3 构建与数据目录常用环境变量

- `NIBI_KERNEL_BIN`：显式覆盖 `nibi-rs` 路径（未设置时按随包 `resources/rust-kernel/` → `kernel/target/release` → `PATH` 查找）。
- `NIBI_DATA_BASE_DIR` / `NIBI_STORAGE_DIR` / `NIBI_SETTINGS_DIR`：隔离测试数据目录，避免直接改动现有 `~/.nibi`。
- `NIBI_WINDOWS_SIGN_SCRIPT` / `NIBI_WINDOWS_SIGN_VERIFY_SCRIPT`：本地或 CI 注入 Windows 两段式 Authenticode 签名与验签脚本（预收入阶段留空即为 unsigned beta）。

## 3. 物理窗口与本地环境 QA 清单

| 序号 | 检查域                                  | 操作与通过标准                                                                                                                                                                         | 结果 |
| ---- | --------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---- |
| 1    | Folio Desk 四主题与无障碍               | 依次切换「跟随系统 / 宣纸浅 / 石膏灰 / 暖墨暗 / 冷曜石」，开关高对比度与减少动效；跨 100%/150%/200% DPI 拖窗无糊字/裁切；中文/日文/韩文 IME 候选框定位与上屏无吞字或双回车误发         | [ ]  |
| 2    | 现有 `~/.nibi` 接管与隔离               | 用真实（先备份！）或复制的 `~/.nibi` 启动，核对 `setting.json`、Provider 凭据、历史会话列表与 `tasks-index.sqlite` 无损读取；切换工作区/重启后未改动字段完整保留                       | [ ]  |
| 3    | 多工作区标签、角标与退出屏障            | 同时打开 ≥2 个本地或混合远程工作区标签；确认任务栏未读角标按多标签 `max` 去重而非累加；有运行中任务/Worktree 创建时关闭窗口触发 `QuitBarrier` 拦截                                     | [ ]  |
| 4    | Windows `WebView2` 嵌入浏览器与设计模式 | 打开本地 HTML 预览页与公网页面；检查右键/弹窗/居中模态/窄屏抽屉下 WebView2 无 airspace 穿透；验证设计模式选中改样/写回/撤销重做、PDF 与元素截图导出及 Chrome Cookie 导入               | [ ]  |
| 5    | 手机扫码 Relay V2 配对                  | 在「远程设备」开启配对二维码，用手机端扫码连接；验证实时流/弱网断线重连/`web-remote-replayable` 回放不串线且不干扰桌面 `desktop-continuous`；切换工作区后旧流不回放旧内核事件          | [ ]  |
| 6    | SSH / WSL / Source Server 远程工作区    | 连接真实 SSH/WSL 或 `nibi-rs serve --daemon` 主机；验证远程目录浏览、新建/续传会话、附件/文件/终端/Git 与断线重连；确认身份按 `workspaceIdentity` 隔离不与本地同路径合并               | [ ]  |
| 7    | Bot 渠道卡片与定时投递                  | 在飞书/Lark、Telegram、企微或 Webhook 真实测试群配置并发送指令与测试卡片；配置带 `botDeliveryTarget` 的自动化任务，验证终态触发 `bot/channel/reply` 投递且日志无明文密钥               | [ ]  |
| 8    | 安装 / 升级 / 卸载（`W4-03`）           | 云端 CI 已由 `nibi-xtask verify-installer-e2e` 自动化覆盖 Windows NSIS 静默安装/升级/卸载与 Linux 零 FUSE `.AppImage`/`dpkg`；真机补充点验交互向导、SmartScreen 提示与真实更新 CDN 触发 `--updated` 自动重启 | [ ]  |

## 4. 新开本地对话的首条提示词（复制即用）

在本地 Antigravity App（`This Computer`）、Antigravity IDE 或 `agy` CLI 打开仓库后，直接粘贴以下内容即可零上下文损失续接：

```text
我正在本机验证 Ebonyhtx/nibi-client 仓库的 feat/gpui-desktop 分支（100% 纯 Rust GPUI 原生桌面壳 + nibi-rs 内核 + tools/nibi-xtask）。
请先阅读 docs/desktop/gpui-local-handoff.md、docs/desktop/gpui-phase4-release-compliance.md 和 AGENTS.md，再检查 git log -n 5 --oneline 与最近一次 CI 状态。
按 docs/desktop/gpui-local-handoff.md 的步骤协助我完成：
1. 用 Rust 1.95.0 构建 kernel/nibi-rs，用 Rust 1.100.0 构建并启动 apps/nibi-desktop-gpui；
2. 逐项走查 §3 的 8 项物理窗口与本地联调 QA 清单，记录实际证据（区分已通过、环境受限与发现的缺陷）；
3. 如需修复缺陷，先定位根因再按小步原子改动处理，遵循 kernel/clippy.toml 与 nibi-xtask check-policy 规范，不要在未获确认前购买或接入任何签名证书。
```
