import { useCallback, useEffect, useMemo, useRef, useState, type MutableRefObject } from "react";
import type { ModelSelectionView } from "@nibi/provider";
import type { ConversationRowTarget, ConversationSnapshot } from "@nibi/shared/nibi-protocol-v4";
import { submissionModeSchema } from "@nibi/shared/nibi-protocol-v4";
import { toast } from "@/components/ui/toast.js";
import {
  applyQueueEditConfigToComposerDraft,
  buildComposerEditSubmitCommand,
  ComposerEditBar,
  composerEditInvalidReasonForAck,
  useComposerEditMode,
  type ComposerEditBeginResult,
  type ComposerEditConfig,
  type ComposerEditDraft,
  type ComposerEditSubmitInput,
  type ComposerEditSubmitResult,
  type ComposerEditWorkspaceRewind,
  type ComposerGoalEditTarget,
  type ComposerQueueItemEditTarget,
  type ComposerUserQueryEditTarget,
} from "@/composer-edit-mode/index.js";
import type { useNibiIntl } from "@/i18n/IntlProvider.js";
import { logger } from "@/logger.js";
import type { V4ComposerDraft } from "@/v4/composer/composerDraftStore.js";
import {
  parseComposerPromptContexts,
  serializeComposerPromptContexts,
} from "@/v4/composer/composerPromptContexts.js";
import {
  createComposerSubmissionConfig,
  type ComposerSubmissionConfig,
} from "@/v4/composer/composerSubmissionConfig.js";
import type { DraftConfigState } from "@/v4/composer/useDraftConfigControl.js";
import type { ModelSelectionSource } from "@/v4/composer/V4ComposerToolbar.js";
import type {
  ConversationComposerSendOptions,
  ConversationComposerSendResult,
} from "@/v4/ConversationComposer.js";
import { getV4EditorId } from "@/v4/editorIdentity.js";
import { EMPTY_TIMELINE_ROWS, ENABLE_COMPOSER_EDIT_MODE, type DispatchCommandFn } from "./types.js";

import { useStableObject } from "./helpers.js";
export interface UseComposerEditControllerOptions {
  workspacePath: string;
  workspaceIdentity?: string;
  workspaceKey: string;
  sessionId: string | null;
  readOnly: boolean;
  selectionSideChat: boolean;
  snapshot: ConversationSnapshot | null;
  snapshotRef: MutableRefObject<ConversationSnapshot | null>;
  draftConfig: DraftConfigState;
  composerDraft: V4ComposerDraft;
  modelSelectionView: ModelSelectionView | null;
  intl: ReturnType<typeof useNibiIntl>["intl"];
  dispatchCommand: DispatchCommandFn;
  createSubmissionFromComposer: () => ComposerSubmissionConfig | null;
  clearQueueEditOperation: () => void;
  composerEditLockQueueItem: (
    target: ComposerQueueItemEditTarget,
  ) => Promise<"locked" | "lockedByOther" | "missing" | "failed">;
  composerEditReleaseQueueItem: (target: ComposerQueueItemEditTarget) => Promise<void>;
}

export function useComposerEditController(options: UseComposerEditControllerOptions) {
  const {
    workspacePath,
    workspaceIdentity,
    workspaceKey,
    sessionId,
    readOnly,
    selectionSideChat,
    snapshot,
    snapshotRef,
    draftConfig,
    composerDraft,
    modelSelectionView,
    intl,
    dispatchCommand,
    createSubmissionFromComposer,
    clearQueueEditOperation,
    composerEditLockQueueItem,
    composerEditReleaseQueueItem,
  } = options;

  // U03 行占位：hook 声明在 rowContext 之后（需要排队列锁端口），这里用 state 承接
  // 同一份编辑目标，保证 rowContext 仍可在同一渲染序里构造。
  const [composerEditingUserQueryRowId, setComposerEditingUserQueryRowId] = useState<number | null>(
    null,
  );
  // 与 sendTextRef 同理：composerEditMode 定义在本文件更下面，而 rowContext 的 memo 工厂
  // 在同一次渲染里就会跑到。ref 在渲染中赋值，点击总在挂载之后。
  const focusComposerEditRef = useRef<(() => void) | null>(null);
  const handleFocusComposerEdit = useCallback(() => {
    focusComposerEditRef.current?.();
  }, []);

  const composerEditDraftRef = useRef<ComposerEditDraft | null>(null);

  const composerEditSubmit = useCallback(
    async (input: ComposerEditSubmitInput): Promise<ComposerEditSubmitResult> => {
      const current = snapshotRef.current;
      if (!sessionId || !current || current.sessionId !== input.target.sessionId) {
        return { status: "rejected", reason: "failed" };
      }
      if (input.target.workspaceKey !== workspaceKey) {
        return { status: "rejected", reason: "failed" };
      }
      if (input.target.kind === "goal") {
        const trimmed = input.text.trim();
        if (!trimmed) {
          return { status: "rejected", reason: "failed" };
        }
        if (input.attachments.length > 0) {
          toast(intl.formatMessage({ id: "chat.goal.unsupportedWithAttachments" }));
          return { status: "rejected", reason: "failed" };
        }
        const editConfig = composerEditDraftRef.current?.config;
        const submission =
          (editConfig ? createComposerSubmissionConfig(editConfig, modelSelectionView) : null) ??
          createSubmissionFromComposer();
        if (!submission) {
          logger.warn("[v4-pane] editGoal 缺少有效 Submission 配置");
          return { status: "rejected", reason: "failed" };
        }
        if (submission.planEnabled) {
          toast(intl.formatMessage({ id: "chat.goal.planModeBlocked" }));
          return { status: "rejected", reason: "failed" };
        }
        const ack = await dispatchCommand(
          "sendGoalCommand",
          {
            text: trimmed,
            displayText: `/goal ${trimmed}`,
            ...submission,
          },
          sessionId,
        );
        if (ack.status === "accepted" || ack.status === "noop") {
          return { status: "accepted" };
        }
        logger.warn(`[v4-pane] editGoal 被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`);
        return { status: "rejected", reason: "failed" };
      }
      const command = buildComposerEditSubmitCommand({
        ...input,
        target: input.target,
      });
      if (input.target.kind === "userQuery") {
        let payload = command.payload;
        const targetRowId = input.target.rowId;
        // 历史正文里的 context 尾块不在 Composer 编辑器里显示；提交时用原 row 的
        // context 与本次新产生的 context 合并，避免一次文本编辑静默丢掉代码评论/网页引用。
        const row = current.rows.window.find(
          (candidate) => candidate.kind === "userInput" && candidate.rowId === targetRowId,
        );
        if (row?.kind === "userInput") {
          const original = parseComposerPromptContexts(row.text, {
            workspacePath,
            workspaceIdentity,
          });
          const submitted = parseComposerPromptContexts(input.text, {
            workspacePath,
            workspaceIdentity,
          });
          const mergedText = serializeComposerPromptContexts(submitted.visibleContent, {
            codeComments: [...original.codeComments, ...submitted.codeComments],
            conversationSelections: [
              ...original.conversationSelections,
              ...submitted.conversationSelections,
            ],
            webElements: [...original.webElements, ...submitted.webElements],
            pptxElements: [...original.pptxElements, ...submitted.pptxElements],
            pluginUiContexts: [
              ...(original.pluginUiContexts ?? []),
              ...(submitted.pluginUiContexts ?? []),
            ],
          });
          payload = {
            ...payload,
            newText: mergedText,
            ...(input.attachments.length > 0
              ? {
                  // 新流程不在 Composer 里恢复历史附件；用户新加附件时把 canonical 原附件
                  // 一并带上，避免一次“新增附件”把历史附件静默替换掉（v1 不支持删除原附件）。
                  attachments: [
                    ...(row.attachments ?? []).map((attachment) => ({ ...attachment })),
                    ...input.attachments.map((attachment) => ({ ...attachment })),
                  ],
                }
              : {}),
            ...(input.conversationQuotes?.length || row.conversationQuotes?.length
              ? {
                  conversationQuotes: [
                    ...(row.conversationQuotes ?? []),
                    ...(input.conversationQuotes ?? []),
                  ],
                }
              : {}),
          };
        }
        const ack = await dispatchCommand(
          command.type,
          payload,
          sessionId,
          current.revision,
          current.logEpoch,
        );
        if (ack.status === "accepted" || ack.status === "duplicate") {
          return { status: "accepted" };
        }
        logger.warn(`[v4-pane] editUserQuery 被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`);
        const reason = composerEditInvalidReasonForAck(input.target, ack);
        return reason ? { status: "rejected", reason } : { status: "rejected", reason: "failed" };
      }
      const ack = await dispatchCommand(command.type, command.payload, sessionId);
      // 成功时内核已经释放锁，重复 release 幂等；失败时避免锁泄漏把队列冻住。
      const accepted = ack.status === "accepted" || ack.status === "duplicate";
      const reason = accepted ? null : composerEditInvalidReasonForAck(input.target, ack);
      if (accepted || reason) {
        // 成功时内核已经释放锁；失效时锁已不存在/换主。两种情况都做一次幂等释放，
        // 并清掉本端乐观锁，避免队列行一直显示“编辑中”。
        void dispatchCommand(
          "releaseQueueItemEdit",
          { queueItemId: input.target.queueItemId },
          sessionId,
        ).catch((error: unknown) => {
          logger.warn("[v4-pane] queue 编辑后释放锁失败", error);
        });
        clearQueueEditOperation();
      }
      if (accepted) return { status: "accepted" };
      logger.warn(`[v4-pane] editQueueItem 被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`);
      // 普通失败仍保持锁与本端编辑态，允许用户原地重试；取消时才释放。
      return reason ? { status: "rejected", reason } : { status: "rejected", reason: "failed" };
    },
    [
      clearQueueEditOperation,
      createSubmissionFromComposer,
      dispatchCommand,
      intl,
      modelSelectionView,
      sessionId,
      snapshotRef,
      workspaceIdentity,
      workspaceKey,
      workspacePath,
    ],
  );

  const composerEditQueueLockPort = useMemo(
    () => ({
      lock: composerEditLockQueueItem,
      release: composerEditReleaseQueueItem,
    }),
    [composerEditLockQueueItem, composerEditReleaseQueueItem],
  );
  const composerEditSubmitPort = useMemo(
    () => ({ submit: composerEditSubmit }),
    [composerEditSubmit],
  );
  const confirmComposerEditDiscard = useCallback(() => {
    if (typeof window === "undefined") return true;
    return window.confirm(intl.formatMessage({ id: "chat.composerEdit.discardConfirm" }));
  }, [intl]);

  const composerEditMode = useComposerEditMode({
    enabled: ENABLE_COMPOSER_EDIT_MODE && !readOnly && !selectionSideChat,
    sessionId,
    workspaceKey,
    snapshot,
    editorId: getV4EditorId(),
    queueLock: composerEditQueueLockPort,
    submit: composerEditSubmitPort,
    confirmDiscard: confirmComposerEditDiscard,
  });

  // rowContext 在 hook 之前构造；把“正在编辑哪一行”同步给行占位，把聚焦口交给行入口。
  focusComposerEditRef.current = composerEditMode.requestFocus;
  const composerEditRowId = composerEditMode.editingUserQueryRowId;
  composerEditDraftRef.current = composerEditMode.state.draft;
  useEffect(() => {
    setComposerEditingUserQueryRowId(composerEditRowId);
  }, [composerEditRowId]);

  const handleBeginComposerEdit = useCallback(
    (target: ConversationRowTarget) => {
      if (!ENABLE_COMPOSER_EDIT_MODE) return;
      const current = snapshotRef.current;
      if (!sessionId || !current) return;
      const row = current.rows.window.find(
        (candidate) => candidate.rowId === target.rowId && candidate.kind === "userInput",
      );
      if (!row || row.kind !== "userInput") {
        logger.warn("[v4-pane] composer 编辑跳过：目标行不在当前窗口", target);
        return;
      }
      if (row.actions?.canEdit !== true) {
        toast(intl.formatMessage({ id: "chat.composerEdit.invalid.notLatest" }));
        return;
      }
      const parsed = parseComposerPromptContexts(row.text, {
        workspacePath,
        workspaceIdentity,
      });
      const editDraftMode = submissionModeSchema.safeParse(draftConfig?.mode);
      const draft: ComposerEditDraft = {
        text: parsed.visibleContent,
        attachments: (row.attachments ?? []).map((attachment) => ({ ...attachment })),
        ...(row.conversationQuotes?.length
          ? { conversationQuotes: [...row.conversationQuotes] }
          : {}),
        config: {
          ...(editDraftMode.success && editDraftMode.data !== "plan"
            ? { mode: editDraftMode.data }
            : {}),
          planEnabled: draftConfig?.planEnabled ?? false,
          ...(draftConfig?.modelSelection ? { modelSelection: draftConfig.modelSelection } : {}),
        },
      };
      const editTarget: ComposerUserQueryEditTarget = {
        kind: "userQuery",
        sessionId,
        workspaceKey,
        rowId: row.rowId,
        entityId: target.entityId,
      };
      void composerEditMode.beginUserQuery(editTarget, draft).then((result) => {
        if (result === "stale" || result === "failed" || result === "disabled") {
          logger.warn(`[v4-pane] composer 编辑未开始: ${result}`, editTarget);
        }
      });
    },
    [
      composerEditMode.beginUserQuery,
      draftConfig?.mode,
      draftConfig?.modelSelection,
      draftConfig?.planEnabled,
      intl,
      sessionId,
      snapshotRef,
      workspaceIdentity,
      workspaceKey,
      workspacePath,
    ],
  );

  const handleBeginGoalEdit = useCallback(() => {
    if (!ENABLE_COMPOSER_EDIT_MODE) return;
    const current = snapshotRef.current;
    if (!sessionId || !current?.goal || readOnly || selectionSideChat) return;
    const editDraftMode = submissionModeSchema.safeParse(draftConfig?.mode);
    const draft: ComposerEditDraft = {
      text: current.goal.objective,
      config: {
        ...(editDraftMode.success && editDraftMode.data !== "plan"
          ? { mode: editDraftMode.data }
          : {}),
        planEnabled: draftConfig?.planEnabled ?? false,
        ...(draftConfig?.modelSelection ? { modelSelection: draftConfig.modelSelection } : {}),
      },
    };
    const editTarget: ComposerGoalEditTarget = {
      kind: "goal",
      sessionId,
      workspaceKey,
    };
    void composerEditMode.beginGoal(editTarget, draft).then((result) => {
      if (result === "stale" || result === "failed" || result === "disabled") {
        logger.warn(`[v4-pane] goal 编辑未开始: ${result}`, editTarget);
      }
    });
  }, [
    composerEditMode.beginGoal,
    draftConfig?.mode,
    draftConfig?.modelSelection,
    draftConfig?.planEnabled,
    readOnly,
    selectionSideChat,
    sessionId,
    snapshotRef,
    workspaceKey,
  ]);

  const updateComposerEditDraftConfig = useCallback(
    (patch: ComposerEditConfig) => {
      const current = composerEditDraftRef.current;
      if (!current) return;
      composerEditMode.replaceDraft({
        ...current,
        config: { ...current.config, ...patch },
      });
    },
    [composerEditMode.replaceDraft],
  );

  const handleComposerEditSelectModel = useCallback(
    (
      modelProvider: string,
      model: string,
      _sourceModel: ModelSelectionSource | null,
      reasoningLevel?: string,
    ) => {
      updateComposerEditDraftConfig({
        modelSelection: {
          providerId: modelProvider,
          modelId: model,
          ...(reasoningLevel ? { options: { reasoningLevel } } : {}),
        },
      });
    },
    [updateComposerEditDraftConfig],
  );

  const handleComposerEditSelectThought = useCallback(
    (thought: string) => {
      const selection = composerEditDraftRef.current?.config?.modelSelection;
      if (!selection) return;
      updateComposerEditDraftConfig({
        modelSelection: {
          ...selection,
          options: { reasoningLevel: thought },
        },
      });
    },
    [updateComposerEditDraftConfig],
  );

  const handleComposerEditSwitchMode = useCallback(
    (mode: string) => {
      const parsed = submissionModeSchema.safeParse(mode);
      if (!parsed.success) return;
      updateComposerEditDraftConfig({
        mode: parsed.data,
        planEnabled: parsed.data === "plan",
      });
    },
    [updateComposerEditDraftConfig],
  );

  const editComposerDraft = useMemo<V4ComposerDraft | null>(() => {
    const draft = composerEditMode.state.draft;
    if (!composerEditMode.isActive || !draft) return null;
    return applyQueueEditConfigToComposerDraft({ text: draft.text, updatedAt: 0 }, draft.config);
  }, [composerEditMode.isActive, composerEditMode.state.draft]);
  const activeComposerDraft = editComposerDraft ?? composerDraft;

  const composerEditDraftConfig = useMemo(() => {
    const draft = composerEditMode.state.draft;
    if (!draft) return draftConfig;
    const selection = draft.config?.modelSelection;
    return {
      ...(draft.config?.mode ? { mode: draft.config.mode } : {}),
      planEnabled: draft.config?.planEnabled ?? false,
      ...(selection
        ? {
            modelSelection: selection,
            provider: selection.providerId,
            model: selection.modelId,
            thought: selection.options?.reasoningLevel ?? "",
          }
        : {}),
    };
  }, [composerEditMode.state.draft, draftConfig]);

  const handleComposerEditContentChange = useCallback(
    (content: Pick<V4ComposerDraft, "text" | "editorStateJson" | "mention">) => {
      composerEditMode.updateText(content.text);
    },
    [composerEditMode.updateText],
  );

  const handleComposerEditReplaceDraft = useCallback(
    (draft: Omit<V4ComposerDraft, "updatedAt">) => {
      const current = composerEditDraftRef.current;
      composerEditMode.replaceDraft({
        text: draft.text,
        ...(current?.attachments ? { attachments: current.attachments } : {}),
        ...(current?.conversationQuotes ? { conversationQuotes: current.conversationQuotes } : {}),
        config: {
          ...(draft.mode ? { mode: draft.mode } : {}),
          ...(typeof draft.planEnabled === "boolean" ? { planEnabled: draft.planEnabled } : {}),
          ...(draft.modelSelection ? { modelSelection: draft.modelSelection } : {}),
        },
      });
    },
    [composerEditMode.replaceDraft],
  );

  const handleComposerEditSend = useCallback(
    async (
      text: string,
      sendOptions?: ConversationComposerSendOptions,
    ): Promise<ConversationComposerSendResult> => {
      if (!text.trim() && !sendOptions?.attachments?.length) {
        toast(intl.formatMessage({ id: "chat.composerEdit.empty" }));
        return "blocked";
      }
      const result = await composerEditMode.submitComposer({
        text,
        attachments: sendOptions?.attachments ?? [],
        ...(sendOptions?.conversationQuotes?.length
          ? { conversationQuotes: sendOptions.conversationQuotes }
          : {}),
        workspaceMode: sendOptions?.editWorkspaceMode ?? "preserve",
      });
      if (result.status === "accepted") return "sent";
      if (result.reason === "failed") {
        toast(intl.formatMessage({ id: "chat.composerEdit.submitFailed" }));
      }
      return "blocked";
    },
    [composerEditMode.submitComposer, intl],
  );

  // subagent 右侧 child tab 是观察视图；复用普通 SessionPane 时
  // 若仍创建 composer，会让用户误以为可以直接向 child session 继续输入。
  // 只认当前 pane 绑定会话的编辑目标；pane 换绑后即使 hook 的清理 effect 还没跑，
  // 也不能把旧 session 的编辑 scope 交给新 Composer。
  const composerEditTarget = composerEditMode.state.target;
  const composerEditActive =
    ENABLE_COMPOSER_EDIT_MODE &&
    composerEditMode.isActive &&
    composerEditTarget?.sessionId === sessionId &&
    composerEditTarget.workspaceKey === workspaceKey;

  // 按 ZCODE 语义校验目标轮是否存在可恢复的文件改动：纯对话轮禁用「重置对话和文件」并用 Tooltip 说明原因。
  const composerEditWorkspaceRewind = useMemo<ComposerEditWorkspaceRewind | undefined>(() => {
    if (!composerEditActive || composerEditTarget?.kind !== "userQuery") return undefined;
    const rows = snapshot?.rows.window ?? EMPTY_TIMELINE_ROWS;
    const targetRow = rows.find(
      (candidate) => candidate.kind === "userInput" && candidate.rowId === composerEditTarget.rowId,
    );
    const headerRow = targetRow
      ? rows.find(
          (candidate) => candidate.kind === "turnHeader" && candidate.turnId === targetRow.turnId,
        )
      : undefined;
    const turnHeader = headerRow?.kind === "turnHeader" ? headerRow : undefined;
    const fileChanges = turnHeader?.fileChanges;
    if (!fileChanges || fileChanges.files <= 0) return { enabled: false, reason: "noFiles" };
    if (fileChanges.state === "reverted") return { enabled: false, reason: "reverted" };
    if (snapshot?.control.phase === "running" || turnHeader?.state === "running") {
      return { enabled: false, reason: "running" };
    }
    if (turnHeader?.actions?.canRewindFiles !== true) {
      return { enabled: false, reason: "unavailable" };
    }
    return { enabled: true, reason: "available" };
  }, [composerEditActive, composerEditTarget, snapshot?.control.phase, snapshot?.rows.window]);

  const composerEditBar = useMemo(() => {
    if (!composerEditActive || !composerEditTarget) return undefined;
    return (
      <ComposerEditBar
        target={composerEditTarget}
        state={
          composerEditMode.state.status === "invalid"
            ? "invalid"
            : composerEditMode.state.status === "submitting"
              ? "submitting"
              : "editing"
        }
        invalidReason={composerEditMode.state.invalidReason}
        canRewind={composerEditTarget.kind === "userQuery"}
        rewindDisabled={composerEditMode.isInvalid}
        workspaceRewind={composerEditWorkspaceRewind}
        onRewind={composerEditMode.requestRewind}
        onCancel={composerEditMode.cancel}
      />
    );
  }, [
    composerEditActive,
    composerEditTarget,
    composerEditWorkspaceRewind,
    composerEditMode.state.status,
    composerEditMode.state.invalidReason,
    composerEditMode.isInvalid,
    composerEditMode.requestRewind,
    composerEditMode.cancel,
  ]);

  const composerEditModeIsActiveRef = useRef(composerEditMode.isActive);
  composerEditModeIsActiveRef.current = composerEditMode.isActive;
  const beginQueueItemEditRef = useRef<
    | ((
        target: ComposerQueueItemEditTarget,
        draft: ComposerEditDraft,
      ) => Promise<ComposerEditBeginResult>)
    | null
  >(composerEditMode.beginQueueItem);
  beginQueueItemEditRef.current = composerEditMode.beginQueueItem;

  return useStableObject({
    composerEditMode,
    composerEditModeIsActiveRef,
    beginQueueItemEditRef,
    composerEditingUserQueryRowId,
    handleFocusComposerEdit,
    handleBeginComposerEdit,
    handleBeginGoalEdit,
    handleComposerEditSelectModel,
    handleComposerEditSelectThought,
    handleComposerEditSwitchMode,
    activeComposerDraft,
    composerEditDraftConfig,
    handleComposerEditContentChange,
    handleComposerEditReplaceDraft,
    handleComposerEditSend,
    composerEditActive,
    composerEditBar,
  });
}
