# GPUI 电脑操控（CUA）与预装工具（W2-09）

> 分支：`feat/gpui-desktop`  
> 对应计划：`W2-09`（CUA 与预装工具），验收项 `AC-P1-15` / `AC-P1-16`，Host 能力组 `H20` / `H21`。  
> 旧桌面基线：NIBI 4.3.0。  
> 结论：预装工具引擎与浮层、CUA 引擎与主窗口指示/设置/权限 onboarding、内核事件与子进程 env 接线已落地；真实 Helper/真实 CUA 操作/真实 CDN 下载与完整主窗口人工点验仍未在本轮执行，边界见 §6。

## 1. 范围与不变量

- **权威状态边界**：内核仍是会话/turn/队列/交互/Projection/usage 的唯一权威；Host 只消费内核前向通知并维护 UI 级状态（操作回合追踪、指示器自动隐藏、权限引导会话、预装工具下载任务）。
- **无 CUA 反向 RPC**：内核只发 `computer-use/operation-event` 与 `v4/cua/permission-observation`，GPUI 不新增反向协议；只解析、追踪与展示。
- **凭据不落盘**：`NIBI_CUA_PLUGIN_AUTHORITY`（ring `SystemRandom` 16 字节 hex）、`NIBI_CUA_PERMISSION_BROKER_SOCKET` 与 Windows Helper 配方只注入内核进程 env，不写日志、不落盘、不进入版本控制。
- **预装工具 fail-safe**：`catalog.json` 缺失或 `.sha256` 失配时返回 `catalogAvailable=false` / `tools=null` / `unmanagedEntryNames=[]`，绝不根据坏清单回收任何入口或目录；安装失败回滚旧目录与旧清单。
- **仅此一处出口**：预装工具目录固定为 `<dataRoot>/preinstalled-tools/<release>/{bin,tools}`（`dataRoot = <dataBaseDir>/.nibi`）；release 由 `NIBI_RUNTIME_ENV` / `NIBI_PRODUCT_FLAVOR` 解析为 `development` / `preview` / `production`。

## 2. 预装工具（`src/preinstalled_tools.rs`）

### 2.1 资产与目录

- 随包资产 `assets/preinstalled_tools_catalog.json` 直接复制自 `packages/desktop/src/preinstalled-tools/catalog.json`（schemaVersion 1），覆盖 7 个 `win32-x64` 工具：`python`、`qpdf`、`pandoc`、`poppler`、`libreoffice`、`nibi-math-venv`、`nibi-math-tex`。
- `assets/preinstalled_tools_licenses.json` 汇总 `docs/preinstalled-tools/licenses.md` 的 7 条许可声明，浮层「第三方许可」折叠展示。
- 本地清单 `catalog.json` 完整性：`.sha256` 侧车校验，不匹配按坏清单处理；`.sig` 验签保留骨架，`CATALOG_PUBLIC_KEY_PEM` 为空时按无签名清单降级。

### 2.2 状态与下载安装

- `read_state_with_env` 计算每工具 `install/update/upToDate`、已安装工具及入口文件是否存在、`entryOutOfSync` 与未纳管入口名；CDN 候选来自 `NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL`（逗号分隔，合法 http/https 候选整体替换，全非法返回空）；默认 `https://dl.nibistudio.cn`，URL 逐段 percent-encode。
- 下载：`DownloadTransport` 抽象 + `CurlDownloadTransport`（系统 `curl --fail --location --silent --show-error --header Accept-Encoding: identity --max-filesize ... --write-out %{http_code}`，复用代理/CA 网络 env 与隐藏控制台）；多候选顺序重试，失败类型 `network` / `interrupted` / `checksum` / `disk-space` / `catalog` / `unsupported`，rank 取最深错误，`disk-space` 终止；下载前检查目标盘可用空间；临时文件校验 sha256 后原子 rename 到 `<toolsDir>/<toolId>/<version>.tar.gz`。
- 解包：自研 tar.gz 解析（支持 ustar、PAX `x`/`g`、GNU `L` 长路径），校验 header checksum；拒绝绝对路径、`..`、反斜杠/冒号/盘符、符号链接/硬链接/设备/FIFO，长路径上限 64 KiB；Unix 保留 mode。
- 安装事务阶段：`builtin-catalog` → `local-catalog` → `download` → `unpack` → `rewrite` → `required-files` → `publish` → `runtime-check` → `entries` → `catalog-write`；进度事件 `phase` + `bytes/totalBytes`。
- 运行时检查：直接 spawn 目标入口、`cwd = installDir`、合并 stdout/stderr、8 秒超时强杀、输出截断 8000 字、`ok = exit 0 && !timeout && 输出包含 expectedOutput`。
- 路径占位符：`${INSTALL_DIR}` / `${INSTALL_DIR_URL}` / `${CHECK_TEMP_URL}`；`rewrite` 仅支持 `text`，把占位符替换为安装目录正斜杠形式。
- 发布与回滚：旧目录移为 `.replaced-<resourceId>`，新目录就位后运行检查/写入口/写清单任一步失败均恢复旧目录与旧清单；成功后清理旧资源目录与旧归档。
- 入口形态：`win32` 且提供 entry shim 时写 `shim`（先写 `<name>.shim` JSON 配置，再放 `<name>.exe` 副本；运行中的 `.exe` 先 retire 为 `.retired`），否则写无扩展名 sh 脚本（`sh`/`bash` 自动探测、导出入口 env、`exec` 目标）；`apply_entry_env_actions` 支持 `set` / `prepend` / `remove` 等 env 动作。
- 移除：`remove_tool_entries` 仅删除入口文件（Windows 同时处理 `.shim`/`.exe`/`.retired`）并从本地清单摘除记录，不删除已下载的安装目录与归档；清单不可用时 fail-safe 返回错误。
- 分组与数学建模插件：按旧桌面口径分组 `documents = [python,qpdf,pandoc,poppler,libreoffice]`、`math = [nibi-math-venv,nibi-math-tex]`、其它；`math-modeling` / `math-modeling@nibi-official` 映射到数学工具组。

### 2.3 内核环境与 UI

- `apply_kernel_env` 只作用于本机桌面内核：注入 `NIBI_PREINSTALLED_TOOLS_AVAILABLE=1` 与 PATH 前置 `<bin>`（Windows 同时移除 `Path` 大小写别名）。
- Help 菜单新增「预装工具 / Preinstalled tools」入口（`ShowPreinstalledTools` shell action），打开浮层；浮层展示分组卡片、状态徽标、下载体积、单工具/整组顺序安装、进度、失败重试、已安装工具与入口诊断（`binDir` / 未纳管入口 / 入口缺失）、移除二次确认、第三方许可折叠。
- 安装/更新/移除任务在后台线程执行，UI 线程通过 `smol::channel` 消费进度与结果事件；所有状态在任务结束后重新从磁盘读取。

## 3. CUA（`src/cua.rs`）

### 3.1 操作事件与指示器

- `CuaOperationTracker` 对齐旧 `cuaOperationTurnTracker`：`eventId` 去重上限 8192、`sequenceNumber` 单调检查（`session-closed` 不受 server 的 `sequenceNumber: 0` 影响）、`turn-started` 替换/retire、只有 `tool-scheduled(computerUse=true)` 与对应 `tool-started` 激活、同 turn 新 cell 刷新、turn 终态/`session-closed` 清空、迟到旧 tool 不复活。
- `CuaIndicatorState`：turn 安全截止 30 秒、activity 兜底 5 秒；聚合输出 `banner_visible`、cursor（非 native 且带坐标）与 cursor label（native 且带 summary），`tick` 自动过期；光标 56px、label 300×36、gap 18，`indicator_banner_rect` / `cursor_window_bounds` / `cursor_label_bounds` 为纯函数。
- 主窗口内浮层：顶部居中显示「NIBI 正在操作电脑 / NIBI is controlling your computer」；activity 轮询（每 1 秒、700ms 超时）调用 broker `helper_activity` 驱动光标/提示并续期；不创建独立顶层透明窗口（边界见 §6）。
- PiP 焦点路由：`CuaPipFocusRouter` 按窗口维护 active session / focused window 与单调 revision，仅焦点窗口变化时生成 `focus-changed`；GPUI 当前单窗口维护状态与焦点/失焦事件，多窗口广播消费留待多窗口任务（W3 系列）。

### 3.2 Broker、权限与 onboarding

- 稳定端点：Windows named pipe `\\.\pipe\nibi-cua-helper-<sha256(storageRoot)[0..8]>`，Unix `<tmp>/nibi-cua-<uid>/helper-<suffix>.sock`；显式 `NIBI_CUA_PERMISSION_BROKER_SOCKET` 优先。
- Broker NDJSON：`{id,method,params}` / `{id,ok:true,result}` / `{id,ok:false,error}`；支持 14 个工具方法 + `permission_status` / `helper_health` / `helper_activity` / `release_input_lease` / `launch_app`；带超时与协议校验。
- macOS 权限：OS 地板 macOS 12.0（Darwin major 21）；权限阶段固定 `accessibility` → `screen_recording`；设置 URL `x-apple.systempreferences:...Privacy_Accessibility` / `Privacy_ScreenCapture`；每个 participant 首次完成返回 `restartHelperAfterReturn=true`，重复取结果为 `false`；重复 participant+operationId 返回 `{success:false,canceled:true,error:"duplicate CUA permission onboarding operation id"}`；非 darwin 返回 `"NIBI Computer Use permissions are only available on macOS."`。
- `CuaPermissionObservation` 严格解析 `v4/cua/permission-observation`（schemaVersion 1、darwin、至少一个缺失权限），设置页展示缺失权限提示卡、提供「去授权 / 忽略」。
- 设置「电脑操控」分区：平台能力卡（Linux 明确不可用、macOS 低于 12.0 提示）、插件总开关（`computer-use@nibi-official`，通过扩展管理 `set_plugin_enabled` 写回配置）、Composer 入口显隐与完全访问提示偏好（`computerUseComposerEntryHidden` / `computerUseFullAccessHintDismissed`）、macOS 双权限状态与查询/重新检查、onboarding 的打开系统设置 / 已返回 / 取消流程、安全边界说明。
- Composer 常驻入口：四层门（未被隐藏、平台受支持、macOS OS 地板/Windows、插件已启用）通过后显示「电脑操控」按钮，点击跳到设置电脑操控分区；入口不查询权限（保持 Helper 懒启动）。

### 3.3 后台输入、子代理与 Windows runtime

- 默认后台输入 `delivery_mode:"background"`，仅接受 `background|foreground`；`perform_action` 的 `params.action` 含 `>` / `›` / `»` / `->` 菜单路径时默认前台，显式 `background` 覆盖；`CUA_DISPATCH_AMBIGUOUS` 返回成功形状 `{action_sent:true, dispatch_status:"possibly_sent", message:"动作可能已下发，请先观察再决定"}`；后台投递且 `effect_evidence==="unchanged"` 追加升级提示。
- 子代理边界：runtime scope `subagent` → `SUBAGENT_NOT_ALLOWED` / `"Computer Use is not available in subagent"`；配置准入返回 `SUBAGENT_COMPUTER_USE_UNAVAILABLE` 并拒绝官方 CUA server（`computer-use` / `computer_use` / `mcp__computer-use` / `mcp__computer_use` / `plugin:computer-use` 及前缀）、工具与 skill。
- Windows runtime：`NIBI_CUA_DEV_ROOT` 优先（绝对路径、非 symlink、`package.json` name `@nibi/cua` 检查）；否则校验 `resources/tools/cua-helper/runtime-manifest.json`（严格 key 集合、`@nibi/cua`、platform/arch、Electron 版本、entry/addon(/daemon) sha256、root containment、拒绝 symlink）；生成 `NIBI_CUA_WIN_HELPER_RECIPE` JSON（`command/entryPath/root/addonPath/commandEnv/hostPid`），由 `node_repl` 侧的 `helper-launcher.js` 懒启动 Helper（argv `<entry> --socket <pipe> --parent-pid <pid>`，env 含 `ELECTRON_RUN_AS_NODE=1` 与 `NIBI_CUA_HELPER_ADDON`）；Host 侧握手解析/校验 `nibi-cua-windows-dev/v1`（`transport_ready`/`ready`/`error`，15s/45s 预算）。
- 内核 env：`compute_cua_kernel_env` 解析 Node（`NIBI_NODE_EXEC_PATH` → exe 同目录 → PATH）、注入 `NIBI_HOST_NODE_REPL=1` / `NIBI_NODE_EXEC_PATH`，并在 CUA 启用且平台为 darwin/win32 时注入 broker socket / 随机 authority / Windows recipe；失败时写 `NIBI_CUA_PERMISSION_BROKER_UNAVAILABLE`，不写半组凭据。GPUI 通过 `NIBI_CUA_HELPER_ELECTRON_VERSION` 提供打包态 Electron 版本要求（缺失时 fail-closed）。

## 4. 接线清单

| 文件 | 变更 |
|---|---|
| `src/preinstalled_tools.rs` | 预装工具完整引擎与 14 项单测 |
| `src/cua.rs` | CUA 完整引擎与 11 项单测 |
| `src/app/actions/preinstalled_tools.rs` | 浮层状态、后台安装/移除任务、事件通道与失败重试 |
| `src/app/preinstalled_tools_view.rs` | 预装工具浮层 UI（分组/进度/诊断/许可） |
| `src/app/actions/cua.rs` | CUA 操作事件、指示器定时器、活动轮询、权限查询/onboarding、PiP 焦点、Composer 可见性、设置动作 |
| `src/app/cua_view.rs` | 「电脑操控」设置分区与主窗口操作横幅/光标浮层 |
| `src/kernel.rs` | `KernelEvent::{CuaOperation,CuaPermissionObservation}`、`computer-use/operation-event` / `v4/cua/permission-observation` 路由、`apply_desktop_kernel_env`（预装工具 + CUA env） |
| `src/app/actions/kernel.rs` | 消费 CUA 事件、内核启动/切换工作区清理 CUA 运行态、窗口焦点联动 PiP 路由 |
| `src/app/state.rs`、`src/app/render.rs`、`src/app/mod.rs`、`src/app/actions/mod.rs` | W2-09 状态字段、浮层挂载、Composer 入口按钮、定时器启动 |
| `src/settings.rs` | `computerUseComposerEntryHidden`（默认隐藏）/ `computerUseFullAccessHintDismissed` 读写与单测 |
| `src/app/settings_view.rs`、`src/app/actions/settings*.rs`、`src/app/actions/extensions.rs` | 电脑操控分区接线；进入分区/打开设置时刷新插件目录与权限状态；扩展快照可回退读取内核插件目录 |
| `src/shortcuts.rs`、`src/app/menus.rs`、`src/app/actions/native_shell.rs`、`src/i18n.rs` | Help 菜单「预装工具」入口、`ShowPreinstalledTools`、`cua.banner.text` zh/en 键 |
| `src/paths.rs`、`src/kernel.rs` | `ShellPaths::nibi_data_root()` = `<dataBaseDir>/.nibi` |
| `assets/preinstalled_tools_catalog.json`、`assets/preinstalled_tools_licenses.json` | 随包内置工具目录与许可清单 |
| `Cargo.toml` / `Cargo.lock` | 直接依赖 `flate2 = "1"`；`windows-sys` 增加 `Win32_Storage_FileSystem`（`GetDiskFreeSpaceExW`） |

## 5. 测试与验证（2026-12-21）

- `cargo fmt`
- `cargo clippy --locked --all-targets -- -D warnings`：通过（Windows）
- `cargo test --locked`：**432 passed / 0 failed / 3 ignored**；fake-kernel 契约 7 passed。W2-09 新增 `preinstalled_tools` 14 项、`cua` 11 项、`app/actions/cua` 1 项、`settings` 1 项、`menus` 更新与 `kernel` 通知路由断言。
- 预装工具单测覆盖：release/路径、内置 catalog 与许可完整性、清单 checksum/fail-safe、状态与入口同步、移除 fail-safe、CDN 解析与编码、下载多候选/校验/磁盘空间、tar 路径逃逸与链接拒绝、入口脚本/shim/env 动作、占位符与 file URL、安装事务端到端与运行检查失败回滚、数学插件识别与分组、shim 路径解析与内核 PATH 前置。
- CUA 单测覆盖：OS 支持与 feature 开关、稳定端点指纹、operation tracker 全部激活/去重/换代/迟到规则、指示器自动隐藏与几何、权限状态/观测解析/onboarding 状态机（重复操作、双 participant、两阶段、取消清理）、PiP 焦点路由、broker 协议与缺端点、后台输入/子代理政策、Windows manifest 校验/篡改检测/dev root、握手校验与 kernel env 合并/recipe 失败 fail-closed、Composer 入口四层门。
- `node scripts/check-public-repo.mjs`：见提交记录/CI。

## 6. 边界与未完成项（如实记录）

1. **未执行真实运行态验证**：未打开完整 GPUI 主窗口人工点验浮层/设置/横幅布局与点击链路；未运行真实 Windows CUA Helper 或真实桌面 Control 操作；未在 macOS 12+ 实机走 TCC 权限引导；未连接真实预装工具 CDN 执行下载/安装（网络下载路径只以 fake transport 单测覆盖）。
2. **macOS Helper 打包未做**：GPUI 不随包签名 Helper `.app`，也不执行签名 Helper 安装/拖拽；只落地权限状态查询、引导状态机与设置入口；macOS 真实 CUA 运行依赖后续打包任务（W2-11/W3）。`v4/cua/permission-observation` 当前内核尚未发送，GPUI 侧已实现解析/展示/去重。
3. **Windows 打包态 runtime 与 Electron 版本**：GPUI 原生壳没有 Electron；打包态 Helper runtime 解析需要 `NIBI_CUA_HELPER_ELECTRON_VERSION` 匹配 manifest 并以本机可运行 JS runtime 作为 `command`（当前 recipe 的 command 取应用可执行文件），缺失时 fail-closed 写 `NIBI_CUA_PERMISSION_BROKER_UNAVAILABLE`。Windows DevHelper 配方/handshake 契约已实现，真实 Helper 进程与 `node_repl` 端到端未验证。
4. **指示器不是 OS 级透明顶层窗口**：操作横幅与光标/标签提示仅在 NIBI 主窗口内浮层渲染，不覆盖其他应用窗口；光标坐标按窗口 bounds 近似映射，DPI/多屏换算未做真机验证。
5. **PiP 焦点事件无多窗口消费者**：单窗口状态下维护路由与事件生成；跨窗口 `cua-pip-focus-changed` 广播/消费随多窗口协调任务补齐。
6. **Full-access 提示 UI 未新增**：`computerUseFullAccessHintDismissed` 可读写并持久化，但 GPUI 尚未渲染完全访问模式下的 CUA 提示条本身；Composer 入口只承载跳转设置页，不显示权限圆点状态（与旧桌面「常驻入口不查询权限」口径一致）。
7. **预装工具下载进度**：`CurlDownloadTransport` 在 curl 完成后一次性回报字节数，进度条为阶段+最终字节，无流式进度；真实 CDN 多候选重试与磁盘空间不足的真实错误路径未在真机演练。
8. **插件扫描**：`computer-use@nibi-official` 是否出现在设置页取决于扩展快照/内核插件目录发现（GPUI 不代为 seed 官方插件缓存）；未发现时页面明确显示未安装且禁用开关。
9. **官方插件默认关闭**：保持旧产品决策（2026-09-11）`computer-use` 默认不启用，需用户在设置页显式打开；`DEFAULT_OFFICIAL_PLUGIN_IDS` 未加入它。
