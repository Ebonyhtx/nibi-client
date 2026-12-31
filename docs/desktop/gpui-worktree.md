# GPUI 原生壳受管 Worktree（W1-08）

实现位置：`apps/nibi-desktop-gpui/src/worktree.rs`（布局/路径、Git adapter、`.worktreeinclude` 拷贝、孤儿回收、SQLite 预留行读写）、`src/worktree_service.rs`（创建编排、失败对账、`v4/commands/query`、`session/releaseUnderDirectory`、删除租约、列表/删除/prune/回收）、`src/project_storage.rs`（`reserve_created_task_tx` / `release_reserved_task_tx` / `list_tasks_by_worktree_conn` / `resolve_directories_conn`）、`src/app/actions/worktree.rs`（动作、事件监听、创建视图/管理面板/退出确认渲染辅助）、`src/app/render.rs`（入口、只读横幅、侧栏创建行、浮层挂载）、`src/kernel.rs`（`runtime/capabilities`、`v4/commands/query`、`session/releaseUnderDirectory`、`send_v4_command_raw`、`build_create_session_payload`）、`tests/fake_kernel_contract.rs`。

## 1. 受管布局与事实源

- 受管根目录：`<dataBaseDir>/.nibi/worktrees/<4 位小写 hex bucket>/<源仓库 basename>`；唯一事实源是 `git worktree list --porcelain -z` + 受管目录布局，不持久化任何 worktree 副本。
- 只接管普通非 bare 仓库（common dir 必须是 `<toplevel>/.git`）；Windows 路径比较大小写不敏感，并剥离 `\\?\` 与 UNC 前缀；受管布局、根目录归属、创建记录与任务 cwd 比较在词法比较之外还经 `same_path_resolved` / `is_path_inside_resolved` 做 realpath 别名归一（已删除路径按仍存在的最长祖先规范化，覆盖 macOS `/var`→`/private/var` 与 Windows 短路径别名）。
- `ManagedWorktreeGit` 运行 git 时清除 `GIT_DIR`/`GIT_WORK_TREE`/`GIT_COMMON_DIR`/`GIT_INDEX_FILE`/`GIT_OBJECT_DIRECTORY`/`GIT_ALTERNATE_OBJECT_DIRECTORIES`/`GIT_QUARANTINE_PATH`，设置 `GIT_TERMINAL_PROMPT=0`/`GIT_PAGER=cat`，并隐藏 Windows 控制台窗口；输出与耗时均有上限（`worktree add` 10 分钟、`worktree remove` 5 分钟、列表/补丁 32 MiB 级上限）。
- `list` 只返回受管根内且 `.git` 为文件的条目；目录缺失标为 `missing`。`listStartRefs` 先取当前 `HEAD`（含分支名或游离 HEAD sha），再列出本地分支与远端分支（排除 `*/HEAD`，最多展示 30 条）。
- 项目多根路径映射按 `mapProjectRootsIntoWorktree` 把源仓库内 root 映射到新 worktree，去重并去掉与 cwd 相同的项；新任务额外目录仅保留实际存在的目录。

## 2. 创建、失败处理与文件回退边界

- 新任务：草稿态仅当「本地 shell + `runtime/capabilities.worktreeCwd == true` + 当前工作区是 Git 仓库 + 工作区是某未删除项目的 primary root」时显示 worktree 开关；开启后可选择起点分支/当前 HEAD。发送时复用 `KernelClient::build_create_session_payload`，由 `WorktreeService::start_new_task` 预检（`project.not-found` / `worktree.not-primary-root` / `unsupported-agent` / `worktree.invalid-command` 等），后台创建 worktree 并预留任务行（`cwd` 与 `worktree_root` 成对写入，附加目录映射后写入 `execution_directories`，保留 `root_path`/`project_id`），再向项目 CLI 发送 `createSession`，payload 带 `sessionId`、`cwd`、`worktreeCreation: { path, sha, ref: null | string, output }`，信封 `sessionId=null`。
- 分叉：顶栏「分叉到 worktree」读取父任务归属目录（`resolve_session_directories`），要求父任务属于未删除项目（否则 `worktree.requires-project`）；从父任务 cwd 创建 worktree 并带入父 checkout 的未提交改动（`carryChanges`），发送 `forkAssistant`（信封 `sessionId=父会话`，携带 `baseRevision`/`baseLogEpoch`）与 `payload.targetCwd: { cwd, childSessionId, worktreeCreation }`。
- 文件边界与回退：
  - `carryChanges` 先在源 checkout 只读地读取 staged / unstaged 二进制补丁与未跟踪文件，检出后在新 worktree 应用；补丁读取/应用失败时只回滚本次占用的 bucket 并 `git worktree prune`，不修改源 checkout。
  - `.worktreeinclude` 列出的被忽略文件由 `git ls-files --others --ignored` + `check-ignore` 批量筛出后拷贝；`copy_one` 拒绝父路径符号链接、使用 `create_new` 不覆盖 worktree 中已有文件（`copy-failed` 时同样回滚本次 bucket）。
  - bucket 分配用非递归 `create_dir` 原子占用；`git worktree add --detach <sha>` 后失败移除 bucket + prune；不切换源仓库分支。
- 失败与对账：创建/启动阶段失败时创建记录进入 `Failed`，展示错误码/细节与输出，可「重试」「不使用 worktree 继续」（仅新任务）或「放弃」。
  - 重试/继续/放弃前先 `v4/commands/query` 查询最后一次发出的命令：`accepted`/`duplicate` 按会话已启动结算；`unknown` 时才撤销无 CLI 事实的预留行并卸载/强制删除残留 worktree；查询返回 `command.queryUnavailable` 或请求异常时返回 `command-unconfirmed`，不执行破坏性清理。
  - 「继续」切回本地模式（去掉 `cwd`/`worktreeCreation`，沿用原草稿 payload），「放弃」清理残留 worktree 并触发 `Dismissed` 事件把原 prompt 恢复到新建草稿输入框。
  - 卸载残留会话调用 `session/releaseUnderDirectory`：busy 或请求失败分别映射 `worktree.worktree-in-use` / `worktree.session-close-failed`，不静默删目录。

## 3. 列表、删除、prune、回收与门禁

- 管理入口：工作区菜单「Worktrees…」打开当前工作区所属项目的管理面板；「项目与分组…」面板每个项目行有独立「Worktrees」按钮。面板按源仓库分组列出 `listWorktrees`（每个 root 去重），行内展示 bucket、分支/游离 HEAD、路径、`creating` 状态、缺失目录、未提交改动与任务 chips（点击打开该任务，必要时切换工作区）；`list_tasks_by_worktree` 只统计未删除且无 CLI 删除事实的任务。
- 删除顺序（`remove_worktree`）：项目归属与源仓库 root 校验（否则 `not-managed`）→ 创建中拒绝（`worktree-in-use/creating`）→ 同步取得 `WorktreeRemovalGate` 租约（失败 `removing`）→ `settle()` 等待租约前已通过闸门的会话操作 → 读取任务（`force && tasks > 0` 拒绝 `tasks`）→ 终端占用检查（W1-09 已接入：`TerminalService::has_terminals_under_path` 按启动 cwd 与 realpath 归一，命中返回 `worktree-in-use/terminal`）→ 非 force 先做 dirty 预检（`None`→`git-failed`，`true`→`worktree-dirty`），**dirty 检查先于卸载会话**，避免被拒绝的删除留下副作用 → `releaseUnderDirectory`（失败 `session-close-failed`，busy `worktree-in-use/running`）→ `force && released > 0` 拒绝 `tasks`（覆盖尚未镜像到任务索引的同目录 fork 子会话）→ `git worktree remove [--force]`，空 bucket 一并删除；RAII `RemovalLease` 在函数退出时释放。
- 会话操作闸门：发送消息、分叉、会话冷订阅（`subscribe_session`）以及 worktree 创建/继续发送都经 `WorktreeService::run_guarded_session_operation`；取得删除租约时，路径位于受管布局内或 `cwd` 未知（任务索引尚无该行）一律拒绝 `worktree.removing`。删除成功后 `is_worktree_available` 变 false，选中该工作区任务的发送/分叉被禁用、顶栏显示「此任务所在的 worktree 已被删除，任务只读。」横幅，输入区仍可查看历史。
- `prune`：管理面板按项目分组调用 `git worktree prune`，只允许项目 root 内路径（否则 `worktree.not-managed`）。
- 启动期孤儿回收（`spawn_worktree_reaper`）：已登记但目录缺失的条目按源仓库 `prune`；空 bucket 直接 `rmdir`；未登记目录必须同时满足「受管布局根目录、无创建记录、无任务引用、`.git` 指针可解析回已知非删除项目 root」才删除，否则保留在 `skipped` 交给管理面板；绝不删除用户自建 worktree。
- 任务索引 `worktree_root`：`reserve_created_task_tx` 写入 `worktree_root`、`execution_directories`、`project_id`、`root_path` 与归属标记；会话列表同步 `sync_sessions` 的 upsert 不覆盖既有 `worktree_root`/`execution_directories`，并用 COALESCE 保留既有 `root_path`/`project_id`，不会被后续快照覆盖。

## 4. HostQuitBlocker 与不支持环境降级

- 主窗口注册 `Window::on_window_should_close`：`WorktreeService::creating_count() > 0` 且未确认退出时拦截关闭，显示「正在新 worktree 中启动的任务：N 个，关闭后会丢失。」浮层，可「取消」或「仍然退出」；确认后移除窗口并 `cx.quit()`。失败记录（`Failed`）不计入阻塞。
- 能力探测与降级：`refresh_worktree_support` 仅在本地 Git 仓库且内核 `runtime/capabilities.worktreeCwd == true` 时显示入口；远端工作区（`workspace_identity` 非空）、非 Git 目录、无项目归属或内核未声明能力时隐藏 worktree 开关与分叉入口，原有普通发送/分叉不受影响。能力查询失败按不支持处理，不显示假进度。
- 草稿态附加目录与 worktree 同用时提示不支持并阻止发送（worktree 分支下不携带 `additionalDirectories`；worktree 内附加目录由项目 roots 映射生成）。

## 5. UI 入口

- Composer 控制栏：`worktree` 开关（开启显示 `✓ worktree` 与「起点 · …」按钮）；起点面板展示当前 HEAD、本地/远端分支（最多 30 条）与说明。
- 顶栏：「分叉到 worktree」（仅在受支持环境显示，沿用分叉可用性门禁）。
- 侧栏：当前工作区的创建记录归入「Worktree 创建 · N」分组，失败项带「 · 失败」，点击打开创建视图（主区遮罩显示 prompt、阶段标题、可展开/滚动输出块、错误与重试/继续/放弃按钮；侧栏保持可切换其他任务）。
- 管理面板与退出确认浮层挂在根视图最上层；管理面板包含刷新、每行删除/二次确认（有未提交改动时强调丢弃改动）/取消、缺失记录移除与行内错误提示。

## 6. 验证

- `cargo fmt`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked` 通过：181 passed / 3 ignored；fake-kernel 契约 6 passed。
- 新增/覆盖测试：
  - `worktree::tests` 6 项：受管布局解析与项目 root 映射、porcelain 解析、真实 git 仓库创建/列表/`.worktreeinclude` 拷贝/dirty 拒绝/force 删除、fork `carryChanges`（staged/unstaged/untracked）、非仓库/坏 ref/缺子目录拒绝、起点分支列表 + 孤儿回收（含任务引用保留与已登记 worktree 保留）；
  - `worktree_service::tests` 7 项：`WorktreeRemovalGate`（删除中路径/未知 cwd 拒绝与 settle）、新任务端到端（payload/worktreeCreation/cwd、任务行预留与 `worktree_root`、列表、force 任务占用拒绝与非 force 卸载后删除）、预检错误与能力降级、失败后重试（重试换 `sessionId`/`commandId`、复用 worktree、两次 `releaseUnderDirectory`）、继续/放弃（本地模式、prompt 恢复、残留清理）、分叉（父 cwd、carryChanges、`baseRevision`/`baseLogEpoch`、`targetCwd`、缺项目拒绝）、删除门禁（busy 拒绝、dirty/force、prune 越界拒绝）；
  - `tests/fake_kernel_contract.rs::worktree_contract_capabilities_release_and_command_query`：`runtime/capabilities.worktreeCwd`、`session/releaseUnderDirectory` 的 released/busy 解析与 directory 参数、`v4/commands/query` 的 `unknown`/`Ack` 两种结果、`v4/command` 的 `forkAssistant` 信封 `sessionId`/`baseRevision`/`baseLogEpoch` 与 `targetCwd.worktreeCreation` 透传。
- 尚未自动化/边界：
  - 无头 GPUI 测试尚未覆盖真实窗口点击流程（composer 开关/起点面板、创建视图按钮、管理面板删除确认、`on_window_should_close` 退出确认浮层与几何布局），需后续无头 GPUI/真机验收；
  - Git 相关单测在无 `git` 可执行文件的环境直接返回（当前本机与 CI 均实测通过）；
  - 会话操作删除闸门直接覆盖发送/分叉/冷订阅与 worktree 创建发送；其余 V4 命令（编辑、重试、压缩、重启、队列、目标等）的 UI 发送尚未统一包闸门，删除时仍由 `releaseUnderDirectory` 的 busy/卸载与最终 `git worktree remove` 兜底，后续统一命令管线时补齐；
  - 受管 worktree 到源仓库的 Hook trust identity 映射（Node `resolveWorkspaceHookTrustIdentity`）尚未接入 GPUI 的 Hook 信任链路（当前 Hook 审核消费内核交互请求携带的 `workspaceIdentity`）。
