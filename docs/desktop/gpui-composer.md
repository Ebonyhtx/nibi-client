# GPUI 原生壳 Composer 完整化（W1-07）

实现位置：`apps/nibi-desktop-gpui/src/attachment_upload.rs`（附件校验、分块事务与错误分类）、`src/prompt_history.rs`（per-workspace 提示历史与持久化）、`src/app/mod.rs`（`PendingAttachment` 状态机）、`src/app/state.rs`（上传队列、事件监听与提示历史状态）、`src/app/actions/composer.rs`（附件/拖拽/粘贴/上传调度/发送与命令字段）、`src/app/render.rs`（附件 chips、drop surface、提示历史键捕获）、`src/kernel.rs`（V4 附件 RPC 与命令字段）。

## 1. 附件状态机与上传事务

状态：

```text
本地真实路径 ------> Ready（零拷贝，无伪造进度）
内联字节（会话内）/ 剪贴板文本
  -> Queued -> Uploading -> Committing -> Ready
                  |             |
                  +-- 失败 --+--+-> 500ms 自动重试一次（transient）
                               +-> Failed（手动重试重置重试预算）
删除附件 / 切换会话 / 清空 -> 置取消标志并 abort 在途暂存
```

- 上限与校验：单附件 20 MiB、最多 8 个附件、最多 64 片、每片 384 KiB（低于协议 512 KiB decoded 上限）；PDF 额外校验 20 MiB 上限与 `%PDF-` 5 字节文件头；`.ts/.mts/.cts` 的 `video/*` 误判归一为 `text/typescript`；PDF 归一为 `application/pdf`。
- V4 上传事务（`attachment_upload::run_upload_transaction`）：`v4/attachment/begin`（带 `connectionId`/`uploadId`/`fileName`/`mime`/`totalBytes`/`totalChunks`/`sha256:` checksum）→ 按服务端 `nextChunkIndex` 续传 → 逐片 `v4/attachment/chunk` 并校验严格递增 → `v4/attachment/commit` 取 `ref`；任何分片失败/无效服务端进度/取消都会尽力 `v4/attachment/abort`。`begin` 返回 `committed` 时直接复用其 `ref`。取消发生在 commit 之后时仍 abort 并丢弃本轮结果。
- 调度（`app/actions/composer.rs`）：`attachment_upload_queue` + 活跃计数，并发上限 2；UI 线程通过 `smol::channel::unbounded` 接收 `Progress`/`Finished`/`RetryDue` 事件；仅当 `attachment_id + attempt` 匹配且仍处上传态时更新进度；`Failed` 事件总会归还并发槽并 pump 队列。进度单调且 commit 前最高 99%，成功后 Ready（100%）；`is_transient_upload_error` 与 Node 黑名单对齐（取消、`payloadTooLarge`/`toobig`、`invalidBase64`、`invalidServer*`、`frameTooLarge`、权限/`ENOENT`/`not found`/`unsupported`、缺少内容、远端未物化、超 20 MiB 等不自动重试）。
- 本地路径附件（文件选择器、拖拽、剪贴板文件路径、草稿态剪贴板图片/长文本临时文件）直接 `Ready` 并以绝对路径作为 `AttachmentRef.ref` 零拷贝提交。
- 会话内粘贴的图片与长剪贴板文本走内联字节上传；长文本（UTF-16 code unit ≥ 15 KiB，与 Node `LONG_PASTE_TEXT_ATTACHMENT_CHAR_THRESHOLD` 一致）生成 `clipboard-text` 附件并携带 `sourceKind:"clipboard-text"`，草稿态无会话时落临时文件。
- 发送门禁：`submit_message` 与发送按钮都要求全部附件 `is_ready()`；存在未就绪附件时提示“请等待附件上传完成或处理失败附件后再发送”，不产生 `sendText`/队列命令。编辑重发时 `editUserQuery.attachments` 始终显式发送当前完整引用列表（含 `[]` 清空语义）；在途上传失败/取消保留 chip 并允许手动重试；不自动发送已就绪附件。
- 移除附件立即从列表与队列移除并触发 `PendingAttachment::drop` 的取消标志；仍在后台运行的上传在下一个检查点 abort，其 `Finished` 事件只归还并发槽。

## 2. 拖拽入窗与粘贴

- 对话 pane 根节点（时间线 + 状态区 + composer 的唯一 drop surface）注册 `on_drop::<ExternalPaths>` 与 `drag_over::<ExternalPaths>` 高亮；主输入框不再单独注册 drop。
- 拖入文件进入附件队列；草稿态拖入目录按附加工作目录规则处理（工作区内忽略、去重、上限 256）；非草稿态拖入目录给出提示不加入。
- "粘贴"按钮支持剪贴板图片（会话内内联上传 / 草稿态临时文件）、文件路径（按路径去重）与长文本附件；剪贴板含长文本时优先文本（避免 Excel 等同时给出合成图片时误当图片）。
- `Ctrl/Cmd+V` 在 composer 聚焦时拦截：剪贴板无文本且只有图片/文件时转成附件；有文本且达长粘贴阈值时转 `clipboard-text` 附件；普通文本保持原生粘贴（保留表格文本优先语义，且不把同剪贴板的合成 PNG 当附件）。

## 3. PDF 边界

- Composer 侧覆盖：PDF MIME/大小/`%PDF-` 校验、内联 PDF 的 V4 分块上传、PDF 文档卡片（`PDF` 类型 chip + 文件名/大小/状态）。
- 已发送 PDF 的历史预览、`pdf-cache` 物化、按 `attachment/read` 的 512 KiB 分块读取与 provider 页引用（`supportsPdf` / `[PDF: source: <path>]`）由内核与既有 `src/attachments.rs` 只读查询承担；GPUI 内嵌 PDF 分页渲染/页引用 UI 仍按迁移计划归入 W1-10 预览深化，本切片未新增 PDF 渲染器。

## 4. 命令缺失字段补齐

| 命令 | W1-07 补齐字段 |
|---|---|
| `sendText` | `requestedDelivery`（Cmd/Ctrl+Enter 反转 `followupMode`：guide→queue，其余→startNow；确认条保留该值）、`modelSelection`、`mode`、`planEnabled` |
| `createSession.firstInput` | `mode`、`planEnabled`（`plan` 折叠为 `mode=build, planEnabled=true`）；原有 `modelSelection`/`attachments` 保留 |
| `editUserQuery` | `conversationQuotes`、`modelSelection`、`attachments` 显式替换（含 `[]` 清空） |
| `editQueueItem` | `conversationQuotes`、`modelSelection`、`mode`、`planEnabled`（附件仍禁止在队列编辑中修改） |
| `sendGoalCommand` | `modelSelection`、`mode`、`planEnabled` |
| `sendQueuedNow` | `modelSelection`（当前会话模型/思考档位） |
| `stop` | `expectedForegroundExecutionId`（取快照 `control.activeWorks[].foregroundExecutionId`，防止迟到 stop 误杀后续执行） |

`createSession.cwd/worktreeCreation` 与 `forkAssistant.targetCwd` 已由 W1-08 受管 Worktree 补齐（见 [`gpui-worktree.md`](gpui-worktree.md)）。`createSelectionSideSession.firstInput` 仍只传文本（模型沿用父 runtime 继承）。

## 5. 提示历史

- 与 Node `promptHistory.ts`/`promptHistoryStorage.ts` 对齐：最多 30 条、trim 后末尾连续去重（保留 A/B/A）、↑ 从 None 到最新否则向前/停在 0、↓ 从 None 到最新、索引在最新时再按 ↓ 清空；只在输入为空或已处于历史浏览态且无 Ctrl/Cmd/Shift/Alt 修饰键时接管。
- 按工作区隔离持久化到 `<config_dir>/gpui-prompt-history.json`（JSON map：workspace 路径 → 字符串数组，≤4 MiB，临时文件 + rename 原子写，损坏文件按空处理）；启动与切换工作区时重新加载。
- 发送前同步追加并写盘（失败时若历史未被其他发送改动则回滚为发送前快照）；手动编辑正文后退出历史浏览态；历史浏览态下不弹出 slash/mention 候选面板。

## 6. 验证

- `cargo fmt`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked` 通过：168 passed / 3 ignored；fake-kernel 契约 5 passed。
- 新增/覆盖测试：
  - `attachment_upload::tests` 5 项：分块/base64/checksum 与空内容、服务端续传与 commit、取消/分片失败 abort、`begin` 已 committed 复用、PDF 校验与 transient 错误分类；
  - `prompt_history::tests` 3 项：trim/去重/上限、↑/↓ 状态机、按工作区持久化与损坏文件恢复；
  - `model::tests::derives_foreground_execution_mode_plan_and_model_selection`：`foregroundExecutionId`、模型选择、`mode/planEnabled`（含 `plan`→`build+plan`）推导；
  - `tests/fake_kernel_contract.rs`：在既有 round-trip 契约用例中验证 `sendText`/`createSession`/`editUserQuery`/`editQueueItem`/`sendGoalCommand`/`sendQueuedNow`/`stop` 新字段、`v4/attachment/begin|chunk|commit|abort` 请求与响应。
- 尚未自动化：真实窗口文件拖拽手势与放置位置、`capture_key_down` 对 ↑/↓/Ctrl+V 的端到端键盘事件、真实内核下内联图片/PDF 上传与历史重试的异步 UI 流程；这些留给后续无头 GPUI/真机验收。附件草稿仍随会话/工作区切换清空（未做跨任务草稿恢复，Node 为按 workspaceKey + composer scope 恢复；如需对齐将在后续切片单独补齐）。
