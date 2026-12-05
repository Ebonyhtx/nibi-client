import type { ManagedWorktreeCleanup } from "#src/git/managedWorktreeCleanup.js";
import type { INibiAgentService } from "#src/nibi-agent/nibiAgent.js";
import type { NibiTaskIndexSyncer } from "#src/nibi-agent/nibiTaskIndexSyncer.js";
import type {
  INibiTaskService,
  NibiArchivedTaskDeletionOutcome,
  NibiArchivedTaskDeletionPreview,
  NibiArchivedTaskDeletionResult,
} from "#src/session/nibiTaskService.js";
import type { TaskIndexRepo } from "#src/session/taskIndexRepo.js";
import {
  resolveWorkspaceKey,
  type NibiTaskMeta,
  type NibiWorkspaceTaskListChanged,
} from "@nibi/shared";
import type { ServiceLogger, TaskTarget } from "./types.js";

export function createTaskDeletionHandlers(deps: {
  nibiAgentService: INibiAgentService;
  taskIndexRepo: TaskIndexRepo;
  taskIndexSyncer: NibiTaskIndexSyncer;
  managedWorktreeCleanup?: ManagedWorktreeCleanup;
  logger: ServiceLogger;
  clearDeletedTaskState: (params: TaskTarget) => void;
  emitWorkspaceTaskListChanged: (
    params: { workspacePath: string; workspaceIdentity?: string; taskId?: string },
    taskMeta: NibiTaskMeta | undefined,
    reason: NibiWorkspaceTaskListChanged["reason"],
  ) => void;
}) {
  /**
   * 删除链共用的受管 worktree 前置检查：只有已登记且干净、无新提交时返回 true，
   * 并在返回前停止 workspace runtime（Windows 文件锁）。dirty/新提交直接抛错，
   * 调用方必须中止任务删除。
   */
  async function prepareManagedWorktreeDeletion(target: {
    workspacePath: string;
    workspaceIdentity?: string;
  }): Promise<boolean> {
    const cleanup = deps.managedWorktreeCleanup;
    if (!cleanup) return false;
    const inspection = await cleanup.assertNoUncommittedWork(target);
    if (!inspection) return false;
    await cleanup.stopRuntime(target);
    return true;
  }

  async function removeManagedWorktreeAfterTaskDeletion(target: {
    workspacePath: string;
    workspaceIdentity?: string;
  }): Promise<void> {
    const cleanup = deps.managedWorktreeCleanup;
    if (!cleanup) return;
    await cleanup.remove(target);
  }

  async function deleteTask(params: Parameters<INibiTaskService["deleteTask"]>[0]): Promise<void> {
    // 先校验干净并停 runtime，再删索引；工作区有未提交内容时任务删除必须失败并提示。
    const hasManagedWorktree = await prepareManagedWorktreeDeletion(params);
    await deps.taskIndexSyncer.mutateSessionFacts(
      { ...params, sessionId: params.taskId },
      { type: "delete" },
    );
    if (hasManagedWorktree) await removeManagedWorktreeAfterTaskDeletion(params);
    deps.clearDeletedTaskState(params);
  }

  async function deleteArchivedTask(
    params: Parameters<INibiTaskService["deleteArchivedTask"]>[0],
  ): Promise<boolean> {
    const hasManagedWorktree = await prepareManagedWorktreeDeletion(params);
    const meta = await deps.taskIndexRepo.deleteArchivedTask(params);
    if (!meta) return false;
    await deps.taskIndexSyncer.mutateSessionFacts(
      { ...params, sessionId: params.taskId },
      { type: "delete" },
    );
    if (hasManagedWorktree) await removeManagedWorktreeAfterTaskDeletion(params);
    deps.clearDeletedTaskState(params);
    deps.emitWorkspaceTaskListChanged(params, meta, "task_deleted");
    return true;
  }

  async function deleteArchivedTasks(
    params: Parameters<INibiTaskService["deleteArchivedTasks"]>[0],
  ): Promise<NibiArchivedTaskDeletionResult> {
    const result: NibiArchivedTaskDeletionResult = {
      deletedTaskIds: [],
      skippedTaskIds: [],
      failedTaskIds: [],
    };
    const taskIds = [...new Set(params.taskIds)];
    if (taskIds.length === 0) return result;
    const startedAt = Date.now();
    for (const taskId of taskIds) {
      const target = {
        workspacePath: params.workspacePath,
        workspaceIdentity: params.workspaceIdentity,
        taskId,
      };
      try {
        // 保留逐项事务与归档 guard：一项失败不能回滚其它成功项，也不能提前隐藏失败项。
        // worktree 校验/停 runtime 必须早于 tombstone；dirty 项直接进入 failed。
        const hasManagedWorktree = await prepareManagedWorktreeDeletion(target);
        const meta = await deps.taskIndexRepo.deleteArchivedTask(target);
        if (!meta) {
          result.skippedTaskIds.push(taskId);
          continue;
        }
        await deps.taskIndexSyncer.mutateSessionFacts(
          { ...target, sessionId: taskId },
          { type: "delete" },
        );
        if (hasManagedWorktree) await removeManagedWorktreeAfterTaskDeletion(target);
        deps.clearDeletedTaskState(target);
        result.deletedTaskIds.push(taskId);
      } catch (error) {
        result.failedTaskIds.push(taskId);
        deps.logger.warn(undefined, "[ArchivedTaskDeletion] 批次目标删除失败", {
          ...target,
          error,
        });
      }
    }
    if (result.deletedTaskIds.length > 0) {
      // 根因：循环调用单条接口会逐项广播，驱动 Host 与 UI 各自全量重读。
      // 批次完成只发一次 workspace 事件，仍使所有观察端换代 deleted membership，防止任务复活。
      deps.emitWorkspaceTaskListChanged(params, undefined, "task_deleted");
    }
    deps.logger.info(undefined, "[ArchivedTaskDeletion] batch completed", {
      workspaceKey: resolveWorkspaceKey(params),
      requested: taskIds.length,
      deleted: result.deletedTaskIds.length,
      skipped: result.skippedTaskIds.length,
      failed: result.failedTaskIds.length,
      durationMs: Date.now() - startedAt,
    });
    return result;
  }

  async function previewArchivedTaskDeletion(
    params: Parameters<INibiTaskService["previewArchivedTaskDeletion"]>[0],
  ): Promise<NibiArchivedTaskDeletionPreview> {
    // 只信本 Host 的索引：远程 workspace 的删除请求会由 Controller 路由到拥有它的 Host，
    // 因此这里存在归档行就说明本机（或本 Host）是唯一 owner。
    const state = await deps.taskIndexRepo.getTaskMembershipState(params);
    if (!state || state.deleted || !state.archived) throw new Error("task.not-archived");
    const preview = await deps.nibiAgentService.previewSessionDeletion({
      sessionId: params.taskId,
      workspace: {
        workspacePath: params.workspacePath,
        ...(params.workspaceIdentity ? { workspaceIdentity: params.workspaceIdentity } : {}),
      },
    });
    return {
      taskId: params.taskId,
      revision: preview.revision,
      sessionIds: preview.sessionIds,
      forks: preview.forks,
      retainedArtifacts: preview.retainedArtifacts,
      deletedFiles: preview.deletedFiles,
      ...(preview.blockedReason ? { blockedReason: preview.blockedReason } : {}),
      incomplete: preview.incomplete,
      completed: preview.completed,
    };
  }

  async function permanentlyDeleteArchivedTask(
    params: Parameters<INibiTaskService["permanentlyDeleteArchivedTask"]>[0],
  ): Promise<NibiArchivedTaskDeletionOutcome> {
    const state = await deps.taskIndexRepo.getTaskMembershipState(params);
    // 确认框停留期间被恢复/删除：不进入预留，直接按归档前置条件拒绝。
    if (!state || state.deleted || !state.archived) throw new Error("task.not-archived");
    // worktree 校验/停 runtime 必须先于凭据与 CLI 执行；dirty 直接失败。
    const hasManagedWorktree = await prepareManagedWorktreeDeletion(params);
    const reserved = await deps.taskIndexRepo.reservePermanentDeletion({
      workspacePath: params.workspacePath,
      workspaceIdentity: params.workspaceIdentity,
      taskId: params.taskId,
      revision: params.revision,
      operationId: params.operationId,
    });
    if (!reserved) throw new Error("task.not-archived");
    try {
      const result = await deps.nibiAgentService.executeSessionDeletion({
        sessionId: params.taskId,
        workspace: {
          workspacePath: params.workspacePath,
          ...(params.workspaceIdentity ? { workspaceIdentity: params.workspaceIdentity } : {}),
        },
        revision: params.revision,
        operationId: params.operationId,
      });
      if (result.status === "deleted") {
        await deps.taskIndexRepo.completePermanentDeletion({
          workspacePath: params.workspacePath,
          workspaceIdentity: params.workspaceIdentity,
          taskId: params.taskId,
          operationId: params.operationId,
        });
        if (hasManagedWorktree) await removeManagedWorktreeAfterTaskDeletion(params);
        for (const deletedId of new Set([params.taskId, ...result.sessionIds])) {
          deps.clearDeletedTaskState({
            workspacePath: params.workspacePath,
            workspaceIdentity: params.workspaceIdentity,
            taskId: deletedId,
          });
        }
        deps.emitWorkspaceTaskListChanged(params, undefined, "task_deleted");
      } else if (result.status === "blocked") {
        // 没删任何东西：释放预留，让下一次预检可以带新 revision 重试。
        await deps.taskIndexRepo.releasePermanentDeletion({
          workspacePath: params.workspacePath,
          workspaceIdentity: params.workspaceIdentity,
          taskId: params.taskId,
          operationId: params.operationId,
        });
      }
      // incomplete：保留 reserved 凭据；再次 preview 会返回 incomplete，execute 续删。
      return {
        taskId: params.taskId,
        status: result.status,
        sessionIds: result.sessionIds,
        retainedArtifacts: result.retainedArtifacts,
        ...(result.reason ? { reason: result.reason } : {}),
      };
    } catch (error) {
      // 协议/网络异常也释放 Host 预留；CLI 侧的删除凭据（deleting）仍在，下一次
      // preview 会返回 incomplete，续删不依赖这条本地 intent。
      await deps.taskIndexRepo
        .releasePermanentDeletion({
          workspacePath: params.workspacePath,
          workspaceIdentity: params.workspaceIdentity,
          taskId: params.taskId,
          operationId: params.operationId,
        })
        .catch((releaseError) =>
          deps.logger.warn(undefined, "[PermanentTaskDeletion] 释放预留失败", {
            taskId: params.taskId,
            error: releaseError,
          }),
        );
      throw error;
    }
  }

  return {
    deleteTask,
    deleteArchivedTask,
    deleteArchivedTasks,
    previewArchivedTaskDeletion,
    permanentlyDeleteArchivedTask,
  };
}
