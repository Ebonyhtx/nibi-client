import type {
  BotActor,
  BotCommand,
  BotConfig,
  BotContextState,
  BotDraftOptions,
  BotInboundMessage,
  BotOutboundMessage,
  BotPendingElicitation,
  BotTaskBroadcastPayload,
  Locale,
} from "@nibi/shared";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import { getBotStateKey } from "../groupSessions.js";
import type { ConfigCommandHandlersOps } from "./configCommandHandlers.js";
import { createOutbound, msg } from "./helpers.js";
import type { ModelCommandHandlersOps } from "./modelCommandHandlers.js";
import {
  botsLogger,
  type BotAuthorizedCommand,
  type BotContextAuthResult,
  type BotTaskSelectionEntry,
  type BotsRuntimeState,
} from "./types.js";

export interface SessionCommandHandlersOps {
  dispatchBotCommand(
    message: BotInboundMessage,
    command: BotCommand,
  ): Promise<BotOutboundMessage[]>;
}

export function createSessionCommandHandlersOps(
  state: BotsRuntimeState,
  deps: {
    configHandlers: ConfigCommandHandlersOps;
    modelHandlers: ModelCommandHandlersOps;
    cancelGroupInput: (
      message: BotInboundMessage,
      sourceCommandId: string,
    ) => Promise<BotOutboundMessage[]>;
    handleGroupActivation: (
      message: BotInboundMessage,
      enabled: boolean,
    ) => Promise<BotOutboundMessage[]>;
    handleGroupHistory: (
      message: BotInboundMessage,
      enabled?: boolean,
    ) => Promise<BotOutboundMessage[]>;
    handleSelectionCancel: (message: BotInboundMessage) => Promise<BotOutboundMessage[]>;
    handleBind: (message: BotInboundMessage, code: string) => Promise<BotOutboundMessage[]>;
    handleHelp: (message: BotInboundMessage) => Promise<BotOutboundMessage[]>;
    handleStatus: (message: BotInboundMessage) => Promise<BotOutboundMessage[]>;
    handleReconnect: (message: BotInboundMessage) => Promise<BotOutboundMessage[]>;
    handleTaskList: (message: BotInboundMessage) => Promise<BotOutboundMessage[]>;
    handleMessage: (message: BotInboundMessage) => Promise<BotOutboundMessage[]>;
    withAuthorizedContext: (
      message: BotInboundMessage,
      requestedCommand: BotAuthorizedCommand,
    ) => Promise<BotContextAuthResult>;
    getContextTaskBlockReason: (
      context: BotContextState,
    ) => Promise<
      "taskRunning" | "groupTaskQueued" | "groupTaskInteraction" | "groupTaskDisconnected" | null
    >;
    writeDraftContext: (
      context: BotContextState,
      draftOptions?: BotDraftOptions,
    ) => Promise<BotContextState>;
    buildActiveTaskDraftOptions: (context: BotContextState) => Promise<BotDraftOptions>;
    createStatusReply: (
      actor: BotActor,
      context: BotContextState,
      locale: Locale | undefined,
    ) => Promise<BotOutboundMessage[]>;
    resolveTaskSelectionEntry: (
      message: BotInboundMessage,
      context: BotContextState,
      user: BotConfig,
      value: string,
    ) => Promise<BotTaskSelectionEntry | null>;
    writeContext: (
      context: BotContextState,
      updateAuthorization?: boolean,
      expectedTaskId?: string | null,
    ) => Promise<void>;
    stopGroupSynchronization: (context: BotContextState) => void;
    restoreGroupSynchronization: (context: BotContextState) => Promise<void>;
    getActorContextKey: (actor: BotActor) => string;
    cancelTopicInputs: (actor: BotActor) => Promise<void>;
    serializeStateWrite: (operation: () => Promise<void>) => Promise<void>;
    resolveNibiTaskServiceForContext: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<INibiTaskService>;
    stopTopicRun: (
      context: BotContextState,
      executionId: string,
      sourceCommandId?: string,
    ) => Promise<void>;
    stopTyping: (taskId: string) => void;
    broadcastTaskListChange: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
      taskId: string,
      event: BotTaskBroadcastPayload["event"],
      extras?: Partial<Pick<BotTaskBroadcastPayload, "requestId">>,
    ) => Promise<void>;
    startTyping: (bot: BotConfig, actor: BotActor, taskId: string) => void;
    handlePendingElicitationValue: (
      auth: { bot: BotConfig; context: BotContextState; locale: Locale | undefined },
      actor: BotActor,
      value: string,
    ) => Promise<BotOutboundMessage[]>;
    submitPendingElicitation: (
      auth: { bot: BotConfig; context: BotContextState; locale: Locale | undefined },
      actor: BotActor,
      pending: BotPendingElicitation,
      action: "accept" | "decline" | "cancel",
      content?: Record<string, unknown>,
    ) => Promise<BotOutboundMessage[]>;
    buildBotElicitationContent: (
      pending: BotPendingElicitation,
      answers?: BotPendingElicitation["answers"],
    ) => Record<string, unknown>;
    readMessageLocale: () => Promise<Locale | undefined>;
  },
): SessionCommandHandlersOps {
  async function handleNewCommand(message: BotInboundMessage): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "new");
    if (!auth.ok) return auth.reply;
    if (message.actor.threadId)
      return [
        createOutbound(
          message.actor,
          auth.locale === "en-US"
            ? "Open another topic to start a new task."
            : "请另开一个话题开始新任务。",
        ),
      ];
    const blockReason = await deps.getContextTaskBlockReason(auth.context);
    if (blockReason) {
      return [createOutbound(message.actor, msg(auth.locale, blockReason))];
    }
    const context = await deps.writeDraftContext(
      auth.context,
      await deps.buildActiveTaskDraftOptions(auth.context),
    );
    return deps.createStatusReply(message.actor, context, auth.locale);
  }

  async function handleTaskSet(
    message: BotInboundMessage,
    value: string,
  ): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "task");
    if (!auth.ok) return auth.reply;
    if (message.actor.threadId)
      return deps.createStatusReply(message.actor, auth.context, auth.locale);
    const taskEntry = await deps.resolveTaskSelectionEntry(message, auth.context, auth.user, value);
    if (!taskEntry) return [createOutbound(message.actor, msg(auth.locale, "taskMissing"))];
    const { task } = taskEntry;
    const blockReason =
      auth.context.activeTaskId !== task.taskId
        ? await deps.getContextTaskBlockReason(auth.context)
        : null;
    if (blockReason) {
      // Bugfix: 运行中的旧 task 已经建立了第三方 stream 订阅。
      // 如果此时允许 /task 改写 activeTaskId，后续输入会落到新 task，
      // 但旧 task 输出仍会继续回到同一 bot 会话，用户会误以为消息串线。
      return [createOutbound(message.actor, msg(auth.locale, blockReason))];
    }
    const nextContext = {
      ...auth.context,
      mode: "task",
      activeTaskId: task.taskId,
    } satisfies BotContextState;
    await deps.writeContext(nextContext);
    if (auth.context.activeTaskId !== nextContext.activeTaskId)
      deps.stopGroupSynchronization(auth.context);
    await deps.restoreGroupSynchronization(nextContext);
    state.pendingTaskSelectionsByContext.delete(deps.getActorContextKey(message.actor));
    return deps.createStatusReply(message.actor, nextContext, auth.locale);
  }

  async function handleTopicLeave(message: BotInboundMessage): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "workspace");
    if (!auth.ok) return auth.reply;
    if (!auth.context.group?.threadId)
      return [
        createOutbound(
          message.actor,
          auth.locale === "en-US" ? "Use /leave inside a topic." : "请在话题中使用 /leave。",
        ),
      ];
    await deps.cancelTopicInputs(message.actor);
    await deps.serializeStateWrite(async () => {
      const storedState = await state.repo.readState();
      const current = storedState.bots[getBotStateKey(auth.context)];
      if (current?.group) current.group.topicActive = false;
      await state.repo.writeState(storedState);
    });
    if (auth.context.activeTaskId) {
      const service = await deps.resolveNibiTaskServiceForContext(auth.context);
      const target = {
        taskId: auth.context.activeTaskId,
        workspacePath: auth.context.workspacePath,
        workspaceIdentity: auth.context.workspaceIdentity,
      };
      if (!service.readBotTopicExecution || !service.stopBotTopicExecution)
        throw new Error("Topic runtime control is unavailable");
      const executionId = await service.readBotTopicExecution(target);
      if (executionId) await deps.stopTopicRun(auth.context, executionId.executionId);
    }
    return [
      createOutbound(
        message.actor,
        auth.locale === "en-US"
          ? "Left this topic. Mention me to resume the same task."
          : "已退出话题。再次 @我可继续原任务。",
      ),
    ];
  }

  async function handleStop(message: BotInboundMessage): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "stop");
    if (!auth.ok) return auth.reply;
    if (auth.context.group?.threadId) await deps.cancelTopicInputs(message.actor);
    if (!auth.context.activeTaskId) {
      return [createOutbound(message.actor, msg(auth.locale, "noActiveTask"))];
    }
    try {
      const nibiTaskService = await deps.resolveNibiTaskServiceForContext(auth.context);
      if (auth.context.group?.threadId) {
        if (!nibiTaskService.readBotTopicExecution)
          throw new Error("Topic runtime control is unavailable");
        const executionId = await nibiTaskService.readBotTopicExecution({
          taskId: auth.context.activeTaskId,
          workspacePath: auth.context.workspacePath,
          workspaceIdentity: auth.context.workspaceIdentity,
        });
        if (executionId) await deps.stopTopicRun(auth.context, executionId.executionId);
      } else await nibiTaskService.stopGeneration({ taskId: auth.context.activeTaskId });
    } catch (error) {
      const messageText = error instanceof Error ? error.message : String(error);
      return [
        createOutbound(message.actor, msg(auth.locale, "taskFailed", { message: messageText })),
      ];
    }
    state.runningTasks.delete(auth.context.activeTaskId);
    deps.stopTyping(auth.context.activeTaskId);
    await deps.broadcastTaskListChange(auth.context, auth.context.activeTaskId, "updated");
    // 群聊成功停止只更新状态，避免状态卡再次触发机器人互答。
    return auth.context.group
      ? []
      : deps.createStatusReply(message.actor, auth.context, auth.locale);
  }

  async function handlePermissionRespond(
    message: BotInboundMessage,
    value: string,
  ): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "approve");
    if (!auth.ok) return auth.reply;
    if (!auth.context.activeTaskId)
      return [createOutbound(message.actor, msg(auth.locale, "noActiveTask"))];
    const optionIndex = Number.parseInt(value, 10) - 1;
    const option = Number.isFinite(optionIndex)
      ? auth.context.pendingPermissionOptions?.[optionIndex]
      : undefined;
    botsLogger.info(
      undefined,
      `permission callback task=${auth.context.activeTaskId} user=${message.actor.providerUserId} optionIndex=${optionIndex + 1} pending=${auth.context.pendingPermissionOptions?.length ?? 0} option=${option ? `${option.command}:${option.optionId}` : "missing"} handled=${option?.handledAt ? "yes" : "no"}`,
    );
    if (!option) return [createOutbound(message.actor, msg(auth.locale, "permissionExpired"))];
    if (option.handledAt)
      return [createOutbound(message.actor, msg(auth.locale, "permissionHandled"))];
    const nibiTaskService = await deps.resolveNibiTaskServiceForContext(auth.context);
    const submitted = await nibiTaskService.respondPermission({
      taskId: auth.context.activeTaskId,
      requestId: option.requestId,
      optionId: option.optionId,
      response: option.response,
    });
    // 修复原因：权限和问答必须以同一个 v4 ACK 为提交点。ACK 失败前不能持久化
    // handledAt，否则 Telegram/文本序号按钮无法重试，runtime 仍会继续等待权限。
    const handledAt = Date.now();
    const nextPermissionOptions = auth.context.pendingPermissionOptions?.map((item) =>
      item.requestId === option.requestId ? { ...item, handledAt } : item,
    );
    botsLogger.info(
      undefined,
      `permission callback respond task=${auth.context.activeTaskId} requestId=${option.requestId} optionId=${option.optionId} submitted=${submitted}`,
    );
    if (!submitted) {
      return [createOutbound(message.actor, msg(auth.locale, "permissionHandled"))];
    }
    await deps.writeContext({
      ...auth.context,
      pendingPermissionOptions: nextPermissionOptions,
    });
    await deps.broadcastTaskListChange(
      auth.context,
      auth.context.activeTaskId,
      "permission_resolved",
      {
        requestId: option.requestId,
      },
    );
    deps.startTyping(auth.bot, message.actor, auth.context.activeTaskId);
    return [
      createOutbound(
        message.actor,
        msg(auth.locale, option.command === "deny" ? "permissionDenied" : "permissionSubmitted"),
      ),
    ];
  }

  async function handleElicitationSubmit(
    message: BotInboundMessage,
  ): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "message");
    if (!auth.ok) return auth.reply;
    const pending = auth.context.pendingElicitation;
    if (!pending) {
      return [createOutbound(message.actor, msg(auth.locale, "elicitationExpired"))];
    }
    if (message.actor.provider !== "weixin") {
      // Bugfix: 非微信通道的“完成”应从带 token 的按钮进入 elicitation.respond。
      // 直接 /elicitation submit 没有轮次标识，可能误提交上一轮 AskUserQuestion。
      return [createOutbound(message.actor, msg(auth.locale, "elicitationExpired"))];
    }
    return deps.submitPendingElicitation(
      auth,
      message.actor,
      pending,
      "accept",
      deps.buildBotElicitationContent(pending),
    );
  }

  async function handleApprove(
    message: BotInboundMessage,
    requestId: string,
    optionId: string,
  ): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "approve");
    if (!auth.ok) return auth.reply;
    if (!auth.context.activeTaskId)
      return [createOutbound(message.actor, msg(auth.locale, "noActiveTask"))];
    const pendingOption = auth.context.pendingPermissionOptions?.find(
      (option) => option.requestId === requestId && option.optionId === optionId,
    );
    if (!pendingOption) {
      return [createOutbound(message.actor, msg(auth.locale, "permissionHandled"))];
    }
    const nibiTaskService = await deps.resolveNibiTaskServiceForContext(auth.context);
    const submitted = await nibiTaskService.respondPermission({
      taskId: auth.context.activeTaskId,
      requestId,
      optionId,
      response: pendingOption.response,
    });
    if (!submitted) return [createOutbound(message.actor, msg(auth.locale, "permissionHandled"))];
    await deps.broadcastTaskListChange(
      auth.context,
      auth.context.activeTaskId,
      "permission_resolved",
      {
        requestId,
      },
    );
    deps.startTyping(auth.bot, message.actor, auth.context.activeTaskId);
    return [createOutbound(message.actor, msg(auth.locale, "permissionSubmitted"))];
  }

  async function handleDeny(
    message: BotInboundMessage,
    requestId: string,
  ): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "approve");
    if (!auth.ok) return auth.reply;
    if (!auth.context.activeTaskId)
      return [createOutbound(message.actor, msg(auth.locale, "noActiveTask"))];
    const pendingOption = auth.context.pendingPermissionOptions?.find(
      (option) => option.requestId === requestId && option.command === "deny",
    );
    const nibiTaskService = await deps.resolveNibiTaskServiceForContext(auth.context);
    const submitted = await nibiTaskService.respondPermission({
      taskId: auth.context.activeTaskId,
      requestId,
      optionId: "deny",
      response: pendingOption?.response ?? {
        decision: "deny",
        reason: "Denied by bot command",
      },
    });
    if (!submitted) return [createOutbound(message.actor, msg(auth.locale, "permissionHandled"))];
    await deps.broadcastTaskListChange(
      auth.context,
      auth.context.activeTaskId,
      "permission_resolved",
      {
        requestId,
      },
    );
    deps.startTyping(auth.bot, message.actor, auth.context.activeTaskId);
    return [createOutbound(message.actor, msg(auth.locale, "permissionDenied"))];
  }

  async function dispatchBotCommand(
    message: BotInboundMessage,
    command: BotCommand,
  ): Promise<BotOutboundMessage[]> {
    switch (command.type) {
      case "queue.cancel":
        return deps.cancelGroupInput(message, command.commandId);
      case "group.enable":
        return deps.handleGroupActivation(message, true);
      case "group.disable":
        return deps.handleGroupActivation(message, false);
      case "group.history":
        return deps.handleGroupHistory(message, command.enabled);
      case "selection.cancel":
        return deps.handleSelectionCancel(message);
      case "bind":
        return deps.handleBind(message, command.code);
      case "help":
        return deps.handleHelp(message);
      case "status":
        return deps.handleStatus(message);
      case "reconnect":
        return deps.handleReconnect(message);
      case "new":
        return handleNewCommand(message);
      case "workspace.list":
        return deps.configHandlers.handleWorkspaceList(message);
      case "workspace.set":
        return deps.configHandlers.handleWorkspaceSet(message, command.value);
      case "model.list":
        return deps.modelHandlers.handleModelList(message);
      case "model.provider.set":
        return deps.modelHandlers.handleModelProviderSet(message, command.value);
      case "model.set":
        return deps.modelHandlers.handleModelSet(message, command.value);
      case "mode.list":
        return deps.configHandlers.handleModeOrThoughtLevelList(message, "mode");
      case "thoughtLevel.list":
        return deps.configHandlers.handleModeOrThoughtLevelList(message, "thoughtLevel");
      case "mode.set":
        return deps.configHandlers.handleModeOrThoughtLevelSet(message, "mode", command.value);
      case "thoughtLevel.set":
        return deps.configHandlers.handleModeOrThoughtLevelSet(
          message,
          "thoughtLevel",
          command.value,
        );
      case "task.list":
        return deps.handleTaskList(message);
      case "task.set":
        return handleTaskSet(message, command.value);
      case "reply.list":
        return deps.configHandlers.handleReplyList(message);
      case "reply.set":
        return deps.configHandlers.handleReplySet(message, command.value);
      case "topic.leave":
        return handleTopicLeave(message);
      case "stop":
        return handleStop(message);
      case "permission.respond":
        return handlePermissionRespond(message, command.value);
      case "elicitation.respond": {
        const auth = await deps.withAuthorizedContext(message, "message");
        if (!auth.ok) return auth.reply;
        return deps.handlePendingElicitationValue(auth, message.actor, command.value);
      }
      case "elicitation.submit":
        return handleElicitationSubmit(message);
      case "approve":
        return handleApprove(message, command.requestId, command.optionId);
      case "deny":
        return handleDeny(message, command.requestId);
      case "unknown":
        return [
          createOutbound(
            message.actor,
            msg(await deps.readMessageLocale(), "unknownCommand", {
              command: command.name,
            }),
          ),
        ];
      case "message":
        return deps.handleMessage(message);
    }
  }

  return { dispatchBotCommand };
}
