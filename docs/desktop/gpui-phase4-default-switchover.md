# GPUI Phase 4 默认切流与 100% 纯 Rust 仓库退役记录（W4-06 / W4-07）

> 状态：`W4-07` 100% 纯 Rust 仓库切流已执行（2026-12-30）——遗留 Electron / TypeScript / Node.js / pnpm 源码已归档至 `NIBI-Client-archive` 并从本仓物理清除；`W4-06` 并行灰度观测与线上放量环（Ring 1–3）及回滚规程保持为线上分发运行手册。
> 分支：`feat/gpui-desktop`（PR → `dev`）
> 关联文档：
>
> - [`gpui-desktop-migration-plan.md`](./gpui-desktop-migration-plan.md)（§5 Phase 4 与 G4 退出门禁）
> - [`gpui-phase4-release-compliance.md`](./gpui-phase4-release-compliance.md)（纯 Rust `tools/nibi-xtask` 发布合规、零 FUSE AppImage、SBOM 与零 Node 暂存门禁）
> - [`gpui-auto-update-and-packaging.md`](./gpui-auto-update-and-packaging.md)（更新器、强更 LKG 与安装包规范）
> - [`gpui-local-handoff.md`](./gpui-local-handoff.md)（实机窗口点验与外部在线联调交接清单）

## 1. 目标与 100% 纯 Rust 切流结果

本文档记录 `apps/nibi-desktop-gpui`（Rust `1.100.0`）、`kernel/`（`nibi-rs`，Rust `1.95.0`）与 `tools/nibi-xtask/`（零依赖纯 `std` Rust `1.100.0`）在 Phase 4 末期的两项里程碑：

1. **`W4-07` 100% 纯 Rust 仓库切流与旧壳退役（已执行）**：
   - 历史 Electron / React / TypeScript / Node.js / pnpm 代码库（`packages/*`、`apps/nibi-cli/`、`apps/dev-docs/`、`patches/`、`.husky/`、旧 `scripts/` 与根 `package.json`/`pnpm-lock.yaml` 等）已归档至 `NIBI-Client-archive` 并从公开仓物理清除；
   - 仓库根目录 `VERSION`（`4.3.0`）成为唯一产品版本源；
   - 全部公开仓策略、CHANGELOG 节奏、第三方许可生成、Windows NSIS / Linux 零 FUSE `.AppImage` + `.deb` + `.rpm` + `.pkg.tar.zst` 打包、CycloneDX 1.5 SBOM、合规与 `--smoke-kernel`、纯 Rust `nibi-rs serve` Source Server 打包与组装、安装/升级/卸载 E2E、以及 `release-status` 均迁移至零外部依赖的纯 Rust `tools/nibi-xtask`；
   - 内核 `nibi-rs __internal-host-mcp` 与 GPUI 进程内 `NativeCuaBrokerServer` / `BrowserBroker` 构成纯 Rust 零 Node 内置 MCP 桥，`PluginRuntimeHost` 默认禁自动回退 `PATH` `node`；
   - 唯一保留的外部脚本目录为 `scripts/rust-cli/npm/`（6 个零依赖文件，仅供 `@nibi-studio/cli` npm OIDC 全局 CLI 启动器分发）。
2. **`W4-06` 线上并行灰度放量、可观测性与回滚操作规程**：
   - 面向已安装旧 Electron 4.3.0 存量用户的线上更新切流仍按 Ring 1 → Ring 3 灰度推进，若触发回滚 SLO，随时可将更新清单回指 Electron 4.3.0（存档于 `NIBI-Client-archive` / 历史 Release 产物）或上一已知良好（LKG）GPUI 发行版，且用户 `~/.nibi` 数据零损恢复。

## 2. 状态所有者与双向数据兼容不变量

即使仓库已完成纯 Rust 切流，已发布的 GPUI 客户端仍与存量 Electron 4.3.0 用户数据目录保持双向无损兼容：

| 持久化对象 / 运行身份 | 唯一权威所有者 | 双向兼容不变量（回滚保护） |
| --- | --- | --- |
| `<settingsDir>/setting.json` | 桌面壳（GPUI `src/settings.rs`） | 原子写并保留全部未知字段；语言设置双写 4.1 降级兼容字段（`uiLocale`/`uiLocalePreference` 存 10 语种，`locale`/`localePreference` 仅写 `zh-CN`/`en-US`/`system`）；`dataBaseDir` bootstrap 映射与 `skippedElectronUpdateVersions` / `pendingPostUpdateReleaseNotes` 共享契约。 |
| `<configDir>/tasks-index.sqlite` | 单实例桌面壳（WAL 模式，单写者） | 严格遵守 `projectStorage` 0001–0009 迁移表与校验和账本，不写入破坏 4.3.0 打开的破坏性 DDL；仅存任务列表元数据，不存会话正文。 |
| `<dataRoot>/cli/*` 与会话正文 | `nibi-rs` 内核 | 会话正文、turn、队列、交互、Projection 与 usage 均由 `nibi-rs` 持有，桌面壳不复制权威正文。 |
| `<configDir>/machine/credential-v2.key` 与加密凭据 | 凭据存储（`src/credentials.rs` 只读兼容） | GPUI 只读解密 `enc:v2`/`enc:v1`，缺密钥 fail-closed 且不覆写旧密钥；凭据与令牌严禁落入日志或导出包。 |
| Windows AUMID 与安装目录 | 安装包与原生壳（`src/main.rs` / `installer.nsi`） | GPUI release 使用独立 AUMID（`dev.nibi.app.gpui`）与独立 `.nibi-install-manifest` 所有权清单，卸载仅删除清单内自有文件，绝不删除用户文件与 `~/.nibi`。 |
| 扩展 / CUA / 远端运行时边界 | GPUI 纯 Rust 宿主与 `nibi-rs` | 默认全栈零 Node、零 `curl`：GPUI 图标自包含（`apps/nibi-desktop-gpui/assets/icon.{ico,png}`）、Linux 零 FUSE `.AppImage` 及零 `curl` 包、暂存目录 fail-closed 零 Node 检查、纯 Rust `nibi-rs serve` Source Server、纯 Rust `NativeCuaBrokerServer` + `nibi-rs __internal-host-mcp` 内置 MCP 桥、`PluginRuntimeHost` 默认禁回退 `node`。 |

## 3. 灰度放量与回滚状态机

```mermaid
stateDiagram-v2
    [*] --> PureRustCutover: "W4-07 纯 Rust 仓库切流 + 云端 CI 全绿"
    PureRustCutover --> OperatorSignoff: "G4-C 物理窗口与外部联调签核"
    OperatorSignoff --> CanaryPreview: "Ring 1: Preview 渠道 (channel=3, opt-in)"
    CanaryPreview --> CanaryStable5: "观察 >=72h 无 P0 触发器"
    CanaryStable5 --> CanaryStable25: "Ring 2a: Stable 5% 灰度 (channel=1)"
    CanaryStable25 --> CanaryStable100: "Ring 2b: Stable 25% 灰度"
    CanaryStable100 --> StableGA: "Ring 3: Stable 100% 全量 GA"

    CanaryPreview --> RollbackLKG: "触发回滚 SLO"
    CanaryStable5 --> RollbackLKG: "触发回滚 SLO"
    CanaryStable25 --> RollbackLKG: "触发回滚 SLO"
    CanaryStable100 --> RollbackLKG: "触发回滚 SLO"
    RollbackLKG --> PureRustCutover: "根因修复 + 回归用例 + CI 复验"
```

```mermaid
sequenceDiagram
    participant Op as "发布值班 / 运维"
    participant CDN as "更新清单 (latest*.yml / configs)"
    participant GPUI as "GPUI 客户端 (W4-02)"
    participant Disk as "用户数据 (~/.nibi)"
    participant LKG as "LKG GPUI 或 Electron 4.3.0 (归档基线)"

    Op->>CDN: "1. 冻结灰度并回指 LKG 或 4.3.0 归档发行版"
    GPUI->>CDN: "2. 轮询更新 / 强更配置 (2s 超时 + 7天 LKG)"
    Note over GPUI,Disk: "3. 卸载 GPUI (Uninstall.exe /S _?=<dir> 或 dpkg -r)"
    GPUI-->>Disk: "仅删除 .nibi-install-manifest 自有文件，~/.nibi 完整保留"
    LKG->>Disk: "4. 启动回滚版本读取 setting.json + tasks-index.sqlite"
    Disk-->>LKG: "5. 未知字段与 0001-0009 迁移账本兼容，会话与凭据零丢失"
```

## 4. `W4-06` 并行灰度、可观测性与回滚操作规程

### 4.1 分层放量环（Canary Rings）

| 阶段 | 受众与更新渠道 | 准入前置 | 最低观察窗 |
| --- | --- | --- | --- |
| Ring 0（云 CI + 内部自用） | `feat/gpui-desktop` / `dev` CI 产物与开发机 | `client-gates` + `gpui-desktop` + `gpui-desktop-package` + `source-server-release` + `rust-gates` 全绿 | 每次发布构建 |
| Ring 1（Preview Beta） | 主动勾选预览通道的用户（`channel=3`） | 完成 `docs/desktop/gpui-local-handoff.md` §3 物理窗口与外部联调签核；明确标注 unsigned beta / SmartScreen 指引（若尚未购置签名证书） | ≥ 72 小时 |
| Ring 2a / 2b（Stable 灰度） | 正式通道（`channel=1`）5% → 25% | Ring 1 无 P0 回滚信号；反馈中心与脱敏日志无新增启动/更新阻断项 | 各 ≥ 72 小时 |
| Ring 3（Stable 全量） | 正式通道 100% | Ring 2b 稳定；满足 `nibi-xtask check-policy` 发版节奏门禁（≥8 新功能、≥8 修复、≥14 天） | ≥ 14 天 |

### 4.2 自动/人工回滚触发阈值（Fail-Closed SLO）

触发以下任意一条立即停止放量并执行回滚预案：

1. **数据安全零容忍**：任一起经确认的 `setting.json` 损坏覆盖、`tasks-index.sqlite` 迁移失败/数据丢失、凭据不可读、或卸载误删 `.nibi-install-manifest` 之外用户文件的事件。
2. **启动与崩溃率**：灰度环会话无崩溃率较 4.3.0 基线下降超过 `0.5%`，或出现可复现的冷启动白屏/内核启动死循环。
3. **更新器与安装交接失败**：`W4-02` 流式下载校验失败率（排除纯断网）、NSIS 升级覆盖失败率或强更循环触发率超过 `1.0%`。
4. **关键性能预算回归**：`StartupTimeline` / `PercentileRingBuffer` 观测到的内核就绪或首帧 P95 相比基线退化超过 `25%`，或流式渲染/内存占用显著超过 4.3.0 基线。
5. **安全边界回归**：任何路径遍历、WebView2 IPC 越权、插件沙箱逃逸或日志明文凭据泄漏。

### 4.3 确定性回滚步骤

1. **阻断增量放量**：将更新服务 `latest.yml` / `latest-linux.yml` 与 `/api/v1/client/configs`（强更配置）回退至上一已知良好版本（LKG GPUI 或 4.3.0 归档发行版），校验 `SHA256SUMS.txt` 与 manifest SHA-512 一致。
2. **安全卸载受影响 GPUI 客户端**：
   - Windows：执行 `<instDir>\Uninstall.exe /S _?=<instDir>`，仅移除 `.nibi-install-manifest` 声明的自有文件，保留用户文件及 `%USERPROFILE%\.nibi`。
   - Linux（deb/rpm/pacman）：执行对应包管理器卸载（如 `sudo dpkg -r nibi`），保留 `~/.nibi`。
   - Linux（AppImage）：恢复升级时自动生成的 `.bak` 文件或替换为 LKG `.AppImage`。
3. **验证回滚恢复**：启动回滚版本，确认工作区列表、历史会话、`setting.json` 偏好与凭据状态无损恢复。
4. **复盘闭环**：在 `apps/nibi-desktop-gpui/tests/real_kernel_e2e.rs` 或 `tools/nibi-xtask/src/installer_e2e.rs` 补入回归用例，通过云端 CI 后方可重新进入 Ring 1。

## 5. `W4-07` 纯 Rust 仓库切流门禁与验证状态

| 门禁组 | 类别 | 验证内容与唯一证据入口 | 当前状态（2026-12-30） |
| --- | --- | --- | --- |
| **G4-A** | 云端全纯 Rust CI | `.github/workflows/client-gates.yml`、`gpui-desktop.yml`、`gpui-desktop-package.yml`、`source-server-release.yml`、`rust-gates.yml` 全绿（含 `nibi-xtask check-policy`、零 FUSE `.AppImage`、`real_kernel_e2e` 8 QA 域含 `qa8` 纯 Rust MCP 桥、`verify-installer-e2e`、`verify-compliance --smoke-kernel`、`source-server-release` 双架构）。 | 已切换纯 Rust 流水线，本轮 PR 验收 |
| **G4-B** | 100% 纯 Rust 仓与零 Node 运行时 | 遗留 `packages/*`、`apps/nibi-cli/`、`apps/dev-docs/`、`patches/`、`.husky/`、`scripts/gpui-desktop/`、根 `package.json`/`pnpm-lock.yaml` 已物理清除并归档于 `NIBI-Client-archive`；`nibi-xtask check-policy` 强制洁净度门禁；`nibi-rs __internal-host-mcp` + `NativeCuaBrokerServer` + `PluginRuntimeHost` 默认零 Node；仅保留 `scripts/rust-cli/npm/` 供 `@nibi-studio/cli` npm OIDC 分发。 | 已执行完成 |
| **G4-C** | 物理窗口与外部在线联调 | 运营者按 [`gpui-local-handoff.md`](./gpui-local-handoff.md) §3 完成物理 GUI（DPI/IME/主题/WebView2 airspace）与外部真实服务（Bot/Relay V2/SSH-WSL-Source Server/更新 CDN）签核。 | 待运营者真机执行 |
| **G4-D** | 签名合规与发版节奏 | 商业化或大规模分发前购置 Windows Authenticode 证书并接入两段签验钩子（预收入期允许 unsigned beta 并齐备 SmartScreen 说明）；`nibi-xtask check-policy` 强制 ≥8 新功能 / ≥8 修复 / ≥14 天间隔及公开仓零违规。 | 门禁就绪；证书按触发条件待购置 |
| **G4-E** | 线上并行灰度稳定性 | 完成 `W4-06` Ring 1 → Ring 3 线上放量，在 Stable 100% 稳定运行 ≥14 天且无未决 P0 回滚事件。 | 待 `W4-06` 线上发布执行 |
