# GPUI 原生壳项目、分组、未读与任务搜索（W1-05）

实现位置：`apps/nibi-desktop-gpui/src/project_storage.rs`（项目 schema/迁移/仓库与自动归档 SQL）、`src/task_groups.rs`（分组结构/CRUD/移动/登记/展示投影）、`src/task_index.rs`（`TaskIndex` 公开方法与搜索/未读写入）、`src/app/actions/tasks.rs`（组织动作、拖拽 payload、自动归档调度、删除全部归档、正文搜索同步）、`src/app/render.rs`（侧栏分组视图/搜索/未读蓝点/组织面板/设置与确认栏）。

## 1. 项目（多根工作区）

- 数据表与 Node `projectStorage` 完全同构：`hosts`、`projects`、`project_roots`、`remote_project_entries`；项目按 `position, project_id` 排序，名称在同 host 未删除项目中唯一（重名自动追加 ` (2)` 等后缀），`name_overridden` 表示用户显式命名。
- `TaskIndex::projects()` 返回当前本地 host 未删除项目（含 roots、置顶、位置、时间）；`save_project(SaveProjectInput)` 支持：
  - 新建：`roots` 去重保序，主根为 `primary_root` 或第一条 root；未给名称时取首根目录名并生成唯一名；
  - 编辑：按 `id` 更新名称/roots/置顶，保留 `project_id`/`position`/`created_at`，可更换主根（`primary_root` 必须在 roots 中）；
  - 恢复：`restore_project_id` 仅允许在 roots 与原软删项目完全一致时恢复（否则 `project.restore-roots-mismatch`）；
  - 置顶/重排：`reorder_projects(ids)` 要求无重复且全部属于本地 host；新项目插入位置为 `min(position)-1`（Node 语义）。
- `delete_project(id)` 为软删除（`deleted=1, deleted_at=now`），不物理删除项目/根，历史任务保留 `project_id` 归属。
- `unique_root_project(host_id, root_path)` 只在一个未删除项目独占该根时返回项目 id；`sync_sessions` 据此为新任务补 `project_id`，已有归属不覆盖。
- `move_task_to_project(task, project_id, add_missing_root)`：任务行须存在；目标项目必须未删除且同 host；`add_missing_root=false` 时工作区必须在项目 roots 内，否则报错；为 true 时自动将工作区追加为 root。
- UI：工作区菜单「项目与分组…」打开组织面板，可「添加当前工作区」「新建项目」、填写名称与多行根目录（第一行为主根）、编辑/置顶/上移/下移/打开（切到首根工作区）/删除，并展示各项目根目录。

## 2. 分组（CRUD / 拖拽 / 同步归组）

- 表：`task_groups`、`task_group_members`、`task_group_view_node_orders`、`task_group_admissions`；沿用 Node 语义，成员以 `(workspace_key, task_id)` 定位，节点键为 `JSON.stringify([workspace_key, task_id])`，节点顶层顺序由 `task_group_view_node_orders` 保存。
- `group_structure()` 读出 `groups`/`members`（按 `sort_order, workspace_key, task_id`）/`order`；`save_group(id, title, color)` 支持新建与改名改色，颜色限 `gray/red/orange/yellow/green/blue/purple`，非法色报错；`ungroup_tasks(group_id)` 把成员按原顺序移回顶层并删除组（成员不删除不归档）；`move_group_node(MoveGroupNode)` 支持任务移入组、移出组、组内/跨组锚点前后插入、分组顶层前后插入，事务内重新读取结构校验来源/目标/锚点，失效提交拒绝；`admit_group_tasks(facts)` 首次登记任务。
- cron 默认组：同步事实带 `cronAutomationId` 时使用系统组 `nibi-default-group-cron`（颜色 blue，标题 `cron`）；`task_group_admissions` 记录首次登记与 `user_organized`，重复同步不重复置顶，用户 ungroup 后不会自动回组。
- 展示投影 `project_grouped_rows` 对齐 Node `projectGroupedNodes`：先置顶任务区，主体只铺非置顶任务；已归档/删除任务隐藏但保留成员与位置；空分组保留展示。
- UI：
  - 侧栏筛选栏「分组」切换分组视图；分组视图按置顶区 + 结构顺序渲染各分组（含空组提示）与未分组任务，分组 header 提供 ↑/↓/改/解除，打开分组中的会话仍正常选择。
  - 组织面板内可新建/编辑分组与颜色、上移/下移/解除，组内显示成员任务与「移出」，支持 gpui 拖拽：任务行/分组头可拖拽（`GroupNodeDrag` + 预览），可放到目标分组、目标任务（插入其前）、或「未分组任务」投放区移出分组；分组也可投放到另一个分组前调整顶层顺序。

## 3. 未读与查看态

- 权威字段：`tasks.unread_at`（NULL 表示已读），`tasks.last_unread_at` 为持久 watermark；`TaskIndex::unread_at(id)` 读取当前工作区权威值。
- 标记未读：`set_unread(id, true)` 在 `BEGIN IMMEDIATE` 事务内读取 current/last，生成严格递增 marker `max(now, last+1, current+1)`，写 `unread_at` 并推进 `last_unread_at`；系统时间不前进或回拨也不会重复 marker。
- 清除未读：`clear_unread_if_matches(id, expected)` 是原子 compare-and-clear（仅 `unread_at = expected` 时清 NULL，同时 `last_unread_at=max(last, unread_at)`），迟到清除不会擦掉新 marker；`set_unread(id, false)` 为显式无条件清除并保留 watermark。
- 查看态：`activate_session` 选中会话后调用 `clear_session_unread` 按当前 marker CAS 清除；顶栏提供「标记未读 / 标记已读」按钮；侧栏标题以 `• ` 前缀显示未读蓝点（与 `★`/运行中前缀并存）。
- 被动未读信号（后台终态、前台完成离开补写、重连水位）不在本切片，随 W1-11 接入。

## 4. 自动归档与取消归档例外

- 设置：`taskAutoArchiveEnabled`（默认 false）与 `taskAutoArchiveOlderThanDays`（默认 30，最小 1）；设置面板提供「自动归档旧会话」开关与保留天数循环（3/7/14/30 天），写回 `setting.json` 后立即补扫。
- 调度：`ensure_auto_archive_scheduler` 在应用构造时启动一次扫描，之后每 5 分钟扫描；关闭设置时不执行；只读 `tasks-index.sqlite` 小查询，不阻塞 UI 渲染线程。
- 判据（`project_storage::archive_inactive` 单事务，与 Node `ProjectRepository.archiveInactive` 对齐）：`archived=0 AND pinned=0 AND deleted=0 AND coalesce(cli_deleted,0)=0 AND cli_updated_at < cutoff AND coalesce(unarchived_at,0) < cutoff AND host_id='local'`，排除 `active_tasks`（当前会话列表里 phase 非终态的任务，即 `!matches!(phase, "completedSuccess" | "completedInterrupted" | "error")`，含 draft/prewarming/running 与待交互），`cutoff = now - days*86_400_000`。
- 归档仅置 `archived=1`，不改分组/项目/会话数据；自动归档结果刷新侧栏并提示数量。
- 取消归档：`set_archived(id, false)` 清 `archived` 并写 `unarchived_at=now`；后续扫描因 `unarchived_at` 不早于 cutoff 不会立刻重新归档，直到用户恢复时间也早于新的 cutoff。

## 5. 删除全部归档

- 归档筛选分组 suffix 提供「删除全部归档…」；点击先显示确认栏（显示归档数量与不可恢复提示），可取消。
- 确认后置 `delete_archived_busy` 防重入，在后台线程逐个调用内核 `delete_session`；每个成功会话从 `TaskIndex` 写 tombstone（`deleted=1`，清理内存 archived/pinned/unread）并从列表移除；失败保留会话并计数；完成后提示「已删除 N 个归档会话，失败 M 个」。若期间切换工作区或内核代际变化则丢弃这一批 UI 更新。
- 与单个归档会话的「永久删除预检」流程并存：后者仍先走 `deletionPreview` 再 `deletionExecute`。

## 6. 任务搜索

- `search_tasks(query, include_archived)` 扫描当前工作区未删除且 `cli_deleted=0` 的任务，匹配标题或 `searchable_text`（大小写不敏感），`include_archived=false` 时过滤归档；返回 `task_id/title/archived/pinned/unread_at/snippets`，按 `updated_at DESC, task_id` 排序。
- 摘要规则：围绕命中位置取前 20 / 后 72 字符窗口，折叠空白，最多 140 字符；最多 4 段且重叠去重（重叠窗口跳过）；标题命中而正文未命中时回退整段摘要前 140 字符。
- 正文索引：`sync_searchable_text` 把当前选中会话的 Markdown 正文截断 20,000 字符写入 `tasks.searchable_text`（`set_searchable_text` 仅更新未删除行）；在快照加载完成与空闲态 delta 更新后触发；未打开的旧会话沿用 tasks-index 已有正文。
- 侧栏搜索同时接受标题包含或任务索引正文命中；命中会话即使标题不含关键词也显示，并在条目右侧显示首段摘要；当前筛选为归档时搜索范围包含归档，其余筛选排除归档。

## 7. 验证

- `cargo fmt --check`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked`：159 passed / 3 ignored；fake-kernel 契约 5 passed。相关测试：
  - `task_index::tests::project_crud_multi_root_order_restore_and_move_task`：项目多根/主根/重排/软删恢复/任务迁移补根；
  - `task_index::tests::unread_cas_watermark_search_groups_and_auto_archive`：未读 CAS 与 watermark、标题/正文搜索与摘要、置顶与运行任务排除、自动归档与 `unarchived_at` 例外、分组移动/解除；
  - `task_index::tests::migrates_settings_projects_legacy_tasks_and_default_workspace_like_node`：项目迁移与归属；
  - `task_groups::tests::group_crud_move_and_ungroup_match_node_semantics`、`admit_cron_task_creates_default_group_once_and_respects_ungroup`；
  - `task_index::tests::sync_preserves_node_meta_and_cron_identity_for_projects_and_groups`：同步保留 Node 元数据与 cron 归组。
- 尚未自动化：组织面板/侧栏拖拽的真实窗口 gesture 与视觉布局、删除全部归档的异步 UI 过程、自动归档定时器真实等待，由后续真机验收与 W1-11/W3 阶段覆盖。
