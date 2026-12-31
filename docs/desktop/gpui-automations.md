# GPUI 原生壳自动化 / Cron（W2-06）

> 分支：`feat/gpui-desktop`  
> 对应计划：`W2-06`（自动化/Cron 完整），依赖 `W1-04` 任务索引数据库与 `W1-01` 的 V4/反向请求基础。  
> 验收映射：`AC-P1-06`（主视图/入口、全部调度规则、20 上限与错误码、Run Now、编辑/历史/结算、目标任务与 Bot 投递、生命周期、派发重试/失败、调度器崩溃恢复）。

## 1. 范围与结论

GPUI 原生壳把旧 Electron 桌面里由 utility process 承担的定时任务能力落为纯 Rust Host 实现，不改 Rust 内核的会话正文/turn/队列权威：

- **领域层**（`src/automation/`）：本地时区日历（Unix libc / Windows Win32 FFI）、5 段 cron 解析与前后触发计算、`scheduleRule` 六单位规则与锚点推进、`intervalUnit+interval` carrier、相对延迟一次性任务、模型选择与模式校验、runId 解析/生成。
- **存储与服务**（`src/automation/service.rs`）：在既有 `tasks-index.sqlite` 的 `automations`/`automation_runs` 表上实现 CRUD、全局 20 上限、生命周期重算、Run Now 单飞认领、到期/manual 认领、stale 回收、派发重试退避、错过窗口跳过、运行历史与任务 `cronAutomationId` 绑定。
- **后台调度器**（`src/automation_scheduler.rs`）：`nibi-automation-scheduler` 线程 20 秒轮询 + 显式 wake；通过内核 V4 `createSession`/`ensureReady` + `sendText` 派发，并透传 `automationId`/`botDeliveryTarget`/`toolDisallowlist`/`mode`/`planEnabled`/`modelSelection`。
- **Reverse 请求真实服务**（`src/reverse.rs` + `src/host/mod.rs`）：`automation/list|checkTaskBinding|create|update|delete` 由 `AutomationService` 应答（无 service 时保留旧最小兜底）；`Host` 在构造内核客户端时注入同一 service。
- **主视图与编辑/历史**（`src/app/actions/automations.rs` + `src/app/automations_view.rs`）：顶栏与侧栏「自动化」入口、状态筛选与计数、`n/20` 与本地时区、列表卡片操作、调度规则/cron/模型/模式/重复/上限/截止日期表单、运行历史与删除、Run Now/保存并运行/终态 5 秒刷新。

## 2. 存储模型与 20 上限

- 数据库：与任务索引共用 `tasks-index.sqlite`（`AutomationService::open` 独立连接 + WAL），使用 `automations` 与 `automation_runs` 既有 Schema/迁移列（`target_task_id`、`bot_delivery_target`、`mode`、`end_at`、`schedule_rule`、`schedule_edited_by_user`、`model_selection`、`scheduled_run_count`、`runs.model_selection`）。无新增 crate 依赖。
- 工作区作用域：服务查询默认按 `WorkspaceScope { workspace_path, workspace_identity }` 解析出的 `workspace_key` 过滤；列表/CRUD/Reverse 使用当前工作区，调度器与 Run Now 跨工作区按 automationId 认领。
- **20 上限**：`AUTOMATION_CREATE_LIMIT = 20` 对所有工作区、所有状态（含暂停/完成/失败）的 `automations` 行计数；在 `BEGIN IMMEDIATE` 事务内检查，超限返回含 `AUTOMATION_CREATE_LIMIT_ERROR_CODE`（`AUTOMATION_CREATE_LIMIT_REACHED`）的错误，UI 映射为中文提示；删除任意任务后释放名额。
- 列表 `list()` 按 `created_at` 排序；协议投影 `to_protocol_json()` 只输出 `nibiAutomationProtocolSchema` 允许字段（不泄漏工作区路径、Bot 目标、截止时间与派发内部状态）。

## 3. 调度规则、时区与锚点

- **本地时区**：全部展示与表单日期按本机本地时区（`calendar.rs`：Unix `localtime_r`/`mktime`，Windows `SystemTimeToTzSpecificLocalTime`/`TzSpecificLocalTimeToSystemTime`）；顶栏/表单显示 GMT 偏移；截止日期输入 `YYYY-MM-DD` 转为本地当天 `23:59:59.999`。
- **cron**：自研 5 段解析（列表/范围/步长/月与星期缩写/`?`/星期 `#nth`/dom `L`/星期 7→0；dom 与 dow 同时受限时按标准 OR 语义），提供 `next_after`/`previous_before`、一次性固定日历识别、`*/N` 分钟间隔推断。
- **scheduleRule**：支持 `minute`/`hourly`/`daily`/`weekly`/`monthly`/`yearly` 六单位，`interval`、`hour`、`minute`、`weekdays`、`monthDays`、`months`、`monthlyMode`（`date`/`weekday`）、`anchorAt`；按锚点推进（月度 interval ≤ 1200；2/29、月末溢出按规则跳过/回退）。规则内容不变时 update 保留旧 `anchorAt`，真正改频率时以本次保存时间重新锚定。
- **会话侧 carrier**：`intervalUnit + interval`（成对、1..200）与 `scheduleRule`/`delayMinutes`/`recurring=false`/数值 `maxRuns` 互斥；carrier 强制无限循环并原子清除 `maxRuns`，写入权威 `scheduleRule`，cron 仅作兼容展示（`compat_cron_for_rule`）。
- **相对延迟**：`delayMinutes` 1..525600 的整数仅用于一次性任务（`recurring=false`、不能同时给 `maxRuns`/`scheduleRule`），由服务端真实创建时间建立一次性 minute rule。
- **一次性固定日历任务**：创建/update 时若刚跨过目标分钟，允许 60 秒 grace 补跑；陈旧超过 30 分钟的目标在写库前拒绝；`recurring=false` 未显式 `maxRuns` 时上限按 1。
- **生命周期**：`active`/`paused`/`completed`/`failed`；`recurring`/`maxRuns`/`endAt` 变化在领域层重算（`scheduled_run_count` 驱动有限次数与完成，`run_count` 含 manual 仅作累计展示）；`endAt` 早于下一次触发时直接 completed 且停用；`restart` 只允许 failed → active，清计数/重试态并重算 `next_run_at`；completed 不复活。

## 4. 运行记录、结算与派发

- **runId**：定时 `automationId:scheduledAt`，手动 `automationId:manual:uuid`；`automation_runs` 保存 `scheduled_at`、`trigger`（`schedule`/`manual`）、固定后的 `model_selection`、`dispatch_status`、`outcome`、`session_id`、`error`、`attempts`。
- **Run Now**：不改 `next_run_at`/`maxRuns`/生命周期；写入 `attempts=1` 的 manual run 并复用 automation 的 `running` 单飞锁（重复触发返回 `Duplicate` 并提示已运行中）；派发成功只累加 `run_count`/`last_run_at`，manual claim 保持至真实回合终态后释放，长任务期间每轮 tick 心跳续租（10 分钟 stale 回收，`CLAIM_STALE_MS = 10min`）。
- **到期认领**：`claim_due` 先结算超过 `end_at` 的任务、回收 stale claim，再按 `retry_at` 优先于 `next_run_at` 原子 `running=0→1` 认领；无内核连接时调度器跳过认领（避免内核未就绪把任务判失败）。
- **派发**：目标会话（`targetTaskId`）先 `ensureReady` 再发 `sendText`；无目标时 `createSession` 建空会话后发送并 best-effort 写回 `tasks.cronAutomationId`/`meta_json` 与 `nibi-default-group-cron` 分组。`sendText` 携带：
  - `automationId`（per-turn，不写入持久会话配置）；
  - `toolDisallowlist: ["CronCreate","CronUpdate","CronDelete"]`（禁自动任务里再建/改/删定时任务）；
  - `botDeliveryTarget`（仅从 DB 内部读取并透传，不在协议投影/UI 显示细节）；
  - `mode` 与 `planEnabled`（`plan` → true，其它显式模式 → false）；
  - `modelSelection`（显式选择首次派发冻结进 run `model_selection`；DB `"null"` 表示跟随工作区默认；损坏/缺 provider/model/reasoningLevel 报 `"Automation 模型选择不可用，请重新选择模型与思考档位"`）。
- **失败与重试**：派发失败记 `failed_to_dispatch` 与 error；transient 退避 30s 起指数增长、上限 15 分钟、最多 5 次；循环任务第 5 次耗尽后跳过本轮并排到下一个正常触发点（清重试态），非循环任务转 `failed` 停用；`permanent` 直接 `failed`。
- **错过窗口**：非重试且 `next_run_at <= now - 5min` 记 `skipped`（`computer_asleep_or_app_not_running`）不计 `run_count`；一次性任务直接 `completed`+停用+清调度，循环任务推进到下一个未来触发点。
- **终态结算**：会话 `sessions-index` 出现终态（`completedSuccess/completed` → `succeeded`，`completedInterrupted/interrupted` → `stopped`，`error/failed` → `failed`）时按 `session_id` 回写所有未终态 run 并释放 manual claim。结算带 `lastActivityAt >= run.updated_at` 守卫：只有本次派发之后仍有会话活动的终态才结算，避免把目标会话上一轮的已完成状态误当成本轮结果；`mark_run_outcome("running")` 不推进 run 的 `updated_at`，保持派发时间基线。

## 5. 崩溃恢复与调度器生命周期

- 调度器为进程内后台线程（`nibi-automation-scheduler`），随 `NibiDesktopApp` 构造启动；`start_kernel` 前清空 kernel slot，spawn 成功后注入 `KernelClient` 并立即 wake；`KernelEvent::Exited` 清空 slot；`shutdown_for_quit` 调 `dispose()`（置 disposing、唤醒线程、释放在途认领）。
- 崩溃恢复依据持久化状态：`running=1` 且 `claimed_at` 超过 10 分钟由下一次 `claim_due`/`claim_manual_runs`/`run_now` 回收；manual run 处于 `claimed` 且 `attempts=0`（从未被调度器接手）或 `updated_at` 超过 10 分钟会重新认领；派发成功进入 `dispatched` 的 manual run 由心跳保活直至终态结算。
- 派发进行中检测到 disposing 时不回写成功/失败状态，由 `release_all_in_flight` 释放在途认领，避免退出瞬间留下脏 claim。
- 应用重启后，目标会话在离线期间已完成且 `lastActivityAt` 晚于派发时间的 run 会在首次 `sessions-index` 刷新/5 秒 tick 时结算。

## 6. 主视图与操作面

- **入口**：侧栏标题区「自动化」图标按钮与顶栏「自动化/返回会话」按钮；选中标题在自动化视图显示「自动化」。设置页继续隐藏旧的 `automations` 分区（入口统一在主视图）。
- **列表**：标题、`n/20` 计数、本地时区（`UTC±HH:MM`）、刷新、新建；状态筛选（全部/进行中/已完成/失败，带计数）；空态与筛选空态；卡片展示标题、状态/Bot/绑定会话徽标、调度摘要+时区、已运行次数/最近/下次运行、指令预览、最近错误与目标会话，操作含「立即运行」「暂停/继续」「重启（仅失败）」「编辑」「删除（条内二次确认）」。
- **创建/编辑表单**：标题、指令、工作区路径、绑定会话/Bot 只读指示；调度区可切换「按 cron」或「自定义重复规则（scheduleRule/carrier）」，字段覆盖单位（循环切换六单位）、月度模式（日期/第 1 个星期X）、间隔、小时、分钟、星期、日期、月份；重复开关、最大运行次数（非循环才生效）、截止日期、模型选择（`provider/model/thought` 文本，留空跟随默认）与模式循环切换；支持「保存」与「保存并运行」；20 上限在进入新建与保存时本地提示 + 服务端错误码兜底。
- **编辑页与历史**：头部返回/立即运行/暂停继续/重启/删除；「设置」与「历史」两个页签；历史支持刷新、错误/空态、每条 run 状态/trigger/计划时间/耗时/attempts/runId/session/error/打开会话/删除；运行会话可直接切回主会话视图。
- **自动刷新**：自动化视图打开时利用既有 1 秒计时器按 5 秒桶触发终态结算 + 静默刷新列表/历史，避免轮询空转。

## 7. 反向请求与任务绑定

- `automation/list`：严格空对象 params，返回当前工作区 `{automations: [...]}`；参数非法 `-32602`；无 service 保留旧空列表兜底。
- `automation/checkTaskBinding`：严格解析 `targetTaskId`，返回 `{bound}`（查 `tasks.cron_automation_id`）。
- `automation/create` / `update` / `delete`：走 `AutomationCreateParams`/`AutomationUpdateParams` 完整校验与真实落库；create 注入当前工作区路径；update 在任务不存在或不在当前工作区时 `-32602 Scheduled task not found in the current workspace.`；delete 返回 `{deleted}`；service 内部错误 `-32603`。
- 任务索引同步：`sync_task_bindings` 在启动/同步时按 `automation_runs.session_id` 回填 `tasks.cron_automation_id` 与 `meta_json.cronAutomationId`，并加入 `nibi-default-group-cron` 分组；创建/派发新会话也会即时绑定。

## 8. 边界与后续

- **无远程 Host 路由**：GPUI 本地自动化服务只操作本机 `tasks-index.sqlite` 与本地内核；旧 Electron 的 Remote Host 目标解析/跨环境 Automation 未在本轮实现。
- **Bot 实际投递链路**：本轮只把 `botDeliveryTarget` 隐藏保存在 DB 并在派发时透传给内核；真实的 Bot 通道回复/群协作/卡片/过期回退归 `W3-04`。
- **跟随默认模型不冻结**：仅显式 `modelSelection` 首次派发冻结到 run；跟随工作区默认时每次派发按当前决策读取默认模型。
- **调度器形态**：进程内线程替代旧 Electron utility process；不提供独立进程隔离/standalone 调度器，应用退出即停止调度（恢复依赖持久化认领与错过窗口补偿）。
- **发送去重与归属**：自动化派发不走 UI 的 `sendText` 流程（不写入提示历史/草稿），新会话创建后的任务元数据绑定为 best-effort；目标会话需要已存在且可 `ensureReady`。
- **表单边界**：目标会话与 Bot 目标字段来自会话/协议创建，编辑表单只读展示，不提供任意改写目标/Bot 的输入控件；模板/相对延迟入口未在主表单暴露（协议/服务层支持）。
- **未人工点验**：真实窗口的视觉/交互仅通过编译与单测验证，未做人工点击验收。
- **平台差异**：本地时区/日历 FFI 在 Windows 与 Unix 分别实现，单测覆盖当前构建平台；跨时区/DST 边界以系统 API 为准。

## 9. 验证

- `cargo fmt` 通过。
- `cargo clippy --locked --all-targets -- -D warnings` 通过。
- `cargo test --locked`：347 passed / 3 ignored（新增 31 项：calendar 2、cron 3、scheduleRule 5、automation 领域 3、service 11、scheduler 2、reverse automation 1、UI 动作纯函数 4）；fake-kernel 契约 7 passed（`sendText` 新增断言 `automationId`/`botDeliveryTarget`/`toolDisallowlist`）。
- 无 `Cargo.toml`/`Cargo.lock` 变更。
