import { createHash, randomBytes } from "node:crypto";
import {
  NIBI_NATIVE_MODEL_PROVIDER_ID,
  decodeCustomModelValue,
  encodeCustomModelValue,
  isFeishuBotProvider,
  type BotActor,
  type BotConfig,
  type BotContextState,
  type BotGroupCard,
  type BotOutboundMessage,
  type BotsConfigFile,
  type Locale,
  type ModelSelection,
  type NibiAutomationBotDeliveryTarget,
  type SelectionPrompt,
} from "@nibi/shared";
import { BOT_MENU_COMMAND_ORDER } from "../commandOrder.js";
import { formatBotMessage, type BotMessageId } from "../messages.js";
import { normalizeText } from "../statusFormatting.js";
import { BOT_EXCLUSIVE_CREDENTIAL_PROVIDERS } from "./types.js";

export const helpMessageByCommand = {
  help: "helpHelp",
  bind: "helpBind",
  status: "helpStatus",
  new: "helpNew",
  workspace: "helpWorkspace",
  model: "helpModel",
  mode: "helpMode",
  thoughtLevel: "helpThoughtLevel",
  reply: "helpReply",
} as const satisfies Record<(typeof BOT_MENU_COMMAND_ORDER)[number], BotMessageId>;

export function formatBotModelSelectionValue(
  selection: ModelSelection | undefined,
): string | undefined {
  if (!selection) return undefined;
  return selection.providerId === NIBI_NATIVE_MODEL_PROVIDER_ID
    ? selection.modelId
    : encodeCustomModelValue(selection.providerId, selection.modelId);
}

export function parseBotModelOptionValue(value: string): ModelSelection | undefined {
  const decoded = decodeCustomModelValue(value);
  if (decoded?.providerId && decoded.modelName) {
    return { providerId: decoded.providerId, modelId: decoded.modelName };
  }
  const separatorIndex = value.indexOf("/");
  if (separatorIndex > 0 && separatorIndex < value.length - 1) {
    return {
      providerId: value.slice(0, separatorIndex),
      modelId: value.slice(separatorIndex + 1),
    };
  }
  return value.trim()
    ? { providerId: NIBI_NATIVE_MODEL_PROVIDER_ID, modelId: value.trim() }
    : undefined;
}

export function validateBotConfig(config: BotsConfigFile, candidate: BotConfig): void {
  if (!candidate.id.trim()) {
    throw new Error("Bot id is required.");
  }
  if (candidate.enabled && candidate.providerUserId?.trim()) {
    const duplicateBinding = config.bots.find(
      (bot) =>
        bot.id !== candidate.id &&
        bot.enabled &&
        bot.provider === candidate.provider &&
        bot.providerUserId === candidate.providerUserId,
    );
    if (duplicateBinding) {
      throw new Error("An enabled bot with this provider user already exists.");
    }
  }
  if (
    candidate.enabled &&
    candidate.credentialRef?.trim() &&
    BOT_EXCLUSIVE_CREDENTIAL_PROVIDERS.has(candidate.provider)
  ) {
    const duplicateCredential = config.bots.find(
      (bot) =>
        bot.id !== candidate.id &&
        bot.enabled &&
        bot.provider === candidate.provider &&
        bot.credentialRef === candidate.credentialRef,
    );
    if (duplicateCredential) {
      throw new Error("Enabled polling bots cannot share the same credential.");
    }
  }
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function readNestedRecord(
  value: Record<string, unknown> | null | undefined,
  key: string,
): Record<string, unknown> | null {
  const nested = value?.[key];
  return isRecord(nested) ? nested : null;
}

export function readNestedString(
  value: Record<string, unknown> | null | undefined,
  key: string,
): string | undefined {
  const nested = value?.[key];
  return typeof nested === "string" && nested.trim().length > 0 ? nested : undefined;
}

export function summarizeCallbackPayload(payload: unknown): string {
  if (!isRecord(payload)) {
    return `type=${typeof payload}`;
  }
  const header = readNestedRecord(payload, "header");
  const event = readNestedRecord(payload, "event") ?? payload;
  const message = readNestedRecord(event, "message");
  const context = readNestedRecord(payload, "context");
  const action = readNestedRecord(payload, "action");
  const keys = Object.keys(payload).slice(0, 16).join(",");
  return [
    `keys=${keys || "none"}`,
    `botId=${readNestedString(payload, "botId") ?? "none"}`,
    `eventType=${readNestedString(header, "event_type") ?? readNestedString(header, "type") ?? readNestedString(payload, "event_type") ?? "none"}`,
    `messageType=${readNestedString(message, "message_type") ?? "none"}`,
    `chatType=${readNestedString(message, "chat_type") ?? readNestedString(context, "chat_type") ?? readNestedString(payload, "chat_type") ?? "none"}`,
    `hasAction=${action ? "true" : "false"}`,
  ].join(" ");
}

export function createCode(): string {
  return randomBytes(3).toString("hex").toUpperCase();
}

export function resolveOptionByValue<T extends { id: string; label: string }>(
  items: T[],
  value: string,
): T | null {
  const trimmed = value.trim();
  if (/^[1-9]\d*$/u.test(trimmed)) {
    const index = Number.parseInt(trimmed, 10);
    return items[index - 1] ?? null;
  }
  const normalized = normalizeText(trimmed);
  return (
    items.find(
      (item) => normalizeText(item.id) === normalized || normalizeText(item.label) === normalized,
    ) ?? null
  );
}

export function isSelectionIndexValue(value: string): boolean {
  return /^[1-9]\d*$/u.test(value.trim());
}

export function createOutbound(
  actor: BotActor,
  text: string,
  selection?: SelectionPrompt,
  extras: Pick<
    BotOutboundMessage,
    "elicitation" | "locale" | "groupSourceCommandId" | "groupTaskId"
  > = {},
): BotOutboundMessage {
  return {
    botId: actor.botId,
    provider: actor.provider,
    providerUserId: actor.chatId ?? actor.providerUserId,
    ...(isFeishuBotProvider(actor.provider) && actor.chatType === "group" && actor.providerMessageId
      ? {
          replyToMessageId: actor.providerMessageId,
          mentionedUserIds:
            !actor.threadId || actor.mentionedBot === true ? [actor.providerUserId] : undefined,
        }
      : {}),
    ...(actor.threadId ? { threadId: actor.threadId, rootMessageId: actor.rootMessageId } : {}),
    ...(actor.conversationThreadId !== undefined
      ? { conversationThreadId: actor.conversationThreadId }
      : {}),
    text,
    ...(selection ? { selection } : {}),
    ...extras,
    ...(actor.providerContextToken ? { providerContextToken: actor.providerContextToken } : {}),
  };
}

export function groupCardFor(actor: BotActor, context: BotContextState): BotGroupCard {
  const group = context.group!;
  const threadId = actor.threadId ?? group.threadId;
  return {
    chatId: group.chatId,
    threadId,
    taskId: context.activeTaskId,
    authorizationId: group.authorizationId!,
    ...(threadId !== group.threadId ? { conversationThreadId: group.threadId ?? null } : {}),
  };
}

export function resolveAutomationBotDeliveryTarget(
  actor: BotActor,
): NibiAutomationBotDeliveryTarget | undefined {
  if (actor.provider !== "feishu" && actor.provider !== "lark" && actor.provider !== "weixin") {
    return undefined;
  }
  const providerUserId = actor.chatId?.trim() || actor.providerUserId.trim();
  if (!providerUserId) return undefined;
  return {
    provider: actor.provider,
    botId: actor.botId,
    providerUserId,
    chatType: actor.chatType,
    ...(actor.threadId ? { threadId: actor.threadId, rootMessageId: actor.rootMessageId } : {}),
  };
}

export function formatSelectionFallback(selection: SelectionPrompt, locale?: Locale): string {
  const lines = selection.options.map((option, index) => {
    const description = option.description ? ` ${option.description}` : "";
    return `${index + 1}. ${option.label}${description}`;
  });
  // Bugfix: 微信这类纯文本通道没有原生选项卡，之前把完整 slash command 和长路径展开，
  // workspace/remote identity 会把消息刷得很长。这里只展示编号，数字解析仍走 pending selection。
  if (selection.showCancel === false) {
    return `${selection.title}\n${lines.join("\n")}\n\n${formatBotMessage(locale, "selectionTextHintNoCancel")}`;
  }
  const cancelLabel = selection.cancelLabel ?? formatBotMessage(locale, "selectionCancelOption");
  return `${selection.title}\n0. ${cancelLabel}\n${lines.join("\n")}\n\n${formatBotMessage(locale, "selectionTextHint")}`;
}

export function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export function weixinContextKey(bot: BotConfig, userId: string): string {
  // 凭证按账号和接收人隔离；不进入普通 Bot 状态或日志。
  return `bot-weixin-context-${createHash("sha256")
    .update(JSON.stringify([bot.id, bot.providerUserId, bot.credentialRef, userId]))
    .digest("hex")}`;
}

export function msg(
  locale: Locale | undefined,
  id: BotMessageId,
  values?: Record<string, string | number | undefined>,
): string {
  return formatBotMessage(locale, id, values);
}

export function isSessionExpiredError(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error ?? "");
  return /\bSession (not found|is not active):/i.test(message);
}

export function formatUserFacingBotError(error: unknown, locale: Locale | undefined): string {
  // Bugfix: 旧 bot 消息或脏 task index 会让协议层抛出 Session not found。
  // 直接把 session id 发给用户不可操作；这里保留日志原文，只引导用户新建任务恢复。
  if (isSessionExpiredError(error)) {
    return msg(locale, "sessionExpiredNewTaskHint");
  }
  return error instanceof Error ? error.message : String(error);
}

export function sanitizeAttachmentFilename(filename: string): string {
  const normalized = Array.from(filename.trim())
    .map((char) => (char.charCodeAt(0) < 32 || '\\/:*?"<>|'.includes(char) ? "_" : char))
    .join("");
  return normalized.length > 0 ? normalized.slice(0, 160) : "attachment";
}

export function formatAttachmentSize(sizeBytes: number | undefined): string {
  if (!sizeBytes || sizeBytes <= 0) {
    return "unknown size";
  }
  if (sizeBytes >= 1024 * 1024) {
    return `${(sizeBytes / (1024 * 1024)).toFixed(1)}MB`;
  }
  if (sizeBytes >= 1024) {
    return `${Math.ceil(sizeBytes / 1024)}KB`;
  }
  return `${sizeBytes}B`;
}

export function formatAttachmentRejectedReason(error: unknown, locale: Locale | undefined): string {
  const message = error instanceof Error ? error.message : String(error);
  if (/exceeds 5MB/i.test(message)) {
    return msg(locale, "attachmentTooLarge");
  }
  if (
    /attachment download failed/i.test(message) ||
    /file download failed/i.test(message) ||
    /download .+ failed: HTTP/i.test(message) ||
    /file download timed out/i.test(message) ||
    /attachment download timed out/i.test(message) ||
    /download .+ timed out/i.test(message)
  ) {
    // Bugfix: provider 下载错误会包含 Feishu/Telegram/HTTP 等内部细节，直接回给用户既不友好也不可行动。
    return msg(locale, "attachmentDownloadUnavailable");
  }
  return message;
}
