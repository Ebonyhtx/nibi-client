import { completeNewModelSelection } from "@nibi/provider";
import {
  decodeCustomModelValue,
  generateTraceId,
  normalizeAgentProviderToNibiAgent,
  type BotActor,
  type BotContextState,
  type BotDraftOptions,
  type BotInboundMessage,
  type BotOutboundMessage,
  type Locale,
  type ModelSelection,
  type NibiConfigOption,
  type NibiProvider,
  type NibiTaskMeta,
  type SelectionPrompt,
} from "@nibi/shared";
import type { ModelSelectionView } from "#src/model-provider/providerFacadeServices.js";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import {
  createOutbound,
  formatBotModelSelectionValue,
  msg,
  parseBotModelOptionValue,
  resolveOptionByValue,
} from "./helpers.js";
import type {
  BotAuthorizedCommand,
  BotContextAuthResult,
  BotModelOption,
  BotModelProviderOption,
} from "./types.js";

export interface ModelCommandHandlersOps {
  handleModelList(message: BotInboundMessage): Promise<BotOutboundMessage[]>;
  handleModelProviderSet(message: BotInboundMessage, value: string): Promise<BotOutboundMessage[]>;
  handleModelSet(message: BotInboundMessage, value: string): Promise<BotOutboundMessage[]>;
}

export function createModelCommandHandlersOps(deps: {
  withAuthorizedContext: (
    message: BotInboundMessage,
    requestedCommand: BotAuthorizedCommand,
  ) => Promise<BotContextAuthResult>;
  getContextTaskBlockReason: (
    context: BotContextState,
  ) => Promise<
    "taskRunning" | "groupTaskQueued" | "groupTaskInteraction" | "groupTaskDisconnected" | null
  >;
  resolveDraftOptionsForDisplay: (context: BotContextState) => Promise<BotDraftOptions>;
  listModelProviderOptionsForActiveTask: (
    task: Pick<NibiTaskMeta, "model" | "workspacePath" | "workspaceIdentity">,
    activeProvider: NibiProvider,
  ) => Promise<BotModelProviderOption[]>;
  readCurrentModelProviderId: (
    task: Pick<NibiTaskMeta, "model" | "workspacePath" | "workspaceIdentity">,
    options: readonly NibiConfigOption[],
    activeProvider: NibiProvider,
  ) => Promise<string | undefined>;
  formatStatusModelLabel: (
    model: string | undefined,
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
  ) => Promise<string>;
  createSelectionReply: (
    actor: BotActor,
    selection: SelectionPrompt,
    locale?: Locale,
  ) => Promise<BotOutboundMessage[]>;
  requireActiveTask: (
    message: BotInboundMessage,
    auth: { context: BotContextState; locale: Locale | undefined },
  ) => Promise<
    | { ok: true; taskId: string; task: NibiTaskMeta; configOptions: NibiConfigOption[] }
    | { ok: false; reply: BotOutboundMessage[] }
  >;
  readCurrentActiveTaskModel: (
    task: Pick<NibiTaskMeta, "model">,
    options: readonly NibiConfigOption[],
  ) => string | undefined;
  resolvePendingSelectionOption: (
    actor: BotActor,
    action: SelectionPrompt["action"],
    value: string,
  ) => SelectionPrompt["options"][number] | null;
  readModelProviderSelectionModels: (provider: unknown) => BotModelOption[];
  listModelOptionsForProviderFromActiveTask: (
    task: Pick<NibiTaskMeta, "model" | "workspacePath" | "workspaceIdentity">,
    activeProvider: NibiProvider,
    providerId: string,
  ) => Promise<BotModelOption[]>;
  ensureDraftOptions: (context: BotContextState) => Promise<BotDraftOptions>;
  listAllModelOptionsForActiveTask: (
    task: Pick<NibiTaskMeta, "model" | "workspacePath" | "workspaceIdentity">,
    activeProvider: NibiProvider,
  ) => Promise<BotModelOption[]>;
  readModelSelectionView: (
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    selection?: ModelSelection,
  ) => Promise<ModelSelectionView | null>;
  writeDraftOptions: (
    context: BotContextState,
    draftOptions: BotDraftOptions,
  ) => Promise<BotContextState>;
  createStatusReply: (
    actor: BotActor,
    context: BotContextState,
    locale: Locale | undefined,
  ) => Promise<BotOutboundMessage[]>;
  resolveCustomModelRuntimeModelId: (
    activeProvider: NibiProvider,
    customModel: { providerId: string; modelName?: string },
  ) => string | undefined;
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
}): ModelCommandHandlersOps {
  async function handleModelList(message: BotInboundMessage): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "model");
    if (!auth.ok) return auth.reply;
    const blockReason = await deps.getContextTaskBlockReason(auth.context);
    if (blockReason) {
      // Bugfix: task 运行中不展示模型选择，避免产生运行中不可用的 pending selection。
      return [createOutbound(message.actor, msg(auth.locale, blockReason))];
    }
    if (auth.context.mode === "draft" || !auth.context.activeTaskId) {
      const draftOptions = await deps.resolveDraftOptionsForDisplay(auth.context);
      const providers = await deps.listModelProviderOptionsForActiveTask(
        {
          model: formatBotModelSelectionValue(draftOptions.modelSelection),
          workspacePath: auth.context.workspacePath,
          workspaceIdentity: auth.context.workspaceIdentity,
        },
        draftOptions.provider,
      );
      if (providers.length === 0) {
        return [createOutbound(message.actor, msg(auth.locale, "modelProviderMissing"))];
      }
      const currentProviderId = await deps.readCurrentModelProviderId(
        {
          model: formatBotModelSelectionValue(draftOptions.modelSelection),
          workspacePath: auth.context.workspacePath,
          workspaceIdentity: auth.context.workspaceIdentity,
        },
        [],
        draftOptions.provider,
      );
      return deps.createSelectionReply(
        message.actor,
        {
          id: `model-${Date.now()}`,
          title: msg(auth.locale, "modelProviderSelectTitle", {
            model: await deps.formatStatusModelLabel(
              formatBotModelSelectionValue(draftOptions.modelSelection),
              auth.context,
            ),
          }),
          currentId: currentProviderId,
          action: "model.provider.set",
          options: providers,
        },
        auth.locale,
      );
    }
    const active = await deps.requireActiveTask(message, auth);
    if (!active.ok) return active.reply;
    const activeProvider = normalizeAgentProviderToNibiAgent(active.task.provider);
    if (!activeProvider) {
      return [createOutbound(message.actor, msg(auth.locale, "modelProviderMissing"))];
    }
    const providers = await deps.listModelProviderOptionsForActiveTask(active.task, activeProvider);
    if (providers.length === 0) {
      return [createOutbound(message.actor, msg(auth.locale, "modelProviderMissing"))];
    }
    const currentValue = deps.readCurrentActiveTaskModel(active.task, active.configOptions);
    const currentProviderId = await deps.readCurrentModelProviderId(
      active.task,
      active.configOptions,
      activeProvider,
    );
    return deps.createSelectionReply(
      message.actor,
      {
        id: `model-${Date.now()}`,
        title: msg(auth.locale, "modelProviderSelectTitle", {
          model: await deps.formatStatusModelLabel(currentValue, active.task),
        }),
        currentId: currentProviderId,
        action: "model.provider.set",
        options: providers,
      },
      auth.locale,
    );
  }

  async function handleModelProviderSet(
    message: BotInboundMessage,
    value: string,
  ): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "model");
    if (!auth.ok) return auth.reply;
    const blockReason = await deps.getContextTaskBlockReason(auth.context);
    if (blockReason) {
      return [createOutbound(message.actor, msg(auth.locale, blockReason))];
    }
    if (auth.context.mode === "draft" || !auth.context.activeTaskId) {
      const draftOptions = await deps.resolveDraftOptionsForDisplay(auth.context);
      const draftTask = {
        model: formatBotModelSelectionValue(draftOptions.modelSelection),
        workspacePath: auth.context.workspacePath,
        workspaceIdentity: auth.context.workspaceIdentity,
      };
      const providers = await deps.listModelProviderOptionsForActiveTask(
        draftTask,
        draftOptions.provider,
      );
      const provider =
        deps.resolvePendingSelectionOption(message.actor, "model.provider.set", value) ??
        resolveOptionByValue(providers, value);
      const providerId = provider?.id;
      if (!providerId) {
        return [createOutbound(message.actor, msg(auth.locale, "modelProviderMissing"))];
      }
      const providerModels = deps.readModelProviderSelectionModels(provider);
      const options =
        providerModels.length > 0
          ? providerModels
          : await deps.listModelOptionsForProviderFromActiveTask(
              draftTask,
              draftOptions.provider,
              providerId,
            );
      if (options.length === 0) {
        return [createOutbound(message.actor, msg(auth.locale, "modelMissing"))];
      }
      return deps.createSelectionReply(
        message.actor,
        {
          id: `model-${Date.now()}`,
          title: msg(auth.locale, "modelModelSelectTitle", {
            model: formatBotModelSelectionValue(draftOptions.modelSelection) ?? "-",
          }),
          currentId: options.some(
            (option) => option.id === formatBotModelSelectionValue(draftOptions.modelSelection),
          )
            ? formatBotModelSelectionValue(draftOptions.modelSelection)
            : undefined,
          action: "model.set",
          options,
        },
        auth.locale,
      );
    }
    const active = await deps.requireActiveTask(message, auth);
    if (!active.ok) return active.reply;
    const activeProvider = normalizeAgentProviderToNibiAgent(active.task.provider);
    if (!activeProvider) {
      return [createOutbound(message.actor, msg(auth.locale, "modelProviderMissing"))];
    }
    const providers = await deps.listModelProviderOptionsForActiveTask(active.task, activeProvider);
    const provider =
      deps.resolvePendingSelectionOption(message.actor, "model.provider.set", value) ??
      resolveOptionByValue(providers, value);
    const providerId = provider?.id;
    if (!providerId) {
      return [createOutbound(message.actor, msg(auth.locale, "modelProviderMissing"))];
    }
    const providerModels = deps.readModelProviderSelectionModels(provider);
    const options =
      providerModels.length > 0
        ? providerModels
        : await deps.listModelOptionsForProviderFromActiveTask(
            active.task,
            activeProvider,
            providerId,
          );
    if (options.length === 0) {
      return [createOutbound(message.actor, msg(auth.locale, "modelMissing"))];
    }
    const currentValue = deps.readCurrentActiveTaskModel(active.task, active.configOptions);
    return deps.createSelectionReply(
      message.actor,
      {
        id: `model-${Date.now()}`,
        title: msg(auth.locale, "modelModelSelectTitle", {
          model: currentValue ?? "-",
        }),
        currentId: options.some((option) => option.id === currentValue) ? currentValue : undefined,
        action: "model.set",
        options,
      },
      auth.locale,
    );
  }

  async function handleModelSet(
    message: BotInboundMessage,
    value: string,
  ): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "model");
    if (!auth.ok) return auth.reply;
    const blockReason = await deps.getContextTaskBlockReason(auth.context);
    if (blockReason) {
      return [createOutbound(message.actor, msg(auth.locale, blockReason))];
    }
    if (auth.context.mode === "draft" || !auth.context.activeTaskId) {
      const draftOptions = await deps.ensureDraftOptions(auth.context);
      const model =
        deps.resolvePendingSelectionOption(message.actor, "model.set", value) ??
        resolveOptionByValue(
          await deps.listAllModelOptionsForActiveTask(
            {
              model: formatBotModelSelectionValue(draftOptions.modelSelection),
              workspacePath: auth.context.workspacePath,
              workspaceIdentity: auth.context.workspaceIdentity,
            },
            draftOptions.provider,
          ),
          value,
        );
      if (!model) {
        return [createOutbound(message.actor, msg(auth.locale, "modelMissing"))];
      }
      const identity = parseBotModelOptionValue(model.id);
      const view = await deps.readModelSelectionView(auth.context);
      const selection = view && identity ? completeNewModelSelection(view, identity) : undefined;
      // Bot 的主动选模也须取目标最高档；旧菜单失效/读取失败不能清掉已保存选择。
      if (!selection) return [createOutbound(message.actor, msg(auth.locale, "modelMissing"))];
      const nextContext = await deps.writeDraftOptions(auth.context, {
        ...draftOptions,
        // 模型身份切换必须构造全新的 Selection，不能把旧模型的显式 options 带过去。
        modelSelection: selection,
      });
      return deps.createStatusReply(message.actor, nextContext, auth.locale);
    }
    const active = await deps.requireActiveTask(message, auth);
    if (!active.ok) return active.reply;
    const activeProvider = normalizeAgentProviderToNibiAgent(active.task.provider);
    if (!activeProvider) {
      return [createOutbound(message.actor, msg(auth.locale, "modelProviderMissing"))];
    }
    const model =
      deps.resolvePendingSelectionOption(message.actor, "model.set", value) ??
      resolveOptionByValue(
        await deps.listAllModelOptionsForActiveTask(active.task, activeProvider),
        value,
      );
    if (!model) return [createOutbound(message.actor, msg(auth.locale, "modelMissing"))];
    const nextModel = model.id;
    const customModel = decodeCustomModelValue(nextModel);
    const targetModel = customModel
      ? deps.resolveCustomModelRuntimeModelId(activeProvider, customModel)
      : nextModel;
    if (!targetModel) {
      return [createOutbound(message.actor, msg(auth.locale, "modelMissing"))];
    }
    const targetIdentity = customModel?.modelName
      ? {
          // Bugfix: bot /model 选择 custom provider 时，targetModel 会被降成纯模型名。
          // legacy task facade 必须额外拿到原始 provider 身份，否则同名模型会退回 nibi-agent/native。
          providerId: customModel.providerId,
          modelId: customModel.modelName,
        }
      : { providerId: activeProvider, modelId: targetModel };
    const view = await deps.readModelSelectionView(active.task);
    const targetModelSelection = view ? completeNewModelSelection(view, targetIdentity) : undefined;
    if (!targetModelSelection)
      return [createOutbound(message.actor, msg(auth.locale, "modelMissing"))];
    const traceId = generateTraceId(active.taskId);
    const nibiTaskService = await deps.resolveNibiTaskServiceForContext(active.task);
    const configOptions = await nibiTaskService.setModel({
      taskId: active.taskId,
      traceId,
      modelSelection: targetModelSelection,
    });
    await deps.broadcastTaskConfigSync({
      context: auth.context,
      taskId: active.taskId,
      task: await deps.readContextActiveTaskMeta(auth.context),
      provider: activeProvider,
      configOptions,
    });
    return deps.createStatusReply(message.actor, auth.context, auth.locale);
  }

  return {
    handleModelList,
    handleModelProviderSet,
    handleModelSet,
  };
}
