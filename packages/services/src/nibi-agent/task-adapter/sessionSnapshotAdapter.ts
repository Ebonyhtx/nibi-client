import { createHash } from "node:crypto";
import type { INibiAgentService } from "#src/nibi-agent/nibiAgent.js";
import {
  formatTaskMetaModelSelectionFromSnapshot,
  settingsToConfigOptions,
} from "#src/nibi-agent/nibiConfigOptions.js";
import type { NibiTaskIndexSyncer } from "#src/nibi-agent/nibiTaskIndexSyncer.js";
import { sendHostCasCommandV4 } from "#src/nibi-agent/nibiV4HostCommand.js";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import type { TaskIndexRepo } from "#src/session/taskIndexRepo.js";
import {
  coalesceConsecutiveNibiAssistants,
  collectNibiBackgroundTaskNotificationsByToolUseId,
  createSessionTraceId,
  deriveNibiTaskStatusFromSessionSnapshot,
  generateTraceId,
  getNibiGoalIterationByAssistantMessageId,
  getNibiUserVisibleMessages,
  isAuxiliarySessionKind,
  parseNibiBackgroundTaskControlItems,
  type NibiApiRetryStatus,
  type NibiBackgroundTaskControlItem,
  type NibiPersistedMessage,
  type NibiPermissionRequest,
  type NibiSessionMode,
  type NibiSessionStateSnapshot,
  type NibiStreamEvent,
  type NibiTaskMeta,
  type NibiTaskRuntimeCommand,
  type NibiTaskSnapshot,
  type NibiWorkspaceTaskListChanged,
} from "@nibi/shared";
import type { CommandPayloadMap } from "@nibi/shared/nibi-protocol-v4";
import {
  addGoalVerificationTimelineSnapshotFallback,
  addSessionForkSnapshotFallback,
  contextUsageFromProjection,
  contextUsageFromRuntime,
  fromNibiGoal,
  fromNibiMode,
  getSnapshotGoalActiveIterationCount,
  isUserInputBackedPermissionToolName,
  normalizeGoalVerificationTimelineMessageOrder,
  parseProjectionModelPickerValue,
  pendingPermissionToStreamEvent,
  pendingUserInputBackedPermissionToElicitationEvent,
  projectNibiMessageToPersistedMessage,
  sessionGoalStatsToRuntime,
  sessionTodoGroupsToRuntime,
  sessionTodosToPlanSteps,
} from "@nibi/shared/nibi-session-projection";
import { setTaskBackgroundTaskControlCache } from "./sessionInfoAndTelemetryAdapter.js";
import {
  deriveTitleFromSnapshot,
  EMPTY_SLASH_COMMANDS,
  getTaskSnapshotMessageDiagnostics,
  isSessionMissingError,
  limitTaskSnapshotMessages,
  NIBI_AGENT_RUNTIME_PROVIDER,
  resolveProductMcpServers,
  taskKey,
  type CreateNibiTaskServiceAdapterOptions,
  type ServiceLogger,
  type SnapshotRecoveryCallbacks,
  type TaskTarget,
  type TaskTargetStore,
  type TaskTargetWithMcpServers,
} from "./types.js";

export function createSnapshotHandlers(deps: {
  options: Pick<
    CreateNibiTaskServiceAdapterOptions,
    "cuaProductMcpServerResolver" | "cloudProjectMcpServerResolver"
  >;
  nibiAgentService: INibiAgentService;
  taskIndexRepo: TaskIndexRepo;
  taskIndexSyncer: NibiTaskIndexSyncer;
  logger: ServiceLogger;
  targetStore: TaskTargetStore;
  recovery: SnapshotRecoveryCallbacks;
  apiRetryByTaskKey: Map<string, NibiApiRetryStatus | null>;
  backgroundTaskControlsByTaskKey: Map<string, NibiBackgroundTaskControlItem[]>;
  getPendingCommands: (params: TaskTarget) => NibiTaskRuntimeCommand[];
  mergeLiveToolProjectionIntoSnapshotMessages: (
    meta: NibiTaskMeta,
    messages: NibiPersistedMessage[],
  ) => NibiPersistedMessage[];
}) {
  async function syncTaskIndexSnapshot(
    snapshot: NibiSessionStateSnapshot,
    broadcastReason: NibiWorkspaceTaskListChanged["reason"] | null = "task_status_changed",
  ): Promise<NibiTaskMeta> {
    if (isAuxiliarySessionKind(snapshot.session.sessionKind)) return snapshotToMeta(snapshot);
    return deps.targetStore.rememberIndexedTaskMeta(
      await deps.taskIndexSyncer.syncSnapshotAndBroadcast(snapshot, {
        broadcastReason,
      }),
    );
  }

  async function updateIndexedPresentation(meta: NibiTaskMeta): Promise<NibiTaskMeta> {
    const { mode, model, thoughtLevel, lastError, target, migrationSource, cronAutomationId } =
      meta;
    const presentation = Object.fromEntries(
      Object.entries({
        mode,
        model,
        thoughtLevel,
        lastError,
        target,
        migrationSource,
        cronAutomationId,
      }).filter(([, value]) => value !== undefined),
    );
    const indexedMeta = await deps.taskIndexRepo.updateTaskPresentation({ ...meta, presentation });
    return deps.targetStore.rememberIndexedTaskMeta(indexedMeta ?? meta);
  }

  async function updateIndexedTaskState(
    params: TaskTarget,
    patch: { pinned?: boolean; archived?: boolean; unreadAt?: number },
  ): Promise<NibiTaskMeta> {
    return deps.taskIndexRepo.updateTaskState({
      workspacePath: params.workspacePath,
      workspaceIdentity: params.workspaceIdentity,
      taskId: params.taskId,
      patch,
    });
  }

  async function resumeSnapshot(
    params: TaskTargetWithMcpServers,
  ): Promise<NibiSessionStateSnapshot> {
    deps.targetStore.rememberTaskTarget(params);
    const thoughtLevel = params.thoughtLevel?.trim();
    const mcpServers = await resolveProductMcpServers(
      deps.options,
      params.mcpServers,
      params.workspacePath,
    );
    return deps.nibiAgentService.resumeSession({
      workspacePath: params.workspacePath,
      workspaceIdentity: params.workspaceIdentity,
      sessionId: params.taskId,
      ...(params.additionalDirectories !== undefined
        ? { additionalDirectories: params.additionalDirectories }
        : {}),
      // Bugfix: replayable 手机端恢复仍经 task adapter，但 stale model guard 在
      // session resume 内执行；这里带上当前 UI 模型，避免只保护 desktop continuous 主链路。
      model: params.model ? parseProjectionModelPickerValue(params.model) : undefined,
      ...(thoughtLevel ? { thoughtLevel } : {}),
      ...(mcpServers ? { mcpServers } : {}),
      ...(params.toolDenylist ? { toolDenylist: params.toolDenylist } : {}),
    });
  }

  /**
   * 会话级配置写（模型/思考深度/模式）的 v4 CAS 命令提交。
   * host 无本地 v4 投影，revision 用 stale ACK 的 revisionAtDecision 收敛（sendHostCasCommandV4）。
   * 注意与 compact/goal 标注同一坑位：旧协议 stateRevision 与 v4 conversation revision
   * 是两套计数器，这里全程只用 v4 ACK 回报的 revision，绝不混入旧 expectedRevision。
   */
  async function sendConfigCasCommandV4<T extends "switchModelConfig" | "switchCollaborationMode">(
    target: TaskTarget,
    type: T,
    payload: CommandPayloadMap[T],
    contextMessage: string,
  ): Promise<void> {
    await sendHostCasCommandV4({
      send: (envelope) =>
        deps.nibiAgentService.sendConversationCommandV4({
          workspacePath: target.workspacePath,
          workspaceIdentity: target.workspaceIdentity,
          envelope,
        }),
      type,
      payload,
      sessionId: target.taskId,
      contextMessage,
    });
  }

  /**
   * session/setMode → v4 switchCollaborationMode。
   * auto 例外保真：v4 命令值域刻意排除 auto（「auto 非用户可切，不进 UI 命令面」，
   * command.ts 裁决），而旧协议 NibiSessionMode 含 auto 且旧 op 接受它——为 UI 行为
   * 零变化，auto 继续走旧 op，其余值一律 v4 原生。过渡归宿 = auto 语义在 v4 侧裁决后收口。
   */
  async function switchCollaborationModeViaProtocol(
    target: TaskTarget,
    mode: NibiSessionMode,
  ): Promise<void> {
    if (mode === "auto") {
      await deps.nibiAgentService.setMode({
        workspacePath: target.workspacePath,
        workspaceIdentity: target.workspaceIdentity,
        sessionId: target.taskId,
        mode,
      });
      return;
    }
    await sendConfigCasCommandV4(
      target,
      "switchCollaborationMode",
      { mode },
      `session=${target.taskId} mode=${mode}`,
    );
  }

  async function resumeSnapshotOrLegacy(
    params: TaskTargetWithMcpServers,
  ): Promise<
    | { kind: "session"; snapshot: NibiSessionStateSnapshot }
    | { kind: "legacy"; snapshot: NibiTaskSnapshot }
  > {
    try {
      const snapshot = await resumeSnapshot(params);
      return {
        kind: "session",
        snapshot: await deps.recovery.repairEmptyImportedClaudeSnapshot(params, snapshot),
      };
    } catch (error) {
      if (!isSessionMissingError(error)) {
        throw error;
      }
      const legacySnapshot = await deps.recovery.readLegacyTaskSnapshot(params);
      if (!legacySnapshot) {
        throw error;
      }
      if (legacySnapshot.meta.migrationSource === "claudeCode") {
        try {
          const mcpServers = await resolveProductMcpServers(
            deps.options,
            params.mcpServers,
            params.workspacePath,
          );
          const snapshot = await deps.nibiAgentService.createSession({
            workspacePath: params.workspacePath,
            workspaceIdentity: params.workspaceIdentity,
            sessionId: params.taskId,
            sessionTraceId: legacySnapshot.meta.traceId ?? createSessionTraceId(),
            persistence: "immediate",
            model: params.model ? parseProjectionModelPickerValue(params.model) : undefined,
            ...(mcpServers ? { mcpServers } : {}),
            ...(params.toolDenylist ? { toolDenylist: params.toolDenylist } : {}),
            importedHistory: {
              source: "claudeCode",
              title: legacySnapshot.meta.title,
              createdAt: legacySnapshot.meta.createdAt,
              updatedAt: legacySnapshot.meta.updatedAt,
              messages: legacySnapshot.messages.map((message) => ({
                role: message.role,
                content: message.content,
                timestamp: message.timestamp,
              })),
            },
          });
          const meta = await syncTaskIndexSnapshot(snapshot);
          await updateIndexedPresentation({ ...meta, migrationSource: "claudeCode" });
          deps.logger.info(
            undefined,
            `legacy Claude 导入 task 已升级为 Nibi session taskId=${params.taskId}`,
          );
          return { kind: "session", snapshot };
        } catch (upgradeError) {
          deps.logger.warn(
            undefined,
            `legacy Claude 导入 task 升级为 Nibi session 失败，继续只读恢复 taskId=${params.taskId}`,
            upgradeError,
          );
        }
      }
      deps.logger.warn(
        undefined,
        `NIBI Protocol session 缺失，已按 legacy task snapshot 恢复 taskId=${params.taskId}`,
        error,
      );
      return { kind: "legacy", snapshot: legacySnapshot };
    }
  }

  function snapshotToMeta(snapshot: NibiSessionStateSnapshot): NibiTaskMeta {
    const target = {
      taskId: snapshot.session.sessionId,
      workspacePath: snapshot.session.workspace.workspacePath,
      workspaceIdentity: snapshot.session.workspace.workspaceIdentity,
    };
    deps.targetStore.rememberTaskTarget(target);
    return {
      taskId: snapshot.session.sessionId,
      traceId: snapshot.session.traceId ?? generateTraceId(snapshot.session.sessionId),
      title: deriveTitleFromSnapshot(snapshot),
      workspacePath: snapshot.session.workspace.workspacePath,
      workspaceIdentity: snapshot.session.workspace.workspaceIdentity,
      createdAt: snapshot.session.createdAt,
      updatedAt: snapshot.session.updatedAt,
      mode: fromNibiMode(snapshot.session.mode),
      model: formatTaskMetaModelSelectionFromSnapshot(snapshot),
      thoughtLevel: snapshot.settings.thoughtLevel.current,
      provider: NIBI_AGENT_RUNTIME_PROVIDER,
      status: deriveNibiTaskStatusFromSessionSnapshot(snapshot),
      lastError: snapshot.projection.lastError
        ? {
            code: snapshot.projection.lastError.code ?? snapshot.projection.lastError.type,
            ...(snapshot.projection.lastError.detail
              ? { detail: snapshot.projection.lastError.detail }
              : {}),
            // 修复原因：service snapshot 是 mobile replayable/cold task meta 的来源，不能
            // 让它与 UI 直接投影的 lastError 产生归因漂移。
            ...(snapshot.projection.lastError.attribution
              ? { attribution: snapshot.projection.lastError.attribution }
              : {}),
            message: snapshot.projection.lastError.message,
          }
        : undefined,
      target: snapshot.projection.target
        ? fromNibiGoal(snapshot.projection.target)
        : snapshot.projection.target,
    };
  }

  async function resolveTaskIndexResumeHints(
    params: TaskTarget,
    reason: "replayable_snapshot" | "resume_task",
  ): Promise<{ model?: string; thoughtLevel?: string }> {
    const meta = await deps.taskIndexRepo.getTaskMeta(params).catch((error) => {
      deps.logger.warn(undefined, "读取 task index resume hint 失败，继续不带历史配置恢复", {
        error: error instanceof Error ? error.message : String(error),
        reason,
        taskId: params.taskId,
        workspaceIdentity: params.workspaceIdentity ?? null,
        workspacePath: params.workspacePath,
      });
      return null;
    });
    const model = meta?.model?.trim();
    const thoughtLevel = meta?.thoughtLevel?.trim();
    if (model || thoughtLevel) {
      // task-local thoughtLevel 和 model 一样属于历史 session 恢复 hint。
      // 不回填 thoughtLevel 时，同 workspace 的 draft 默认值会在 session/resume 后覆盖 active task。
      deps.logger.info(undefined, "从 task index 回填 Nibi session resume 配置", {
        model: model || null,
        thoughtLevel: thoughtLevel || null,
        reason,
        taskId: params.taskId,
        workspaceIdentity: params.workspaceIdentity ?? null,
        workspacePath: params.workspacePath,
      });
    }
    return {
      ...(model ? { model } : {}),
      ...(thoughtLevel ? { thoughtLevel } : {}),
    };
  }

  function snapshotToNibi(
    snapshot: NibiSessionStateSnapshot,
    options?: { includeEmptyPendingElicitations?: boolean },
  ): NibiTaskSnapshot {
    const meta = snapshotToMeta(snapshot);
    const activeGoalIterationCount = getSnapshotGoalActiveIterationCount(snapshot);
    const goalIterationByAssistantMessageId = getNibiGoalIterationByAssistantMessageId(
      snapshot.messages,
      {
        ...(activeGoalIterationCount > 0 ? { maxGoalIteration: activeGoalIterationCount } : {}),
        target: snapshot.projection.target,
      },
    );
    const backgroundTaskNotifications = collectNibiBackgroundTaskNotificationsByToolUseId(
      snapshot.messages,
    );
    const messages = deps.mergeLiveToolProjectionIntoSnapshotMessages(
      meta,
      normalizeGoalVerificationTimelineMessageOrder(
        addGoalVerificationTimelineSnapshotFallback(
          addSessionForkSnapshotFallback(
            coalesceConsecutiveNibiAssistants(
              getNibiUserVisibleMessages(snapshot.messages, {
                target: snapshot.projection.target,
              }).map((message) =>
                projectNibiMessageToPersistedMessage(
                  message,
                  message.info.role === "assistant"
                    ? goalIterationByAssistantMessageId.get(message.info.messageId)
                    : undefined,
                  backgroundTaskNotifications,
                  { userAttachmentsOnly: true, strictAttachmentDataUrlBase64: true },
                ),
              ),
            ),
            snapshot,
          ),
          snapshot,
        ),
      ),
    );
    const pendingPermissions: NibiPermissionRequest[] = snapshot.projection.pendingPermissions
      .filter((permission) => !isUserInputBackedPermissionToolName(permission.toolName))
      .map((permission) => pendingPermissionToStreamEvent(snapshot.session.sessionId, permission));
    const pendingElicitations = snapshot.projection.pendingPermissions
      .filter((permission) => isUserInputBackedPermissionToolName(permission.toolName))
      .map((permission) =>
        pendingUserInputBackedPermissionToElicitationEvent(snapshot.session.sessionId, permission, {
          includePlanInSchema: true,
        }),
      )
      .filter(
        (event): event is Extract<NibiStreamEvent, { type: "elicitation_request" }> =>
          event !== null,
      );
    const backgroundTaskControls = parseNibiBackgroundTaskControlItems(
      snapshot.projection.backgroundJobs,
    );
    setTaskBackgroundTaskControlCache(
      deps.backgroundTaskControlsByTaskKey,
      taskKey(meta),
      backgroundTaskControls,
    );
    return {
      meta,
      messages,
      fileChanges: [],
      configOptions: settingsToConfigOptions(snapshot.settings),
      // agent 协议 snapshot 含有 `/compact` 等命令；task facade 投影时必须保留，
      // 否则 replayable/legacy task restore 会把 UI 的 slashCommands 回填成空。
      slashCommands: snapshot.slashCommands ?? EMPTY_SLASH_COMMANDS,
      runtime: {
        activeTurnKind: snapshot.runtime.activeTurnKind,
        apiRetry: deps.apiRetryByTaskKey.get(taskKey(meta)) ?? null,
        contextUsage:
          contextUsageFromRuntime(snapshot.runtime.contextUsage) ??
          contextUsageFromProjection(snapshot.projection) ??
          undefined,
        pendingPermissions,
        backgroundBashJobs: backgroundTaskControls,
        // 手机 replayable 快照需要用空数组表达“用户输入队列已清空”。
        // desktop-continuous 主链路仍保持原投影形态，避免把 replayable 的集合恢复语义扩散过去。
        ...(pendingElicitations.length > 0 || options?.includeEmptyPendingElicitations
          ? { pendingElicitations }
          : {}),
        pendingCommands: deps.getPendingCommands(meta),
        // todo 的权威数据在 agent DB；历史恢复时必须随 snapshot 映射给 UI，
        // 不能只依赖 renderer 运行期收到过的 plan stream event。
        plan: sessionTodosToPlanSteps(snapshot.todos),
        goalStats: sessionGoalStatsToRuntime(snapshot.goalStats),
        goalVerifications: snapshot.runtime.goalVerifications ?? null,
        goalVerificationTimeline: snapshot.runtime.goalVerificationTimeline ?? null,
        todoGroups: sessionTodoGroupsToRuntime(snapshot.todoGroups),
      },
    };
  }

  async function getTaskSnapshot(
    params: Parameters<INibiTaskService["getTaskSnapshot"]>[0],
  ): Promise<NibiTaskSnapshot | null> {
    const startedAt = Date.now();
    const resumeStartedAt = Date.now();
    const explicitModel = params.model?.trim();
    const explicitThoughtLevel = params.thoughtLevel?.trim();
    const shouldBackfillTaskIndexResumeHints =
      params.clientMode === "web-remote-replayable" &&
      params.resumeModelPolicy !== "ui-resolved-only" &&
      (!explicitModel || !explicitThoughtLevel);
    const indexHints = shouldBackfillTaskIndexResumeHints
      ? await resolveTaskIndexResumeHints(params, "replayable_snapshot")
      : {};
    const model = explicitModel || indexHints.model;
    const thoughtLevel = explicitThoughtLevel || indexHints.thoughtLevel;
    const restored = await resumeSnapshotOrLegacy({
      taskId: params.taskId,
      workspacePath: params.workspacePath,
      workspaceIdentity: params.workspaceIdentity,
      // 手机 replayable 首屏 snapshot 会先于后续 resumeTask 读取。
      // 这里必须把 task meta 解析出的历史模型和 thoughtLevel 传进 session/resume，
      // 避免冷恢复用 workspace/draft 默认配置污染 context window 与思考强度。
      model,
      thoughtLevel,
    });
    const resumeDurationMs = Date.now() - resumeStartedAt;
    if (restored.kind === "legacy") {
      const limitStartedAt = Date.now();
      const legacySnapshot = limitTaskSnapshotMessages(restored.snapshot, params.messageLimit);
      const limitDurationMs = Date.now() - limitStartedAt;
      const indexStartedAt = Date.now();
      const indexedMeta = (await deps.taskIndexRepo.getTaskMeta(params)) ?? legacySnapshot.meta;
      const indexDurationMs = Date.now() - indexStartedAt;
      deps.logger.info(undefined, "[nibi-task-service] 历史快照读取完成", {
        clientMode: params.clientMode ?? "unknown",
        durationMs: Date.now() - startedAt,
        indexDurationMs,
        limitDurationMs,
        messageLimit: params.messageLimit ?? null,
        resumeDurationMs,
        snapshotKind: "legacy",
        stats: getTaskSnapshotMessageDiagnostics(legacySnapshot),
        taskId: params.taskId,
        workspaceIdentity: params.workspaceIdentity ?? null,
        workspacePath: params.workspacePath,
      });
      return { ...legacySnapshot, meta: indexedMeta };
    }
    const snapshot = restored.snapshot;
    const projectionStartedAt = Date.now();
    const nibiSnapshot = limitTaskSnapshotMessages(
      snapshotToNibi(snapshot, {
        includeEmptyPendingElicitations: params.clientMode === "web-remote-replayable",
      }),
      params.messageLimit,
    );
    const projectionDurationMs = Date.now() - projectionStartedAt;
    // 恢复先从 CLI 对账事实，再补模型/思考深度/正文；快照不再推导持久状态。
    const indexStartedAt = Date.now();
    const indexedMeta = await syncTaskIndexSnapshot(snapshot);
    const indexDurationMs = Date.now() - indexStartedAt;
    deps.logger.info(undefined, "[nibi-task-service] 历史快照读取完成", {
      clientMode: params.clientMode ?? "unknown",
      durationMs: Date.now() - startedAt,
      indexDurationMs,
      messageLimit: params.messageLimit ?? null,
      projectionDurationMs,
      resumeDurationMs,
      snapshotKind: "session",
      stats: getTaskSnapshotMessageDiagnostics(nibiSnapshot),
      taskId: params.taskId,
      workspaceIdentity: params.workspaceIdentity ?? null,
      workspacePath: params.workspacePath,
    });
    return { ...nibiSnapshot, meta: indexedMeta };
  }

  async function getTaskSnapshotWithEtag(
    params: Parameters<INibiTaskService["getTaskSnapshotWithEtag"]>[0],
  ): ReturnType<INibiTaskService["getTaskSnapshotWithEtag"]> {
    const startedAt = Date.now();
    const snapshot = await getTaskSnapshot(params);
    if (!snapshot) {
      deps.logger.info(undefined, "[nibi-task-service] 历史快照 ETag 读取为空", {
        clientMode: params.clientMode ?? "unknown",
        durationMs: Date.now() - startedAt,
        messageLimit: params.messageLimit ?? null,
        taskId: params.taskId,
        workspaceIdentity: params.workspaceIdentity ?? null,
        workspacePath: params.workspacePath,
      });
      return { snapshot: null };
    }
    const etagStartedAt = Date.now();
    const etag = createHash("sha256").update(JSON.stringify(snapshot)).digest("hex");
    const etagDurationMs = Date.now() - etagStartedAt;
    if (params.ifNoneMatch && params.ifNoneMatch === etag) {
      deps.logger.info(undefined, "[nibi-task-service] 历史快照 ETag 命中缓存", {
        clientMode: params.clientMode ?? "unknown",
        durationMs: Date.now() - startedAt,
        etagDurationMs,
        messageLimit: params.messageLimit ?? null,
        stats: getTaskSnapshotMessageDiagnostics(snapshot),
        taskId: params.taskId,
        workspaceIdentity: params.workspaceIdentity ?? null,
        workspacePath: params.workspacePath,
      });
      return { snapshot: null, etag, notModified: true };
    }
    deps.logger.info(undefined, "[nibi-task-service] 历史快照 ETag 生成完成", {
      clientMode: params.clientMode ?? "unknown",
      durationMs: Date.now() - startedAt,
      etagDurationMs,
      messageLimit: params.messageLimit ?? null,
      stats: getTaskSnapshotMessageDiagnostics(snapshot),
      taskId: params.taskId,
      workspaceIdentity: params.workspaceIdentity ?? null,
      workspacePath: params.workspacePath,
    });
    return { snapshot, etag };
  }

  return {
    resumeSnapshot,
    sendConfigCasCommandV4,
    switchCollaborationModeViaProtocol,
    resumeSnapshotOrLegacy,
    snapshotToMeta,
    resolveTaskIndexResumeHints,
    updateIndexedPresentation,
    syncTaskIndexSnapshot,
    updateIndexedTaskState,
    snapshotToNibi,
    getTaskSnapshot,
    getTaskSnapshotWithEtag,
  };
}
