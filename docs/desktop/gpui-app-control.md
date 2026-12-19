# GPUI 原生壳 AppControl 协议（W1-03）

实现位置：`apps/nibi-desktop-gpui/src/app_control.rs`（协议常量、严格解析、幂等回执、取消/超时桥接、任务/项目查询封装）、`src/reverse.rs`（`appControl/*` 分派与无 dispatcher 回退）、`src/kernel.rs`（读取反向路由器注入）、`src/host/mod.rs`（Host 装配 dispatcher）、`src/app/state.rs`（桥接通道与 UI 监听）、`src/app/actions/app_control.rs`（UI 线程处理）、`src/task_index.rs`（`task_record` / `read_projects`）。

## 1. 请求入口与线形

- 内核读取线程遇到 7 个 `appControl/*` 方法时交给 `ReverseRouter::dispatch_app_control`：先由 `app_control::parse_request` 严格解析；不合法直接回 `{ok:false,error:{code:"invalid_input",message}}`，不调用 Host。
- 合法请求交给 `AppControlDispatcher`（生产为 `AppControlBridge`）。`dispatch` 立即返回，不阻塞内核读取线程；后台 `nibi-app-control` 线程把 `AppControlCall` 经无界通道投递给 GPUI UI 线程（与启动请求监听同类），等待 UI 回包后写入内核 stdin。
- 未装配 dispatcher 时保持 W1-01 最小协议：`cancel`/`sessionCreated` 回 `{ok:true,result:{}}`，其余回 `unavailable` 信封（fake-kernel 默认场景依赖该行为）。
- 方法集合（封闭）：
  - `appControl/listProjects`
  - `appControl/openSession`
  - `appControl/setSessionArchived`
  - `appControl/setSessionPinned`
  - `appControl/sessionArchived`（内部只读查询，供 CLI fork 门禁）
  - `appControl/cancel`
  - `appControl/sessionCreated`（内核建/分叉会话后的单向通知）

## 2. 严格校验（对齐 Node zod schema）

- 信封只允许 `callerSessionId`、`callId`、可选 `turnId`、`workspacePath`、可选 `workspaceIdentity`、`input`；出现未知字段即 `invalid_input`。
- 标识符（`callerSessionId`/`callId`/`turnId`/`workspaceIdentity`/`sessionId`/`requestId`）必须是 1–4096 个 UTF-16 码元、首尾无空白、不含 NUL 的规范字符串。
- `workspacePath` 必须是 `/`、`C:\`/`C:/` 或 `\\server\share` 形式的绝对路径（≤4096、无 NUL）。
- 每个动作 `input` 必须是严格对象：
  - `listProjects`：仅可选 `query`（字符串，≤4096）；
  - `openSession` / `sessionArchived` / `sessionCreated`：仅 `sessionId`；
  - `setSessionArchived`：`sessionId`、布尔 `archived`、`requestId`（缺一或类型错即拒绝）；
  - `setSessionPinned`：`sessionId`、布尔 `pinned`、`requestId`；
  - `cancel`：仅空对象 `{}`。
- `turnId`、`workspaceIdentity` 若存在但非字符串或非规范，同样判 `invalid_input`（不接受 `null`）。

## 3. 方法与行为

| 方法 | 行为 |
|---|---|
| `listProjects` | 读取 Node `projects` 表（`deleted=0 AND host_id='local'`，按 `position, project_id` 排序）；W1-05 起该表由 `project_storage` 0005 迁移创建，空表按 Node CONTRACT 返回空列表（settings 为空不推断项目）。仅当表尚不存在（旧库/非迁移路径）时把当前工作区投影为一个项目，`projectId` 与 Node 旧版 `legacy-single-root:<sha256(JSON.stringify(["local", rootPath]))>` 一致，标题为目录名。`query` 去首尾空白转小写后同时匹配标题与 `projectId`。`searchScope` 返回 host scope；任务索引不可用时返回空 `scopes` + `unavailableSources:[{sourceServerId:"local",reason:"Project service is unavailable"}]`（不伪造已搜索）。 |
| `openSession` | 先 `sync_task_index()`，再按当前工作区查 `tasks`（排除 `deleted=1` 与 Node 的 `cli_deleted=1`）。未知/已删除目标回 `forbidden`；已归档目标回 `{status:"unavailable",reason:"project.task-not-found"}` 且不导航、不自动取消归档；未归档目标切回「全部」筛选并 `activate_session`（若尚未选中或处于草稿态），回 `{status:"opened",uiTarget:"gpui-main-window"}`。 |
| `setSessionArchived` | 按 `(callerSessionId, requestId)` 查幂等回执；冲突回 `conflict`，命中直接重放缓存结果。未命中则解析目标（未知/已删除 `forbidden`），调用 `TaskIndex::set_archived`：成功回 `{status:"applied",requestId}`，任务索引写入失败回 `{status:"unknown",requestId,reason}`（仍缓存回执）；结果缓存容量满回 `unavailable`（旧回执保留）。成功/失败后均 `cx.notify()` 刷新侧栏。 |
| `setSessionPinned` | 同上，写 `tasks.pinned`；回执键与冲突判定相同。 |
| `sessionArchived` | 解析目标后回 `{archived:true|false}`；未知/已删除 `forbidden`，任务索引不可用 `unavailable`。 |
| `cancel` | 按 `(callerSessionId, callId)` 从 pending map 移除并置取消标志，立即回 `{ok:true,result:{}}`；在途等待线程最多 10 ms 内回 `{ok:false,error:{code:"cancelled"}}`，迟到 UI 回包被丢弃。`sessionCreated` 不登记 pending（与 Node 一致）。 |
| `sessionCreated` | 若信封 `workspacePath` 与当前工作区一致（Windows 忽略大小写与分隔符差异），异步调用内核 `session/list` 合并进会话列表（保留较新的 phase/交互/标题/活动时间）、同步任务索引并 `reconcile`；其他工作区只记调试日志；立即回 `{ok:true,result:{}}`。 |

## 4. 幂等回执与桥接超时

- `AppControlReceipts`：key 为 `(callerSessionId, requestId)`（进程内 HashMap，不落盘），指纹为 `JSON([method, parsedInput])`；相同指纹重放返回原结果且不重复执行写操作，不同指纹回 `{code:"conflict",message:"requestId already belongs to a different request"}`。上限 `MAX_RECEIPTS = 4096`，满时保留旧回执、新请求在动作执行后按 `unavailable` 拒绝（与 Node `remember` 相同顺序）。只有产生成功信封的动作结果才写入回执（`forbidden` 等错误不缓存）。
- `AppControlBridge`：超时 60 s（与 Node `DEFAULT_TIMEOUT_MS`/内核 `LIMIT_SECONDS` 一致），到期回 `unavailable`（"App control request timed out"）；UI 通道关闭或 UI 无响应均按 `unavailable` 失败，不回退到其他入口。pending 清理按 `Arc::ptr_eq` 仅移除本次登记。

## 5. 范围与边界

- GPUI 当前是单工作区 Host：目标解析只覆盖当前工作区的任务索引行；远端项目/远端会话（`sourceServerId`）随远程工作区阶段接入，当前不会伪造远端来源，也不会跨来源搜索或写入。
- `projects` 表及其 0005–0009 迁移账本由 W1-05 的 `project_storage` 建立；`listProjects` 直接读取该表，项目 CRUD/多根/分组等见 [`gpui-task-organization.md`](gpui-task-organization.md)。
- 归档/置顶只改 `tasks-index.sqlite` 的 `tasks` 行并刷新 UI，不中断运行中的会话、不改内核会话库；`openSession` 复用既有会话激活/订阅链路，`uiTarget` 固定为 GPUI 主窗口标识。
- `sessionCreated` 的刷新是 best-effort：通知回包不等待 `session/list`；若内核随后通过 `sessions-index` 推送快照，会按既有合并逻辑收敛。

## 6. 验证

- `cargo fmt`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked` 通过：159 passed / 3 ignored（W1-05 后）；fake-kernel 契约 5 passed。
- `app_control::tests` 7 项：
  1. `parses_strict_envelopes_and_action_inputs`：信封/输入/动作解析与 12 类非法输入拒绝；
  2. `receipts_dedupe_conflict_and_preserve_entries_at_capacity`：同指纹重放、指纹冲突、4096 容量满保旧回执；
  3. `list_projects_reads_migrated_projects_table_and_filters`：空 `projects` 表返回空列表、Node `projects` 表读取与排序（隐藏 deleted/非 local）、查询过滤；
  4. `legacy_project_id_matches_node_legacy_single_root_digest`：与 Node `legacy-single-root:` SHA-256 算法一致；
  5. `archive_and_pin_mutations_are_idempotent_and_scope_checked`：归档/置顶写入、回执重放不重复执行、冲突、未知/已删除 `forbidden`、归档查询与打开前检查；
  6. `bridge_routes_requests_to_ui_thread_and_handles_cancel_timeout_and_close`：UI 线程投递、cancel 取消在途、超时、通道关闭；
  7. `reverse_router_uses_dispatcher_and_keeps_no_dispatcher_fallbacks`：路由器严格解析后交给 dispatcher，无 dispatcher 保留旧回退。
- fake-kernel 用例 `app_control_bridge_routes_kernel_reverse_request`：真实读取线程 → `ReverseRouter` → `AppControlBridge` → 测试 UI 线程 → 回包全链路（`appControl/listProjects` 收到 `query:"alpha"` 并返回项目）。
- 未自动化的部分：`openSession` 在真实 GPUI 窗口里的视觉切换与 `sessionCreated` 后的列表刷新依赖窗口事件循环，由真机验收覆盖；Node 的远端来源聚合/跨来源路由随远程阶段（W3-01）补齐。
