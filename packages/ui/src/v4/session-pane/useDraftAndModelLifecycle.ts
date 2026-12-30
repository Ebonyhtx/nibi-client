import { useCallback, useEffect, useMemo, useRef, useState, type MutableRefObject } from "react";
import {
  buildCustomSupplierKey,
  NIBI_AGENT_PROVIDER,
  remoteHostIdFromWorkspaceIdentity,
  type NibiProvider,
  type SessionCreateSource,
} from "@nibi/shared";
import type { IServiceAccessor } from "@nibi/services";
import type { CommandAck, CommandType, ConversationSnapshot } from "@nibi/shared/nibi-protocol-v4";
import type { useOptionalPlatform } from "@/hooks/usePlatform.js";
import { prepareWorkspaceWithNibiSessionService } from "@/hooks/useWorkspacePrepare.js";
import type { useNibiIntl } from "@/i18n/IntlProvider.js";
import type { ComposerScope } from "@/v4/composer/composerDraftStore.js";
import { decodeCustomModelValue, encodeCustomModelValue } from "@/lib/nibiCustomModelValue.js";
import { parseModelPickerValue } from "@/lib/nibiSessionProjection.js";
import { resolveProviderLabel } from "@/lib/registryProviderView.js";
import { reportSessionCreate } from "@/lib/sessionCreateTelemetry.js";
import { logger } from "@/logger.js";
import type { useOptionalProjectDirectory } from "@/project-sidebar/index.js";
import { toast } from "@/components/ui/toast.js";
import { useNibiSessionStore } from "@/store/nibiSessionStore.js";
import { readPendingTaskDraft } from "@/v4/composer/composerDraftStore.js";
import type { resolveAppFollowupMode } from "@/v4/composer/followupModeSettings.js";
import { formatModelChangeLabel } from "@/v4/composer/modelTriggerDisplay.js";
import type { ModelSelectionSource } from "@/v4/composer/V4ComposerToolbar.js";
import {
  buildDraftCreateConfigPayload,
  type DraftConfigControl,
} from "@/v4/composer/useDraftConfigControl.js";
import { useDraftRuntimeRebuildGate } from "@/v4/composer/useDraftRuntimeRebuildGate.js";
import {
  useDraftSessionPrewarm,
  type DraftPrewarmBinding,
} from "@/v4/composer/useDraftSessionPrewarm.js";
import type { ConfigCommandBarrier } from "@/v4/configCommandBarrier.js";
import type { ConversationStoreState } from "@/v4/conversationProjectionStore.js";
import { pendingCommandRegistry } from "@/v4/pendingCommandRegistry.js";
import type { SessionDataLayer } from "@/v4/sessionDataLayer.js";
import { usePendingCommandRecovery } from "@/v4/usePendingCommandRecovery.js";
import type { V4ConversationContextValue } from "@/v4/V4ConversationContext.js";
import type {
  DispatchCommandFn,
  DispatchConfigCasFn,
  DraftSessionCreatedHandler,
} from "./types.js";

import { useStableObject } from "./helpers.js";
export interface UseDraftAndModelLifecycleOptions {
  workspacePath: string;
  workspaceIdentity?: string;
  workspaceKey: string;
  remoteSessionId?: string | null;
  isDesktop: boolean;
  compactForRemoteControl: boolean;
  provider?: NibiProvider;
  sessionId: string | null;
  paneId: string;
  remoteAvailable: boolean;
  draftAgentStartupAllowed: boolean;
  draftWorktreeEnabled: boolean;
  appFollowupMode: ReturnType<typeof resolveAppFollowupMode>;
  newTaskComposerScope: ComposerScope;
  composerDraftGeneration: number;
  layer: SessionDataLayer;
  onRuntimeRestart: V4ConversationContextValue["onRuntimeRestart"];
  onRuntimeLifecycle: V4ConversationContextValue["onRuntimeLifecycle"];
  state: ConversationStoreState;
  snapshot: ConversationSnapshot | null;
  snapshotRef: MutableRefObject<ConversationSnapshot | null>;
  newlyCreatedSessionIdRef: MutableRefObject<string | null>;
  platform: ReturnType<typeof useOptionalPlatform>;
  intl: ReturnType<typeof useNibiIntl>["intl"];
  baseWorkspaceServices: IServiceAccessor;
  nibiSessionService: IServiceAccessor["nibiSessionService"];
  nibiTaskService: IServiceAccessor["nibiTaskService"];
  projectDirectory: ReturnType<typeof useOptionalProjectDirectory>;
  dispatchCommand: DispatchCommandFn;
  dispatchConfigCas: DispatchConfigCasFn;
  configCommandBarrier: ConfigCommandBarrier;
  draftControl: Pick<
    DraftConfigControl,
    | "draftConfigRef"
    | "modelSelectionRead"
    | "resolveInitialDraftConfig"
    | "handleDraftSelectModel"
    | "handleDraftSelectThought"
    | "promoteComposerDraft"
  > & {
    requestModeSwitchWithConfirmation: (mode: string) => void;
  };
  onSessionCreated?: (sessionId: string) => void;
  prewarmSessionIdRef: MutableRefObject<string | null>;
}

export function useDraftAndModelLifecycle(options: UseDraftAndModelLifecycleOptions) {
  const {
    workspacePath,
    workspaceIdentity,
    workspaceKey,
    remoteSessionId,
    isDesktop,
    compactForRemoteControl,
    provider,
    sessionId,
    paneId,
    remoteAvailable,
    draftAgentStartupAllowed,
    draftWorktreeEnabled,
    appFollowupMode,
    newTaskComposerScope,
    composerDraftGeneration,
    layer,
    onRuntimeRestart,
    onRuntimeLifecycle,
    state,
    snapshot,
    snapshotRef,
    newlyCreatedSessionIdRef,
    platform,
    intl,
    baseWorkspaceServices,
    nibiSessionService,
    nibiTaskService,
    projectDirectory,
    dispatchCommand,
    dispatchConfigCas,
    configCommandBarrier,
    draftControl,
    onSessionCreated,
    prewarmSessionIdRef,
  } = options;

  const {
    draftConfigRef,
    modelSelectionRead,
    resolveInitialDraftConfig,
    handleDraftSelectModel,
    handleDraftSelectThought,
    promoteComposerDraft,
    requestModeSwitchWithConfirmation,
  } = draftControl;

  const pendingAtEntry = useMemo(() => {
    if (sessionId !== null || newTaskComposerScope.projectId !== null) return null;
    const pending = readPendingTaskDraft(newTaskComposerScope);
    return pending?.workspacePath === workspacePath && pending.commandId ? pending : null;
  }, [sessionId, workspacePath, newTaskComposerScope, composerDraftGeneration]);
  const [resolvedDraftCommand, setResolvedDraftCommand] = useState<string | null>(null);
  const recoveringDraft =
    pendingAtEntry?.commandId !== resolvedDraftCommand ? pendingAtEntry : null;

  const modelSelectionView =
    modelSelectionRead.state.status === "ready" ? modelSelectionRead.state.view : null;

  const draftRuntimeInvalidationVersion = useNibiSessionStore(
    (store) =>
      store.getWorkspaceState(workspacePath, workspaceIdentity).draftRuntimeInvalidationVersion,
  );
  const draftModelSelectionRevisionRef = useRef<number | null>(null);
  useEffect(() => {
    if (sessionId !== null) {
      draftModelSelectionRevisionRef.current = null;
      return;
    }
    const revision = modelSelectionView?.revision ?? null;
    const previousRevision = draftModelSelectionRevisionRef.current;
    draftModelSelectionRevisionRef.current = revision;
    if (
      revision === null ||
      previousRevision === null ||
      revision === previousRevision ||
      (draftConfigRef.current.provider && draftConfigRef.current.model)
    ) {
      return;
    }
    // Bug 原因：冷启动时普通 Provider 会先让草稿预热，Account Overlay 随后才进入
    // Selection View。旧预热会话冻结了早期 fallback，即使最新 View 已包含当前账号连接，
    // Renderer 也会永久停在旧模型。未发送且无显式选择的草稿不是执行事实；View 更新时
    // 回收并按最新选择事实重建，已显式选择和正式会话仍保持冻结。
    useNibiSessionStore.getState().invalidateDraftRuntime(workspacePath, workspaceIdentity);
  }, [draftConfigRef, modelSelectionView?.revision, sessionId, workspaceIdentity, workspacePath]);

  const commitCreatedTask = projectDirectory?.commitCreatedTask;
  const refreshTaskGroups = projectDirectory?.groups.refresh;
  const revealTask = projectDirectory?.revealTask;
  const draftNavigation = useMemo(
    () => ({ controller: new AbortController() }),
    [workspaceKey, sessionId],
  );
  useEffect(() => {
    // StrictMode 会重放 effect；旧 scope 的请求仍使用各自的取消信号。
    draftNavigation.controller = new AbortController();
    return () => draftNavigation.controller.abort();
  }, [draftNavigation]);

  // 首发 commandId 在 accepted 时已存在，也是 completion 的 message_id；不必等回复完成。
  const reportDraftCreated = useCallback(
    (createdSessionId: string, source: SessionCreateSource, messageId: string) => {
      void reportSessionCreate(platform, {
        sessionId: createdSessionId,
        messageId,
        workspacePath,
        workspaceIdentity,
        remoteSessionId,
        source,
        clientKind: isDesktop ? "desktop" : compactForRemoteControl ? "mobile" : "web",
      });
    },
    [
      platform,
      workspacePath,
      workspaceIdentity,
      remoteSessionId,
      isDesktop,
      compactForRemoteControl,
    ],
  );

  const handleDraftSessionCreated = useCallback<DraftSessionCreatedHandler>(
    async (
      createdSessionId: string,
      createSource?: SessionCreateSource,
      messageId?: string,
      taskGroupId?: string | null,
    ) => {
      if (messageId) reportDraftCreated(createdSessionId, createSource ?? "session", messageId);
      let cancelGroupReveal: (() => void) | undefined;
      let groupPlacementFailed = false;
      const requestReveal = () => {
        cancelGroupReveal = revealTask?.(
          { taskId: createdSessionId, workspacePath, workspaceIdentity },
          taskGroupId,
        );
        if (groupPlacementFailed) cancelGroupReveal?.();
      };
      const commit = () => {
        // Bug 根因：Session 打开埋点只衡量已有 Session，但草稿首发过去会把新建/预热提升的
        // sessionId 直接交给同一 hook。预热 lease 还保留草稿期的 startedAt 与空 snapshot timing，
        // 因而把数小时闲置时间误记为 total/react。创建边界先标记本 pane 的首次绑定；离开后
        // 再次显式打开同一 Session 时标记会清除，恢复正常的已有 Session 打开测量。
        newlyCreatedSessionIdRef.current = createdSessionId;
        promoteComposerDraft(createdSessionId);
        onSessionCreated?.(createdSessionId);
      };
      // Bug 根因（2026-11-12 真机 P1）：首发 accepted 后曾 await commitCreatedTask，等新会话
      // 出现在项目目录里才导航。目录是异步投影（tasks-index 的 listable 过滤、读取合并、事件
      // 丢失都会让新行晚到甚至等不到），于是会话已创建、首轮已跑完，UI 仍停在草稿页，发送键
      // 永远停在「加载中」。首发完成的权威事实是 sendText ACK，不是侧栏投影：先同步导航，
      // 目录发布与分组归位继续在真实行到达后执行，但不再阻塞导航与 composer 收尾。
      commit();
      const organize =
        taskGroupId !== undefined
          ? async () => {
              const task = {
                taskId: createdSessionId,
                workspacePath,
                ...(workspaceIdentity ? { workspaceIdentity } : {}),
                hostId: remoteHostIdFromWorkspaceIdentity(workspaceIdentity ?? "") ?? "local",
              };
              const attempt = async () => {
                try {
                  if (!baseWorkspaceServices.taskGroupService) {
                    throw new Error("task-group.service-unavailable");
                  }
                  await baseWorkspaceServices.taskGroupService.admit({
                    tasks: [task],
                    placement: {
                      task,
                      groupId: taskGroupId,
                      creationId: messageId ?? createdSessionId,
                    },
                  });
                  // 分组结构是独立投影；重读迟滞不能延长已接受首发或组织写入的完成时间。
                  void refreshTaskGroups?.();
                } catch (cause) {
                  groupPlacementFailed = true;
                  cancelGroupReveal?.();
                  // 会话已创建；组织失败不能向发送层抛错，否则会诱导用户再发一次。
                  // 重试闭包只持有这次创建的地址和 placement，绝不调用 createSession。
                  logger.error("[task-groups] 新任务归属提交失败", cause);
                  toast(intl.formatMessage({ id: "taskGroup.failed" }), {
                    durationMs: 0,
                    actionLabel: intl.formatMessage({ id: "taskGroup.retryPlacement" }),
                    onAction: () => void attempt(),
                    dedupeKey: `task-group:${createdSessionId}`,
                  });
                }
              };
              await attempt();
            }
          : undefined;
      if (commitCreatedTask) {
        // 目录/详情只在行到达后发布；导航已在上方完成。组织动作仍等真实行，避免把分组
        // placement 写到尚不存在的任务上。
        // 不 await：目录确认失败或行迟迟不出现都不能反向卡住已 accepted 的首发。
        void commitCreatedTask(
          { taskId: createdSessionId, workspacePath, workspaceIdentity },
          requestReveal,
          draftNavigation.controller.signal,
          organize,
        ).catch((error) => {
          // 读取失败已在目录层记录并暴露 sidebar error；首发已成功，这里只留诊断线索。
          logger.warn("[v4-pane] 首发目录确认失败，不影响已 accepted 的会话", error);
        });
      } else {
        requestReveal();
        void organize?.();
      }
    },
    [
      commitCreatedTask,
      baseWorkspaceServices.taskGroupService,
      refreshTaskGroups,
      revealTask,
      intl,
      draftNavigation,
      reportDraftCreated,
      onSessionCreated,
      promoteComposerDraft,
      newlyCreatedSessionIdRef,
      workspaceIdentity,
      workspacePath,
    ],
  );

  // ── 草稿态 v4 draft session 预热（m5）──
  // pane 未绑定会话时后台建 phase=draft 会话作预热载体：配置写 CAS 直达、首发复用。
  // 对外绑定语义不变（shell activeTaskId 仍 null），预热会话只是 pane 内部 effective 订阅目标。
  const { binding: prewarmBinding, waitForSession: waitForDraftSession } = useDraftSessionPrewarm({
    // worktree 草稿不预热：会话要等 worktree 建好后由 Host 创建，cwd 一次确定。
    enabled:
      sessionId === null && draftAgentStartupAllowed && !recoveringDraft && !draftWorktreeEnabled,
    workspaceKey,
    paneId,
    invalidationVersion: draftRuntimeInvalidationVersion,
    // SessionDataLayer 来自 workspace connection registry：同 transport generation 的 pane/remount
    // 共享 identity；provider wrapper 重建产生的新 sendCommand 函数不能误判为 transport 换代。
    transportIdentity: layer,
    dispatchCommand,
    // 预热会话只消费当前 Root Composer Draft 的一次性初始化结果。
    resolveInitialConfig: resolveInitialDraftConfig,
  });
  const prewarmBindingRef = useRef<DraftPrewarmBinding | null>(prewarmBinding);
  prewarmBindingRef.current = prewarmBinding;
  const prewarmSessionId = prewarmBinding?.sessionId ?? null;
  prewarmSessionIdRef.current = prewarmSessionId;

  // runtime 换代（CUA Helper 就绪、liveness 恢复等触发 workspace-dispose）会冲掉草稿态尚未
  // 持久化的预热会话。重建期间禁止发送，否则附件会挂在已消失的会话上（sessionNotFound）。
  const { rebuilding: draftRuntimeRebuilding } = useDraftRuntimeRebuildGate({
    enabled: sessionId === null,
    onRuntimeRestart,
    onRuntimeLifecycle,
    prewarmSessionId,
    workspaceIdentity,
    workspacePath,
  });

  const ensureDraftPrewarmConfigBeforeSend = useCallback(
    async (targetSessionId: string) => {
      // followupMode 仍是 Session 行为设置；模型与模式属于本次 Submission，随 sendText
      // 原子提交，不能在发送前通过 CAS 改写共享 Session。
      const desiredConfig = buildDraftCreateConfigPayload(
        draftConfigRef.current,
        appFollowupMode,
      ).config;
      if (!desiredConfig) return;
      const projectedConfig =
        snapshotRef.current?.sessionId === targetSessionId ? snapshotRef.current.config : null;

      const requireAcceptedConfigAck = (type: CommandType, ack: CommandAck | null) => {
        if (
          ack &&
          (ack.status === "accepted" || ack.status === "noop" || ack.status === "duplicate")
        ) {
          return;
        }
        throw new Error(
          `${type} 未在首发前收敛: ${ack?.status ?? "missing-ack"} ${ack?.reasonCode ?? ""}`,
        );
      };

      if (
        desiredConfig.followupMode &&
        desiredConfig.followupMode !== projectedConfig?.followupMode
      ) {
        const ack = await dispatchConfigCas(
          "setFollowupMode",
          { mode: desiredConfig.followupMode },
          { targetSessionId },
        );
        requireAcceptedConfigAck("setFollowupMode", ack);
      }
    },
    [appFollowupMode, dispatchConfigCas, draftConfigRef, snapshotRef],
  );
  const ensureDraftPrewarmConfigBeforeSendRef = useRef(ensureDraftPrewarmConfigBeforeSend);
  ensureDraftPrewarmConfigBeforeSendRef.current = ensureDraftPrewarmConfigBeforeSend;

  const effectiveSessionId = sessionId ?? recoveringDraft?.sessionId ?? prewarmSessionId;

  useEffect(() => {
    if (!recoveringDraft?.commandId || !remoteAvailable) return;
    let current = true;
    const commandId = recoveringDraft.commandId;
    const off = pendingCommandRegistry.subscribeResolution(commandId, (resolution) => {
      if (!current) return;
      if (
        resolution === "accepted" ||
        resolution === "duplicate" ||
        resolution === "authoritative"
      ) {
        const entry = pendingCommandRegistry.findCommand(commandId);
        const recoveredSessionId = entry?.sessionId ?? recoveringDraft.sessionId;
        if (recoveredSessionId) {
          void handleDraftSessionCreated(
            recoveredSessionId,
            entry?.clientContext?.sessionCreateSource,
            commandId,
            entry?.clientContext?.taskGroupId,
          );
        }
      } else if (resolution === "failed" || resolution === "discarded") {
        setResolvedDraftCommand(commandId);
      }
    });
    void pendingCommandRegistry
      .reconcileSession(
        pendingCommandRegistry.findCommand(commandId)?.sessionId ??
          recoveringDraft.sessionId ??
          null,
        (params) => layer.queryCommands(params),
        workspaceIdentity?.trim() || workspacePath,
      )
      .catch((error) => {
        logger.warn("[v4-composer] 首发结果恢复查询失败，保留草稿身份", error);
      });
    return () => {
      current = false;
      off();
    };
  }, [
    recoveringDraft,
    remoteAvailable,
    layer,
    handleDraftSessionCreated,
    newTaskComposerScope,
    workspacePath,
    workspaceIdentity,
  ]);

  const showModelChangeNotice = useCallback(
    (sourceModel: ModelSelectionSource | null, targetModel: ModelSelectionSource) => {
      // Bug 原因：草稿尚未形成实际会话，模型选择本身已经在 composer 中可见；
      // 若此时重复弹出切换结果，会把初始化或 prewarm fallback 误报成一次会话内切换。
      if (sessionId === null) {
        return;
      }

      const fromProviderId = sourceModel?.provider ?? "";
      const fromModelId = sourceModel?.model ?? "";
      const providerChanged = Boolean(
        fromProviderId && targetModel.provider && fromProviderId !== targetModel.provider,
      );
      if (
        !fromModelId ||
        !targetModel.model ||
        (fromModelId === targetModel.model && !providerChanged)
      ) {
        return;
      }

      const fromProvider = resolveProviderLabel(fromProviderId, modelSelectionView);
      const toProvider = resolveProviderLabel(targetModel.provider, modelSelectionView);
      const fromModel = formatModelChangeLabel(fromProviderId, fromProvider, fromModelId, intl);
      const toModel = formatModelChangeLabel(
        targetModel.provider,
        toProvider,
        targetModel.model,
        intl,
      );
      toast(intl.formatMessage({ id: "chat.modelChangeNotice.changed" }, { fromModel, toModel }));
    },
    [intl, modelSelectionView, sessionId],
  );

  const recoverableCommands = usePendingCommandRecovery({
    layer,
    sessionId: effectiveSessionId,
    snapshot,
    status: state.status,
    subscriptionId: state.subscriptionId,
    workspacePath,
    workspaceIdentity,
  });
  const recoverableCommand = recoverableCommands[0] ?? null;

  const handleDismissPendingRecovery = useCallback(() => {
    if (!recoverableCommand) return;
    pendingCommandRegistry.dismissRecovery(
      recoverableCommand.sessionId,
      recoverableCommand.commandId,
    );
  }, [recoverableCommand]);

  const handleResendPendingCommand = useCallback(() => {
    if (!recoverableCommand) return;
    const replay = pendingCommandRegistry.consumeReplay({
      sessionId: recoverableCommand.sessionId,
      commandId: recoverableCommand.commandId,
    });
    if (!replay) return;
    void dispatchCommand(
      replay.type,
      replay.payload,
      replay.sessionId,
      replay.baseRevision,
      undefined,
      undefined,
      undefined,
      replay.clientContext?.projectId,
      replay.clientContext?.sessionCreateSource,
      undefined,
      replay.clientContext?.taskGroupId,
    )
      .then((ack) => {
        if (
          replay.type === "createSession" &&
          (ack.status === "accepted" || ack.status === "duplicate") &&
          ack.result?.type === "createSession"
        ) {
          const originWorkspace = replay.clientContext?.workspace;
          const originWorkspaceKey =
            originWorkspace?.workspaceIdentity?.trim() || originWorkspace?.workspacePath;
          if (originWorkspaceKey && originWorkspaceKey !== workspaceKey) {
            // 防御 stale UI/旧闭包直接触发跨 workspace replay；正常入口已在 hook 过滤。
            logger.error("[v4-pending-command] 拒绝跨 workspace 提交 createSession 恢复结果", {
              originWorkspaceKey,
              workspaceKey,
            });
            return;
          }
          return handleDraftSessionCreated(
            ack.result.sessionId,
            replay.clientContext?.sessionCreateSource,
            replay.payload.firstInput ? ack.commandId : undefined,
            replay.clientContext?.taskGroupId,
          );
        }
      })
      .catch((error) => {
        // 新 command 已先写入 registry；本次 transport 失败仍可在下次连接继续对账。
        logger.warn("[v4-pending-command] 用户确认重发失败", error);
      });
  }, [dispatchCommand, handleDraftSessionCreated, recoverableCommand, workspaceKey]);

  const followupModeSyncKeyRef = useRef<string | null>(null);
  const snapshotSessionId = snapshot?.sessionId ?? null;
  const snapshotFollowupMode = snapshot?.config.followupMode ?? null;
  const snapshotRevision = snapshot?.revision ?? null;
  useEffect(() => {
    const targetSessionId = sessionId ?? prewarmSessionId;
    if (!targetSessionId || !appFollowupMode || snapshotRevision === null) return;
    if (snapshotSessionId !== targetSessionId) return;
    if (snapshotFollowupMode === appFollowupMode) {
      followupModeSyncKeyRef.current = `${targetSessionId}:${appFollowupMode}:synced`;
      return;
    }
    const syncKey = `${targetSessionId}:${appFollowupMode}:${snapshotRevision}`;
    if (followupModeSyncKeyRef.current === syncKey) return;
    followupModeSyncKeyRef.current = syncKey;
    // 交互行为的用户事实源是 app 设置页；v4 投影 followupMode 只是
    // CLI/runtime 同步结果。这里把设置变更补发成既有 setFollowupMode 命令，
    // 避免 composer 再暴露一个同义“追加模式”入口造成上下游分叉。
    void configCommandBarrier.enqueue(() =>
      dispatchConfigCas("setFollowupMode", { mode: appFollowupMode }),
    );
  }, [
    appFollowupMode,
    configCommandBarrier,
    dispatchConfigCas,
    prewarmSessionId,
    sessionId,
    snapshotFollowupMode,
    snapshotRevision,
    snapshotSessionId,
  ]);

  // Composer 选择表达“下一次提交”。点击只更新 renderer intent；Session Selection
  // 在 Submission 真正开跑（Guide 为下一次 model-step）时由 CLI/Core 更新。
  const handleSelectModel = useCallback(
    (
      modelProvider: string,
      model: string,
      sourceModel: ModelSelectionSource | null,
      reasoningLevel?: string,
    ) => {
      const resolvedProvider =
        modelProvider || draftConfigRef.current.provider || sourceModel?.provider || "";
      logger.debug("[v4-pane] onSelectModel", {
        modelProvider: resolvedProvider,
        model,
        branch: "composer-submission-intent",
      });
      handleDraftSelectModel(resolvedProvider, model, reasoningLevel);
    },
    [draftConfigRef, handleDraftSelectModel],
  );

  const handleSelectThought = useCallback(
    (thought: string, _modelContext: { provider: string; model: string }) => {
      handleDraftSelectThought(thought);
    },
    [handleDraftSelectThought],
  );

  const handleRecoverCustomModelSelection = useCallback(
    async (value: string, sourceModel: ModelSelectionSource | null) => {
      const decoded = decodeCustomModelValue(value);
      if (!decoded?.providerId) {
        return;
      }
      const displayProvider = provider ?? NIBI_AGENT_PROVIDER;
      let modelValue = value;
      if (!decoded.modelName) {
        const fallbackModel =
          modelSelectionView?.providers.find(
            (candidate) => candidate.providerId === decoded.providerId,
          )?.models[0]?.modelId ?? (modelSelectionView ? null : undefined);
        if (!fallbackModel) {
          logger.warn("[v4-pane] custom provider 恢复跳过：provider 没有可用模型", {
            customProviderId: decoded.providerId,
            workspacePath,
          });
          return;
        }
        modelValue = encodeCustomModelValue(decoded.providerId, fallbackModel);
      }
      const modelSelection = parseModelPickerValue(modelValue);
      // Bug 原因：configOptions error 的 custom provider 选择绕过普通 onSelectModel；
      // 已绑定任务仍复用同一提示入口，草稿态由入口统一静默。
      showModelChangeNotice(sourceModel, {
        provider: modelSelection.providerId,
        model: modelSelection.modelId,
      });
      const store = useNibiSessionStore.getState();
      store.setModelSelectionResolution(
        workspacePath,
        {
          selectedSupplierKey: buildCustomSupplierKey(decoded.providerId),
          isGhostSupplier: false,
          supplierMismatchReason: null,
        },
        workspaceIdentity,
      );
      store.setConfigOptionsStatus(workspacePath, "loading", workspaceIdentity);
      logger.info("[v4-pane] configOptions error custom provider recovery start", {
        modelId: modelSelection.modelId,
        providerId: modelSelection.providerId,
        workspaceIdentity: workspaceIdentity ?? null,
        workspacePath,
      });

      try {
        await nibiTaskService.restartWorkspaceProcess({
          workspacePath,
          workspaceIdentity,
          provider: displayProvider,
          bumpRuntimeEpoch: true,
        });

        const prepareResult = await prepareWorkspaceWithNibiSessionService({
          workspacePath,
          workspaceIdentity,
          provider: displayProvider,
          nibiSessionService,
        });
        handleDraftSelectModel(modelSelection.providerId, modelSelection.modelId);
        store.setConfigOptions(workspacePath, prepareResult.configOptions ?? [], workspaceIdentity);
        store.setConfigOptionsStatus(workspacePath, "ready", workspaceIdentity);
        store.setSlashCommands(workspacePath, prepareResult.slashCommands ?? [], workspaceIdentity);
        logger.info("[v4-pane] configOptions error custom provider recovery done", {
          configOptionsCount: prepareResult.configOptions?.length ?? 0,
          modelId: modelSelection.modelId,
          providerId: modelSelection.providerId,
          workspacePath,
        });
      } catch (error) {
        store.setConfigOptionsStatus(workspacePath, "error", workspaceIdentity);
        logger.warn("[v4-pane] configOptions error custom provider recovery failed", {
          error: error instanceof Error ? error.message : String(error),
          modelId: modelSelection.modelId,
          providerId: modelSelection.providerId,
          workspacePath,
        });
        throw error;
      }
    },
    [
      handleDraftSelectModel,
      modelSelectionView,
      nibiSessionService,
      nibiTaskService,
      provider,
      showModelChangeNotice,
      workspaceIdentity,
      workspacePath,
    ],
  );

  // 模式与模型一样属于下一次 Submission；选择时只更新 Composer。
  // 高权限目标先经确认弹窗，确认后才写入原定切换（取消保持原值，弹窗期间不改草稿）。
  const handleSwitchMode = useCallback(
    (mode: string) => {
      requestModeSwitchWithConfirmation(mode);
    },
    [requestModeSwitchWithConfirmation],
  );

  return useStableObject({
    recoveringDraft,
    modelSelectionView,
    prewarmBinding,
    prewarmBindingRef,
    prewarmSessionId,
    draftRuntimeRebuilding,
    effectiveSessionId,
    waitForDraftSession,
    ensureDraftPrewarmConfigBeforeSendRef,
    reportDraftCreated,
    handleDraftSessionCreated,
    showModelChangeNotice,
    recoverableCommand,
    handleDismissPendingRecovery,
    handleResendPendingCommand,
    handleSelectModel,
    handleSelectThought,
    handleRecoverCustomModelSelection,
    handleSwitchMode,
  });
}
