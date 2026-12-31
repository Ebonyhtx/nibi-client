# NIBI 开发文档

这里是公开文档的入口。文档描述当前仓库的实际行为；如果文档与代码冲突，以代码、`package.json` 和架构门禁为准。

## 开始

- [根 README](../README.md)：环境、启动、构建与仓库结构
- [贡献指南](../CONTRIBUTING.md)：提交、验证与公开仓规则
- [发版流程](release-process.md)：发布台账、`release:status` / `release:verify` 与 npm/Source Server 产物
- [许可与来源](../LICENSING.md)：第一方、上游与第三方组件的许可边界
- [名称与标识](../TRADEMARKS.md)：NIBI 名称、字标和 logo 的使用规则
- [架构治理](architecture/architecture-governance.md)：模块边界、依赖方向与门禁
- [架构总览](architecture/nibi-code-architecture-overview.md)
- [通信协议分层](architecture/communication-protocol-layers.md)
- [消息流](architecture/message-flow.md)
- [RPC](architecture/rpc.md)

## 桌面端

- [GPUI 原生壳（feat/gpui-desktop）](../apps/nibi-desktop-gpui/README.md)：开发中（2026-12-28 恢复），已完成 W0～W2-11（自动更新与打包流程），下一项 W2-12（多语言与外观深化）
- [GPUI 桌面端迁移实施计划](desktop/gpui-desktop-migration-plan.md)：协议覆盖缺口、Host 服务清单、Phase 0–4 与验收矩阵（含 2026-12-28 全面 Rust 化审计建议）
- [GPUI 原生壳统一路径解析](desktop/gpui-shell-paths.md)：`ShellPaths`、`NIBI_*` 环境变量与旧 `dataBaseDir` bootstrap 映射
- [GPUI 原生壳启动、单实例与深链](desktop/gpui-shell-launch.md)：命名互斥量/IPC 转交、`nibi://` 路由、`--open-workspace` 解析与 Windows/Linux 安装器注册项
- [GPUI 原生壳退出清理、日志与流式渲染](desktop/gpui-shell-runtime.md)：`on_app_quit`/Job Object、内核 stderr 日志/脱敏/panic 钩子/导出、Markdown 行缓存与滚动保持、fake-kernel 契约测试
- [GPUI 反向请求与 Provider runtime headers](desktop/gpui-reverse-requests.md)：反向请求路由器、pending/超时/取消、凭据只读解密与各协议方法最小应答
- [GPUI 原生壳 AppControl 协议](desktop/gpui-app-control.md)：7 个 `appControl/*` 方法严格校验、幂等回执、取消/超时桥接与会话归档/置顶/打开
- [GPUI 原生壳工作区选择与最近项目](desktop/gpui-workspace.md)：启动解析、原生目录选择、首次启动引导、`setting.json` 最近项目/最后会话持久化与移除
- [GPUI 原生壳任务索引 SQLite 迁移](desktop/gpui-task-index.md)：`tasks-index.sqlite` schema 引导、Node `projectStorage` 0005–0009 迁移账本、旧 `gpui-task-index.json` 导入与会话元数据同步
- [GPUI 原生壳项目、分组、未读与任务搜索](desktop/gpui-task-organization.md)：多根项目 CRUD、分组 CRUD/拖拽、未读 CAS/watermark、自动归档与取消归档例外、删除全部归档、标题/正文搜索
- [GPUI 原生壳 Composer 完整化](desktop/gpui-composer.md)：附件状态机/V4 分块上传/并发 2/重试/取消、拖拽与粘贴、提示历史、Command 缺失字段补齐
- [GPUI 原生壳受管 Worktree](desktop/gpui-worktree.md)：受管布局与 Git adapter、新任务/分叉创建与 `cwd`/`worktreeCreation`/`targetCwd`、失败重试/继续/放弃、面板/list/remove/prune/reaper、移除门禁、HostQuitBlocker、`worktree_root`
- [GPUI 原生壳终端 PTY](desktop/gpui-terminal.md)：ConPTY/Unix PTY、Shell/CWD/环境探测、DSR 握手、底部多 tab 与侧栏终端、resize/输入/粘贴/复制/滚动、链接、四主题 ANSI 配色、工作区隔离/worktree 占用门禁
- [GPUI 原生壳文件、Git 与预览深化](desktop/gpui-files-git-preview.md)：重命名/删除/搜索、512 KiB 文本与 PDF/DOCX/XLSX 文本抽取、图片/媒体信息卡、文件链接行号、Git 丢弃/推送/拉取/提交图/分支比较与 workspace 检查点
- [GPUI 原生壳会话生命周期与订阅可靠性](desktop/gpui-session-lifecycle.md)：`session/lifecycle/getState|ensureReady|stop|restart`、激活前加载与 2 分钟 idle 回收、跨会话来源解析/跳转、未读联动（后台完成、前台离开补记与 CAS 自动清除）、重连 `logEpoch+seq` 水位续订
- [GPUI 原生壳设置、i18n 与无障碍基础](desktop/gpui-settings-i18n-a11y.md)：`setting.json` P0 字段与原子写、数据根迁移暂存/校验/回滚、四主题+system、界面/代码/终端字体、zh-CN/en-US 目录与键检查、AccessKit role/name 基础
- [GPUI 原生壳完整化](desktop/gpui-native-shell.md)：Windows 托盘/关闭到托盘、应用菜单、快捷键自定义与冲突检测、窗口状态/缩放、keep awake、任务通知/系统声音路由、Windows 任务栏未读角标、关于/检查更新入口与平台边界
- [GPUI 原生壳扩展管理 CRUD / 市场](desktop/gpui-extension-management.md)：插件清单/权限同意/启停/卸载/恢复内置/审计、本地市场源与安装升级、MCP CRUD、Skills/Commands/Subagents/Hooks/Memory/Output Styles/AGENTS.md、磁盘契约与未覆盖边界
- [GPUI 原生壳插件安全、扩展宿主与 UI bridge](desktop/plugin-security-and-runtime.md)：内容签名与签名撤销快照、包 hash 同意绑定、付费 License `plugins` 门禁、工作区 MCP trust、T1/T2/T3 Node 扩展宿主与敏感能力授权/审计、`mcp/ui*` 桥接与 `ui.surfaces[]` 投影、UI 接线与 W2-08/网络边界
- [GPUI 原生壳动态工作流（W2-05）](desktop/gpui-dynamic-workflow.md)：`NIBI_DWF_ENGINE_CMD`/内置技能目录注入与内核 sidecar 监督边界、会话内通知/启动卡/作者工具卡/权限说明、`workflowRun.*` 增量归约、实时调试器、`/workflow` 透传与内核/打包边界
- [GPUI 原生壳自动化 / Cron（W2-06）](desktop/gpui-automations.md)：本地时区/cron/scheduleRule/锚点与一次性/相对延迟规则、SQLite 服务与 20 上限错误码、Run Now 单飞与心跳、调度器 20 秒轮询与崩溃恢复、派发透传（automationId/工具禁写/Bot 目标/模型冻结/模式）、目标会话与任务绑定、主视图/编辑/历史/结算与边界
- [GPUI 原生壳完整设置与系统集成](desktop/gpui-settings-system.md)：20 分区导航与分组、搜索/跳转、代理/No Proxy/CA 子进程注入、Windows 集成终端 Shell、更新/硬件加速兼容控件、窗口复位、两步首次引导、设置分组与后续任务边界
- [GPUI 原生壳分享 / 同步 / 导入（W2-07）](desktop/gpui-share-sync-import.md)：分享、数据同步、外部导入、插件创建器与引导记录
- [GPUI 原生壳嵌入浏览器与设计模式（W2-08）](desktop/gpui-browser-design.md)：嵌入浏览器、设计模式与 WebView2 约束
- [GPUI 原生壳电脑操控与预装工具（W2-09）](desktop/gpui-cua-preinstalled-tools.md)：预装工具引擎/浮层、CUA 指示/设置/权限 onboarding 与内核接线
- [GPUI 原生壳观测、反馈、存储与资源管理（W2-10）](desktop/gpui-observability-feedback.md)：模型轨迹、诊断/崩溃留档/日志导出、资源管理器、存储 catalog 扫描与清理、反馈中心与日志脱敏
- [GPUI 原生壳自动更新与打包流程（W2-11）](desktop/gpui-auto-update-and-packaging.md)：产品版本对齐、服务端 manifest/YAML/Linux 严格格式过滤、自动更新状态机、强更 LKG、Windows/Linux 安装交接、更新 UI 与 NSIS/Linux 打包流水线
- [GPUI × WebView2 可行性 spike](desktop/webview2-spike.md)：W0-12 结论、airspace/焦点/DPI 约束与嵌入方案选择
- [开发运行（Electron）](desktop/dev-runtime.md)
- [可配置数据目录（Electron）](desktop/configurable-data-directory.md)
- [Deep link](desktop/dev-deep-link.md)
- [自动更新](desktop/auto-update-service-manifest.md)
- [Windows 安装器](desktop/windows-installer-overhaul-spec.md)
- [Computer Use producer 检测](desktop/computer-use-producer-detection.md)
- [Computer Use 实现](../packages/computer-use/IMPLEMENTATION.md)

## CLI 与 Agent

- [CLI 使用指南（内部 Node 运行时历史参考；公开 CLI 为 Rust `@nibi-studio/cli`）](../apps/nibi-cli/docs/usage/README.md)
- [Bash shell provider](../apps/nibi-cli/docs/bash-shell-provider.md)
- [Bash AST 权限语义](../apps/nibi-cli/docs/bash-tool-ast-permission-semantics.md)

## UI 与设计

- [设计规范](../DESIGN.md)
- [插件商店术语](../CONTEXT.md)
- [UI Plugin 指南](../UI_PLUGIN.md)
- [工作区独立面板](design/workspace-independent-panels.md)
- [宣纸书案主题与排版](design/folio-desk-themes.md)：四套主题、三族字体、内联顶栏与工作指示器

## 插件

- [插件平台状态（唯一真源）](plugin-platform-status-2026-11-25.md)：A–E 状态表、已关闭缺口与有意偏离
- [插件兼容模型（Agent Plugins 1.0.0）](plugins/plugin-compatibility-model.md)
- [插件市场与来源](plugins/plugin-market-interactions-scope.md)
- [插件生命周期与用例目录](plugin-management-lifecycle-case-catalog.md)
- [Claude 插件格式兼容](claude-code-marketplace-plugin-compat.md)
- [扩展运行时 v1](plugin-extension-runtime.md)

## 远程与分享

- [会话分享协议](conversation-share-v1.md)
- [Web 分享](web-share/)
- [手机远控](web-remote-control/)

## 运行时与工具

- [浏览器使用](browser-use/)
- [动态工作流](dynamic-workflow/)
- [运行时工具](runtime-tools/)
- [子代理重启续跑](subagent-restart-resume.md)：客户端重启/断网后子代理的可见、续跑与通知补发（Rust 先行）
- [公共契约文档](contracts/)
- [性能](performance/README.md)

## 上游对齐

- [NIBI vs ZCode 3.18.2 parity report](upstream-parity-report.md)：当前上游基线的对齐/偏差、证据与剩余项（2026-12-19，4.3.0 基线刷新；原始快照 2026-11-21）
- [ZCode 3.16.2 → 3.17.2 吸收方案（历史归档）](archive/upstream-legacy/zcode-3.16.2-to-3.17.2-absorption-plan.md)

## Rust 内核

- [与 Node 的功能对照（已切流后的差异对照）](rust-kernel-function-parity.md)：哪些已对齐、哪些是刻意的实现差异
- [改造台账与上游吸收记录（§5）](../kernel/CHANGELOG-FORK.md)：每一段落地的范围与证据；§5 记录跟到哪一版、为什么跟或不跟
- [历史阶段记录（归档）](archive/rust-kernel/)：vendoring、Step 1/2、M5、DWF 路线 C 设计与 Step 4 基线；只作历史对照

## 安全

- [Deep link 与项目信任边界](security/deep-link-project-trust-boundary.md)
- [安全策略](../SECURITY.md)

## 架构决策

- [ADR 索引](adr/README.md)

## 测试

- [测试文档索引](testing/README.md)：命令、覆盖矩阵、故障注入与历史参考都从这里进
- [提交前检查](testing/pre-push-hook.md)

## 说明

公开文档不包含内部部署、运营、客户数据、真实凭据或私有服务拓扑。新增文档前请阅读 [CONTRIBUTING.md](../CONTRIBUTING.md) 的公开仓规则。

`docs/archive/` 保留历史记录：`removed-commercial/` 是已移除的商业套餐（Coding Plan、Team Plan、Start Plan、上游账户用量与上游 OAuth），`upstream-legacy/` 是已失效的上游约定与历史吸收计划，`rust-kernel/` 是 Rust 内核的阶段记录（基线、Step 1/2、M5、DWF 设计），[`remote/`](archive/remote/README.md) 是早期远程主链阅读入口（当前远程文档见 `docs/web-remote-control/`）。这些文档只在归档索引/历史入口保留链接，不作为当前入口，也不代表当前产品行为；当前行为以代码和有效文档为准。

部分未归档的上游设计文档仍保留 ZCode 名称或商业套餐术语，文件顶部会标注范围说明；这些段落只作架构对照，当前 NIBI 的命名与能力以代码为准。
