# NIBI Desktop (GPUI)

NIBI 桌面端的 GPUI + gpui-kit 原生壳，直接通过 stdio 连接 `nibi-rs app-server --stdio --surface desktop`（V4 NDJSON 协议）。当前处于迁移中，完整功能域、协议覆盖缺口与分阶段实施计划见 [`docs/desktop/gpui-desktop-migration-plan.md`](../../docs/desktop/gpui-desktop-migration-plan.md)。

## 运行

```bash
# 先在仓库根目录构建内核（kernel 是独立 Cargo workspace，二进制目标名为 nibi-rs）
cd kernel
cargo build --locked -p nibi-kernel-cli --bin nibi-rs --release
cd ../apps/nibi-desktop-gpui
cargo run
```

构建产物位于 `kernel/target/release/nibi-rs[.exe]`。

`rust-toolchain.toml` 固定在 Rust 1.100.0（GPUI Kit 1.0 要求），与 `kernel/` 的 1.95 工具链隔离。

环境变量：

- `NIBI_WORKSPACE`：要打开的工作区；未设置时使用当前目录（从 `apps/nibi-desktop-gpui` 启动时回退到仓库根目录）。
- `NIBI_KERNEL_BIN`：指定 `nibi-rs` 可执行文件；未设置时在仓库内按 `kernel/target/release` → `kernel/target/debug` 查找 `nibi-rs[.exe]`，最后回退到 `PATH`。
- 内核路径由 `NIBI_DATA_BASE_DIR`（`<base>/.nibi/v2`：凭据、provider、settings）、`NIBI_STORAGE_DIR`（`<root>/cli`：会话库、插件、日志）和 `NIBI_SETTINGS_DIR`（单独覆盖 settings 目录）控制；内核不读取 `NIBI_HOME`。当前 GPUI 壳自身的主题/设置/任务索引/模型读取仍固定在用户家目录 `~/.nibi/v2`（账号凭据探测读取 `NIBI_DATA_BASE_DIR`），统一数据目录方案见迁移计划 `W0-02`。

## 当前范围

- 原生三栏工作区：会话侧栏、Markdown 会话区、输入区；顶栏可循环切换 Folio Desk 四主题（宣纸浅 / 雾色 / 墨夜深 / 曜石），选择保存到 `~/.nibi/v2/gpui-desktop.json`。
- 通过 `session/list` 读取当前工作区的真实会话列表，并订阅 `sessions-index/<workspaceId>` 实时更新标题、运行/待交互状态与外部增删；侧栏支持按标题实时搜索，并按状态筛选（全部 / 运行中 / 待交互 / 归档），标题显示过滤后的会话计数；顶栏支持「置顶 / 取消置顶」（置顶会话带 ★ 排在普通视图前部）与「归档 / 取消归档」（归档后从普通视图隐藏，在「归档」筛选下可见，状态持久化到 `~/.nibi/v2/gpui-task-index.json`）；归档会话的删除走永久删除：先调用 `v4/storage/sessionData/deletionPreview` 展示将删除的会话/分支数量、文件数、保留附件引用与阻塞原因，再确认后调用 `deletionExecute` 永久删除并同步清理列表与任务索引。
- 通过 `v4/conversation/subscribe` 订阅会话，处理 `v4/conversation/frame` 的完整帧与分片帧，渲染快照并应用行增量；快照尾部窗口之前还有历史行时，会话区顶部提供「加载更早消息」（`v4/conversation/rowsRange` 游标分页并按 rowId 合并）。会话区同时渲染每轮文件改动摘要（文件数 / 增删行 / 已回退）、时间线标记（上下文压缩、模型切换、目标设置/验证、重试、分叉、工作树、检查点恢复）与钩子执行记录。
- 应答内核的反向请求（`session/requestRuntimePreferences`、`session/readReplyLanguage`），并从 `setting.json` 读取工具搜索、增强搜索、记忆开关、自动结束、集成终端 Shell 与回复语言等偏好；顶栏「设置」面板可切换自动结束提问（同时调用 `workspace/updateInteractionPreferences`）、完整保留模型 I/O（同时调用 `workspace/updateModelIoPreferences`）、记忆开关、增强搜索、工具搜索、动态工作流模式（始终开启 / 按需 / 关闭，写回 `setting.json` 的 `dynamicWorkflowMode`；内核启动/切换时调用 `workspace/updateDynamicWorkflowPolicy` 并刷新斜杠命令目录，新建会话携带 `dynamicWorkflowEnabled` 与 `dynamicWorkflowMode`）与回复语言，并写回 `setting.json`。
- 会话快照带 `sharedContextImport` 时在会话区顶部显示「共享会话」横幅（标题与状态）；状态为 `pending` 时下一条 `sendText` 自动携带 `context_refs`（`shared_context_import`），并可点击「忽略」发送 `discardSharedContext` 将该导入标为 `discarded`。
- 输入框通过 `v4/command` 发送 `sendText`；草稿态首条输入走 `createSession.firstInput` 创建会话并订阅，携带草稿选中的模型（`firstInput.modelSelection`）。通过原生文件选择器添加附件（路径引用 + MIME/大小），或点击「粘贴」把剪贴板中的图片写入临时文件、剪贴板中的文件路径直接加入附件列表（按路径去重），随 `sendText` / `createSession.firstInput` 的 `attachments` 提交；历史用户消息带附件时在会话区显示附件名称、类型与大小。草稿态还可通过「附加目录」选择工作区外的目录，以标签展示并可移除，随 `createSession.additionalDirectories` 一并提交（最多 256 个；工作区内的目录会被忽略）。顶栏「编辑上一条」把当前会话最后一条真实用户输入载入输入框，发送时走 `editUserQuery`（带 `baseRevision`/`baseLogEpoch` 与原附件）回退并重发；顶栏「分叉」以最后一条助手回复为目标发送 `forkAssistant` 并打开新子会话；输入框键入 `@`（开头、空白或中文/中文标点后，英文邮箱与域名形态不触发）时显示引用面板：按当前 workspace 或会话冻结目录读取 `plugins/referenceCatalogWithCategory` 列出可引用 Plugin（冲突/停用项禁选），并匹配当前工作区会话列表与本地扫描的工作区文件/目录（跳过 `.git` / `node_modules` / `target` 等，最多 1500 条）；选中后把 `[@name](plugin://stable-id)`、`@相对路径`（含空白时用 `@"…"`，紧跟中文时自动补空格）或 `[#标题](#session_id)` 规范文本插入输入框并继续编辑。在会话中选中文字后可点击顶栏「引用选区」将其加入待发送引用（最多 8000 字符），可逐条填写批注（最多 2000 字符）或移除，发送时随 `sendText.conversationQuotes` 提交并由内核注入模型文本。输入区配置条提供「增强提示」按钮，调用 `workspace/generateText`（使用当前会话模型或目录首个模型）润色草稿并回填输入框，生成中可「停止增强」（`workspace/cancelGenerateText`）；若用户已修改草稿则结果不会覆盖当前输入。顶栏「复制回复」把最后一条助手文本复制到剪贴板，「导出」通过原生保存对话框把会话导出为 Markdown 文件；顶栏「重试」经二次确认后以最后一条助手回复为目标发送 `retryTurn`（携带 `baseRevision` / `baseLogEpoch`）回退该轮并用原输入重试。
- 侧栏支持新建任务、切换会话与切换工作区（读取 `setting.json` 的 `recentProjects` / `lastWorkspaceSession`）；运行中可发送 `stop`；顶栏支持压缩上下文（`compact`）、目标暂停/恢复（`pauseGoal` / `resumeGoal`）、二次确认重启当前会话运行实例（`session/lifecycle/restart` 后重新订阅）、重命名会话（`renameSession`）与确认后删除会话（`deleteSession`），并按快照 `availability` 禁用不可用操作。
- 交互卡片：权限请求（允许一次/始终允许/拒绝/完全访问，展示 detail 并支持 `freeText` 补充反馈）、AskUserQuestion / ExitPlanMode 单选与多选选项、自由文本回答（`resolveInteraction`），以及自动结束倒计时展示与首次操作暂停（`snoozeInteractionAutoResolution`）。
- 工作区 Hook 审核：会话区按 `workspaceHookAdmission`（`pendingCount`、`bundleDigest`）显示待审核提示条，可按需发送 `requestWorkspaceHookReview` 打开评审流（同一 session+bundle 可本次运行内忽略）；`workspaceHookReview` 交互面板展示工作区、来源文件与每条 Hook 的事件/匹配器/命令/执行模式/超时/输出上限/信任状态，支持逐条或全部信任待审项（`respondWorkspaceHookReview`）、启用/禁用可编辑 Hook（`toggleWorkspaceHookReviewItem`）以及撤销已持久信任项（`revokeWorkspaceHookTrust`）。
- 输入区配置条：显示当前模型，支持从个人 `provider_config.json` 读取 Provider/模型目录并跨模型切换（`switchModelConfig`），模型选择面板提供按模型名 / Provider 名实时搜索过滤；支持切换权限/协作模式（`switchCollaborationMode`）与思考档位；草稿态可选模型并随首条输入生效。
- 输入区底部显示上下文占用、目标状态/轮次与计划完成度（读取快照 `usage` / `goal` / `plan` 并随 `state.updated` 增量更新）；点击上下文占用可展开上下文明细面板，展示 `contextWindow.breakdown` 各来源占比（消息 / 系统提示 / 技能 / 工具定义 / MCP 工具等）与 `cache.hitRate` 缓存命中率。目标存在时在输入区上方展示完整目标文本、状态、轮次与用时，计划存在时展示逐项清单（已完成 / 进行中 / 待办）。输入区上方还显示会话级错误（`control.lastError`）与模型接口重试进度（`control.apiRetry`），以及后台任务列表（`backgroundWorks`，含停滞标记与 `cancelBackgroundWork` 取消）；后台命令项可展开读取 `v4/conversation/backgroundBashOutput` 展示输出尾窗（含截断标记与输出文件路径）。
- 运行中产生的发送队列显示在输入区上方：逐项编辑（先调用 `lockQueueItemEdit` 以本窗口 `editorId` 加编辑锁，成功后再把队列项载入输入框，保存时以带 `editorId` 的 `editQueueItem` 更新并自动释放锁，取消/切换会话/编辑上一条时发送 `releaseQueueItemEdit`）、上移/下移（`reorderQueueItem`）、立即发送（`sendQueuedNow`）、删除（`deleteQueueItem`）以及暂停/恢复自动发送（`setAutoDrain`）；被加锁队列项显示编辑中/其他端编辑中并禁用移动、发送与删除，其他端持锁时提供「释放锁」（孤儿锁同样可释放）。当会话快照的 `inputRouting.mode` 为 `choice`（队列中已有待发送项时再发送普通消息或 `/goal <目标>`）时，输入区上方出现确认条，可选择「清空队列并发送」或「保留队列并发送」，并在 `sendText` / `sendGoalCommand` 中携带 `heldQueueDisposition` 与 `expectedHeldQueueItemIds`；「取消」保留输入与队列，`/compact`、`/goal resume`、`/side` 等控制命令不经确认条。
- 顶栏「插件/MCP」面板读取 `mcp/list`（状态快照与「连接 MCP」）、`plugins/referenceCatalogWithCategory` 与 `skills/referenceCatalog`，展示 MCP 服务器状态/错误、插件启用态与能力数量、以及技能列表。
- 输入框以 `/` 开头时展示 `workspace/readPresentation` 返回的斜杠命令目录（内置 `goal`/`workflow`/`compact`/`init` 与工作区自定义命令），按前缀过滤，点击填入命令名；已有会话时追加本地 `side` / `btw` 建议，发送 `/side [首条输入]`（或 `/btw`）调用 `createSelectionSideSession` 创建辅助对话并切入新会话。发送 `/compact`（或 `/compress`）走 `compact` 命令，`/goal <目标>` / `/target <目标>` 走 `sendGoalCommand`（支持 `replace` 前缀；草稿态会先建空会话再发送并切到新会话；`/goal resume` 走 `resumeGoal`，空目标与 `pause`/`clear`/`show` 给出提示）。
- 目标与队列类 CAS 命令（`pauseGoal` / `resumeGoal` / `sendQueuedNow` / `deleteQueueItem` / `reorderQueueItem` / `setAutoDrain` / `switchModelConfig` / `switchCollaborationMode` / `setFollowupMode`）在信封中携带当前 `baseRevision`；助手回复完成后顶栏提供「赞 / 踩」按钮读取最新 `assistantText` 行的 `feedback`，点击发送带 `baseRevision`/`baseLogEpoch` 的 `setAssistantFeedback`（再次点击同一项取消，成功后本地同步 row 反馈）。输入区配置条显示「跟进」方式（排队 / 插话），按快照 `config.followupMode` 高亮并通过 `setFollowupMode` 切换。
- 顶栏「用量」面板在「本会话 / 近 7 天 / 近 30 天 / 全部」间切换，读取 `v4/conversation/usage` 与 `v4/usage/stats`，展示 Token / 缓存 / 请求 / 错误率 / 活跃天数以及模型与工具用量排行。
- 顶栏「改动」面板汇总会话各轮的文件改动摘要（轮头 `fileChanges`），选中某一轮后读取 `v4/conversation/fileChanges` 展示逐文件增删行、写入次数/工具与补丁预览（长补丁截断提示）；可回退轮次同时读取 `v4/conversation/fileRewindPreview`，列出可安全回退 / 无法回退 / 将忽略的文件，并在二次确认后通过 `applyFileRewind` 仅回退文件（不改聊天记录）。
- 设置面板的「存储清理…」打开存储清理面板：通过 `v4/storage/sessionData/measure` 测量当前工作区会话存储（含后代会话）与工作区记忆占用，默认勾选非运行中且有字节的会话与有字节的目录（运行中会话不可勾选）；经二次确认后调用 `v4/storage/sessionData/purge` 永久删除所选数据，并展示释放字节数、内核保留项（运行中/被引用）与失败项。
- 内核进程退出或存储启动失败时，顶栏显示错误状态与「重连」按钮，重置本页会话状态并重新拉起内核。
- 侧栏底部「NIBI 账号」按钮打开账号面板：通过 `nibi-rs login --no-browser --json` 的 Device Flow 登录（展示设备码与验证链接、可打开浏览器/复制设备码与链接/取消登录），登录结果展示账号名与会员状态并支持 `nibi-rs logout --json` 退出；重启后不显示密钥内容，只探测本机凭据文件是否存在。
- 侧栏标题区「子代理」图标打开子代理目录面板：读取 `session/subagents` 展示运行中与已结束子代理（状态、类型/Agent、摘要、开始/结束相对时间），支持分页加载更多已结束项、打开子代理会话并返回上一个会话。
- 顶栏「计划」面板读取 `v4/conversation/plans` 的终态 `ExitPlanMode` 目录（完整投影、最新优先），展示每份历史计划的标题、通过状态与行数，并用 Markdown 视图回看选中计划正文。
- 顶栏「诊断」面板读取 `session/debug` 与 `process/childProcesses`，展示缓存汇总（请求轮次 / 平均命中率 / 输入与缓存读取 Token）、逐轮用量（输入/输出/总量/思考/缓存读写/命中率/TPS，最新在前）、网络事件卡片（请求状态、模型/Provider/尝试/HTTP 状态/耗时/重试延迟/原因/消息与请求响应头）以及当前运行中的 MCP 子进程（名称/PID/来源/插件）。
- 侧栏标题区「会话附件」图标打开附件面板，汇总当前会话用户消息携带的附件（名称、类型、大小）；选中条目后按目标行授权分块读取 `v4/conversation/attachmentRead`，图片经 `Image::from_bytes` 内嵌预览（上限 16 MB），话题/剪贴板纯文本按 UTF-8 预览（超过 128 KB 截断提示），其余类型明确提示暂不支持内嵌预览。
- 顶栏「文件」面板浏览当前工作区目录（目录优先排序、上级/刷新/进入子目录，符号链接与路径均限制在工作区内），支持按名称实时过滤当前目录；支持「新建文件」（原生保存对话框，仅允许在工作区内创建新文件）以及预览标题栏「复制路径」「系统打开」；选中文件可预览文本（256 KB 内，支持 UTF-8 展示）与图片（16 MB 内，经 `Image::from_bytes` 内嵌），二进制或超限文件给出明确提示；未截断的文本文件可进入编辑模式并保存回原文件，保存后刷新预览与目录大小。
- 顶栏「Git」面板直接调用本机 `git`（隐藏控制台窗口，`core.quotepath=false` 支持中文路径），展示分支/分离 HEAD/上游领先落后与工作区更改（已暂存 / 未暂存 / 未跟踪 / 冲突 / 重命名），支持逐文件暂存与取消暂存、整体「全部暂存 / 全部取消暂存」、查看暂存或工作区文本差异（最多 64 KB / 400 行）、填写提交信息提交、从本地分支列表切换分支以及输入新分支名创建并切换分支；提交区可点击「生成提交信息」调用 `workspace/generateText`（使用当前会话模型或目录首个模型，基于已暂存差异生成 Conventional Commit 单行信息并清理后填入输入框），生成中按钮变为「取消生成」并调用 `workspace/cancelGenerateText`。
- 侧栏标题区「本会话产物」图标打开产物面板，汇总会话 `artifact` 行的名称、类型、MIME、大小与引用。侧栏标题区「工作流」按钮打开工作流面板：按「项目 / 全局」范围读取 `workflows/list` 与 `workflows/runs`，展示已保存工作流（含无法解析条目）与最近 30 条运行历史（状态、停止原因、Token、产物数、相对时间），运行归属当前已列出的会话时可直接打开该会话；每条运行可展开读取 `v4/conversation/workflowRunEvents` 事件日志（序号、类型、截断的载荷预览，支持按游标加载更多）与 `v4/conversation/workflowRunArtifacts` 用户面产物清单（标题、类型、版本、数据条数、字节数、来源路径与交付物标记）；`file` / `markdown` 产物可按版本分块读取 `v4/conversation/workflowRunArtifactRead` 内嵌预览文本或图片（文本上限 128 KB、图片上限 16 MB，支持按来源扩展名猜测 MIME）；每条运行还可展开「脚本步骤」读取 `v4/conversation/workflowRunWorkspace` 的 `world-read` / `world-run` 节点（操作、参数预览、摘要、状态、错误与耗时），并对已结束节点按需调用 `v4/conversation/workflowRunNodeResult` 读取有界正文（展示截断与总字节数）；`chart` / `table` / `metrics` / `board` 预置看板可按 spec 声明字段调用 `v4/conversation/workflowRunArtifactData` 分页取数，原生渲染折线/柱状/散点图（Canvas 绘图、对数轴、参考线）、表格（按 key upsert）、指标瓦片（每字段取最后一条）与看板分列（含「其他」列）；已保存工作流可展开详情（`workflows/get`，展示路径、说明、适用场景、实参声明与脚本），编辑说明/适用场景/实参声明 JSON（`workflows/updateMeta`，实参声明在本地校验类型与字段后覆盖写回）、二次确认删除（`workflows/delete`）、全局工作流移到当前项目（`workflows/move`），并按声明的实参表单（string / number / boolean / json，含必填/默认值校验；全局工作流可选择运行项目）创建空会话后发送 `startSavedWorkflow` 启动并切到新会话（启动失败会回收刚建的空会话）；会话快照 `workflowRuns` 中被标记为 `resumable` 的运行显示「恢复」按钮，发送 `resumeWorkflowRun`（`workId` 与可选 `name`）后刷新运行历史并显示结果提示；同一工作区的运行可展开「保存」表单，按名称/说明/项目或全局范围调用 `workflows/save` 直接保存为已保存工作流（目标已存在时提示并二次确认覆盖，保存成功刷新列表与提示）；当前会话快照里可配置的运行（pending / running / errored，或未被替代的 stopped）可展开「配置」表单，按当前 `subagentModel` 与 `concurrency.limit` 预填，只提交改动项（留空回到默认/会话模型，也支持显式置空）调用 `amendWorkflowRunSettings`，成功后提示新 run 与替代关系并刷新历史。
- 顶栏「Provider」面板读取 `nibi-rs provider list --json`（经本机 CLI 合并内置与个人规则），展示 Provider 状态/协议/模型清单；可从嵌入的内置模板目录（`config/provider/nibi-builtin.json`，37 个模板）按模板添加、通过 stdin 传递 API Key 更新密钥、设为默认（`provider use`）以及二段确认删除个人 Provider；个人 Provider 可用「测试」按首个模型调用 `provider/testModelConnectivity` 做一次 1 token 连通性探测。
- 迁移中：以上是已落地的本地会话主链路（账号登录/退出、产物面板、子代理目录与附件预览已落地）。尚待迁移包括原生壳平台能力（单实例/深链/托盘/通知/菜单/快捷键/多窗口/日志/崩溃/自动更新）、终端、受管 Worktree、自动化、会话分享、远程工作区、手机远控、插件市场与扩展宿主、嵌入浏览器/CUA、完整多语言与统一数据目录等；协议覆盖与阶段清单以 [`docs/desktop/gpui-desktop-migration-plan.md`](../../docs/desktop/gpui-desktop-migration-plan.md) §2/§4 为准。
