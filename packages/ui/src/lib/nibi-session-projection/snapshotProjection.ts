import {
  coalesceConsecutiveNibiAssistants,
  formatModelPickerValue as formatSharedModelSelection,
  getNibiAgentAvailableModes as getSharedAgentAvailableModes,
  getNibiGoalIterationByAssistantMessageId,
  getNibiUserVisibleMessages,
  isNibiGoalContinuationReminderMessage,
  normalizeAvailableNibiMode,
  resolveNibiVisibleSessionTitle,
  collectNibiBackgroundTaskNotificationsByToolUseId,
  parseNibiBackgroundTaskControlItems,
  textFromNibiMessageParts,
  NIBI_AGENT_PROVIDER,
  deriveNibiTaskStatusFromSessionSnapshot,
  type ModelSelection,
  type NibiConfigOption,
  type NibiMessageWithParts,
  type NibiPersistedMessage,
  type NibiPermissionRequest,
  type NibiSessionMode,
  type NibiSessionSettingsState,
  type NibiSessionStateSnapshot,
  type NibiStreamEvent,
  type NibiTaskMeta,
  type NibiTaskMode,
  type NibiTaskModeInfo,
  type NibiTaskSnapshot,
} from "@nibi/shared";
import {
  addGoalVerificationTimelineSnapshotFallback,
  addSessionForkSnapshotFallback,
  asRecord,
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
  resolveTaskMetaModelSelectionFromSnapshot,
  sessionGoalStatsToRuntime,
  sessionTodoGroupsToRuntime,
  sessionTodosToPlanSteps,
  stringValue,
  toNibiTaskMode as toSharedNibiTaskMode,
} from "@nibi/shared/nibi-session-projection";
import { generateTraceId } from "@nibi/shared";
import { logger } from "@/logger.js";

const MODEL_CONFIG_ID = "model";
const THOUGHT_LEVEL_CONFIG_ID = "thought_level";
const MODE_CONFIG_ID = "mode";
const COMPACTION_PROJECTION_DIAG_LIMIT = 200;
const compactionProjectionDiagSignatures = new Set<string>();
const NIBI_AGENT_MODE_OPTIONS = getSharedAgentAvailableModes();

export function formatModelPickerValue(ref: ModelSelection | undefined): string {
  return formatSharedModelSelection(ref);
}

export function parseModelPickerValue(value: string): ModelSelection {
  return parseProjectionModelPickerValue(value);
}

export function toNibiTaskMode(mode: NibiTaskMode | undefined): NibiSessionMode | undefined {
  return toSharedNibiTaskMode(mode);
}

function getNibiAgentModeSelectOptions(): NonNullable<NibiConfigOption["options"]> {
  return NIBI_AGENT_MODE_OPTIONS.map((mode) => ({
    value: mode.id,
    name: mode.name,
    description: mode.description,
  }));
}

export function getNibiAgentAvailableModes(): NibiTaskModeInfo[] {
  return NIBI_AGENT_MODE_OPTIONS.map((mode) => ({ ...mode }));
}

export function resolveSettingsThoughtLevelCurrentValue(
  thoughtLevel: NibiSessionSettingsState["thoughtLevel"],
): string | undefined {
  const thoughtLevelValues = new Set(thoughtLevel.available.map((level) => level.value));
  const currentThoughtLevel =
    thoughtLevel.current && thoughtLevelValues.has(thoughtLevel.current)
      ? thoughtLevel.current
      : undefined;
  const defaultThoughtLevel =
    thoughtLevel.defaultLevel && thoughtLevelValues.has(thoughtLevel.defaultLevel)
      ? thoughtLevel.defaultLevel
      : undefined;
  // NIBI Protocol 的 defaultLevel 是模型事实，current 为空时表示用户尚未显式修改。
  // 实时模型状态事件也要投影默认值，否则工具栏会拿到空 currentValue，出现没有档位被选中的 UI。
  return currentThoughtLevel ?? defaultThoughtLevel ?? thoughtLevel.available[0]?.value;
}

export function nibiSessionSettingsToConfigOptions(
  settings: NibiSessionSettingsState,
): NibiConfigOption[] {
  const configOptions: NibiConfigOption[] = [
    {
      id: MODEL_CONFIG_ID,
      name: "Model",
      category: "model",
      type: "select",
      currentValue: formatModelPickerValue(settings.model.current),
      options: settings.model.available.map((model) => {
        const modelThoughtLevels = model.reasoning?.levels.map((level) => level.value);
        const modelDefaultThoughtLevel =
          model.reasoning?.defaultLevel &&
          modelThoughtLevels?.includes(model.reasoning.defaultLevel)
            ? model.reasoning.defaultLevel
            : undefined;
        return {
          value: formatModelPickerValue(model.ref),
          name: model.label,
          description: model.description,
          modelProviderId: model.ref.providerId,
          modelProviderName: model.providerLabel ?? model.ref.providerId,
          ...(modelThoughtLevels ? { modelThoughtLevels } : {}),
          ...(modelDefaultThoughtLevel ? { modelDefaultThoughtLevel } : {}),
        };
      }),
    },
    {
      id: MODE_CONFIG_ID,
      name: "Mode",
      category: "mode",
      type: "select",
      currentValue: normalizeAvailableNibiMode(settings.mode.current),
      options: getNibiAgentModeSelectOptions(),
    },
  ];
  if (settings.thoughtLevel.enabled) {
    configOptions.push({
      id: THOUGHT_LEVEL_CONFIG_ID,
      name: "Thought Level",
      category: "thought_level",
      type: "select",
      currentValue: resolveSettingsThoughtLevelCurrentValue(settings.thoughtLevel) ?? "",
      options: settings.thoughtLevel.available.map((level) => ({
        value: level.value,
        name: level.label,
        description: level.description,
      })),
    });
  }
  return configOptions;
}

export function nibiWorkspacePresentationToConfigOptions(
  mode: NibiSessionMode,
): NibiConfigOption[] {
  return [
    {
      id: MODE_CONFIG_ID,
      name: "Mode",
      category: "mode",
      type: "select",
      currentValue: normalizeAvailableNibiMode(mode),
      options: getNibiAgentModeSelectOptions(),
    },
  ];
}

function hasProtocolCompactionPart(message: NibiMessageWithParts): boolean {
  return message.parts.some((part) => part.type === "compaction");
}

function protocolMessageTimelineStatus(message: NibiMessageWithParts) {
  for (const part of message.parts) {
    if (part.type !== "compaction") continue;
    const metadata = asRecord(part.metadata);
    return {
      auto: part.auto,
      operationId: stringValue(metadata.operationId) ?? part.partId,
      phase: stringValue(metadata.phase),
      status: stringValue(metadata.timelineStatus),
      summaryMessageId: part.summaryMessageId ?? stringValue(metadata.summaryMessageId),
    };
  }
  return null;
}

function summarizeProtocolMessageForTimelineDiag(message: NibiMessageWithParts, index: number) {
  return {
    index,
    id: message.info.messageId,
    role: message.info.role,
    created: message.info.time.created,
    completed: message.info.time.completed,
    partTypes: message.parts.map((part) => part.type),
    textLength: textFromNibiMessageParts(message.parts).length,
    compaction: protocolMessageTimelineStatus(message),
  };
}

function summarizePersistedMessageForTimelineDiag(message: NibiPersistedMessage, index: number) {
  const timeline = message.syntheticTimeline;
  return {
    index,
    id: message.id ?? null,
    role: message.role,
    timestamp: message.timestamp,
    contentLength: message.content.length,
    thoughtLength: message.role === "assistant" ? (message.thought?.length ?? 0) : 0,
    partTypes: message.role === "assistant" ? (message.parts?.map((part) => part.type) ?? []) : [],
    timeline:
      timeline?.type === "context_compaction"
        ? {
            type: timeline.type,
            operationId: timeline.operationId,
            status: timeline.status,
            trigger: timeline.trigger,
            phase: timeline.phase,
            inputId: timeline.inputId,
            summaryMessageId: timeline.summaryMessageId,
          }
        : timeline
          ? { type: timeline.type }
          : null,
  };
}

function lastTimelineDiagItems<T>(
  items: readonly T[],
  mapItem: (item: T, index: number) => unknown,
) {
  const start = Math.max(0, items.length - 12);
  return items.slice(start).map((item, offset) => mapItem(item, start + offset));
}

function rememberCompactionProjectionDiagSignature(signature: string): boolean {
  if (compactionProjectionDiagSignatures.has(signature)) return false;
  compactionProjectionDiagSignatures.add(signature);
  if (compactionProjectionDiagSignatures.size > COMPACTION_PROJECTION_DIAG_LIMIT) {
    compactionProjectionDiagSignatures.clear();
    compactionProjectionDiagSignatures.add(signature);
  }
  return true;
}

function logCompactionProjectionDiagnostic(
  snapshot: NibiSessionStateSnapshot,
  visibleMessages: readonly NibiMessageWithParts[],
  projectedMessages: readonly NibiPersistedMessage[],
) {
  const hasCompaction =
    snapshot.messages.some(hasProtocolCompactionPart) ||
    projectedMessages.some((message) => message.syntheticTimeline?.type === "context_compaction");
  if (!hasCompaction) return;
  const projectedTailSignature = projectedMessages
    .slice(-8)
    .map((message) => {
      const timeline = message.syntheticTimeline;
      return [
        message.id ?? "",
        message.role,
        message.content.length,
        timeline?.type ?? "",
        timeline?.type === "context_compaction" ? timeline.status : "",
      ].join(":");
    })
    .join("|");
  const signature = [
    snapshot.session.sessionId,
    snapshot.runtime.eventSeq ?? "no-seq",
    snapshot.session.updatedAt,
    projectedTailSignature,
  ].join("#");
  if (!rememberCompactionProjectionDiagSignature(signature)) return;
  // 修复排查：auto compact 之后曾出现 DB 有 assistant 但 GUI 不显示。
  // 这里只记录消息身份、长度和 timeline 元数据，避免把用户正文落进 UI 日志。
  logger.info("[conversationSessionTimelineDiag] projection compact snapshot", {
    sessionId: snapshot.session.sessionId,
    status: snapshot.session.status,
    eventSeq: snapshot.runtime.eventSeq ?? null,
    rawCount: snapshot.messages.length,
    visibleCount: visibleMessages.length,
    projectedCount: projectedMessages.length,
    rawTail: lastTimelineDiagItems(snapshot.messages, summarizeProtocolMessageForTimelineDiag),
    visibleTail: lastTimelineDiagItems(visibleMessages, summarizeProtocolMessageForTimelineDiag),
    projectedTail: lastTimelineDiagItems(
      projectedMessages,
      summarizePersistedMessageForTimelineDiag,
    ),
  });
}

function restoreGoalCommandUserMessages(
  messages: NibiPersistedMessage[],
  snapshot: NibiSessionStateSnapshot,
): NibiPersistedMessage[] {
  const target = snapshot.projection.target;
  const objective = target?.objective.trim();
  if (!target || !objective) return messages;
  let changed = false;
  const restored = messages.map((message) => {
    if (
      message.role !== "user" ||
      message.timestamp !== target.createdAt ||
      message.content.trim() !== objective
    ) {
      return message;
    }
    changed = true;
    // Bugfix: /goal set 的 agent snapshot 已经持久化了一条可见 user message，
    // 但正文只保留 objective。这里按 target 创建时间恢复命令前缀，避免首轮 query 丢失 "/goal"。
    return { ...message, content: `/goal ${objective}` };
  });
  return changed ? restored : messages;
}

function addGoalObjectiveSnapshotFallback(
  messages: NibiPersistedMessage[],
  snapshot: NibiSessionStateSnapshot,
): NibiPersistedMessage[] {
  const objective = snapshot.projection.target?.objective.trim();
  if (
    !objective ||
    messages.some((message) => message.role === "user") ||
    !snapshot.messages.some(isNibiGoalContinuationReminderMessage)
  ) {
    return messages;
  }
  const continuationMessage = snapshot.messages.find(isNibiGoalContinuationReminderMessage);
  // Bugfix: /goal 续跑会把目标包进 model-only system-reminder，shared 可见过滤会正确隐藏内部 XML。
  // 但历史恢复如果没有原始用户 turn，聊天区会只剩 assistant 回复；这里补回用户实际输入的命令形态，
  // 避免首轮 query 被瘦身成 objective 后丢失 "/goal" 上下文。
  return [
    {
      role: "user",
      content: `/goal ${objective}`,
      timestamp:
        continuationMessage?.info.time.created ??
        snapshot.projection.target?.createdAt ??
        snapshot.session.createdAt,
      model: formatModelPickerValue(snapshot.settings.model.current),
    },
    ...messages,
  ];
}

export function nibiSessionSnapshotToTaskMeta(snapshot: NibiSessionStateSnapshot): NibiTaskMeta {
  return {
    taskId: snapshot.session.sessionId,
    traceId: generateTraceId(snapshot.session.sessionId),
    title: resolveNibiVisibleSessionTitle({
      title: snapshot.session.title,
      messages: snapshot.messages,
      target: snapshot.projection.target,
    }),
    workspacePath: snapshot.session.workspace.workspacePath,
    workspaceIdentity: snapshot.session.workspace.workspaceIdentity,
    createdAt: snapshot.session.createdAt,
    updatedAt: snapshot.session.updatedAt,
    mode: fromNibiMode(snapshot.session.mode),
    model: formatModelPickerValue(resolveTaskMetaModelSelectionFromSnapshot(snapshot)),
    thoughtLevel: snapshot.settings.thoughtLevel.current,
    provider: NIBI_AGENT_PROVIDER,
    status: deriveNibiTaskStatusFromSessionSnapshot(snapshot),
    lastError: snapshot.projection.lastError
      ? {
          code: snapshot.projection.lastError.code ?? snapshot.projection.lastError.type,
          ...(snapshot.projection.lastError.detail
            ? { detail: snapshot.projection.lastError.detail }
            : {}),
          ...(snapshot.projection.lastError.attribution
            ? { attribution: snapshot.projection.lastError.attribution }
            : {}),
          message: snapshot.projection.lastError.message,
        }
      : undefined,
    target: snapshot.projection.target
      ? fromNibiGoal(snapshot.projection.target, { includeActiveRunFields: true })
      : snapshot.projection.target,
  };
}

export function nibiSessionSnapshotToNibiTaskSnapshot(
  snapshot: NibiSessionStateSnapshot,
): NibiTaskSnapshot {
  const meta = nibiSessionSnapshotToTaskMeta(snapshot);
  const activeGoalIterationCount = getSnapshotGoalActiveIterationCount(snapshot);
  const goalIterationByAssistantMessageId = getNibiGoalIterationByAssistantMessageId(
    snapshot.messages,
    {
      ...(activeGoalIterationCount > 0 ? { maxGoalIteration: activeGoalIterationCount } : {}),
      target: snapshot.projection.target,
    },
  );
  const visibleMessages = getNibiUserVisibleMessages(snapshot.messages, {
    target: snapshot.projection.target,
  });
  const backgroundTaskNotifications = collectNibiBackgroundTaskNotificationsByToolUseId(
    snapshot.messages,
  );
  if (snapshot.projection.target) {
    const assistantGoalIterations = [...goalIterationByAssistantMessageId.values()];
    const goalIterationCounts = assistantGoalIterations.reduce<Record<string, number>>(
      (counts, iteration) => ({
        ...counts,
        [String(iteration)]: (counts[String(iteration)] ?? 0) + 1,
      }),
      {},
    );
    logger.debug("[goalIterationDiag] snapshot projection", {
      assistantGoalIterations: goalIterationCounts,
      goalContinuationReminderUsers: snapshot.messages.filter(
        (message) => message.info.role === "user" && isNibiGoalContinuationReminderMessage(message),
      ).length,
      goalStatsIteration: snapshot.goalStats?.iterationCount ?? null,
      rawMessages: snapshot.messages.length,
      sessionId: snapshot.session.sessionId,
      snapshotEventSeq: snapshot.runtime.eventSeq,
      targetId: snapshot.projection.target.targetId,
      visibleMessages: visibleMessages.length,
    });
  }
  const messages = normalizeGoalVerificationTimelineMessageOrder(
    addSessionForkSnapshotFallback(
      addGoalVerificationTimelineSnapshotFallback(
        addGoalObjectiveSnapshotFallback(
          restoreGoalCommandUserMessages(
            coalesceConsecutiveNibiAssistants(
              visibleMessages.map((message) =>
                projectNibiMessageToPersistedMessage(
                  message,
                  message.info.role === "assistant"
                    ? goalIterationByAssistantMessageId.get(message.info.messageId)
                    : undefined,
                  backgroundTaskNotifications,
                  {
                    respectTimelineOnlyPolicy: true,
                    includePdfAttachmentKind: true,
                    includeCompactionPhase: true,
                    includeTimelinePart: true,
                  },
                ),
              ),
            ),
            snapshot,
          ),
          snapshot,
        ),
        snapshot,
      ),
      snapshot,
    ),
  );
  logCompactionProjectionDiagnostic(snapshot, visibleMessages, messages);
  const pendingPermissions: NibiPermissionRequest[] = snapshot.projection.pendingPermissions
    .filter((permission) => !isUserInputBackedPermissionToolName(permission.toolName))
    .map((permission) => pendingPermissionToStreamEvent(snapshot.session.sessionId, permission));
  return {
    meta,
    messages,
    fileChanges: [],
    configOptions: nibiSessionSettingsToConfigOptions(snapshot.settings),
    // Bugfix: session/read 已经通过协议返回 `/compact` 等 slashCommands。
    // 历史 task restore 会消费这里投影出的 task snapshot；如果不透传，UI 回填 store 时只能拿到空列表。
    slashCommands: snapshot.slashCommands ?? [],
    runtime: {
      activeTurnKind: snapshot.runtime.activeTurnKind,
      apiRetry: snapshot.runtime.apiRetry ?? null,
      contextUsage:
        contextUsageFromRuntime(snapshot.runtime.contextUsage) ??
        contextUsageFromProjection(snapshot.projection) ??
        undefined,
      pendingPermissions,
      backgroundBashJobs: parseNibiBackgroundTaskControlItems(snapshot.projection.backgroundJobs),
      pendingElicitations: snapshot.projection.pendingPermissions
        .filter((permission) => isUserInputBackedPermissionToolName(permission.toolName))
        .map((permission) =>
          pendingUserInputBackedPermissionToElicitationEvent(
            snapshot.session.sessionId,
            permission,
          ),
        )
        .filter(
          (event): event is Extract<NibiStreamEvent, { type: "elicitation_request" }> =>
            event !== null,
        ),
      // Bugfix: agent 恢复历史 session 时会从 DB 读取 todo；UI 的 todo 面板不能再只依赖
      // 当前 renderer 内存里的 plan 事件，否则从历史打开会丢失持久 todo。
      plan: sessionTodosToPlanSteps(snapshot.todos),
      goalStats: sessionGoalStatsToRuntime(snapshot.goalStats),
      goalVerifications: snapshot.runtime.goalVerifications ?? null,
      goalVerificationTimeline: snapshot.runtime.goalVerificationTimeline ?? null,
      todoGroups: sessionTodoGroupsToRuntime(snapshot.todoGroups),
    },
  };
}
