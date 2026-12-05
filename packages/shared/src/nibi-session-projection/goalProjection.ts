import type { NibiSessionStateSnapshot } from "../nibi-protocol/index.js";
import { getNibiGoalActiveIterationCount } from "../nibi-session-visible-content.js";
import type {
  InputId,
  NibiGoalVerification,
  NibiGoalVerificationTimelineMeta,
  NibiPersistedMessage,
  NibiPlanStep,
  NibiStreamEvent,
  NibiTaskGoal,
  NibiTaskGoalStats,
  NibiTaskTargetChangedAction,
  NibiTodoGroup,
  TraceId,
} from "../nibi-task-types-core.js";
import {
  asRecord,
  goalVerificationTimelineStatusValue,
  numberValue,
  parseJsonObjectFromText,
  positiveIntegerValue,
  stringValue,
} from "./primitives.js";

export function goalVerificationTimelineIdentityKey(
  item: Extract<NibiGoalVerificationTimelineMeta, { type: "goal_verification" }>,
): string {
  return typeof item.goalIteration === "number"
    ? `${item.targetId}:${item.goalIteration}`
    : `verification:${item.verificationId}`;
}

export function goalVerificationTimelineMessageId(
  item: Extract<NibiGoalVerificationTimelineMeta, { type: "goal_verification" }>,
): string {
  return typeof item.goalIteration === "number"
    ? `nibi-goal-verification-${item.targetId}-${item.goalIteration}`
    : `nibi-goal-verification-${item.verificationId}`;
}

export function findPersistedMessageIndexById(
  messages: readonly NibiPersistedMessage[],
  messageId: string,
): number {
  return messages.findIndex(
    (message) => message.id === messageId || message.mergedMessageIds?.includes(messageId) === true,
  );
}

function goalVerificationAnchorInsertIndex(
  messages: readonly NibiPersistedMessage[],
  anchorIndex: number,
): number {
  let index = anchorIndex + 1;
  while (
    index < messages.length &&
    messages[index]?.syntheticTimeline?.type === "goal_verification"
  ) {
    index += 1;
  }
  return index;
}

function timestampInsertIndex(
  messages: readonly NibiPersistedMessage[],
  timestamp: number,
): number {
  const index = messages.findIndex((message) => message.timestamp > timestamp);
  return index >= 0 ? index : messages.length;
}

export function insertGoalVerificationTimelineMessages(
  messages: NibiPersistedMessage[],
  timelineMessages: NibiPersistedMessage[],
): NibiPersistedMessage[] {
  const result = [...messages];
  for (const message of [...timelineMessages].sort(
    (left, right) => left.timestamp - right.timestamp,
  )) {
    const timeline = message.syntheticTimeline;
    const anchorIndex =
      timeline?.type === "goal_verification" && timeline.anchorAssistantMessageId
        ? findPersistedMessageIndexById(result, timeline.anchorAssistantMessageId)
        : -1;
    if (anchorIndex >= 0) {
      result.splice(goalVerificationAnchorInsertIndex(result, anchorIndex), 0, message);
      continue;
    }
    result.splice(timestampInsertIndex(result, message.timestamp), 0, message);
  }
  return result;
}

export function addGoalVerificationTimelineSnapshotFallback(
  messages: NibiPersistedMessage[],
  snapshot: NibiSessionStateSnapshot,
): NibiPersistedMessage[] {
  const timeline = snapshot.runtime.goalVerificationTimeline ?? [];
  if (timeline.length === 0) {
    return messages;
  }
  const existingIds = new Set(
    messages
      .map((message) =>
        message.syntheticTimeline?.type === "goal_verification"
          ? goalVerificationTimelineIdentityKey(message.syntheticTimeline)
          : null,
      )
      .filter((id): id is string => Boolean(id)),
  );
  const timelineMessages = timeline
    .filter((item) => !existingIds.has(goalVerificationTimelineIdentityKey(item)))
    .map<NibiPersistedMessage>((item) => ({
      id: goalVerificationTimelineMessageId(item),
      role: "assistant",
      content: "",
      timestamp: item.startedAt ?? item.updatedAt,
      // 修复原因：goal verifier lifecycle 是 agent event-store 持久事实，不在 message history 内；
      // snapshot 恢复时必须按 target+iteration 和 anchor 补成边界 divider，避免同一轮校验重复追加或漂到下一轮。
      syntheticTimeline: item,
    }));
  if (timelineMessages.length === 0) {
    return messages;
  }
  return insertGoalVerificationTimelineMessages(messages, timelineMessages);
}

export function normalizeGoalVerificationTimelineMessageOrder(
  messages: NibiPersistedMessage[],
): NibiPersistedMessage[] {
  const timelineMessages = messages.filter(
    (message) => message.syntheticTimeline?.type === "goal_verification",
  );
  if (timelineMessages.length === 0) {
    return messages;
  }
  // 修复原因：agent history 里已经持久化的 goal verifier divider 可能晚于下一条
  // user query 才到达；snapshot projection 必须重新按 anchor 归位，不能只修 fallback divider。
  return insertGoalVerificationTimelineMessages(
    messages.filter((message) => message.syntheticTimeline?.type !== "goal_verification"),
    timelineMessages,
  );
}

export function getSnapshotGoalActiveIterationCount(snapshot: NibiSessionStateSnapshot): number {
  const targetId = snapshot.projection.target?.targetId;
  const timeline =
    snapshot.runtime.goalVerificationTimeline?.filter(
      (item) => !targetId || item.targetId === targetId,
    ) ?? [];
  return getNibiGoalActiveIterationCount({
    targetStatus: snapshot.projection.target?.status ?? null,
    timeline,
  });
}

export function isNibiTaskGoalStatus(status: string | undefined): status is NibiTaskGoal["status"] {
  return (
    status === "active" ||
    status === "paused" ||
    status === "budget_limited" ||
    status === "complete"
  );
}

export function fromNibiGoal(
  goal: unknown,
  options?: { includeActiveRunFields?: boolean },
): NibiTaskGoal {
  const record = asRecord(goal);
  const time = asRecord(record.time);
  const status = stringValue(record.status);
  return {
    sessionID: stringValue(record.sessionID) ?? stringValue(record.sessionId) ?? "",
    targetID: stringValue(record.targetID) ?? stringValue(record.targetId) ?? "",
    objective: stringValue(record.objective) ?? "",
    summaryTitle: stringValue(record.summaryTitle) ?? null,
    status: isNibiTaskGoalStatus(status) ? status : "active",
    tokenBudget: typeof record.tokenBudget === "number" ? record.tokenBudget : null,
    tokensUsed: numberValue(record.tokensUsed) ?? 0,
    timeUsedSeconds: numberValue(record.timeUsedSeconds) ?? 0,
    ...(options?.includeActiveRunFields
      ? {
          activeInputId: stringValue(record.activeInputId) ?? null,
          activeRunStartedAtMs: numberValue(record.activeRunStartedAtMs) ?? null,
          activeRunLastSeenAtMs: numberValue(record.activeRunLastSeenAtMs) ?? null,
        }
      : {}),
    time: {
      created: numberValue(time.created) ?? numberValue(record.createdAt) ?? 0,
      updated: numberValue(time.updated) ?? numberValue(record.updatedAt) ?? 0,
    },
  };
}

export function sessionTodosToPlanSteps(
  todos: NibiSessionStateSnapshot["todos"],
): NibiPlanStep[] | null {
  if (!todos || todos.length === 0) {
    return null;
  }
  return todos.map((todo, index) => ({
    id: `todo-${index}`,
    status: todo.status,
    title: todo.content,
  }));
}

export function sessionGoalStatsToRuntime(
  stats: NibiSessionStateSnapshot["goalStats"],
): NibiTaskGoalStats | null {
  return stats ? { ...stats } : null;
}

export function sessionTodoGroupsToRuntime(
  groups: NibiSessionStateSnapshot["todoGroups"],
): NibiTodoGroup[] | null {
  if (!groups || groups.length === 0) {
    return null;
  }
  return groups.map((group) => ({
    id: group.id,
    source: group.source,
    ...(group.goalIteration ? { goalIteration: group.goalIteration } : {}),
    ...(group.targetId ? { targetId: group.targetId } : {}),
    ...(group.startedAt ? { startedAt: group.startedAt } : {}),
    ...(group.updatedAt ? { updatedAt: group.updatedAt } : {}),
    todos: group.todos.map((todo, index) => ({
      id: `${group.id}-todo-${index}`,
      status: todo.status,
      title: todo.content,
    })),
  }));
}

export function normalizeTargetChangedAction(
  action: string | undefined,
): NibiTaskTargetChangedAction {
  switch (action) {
    case "status_updated":
    case "cleared":
    case "usage_accounted":
    case "run_started":
    case "run_finished":
    case "summary_updated":
      return action;
    case "set":
    default:
      return "set";
  }
}

export function goalVerificationFromRecord(
  record: Record<string, unknown>,
): NibiGoalVerification | null {
  const reason = stringValue(record.reason)?.trim();
  if (!reason) {
    return null;
  }
  const nextAction = stringValue(record.nextAction)?.trim();
  return {
    ...(nextAction ? { nextAction } : {}),
    passed: record.passed === true,
    reason,
  };
}

export function goalVerificationFromPayload(
  payload: Record<string, unknown>,
): Extract<NibiStreamEvent, { type: "goal_verification_update" }>["verification"] | null {
  if (stringValue(payload.querySource) !== "target_completion_verification") {
    return null;
  }
  const content = stringValue(payload.content);
  if (!content) {
    return null;
  }
  const parsed = parseJsonObjectFromText(content);
  if (!parsed) {
    // 修复原因：历史/实时投影可能只拿到 verifier 的原始模型文本；格式错误属于裁判链路故障，
    // 与 contracts 层保持 fail-open，避免恢复后又把已完成 goal 显示成未完成。
    return {
      passed: true,
      reason: "The completion verifier did not return valid JSON.",
    };
  }
  const reason =
    stringValue(parsed.reason)?.trim() ||
    "The completion verifier could not confirm that every goal requirement is complete.";
  const nextAction = stringValue(parsed.nextAction)?.trim();
  return {
    ...(nextAction ? { nextAction } : {}),
    passed: parsed.passed === true,
    reason,
  };
}

export function mapGoalVerificationTimelinePayload(
  taskId: string,
  traceId: TraceId,
  inputId: InputId | undefined,
  timestamp: number,
  payload: Record<string, unknown>,
): Extract<NibiStreamEvent, { type: "agent_message_chunk" }> | null {
  const targetId = stringValue(payload.targetId);
  const verificationId = stringValue(payload.verificationId);
  const status = goalVerificationTimelineStatusValue(payload.status);
  if (!targetId || !verificationId || !status) {
    return null;
  }
  const verification = goalVerificationFromRecord(asRecord(payload.verification));
  const goalIteration = positiveIntegerValue(payload.goalIteration);
  const anchorAssistantMessageId = stringValue(payload.anchorAssistantMessageId);
  const anchorTurnId = stringValue(payload.anchorTurnId);
  const startedAt =
    numberValue(payload.startedAt) ?? (status === "started" ? timestamp : undefined);
  const timeline: NibiGoalVerificationTimelineMeta = {
    version: 1,
    kind: "synthetic",
    type: "goal_verification",
    display: "separator",
    targetId,
    verificationId,
    status,
    ...(verification ? { verification } : {}),
    ...(goalIteration ? { goalIteration } : {}),
    ...(anchorAssistantMessageId ? { anchorAssistantMessageId } : {}),
    ...(anchorTurnId ? { anchorTurnId } : {}),
    ...(startedAt !== undefined ? { startedAt } : {}),
    updatedAt: timestamp,
  };
  return {
    type: "agent_message_chunk",
    taskId,
    traceId,
    ...(inputId ? { inputId } : {}),
    messageId: goalVerificationTimelineMessageId(timeline),
    content: "",
    nibiTimeline: timeline,
  };
}
