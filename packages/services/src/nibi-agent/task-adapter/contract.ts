/**
 * services-nibi-task-adapter 对外契约：封装 legacy task facade 到 NIBI Protocol v4 与共享 session projection 的拆分适配器。
 */
export type {
  CreateNibiTaskServiceAdapterOptions,
  ServiceLogger,
  SnapshotRecoveryCallbacks,
  TaskTarget,
  TaskTargetStore,
  TaskTargetWithMcpServers,
  WorkspaceEventInput,
} from "./types.js";
export {
  createBotTopicHandlers,
  createCommandQueueController,
  createSnapshotHandlers,
  createTaskDeletionHandlers,
  taskAdapterHelpers,
} from "./index.js";
