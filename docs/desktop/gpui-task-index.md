# GPUI 原生壳任务索引 SQLite 迁移（W1-04 / W1-05）

实现位置：`apps/nibi-desktop-gpui/src/task_index.rs`（`TaskStore`/`TaskIndex`、基础 schema、旧 JSON 导入、会话元数据同步、未读/搜索）、`src/project_storage.rs`（Node `projectStorage` 0005–0009 迁移与项目仓库）、`src/task_groups.rs`（分组 CRUD/排序/拖拽与同步归组）、`src/app/actions/tasks.rs`（任务组织动作）、`src/app/state.rs`（按当前工作区加载）与 `src/app/actions/kernel.rs`（切换工作区重载、`sync_task_index`）。项目/分组/未读/自动归档/搜索的完整口径见 [`gpui-task-organization.md`](gpui-task-organization.md)。

## 1. 数据库与连接

- 路径：`ShellPaths::tasks_index_sqlite()` → `<config_dir>/tasks-index.sqlite`（与 Electron/Node Host 共用；`<config_dir>` 为 `<dataBaseDir>/.nibi/v2`）。
- 连接 PRAGMA 与 Node `TaskIndexRepo` 对齐：`busy_timeout = 5000`、`foreign_keys = ON`、`journal_mode = WAL`、`synchronous = NORMAL`、`journal_size_limit = 67108864`。
- 单写者：每个窗口仅持有当前工作区的一个 `TaskIndex`/连接，写操作使用 `BEGIN IMMEDIATE` 事务；进程级由 W0-05 单实例锁限制只有一个 GPUI 实例写同一 `config_dir`。与 Electron 并行运行时由 SQLite WAL + busy_timeout 协调。
- 归档/置顶/未读/删除状态只存 `tasks` 表；`gpui-task-index.json` 不再作为最终权威。

## 2. Schema 引导与 Node 兼容策略

`TaskStore::open(path, settings)` 先执行 `ensure_schema`，再调用 `project_storage::migrate(conn, settings, now)`；全部在 `BEGIN IMMEDIATE` 事务内完成。

`ensure_schema` 幂等确保以下结构存在：

- Node `task_index` 基础表：`tasks`、`task_groups`、`task_group_members`、`task_group_view_node_orders`、`task_group_workspace_bootstraps`、`automations`、`automation_runs`、`off_peak_tasks` 及各自基础索引；
- 补齐 Node `0001_adopt_task_schema` 的冻结列（`tasks.title_overridden` / `last_unread_at` / `searchable_text` / `cron_automation_id` / `off_peak_task_id`，以及 `automations`/`automation_runs`/`off_peak_tasks` 的对应列）与索引；`off_peak_tasks` 存在重复活动绑定时跳过唯一索引（与 Node 相同）；
- Node `0006_task_group_admissions` 的 `task_group_admissions` 表与 `0008_task_permanent_deletion` 的 `task_purge` 表/两个触发器。

`project_storage::migrate` 执行 Node `projectStorage` 0005–0009 迁移并写入与 Node 完全一致的 `schema_migration` 账本，使 Node 再次打开时跳过已应用迁移，不会重复创建项目或重复 `ALTER TABLE`：

| 迁移 id | checksum | app_version |
|---|---|---|
| `0005_projects` | `ac00a61c7c45a5ceb3814b1487901372c5580eb6eb8d31bde5bcdfbd1ed0f0da` | `3.12.0` |
| `0006_default_workspace_tasks` | `eaeec5d9afcfa3b9d42e05149bbfee4d3b1a25d844b5abb179f2232c51fd0e1d` | `3.12.0` |
| `0007_initial_workspace_order` | `cac45e440b4b54f588d7611bd1512232e18dda3c87144949568e45251edbcf1b` | `3.16.2` |
| `0008_task_worktree_root` | `3aecdd4658f4672147d1e757b6a401bb986daf6590838a8072cb3409a4395d79` | `4.1.1` |
| `0009_task_unarchived_at` | `4fc5b6901492771057f4a97eec93ef64f412f554aacd550052ec921519711c28` | `4.1.8` |

- 账本校验 fail-closed：已有行 checksum 不一致时报错（`项目迁移 checksum 不匹配：<id>`）；缺账本才执行迁移并记账；迁移末尾再次核对 5 条账本齐全。
- `0001_projects` 旧别名：若 `0005_projects` 缺失但 `0001_projects` 存在且 checksum 匹配，则将其账本行改号为 `0005_projects`、不重跑建表/归属迁移；checksum 不匹配同样 fail-closed。
- 迁移内容：建 `hosts` / `projects` / `project_roots` / `remote_project_entries` 表与 `idx_projects_host_name`；补齐 `tasks.host_id` / `root_path` / `project_id` / `execution_directories` / `sort_order` / `cli_*` / `handoff_pending` 列与 `idx_tasks_project`，并为 `automations` / `off_peak_tasks` 补 `project_id` / `host_id` / `additional_directories`；按 `setting.json` 的 `lastWorkspaceSession` 建本地项目（`workspacePurpose != "conversation"`）与远端 host/entry；0006 清理默认工作区项目；0007 初始化顶层顺序；0008/0009 添加 `worktree_root` / `unarchived_at` 与 `idx_tasks_host_worktree`；`initializeLegacyTaskIdentity` 为旧任务补归属性与 CLI 事实列并写 `handoff_pending`。
- 每次打开执行 `reconcileLegacy`：确保本地 host 存在、补齐 legacy 任务身份/定义，并对 `deleted=1` 与标题冲突写 `handoff_pending` 位（与 Node `TaskIndexRepo.initialize` 一致）。
- `tasks_schema_migration` 仍留给 Node 任务迁移账本，GPUI 不创建也不写入；已有 Node 的账本行与 `project_id` / `worktree_root` / `unarchived_at` 等列保持原样（单测 `opening_existing_node_migrated_database_preserves_ledgers_and_columns`）。

## 3. `gpui-task-index.json` 导入

- 旧文件位于 `ShellPaths::task_index_file()`（`gpui-task-index.json`，格式 `{"archived":[...],"pinned":[...]}`，≤1 MiB）。
- 打开数据库时若文件存在：解析集合，在事务内写入内部表 `gpui_task_index_legacy_import(task_id, archived, pinned)`（供尚未出现在会话列表中的 ID 在首次同步时应用），同时立即更新 `tasks` 中已存在的同 ID 行（`archived`/`pinned` 取 MAX），删除已有对应 `tasks` 行的待办；提交成功后将旧文件改名为 `gpui-task-index.json.migrated`。
- 损坏或超限 JSON 不阻断 SQLite 索引：记录警告、保留原文件不处理，继续使用空迁移状态（单测 `corrupt_legacy_json_is_preserved_and_does_not_block_sqlite_index`）。

## 4. 元数据同步与状态写入

- `TaskIndex::load_task_index(workspace)`：启动与 `switch_workspace` 时按当前工作区加载；`workspace_path` 规范为绝对路径，本地任务 `workspace_key == workspace_path`、`workspace_identity` 为 NULL。启动加载时把 `settings::raw_json()` 交给迁移，用于 `lastWorkspaceSession` 项目导入。
- `sync_sessions(&[SessionSummary])` 调用点：`handle_sessions_loaded`、`sessions-index` 的 `snapshot` 与 `deltas`（有变化时）、新建会话、分叉会话、重命名成功。
  - Upsert `tasks`：标题、`task_status`（`running`/`prewarming` → running，`completedSuccess`/`completed` → completed，`completedInterrupted`/`interrupted` → interrupted，`error`/`failed` → error）、`provider='nibi-agent'`、`updated_at`（`lastActivityAt`，0 时取当前时间）、`created_at`（首次取活动时间，之后保留）、`meta_json`（合法 `NibiTaskMeta` 最小 JSON，并**合并保留**既有 `meta_json` 中 GPUI 不掌握的字段，如 `cronAutomationId`）；
  - 冲突更新保留既有 `pinned`/`archived`/`deleted`/`title_overridden`/`created_at`/`unread_at`/`last_unread_at`/`searchable_text` 与 `cli_title_source='custom'` 的自定义标题；`cli_updated_at` 取 MAX，`cli_title_source`/`cli_created_at` 只补空；不复活 `deleted=1` 的行；
  - 每行同步后以同事务调用 `task_groups::admit_tx` 登记分组事实（沿用行内 `meta_json.cronAutomationId` 或 `cron_automation_id`，使 cron 默认系统组在 GPUI 首次同步时也能建立且遵守既有 ungroup 记录）；
  - 合并旧 JSON 待办标记并清除对应待办；结束后刷新内存中的 archived/pinned/unread 集合。
- `set_archived` / `set_pinned`：只更新 `tasks.archived` / `tasks.pinned`（`deleted=0` 且命中行数为 0 时返回“任务索引中不存在会话”错误）；归档/取消归档在 `unarchived_at` 列存在时同步写该列（归档清 NULL，取消归档写当前时间）。
- `set_unread` / `clear_unread_if_matches`：`unread_at` 是 CAS marker，写入时在事务内取 `max(now, last_unread_at+1, current+1)` 并推进 `last_unread_at`；compare-and-clear 要求 `unread_at = expected` 并在清除时保留 watermark。
- `forget`：将对应行标记 `deleted=1`（tombstone），清理内存中的 archived/pinned/unread；不物理删除行。
- `search_tasks` / `set_searchable_text`：详见 [`gpui-task-organization.md`](gpui-task-organization.md)。

## 5. 验证与遗留

- `cargo fmt --check`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked` 通过：159 passed / 3 ignored；fake-kernel 契约 5 passed。
- `task_index::tests` 10 项覆盖：
  1. `creates_node_compatible_schema_project_migrations_and_ledgers`：基础表/列、项目表与 0005–0009 账本 checksum 精确匹配；
  2. `imports_legacy_json_into_sqlite_and_applies_to_synced_sessions`：旧 JSON 导入、改名、待办应用、同步保留状态；
  3. `state_persists_across_reopen_is_workspace_scoped_and_forget_is_tombstone`：跨重开持久化、工作区隔离、缺失行报错、`forget` tombstone 不复活；
  4. `opening_existing_node_migrated_database_preserves_ledgers_and_columns`：已有 Node 任务账本与项目账本/列保持原样；
  5. `corrupt_legacy_json_is_preserved_and_does_not_block_sqlite_index`：损坏旧 JSON 保留且不阻断；
  6. `unarchive_sets_unarchived_at`：取消归档写入时间戳；
  7. `migrates_settings_projects_legacy_tasks_and_default_workspace_like_node`：`lastWorkspaceSession` 项目导入、conversation 排除、default 清理、远端 entry、legacy 任务归属、重复打开幂等；
  8. `project_crud_multi_root_order_restore_and_move_task`：项目 CRUD、多根/主根、重排、软删/恢复、任务迁移与自动补根；
  9. `unread_cas_watermark_search_groups_and_auto_archive`：未读 CAS/watermark、搜索与摘要、置顶排除、自动归档与 `unarchived_at` 取消归档例外；
  10. `sync_preserves_node_meta_and_cron_identity_for_projects_and_groups`：同步保留 Node `meta_json` 未知字段与 cron 身份、阶段映射与 cron 默认组登记。
- `task_groups::tests` 2 项：分组 CRUD/移动/解除与 Node 语义一致；cron 默认组只建一次、ungroup 后重启不回组。
- 尚未包含：远端项目/远端 host 的 UI 与同步（随 W3-01）；永久删除 `task_purge` 的批量清理流程仍由会话删除链路逐会话处理；GPUI 不写 Node 的 `cli_*` 事实列（由 Node 迁移/对账负责）；被动未读/离开补写与重连水位属 W1-11。
