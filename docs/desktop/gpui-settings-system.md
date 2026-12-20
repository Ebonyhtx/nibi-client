# GPUI 原生壳完整设置与系统集成（W2-02）

> 分支：`feat/gpui-desktop`  
> 对应计划：`W2-02`（完整设置与系统集成），依赖 `W1-12`（设置数据结构/i18n/无障碍基础）与 `W2-01`（原生壳）。

## 1. 范围与结论

W2-02 在 `apps/nibi-desktop-gpui` 落地：

- **设置导航与搜索**：旧桌面 20 个可见分区按 5 组呈现；分区记忆（`setting.json.lastSettingsSection`）；本地化搜索索引（分区入口 + 已迁入设置行）、多词 AND 匹配、旧搜索打分与平台可见性规则、20 条上限、回车选首项与点击结果跳到分区并高亮目标行。
- **常规/外观/行为与工具/记忆/归档设置**：纳入统一分区布局并可读写回 `setting.json`；i18n 扩至 zh-CN / en-US 各 341 键。
- **网络与代理/CA**：跟随系统/手动代理、HTTP 代理、No Proxy、自定义根证书（PEM）编辑；新增 `network.rs` 把设置翻译为内核/登录/CLI 子进程环境变量并清除继承的代理/证书变量。
- **集成终端 Shell（Windows）**：探测 CMD 与 Git Bash（系统路径 + PATH 反推），循环选择写入 `integratedTerminalShell`，由 `reverse.rs` 的 `session/requestRuntimePreferences` 继续下发给 Rust 内核。
- **更新偏好与硬件加速**：`receivePreviewUpdates`、`autoDownloadAndInstallUpdates`、`desktopChromiumHardwareAccelerationEnabled` 控件；硬件加速明确标注仅旧 Electron 桌面使用，GPUI 壳只保存兼容值；自动更新器/安装器归 W2-11，界面有提示。
- **窗口尺寸/缩放 UI**：缩放按钮（-3..=5，1.1 步进）与窗口恢复尺寸显示、恢复默认 1200×800（最大化时先退出最大化再调整）并持久化 `desktopWindowSize`。
- **两步首次引导**：工作区选择 → 初始偏好（职业/角色、记忆、主动建议、通知/保持唤醒/关闭到托盘，按 Onboarding Record 最近作答预填并写回 record/settings）→ 开始使用；可从设置「打开引导」与 `openOnboarding` 快捷键重新打开（旧桌面口径不自动弹问卷）。
- **数据目录迁移体验**：沿用 W1-12 的选择 → 确认 → 复制中 → 重启生效流程，并纳入常规分区「存储、更新与引导」。
- **设置同步边界**：与旧 Electron 桌面共享同一份 `setting.json`（旧字段兼容写回、未知字段保留）；W2-07 已将「数据同步」分区落为六类 `.nibi-sync.zip` 导出/导入 UI、「项目」分区落为项目云同步 UI，外部导入在插件/MCP/技能/命令管理器浮层中提供。

## 2. 设置导航与搜索（`src/settings_nav.rs`、`src/app/settings_view.rs`）

### 2.1 分区与分组

20 个可见分区（隐藏旧配置里的 `automations` / `plugins` / `workspaceFileSearch` / `migration`）：

| 分组 | 分区 |
|---|---|
| 常规与外观 | `general`、`appearance`、`shortcuts` |
| Agent 能力 | `modelProvider`、`personalization`、`agentBehavior`、`memory`、`subagents` |
| 扩展 | `plugin`、`mcp`、`skill`、`commands`、`hooks` |
| 环境与设备 | `browser`、`computerUse`、`remoteDevices` |
| 数据与统计 | `usage`、`projects`、`archives`、`dataSync` |

- `SettingsSection::from_id` 兼容旧值：`plugins` → `plugin`、`skills` → `skill`、`codePreview` → `appearance`；未知/隐藏值回退 `general`。
- 分区点击写入 `setting.json.lastSettingsSection`；打开设置页重新载入 `setting.json` 时保留当前分区与搜索框清空。

### 2.2 搜索索引与跳转

- 索引条目：每个分区的入口项（`{section}:__section`，`targetId = section:{id}`）+ 已实现设置行的深链项（见 `settings_nav.rs` 的 `GENERAL_ITEMS` / `APPEARANCE_ITEMS` / `AGENT_BEHAVIOR_ITEMS` / `MEMORY_ITEMS` / `ARCHIVE_ITEMS`）。
- 平台可见性：`All` / `Desktop` / `MacDesktop` / `WindowsDesktop` / `WindowsOrLinuxDesktop` / `NotWindowsDesktop`，GPUI 壳始终按桌面平台构建索引；Windows 专属行（`general.integratedTerminalShell`）只在 Windows 收录。
- 打分对齐旧 `settingsSearchIndex.ts`：标题精确 1000、关键词精确 950、标题前缀 900、关键词前缀 850、标题子串 800、关键词子串 700、分区标题命中 300/200；多词查询要求每个词都命中；按分数降序、分区项后置、标题字典序排序，截断 20 条。
- 界面：输入框变更即刷新结果列表（`分区` / `设置项` 徽标 + 分区名），回车选首项；点击结果切换到对应分区、高亮匹配行（`settings_highlight`）并清空搜索框。

## 3. 分区内容与字段

### 3.1 常规（`general`）

- 语言与工作区：界面语言（system / zh-CN / en-US，沿用 `update_locale` 四字段兼容写回）。
- 通知与桌面运行：任务通知、通知声音、关闭到托盘（Windows/Linux 显示）、保持唤醒。
- 终端环境：终端字体输入与保存；Windows 集成终端 Shell（自动 / CMD / Git Bash）。
- 网络与代理：跟随系统代理开关、手动模式下的 HTTP 代理地址、No Proxy、自定义根证书（文件选择 + 保存）；提示「下次启动应用或重启内核后生效」。
- 存储、更新与引导：数据存储路径迁移（选择 / 二次确认 / 复制中 / 重启生效 / 错误本地化）、硬件加速兼容开关、接收预览版更新、自动下载并安装更新、自动更新待 W2-11 提示、打开引导。

### 3.2 外观（`appearance`）

- 界面主题（四主题 + 系统）、界面字号（12–20px）、代码字号（12–20px）。
- 界面缩放（-3..=5，1.1 步进，限界禁用）、当前窗口恢复尺寸显示与恢复默认大小 1200×800；最大化时先 `zoom_window()` 退出最大化再调整并写回 `desktopWindowSize`。

### 3.3 行为与工具（`agentBehavior`）

- 工具搜索三档、增强搜索（Find/Grep）、回复语言、提问自动继续、动态工作流三档、完整保留模型 I/O。
- 其中工具搜索/增强搜索/动态工作流/回复语言/自动结束/完整保留仍按既有路径写回 `setting.json` 并通知或由内核反向请求读取。

### 3.4 记忆（`memory`）与归档（`archives`）

- 记忆：`memoryEnabled` 开关与说明。
- 归档：自动归档开关、保留天数（3/7/14/30 循环）、说明与「打开存储清理…」入口。

### 3.5 快捷键（`shortcuts`）

- 沿用 W2-01 的 25 条命令、绑定/移除/添加/恢复默认/清除、录制与冲突二次确认界面，现独立为设置分区。

### 3.6 其余分区

- 模型与供应商（打开 Provider 面板）、使用统计（打开用量面板）仍跳转独立面板。
- 插件/MCP/技能/命令/钩子/子代理/个性化/记忆 8 个分区已在 W2-03 改为原生扩展管理器（见 `docs/desktop/gpui-extension-management.md`），资源面板与子代理面板入口保留在管理器标题栏/头部。
- 已落地：数据同步分区（六类归档导出/导入）与项目分区（Project Sync 创建/加入/上传/拉取/冲突）随 W2-07 完成；浏览器分区随 W2-08 完成（不安全证书 / 文件树 HTML 点击打开浏览器 / 导入 Chrome 数据与状态 / 清除缓存 / 清除全部两步确认 / 站点权限与视口偏好重置，详见 `docs/desktop/gpui-browser-design.md`）；电脑操控分区随 W2-09 完成（插件总开关、Composer 入口与完全访问提示偏好、macOS 权限状态/onboarding、权限观测提示、安全边界，详见 `docs/desktop/gpui-cua-preinstalled-tools.md`）；未迁移占位：远程设备（W3-01）。

## 4. 代理 / CA 子进程环境（`src/network.rs`、`src/kernel.rs`）

- `resolve_http_proxy_mode`：显式 `httpProxyMode` 优先；缺失时按旧语义推断（`httpProxy` 非空 = `manual`，否则 `system`）。
- `normalize_proxy_value`：去首尾空白；无 `scheme://` 补 `http://`，保留 `socks5://` 等显式 scheme。
- `normalize_no_proxy_value` / `merge_implicit_no_proxy`：按逗号拆 token、去空去重；隐式直连 `localhost,127.0.0.1,::1`。
- `build_agent_runtime_env` 对齐旧 `agentProxyEnv.ts`：
  - 代理地址存在时写入 `HTTP_PROXY`、`HTTPS_PROXY`、`ALL_PROXY`、`NIBI_HTTP_PROXY`；
  - 始终写入 `NIBI_HTTP_PROXY_MODE=manual|system`；
  - No Proxy 写入 `NO_PROXY`、`no_proxy`、`NIBI_NO_PROXY`；
  - 自定义 CA 写入 `NODE_EXTRA_CA_CERTS`、`NIBI_AGENT_CA_CERT`（留空移除）。
- `agent_network_env`：
  - `manual`：只把 `httpProxy` 传给内核（留空即直连，配合 `manual` 模式阻止回落系统代理）；始终合并隐式回环规则；
  - `system`：不注入显式代理，由 Rust 内核读取操作系统代理；未显式配置 No Proxy 时留空，让内核自行合并系统代理忽略列表与回环规则；显式配置时合并隐式回环规则后下发；
  - CA 任意模式下按配置注入。
- `apply_network_env`：先 `env_remove` 清除继承的 `HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY`（大小写）、`NIBI_HTTP_PROXY`、`NIBI_HTTP_PROXY_MODE`、`NO_PROXY`/`no_proxy`、`NIBI_NO_PROXY`、`NODE_EXTRA_CA_CERTS`、`NIBI_AGENT_CA_CERT`，再写入计算结果，确保设置页是唯一出口策略来源。
- 接线：`KernelClient::spawn_with_binary_and_router`（app-server）、`run_provider_cli`、`start_login_process`、`logout_nibi_cli` 均在 `apply_child_env` 后调用 `apply_child_network_env`；终端保持系统 shell 环境（不注入应用代理）。

## 5. 集成终端 Shell 探测（`src/settings.rs`）

- `list_integrated_terminal_shell_options()` 在 Windows 上使用当前进程环境探测，非 Windows 恒返回空。
- `discover_integrated_terminal_shell_options(is_windows, env, is_executable)` 为纯函数（可跨平台单测）：
  - CMD：`ComSpec`（去空白，缺失回退 `cmd.exe`），id `cmd:{path}`，source `system`；
  - Git Bash：先检查 `C:\Program Files\Git\bin\bash.exe` 与 `C:\Program Files (x86)\Git\bin\bash.exe`（source `system`）；否则按 `PATH` + `PATHEXT` 找 `git.exe`，从其目录反推 `..\bin\bash.exe` / `..\..\bin\bash.exe`（source `path`）。
- 选择循环：自动（移除字段）→ 选项 1 → … → 自动；写回 `integratedTerminalShell`（`mode: "shell"` + `dialect/id/label/path`），`reverse.rs` 与 Rust 内核 `runtime_preferences` 按既有契约消费。

## 6. 两步首次引导

- 首次启动（无工作区）或从设置/快捷键重新打开时显示：
  1. 工作区选择：原生目录选择（记录待切换路径）或使用默认目录（当前会话工作区）；右上角可关闭。
  2. 初始偏好：提示将使用的工作区路径，提供任务通知、保持唤醒、关闭到托盘（Windows/Linux）快捷开关，可返回上一步或「开始使用」。
- 「开始使用」：有待切换路径时调用 `open_workspace`（校验后切换并持久化历史）；否则记录当前工作区并关闭引导。
- `openOnboarding` 快捷键在引导未打开时打开同一流程，已打开时关闭；`ToggleInterfaceMode` 仍为未迁移命令提示。

## 7. i18n 与无障碍

- zh-CN / en-US 目录在 W2-02 的 341 键基础上，W2-08 新增 132 键（浏览器面板/设计模式/设置浏览器分区），W2-09 再增 2 键（Help 菜单预装工具入口、CUA 操作横幅文案）；键集合与占位符集合一致检查通过。
- 新分区导航按钮、搜索输入与结果列表保留可访问标签；设置面板仍为 `Role::Region` + `a11y.settings`。

## 8. 边界（未在本轮完成）

- 扩展本地 CRUD/市场已随 W2-03 落地；签名撤销/包 hash 同意绑定/付费 License `plugins` 门禁、插件执行宿主/UI bridge 与工作区 MCP trust 已随 W2-04 落地（Host/协议面，WebView 页面渲染归 W2-08）；网络市场源抓取/联网撤销刷新、MCP OAuth 运行时/共享开关、Hook 工作区信任评审与扩展文案 i18n 仍归后续（W2-11/W2-12；详见 `docs/desktop/plugin-security-and-runtime.md` §7 与 `docs/desktop/gpui-extension-management.md`）。
- 浏览器偏好（`embeddedBrowserAllowInsecureCertificates`、`fileTreeHtmlClickOpensBrowser`、`embeddedBrowserViewportPreference`）已随 W2-08 在设置「浏览器」分区真实读写；电脑操控偏好（`computerUseComposerEntryHidden` 默认隐藏、`computerUseFullAccessHintDismissed`）已随 W2-09 在设置「电脑操控」分区真实读写（完全访问提示条 UI 尚未渲染，见 `docs/desktop/gpui-cua-preinstalled-tools.md`）；预装工具由 Help 菜单浮层管理；远程工作区（W3-01）对应字段仍只在 `setting.json` 原样保留。
- 自动更新器/安装器：W2-11；两个更新偏好先保存，`check_for_updates` 仍是本地提示。
- 外部 Agent 导入、六类数据同步归档、Project Sync 与 Onboarding Record 已随 W2-07 落地，边界见 `docs/desktop/gpui-share-sync-import.md` §4。
- 仍只在 `setting.json` 保留/解析、但 GPUI 侧尚未呈现或消费的渲染偏好：`terminalInheritSystemProfile`、`messageStreamShowReasoning`、`messageStreamShowTodos`、`toolGroupingExploreEnabled`、`toolGroupingTerminalEnabled`、`toolGroupingChangesEnabled`、`nibiInteractionBehavior`（GPUI 会话渲染与交互尚未接入对应视觉/队列分支）。
- 硬件加速：GPUI 原生壳不使用 Chromium，`desktopChromiumHardwareAccelerationEnabled` 仅保存给旧 Electron 桌面兼容；GPUI 不调用 Chromium 开关。
- 真实窗口 UI 人工点验（搜索键盘操作、代理实际连通、目录迁移中断/恢复演练）未在本轮执行，由纯逻辑单测与编译/CI 覆盖。

## 9. 验证与测试

本地执行：

```bash
cd apps/nibi-desktop-gpui
cargo fmt
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

结果（2026-12-20）：

- `cargo clippy --locked --all-targets -- -D warnings`：通过（Windows）。
- `cargo test --locked`：276 passed / 0 failed / 3 ignored；fake-kernel 契约 7 passed。W2-02 新增单测：`settings_nav` 7、`network` 5、`settings` 3（终端 Shell 探测/解析/写回），`catalogs_are_complete_and_consistent` 覆盖 341 键一致性。
- 未变更依赖（`Cargo.toml`/`Cargo.lock` 无变化），因此 `cargo deny check` / `cargo audit` 结果保持 W2-01 基线（advisories/bans/licenses/sources ok、5 条既有警告）。
- 本地未跑旧仓库全量/受影响测试，按项目纪律交由 GitHub Actions；`gpui-desktop.yml` 含 Windows/macOS/Ubuntu 与 supply-chain 四 job。
