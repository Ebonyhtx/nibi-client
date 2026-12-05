import type {
  NibiPersistedMessage,
  NibiPersistedMessagePart,
  NibiPersistedToolCall,
  NibiStreamEvent,
  NibiTaskMeta,
} from "@nibi/shared";
import { asRecord, stringValue } from "@nibi/shared/nibi-session-projection";
import { taskKey, type LiveToolProjection, type ServiceLogger, type TaskTarget } from "./types.js";

const MAX_LIVE_TOOL_PROJECTION_TASKS = 128;
const MAX_LIVE_TOOL_PROJECTION_TOOLS_PER_TASK = 2000;

function normalizeLiveToolRaw(
  raw: unknown,
  toolId: string,
  parentToolUseId: string | null | undefined,
): unknown {
  const rawRecord = asRecord(raw);
  const rawBase = Object.keys(rawRecord).length > 0 ? rawRecord : raw === undefined ? {} : { raw };
  const parentFromRaw =
    stringValue(rawRecord.parentToolUseId) ??
    stringValue(rawRecord.parentToolCallId) ??
    parentToolUseId ??
    null;
  return {
    ...rawBase,
    toolCallId: stringValue(rawRecord.toolCallId) ?? toolId,
    ...(parentFromRaw
      ? {
          parentToolCallId: stringValue(rawRecord.parentToolCallId) ?? parentFromRaw,
        }
      : {}),
  };
}

function persistedStatusFromToolUpdate(
  status: Extract<NibiStreamEvent, { type: "tool_call_update" }>["status"],
): NibiPersistedToolCall["status"] | undefined {
  return status === "completed" ||
    status === "failed" ||
    status === "denied" ||
    status === "stopped"
    ? status
    : undefined;
}

function persistedToolId(tool: NibiPersistedToolCall): string | undefined {
  return stringValue(asRecord(tool.raw).toolCallId);
}

function mergeToolRaw(snapshotRaw: unknown, liveRaw: unknown): unknown {
  const snapshotRecord = asRecord(snapshotRaw);
  const liveRecord = asRecord(liveRaw);
  if (Object.keys(snapshotRecord).length === 0) {
    return liveRaw;
  }
  if (Object.keys(liveRecord).length === 0) {
    return snapshotRaw;
  }
  return {
    ...liveRecord,
    ...snapshotRecord,
    parentToolCallId:
      stringValue(snapshotRecord.parentToolCallId) ?? stringValue(liveRecord.parentToolCallId),
    toolCallId: stringValue(snapshotRecord.toolCallId) ?? stringValue(liveRecord.toolCallId),
  };
}

function mergePersistedToolCall(
  snapshotTool: NibiPersistedToolCall | undefined,
  liveTool: NibiPersistedToolCall,
): NibiPersistedToolCall {
  if (!snapshotTool) {
    return liveTool;
  }
  return {
    ...liveTool,
    ...snapshotTool,
    // 终态 snapshot 来自父 session message parts，可能没有 live mirror 的
    // subagent parentToolCallId/raw/output。这里把 snapshot 作为终态事实源，同时保留
    // live 协议事件已经提供的父子归属和大字段，避免 task_complete 后工具树被覆盖丢失。
    input: snapshotTool.input ?? liveTool.input,
    output: snapshotTool.output ?? liveTool.output,
    raw: mergeToolRaw(snapshotTool.raw, liveTool.raw),
    error: snapshotTool.error ?? liveTool.error,
    status: snapshotTool.status ?? liveTool.status,
    snapshotRefs: snapshotTool.snapshotRefs ?? liveTool.snapshotRefs,
  };
}

function upsertPersistedToolPart(
  parts: readonly NibiPersistedMessagePart[] | undefined,
  toolIndex: number,
): NibiPersistedMessagePart[] {
  if (parts?.some((part) => part.type === "tool-call" && part.toolIndex === toolIndex)) {
    return [...parts];
  }
  return [...(parts ?? []), { type: "tool-call", toolIndex }];
}

function updateSnapshotMessageTool(
  message: NibiPersistedMessage,
  toolIndex: number,
  tool: NibiPersistedToolCall,
): NibiPersistedMessage {
  const tools = [...(message.tools ?? [])];
  tools[toolIndex] = mergePersistedToolCall(tools[toolIndex], tool);
  return {
    ...message,
    tools,
    parts:
      message.role === "assistant"
        ? upsertPersistedToolPart(message.parts, toolIndex)
        : message.parts,
  };
}

function appendSnapshotMessageTool(
  message: NibiPersistedMessage,
  tool: NibiPersistedToolCall,
): NibiPersistedMessage {
  const tools = [...(message.tools ?? []), tool];
  const toolIndex = tools.length - 1;
  return {
    ...message,
    tools,
    parts:
      message.role === "assistant"
        ? upsertPersistedToolPart(message.parts, toolIndex)
        : message.parts,
  };
}

function trimLiveToolProjectionMap(projection: Map<string, LiveToolProjection>): void {
  while (projection.size > MAX_LIVE_TOOL_PROJECTION_TOOLS_PER_TASK) {
    let oldestKey: string | undefined;
    let oldestOrder = Number.POSITIVE_INFINITY;
    for (const [toolId, item] of projection) {
      if (item.order < oldestOrder) {
        oldestOrder = item.order;
        oldestKey = toolId;
      }
    }
    if (!oldestKey) return;
    projection.delete(oldestKey);
  }
}

export function createLiveToolProjectionStore(deps: { logger: ServiceLogger }) {
  const liveToolProjectionsByTaskKey = new Map<string, Map<string, LiveToolProjection>>();
  let liveToolProjectionOrder = 0;

  function getMap(params: TaskTarget): Map<string, LiveToolProjection> {
    const key = taskKey(params);
    let projection = liveToolProjectionsByTaskKey.get(key);
    if (!projection) {
      projection = new Map<string, LiveToolProjection>();
      liveToolProjectionsByTaskKey.set(key, projection);
      while (liveToolProjectionsByTaskKey.size > MAX_LIVE_TOOL_PROJECTION_TASKS) {
        const oldestKey = liveToolProjectionsByTaskKey.keys().next().value;
        if (typeof oldestKey !== "string") break;
        liveToolProjectionsByTaskKey.delete(oldestKey);
      }
    }
    return projection;
  }

  function clear(params: { workspacePath: string; workspaceIdentity?: string; taskId: string }) {
    liveToolProjectionsByTaskKey.delete(taskKey(params));
  }

  function remember(params: TaskTarget, event: NibiStreamEvent): void {
    if (event.type !== "tool_call" && event.type !== "tool_call_update") {
      return;
    }

    const projection = getMap(params);
    const existing = projection.get(event.toolId);
    const parentToolUseId = event.parentToolUseId ?? existing?.parentToolUseId ?? null;
    const raw = normalizeLiveToolRaw(event.raw, event.toolId, parentToolUseId);
    const nextTool: NibiPersistedToolCall =
      event.type === "tool_call"
        ? {
            ...existing?.tool,
            toolName: event.toolName ?? existing?.tool.toolName,
            title: event.title ?? existing?.tool.title ?? event.toolName,
            kind: event.kind ?? existing?.tool.kind ?? event.toolName,
            input: event.input,
            raw,
          }
        : {
            ...existing?.tool,
            toolName: event.toolName ?? existing?.tool.toolName,
            title: event.title ?? existing?.tool.title ?? event.toolName ?? event.kind,
            kind: event.kind ?? existing?.tool.kind ?? event.toolName ?? existing?.tool.toolName,
            input: event.input !== undefined ? event.input : existing?.tool.input,
            output: event.content !== undefined ? event.content : existing?.tool.output,
            error: event.error ?? existing?.tool.error,
            raw,
            status: persistedStatusFromToolUpdate(event.status) ?? existing?.tool.status,
          };
    projection.set(event.toolId, {
      order: existing?.order ?? ++liveToolProjectionOrder,
      parentToolUseId,
      tool: nextTool,
      toolId: event.toolId,
    });
    trimLiveToolProjectionMap(projection);
  }

  function mergeIntoSnapshotMessages(
    meta: NibiTaskMeta,
    messages: NibiPersistedMessage[],
  ): NibiPersistedMessage[] {
    const projection = liveToolProjectionsByTaskKey.get(taskKey(meta));
    if (!projection || projection.size === 0 || messages.length === 0) {
      return messages;
    }

    const toolLocations = new Map<string, { messageIndex: number; toolIndex: number }>();
    let lastAssistantIndex = -1;
    for (let messageIndex = 0; messageIndex < messages.length; messageIndex += 1) {
      const message = messages[messageIndex];
      if (!message) continue;
      if (message.role === "assistant") {
        lastAssistantIndex = messageIndex;
      }
      const tools = message.tools;
      if (!tools) continue;
      for (let toolIndex = 0; toolIndex < tools.length; toolIndex += 1) {
        const toolId = persistedToolId(tools[toolIndex]!);
        if (toolId && !toolLocations.has(toolId)) {
          toolLocations.set(toolId, { messageIndex, toolIndex });
        }
      }
    }

    let nextMessages: NibiPersistedMessage[] | null = null;
    const ensureNextMessages = (): NibiPersistedMessage[] => {
      nextMessages ??= [...messages];
      return nextMessages;
    };
    let mergedToolCount = 0;
    const liveTools = [...projection.values()].sort((a, b) => a.order - b.order);
    for (const liveTool of liveTools) {
      const existingLocation = toolLocations.get(liveTool.toolId);
      if (existingLocation) {
        const updatedMessages = ensureNextMessages();
        updatedMessages[existingLocation.messageIndex] = updateSnapshotMessageTool(
          updatedMessages[existingLocation.messageIndex]!,
          existingLocation.toolIndex,
          liveTool.tool,
        );
        mergedToolCount += 1;
        continue;
      }

      const parentLocation = liveTool.parentToolUseId
        ? toolLocations.get(liveTool.parentToolUseId)
        : undefined;
      const targetMessageIndex = parentLocation?.messageIndex ?? lastAssistantIndex;
      if (targetMessageIndex < 0) {
        continue;
      }

      const updatedMessages = ensureNextMessages();
      const updatedMessage = appendSnapshotMessageTool(
        updatedMessages[targetMessageIndex]!,
        liveTool.tool,
      );
      updatedMessages[targetMessageIndex] = updatedMessage;
      const appendedToolId = persistedToolId(liveTool.tool) ?? liveTool.toolId;
      if (!toolLocations.has(appendedToolId)) {
        toolLocations.set(appendedToolId, {
          messageIndex: targetMessageIndex,
          toolIndex: (updatedMessage.tools?.length ?? 1) - 1,
        });
      }
      mergedToolCount += 1;
    }

    if (nextMessages) {
      deps.logger.debug(undefined, "Nibi snapshot 合并 live tool projection", {
        event: "nibi_task.snapshot.live_tool_projection.merged",
        liveToolCount: liveTools.length,
        mergedToolCount,
        taskId: meta.taskId,
        workspaceIdentity: meta.workspaceIdentity,
        workspacePath: meta.workspacePath,
      });
    }
    return nextMessages ?? messages;
  }

  function deleteWorkspacePrefix(keyPrefix: string): void {
    for (const key of liveToolProjectionsByTaskKey.keys()) {
      if (key.startsWith(keyPrefix)) {
        liveToolProjectionsByTaskKey.delete(key);
      }
    }
  }

  function clearAll(): void {
    liveToolProjectionsByTaskKey.clear();
  }

  return {
    clear,
    remember,
    mergeIntoSnapshotMessages,
    deleteWorkspacePrefix,
    clearAll,
  };
}
