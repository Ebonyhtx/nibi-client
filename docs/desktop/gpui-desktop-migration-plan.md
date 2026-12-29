# NIBI 桌面端 GPUI 完整移植实施计划

> 状态：开发中（跟踪文档；2026-12-28 恢复开发）
> 分支：`feat/gpui-desktop`  
> 首轮审计基线提交：`fc06f8a6`（2026-12-20，CI 通过）
> 旧桌面功能基线：NIBI 4.3.0
> 当前进度：W0 全部、W1-01～W1-12、W2-01～W2-12、Folio Desk UI 大改版（`app/render/*` 八模块拆分）与 Phase 3 零 Node Rust 化核心实现（W3-01～W3-08a/b/c）完成；剩余项为实时守护循环、真机人工点验、外部在线联调及 Phase 4 发布切换
> 最后更新：2026-12-28

## 0. 跟踪约定

- 状态标记：`[ ]` 待开始、`[~]` 进行中、`[x]` 已完成、`[!]` 阻塞或有前置决策。
- 每个工作项在合入前必须补齐对应测试或验收证据；无证据不得勾选。
- 任务编号：
  - `W{阶段}-{序号}`：实施任务。
  - `AC-P{优先级}-{序号}`：验收矩阵项。
  - `H{序号}`：Host 服务/能力组。
- 范围权威：协议以 `kernel/crates/protocol-nibi` 与 `schema/nibi-commands.json` 为准；会话回归以
  `docs/conversation-session-case-catalog.md`、`docs/testing/*` 为准；旧桌面能力以 4.3.0 代码与
  `docs/upstream-parity-report.md` 为准。
- 发版节奏门禁（4.3.0 起）：主发布每次至少 8 个新功能 + 8 个修复，且距离上次发版至少 14 天
  （`pnpm check:release-notes`）。
- 不把仅设计/延期项纳入硬验收：语音输入、分享历史/TTL 管理、原生 Office 编辑/批注/PPTX 高保真、
  CUA 接管/Linux、Chrome/Edge 扩展桥（待核实）、macOS 安装包与 Source Server mac/win 产物、Windows 代码签名购买。

---

## 1. 目标、不变量与架构决策

### 1.1 目标

1. 在 `apps/nibi-desktop-gpui` 上完成 NIBI 桌面端完整移植：GPUI + gpui-kit 原生壳，内核到前端 Rust 化。
2. 功能不丢、体验只进不退；旧 Electron 桌面 4.3.0 在完成切换门禁前保持为功能基线与回滚路径。
3. 补齐旧桌面 Host/平台能力：反向请求、任务索引 SQLite、文件/Git/终端/Worktree、附件事务、
   插件/MCP/扩展管理、自动化、分享、远程工作区、手机远控、更新器、原生壳、反馈/诊断/存储。
4. 建立可持续的测试、CI、打包、签名/更新与发布门禁。

### 1.2 架构不变量

1. **权威状态边界**
   - `nibi-rs` 内核持有会话正文、turn、队列、交互、Projection、usage 的权威状态。
   - Host 层只持有窗口级服务状态、平台 IO、凭据、进程监督、任务列表元数据、缓存与 UI projection。
   - `Host` 与 `Relay` 不复制队列/会话/快照/usage 权威状态。
2. **任务索引仅存元数据**
   - `~/.nibi/v2/tasks-index.sqlite` 存任务列表元数据（项目、分组、未读、归档、置顶、worktree 根、
     自动化绑定等），不存会话正文。
   - 当前 `~/.nibi/v2/gpui-task-index.json` 只作为迁移输入，不再作为最终权威。
3. **路径单一来源**
   - 统一路径解析：优先 `NIBI_STORAGE_DIR` / `NIBI_DATA_BASE_DIR` / `NIBI_SETTINGS_DIR`（旧 Electron
     `setting.json.dataBaseDir` bootstrap 由壳读取后映射为 `NIBI_DATA_BASE_DIR`），兼容旧 `~/.nibi/v2` 与 `~/.nibi/cli`；内核不读取 `NIBI_HOME`。
   - `theme.rs`、`settings.rs`、`task_index.rs`、`models.rs`、`account.rs` 不得各自硬编码 `~/.nibi/v2`。
4. **Rust 化与 Node sidecar 边界**
   - 长期目标：Renderer（GPUI）、Host 服务层、内核全部 Rust。
   - 2026-12-28 进展：已落地 `W3-08a`（内置 `RustWorkflowEngine`）、`W3-08b`（`RustPluginHost` 零 Node 插件能力沙箱）、`W3-08c`（`nibi-rs serve` 零 Node 网关/Source Server manifest/内嵌 Folio Desk Web UI）。
   - `nibi.cjs` 仅保留给显式配置 `NIBI_DWF_ENGINE_CMD` 的遗留 JS/TS 工作流兼容、旧 Node 插件宿主、`node_repl` 与既有远端 Node Source Server。
5. **安全与数据**
   - 凭据/令牌/license/cookie 永不写入日志、对话或版本控制；日志导出必须脱敏。
   - 遥测端点遵守 2026-11-05 决定：只允许 NIBI 自有或空，禁止上游端点。
   - 数据目录、任务索引、插件信任/撤销、分享/反馈权限均 fail-closed。
6. **发布策略**
   - 沿用 2026-10-18 决策：预收入阶段不购买代码签名证书，保持 unsigned beta；签名脚本/证书只放本机或
     CI Secret，购证触发条件（公开收费/大规模学生分发前）到达后接入。
   - 更新包完整性校验（sha256/sha512、blockmap、manifest 签名位）不可省略。

---

## 2. 审计快照（2026-12-28）

| 维度 | 现状 | 证据/说明 |
|---|---|---|
| GPUI 规模 | 约 193,105 行 Rust / 168 个 `.rs` 源文件（含测试）；`app/render/*` 8 子模块共 15,102 行 | `apps/nibi-desktop-gpui/src`（2026-12-28 Wave 3 完成后统计；原 13,335 行单文件 `app/render.rs` 已拆分为 `mod`/`topbar`/`sidebar`/`conversation`/`composer`/`inspector`/`modals`/`artifacts`） |
| 前向协议 | 95 个 dispatch endpoint 中调用 42 个（44%） | `kernel/crates/protocol-nibi/src/server.rs:725-1127` |
| V4 命令 | 36 个全部有包装；W1-07/W1-08 补齐交付/模型/模式/引用/执行 ID 与 `worktreeCreation`/`targetCwd` | `schema/nibi-commands.json`、`kernel.rs` |
| 反向请求 | W1-01/W1-02 已由路由器统一应答或显式拒绝；Wave 3 `reverse.rs` 复用 `bots::parse_*` 校验 `bot/channel/reply` 与 `topic/resource/read` | `src/reverse.rs`、`src/credentials.rs`、`src/bots.rs` |
| 出站通知 | W0-08/W1-01 已补 lifecycle/telemetry 与反向取消通知；W2-05 补 `workflowRun.*` 增量消费 | `kernel.rs`、`notifications.rs`、`reverse.rs`、`model.rs` |
| 测试 | GPUI **557 passed; 0 failed; 3 ignored** + `fake_kernel_contract` **7 passed** + `package.test.mjs` **6 passed**；Kernel：`nibi-kernel-cli` **425 lib passed**、`nibi-kernel-net` **43 unit + 11 integration passed**、`nibi-kernel-tools` **432 passed** | 含 W2-12（10 语种/双写/WCAG 2.1/快捷键/菜单托盘通知）、Folio Desk UI（4 项）、W3-01（`remote_workspace` 9）、W3-03（`qr_code` 8 + `relay_v2` 12 + `relay_view` 2）、W3-04/05（`bots` 7 + `cloud_config` 2 + `actions::bots` 1）、W3-08b/06/07（`plugin_host_rust` 6 + `workspace_tabs` 5 + `perf_telemetry` 4）、`http` 4 与 `kernel` `dwf_rust_engine` 15 / `serve_tests` 10 / `workflow_authoring` 增补单测；无真实物理窗口 UI/在线联调 E2E |
| CI | Windows/macOS/Linux `fmt/clippy/test/build --locked` + supply-chain（`cargo deny`/`cargo audit`）+ `package.test.mjs`；`5d1f2b52` 中 Windows/Linux/supply-chain 全绿（`zbus` `5.19.1`/`6.9.0` 修复 `RUSTSEC-2026-0724`，`split_xdg_data_dirs` 修复 Windows 路径测试），`macos-latest` 因 GitHub 托管 arm64 runner 容量排队 15m 被取消 | `.github/workflows/gpui-desktop.yml`、`.github/workflows/gpui-desktop-package.yml`；runs `52434932329` / `52434932240` / `52434932324` |
| 原生壳 | W2-01 + W2-11 + W2-12 已完成托盘/菜单/通知/快捷键纯修饰键过滤/自动更新/10 语种全本地化；W3-06 `WorkspaceTabRegistry` 已落库（`max` 未读、`QuitBarrier`、隐藏降频、指数退避熔断，标签 UI 待接线） | `native_shell.rs`、`shortcuts.rs`、`window_state.rs`、`task_notifications.rs`、`app/menus.rs`、`updater.rs`、`workspace_tabs.rs` |
| 设置 | W2-12 落地宣纸书案五卡主题画廊、布尔 `highContrast`/`reducedMotion`、字号/缩放步进与 10 语种本名选择器（`ZH_CN`/`EN_US` 各 611 唯一键）；Wave 3 在 `RemoteDevices` 分区组合远程设备、Relay V2 设置与 Bot/云场景面板 | `settings_nav.rs`、`app/settings_view.rs`、`app/remote_view.rs`、`app/relay_view.rs`、`app/bots_view.rs` |
| Windows 形态 | W0-04 + W2-11 统一 `NIBI_PRODUCT_VERSION` 与 NSIS 安装脚本；W2-11 CI 修复 `update_install.rs::split_xdg_data_dirs` 兼容盘符冒号 | `main.rs`、`build.rs`、`platform.rs`、`update_install.rs`、`packaging/windows/installer.nsi` |
| 数据目录 | W0-02 已落：`ShellPaths` 统一 `NIBI_STORAGE_DIR`/`NIBI_DATA_BASE_DIR`/`NIBI_SETTINGS_DIR` 与旧 `setting.json.dataBaseDir` bootstrap 映射 | `paths.rs`；见 `docs/desktop/gpui-shell-paths.md` |
| 内核发现 | W0-03 已落：优先 exe 旁 `resources/rust-kernel/nibi-rs[.exe]`（macOS 查 `../Resources/rust-kernel`），开发回退源码树/PATH | `paths.rs`、`host/mod.rs` |
| WebView | W2-08 已在 Windows 落 wry 0.58.2 + WebView2 子 HWND 宿主；Folio Desk 改版与 Wave 3 补齐 `browser_modal_blocks_webview` 对新弹出菜单、居中模态、Relay 配对弹窗与 `<960px` 窄屏检查器抽屉的 airspace 遮挡保护 | `src/browser_host.rs`、`src/browser_preview.rs`、`src/app/browser_view.rs`、`src/app/render/inspector.rs` |
| 性能 | W0-09 流式 16 ms 帧合并与 `MarkdownCache`；W3-07 新增 `StartupTimeline`、`PercentileRingBuffer`、虚拟窗口辅助与 NIBI 自有或空遥测端点门禁 | `app/state.rs`、`model.rs`、`src/perf_telemetry.rs` |
| 协议/API 风险 | W0-08 `generateText` 75s 超时与 `resync`/`reconcile`；Wave 3 为 `http.rs` 新增 `execute_no_redirect`，远端探测/Relay/Bot 全部禁用 `--location` 自动重定向 | `kernel.rs`、`model.rs`、`http.rs` |

### 2.1 当前缺口与优先级（2026-12-28 收口状态）

1. **已完成**：W0 全部、W1-01～W1-12、W2-01～W2-12、Folio Desk UI 大改版（`app/render/*` 八子模块拆分）与 Phase 3（W3-01～W3-08a/b/c）纯 Rust 引擎/协议/UI/单测均已落地（见 §5 与 §10）。
2. **剩余工程缺口与真机验证**：
   - `nibi-rs serve --daemon` 多进程 `CrashBudget` 守护循环与进程内 `ReplayLog::publish` 实时事件桥接；
   - `WorkspaceTabRegistry` 多标签 UI 接线与 `cloud_config.rs` / `plugin_runtime.rs` 两处非阻塞 `[P2]` 加固（`execute_no_redirect` 与 `O_NOFOLLOW`）；
   - Windows/macOS/Linux 真实物理窗口人工点验、真实外部 Bot/Relay/CDN 在线联调、真实 NSIS 覆盖安装 E2E；
   - macOS 安装包延期、Windows Authenticode 代码签名证书购买触发条件、以及 GitHub 托管 `macos-latest` runner 容量恢复后补跑 `5d1f2b52` macOS CI。
3. **高风险决策**：WebView2 子 HWND airspace/焦点真机人工点验；遗留 Node sidecar 仅作显式兼容开关；unsigned beta 下的更新信任。

---

## 3. 目标架构

```text
GPUI Native Renderer（apps/nibi-desktop-gpui）
  窗口 / render/* 八子模块 / 五卡主题画廊 / 10 语种 / 远程 / Relay V2 / Bot / 云场景 / 遥测
                    │ Host façade + 事件总线
                    ▼
Rust Host Layer（apps/nibi-desktop-gpui/src）
  原生壳、SQLite 任务索引、文件/Git/Worktree/终端、附件、分享、更新器
  零 Node 扩展：RustPluginHost、RemoteWorkspace、RelayV2、Bots、CloudConfig、WorkspaceTabs
                    │ V4 stdio NDJSON
                    ▼
nibi-rs Kernel（会话/turn/队列/交互/Projection/usage 权威）
  ├── 内置 RustWorkflowEngine（W3-08a，默认零 Node；显式 NIBI_DWF_ENGINE_CMD 兼容旧 sidecar）
  └── nibi-rs serve（W3-02/W3-08c，HTTP/WS V4 网关 + 内嵌 Folio Desk Web/Mobile SPA）
```

### 3.1 代码组织现状

- `apps/nibi-desktop-gpui/src/app/` 已完成模块化拆分：
  - `app/state.rs`：应用/窗口状态、服务实体挂载与构造；
  - `app/actions/*`：会话、队列、Composer、设置、面板、远程、Relay、Bot 等动作；
  - `app/render/`：`mod.rs`、`topbar.rs`、`sidebar.rs`、`conversation.rs`、`composer.rs`、`inspector.rs`、`modals.rs`、`artifacts.rs`（共 15,102 行，原 `app/render.rs` 已删除）；
  - `host/*`、`kernel.rs` 及各独立领域模块（168 个 `.rs` 文件 / 193,105 行）。
- 多窗口共享模型已落入 `workspace_tabs.rs`（待标签 UI 接线）。

---

## 4. Host 服务清单（H01–H24）

| 编号 | 服务组 | 范围与验收要点 | 状态 |
|---|---|---|---|
| H01 | Window Host 与服务装配 | 窗口级 Host façade、服务注册、事件总线、typed request/response | [ ] |
| H02 | 服务通道全集 | file、media-preview、system、terminal、git、git-checkpoint、managed-worktrees、setting、credential、nibi-task、window-controller、nibi-agent、project、task-groups、remote-*、conversation-share、project-sync、file-watcher、oauth、provider-*、usage-stats、client-config/scenes、skills/mcp/plugin sync、plugins、subagents、commands、hooks、memory、output-style、bots、feedback、prompt-attachment-transfer、onboarding-record 等等价能力 | [~] |
| H03 | V4/CLI 桥接与帧分发 | 进程管理/健康检查/重启、订阅/取消订阅、分片重组、rowsRange、ACK、CAS、断线重连、水位续传 | [~] |
| H04 | 反向请求路由 | runtime prefs、reply language、subagents runtime config、provider runtime headers(+cancel)、browser list/execute、topic resource、bot reply、appControl 7 项、automation 5 项 | [~] |
| H05 | session-control / appControl | 12 个 session-control + 4 个 app-control 工具语义、幂等 requestId/retryOf、权限 scope、pending map/timeout | [ ] |
| H06 | 任务索引/项目/分组/未读 | `tasks-index.sqlite`、项目 CRUD/多根、分组、置顶/归档/未读/自动归档、搜索、元数据同步 | [x] |
| H07 | 文件/媒体/Watcher/预览 | 文件树懒加载、`.nibiignore` 搜索、Git 装饰、路径边界/符号链接防护、预览 512KB、Office/PDF/媒体、外部打开/另存/在文件夹显示 | [~] |
| H08 | Git 与 Checkpoint | 状态/diff/暂存/丢弃/分支/比较/提交图/推送/拉取/checkpoint/逐轮回退边界 | [~] |
| H09 | Worktree 管理 | 新建任务 worktree、分叉、失败重试/继续/忽略、列表/清理/prune/reaper、HostQuitBlocker、DB worktree_root | [x] |
| H10 | 终端 | PTY（Windows ConPTY + Unix PTY）、多 tab、resize、退出清理、工作区隔离、Shell 探测、链接、主题 | [x] |
| H11 | 自动化调度 | Cron 规则、automation repo、调度循环、Run Now、20 上限事务、派发重试、目标 session、Bot 投递 | [x] |
| H12 | 附件上传与传输 | begin/chunk/commit/abort、attachmentStat/previewSource、本地零拷贝、远端暂存、PDF 分页、进度/重试/并发 2 | [~] |
| H13 | 会话分享 | 预检/发布/上传/权限/完整性/产物发现/内联图片/工具输出精简/`.nibi-share` 导入/继续对话/Web 落地页 | [x] |
| H14 | Bot 服务 | 飞书/Lark、Telegram、企微、Webhook 配置/验签/SSRF/有界读/投递（W3-04 核心与 UI 已落，待外部真实平台联调） | [~] |
| H15 | 远程工作区/Source Server | SSH/WSL/Docker/Source Server 连接、身份校验、远端探测/管理与无重定向探测（W3-01 已落，待真机远端环境联调） | [~] |
| H16 | R2 Server CLI/daemon | `nibi-rs serve` HTTP/WS V4、`CrashBudget`、manifest、内嵌零 Node Folio Desk SPA（W3-02/W3-08c 已落，待 `--daemon` 守护循环与 `ReplayLog::publish` 实时桥接） | [~] |
| H17 | 手机远控 Relay V2 | 纯 Rust QR、设备 token、`/api/v1/remote/ws2` 分片/CRC/ACK、重连与 `web-remote-replayable` 隔离（W3-03 已落，待外部真实 Relay 在线联调） | [~] |
| H18 | 账号/会员/许可/OAuth | Device Flow、会员状态/WebView 购买桥、License 验签/绑定/刷新、付费插件门禁、JWT 401、回调深链 | [~] |
| H19 | 扩展管理与沙箱 | 插件市场/安装/更新/卸载/恢复内置/审计/信任、MCP CRUD/OAuth/Apps、Skills/Commands/Subagents/Hooks/Memory/Output Style、数据同步、外部导入、Rust/Node 插件沙箱/UI bridge（W3-08b 已落） | [~] |
| H20 | 浏览器与 CUA | 嵌入浏览器 tabs/权限/站点权限/证书/视口/Chrome 数据/设计模式（W2-08）；CUA 引擎/事件/指示器/权限 onboarding/Windows DevHelper 契约（W2-09） | [x] |
| H21 | 预装工具 | 检测/安装/更新/版本、Python/LibreOffice/PDF/转换、Windows entry shim、license 清单、数学建模插件识别（W2-09） | [x] |
| H22 | 反馈/日志/诊断/遥测/资源/存储 | 反馈中心、日志导出/脱敏/保留、崩溃捕获、资源管理器、模型轨迹、存储扫描/清理；W3-07 补 `StartupTimeline`/`PercentileRingBuffer`/严格 NIBI 或空遥测端点门禁 | [x] |
| H23 | 客户端配置/场景/云内容/云同步 | W3-05 补无凭据 `client-config`（TTL/15s）与 `/api/v1/client/scenes` SWR + 推荐条；连同 project-sync、onboarding 仍待线上联调 | [~] |
| H24 | 后台进程监督与生命周期 | W3-06 补 `WorkspaceTabRegistry`/`QuitBarrier`/隐藏降频/`KernelRecoveryPolicy` 退避熔断（待多标签 UI 接线与 `--daemon` 监督循环） | [~] |

> 状态含义：`[~]` 表示已有实现与单测，但仍存在真机联调/守护循环/在线服务或未接线子项；`[x]` 表示核心功能与测试契约均已收口（边界见各专项文档与 §5 状态注记）。
> 状态更新到 Wave 4（2026-12-28）：W2-12、Folio Desk UI 大改版及 W3-01～W3-08a/b/c 已全部落库并通过编译/clippy/单测；真实窗口人工点验、外部 Bot/Relay/CDN 在线联调、`--daemon` 守护循环与 `ReplayLog::publish` 实时桥接仍明确留作 `[~]` / 边界披露。

---

## 5. 分阶段实施任务

### Phase 0：基线与架构收口

**目标**：解决结构性债务与原生壳硬伤，让 GPUI 壳“可发布地运行”，为后续功能移植建立稳定底座。

| 编号 | 任务 | 交付与验收 | 依赖 | 状态 |
|---|---|---|---|---|
| W0-01 | 拆分 `app.rs` 与 Host façade | `app/`、`host/` 模块落地；应用状态/动作/渲染分离；Host facade 与事件总线可测 | — | [x] |
| W0-02 | 统一数据目录与路径解析 | 新增路径模块；主题/设置/任务索引/模型/账号探测统一遵守 `NIBI_STORAGE_DIR`/`NIBI_DATA_BASE_DIR`/`NIBI_SETTINGS_DIR`（兼容 Electron `dataBaseDir` bootstrap 映射）；含迁移/回退测试 | W0-01 | [x] |
| W0-03 | 内核随包发现与布局 | 优先解析 exe 旁 `resources/rust-kernel/nibi-rs[.exe]`；开发模式回退源码树/PATH；发布布局文档化 | — | [x] |
| W0-04 | Windows GUI 形态与进程隐藏 | `windows_subsystem="windows"`；嵌入图标/版本资源；`set_app_identity`/AUMID；所有子进程 `CREATE_NO_WINDOW`（含内核） | — | [x] |
| W0-05 | 单实例、deep link、文件关联 | 命名互斥量/本地 IPC 第二实例转交；`nibi://` 冷/热启动路由；打开文件夹/文件 argv 解析；安装器注册占位 | W0-04 | [x] |
| W0-06 | 优雅退出与进程清理 | `on_app_quit` 异步清理；协议关闭/等待子进程/超时 kill；覆盖 Windows 关机、macOS Cmd+Q、Linux 退出路径 | W0-04 | [x] |
| W0-07 | 日志与崩溃基础 | 内核 stderr 落日志文件；日志目录/保留/脱敏；panic/崩溃捕获钩子；导出日志入口 | W0-02 | [x] |
| W0-08 | 协议稳定性修复 | `generateText` 独立长超时/取消清理/补 `sessionId`；切换会话 `unsubscribe`；记录 `logEpoch/seq` 并接入 `resync`/`reconcile`；补 lifecycle/telemetry 通知消费 | — | [x] |
| W0-09 | 流式渲染与滚动性能 | 每帧合并增量渲染；长会话不全量重建；用户上翻时保持位置；性能基准入 CI | — | [x] |
| W0-10 | fake-kernel 契约测试 | fake `nibi-rs app-server --stdio` fixture：帧/分片/增量/分页/反向请求/CAS/取消/崩溃重连 | W0-01 | [x] |
| W0-11 | CI 三平台与依赖门禁 | Windows/macOS/Linux `fmt/clippy/test --locked`；`cargo deny/audit`；GPUI CI path filter 加入 kernel 协议/共享契约；`test-support` 仅 dev-dependency | — | [x] |
| W0-12 | WebView2 可行性 spike | 时间盒验证 GPUI + WebView2：z-order/尺寸/焦点/DPI/IME/IPC 隔离；输出可集成或替代方案结论 | — | [x] |

**Phase 0 退出门禁 G0**

- release 构建无控制台窗口，含产品图标/AUMID/版本信息；
- 单实例、深链冷/热启动、退出清理、内核随包发现通过自动化测试；
- 设置/任务索引/主题使用统一数据目录；
- 三平台 CI 通过；fake-kernel 覆盖核心协议/反向请求/重连；
- 长会话流式基准达标且不抢滚动；
- WebView2 spike 有书面结论并更新本计划。

---

### Phase 1：核心 P0 闭环（可替代旧桌面日常使用）

**目标**：补齐旧桌面 4.3.0 的 P0 日常能力，满足 `AC-P0-01`–`AC-P0-16`。

| 编号 | 任务 | 交付与验收 | 依赖 | 状态 |
|---|---|---|---|---|
| W1-01 | 反向请求路由器 | pending map/超时/取消；Provider headers、AppControl、Automation 最小协议、Browser list/execute、Topic/Bot 基础应答 | W0-01/W0-08 | [x] |
| W1-02 | Provider runtime headers | `interaction/requestProviderRuntimeHeaders` 应答 + `providerRuntimeHeadersCancelled`；账号型 Provider 真实验证 | W1-01 | [x] |
| W1-03 | AppControl 协议 | 7 个 `appControl/*` 请求路由：项目列表、打开会话、归档/置顶、sessionCreated/Archived、cancel；幂等/请求 ID | W1-01/W1-04 | [x] |
| W1-04 | 任务索引 SQLite 迁移 | `tasks-index.sqlite` 建表/迁移；`gpui-task-index.json` 导入；单实例单写者；元数据同步 | W0-02 | [x] |
| W1-05 | 项目/分组/未读/自动归档 | 项目 CRUD/多根、分组 CRUD/拖拽、置顶/归档、未读权威与查看态、自动归档含取消归档例外、删除全部归档、任务搜索 | W1-04 | [x] |
| W1-06 | 工作区选择与最近项目 | 原生目录选择、首次启动引导、最近项目/最后会话持久化、移除最近项目、写回 `setting.json` | W0-02 | [x] |
| W1-07 | Composer 完整化 | 拖拽入窗；附件上传事务/状态机/进度/重试/取消/并发；PDF 分块与页引用；rich chips/@；提示历史；补齐 10 个命令缺失字段 | W1-01/W0-08 | [x] |
| W1-08 | 受管 Worktree | `createSession.cwd/worktreeCreation`、`forkAssistant.targetCwd`、创建失败重试/继续/忽略、worktree 面板/list/remove/prune、HostQuitBlocker、worktree_root | W1-04 | [x] |
| W1-09 | 终端 PTY | Windows ConPTY / Unix PTY；多 tab、resize、输入、退出清理、工作区隔离、Shell 探测、链接、主题 | W0-01 | [x] |
| W1-10 | 文件/Git/预览深化 | 文件重命名/删除/搜索；Git 丢弃/推送/拉取/日志/checkpoint；PDF/DOCX/XLSX/图片/媒体基础预览；文件链接行号 | W0-01 | [x] |
| W1-11 | 会话生命周期与订阅可靠性 | `session/lifecycle/getState/ensureReady/stop`；idle 回收；会话来源；未读联动；重连后水位恢复 | W0-08/W1-04 | [x] |
| W1-12 | 设置/i18n/无障碍基础 | 完整设置数据结构与持久化；数据目录迁移确认/回滚；四主题+system；字体；zh-CN/en-US 消息目录与键检查；AccessKit role/name 基础 | W0-01 | [x] |

**Phase 1 退出门禁 G1**

`AC-P0-01` 至 `AC-P0-16` 全部通过，具体见第 7 节验收矩阵；其中：
- V4 会话主链路（A–G、HF01–03）与队列/CAS 用例通过；
- 权限/审批/Provider headers 无悬挂；
- 任务/项目/分组/未读/归档与旧桌面数据迁移兼容；
- Composer 附件/引用/拖拽/上传事务通过；
- 文件/Git/终端基础可用；
- 启动/升级/数据兼容满足预算。

---

### Phase 2：完整桌面能力与平台壳（P1）

**目标**：补齐旧桌面 4.3.0 可见功能，达到可并行发布/可切默认的完整度。

| 编号 | 任务 | 交付与验收 | 依赖 | 状态 |
|---|---|---|---|---|
| W2-01 | 原生壳完整 | 托盘/菜单、关闭到托盘、系统通知/声音路由、Dock/Taskbar 未读角标、应用菜单、快捷键自定义与冲突检测、多窗口协调、窗口状态/缩放、`powerSaveBlocker`、帮助/关于/检查更新 | W0-04/05/06 | [x] |
| W2-02 | 完整设置与系统集成 | 全部分区/搜索/跳转、AppSettings 全量、代理/CA、硬件加速、保活、自动归档、窗口尺寸/缩放、设置同步、Onboarding、数据目录迁移体验 | W1-12 | [x] |
| W2-03 | 扩展管理 CRUD/市场 | 插件市场源/安装/启停/更新/卸载/恢复内置/市场增删/风险确认/权限声明/审计；MCP CRUD/OAuth/trust/共享开关；Skills/Commands/Subagents/Hooks/Memory/Output Style CRUD | W0-01 | [x] |
| W2-04 | 插件沙箱与付费门禁 | 插件执行宿主/UI bridge/sampling/app tools、签名/撤销、License `plugins`、Rust/Node 双门禁、工作区信任 | W2-03 | [x] |
| W2-05 | 动态工作流完整 | 会话内 DWF 作者/运行/呈现/transcript/通知、`/workflow` 真实执行、authoring 工具、debugger、Node DWF sidecar 监督 | W1-01 | [x] |
| W2-06 | 自动化/Cron 完整 | 定时任务主视图、调度规则/时区/锚点、Run Now、编辑/历史/结算、20 上限、目标会话与 Bot 投递、调度器崩溃恢复 | W1-04/W1-01 | [x] |
| W2-07 | 分享/同步/导入 | 会话分享创建/预检/上传/权限/完整性/Web 落地页/导入；项目云同步；六类数据同步；外部 Agent 导入；插件创建器；Onboarding Record | W1-01 | [x] |
| W2-08 | 嵌入浏览器与设计模式 | 基于 WebView2/等价方案实现 tabs、权限/站点权限/证书/视口、Chrome 数据导入、本地预览、下载保护、导出/PDF/截图、设计模式 | W0-12 | [x] |
| W2-09 | CUA 与预装工具 | CUA helper/权限 onboarding/PiP/操作横幅/后台输入/operation-event/子代理边界；预装工具检测/安装/更新/shim/license | W0-01/W0-12 | [x] |
| W2-10 | 观测/反馈/存储/资源 | 模型轨迹查看器、完整诊断、资源管理器、存储全 catalog 扫描/清理、反馈中心（草稿/列表/评论/附件/日志/设备快照）、日志导出/保留/脱敏 | W0-07 | [x] |
| W2-11 | 自动更新与打包流程 | manifest/stable-preview/跳过/下载安装/强制更新/LKG/发布后说明/Windows 交接；NSIS/AppImage/deb/rpm/pacman 配置；自动更新状态机 | W0-03/05/06 | [x] |
| W2-12 | 多语言与外观深化 | ja/ko/ru/es/pt/hi/id/tr 懒加载与回退；快捷键录制/系统缩放；系统外观跟随/减少动效/高对比；菜单/托盘/通知本地化 | W1-12 | [ ] |

> **W2-07 状态（2026-12-20）**：已完成并勾选 `[x]`。落地：`src/http.rs`、`src/share.rs`（+V1 格式化器/完整 provenance/阶段进度）、`src/external_import.rs`、`src/onboarding_record.rs`、`src/project_sync.rs`、`src/app/actions/{share,data_sync,project_sync,importing,onboarding_identity}.rs`、`src/app/{share_view,import_view}.rs`；设置「数据同步」「项目」分区、顶栏分享与外部导入浮层、插件创建器入口、深链分享导入队列、引导记录完成/关闭/回填接线；内核补齐 Rust sharedContext 导入记录/attachments/attach 路径。边界：额外预览卡产物发现、Source Server 配对式数据同步、引导记录服务器上传与真实窗口/在线服务人工点验未在本轮完成，详见 `docs/desktop/gpui-share-sync-import.md`。

> **W2-08 状态（2026-12-21）**：已完成并勾选 `[x]`。落地：`src/browser.rs`、`src/browser_preview.rs`、`src/browser_design.rs`、`src/browser_design_source.rs`、`src/browser_data.rs`、`src/browser_host.rs`、`assets/design_runtime.js`、`assets/browser_bridge.js`、`src/app/browser_view.rs`、`src/app/actions/browser.rs`；浏览器面板/多标签/New Tab/本地 HTML 签名预览/权限与站点权限/证书错误与不安全证书开关/响应式视口与缩放/Chrome Cookie 与 LocalStorage 导入/清除数据/下载保护/PNG・PDF・元素截图/设计模式（元素/样式/文本/CSS 变量/变体/幻灯片/源文件写回/撤销重做/热更新/插件门禁）；设置「浏览器」分区、侧栏/顶栏入口与文件树/预览 HTML 打开入口。边界：完整 GPUI 主窗口人工点验、PDF/元素截图 CDP 运行时实测与真实 Chrome Cookie 安装未做；v20 App-Bound native helper、非 Windows 宿主与 JS alert/confirm 桥未实现，详见 `docs/desktop/gpui-browser-design.md`。

> **W2-09 状态（2026-12-21）**：已完成并勾选 `[x]`。落地：`src/preinstalled_tools.rs`（内置/本地 catalog 完整性、7 工具状态与版本、多候选下载/校验/磁盘空间/原子发布、tar.gz 安全解包、路径改写/必需文件/运行时自检/入口脚本与 Windows shim/回滚事务、移除入口、CDN 与 URL 编码、数学建模工具分组、内核 PATH 哨兵）、`src/cua.rs`（operation-event 追踪器、指示器自动隐藏与几何、broker NDJSON/稳定端点、macOS 权限状态与 onboarding 状态机、权限观测解析、PiP 焦点路由、后台输入/子代理边界、Windows runtime manifest 校验与 Helper 配方/握手、内核 CUA env 合成）、`assets/preinstalled_tools_catalog.json`、`assets/preinstalled_tools_licenses.json`、`src/app/{preinstalled_tools_view,cua_view}.rs`、`src/app/actions/{preinstalled_tools,cua}.rs`；Help 菜单「预装工具」入口与浮层（分组/进度/重试/诊断/许可/移除确认）、设置「电脑操控」分区（插件总开关、Composer 入口与完全访问提示偏好、macOS 双权限状态与授权引导、权限观测提示、安全边界）、Composer 常驻入口四层门、主窗口操作横幅/光标提示、内核 `computer-use/operation-event` 与 `v4/cua/permission-observation` 消费、`nibi-rs` 子进程 env（预装工具 PATH + CUA/node_repl 变量）。边界：未做真实 Windows CUA Helper 运行/真实 CUA 操作、macOS Helper `.app` 打包/真机 TCC 引导、真实 CDN 下载与完整主窗口人工点验；GPUI 无 Electron，Windows 打包态 runtime 需 `NIBI_CUA_HELPER_ELECTRON_VERSION` 且 fail-closed；操作横幅/光标是主窗口内浮层而非 OS 顶层透明窗口；PiP 单窗口无跨窗口消费者；Full-access 提示条 UI 尚未渲染；详见 `docs/desktop/gpui-cua-preinstalled-tools.md`。

> **W2-10 状态（2026-12-21）**：已完成并勾选 `[x]`。落地：`src/trajectory.rs`（`cli/debug` + `cli/rollout` 的 `model-io-*.jsonl` 尾窗读取 200 条/32 MiB、任务过滤、搜索）；`src/storage_catalog.rs`（Home + 数据根、11 类分类/保护与清理级别、卷探测与分组、可取消扫描/进度节流/清理计划与安全清理）；`src/resource_monitor.rs`（Windows ToolHelp / Linux `/proc` / macOS `ps` 进程采样、整机归一 CPU/分组、1000 条有界脱敏网络捕获、`process/networkCapture` → `process/networkRequests` 消费、终止边界）；`src/logging.rs`（脱敏规则对齐旧 `logRedaction`/`feedbackPrivacy`、手动日志导出 zip 与回退目录、UTF-16、崩溃 `live/archive` 初始化/归档/保留策略、Windows `MiniDumpWriteDump` 与 panic dump）；`src/feedback.rs`（反馈 HTTP 客户端 create/list/get/comment/upload-credential/OSS multipart/complete、登录门禁与设备快照、工单缓存与草稿/截图持久化）；`src/feedback_archive.rs`（反馈日志归档来源过滤/脱敏/≤32 MiB 上限/CLI 配置投影与 memory diagnostics 采样）；`src/feedback_submit.rs`（截图压缩、提交状态机/取消/日志失败保留工单、补充评论与附件 message_id 绑定）；`src/http.rs`（请求喂入网络捕获）；`src/kernel.rs`（`notify`/`child_pid`）；`src/app/{resource_manager_view,trajectory_view,feedback_view}.rs`、`src/app/actions/{resource_manager,trajectory,feedback,kernel}.rs`；Help 菜单与诊断面板新增模型轨迹/资源管理器/反馈入口、崩溃留档列表与导出日志按钮，主窗口浮层接通资源管理器三 tab、轨迹查看器、反馈中心（登录轮询/提交/列表/详情/补充）；`shortcuts.rs`/`menus.rs`/`actions/native_shell.rs`/`i18n.rs` 同步三项菜单。边界：未做真实窗口人工点验、真实登录账号后端/OSS 上传、Windows 原生 dump 真实触发（macOS/Linux 只留 panic 日志）；截图仅文件对话框无剪贴板/缩略图预览；提交取消不能中断在途 `curl`；macOS 资源采样 CPU 为 `ps %cpu` 口径；网络捕获不覆盖 WebView2/系统级流量；详见 `docs/desktop/gpui-observability-feedback.md`。

> **W2-11 状态（2026-12-28）**：已完成并勾选 `[x]`。落地：`build.rs`/`about.rs`/`logging.rs`/`feedback_archive.rs` 统一产品版本来源 `NIBI_PRODUCT_VERSION`（对齐根 `package.json`）；`src/updater.rs`（SemVer 宽容归一化与比较、stable/preview 渠道、`latest*.yml` 零依赖解析与多语言更新说明块、严格 Linux 包形态过滤、可取消流式 `curl` 下载与常量时间 SHA-512/SHA-256 校验、单一所有者状态机、15min/2min 复查、跳过版本、安装目标锁定与安装后更新说明）；`src/force_update.rs`（`/api/v1/client/configs` 2s 超时门禁与 7 天落盘 LKG `force-update-lkg.json`）；`src/update_install.rs`（Windows 随包资源锁清理与 `--updated` NSIS 交接、Linux AppImage 原子替换/无 shell `pkexec`/文件管理器定位回退、`nibi.desktop` 共存对账、退出前交接预判）；`src/app/update_view.rs` + `src/app/actions/update.rs`（渐进式披露顶栏语义胶囊、悬停说明浮窗、三阶段平静弹窗、强更阻断弹窗、更新后非打扰横幅与说明弹窗、设置软件更新折叠详情、动态应用菜单、WebView2 airspace 遮罩补齐）；`packaging/windows/installer.nsi`（`.nibi-install-manifest` 所有权清理、reparse point 防护、卸载保用户文件、快捷方式尊重、数字 PID 日志、协议与右键菜单注册）、`packaging/linux/{deb,rpm,pacman,AppImage}`、`scripts/gpui-desktop/package.mjs` + `package.test.mjs`、`.github/workflows/gpui-desktop-package.yml` 与 `gpui-desktop.yml` 打包测试接入。边界：macOS 安装包与 Squirrel.Mac 按 §0 延期；未做真实窗口人工点验、真实更新 CDN/后端联调与真实 Windows NSIS 覆盖安装 E2E；详见 `docs/desktop/gpui-auto-update-and-packaging.md`。

> **W2-12 与 Folio Desk UI 大改版状态（2026-12-28）**：已完成并勾选 `[x]`（提交 `f53dcd73`）。落地：`src/i18n.rs` + `src/i18n_extra_locales.rs`（10 语种 `OnceLock` 懒加载、`ZH_CN`/`EN_US` 各 611 唯一键、对齐 `packages/shared/src/locale.ts`）、`src/settings.rs`（4.1 降级兼容双写 `uiLocale`/`uiLocalePreference`）、`src/appearance.rs`（布尔 `highContrast`/`reducedMotion`）、`src/theme.rs`（`palette_with_contrast` / `swatch_meta` / WCAG 2.1 对比度测试：常规 ≥4.5:1、高对比 ≥7.0:1）、`src/shortcuts.rs` + `app/actions/native_shell.rs`（纯修饰键与 Esc 取消录制过滤）、`app/settings_view.rs` + `app/actions/settings.rs`（宣纸书案五卡主题画廊、字号/缩放步进、高对比/减少动效开关与 10 语种本名选择器）、`app/menus.rs`/`native_shell.rs`/`task_notifications.rs`（全 10 语种本地化单测）；同时删除 13,335 行单文件 `app/render.rs`，拆分为 `src/app/render/{mod,topbar,sidebar,conversation,composer,inspector,modals,artifacts}.rs`（15,102 行），落地 6 组平静顶栏（四阶段 `chat.workingPhase.*` 指示器、`会话 ⋯` 与 `工作台 ⊞` 弹出菜单）、4px 透明热区可拖拽右侧检查器（320–680px，默认 420px，窄屏 `<960px` 抽屉隐藏 WebView2 子 HWND 防穿透）、居中 `rounded-2xl` 模态抽屉、宣纸书案欢迎台与立体 Composer。W2-11 CI 修复见 `46ec5a59`/`7781f391`。边界：Windows `#[cfg(windows)]` `native_shell.rs` 未读任务提示待补键，真实物理窗口人工点验待执行；详见 `docs/desktop/gpui-i18n-appearance-deepening.md` 与 `docs/desktop/gpui-folio-desk-ui-overhaul.md`。

**Phase 2 退出门禁 G2**

- `AC-P1-01` 至 `AC-P1-19` 通过；
- 原生 E2E：托盘/通知点击/未读清除、单实例、深链、拖放、文件对话框、剪贴板、多显示器 DPI；
- 无障碍树快照与 zh/en 关键路径校验；
- 插件/市场供应链安全评审通过；
- 安装包 smoke 与更新状态机在 Windows/Linux 通过（macOS 按既定范围）。

---

### Phase 3：远程工作区、手机远控与高级能力（P2）

| 编号 | 任务 | 交付与验收 | 依赖 | 状态 |
|---|---|---|---|---|
| W3-01 | 远程工作区（SSH/WSL/Docker/Source Server） | 连接向导、设备/profile、身份校验、远端安装/更新/重装/停止、远端项目浏览、远端会话/文件/附件/终端/Git、Provider Provisioning、自动重连/Renderer 重挂、迁移报告 | W1-01/W1-04 | [x] |
| W3-02 | R2 Server CLI/daemon | `nibi-rs serve`/`--daemon`/status/stop/restart/manifest、Supervisor/CrashBudget、平台服务模板生成 | W3-01 | [x] |
| W3-03 | 手机远控 Relay V2 | 纯 Rust QR、设备/终端 token、ws2 分片/CRC/ACK、app bridge attachment、移动 Web、重连、JWT 门禁 | W1-01 | [x] |
| W3-04 | Bot 与群协作 | 飞书/Lark、Telegram、企微、Webhook；私聊/群协作/topic/@/卡片/验签/SSRF/有界读/投递 | W2-06 | [x] |
| W3-05 | 云内容/场景/客户端配置 | client-config（TTL/15s/无凭据）、client-scenes（SWR）、推荐位 | W2-07 | [x] |
| W3-06 | 多窗口/多 workspace 与韧性 | `WorkspaceTabRegistry`、`max` 未读、`QuitBarrier`、窗口隐藏暂停、`KernelRecoveryPolicy` 退避熔断 | W2-01/W0-06 | [x] |
| W3-07 | 完整性能/遥测边界 | `StartupTimeline`、`PercentileRingBuffer`、虚拟窗口辅助；遥测端点严格仅 NIBI/空 | W2-10 | [x] |
| W3-08 | 零 Node 替代（分轨道 `W3-08a/b/c`） | `W3-08a` DWF 纯 Rust `RustWorkflowEngine`、`W3-08b` `RustPluginHost` 零 Node 插件沙箱、`W3-08c` `nibi-rs serve` 内嵌零 Node Folio Desk Web/Mobile SPA | W3-01/W2-04/W2-05 | [x] |

> **Phase 3 状态（2026-12-28）**：核心实现、接线与单元测试已全部完成并勾选 `[x]`（提交 `5d1f2b52` 与 `a6e4b699`）。落地：内核侧 `kernel/crates/cli/src/dwf_rust_engine.rs`（`W3-08a`，默认零 Node 执行 DAG/`question`/`hole`/`amend`/JSONL，`NIBI_DWF_ENGINE_CMD` 保留遗留兼容）+ `kernel/crates/tools/src/workflow_authoring.rs`（归一化 `display`/`adjustable_settings`）+ `kernel/crates/net/src/tcp.rs` + `kernel/crates/cli/src/serve/*`（`W3-02`/`W3-08c`，HTTP/WS V4 网关、`CrashBudget`、Source Server manifest、内嵌零 Node Folio Desk Web/Mobile SPA）；GPUI 侧 `remote_workspace.rs`/`app/{remote_view.rs,actions/remote.rs}`（`W3-01`，9 项单测）、`qr_code.rs`/`relay_v2.rs`/`app/{relay_view.rs,actions/relay.rs}`（`W3-03`，8+12+2 项单测）、`bots.rs`/`cloud_config.rs`/`app/{bots_view.rs,actions/bots.rs}`（`W3-04`/`W3-05`，7+2+1 项单测）、`plugin_host_rust.rs`（`W3-08b`，6 项单测）、`workspace_tabs.rs`（`W3-06`，5 项单测）、`perf_telemetry.rs`（`W3-07`，4 项单测），并在 `http.rs` 新增 `execute_no_redirect` 供远端探测/Relay/Bot 禁用 `--location`。剩余边界：`nibi-rs serve --daemon` 多进程守护循环与进程内 `ReplayLog::publish` 实时桥接、`WorkspaceTabRegistry` 多标签 UI 接线、真实物理窗口人工点验、外部 Bot/Relay/CDN 在线联调、macOS 安装包延期、Windows Authenticode 代码签名购买触发条件，以及 `5d1f2b52` CI 中 GitHub 托管 `macos-latest` runner 容量排队取消（Windows/Linux/supply-chain 全绿）；详见 `docs/desktop/gpui-phase3-zero-node-rustification.md`。

**Phase 3 退出门禁 G3**

- `AC-P2-01`–`AC-P2-12` 通过或经产品确认延期；
- 远程工作区 RDUX 用例、Relay 配对/弱网/重连 E2E、Bot 渠道用例通过；
- 安全评审：WebView/插件沙箱/IPC 白名单/路径遍历/凭据脱敏/分享完整性；
- 未核实项（白板/树图启用状态、Chrome/Edge 扩展桥、R3 实现子集、parity 残留项）已逐项核实并记录结论。

---

### Phase 4：发布切换与 Electron 退役

| 编号 | 任务 | 交付与验收 | 依赖 | 状态 |
|---|---|---|---|---|
| W4-01 | 安装包流水线 | Windows NSIS（unsigned beta，预留签名钩子）；Linux AppImage/deb/rpm/pacman + `.desktop`/图标/协议；macOS 打包策略确认；CI 分平台打包 | W2-11 | [ ] |
| W4-02 | 更新器与发布服务 | manifest/渠道/灰度/强制更新/LKG、sha512/blockmap 完整性、Windows 安装交接、失败回滚/提示、更新后说明 | W2-11/W4-01 | [ ] |
| W4-03 | 安装/升级 E2E | 安装、覆盖安装、卸载、升级、快捷方式/AUMID、保留用户文件、更新下载/校验/取消/重启安装 | W4-01 | [ ] |
| W4-04 | 签名接入（可用时） | `signtool` 两段签、`verify`、macOS 公证/硬运行占位；证书只放本机/CI Secret；购证触发条件记录 | W4-01 | [ ] |
| W4-05 | 合规与产物门禁 | 产物哈希、SBOM、THIRD-PARTY-NOTICES、第三方许可、发布说明三层同源门禁 | W4-01 | [ ] |
| W4-06 | 并行发布与回滚 | Electron 4.3.0 保持可用；GPUI 灰度/beta；回滚脚本/数据兼容验证；崩溃与更新指标观测 | W4-02 | [ ] |
| W4-07 | 默认切换与退役 | 满足全部门禁后切换默认分发；旧 Electron 壳退役清单；迁移/升级说明与用户沟通 | W4-03/05/06 | [ ] |

**Phase 4 退出门禁 G4**

- 三平台（按范围）安装/升级/卸载 E2E 通过；
- 更新包哈希/完整性/回滚通过；unsigned beta 交接文案与 SmartScreen 说明齐备；
- P0 + P1 + 约定 P2 子集全绿；
- 发版节奏门禁满足（≥8 新功能、≥8 修复、≥14 天）。

---

## 6. 代码与工作流规范（实施约束）

1. **分支**：在 `feat/gpui-desktop` 顺序推进，每个里程碑经独立审查至 ACCEPT 后提交推送并在 CI 验证通过，最终按既有流程合入 `main` 再发版。
2. **本地验证**：不跑旧仓库全量/受影响测试（避免黑框控制台）；在 GitHub Actions 跑 CI。
   GPUI 本地验证命令：`cd apps/nibi-desktop-gpui && cargo fmt && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked`。
3. **提交前**：pre-push hook 会跑检查与 `test:unit:affected`；等待上一次 push 的 CI 完成后再 push。
4. **GPUI 模式**：沿用现有 `cx.spawn`/`cx.listener`/`TextareaState`/`cx.notify()` 约定；新模块配单元测试。
5. **数据兼容**：任何 `tasks-index.sqlite`/`setting.json`/数据目录迁移必须可回滚，先读后写，原子替换，失败不破坏旧数据。
6. **错误处理**：取消/超时/重连路径必须清理 pending map、编辑锁、临时文件、子进程；禁止泄漏锁与监听器。
7. **文档同步**：改变协议/行为时同步 `docs/`、`apps/nibi-desktop-gpui/README.md` 与本计划状态；不保留过期“已完成”声明。

---

## 7. 验收矩阵

### 7.1 P0（16 项，核心日常）

| 编号 | 模块 | 验收标准 | 关键依赖 |
|---|---|---|---|
| AC-P0-01 | 应用壳、单实例、深链、窗口 | 单实例锁/二开转交；`nibi://` 路由（OAuth/支付/分享/打开文件夹）；窗口尺寸恢复/最小尺寸/关闭退出/`powerSaveBlocker`/崩溃重启；基础菜单/快捷键；RDUX 与 desktop-auth-config 用例通过 | H01/H24 |
| AC-P0-02 | V4 会话主链路 | 新建/发送/流式/停止/重试/编辑已发送（含文件回退）/分叉/重命名/删除/重启/压缩/目标/计划/侧聊/分页；断线重订阅、分片、幂等；A–G、HF01–03 通过 | H03/nibi-rs |
| AC-P0-03 | 队列与多端一致性 | 锁/编辑/重排/立即发送/删除/自动续跑/held queue 确认/followup/CAS stale；BGV/队列用例通过 | H03/H06 |
| AC-P0-04 | 权限、审批与交互 | 权限四选项+freeText+切自主/完全访问二次确认；项目级审批；AskUser 自动结束/暂停（5min/60s/300s/snooze）；ExitPlanMode；Hook 审核/信任/撤销；Provider headers 及取消不悬挂 | H04 |
| AC-P0-05 | 模型与 Provider 核心 | 37 模板添加/更新密钥/默认/删除/连通性；模型搜索/切换/思考档位/模式/followup/草稿模型；错误/重试/上下文/缓存/breakdown；Gemini/OpenRouter/Anthropic 元数据不丢 | H04/H18 |
| AC-P0-06 | 任务/项目/分组/未读/归档 | 项目 CRUD 与多根、项目/分组/最近列表、分组 CRUD/拖拽、置顶/归档/取消归档/删除全部归档/永久删除预览、来源标记、未读与查看态、自动归档（取消归档不被自动归档）；GRP/PD/unread 用例通过 | H06 |
| AC-P0-07 | Composer 输入与上下文 | 附件状态机（选择/粘贴/拖拽/路径/进度/重试/取消/并发 2）、附加目录 ≤256、草稿恢复、@ 提及、选区引用/批注、增强提示、slash、提示历史、回复语言、记忆开关、共享会话导入 | H12 |
| AC-P0-08 | 文件树、文件操作与基础预览 | 懒加载/Watcher/搜索/Git 状态/sticky/拖拽/右键；读写/新建/重命名/删除/另存/在文件夹显示/系统打开；文本 ≤512KB、图片/媒体、行号；越界/符号链接防护 | H07 |
| AC-P0-09 | Git 基础与变更审查 | 状态分类/diff/暂存/取消/提交/branch 切换与新建/提交图/比较/丢弃/推送/生成提交信息/checkpoint/逐轮回退边界 | H08 |
| AC-P0-10 | 终端 | 底部多 tab、侧栏终端、PTY 创建/输入/resize/关闭/退出、工作区隔离、Shell 探测、链接、主题 | H10 |
| AC-P0-11 | 设置与持久化基础 | P0 字段读写、原子写/锁、默认/迁移、数据目录迁移确认/失败回滚；4 主题+system、字体、排版 token；设置即时生效 | H02 |
| AC-P0-12 | 多语言基础（zh-CN/en-US） | zh/en 完整键、无硬编码中文、运行时切换、日期/数字、菜单中英；其他语言回退英文 | i18n 资源 |
| AC-P0-13 | 账号登录与凭据 | Device Flow 登录/取消/登出、凭据加密保存（`credential-v2.key`）、重启凭据探测、JWT 过期/401 处理；`desktop-auth-config-e2e-cases.md` 通过 | H18 |
| AC-P0-14 | 用量、诊断与恢复 | 本会话/7/30/全部用量、模型/工具排行、上下文 breakdown/cache、session debug、子进程、网络事件、逐轮用量、日志导出（脱敏）、内核崩溃重启/存储失败/根错误页、界面崩溃重启 | H22 |
| AC-P0-15 | 存储清理与会话永久删除 | `storage/sessionData/measure|purge`、`deletionPreview|Execute`、保护白名单、运行中不可删、失败项、释放字节；存储管理最小入口 | H06/H22 |
| AC-P0-16 | 启动/升级/数据兼容 | 冷启动预算（无白屏、首屏先历史 HF01–03）；旧数据迁移成功、失败可见不损坏；升级后数据根不变；`desktop-e2e-runtime-performance.md`/`startup-critical-path.md` 通过 | H01/H02/H24 |

### 7.2 P1（19 项，完整功能）

| 编号 | 模块 | 验收标准 |
|---|---|---|
| AC-P1-01 | 完整多语言（10 语言） | ja/ko/ru/es/pt/hi/id/tr 懒加载、键完整与回退、切换持久化、登录/分享/远控文案同步；键校验门禁 |
| AC-P1-02 | 完整设置页与 AppSettings | 全部分区/搜索/分组/跳转、快捷键自定义/录制/冲突、代理/CA、硬件加速、保活、关闭托盘、自动归档、通知、窗口尺寸/缩放、设置同步 |
| AC-P1-03 | 插件/MCP/Skills/Commands/Subagents/Hooks/Memory 管理 | 插件列表/详情/启停/配置/校验/卸载/恢复内置/市场增删/全部更新/风险确认/权限声明/审计/工作区同意；MCP CRUD/授权/OAuth/状态/资源/采样/共享开关/trust；Skills/Commands/Subagents/Hooks/Memory CRUD 与同步；外部导入/插件创建器 |
| AC-P1-04 | 插件扩展宿主、UI 沙箱与付费门禁 | 插件隔离宿主、扩展面板/UI bridge/sampling/app tools、市场安装后运行、付费门禁与刷新、升级/降级/撤销 |
| AC-P1-05 | 动态工作流完整 | 会话内 DWF 作者/运行/呈现/transcript/通知、`/workflow`、authoring 工具、保存/恢复/修订/删除/移动、历史、事件/产物/节点/看板、debugger |
| AC-P1-06 | 自动化/Cron 完整 | 主视图/入口、全部调度规则、20 上限与错误码、Run Now、编辑/历史/结算、目标任务与 Bot 投递、生命周期、派发重试/失败、调度器崩溃恢复 |
| AC-P1-07 | 附件全流程与产物 | begin/chunk/commit/abort/read、本地零拷贝、SSH/WSL/Docker 暂存、PDF 20MiB/512KiB 与页引用、粘贴缓存、重试/取消/并发、topic 附件、产物面板与工作流产物 |
| AC-P1-08 | 侧边面板与完整预览 | Side pane 全 tab、完整视图 ⇧⌘F、侧栏终端、PDF/DOCX/DOC/XLSX 预览、图片操作条、共享图片对话框、文件链接行号、预览 512KB/外部打开、独立工作区面板 |
| AC-P1-09 | 受管 Worktree 完整 | 新任务 worktree/起始版本、分叉、失败重试/继续/忽略、面板/list/remove/prune、reaper、移除门禁、HostQuitBlocker、DB worktree_root、文件回退边界、不支持环境降级 |
| AC-P1-10 | 会话分享 | 预检/发布/上传进度/权限/完整性/产物发现/内联图片/工具输出精简/`.nibi-share` 导入/继续对话/深链/Web 落地页 |
| AC-P1-11 | 模型轨迹/诊断/资源/存储/反馈 | 模型轨迹查看器、完整诊断、资源管理器（CPU/内存/网络/存储/终止）、存储全 catalog 扫描清理、日志导出/保留/脱敏/归档/本地工单、反馈中心 |
| AC-P1-12 | 自动更新与安装器 | manifest/渠道/跳过/显式下载安装/自动下载安装/强制更新/LKG/发布后说明/悬停说明/15min+2min 复查/Windows 交接/Linux 包更新 |
| AC-P1-13 | 桌面外壳完整 | 托盘/托盘菜单、关闭到托盘、Dock/Taskbar 未读角标、通知/声音路由、应用菜单全项、系统打开/另存/多编辑器/在文件夹显示/复制路径、聚焦清除未读 |
| AC-P1-14 | 嵌入浏览器与设计模式 | Side pane 浏览器 tabs、权限/站点权限/证书/视口、Chrome 数据导入、本地预览、下载保护、导出/PDF/截图、New Tab、设计模式（变体/元素截图/导出/热更新/撤销重做） |
| AC-P1-15 | 电脑操作（CUA） | Helper 安装/权限 onboarding/PiP/Windows DevHelper、操作横幅与光标旁提示、后台输入、operation-event、子代理 CUA 边界、CUA 设置 |
| AC-P1-16 | 预装工具 | 帮助菜单入口、检测/安装/更新/版本、Windows entry shim、Python/LibreOffice/PDF/转换、license 清单、数学建模插件识别、会话内可用 |
| AC-P1-17 | 数据同步/项目同步/外部导入 | 六类数据同步导出/导入、Project Sync 创建/加入/上传/拉取/冲突/50MB/备份、外部 Skills/Commands/MCP/Plugins 导入、Onboarding Record |
| AC-P1-18 | 远程工作区基础（SSH/WSL/Docker/Source Server） | 连接向导、设备/profile、身份校验、远端安装/更新/重装/停止、远端项目/会话/文件/附件/终端/Git、Provider Provisioning、自动重连/Renderer 重挂、迁移报告 |
| AC-P1-19 | Provider 完整设置、轨迹与许可展示 | 设置页模型与 Provider 双栏、family/domain、默认模型、模型 I/O 保留、账号 Provider 鉴权、上下文/输出 token、模型轨迹、许可/会员入口与付费插件覆盖提示 |

### 7.3 P2（12 项，生态/高级）

| 编号 | 模块 | 验收标准 |
|---|---|---|
| AC-P2-01 | 手机远控（Relay V2 + 移动 Web） | 桌面配对二维码、设备/终端 token、`/api/v1/remote/ws2`、分片/CRC/ACK、app bridge attachment、workspace-list/实时同步/队列/交互/主题/窄屏/历史栈/PWA、弱网重连、JWT 门禁 |
| AC-P2-02 | Bot 与群协作渠道 | 飞书/Lark、Telegram、微信、Webhook 配置绑定、私聊/群协作/topic/@/命令/卡片/流式可靠性/附件/投递/过期回退/ingress |
| AC-P2-03 | 云内容/场景/客户端配置 | Client Config（TTL/timeout/无凭据）、Client Scenes（SWR）、Cloud Content、Marketing Touch、推荐位 |
| AC-P2-04 | R2 Server CLI/daemon | `nibi serve`/`--daemon`/status/stop/restart/update/uninstall、Supervisor/Server Core、平台服务管理、崩溃退避、data root、ingress token、compat manifest、linux x64/arm64 |
| AC-P2-05 | Source Server 高级 | 迁移报告导出/放弃/重试、ControllerProjection 多窗口/多 tab 聚合、tabs/unread/active session 同步、单 owner 流渲染与快照预算、远端不支持项显式降级 |
| AC-P2-06 | 插件市场生态完整 | 官方 CDN 市场/个人市场/Claude marketplace 兼容/插件目录/签名与撤销/来源失败停用/审计/全部更新/风险确认/配置校验/插件 UI 能力 |
| AC-P2-07 | 项目云协作完整 | 创建/加入/成员/权限、上传/拉取/版本/冲突、备份恢复、50MB/断点、状态/活动 |
| AC-P2-08 | 多窗口/多 workspace 与平台深度 | 多 workspace tab、窗口聚合控制器、独立面板、窗口隐藏暂停、窄窗口/移动布局、高 DPI、Windows caption/Linux DE 适配 |
| AC-P2-09 | 性能与可观测性完整 | 启动关键路径、资源采样、TTFT/heap/action trace、性能预算门禁、长会话虚拟化、窗口隐藏暂停 |
| AC-P2-10 | 崩溃恢复与进程韧性 | 崩溃恢复/重启、Host/CLI 检测/重启、子进程清理、退出屏障、数据库启动恢复、更新中断恢复、Source Server 恢复策略 |
| AC-P2-11 | 工程与发布/质量基线 | Win/Linux 安装包与 Source Server 产物、更新 manifest、单测/集成/E2E/case 对齐/性能回归、可选能力、bundle 体积、日志/崩溃符号 |
| AC-P2-12 | 仅设计/延期项（不纳入硬验收） | 语音输入、分享历史/撤销/TTL、原生 Office 编辑/批注/PPTX、CUA 接管/Linux、Chrome/Edge 扩展桥、常驻插件 UI、macOS 安装包与 Source Server mac/win、Windows Authenticode——需产品确认后立项 |

### 7.4 通用验收门禁

- 所有 `v4/command` 带 `commandId/clientId`；会话命令带 `baseRevision/baseLogEpoch`；ACK 状态正确消费；未知方法 `-32601` 不崩溃。
- 每个 CLI 反向请求被应答或显式拒绝；取消/超时后无 pending 泄漏；`providerRuntimeHeadersCancelled` 有测试。
- 路径 canonicalize 限根、符号链接不越界；凭据不落明文 UI/日志/导出；分享/反馈/日志保留符合文档；插件/市场/Hook/MCP 信任先于执行。
- Windows 优先、Linux 次之；原生集成逐平台验证；数据目录/中文路径/控制台隐藏必须实测。
- 每个模块附对应 case 编号与测试证据；未核实旧项在 `docs/upstream-parity-report.md` 状态表更新。

---

## 8. 测试、CI 与发布门禁

### 8.1 测试分层

1. **纯逻辑单测**：现有 89 active 测试保留并扩展；新增解析/状态机/路径安全用例。
2. **协议契约测试**：fake `nibi-rs app-server --stdio` fixture 驱动 `KernelClient`，覆盖完整帧/分片帧/CRC/增量/分页/反向请求/CAS/取消/崩溃重连。
3. **Host 契约测试**：tasks-index SQLite 迁移、设置原子写/锁、数据目录迁移、路径边界、权限/信任/撤销、自动化解算。
4. **无头 GPUI 测试**：启用 `gpui-kit/test-support`（仅 dev-dependency），`TestAppContext`/`VisualTestContext` 覆盖主界面、侧栏筛选、Composer Enter/Shift+Enter/IME/mention、审批卡、主题切换、错误重连；关键画面截图快照。
5. **无障碍测试**：AccessKit 树断言 role/name/state/focus/action；键盘遍历、对话框焦点陷阱、输入/菜单/通知可读。
6. **原生 E2E**：Windows 必跑；macOS/Linux 发布前跑；覆盖冷启动到首帧、单实例、深链冷/热启动、OAuth 回跳、打开文件夹、拖文件入窗、原生文件对话框、剪贴板、通知点击、托盘/close-to-tray/退出、多显示器 DPI、睡眠唤醒。
7. **打包/升级 E2E**：安装、覆盖安装、卸载、升级、更新下载/校验/取消/重启安装、强制更新、保留文件、快捷方式/AUMID 一致性。
8. **性能基准**：启动到内核 Ready、首帧、10k 行会话渲染、每秒 50–100 delta 流式 CPU/frame time/内存、Markdown 解析、输入延迟、图片解码内存、GPU 设备丢失恢复。

### 8.2 CI 门禁

- PR 静态：Windows/macOS/Linux 三平台 `fmt`、`clippy -D warnings`、`test --locked`、`cargo deny check`、`cargo audit`。
- 禁止同时解析出两套 GPUI 后端（`gpui` + `gpui-fast`）的依赖检查。
- GPUI CI 路径过滤加入 `kernel/crates/protocol-nibi/**`、共享 V4 schema、`packages/shared` 协议相关文件。
- 独立 `gpui-desktop-package.yml` / release workflow：分平台打包、签名（可用时）、更新 manifest、安装器 smoke、产物哈希/SBOM/许可。
- 上传安装包与测试报告；不依赖本机跑旧仓库全量测试。

---

## 9. 风险、决策与未核实项

| 风险/决策 | 影响 | 应对/状态 |
|---|---|---|
| WebView2/WebView 缺失 | 阻塞浏览器、MCP Apps、插件 UI、会员 WebView | `W0-12` 先 spike；若不可行，评估独立 WebView2 子窗口/wry/CEF 混合架构 |
| Node sidecar 边界 | DWF/插件宿主/Source Server 仍非 Rust | 过渡保留并显式记录；零 Node 以 `W3-08` 独立交付 |
| 数据目录/任务索引分叉 | 与 Electron/内核并发写冲突 | `W0-02`+`W1-04`；单实例保护；禁止 `gpui-task-index.json` 作为最终权威 |
| 流式全量重渲染 | 长会话卡顿、抢滚动 | `W0-09` 增量/帧合并/保持滚动位置 + 基准 |
| `app.rs` 单体 | 多窗口/测试/并行开发困难 | `W0-01` 模块化；先抽状态/动作/Host façade |
| 托盘/深链/菜单平台缺口 | 原生集成无法只靠 GPUI 核心 | 原生 crate/平台 API；Windows `register_url_scheme` 未实现，需自建协议注册与 IPC |
| GPUI 版本锁定 | 升级 0.3.0/kit 1.0.0 或切 `gpui-fast` 可能回归 | 固定版本 + 升级回归门禁；`gpui-fast` 当前未启用，不当作现有能力 |
| unsigned beta | SmartScreen/AppLocker 限制，签名脚本缺失 | 沿用 2026-10-18 决策；购证触发后接入两段签；更新包必须做完整性校验 |
| 未核实项 | 白板/树图启用状态、Chrome/Edge 扩展桥、R3 Source Server 实现子集、parity 残留项 | Phase 1/2 开始前逐项核实并更新 parity 状态表，不纳入首轮硬验收 |

---

## 10. 执行记录

| 日期 | 事件 | 备注 |
|---|---|---|
| 2026-12-20 | 完成三路只读审计并落盘本计划 | 基线 `fc06f8a6`；详见第 2 节 |
| 2026-12-20 | 同步文档与记忆漂移审计 | 修正 README/架构/parity/desktop 文档中的过期声明（Build 命令、数据目录、范围说明、parity 事实）；正式文档死链 0（`apps/nibi-cli/packages/core/tests/fixtures/memory` 下 4 条示例链接为测试夹具，非文档入口）；记忆 335 条断链 0 |
| 2026-12-20 | W0-12 WebView2 spike 完成 | 结论：GPUI `NativeView` 仅 macOS；`Window` 实现 `HasWindowHandle` 可取 HWND，推荐子 HWND 嵌入（webview2-com/wry），airspace 需弹层隐藏策略；见 `docs/desktop/webview2-spike.md` |
| 2026-12-20 | W0-02/03/04 完成 | 新增 `src/paths.rs`（`ShellPaths`，统一 `NIBI_*` 与 `dataBaseDir` bootstrap 映射，6 组路径单测）；内核发现优先 `resources/rust-kernel`；release `windows_subsystem`、图标/版本资源、AUMID、子进程 `CREATE_NO_WINDOW`；`cargo fmt/clippy/test` 通过（99 passed / 3 ignored） |
| 2026-12-20 | W0-08 协议稳定性完成 | 内核 `workspace/generateText` 增可选 `sessionId`（`GenerateTextRequest.session_id` → `RequestOptions.session_id`，GPUI「增强提示」传当前会话、git 提交信息不传）；GPUI `generateText` 独立 75 s 超时，超时后尽力 `cancelGenerateText`；会话切换/新建 `unsubscribe`，记录订阅 ack 的 `logEpoch` 与帧 `seq`，缺口/订阅失败走 `resync`（失败回退重新订阅），`sessions-index` 快照/列表变化走 `reconcile` 清理已删除会话；消费 `session/lifecycle/changed` 与遥测通知（诊断面板展示 + 内存有界 64 条）；GPUI 单测 110 passed / 3 ignored，kernel `nibi-kernel-protocol-nibi` generate_text 6 passed |
| 2026-12-20 | W0-01 拆分 `app.rs` 与 Host façade 完成 | `app.rs` 拆为 `app/mod.rs`（共享类型/待发送附件引用/测试）+ `app/state.rs`（`NibiDesktopApp` 字段与 `new`）+ `app/actions/*`（13 组 196 个方法）+ `app/render.rs`（单一 `Render` 实现与产物图表辅助，视图级细分留下阶段）；`host/mod.rs` Host façade（路径/工作区/内核进程/generation 事件转发）+ `host/bus.rs` 广播事件总线，含单测；`src/notifications.rs` 投影 lifecycle/telemetry；`cargo fmt`/`clippy --all-targets -D warnings`/`test --locked` 通过（110 passed / 3 ignored） |
| 2026-12-20 | W0-05 单实例/深链/启动参数完成 | 新增 `src/launch.rs`（按 Electron `desktopDeepLinkUrl.ts` 解析 `nibi://` 四类路由、拆分 argv/多轮编码、`--open-workspace` 盘符引号修正、UNC 拒绝与本地目录校验）与 `src/single_instance.rs`（Windows 命名互斥量 / Unix 文件锁 + loopback IPC `{port, token}` + 3 s 转交重试）；`main.rs` 入口接线、`app/actions/launch.rs` 聚焦窗口并路由（工作区切换；OAuth/支付/分享暂存待 H18/H13）；安装器注册占位与深链路由见 `docs/desktop/gpui-shell-launch.md`；测试 launch 5 + single_instance 4 |
| 2026-12-20 | W0-06 优雅退出与进程清理完成 | `on_app_quit` 同步清理登录子进程/挂起操作/订阅状态并调用 `Host::shutdown_kernel_gracefully(150ms)`（丢弃 stdin 等 EOF、轮询 `try_wait`、超时 kill）；Windows 子进程 attach `KILL_ON_JOB_CLOSE` Job Object（`platform::ProcessJob`）；fake-kernel 测试验证 stdin EOF 触发内核干净退出并留下退出标记 |
| 2026-12-20 | W0-07 日志与崩溃基础完成 | 新增 `src/logging.rs`：`<config_dir>/logs/YYYY-MM-DD.log`（本地时区格式、14 天清理）、内核 stderr 泵线程写入日志、敏感键/Bearer/PEM/连接串脱敏（保留 `max_tokens`/`budget_tokens` 等计数键）、panic 钩子写日志与 `<config_dir>/crash/panic.log`、诊断面板「导出日志」脱敏导出到 `<data_base>/.nibi/export-log/...`（3 天 mtime 过滤 + 凭据/高敏目录跳过）；`main.rs` 最早初始化日志；测试 5 项 |
| 2026-12-20 | W0-09 流式渲染与滚动性能完成 | 会话帧改为 16 ms 合并刷新（`schedule_conversation_refresh`/`flush_conversation_render`）；`ConversationState` 增行级 `MarkdownCache`（`row.delta` 只失效该行并截断重拼后缀，`refresh_markdown` 借用缓存不再克隆整段）；距底部 >24 px 时用户上翻不再强制滚底（新会话/首快照强制底部）；基准单测 2000 行 + 500 delta 实测约 0.67 s、仅重渲染 500 行，增量结果与全量重建一致的回归测试 |
| 2026-12-20 | W0-10 fake-kernel 契约测试完成 | 新增 `tests/fake_kernel_contract.rs`（`harness = false` 自执行双身份，场景由工作区 `fake-scenario.json` 选择）：覆盖请求/反向请求、完整帧/乱序分片重组/增量帧、lifecycle/telemetry/storageState 通知、rowsRange 分页、reconcile、resync/unsubscribe、CAS accepted/stale、generateText/cancelGenerateText、请求超时清理、stdin EOF 优雅退出、崩溃后重连；3 个契约用例随 `cargo test` 运行通过 |
| 2026-12-20 | W0-11 CI 三平台与依赖门禁完成 | `gpui-desktop.yml` 扩为 windows/macos/ubuntu 矩阵（fmt/clippy/test/build --locked，Linux 安装桌面构建依赖），新增 supply-chain job（`cargo deny check` + `cargo audit` + 断言 `test-support` 不在 normal/build 依赖）；path filter 纳入 `kernel/crates/{protocol-nibi,protocol-core,kernel-api}/**`；新增 `apps/nibi-desktop-gpui/deny.toml`（与 kernel 同允许集合/来源策略，豁免 5 条无升级路径的 unmaintained 公告）；`build.rs`/winresource 改为 Windows 目标构建依赖 |
| 2026-12-20 | W1-01 反向请求路由器完成 | 新增 `src/reverse.rs`：内核读取线程按 `id`+`method` 分发，统一 `-32601/-32602/-32603` 线形；Provider headers pending map（key=`workspaceKey+sessionId+requestId`）+ 170 s 超时 + `interaction/providerRuntimeHeadersCancelled` 取消，迟到结果丢弃；接入 runtime preferences/readReplyLanguage（参数校验）、`subagents/readRuntimeConfig` 内置回退、browser list 空列表/execute `backend_unavailable`、automation list/check 最小应答、topic/bot 不可用错误、AppControl 7 方法信封校验与 `cancel`/`sessionCreated` ack；见 `docs/desktop/gpui-reverse-requests.md`；fake-kernel 新增 8 条反向请求契约用例 |
| 2026-12-20 | W1-02 Provider runtime headers 完成 | `interaction/requestProviderRuntimeHeaders` 严格校验（accountAccess/账号访问/64 位指纹）、后台解析并回 `headersApplied`/`requestAuth`；新增 `src/credentials.rs` 只读解密 `enc:v2`（machine/credential-v2.key 或 `NIBI_CREDENTIAL_SECRET`）、`enc:v1` 与明文，缺密钥 fail-closed 且不创建密钥文件；NIBI 4.3.0 内置模板已无账号型 Provider（套餐层下线），以真实 `enc:v2` 加密凭据 fixture 验证 `start-plan` 成功/失败；取消/超时/跨 workspace 隔离单测 6 项；`cargo fmt`/`clippy --all-targets -D warnings`/`test --locked` 通过（136 passed / 3 ignored；fake-kernel 4 passed） |
| 2026-12-20 | W1-06 工作区选择与最近项目完成 | 新增 `src/workspace.rs`：启动解析（显式启动路径 > `lastActiveWorkspace` > 旧 `lastWorkspaceSession`/`lastActiveTabIndex` > `recentProjects`，均无有效目录时首次启动引导并落到 `<dataBaseDir>/.nibi/workspace/default`）；`rfd 0.18` 原生目录选择（Windows IFileOpenDialog / macOS NSOpenPanel / Linux XDG Portal）；`setting.json` 原子读改写 `update_if_changed`，打开/切换写入 `recentProjects`（去重、≤10）+ `lastWorkspaceSession`（保留远端条目）+ `lastActiveWorkspace`/`lastActiveTabIndex`；工作区菜单新增「打开文件夹…」与最近项目「移除」（只删历史、不删目录/会话）；新增首次启动欢迎浮层；见 `docs/desktop/gpui-workspace.md`；`cargo fmt`/`clippy --all-targets -D warnings`/`test --locked` 通过（142 passed / 3 ignored；fake-kernel 4 passed）；`cargo deny check` ok、`cargo audit` 5 条已允许警告 |
| 2026-12-20 | W1-04 任务索引 SQLite 迁移完成 | 新增 `rusqlite 0.41`（bundled）并重写 `src/task_index.rs`：`tasks-index.sqlite` WAL/`busy_timeout=5000`/`foreign_keys=ON`/`synchronous=NORMAL`/`journal_size_limit=64MiB`；幂等建 Node 基础表与 `0001` 冻结列、`0006 task_group_admissions`、`0008 task_purge` 触发器，不写 Node 迁移账本且不提前创建 `project_id`/`worktree_root`/`unarchived_at` 等后续列（Node 打开时可继续按序迁移；已有 Node 库账本与列保持原样）；`gpui-task-index.json` 一次性导入（待办表 + 改名 `.json.migrated`，损坏 JSON 保留不阻断）；`TaskIndex` 按工作区加载，会话列表/快照/delta/新建/分叉/重命名同步元数据到 `tasks`（保留归档/置顶/删除 tombstone）；归档/置顶/删除写 `tasks` 列，切换工作区重载；见 `docs/desktop/gpui-task-index.md`；`cargo fmt`/`clippy --all-targets -D warnings`/`test --locked` 通过（146 passed / 3 ignored；fake-kernel 4 passed）；`cargo deny check` ok、`cargo audit` 5 条已允许警告 |
| 2026-12-20 | W1-03 AppControl 协议完成 | 新增 `src/app_control.rs`：7 个 `appControl/*` 严格信封/输入校验（未知字段、非规范标识符、相对工作区路径即 `invalid_input`）、按 `(callerSessionId, requestId)` 的 4096 条幂等回执（同指纹重放/不同指纹 `conflict`/容量满保旧）、`cancel` 在途取消与 60 s 超时、`AppControlBridge` 异步投递 UI 线程不阻塞读取线程；`TaskIndex` 增 `task_record`（排除 `deleted`/`cli_deleted`）与 `read_projects`（Node `projects` 表；未迁移库投影当前工作区为 Node `legacy-single-root:` SHA-256 项目 id）；`listProjects`（标题/id 过滤）、`openSession`（归档目标 `project.task-not-found`，未归档激活会话并回 `uiTarget:"gpui-main-window"`）、`setSessionArchived`/`setSessionPinned`（任务索引权威，结果 applied/unknown）、`sessionArchived`（归档事实，未知 `forbidden`）、`sessionCreated`（匹配当前工作区时异步 `session/list` 刷新+同步）与 `cancel` 接入 UI 线程动作；`Host` 装配 dispatcher，`KernelClient` 增 dispatcher/router 启动入口；fake-kernel 新增 `app_control_bridge_routes_kernel_reverse_request` 全链路用例；见 `docs/desktop/gpui-app-control.md`；`cargo fmt`/`clippy --all-targets -D warnings`/`test --locked` 通过（153 passed / 3 ignored；fake-kernel 5 passed） |
| 2026-12-20 | W1-05 项目/分组/未读/自动归档完成 | 新增 `src/project_storage.rs`（Node `projectStorage` 0005–0009 迁移与精确 checksum `schema_migration` 账本、`0001_projects` 别名、`reconcileLegacy`、`lastWorkspaceSession` 项目/远端 entry/default 清理、项目多根 CRUD/主根/置顶/重排/软删恢复/任务迁移、`archive_inactive`）与 `src/task_groups.rs`（分组 CRUD/颜色/顺序/成员/移动/ungroup、`task_group_admissions` cron 默认组防回组、`projectGroupedRows` 等价投影）；`TaskIndex` 增 `projects/save_project/delete_project/reorder_projects/move_task_to_project/group_structure/save_group/ungroup_tasks/move_group_node/admit_group_tasks/archive_inactive/unread_at/set_unread/clear_unread_if_matches/set_searchable_text/search_tasks/workspace_path`；`sync_sessions` 补齐项目归属/CLI 列/Node meta 合并保留 `cronAutomationId`/阶段映射/cron 归组；`src/app/actions/tasks.rs` 接入组织面板动作与 gpui 拖拽、未读标记/打开清未读、自动归档调度（5 分钟+启动+设置变更补扫、非终态任务保护、`unarchived_at` 例外）、归档筛选删除全部（确认栏/后台逐个 `deleteSession`/tombstone/失败计数）、正文搜索索引与摘要；`render.rs` 接入「项目与分组…」管理面板（项目多根表单/分组表单/拖拽落点）、侧栏分组视图切换/置顶区分组/空组/未读 `•`/正文命中与摘要/设置自动归档开关与天数/删除确认栏；迁移 0005–0009 账本使 Node 再打开幂等；见 `docs/desktop/gpui-task-index.md`、`docs/desktop/gpui-task-organization.md`；`cargo fmt`/`clippy --all-targets -D warnings`/`test --locked` 通过（159 passed / 3 ignored；fake-kernel 5 passed）|
| 2026-12-20 | W1-07 Composer 完整化完成 | 新增 `src/attachment_upload.rs`（20 MiB/64 片/384 KiB 分块、sha256、`begin/chunk/commit/abort` 续传/取消事务、PDF `%PDF-`/大小校验、transient 错误黑名单）与 `src/prompt_history.rs`（30 条/末尾去重/↑↓ 状态机、按工作区原子持久化到 `<config_dir>/gpui-prompt-history.json`）；`PendingAttachment` 扩为 Ready/Queued/Uploading/Committing/Failed 状态机（内联图片/长文本走 V4 上传，并发 2，500ms 自动重试 1 次 + 手动重试，删除即取消 abort）；`composer.rs` 接入附件队列/事件监听/拖拽/Clipboard 长文本与 Ctrl+Cmd+V/发送门禁；`render.rs` 附属附件状态 chips（进度/失败/重试/移除）、对话 pane 根节点统一 OS drop + drag_over、composer 捕获 ↑↓ 提示历史与粘贴键；`kernel.rs` 补齐 `sendText`（requestedDelivery/modelSelection/mode/planEnabled）、`createSession.firstInput`（mode/planEnabled）、`editUserQuery`（conversationQuotes/modelSelection/attachments 三态）、`editQueueItem`（conversationQuotes/modelSelection/mode/planEnabled）、`sendGoalCommand`（modelSelection/mode/planEnabled）、`sendQueuedNow`（modelSelection）、`stop`（expectedForegroundExecutionId 取 `control.activeWorks`）及 `v4/attachment/*` RPC；PDF 内嵌分页渲染/页引用 UI 按计划归 W1-10，worktree 字段归 W1-08；见 `docs/desktop/gpui-composer.md`；`cargo fmt`/`clippy --all-targets -D warnings`/`test --locked` 通过（168 passed / 3 ignored；fake-kernel 5 passed，含新字段契约断言） |
| 2026-12-20 | W1-08 受管 Worktree 完成 | 新增 `src/worktree.rs`（受管布局 `<dataBaseDir>/.nibi/worktrees/<4位hex>/<repo>`、Git adapter 隔离环境/超时/输出上限、`worktree add --detach`、`carryChanges` staged/unstaged/untracked 与 `.worktreeinclude` 拷贝及失败仅回滚本次 bucket、dirty 拒绝、`listStartRefs`、`prune`、启动期孤儿回收）与 `src/worktree_service.rs`（`WorktreeKernel` 解耦、`KernelSlot`、`WorktreeRemovalGate` 删除租约 + settle + RAII、修复/对账 `v4/commands/query`、`session/releaseUnderDirectory`、创建失败重试/不使用 worktree 继续/放弃恢复草稿、分叉 `targetCwd`、列表/删除/prune/回收）；`project_storage.rs` 增任务预留/撤销/按 worktree 查询并对齐 `resolveDirectories`；`kernel.rs` 增 `runtime/capabilities`/`v4/commands/query`/`session/releaseUnderDirectory`/`send_v4_command_raw` 与 `build_create_session_payload`；`app/actions/worktree.rs` + `render.rs` 接入 composer worktree 开关与起点面板、顶栏「分叉到 worktree」、侧栏创建记录、创建视图/管理面板/退出确认浮层、只读横幅与工作区/组织面板入口；会话发送/分叉/冷订阅经删除门禁；`tests/fake_kernel_contract.rs` 增 worktree 契约用例（capabilities/releaseUnderDirectory/commands query/forkAssistant targetCwd/baseRevision/baseLogEpoch）；见 `docs/desktop/gpui-worktree.md`；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（181 passed / 3 ignored；fake-kernel 6 passed）；跨平台修复：worktree 路径比较支持 realpath 别名（macOS `/var`、Windows 短路径）与缺失目录最长祖先规范化，测试仓库固定 `core.autocrlf=false`；顺带修复 `reverse` provider headers 超时用例的固定 sleep 竞态（改为通道同步） |
| 2026-12-20 | W1-10 文件/Git/预览深化完成 | 新增 `src/documents.rs`（PDF `pdf-extract` 按页抽取 + `catch_unwind`、DOCX `roxmltree` 段落/表格、XLSX 共享/内联字符串与 TSV，25 MiB/256k 字符上限；11 种媒体扩展名识别）与 `src/git_checkpoint.rs`（workspace scope 临时 index + hidden ref `refs/nibi/checkpoints/<hash>/<id>` + `<config_dir>/checkpoints/<hash>/<id>.json`，三态冲突检查/force/restore_to_checkpoint/delete）；`files.rs` 增重命名/删除/另存为工作区 jail、根 `.nibiignore`/`.gitignore`/默认排除模糊搜索、512 KiB 文本/16 MiB 图片/25 MiB 文档/媒体信息卡预览、`path:line[:col]`/多区间/`#Lx-Ly`/`file:///` 链接解析与裸路径 `linkify_file_references`；`attachments.rs`/`artifact_preview.rs` 增 Document/Media 变体；`git.rs` 增 discard/push(自动 upstream)/pull(--ff-only)/提交图/分支比较与 diff；`platform.rs` 增 `reveal_in_file_manager`；`actions/files.rs`+`render.rs` 接入行内重命名/两步确认删除/搜索/另存为/在文件夹显示/行号 `uniform_list` 高亮滚动、会话 `TextView::on_link_click` 文件跳转；`actions/git.rs`+`render.rs` 接入丢弃/推送/拉取/日志/分支比较/检查点与 `GitDiffMode`；见 `docs/desktop/gpui-files-git-preview.md`；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（207 passed / 3 ignored；fake-kernel 6 passed）；`cargo deny check` ok、`cargo audit` 0 漏洞（5 条既有允许警告）；新增测试 15 项（files 4、documents 4、attachments/artifact 各 1、git 3、git_checkpoint 2） |
| 2026-12-20 | W1-11 会话生命周期与订阅可靠性完成 | 新增 `src/session_lifecycle.rs`（`ResumeWatermark`、`should_reclaim_idle_session`、`is_completion_transition`、`SessionUnreadTracker` 纯状态机，7 项单测）；`KernelClient` 增 `session/lifecycle/getState`（校验回包 sessionId、`LifecycleSnapshot` 解析）、`ensureReady`/`stop`/`restart`（60 s 超时、`completed:true` 校验，均只带 `sessionId` 不带 workspace）；`restart_session` 改用 `session/lifecycle/restart`；`subscribe_session` 改为 `ensureReady` → 带 `base` 订阅 → `getState` 校准；`reconnect_kernel` 保存选中会话 `logEpoch+seq` 水位并保留原会话为 `pending_session_to_open`，订阅成功后清水位；`activate_session`/`start_new_session` 切换时补记前台完成并排 2 分钟 `stop` 兜底（仅非选中/非草稿/非运行/无待交互/无后台工作且 `getState` 为 `ready`）；`apply_lifecycle_snapshot` 按 `revision` 丢弃旧观察与 faulted/恢复提示；诊断面板加「刷新」按钮；`model.rs` 增 `read_row_session_source`/`resolve_session_source_hint`/`nibi-session://` 链接与 `MarkdownCache` 会话标题签名失效（2 项单测），`open_message_link` 支持已知会话跳转；`state.rs` 观察窗口激活/可见性，`handle_sessions_index_frame` 实时终态跃迁驱动未读写/CAS 清除，删除会话清理跟踪；fake-kernel 契约增 lifecycle 请求断言（7 项）；见 `docs/desktop/gpui-session-lifecycle.md`；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（217 passed / 3 ignored；fake-kernel 7 passed）；无依赖变更 |
| 2026-12-20 | W1-09 终端 PTY 完成 | 新增 `vt100 0.18.1` 与 `portable-pty 0.9.0`；`src/terminal.rs` 实现 Shell/CWD/环境探测（Windows pwsh→powershell→ComSpec→cmd；Unix SHELL→zsh→bash→sh；macOS PATH 去重补全、UTF-8 locale、CI+TERM=dumb、PowerShell `POWERSHELL_UPDATECHECK=Off`）、有界输出缓冲（1 MiB、合并 Data 通知、退出前等待读取线程短窗口排空尾部输出）、`TerminalService`（create/write/resize/dispose/drain_output/list_ids_under_path/dispose_all/Drop）、`TerminalTab`（vt100 1k 回滚、ANSI 16/256/RGB、bold/dim/italic/underline/inverse/光标、宽字符、跨分片 `ESC[6n` DSR 检测与实际光标位置回复）、按键编码（特殊键/应用光标/修饰参数/Ctrl/Alt/AltGr）、HTTP 链接提取（尾部标点与括号平衡）与跨折行定位、四主题终端 token（浅/深两套 ANSI 配色）与字体栈；`src/app/actions/terminal.rs` + `state.rs` + `render.rs` 接入顶栏「终端」底部多 tab 面板（最小空位编号、项目名标题、收起保活、最后 tab 退出关闭、拖拽调高、尺寸同步、错误条）与侧栏 396px 终端浮层（保活/重启/退出码）、键盘焦点/粘贴/整屏复制/Shift+PgUp/PgDn/滚轮回看、链接下划线+点击打开系统浏览器；切换工作区与退出 disposal；`worktree_service.rs` 删除前终端占用检查（`worktree-in-use/terminal`）与终端创建删除中门禁（`worktree.removing`）；见 `docs/desktop/gpui-terminal.md`；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（192 passed / 3 ignored；fake-kernel 6 passed）；`cargo deny check` ok、`cargo audit` 0 漏洞（5 条既有允许警告）；Windows 本机真实 PTY 测试覆盖 ConPTY DSR 握手/echo/resize/exit/占用查询 |
| 2026-12-20 | W1-12 设置/i18n/无障碍基础完成 | `settings.rs` 扩为完整 P0 `NativeSettings`（语言/终端/代理与 CA/托盘/保活/硬件加速/消息流/工具分组/窗口尺寸/自动更新/数据目录等，旧 locale 兼容、未知字段保留、唯一临时文件原子写、坏 JSON 隔离备份，6 项单测）；新增 `appearance.rs`（`gpui-desktop.json` 四主题+system、界面字号 12–20 默认 14、代码字号 12–20 默认 12、保留未知字段并同步 `codePreview`，3 项单测），`theme.rs` 增 `ThemePreference` 与窗口外观监听，渲染层 `.text_size(px)` 全部改为 `ui_px` + `set_rem_size`，文件预览与 Git 差异经 `code_px` 缩放；新增 `data_root.rs`（清单 machine/v2/workspace、`.migrating-*` 暂存、v2 排除 bootstrap/符号链接、workspace 跳过依赖缓存、凭据真实解密校验、同 key 非覆盖合并、冲突拒绝、machine→v2→workspace 发布与 `PublishUndo` 回滚、bootstrap `dataBaseDir` 原子写，5 项单测）与 `credentials.rs::verify_credentials_file`，设置面板接入选择→确认→复制中→重启生效流程；新增 `i18n.rs`（zh-CN/en-US 各 101 键、系统语言解析、`{name}` 占位符、重复键/键集合/占位符键检查，3 项单测），设置/顶栏/侧栏/首次引导/状态错误文案接入；AccessKit role/name 基础（Application/Navigation/Main/Toolbar/Status/Document/Dialog/Region、按钮标签与输入框 aria_label）；`Cargo.toml` 为 windows-sys 增 `Win32_Globalization` feature；见 `docs/desktop/gpui-settings-i18n-a11y.md`；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（233 passed / 3 ignored；fake-kernel 7 passed）；`cargo deny check` ok、`cargo audit` 0 漏洞（5 条既有允许警告） |
| 2026-12-20 | W2-01 原生壳完整完成 | Windows 托盘（Win32 隐藏窗口 + `Shell_NotifyIconW` + 嵌入 ICO + 右键菜单 + `TaskbarCreated` 重建）与关闭到托盘策略（worktree 创建确认 > 托盘隐藏 > fail-closed 退出；Linux 首次启动迁移标记）；应用菜单（macOS App/Services + 三平台 File/Edit/View/Window/Help，`AppMenuBar` 窗口内渲染，Zoom 边界禁用，生产包才露检查更新）；新增 `shortcuts.rs`（25 条命令、解析/生效/保留键+物理等价冲突/抢绑/恢复默认、GPUI keymap 重建保留组件绑定、录制与冲突二次确认）与设置面板快捷键区；新增 `window_state.rs`（1200×800/480×640、工作区 clamp、最大化恢复尺寸、250 ms 防抖取消、缩放 -3..=5 1.1 步进作用于全部 px/rem）；`task_notifications.rs`（终态/阻塞交互基线、3 秒去重、100 活动上限、声音路由、聚焦抑制、点击唤回并打开会话）；Windows `ITaskbarList3` 未读红点 overlay（抗锯齿 BGRA、Win10/11 layout、9+ 描述、通知关闭清零）；`prevent_idle_sleep` keep awake、`about.rs` 关于模态、检查更新占位提示、i18n 扩至 zh/en 各 203 键；边界：多窗口归 W3-06、macOS Dock/Linux 角标与 Linux 托盘宿主未接、Composer 作用域键位仍由 Textarea 处理、自动更新器未接、真机 UI 未人工点验；见 `docs/desktop/gpui-native-shell.md`；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（260 passed / 3 ignored；fake-kernel 7 passed）；`cargo deny check` ok、`cargo audit` 5 条既有警告；直接依赖新增 `raw-window-handle` 与 Windows `windows 0.62`（锁文件无新 crate 版本） |
| 2026-12-20 | W2-02 完整设置与系统集成完成 | 设置页改为 20 分区/5 组导航（分区记忆 `lastSettingsSection`）、本地化搜索索引（分区入口+已实现设置行、旧打分/多词 AND/平台可见性/20 条上限、回车首项、点击跳转高亮）与分区表单；新增 `settings_nav.rs`/`network.rs`/`app/settings_view.rs`/`app/actions/settings_integration.rs`，删除 render.rs 旧平铺设置块；常规分区落地语言/通知/声音/关闭到托盘/保持唤醒/终端字体/Windows 集成终端 Shell（CMD+Git Bash 探测与循环写回 integratedTerminalShell）/代理模式+HTTP 代理+No Proxy+自定义 CA（选择+保存）/数据目录迁移/硬件加速兼容开关/预览与自动下载更新偏好/打开引导；外观分区主题/字号/缩放(-3..=5)/窗口恢复尺寸显示与恢复默认 1200×800；行为与工具分区工具搜索/增强搜索/回复语言/自动结束/动态工作流/完整模型 I/O；记忆与归档分区全局记忆/自动归档/存储清理入口；快捷键独立分区；Provider/资源/子代理/用量/存储分区可跳转独立面板，其余分区显示 W2-03/07/08/09/W3-01 占位；`network.rs` 按旧 `agentProxyEnv.ts` 语义注入并清除继承代理/CA env，接 kernel app-server/provider CLI/login/logout；两步首次引导（工作区→偏好→开始使用），设置与 openOnboarding 快捷键可重开；i18n zh/en 各 341 键；边界：浏览器/电脑操控/远程设备/插件 CRUD/自动更新器/外部 Agent 导入与六类数据同步归后续，terminalInheritSystemProfile/消息流/工具分组/nibiInteractionBehavior 仅保留 setting.json，硬件加速仅兼容旧桌面；见 `docs/desktop/gpui-settings-system.md`；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（276 passed / 3 ignored；fake-kernel 7 passed）；无依赖变更（deny/audit 沿用 W2-01 基线） |
| 2026-12-20 | W2-03 扩展管理 CRUD/市场完成（本地 CRUD/市场切片） | 新增 `extensions.rs`（事实源解析/原子 JSON 写/路径防护/插件清单与权限同意/审计、本地市场源增删刷新安装升级、MCP CRUD+校验、Skills/Commands/Subagents/Hooks CRUD 与 config/agents-state 开关、Memory/AGENTS.md/Output Styles CRUD 与 outputStyle 激活、`load_snapshot`）；新增 `app/actions/extensions.rs`（后台刷新、编辑器自动填充、新建/编辑/保存/启停/删除二次确认、插件同意/卸载/恢复、市场添加/刷新/删除/安装更新）与 `app/extensions_view.rs`（8 个设置分区管理器）；`settings_view.rs` 将 Plugin/MCP/Skill/Commands/Hooks/Personalization/Subagents/Memory 从占位改为扩展管理器，切换分区传 window 并重置编辑器、刷新快照，打开设置同步刷新；`state.rs` 增扩展快照/加载/错误/提示/作用域/编辑键/事件/确认与 6 个输入实体；`extensions.rs` 5 组临时目录单测覆盖同意恢复审计、本地市场安装升级删除、MCP 校验保留字段、Skills/Commands/Subagents、Hooks/Memory/Personalization/Output Styles；边界：网络市场源抓取/下载/刷新、包签名撤销/付费门禁/执行宿主/UI bridge、MCP OAuth 运行时/trust/共享开关、Hook 工作区信任评审、扩展文案 i18n 与真实窗口人工点验未在本轮完成（归 W2-04/W2-07/W2-11/W2-12；AC-P1-03 部分通过）；见 `docs/desktop/gpui-extension-management.md`；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（281 passed / 3 ignored；fake-kernel 7 passed）；无依赖变更 |
| 2026-12-20 | W2-04 插件沙箱与付费门禁完成（Host/协议面；WebView 页面渲染归 W2-08） | 新增 `plugin_security.rs`（Ed25519 内容签名、`plugin-revocations.json` 签名快照与严格解析/版本区间/包 hash 评估、`computePluginPackageHash` 口径包 hash、付费 License `plugins` 全序门禁与 v2 凭据事实读取 fail-closed）、`mcp_trust.rs`（工作区 MCP 声明摘要 v1、strict 信任库读写、损坏拒绝覆盖、脱敏展示与审核/撤销）、`plugin_runtime.rs`（T1 官方内置/T2 社区/T3 本地 Node 扩展宿主分层、逐行 JSON 协议、`--permission` 白名单与 Windows verbatim 前缀还原、`--max-old-space-size=256`、15s 激活超时、父进程能力裁决：会话只读元数据/工作区文件 realpath+敏感路径+1 MiB/`ui.view` 无回调不可用/自身设置原子合并/通知 1 分钟 1 条与 24 小时 20 条；敏感能力 `plugin-grants.json` 授权/撤销/epoch/版本覆盖与 `grants_*`/`capability_*` 审计）、`plugin_ui_bridge.rs`（17 个 `mcp/ui*` 方法封装、实例 token 脱敏、参数前置校验、`ui.surfaces[]` 解析与启用过滤投影）；`extensions.rs` 接入发现/启用/安装更新三门禁、包 hash 同意绑定、敏感能力同意、工作区 MCP trust 审核、`ui_surfaces` 快照与 `load_plugin_list`；`credentials.rs` 暴露按路径读取；`kernel.rs` 增 `plugin_sessions_metadata`；`app/actions/extensions.rs` 增运行时对账/重启、撤销能力授权、MCP trust 决策动作；`app/actions/kernel.rs` 内核启动后异步加载插件并对账宿主；`app/state.rs` 增运行时会话状态；`app/extensions_view.rs` 展示并接线撤销/付费/包 hash/runtime 状态/能力授权/MCP trust/UI 面板入口；AC-P1-04 Host/协议面完成，WebView 页面沙箱渲染、网络市场源与联网撤销刷新、插件通知系统弹窗、Node sidecar/原生模块 ABI 门禁与真实窗口人工点验未在本轮完成（AC-P1-04 部分通过）；见 `docs/desktop/plugin-security-and-runtime.md`；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（304 passed / 3 ignored；fake-kernel 7 passed）；无依赖变更 |
| 2026-12-20 | W2-05 动态工作流完成（Host/协议面；内核 display/设置调整与打包资产见边界） | 新增 `dwf_sidecar.rs`（显式 `NIBI_DWF_ENGINE_CMD` 优先；解析 `NIBI_DWF_ENGINE_BUNDLE`/随包 `resources/nibi/nibi.cjs`/源码树 `apps/nibi-cli/packages/cli/dist/nibi.cjs` 与 `NIBI_NODE_BINARY`/随包 `node-runtime`/PATH `node`，向 `nibi-rs app-server` 子进程注入 `NIBI_DWF_ENGINE_CMD` 与 `NIBI_BUNDLED_SKILLS_DIR`；缺组合时降级并记日志；sidecar 进程由内核读取循环与 `Process::drop` 监督回收）、`workflow_transcript.rs`（V4 工作流行渲染：terminal/escalation/hole/stall/`workflowBlocked` 通知、`workflowLaunch` 启动与 `amend` 设置调整、10 个作者/观察工具卡入参与 `display` 诊断/因果图摘要、工作流权限确认窗结构化说明；长文本与列表有界截断）；`model.rs` 接入 `render_row_markdown` 并实现 `workflowRun.updated`/`workflowRun.removed` 增量（revision 取 max、完整 header 才出生、header→删除→upsert、不自行裁剪）；`workflows.rs` 增 `parse_live_workflow_debugger`/状态与停止原因标签，`app/state.rs`+`actions/workflows.rs`+`render.rs` 增运行卡片「调试」开关与实时调试器（状态/用量/并发/模型/谱系、阶段与轮次、待答问题、留白、子代理、步骤、报告/产物计数）及待答/待补全徽标；`commands.rs` 钉住 `/workflow` 目录呈现与内核透传。边界：Rust 内核 `workflow_authoring.rs` 仍只消费 `author/prepare` 的 `{ok,input,gate}`/`author/execute` 的 `{ok,content,isError}` 且 `ToolOutput.display` 为 `Null`、权限请求不带归一化入参/`display`/`adjustable_settings`，确认窗设置调整与 `workflowRefine` 需内核补齐；完成卡以通知行摘要呈现而非回合尾独立四格卡；通知行不随投影活翻转；旧 `zcode.dev/workflow/*` 未实现；正式包 Node/`nibi.cjs` 资产归 W2-11、零 Node 归 W3-08；真实窗口未人工点验（AC-P1-05 部分通过）；见 `docs/desktop/gpui-dynamic-workflow.md`；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（316 passed / 3 ignored；fake-kernel 7 passed）；无依赖变更 |
| 2026-12-20 | W2-06 自动化/Cron 完成（Host/协议面；远程 Host 与 Bot 实际投递见边界） | 新增 `src/automation/calendar.rs`（本地时区/日历 FFI，Windows `SystemTimeToTzSpecificLocalTime`/`TzSpecificLocalTimeToSystemTime` 与 Unix libc `localtime_r`/`mktime`）、`cron.rs`（5 段 cron 解析/下一与前触发/一次性固定日历识别/`*/N` 分钟间隔推断）、`schedule.rs`（六单位 scheduleRule、锚点推进、月度 ≤1200、2/29 与溢出跳过、carrier 1..200 互斥、相对延迟、一次性 60s grace/30min 陈旧窗口）、`mod.rs`（AutomationRecord 协议投影、模型/模式/Bot 校验、create/update 协议解析、runId 解析/生成）、`service.rs`（`tasks-index.sqlite` 上 CRUD/20 上限 `AUTOMATION_CREATE_LIMIT_REACHED`/更新生命周期/restart 仅 failed/runNow 单飞/claim_due/claim_manual_runs/心跳与 10min stale 回收/misfire skipped/30s 指数退避上限 15min 最多 5 次/派发成功失败结算/模型冻结与损坏错误/任务 `cronAutomationId` 绑定与 `nibi-default-group-cron` 分组/终态按 `lastActivityAt >= run.updated_at` 守卫结算）；新增 `src/automation_scheduler.rs`（`nibi-automation-scheduler` 线程 20s 轮询 + wake，无内核跳过认领，`ensureReady`/`createSession` + `sendText` 派发透传 `automationId`/`botDeliveryTarget`/`toolDisallowlist`/`mode`/`planEnabled`/`modelSelection`，dispose 释放在途认领）；`reverse.rs`/`host/mod.rs`/`kernel.rs` 接入真实 `automation/*` 服务、`SendTextExtras` 新增字段与 `spawn_with_dispatcher_and_router`；`app/state.rs` + `app/actions/automations.rs` + `app/automations_view.rs` + `app/actions/kernel.rs`/`session.rs`/`render.rs` + `i18n.rs` 增自动化入口、列表筛选/卡片、创建编辑表单、历史、Run Now/暂停继续/重启/删除、5 秒静默刷新与终态回写。边界：无远程 Host 路由、Bot 实际回推归 W3-04、跟随默认模型不冻结、调度器为进程内线程、目标会话/Bot 字段编辑页只读、真实窗口未人工点验；AC-P1-06 通过（Host/协议面）；见 `docs/desktop/gpui-automations.md`；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（347 passed / 3 ignored；fake-kernel 7 passed）；无依赖变更 |
| 2026-12-20 | W2-07 暂停并收口基础切片 | 按运营者要求暂停 W2-07 开发，先整理工作区、审计文档与记忆；W2-07 仅落 `http.rs`（curl 传输与凭据只走 stdin 配置）、`share.rs`（会话分享契约/公共投影/RFC8785 风格 canonical JSON 完整性/发布与导入 staging）、`data_sync.rs`（六类数据同步归档导出/导入、createOnly/overwrite 冲突与保留目标端覆盖状态/插件 data）；三模块单测 15 项通过（http 3、share 9、data_sync 3），尚未接 UI/动作/深链，未完成项目云同步、外部导入、插件创建器、Onboarding Record；计划 W2-07 仍为 `[ ]`；同步修正计划审计快照与 W2-04/设置文档漂移；顺带拆开 `src/logging.rs` PEM 测试夹具字面量使 `check-public-repo.mjs` 通过（17822 文件）；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（362 passed / 3 ignored；fake-kernel 7 passed）；无依赖变更 |
| 2026-12-20 | W2-07 分享/同步/导入完成 | 新增 `external_import.rs`（16 Agent Skills/Commands/Plugins + 12 类 MCP 来源发现、复制/软链/Windows junction、配置原子合并与回滚）、`onboarding_record.rs`（record v2/deviceMid/认领/shouldOnboard/设置回填/偏好回写/本机任务证据）、`project_sync.rs`（manifest/50MiB 扫描/409 冲突草稿/拉取备份/逐文件选边）、`app/actions/{share,data_sync,project_sync,importing,onboarding_identity}.rs` 与 `app/{share_view,import_view}.rs`；`share.rs` 补 V1 格式化器、V1 provenance/contextId/markdownSha256/installedArtifacts、canonical `/cn/share/` 与带进度发布；内核补 `SharedContextAttach`/`AttachSharedContext`、`create_session_with_shared_context`、`context_refs` attach、`v4/shared_context_import` 记录与 hydrate；设置新增数据同步/项目分区、顶栏分享与外部导入、插件创建器、深链分享导入队列、引导记录与主动建议/记忆回写；页面与 i18n 键补齐；边界：额外预览卡产物发现、Source Server 配对式数据同步、上传服务器与真实窗口/在线服务人工点验未完成；见 `docs/desktop/gpui-share-sync-import.md`；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（379 passed / 3 ignored；fake-kernel 7 passed）；内核定向测试 runtime shared_context 4、protocol legacy_session 20、commands 42、node-store hydrate 5 通过；无依赖变更 |
| 2026-12-21 | W2-08 嵌入浏览器与设计模式完成 | 新增 `browser.rs`（URL 归一化与协议白名单、证书错误码、视口偏好与响应式比例、权限集合/站点权限/会话允许、最近访问、导出命名与可执行判定、CDP base64/元素裁剪校验）、`browser_preview.rs`（进程内 HMAC-SHA256 签名 `nibi-html://` 只读预览、canonical containment、wry Windows 映射支持）、`browser_design.rs` + `assets/design_runtime.js` + `assets/browser_bridge.js`（设计事件/页面信息/桥消息解析与脚本、源路径恢复、插件门禁）、`browser_design_source.rs`（字节偏移 HTML 解析与元素/样式/CSS 变量改写、陈旧内容保护、工作区 canonical containment 原子写、撤销重做）、`browser_data.rs`（Chrome 安装/profile 发现与选择、Cookie 行映射/v10 CBC/v11 GCM/schema≥24 host digest/Windows DPAPI、v20 原子跳过、SQLite 快照、LocalStorage origin 发现与结果合并、清理模式与权限过滤）、`browser_host.rs`（Windows wry 0.58.2 + WebView2 子 HWND 生命周期/导航事件与规范 URL 还原/IPC 桥/权限裁决/下载保护/CDP PNG・PDF・元素截图/证书忽略/清除浏览数据/Chrome Cookie 与 Fetch 拦截隔离页 LocalStorage 导入；`BrowserHostShared` 事件队列）、`app/browser_view.rs` 与 `app/actions/browser.rs`（560px 面板、32 标签上限、地址栏/New Tab/权限与站点/证书与崩溃页、设计检查器、动作与 90ms 轮询、导出/导入状态机）、`state.rs`/`render.rs`/`settings.rs`/`settings_view.rs`/`actions/files.rs`/`i18n.rs`（+132 zh/en 键）接线；设置「浏览器」分区、侧栏/顶栏入口、文件树/预览 HTML 打开入口；AC-P1-14 完成（边界：真实 GPUI 主窗口人工点验、PDF/元素截图 CDP 运行时实测、真实 Chrome Cookie 安装未做；v20 App-Bound helper、非 Windows 宿主与 JS alert/confirm 桥未实现）；见 `docs/desktop/gpui-browser-design.md`；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（406 passed / 3 ignored；fake-kernel 7 passed）；`node scripts/check-public-repo.mjs` 通过（17847 文件）；新增直接依赖 aes 0.8.4 / cbc 0.1.2 / url 2 与 Windows wry 0.58.2 / webview2-com 0.39（Cargo.lock 更新）；隐藏 Win32 窗口真实 WebView2 探针（不进仓）实测签名预览加载、设计运行时安装、IPC 桥事件、页面 PNG 导出与 Chrome-profile LocalStorage 端到端导入通过 |

| 2026-12-21 | W2-09 CUA 与预装工具完成 | 新增 `preinstalled_tools.rs`（release/路径、内置目录与许可完整性、本地清单 checksum/fail-safe、7 工具状态/版本、多候选 curl 下载与 sha256/磁盘空间/原子发布、安全 tar.gz 解包、安装事务含运行检查失败回滚、入口脚本/Windows shim/env、移除入口、内核 PATH 哨兵与数学工具分组，14 单测）、`cua.rs`（operation-event 追踪器、指示器与几何、broker 协议/稳定端点、macOS 权限状态/观测/onboarding 状态机、PiP 焦点路由、后台输入/子代理边界、Windows runtime manifest/Helper 配方握手、CUA 内核 env 合成与 Composer 入口门，11 单测）、`assets/preinstalled_tools_{catalog,licenses}.json`、`app/{preinstalled_tools_view,cua_view}.rs`、`app/actions/{preinstalled_tools,cua}.rs`；接线 `settings.rs`（`computerUseComposerEntryHidden` 默认隐藏/`computerUseFullAccessHintDismissed`）、`paths.rs`（`nibi_data_root`）、`kernel.rs`（CUA 通知、子进程预装工具+CUA env）、`app/actions/kernel.rs`（事件消费、启动/切换清理、焦点联动）、`app/state.rs`/`render.rs`/`mod.rs`/`actions/mod.rs`/`settings_view.rs`/`actions/settings*.rs`/`actions/extensions.rs`/`shortcuts.rs`/`menus.rs`/`actions/native_shell.rs`/`i18n.rs`（Help 菜单入口、设置电脑操控分区、预装工具浮层、Composer 入口、主窗口横幅/光标提示）；AC-P1-15/16 落地（边界：真实 Helper/CUA 操作、macOS Helper 打包、真实 CDN 下载与完整主窗口人工点验未做；GPUI 无 Electron 的 Windows 打包 runtime fail-closed；PiP 单窗口无消费者；Full-access 提示条 UI 未渲染）；见 `docs/desktop/gpui-cua-preinstalled-tools.md`；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（432 passed / 3 ignored；fake-kernel 7 passed）；新增直接依赖 `flate2 = "1"` 与 `windows-sys` `Win32_Storage_FileSystem`（Cargo.lock 更新） |
| 2026-12-21 | W2-10 观测/反馈/存储/资源完成 | 新增 `trajectory.rs`（3 单测）、`storage_catalog.rs`（6 单测）、`resource_monitor.rs`（5 单测）、`feedback.rs`（8 单测）、`feedback_archive.rs`（5 单测）、`feedback_submit.rs`（5 单测），扩展 `logging.rs`（+3 单测至 8：脱敏/zip/崩溃归档/UTF-16/计数键白名单），`http.rs` 网络捕获喂入、`kernel.rs` `notify`/`child_pid`、`app/actions/kernel.rs` `process/networkRequests` 消费；新增 `app/{resource_manager_view,trajectory_view,feedback_view}.rs`、`app/actions/{resource_manager,trajectory,feedback}.rs`，Help 菜单/诊断面板入口与主窗口浮层、崩溃留档列表、菜单 i18n；AC-P1-11/AC-P0-14/AC-P0-15、H22 落地（边界：真实窗口点验、真实后端/OSS 上传、Windows dump 真实触发未做；截图无剪贴板/缩略图；取消不中断在途 curl；macOS 采样口径与网络捕获范围见 `docs/desktop/gpui-observability-feedback.md`）；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked` 通过（467 passed / 3 ignored；fake-kernel 7 passed）；新增直接依赖 `serde = "1"`（derive）与 `image = "0.25.10"`（无默认特性，bmp/gif/jpeg/png/webp）并更新 Cargo.lock |
| 2026-12-21 | 暂停开发并整理工作区 / 审计文档与记忆漂移 | 按运营者要求暂停开发（已完成至 W2-10，恢复时从 W2-11 开始）；整理工作区（git 工作区干净、清理临时日志）；审计并修正文档漂移：`gpui-shell-runtime.md` fake-kernel 7 passed、`gpui-desktop-migration-plan.md` 统计 160,668 行与暂停状态、`gpui-settings-system.md` 现行 i18n 486 键、`gpui-observability-feedback.md` 反馈草稿/工单路径改为 `<data_root>/feedback/...`、网络 `dropped` 措辞与 Unix 仅 SIGTERM；记忆 `gpui-native-desktop-shell.md` 更新为暂停状态并归档旧规则；W2-10 提交 `f713a30e` + Unix clippy 修复 `af4db339`（run 50695964110 四 job 全绿）；`node scripts/check-public-repo.mjs` 通过；无代码/依赖变更 |
| 2026-12-28 | 恢复开发并完成 W2-11 自动更新与打包流程 | 解除 `AGENTS.md`/`README*.md`/`apps/nibi-desktop-gpui/README.md`/`docs/README.md`/本计划暂停状态并新增 `docs/desktop/gpui-auto-update-and-packaging.md`；统一产品版本来源 `build.rs` `NIBI_PRODUCT_VERSION`（`NIBI_RELEASE_VERSION` → 根 `package.json` `4.3.0` → `CARGO_PKG_VERSION`，同步写入 Windows `VS_FIXEDFILEINFO`），接入 `about.rs`/`logging.rs`/`feedback_archive.rs`；新增 `src/updater.rs`（12 单测：SemVer 宽容解析/比较 fail-closed、stable/preview 渠道、子目录相对 URL 保留、严格 Linux 格式过滤、零依赖 `latest*.yml` 与多语言更新说明块解析、路径穿越与 Windows 非法文件名拒绝、非 ASCII 日期安全解析、常量时间 SHA-512/SHA-256 校验、可取消流式 `curl`（限 http/https 重定向）下载与 URL 脱敏、单一所有者状态机、跳过版本、安装目标锁定与安装后更新说明）、`src/force_update.rs`（3 单测：`/api/v1/client/configs` 2s 超时门禁与 7 天落盘 LKG `force-update-lkg.json` Unix `0600` 原子替换）、`src/update_install.rs`（6 单测：Windows 随包资源锁扫描/helper/PowerShell fail-open 与 `--updated` NSIS 交接、Linux AppImage 原子替换 `.new`/`.bak` 回滚、纯 Rust `PATH` 探测 `pkexec`/文件管理器定位回退、`nibi.desktop` 共存对账与防注入转义、退出前交接预判）；`settings.rs` 增 `skippedElectronUpdateVersions` 与 `pendingPostUpdateReleaseNotes`（+1 单测）；新增 `app/update_view.rs` 与 `app/actions/update.rs`（渐进式披露顶栏胶囊 + 可达悬停/钉住浮窗、三阶段平静更新弹窗默认折叠更新日志、`.occlude()` 防穿透与强更全局快捷键门禁、强更内联运行任务确认、非打扰更新后横幅与弹窗、设置「软件更新」折叠详情与实时偏好通知、动态应用菜单节流刷新、退出时取消在途下载、补齐 `browser_modal_blocks_webview` 对更新/悬停浮窗与 W2-09/W2-10 全窗浮层遮挡保护；i18n zh/en 扩至各 555 键并清理旧占位键）；新增 `packaging/windows/installer.nsi`（安装/卸载双侧 `.nibi-install-manifest` 所有权清理与逐级祖先 reparse point/叶目录校验、更新与手动重装均尊重用户已删快捷方式、数字 PID 日志、协议与文件夹右键注册）、`packaging/linux/{nibi.desktop.in,deb/*,rpm/*,pacman/{PKGINFO.in,PKGBUILD.in,INSTALL},AppImage/AppRun}`、`scripts/gpui-desktop/package.mjs` + `package.test.mjs`、`.github/workflows/gpui-desktop-package.yml` 并在 `gpui-desktop.yml` Linux 矩阵接入 `package.test.mjs`；边界：macOS 安装包延期，未做真实窗口人工点验/真实更新源联调/真实 Windows NSIS 覆盖安装 E2E；`cargo fmt`/`clippy --locked --all-targets -- -D warnings`/`test --locked`/`build --locked` 通过（489 passed / 3 ignored；fake-kernel 7 passed），`node --test scripts/gpui-desktop/package.test.mjs` 6 passed（含真实 `dpkg-deb`、`zstd` `.pkg.tar.zst` 与 `makensis` 编译验证），`node scripts/check-public-repo.mjs` 通过（17864 文件）；零新增 Cargo 依赖（Cargo.lock 未变） |
| 2026-12-28 | W2-11 CI 与仓库 `oxlint` 门禁修复 | 提交 `46ec5a59`：`update_install.rs::split_xdg_data_dirs` 修复 Windows 盘符冒号被 `split(':')` 拆断问题并补回归单测；`Cargo.lock` 升级 `zbus` 至 `5.19.1`/`6.9.0`（引入 `zoter 0.3.0`，`MIT`）修复 `RUSTSEC-2026-0724`。提交 `7781f391`：将 `scripts/gpui-desktop/package.mjs` 纯辅助拆分为 `package-helpers.mjs`（re-export 保持导出契约，均 ≤800 行）；精简 `assets/design_runtime.js`（移除未引用 `buildElementInspectorExpression`/`DEFAULT_ELEMENT_INSPECTOR_OPTIONS` 并去重结构，无 ES `import` 保持 `include_str!` 注入，809 总行/≤800 代码行）与 `assets/browser_bridge.js`（3 处可选 `catch`）；全仓 `pnpm lint`（7233 文件）0 warning / 0 error |
| 2026-12-28 | 架构规格先行（W2-12 / Folio Desk / Phase 3） | 提交 `52da59b2`：新建 `docs/desktop/gpui-i18n-appearance-deepening.md`、`docs/desktop/gpui-folio-desk-ui-overhaul.md` 与 `docs/desktop/gpui-phase3-zero-node-rustification.md`（均零硬编码色值、0 死链、含 Mermaid 状态/时序图），对齐布尔 `highContrast`/`reducedMotion` 与既有 `chat.workingPhase.*` 键契约 |
| 2026-12-28 | W2-12 多语言外观深化与 Folio Desk UI 大改版 | 提交 `f53dcd73`：`i18n.rs` + `i18n_extra_locales.rs`（10 语种 `OnceLock` 懒加载、`ZH_CN`/`EN_US` 611 唯一键）、`settings.rs`（4.1 降级兼容双写）、`appearance.rs`（`highContrast`/`reducedMotion`）、`theme.rs`（`palette_with_contrast`/`swatch_meta`/WCAG 2.1 测试）、`shortcuts.rs` + `actions/native_shell.rs`（纯修饰键/Esc 取消过滤）、`settings_view.rs` + `actions/settings.rs`（宣纸书案五卡主题画廊、字号/缩放步进、高对比/减少动效开关、10 语种本名选择器）、`menus.rs`/`native_shell.rs`/`task_notifications.rs`（10 语种本地化单测）；删除 13,335 行单文件 `app/render.rs`，拆分为 `src/app/render/{mod,topbar,sidebar,conversation,composer,inspector,modals,artifacts}.rs`（15,102 行），落地 6 组平静顶栏、4px 透明热区可拖拽检查器（320–680px，默认 420px，窄屏 `<960px` 抽屉隐藏 WebView2 防穿透）、居中 `rounded-2xl` 模态抽屉、宣纸书案欢迎台与立体 Composer；GPUI `fmt/clippy/test --locked` 通过（500 passed; 0 failed; 3 ignored；`fake_kernel_contract` 7 passed） |
| 2026-12-28 | 内核纯 Rust `RustWorkflowEngine` 与 `nibi-rs serve` 零 Node 网关（W3-08a/W3-02/W3-08c） | 提交 `5d1f2b52`：`kernel/crates/cli/src/dwf_rust_engine.rs`（内置纯 Rust 工作流引擎，支持 DAG/并发上限/`question`/`hole`/`amend`/JSONL，`NIBI_DWF_ENGINE_CMD` 兼容遗留 sidecar）、`kernel/crates/tools/src/workflow_authoring.rs`（归一化 `display`/`adjustable_settings`）、`kernel/crates/net/src/tcp.rs` + `kernel/crates/cli/src/serve/*`（`nibi-rs serve` HTTP/WS V4 网关、`CrashBudget`、Source Server manifest、内嵌零 Node Folio Desk Web/Mobile SPA）；`nibi-kernel-cli` 425 lib passed、`nibi-kernel-net` 43 unit + 11 integration passed、`nibi-kernel-tools` 432 passed；推送 `886dc417..5d1f2b52` 触发 CI `52434932329`/`52434932240`/`52434932324`，其中 `gpui-desktop-supply-chain`、`windows-latest`、`ubuntu-latest` 与 `rust-supply-chain` 全绿，`macos-latest` 因 GitHub 托管 arm64 runner 容量排队 15m 被取消 |
| 2026-12-28 | GPUI Phase 3 零 Node 模块整合与文档收口（W3-01/03/04/05/06/07/08b） | 提交 `a6e4b699`：新增并接线 14 个纯 Rust 模块（`remote_workspace`/`app/{remote_view,actions/remote}`、`qr_code`/`relay_v2`/`app/{relay_view,actions/relay}`、`bots`/`cloud_config`/`app/{bots_view,actions/bots}`、`plugin_host_rust`、`workspace_tabs`、`perf_telemetry`），`http.rs` 新增 `execute_no_redirect` 供远端探测/Relay/Bot 禁用 `--location`，`bots.rs` 采用双层 HMAC + `ring::hmac::verify`，`reverse.rs` 复用 `bots::parse_*`，`plugin_runtime.rs` 回退 `select_host_backend`，`browser_view.rs` 覆盖 Relay 弹窗遮挡；GPUI `557 passed; 0 failed; 3 ignored` + `fake_kernel_contract` 7 passed、`package.test.mjs` 6 passed；并同步 `AGENTS.md`/`apps/nibi-desktop-gpui/README.md`/`scripts/gpui-desktop/package.mjs` 与本计划；剩余边界：`--daemon` 守护循环与 `ReplayLog::publish` 实时桥接、多标签 UI 接线、真机窗口人工点验、外部 Bot/Relay/CDN 在线联调、macOS 安装包延期与 Windows 代码签名购买触发条件 |
