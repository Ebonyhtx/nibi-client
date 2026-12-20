# GPUI 原生壳会话生命周期与订阅可靠性（W1-11）

实现位置：`apps/nibi-desktop-gpui/src/session_lifecycle.rs`（水位/回收/未读纯逻辑与单测）、`src/kernel.rs`（生命周期 RPC 与订阅参数）、`src/notifications.rs`（`LifecycleSnapshot` 状态辅助）、`src/model.rs`（会话来源解析、Markdown 渲染与缓存签名）、`src/app/state.rs`（窗口激活/可见性观察与状态字段）、`src/app/actions/kernel.rs`（激活/回收/未读/重连接入）、`src/app/actions/resources.rs` / `tasks.rs` / `turns.rs` / `files.rs`（Markdown 会话列表穿透、来源链接跳转）、`src/app/render.rs`（诊断面板生命周期刷新按钮）、`tests/fake_kernel_contract.rs`（协议契约）。

## 1. 会话运行实例生命周期协议

- 内核侧已提供 `session/lifecycle/getState|ensureReady|stop|restart`，协议能力 `sessionLifecycleWorkspace=false`：内核按持久记录定位 workspace，请求只携带 `sessionId`，不发送 `workspace`（避免猜路径/版本漂移）。
- `KernelClient` 新增/调整：
  - `session_lifecycle_state(session_id)` → `session/lifecycle/getState`，解析 `LifecycleSnapshot` 并校验回包 `sessionId` 与请求一致；只读观察，不隐式启动。
  - `ensure_session_ready(session_id)` → `session/lifecycle/ensureReady`，要求回包 `completed: true`；超时 60 s（冷加载可能初始化会话级 MCP/插件）。
  - `stop_session_runtime(session_id)` → `session/lifecycle/stop`，幂等释放运行实例，不删除持久会话与历史；超时 60 s。
  - `restart_session_lifecycle(session_id)` → `session/lifecycle/restart`（原子 stop → ensureReady），不再携带 workspace；重启会话动作复用它。
- 生命周期快照只接受当前选中会话，且同一会话 `revision` 小于现有快照时丢弃迟到的旧观察；`faulted` 写入状态提示，由 `faulted → ready` 恢复时提示「会话运行实例已恢复」。诊断面板「会话生命周期」区提供「刷新」按钮（后台 `getState`，防重入）。
- 内核只向已订阅会话的连接推送 `session/lifecycle/changed`；事件解析与诊断展示沿用 W0-08 投影。

## 2. 激活、订阅与重连水位

- 激活/订阅当前会话的顺序改为：`ensureReady`（幂等恢复运行实例）→ `subscribe`（带重连水位或当前会话水位作为 `base`）→ `getState` 校准生命周期快照。订阅请求的 `base` 字段为 `{logEpoch, seq}`，仅当两者有效（非空 epoch、seq > 0）时携带。
- 重连水位（`ResumeWatermark`）：
  - 内核报错重连（`reconnect_kernel`）时记录被选中会话的 `logEpoch + seq` 为水位，并保留原选中会话为 `pending_session_to_open`（草稿态不恢复）。
  - 重连后会话列表加载完成时重新打开原会话；`subscribe_session` 优先以水位作为 `base` 续订，成功后清除水位。切到其他会话或切换工作区时清空不匹配水位。
  - 正常切换会话不使用旧水位，改用当前 `ConversationState.log_epoch/seq`（若有效）作为订阅 `base`。
- 订阅成功后才更新 `conversation_subscription` 与 `log_epoch`；回包对应会话已不是当前选中时丢弃 ack 并在后台退订。

## 3. Idle 回收

- 壳侧在离开会话（切换会话、新建草稿）时启动 2 分钟定时器（与内核常驻池默认空闲阈值一致），到点重新校验工作区与内核代际。
- `should_reclaim_idle_session` 只对满足以下全部条件的会话执行释放：非当前选中、非草稿态、仍在会话列表、非运行中（`running`/`prewarming`）、无待交互、`hasBackgroundWork=false`、`phase != "draft"`。
- 执行前先 `getState`，仅当状态为 `ready` 时调用 `stop`；`starting`/`stopping`/`unloaded`/`faulted` 不动。释放失败仅记录日志，不弹出阻塞错误。
- 内核常驻池本身仍按 target 8 / high-water 16 / idle 2 分钟独立回收；壳侧定时器是超时后的兜底，且会被内核自身的订阅阻塞保护兜住。

## 4. 跨会话来源（U30）

- `read_row_session_source`：优先 `source.kind == "session"` 且 `source.sessionId` 非空（取可选 `source.title`）；否则回退 `originMeta.senderSessionId`（取可选 `originMeta.senderLabel`）。两者都没有则无来源提示。
- `resolve_session_source_hint`：展示名按「当前会话列表中的标题 → 旧快照标题 → `另一个会话`」回落；只有来源会话仍在当前会话列表中才 `navigable=true`。可见文案不包含 sessionId。
- 用户消息渲染在附件之后追加来源行：
  - 可跳转：`[来自会话 <转义标题>](nibi-session://<percent-encoded id>)`；
  - 不可跳转：纯文本 `来自会话 <标题>`。
- Markdown 行级缓存新增会话列表 `(id, title)` 签名；仅当会话列表的 id/标题集合变化时全量失效重渲染，普通流式增量仍只重渲染脏行。
- 点击 `nibi-session://` 链接经 `open_message_link`：解析并 percent 解码 sessionId；仅当该会话仍存在于当前列表时 `activate_session`，否则写入「来源会话已删除或不可用」提示。外链只允许 `http(s)` 与已知会话目标。

## 5. 未读联动

- `SessionUnreadTracker` 是纯状态机（不直接 IO），输出 `MarkUnread { session_id, clear_on_return }` / `ClearUnread { session_id, expected_marker }`；由 `apply_unread_effects` 调任务索引 `set_unread`（返回递增 marker）与 `clear_unread_if_matches`（精确 CAS 清除）。
- 完成判定：`is_completion_transition` 只认 `sessions-index` 实时 `session.upserted` 中「非终态 → 终态」（`completedSuccess`/`completedInterrupted`/`error`）的跃迁；快照、历史加载、重复 upsert 不制造未读。`hasBackgroundWork` 从 `sessionSummary.hasBackgroundWork` 解析，用于 idle 回收保护。
- 规则：
  - 窗口可见且聚焦、完成会话就是当前选中会话：不立即写未读，记入 `pending_foreground`；用户切走时补写普通未读（不自动清除）；用户在窗口失焦/隐藏时补写未读并记录本次写回的 marker（`clear_on_return=true`）。
  - 窗口已隐藏/失焦时完成的前台会话：直接写未读并记录 marker；回到窗口且仍停在原会话时按该 marker CAS 清除，避免蓝点卡在正打开的任务上。
  - 离开窗口期间切到别的任务：清除记录不再自动清除；原未读保留。
  - 后台/非当前会话完成：`already_unread=false` 时写未读；已未读时不重复写 marker。
  - 打开任务沿用既有任务索引已读清除；已未读（如手动标记）时不进入前台延期/Auto-Clear 流程，手动切换未读/已读会丢弃该会话的待补记与自动清除记录；自动清除仅消费本状态机写入并持有的精确 marker。
  - 删除会话（索引 delta/snapshot 移除）时清理该会话的待处理/自动清除记录。
- 窗口状态接入：`cx.observe_window_activation` 与 `cx.observe_window_visibility` 同步 `window_active`/`window_visible` 并驱动状态机；重连或切换工作区时按当前窗口状态重建 tracker（不补记旧工作区）。

## 6. 边界与未自动化

- 无头 GPUI 测试未覆盖真实窗口失焦/最小化/恢复、2 分钟定时器实际到点、来源链接点击与 `sessions-index` 实时 delta 联动的 UI 层；需无头 GPUI 或真机验收。纯逻辑与协议契约已有单测/契约测试覆盖。
- idle 回收是壳侧超时兜底：如果用户离开后定时器到点时会话仍在运行/待交互/有后台工作则跳过，之后由内核常驻池在自身空闲超时后回收；壳侧不会再次排程。
- 重连水位仅在会话保持选中且未切到草稿时恢复；`base` 续订由内核处理日志代际不匹配回退。
- 会话来源提示只作用于 `userInput` 行；`originMeta`/`source` 里的 sessionId 只出现在链接目标中，不出现在可见文本。

## 7. 验证

- `cargo fmt`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked` 通过：**217 passed / 3 ignored**；fake-kernel 契约 **7 passed**。
- 新增/扩展测试：
  - `session_lifecycle::tests` 7 项：重连水位要求 epoch 与非零 seq；idle 回收跳过选中/草稿/运行/待交互/后台会话；完成跃迁只在非终态→终态触发且不重复；后台完成写未读并跳过已未读（含前台已未读不进入延期流程）；前台完成离开/隐藏补记与返回 CAS 清除；返回其他任务时保留未读并记录清理；手动切换未读丢弃待补记与自动清除记录。
  - `model::tests` +2 项：`source.kind=session` 与 `originMeta` 解析、来源名回落与不泄露 id、链接 percent 编解码；来源行 Markdown 渲染、标题变化触发缓存失效、转义与不可导航纯文本。
  - `kernel::tests` +1 项：`subscribe_conversation_params` 无 `base` 时不含该字段、有水位时携带 `{logEpoch, seq}` 及既有 topic/connectionId/clientMode/historyFirst/workflowRunDeltas。
  - `notifications::tests` 扩展断言 `is_ready`/`is_unloaded`。
  - `tests/fake_kernel_contract.rs` 新增 1 项（共 7 项）：`session/lifecycle/getState|ensureReady|stop|restart` 回包解析、错误传播、所有生命周期请求仅带 `sessionId` 不带 `workspace`、订阅携带 `base`。
- 无新增依赖，`Cargo.toml`/`Cargo.lock` 未变。
