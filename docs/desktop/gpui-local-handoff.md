# GPUI 原生桌面壳本地交接与真机验收指南

> 分支：`feat/gpui-desktop`
> 更新时间：2026-12-29
> 用途：在 Windows / macOS / Linux 真机上拉取最新代码、构建运行与打包 GPUI 原生桌面壳，并逐项完成无头云环境无法替代的物理窗口与在线联调验收。

## 1. 当前状态与架构摘要

- **核心栈**：纯 Rust GPUI + gpui-kit 原生桌面壳（`apps/nibi-desktop-gpui`，Rust `1.100.0`）通过 stdio NDJSON V4 协议驱动纯 Rust 内核 `nibi-rs`（`kernel/`，Rust `1.95.0`）。
- **已收口阶段**：
  - `W0`、`W1-01`～`W1-12`、`W2-01`～`W2-12`（10 语种、五卡主题画廊、高对比度/减少动效）；
  - Folio Desk 渐进式披露大改版（`src/app/render/*` 八子模块拆分）；
  - Phase 3 零 Node Rust 化（`W3-01`～`W3-08a/b/c`）与 Plan A Wave 5A–5C 数据面闭环（`reqwest`/`rustls` 纯 Rust HTTP 与流式下载、RFC 6455 `ws_client.rs`、零 `Command::new("curl")`、`RustWorkflowEngine` 默认化、`PluginRuntimeHost` 直连 `RustPluginHost`、`nibi-rs serve` 实时 `kernel_bridge` 与 `--daemon` 监督、`RelayWsPump` 动态重绑定、多工作区标签条、`QuitBarrier`、`global_unread_badge`、10 语种 920 键收口）；
  - Wave 6A 同步收口：内核 clippy 告警清零与 `web_assets.rs` UTF-8 IEEE 802.3 CRC32 校验、任务栏角标切至 `global_unread_badge` 最大值权威、跨 `Host`/`ReverseRouter`/`AutomationScheduler` 共享 live `Arc<BotReverseBridge>`，以及 Phase 4 `W4-01`/`W4-02`/`W4-04`/`W4-05` 发布合规门禁（CycloneDX 1.5 SBOM、统一 `THIRD-PARTY-NOTICES.txt` + 顶层 `LICENSE`、Windows 两段式签验钩子、三层发布说明与哈希一致性校验）。
- **Plan A 保留基线**：遗留 `packages/*` 与 `apps/nibi-cli` 在 `W4-07`（默认切换与旧壳退役）完成前保留作回滚与对拍基线。
- **诚实待办（云环境/CI 未验证）**：
  - 真实物理窗口 GUI 人工点验（主题、DPI、字体、IME、拖放、WebView2 airspace）；
  - 真实外部服务在线联调（Bot 渠道卡片、Relay V2 公网配对、SSH/WSL/Source Server、更新 CDN）；
  - Windows NSIS 覆盖安装/升级/卸载真机 E2E（`W4-03`）；
  - macOS 安装包与 Squirrel.Mac（按迁移计划 §0 延期）；
  - Windows EV/OV 代码签名证书购买与正式双段签（`W4-04` 证书侧，当前默认 unsigned beta）。

## 2. 本地拉取、构建、运行与打包命令

> 提示：`kernel/` 固定使用 Rust `1.95.0`，`apps/nibi-desktop-gpui/` 固定使用 Rust `1.100.0`；`rustup` 按当前目录查找 `rust-toolchain.toml`，**请务必先进入对应子目录执行 `cargo`**，不要用跨目录 `--manifest-path` 混用工具链。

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

# 4. 打包 Windows NSIS 安装包（需本机安装 NSIS；未装时仅生成暂存目录与 SBOM）
$env:NIBI_RELEASE_VERSION = node -p "require('./package.json').version"
node scripts/gpui-desktop/package.mjs --os windows --arch x64

# 5. 如已生成 *-setup.exe，独立复核发布合规门禁
node scripts/gpui-desktop/compliance.mjs --verify-dist --os windows --arch x64 --dist apps/nibi-desktop-gpui/dist --stage apps/nibi-desktop-gpui/dist/stage-windows-x64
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

# 4. Linux 本地打包（按本机可用工具生成 deb / rpm / pacman / AppDir）与合规复核
export NIBI_RELEASE_VERSION="$(node -p "require('./package.json').version")"
node scripts/gpui-desktop/package.mjs --os linux --arch x64
node scripts/gpui-desktop/compliance.mjs --verify-dist --os linux --arch x64 --dist apps/nibi-desktop-gpui/dist --stage apps/nibi-desktop-gpui/dist/stage-linux-x64
```

> 若在 Linux 上需从源码编译 GPUI 窗口，请确保系统已安装 `libxkbcommon-dev libxkbcommon-x11-dev libx11-dev libxcb1-dev libwayland-dev libvulkan-dev libfontconfig1-dev pkg-config`；打包工具按需安装 `dpkg-dev libarchive-tools zstd rpm`。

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
| 8    | NSIS 安装 / 升级 / 卸载（`W4-03`）      | Windows 安装 `*-setup.exe`，确认含顶层 `LICENSE` 与 `THIRD-PARTY-NOTICES.txt`；删除桌面快捷方式后执行覆盖升级确认不偷偷重建；卸载后确认用户文件与 `~/.nibi` 保留、清单声明文件干净删除 | [ ]  |

## 4. 新开本地对话的首条提示词（复制即用）

在本地 Antigravity App（`This Computer`）、Antigravity IDE 或 `agy` CLI 打开仓库后，直接粘贴以下内容即可零上下文损失续接：

```text
我正在本机验证 Ebonyhtx/nibi-client 仓库的 feat/gpui-desktop 分支（GPUI 原生桌面壳 + nibi-rs 纯 Rust 内核）。
请先阅读 docs/desktop/gpui-local-handoff.md、docs/desktop/gpui-phase4-release-compliance.md 和 AGENTS.md，再检查 git log -n 5 --oneline 与最近一次 CI 状态。
按 docs/desktop/gpui-local-handoff.md 的步骤协助我完成：
1. 用 Rust 1.95.0 构建 kernel/nibi-rs，用 Rust 1.100.0 构建并启动 apps/nibi-desktop-gpui；
2. 逐项走查 §3 的 8 项物理窗口与本地联调 QA 清单，记录实际证据（区分已通过、环境受限与发现的缺陷）；
3. 如需修复缺陷，先定位根因再按小步原子改动处理，不要改动遗留 packages/* 基线，也不要在未获确认前购买或接入任何签名证书。
```
