import {
  generateTraceId,
  isNibiModelRetryRecoveryProgressPayload,
  normalizeAvailableNibiMode,
  type InputId,
  type NibiPermissionRequestParams,
  type NibiSessionEvent,
  type NibiSessionSettingsState,
  type NibiStateUpdatedNotification,
  type NibiStreamEvent,
  type NibiUserInputRequestParams,
  type NibiUserInputResponse,
  type TraceId,
} from "@nibi/shared";
import { errorAttributionSchema } from "@nibi/shared/nibi-protocol-v4";
import {
  asRecord,
  backgroundTaskNotificationToolUpdateFromInput,
  compactFailureToTimelineEvent,
  isUserInputBackedPermissionToolName,
  mapCompactTimelinePayload,
  mapGoalVerificationTimelinePayload,
  mapSyntheticTimelinePartPayload,
  mapToolUpdated,
  permissionPayloadToStreamEvent,
  permissionRequestToStreamEvent,
  permissionResolvedPayloadToStreamEvents,
  stringArray,
  stringValue,
  turnSteerCommandKindValue,
  turnSteerSourceValue,
  usageFromPayload,
  userInputRequestToElicitationStreamEvent,
  userInputResponseToElicitationStreamEvent,
} from "@nibi/shared/nibi-session-projection";
import {
  formatModelPickerValue,
  getNibiAgentAvailableModes,
  resolveSettingsThoughtLevelCurrentValue,
} from "./snapshotProjection.js";
import {
  ensureProjectionToolMemory,
  mapModelStreaming,
  mapSessionInfoLikePayload,
  type NibiSessionEventProjectionState,
  type NibiSessionProjectionMode,
} from "./streamingProjection.js";

function ensureProjectionApiRetrySessionIds(
  state: NibiSessionEventProjectionState | undefined,
): Set<string> | undefined {
  if (!state) return undefined;
  state.activeApiRetrySessionIds ??= new Set<string>();
  return state.activeApiRetrySessionIds;
}

function trackProjectionApiRetryEvents(
  state: NibiSessionEventProjectionState | undefined,
  sessionId: string,
  events: NibiStreamEvent[],
): NibiStreamEvent[] {
  const apiRetrySessionIds = ensureProjectionApiRetrySessionIds(state);
  if (!apiRetrySessionIds) return events;
  for (const event of events) {
    if (event.type === "session_info_update" && event.apiRetry !== undefined) {
      if (event.apiRetry) apiRetrySessionIds.add(sessionId);
      else apiRetrySessionIds.delete(sessionId);
    }
  }
  return events;
}

function clearProjectionApiRetryState(
  state: NibiSessionEventProjectionState | undefined,
  sessionId: string,
): void {
  state?.activeApiRetrySessionIds?.delete(sessionId);
}

function takeProjectionApiRetryClearOnModelProgress(
  state: NibiSessionEventProjectionState | undefined,
  sessionId: string,
  taskId: string,
  traceId: TraceId,
  inputId: InputId | undefined,
  payload: Record<string, unknown>,
): Extract<NibiStreamEvent, { type: "session_info_update" }> | null {
  if (
    !state?.activeApiRetrySessionIds?.has(sessionId) ||
    !isNibiModelRetryRecoveryProgressPayload(payload)
  ) {
    return null;
  }
  // 修复原因：普通 adapter retry 的 request_started 只是开始重试，立即清理会让输入栏闪烁；
  // 等到 retry attempt 真正产出模型内容时再清理，才表示用户可见的连接已经恢复。
  state.activeApiRetrySessionIds.delete(sessionId);
  return {
    type: "session_info_update",
    taskId,
    traceId,
    ...(inputId ? { inputId } : {}),
    apiRetry: null,
  };
}

function getActivePromptInputId(
  state: NibiSessionEventProjectionState | undefined,
  sessionId: string,
): InputId | undefined {
  return state?.activePromptInputIdBySession?.get(sessionId);
}

function setActivePromptInputId(
  state: NibiSessionEventProjectionState | undefined,
  sessionId: string,
  inputId: InputId,
): void {
  if (!state) return;
  const map = state.activePromptInputIdBySession ?? new Map<string, InputId>();
  map.set(sessionId, inputId);
  state.activePromptInputIdBySession = map;
}

function clearActivePromptInputId(
  state: NibiSessionEventProjectionState | undefined,
  sessionId: string,
  inputId: InputId,
): void {
  if (state?.activePromptInputIdBySession?.get(sessionId) === inputId) {
    state.activePromptInputIdBySession.delete(sessionId);
  }
}

function isConversationRewindControlInput(input: string | undefined): boolean {
  const normalized = input?.trim();
  if (!normalized?.startsWith("/rewind ")) return false;
  const [scope, target, ...rest] = normalized.slice("/rewind ".length).trim().split(/\s+/);
  return (
    rest.length === 0 &&
    Boolean(target) &&
    (scope === "conversation" || scope === "message" || scope === "both")
  );
}

function rememberRewindControlTurn(
  state: NibiSessionEventProjectionState | undefined,
  turnKey: string,
  input: string | undefined,
): void {
  if (!state) return;
  const rewindControlTurnKeys = state.rewindControlTurnKeys ?? new Set<string>();
  // 修复原因：编辑/重试会通过内部 `/rewind conversation <messageId>` 控制命令回滚上下文。
  // 该命令的 TurnComplete.response 只是协议 ACK，不是 assistant 回复；不能合成聊天气泡。
  if (isConversationRewindControlInput(input)) {
    rewindControlTurnKeys.add(turnKey);
  } else {
    rewindControlTurnKeys.delete(turnKey);
  }
  state.rewindControlTurnKeys = rewindControlTurnKeys;
}

export function nibiStateUpdatedToNibiStreamEvents(params: {
  notification: NibiStateUpdatedNotification;
  settings: NibiSessionSettingsState;
  taskId: string;
}): NibiStreamEvent[] {
  const traceId = generateTraceId(params.taskId);
  return [
    {
      type: "mode_update",
      taskId: params.taskId,
      traceId,
      currentModeId: normalizeAvailableNibiMode(params.settings.mode.current),
      availableModes: getNibiAgentAvailableModes(),
    },
    {
      type: "nibi_agent_model_state_update",
      taskId: params.taskId,
      traceId,
      version: 1,
      sessionId: params.taskId,
      reason:
        params.notification.reason === "thought_level_changed"
          ? "thought_level_changed"
          : params.notification.reason === "model_changed"
            ? "model_changed"
            : "session_initialized",
      model: { currentValue: formatModelPickerValue(params.settings.model.current) },
      thoughtLevel: {
        enabled: params.settings.thoughtLevel.enabled,
        currentValue: resolveSettingsThoughtLevelCurrentValue(params.settings.thoughtLevel),
        options: params.settings.thoughtLevel.available.map((option) => ({
          value: option.value,
          name: option.label,
        })),
      },
      contextWindow: {
        tokens:
          params.settings.model.available.find(
            (option) =>
              formatModelPickerValue(option.ref) ===
              formatModelPickerValue(params.settings.model.current),
          )?.contextWindow ?? 0,
      },
    },
  ];
}

export function nibiPermissionRequestToNibiStreamEvent(
  taskId: string,
  request: NibiPermissionRequestParams,
): NibiStreamEvent {
  return permissionRequestToStreamEvent(taskId, request);
}

export function nibiUserInputRequestToNibiStreamEvent(
  taskId: string,
  request: NibiUserInputRequestParams,
): Extract<NibiStreamEvent, { type: "elicitation_request" }> {
  return userInputRequestToElicitationStreamEvent(taskId, request);
}

export function nibiUserInputResponseToNibiStreamEvent(
  taskId: string,
  response: {
    requestId: string;
    action: NibiUserInputResponse["action"];
    content?: Record<string, unknown>;
  },
): Extract<NibiStreamEvent, { type: "elicitation_response" }> {
  return userInputResponseToElicitationStreamEvent(taskId, response.requestId, response);
}

export function nibiSessionEventToNibiStreamEvents(params: {
  event: NibiSessionEvent;
  projectionMode?: NibiSessionProjectionMode;
  state?: NibiSessionEventProjectionState;
  taskId: string;
}): NibiStreamEvent[] {
  const { event, state, taskId, projectionMode = "active-live" } = params;
  const protocolTraceId = event.traceId ?? generateTraceId(taskId);
  const payload = asRecord(event.payload);
  const inputId = stringValue(payload.inputId);
  const queryId = stringValue(payload.queryId);
  const activePromptInputId = getActivePromptInputId(state, event.sessionId);
  const toolProjectionMemory = ensureProjectionToolMemory(state);
  const toolNameById = toolProjectionMemory?.toolNameById;
  // 修复原因：UI 消费的 traceId 表示一次用户输入到本轮回复结束的轮次标识。
  // runtime trace 只在没有 inputId 时兜底，保证同一轮 chunk、工具调用和 complete 归到同一组。
  const eventInputId = inputId ?? activePromptInputId;
  const traceId = eventInputId ?? protocolTraceId;
  const turnKey = `${event.sessionId}:${event.turnId ?? eventInputId ?? traceId}`;

  if (event.type === "turn.started") {
    state?.streamedTurnKeys?.delete(turnKey);
    rememberRewindControlTurn(state, turnKey, stringValue(payload.input));
    if (inputId) setActivePromptInputId(state, event.sessionId, inputId);
    const runStartedEvent: NibiStreamEvent = {
      type: "task_run_started",
      taskId,
      traceId,
      ...(eventInputId ? { inputId: eventInputId } : {}),
      ...(event.turnId ? { turnId: event.turnId } : {}),
      startedAt: event.timestamp,
    };
    const taskNotificationToolUpdate = backgroundTaskNotificationToolUpdateFromInput({
      input: stringValue(payload.input),
      taskId,
      traceId,
      inputId: eventInputId,
    });
    if (taskNotificationToolUpdate) return [runStartedEvent, taskNotificationToolUpdate];
    if (
      stringValue(payload.inputSource) === "goal-continuation" &&
      stringValue(payload.inputVisibility) === "model-only"
    ) {
      return [
        runStartedEvent,
        {
          type: "goal_iteration_started",
          taskId,
          traceId,
          ...(eventInputId ? { inputId: eventInputId } : {}),
          ...(event.turnId ? { turnId: event.turnId } : {}),
          ...(stringValue(payload.targetId) ? { targetId: stringValue(payload.targetId) } : {}),
          startedAt: event.timestamp,
        },
      ];
    }
    return [runStartedEvent];
  }

  const compactTimeline = mapCompactTimelinePayload(taskId, traceId, eventInputId, payload, {
    includePhase: true,
  });
  if (compactTimeline) {
    state?.streamedTurnKeys?.add(turnKey);
    return [compactTimeline];
  }

  const partTimeline = mapSyntheticTimelinePartPayload(taskId, traceId, eventInputId, payload);
  if (partTimeline) {
    state?.streamedTurnKeys?.add(turnKey);
    return [partTimeline];
  }

  const goalVerificationTimeline = mapGoalVerificationTimelinePayload(
    taskId,
    traceId,
    eventInputId,
    event.timestamp,
    payload,
  );
  if (goalVerificationTimeline) {
    state?.streamedTurnKeys?.add(turnKey);
    return [goalVerificationTimeline];
  }

  const modelStreaming = mapModelStreaming(
    taskId,
    traceId,
    eventInputId,
    payload,
    toolProjectionMemory,
    projectionMode,
  );
  const apiRetryClearEvent = takeProjectionApiRetryClearOnModelProgress(
    state,
    event.sessionId,
    taskId,
    traceId,
    eventInputId,
    payload,
  );
  if (modelStreaming) {
    if (modelStreaming.type === "agent_message_chunk") state?.streamedTurnKeys?.add(turnKey);
    return apiRetryClearEvent ? [apiRetryClearEvent, modelStreaming] : [modelStreaming];
  }
  if (apiRetryClearEvent) return [apiRetryClearEvent];

  switch (event.type) {
    case "tool.updated":
      return mapToolUpdated(taskId, traceId, eventInputId, payload, toolProjectionMemory, {
        deduplicateMaterializedInput: true,
      });
    case "permission.requested":
      if (stringValue(payload.toolCallId) && stringValue(payload.toolName)) {
        toolNameById?.set(
          stringValue(payload.toolCallId) ?? "",
          stringValue(payload.toolName) ?? "",
        );
      }
      // 修复原因：AskUserQuestion/ExitPlanMode 的 permission.requested 只是 runtime 等待态；
      // 真正的问题会从 interaction/requestUserInput 映射成 elicitation_request。
      if (isUserInputBackedPermissionToolName(stringValue(payload.toolName))) return [];
      return [
        permissionPayloadToStreamEvent(taskId, traceId, eventInputId, payload, {
          includeOrigin: true,
        }),
      ];
    case "permission.resolved":
      return permissionResolvedPayloadToStreamEvents(
        taskId,
        traceId,
        eventInputId,
        payload,
        toolNameById,
      );
    case "turn.steerQueued": {
      // 修复原因：desktop continuous 的 raw session event 不经过 service adapter；
      // 这里漏传 source 会把 ExitPlanMode 审批反馈误投影成普通手动 steer。
      const source = turnSteerSourceValue(payload.source);
      return [
        {
          type: "turn_steer_queued",
          taskId,
          traceId,
          ...(eventInputId ? { inputId: eventInputId } : {}),
          ...(queryId ? { queryId } : {}),
          pendingInputId: stringValue(payload.pendingInputId) ?? event.eventId,
          messageId: eventInputId,
          ...(turnSteerCommandKindValue(payload.commandKind)
            ? { commandKind: turnSteerCommandKindValue(payload.commandKind) }
            : {}),
          ...(source ? { source } : {}),
          targetTurnId: stringValue(payload.targetTurnId),
          content: stringValue(payload.input) ?? "",
          raw: payload,
        },
      ];
    }
    case "turn.steerDrained":
      return [
        {
          type: "turn_steer_status",
          taskId,
          traceId,
          ...(eventInputId ? { inputId: eventInputId } : {}),
          ...(stringArray(payload.queryIds).length > 0
            ? { queryIds: stringArray(payload.queryIds) }
            : {}),
          status: "drained",
          pendingInputIds: stringArray(payload.pendingInputIds),
          injectedMessageIds: stringArray(payload.injectedMessageIds),
          targetTurnId: stringValue(payload.targetTurnId),
          raw: payload,
        },
      ];
    case "turn.completed": {
      const events: NibiStreamEvent[] = [];
      const response = stringValue(payload.response);
      const isRewindControlTurn = state?.rewindControlTurnKeys?.has(turnKey) ?? false;
      if (response && !isRewindControlTurn && !state?.streamedTurnKeys?.has(turnKey)) {
        events.push({
          type: "agent_message_chunk",
          taskId,
          traceId,
          ...(eventInputId ? { inputId: eventInputId } : {}),
          content: response,
        });
      }
      events.push({
        type: "task_complete",
        taskId,
        traceId,
        ...(eventInputId ? { inputId: eventInputId } : {}),
        stopReason: stringValue(payload.resultType) ?? "complete",
        usage: usageFromPayload(payload.usage),
      });
      state?.streamingToolInputById?.clear();
      state?.rewindControlTurnKeys?.delete(turnKey);
      state?.streamedTurnKeys?.delete(turnKey);
      clearProjectionApiRetryState(state, event.sessionId);
      if (eventInputId) clearActivePromptInputId(state, event.sessionId, eventInputId);
      return events;
    }
    case "turn.failed": {
      state?.streamingToolInputById?.clear();
      state?.rewindControlTurnKeys?.delete(turnKey);
      state?.streamedTurnKeys?.delete(turnKey);
      clearProjectionApiRetryState(state, event.sessionId);
      if (eventInputId) clearActivePromptInputId(state, event.sessionId, eventInputId);
      const errorPayload = asRecord(payload.error);
      if (stringValue(payload.turnPhase) === "compact") {
        return [
          compactFailureToTimelineEvent(
            taskId,
            traceId,
            eventInputId,
            stringValue(errorPayload.message) ?? "NIBI compact failed",
          ),
        ];
      }
      // 修复原因：旧 turn.failed → task_error 投影只保留文案/code/detail，live telemetry
      // 无法看到 adapter 已确认的 provider/network 事实；校验后透传安全归因字段。
      const attribution = errorAttributionSchema.safeParse(errorPayload.attribution);
      return [
        {
          type: "task_error",
          taskId,
          traceId,
          ...(eventInputId ? { inputId: eventInputId } : {}),
          error: stringValue(errorPayload.message) ?? "NIBI session failed",
          code: stringValue(errorPayload.code) ?? stringValue(errorPayload.type),
          detail: stringValue(errorPayload.detail),
          ...(attribution.success ? { attribution: attribution.data } : {}),
        },
      ];
    }
    case "session.titleUpdated": {
      const title = stringValue(payload.title);
      return title
        ? [
            {
              type: "session_info_update",
              taskId,
              traceId,
              ...(eventInputId ? { inputId: eventInputId } : {}),
              title,
            },
          ]
        : [];
    }
    case "session.updated":
    case "streamRecovery.updated":
      // 修复原因：SSE 断流恢复的权威进度先通过 streamRecovery.updated 到达。
      // 只依赖后续 model_request_started 会让部分会话看不到输入栏重试次数。
      return trackProjectionApiRetryEvents(
        state,
        event.sessionId,
        mapSessionInfoLikePayload(taskId, traceId, eventInputId, event.eventId, payload, state),
      );
    default:
      return [];
  }
}
