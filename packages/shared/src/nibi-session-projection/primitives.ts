import { decodeCustomModelValue } from "../custom-model-value.js";
import {
  parseModelPickerValue as parseSharedModelSelection,
  type ModelSelection,
} from "../model-selection.js";
import type { NibiMessagePart, NibiMessageWithParts } from "../nibi-protocol-legacy-types.js";
import type { NibiSessionMode, NibiSessionStateSnapshot } from "../nibi-protocol/index.js";
import type {
  NibiContextCompactionTimelinePhase,
  NibiGoalVerificationTimelineMeta,
  NibiTaskMode,
  NibiTimelineStatus,
  NibiTimelineTrigger,
  NibiTurnSteerCommandKind,
  NibiTurnSteerSource,
} from "../nibi-task-types-core.js";

export const ASK_USER_QUESTION_TOOL_NAME = "AskUserQuestion";
export const EXIT_PLAN_MODE_TOOL_NAME = "ExitPlanMode";
export const EXIT_PLAN_MODE_APPROVAL_QUESTION = "Review this implementation plan.";
export const EXIT_PLAN_MODE_APPROVAL_APPROVE = "approve";

export function asRecord(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null ? (value as Record<string, unknown>) : {};
}

export function stringValue(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

export function numberValue(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

export function nonNegativeIntegerValue(value: unknown): number | undefined {
  return typeof value === "number" && Number.isInteger(value) && value >= 0 ? value : undefined;
}

export function positiveIntegerValue(value: unknown): number | undefined {
  return typeof value === "number" && Number.isInteger(value) && value > 0 ? value : undefined;
}

export function booleanValue(value: unknown): boolean | undefined {
  return typeof value === "boolean" ? value : undefined;
}

export function stringArray(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((item): item is string => typeof item === "string")
    : [];
}

export function parseJsonRecord(value: string): Record<string, unknown> | null {
  try {
    return asRecord(JSON.parse(value));
  } catch {
    return null;
  }
}

export function parseJsonObjectFromText(text: string): Record<string, unknown> | null {
  let unfenced = text.trim();
  if (unfenced.startsWith("```")) {
    unfenced = unfenced.slice(3);
    if (unfenced.slice(0, 4).toLowerCase() === "json") {
      unfenced = unfenced.slice(4);
    }
    unfenced = unfenced.trimStart();
  }
  if (unfenced.endsWith("```")) {
    unfenced = unfenced.slice(0, -3).trimEnd();
  }
  const start = unfenced.indexOf("{");
  const end = unfenced.lastIndexOf("}");
  if (start < 0 || end < start) {
    return null;
  }
  try {
    const parsed: unknown = JSON.parse(unfenced.slice(start, end + 1));
    return typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

export function isAskUserQuestionToolName(value: string | undefined): boolean {
  return value === ASK_USER_QUESTION_TOOL_NAME;
}

export function isExitPlanModeToolName(value: string | undefined): boolean {
  return value === EXIT_PLAN_MODE_TOOL_NAME;
}

export function isUserInputBackedPermissionToolName(value: string | undefined): boolean {
  return isAskUserQuestionToolName(value) || isExitPlanModeToolName(value);
}

export function isSubagentDispatchToolName(toolName: string | undefined): boolean {
  return toolName === "Agent" || toolName === "Task";
}

export function reasoningFromParts(parts: readonly NibiMessagePart[]): string | undefined {
  const text = parts
    .filter(
      (part): part is Extract<NibiMessagePart, { type: "reasoning" }> => part.type === "reasoning",
    )
    .map((part) => part.text)
    .join("");
  return text || undefined;
}

export function countTextLines(value: string): number {
  return value.length === 0 ? 0 : value.split(/\r\n|\r|\n/u).length;
}

export function inputPreviewKeys(input: unknown): string[] {
  return Object.keys(asRecord(input));
}

export function readStreamingToolInputStringField(
  record: Record<string, unknown>,
  keys: readonly string[],
): string | undefined {
  for (const key of keys) {
    const value = record[key];
    if (typeof value === "string") {
      return value;
    }
  }
  return undefined;
}

export function inferStreamingToolInputToolName(input: unknown): string | undefined {
  const record = asRecord(input);
  const filePath = readStreamingToolInputStringField(record, [
    "file_path",
    "filePath",
    "path",
    "target_path",
    "targetPath",
    "filename",
    "file",
  ]);
  if (!filePath) {
    return undefined;
  }
  if (
    readStreamingToolInputStringField(record, ["old_string", "oldString", "old_text", "oldText"])
  ) {
    return "Edit";
  }
  if (
    readStreamingToolInputStringField(record, [
      "content",
      "new_string",
      "newString",
      "new_text",
      "newText",
    ]) !== undefined
  ) {
    return "Write";
  }
  return undefined;
}

export function timelineStatusValue(value: unknown): NibiTimelineStatus | undefined {
  return value === "started" ||
    value === "retrying" ||
    value === "skipped" ||
    value === "completed" ||
    value === "failed" ||
    value === "interrupted"
    ? value
    : undefined;
}

export function timelineTriggerValue(value: unknown): NibiTimelineTrigger | undefined {
  return value === "manual" ||
    value === "auto" ||
    value === "reactive" ||
    value === "partial" ||
    value === "session_memory"
    ? value
    : undefined;
}

export function compactionPhaseValue(
  value: unknown,
): NibiContextCompactionTimelinePhase | undefined {
  return value === "standalone_turn" ||
    value === "pre_request" ||
    value === "mid_turn" ||
    value === "reactive"
    ? value
    : undefined;
}

export function turnSteerSourceValue(value: unknown): NibiTurnSteerSource | undefined {
  return value === "plan_approval_feedback" || value === "workflow_refine_feedback"
    ? value
    : undefined;
}

export function turnSteerCommandKindValue(value: unknown): NibiTurnSteerCommandKind | undefined {
  return value === "sendGoalCommand" || value === "sendText" || value === "compact"
    ? value
    : undefined;
}

export function goalVerificationTimelineStatusValue(
  value: unknown,
): NibiGoalVerificationTimelineMeta["status"] | undefined {
  return value === "started" ||
    value === "completed" ||
    value === "failed_closed" ||
    value === "cancelled"
    ? value
    : undefined;
}

export function parseProjectionModelPickerValue(value: string): ModelSelection {
  const customModel = decodeCustomModelValue(value);
  if (customModel?.providerId && customModel.modelName) {
    // UI 自定义模型值是展示态 custom:provider:model，
    // NIBI Protocol 必须收到严格的 providerId/modelId 结构。
    return {
      providerId: customModel.providerId,
      modelId: customModel.modelName,
    };
  }
  return parseSharedModelSelection(value);
}

export function toNibiTaskMode(mode: NibiTaskMode | undefined): NibiSessionMode | undefined {
  switch (mode) {
    case "plan":
      return "plan";
    case "edit":
      // automation UI 保存的“自动编辑”使用 canonical edit。旧映射漏掉该值，
      // 调用方的 ?? build 会把权限模式静默降级成“变更前确认”。
      return "edit";
    case "guarded":
      return "guarded";
    case "yolo":
    case "bypassPermissions":
    case "dontAsk":
      return "yolo";
    case "auto":
      return "auto";
    case "build":
    case "default":
    case "acceptEdits":
    case "autoEdit":
      return "build";
    default:
      return undefined;
  }
}

export function fromNibiMode(mode: NibiSessionMode): NibiTaskMode {
  return mode === "build" ? "build" : mode;
}

export function resolveLatestMessageModelSelection(
  messages: readonly NibiMessageWithParts[],
): ModelSelection | undefined {
  for (let index = messages.length - 1; index >= 0; index -= 1) {
    const model = messages[index]?.info.model;
    if (model) {
      return model;
    }
  }
  return undefined;
}

export function resolveTaskMetaModelSelectionFromSnapshot(
  snapshot: Pick<NibiSessionStateSnapshot, "messages" | "settings">,
): ModelSelection | undefined {
  // 历史 resume 被错误 runtimeModel 覆盖时，settings.current 会变成 app 当前默认模型，
  // 但消息 info.model 仍记录真实使用的模型。task meta 会作为下次冷恢复 hint，
  // 因此优先用最近消息模型让已污染的历史记录自愈。
  return resolveLatestMessageModelSelection(snapshot.messages) ?? snapshot.settings.model.current;
}
