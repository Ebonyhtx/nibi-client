import type { BotActor, BotCommand, SelectionPrompt } from "@nibi/shared";
import { parseBotCommand } from "../commandParser.js";
import { isSelectionIndexValue, resolveOptionByValue } from "./helpers.js";
import type { BotsRuntimeState } from "./types.js";

export interface SelectionStateOps {
  getActorContextKey(actor: BotActor): string;
  clearPrivatePendingSelectionsForBot(botId: string): void;
  resolvePendingSelectionOption(
    actor: BotActor,
    action: SelectionPrompt["action"],
    value: string,
  ): SelectionPrompt["options"][number] | null;
  clearPendingSelection(actor: BotActor): void;
  resolvePendingSelectionCommand(actor: BotActor, value: string): BotCommand | null;
}

export function createSelectionStateOps(state: BotsRuntimeState): SelectionStateOps {
  function getActorContextKey(actor: BotActor): string {
    return [
      actor.botId,
      actor.provider,
      actor.chatId?.trim() || actor.providerUserId,
      ...(actor.threadId ? [actor.threadId] : []),
      ...(actor.chatType === "group" ? [actor.providerUserId] : []),
    ].join("::");
  }

  function clearPrivatePendingSelectionsForBot(botId: string): void {
    // 私聊新建不能清掉群成员的菜单；群 key 额外包含发送者这一段。
    const matchesBot = (contextKey: string): boolean =>
      contextKey === botId ||
      (contextKey.startsWith(`${botId}::`) &&
        contextKey.slice(botId.length + 2).split("::").length === 2);
    for (const contextKey of state.pendingSelectionsByContext.keys()) {
      if (matchesBot(contextKey)) state.pendingSelectionsByContext.delete(contextKey);
    }
    for (const contextKey of state.pendingTaskSelectionsByContext.keys()) {
      if (matchesBot(contextKey)) state.pendingTaskSelectionsByContext.delete(contextKey);
    }
    for (const contextKey of state.pendingWorkspaceSelectionsByContext.keys()) {
      if (matchesBot(contextKey)) state.pendingWorkspaceSelectionsByContext.delete(contextKey);
    }
  }

  function resolvePendingSelectionOption(
    actor: BotActor,
    action: SelectionPrompt["action"],
    value: string,
  ): SelectionPrompt["options"][number] | null {
    const actorContextKey = getActorContextKey(actor);
    const selection = state.pendingSelectionsByContext.get(actorContextKey);
    if (selection?.action !== action) return null;
    const option = resolveOptionByValue(selection.options, value);
    if (option) state.pendingSelectionsByContext.delete(actorContextKey);
    return option;
  }

  function clearPendingSelection(actor: BotActor): void {
    const actorContextKey = getActorContextKey(actor);
    state.pendingSelectionsByContext.delete(actorContextKey);
    state.pendingTaskSelectionsByContext.delete(actorContextKey);
    state.pendingWorkspaceSelectionsByContext.delete(actorContextKey);
  }

  function resolvePendingSelectionCommand(actor: BotActor, value: string): BotCommand | null {
    const actorContextKey = getActorContextKey(actor);
    const selection = state.pendingSelectionsByContext.get(actorContextKey);
    if (!selection) return null;
    if (actor.provider !== "weixin") {
      // Bugfix: 只有微信没有结构化选项，只能靠“回复数字”承接 pending selection。
      // Telegram/飞书等 provider 有按钮回调，普通文本不应被隐式解析成菜单选择。
      clearPendingSelection(actor);
      return null;
    }
    if (!isSelectionIndexValue(value)) {
      // Bugfix: /task 等列表命令会留下 pending selection。
      // 旧逻辑允许普通文本按 label 命中选项，用户输入与 task 标题同名的消息时会被误切 task。
      // 隐式选择只接受纯数字；按 id/label 选择仍通过显式 /task <value> 等命令完成。
      clearPendingSelection(actor);
      return null;
    }
    const option = resolveOptionByValue(selection.options, value);
    if (!option) {
      clearPendingSelection(actor);
      return null;
    }
    state.pendingSelectionsByContext.delete(actorContextKey);
    switch (selection.action) {
      case "queue.cancel":
        return parseBotCommand(option.id);
      case "workspace.set":
        return { type: "workspace.set", value: option.id };
      case "model.provider.set":
        return { type: "model.provider.set", value: option.id };
      case "model.set":
        return { type: "model.set", value: option.id };
      case "mode.set":
        return { type: "mode.set", value: option.id };
      case "thoughtLevel.set":
        return { type: "thoughtLevel.set", value: option.id };
      case "task.set":
        return { type: "task.set", value: option.id };
      case "reply.set":
        return { type: "reply.set", value: option.id };
      case "permission.respond":
        return { type: "permission.respond", value };
      case "elicitation.respond":
        return { type: "elicitation.respond", value: option.id };
    }
  }

  return {
    getActorContextKey,
    clearPrivatePendingSelectionsForBot,
    resolvePendingSelectionOption,
    clearPendingSelection,
    resolvePendingSelectionCommand,
  };
}
