import {
  generateTraceId,
  normalizeAgentProviderToNibiAgent,
  normalizeBotReplyGranularity,
  type BotActor,
  type BotConfig,
  type BotContextState,
  type BotDraftOptions,
  type BotInboundMessage,
  type BotOutboundMessage,
  type BotProvider,
  type BotReplyGranularity,
  type BotWorkspaceRef,
  type BotsConfigFile,
  type Locale,
  type ModelSelection,
  type NibiConfigOption,
  type NibiProvider,
  type NibiTaskMeta,
  type SelectionPrompt,
} from "@nibi/shared";
import type { ModelSelectionView } from "#src/model-provider/providerFacadeServices.js";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import type { BotMessageId } from "../messages.js";
import {
  formatWorkspaceOptionLabel,
  getReplyGranularityOptions,
  resolveReplyGranularityByValue,
} from "../statusFormatting.js";
import {
  filterAllowedWorkspaces,
  isWorkspaceAllowed,
  resolveWorkspaceByValue,
} from "../workspaceHelpers.js";
import { createOutbound, msg, resolveOptionByValue } from "./helpers.js";
import type {
  BotAuthorizedCommand,
  BotContextAuthResult,
  BotModelOption,
  BotWorkspaceSelectionEntry,
  BotsRuntimeState,
} from "./types.js";

export interface ConfigCommandHandlersOps {
  handleWorkspaceList(message: BotInboundMessage): Promise<BotOutboundMessage[]>;
  handleWorkspaceSet(message: BotInboundMessage, value: string): Promise<BotOutboundMessage[]>;
  handleModeOrThoughtLevelList(
    message: BotInboundMessage,
    commandName: "mode" | "thoughtLevel",
  ): Promise<BotOutboundMessage[]>;
  handleModeOrThoughtLevelSet(
    message: BotInboundMessage,
    commandName: "mode" | "thoughtLevel",
    value: string,
  ): Promise<BotOutboundMessage[]>;
  handleReplyList(message: BotInboundMessage): Promise<BotOutboundMessage[]>;
  handleReplySet(message: BotInboundMessage, value: string): Promise<BotOutboundMessage[]>;
}

export function createConfigCommandHandlersOps(
  state: BotsRuntimeState,
  deps: {
    withAuthorizedContext: (
      message: BotInboundMessage,
      requestedCommand: BotAuthorizedCommand,
    ) => Promise<BotContextAuthResult>;
    getContextTaskBlockReason: (
      context: BotContextState,
    ) => Promise<
      "taskRunning" | "groupTaskQueued" | "groupTaskInteraction" | "groupTaskDisconnected" | null
    >;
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
    createCurrentWorkspaceRef: (context: BotContextState) => BotWorkspaceRef;
    getActorContextKey: (actor: BotActor) => string;
    createSelectionReply: (
      actor: BotActor,
      selection: SelectionPrompt,
      locale?: Locale,
    ) => Promise<BotOutboundMessage[]>;
    resolvePendingWorkspaceSelectionEntry: (
      actor: BotActor,
      value: string,
    ) => BotWorkspaceSelectionEntry | null;
    bindProject: (
      workspace: BotWorkspaceRef,
    ) => Promise<
      Pick<
        BotContextState,
        | "projectId"
        | "hostId"
        | "workspacePath"
        | "workspaceIdentity"
        | "workspaceId"
        | "additionalDirectories"
      >
    >;
    writeDraftContext: (
      context: BotContextState,
      draftOptions?: BotDraftOptions,
    ) => Promise<BotContextState>;
    buildInitializedDraftOptions: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<BotDraftOptions>;
    createStatusReply: (
      actor: BotActor,
      context: BotContextState,
      locale: Locale | undefined,
    ) => Promise<BotOutboundMessage[]>;
    ensureDraftOptions: (context: BotContextState) => Promise<BotDraftOptions>;
    listDraftConfigOptions: (
      context: BotContextState,
      draftOptions: BotDraftOptions,
      view?: ModelSelectionView | null,
    ) => Promise<NibiConfigOption[]>;
    findSelectConfigOption: (
      options: readonly NibiConfigOption[],
      configId: "model" | "mode" | "thoughtLevel",
    ) => (NibiConfigOption & { type: "select" }) | undefined;
    readConfigSelectLabelForValue: (
      options: readonly NibiConfigOption[],
      configId: "model" | "mode" | "thoughtLevel",
      value: string | undefined,
      context?: { locale?: Locale; provider?: NibiProvider },
    ) => string | undefined;
    listConfigSelectOptions: (
      options: readonly NibiConfigOption[],
      configId: "model" | "mode" | "thoughtLevel",
      context?: { locale?: Locale; provider?: NibiProvider },
    ) => BotModelOption[];
    getConfigCommandMissingMessageId: (configId: "mode" | "thoughtLevel") => BotMessageId;
    requireActiveTask: (
      message: BotInboundMessage,
      auth: { context: BotContextState; locale: Locale | undefined },
    ) => Promise<
      | { ok: true; taskId: string; task: NibiTaskMeta; configOptions: NibiConfigOption[] }
      | { ok: false; reply: BotOutboundMessage[] }
    >;
    listProviderConfigOptionsForActiveTask: (
      task: Pick<NibiTaskMeta, "workspacePath" | "workspaceIdentity">,
      activeProvider: NibiProvider | undefined,
    ) => Promise<NibiConfigOption[]>;
    readCurrentActiveTaskMode: (
      task: Pick<NibiTaskMeta, "mode">,
      options: readonly NibiConfigOption[],
    ) => string | undefined;
    readConfigSelectCurrentValue: (
      options: readonly NibiConfigOption[],
      configId: "model" | "mode" | "thoughtLevel",
    ) => string | undefined;
    readConfigSelectCurrentLabel: (
      options: readonly NibiConfigOption[],
      configId: "model" | "mode" | "thoughtLevel",
      context?: { locale?: Locale; provider?: NibiProvider },
    ) => string | undefined;
    readModelSelectionView: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
      selection?: ModelSelection,
    ) => Promise<ModelSelectionView | null>;
    resolvePendingSelectionOption: (
      actor: BotActor,
      action: SelectionPrompt["action"],
      value: string,
    ) => SelectionPrompt["options"][number] | null;
    writeDraftOptions: (
      context: BotContextState,
      draftOptions: BotDraftOptions,
    ) => Promise<BotContextState>;
    resolveNibiTaskServiceForContext: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<INibiTaskService>;
    broadcastTaskConfigSync: (params: {
      context: BotContextState;
      taskId: string;
      task?: NibiTaskMeta | null;
      provider?: NibiProvider;
      configOptions?: NibiConfigOption[];
    }) => Promise<void>;
    readContextActiveTaskMeta: (context: BotContextState) => Promise<NibiTaskMeta | null>;
    formatReplyGranularityLabel: (
      id: BotReplyGranularity | undefined,
      locale: Locale | undefined,
      provider?: BotProvider,
    ) => string;
    saveBot: (params: { bot: BotConfig }) => Promise<BotConfig>;
  },
): ConfigCommandHandlersOps {
  async function handleWorkspaceList(message: BotInboundMessage): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "workspace");
    if (!auth.ok) return auth.reply;
    const blockReason = await deps.getContextTaskBlockReason(auth.context);
    if (blockReason) {
      // Bugfix: task 运行中不展示 workspace 选择，避免用户误以为可以切换上下文。
      return [createOutbound(message.actor, msg(auth.locale, blockReason))];
    }
    const synced = await deps.normalizeBotWorkspaceConfig(
      auth.config,
      auth.bot,
      deps.createCurrentWorkspaceRef(auth.context),
    );
    const visibleWorkspaces = filterAllowedWorkspaces(
      synced.workspaces,
      synced.user.allowedWorkspaces,
    );
    const options = visibleWorkspaces.map((workspace) => ({
      id: workspace.id,
      // Bugfix: Telegram/飞书等按钮通道只展示 label，不展示 description。
      // 远端标识必须合进 label，避免 /workspace 列表看不出哪些项目来自远端。
      label: formatWorkspaceOptionLabel(workspace, auth.locale),
    }));
    if (options.length === 0) {
      state.pendingWorkspaceSelectionsByContext.delete(deps.getActorContextKey(message.actor));
      return [createOutbound(message.actor, msg(auth.locale, "workspaceMissing"))];
    }
    // Bugfix: 远端 workspace 选项必须在展示时保留 workspaceIdentity。
    // Telegram/飞书按钮会把点击变成 /workspace 序号，切换阶段若重新从 settings 解析，
    // current remote context 可能不在候选列表里，最终表现成 /workspace 不支持远端。
    state.pendingWorkspaceSelectionsByContext.set(
      deps.getActorContextKey(message.actor),
      new Map(visibleWorkspaces.map((workspace) => [workspace.id, { workspace }])),
    );
    return deps.createSelectionReply(
      message.actor,
      {
        id: `workspace-${Date.now()}`,
        title: msg(auth.locale, "workspaceSelectTitle", {
          workspace:
            visibleWorkspaces.find((workspace) => workspace.id === auth.context.workspaceId)
              ?.label ?? auth.context.workspacePath,
        }),
        currentId: auth.context.workspaceId,
        action: "workspace.set",
        options,
      },
      auth.locale,
    );
  }

  async function handleWorkspaceSet(
    message: BotInboundMessage,
    value: string,
  ): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "workspace");
    if (!auth.ok) return auth.reply;
    const blockReason = await deps.getContextTaskBlockReason(auth.context);
    if (blockReason) {
      return [createOutbound(message.actor, msg(auth.locale, blockReason))];
    }
    const synced = await deps.normalizeBotWorkspaceConfig(
      auth.config,
      auth.bot,
      deps.createCurrentWorkspaceRef(auth.context),
    );
    const workspace =
      deps.resolvePendingWorkspaceSelectionEntry(message.actor, value)?.workspace ??
      resolveWorkspaceByValue(synced.workspaces, value, synced.user.allowedWorkspaces);
    if (!workspace) return [createOutbound(message.actor, msg(auth.locale, "workspaceMissing"))];
    if (!isWorkspaceAllowed(workspace.id, synced.user.allowedWorkspaces))
      return [createOutbound(message.actor, msg(auth.locale, "workspaceOutOfScope"))];
    const context = { ...auth.context, ...(await deps.bindProject(workspace)) };
    const draftContext = await deps.writeDraftContext(
      context,
      await deps.buildInitializedDraftOptions(context),
    );
    state.pendingWorkspaceSelectionsByContext.delete(deps.getActorContextKey(message.actor));
    return deps.createStatusReply(message.actor, draftContext, auth.locale);
  }

  async function handleModeOrThoughtLevelList(
    message: BotInboundMessage,
    commandName: "mode" | "thoughtLevel",
  ): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, commandName);
    if (!auth.ok) return auth.reply;
    if (commandName === "mode" && !auth.context.group) {
      // Bot 硬锁 yolo：不提供模式选择。
      return [createOutbound(message.actor, msg(auth.locale, "modeLocked"))];
    }
    const blockReason = await deps.getContextTaskBlockReason(auth.context);
    if (blockReason) {
      // Bugfix: task 运行中不展示模式/思考级别选择，避免和正在执行的上下文配置混淆。
      return [createOutbound(message.actor, msg(auth.locale, blockReason))];
    }
    if (auth.context.mode === "draft" || !auth.context.activeTaskId) {
      const draftOptions = await deps.ensureDraftOptions(auth.context);
      const optionSource = await deps.listDraftConfigOptions(auth.context, draftOptions);
      const rawCurrentValue =
        commandName === "mode"
          ? draftOptions.mode
          : deps.findSelectConfigOption(optionSource, commandName)?.currentValue;
      const currentValue = typeof rawCurrentValue === "string" ? rawCurrentValue : undefined;
      const currentLabel = deps.readConfigSelectLabelForValue(
        optionSource,
        commandName,
        currentValue,
        { locale: auth.locale, provider: draftOptions.provider },
      );
      const selectOption = deps.findSelectConfigOption(optionSource, commandName);
      const options = deps.listConfigSelectOptions(optionSource, commandName, {
        locale: auth.locale,
        provider: draftOptions.provider,
      });
      if (options.length === 0) {
        return [
          createOutbound(
            message.actor,
            msg(auth.locale, deps.getConfigCommandMissingMessageId(commandName)),
          ),
        ];
      }
      return deps.createSelectionReply(
        message.actor,
        {
          id: `${selectOption?.id ?? commandName}-${Date.now()}`,
          title:
            commandName === "mode"
              ? msg(auth.locale, "modeSelectTitle", {
                  mode: currentLabel ?? "-",
                })
              : msg(auth.locale, "thoughtLevelSelectTitle", {
                  level: currentLabel ?? "-",
                }),
          currentId: currentValue,
          action: `${commandName}.set` as SelectionPrompt["action"],
          options,
        },
        auth.locale,
      );
    }
    const active = await deps.requireActiveTask(message, auth);
    if (!active.ok) return active.reply;
    const optionSource =
      commandName === "mode" && active.task.provider
        ? await deps.listProviderConfigOptionsForActiveTask(
            active.task,
            normalizeAgentProviderToNibiAgent(active.task.provider),
          )
        : active.configOptions;
    const currentValue =
      commandName === "mode"
        ? deps.readCurrentActiveTaskMode(active.task, active.configOptions)
        : deps.readConfigSelectCurrentValue(active.configOptions, commandName);
    const currentLabel =
      commandName === "mode"
        ? deps.readConfigSelectLabelForValue(optionSource, commandName, currentValue, {
            locale: auth.locale,
            provider: normalizeAgentProviderToNibiAgent(active.task.provider),
          })
        : deps.readConfigSelectCurrentLabel(active.configOptions, commandName, {
            locale: auth.locale,
            provider: normalizeAgentProviderToNibiAgent(active.task.provider),
          });
    const selectOption = deps.findSelectConfigOption(optionSource, commandName);
    const options = deps.listConfigSelectOptions(optionSource, commandName, {
      locale: auth.locale,
      provider: normalizeAgentProviderToNibiAgent(active.task.provider),
    });
    if (options.length === 0) {
      return [
        createOutbound(
          message.actor,
          msg(auth.locale, deps.getConfigCommandMissingMessageId(commandName)),
        ),
      ];
    }
    return deps.createSelectionReply(
      message.actor,
      {
        id: `${selectOption?.id ?? commandName}-${Date.now()}`,
        title:
          commandName === "mode"
            ? msg(auth.locale, "modeSelectTitle", {
                mode: currentLabel ?? "-",
              })
            : msg(auth.locale, "thoughtLevelSelectTitle", {
                level: currentLabel ?? "-",
              }),
        currentId: currentValue,
        action: `${commandName}.set` as SelectionPrompt["action"],
        options,
      },
      auth.locale,
    );
  }

  async function handleModeOrThoughtLevelSet(
    message: BotInboundMessage,
    commandName: "mode" | "thoughtLevel",
    value: string,
  ): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, commandName);
    if (!auth.ok) return auth.reply;
    if (commandName === "mode" && !auth.context.group) {
      // Bot 硬锁 yolo：拒绝任何模式切换请求。
      return [createOutbound(message.actor, msg(auth.locale, "modeLocked"))];
    }
    const blockReason = await deps.getContextTaskBlockReason(auth.context);
    if (blockReason) {
      return [createOutbound(message.actor, msg(auth.locale, blockReason))];
    }
    if (auth.context.mode === "draft" || !auth.context.activeTaskId) {
      const originalOptions = await deps.ensureDraftOptions(auth.context);
      const view = await deps.readModelSelectionView(auth.context, originalOptions.modelSelection);
      const optionSource = await deps.listDraftConfigOptions(auth.context, originalOptions, view);
      // 同一个快照给出候选与当前模型；失效原意图不能因副本为空退回 preferred。
      const draftOptions = {
        ...originalOptions,
        modelSelection:
          (originalOptions.modelSelection ? view?.effectiveSelection : view?.preferredSelection) ??
          undefined,
      };
      const displayOptions = deps.listConfigSelectOptions(optionSource, commandName, {
        locale: auth.locale,
        provider: draftOptions.provider,
      });
      const option =
        deps.resolvePendingSelectionOption(
          message.actor,
          `${commandName}.set` as SelectionPrompt["action"],
          value,
        ) ?? resolveOptionByValue(displayOptions, value);
      if (option && !displayOptions.some((candidate) => candidate.id === option.id)) {
        return [
          createOutbound(
            message.actor,
            msg(auth.locale, deps.getConfigCommandMissingMessageId(commandName)),
          ),
        ];
      }
      if (!option) {
        return [
          createOutbound(
            message.actor,
            msg(auth.locale, deps.getConfigCommandMissingMessageId(commandName)),
          ),
        ];
      }
      const nextContext = await deps.writeDraftOptions(auth.context, {
        ...draftOptions,
        ...(commandName === "mode"
          ? { mode: option.id }
          : draftOptions.modelSelection
            ? {
                modelSelection: {
                  ...draftOptions.modelSelection,
                  options: {
                    ...draftOptions.modelSelection.options,
                    reasoningLevel: option.id,
                  },
                },
              }
            : {}),
      });
      return deps.createStatusReply(message.actor, nextContext, auth.locale);
    }
    const active = await deps.requireActiveTask(message, auth);
    if (!active.ok) return active.reply;
    const optionSource =
      commandName === "mode" && active.task.provider
        ? await deps.listProviderConfigOptionsForActiveTask(active.task, active.task.provider)
        : active.configOptions;
    const selectOption = deps.findSelectConfigOption(optionSource, commandName);
    const displayOptions = deps.listConfigSelectOptions(optionSource, commandName, {
      locale: auth.locale,
      provider: active.task.provider,
    });
    const option =
      deps.resolvePendingSelectionOption(
        message.actor,
        `${commandName}.set` as SelectionPrompt["action"],
        value,
      ) ?? resolveOptionByValue(displayOptions, value);
    if (!option) {
      return [
        createOutbound(
          message.actor,
          msg(auth.locale, deps.getConfigCommandMissingMessageId(commandName)),
        ),
      ];
    }
    if (!selectOption?.id) {
      return [
        createOutbound(
          message.actor,
          msg(auth.locale, deps.getConfigCommandMissingMessageId(commandName)),
        ),
      ];
    }
    const traceId = generateTraceId(active.taskId);
    const nibiTaskService = await deps.resolveNibiTaskServiceForContext(auth.context);
    const configOptions = await nibiTaskService.setConfigOption({
      taskId: active.taskId,
      traceId,
      configId: selectOption.id,
      value: option.id,
    });
    await deps.broadcastTaskConfigSync({
      context: auth.context,
      taskId: active.taskId,
      task: await deps.readContextActiveTaskMeta(auth.context),
      provider: active.task.provider,
      configOptions,
    });
    return deps.createStatusReply(message.actor, auth.context, auth.locale);
  }

  async function handleReplyList(message: BotInboundMessage): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "reply");
    if (!auth.ok) return auth.reply;
    return deps.createSelectionReply(
      message.actor,
      {
        id: `reply-${Date.now()}`,
        title: msg(auth.locale, "replySelectTitle", {
          mode: deps.formatReplyGranularityLabel(
            auth.bot.replyMode,
            auth.locale,
            auth.bot.provider,
          ),
        }),
        currentId: normalizeBotReplyGranularity(auth.bot.provider, auth.bot.replyMode),
        action: "reply.set",
        options: getReplyGranularityOptions(auth.locale, auth.bot.provider),
      },
      auth.locale,
    );
  }

  async function handleReplySet(
    message: BotInboundMessage,
    value: string,
  ): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "reply");
    if (!auth.ok) return auth.reply;
    const replyGranularity = resolveReplyGranularityByValue(value, auth.locale, auth.bot.provider);
    if (!replyGranularity) return [createOutbound(message.actor, msg(auth.locale, "replyMissing"))];
    await deps.saveBot({
      bot: {
        ...auth.bot,
        replyMode: replyGranularity.id,
      },
    });
    return deps.createStatusReply(message.actor, auth.context, auth.locale);
  }

  return {
    handleWorkspaceList,
    handleWorkspaceSet,
    handleModeOrThoughtLevelList,
    handleModeOrThoughtLevelSet,
    handleReplyList,
    handleReplySet,
  };
}
