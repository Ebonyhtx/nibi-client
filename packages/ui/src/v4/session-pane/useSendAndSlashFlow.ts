import { useCallback, useEffect, useState, type MutableRefObject } from "react";
import { buildGenUiModelContext } from "@nibi/shared/gen-ui";
import { isRemoteWorkspaceIdentity, type SessionCreateSource } from "@nibi/shared";
import type { IServiceAccessor } from "@nibi/services";
import type { CommandType, ConversationSnapshot } from "@nibi/shared/nibi-protocol-v4";
import type { ChatErrorBannerModelConfigTarget } from "@/ChatErrorBanner.js";
import type { useNibiIntl } from "@/i18n/IntlProvider.js";
import { isProviderNotReadyError } from "@/lib/chatPrepareError.js";
import type { NibiUiError } from "@/lib/nibiUiError.js";
import { formatManagedWorktreeError } from "@/managed-worktrees/index.js";
import { getRemoteConnectionFailureCode } from "@/lib/remoteWorkspaceServiceError.js";
import { setPendingSettingsSectionIntent } from "@/lib/settingsNavigation.js";
import { logger } from "@/logger.js";
import type { AppSlashCommand } from "@/slashCommandHelpers.js";
import { toast } from "@/components/ui/toast.js";
import { useNibiSessionStore } from "@/store/nibiSessionStore.js";
import { createCommandEnvelope } from "@/v4/commandFactory.js";
import type { ComposerSubmissionConfig } from "@/v4/composer/composerSubmissionConfig.js";
import type { DraftPrewarmBinding } from "@/v4/composer/useDraftSessionPrewarm.js";
import type { ConfigCommandBarrier } from "@/v4/configCommandBarrier.js";
import type {
  ConversationComposerSendOptions,
  ConversationComposerSendResult,
} from "@/v4/ConversationComposer.js";
import { getV4EditorId } from "@/v4/editorIdentity.js";
import { pendingCommandRegistry } from "@/v4/pendingCommandRegistry.js";
import { shouldFocusTimelineAfterComposerSend } from "@/v4/promptScrollFocusPolicy.js";
import {
  parseSelectionSideSlashCommand,
  parseV4VisibleSlashCommand,
  type V4VisibleSlashCommand,
} from "@/v4/slashCommands.js";
import type { ConversationPromptTelemetrySeed } from "@/v4/telemetry/conversationTelemetrySupervisor.js";
import { createSessionErrorKey, toComposerUiError, useStableObject } from "./helpers.js";
import type { DispatchCommandFn, DraftSessionCreatedHandler, QueueEditOperation } from "./types.js";

export interface UseSendAndSlashFlowOptions {
  workspacePath: string;
  workspaceIdentity?: string;
  workspaceKey: string;
  sessionId: string | null;
  composerProjectId: string | null | undefined;
  snapshot: ConversationSnapshot | null;
  snapshotRef: MutableRefObject<ConversationSnapshot | null>;
  prewarmBindingRef: MutableRefObject<DraftPrewarmBinding | null>;
  ensureDraftPrewarmConfigBeforeSendRef: MutableRefObject<
    (targetSessionId: string) => Promise<void>
  >;
  queueEditOperationRef: MutableRefObject<QueueEditOperation | null>;
  intl: ReturnType<typeof useNibiIntl>["intl"];
  baseWorkspaceServices: IServiceAccessor;
  configCommandBarrier: ConfigCommandBarrier;
  dispatchCommand: DispatchCommandFn;
  waitForDraftSession: () => Promise<DraftPrewarmBinding>;
  handleDraftSessionCreated: DraftSessionCreatedHandler;
  reportDraftCreated: (
    createdSessionId: string,
    source: SessionCreateSource,
    messageId: string,
  ) => void;
  ensureDraftModelReadyForSend: () => Promise<boolean>;
  markDraftProviderNotReady: () => void;
  draftModelReadinessError: NibiUiError | null;
  dismissDraftModelReadinessError: () => void;
  captureAcceptedModelSelection: (
    selection: ComposerSubmissionConfig["modelSelection"],
  ) => () => void;
  createSubmissionFromComposer: () => ComposerSubmissionConfig | null;
  appSlashCommands: AppSlashCommand[] | undefined;
  availableSelectionSideSlashCommandNames: string[];
  handleOpenSelectionSideConversationWithPrompt: (
    text: string,
    telemetrySeed?: ConversationPromptTelemetrySeed,
  ) => Promise<boolean>;
  clearQueueEditOperation: () => void;
  focusTimelineToLatest: () => void;
  viewWorktreeCreation: (
    workspacePath: string,
    creationId: string,
    workspaceIdentity?: string,
  ) => void;
  openSettingsTab: () => void;
}

export function useSendAndSlashFlow(options: UseSendAndSlashFlowOptions) {
  const {
    workspacePath,
    workspaceIdentity,
    workspaceKey,
    sessionId,
    composerProjectId,
    snapshot,
    snapshotRef,
    prewarmBindingRef,
    ensureDraftPrewarmConfigBeforeSendRef,
    queueEditOperationRef,
    intl,
    baseWorkspaceServices,
    configCommandBarrier,
    dispatchCommand,
    waitForDraftSession,
    handleDraftSessionCreated,
    reportDraftCreated,
    ensureDraftModelReadyForSend,
    markDraftProviderNotReady,
    draftModelReadinessError,
    dismissDraftModelReadinessError,
    captureAcceptedModelSelection,
    createSubmissionFromComposer,
    appSlashCommands,
    availableSelectionSideSlashCommandNames,
    handleOpenSelectionSideConversationWithPrompt,
    clearQueueEditOperation,
    focusTimelineToLatest,
    viewWorktreeCreation,
    openSettingsTab,
  } = options;

  const [dismissedErrorKeys, setDismissedErrorKeys] = useState<readonly string[]>([]);
  const [sendSubmissionError, setSendSubmissionError] = useState<NibiUiError | null>(null);

  useEffect(() => {
    setSendSubmissionError(null);
  }, [sessionId]);

  const settleCurrentQueueInputs = useCallback(
    (targetSessionId: string) => {
      const current = snapshotRef.current;
      if (!current || current.sessionId !== targetSessionId) return;
      for (const item of current.queue.items) {
        pendingCommandRegistry.settle(targetSessionId, item.sourceCommandId);
      }
    },
    [snapshotRef],
  );

  const dispatchSlashCommand = useCallback(
    async (
      command: V4VisibleSlashCommand,
      targetSessionId: string,
      baseRevision: number | undefined,
      heldQueueDisposition: "clearQueueAndSend" | "keepQueueAndSend" | undefined,
      expectedHeldQueueItemIds?: readonly string[],
      submission?: ComposerSubmissionConfig,
      onAccepted?: (messageId: string) => void,
    ): Promise<boolean | "confirmationRequired"> => {
      let type: CommandType | null = null;
      let payload: Record<string, unknown> = {};
      // compact 是可排队 input command，不走 CAS；resumeGoal 仍是 CAS。
      let withBaseRevision = false;
      const currentRoutingMode = snapshotRef.current?.inputRouting.mode;
      const compactExpectedToQueue =
        command.kind === "compact" &&
        currentRoutingMode !== undefined &&
        currentRoutingMode !== "startNow";
      switch (command.kind) {
        case "compact":
          type = "compact";
          break;
        case "sendGoalCommand":
          type = "sendGoalCommand";
          // 人工合并曾让 /goal 在准备完成后重新读取 Composer，覆盖点击时已冻结的档位。
          // 与 sendText 一样沿用本次 Submission；后续菜单修改只影响下一次发送。
          if (!submission) return false;
          payload = {
            text: command.objective,
            displayText: command.displayText,
            ...submission,
            ...(heldQueueDisposition ? { heldQueueDisposition } : {}),
            ...(expectedHeldQueueItemIds ? { expectedHeldQueueItemIds } : {}),
          };
          break;
        case "resumeGoal":
          type = "resumeGoal";
          withBaseRevision = true;
          break;
        case "emptyGoal":
          logger.warn("[v4-pane] /goal 需要目标文本");
          return true;
        case "unsupportedGoal":
          logger.warn(`[v4-pane] 暂不支持 /goal ${command.action}`);
          return true;
        default:
          return false;
      }
      if (withBaseRevision && baseRevision === undefined) {
        logger.warn(`[v4-pane] slash ${command.kind} 缺少 baseRevision`);
        return true;
      }
      const ack = await dispatchCommand(
        type,
        payload,
        targetSessionId,
        withBaseRevision ? baseRevision : undefined,
      );
      if (ack.status === "accepted") onAccepted?.(ack.commandId);
      if (ack.reasonCode === "guard.heldQueueConfirmationStale") {
        return "confirmationRequired";
      }
      if (ack.status !== "accepted" && ack.status !== "noop") {
        logger.warn(
          `[v4-pane] slash ${command.kind} 被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`,
        );
        if (command.kind === "compact" && ack.reasonCode === "compactOperationLock") {
          toast(intl.formatMessage({ id: "chat.compact.duplicateBlocked" }));
        } else if (command.kind === "compact" && ack.reasonCode === "activeTurn") {
          // 兼容尚未升级的 CLI：旧端仍会返回 activeTurn，不能再次无声清空命令。
          toast(intl.formatMessage({ id: "chat.compact.runningBlocked" }));
        }
      } else if (command.kind === "compact" && compactExpectedToQueue) {
        toast(intl.formatMessage({ id: "chat.compact.queued" }));
      } else if (heldQueueDisposition === "clearQueueAndSend") {
        settleCurrentQueueInputs(targetSessionId);
      }
      return true;
    },
    [dispatchCommand, intl, settleCurrentQueueInputs, snapshotRef],
  );

  const dispatchSendTextAfterConfig = useCallback(
    async (
      text: string,
      sendOptions: ConversationComposerSendOptions | undefined,
      createSourceAtSend: SessionCreateSource,
      taskGroupIdAtSend?: string | null,
    ) => {
      const dispatchSubmissionCommand = async (...args: Parameters<typeof dispatchCommand>) => {
        args[8] = createSourceAtSend;
        args[10] = taskGroupIdAtSend;
        args[11] = sendOptions?.submittedDraftText ?? text;
        if (
          args[0] === "sendText" &&
          args[2] &&
          baseWorkspaceServices.genUiService &&
          typeof args[1]?.text === "string"
        ) {
          try {
            const context = buildGenUiModelContext(
              await baseWorkspaceServices.genUiService.listState({
                workspacePath,
                workspaceIdentity,
                sessionId: args[2],
              }),
            );
            if (context) args[1] = { ...args[1], text: `${args[1].text}\n\n${context}` };
          } catch {
            // 状态是辅助上下文；读取失败不能阻断既有 CommandInbox 输入路径。
            logger.warn("[gen-ui] Widget context unavailable");
          }
        }
        return dispatchCommand(...args);
      };
      // 进入 barrier 前已经冻结；等待配置/附件期间不再回读 Composer 或 Session。
      let submission = sendOptions?.submission ?? null;
      const heldQueueDisposition = sendOptions?.heldQueueDisposition;
      const expectedHeldQueueItemIds = sendOptions?.expectedHeldQueueItemIds;
      const readyAttachments = sendOptions?.attachments ?? [];
      const sharedContextRefs = sendOptions?.sharedContextRefs;
      const contextAttachmentCount = sendOptions?.contextAttachmentCount ?? 0;
      const slashCommand = parseV4VisibleSlashCommand(text, readyAttachments, {
        contextAttachmentCount,
      });

      if (!(await ensureDraftModelReadyForSend())) {
        return "blocked" as const;
      }

      const selectionSideSlashCommand =
        sessionId &&
        appSlashCommands?.some((command) => command.value === "side" || command.value === "btw")
          ? parseSelectionSideSlashCommand(text, readyAttachments, {
              contextAttachmentCount,
              enabledCommandNames: availableSelectionSideSlashCommandNames,
            })
          : null;
      if (sessionId && selectionSideSlashCommand) {
        const created = await handleOpenSelectionSideConversationWithPrompt(
          selectionSideSlashCommand.text,
          sendOptions?.telemetrySeed,
        );
        return created ? ("sent" as const) : ("blocked" as const);
      }
      if (
        submission?.planEnabled &&
        slashCommand !== null &&
        (slashCommand.kind === "sendGoalCommand" ||
          slashCommand.kind === "resumeGoal" ||
          slashCommand.kind === "emptyGoal" ||
          slashCommand.kind === "unsupportedGoal")
      ) {
        // Plan 模式不能创建、更新或恢复 goal。必须在 draft promotion / command dispatch
        // 之前拒绝，否则即使 CLI 后续拒绝，composer 也会误以为发送成功并清空用户输入。
        toast(intl.formatMessage({ id: "chat.goal.planModeBlocked" }));
        return "blocked" as const;
      }
      if (!submission) {
        logger.warn("[v4-pane] Submission 缺少完整模型或模式配置");
        return "blocked" as const;
      }
      const currentRoutingMode = snapshotRef.current?.inputRouting.mode;
      if (
        currentRoutingMode === "choice" &&
        !heldQueueDisposition &&
        (slashCommand === null || slashCommand.kind === "sendGoalCommand")
      ) {
        // UI choice 只对普通输入和 /goal <新目标> 生效；/compact 直接追加暂停队列，
        // resumeGoal 等控制命令也不应被发送消息确认框截获。
        return "confirmationRequired" as const;
      }
      // worktree 草稿的首发由 Host 编排：先建 worktree，再在项目 workspace 下创建会话并发送
      // 首条消息。这里只交出命令，进度与结果都来自 Host 的创建记录。
      const draftWorktree =
        sessionId === null
          ? useNibiSessionStore.getState().getWorkspaceState(workspacePath, workspaceIdentity)
              .draftWorktree
          : null;
      if (draftWorktree) {
        const service = baseWorkspaceServices.managedWorktreeService;
        if (!service || !composerProjectId) return "blocked" as const;
        if (slashCommand !== null) {
          toast(intl.formatMessage({ id: "git.managedWorktree.error.slash-unsupported" }));
          return "blocked" as const;
        }
        try {
          const envelope = createCommandEnvelope({
            type: "createSession",
            sessionId: null,
            payload: {
              workspaceId: workspaceKey,
              firstInput: {
                text,
                ...(readyAttachments.length > 0 ? { attachments: readyAttachments } : {}),
                modelSelection: submission.modelSelection,
                mode: submission.mode,
                planEnabled: submission.planEnabled,
              },
            },
          });
          const started = await service.startNewTask({
            workspacePath,
            projectId: composerProjectId,
            ref: draftWorktree.ref,
            envelope,
          });
          if (!started.ok) {
            toast(formatManagedWorktreeError(intl, started.error.code));
            return "blocked" as const;
          }
          captureAcceptedModelSelection(submission.modelSelection)();
          viewWorktreeCreation(workspacePath, started.creationId, workspaceIdentity);
          return "sent" as const;
        } catch (error) {
          logger.warn("[v4-pane] 启动 worktree 任务失败", { error });
          toast(formatManagedWorktreeError(intl, error));
          return "blocked" as const;
        }
      }
      // slash 命令优先：已有 session 直接消费；draft 首发 /goal 复用同一个预热会话。
      const prewarmTargetBeforeSend =
        sessionId === null ? prewarmBindingRef.current?.sessionId : null;
      if (prewarmTargetBeforeSend) {
        // 屏障只保证已经入队的命令完成；若点击配置时预热 session/snapshot 尚未
        // 就绪，命令可能当时没有目标。首发绑定确定的预热 session 前再同步一次
        // 草稿权威配置，禁止 UI 新值与 runtime 旧值分叉。
        await ensureDraftPrewarmConfigBeforeSendRef.current(prewarmTargetBeforeSend);
      }
      // slash 命令优先：已有 session 直接消费；draft 首发 /goal 先建空会话再发命令。
      // 携带附件或网页元素上下文时不消费为 v4 原生命令（compact/goal 等无附件语义），随 sendText 直发。
      if (sessionId && slashCommand) {
        const consumed = await dispatchSlashCommand(
          slashCommand,
          sessionId,
          snapshotRef.current?.revision,
          heldQueueDisposition,
          expectedHeldQueueItemIds,
          submission,
        );
        if (consumed === "confirmationRequired") return consumed;
        if (consumed) {
          return;
        }
      }
      const draftSlashCommand =
        slashCommand?.kind === "sendGoalCommand" ||
        slashCommand?.kind === "resumeGoal" ||
        slashCommand?.kind === "emptyGoal" ||
        slashCommand?.kind === "unsupportedGoal"
          ? slashCommand
          : null;
      if (!sessionId && draftSlashCommand) {
        if (
          draftSlashCommand.kind === "emptyGoal" ||
          draftSlashCommand.kind === "unsupportedGoal"
        ) {
          await dispatchSlashCommand(
            draftSlashCommand,
            prewarmBindingRef.current?.sessionId ?? "__draft__",
            undefined,
            heldQueueDisposition,
            expectedHeldQueueItemIds,
            submission,
          );
          return;
        }
      }
      // Bug 根因：首发曾把 binding=null 当成无预热，绕过 owner 再建一个会话。
      // 文本、附件/context 和 goal 都等待同一创建任务，创建失败或换代直接保留草稿。
      const draftBinding = sessionId === null ? await waitForDraftSession() : null;
      if (draftBinding) {
        await ensureDraftPrewarmConfigBeforeSendRef.current(draftBinding.sessionId);
        if (!draftBinding.beginPromotion()) throw new Error("草稿会话已切换，请重新发送");
      }
      const targetSessionId = sessionId ?? draftBinding!.sessionId;
      if (draftBinding && draftSlashCommand) {
        const consumed = await dispatchSlashCommand(
          draftSlashCommand,
          targetSessionId,
          0,
          heldQueueDisposition,
          expectedHeldQueueItemIds,
          submission,
          (messageId) => reportDraftCreated(targetSessionId, createSourceAtSend, messageId),
        );
        if (consumed === "confirmationRequired") return consumed;
        if (consumed) {
          draftBinding.promote();
          await handleDraftSessionCreated(
            targetSessionId,
            createSourceAtSend,
            undefined,
            taskGroupIdAtSend,
          );
          return;
        }
      }
      // admission 写出后的失败或 transport error 不能证明 CLI 没有执行；保留原 binding
      // 的 pending 生命周期，交给 Composer 保留输入，禁止自动换会话/command 重发。
      // 附件 ref 已在 composer 预传状态机中收口。
      const ack = await dispatchSubmissionCommand(
        "sendText",
        {
          text,
          ...submission,
          ...(sendOptions?.requestedDelivery
            ? { requestedDelivery: sendOptions.requestedDelivery }
            : {}),
          conversationQuotes: sendOptions?.conversationQuotes,
          ...(readyAttachments.length > 0 ? { attachments: readyAttachments } : {}),
          ...(sessionId && sendOptions?.requestedDelivery
            ? {
                // Bug 根因：立即发送曾先投影 QueueItem，再等待二次
                // sendQueuedNow，导致队列中间态外泄且输入框延迟清空。现在由
                // CLI 原子 stop + start，accepted ACK 即是 Composer 清空边界。
                requestedDelivery: sendOptions.requestedDelivery,
              }
            : {}),
          ...(heldQueueDisposition ? { heldQueueDisposition } : {}),
          ...(expectedHeldQueueItemIds ? { expectedHeldQueueItemIds } : {}),
          ...(sharedContextRefs?.length ? { context_refs: sharedContextRefs } : {}),
          ...(sendOptions?.source ? { source: sendOptions.source } : {}),
        },
        targetSessionId,
        undefined,
        undefined,
        sendOptions?.telemetrySeed,
        sendOptions?.onCommandCreated
          ? (envelope) => {
              if (envelope.type === "sendText") sendOptions.onCommandCreated?.(envelope.commandId);
            }
          : undefined,
        undefined,
        createSourceAtSend,
        submission,
        taskGroupIdAtSend,
        sendOptions?.submittedDraftText ?? text,
      );
      if (ack.reasonCode === "guard.heldQueueConfirmationStale") {
        return "confirmationRequired" as const;
      }
      if (ack.status !== "accepted") {
        throw new Error(ack.reasonCode ?? "sendText 被拒绝");
      }
      if (draftBinding) {
        // 合并后普通首发漏传 commandId；只在 accepted 边界统计，避免预热空创建重复计数。
        draftBinding.promote();
        await handleDraftSessionCreated(
          targetSessionId,
          createSourceAtSend,
          ack.commandId,
          taskGroupIdAtSend,
        );
      } else if (heldQueueDisposition === "clearQueueAndSend") {
        settleCurrentQueueInputs(targetSessionId);
      }
    },
    [
      dispatchCommand,
      baseWorkspaceServices,
      captureAcceptedModelSelection,
      dispatchSlashCommand,
      ensureDraftModelReadyForSend,
      availableSelectionSideSlashCommandNames,
      appSlashCommands,
      handleDraftSessionCreated,
      reportDraftCreated,
      handleOpenSelectionSideConversationWithPrompt,
      intl,
      composerProjectId,
      ensureDraftPrewarmConfigBeforeSendRef,
      prewarmBindingRef,
      sessionId,
      settleCurrentQueueInputs,
      snapshotRef,
      viewWorktreeCreation,
      workspaceIdentity,
      workspaceKey,
      workspacePath,
      waitForDraftSession,
    ],
  );

  const dispatchSendText = useCallback(
    (text: string, sendOptions?: ConversationComposerSendOptions) => {
      const createSource = useNibiSessionStore
        .getState()
        .getWorkspaceState(workspacePath, workspaceIdentity).draftCreateSource;
      const submissionOptions = {
        ...sendOptions,
        submission:
          sendOptions?.submission === undefined
            ? createSubmissionFromComposer()
            : sendOptions.submission,
      };
      const taskGroupId =
        sessionId === null
          ? useNibiSessionStore.getState().getWorkspaceState(workspacePath, workspaceIdentity)
              .draftTaskGroupId
          : undefined;
      // followupMode 仍通过 Session CAS 同步；模型和模式已封装进 Submission，不再
      // 依赖“配置命令先到、sendText 后到”的跨命令时序。
      return configCommandBarrier.enqueue(async () => {
        try {
          return await dispatchSendTextAfterConfig(
            text,
            submissionOptions,
            createSource,
            taskGroupId,
          );
        } catch (error) {
          if (sessionId === null && isProviderNotReadyError(error)) {
            // UI 预检查与 Host getClient 之间 registry 仍可能失效。竞态命中时收敛成
            // 同一个正常等待态，不走异常发送路径，也不清空 composer。
            markDraftProviderNotReady();
            return "blocked" as const;
          }
          throw error;
        }
      });
    },
    [
      configCommandBarrier,
      createSubmissionFromComposer,
      dispatchSendTextAfterConfig,
      markDraftProviderNotReady,
      sessionId,
      workspacePath,
      workspaceIdentity,
    ],
  );

  const handleSendText = useCallback(
    async (
      text: string,
      sendOptions?: ConversationComposerSendOptions,
    ): Promise<ConversationComposerSendResult> => {
      const queueEdit = queueEditOperationRef.current;
      if (queueEdit?.mode === "lock-edit") {
        // composer 的提交按钮在锁编辑态改走 editQueueItem；成功后内核释放锁。
        if (queueEdit.sessionId !== sessionId || queueEdit.workspaceKey !== workspaceKey) {
          logger.warn("[v4-pane] queue 编辑提交跳过：pane 已切换", {
            queueItemId: queueEdit.queueItemId,
            sessionId,
            workspaceKey,
          });
          clearQueueEditOperation();
          return "blocked";
        }
        // 附件/引用/模型在选择锁编辑时已冻结在队列项里；v1 只回写正文（内核没有
        // queued-intent store，不能假装同步了附件增删）。
        if (!text.trim()) {
          toast(intl.formatMessage({ id: "chat.queue.editEmpty" }));
          return "blocked";
        }
        try {
          const editorId = getV4EditorId();
          const ack = await dispatchCommand(
            "editQueueItem",
            { queueItemId: queueEdit.queueItemId, newText: text, editorId },
            sessionId,
          );
          // 成功/失败都尝试释放：成功时内核已经释放，重复 release 是幂等的；
          // 失败时避免锁泄漏把队列冻住。
          void dispatchCommand(
            "releaseQueueItemEdit",
            { queueItemId: queueEdit.queueItemId },
            sessionId,
          ).catch((error: unknown) => {
            logger.warn("[v4-pane] queue 编辑后释放锁失败", error);
          });
          clearQueueEditOperation();
          if (ack.status !== "accepted" && ack.status !== "duplicate") {
            logger.warn(`[v4-pane] editQueueItem 被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`);
            toast(
              intl.formatMessage({
                id:
                  ack.reasonCode === "queue.editLockMissing"
                    ? "chat.queue.editLockLost"
                    : "chat.queue.editLockFailed",
              }),
            );
            return "blocked";
          }
          return "sent";
        } catch (error) {
          logger.warn("[v4-pane] editQueueItem 命令失败", error);
          toast(intl.formatMessage({ id: "chat.queue.editLockFailed" }));
          return "blocked";
        }
      }
      // 发送前冻结本次 admission 预期：command ACK 回来时 projection 可能已经切到 running，
      // 不能用更新后的 enqueue mode 反推刚提交的 prompt 是否原本立即发送。
      const shouldFocusLatest = shouldFocusTimelineAfterComposerSend({
        draftMode: sessionId === null,
        inputRoutingMode: snapshotRef.current?.inputRouting.mode ?? null,
        heldQueueDisposition: sendOptions?.heldQueueDisposition,
      });
      try {
        const sendResult = await dispatchSendText(text, sendOptions);
        if (sendResult === "blocked" || sendResult === "confirmationRequired") {
          return sendResult;
        }
        setSendSubmissionError(null);
        if (shouldFocusLatest) {
          focusTimelineToLatest();
        }
        return "sent";
      } catch (error) {
        const detail = error instanceof Error ? error.message : String(error);
        const runtimeModelUnavailable = detail.includes("provider.notInRegistry");
        // 首发前 switchModelConfig 失败只会抛回 Composer；Composer 为了保留草稿
        // 仅写日志，不会生成 snapshot.control.lastError，用户看到的结果就是“点击没反应”。
        // 这里把 admission 前失败收口为 pane-local 错误横幅，不改变 desktop continuous 或
        // Web remote replayable 的发送/恢复语义，草稿仍由 Composer 原路径保留。
        setSendSubmissionError({
          code:
            getRemoteConnectionFailureCode(error) ??
            (runtimeModelUnavailable ? "NIBI_RUNTIME_MODEL_UNAVAILABLE" : "SEND_FAILED"),
          message: runtimeModelUnavailable
            ? detail
            : intl.formatMessage({ id: "chat.error.sendFailed" }),
          detail,
          ...(sessionId ? { taskId: sessionId } : {}),
        });
        throw error;
      }
    },
    [
      clearQueueEditOperation,
      dispatchCommand,
      dispatchSendText,
      focusTimelineToLatest,
      intl,
      queueEditOperationRef,
      sessionId,
      snapshotRef,
      workspaceKey,
    ],
  );

  // context usage 面板的压缩入口（命令文本 = "/compact"，复用 slash 解析路径）。
  const handleSendCompressionCommand = useCallback(
    (command: string) => {
      if (!sessionId) return;
      const parsed = parseV4VisibleSlashCommand(command);
      if (!parsed) return;
      void dispatchSlashCommand(parsed, sessionId, snapshotRef.current?.revision, undefined);
    },
    [dispatchSlashCommand, sessionId, snapshotRef],
  );

  const controlLastError = snapshot?.control.lastError ?? null;
  const controlLastErrorKey = controlLastError
    ? createSessionErrorKey(snapshot?.sessionId ?? sessionId, controlLastError)
    : null;
  const projectedComposerError =
    controlLastError && controlLastErrorKey && !dismissedErrorKeys.includes(controlLastErrorKey)
      ? toComposerUiError(snapshot?.sessionId ?? sessionId, controlLastError)
      : null;
  const composerError = draftModelReadinessError ?? sendSubmissionError ?? projectedComposerError;

  const handleDismissComposerError = useCallback(() => {
    if (draftModelReadinessError) {
      dismissDraftModelReadinessError();
      return;
    }
    if (sendSubmissionError) {
      setSendSubmissionError(null);
      return;
    }
    if (!controlLastErrorKey) return;
    // v4 control.lastError 是投影事实，单纯关闭 banner 不会改投影。
    // 这里只记录当前错误指纹，避免下一次 render 把同一条错误立刻重新顶回来；新错误 at/message 变化仍会显示。
    setDismissedErrorKeys((keys) =>
      keys.includes(controlLastErrorKey) ? keys : [...keys.slice(-19), controlLastErrorKey],
    );
  }, [
    controlLastErrorKey,
    dismissDraftModelReadinessError,
    draftModelReadinessError,
    sendSubmissionError,
  ]);

  // 远端 workspace 的模型目录来自远端 Registry；本机配置保存后由 Provisioning 自动下发，
  // 因此缺模型横幅只切换措辞，配置/升级动作仍统一指向本机。
  const modelConfigTarget: ChatErrorBannerModelConfigTarget = isRemoteWorkspaceIdentity(
    workspaceIdentity ?? "",
  )
    ? "remote"
    : "local";

  const handleOpenModelSettings = useCallback(() => {
    setPendingSettingsSectionIntent("modelProvider");
    openSettingsTab();
  }, [openSettingsTab]);

  return useStableObject({
    dispatchSendText,
    handleSendText,
    handleSendCompressionCommand,
    controlLastError,
    composerError,
    handleDismissComposerError,
    modelConfigTarget,
    handleOpenModelSettings,
  });
}
