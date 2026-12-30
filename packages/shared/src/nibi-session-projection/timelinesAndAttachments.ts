import type { NibiBackgroundTaskNotificationInfo } from "../background-task-notifications.js";
import { getConversationMessageProjectionPolicy } from "../conversation-message-projection-policy.js";
import { formatModelPickerValue } from "../model-selection.js";
import {
  textFromNibiMessageParts,
  type NibiMessagePart,
  type NibiMessageWithParts,
} from "../nibi-protocol-legacy-types.js";
import type { NibiSessionStateSnapshot } from "../nibi-protocol/index.js";
import type {
  InputId,
  NibiContextCompactionTimelineMeta,
  NibiPersistedMessage,
  NibiPersistedMessagePart,
  NibiPersistedToolCall,
  NibiPromptAttachment,
  NibiStreamEvent,
  NibiTimelineMeta,
  TraceId,
} from "../nibi-task-types-core.js";
import {
  asRecord,
  booleanValue,
  compactionPhaseValue,
  numberValue,
  reasoningFromParts,
  stringValue,
  timelineStatusValue,
  timelineTriggerValue,
} from "./primitives.js";
import { mapToolPart } from "./toolsAndInteractions.js";

export interface PromptAttachmentProjectionOptions {
  includePdfKind?: boolean;
  /**
   * task adapter 的兼容投影沿用原正则口径：只接受 `data:<非空 mediatype>;base64,<单行 payload>`；
   * UI 连续会话投影用原宽松口径（允许空 mediatype、附加参数与多行 payload）。
   * 两侧原文实现本就不同，合并时按调用方各自保留。
   */
  strictDataUrlBase64?: boolean;
}

export interface CompactionTimelineProjectionOptions {
  includePhase?: boolean;
}

export interface PersistedMessageProjectionOptions {
  userAttachmentsOnly?: boolean;
  respectTimelineOnlyPolicy?: boolean;
  includePdfAttachmentKind?: boolean;
  strictAttachmentDataUrlBase64?: boolean;
  includeCompactionPhase?: boolean;
  includeTimelinePart?: boolean;
}

export function mapPromptAttachmentsFromParts(
  parts: readonly NibiMessagePart[],
  options?: PromptAttachmentProjectionOptions,
): NibiPromptAttachment[] | undefined {
  const attachments = parts
    .filter((part): part is Extract<NibiMessagePart, { type: "file" }> => part.type === "file")
    .map((part) => mapPromptAttachmentFromFilePart(part, options))
    .filter((attachment): attachment is NibiPromptAttachment => attachment !== undefined);
  return attachments.length > 0 ? attachments : undefined;
}

export function mapPromptAttachmentFromFilePart(
  part: Extract<NibiMessagePart, { type: "file" }>,
  options?: PromptAttachmentProjectionOptions,
): NibiPromptAttachment | undefined {
  const mimeType = part.mime || "application/octet-stream";
  const metadata = asRecord(part.metadata);
  const filename = part.filename?.trim() || filenameFromPathLike(part.url) || "attachment";
  const sizeBytes = numberValue(metadata.sizeBytes);
  const dataBase64 = dataBase64FromDataUrl(part.url, {
    strict: options?.strictDataUrlBase64,
  });
  const localPath = localPathFromAttachmentPart(part.url, metadata);

  // Bugfix: desktop-continuous 历史恢复走 session projection，不经过 legacy task adapter。
  // file part 若不反投影成 attachments，用户发送过的图片/文件会在恢复 UI 里消失。
  if (mimeType.startsWith("image/")) {
    return {
      kind: "image",
      filename,
      mimeType,
      ...(sizeBytes !== undefined ? { sizeBytes } : {}),
      ...(dataBase64 ? { dataBase64 } : {}),
      ...(localPath ? { localPath } : {}),
    };
  }
  if (mimeType.startsWith("audio/")) {
    return {
      kind: "audio",
      filename,
      mimeType,
      ...(dataBase64 ? { dataBase64 } : {}),
      ...(localPath ? { localPath } : {}),
    };
  }
  if (mimeType.startsWith("video/")) {
    return {
      kind: "video",
      filename,
      mimeType,
      ...(sizeBytes !== undefined ? { sizeBytes } : {}),
      ...(dataBase64 ? { dataBase64 } : {}),
      ...(localPath ? { localPath } : {}),
    };
  }
  if (
    options?.includePdfKind &&
    mimeType.split(";", 1)[0]?.trim().toLowerCase() === "application/pdf"
  ) {
    return {
      kind: "pdf",
      filename,
      mimeType: "application/pdf",
      ...(sizeBytes !== undefined ? { sizeBytes } : {}),
      ...(dataBase64 ? { dataBase64 } : {}),
      ...(localPath ? { localPath } : {}),
    };
  }
  const preview = asRecord(metadata.preview);
  const textContent = !localPath ? stringValue(preview.text) : undefined;
  return {
    kind: "file",
    filename,
    mimeType,
    sizeBytes: sizeBytes ?? 0,
    ...(dataBase64 ? { dataBase64 } : {}),
    ...(textContent !== undefined ? { textContent } : {}),
    ...(localPath ? { localPath } : {}),
  };
}

function dataBase64FromDataUrl(value: string, options?: { strict?: boolean }): string | undefined {
  if (options?.strict) {
    const match = /^data:[^;,]+;base64,(.*)$/i.exec(value);
    return match?.[1] || undefined;
  }
  const commaIndex = value.indexOf(",");
  if (value.slice(0, "data:".length).toLowerCase() !== "data:" || commaIndex < 0) {
    return undefined;
  }
  const headerParts = value.slice("data:".length, commaIndex).split(";");
  if (headerParts.at(-1)?.trim().toLowerCase() !== "base64") return undefined;
  return value.slice(commaIndex + 1) || undefined;
}

export function localPathFromAttachmentPart(
  url: string,
  metadata: Record<string, unknown>,
): string | undefined {
  const originalUrl = stringValue(metadata.originalUrl);
  if (originalUrl && isAbsolutePathLike(originalUrl)) {
    return originalUrl;
  }
  return isAbsolutePathLike(url) ? url : undefined;
}

export function isAbsolutePathLike(value: string): boolean {
  return value.startsWith("/") || /^[A-Za-z]:[\\/]/u.test(value) || value.startsWith("\\\\");
}

export function filenameFromPathLike(value: string): string | undefined {
  if (value.startsWith("data:")) {
    return undefined;
  }
  const pathPart = value.split(/[?#]/u)[0] ?? "";
  const segments = pathPart.split(/[\\/]/u).filter(Boolean);
  const filename = segments.at(-1)?.trim();
  return filename && !filename.includes("://") ? filename : undefined;
}

export function extractSyntheticTimelineFromTextPart(
  part: Extract<NibiMessagePart, { type: "text" }>,
): NibiTimelineMeta | undefined {
  const metadata = part.metadata;
  if (!metadata || typeof metadata !== "object") return undefined;
  const forkContext = (metadata as Record<string, unknown>)["forkContext"];
  if (!forkContext || typeof forkContext !== "object") return undefined;
  const ctx = forkContext as Record<string, unknown>;
  if (ctx["kind"] !== "session_fork") return undefined;
  const parentSessionId = typeof ctx["parentSessionId"] === "string" ? ctx["parentSessionId"] : "";
  const targetMessageId = typeof ctx["targetMessageId"] === "string" ? ctx["targetMessageId"] : "";
  const targetCheckpointId =
    typeof ctx["targetCheckpointId"] === "string" ? ctx["targetCheckpointId"] : undefined;
  if (!parentSessionId || !targetMessageId) return undefined;
  return {
    version: 1,
    kind: "synthetic",
    type: "session_fork",
    display: "separator",
    parentSessionId,
    targetMessageId,
    ...(targetCheckpointId ? { targetCheckpointId } : {}),
    ...(typeof ctx["restoredFileCount"] === "number"
      ? { restoredFileCount: ctx["restoredFileCount"] }
      : {}),
  };
}

export function synthesizeTimelineFromTimelinePart(
  part: Extract<NibiMessagePart, { type: "timeline" }>,
): NibiTimelineMeta | undefined {
  if (part.timelineType !== "session_fork") {
    return undefined;
  }
  if (!part.parentSessionId || !part.targetMessageId) {
    return undefined;
  }
  return {
    version: 1,
    kind: "synthetic",
    type: "session_fork",
    display: "separator",
    parentSessionId: part.parentSessionId,
    targetMessageId: part.targetMessageId,
    ...(part.targetCheckpointId ? { targetCheckpointId: part.targetCheckpointId } : {}),
    ...(typeof part.restoredFileCount === "number"
      ? { restoredFileCount: part.restoredFileCount }
      : {}),
  };
}

export function synthesizeCompactionTimeline(
  part: Extract<NibiMessagePart, { type: "compaction" }>,
  options?: CompactionTimelineProjectionOptions,
): NibiTimelineMeta | undefined {
  const metadata = asRecord(part.metadata);
  const operationId = stringValue(metadata.operationId) ?? part.partId;
  const status = timelineStatusValue(metadata.timelineStatus);
  if (!status && !part.summaryMessageId) {
    // 修复原因：compact 成功后 summary user message 也会携带 compaction 元数据，
    // 但它只是模型上下文边界，不是 UI timeline。只有 lifecycle part 才渲染横线。
    return undefined;
  }
  const trigger = timelineTriggerValue(metadata.trigger) ?? (part.auto ? "auto" : "manual");
  const replace = booleanValue(metadata.replace);
  const reason = part.reason ?? stringValue(metadata.reason);
  const boundaryId = stringValue(metadata.boundaryId) ?? part.summaryMessageId;
  const summaryMessageId = part.summaryMessageId ?? stringValue(metadata.summaryMessageId);
  const preCompactTokenCount = numberValue(metadata.preCompactTokenCount);
  const postCompactTokenCount = numberValue(metadata.postCompactTokenCount);
  const truePostCompactTokenCount = numberValue(metadata.truePostCompactTokenCount);
  const attempt = numberValue(metadata.attempt);
  const maxAttempts = numberValue(metadata.maxAttempts);
  const phase = options?.includePhase ? compactionPhaseValue(metadata.phase) : undefined;
  const startedAt = numberValue(metadata.startedAt);
  const endedAt = numberValue(metadata.endedAt);
  return {
    version: 1,
    kind: "synthetic",
    type: "context_compaction",
    operationId,
    status: status ?? "completed",
    trigger,
    display: "separator",
    ...(replace !== undefined ? { replace } : {}),
    ...(reason ? { reason } : {}),
    ...(boundaryId ? { boundaryId } : {}),
    ...(summaryMessageId ? { summaryMessageId } : {}),
    ...(preCompactTokenCount !== undefined ? { preCompactTokenCount } : {}),
    ...(postCompactTokenCount !== undefined ? { postCompactTokenCount } : {}),
    ...(truePostCompactTokenCount !== undefined ? { truePostCompactTokenCount } : {}),
    ...(attempt !== undefined ? { attempt } : {}),
    ...(maxAttempts !== undefined ? { maxAttempts } : {}),
    ...(phase ? { phase } : {}),
    ...(startedAt !== undefined ? { startedAt } : {}),
    ...(endedAt !== undefined ? { endedAt } : {}),
  };
}

export function compactTimelineMetaFromPayload(
  payload: Record<string, unknown>,
  inputId: InputId | undefined,
  options?: CompactionTimelineProjectionOptions,
): NibiContextCompactionTimelineMeta | null {
  const operationId = stringValue(payload.operationId);
  const status = timelineStatusValue(payload.status ?? payload.timelineStatus);
  if (!operationId || !status) {
    return null;
  }
  const trigger = timelineTriggerValue(payload.trigger) ?? "manual";
  const replace = booleanValue(payload.replace);
  const reason = stringValue(payload.reason);
  const boundaryId = stringValue(payload.boundaryId);
  const summaryMessageId = stringValue(payload.summaryMessageId);
  const preCompactTokenCount = numberValue(payload.preCompactTokenCount);
  const postCompactTokenCount = numberValue(payload.postCompactTokenCount);
  const truePostCompactTokenCount = numberValue(payload.truePostCompactTokenCount);
  const attempt = numberValue(payload.attempt);
  const maxAttempts = numberValue(payload.maxAttempts);
  const phase = options?.includePhase ? compactionPhaseValue(payload.phase) : undefined;
  const startedAt = numberValue(payload.startedAt);
  const endedAt = numberValue(payload.endedAt);
  return {
    version: 1,
    kind: "synthetic",
    type: "context_compaction",
    operationId,
    status,
    trigger,
    display: "separator",
    ...(inputId ? { inputId } : {}),
    ...(replace !== undefined ? { replace } : {}),
    ...(reason ? { reason } : {}),
    ...(boundaryId ? { boundaryId } : {}),
    ...(summaryMessageId ? { summaryMessageId } : {}),
    ...(preCompactTokenCount !== undefined ? { preCompactTokenCount } : {}),
    ...(postCompactTokenCount !== undefined ? { postCompactTokenCount } : {}),
    ...(truePostCompactTokenCount !== undefined ? { truePostCompactTokenCount } : {}),
    ...(attempt !== undefined ? { attempt } : {}),
    ...(maxAttempts !== undefined ? { maxAttempts } : {}),
    ...(phase ? { phase } : {}),
    ...(startedAt !== undefined ? { startedAt } : {}),
    ...(endedAt !== undefined ? { endedAt } : {}),
  };
}

export function mapCompactTimelinePayload(
  taskId: string,
  traceId: TraceId,
  inputId: InputId | undefined,
  payload: Record<string, unknown>,
  options?: CompactionTimelineProjectionOptions,
): Extract<NibiStreamEvent, { type: "agent_message_chunk" }> | null {
  const timeline = compactTimelineMetaFromPayload(payload, inputId, options);
  if (!timeline) {
    return null;
  }
  const messageId = stringValue(payload.messageId);
  return {
    type: "agent_message_chunk",
    taskId,
    traceId,
    ...(inputId ? { inputId } : {}),
    ...(messageId ? { messageId } : {}),
    // Bugfix: compact lifecycle 是结构化状态事件，不是 assistant 正文。
    // 即使上游误带 text，也不能把内部 summary/prompt 投影到聊天区。
    content: "",
    nibiTimeline: timeline,
  };
}

export function mapSyntheticTimelinePartPayload(
  taskId: string,
  traceId: TraceId,
  inputId: InputId | undefined,
  payload: Record<string, unknown>,
  options?: { preserveTextContent?: boolean },
): Extract<NibiStreamEvent, { type: "agent_message_chunk" }> | null {
  const part = asRecord(payload.part);
  if (part.type !== "text") {
    return null;
  }
  const timeline = extractSyntheticTimelineFromTextPart(
    part as Extract<NibiMessagePart, { type: "text" }>,
  );
  if (!timeline) {
    return null;
  }
  const messageId = stringValue(part.messageId) ?? stringValue(payload.messageId);
  return {
    type: "agent_message_chunk",
    taskId,
    traceId,
    ...(inputId ? { inputId } : {}),
    ...(messageId ? { messageId } : {}),
    content: options?.preserveTextContent ? (stringValue(part.text) ?? "") : "",
    // Bugfix: fork notice 是 part.upserted 里的结构化 synthetic text，不是模型正文 delta。
    // 这里提前投成 timeline divider，避免 UI 按普通消息渲染后丢掉横线。
    nibiTimeline: timeline,
  };
}

export function compactFailureToTimelineEvent(
  taskId: string,
  traceId: TraceId,
  inputId: InputId | undefined,
  reason: string,
): Extract<NibiStreamEvent, { type: "agent_message_chunk" }> {
  return {
    type: "agent_message_chunk",
    taskId,
    traceId,
    ...(inputId ? { inputId } : {}),
    content: "",
    nibiTimeline: {
      version: 1,
      kind: "synthetic",
      type: "context_compaction",
      operationId: `compact-failed-${inputId ?? traceId}`,
      status: /abort|cancel|interrupt|stop/i.test(reason) ? "interrupted" : "failed",
      trigger: "manual",
      display: "separator",
      ...(inputId ? { inputId } : {}),
      reason,
      endedAt: Date.now(),
    },
  };
}

export function projectNibiMessageToPersistedMessage(
  message: NibiMessageWithParts,
  goalIteration?: number,
  backgroundTaskNotifications?: ReadonlyMap<string, NibiBackgroundTaskNotificationInfo>,
  options?: PersistedMessageProjectionOptions,
): NibiPersistedMessage {
  const tools: NibiPersistedToolCall[] = [];
  const parts: NibiPersistedMessagePart[] = [];
  const attachments =
    !options?.userAttachmentsOnly || message.info.role === "user"
      ? mapPromptAttachmentsFromParts(message.parts, {
          includePdfKind: options?.includePdfAttachmentKind,
          strictDataUrlBase64: options?.strictAttachmentDataUrlBase64,
        })
      : undefined;
  const projectionPolicy =
    options?.respectTimelineOnlyPolicy && message.info.role === "user"
      ? getConversationMessageProjectionPolicy(message)
      : "realUserInput";
  let syntheticTimeline: NibiTimelineMeta | undefined;
  for (const part of message.parts) {
    if (part.type === "text") {
      // fork notice 等结构化 synthetic 消息把 timeline meta 写在 part.metadata 上；
      // 持久化层不带 metadata 字段，所以提取一份挂到 message 级别供 UI 渲染分隔条。
      if (!syntheticTimeline) {
        syntheticTimeline = extractSyntheticTimelineFromTextPart(part);
      }
    } else if (part.type === "compaction" && !syntheticTimeline) {
      syntheticTimeline = synthesizeCompactionTimeline(part, {
        includePhase: options?.includeCompactionPhase,
      });
    } else if (options?.includeTimelinePart && part.type === "timeline" && !syntheticTimeline) {
      // compact 的模型 summary/timelineText 属于 agent 内部上下文，不能作为正文透出。
      // 持久化恢复只从结构化字段合成横线，展示文案由 UI/TUI 本地 i18n 决定。
      syntheticTimeline = synthesizeTimelineFromTimelinePart(part);
    }
  }
  for (const part of message.parts) {
    if (part.type === "text") {
      if (projectionPolicy !== "timelineOnly") {
        parts.push({ type: "content", content: part.text });
      }
    } else if (part.type === "reasoning") {
      parts.push({ type: "thought", content: part.text });
    } else if (part.type === "tool") {
      const toolIndex = tools.length;
      tools.push(mapToolPart(part, backgroundTaskNotifications));
      parts.push({ type: "tool-call", toolIndex });
    }
  }
  return {
    id: message.info.messageId,
    role: message.info.role,
    content: projectionPolicy === "timelineOnly" ? "" : textFromNibiMessageParts(message.parts),
    timestamp: message.info.time.created,
    // 未绑定恢复的历史消息可以没有模型来源；展示消息不能依赖可执行选型。
    // 未绑定恢复仍需呈现完整历史，不能为缺失的消息来源补默认模型。
    model: message.info.model ? formatModelPickerValue(message.info.model) : undefined,
    ...(syntheticTimeline ? { syntheticTimeline } : {}),
    ...(attachments ? { attachments } : {}),
    ...(message.info.role === "assistant"
      ? {
          ...(goalIteration ? { goalIteration } : {}),
          durationMs: message.info.time.completed
            ? message.info.time.completed - message.info.time.created
            : undefined,
          thought: reasoningFromParts(message.parts),
          tools: tools.length > 0 ? tools : undefined,
          parts: parts.length > 0 ? parts : undefined,
        }
      : {}),
  };
}

export function addSessionForkSnapshotFallback(
  messages: NibiPersistedMessage[],
  snapshot: NibiSessionStateSnapshot,
): NibiPersistedMessage[] {
  const parentSessionId = snapshot.session.parentSessionId;
  if (
    !parentSessionId ||
    messages.some((message) => message.syntheticTimeline?.type === "session_fork")
  ) {
    return messages;
  }
  return [
    ...messages,
    {
      id: `nibi-timeline-fork-${parentSessionId}-`,
      role: "user",
      content: "",
      timestamp: snapshot.session.createdAt,
      // Bugfix: 旧的纯对话 fork 没有落库 synthetic notice，只能从 session.parentSessionId
      // 恢复一个不可跳转的分割线，避免历史 fork 会话完全看不到来源边界。
      syntheticTimeline: {
        version: 1,
        kind: "synthetic",
        type: "session_fork",
        display: "separator",
        parentSessionId,
        targetMessageId: "",
      },
    },
  ];
}
