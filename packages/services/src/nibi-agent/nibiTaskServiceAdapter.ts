import { existsSync, readFileSync } from "node:fs";
import { createServiceLogger } from "#src/logger/serviceLogger.js";
import { registerMemoryDiagnosticsProvider } from "#src/memoryDiagnostics.js";
import { V4TaskStreamSink } from "./taskStreamFromV4.js";
import { createSessionTraceId, resolveWorkspaceKey } from "@nibi/shared";
import type {
  InputId,
  NibiApiRetryStatus,
  NibiBackgroundTaskControlItem,
  NibiError,
  NibiImportableSessionCandidate,
  NibiImportSessionsResult,
  NibiSessionSettingsState,
  NibiSessionStateSnapshot,
  NibiStreamEvent,
  NibiSwitchAgentResult,
  NibiSyncTaskSessionBindingResult,
  NibiTaskCreateResult,
  NibiTaskMeta,
  NibiTaskSnapshot,
  NibiToolProjectionMemory,
  NibiWorkspaceTaskListChanged,
} from "@nibi/shared";
import { createNibiToolProjectionMemory } from "@nibi/shared";
import { Emitter, type Event } from "@nibi/rpc";
import type { INibiAgentService, NibiAgentWorkspaceTarget } from "./nibiAgent.js";
import { settingsToConfigOptions } from "./nibiConfigOptions.js";
import { claudeNativeSessionImportRepo } from "#src/session/claude-native/claudeNativeSessionImportRepo.js";
import { importClaudeNativeSessions } from "#src/session/claude-native/claudeNativeSessionImportService.js";
import { repairImportedClaudeSessionSnapshot } from "#src/session/claude-native/importedClaudeHistoryRepair.js";
import { safeParseLegacyTaskSessionFile } from "#src/session/legacyTaskSessionFile.js";
import {
  getLegacyDeletedTaskSessionSnapshotPath,
  getLegacyTaskSessionSnapshotPath,
} from "#src/paths.js";
import type {
  INibiTaskService,
  NibiTaskReadyOutcome,
  NibiTaskTerminalOutcome,
} from "#src/session/nibiTaskService.js";
import type {
  SessionMessageDeliveryResult,
  SessionMessageSendRequested,
} from "#src/session/sessionMailbox.js";
import { TaskIndexRepo } from "#src/session/taskIndexRepo.js";
import {
  createBotTopicHandlers,
  createCommandQueueController,
  createLiveToolProjectionStore,
  createSnapshotHandlers,
  createTaskDeletionHandlers,
  createTaskExecutionAndSessionOps,
  createTaskMetadataAndConfigOps,
  dispatchNibiServiceEvent,
  taskAdapterHelpers,
  type CreateNibiTaskServiceAdapterOptions,
  type TaskTarget,
  type TaskTargetStore,
  type TaskTargetWithMcpServers,
} from "./task-adapter/index.js";

const logger = createServiceLogger("nibi-task-service");
const { NIBI_AGENT_RUNTIME_PROVIDER, taskKey, toNibiDeliveryKind, workspaceKey } =
  taskAdapterHelpers;

export function createNibiTaskServiceAdapter(
  options: CreateNibiTaskServiceAdapterOptions,
): INibiTaskService & {
  disposeAll(): void;
  disposeAllAndWait(): Promise<void>;
} {
  const errorEmitter = new Emitter<NibiError>();
  const taskEmitters = new Map<string, Emitter<NibiStreamEvent>>();
  const globalTaskEmitters = new Map<string, Emitter<NibiStreamEvent>>();
  // 内核没有旧 session/subscribe 时（Rust）的读路径投影源；按 task 共享一个 v4 订阅。
  const v4TaskStreamSinks = new Map<string, V4TaskStreamSink>();
  const taskTargets = new Map<string, TaskTarget>();
  const apiRetryByTaskKey = new Map<string, NibiApiRetryStatus | null>();
  const backgroundTaskControlsByTaskKey = new Map<string, NibiBackgroundTaskControlItem[]>();
  const streamedTurnText = new Map<string, { messageId?: string; text: string }>();
  const activePromptInputIds = new Map<string, InputId>();
  const toolProjectionMemoryByTaskKey = new Map<string, NibiToolProjectionMemory>();
  const legacySnapshotTaskKeys = new Set<string>();
  const taskIndexRepo = options.taskIndexRepo ?? new TaskIndexRepo();
  const taskIndexSyncer = options.taskIndexSyncer;

  const targetStore: TaskTargetStore = {
    rememberTaskTarget(params) {
      const existing = taskTargets.get(params.taskId);
      taskTargets.set(params.taskId, {
        ...params,
        // cronAutomationId 是会话的 sticky 归属标记，供 UI 展示和任务关联使用，不参与当前
        // turn 的工具权限。resume/onDynamicTaskEvent 等入口不带值时仍需保留权威归属；明确设置
        // 或清除只能走 rememberIndexedTaskMeta。
        cronAutomationId: params.cronAutomationId ?? existing?.cronAutomationId,
      });
    },
    getTaskTarget(taskId) {
      const target = taskTargets.get(taskId);
      if (!target) {
        throw Object.assign(new Error(`NIBI session target is not loaded: ${taskId}`), {
          code: "NIBI_SESSION_TARGET_NOT_FOUND",
        });
      }
      return target;
    },
    getOptionalTaskTarget(taskId) {
      return taskTargets.get(taskId);
    },
    rememberIndexedTaskMeta(meta) {
      const existing = taskTargets.get(meta.taskId);
      // 权威归属刷新：index meta 是唯一可以设置/清除 cronAutomationId 的来源，直接以 meta 为准
      // 写入（绕过 rememberTaskTarget 的 merge-preserve），以便解绑/删除 automation 后能真正清空。
      taskTargets.set(meta.taskId, {
        ...existing,
        taskId: meta.taskId,
        workspacePath: meta.workspacePath,
        workspaceIdentity: meta.workspaceIdentity,
        cronAutomationId: meta.cronAutomationId,
      });
      return meta;
    },
    deleteMatchedWorkspaceTarget(params) {
      const existingTarget = taskTargets.get(params.taskId);
      if (existingTarget && resolveWorkspaceKey(existingTarget) === resolveWorkspaceKey(params)) {
        taskTargets.delete(params.taskId);
      }
    },
    deleteWorkspaceTargets(workspaceKeyValue) {
      for (const [taskId, tracked] of taskTargets) {
        if (workspaceKey(tracked) === workspaceKeyValue) taskTargets.delete(taskId);
      }
    },
    clear() {
      taskTargets.clear();
    },
  };

  const liveTools = createLiveToolProjectionStore({ logger });

  // 之前 adapter 自带 notifySyncerSession 时把 syncer 视为可选；现在 syncer 是构造必填项，
  // 简化为直接调用，避免每个 callsite 都做空判断。
  function notifySyncerSession(target: TaskTarget): void {
    taskIndexSyncer.ensureSessionSubscription({
      workspacePath: target.workspacePath,
      workspaceIdentity: target.workspaceIdentity,
      sessionId: target.taskId,
    });
  }

  function unsupported(name: string): never {
    throw Object.assign(
      new Error(`NIBI task service adapter does not support INibiTaskService.${name} yet.`),
      { code: "NIBI_AGENT_UNSUPPORTED_LEGACY_TASK_METHOD" },
    );
  }

  function getToolProjectionMemory(params: TaskTarget): NibiToolProjectionMemory {
    const key = taskKey(params);
    let memory = toolProjectionMemoryByTaskKey.get(key);
    if (!memory) {
      memory = createNibiToolProjectionMemory();
      toolProjectionMemoryByTaskKey.set(key, memory);
    }
    return memory;
  }

  function clearStreamingToolInputCache(params: TaskTarget): void {
    toolProjectionMemoryByTaskKey.get(taskKey(params))?.streamingToolInputById?.clear();
  }

  function getSelfPruningTaskEmitter<T>(map: Map<string, Emitter<T>>, key: string): Emitter<T> {
    const existing = map.get(key);
    if (existing) {
      return existing;
    }
    const created: Emitter<T> = new Emitter<T>({
      onDidRemoveLastListener: () => {
        if (map.get(key) !== created) return;
        map.delete(key);
        created.dispose();
      },
    });
    map.set(key, created);
    return created;
  }

  function clearTaskTransientCaches(params: TaskTarget): void {
    const key = taskKey(params);
    apiRetryByTaskKey.delete(key);
    backgroundTaskControlsByTaskKey.delete(key);
    toolProjectionMemoryByTaskKey.delete(key);
    liveTools.clear(params);
    activePromptInputIds.delete(key);
    const turnKeyPrefix = `${resolveWorkspaceKey(params)}:${params.taskId}:`;
    for (const candidateTurnKey of Array.from(streamedTurnText.keys())) {
      if (candidateTurnKey.startsWith(turnKeyPrefix)) {
        streamedTurnText.delete(candidateTurnKey);
      }
    }
  }

  function emitTaskEvent(params: TaskTarget, event: NibiStreamEvent): void {
    taskEmitters.get(taskKey(params))?.fire(event);
    globalTaskEmitters.get(params.taskId)?.fire(event);
  }

  // 委托到 syncer，让 archive/rename/pin/delete 等 task 元数据变更和
  // desktop-continuous 路径（turn.completed 等）走同一条广播通道。
  // 设计修正：reason 必填，发射点必须声明变更类别。
  function emitWorkspaceTaskListChanged(
    params: { workspacePath: string; workspaceIdentity?: string; taskId?: string },
    taskMeta: NibiTaskMeta | undefined,
    reason: NibiWorkspaceTaskListChanged["reason"],
  ): void {
    taskIndexSyncer.emitWorkspaceTaskListChanged(params, taskMeta, reason);
  }

  function emitWorkspaceConfig(
    params: NibiAgentWorkspaceTarget,
    settings: NibiSessionSettingsState,
  ): void {
    // Bugfix: workspace emitter 已上提到 syncer，adapter 通过 syncer 获取共享 emitter，
    // 保证 task adapter 路径和 desktop-continuous 路径走同一份订阅，UI 不会漏事件。
    taskIndexSyncer.getWorkspaceEmitter(params).fire({
      type: "workspace_config_options_update",
      workspacePath: params.workspacePath,
      workspaceIdentity: params.workspaceIdentity,
      configOptions: settingsToConfigOptions(settings),
    });
  }

  function updateTaskApiRetryFromStreamEvent(params: TaskTarget, event: NibiStreamEvent): void {
    const key = taskKey(params);
    if (event.type === "session_info_update" && event.apiRetry !== undefined) {
      apiRetryByTaskKey.set(key, event.apiRetry ?? null);
      return;
    }
    if (event.type === "task_complete" || event.type === "task_error") {
      apiRetryByTaskKey.set(key, null);
    }
  }

  let commandQueue!: ReturnType<typeof createCommandQueueController>;
  let snapshotHandlers!: ReturnType<typeof createSnapshotHandlers>;

  async function readLegacyTaskSnapshot(params: TaskTarget): Promise<NibiTaskSnapshot | null> {
    const paths = [
      getLegacyTaskSessionSnapshotPath(
        params.workspacePath,
        params.taskId,
        params.workspaceIdentity,
      ),
      getLegacyDeletedTaskSessionSnapshotPath(
        params.workspacePath,
        params.taskId,
        params.workspaceIdentity,
      ),
    ];
    const snapshotPath = paths.find((path) => existsSync(path));
    if (!snapshotPath) {
      return null;
    }

    try {
      const rawSnapshot = JSON.parse(readFileSync(snapshotPath, "utf-8")) as unknown;
      const parsed = safeParseLegacyTaskSessionFile(rawSnapshot);
      if (!parsed.success) {
        logger.warn(
          undefined,
          `读取 legacy task snapshot 非法 taskId=${params.taskId}`,
          parsed.error.flatten(),
        );
        return null;
      }

      const legacyFile = parsed.data;
      const indexedMeta = await taskIndexRepo.getTaskMeta(params).catch(() => null);
      const legacyMeta: NibiTaskMeta = {
        ...legacyFile.meta,
        // Bugfix: 旧 ACP task 只落在 ~/.nibi/v2/sessions/*.json，没有写入
        // nibi-cli 的 sqlite session 表。新协议 resume 会把 taskId 当 sessionId
        // 直接报 Session not found；这里按旧快照恢复只读历史内容，并用 task index
        // 补齐用户改名、归档状态和终态 status，避免把旧 task 误当成可订阅的新 session。
        taskId: params.taskId,
        workspacePath: params.workspacePath,
        workspaceIdentity: params.workspaceIdentity ?? legacyFile.meta.workspaceIdentity,
        title: indexedMeta?.title ?? legacyFile.meta.title,
        updatedAt: indexedMeta?.updatedAt ?? legacyFile.meta.updatedAt,
        mode: legacyFile.meta.mode ?? indexedMeta?.mode ?? "default",
        provider: legacyFile.meta.provider ?? indexedMeta?.provider ?? NIBI_AGENT_RUNTIME_PROVIDER,
        status: legacyFile.meta.status ?? indexedMeta?.status ?? "completed",
        lastError: legacyFile.meta.lastError ?? indexedMeta?.lastError,
      };
      const snapshot: NibiTaskSnapshot = {
        ...legacyFile,
        meta: {
          ...legacyMeta,
          ...(indexedMeta ? { title: indexedMeta.title, unreadAt: indexedMeta.unreadAt } : {}),
        },
        runtime: {
          apiRetry: apiRetryByTaskKey.get(taskKey(params)) ?? null,
          pendingCommands: commandQueue.getPendingCommands(params),
        },
      };
      legacySnapshotTaskKeys.add(taskKey(params));
      targetStore.rememberIndexedTaskMeta(snapshot.meta);
      return snapshot;
    } catch (error) {
      logger.warn(undefined, `读取 legacy task snapshot 失败 taskId=${params.taskId}`, error);
      return null;
    }
  }

  async function repairEmptyImportedClaudeSnapshot(
    params: TaskTargetWithMcpServers,
    snapshot: NibiSessionStateSnapshot,
  ): Promise<NibiSessionStateSnapshot> {
    const repaired = await repairImportedClaudeSessionSnapshot({
      snapshot,
      target: params,
      createSession: (input) => options.nibiAgentService.createSession(input),
      onRepair: (history) => {
        logger.warn(
          undefined,
          `Claude 导入 protocol session 历史异常，按 ${history.source} 回填 taskId=${params.taskId}`,
        );
      },
    });
    if (!repaired) {
      return snapshot;
    }
    const meta = await snapshotHandlers.syncTaskIndexSnapshot(repaired);
    await snapshotHandlers.updateIndexedPresentation({ ...meta, migrationSource: "claudeCode" });
    return repaired;
  }

  snapshotHandlers = createSnapshotHandlers({
    options,
    nibiAgentService: options.nibiAgentService,
    taskIndexRepo,
    taskIndexSyncer,
    logger,
    targetStore,
    recovery: { readLegacyTaskSnapshot, repairEmptyImportedClaudeSnapshot },
    apiRetryByTaskKey,
    backgroundTaskControlsByTaskKey,
    getPendingCommands: (params) => commandQueue.getPendingCommands(params),
    mergeLiveToolProjectionIntoSnapshotMessages: liveTools.mergeIntoSnapshotMessages,
  });

  const executionOps = createTaskExecutionAndSessionOps({
    options,
    nibiAgentService: options.nibiAgentService,
    taskIndexSyncer,
    logger,
    targetStore,
    v4TaskStreamSinks,
    backgroundTaskControlsByTaskKey,
    toolProjectionMemoryByTaskKey,
    apiRetryByTaskKey,
    streamedTurnText,
    activePromptInputIds,
    legacySnapshotTaskKeys,
    clearLiveToolProjection: liveTools.clear,
    deleteWorkspaceLiveToolProjectionPrefix: liveTools.deleteWorkspacePrefix,
    clearStreamingToolInputCache,
    deleteWorkspaceRuntimeCommandsPrefix: (keyPrefix) =>
      commandQueue.deleteWorkspacePrefix(keyPrefix),
    notifySyncerSession,
    emitTaskEvent,
    emitWorkspaceConfig,
    emitWorkspaceTaskListChanged,
    syncTaskIndexSnapshot: snapshotHandlers.syncTaskIndexSnapshot,
    updateIndexedPresentation: snapshotHandlers.updateIndexedPresentation,
    resolveTaskIndexResumeHints: snapshotHandlers.resolveTaskIndexResumeHints,
    resumeSnapshotOrLegacy: snapshotHandlers.resumeSnapshotOrLegacy,
  });

  commandQueue = createCommandQueueController({
    logger,
    activePromptInputIds,
    emitTaskEvent,
    sendPromptToAgent: executionOps.sendPromptToAgent,
  });

  // 内存诊断计数器（docs/monitoring/memory-diagnostics-log.md）：对应审计里 deleteTask
  // 不清理的 per-task 表，只读 size。
  const memoryDiagnostics = registerMemoryDiagnosticsProvider("task", () => ({
    runtimeCommands: commandQueue.getSize(),
    toolMemoryTasks: toolProjectionMemoryByTaskKey.size,
    taskEmitters: taskEmitters.size,
  }));

  function clearDeletedTaskState(params: TaskTarget): void {
    clearTaskTransientCaches(params);
    const key = taskKey(params);
    commandQueue.deleteTask(params);
    legacySnapshotTaskKeys.delete(key);
    targetStore.deleteMatchedWorkspaceTarget(params);
    const idleSink = v4TaskStreamSinks.get(key);
    if (idleSink && idleSink.listenerCount === 0) {
      v4TaskStreamSinks.delete(key);
      idleSink.dispose();
    }
  }

  const botTopics = createBotTopicHandlers({
    nibiAgentService: options.nibiAgentService,
    targetStore,
  });

  const deletionOps = createTaskDeletionHandlers({
    nibiAgentService: options.nibiAgentService,
    taskIndexRepo,
    taskIndexSyncer,
    managedWorktreeCleanup: options.managedWorktreeCleanup,
    logger,
    clearDeletedTaskState,
    emitWorkspaceTaskListChanged,
  });

  const metadataOps = createTaskMetadataAndConfigOps({
    nibiAgentService: options.nibiAgentService,
    taskIndexRepo,
    taskIndexSyncer,
    logger,
    targetStore,
    unsupported,
    clearTaskTransientCaches,
    getTaskSnapshot: snapshotHandlers.getTaskSnapshot,
    resumeSnapshot: snapshotHandlers.resumeSnapshot,
    sendConfigCasCommandV4: snapshotHandlers.sendConfigCasCommandV4,
    switchCollaborationModeViaProtocol: snapshotHandlers.switchCollaborationModeViaProtocol,
    syncTaskIndexSnapshot: snapshotHandlers.syncTaskIndexSnapshot,
    updateIndexedTaskState: snapshotHandlers.updateIndexedTaskState,
    emitWorkspaceTaskListChanged,
  });

  /** 每 task 一个 v4 读路径投影；只有 legacy 订阅不可用时才真正建立 v4 订阅。 */
  function getV4TaskStreamSink(target: TaskTarget): V4TaskStreamSink {
    const key = taskKey(target);
    let sink = v4TaskStreamSinks.get(key);
    if (!sink) {
      sink = new V4TaskStreamSink({
        agent: options.nibiAgentService,
        target: {
          workspacePath: target.workspacePath,
          workspaceIdentity: target.workspaceIdentity,
          sessionId: target.taskId,
        },
        // 双投：listener 供 onDynamicTaskEvent（bot 主路径，带 workspace 身份）；
        // 全局 emitter 供 onDynamicStreamEvent（bot 的 fallback 分支、Host 间镜像）。
        publishGlobal: (event) => globalTaskEmitters.get(target.taskId)?.fire(event),
        warn: (message, error) => logger.warn(undefined, message, error),
      });
      v4TaskStreamSinks.set(key, sink);
    }
    return sink;
  }

  let disposed = false;

  const taskIndexTerminalDisposable = taskIndexSyncer.onSessionTerminalEvent((event) => {
    queueMicrotask(() => {
      if (!disposed) commandQueue.handleTaskIndexTerminalEvent(event);
    });
  });

  const taskIndexReadyDisposable = taskIndexSyncer.onSessionReadyEvent((event) => {
    queueMicrotask(() => {
      if (!disposed) commandQueue.handleTaskIndexReadyEvent(event);
    });
  });

  function disposeLocalTaskState(): void {
    taskIndexTerminalDisposable.dispose();
    taskIndexReadyDisposable.dispose();
    taskIndexRepo.close();
    for (const sink of v4TaskStreamSinks.values()) sink.dispose();
    v4TaskStreamSinks.clear();
    for (const emitter of taskEmitters.values()) emitter.dispose();
    for (const emitter of globalTaskEmitters.values()) emitter.dispose();
    errorEmitter.dispose();
    taskEmitters.clear();
    globalTaskEmitters.clear();
    targetStore.clear();
    commandQueue.clearAll();
    apiRetryByTaskKey.clear();
    backgroundTaskControlsByTaskKey.clear();
    streamedTurnText.clear();
    activePromptInputIds.clear();
    toolProjectionMemoryByTaskKey.clear();
    liveTools.clearAll();
    legacySnapshotTaskKeys.clear();
  }

  async function disposeNibiAgentServiceAndWait(): Promise<void> {
    const agentService = options.nibiAgentService as INibiAgentService & {
      disposeAllAndWait?: () => Promise<void>;
    };
    if (agentService.disposeAllAndWait) {
      await agentService.disposeAllAndWait();
      return;
    }
    agentService.disposeAll();
  }

  return {
    async initialize(params) {
      const result = await options.nibiAgentService.initialize(params);
      return {
        available: result.available,
        version: result.protocolName
          ? `${result.protocolName}/${result.protocolVersion ?? 1}`
          : undefined,
      };
    },
    releaseWorkspacePreparation: executionOps.releaseWorkspacePreparation,
    async checkCodexConnectivity() {
      return { target: "nibi-agent", reachable: true };
    },
    createTask: executionOps.createTask,
    readBotTopicSummaries: botTopics.readBotTopicSummaries,
    invalidateBotTopicInputs: botTopics.invalidateBotTopicInputs,
    readBotTopicExecution: botTopics.readBotTopicExecution,
    stopBotTopicExecution: botTopics.stopBotTopicExecution,
    getBotGroupTaskBlockReason: botTopics.getBotGroupTaskBlockReason,
    cancelBotGroupInput: botTopics.cancelBotGroupInput,
    submitBotGroupInput: botTopics.submitBotGroupInput,
    sendPrompt: executionOps.sendPrompt,
    async deliverSessionMessage(
      _request: SessionMessageSendRequested,
    ): Promise<SessionMessageDeliveryResult> {
      unsupported("deliverSessionMessage");
    },
    async sendSessionMessageDeliveryResult(): Promise<void> {
      unsupported("sendSessionMessageDeliveryResult");
    },
    enqueueTaskCommand: commandQueue.enqueueTaskCommand,
    promoteTaskCommand: commandQueue.promoteTaskCommand,
    cancelTaskCommand: commandQueue.cancelTaskCommand,
    stopGeneration: executionOps.stopGeneration,
    compactSession: executionOps.compactSession,
    goalSession: executionOps.goalSession,
    respondPermission: executionOps.respondPermission,
    respondElicitation: executionOps.respondElicitation,
    resumeTask: executionOps.resumeTask,
    listTasks: metadataOps.listTasks,
    listPinnedTaskIds: metadataOps.listPinnedTaskIds,
    listPinnedTasks: metadataOps.listPinnedTasks,
    listDeletedTaskIds: metadataOps.listDeletedTaskIds,
    listActiveTaskIds: metadataOps.listActiveTaskIds,
    listTaskList: metadataOps.listTaskList,
    listArchivedTasks: metadataOps.listArchivedTasks,
    getTaskSnapshot: snapshotHandlers.getTaskSnapshot,
    getTaskSnapshotWithEtag: snapshotHandlers.getTaskSnapshotWithEtag,
    async getTaskSnapshotBody() {
      return null;
    },
    async getTaskSnapshotRef() {
      return null;
    },
    async getTaskSnapshotToolCallsSlice() {
      return null;
    },
    getTaskMeta: metadataOps.getTaskMeta,
    getTaskConfigOptions: metadataOps.getTaskConfigOptions,
    getTaskModelSelection: metadataOps.getTaskModelSelection,
    setAssistantMessageFeedback: metadataOps.setAssistantMessageFeedback,
    async syncTaskSessionBinding(): Promise<NibiSyncTaskSessionBindingResult> {
      unsupported("syncTaskSessionBinding");
    },
    async switchAgent(): Promise<NibiSwitchAgentResult> {
      unsupported("switchAgent");
    },
    async scanImportableClaudeSessions(params: {
      workspacePath?: string;
      workspaceIdentity?: string;
      modifiedSince?: number;
      limit?: number;
    }): Promise<NibiImportableSessionCandidate[]> {
      // legacy ACP 下线后 scanImportableClaudeSessions 被留成空桩，迁移向导扫不到 ~/.claude/projects。
      // workspaceIdentity 仅影响导入落盘目录，扫描仍按 jsonl 内 cwd 与可选 workspacePath 过滤。
      void params.workspaceIdentity;
      return claudeNativeSessionImportRepo.scanImportableSessions({
        workspacePath: params.workspacePath,
        modifiedSince: params.modifiedSince,
        limit: params.limit,
      });
    },
    async importClaudeSessions(params: {
      workspacePath?: string;
      workspaceIdentity?: string;
      sessionIds: string[];
    }): Promise<NibiImportSessionsResult> {
      return importClaudeNativeSessions({
        taskIndexRepo,
        workspacePath: params.workspacePath,
        workspaceIdentity: params.workspaceIdentity,
        sessionIds: params.sessionIds,
        createImportedSession: async (source) => {
          const targetWorkspaceIdentity = params.workspacePath
            ? params.workspaceIdentity
            : undefined;
          const snapshot = await options.nibiAgentService.createSession({
            workspacePath: source.workspacePath,
            workspaceIdentity: targetWorkspaceIdentity,
            // 显式重新导入产生新 CLI 会话，不能用来源 hash 覆盖已删除或已继续对话的记录。
            sessionTraceId: createSessionTraceId(),
            persistence: "immediate",
            importedHistory: {
              source: "claudeCode",
              title: source.title,
              createdAt: source.createdAt,
              updatedAt: source.updatedAt,
              messages: source.messages.map((message) => ({
                role: message.role,
                content: message.content,
                timestamp: message.timestamp,
              })),
            },
          });
          const meta = await snapshotHandlers.syncTaskIndexSnapshot(snapshot);
          // 导入后的任务必须是真实 Nibi session，setModel/sendPrompt 才能继续命中 runtime。
          // 同时保留 migrationSource，避免任务列表把 Claude Code 迁移历史当成本地新会话。
          return snapshotHandlers.updateIndexedPresentation({
            ...meta,
            migrationSource: "claudeCode",
          });
        },
        onTaskImported: (meta) => {
          targetStore.rememberIndexedTaskMeta(meta);
          emitWorkspaceTaskListChanged(
            {
              workspacePath: meta.workspacePath,
              workspaceIdentity: meta.workspaceIdentity,
              taskId: meta.taskId,
            },
            meta,
            // 导入沿用 task_meta_changed 旧语义。
            "task_meta_changed",
          );
        },
      });
    },
    setMode: metadataOps.setMode,
    setConfigOption: metadataOps.setConfigOption,
    setModel: metadataOps.setModel,
    setAutomationSessionConfig: metadataOps.setAutomationSessionConfig,
    getWorkspaceProviderConfigFile: metadataOps.getWorkspaceProviderConfigFile,
    getTaskNativeSessionLogFile: metadataOps.getTaskNativeSessionLogFile,
    getModelTrajectory: metadataOps.getModelTrajectory,
    getTaskTokenUsage: metadataOps.getTaskTokenUsage,
    getTaskSessionFilePath: metadataOps.getTaskSessionFilePath,
    restartWorkspaceProcess: metadataOps.restartWorkspaceProcess,
    deleteTask: deletionOps.deleteTask,
    deleteArchivedTask: deletionOps.deleteArchivedTask,
    deleteArchivedTasks: deletionOps.deleteArchivedTasks,
    previewArchivedTaskDeletion: deletionOps.previewArchivedTaskDeletion,
    permanentlyDeleteArchivedTask: deletionOps.permanentlyDeleteArchivedTask,
    renameTask: metadataOps.renameTask,
    setTaskPinned: metadataOps.setTaskPinned,
    setTaskUnread: metadataOps.setTaskUnread,
    archiveTask: metadataOps.archiveTask,
    unarchiveTask: metadataOps.unarchiveTask,
    async branchTaskFromPrompt(): Promise<NibiTaskCreateResult> {
      unsupported("branchTaskFromPrompt");
    },
    onDynamicStreamEvent(taskId: string): Event<NibiStreamEvent> {
      return (listener) => getSelfPruningTaskEmitter(globalTaskEmitters, taskId).event(listener);
    },
    onDynamicTaskTerminalOutcome(taskId: string): Event<NibiTaskTerminalOutcome> {
      // 合并迁移：V4 syncer 只暴露归一化后的终态 kind，不再携带旧协议 event payload。
      // automation 只需要稳定收口运行结果，因此 completed/failed 在此映射为公开 outcome。
      return (listener) =>
        taskIndexSyncer.onSessionTerminalEvent((terminal) => {
          if (terminal.target.sessionId !== taskId) {
            return;
          }
          const target = {
            taskId,
            workspacePath: terminal.target.workspacePath,
            workspaceIdentity: terminal.target.workspaceIdentity,
          };
          const inputId = activePromptInputIds.get(taskKey(target));
          listener({
            taskId,
            ...(inputId ? { inputId } : {}),
            outcome: terminal.kind === "turn.failed" ? "failed" : "succeeded",
          });
        });
    },
    onDynamicTaskReady(taskId: string): Event<NibiTaskReadyOutcome> {
      return (listener) =>
        taskIndexSyncer.onSessionReadyEvent((ready) => {
          if (ready.target.sessionId !== taskId) {
            return;
          }
          listener({ taskId, reason: ready.reason });
        });
    },
    onDynamicTaskEvent(params): Event<NibiStreamEvent> {
      const target = {
        taskId: params.taskId,
        workspacePath: params.workspacePath,
        workspaceIdentity: params.workspaceIdentity,
      };
      targetStore.rememberTaskTarget(target);
      return (listener) => {
        const localDisposable = getSelfPruningTaskEmitter(taskEmitters, taskKey(target)).event(
          listener,
        );
        if (legacySnapshotTaskKeys.has(taskKey(target))) {
          // Bugfix: legacy ACP task 没有 nibi-cli sqlite session，恢复后只能作为只读历史。
          // 若继续向 NIBI Protocol 建 desktop-continuous/replayable 订阅，会反复触发
          // Session is not active 并刷爆日志；本地 emitter 已足够承接 rename/archive 等元数据事件。
          return localDisposable;
        }
        // M5 ③-2 复核（2026-07-06）：这里仍是 services/ 内旧 session/subscribe 词表的
        // 最后消费点（replayable/bots 的 stream 投影源）。写路径（send/stop/交互回执）
        // 本波已收敛 v4 命令；读路径消费方是 bots handleStreamEvent（10 种事件词表）与
        // host 镜像 taskRealtimePort（词表同为 NibiStreamEvent），二者换 v4 帧 = relay
        // 协议 + 手机 store + bots 投影整波重做（且 ui/store 本波由并行 agent 主修，避让）。
        // 死期改判 = replayable 读路径 v4 store 波次（波次 3），与 host/index.ts 镜像、
        // mapStateUpdated/mapServiceEvent、agentService.onDynamicSessionEvent 同批摘除。
        // Rust 内核没有旧 `session/subscribe`：同一个 sink 换成 v4 conversation 帧投影，
        // 只在 -32601 回调时 activate（Node 成功订阅时它永不启动，不会双流）。
        const v4Sink = getV4TaskStreamSink(target);
        const v4Disposable = v4Sink.addListener(listener);
        const upstreamDisposable = options.nibiAgentService.onDynamicSessionEvent({
          workspacePath: params.workspacePath,
          workspaceIdentity: params.workspaceIdentity,
          sessionId: params.taskId,
          deliveryKind: toNibiDeliveryKind(params.deliveryKind),
          includeSnapshot: params.deliveryKind === "replayable",
          onLegacyStreamUnavailable: () => v4Sink.activate(),
        })((event) =>
          dispatchNibiServiceEvent({
            params: target,
            event,
            logger,
            activePromptInputIds,
            streamedTurnText,
            backgroundTaskControlsByTaskKey,
            syncTaskIndexSnapshot: snapshotHandlers.syncTaskIndexSnapshot,
            getToolProjectionMemory,
            hasActiveTaskApiRetry: (task) => apiRetryByTaskKey.get(taskKey(task)) != null,
            rememberLiveToolProjection: liveTools.remember,
            updateTaskApiRetryFromStreamEvent,
            emitTaskEvent,
            emitWorkspaceConfig,
            completeRuntimeCommandForTerminalEvent:
              commandQueue.completeRuntimeCommandForTerminalEvent,
          }),
        );
        return {
          dispose() {
            upstreamDisposable.dispose();
            v4Disposable();
            if (v4Sink.listenerCount === 0) {
              v4TaskStreamSinks.delete(taskKey(target));
              v4Sink.dispose();
            }
            localDisposable.dispose();
          },
        };
      };
    },
    onDynamicWorkspaceEvent(workspace) {
      return taskIndexSyncer.onDynamicWorkspaceEvent(workspace);
    },
    onError: errorEmitter.event,
    disposeAll(): void {
      if (disposed) {
        return;
      }
      disposed = true;
      memoryDiagnostics.dispose();
      // syncer 持有 agentService 的 v4 帧订阅（sessions-index/workspace-config），
      // 必须在 agentService.disposeAll 前释放，否则 emitter dispose 时仍会回调到已失效的 syncer。
      // workspaceEmitters 已下沉到 syncer，由 syncer.disposeAll 统一回收。
      taskIndexSyncer.disposeAll();
      botTopics.disposeConnections();
      options.nibiAgentService.disposeAll();
      disposeLocalTaskState();
    },
    async disposeAllAndWait(): Promise<void> {
      if (disposed) {
        return;
      }
      disposed = true;
      // app 退出必须先断开 task index syncer 的订阅，再等待 agent 进程树完成清理；
      // 否则 host 退出时会把 nibi-cli 的 SIGKILL 兜底 timer 一起带走。
      taskIndexSyncer.disposeAll();
      await botTopics.disposeConnectionsAndWait();
      await disposeNibiAgentServiceAndWait();
      disposeLocalTaskState();
    },
  };
}
