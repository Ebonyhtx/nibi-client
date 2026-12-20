# GPUI 原生壳退出清理、日志与流式渲染（W0-06 / W0-07 / W0-09 / W0-10；W2-10 扩展日志/崩溃归档）

## 1. 优雅退出与进程清理（W0-06）

实现位置：`src/kernel.rs`（`shutdown_gracefully` / `process_job` / `spawn_with_binary`）、`src/platform.rs`（Windows Job Object）、`src/host/mod.rs`（`shutdown_kernel_gracefully`）、`src/app/state.rs` + `src/app/actions/kernel.rs`（`on_app_quit` 回调与 `shutdown_for_quit`）。

- **退出回调**：窗口层创建时通过 `cx.on_app_quit` 注册同步清理：停止登录子进程、清空 `prompt_enhance`/`git_generate` 挂起状态与订阅状态，然后调用 `Host::shutdown_kernel_gracefully(150ms)`。
- **协议关闭**：`KernelClient::shutdown_gracefully` 先丢弃内核 stdin（`nibi-rs app-server --stdio` 读到 EOF 后自行收尾退出），在给定宽限期内每 5 ms `try_wait` 轮询；超时仍未退出才 `kill()` 并 `wait()`。
- **GPUI 预算**：`gpui` 的 `SHUTDOWN_TIMEOUT` 为 200 ms；GPUI 壳给内核 EOF 留 150 ms（`QUIT_KERNEL_GRACE`），避免退出 future 被框架截断。
- **Windows 关机/强杀**：`KernelClient::spawn_with_binary` 在子进程启动后立即 attach 到带 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 的 Job Object（句柄作为 `ProcessJob` 保存在 `KernelClient` 中）。壳进程正常退出、崩溃或 Windows 关机/注销强杀进程时，内核随 Job 关闭被终止，不留下孤儿 `nibi-rs`；GPUI 的 Windows 平台自身会把 `WM_ENDSESSION` 转成 `on_quit`，与 Electron 缺失该监听相比多一层保障。
- **macOS / Linux**：Cmd+Q 与窗口关闭走同一 `on_quit -> on_app_quit` 路径；Linux 桌面会话退出/窗口关闭释放锁文件（文件锁随进程退出自动释放）。`shutdown()`（立即 kill）仍用于重连/切换工作区时的旧内核替换。
- 尚未实现：退出前运行中会话/Worktree 的确认弹窗（`shouldConfirmAppQuit` 对应能力随 W1-08/W2-01 引入）；Windows `WM_QUERYENDSESSION` 阻塞原因（`ShutdownBlockReasonCreate`）未使用，依赖 Job Object 保证子进程清理。

## 2. 日志、脱敏与崩溃基础（W0-07）

实现位置：`src/logging.rs`（全局日志、脱敏、panic 钩子、导出）、`src/kernel.rs`（内核 stderr 泵线程）、`src/app/actions/panels.rs` + `src/app/render.rs`（诊断面板「导出日志」按钮）、`src/main.rs`（启动最早调用 `init_logging()`）。

- **目录与轮转**：`<config_dir>/logs/YYYY-MM-DD.log`（本地时区日期；Windows 用 `GetLocalTime`，Unix 用 `localtime_r`）；行格式 `[YYYY-MM-DD HH:MM:SS] [LEVEL] [pid:<pid>] [<source>] <message>`；启动时清理超过 14 天的日期命名 `.log`（非日期文件不动）。
- **内核 stderr**：`KernelClient` 以 `Stdio::piped()` 启动内核并起 `nibi-kernel-stderr` 线程逐行读取，经 `logging::kernel_stderr_line` 以 `kernel-stderr` 来源写入日志（单行最长 4000 字符）。
- **脱敏（W2-10 对齐旧 `logRedaction.ts`）**：写入日志与导出时统一走 `redact_log_text`，反馈正文另走 `redact_feedback_text`/`redact_feedback_diagnostic_text`（占位符 `[REDACTED]`）：
  - PEM `PRIVATE KEY` 块 → `***REDACTED***`；
  - 敏感键名（`password/passwd/pwd/secret/token/credential/api_key/access_key/private_key/auth/cookie/dsn/connection_string/database_url/db_url`，大小写与 `-`/`_` 归一）对应的 JSON 字符串/赋值/Header/查询参数值 → 脱敏；`Bearer <token>` 保留 `Bearer ***REDACTED***`；连接串 `scheme://user:pass@host` 只脱敏凭据部分；普通 URL 去 query/fragment/userinfo，query 敏感键整段 path 隐藏；行首敏感赋值按旧规则把行内剩余内容视为值（后面仍有 `=` 赋值时逐字段处理）；反馈 diagnostic 还包括用户目录 `[USER_PATH]`、邮箱 `[EMAIL]`、正文键整行/整值 `[REDACTED]` 与 JSON 递归清洗；
  - 计数键豁免为显式白名单：`token_count`/`tokenizer` 及 `prompt/completion/total/input/output/reasoning/max/budget/audio/candidates/thoughts/cached*/uncached*/cache*` 等前缀的 `*_tokens`/`*_token_count`/`*_tokens_details`；支持嵌套键末段（如 `thinking.budget_tokens`）；`access_tokens`/`refresh_tokens`/`session_tokens` 等凭据复数键仍脱敏；另有 `public_key`、`keyword(s)`、`build_snapshot`、`author*` 非敏感键豁免。
- **panic / 崩溃钩子（W2-10 扩展）**：`init_logging()` 安装 `std::panic::set_hook`，panic 时记录位置、payload 与 `Backtrace::force_capture()`，写入日常日志并追加 `<config_dir>/crash/panic.log`（同样脱敏）；同一初始化流程调用 `initialize_crash_capture` 建立 `<config_dir>/crash/{live,archive}`、归档上一轮残留 dump 并执行保留策略（最近 5 个 `.dmp`，除最新外总 ≤100 MiB，保留 mtime 与同名 `.dmp.json`，稳定 ≥1000 ms 才归档，清理孤立元数据）。Windows 安装 `SetUnhandledExceptionFilter` + `MiniDumpWriteDump` 并在 panic hook 中写 `<config_dir>/crash/archive/panic-*.dmp`；macOS/Linux 只保留 panic 日志，不写原生 dump。
- **导出入口**：诊断面板「导出日志」按钮调用 `logging::export_logs_now()`，将 `<config_dir>/logs`、`<config_dir>/crash` 与 `<storage_root>/cli/log` 脱敏输出到 `<data_base>/.nibi/export-log/nibi-logs-<YYYYMMDD-HHMMSS>.zip`（打包失败回退同名目录，Unix 权限 `0600`），附 `about.txt`（版本/时间/平台/文件数）；`logs/` 按 3 天 mtime 过滤；跳过 `credentials.json`/`.credentials.json`/`sessions`/`session-bindings`/`checkpoints`/`certs`/`agent-config`/`debug`/退役运行时目录/依赖缓存；符号链接不跟随；文本按 UTF-8/UTF-16 解码后逐行脱敏。反馈完整日志归档共用同一过滤/脱敏边界（见 `docs/desktop/gpui-observability-feedback.md`）。

## 3. 流式渲染与滚动性能（W0-09）

实现位置：`src/model.rs`（`MarkdownCache` / `markdown_text` / `render_row_markdown`）、`src/app/actions/kernel.rs`（`schedule_conversation_refresh` / `flush_conversation_render` / `conversation_sticks_to_bottom`）、`src/app/actions/resources.rs`（`refresh_markdown` 直接借用缓存）、`src/app/mod.rs`（`should_stick_to_bottom`）。

- **帧合并**：`KernelEvent::Frame` 的 snapshot/deltas 不再逐条 `set_text`；只标记 `conversation_render_dirty` 并预约一次 16 ms 定时器（`RENDER_COALESCE_DELAY`），同一窗口内的多个 delta 在 `flush_conversation_render` 合并为一次 `refresh_markdown` + `scroll_to_bottom` + `cx.notify()`。
- **行级缓存**：`ConversationState` 增加 `MarkdownCache`：按 row id 缓存每个片段与在整段 Markdown 中的结束偏移；`row.delta` 只失效该行、从该行起截断并重拼后缀（流式 token 通常只重渲染最后一行）；`row.removed` 从 `fromRowId` 起失效；snapshot 全量失效。`refresh_markdown` 使用 `markdown_text()` 返回的借用 `Ref<str>`，不再每帧克隆整段长会话字符串。
- **保持滚动位置**：`ScrollHandle` 的偏移向下为负、`max_offset` 为正；距底部 ≤24 px 视为贴底并自动滚动。用户上翻超过阈值后，新 delta 不调用 `scroll_to_bottom`；切换/新建会话/首次快照通过 `conversation_force_bottom` 仍强制回到底部。
- **基准（CI 单测）**：`model::tests::long_session_streaming_benchmark_stays_incremental` 构造 2000 行会话并流式施加 500 次 `row.delta`，断言每次只重渲染 1 行（`row_renders == 500`）且总耗时 <5 s（本机 debug 实测约 0.67 s，含测试构造的 `serde_json` 开销）；`markdown_cache_rebuilds_only_dirty_rows_and_matches_fresh_render` 验证增量结果与全量重建一致。

## 4. fake-kernel 契约测试（W0-10）

实现位置：`tests/fake_kernel_contract.rs`（`[[test]] harness = false`，双身份：测试运行器 / 被 `KernelClient::spawn_with_binary` 以 `app-server --stdio --surface desktop` 拉起时作为 fake kernel）。场景由工作区目录的 `fake-scenario.json` 选择，不使用进程级环境变量，可并行。

- 覆盖：`session/list` + 反向请求（fake 发 `session/readReplyLanguage`，客户端读线程应答后由 fake 回执）、独立用例 `reverse_request_router_answers_host_protocol_methods` 一次发 8 条反向请求验证路由器（见 `docs/desktop/gpui-reverse-requests.md`）、`v4/conversation/subscribe` ack 与完整快照帧、乱序分片帧（base64、2 片先 1 后 0 重组）的增量帧、`row.delta` 完整增量帧、`startup/storageState` / `session/lifecycle/changed` / `v4/telemetry/event` 通知、`rowsRange` 分页参数回显、`v4/sessionsIndex/reconcile`、`resync`/`unsubscribe`、`v4/command` CAS（`sendQueuedNow` accepted/stale 错误映射）、`workspace/generateText` 参数与 `workspace/cancelGenerateText`（首取消 true/再取消 false）、请求超时与取消清理、stdin EOF 触发的优雅退出（fake 写退出标记）、崩溃（fake 立即退出 → 挂起请求立即失败 + `KernelEvent::Exited`）后新客户端重连。
- 运行：随 `cargo test --locked` 执行，输出 `fake kernel contract tests: 7 passed; 0 failed`。
