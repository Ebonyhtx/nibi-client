import {
  isFeishuBotProvider,
  normalizeBotReplyGranularity,
  type BotActor,
  type BotConfig,
  type BotContextState,
  type BotDraftOptions,
  type BotInboundMessage,
  type BotOutboundMessage,
  type BotPendingElicitation,
  type BotWorkspaceRef,
  type BotsConfigFile,
  type Locale,
  type SelectionPrompt,
} from "@nibi/shared";
import {
  findAuthorizedBot,
  findBot,
  findBoundUser,
  isUserCommandAllowed,
} from "../botConfigHelpers.js";
import { normalizeBotCommandPolicy } from "../config.js";
import { parseBotCommand } from "../commandParser.js";
import {
  canAnswerGroupQuestion,
  getBotConversationKey,
  getBotStateKey,
  isGroupOwnerCommand,
} from "../groupSessions.js";
import { stripModelProviderDescriptionsForTextSelection } from "../statusFormatting.js";
import {
  getWorkspaceKey,
  getWorkspaceLabel,
  isWorkspaceAllowed,
  normalizeAllowedWorkspaces,
} from "../workspaceHelpers.js";
import { createOutbound, formatSelectionFallback, msg, validateBotConfig } from "./helpers.js";
import {
  botsLogger,
  REMOTE_RECONNECT_DEDUPE_TTL_MS,
  REMOTE_RECONNECT_DELIVERY_DEDUPE_TTL_MS,
  type BotAuthorizedCommand,
  type BotContextAuthResult,
  type BotContextAuthSuccess,
  type BotRemoteWorkspaceReconnectResult,
  type BotsRuntimeState,
} from "./types.js";

export interface AuthorizedContextAndStatusOps {
  createSelectionReply(
    actor: BotActor,
    selection: SelectionPrompt,
    locale?: Locale,
    extras?: Pick<BotOutboundMessage, "elicitation" | "locale">,
  ): Promise<BotOutboundMessage[]>;
  handleSelectionCancel(message: BotInboundMessage): Promise<BotOutboundMessage[]>;
  handleReconnect(
    message: BotInboundMessage,
    options?: { onReconnectStart?: (auth: BotContextAuthSuccess) => Promise<void> },
  ): Promise<BotOutboundMessage[]>;
  withAuthorizedContext(
    message: BotInboundMessage,
    requestedCommand: BotAuthorizedCommand,
  ): Promise<BotContextAuthResult>;
  handleBind(message: BotInboundMessage, code: string): Promise<BotOutboundMessage[]>;
  handleStatus(message: BotInboundMessage): Promise<BotOutboundMessage[]>;
  handleHelp(message: BotInboundMessage): Promise<BotOutboundMessage[]>;
}

export function createAuthorizedContextAndStatusOps(
  state: BotsRuntimeState,
  deps: {
    markCurrentSelection: (
      selection: SelectionPrompt,
      locale: Locale | undefined,
    ) => SelectionPrompt;
    getActorContextKey: (actor: BotActor) => string;
    clearPendingSelection: (actor: BotActor) => void;
    readMessageLocale: () => Promise<Locale | undefined>;
    submitPendingElicitation: (
      auth: { bot: BotConfig; context: BotContextState; locale: Locale | undefined },
      actor: BotActor,
      pending: BotPendingElicitation,
      action: "accept" | "decline" | "cancel",
      content?: Record<string, unknown>,
    ) => Promise<BotOutboundMessage[]>;
    reconnectRemoteWorkspaceForBot: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<BotRemoteWorkspaceReconnectResult>;
    administratorReply: (
      actor: BotActor,
      bot: Pick<BotConfig, "providerUserId">,
      reason: string,
      reply: BotOutboundMessage,
    ) => BotOutboundMessage;
    buildInitializedDraftOptions: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<BotDraftOptions>;
    writeContext: (
      context: BotContextState,
      updateAuthorization?: boolean,
      expectedTaskId?: string | null,
    ) => Promise<void>;
    reconcilePrivateSynchronization: (botId: string) => Promise<void>;
    isRemoteWorkspaceConnected: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<boolean>;
    readContext: (actor: BotActor, bot: BotConfig) => Promise<BotContextState | null>;
    normalizeBotWorkspaceConfig: (
      config: BotsConfigFile,
      bot: BotConfig,
      currentWorkspace?: BotWorkspaceRef,
    ) => Promise<{
      config: BotsConfigFile;
      bot: BotConfig;
      user: BotConfig;
      workspaces: BotWorkspaceRef[];
    }>;
    blockDisconnectedRemoteWorkspace: (params: {
      message: BotInboundMessage;
      context: BotContextState;
      locale: Locale | undefined;
      requestedCommand: BotAuthorizedCommand;
    }) => Promise<BotOutboundMessage[] | null>;
    sendTyping: (bot: BotConfig, actor: BotActor) => Promise<void>;
    writeBotConfig: (next: BotsConfigFile) => Promise<BotsConfigFile>;
    createStatusReply: (
      actor: BotActor,
      context: BotContextState,
      locale: Locale | undefined,
    ) => Promise<BotOutboundMessage[]>;
    buildHelpText: (
      locale: Locale | undefined,
      bot: Pick<BotConfig, "allowedCommands">,
      groupRole?: "owner" | "member",
    ) => string;
  },
): AuthorizedContextAndStatusOps {
  async function createSelectionReply(
    actor: BotActor,
    selection: SelectionPrompt,
    locale?: Locale,
    extras: Pick<BotOutboundMessage, "elicitation" | "locale"> = {},
  ): Promise<BotOutboundMessage[]> {
    const markedSelection = deps.markCurrentSelection(selection, locale);
    // Bugfix: 微信没有原生选项卡能力，只能走纯文本编号选项。
    // 之前纯文本 fallback 会同时展示标题里的“当前”和选项上的“当前”标记，
    // 微信回复看起来像重复状态文案；这里让标题负责说明当前状态，列表只保留可回复的编号。
    const supportsStructuredSelection = actor.provider !== "weixin";
    // Bugfix: 微信 /model 第一层选择的是供应商，之前复用 description 把模型列表也拼进同一行，
    // 导致用户还没选供应商就看到两层信息。纯文本通道先只展示供应商，模型放到下一层再展示。
    const textSelection = stripModelProviderDescriptionsForTextSelection(selection);
    const displaySelection = supportsStructuredSelection
      ? markedSelection
      : { ...textSelection, cancelLabel: markedSelection.cancelLabel };
    state.pendingSelectionsByContext.set(deps.getActorContextKey(actor), displaySelection);
    // 其他 provider 保留 selection，让 Telegram/飞书/Lark 渲染原生选项，也让 Webhook 接收结构化选项。
    const text = supportsStructuredSelection
      ? displaySelection.title
      : formatSelectionFallback(displaySelection, locale);
    return [
      createOutbound(actor, text, supportsStructuredSelection ? displaySelection : undefined, {
        ...extras,
        locale,
      }),
    ];
  }

  async function handleSelectionCancel(message: BotInboundMessage): Promise<BotOutboundMessage[]> {
    const locale = await deps.readMessageLocale();
    const actorContextKey = deps.getActorContextKey(message.actor);
    const pendingSelection = state.pendingSelectionsByContext.get(actorContextKey);
    if (message.actor.chatType === "group") {
      const auth = await withAuthorizedContext(message, "message");
      if (!auth.ok) return auth.reply;
      deps.clearPendingSelection(message.actor);
      return deps.createStatusReply(message.actor, auth.context, locale);
    }
    if (pendingSelection?.action === "elicitation.respond") {
      const auth = await withAuthorizedContext(message, "message");
      if (!auth.ok) return auth.reply;
      const pending = auth.context.pendingElicitation;
      if (!pending) {
        deps.clearPendingSelection(message.actor);
        return [createOutbound(message.actor, msg(auth.locale, "elicitationExpired"))];
      }
      deps.clearPendingSelection(message.actor);
      return deps.submitPendingElicitation(auth, message.actor, pending, "cancel");
    }
    if (!state.pendingSelectionsByContext.has(actorContextKey)) {
      const auth = await withAuthorizedContext(message, "message");
      if (auth.ok && auth.context.pendingElicitation) {
        return deps.submitPendingElicitation(
          auth,
          message.actor,
          auth.context.pendingElicitation,
          "cancel",
        );
      }
      return [createOutbound(message.actor, msg(locale, "unknownCommand", { command: "0" }))];
    }
    deps.clearPendingSelection(message.actor);
    const auth = await withAuthorizedContext(message, "message");
    if (!auth.ok) return auth.reply;
    return deps.createStatusReply(message.actor, auth.context, auth.locale);
  }

  function buildRemoteReconnectCommandKey(
    actor: BotActor,
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
  ): string {
    return [
      actor.botId,
      actor.provider,
      actor.chatId ?? actor.providerUserId,
      getWorkspaceKey(context.workspacePath, context.workspaceIdentity),
    ].join("::");
  }

  function buildRemoteReconnectDeliveryKey(message: BotInboundMessage): string | null {
    const providerMessageId = message.actor.providerMessageId?.trim();
    if (!providerMessageId) return null;
    return [
      message.actor.botId,
      message.actor.provider,
      message.actor.chatId ?? message.actor.providerUserId,
      providerMessageId,
    ].join("::");
  }

  function pruneRecentRemoteReconnectDeliveryDedupe(now: number): void {
    for (const [key, at] of state.recentRemoteReconnectDeliveryAtByKey) {
      if (now - at >= REMOTE_RECONNECT_DELIVERY_DEDUPE_TTL_MS) {
        state.recentRemoteReconnectDeliveryAtByKey.delete(key);
      }
    }
  }

  async function performRemoteReconnect(
    message: BotInboundMessage,
    auth: BotContextAuthSuccess,
  ): Promise<BotOutboundMessage[]> {
    let result: BotRemoteWorkspaceReconnectResult;
    try {
      result = await deps.reconnectRemoteWorkspaceForBot(auth.context);
    } catch (error) {
      result = { ok: false, message: error instanceof Error ? error.message : String(error) };
    }
    if (!result.ok) {
      return [
        deps.administratorReply(
          message.actor,
          auth.bot,
          "remote",
          createOutbound(
            message.actor,
            msg(auth.locale, "remoteReconnectFailed", {
              workspacePath: auth.context.workspacePath,
              message: result.message ?? "unknown",
            }),
          ),
        ),
      ];
    }
    state.adminAttention.clear(message.actor, auth.bot.providerUserId, "remote");
    if (auth.context.mode === "draft" || !auth.context.activeTaskId) {
      const draftOptions = await deps.buildInitializedDraftOptions(auth.context);
      await deps.writeContext({ ...auth.context, draftOptions });
    }
    await deps.reconcilePrivateSynchronization(auth.context.botId);
    // 成功重连后统一回完整状态，避免命令完成文案和 /status 内容分裂。
    return deps.createStatusReply(message.actor, auth.context, auth.locale);
  }

  async function handleReconnect(
    message: BotInboundMessage,
    options: { onReconnectStart?: (auth: BotContextAuthSuccess) => Promise<void> } = {},
  ): Promise<BotOutboundMessage[]> {
    const auth = await withAuthorizedContext(message, "workspace");
    if (!auth.ok) return auth.reply;
    if (!auth.context.workspaceIdentity) {
      return [createOutbound(message.actor, msg(auth.locale, "remoteReconnectLocal"))];
    }
    if (!state.deps.remoteWorkspaceService) {
      return [
        createOutbound(
          message.actor,
          msg(auth.locale, "remoteReconnectUnavailable", {
            workspacePath: auth.context.workspacePath,
          }),
        ),
      ];
    }
    const now = Date.now();
    pruneRecentRemoteReconnectDeliveryDedupe(now);
    const deliveryKey = buildRemoteReconnectDeliveryKey(message);
    if (deliveryKey && state.recentRemoteReconnectDeliveryAtByKey.has(deliveryKey)) return [];
    // Bugfix: 飞书/微信/Telegram 都可能重投同一条 provider message。
    // /reconnect 有副作用，必须在真正执行前就按 provider message id 幂等，
    // 否则重投会再次命中“已连接”分支，用户会看到重复的成功提示。
    if (deliveryKey) state.recentRemoteReconnectDeliveryAtByKey.set(deliveryKey, now);

    const reconnectKey = buildRemoteReconnectCommandKey(message.actor, auth.context);
    const pendingReconnect = state.pendingRemoteReconnectsByKey.get(reconnectKey);
    if (pendingReconnect) {
      await pendingReconnect.catch(() => []);
      return [];
    }
    const recentReconnectAt = state.recentRemoteReconnectAtByKey.get(reconnectKey);
    if (
      recentReconnectAt !== undefined &&
      now - recentReconnectAt < REMOTE_RECONNECT_DEDUPE_TTL_MS
    ) {
      return [];
    }
    if (await deps.isRemoteWorkspaceConnected(auth.context)) {
      return deps.createStatusReply(message.actor, auth.context, auth.locale);
    }

    // Bugfix: Feishu/Lark/Webhook 这类 provider 可能把同一条 /reconnect 在短时间内重复投递。
    // /reconnect 本身有副作用，必须按 bot+用户+workspace 做幂等，否则会同时出现“已连接”和“正在重连”等互相打架的状态。
    const reconnectPromise = (async () => {
      if (options.onReconnectStart) {
        try {
          await options.onReconnectStart(auth);
        } catch (error) {
          // Bugfix: “正在重连”只是即时状态提示，发送失败不能中断真正的远端重连。
          botsLogger.warn(
            undefined,
            `send reconnect starting failed provider=${message.actor.provider} bot=${message.botId} user=${message.actor.providerUserId}: ${error instanceof Error ? error.message : String(error)}`,
          );
        }
      }
      return performRemoteReconnect(message, auth);
    })();
    state.pendingRemoteReconnectsByKey.set(reconnectKey, reconnectPromise);
    try {
      const replies = await reconnectPromise;
      state.recentRemoteReconnectAtByKey.set(reconnectKey, Date.now());
      return replies;
    } finally {
      state.pendingRemoteReconnectsByKey.delete(reconnectKey);
    }
  }

  async function withAuthorizedContext(
    message: BotInboundMessage,
    requestedCommand: BotAuthorizedCommand,
  ): Promise<BotContextAuthResult> {
    const locale = await deps.readMessageLocale();
    const config = await state.repo.readConfig();
    const bot = findAuthorizedBot(config, message.actor);
    if (!bot || bot.id !== message.botId) {
      return {
        ok: false,
        reply: [createOutbound(message.actor, msg(locale, "botDisabled"))],
      };
    }
    if (message.actor.chatType !== "private" && !isFeishuBotProvider(bot.provider)) {
      return {
        ok: false,
        reply: [createOutbound(message.actor, msg(locale, "privateChatOnly"))],
      };
    }
    const groupContext =
      message.actor.chatType === "group" ? await deps.readContext(message.actor, bot) : null;
    if (message.actor.chatType === "group") {
      if (!groupContext?.group?.enabled || groupContext.group.ownerId !== bot.providerUserId) {
        return {
          ok: false,
          reply: [
            {
              ...deps.administratorReply(
                message.actor,
                bot,
                "group-disabled",
                createOutbound(message.actor, msg(locale, "groupNotEnabled")),
              ),
              callbackToastOnly: true,
            },
          ],
        };
      }
      if (message.groupCard || message.groupCardAction) {
        const card = message.groupCard;
        if (
          !card ||
          card.chatId !== groupContext.group.chatId ||
          card.threadId !== message.actor.threadId ||
          getBotConversationKey({ botId: bot.id, chatType: "group", ...card }) !==
            getBotStateKey(groupContext) ||
          card.taskId !== groupContext.activeTaskId ||
          card.authorizationId !== groupContext.group.authorizationId
        ) {
          return {
            ok: false,
            reply: [
              {
                ...createOutbound(message.actor, msg(locale, "elicitationExpired")),
                callbackToastOnly: true,
              },
            ],
          };
        }
      }
      state.adminAttention.clear(message.actor, bot.providerUserId, "group-disabled");
      if (
        requestedCommand === "reply" ||
        (isGroupOwnerCommand(requestedCommand) &&
          message.actor.providerUserId !== bot.providerUserId)
      ) {
        return {
          ok: false,
          reply: [
            {
              ...(requestedCommand === "reply"
                ? createOutbound(message.actor, msg(locale, "groupOwnerOnly"))
                : deps.administratorReply(
                    message.actor,
                    bot,
                    requestedCommand === "approve" && groupContext.pendingPermissionOptions?.[0]
                      ? `permission:${groupContext.activeTaskId}:${groupContext.pendingPermissionOptions[0].requestId}`
                      : "owner-command",
                    createOutbound(message.actor, msg(locale, "groupOwnerOnly")),
                  )),
              callbackToastOnly: true,
            },
          ],
        };
      }
    }
    if (
      groupContext &&
      message.actor.providerUserId === bot.providerUserId &&
      isGroupOwnerCommand(requestedCommand)
    ) {
      state.adminAttention.clear(message.actor, bot.providerUserId, "owner-command");
    }
    const user = groupContext
      ? {
          ...bot,
          currentOptions: groupContext.group!.currentOptions,
          replyMode: "summary_changes" as const,
        }
      : findBoundUser(bot, message.actor);
    if (!user) {
      return {
        ok: false,
        reply: [createOutbound(message.actor, msg(locale, "userNotBound"))],
      };
    }
    if (!isUserCommandAllowed(user, requestedCommand)) {
      return {
        ok: false,
        reply: [createOutbound(message.actor, msg(locale, "commandNotAllowed"))],
      };
    }
    if (groupContext?.group) {
      const parsed = parseBotCommand(message.commandText ?? message.text);
      const isAnswer =
        message.senderType !== "app" &&
        (Boolean(message.elicitationResponse) ||
          parsed.type === "elicitation.respond" ||
          parsed.type === "elicitation.submit");
      if (
        isAnswer &&
        !canAnswerGroupQuestion(
          message.actor.providerUserId,
          groupContext.group.ownerId,
          groupContext.group.initiatorId,
          groupContext.pendingElicitation?.renderContext?.kind === "plan_approval",
        )
      ) {
        return {
          ok: false,
          reply: [
            {
              ...(groupContext.pendingElicitation?.renderContext?.kind === "plan_approval"
                ? deps.administratorReply(
                    message.actor,
                    bot,
                    `plan:${groupContext.activeTaskId}:${groupContext.pendingElicitation.requestId}`,
                    createOutbound(message.actor, msg(locale, "groupOwnerOnly")),
                  )
                : createOutbound(message.actor, msg(locale, "groupOwnerOnly"))),
              callbackToastOnly: true,
            },
          ],
        };
      }
    }
    const context = groupContext ?? (await deps.readContext(message.actor, bot));
    if (!context) {
      return {
        ok: false,
        reply: [
          deps.administratorReply(
            message.actor,
            bot,
            "workspace",
            createOutbound(message.actor, msg(locale, "noWorkspaceAllowed")),
          ),
        ],
      };
    }
    const synced = context.group
      ? { config, bot, user }
      : await deps.normalizeBotWorkspaceConfig(config, bot, {
          id:
            context.workspaceId ??
            getWorkspaceKey(context.workspacePath, context.workspaceIdentity),
          label: getWorkspaceLabel(context.workspacePath),
          workspacePath: context.workspacePath,
          workspaceIdentity: context.workspaceIdentity,
        });
    if (
      context.workspaceId &&
      !isWorkspaceAllowed(context.workspaceId, synced.user.allowedWorkspaces)
    ) {
      return {
        ok: false,
        reply: [
          deps.administratorReply(
            message.actor,
            bot,
            "workspace",
            createOutbound(message.actor, msg(locale, "workspaceOutOfScope")),
          ),
        ],
      };
    }
    const remoteDisconnectedReply = await deps.blockDisconnectedRemoteWorkspace({
      message,
      context,
      locale,
      requestedCommand,
    });
    if (remoteDisconnectedReply) {
      return { ok: false, reply: remoteDisconnectedReply };
    }
    if (isFeishuBotProvider(bot.provider) && !context.group) {
      // Bugfix: 飞书短命令 typing 现在由同步回复完成后显式删除。
      // 这里必须等 reaction 创建完成，否则 stopInboundTyping 可能先执行，最终留下无法清理的 Typing reaction。
      await deps.sendTyping(bot, message.actor);
    } else if (!context.group) {
      void deps.sendTyping(bot, message.actor);
    }
    return {
      ok: true,
      config: synced.config,
      bot: synced.bot,
      user: groupContext ? user : synced.user,
      context,
      locale,
    };
  }

  async function handleBind(
    message: BotInboundMessage,
    code: string,
  ): Promise<BotOutboundMessage[]> {
    const locale = await deps.readMessageLocale();
    if (message.actor.chatType !== "private") {
      return [createOutbound(message.actor, msg(locale, "bindPrivateOnly"))];
    }
    const record = state.bindCodes.get(code.trim().toUpperCase());
    if (!record || record.expiresAt <= Date.now() || record.botId !== message.botId) {
      return [createOutbound(message.actor, msg(locale, "bindCodeInvalid"))];
    }
    const config = await state.repo.readConfig();
    const bot = findBot(config, record.botId);
    if (!bot) {
      return [createOutbound(message.actor, msg(locale, "bindBotMissing"))];
    }
    // Bot 配置化后 /bind 只绑定当前 bot，不再向 bot 追加 allowedUsers。
    // 重新绑定会覆盖旧 providerUserId，保证一个 bot 同一时间只有一个沟通对象。
    const nextBot: BotConfig = {
      ...bot,
      providerUserId: message.actor.providerUserId,
      displayName: message.actor.displayName,
      allowedWorkspaces: normalizeAllowedWorkspaces(record.allowedWorkspaces),
      allowedCommands: normalizeBotCommandPolicy(bot.allowedCommands),
      replyMode: normalizeBotReplyGranularity(bot.provider, bot.replyMode),
    };
    validateBotConfig(config, nextBot);
    await deps.writeBotConfig({
      ...config,
      bots: config.bots.map((item) => (item.id === nextBot.id ? nextBot : item)),
    });
    state.bindCodes.delete(record.code);
    return [
      createOutbound(
        message.actor,
        [msg(locale, "bindSuccess"), deps.buildHelpText(locale, nextBot)].join("\n\n"),
      ),
    ];
  }

  async function handleStatus(message: BotInboundMessage): Promise<BotOutboundMessage[]> {
    const auth = await withAuthorizedContext(message, "status");
    if (!auth.ok) return auth.reply;
    // 群内 /status 与配置后的状态回复共用脱敏入口，避免单独分支泄露绝对路径。
    return deps.createStatusReply(message.actor, auth.context, auth.locale);
  }

  async function handleHelp(message: BotInboundMessage): Promise<BotOutboundMessage[]> {
    const auth = await withAuthorizedContext(message, "help");
    if (!auth.ok) return auth.reply;
    return [
      createOutbound(
        message.actor,
        deps.buildHelpText(
          auth.locale,
          auth.bot,
          auth.context.group
            ? message.actor.providerUserId === auth.context.group.ownerId
              ? "owner"
              : "member"
            : undefined,
        ),
      ),
    ];
  }

  return {
    createSelectionReply,
    handleSelectionCancel,
    handleReconnect,
    withAuthorizedContext,
    handleBind,
    handleStatus,
    handleHelp,
  };
}
