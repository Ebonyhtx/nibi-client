import type { INibiAgentService } from "#src/nibi-agent/nibiAgent.js";
import type { NibiTaskIndexSyncer } from "#src/nibi-agent/nibiTaskIndexSyncer.js";
import {
  assertV4CommandAckOk,
  createHostCommandEnvelope,
} from "#src/nibi-agent/nibiV4HostCommand.js";
import type { V4TaskStreamSink } from "#src/nibi-agent/taskStreamFromV4.js";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import {
  createSessionTraceId,
  resolveWorkspaceKey,
  type InputId,
  type NibiApiRetryStatus,
  type NibiAutomationBotDeliveryTarget,
  type NibiBackgroundTaskControlItem,
  type NibiBackgroundTurnAttribution,
  type NibiPromptAttachment,
  type NibiSessionSettingsState,
  type NibiSessionStateSnapshot,
  type NibiStreamEvent,
  type NibiTaskClientMode,
  type NibiTaskCreateResult,
  type NibiTaskMeta,
  type NibiTaskSnapshot,
  type NibiToolProjectionMemory,
  type NibiWorkspaceTaskListChanged,
  type TraceId,
} from "@nibi/shared";
import type { CommandPayloadMap } from "@nibi/shared/nibi-protocol-v4";
import {
  parseProjectionModelPickerValue,
  toNibiTaskMode,
  userInputResponseToElicitationStreamEvent,
} from "@nibi/shared/nibi-session-projection";
import {
  EMPTY_SLASH_COMMANDS,
  normalizeWorkspaceParams,
  resolveProductMcpServers,
  resolvePromptToolDenylist,
  taskKey,
  turnAttributionOf,
  workspaceKey,
  type CreateNibiTaskServiceAdapterOptions,
  type ServiceLogger,
  type TaskTarget,
  type TaskTargetStore,
  type TaskTargetWithMcpServers,
} from "./types.js";

export function createTaskExecutionAndSessionOps(deps: {
  options: Pick<
    CreateNibiTaskServiceAdapterOptions,
    "cuaProductMcpServerResolver" | "cloudProjectMcpServerResolver"
  >;
  nibiAgentService: INibiAgentService;
  taskIndexSyncer: NibiTaskIndexSyncer;
  logger: ServiceLogger;
  targetStore: TaskTargetStore;
  v4TaskStreamSinks: Map<string, V4TaskStreamSink>;
  backgroundTaskControlsByTaskKey: Map<string, NibiBackgroundTaskControlItem[]>;
  toolProjectionMemoryByTaskKey: Map<string, NibiToolProjectionMemory>;
  apiRetryByTaskKey: Map<string, NibiApiRetryStatus | null>;
  streamedTurnText: Map<string, { messageId?: string; text: string }>;
  activePromptInputIds: Map<string, InputId>;
  legacySnapshotTaskKeys: Set<string>;
  clearLiveToolProjection: (params: TaskTarget) => void;
  deleteWorkspaceLiveToolProjectionPrefix: (keyPrefix: string) => void;
  clearStreamingToolInputCache: (params: TaskTarget) => void;
  deleteWorkspaceRuntimeCommandsPrefix: (keyPrefix: string) => void;
  notifySyncerSession: (target: TaskTarget) => void;
  emitTaskEvent: (params: TaskTarget, event: NibiStreamEvent) => void;
  emitWorkspaceConfig: (
    params: { workspacePath: string; workspaceIdentity?: string },
    settings: NibiSessionSettingsState,
  ) => void;
  emitWorkspaceTaskListChanged: (
    params: { workspacePath: string; workspaceIdentity?: string; taskId?: string },
    taskMeta: NibiTaskMeta | undefined,
    reason: NibiWorkspaceTaskListChanged["reason"],
  ) => void;
  syncTaskIndexSnapshot: (
    snapshot: NibiSessionStateSnapshot,
    broadcastReason?: NibiWorkspaceTaskListChanged["reason"] | null,
  ) => Promise<NibiTaskMeta>;
  updateIndexedPresentation: (meta: NibiTaskMeta) => Promise<NibiTaskMeta>;
  resolveTaskIndexResumeHints: (
    params: TaskTarget,
    reason: "replayable_snapshot" | "resume_task",
  ) => Promise<{ model?: string; thoughtLevel?: string }>;
  resumeSnapshotOrLegacy: (
    params: TaskTargetWithMcpServers,
  ) => Promise<
    | { kind: "session"; snapshot: NibiSessionStateSnapshot }
    | { kind: "legacy"; snapshot: NibiTaskSnapshot }
  >;
}) {
  async function sendPromptToAgent(
    target: TaskTarget,
    params: {
      traceId: TraceId;
      queryId?: string;
      messageId?: string;
      content: string;
      attachments?: NibiPromptAttachment[];
      toolDenylist?: string[];
      botDeliveryTarget?: NibiAutomationBotDeliveryTarget;
      clientId?: string;
      clientMode?: NibiTaskClientMode;
      logReason?: string;
      modelSelection?: CommandPayloadMap["sendText"]["modelSelection"];
      modelExecution?: CommandPayloadMap["sendText"]["modelExecution"];
    } & NibiBackgroundTurnAttribution,
  ): Promise<void> {
    const startedAt = Date.now();
    deps.notifySyncerSession(target);
    // live tool projection 只用于当前运行的终态收口。
    // 新输入开始时必须清掉上一轮 live-only 子工具，避免后续 snapshot 把旧工具补到新回复尾部。
    deps.clearLiveToolProjection(target);
    deps.clearStreamingToolInputCache(target);
    // Nibi task wrapper 的字段仍叫 traceId，但这里语义已经是单次输入 inputId。
    // 先记录 inputId，后续 Nibi session 事件回投 Nibi Agent 时才能让 UI 终态按输入轮次收口。
    deps.activePromptInputIds.set(taskKey(target), params.traceId);
    deps.logger.info(params.traceId, "Nibi task facade sendPrompt 开始", {
      attachmentCount: params.attachments?.length ?? 0,
      queryId: params.queryId ?? null,
      reason: params.logReason ?? "direct",
      taskId: target.taskId,
      textLength: params.content.length,
      workspaceIdentity: target.workspaceIdentity ?? null,
      workspaceKey: resolveWorkspaceKey(target),
      workspacePath: target.workspacePath,
    });
    try {
      const promptToolDenylist = resolvePromptToolDenylist(params);
      if (params.attachments?.length) {
        // 遗留（附件命令面）：v4 sendText 的 attachments 是 attachmentRef 引用模型，
        // 上传/寄存命令面尚未建模（CLI 侧 fork-edit-retry.ts 同款裁决“附件命令面后续”）。
        // 带附件输入保留旧 session/send，避免手机 replayable 图片/文件输入回归；
        // 过渡归宿 = v4 附件命令面（届时由 v4 sendText 承接）。
        await deps.nibiAgentService.sendPrompt({
          workspacePath: target.workspacePath,
          workspaceIdentity: target.workspaceIdentity,
          ...(target.remoteSessionId ? { remoteSessionId: target.remoteSessionId } : {}),
          sessionId: target.taskId,
          inputId: params.traceId,
          queryId: params.queryId,
          messageId: params.messageId,
          content: params.content,
          attachments: params.attachments.map((attachment) => ({
            ...attachment,
          })),
          // 附件回退只改变载荷传输，不得丢掉本次已解析的模型或执行范围。
          modelSelection: params.modelSelection,
          modelExecution: params.modelExecution,
          ...turnAttributionOf(params),
          toolDenylist: promptToolDenylist,
          botDeliveryTarget: params.botDeliveryTarget,
          ...(params.clientMode ? { clientMode: params.clientMode } : {}),
        });
      } else {
        // send 主路径收敛 v4 sendText。幂等键 inputId→commandId 对齐：
        // CLI 侧以 commandId 为 inputId 起 turn，终态事件 inputId 才能与 host command
        // queue 的 traceId 对账（completeRuntimeCommandByInputId 语义不变）。
        // heldQueueDisposition=keepQueueAndSend：旧 session/send 没有 held choice 闸门，
        // replayable 无人机交互路径按“立即发送、不动队列”等价老语义。
        const ack = await deps.nibiAgentService.sendConversationCommandV4({
          workspacePath: target.workspacePath,
          workspaceIdentity: target.workspaceIdentity,
          ...(target.remoteSessionId ? { remoteSessionId: target.remoteSessionId } : {}),
          ...(params.clientMode ? { clientMode: params.clientMode } : {}),
          envelope: createHostCommandEnvelope({
            type: "sendText",
            payload: {
              text: params.content,
              heldQueueDisposition: "keepQueueAndSend",
              ...(params.modelSelection ? { modelSelection: params.modelSelection } : {}),
              ...(params.modelExecution ? { modelExecution: params.modelExecution } : {}),
              ...turnAttributionOf(params),
              ...(params.botDeliveryTarget ? { botDeliveryTarget: params.botDeliveryTarget } : {}),
              ...(promptToolDenylist ? { toolDisallowlist: promptToolDenylist } : {}),
            },
            sessionId: target.taskId,
            commandId: params.traceId,
            clientId: params.clientId,
          }),
        });
        assertV4CommandAckOk("sendText", ack, `session=${target.taskId}`);
      }
      deps.logger.info(params.traceId, "Nibi task facade sendPrompt ACK", {
        durationMs: Date.now() - startedAt,
        queryId: params.queryId ?? null,
        reason: params.logReason ?? "direct",
        taskId: target.taskId,
        workspaceIdentity: target.workspaceIdentity ?? null,
        workspaceKey: resolveWorkspaceKey(target),
        workspacePath: target.workspacePath,
      });
    } catch (error) {
      deps.activePromptInputIds.delete(taskKey(target));
      deps.logger.warn(params.traceId, "Nibi task facade sendPrompt 失败", {
        durationMs: Date.now() - startedAt,
        error: error instanceof Error ? error.message : String(error),
        queryId: params.queryId ?? null,
        reason: params.logReason ?? "direct",
        taskId: target.taskId,
        workspaceIdentity: target.workspaceIdentity ?? null,
        workspaceKey: resolveWorkspaceKey(target),
        workspacePath: target.workspacePath,
      });
      throw error;
    }
  }

  async function releaseWorkspacePreparation(
    params: Parameters<INibiTaskService["releaseWorkspacePreparation"]>[0],
  ): Promise<void> {
    // 关闭 workspace UI 只会释放 RPC 使用方，不会自动终止已预热的 Agent。
    // WSL Host 共享后 Host 会继续存活，因此必须按 workspaceKey 显式回收对应 runtime 与本地缓存。
    const target = normalizeWorkspaceParams(params);
    const wKey = workspaceKey(target);
    const keyPrefix = `${wKey}\u0000`;
    for (const [key, sink] of deps.v4TaskStreamSinks) {
      if (key.startsWith(keyPrefix) && sink.listenerCount === 0) {
        deps.v4TaskStreamSinks.delete(key);
        sink.dispose();
      }
    }
    deps.deleteWorkspaceLiveToolProjectionPrefix(keyPrefix);
    deps.deleteWorkspaceRuntimeCommandsPrefix(keyPrefix);
    for (const map of [
      deps.backgroundTaskControlsByTaskKey,
      deps.toolProjectionMemoryByTaskKey,
      deps.apiRetryByTaskKey,
      deps.streamedTurnText,
      deps.activePromptInputIds,
    ] as Array<Map<string, unknown>>) {
      for (const key of map.keys()) {
        if (key.startsWith(keyPrefix)) map.delete(key);
      }
    }
    for (const key of deps.legacySnapshotTaskKeys) {
      if (key.startsWith(keyPrefix)) deps.legacySnapshotTaskKeys.delete(key);
    }
    deps.targetStore.deleteWorkspaceTargets(wKey);
    deps.taskIndexSyncer.disposeWorkspace(target);
    await deps.nibiAgentService.disposeWorkspace(target);
  }

  async function createTask(
    params: Parameters<INibiTaskService["createTask"]>[0],
  ): Promise<NibiTaskCreateResult> {
    const target = normalizeWorkspaceParams(params);
    const requestedSelection =
      params.modelSelection ??
      (params.model
        ? {
            ...parseProjectionModelPickerValue(params.model),
            ...(params.thoughtLevel ? { options: { reasoningLevel: params.thoughtLevel } } : {}),
          }
        : undefined);
    const mcpServers = await resolveProductMcpServers(
      deps.options,
      params.mcpServers,
      params.workspacePath,
    );
    let snapshot: NibiSessionStateSnapshot;
    // M5 ③-2 评估标注（生命周期 op，不迁）：v4 createSession 命令已原生（desktop
    // v4 UI 在用），但 replayable createTask 需要 mcpServers/model/importedHistory
    // 载荷与 snapshot 返回值（task index 同步依赖），v4 命令面均未建模；
    // 迁移属 ③-3/波次 3 生命周期收口。
    if (params.v4Create === true) {
      const model = requestedSelection;
      const ack = assertV4CommandAckOk(
        "createSession",
        await deps.nibiAgentService.sendConversationCommandV4({
          ...target,
          projectId: params.projectId ?? null,
          envelope: createHostCommandEnvelope({
            type: "createSession",
            sessionId: null,
            payload: {
              workspaceId: target.workspaceIdentity?.trim() || target.workspacePath,
              ...(params.additionalDirectories !== undefined
                ? { additionalDirectories: params.additionalDirectories }
                : {}),
              ...(params.permissionScope ? { permissionScope: params.permissionScope } : {}),
              config: {
                ...(model ? { provider: model.providerId, model: model.modelId } : {}),
                ...(model?.options?.reasoningLevel
                  ? { thought: model.options.reasoningLevel }
                  : {}),
                ...(params.mode ? { mode: toNibiTaskMode(params.mode) } : {}),
              },
              ...(mcpServers ? { mcpServers } : {}),
            },
          }),
        }),
        `workspace=${target.workspacePath}`,
      );
      const sessionId = ack.result?.type === "createSession" ? ack.result.sessionId : undefined;
      if (!sessionId) {
        throw new Error("v4 createSession accepted without sessionId result");
      }
      snapshot = await deps.nibiAgentService.readSession({
        ...target,
        sessionId,
      });
    } else {
      snapshot = await deps.nibiAgentService.createSession({
        ...target,
        projectId: params.projectId ?? null,
        additionalDirectories: params.additionalDirectories,
        sessionTraceId: createSessionTraceId(),
        mode: toNibiTaskMode(params.mode),
        model: requestedSelection,
        thoughtLevel: requestedSelection?.options?.reasoningLevel,
        ...(params.automationId || params.deferPersistenceUntilFirstPrompt
          ? {
              // 修复原因：automation / 闲时任务新建空 session 后会立即 sendText。session_input 有
              // session 外键，必须让 V4 admission 在首发前统一持久化 session 主记录；
              // 否则 create 返回成功后第一条 prompt 会稳定触发 FOREIGN KEY constraint failed。
              persistence: "deferred" as const,
            }
          : {}),
        ...(params.automationId
          ? {
              titleGenerationEnabled: false,
            }
          : {}),
        // Bugfix: replayable task facade 创建 session 时同样会启动 runtime；
        // 之前这里丢掉 mcpServers，导致手机远控路径和 desktop-continuous 的 MCP 行为不一致。
        mcpServers,
      });
    }
    const baseMeta = await deps.syncTaskIndexSnapshot(snapshot, null);
    const meta = await deps.updateIndexedPresentation({
      ...baseMeta,
      ...(params.automationId ? { cronAutomationId: params.automationId } : {}),
    });

    deps.notifySyncerSession({
      taskId: meta.taskId,
      workspacePath: meta.workspacePath,
      workspaceIdentity: meta.workspaceIdentity,
    });
    deps.emitWorkspaceConfig(target, snapshot.settings);
    // 手机端通过 shared-host 创建 task 时，桌面 renderer 没有本地乐观插入。
    // create 事件必须保留 task_created 语义，否则 UI 会按普通 meta 事件只重排已存在项，远控首页就拿不到新任务。
    deps.emitWorkspaceTaskListChanged(target, meta, "task_created");
    // task 创建结果需要携带 agent 协议快照里的命令列表；否则 replayable 首屏会覆盖为空。
    return {
      ...meta,
      initialSlashCommands: snapshot.slashCommands ?? EMPTY_SLASH_COMMANDS,
    };
  }

  async function sendPrompt(params: Parameters<INibiTaskService["sendPrompt"]>[0]): Promise<void> {
    const storedTarget = deps.targetStore.getTaskTarget(params.taskId);
    const target = {
      ...storedTarget,
      ...(params.remoteSessionId ? { remoteSessionId: params.remoteSessionId } : {}),
    };
    await sendPromptToAgent(target, {
      traceId: params.traceId,
      queryId: params.queryId,
      messageId: params.messageId,
      content: params.content,
      attachments: params.attachments,
      ...turnAttributionOf(params),
      toolDenylist: params.toolDenylist,
      botDeliveryTarget: params.botDeliveryTarget,
      clientId: params.clientId,
      clientMode: params.clientMode,
      modelSelection: params.modelSelection,
      modelExecution: params.modelExecution,
    });
  }

  async function stopGeneration(
    params: Parameters<INibiTaskService["stopGeneration"]>[0],
  ): Promise<void> {
    const startedAt = Date.now();
    const target = params.workspacePath
      ? {
          taskId: params.taskId,
          workspacePath: params.workspacePath,
          workspaceIdentity: params.workspaceIdentity,
        }
      : deps.targetStore.getTaskTarget(params.taskId);
    deps.logger.info(params.runId, "Nibi task facade stopGeneration 开始", {
      hasRunId: Boolean(params.runId),
      taskId: params.taskId,
      workspaceIdentity: target.workspaceIdentity ?? null,
      workspaceKey: resolveWorkspaceKey(target),
      workspacePath: target.workspacePath,
    });
    // session/stop → v4 stop 命令（goal-pause barrier 语义由 CLI 原生 handler 承接）。
    const ack = await deps.nibiAgentService.sendConversationCommandV4({
      workspacePath: target.workspacePath,
      workspaceIdentity: target.workspaceIdentity,
      envelope: createHostCommandEnvelope({
        type: "stop",
        // 话题停止必须保留已观察到的执行身份；日志 traceId 不能替代 CLI 执行身份。
        payload: params.expectedForegroundExecutionId
          ? { expectedForegroundExecutionId: params.expectedForegroundExecutionId }
          : {},
        sessionId: params.taskId,
      }),
    });
    assertV4CommandAckOk("stop", ack, `session=${params.taskId}`);
    deps.logger.info(params.runId, "Nibi task facade stopGeneration ACK", {
      durationMs: Date.now() - startedAt,
      taskId: params.taskId,
      workspaceIdentity: target.workspaceIdentity ?? null,
      workspaceKey: resolveWorkspaceKey(target),
      workspacePath: target.workspacePath,
    });
  }

  async function compactSession(
    params: Parameters<INibiTaskService["compactSession"]>[0],
  ): ReturnType<INibiTaskService["compactSession"]> {
    // v4 compact 是 CAS 命令（必带 v4 conversation revision
    // 的 baseRevision），而本 facade 的 expectedRevision 是旧协议 stateRevision——
    // 两套计数器不可互换；replayable 侧拿到 v4 revision 前强行迁移会造成假 stale。
    // 且 v4 compact 无 instructions/runtimeModel 载荷。
    const target = params.workspacePath
      ? {
          taskId: params.taskId,
          workspacePath: params.workspacePath,
          workspaceIdentity: params.workspaceIdentity,
        }
      : deps.targetStore.getTaskTarget(params.taskId);
    deps.notifySyncerSession(target);
    if (params.inputId) {
      deps.activePromptInputIds.set(taskKey(target), params.inputId);
    }
    try {
      const result = await deps.nibiAgentService.compactSession({
        workspacePath: target.workspacePath,
        workspaceIdentity: target.workspaceIdentity,
        sessionId: params.taskId,
        inputId: params.inputId,
        instructions: params.instructions,
        expectedRevision: params.expectedRevision,
      });
      if (result.compact?.state === "accepted") {
        return result;
      }
      const meta = await deps.syncTaskIndexSnapshot(result.snapshot);
      // compact 收敛是状态同步，不涉及归属；缺省 task_meta_changed 会触发全局 membership 重拉。
      deps.emitWorkspaceTaskListChanged(target, meta, "task_status_changed");
      deps.activePromptInputIds.delete(taskKey(target));
      return result;
    } catch (error) {
      deps.activePromptInputIds.delete(taskKey(target));
      throw error;
    }
  }

  async function goalSession(
    params: Parameters<INibiTaskService["goalSession"]>[0],
  ): ReturnType<INibiTaskService["goalSession"]> {
    // v4 sendGoalCommand 只覆盖 set 语义（text 原文），
    // 本 facade 的 action=resume/clear/replace/status 依赖旧 op 的结构化 action 面
    // （v4 侧 resumeGoal 是 CAS 命令，revision 计数器问题同 compactSession）。
    // 过渡归宿 = replayable v4 读路径收口，与 compactSession 同批。
    const startedAt = Date.now();
    const target = params.workspacePath
      ? {
          taskId: params.taskId,
          workspacePath: params.workspacePath,
          workspaceIdentity: params.workspaceIdentity,
        }
      : deps.targetStore.getTaskTarget(params.taskId);
    deps.notifySyncerSession(target);
    const mayStartContinuation =
      params.action === "set" || params.action === "replace" || params.action === "resume";
    if (mayStartContinuation) {
      // goal resume 也可能启动新一轮模型输出，不能继承上一轮 live-only 工具。
      deps.clearLiveToolProjection(target);
      deps.clearStreamingToolInputCache(target);
    }
    if (params.inputId && mayStartContinuation) {
      deps.activePromptInputIds.set(taskKey(target), params.inputId);
    }
    deps.logger.info(params.inputId, "[nibi-task-service] goalSession start", {
      action: params.action,
      hasObjective: Boolean(params.objective?.trim()),
      mayStartContinuation,
      taskId: params.taskId,
      workspaceIdentity: target.workspaceIdentity,
      workspacePath: target.workspacePath,
    });
    const result = await deps.nibiAgentService.goalSession({
      workspacePath: target.workspacePath,
      workspaceIdentity: target.workspaceIdentity,
      sessionId: params.taskId,
      inputId: params.inputId,
      action: params.action,
      objective: params.objective,
      expectedRevision: params.expectedRevision,
    });
    deps.logger.info(params.inputId, "[nibi-task-service] goalSession agent 返回", {
      action: params.action,
      durationMs: Date.now() - startedAt,
      responseLength: result.response?.length ?? 0,
      startedTurn: result.startedTurn,
      status: result.snapshot.session.status,
      taskId: params.taskId,
      workspaceIdentity: target.workspaceIdentity,
      workspacePath: target.workspacePath,
    });
    const syncStartedAt = Date.now();
    const meta = await deps.syncTaskIndexSnapshot(result.snapshot);
    // goal 动作后的快照收敛同为状态同步，不涉及归属，避免全局 membership 重拉。
    deps.emitWorkspaceTaskListChanged(target, meta, "task_status_changed");
    deps.logger.info(params.inputId, "[nibi-task-service] goalSession task index 同步完成", {
      action: params.action,
      durationMs: Date.now() - startedAt,
      startedTurn: result.startedTurn,
      status: result.snapshot.session.status,
      syncDurationMs: Date.now() - syncStartedAt,
      taskId: params.taskId,
      workspaceIdentity: target.workspaceIdentity,
      workspacePath: target.workspacePath,
    });
    if (!mayStartContinuation || result.snapshot.session.status !== "running") {
      deps.activePromptInputIds.delete(taskKey(target));
    }
    return result;
  }

  async function respondPermission(
    params: Parameters<INibiTaskService["respondPermission"]>[0],
  ): Promise<boolean> {
    const target = params.workspacePath
      ? {
          taskId: params.taskId,
          workspacePath: params.workspacePath,
          workspaceIdentity: params.workspaceIdentity,
        }
      : deps.targetStore.getTaskTarget(params.taskId);
    // permission 回执收敛 v4 resolveInteraction。
    // interactionId ≡ 业务 requestId（CLI interaction-broker 同源注册）；optionId 由
    // CLI 侧 buildProtocolPermissionOptions 精确回映 response（allow_project 的
    // permissionUpdates 持久化规则不丢，见 interaction-broker v4AnswerToPermissionResponse）。
    const ack = await deps.nibiAgentService.sendConversationCommandV4({
      workspacePath: target.workspacePath,
      workspaceIdentity: target.workspaceIdentity,
      envelope: createHostCommandEnvelope({
        type: "resolveInteraction",
        payload: {
          interactionId: params.requestId,
          answer: { optionId: params.optionId },
        },
        sessionId: params.taskId,
      }),
    });
    assertV4CommandAckOk("resolveInteraction", ack, `permission ${params.requestId}`);
    return true;
  }

  async function respondElicitation(
    params: Parameters<INibiTaskService["respondElicitation"]>[0],
  ): Promise<boolean> {
    const target = params.workspacePath
      ? {
          taskId: params.taskId,
          workspacePath: params.workspacePath,
          workspaceIdentity: params.workspaceIdentity,
        }
      : deps.targetStore.getTaskTarget(params.taskId);
    // AskUserQuestion/plan-approval 回执收敛 v4 resolveInteraction。
    // answer.action/content 是 additive 扩展（多题答案/注解无损承载，CLI 侧
    // interaction-broker 优先按 action 精确映射，缺省回落 optionId/freeText 兼容路径）。
    const ack = await deps.nibiAgentService.sendConversationCommandV4({
      workspacePath: target.workspacePath,
      workspaceIdentity: target.workspaceIdentity,
      envelope: createHostCommandEnvelope({
        type: "resolveInteraction",
        payload: {
          interactionId: params.requestId,
          answer: {
            action: params.action,
            ...(params.content ? { content: params.content } : {}),
          },
        },
        sessionId: params.taskId,
      }),
    });
    assertV4CommandAckOk("resolveInteraction", ack, `elicitation ${params.requestId}`);
    if (params.clientMode === "web-remote-replayable") {
      // 语义保真（原 agentService.respondUserInput 的 web-remote-replayable 分支）：
      // 手机远控应答后，桌面/其它 observer 需要显式响应事件清理同一 requestId 的弹窗；
      // v4 命令路径不再经过旧 respondUserInput，这里由 adapter 本地补投同一事件。
      deps.emitTaskEvent(
        target,
        userInputResponseToElicitationStreamEvent(params.taskId, params.requestId, {
          action: params.action,
          content: params.content,
        }),
      );
    }
    return true;
  }

  async function resumeTask(
    params: Parameters<INibiTaskService["resumeTask"]>[0],
  ): Promise<NibiTaskMeta> {
    // v4 侧 resume 已走 subscribe 冷恢复钩子
    // （CLI cold-resume），但 replayable resumeTask 还承担 model/thoughtLevel 回填与
    // snapshot→task index 正文索引回源，旧 resumeSession op 保留到 v4 生命周期收口。
    const explicitModel = params.model?.trim();
    const explicitThoughtLevel = params.thoughtLevel?.trim();
    const indexHints =
      explicitModel && explicitThoughtLevel
        ? {}
        : await deps.resolveTaskIndexResumeHints(params, "resume_task");
    const model = explicitModel || indexHints.model;
    const thoughtLevel = explicitThoughtLevel || indexHints.thoughtLevel;
    const restored = await deps.resumeSnapshotOrLegacy({
      taskId: params.taskId,
      workspacePath: params.workspacePath,
      workspaceIdentity: params.workspaceIdentity,
      model,
      thoughtLevel,
      mcpServers: params.mcpServers,
      additionalDirectories: params.additionalDirectories,
    });
    if (restored.kind === "legacy") {
      const meta = await deps.updateIndexedPresentation({
        ...restored.snapshot.meta,
        ...(params.automationId ? { cronAutomationId: params.automationId } : {}),
      });
      // 打开/恢复任务是快照收敛，不涉及归属，与 resumeSession 广播同语义。
      deps.emitWorkspaceTaskListChanged(params, meta, "task_status_changed");
      return meta;
    }
    const snapshot = restored.snapshot;
    deps.emitWorkspaceConfig(params, snapshot.settings);
    const snapshotMeta = await deps.syncTaskIndexSnapshot(snapshot);
    const meta = params.automationId
      ? await deps.updateIndexedPresentation({
          ...snapshotMeta,
          cronAutomationId: params.automationId,
        })
      : snapshotMeta;
    deps.notifySyncerSession({
      taskId: meta.taskId,
      workspacePath: meta.workspacePath,
      workspaceIdentity: meta.workspaceIdentity,
    });
    return meta;
  }

  return {
    sendPromptToAgent,
    releaseWorkspacePreparation,
    createTask,
    sendPrompt,
    stopGeneration,
    compactSession,
    goalSession,
    respondPermission,
    respondElicitation,
    resumeTask,
  };
}
