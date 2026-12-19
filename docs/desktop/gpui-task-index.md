# GPUI 原生壳任务索引 SQLite 迁移（W1-04）

实现位置：`apps/nibi-desktop-gpui/src/task_index.rs`（`TaskStore`/`TaskIndex`、schema 引导、旧 JSON 导入、会话元数据同步）、`src/app/state.rs`（按当前工作区加载）、`src/app/actions/kernel.rs`（切换工作区重载与 `sync_task_index`）、`src/app/actions/{composer,turns,session}.rs`（新建/分叉/重命名后的同步钩子）。

## 1. 数据库与连接

- 路径：`ShellPaths::tasks_index_sqlite()` → `<config_dir>/tasks-index.sqlite`（与 Electron/Node Host 共用；`<config_dir>` 为 `<dataBaseDir>/.nibi/v2`）。
- 连接 PRAGMA 与 Node `TaskIndexRepo` 对齐：`busy_timeout = 5000`、`foreign_keys = ON`、`journal_mode = WAL`、`synchronous = NORMAL`、`journal_size_limit = 67108864`。
- 单写者：每个窗口仅持有当前工作区的一个 `TaskIndex`/连接，写操作使用 `BEGIN IMMEDIATE` 事务；进程级由 W0-05 单实例锁限制只有一个 GPUI 实例写同一 `config_dir`。与 Electron 并行运行时由 SQLite WAL + busy_timeout 协调。
- 归档/置顶/删除状态只存 `tasks` 表（`archived` / `pinned` / `deleted` 列）；`gpui-task-index.json` 不再作为最终权威。

## 2. Schema 引导与 Node 兼容策略

`TaskStore::open` 幂等确保以下结构存在（`ensure_schema`）：

- Node `task_index` 基础表：`tasks`、`task_groups`、`task_group_members`、`task_group_view_node_orders`、`task_group_workspace_bootstraps`、`automations`、`automation_runs`、`off_peak_tasks` 及各自基础索引；
- 补齐 Node `0001_adopt_task_schema` 的冻结列（`tasks.title_overridden` / `last_unread_at` / `searchable_text` / `cron_automation_id` / `off_peak_task_id`，以及 `automations`/`automation_runs`/`off_peak_tasks` 的对应列）与索引；`off_peak_tasks` 存在重复活动绑定时跳过唯一索引（与 Node 相同）；
- Node `0006_task_group_admissions` 的 `task_group_admissions` 表与 `0008_task_permanent_deletion` 的 `task_purge` 表/两个触发器。

**不写 Node 迁移账本、不提前添加后续迁移专属列**：

- 不创建/修改 `tasks_schema_migration` 与 `schema_migration`；
- 不创建 `tasks.project_id` / `host_id` / `root_path` / `cli_*`（Node `projectStorage 0005` 的 `addProjectSchema` + `migrateProjects` 负责补齐与归属迁移）；
- 不创建 `tasks.worktree_root` / `unarchived_at`（Node `0008`/`0009` 的裸 `ALTER TABLE` 负责添加）。若打开时 `unarchived_at` 已由 Node 迁移存在，取消归档会同步写入该列时间戳，与 Node `updateTaskState` 行为一致。

因此：
- GPUI 先建库后由 Electron 打开时，Node 的 `tasks_schema_migration` 0001–0008 与 `projectStorage` 0005–0009 仍会按序执行并安全补齐其余结构；GPUI 同步写入的任务行带真实 `created_at`/`updated_at`/`title`/`meta_json`，Node `initializeLegacyTaskIdentity` 会将其作为旧版任务接管并补齐 CLI 事实。
- Electron/Node 已迁移的库由 GPUI 打开时，账本行与已有 `project_id`/`worktree_root`/`unarchived_at` 等列保持原样（见单测 `opening_existing_node_migrated_database_preserves_ledgers_and_columns`）。

## 3. `gpui-task-index.json` 导入

- 旧文件位于 `ShellPaths::task_index_file()`（`gpui-task-index.json`，格式 `{"archived":[...],"pinned":[...]}`，≤1 MiB）。
- 打开数据库时若文件存在：解析集合，在事务内写入内部表 `gpui_task_index_legacy_import(task_id, archived, pinned)`（供尚未出现在会话列表中的 ID 在首次同步时应用），同时立即更新 `tasks` 中已存在的同 ID 行（`archived`/`pinned` 取 MAX），删除已有对应 `tasks` 行的待办；提交成功后将旧文件改名为 `gpui-task-index.json.migrated`。
- 损坏或超限 JSON 不阻断 SQLite 索引：记录警告、保留原文件不处理，继续使用空迁移状态（单测 `corrupt_legacy_json_is_preserved_and_does_not_block_sqlite_index`）。

## 4. 元数据同步与状态写入

- `TaskIndex::load_task_index(workspace)`：启动与 `switch_workspace` 时按当前工作区加载；`workspace_path` 规范为绝对路径，本地任务 `workspace_key == workspace_path`、`workspace_identity` 为 NULL。
- `sync_sessions(&[SessionSummary])` 调用点：`handle_sessions_loaded`、`sessions-index` 的 `snapshot` 与 `deltas`（有变化时）、新建会话（composer）、分叉会话（turns）、重命名成功（session）。
  - Upsert `tasks`：标题、`task_status`（phase 映射）、`provider='nibi-agent'`、`updated_at`（`lastActivityAt`，0 时取当前时间）、`created_at`（首次取活动时间，之后保留）、`meta_json`（合法 `NibiTaskMeta` 最小 JSON：`taskId`/`traceId`/`title`/`workspacePath`/`createdAt`/`updatedAt`/`mode:"build"`/`provider:"nibi-agent"`/可选 `status`）；
  - 冲突更新保留既有 `pinned`/`archived`/`deleted`/`title_overridden`/`created_at`，不复活 `deleted=1` 的行；
  - 合并旧 JSON 待办标记并清除对应待办；结束后刷新内存中的 archived/pinned 集合。
- `set_archived` / `set_pinned`：只更新 `tasks.archived` / `tasks.pinned`（`deleted=0` 且命中行数为 0 时返回“任务索引中不存在会话”错误）；归档/取消归档在 `unarchived_at` 列存在时同步写该列。
- `forget`：将对应行标记 `deleted=1`（tombstone）并清理内存集合；不物理删除行。

## 5. 验证与遗留

- `cargo fmt`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked` 通过：146 passed / 3 ignored；`task_index::tests` 6 项覆盖：
  1. 基础 schema/WAL/表列齐全且不提前创建 Node 后续迁移列与账本；
  2. 旧 JSON 导入、重命名、待办应用、同步保留状态；
  3. 跨重开持久化、工作区隔离、缺失行报错、`forget` tombstone 不复活；
  4. 打开已有 Node 迁移账本与列时账本和列保持原样；
  5. `unarchived_at` 列存在时取消归档写入时间戳；
  6. 损坏旧 JSON 保留且不阻断 SQLite 索引。
- fake-kernel 契约 4 passed；`cargo deny check` 通过（新增 `rusqlite 0.41.1` bundled / `libsqlite3-sys 0.39.1`，MIT），`cargo audit` 无新增漏洞（5 条已允许 unmaintained 警告）。
- 尚未包含（随 W1-05/W1-03）：项目 CRUD/多根与完整归属迁移、分组/拖拽、未读权威与查看态、自动归档与删除全部归档、任务搜索、永久删除 `task_purge` 流程、`lastWorkspaceSession`/`recentProjects` 派生投影；GPUI 不写 Node 的 `cli_*` 事实列（由 Node 迁移/对账负责）。
