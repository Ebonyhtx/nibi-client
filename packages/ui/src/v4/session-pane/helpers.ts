import { useRef, useState } from "react";
import type {
  CommandAck,
  CommandType,
  ConversationSnapshot,
  SessionErrorInfo,
} from "@nibi/shared/nibi-protocol-v4";
import { WORKSPACE_FILE_DRAG_MIME } from "@/lib/workspaceFileDrag.js";
import type { NibiUiError } from "@/lib/nibiUiError.js";
import type { WorkflowRunCardSummary } from "@/ToolCallBlocks/fileSummaryTypes.js";
import type { ComposerSubmissionConfig } from "@/v4/composer/composerSubmissionConfig.js";
import type { SessionLease } from "@/v4/sessionDataLayer.js";
import { v4QueuedCommandText } from "@/v4/slashCommands.js";
import type { QueuedComposerRestoreTarget, SessionPaneLeaseBinding } from "./types.js";

export function useStableReadonlyMap<K, V>(
  next: ReadonlyMap<K, V>,
  valueEquals: (a: V, b: V) => boolean = Object.is,
): ReadonlyMap<K, V> {
  const ref = useRef(next);
  const prev = ref.current;
  if (prev === next) return prev;
  if (prev.size === next.size) {
    let same = true;
    for (const [key, value] of next) {
      if (!prev.has(key) || !valueEquals(prev.get(key) as V, value)) {
        same = false;
        break;
      }
    }
    if (same) return prev;
  }
  ref.current = next;
  return next;
}

/**
 * 让编排 hook 的返回对象跟随成员的稳定性：成员引用全部不变时保持同一个对象。
 *
 * 拆分后的 SessionPane 把整包 hook 结果透传给下游（rowContext 的 memo 依赖
 * workflowModel / timelineAndFileActions 这类整包对象）；返回对象若每次渲染新建，
 * 下游 memo 会整体失效，所有 memo 行组件在流式增量期间跟着重渲染。
 * 成员必须是 useCallback / useMemo / state 的产物或原始值，否则对象仍会每帧换新。
 */
export function useStableObject<T extends object>(next: T): T {
  const ref = useRef(next);
  const prev = ref.current as Record<string, unknown>;
  if (prev === (next as Record<string, unknown>)) return ref.current;
  const current = next as Record<string, unknown>;
  const prevKeys = Object.keys(prev);
  const currentKeys = Object.keys(current);
  let same = prevKeys.length === currentKeys.length;
  if (same) {
    for (const key of currentKeys) {
      if (!Object.hasOwn(prev, key) || prev[key] !== current[key]) {
        same = false;
        break;
      }
    }
  }
  if (!same) ref.current = next;
  return ref.current;
}

export function mapsShallowEqual<K, V>(
  a: ReadonlyMap<K, V>,
  b: ReadonlyMap<K, V>,
  valueEquals: (left: V, right: V) => boolean,
): boolean {
  if (a === b) return true;
  if (a.size !== b.size) return false;
  for (const [key, value] of b) {
    if (!a.has(key) || !valueEquals(a.get(key) as V, value)) return false;
  }
  return true;
}

/** run 摘要的值相等：字段都从同一个 run 对象派生，run 引用不变即摘要等价。 */
export function sameWorkflowRunSummary(
  left: WorkflowRunCardSummary,
  right: WorkflowRunCardSummary,
): boolean {
  return (
    left.run === right.run &&
    left.runId === right.runId &&
    left.toolCallId === right.toolCallId &&
    left.status === right.status &&
    left.stopReason === right.stopReason &&
    left.nodesSettled === right.nodesSettled &&
    left.nodesTotal === right.nodesTotal &&
    left.agents === right.agents &&
    left.resumable === right.resumable
  );
}

export function createSessionErrorKey(
  sessionId: string | null | undefined,
  error: SessionErrorInfo,
): string {
  return [
    sessionId?.trim() || "draft",
    error.code,
    error.at,
    error.message,
    error.traceId ?? "",
    error.detail ?? "",
  ].join(":");
}

export function toComposerUiError(
  sessionId: string | null | undefined,
  error: SessionErrorInfo,
): NibiUiError {
  return {
    code: error.code,
    message: error.message,
    ...(error.traceId ? { traceId: error.traceId } : {}),
    ...(error.detail ? { detail: error.detail } : {}),
    ...(error.underlyingErrorMessage
      ? { underlyingErrorMessage: error.underlyingErrorMessage }
      : {}),
    ...(error.underlyingErrorDetail ? { underlyingErrorDetail: error.underlyingErrorDetail } : {}),
    // V4 snapshot 已携带安全归因；此处透传归因字段，保证错误按安全归因聚类。
    ...(error.attribution ? { attribution: error.attribution } : {}),
    ...(sessionId ? { taskId: sessionId } : {}),
  };
}

export function submissionConfigFromCommand(
  type: CommandType,
  payload: Record<string, unknown>,
): ComposerSubmissionConfig | null {
  const candidate =
    type === "createSession"
      ? (payload.firstInput as Record<string, unknown> | undefined)
      : type === "sendText" || type === "sendGoalCommand"
        ? payload
        : undefined;
  if (!candidate?.modelSelection || !candidate.mode) return null;
  return {
    modelSelection: candidate.modelSelection as ComposerSubmissionConfig["modelSelection"],
    mode: candidate.mode as ComposerSubmissionConfig["mode"],
    planEnabled:
      typeof candidate.planEnabled === "boolean"
        ? candidate.planEnabled
        : candidate.mode === "plan",
  };
}

export function isConversationFileDrag(dataTransfer: DataTransfer): boolean {
  const types = Array.from(dataTransfer.types);
  return (
    types.includes("Files") ||
    types.includes(WORKSPACE_FILE_DRAG_MIME) ||
    Array.from(dataTransfer.items ?? []).some((item) => item.kind === "file")
  );
}

export function resolveQueuedComposerRestore(
  snapshot: ConversationSnapshot,
  queueItemId: string,
): QueuedComposerRestoreTarget | null {
  const item = snapshot.queue.items.find((candidate) => candidate.queueItemId === queueItemId);
  if (!item || item.kind === "compact") return null;
  const restoresModelSelection = item.modelSelection !== undefined;
  const config = {
    ...(item.mode ? { mode: item.mode } : {}),
    ...(typeof item.planEnabled === "boolean" ? { planEnabled: item.planEnabled } : {}),
    ...(restoresModelSelection ? { modelSelection: item.modelSelection } : {}),
  };
  return {
    baseRevision: snapshot.revision,
    queueItemId,
    sourceCommandId: item.sourceCommandId,
    inputKind: item.kind,
    text: v4QueuedCommandText(item.kind, item.text),
    attachments: item.attachments.map((attachment) => ({ ...attachment })),
    ...(Object.keys(config).length > 0 ? { config } : {}),
  };
}

export function shouldRestoreQueuedComposerFromAck(status: CommandAck["status"]): boolean {
  return status === "accepted" || status === "duplicate";
}

// 原始 binding 留在独立 hook 作用域，不能让 SessionPane 的事件闭包捕获失效 owner。
export function useSessionPaneLease(
  sessionId: string | null,
  layer: object,
): readonly [SessionLease | null, (binding: SessionPaneLeaseBinding) => void] {
  const [binding, setBinding] = useState<SessionPaneLeaseBinding>({
    sessionId,
    layer,
    lease: null,
  });
  if (binding.sessionId !== sessionId || binding.layer !== layer) {
    // Bug 根因：新 session 的首帧若读取旧 lease，稳定回调会捕获旧 snapshot/store，
    // 不同代的共享 render 闭包便会串成保留链。先收紧 owner，再让 acquire effect 接管。
    // 草稿晋升仍复用同一预热 lease；不重挂 Composer，也不提前释放原 effect 的资源。
    const promoted =
      binding.layer === layer &&
      binding.sessionId === null &&
      binding.lease?.sessionId === sessionId;
    const lease = promoted ? binding.lease : null;
    setBinding({ sessionId, layer, lease });
    return [lease, setBinding] as const;
  }
  return [binding.lease, setBinding] as const;
}
