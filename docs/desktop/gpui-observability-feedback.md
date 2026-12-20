# GPUI 观测、反馈、存储与资源管理（W2-10）

> 状态：已完成（2026-12-21，W2-10；覆盖 AC-P1-11、AC-P0-14、AC-P0-15、H22 的观测/诊断/反馈/资源/存储部分）
> 入口：Help 菜单（模型轨迹 / 资源管理器 / 反馈）、诊断面板按钮、主窗口内浮层
> 相关契约：`docs/contracts/process-resource-telemetry.md`、旧桌面 `feedbackHttpClient` / `feedbackPrivacy` / `logRedaction` 口径

W2-10 把旧 Electron 桌面 4.3.0 的观测与支持能力移植到 GPUI 原生壳：模型轨迹查看器、完整诊断（崩溃留档/子进程/遥测）、资源管理器（进程/网络/存储/终止）、存储全 catalog 扫描与清理、反馈中心（登录门禁/草稿/工单列表/详情/评论/附件/日志归档/设备快照），以及日志导出 zip、脱敏与原生崩溃捕获。

## 状态所有者与不变量

- **内核权威不复制**：会话、turn、交互、usage 仍以 `nibi-rs` 为准。Host 只持有 UI 状态、采样器、网络捕获缓冲、存储扫描结果与反馈草稿/工单缓存。
- **只读本地文件**：模型轨迹与诊断只读本机 `data_root/cli/debug` 与 `data_root/cli/rollout`；不修改会话或内核状态。
- **凭据边界**：日志/反馈脱敏永远不把 token、cookie、license、Bearer、PEM、连接串密码写入归档；反馈 HTTP 客户端只从本机凭据读取 `oauth:nibi:access_token`（`NIBI_ACCESS_TOKEN_KEY`），不写入日志或 UI。
- **遥测端点规则**：不新增任何遥测上报端点；遵守既有「仅 NIBI 自有或空、禁止上游端点」决定。
- **文件系统安全**：反馈归档/清理只操作 `data_root/feedback/logs/archive-*` 与本机固定目录；存储清理按受保护前缀白名单执行，不删除会话权威数据与配置；输出文件权限在 Unix 为 `0600`（zip）。
- **网络捕获脱敏**：只记录 `http/https/ws/wss`，去凭据与 fragment，query 值替换为 `[redacted]`，超长 URL 截断；缓冲上限 1000 条。
- **进程终止边界**：禁止 PID 0/1、当前壳进程、内核进程；只允许终止当前采样快照中出现的进程（应用/内核子树）。

## 核心引擎

### 模型轨迹（`src/trajectory.rs`）

- `resolve_model_io_dirs(data_root)` 返回 `data_root/cli/debug` 与 `data_root/cli/rollout`。
- `read_model_trajectory(data_root, task_id, limit)` 从 `model-io-*.jsonl` 尾部读取（`DEFAULT_TRAJECTORY_LIMIT = 200`，单文件读取上限 `MAX_TRAJECTORY_READ_BYTES = 32 MiB`），只保留匹配 `task_id` 的记录，返回 `ModelTrajectory`（来源文件、请求数、总/输入/输出/缓存/思考 token、记录列表、截断标记）。
- 记录解析请求/响应、思考/回复/工具调用等 part、工具名、耗时、finish reason、错误栈与 usage；`filter_trajectory(records, query)` 对用户消息、响应文本、模型、工具名与错误做大小写不敏感子串匹配。
- UI 侧搜索框实时过滤、记录展开/收起、按调用来源标签展示、刷新重新读取。

### 存储全 catalog（`src/storage_catalog.rs`）

- 根：`resolve_storage_roots(home_dir, data_base_dir)` 覆盖 Home（`<home>/.nibi`）与自定义数据根；按卷分组（`group_storage_roots_by_volume`，Unix 通过 `dev` 向上找挂载点 + `statvfs`，Windows 通过盘符根 + `GetDiskFreeSpaceExW`，探测失败回退路径分组）。
- 11 类分类（`StorageCategoryId`）：会话记录与数据库、子代理记录、工具输出与临时缓存、模型调用轨迹、开发诊断抓包、日志与崩溃报告、备份、导出与反馈包、Agent 运行时与插件、配置与工作区、其他。
- 清理级别：会话/工具输出/运行时/配置/其他为不可清理；子代理记录/模型轨迹/开发抓包/日志为安全清理；备份/导出需二次确认。
- `run_storage_scan` 后台线程扫描（取消标志、进度回调节流、符号链接不跟随、路径越界保护），`clean_storage_category` 执行前重新校验相对路径、保护前缀与可清理级别；清理后删空父目录（保守保留结构目录）。
- 单测覆盖分类/保护、扫描与取消、清理计划与安全边界、卷分组、日期格式化。

### 资源管理器（`src/resource_monitor.rs`）

- `ResourceSampler::sample(kernel_pid, child_processes)` 每秒采样：Windows 用 ToolHelp 进程快照 + 进程内存/CPU 计数；Linux 读 `/proc/<pid>/stat`；macOS/BSD 用隐藏窗口的 `ps -axo pid=,ppid=,%cpu=,rss=,comm=`；其他 Unix 返回空表并降级显示。
- CPU 以整机百分比（100 = 全部逻辑核）归一；进程按 `base`/`task`/`builtin-plugin`/`community-plugin` 分组；进程表只保留本应用、内核、内核子进程（MCP/插件/任务）子树。
- 网络捕获：`start_network_capture`/`stop_network_capture`/`clear_network_capture`/`network_capture_snapshot`（1000 条有界队列）；Host 自己的 HTTP 请求经 `http.rs` 的 `record_http_request` 喂入；内核经 `process/networkCapture`（`{captureId}` / `{captureId: null}`）开关，`process/networkRequests` 批次由 `ingest_kernel_network_batch` 消费，并记录 `dropped` 计数。
- 终止：`validate_terminate_target` + `terminate_process`（Windows `TerminateProcess`，Unix `SIGTERM`），UI 二次确认，错误在内联展示。
- 单测覆盖采样/分组/百分比归一、网络 URL 脱敏与缓冲上限、终止校验。

### 日志、脱敏、归档与崩溃（`src/logging.rs`、`src/feedback_archive.rs`）

- 日志写 `<config_dir>/logs/YYYY-MM-DD.log`（本地日期、14 天保留、按日清理），panic 写日常日志 + `<config_dir>/crash/panic.log`。
- `Logger::export_logs` / `logging::export_logs_now` 输出 `<data_base>/.nibi/export-log/nibi-logs-<时间>.zip`（打包失败回退同名目录）：3 天 mtime 过滤、只导出白名单来源、跳过 `credentials.json`/`.credentials.json`/`sessions`/`session-bindings`/`checkpoints`/`certs`/`agent-config`/`debug`/退役运行时目录/依赖缓存，逐行 UTF-8/UTF-16 解码后脱敏；附 `about.txt`。
- 脱敏规则对齐旧 `logRedaction.ts` 与 `feedbackPrivacy.ts`：
  - PEM 私钥块、Bearer、HTTP Header、赋值（`key=value`/`key: value`）、连接串凭据、URL query 敏感键（整段 path 隐藏）/普通 URL 去 query、用户目录 `[USER_PATH]`、diagnostic 邮箱 `[EMAIL]`、JSON 递归清洗；
  - 计数键白名单保留 `max_tokens`、`prompt_tokens`、`completion_tokens` 等及 `thinking.budget_tokens`；`access_tokens`/`refresh_tokens`/`session_tokens` 仍脱敏；
  - 反馈正文键整行/整值 `[REDACTED]`；feedback 与 log 输出占位符分别为 `[REDACTED]` 与 `***REDACTED***`。
- 原生崩溃留档：`initialize_crash_capture` 创建 `<config_dir>/crash/{live,archive}`、归档上轮残留、安装原生崩溃过滤器（Windows `SetUnhandledExceptionFilter` + `MiniDumpWriteDump`，非 Windows 留空）；保留最近 5 个 `.dmp` 且除最新外总 ≤100 MiB，保留 mtime 与同名 `.dmp.json` 元数据；稳定 ≥1000ms 的 dump 才归档，清理孤立元数据。panic hook 在 Windows 也写本地 dump。
- 手动日志导出与反馈完整日志归档共用同一脱敏/过滤边界；反馈归档 `prepare_feedback_log_archive` / `create_feedback_diagnostic_archive` 生成 `data_root/feedback/logs/archive-*/nibi-diagnostic-logs.zip`（单文件 ≤8 MiB，总计 ≤32 MiB，0600），对 CLI `config.json` 做安全投影、CLI memory diagnostics 做脱敏与有界采样。

### 反馈客户端与状态机（`src/feedback.rs`、`src/feedback_submit.rs`）

- 端点：`NIBI_FEEDBACK_API_BASE` 最高；否则按 `NIBI_ENV=test` / `NIBI_BASE_URL` / `NIBI_ENDPOINT_ORIGIN` / scoped base 解析；默认 `https://api.nibistudio.cn/api/v1`（test 为 `https://api-test.nibistudio.cn/api/v1`）。
- 认证：只使用 NIBI 登录态（`oauth:nibi:access_token`），未登录提示「请先登录 NIBI 账号后再提交或查看反馈」；请求头 `Authorization: Bearer`、`X-Device-Mid`（`ensure_device_mid`）、`X-Nibi-Client-Version`、`x-request-id`；创建加 `Accept-Language` 与 `Idempotency-Key`。
- 接口：`POST /feedback/ticket`（标题/描述先脱敏，contact 原样）、`GET /feedback/ticket`（仅 limit/offset 入参，和旧客户端一致）、`GET /feedback/ticket/{id}`、`POST /feedback/ticket/{id}/message`（正文脱敏）、`POST /feedback/attachment/upload-credential`、OSS multipart 表单直传（不带 Authorization）、`POST /feedback/attachment/{id}/complete`。
- 限制：图片 ≤5 MiB，日志/其他 ≤32 MiB；描述 ≤4000 字，联系方式 ≤200，标题取首行 ≤80 字；表单截图最多 5 张、补充附件最多 6 个。
- 草稿：`<data_root>/feedback/draft/draft.json` + `screenshots/`（manifest 与 `<index>.bin`）+ `contact.txt` 联系方式偏好（`data_root` 为 `config_dir.parent()`，默认 `<dataBase>/.nibi`）；输入 400ms 防抖只写文本，截图/开关变化写全量；截图总大小 >20 MiB 时跳过截图持久化（文本仍保存）；成功提交后清草稿但保留联系方式偏好。
- 截图压缩：源文件 ≤20 MiB，最长边缩到 2048，JPEG 质量 90→50 逐轮尝试、每次缩小 20%，最多 5 轮，输出 ≤5 MiB。
- 提交状态机 `run_feedback_submission`：连接 → 创建工单（进度事件 `TicketCreated`）→ 逐张上传截图（单张失败汇总写入系统评论，最终 Partial）→ 可选完整日志归档（失败写系统评论且不降级为成功，最终 Failed 并保留 `ticket_id`）→ Success；取消标志在任何阶段检查，已创建工单时可从详情/进度卡重试日志上传；`submit_supplement` 先评论取 `message_id` 再上传补充附件，缺失 `message_id` 拒绝。
- 设备快照：`current_device_snapshot()` 采集应用版本/commit/构建时间与 OS 类型/平台/架构/版本；Windows 用 `RtlGetVersion`，Unix 用 `uname`，不采集 electron_version/node_version；当前模型/可选模型摘要由 `build_model_context` 单独注入。
- 本地工单缓存 `FeedbackTicketStore`：`<data_root>/feedback/tickets.json`，最多 200 条，旧状态迁移为「已提交」；列表/详情/补充成功后回写。

## UI 与菜单接线

- Help 菜单新增「模型轨迹 / 资源管理器 / 反馈」三项（`menu.model_trajectory`、`menu.resource_manager`、`menu.feedback`，zh-CN/en-US 同步），并注册 shell actions `ShowModelTrajectory`、`ShowResourceManager`、`ShowFeedbackCenter`。
- 诊断面板顶部新增同名按钮，并新增「崩溃留档」列表（归档 `.dmp` 名称与大小）与原有导出日志按钮；`export_logs` 已走 zip 导出。
- 主窗口 overlay（按此顺序挂载）：资源管理器、模型轨迹、反馈中心。
  - 资源管理器三个 tab：进程（系统/应用 CPU/内存摘要、分组、终止二次确认/错误/提示）、存储（卷卡片、根/分类选择、扫描进度/取消、清理二次确认/结果）、网络（捕获 ID、过滤、分页、刷新/清空）。
  - 模型轨迹：当前会话 taskId、刷新、搜索、来源文件、统计、记录卡片（展开/收起）。
  - 反馈中心：登录门禁（Device Flow 设备码/链接/复制/取消，2 秒轮询进入登录后状态）、提交页（描述/截图/联系方式/日志开关/进度/取消/重试日志/查看我的反馈）、我的反馈列表、详情时间线、补充评论与附件。
- 输入订阅：描述/联系方式/评论输入变化触发 `feedback_form_changed` 防抖保存；轨迹搜索输入变化触发 `set_trajectory_query`。

## 测试与验证

- 新增测试：`trajectory` 3、`storage_catalog` 6、`resource_monitor` 5、`feedback` 8、`feedback_archive` 5、`feedback_submit` 5，`logging` 扩展至 8（脱敏、zip 导出、崩溃归档、UTF-16、计数键白名单等）；并同步扩了 `menus` 的 Help 菜单断言。
- 验证命令（提交前）：
  - `cargo fmt --check`
  - `cargo clippy --locked --all-targets -- -D warnings`
  - `cargo test --locked`
  - `node scripts/check-public-repo.mjs`
- 全量测试结果：467 passed / 3 ignored；fake-kernel 契约 7 passed（3 个 `#[ignore]` 为需要真实 `nibi-rs app-server` 与测试工作区的用例）。

## 边界与未做项

- 未做真实窗口人工点验（浮层/focus/窄侧栏布局）；反馈真实登录账号与真实后端/OSS 上传未在本轮真机验证（客户端单测用 fake transport 覆盖请求头、脱敏、幂等键、multipart 与 complete 流程）。
- Windows 原生 minidump 留档已编译并通过单元测试（归档/清理），但未真实触发未处理异常崩溃验证 WER/`MiniDumpWriteDump` 产物；macOS/Linux 仅保留 panic 日志路径，无原生 dump 写入（`write_minidump_file` 返回 false）。
- 截图选择使用 `rfd` 文件对话框，未做剪贴板粘贴截图内嵌缩略图预览；提交取消只置标志，在途 `curl` 网络请求返回后才生效。
- 资源管理器 macOS/BSD 的 CPU 来自 `ps %cpu`（非整机归一瞬时口径），Windows 进程 CPU 使用系统进程时间差；未采样到的进程不展示（`sampled=false` 仅保留给子进程模型）。
- 模型轨迹只读 `cli/debug` 与 `cli/rollout` 尾部及最近 200 条/32 MiB，不解析旧 Node 专有格式之外的未知版本字段；无轨迹时给出明确空态。
- 存储清理不删除会话权威数据、配置、运行时与工具输出等受保护分类；清理结果以本次扫描为准，扫描期间磁盘变化可能使释放大小有偏差。
- 网络捕获只覆盖经 Host `http.rs` 的请求与内核 `Egress` 观察者，不抓取浏览器 WebView2 进程或系统级流量；`captureId` 轮换会丢弃未发送批次。
- 崩溃留档列表只在诊断面板展示，无打开目录/删除操作；遥测端点保持无新增。
