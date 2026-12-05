import {
  normalizeAgentProviderToNibiAgent,
  normalizeBotReplyGranularity,
  encodeCustomModelValue,
  decodeCustomModelValue,
  type BotContextState,
  type BotDraftOptions,
  type BotProvider,
  type BotReplyGranularity,
  type Locale,
  type NibiConfigOption,
  type NibiProvider,
  type NibiTaskMeta,
  type NibiTaskMode,
  type SelectionPrompt,
  type ModelSelection,
} from "@nibi/shared";
import type {
  IModelSelectionService,
  ModelSelectionView,
} from "#src/model-provider/providerFacadeServices.js";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import type { BotUserConfigOptionsParams } from "../bots.js";
import { getDefaultBotReplyGranularity } from "../config.js";
import type { BotMessageId } from "../messages.js";
import { getNativeModelProviderId } from "../modelSelectionHelpers.js";
import { getReplyGranularityOptions } from "../statusFormatting.js";
import { isRecord, msg } from "./helpers.js";
import {
  BOT_FORCED_MODE,
  botsLogger,
  DEFAULT_BOT_NIBI_PROVIDER,
  type BotModelOption,
  type BotModelProviderOption,
  type BotsRuntimeState,
} from "./types.js";

export interface ConfigAndDraftOps {
  formatReplyGranularityLabel(
    id: BotReplyGranularity | undefined,
    locale: Locale | undefined,
    provider?: BotProvider,
  ): string;
  markCurrentSelection(selection: SelectionPrompt, locale: Locale | undefined): SelectionPrompt;
  listUserConfigOptions(params: BotUserConfigOptionsParams): Promise<NibiConfigOption[]>;
  listActiveTaskConfigOptions(
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    taskId: string,
  ): Promise<NibiConfigOption[]>;
  findSelectConfigOption(
    options: readonly NibiConfigOption[],
    configId: "model" | "mode" | "thoughtLevel",
  ): (NibiConfigOption & { type: "select" }) | undefined;
  listConfigSelectOptions(
    options: readonly NibiConfigOption[],
    configId: "model" | "mode" | "thoughtLevel",
    context?: { locale?: Locale; provider?: NibiProvider },
  ): BotModelOption[];
  getConfigCommandMissingMessageId(configId: "mode" | "thoughtLevel"): BotMessageId;
  getModeDisplayLabel(
    locale: Locale | undefined,
    provider: NibiProvider | undefined,
    option: Pick<BotModelOption, "id" | "label">,
  ): string;
  readModelSelectionView(
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    selection?: ModelSelection,
  ): Promise<ModelSelectionView | null>;
  listModelSelectionProviderOptions(
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
  ): Promise<BotModelProviderOption[]>;
  listModelProviderOptionsForActiveTask(
    task: Pick<NibiTaskMeta, "model" | "workspacePath" | "workspaceIdentity">,
    activeProvider: NibiProvider,
  ): Promise<BotModelProviderOption[]>;
  listModelOptionsForProviderFromActiveTask(
    task: Pick<NibiTaskMeta, "model" | "workspacePath" | "workspaceIdentity">,
    activeProvider: NibiProvider,
    providerId: string,
  ): Promise<BotModelOption[]>;
  readModelProviderSelectionModels(provider: unknown): BotModelOption[];
  listAllModelOptionsForActiveTask(
    task: Pick<NibiTaskMeta, "model" | "workspacePath" | "workspaceIdentity">,
    activeProvider: NibiProvider,
  ): Promise<BotModelOption[]>;
  readCurrentActiveTaskModel(
    task: Pick<NibiTaskMeta, "model">,
    options: readonly NibiConfigOption[],
  ): string | undefined;
  formatStatusModelLabel(
    model: string | undefined,
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
  ): Promise<string>;
  readCurrentModelProviderId(
    task: Pick<NibiTaskMeta, "model" | "workspacePath" | "workspaceIdentity">,
    options: readonly NibiConfigOption[],
    activeProvider: NibiProvider,
  ): Promise<string | undefined>;
  resolveCustomModelRuntimeModelId(
    activeProvider: NibiProvider,
    customModel: { providerId: string; modelName?: string },
  ): string | undefined;
  readConfigSelectCurrentValue(
    options: readonly NibiConfigOption[],
    configId: "model" | "mode" | "thoughtLevel",
  ): string | undefined;
  resolveSupportedDraftMode(
    options: readonly NibiConfigOption[],
    mode: string | undefined,
    provider: NibiProvider,
  ): string | undefined;
  readConfigSelectCurrentLabel(
    options: readonly NibiConfigOption[],
    configId: "model" | "mode" | "thoughtLevel",
    context?: { locale?: Locale; provider?: NibiProvider },
  ): string | undefined;
  readConfigSelectLabelForValue(
    options: readonly NibiConfigOption[],
    configId: "model" | "mode" | "thoughtLevel",
    value: string | undefined,
    context?: { locale?: Locale; provider?: NibiProvider },
  ): string | undefined;
  readCurrentActiveTaskMode(
    task: Pick<NibiTaskMeta, "mode">,
    options: readonly NibiConfigOption[],
  ): string | undefined;
  listProviderConfigOptionsForActiveTask(
    task: Pick<NibiTaskMeta, "workspacePath" | "workspaceIdentity">,
    activeProvider: NibiProvider | undefined,
  ): Promise<NibiConfigOption[]>;
  normalizeBotDraftOptions(draftOptions: BotDraftOptions): BotDraftOptions;
  buildInitializedDraftOptions(
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    provider?: NibiProvider,
  ): Promise<BotDraftOptions>;
  buildActiveTaskDraftOptions(context: BotContextState): Promise<BotDraftOptions>;
  ensureDraftOptions(context: BotContextState): Promise<BotDraftOptions>;
  writeDraftOptions(
    context: BotContextState,
    draftOptions: BotDraftOptions,
  ): Promise<BotContextState>;
  resolveDraftOptionsForDisplay(context: BotContextState): Promise<BotDraftOptions>;
  listDraftConfigOptions(
    context: BotContextState,
    draftOptions: BotDraftOptions,
    resolvedView?: ModelSelectionView | null,
  ): Promise<NibiConfigOption[]>;
  applyDraftConfigOptions(context: BotContextState, taskId: string, traceId: string): Promise<void>;
}

export function createConfigAndDraftOps(
  state: BotsRuntimeState,
  deps: {
    resolveNibiTaskServiceForContext: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<INibiTaskService>;
    resolveModelSelectionServiceForContext: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<Pick<IModelSelectionService, "getView">>;
    isRemoteWorkspaceConnected: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<boolean>;
    writeContext: (
      context: BotContextState,
      updateAuthorization?: boolean,
      expectedTaskId?: string | null,
    ) => Promise<void>;
    readContextActiveTaskMeta: (context: BotContextState) => Promise<NibiTaskMeta | null>;
    resolveProviderModeIdFromConfigOptions: (params: {
      configOptions: readonly NibiConfigOption[];
      modeId: string;
      provider: NibiProvider;
    }) => string | undefined;
  },
): ConfigAndDraftOps {
  function currentOptionSuffix(locale: Locale | undefined): string {
    return locale === "en-US" ? "current" : "当前";
  }

  function formatReplyGranularityLabel(
    id: BotReplyGranularity | undefined,
    locale: Locale | undefined,
    provider?: BotProvider,
  ): string {
    const currentId = provider
      ? normalizeBotReplyGranularity(provider, id)
      : (id ?? getDefaultBotReplyGranularity());
    return (
      getReplyGranularityOptions(locale, provider).find((option) => option.id === currentId)
        ?.label ?? currentId
    );
  }

  function markCurrentSelection(
    selection: SelectionPrompt,
    locale: Locale | undefined,
  ): SelectionPrompt {
    const cancelLabel = msg(locale, "selectionCancelOption");
    if (!selection.currentId) {
      return { ...selection, cancelLabel };
    }
    const suffix = currentOptionSuffix(locale);
    return {
      ...selection,
      cancelLabel,
      options: selection.options.map((option) =>
        option.id === selection.currentId
          ? { ...option, label: `${option.label} · ${suffix}` }
          : option,
      ),
    };
  }

  async function listUserConfigOptions(
    _params: BotUserConfigOptionsParams,
  ): Promise<NibiConfigOption[]> {
    return [];
  }

  async function listActiveTaskConfigOptions(
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    taskId: string,
  ): Promise<NibiConfigOption[]> {
    const nibiTaskService = await deps.resolveNibiTaskServiceForContext(context);
    return nibiTaskService.getTaskConfigOptions({ taskId });
  }

  function findSelectConfigOption(
    options: readonly NibiConfigOption[],
    configId: "model" | "mode" | "thoughtLevel",
  ): (NibiConfigOption & { type: "select" }) | undefined {
    const category = configId === "thoughtLevel" ? "thought_level" : configId;
    return options.find(
      (item): item is NibiConfigOption & { type: "select" } =>
        item.type === "select" && (item.category === category || item.id === category),
    );
  }

  function getConfigCommandMissingMessageId(configId: "mode" | "thoughtLevel"): BotMessageId {
    return configId === "mode" ? "modeMissing" : "thoughtLevelMissing";
  }

  function getModeDisplayLabel(
    locale: Locale | undefined,
    provider: NibiProvider | undefined,
    option: Pick<BotModelOption, "id" | "label">,
  ): string {
    if (!provider) return option.label;
    const isEnglish = locale === "en-US";
    const labels: Partial<Record<NibiProvider, Record<string, string>>> = {
      "nibi-agent": {
        default: isEnglish ? "Default" : "默认",
        yolo: "Yolo",
        plan: isEnglish ? "Plan" : "计划",
      },
    };
    const normalized = normalizeAgentProviderToNibiAgent(provider);
    return labels[normalized]?.[option.id] ?? option.label;
  }

  function formatConfigOptionLabel(
    option: BotModelOption,
    context: {
      configId: "model" | "mode" | "thoughtLevel";
      locale?: Locale;
      provider?: NibiProvider;
    },
  ): string {
    if (context.configId !== "mode") return option.label;
    return getModeDisplayLabel(context.locale, context.provider, option);
  }

  function listConfigSelectOptions(
    options: readonly NibiConfigOption[],
    configId: "model" | "mode" | "thoughtLevel",
    context: { locale?: Locale; provider?: NibiProvider } = {},
  ): BotModelOption[] {
    const option = findSelectConfigOption(options, configId);
    return (option?.options ?? []).map((item) => {
      const baseOption = { id: item.value, label: item.name, description: item.description };
      return {
        ...baseOption,
        // 保持 Bot 与工具栏的模式展示一致。
        label: formatConfigOptionLabel(baseOption, {
          configId,
          locale: context.locale,
          provider: context.provider,
        }),
      };
    });
  }

  function createModelSelectionProviderOption(
    provider: ModelSelectionView["providers"][number],
  ): BotModelProviderOption {
    return {
      id: provider.providerId,
      label: provider.providerName?.trim() || provider.providerId,
      models: provider.models.map((model) => ({
        id: encodeCustomModelValue(provider.providerId, model.modelId),
        label: model.modelId,
      })),
    };
  }

  async function readModelSelectionView(
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    selection?: ModelSelection,
  ): Promise<ModelSelectionView | null> {
    const service = await deps.resolveModelSelectionServiceForContext(context).catch(() => null);
    if (!service) return null;
    return service.getView
      .call(service, selection ? { selection } : undefined)
      .catch((error: unknown) => {
        botsLogger.warn(
          undefined,
          `read model selection view for bot model display failed: ${error instanceof Error ? error.message : String(error)}`,
        );
        return null;
      });
  }

  async function listModelSelectionProviderOptions(
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
  ): Promise<BotModelProviderOption[]> {
    const view = await readModelSelectionView(context);
    // 旧缓存没有 workspaceIdentity 隔离，远端断连时会显示其他 Host 的候选。
    // 当前菜单只消费目标 View；失败留空，下一次正常读取即可恢复，不借本地补选。
    if (!view) return [];
    return view.providers
      .map(createModelSelectionProviderOption)
      .filter((provider) => provider.models.length > 0);
  }

  async function listModelProviderOptionsForActiveTask(
    task: Pick<NibiTaskMeta, "model" | "workspacePath" | "workspaceIdentity">,
    _activeProvider: NibiProvider,
  ): Promise<BotModelProviderOption[]> {
    return listModelSelectionProviderOptions(task);
  }

  async function listModelOptionsForProviderFromActiveTask(
    task: Pick<NibiTaskMeta, "model" | "workspacePath" | "workspaceIdentity">,
    activeProvider: NibiProvider,
    providerId: string,
  ): Promise<BotModelOption[]> {
    return (
      (await listModelProviderOptionsForActiveTask(task, activeProvider)).find(
        (provider) => provider.id === providerId,
      )?.models ?? []
    );
  }

  function readModelProviderSelectionModels(provider: unknown): BotModelOption[] {
    const models = isRecord(provider) ? provider.models : undefined;
    if (!Array.isArray(models)) return [];
    return models.filter(
      (model): model is BotModelOption =>
        isRecord(model) && typeof model.id === "string" && typeof model.label === "string",
    );
  }

  async function listAllModelOptionsForActiveTask(
    task: Pick<NibiTaskMeta, "model" | "workspacePath" | "workspaceIdentity">,
    activeProvider: NibiProvider,
  ): Promise<BotModelOption[]> {
    return (await listModelProviderOptionsForActiveTask(task, activeProvider)).flatMap(
      (provider) => provider.models,
    );
  }

  function readConfigSelectCurrentValue(
    options: readonly NibiConfigOption[],
    configId: "model" | "mode" | "thoughtLevel",
  ): string | undefined {
    const currentValue = findSelectConfigOption(options, configId)?.currentValue;
    return typeof currentValue === "string" ? currentValue : undefined;
  }

  function readCurrentActiveTaskModel(
    task: Pick<NibiTaskMeta, "model">,
    options: readonly NibiConfigOption[],
  ): string | undefined {
    return readConfigSelectCurrentValue(options, "model") ?? task.model;
  }

  async function formatStatusModelLabel(
    model: string | undefined,
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
  ): Promise<string> {
    if (!model) return "-";
    const customModel = decodeCustomModelValue(model);
    if (customModel?.providerId) {
      const modelSelectionOptions = await listModelSelectionProviderOptions(context);
      const providerLabel = modelSelectionOptions.find(
        (item) => item.id === customModel.providerId,
      )?.label;
      if (providerLabel && customModel.modelName) {
        return `${providerLabel}/${customModel.modelName}`;
      }
      return providerLabel ?? model;
    }
    const separatorIndex = model.indexOf("/");
    if (separatorIndex <= 0 || separatorIndex === model.length - 1) return model;
    const providerId = model.slice(0, separatorIndex);
    const modelName = model.slice(separatorIndex + 1);
    const modelSelectionOptions = await listModelSelectionProviderOptions(context);
    const providerLabel = modelSelectionOptions.find((item) => item.id === providerId)?.label;
    // Bugfix: /status 只应该暴露用户能识别的模型供应商名称。
    // 旧 bot-state 或 task config 可能保存成 providerId/modelId，providerId 对用户没有意义。
    return providerLabel ? `${providerLabel}/${modelName}` : model;
  }

  async function readCurrentModelProviderId(
    task: Pick<NibiTaskMeta, "model" | "workspacePath" | "workspaceIdentity">,
    options: readonly NibiConfigOption[],
    activeProvider: NibiProvider,
  ): Promise<string | undefined> {
    const currentValue = readCurrentActiveTaskModel(task, options);
    if (!currentValue) return undefined;
    const customModel = decodeCustomModelValue(currentValue);
    if (customModel?.providerId) return customModel.providerId;
    return (
      (await listModelProviderOptionsForActiveTask(task, activeProvider)).find((provider) =>
        provider.models.some((model) => model.id === currentValue),
      )?.id ?? getNativeModelProviderId(activeProvider)
    );
  }

  function resolveCustomModelRuntimeModelId(
    _activeProvider: NibiProvider,
    customModel: { providerId: string; modelName?: string },
  ): string | undefined {
    return customModel.modelName || undefined;
  }

  function resolveSupportedDraftMode(
    options: readonly NibiConfigOption[],
    mode: string | undefined,
    provider: NibiProvider,
  ): string | undefined {
    if (!mode) return undefined;
    return deps.resolveProviderModeIdFromConfigOptions({
      configOptions: options,
      modeId: mode,
      provider,
    })
      ? mode
      : undefined;
  }

  function readConfigSelectCurrentLabel(
    options: readonly NibiConfigOption[],
    configId: "model" | "mode" | "thoughtLevel",
    context: { locale?: Locale; provider?: NibiProvider } = {},
  ): string | undefined {
    const currentValue = readConfigSelectCurrentValue(options, configId);
    if (!currentValue) return undefined;
    return (
      listConfigSelectOptions(options, configId, context).find(
        (option) => option.id === currentValue,
      )?.label ?? currentValue
    );
  }

  function readConfigSelectLabelForValue(
    options: readonly NibiConfigOption[],
    configId: "model" | "mode" | "thoughtLevel",
    value: string | undefined,
    context: { locale?: Locale; provider?: NibiProvider } = {},
  ): string | undefined {
    if (!value) return undefined;
    return (
      listConfigSelectOptions(options, configId, context).find((option) => option.id === value)
        ?.label ?? value
    );
  }

  function readCurrentActiveTaskMode(
    task: Pick<NibiTaskMeta, "mode">,
    options: readonly NibiConfigOption[],
  ): string | undefined {
    return readConfigSelectCurrentValue(options, "mode") ?? task.mode;
  }

  async function listProviderConfigOptionsForActiveTask(
    task: Pick<NibiTaskMeta, "workspacePath" | "workspaceIdentity">,
    activeProvider: NibiProvider | undefined,
  ): Promise<NibiConfigOption[]> {
    if (!activeProvider) return [];
    return listUserConfigOptions({
      workspacePath: task.workspacePath,
      workspaceIdentity: task.workspaceIdentity,
      provider: activeProvider,
    });
  }

  function normalizeBotDraftOptions(draftOptions: BotDraftOptions): BotDraftOptions {
    // Bugfix: bot-state 里可能还残留旧三方 CLI 草稿 provider。
    // 如果直接复用，/new 后首条消息会重新创建第三方 runtime，绕过 Nibi Agent 单一事实源。
    return {
      ...draftOptions,
      provider: normalizeAgentProviderToNibiAgent(draftOptions.provider),
    };
  }

  async function buildInitializedDraftOptions(
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    provider?: NibiProvider,
  ): Promise<BotDraftOptions> {
    const requestedProvider = normalizeAgentProviderToNibiAgent(
      provider ?? DEFAULT_BOT_NIBI_PROVIDER,
    );
    if (context.workspaceIdentity && !(await deps.isRemoteWorkspaceConnected(context))) {
      // Bugfix: 远端断连时初始化草稿也不能偷偷申请远端 Nibi Agent runtime。
      // 只有 /reconnect 能恢复连接；草稿先保留最小默认值，重连成功后再刷新。
      return { provider: requestedProvider };
    }
    return {
      provider: requestedProvider,
      mode: "group" in context && context.group ? "default" : BOT_FORCED_MODE,
    };
  }

  async function buildActiveTaskDraftOptions(context: BotContextState): Promise<BotDraftOptions> {
    const activeTask = await deps.readContextActiveTaskMeta(context);
    if (!context.activeTaskId || !activeTask?.provider) {
      return context.draftOptions
        ? normalizeBotDraftOptions(context.draftOptions)
        : buildInitializedDraftOptions(context);
    }
    const configOptions = await listActiveTaskConfigOptions(context, context.activeTaskId).catch(
      () => [],
    );
    const resolvedProvider = normalizeAgentProviderToNibiAgent(activeTask.provider);
    // Bot 硬锁 yolo：继承当前 task 时也强制 yolo，不沿用原 task 的 mode。
    const forcedMode = resolveSupportedDraftMode(
      configOptions,
      "group" in context && context.group ? "default" : BOT_FORCED_MODE,
      resolvedProvider,
    );
    // 继承的是领域选择，不是菜单显示值；显示值中的 $max 曾被误存为 modelId。
    // 由同一工作区的任务服务读取真实选择，保留 Provider、模型和显式思考等级。
    const taskService = await deps.resolveNibiTaskServiceForContext(context);
    const modelSelection = await taskService.getTaskModelSelection({
      taskId: context.activeTaskId,
    });
    return {
      provider: resolvedProvider,
      ...(modelSelection ? { modelSelection } : {}),
      ...(forcedMode ? { mode: forcedMode } : {}),
    };
  }

  async function ensureDraftOptions(context: BotContextState): Promise<BotDraftOptions> {
    if (context.draftOptions) {
      const normalizedDraftOptions = normalizeBotDraftOptions(context.draftOptions);
      if (normalizedDraftOptions.provider !== context.draftOptions.provider) {
        await deps.writeContext({ ...context, draftOptions: normalizedDraftOptions });
      }
      return normalizedDraftOptions;
    }
    const draftOptions = await buildInitializedDraftOptions(context);
    await deps.writeContext({ ...context, draftOptions });
    return draftOptions;
  }

  async function writeDraftOptions(
    context: BotContextState,
    draftOptions: BotDraftOptions,
  ): Promise<BotContextState> {
    const normalizedDraftOptions = normalizeBotDraftOptions(draftOptions);
    const nextContext: BotContextState = {
      ...context,
      mode: "draft",
      activeTaskId: null,
      draftOptions: normalizedDraftOptions,
    };
    await deps.writeContext(nextContext);
    return nextContext;
  }

  async function resolveDraftOptionsForDisplay(context: BotContextState): Promise<BotDraftOptions> {
    const original = await ensureDraftOptions(context);
    const view = await readModelSelectionView(context, original.modelSelection);
    // 菜单也必须展示派发将使用的身份。这里只返回副本；查看菜单不能写回原草稿。
    return {
      ...original,
      modelSelection:
        (original.modelSelection ? view?.effectiveSelection : view?.preferredSelection) ??
        undefined,
    };
  }

  async function listDraftConfigOptions(
    context: BotContextState,
    draftOptions: BotDraftOptions,
    resolvedView?: ModelSelectionView | null,
  ): Promise<NibiConfigOption[]> {
    const view =
      resolvedView === undefined
        ? await readModelSelectionView(context, draftOptions.modelSelection)
        : resolvedView;
    const selection = draftOptions.modelSelection
      ? view?.effectiveSelection
      : view?.preferredSelection;
    if (!selection) return [];
    const model = view?.providers
      .find((provider) => provider.providerId === selection.providerId)
      ?.models.find((candidate) => candidate.modelId === selection.modelId);
    const spec = model?.config.optionSpecs.reasoningLevel;
    if (!spec) return [];
    return [
      {
        id: "thought_level",
        name: "Reasoning",
        category: "thought_level",
        type: "select",
        currentValue: selection.options?.reasoningLevel ?? "",
        options: spec.values.map((value) => ({ value, name: value })),
      },
    ];
  }

  async function applyDraftConfigOptions(
    context: BotContextState,
    taskId: string,
    traceId: string,
  ): Promise<void> {
    const draftOptions = context.draftOptions;
    if (!draftOptions) return;
    // Bugfix: workspace configOptions 描述的是切换前的工作区模型，不能用来校验新 task 的配置。
    // 例如 GLM 的 enabled 会被误下发给刚切换到的其他 provider 模型，导致首条微信消息回调失败。
    const configOptions = await listActiveTaskConfigOptions(context, taskId);
    const modeOption = configOptions.find(
      (option) => option.category === "mode" && option.type === "select",
    );
    // Bot 硬锁 yolo：无论草稿/继承的 mode 是什么，建 task 时一律下发 yolo。
    // 这是 mode 真正进入 agent session 的唯一咽喉，保证任何 bot task 都免交互权限。
    const forcedDraftMode = resolveSupportedDraftMode(
      configOptions,
      context.group ? (draftOptions.mode ?? "default") : BOT_FORCED_MODE,
      draftOptions.provider,
    );
    if ((modeOption?.id && forcedDraftMode) || context.group) {
      const nibiTaskService = await deps.resolveNibiTaskServiceForContext(context);
      await nibiTaskService.setMode({
        taskId,
        mode: (forcedDraftMode ?? "default") as NibiTaskMode,
      });
    } else if (modeOption?.id) {
      // provider 不支持 yolo（非 Nibi Agent）：保持其自身默认模式，避免首条消息回调失败。
      botsLogger.debug(
        traceId,
        `skip forced yolo mode unsupported provider=${draftOptions.provider}`,
      );
    }
  }

  return {
    formatReplyGranularityLabel,
    markCurrentSelection,
    listUserConfigOptions,
    listActiveTaskConfigOptions,
    findSelectConfigOption,
    listConfigSelectOptions,
    getConfigCommandMissingMessageId,
    getModeDisplayLabel,
    readModelSelectionView,
    listModelSelectionProviderOptions,
    listModelProviderOptionsForActiveTask,
    listModelOptionsForProviderFromActiveTask,
    readModelProviderSelectionModels,
    listAllModelOptionsForActiveTask,
    readCurrentActiveTaskModel,
    formatStatusModelLabel,
    readCurrentModelProviderId,
    resolveCustomModelRuntimeModelId,
    readConfigSelectCurrentValue,
    resolveSupportedDraftMode,
    readConfigSelectCurrentLabel,
    readConfigSelectLabelForValue,
    readCurrentActiveTaskMode,
    listProviderConfigOptionsForActiveTask,
    normalizeBotDraftOptions,
    buildInitializedDraftOptions,
    buildActiveTaskDraftOptions,
    ensureDraftOptions,
    writeDraftOptions,
    resolveDraftOptionsForDisplay,
    listDraftConfigOptions,
    applyDraftConfigOptions,
  };
}
