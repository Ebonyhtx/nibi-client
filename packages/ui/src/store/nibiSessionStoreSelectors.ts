/**
 * Nibi Session Store 选择器与内部辅助函数
 *
 * 从 nibiSessionStore.ts 拆分出来，包含 workspace 状态读取/更新辅助函数，
 * 以及所有按 task 粒度的只读访问器和独立选择器。
 */
import type {
  NibiTaskRuntimeStatus,
  NibiTaskMeta,
} from "@nibi/shared";
import { mergeTaskWithOptimisticMeta } from "@/lib/nibiTaskMetaMerge.js";
import {
  DEFAULT_TASK_UI_STATE,
  DEFAULT_WORKSPACE_INIT_STATE,
  DEFAULT_TASK_RUNTIME_STATE,
  createDefaultWorkspaceState,
  getDefaultWorkspaceState,
  type NibiSessionStoreState,
  type WorkspaceInitState,
  type TaskRuntimeState,
  type WorkspaceNibiUIState,
} from "./nibiSessionStoreTypes.js";

// ────────────────────────────────────────────
// Internal helpers（store 本体也需要使用）
// ────────────────────────────────────────────

export function resolveWorkspaceStateKey(
  workspacePath: string,
  workspaceIdentity?: string,
): string {
  return workspaceIdentity?.trim() || workspacePath;
}

function copyTaskRecordEntries<T>(
  record: Record<string, T>,
  taskIds: ReadonlySet<string>,
): Record<string, T> {
  const entries = Object.entries(record).filter(([taskId]) => taskIds.has(taskId));
  return entries.length > 0 ? Object.fromEntries(entries) : {};
}

function collectIdentityTaskIds(
  baseState: WorkspaceNibiUIState,
  workspaceIdentity: string,
): Set<string> {
  const normalizedIdentity = workspaceIdentity.trim();
  const taskIds = new Set<string>();
  for (const task of baseState.taskListCache ?? []) {
    if (task.workspaceIdentity?.trim() === normalizedIdentity) {
      taskIds.add(task.taskId);
    }
  }
  for (const task of Object.values(baseState.optimisticTaskListByTaskId)) {
    if (task.workspaceIdentity?.trim() === normalizedIdentity) {
      taskIds.add(task.taskId);
    }
  }
  return taskIds;
}

function createIdentityWorkspaceStateSeed(
  baseState: WorkspaceNibiUIState | undefined,
  workspaceIdentity?: string,
): WorkspaceNibiUIState {
  if (!baseState) {
    return createDefaultWorkspaceState(getDefaultWorkspaceState().selectedProvider);
  }

  const seededState = createDefaultWorkspaceState(baseState.selectedProvider);
  const migratedTaskIds = workspaceIdentity
    ? collectIdentityTaskIds(baseState, workspaceIdentity)
    : new Set<string>();
  const migratedTaskListCache =
    baseState.taskListCache?.filter((task) => migratedTaskIds.has(task.taskId)) ?? null;
  return {
    ...seededState,
    // identity 首次写入时可以继承 workspace/draft 级展示种子，
    // 但 task 状态只能按已持久化的 workspaceIdentity 做一次性迁移，不能动态合并 path 桶。
    selectedSupplierKey: baseState.selectedSupplierKey,
    isGhostSupplier: baseState.isGhostSupplier,
    supplierMismatchReason: baseState.supplierMismatchReason,
    configOptions: baseState.configOptions,
    configOptionsStatus: baseState.configOptionsStatus,
    slashCommands: baseState.slashCommands,
    ...(migratedTaskIds.size > 0
      ? {
          activeTaskId:
            baseState.activeTaskId && migratedTaskIds.has(baseState.activeTaskId)
              ? baseState.activeTaskId
              : seededState.activeTaskId,
          optimisticTaskListByTaskId: copyTaskRecordEntries(
            baseState.optimisticTaskListByTaskId,
            migratedTaskIds,
          ),
          taskConfigOptionsByTaskId: copyTaskRecordEntries(
            baseState.taskConfigOptionsByTaskId,
            migratedTaskIds,
          ),
          taskConfigOptionsStatusByTaskId: copyTaskRecordEntries(
            baseState.taskConfigOptionsStatusByTaskId,
            migratedTaskIds,
          ),
          taskListCache: migratedTaskListCache,
          taskListVersion: baseState.taskListVersion,
          taskRuntimeByTaskId: copyTaskRecordEntries(
            baseState.taskRuntimeByTaskId,
            migratedTaskIds,
          ),
          taskUiByTaskId: copyTaskRecordEntries(baseState.taskUiByTaskId, migratedTaskIds),
          taskUnreadByTaskId: copyTaskRecordEntries(
            baseState.taskUnreadByTaskId,
            migratedTaskIds,
          ),
        }
      : {}),
  };
}

export function getWorkspaceState(
  state: NibiSessionStoreState,
  workspacePath: string,
  workspaceIdentity?: string,
): WorkspaceNibiUIState {
  const baseState = state.workspaces[workspacePath] ?? getDefaultWorkspaceState();
  const workspaceKey = resolveWorkspaceStateKey(workspacePath, workspaceIdentity);
  if (workspaceKey === workspacePath) {
    return baseState;
  }

  const identityState = state.workspaces[workspaceKey];
  if (!identityState) {
    return baseState;
  }

  // workspaceIdentity 表示远程/隔离 workspace 身份，path 桶只用于本地 fallback
  // 和 identity 桶首次写入前的一次性迁移起点。identity 桶一旦存在，就不能再动态合并
  // path task maps，否则同一路径的不同 SSH/WSL/Docker 窗口会互相读到 task config、队列和错误态。
  return identityState;
}

export const MAX_CACHED_WORKSPACE_BUCKETS = 24;

let resolvePinnedWorkspaceKeys: (() => ReadonlySet<string>) | null = null;

export function registerPinnedSessionStoreWorkspacesResolver(
  resolver: (() => ReadonlySet<string>) | null,
): void {
  resolvePinnedWorkspaceKeys = resolver;
}

function isWorkspaceBucketBusy(bucket: WorkspaceNibiUIState): boolean {
  if (bucket.draftRuntime.status === "creating" || bucket.draftRuntime.status === "streaming") {
    return true;
  }
  for (const runtime of Object.values(bucket.taskRuntimeByTaskId)) {
    if (
      runtime.status === "creating" ||
      runtime.status === "restoring" ||
      runtime.status === "streaming" ||
      runtime.backgroundTaskControls.length > 0
    ) {
      return true;
    }
  }
  for (const ui of Object.values(bucket.taskUiByTaskId)) {
    if (
      ui.permissionRequest != null ||
      ui.pendingPermissionRequests.length > 0 ||
      ui.elicitationRequest != null ||
      ui.pendingElicitationRequests.length > 0
    ) {
      return true;
    }
  }
  return false;
}

export function pruneIdleSessionStoreWorkspaces(
  workspaces: Record<string, WorkspaceNibiUIState>,
  activeWorkspaceKey: string,
  pinnedKeys: ReadonlySet<string> | undefined = resolvePinnedWorkspaceKeys?.(),
  maxWorkspaces = MAX_CACHED_WORKSPACE_BUCKETS,
): Record<string, WorkspaceNibiUIState> {
  const keys = Object.keys(workspaces);
  if (keys.length <= maxWorkspaces) {
    return workspaces;
  }

  let next: Record<string, WorkspaceNibiUIState> | null = null;
  let remaining = keys.length;
  for (const key of keys) {
    if (remaining <= maxWorkspaces) {
      break;
    }
    if (key === activeWorkspaceKey || pinnedKeys?.has(key)) {
      continue;
    }
    const bucket = workspaces[key];
    if (!bucket || isWorkspaceBucketBusy(bucket)) {
      continue;
    }
    next ??= { ...workspaces };
    delete next[key];
    remaining -= 1;
  }
  return next ?? workspaces;
}

export function updateWorkspaceState(
  state: NibiSessionStoreState,
  workspacePath: string,
  updater: (current: WorkspaceNibiUIState) => WorkspaceNibiUIState,
  workspaceIdentity?: string,
): Pick<NibiSessionStoreState, "workspaces"> {
  const workspaceKey = resolveWorkspaceStateKey(workspacePath, workspaceIdentity);
  const current =
    workspaceKey === workspacePath
      ? getWorkspaceState(state, workspacePath, workspaceIdentity)
      : (state.workspaces[workspaceKey] ??
        createIdentityWorkspaceStateSeed(state.workspaces[workspacePath], workspaceIdentity));
  const nextWorkspaceState = updater(current);

  if (nextWorkspaceState === current) {
    // 单 Nibi Agent 下 provider 只会归一为 nibi-agent，很多调用实际不会改变状态。
    // 如果仍把 merged overlay 快照写回 identity bucket，会打破 selector 的引用缓存并触发无意义重渲染。
    return { workspaces: state.workspaces };
  }

  const targetKey = workspaceKey === workspacePath ? workspacePath : workspaceKey;
  const { [targetKey]: _previous, ...otherWorkspaces } = state.workspaces;
  // 写入时把最近使用的 workspace 移到对象末尾，配合 pruneIdleSessionStoreWorkspaces 按 LRU 淘汰闲置桶。
  // 远程 workspace 只写 identity key，不污染 path fallback 桶。
  const nextWorkspaces: Record<string, WorkspaceNibiUIState> = {
    ...otherWorkspaces,
    [targetKey]: nextWorkspaceState,
  };

  return {
    workspaces: pruneIdleSessionStoreWorkspaces(nextWorkspaces, targetKey),
  };
}

// ────────────────────────────────────────────
// Per-task accessor functions
// ────────────────────────────────────────────

export function getTaskRuntimeState(
  workspaceState: WorkspaceNibiUIState,
  taskId: string,
): TaskRuntimeState {
  return workspaceState.taskRuntimeByTaskId[taskId] ?? DEFAULT_TASK_RUNTIME_STATE;
}

interface WorkspaceDisplayedTaskState {
  taskStatus: NibiTaskRuntimeStatus;
  taskError: string | null;
}

export function getWorkspaceDisplayedTaskState(
  workspaceState: WorkspaceNibiUIState,
): WorkspaceDisplayedTaskState {
  if (!workspaceState.activeTaskId) {
    return {
      taskStatus: workspaceState.draftRuntime.status,
      taskError: workspaceState.draftRuntime.error,
    };
  }

  const runtimeState = getTaskRuntimeState(workspaceState, workspaceState.activeTaskId);
  return {
    taskStatus: runtimeState.status,
    taskError: runtimeState.error,
  };
}

export function getTaskUiState(workspaceState: WorkspaceNibiUIState, taskId: string) {
  return workspaceState.taskUiByTaskId[taskId] ?? DEFAULT_TASK_UI_STATE;
}

export function hasTaskPendingPermissionRequest(
  workspaceState: WorkspaceNibiUIState,
  taskId: string,
): boolean {
  const taskUiState = getTaskUiState(workspaceState, taskId);
  return taskUiState.permissionRequest != null ||
    (taskUiState.pendingPermissionRequests?.length ?? 0) > 0;
}

export function hasTaskPendingHumanInterventionRequest(
  workspaceState: WorkspaceNibiUIState,
  taskId: string,
): boolean {
  const taskUiState = getTaskUiState(workspaceState, taskId);
  return hasTaskPendingPermissionRequest(workspaceState, taskId) ||
    taskUiState.elicitationRequest != null ||
    (taskUiState.pendingElicitationRequests?.length ?? 0) > 0;
}



export function getTaskMeta(
  workspaceState:
    | WorkspaceNibiUIState
    | Partial<Pick<WorkspaceNibiUIState, "optimisticTaskListByTaskId" | "taskListCache">>,
  taskId: string,
): NibiTaskMeta | null {
  const optimisticTask = workspaceState.optimisticTaskListByTaskId?.[taskId];
  const cachedTask = workspaceState.taskListCache?.find((task) => task.taskId === taskId) ?? null;

  if (!optimisticTask) {
    return cachedTask;
  }

  if (!cachedTask) {
    return optimisticTask;
  }

  return mergeTaskWithOptimisticMeta(cachedTask, optimisticTask);
}

export function getVisibleTaskMetas(
  workspaceState:
    | WorkspaceNibiUIState
    | Partial<Pick<WorkspaceNibiUIState, "optimisticTaskListByTaskId" | "taskListCache">>,
): NibiTaskMeta[] {
  const taskById = new Map<string, NibiTaskMeta>();

  for (const task of workspaceState.taskListCache ?? []) {
    taskById.set(task.taskId, task);
  }

  for (const task of Object.values(workspaceState.optimisticTaskListByTaskId ?? {})) {
    taskById.set(task.taskId, getTaskMeta(workspaceState, task.taskId) ?? task);
  }

  return Array.from(taskById.values());
}

export function getTaskUnreadIndicator(
  workspaceState:
    | WorkspaceNibiUIState
    | Partial<
        Pick<
          WorkspaceNibiUIState,
          "optimisticTaskListByTaskId" | "taskListCache" | "taskUnreadByTaskId"
        >
      >,
  taskId: string,
  fallbackTask?: Pick<NibiTaskMeta, "unreadAt">,
): boolean {
  const storedTask = getTaskMeta(workspaceState, taskId);
  // IDE 升级或重启后，任务列表会先从 query cache 恢复，而 session store 尚未水合；
  // 此时持久化 unreadAt 只存在于列表 task。仅在 store 缺少该 task 时回退，避免旧列表覆盖 optimistic 已读状态。
  return (
    Boolean((storedTask ?? fallbackTask)?.unreadAt) ||
    workspaceState.taskUnreadByTaskId?.[taskId] === true
  );
}

// ────────────────────────────────────────────
// Standalone selector functions
// ────────────────────────────────────────────

export function selectWorkspaceNibiState(
  state: NibiSessionStoreState,
  workspacePath: string,
  workspaceIdentity?: string,
) {
  return getWorkspaceState(state, workspacePath, workspaceIdentity);
}

export function getWorkspaceInitState(
  workspaceState: Pick<WorkspaceNibiUIState, "workspaceInit">,
): WorkspaceInitState {
  return workspaceState.workspaceInit ?? DEFAULT_WORKSPACE_INIT_STATE;
}
