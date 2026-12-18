import type {
  ModelInputMessage,
  ModelMessageContent,
  ModelMessageContentBlock,
  ModelReasoningContentBlock,
  ModelId,
  ModelProviderId,
} from "@nibi/contracts";
import { BUILTIN_MODEL_PROVIDER_IDS } from "@nibi/shared";
import { inspectProviderFailure } from "./failure-classifier.js";
import { getHttpResponseStatus, getStatusCode, unwrapRetryError } from "./failure-inspection.js";
import type { AiSdkProviderKind } from "./model-execution.js";
import { hasGoogleSignature, withoutGoogleSignature } from "./runner-normalization.js";
import { hasOpenAiEncryptedReasoning } from "./transform.js";

const EMPTY_ASSISTANT_CONTENT_FALLBACK = "(no content)";
const REJECTED_REASONING_FALLBACK = "[Thinking removed]";
// OpenAI Responses 拒绝带回的加密推理时的结构化错误码。
const OPENAI_INVALID_ENCRYPTED_CONTENT_CODE = "invalid_encrypted_content";
// 不带 code 的兼容网关的已确认原文：先点名密文，再说明校验失败或过期。
const ENCRYPTED_CONTENT_NAMES = ["encrypted content", "encrypted_content"] as const;
const ENCRYPTED_CONTENT_REJECTION_PHRASES = ["could not be verified", "has expired"] as const;
// 签名拒绝重试日志里 provider 报错原文的最大字符数：留下定位原因所需的内容，不把整段响应体写进日志。
const REJECTION_PROVIDER_MESSAGE_MAX_CHARS = 2000;
// provider 在 thinking 前缀不一致时返回的响应头，写明出错块的位置；只用于日志诊断。
const THINKING_PREFIX_MISMATCH_HEADER = "anthropic-thinking-prefix-mismatch";

// 旧历史保留 builtin 身份，当前选型已迁到 account 身份；Individual/Team
// 也会使用不同 ID。只在 reasoning 回放时识别同服务的这些明确身份，不改变选型或鉴权。
// 不能复用套餐展示分组：Start Plan/API 接入不在这份签名兼容范围内。
const REASONING_PROVIDER_GROUPS: readonly (readonly string[])[] = [
  [
    "builtin:zai-coding-plan",
    BUILTIN_MODEL_PROVIDER_IDS.zaiIndividualCodingPlan,
    BUILTIN_MODEL_PROVIDER_IDS.zaiTeamCodingPlan,
  ],
  [
    "builtin:bigmodel-coding-plan",
    BUILTIN_MODEL_PROVIDER_IDS.bigmodelIndividualCodingPlan,
    BUILTIN_MODEL_PROVIDER_IDS.bigmodelTeamCodingPlan,
  ],
];

export function normalizeReasoningHistory(
  messages: ModelInputMessage[],
  targetModel?: { modelId: ModelId; providerId: ModelProviderId },
): ModelInputMessage[] {
  const compatibleHistory = removeCrossModelReasoning(
    messages,
    targetModel,
    isSignedOrRedactedReasoning,
  );
  const withoutOrphans = removeReasoningOnlyAssistants(compatibleHistory);
  const withoutTrailingReasoning = removeTrailingReasoning(withoutOrphans);
  const withoutWhitespaceOnlyAssistants = removeWhitespaceOnlyAssistants(withoutTrailingReasoning);
  return removeReasoningBeforeRepairMarker(
    repairEmptyAssistantContent(withoutWhitespaceOnlyAssistants),
    removeRejectedReasoning,
  );
}

/**
 * 签名修复后成功的请求会在产出的 assistant 上记 signedReasoningReset。
 * 修复原因：修复原来只改那一次请求的副本，历史里被拒的签名块下个请求又发出去，
 * 服务端同样拒绝，于是之后每个请求都先 400 再修一次；块放回后，它缺席期间生成的
 * thinking 也会失效。这里把最后一个标记之前的消息按修复那次的同一规则处理，
 * 放在结构 passes 之后（与修复重试的顺序相同），前缀和修复那次发出的逐字节一致。
 */
function removeReasoningBeforeRepairMarker(
  messages: ModelInputMessage[],
  removeRejected: (messages: ModelInputMessage[]) => ModelInputMessage[],
): ModelInputMessage[] {
  const markerIndex = messages.findLastIndex(
    (message) => message.role === "assistant" && message.signedReasoningReset === true,
  );
  if (markerIndex <= 0) return messages;
  const before = messages.slice(0, markerIndex);
  const repaired = removeRejected(before);
  return repaired === before ? messages : [...repaired, ...messages.slice(markerIndex)];
}

export function removeRejectedReasoning(messages: ModelInputMessage[]): ModelInputMessage[] {
  const filtered = filterReasoningBlocks(messages, isSignedOrRedactedReasoning);
  if (filtered === messages) return messages;

  const result = filtered.slice();
  for (let index = 0; index < filtered.length; index += 1) {
    if (filtered[index] === messages[index]) continue;

    const message = filtered[index]!;
    if (message.role !== "assistant" || !Array.isArray(message.content)) continue;

    let content = message.content.filter(
      (block) => block.type !== "text" || block.text.trim().length > 0,
    );
    if (!hasToolCalls(message) && content.every((block) => block.type === "reasoning")) {
      content = [...content, { type: "text", text: REJECTED_REASONING_FALLBACK }];
    }
    result[index] = { ...message, content };
  }
  return result;
}

export function repairReasoningHistoryAfterRejection(
  projectedMessages: ModelInputMessage[],
  error: unknown,
  providerKind: AiSdkProviderKind,
): ModelInputMessage[] | undefined {
  // 调用方传入的已经是逻辑请求入口完成结构归一化后的副本。这里仅执行拒绝清理，
  // 不再次运行结构 passes（规格：结构归一化每个逻辑请求只做一次）。
  let repaired: ModelInputMessage[];
  if (providerKind === "anthropic" && isThinkingSignatureRejection(error)) {
    repaired = removeRejectedReasoning(projectedMessages);
  } else if (providerKind === "openai" && isOpenAiEncryptedReasoningRejection(error)) {
    repaired = removeOpenAiEncryptedReasoning(projectedMessages);
  } else {
    return undefined;
  }
  return repaired === projectedMessages ? undefined : repaired;
}

/**
 * 修复原因：密文带回后，换了组织的 API Key、网关路由到别的上游账号、会话闲置后密文过期，
 * 上游都会拒绝；Provider/模型身份不变，跨模型规则拦不住，之后每个请求（含 compact）都重放同一段
 * 密文并失败。Responses 接口给出结构化错误码；部分兼容网关不带 code，只匹配已确认的两种原文。
 */
export function isOpenAiEncryptedReasoningRejection(error: unknown): boolean {
  const unwrapped = unwrapRetryError(error);
  // 带标准错误体的非 2xx 会先被归一为 ProviderBusinessError，状态码在 responseStatus。
  if (getHttpResponseStatus(unwrapped) !== 400) return false;
  // 复用失败分类的统一读取入口：同时覆盖 ProviderBusinessError、AI SDK 解析过的错误和原始错误体。
  if (
    inspectProviderFailure(unwrapped).providerErrorCode === OPENAI_INVALID_ENCRYPTED_CONTENT_CODE
  ) {
    return true;
  }
  const message = errorMessage(unwrapped).toLowerCase();
  return (
    ENCRYPTED_CONTENT_NAMES.some((name) => message.includes(name)) &&
    ENCRYPTED_CONTENT_REJECTION_PHRASES.some((phrase) => message.includes(phrase))
  );
}

export function isThinkingSignatureRejection(error: unknown): boolean {
  const unwrapped = unwrapRetryError(error);
  if (getStatusCode(unwrapped) !== 400) return false;

  // Provider 没有为该 400 提供独立错误码；这里只匹配已确认的窄化文案，
  // 避免把其他 invalid_request 误当成可修改历史并重试。
  // 修复原因：网关转发的原文是 "Invalid `signature` in `thinking` block … bound to a different
  // conversation"，反引号把 "invalid signature" 隔开，原来的子串匹配认不出，剥离重试没有触发，
  // 会话之后的每个请求都失败。现在原文和去掉反引号的文本都检查（`thinking` 这种写法要用原文判断），
  // 并认出 thinking block 绑定到其他对话的两种说法。
  const message = errorMessage(unwrapped).toLowerCase();
  const plain = message.replaceAll("`", "");
  if (plain.includes("signature in thinking block")) return true;
  if (
    message.includes("bound to a different conversation") ||
    message.includes("not created in this conversation")
  )
    return true;

  const namesThinkingBlock =
    plain.includes("thinking block") ||
    message.includes("`thinking`") ||
    message.includes("redacted_thinking");
  const namesSignatureFailure =
    plain.includes("cannot be modified") || plain.includes("invalid signature");
  return namesThinkingBlock && namesSignatureFailure;
}

/** 签名拒绝重试日志的诊断字段：provider 原文（截断）与 prefix 不一致响应头。 */
export function thinkingSignatureRejectionEvidence(
  error: unknown,
  responseHeaders: Record<string, string> | undefined,
): { providerMessage: string; thinkingPrefixMismatch?: string } {
  const prefixMismatch = Object.entries(responseHeaders ?? {}).find(
    ([name]) => name.toLowerCase() === THINKING_PREFIX_MISMATCH_HEADER,
  )?.[1];
  return {
    providerMessage: errorMessage(unwrapRetryError(error)).slice(
      0,
      REJECTION_PROVIDER_MESSAGE_MAX_CHARS,
    ),
    ...(prefixMismatch ? { thinkingPrefixMismatch: prefixMismatch } : {}),
  };
}

function removeCrossModelReasoning(
  messages: ModelInputMessage[],
  targetModel: { modelId: ModelId; providerId: ModelProviderId } | undefined,
  isModelBound: (block: ModelReasoningContentBlock) => boolean,
): ModelInputMessage[] {
  if (!targetModel) return messages;

  return filterReasoningBlocks(messages, (block, message) => {
    if (!message.providerId || !message.modelId) return false;
    if (
      message.modelId === targetModel.modelId &&
      areReasoningProvidersCompatible(message.providerId, targetModel.providerId)
    ) {
      return false;
    }
    return isModelBound(block);
  });
}

/**
 * OpenAI Responses 现在会带回加密推理。密文绑定生成它的模型和服务，换模型或 Provider 后上游
 * 无法校验，所以沿用签名推理的同一身份规则，切换后删除；修复标记之前的密文也按修复重试的规则删除。
 * Anthropic 的其他结构归一化不适用于 Responses。
 */
export function normalizeOpenAiReasoningHistory(
  messages: ModelInputMessage[],
  targetModel: { modelId: ModelId; providerId: ModelProviderId },
): ModelInputMessage[] {
  const compatibleHistory = removeCrossModelReasoning(
    messages,
    targetModel,
    hasOpenAiEncryptedReasoning,
  );
  return removeReasoningBeforeRepairMarker(compatibleHistory, removeOpenAiEncryptedReasoning);
}

// 只删带密文的块；同一 itemId 剩下的段由 transform 的按 itemId 规则删掉。Responses 接受没有输出项的
// assistant 轮次，不需要 Anthropic 那样补占位文本。
function removeOpenAiEncryptedReasoning(messages: ModelInputMessage[]): ModelInputMessage[] {
  return filterReasoningBlocks(messages, hasOpenAiEncryptedReasoning);
}

/**
 * Gemini 签名（推理、文字、工具调用上）只对生成它的模型有效。目标是 Google 协议时，来自其他
 * Provider/模型的历史去掉签名，内容保留；兼容判断与签名推理相同。只在 Google 目标上执行，
 * 其他协议的历史投影不经过这里。
 */
export function normalizeGoogleReplayHistory(
  messages: ModelInputMessage[],
  targetModel: { modelId: ModelId; providerId: ModelProviderId },
): ModelInputMessage[] {
  let result: ModelInputMessage[] | undefined;
  for (let index = 0; index < messages.length; index += 1) {
    const message = messages[index]!;
    if (message.role !== "assistant") continue;
    if (
      message.providerId &&
      message.modelId &&
      message.modelId === targetModel.modelId &&
      areReasoningProvidersCompatible(message.providerId, targetModel.providerId)
    ) {
      continue;
    }
    const stripped = withoutGoogleReplay(message);
    if (stripped === message) continue;
    result ??= messages.slice();
    result[index] = stripped;
  }
  return result ?? messages;
}

function withoutGoogleReplay(message: ModelInputMessage): ModelInputMessage {
  let changed = false;
  const content = Array.isArray(message.content)
    ? message.content.map((block) => {
        if (block.type === "text" && block.providerReplay) {
          changed = true;
          const { providerReplay: _dropped, ...rest } = block;
          return rest;
        }
        if (block.type === "reasoning" && hasGoogleSignature(block.providerOptions)) {
          changed = true;
          const providerOptions = withoutGoogleSignature(block.providerOptions ?? {});
          const { providerOptions: _old, ...rest } = block;
          return providerOptions ? { ...rest, providerOptions } : rest;
        }
        return block;
      })
    : message.content;
  const toolCalls = message.toolCalls?.map((call) => {
    if (!call.providerReplay) return call;
    changed = true;
    const { providerReplay: _dropped, ...rest } = call;
    return rest;
  });
  return changed ? { ...message, content, ...(toolCalls ? { toolCalls } : {}) } : message;
}

function areReasoningProvidersCompatible(
  source: ModelProviderId,
  target: ModelProviderId,
): boolean {
  return (
    source === target ||
    REASONING_PROVIDER_GROUPS.some((group) => group.includes(source) && group.includes(target))
  );
}

function filterReasoningBlocks(
  messages: ModelInputMessage[],
  shouldRemove: (block: ModelReasoningContentBlock, message: ModelInputMessage) => boolean,
): ModelInputMessage[] {
  let result: ModelInputMessage[] | undefined;

  for (let index = 0; index < messages.length; index += 1) {
    const message = messages[index]!;
    if (message.role !== "assistant" || !Array.isArray(message.content)) continue;

    const content = message.content.filter(
      (block) => block.type !== "reasoning" || !shouldRemove(block, message),
    );
    if (content.length === message.content.length) continue;

    result ??= messages.slice();
    // 此处只过滤 reasoning block，保留消息顺序与结构；结构修复由独立阶段处理。
    result[index] = { ...message, content };
  }

  return result ?? messages;
}

function removeReasoningOnlyAssistants(messages: ModelInputMessage[]): ModelInputMessage[] {
  const result = messages.filter((message) => {
    if (message.role !== "assistant" || hasToolCalls(message)) return true;
    if (!Array.isArray(message.content) || message.content.length === 0) return true;
    return !message.content.every((block) => block.type === "reasoning");
  });
  return result.length === messages.length ? messages : result;
}

function removeTrailingReasoning(messages: ModelInputMessage[]): ModelInputMessage[] {
  const last = messages.at(-1);
  if (last?.role !== "assistant" || !Array.isArray(last.content)) return messages;

  let end = last.content.length;
  while (end > 0 && last.content[end - 1]?.type === "reasoning") {
    end -= 1;
  }
  if (end === last.content.length) return messages;

  const result = messages.slice();
  result[result.length - 1] = {
    ...last,
    content: last.content.slice(0, end),
  };
  return result;
}

function removeWhitespaceOnlyAssistants(messages: ModelInputMessage[]): ModelInputMessage[] {
  const filtered = messages.filter((message) => {
    if (message.role !== "assistant" || hasToolCalls(message)) return true;
    if (!Array.isArray(message.content) || message.content.length === 0) return true;
    return !message.content.every(
      (block) =>
        block.type === "text" &&
        (block.text.trim().length === 0 || block.text.trim() === EMPTY_ASSISTANT_CONTENT_FALLBACK),
    );
  });
  if (filtered.length === messages.length) return messages;
  return mergeAdjacentUserMessages(filtered);
}

function repairEmptyAssistantContent(messages: ModelInputMessage[]): ModelInputMessage[] {
  let result: ModelInputMessage[] | undefined;

  for (let index = 0; index < messages.length - 1; index += 1) {
    const message = messages[index]!;
    if (
      message.role !== "assistant" ||
      !Array.isArray(message.content) ||
      message.content.length > 0 ||
      hasToolCalls(message)
    ) {
      continue;
    }

    result ??= messages.slice();
    result[index] = {
      ...message,
      content: [{ type: "text", text: EMPTY_ASSISTANT_CONTENT_FALLBACK }],
    };
  }

  return result ?? messages;
}

function mergeAdjacentUserMessages(messages: ModelInputMessage[]): ModelInputMessage[] {
  const result: ModelInputMessage[] = [];

  for (const message of messages) {
    const previous = result.at(-1);
    if (!canMergeAdjacentUserMessages(previous, message)) {
      result.push(message);
      continue;
    }

    const merged: ModelInputMessage = {
      role: "user",
      content: mergeUserContent(previous.content, message.content),
    };
    const cacheControl = message.cacheControl ?? previous.cacheControl;
    if (cacheControl) merged.cacheControl = { ...cacheControl };
    result[result.length - 1] = merged;
  }

  return result;
}

function canMergeAdjacentUserMessages(
  previous: ModelInputMessage | undefined,
  next: ModelInputMessage,
): previous is ModelInputMessage & { role: "user" } {
  if (previous?.role !== "user" || next.role !== "user") return false;
  return !isToolResultUserMessage(previous) && !isToolResultUserMessage(next);
}

function isToolResultUserMessage(message: ModelInputMessage): boolean {
  return message.role === "user" && Boolean(message.toolCallId || message.toolName);
}

function mergeUserContent(
  previous: ModelMessageContent,
  next: ModelMessageContent,
): ModelMessageContentBlock[] {
  const previousBlocks = contentAsBlocks(previous);
  const nextBlocks = contentAsBlocks(next);
  const previousLast = previousBlocks.at(-1);
  const nextFirst = nextBlocks[0];

  if (previousLast?.type === "text" && nextFirst?.type === "text") {
    previousBlocks[previousBlocks.length - 1] = {
      ...previousLast,
      text: `${previousLast.text}\n`,
    };
  }

  return [...previousBlocks, ...nextBlocks];
}

function contentAsBlocks(content: ModelMessageContent): ModelMessageContentBlock[] {
  return typeof content === "string" ? [{ type: "text", text: content }] : [...content];
}

function isSignedOrRedactedReasoning(block: ModelReasoningContentBlock): boolean {
  const anthropic = anthropicOptions(block.providerOptions);
  return (
    (typeof anthropic.signature === "string" && anthropic.signature.length > 0) ||
    typeof anthropic.redactedData === "string"
  );
}

function hasToolCalls(message: ModelInputMessage): boolean {
  return (message.toolCalls?.length ?? 0) > 0;
}

function anthropicOptions(providerOptions: unknown): Record<string, unknown> {
  if (!providerOptions || typeof providerOptions !== "object" || Array.isArray(providerOptions)) {
    return {};
  }
  const anthropic = (providerOptions as Record<string, unknown>).anthropic;
  return anthropic && typeof anthropic === "object" && !Array.isArray(anthropic)
    ? (anthropic as Record<string, unknown>)
    : {};
}

function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (error && typeof error === "object" && "message" in error) {
    return String((error as { message?: unknown }).message ?? "");
  }
  return String(error ?? "");
}
