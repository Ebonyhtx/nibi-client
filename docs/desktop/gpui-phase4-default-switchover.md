# GPUI Phase 4 并行灰度回滚与默认切流退役规格（W4-06 / W4-07）

> 状态：规格与门禁基线已确立（2026-12-29）；`W4-06` 并行灰度执行与 `W4-07` 默认切流及旧 Electron 退役待所有前置云 CI、实机 GUI 点验、外部联调与灰度观察期门禁全部达成后执行。
> 分支：`feat/gpui-desktop`
> 关联文档：
>
> - [`gpui-desktop-migration-plan.md`](./gpui-desktop-migration-plan.md)（§5 Phase 4 与 G4 退出门禁）
> - [`gpui-phase4-release-compliance.md`](./gpui-phase4-release-compliance.md)（`W4-01`/`W4-02`/`W4-04`/`W4-05` 发布合规、SBOM 与零 Node 暂存门禁）
> - [`gpui-auto-update-and-packaging.md`](./gpui-auto-update-and-packaging.md)（更新器、强更 LKG 与安装包规范）
> - [`gpui-local-handoff.md`](./gpui-local-handoff.md)（实机窗口点验与外部在线联调交接清单）

## 1. 目标与边界

本文档定义 GPUI 原生桌面壳（`apps/nibi-desktop-gpui`）与纯 Rust 内核（`kernel/`，`nibi-rs`）在 Phase 4 末期的两项收尾里程碑：

1. **`W4-06` 并行发布、灰度观测与确定性回滚**：在保留 Electron 4.3.0 作为可用回滚基线的前提下，通过分层渠道与实时观测逐步放量 GPUI 发行版，并确保任意时刻可在不丢用户数据的前提下切回 Electron 4.3.0 或上一已知良好（LKG）GPUI 版本。
2. **`W4-07` 默认分发切换与旧 Electron / Node 资产退役就绪门禁**：列出将 GPUI 设为默认桌面分发通道、以及后续退役遗留 `packages/desktop` 与旧 Node 捆绑路径前必须满足的全部自动化门禁与人工签核条件，杜绝“未验收先删旧壳”。

> 约束：在 `W4-07` 全部门禁签核完成前，禁止删除或破坏 `packages/*` 与 `apps/nibi-cli` 既有回滚与对拍基线。

## 2. 状态所有者与双向数据兼容不变量

并行发布期（`W4-06`）的核心前提是 **GPUI 与 Electron 4.3.0 共享同一用户数据根目录且双向无损兼容**：

| 持久化对象 / 运行身份 | 唯一权威所有者 | 双向兼容不变量（回滚保护） |
| --- | --- | --- |
| `<settingsDir>/setting.json` | 桌面壳（GPUI `src/settings.rs` / Electron `setting`） | 原子写并保留全部未知字段；语言设置双写 4.1 降级兼容字段（`uiLocale`/`uiLocalePreference` 存 10 语种，`locale`/`localePreference` 仅写 `zh-CN`/`en-US`/`system`）；`dataBaseDir` bootstrap 映射与 `skippedElectronUpdateVersions` / `pendingPostUpdateReleaseNotes` 共享契约。 |
| `<configDir>/tasks-index.sqlite` | 单实例桌面壳（WAL 模式，单写者） | 严格遵守 Node `projectStorage` 0001–0009 迁移表与校验和账本，不写入破坏 Electron 4.3.0 打开的破坏性 DDL；仅存任务列表元数据，不存会话正文。 |
| `<dataRoot>/cli/*` 与会话正文 | `nibi-rs` 内核 | 会话正文、turn、队列、交互、Projection 与 usage 均由 `nibi-rs` 持有，GPUI 与 Electron 4.3.0 不各自复制权威正文。 |
| `<configDir>/machine/credential-v2.key` 与加密凭据 | 凭据存储（`src/credentials.rs` 只读兼容） | GPUI 只读解密 `enc:v2`/`enc:v1`，缺密钥 fail-closed 且不覆写旧密钥；凭据与令牌严禁落入日志或导出包。 |
| Windows AUMID 与安装目录 | 安装包与原生壳（`src/main.rs` / `installer.nsi`） | 并行期内 GPUI release 使用独立 AUMID（`dev.nibi.app.gpui`）与独立 `.nibi-install-manifest` 所有权清单，卸载仅删除清单内自有文件，绝不删除用户文件与 `~/.nibi`。 |
| 扩展 / 远端 / CUA 运行时边界 | GPUI 纯 Rust 宿主与 `nibi-rs serve` | 默认全栈零 Node、零 `curl`：GPUI 资源图标自包含（`apps/nibi-desktop-gpui/assets/icon.{ico,png}`）、Linux 包零 `curl` 依赖、暂存目录 fail-closed 零 Node 检查、纯 Rust `nibi-rs serve` Source Server 发行包、纯 Rust 原生 CUA Broker（`NIBI_CUA_NATIVE_RUST_BROKER=1`）。 |

## 3. 灰度放量与回滚状态机

```mermaid
stateDiagram-v2
    [*] --> CloudCiVerified: "G4-A/G4-B 云端 CI 全绿"
    CloudCiVerified --> OperatorSignoff: "G4-C 物理窗口与外部联调签核"
    OperatorSignoff --> CanaryPreview: "Ring 1: Preview 渠道 (channel=3, opt-in)"
    CanaryPreview --> CanaryStable5: "观察 >=72h 无 P0 触发器"
    CanaryStable5 --> CanaryStable25: "Ring 2a: Stable 5% 灰度 (channel=1)"
    CanaryStable25 --> CanaryStable100: "Ring 2b: Stable 25% 灰度"
    CanaryStable100 --> DefaultSwitchover: "Ring 3: 100% 且 >=14 天无 P0 (G4-D/G4-E)"
    DefaultSwitchover --> LegacyRetirement: "W4-07 归档并退役 packages/desktop"

    CanaryPreview --> RollbackElectron: "触发回滚 SLO"
    CanaryStable5 --> RollbackElectron: "触发回滚 SLO"
    CanaryStable25 --> RollbackElectron: "触发回滚 SLO"
    CanaryStable100 --> RollbackElectron: "触发回滚 SLO"
    RollbackElectron --> CloudCiVerified: "根因修复 + 回归用例 + CI 复验"
```

```mermaid
sequenceDiagram
    participant Op as "发布值班 / 运维"
    participant CDN as "更新清单 (latest*.yml / configs)"
    participant GPUI as "GPUI 客户端 (W4-02)"
    participant Disk as "用户数据 (~/.nibi)"
    participant Elec as "Electron 4.3.0 (回滚基线)"

    Op->>CDN: "1. 冻结灰度并回指 Electron 4.3.0 或上个 LKG"
    GPUI->>CDN: "2. 轮询更新 / 强更配置 (2s 超时 + 7天 LKG)"
    Note over GPUI,Disk: "3. 卸载 GPUI (Uninstall.exe /S _?=<dir> 或 dpkg -r)"
    GPUI-->>Disk: "仅删除 .nibi-install-manifest 自有文件，~/.nibi 完整保留"
    Elec->>Disk: "4. 重新启动 Electron 4.3.0 读取 setting.json + tasks-index.sqlite"
    Disk-->>Elec: "5. 未知字段与 0001-0009 迁移账本兼容，会话与凭据零丢失"
```

## 4. `W4-06` 并行灰度、可观测性与回滚操作规程

### 4.1 分层放量环（Canary Rings）

| 阶段 | 受众与更新渠道 | 准入前置 | 最低观察窗 |
| --- | --- | --- | --- |
| Ring 0（云 CI + 内部自用） | `feat/gpui-desktop` CI 产物与开发机 | `gpui-desktop` + `gpui-desktop-package`（含 `real_kernel_e2e`、`verify-installer-e2e`、`package-source-server --smoke`、`compliance.mjs --verify-dist`）全绿 | 每次发布构建 |
| Ring 1（Preview Beta） | 主动勾选预览通道的用户（`channel=3`） | 完成 `docs/desktop/gpui-local-handoff.md` §3 物理窗口与外部联调签核；明确标注 unsigned beta / SmartScreen 指引（若尚未购置签名证书） | ≥ 72 小时 |
| Ring 2a / 2b（Stable 灰度） | 正式通道（`channel=1`）5% → 25% | Ring 1 无 P0 回滚信号；反馈中心与脱敏日志无新增启动/更新阻断项 | 各 ≥ 72 小时 |
| Ring 3（Stable 全量） | 正式通道 100% | Ring 2b 稳定；满足发版节奏门禁（≥8 新功能、≥8 修复、≥14 天） | ≥ 14 天（作为 `W4-07` 准入） |

### 4.2 自动/人工回滚触发阈值（Fail-Closed SLO）

触发以下任意一条立即停止放量并执行回滚预案：

1. **数据安全零容忍**：任一起经确认的 `setting.json` 损坏覆盖、`tasks-index.sqlite` 迁移失败/数据丢失、凭据不可读、或卸载误删 `.nibi-install-manifest` 之外用户文件的事件。
2. **启动与崩溃率**：灰度环会话无崩溃率较 Electron 4.3.0 基线下降超过 `0.5%`，或出现可复现的冷启动白屏/内核启动死循环。
3. **更新器与安装交接失败**：`W4-02` 流式下载校验失败率（排除纯断网）、NSIS 升级覆盖失败率或强更循环触发率超过 `1.0%`。
4. **关键性能预算回归**：`StartupTimeline` / `PercentileRingBuffer` 观测到的内核就绪或首帧 P95 相比基线退化超过 `25%`，或流式渲染/内存占用显著超过 Electron 4.3.0 基线。
5. **安全边界回归**：任何路径遍历、WebView2 IPC 越权、插件沙箱逃逸或日志明文凭据泄漏。

### 4.3 确定性回滚步骤

1. **阻断增量放量**：将更新服务 `latest.yml` / `latest-linux.yml` 与 `/api/v1/client/configs`（强更配置）回退至上一已知良好版本（LKG GPUI 或 Electron 4.3.0），校验 `SHA256SUMS.txt` 与 manifest SHA-512 一致。
2. **安全卸载受影响 GPUI 客户端**：
   - Windows：执行 `<instDir>\Uninstall.exe /S _?=<instDir>`，仅移除 `.nibi-install-manifest` 声明的二进制与声明文件，保留用户目录文件及 `%USERPROFILE%\.nibi`。
   - Linux（deb/rpm/pacman）：执行对应包管理器卸载（如 `sudo dpkg -r nibi-desktop-gpui`），保留 `~/.nibi`。
   - Linux（AppImage）：恢复升级时自动生成的 `.bak` 文件或替换为 LKG AppImage。
3. **验证回滚恢复**：启动 Electron 4.3.0（或 LKG GPUI），确认工作区列表、历史会话、`setting.json` 偏好与凭据状态无损恢复。
4. **复盘闭环**：在 `apps/nibi-desktop-gpui/tests/real_kernel_e2e.rs` 或 `scripts/gpui-desktop/verify-installer-e2e.mjs` 补入回归用例，通过云端 CI 后方可重新进入 Ring 1。

## 5. `W4-07` 默认切流与旧壳退役就绪门禁

仅当下列 **五组硬门禁（G4-A 至 G4-E）全部满足并记录证据** 后，才允许切换默认分发入口并立项清理旧 Electron 壳。

| 门禁组 | 类别 | 验证内容与唯一证据入口 | 当前状态（2026-12-29） |
| --- | --- | --- | --- |
| **G4-A** | 云端 CI 全栈验收 | `.github/workflows/gpui-desktop.yml`（`supply-chain`、`ubuntu-latest`、`windows-latest`，及 runner 容量可用时的 `macos-latest`）与 `.github/workflows/gpui-desktop-package.yml`（`package-linux`、`package-windows`：含真实 `nibi-rs` 的 `real_kernel_e2e`、`package-source-server.mjs --smoke`、`verify-installer-e2e.mjs`、`compliance.mjs --verify-dist`）全绿。 | 已接入自动化流水线，随本轮提交持续门禁 |
| **G4-B** | 自包含零 Electron / 零 Node 产物 | 图标完全移入 `apps/nibi-desktop-gpui/assets/icon.{ico,png}`（`build.rs`、`native_shell.rs` 与 `package.mjs` 均不再依赖 `packages/desktop/build/`）；Linux 安装包（`deb`/`rpm`/`pacman`）零 `curl` 依赖；`compliance.mjs` 强制暂存目录零 `node`/`node.exe`/`*.cjs`；纯 Rust `nibi-rs serve` Source Server 发行包（`package-source-server.mjs`）与纯 Rust 原生 CUA Broker（`src/cua_native_broker.rs` / `cua::native_broker`，`NIBI_CUA_NATIVE_RUST_BROKER=1`）就绪；V4 活跃前向协议 100% 封装（`src/kernel.rs`）与 `H01` Host 门面（`src/host/mod.rs`）/`H05` AppControl 幂等与取消收口（`src/app_control.rs`）闭环。 | 本轮代码与单测落地，待云 CI 实证通过 |
| **G4-C** | 物理窗口与外部在线联调 | 运营者按 [`gpui-local-handoff.md`](./gpui-local-handoff.md) §3 完成物理 GUI（DPI/IME/主题/WebView2 airspace）与外部真实服务（Bot/Relay V2/SSH-WSL-Source Server/更新 CDN）签核。 | 待运营者真机执行 |
| **G4-D** | 签名合规与发版节奏 | 商业化或大规模分发前购置 Windows Authenticode 证书并接入 `NIBI_WINDOWS_SIGN_SCRIPT` / `NIBI_WINDOWS_SIGN_VERIFY_SCRIPT` 两段签验（预收入期允许 unsigned beta 但需齐备 SmartScreen 说明）；`pnpm check:release-notes` 满足 ≥8 新功能 / ≥8 修复 / ≥14 天间隔；`node scripts/check-public-repo.mjs` 零违规。 | 工具钩子与三层说明门禁就绪；证书按触发条件待购置 |
| **G4-E** | 并行灰度稳定性 | 完成 `W4-06` Ring 1 → Ring 3 灰度放量，并在 Stable 100% 稳定运行 ≥14 天且无未决 P0 缺陷或回滚事件。 | 待 `W4-06` 启动与观察期完成 |

## 6. 遗留资产退役与保留边界清单（`W4-07` 执行阶段）

当 G4-A 至 G4-E 全部签核后，按“先默认切流 → 再观察冻结 → 最后按清单分批删除”三步执行退役：

### 6.1 计划退役资产（仅在 `W4-07` 签核后执行）

1. **旧 Electron 桌面壳**：`packages/desktop/`（Electron main/host/renderer、Electron-builder 配置、旧 Windows NSIS 脚本及旧图标源路径）。
2. **旧 Electron 专属 CI 与发布脚本**：`.github/workflows/desktop-package-gates.yml` 及不再被引用的 Electron 打包/热更新脚本。
3. **旧桌面对 Electron CUA Helper 的硬依赖**：GPUI 已原生支持 `NIBI_CUA_NATIVE_RUST_BROKER=1` 纯 Rust Broker；退役后移除对 `NIBI_CUA_HELPER_ELECTRON_VERSION` 的旧兼容分支。
4. **旧默认 Node Source Server 分发**：远端主机安装默认切换为纯 Rust `nibi-rs-server-<os>-<arch>` 发行包（`rust-source-server-release.json`）。

### 6.2 显式评估保留项（不得在未单独决策前随旧壳一并删除）

1. **公开 Web / 移动远控相关包**：`packages/web`、`packages/server`、`packages/ui`、`packages/shared`、`packages/rpc`、`packages/services`、`packages/client`——若独立 Web 客户端或协议共享契约仍在演进，按独立架构评审决定去留。
2. **显式兼容与辅助工具运行时**：`apps/nibi-cli`（`nibi.cjs`，用于用户显式开启的遗留 JS/TS 动态工作流 sidecar 与 `node_repl`）。
3. **仓内公开合规检查锚点**：`packages/computer-use`（`@nibi/cua` 与 `vendor/freeall12-computer-use/PROVENANCE.md`，受 `scripts/check-public-repo.mjs` 的 `checkCuaBoundary` 检查）与 `packages/shared/src/kernel-contract/capabilities.json`（受 `scripts/check-kernel-capabilities.mjs` 检查）——在同步迁移/更新对应门禁脚本前不得删除。
4. **用户升级与退役沟通文档**：发布切流公告、旧版 Electron 用户原地升级至 GPUI 指南（保留 `~/.nibi`）、以及退役后旧版维护窗口声明。

## 7. 验收核对项

1. **数据回滚演练**：在隔离 `NIBI_DATA_BASE_DIR` / `NIBI_SETTINGS_DIR` 下用 GPUI 创建/编辑设置与任务索引后，验证未知字段、4.1 语言降级字段与 SQLite 0001–0009 迁移账本均保持兼容。
2. **安装/升级/卸载演练（`W4-03`）**：云端 CI `verify-installer-e2e.mjs` 在 `windows-latest`（NSIS 静默安装 → 删桌面快捷方式 + 写入 `user-preserve.txt` → 静默覆盖升级验证不重建快捷方式且保留用户文件 → 静默卸载验证清理清单文件/注册表/快捷方式且保留 `user-preserve.txt` 与 `~/.nibi`）与 `ubuntu-latest`（`.deb` 实装/升级/卸载 + `.rpm`/`.pkg.tar.zst` 零 `curl` 依赖校验）均通过。
3. **零 Node 发行门禁**：`compliance.mjs --verify-dist` 拦截暂存目录中的任意 `node` / `node.exe` / `*.cjs`，同时验证 `gpui-desktop-sbom.cdx.json`、`SHA256SUMS.txt`、`latest*.yml` 与 `CHANGELOG.md` 三层同源。
4. **Source Server 纯 Rust 发行包**：`package-source-server.mjs --smoke` 输出 `rust-source-server-release.json`（`zeroNode: true`、`engine: "nibi-rs"`）并验证 `nibi-rs serve manifest` 返回合法 JSON。
