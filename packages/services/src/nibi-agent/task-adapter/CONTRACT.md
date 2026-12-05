# services-nibi-task-adapter

`packages/services/src/nibi-agent/task-adapter` 将 `nibiTaskServiceAdapter` 的子职责拆分为内聚协作模块：

- `liveToolProjection.ts`：live tool 缓存与终态 snapshot tools 合并
- `commandQueueAdapter.ts`：runtime command queue 与 drain 生命周期
- `botTopicAdapter.ts`：bot topic / group 会话输入、停止与附件队列控制
- `taskDeletionAdapter.ts`：任务删除、归档批删与永久删除预留状态机
- `sessionSnapshotAdapter.ts`：session/legacy 恢复与 `snapshotToNibi` 投影（复用 `@nibi/shared/nibi-session-projection`）
- `sessionEventAdapter.ts` / `streamingEventAdapter.ts` / `sessionInfoAndTelemetryAdapter.ts`：事件流投影与模型网络遥测
- `taskExecutionAndSessionOps.ts` / `taskMetadataAndConfigOps.ts`：会话执行、配置切换与列表/元数据操作

公开边界通过 `index.ts` 与 `contract.ts` 暴露，内部不得绕过模块清单直接耦合未声明的深层实现。

不变量：

- 旧 task projection 到 Nibi session 的协议适配集中在一个门面（`nibiTaskServiceAdapter.ts`）维护；子模块只按职责分组并共享同一份 deps，不各自持有模块级状态。
- 快照恢复与实时事件两路投影共用 `@nibi/shared/nibi-session-projection` 的同一份实现，不得各写一套。
