import { useCallback, useRef, useState, type MutableRefObject } from "react";
import type { ConversationSnapshot } from "@nibi/shared/nibi-protocol-v4";
import {
  resolveQueueItemEditDraft,
  type ComposerEditBeginResult,
  type ComposerQueueItemEditTarget,
} from "@/composer-edit-mode/index.js";
import type { useNibiIntl } from "@/i18n/IntlProvider.js";
import { logger } from "@/logger.js";
import { toast } from "@/components/ui/toast.js";
import type { ComposerRestoreRequest } from "@/v4/ConversationComposer.js";
import { getV4EditorId } from "@/v4/editorIdentity.js";
import { pendingCommandRegistry } from "@/v4/pendingCommandRegistry.js";
import {
  resolveQueuedComposerRestore,
  shouldRestoreQueuedComposerFromAck,
  useStableObject,
} from "./helpers.js";
import {
  ENABLE_COMPOSER_EDIT_MODE,
  ENABLE_QUEUE_EDIT_LOCK,
  type DispatchCommandFn,
  type LocalQueueEditLock,
  type QueueEditOperation,
} from "./types.js";

export interface UseQueueItemOperationsOptions {
  sessionId: string | null;
  workspaceKey: string;
  snapshotRef: MutableRefObject<ConversationSnapshot | null>;
  composerBindingRef: MutableRefObject<{ sessionId: string | null; workspaceKey: string }>;
  intl: ReturnType<typeof useNibiIntl>["intl"];
  dispatchCommand: DispatchCommandFn;
  focusTimelineToLatest: () => void;
  composerEditModeIsActiveRef: MutableRefObject<boolean>;
  beginQueueItemEditRef: MutableRefObject<
    | ((
        target: ComposerQueueItemEditTarget,
        draft: NonNullable<ReturnType<typeof resolveQueueItemEditDraft>>,
      ) => Promise<ComposerEditBeginResult>)
    | null
  >;
}

export function useQueueItemOperations(options: UseQueueItemOperationsOptions) {
  const {
    sessionId,
    workspaceKey,
    snapshotRef,
    composerBindingRef,
    intl,
    dispatchCommand,
    focusTimelineToLatest,
    composerEditModeIsActiveRef,
    beginQueueItemEditRef,
  } = options;

  const composerDraftStateRef = useRef({ hasContent: false, busy: false });
  const [queueEditOperation, setQueueEditOperation] = useState<QueueEditOperation | null>(null);
  const queueEditOperationRef = useRef(queueEditOperation);
  queueEditOperationRef.current = queueEditOperation;

  // 本端已收到 lock ACK、投影尚未回流时的乐观归属（absent + local ACK = self）。
  const [localQueueEditLock, setLocalQueueEditLock] = useState<LocalQueueEditLock | null>(null);
  const localQueueEditLockRef = useRef(localQueueEditLock);
  localQueueEditLockRef.current = localQueueEditLock;

  const [composerRestoreRequest, setComposerRestoreRequest] =
    useState<ComposerRestoreRequest | null>(null);
  const nextComposerRestoreRequestIdRef = useRef(1);

  const clearQueueEditOperation = useCallback(() => {
    queueEditOperationRef.current = null;
    setQueueEditOperation(null);
    localQueueEditLockRef.current = null;
    setLocalQueueEditLock(null);
  }, []);

  const handleComposerDraftStateChange = useCallback(
    (state: { hasContent: boolean; busy: boolean }) => {
      composerDraftStateRef.current = state;
    },
    [],
  );

  const handleComposerRestoreApplied = useCallback(
    (requestId: number) => {
      setComposerRestoreRequest((current) => (current?.requestId === requestId ? null : current));
      // 旧路径：撤回内容落到 composer = 操作完成；新路径：内容落到 composer 只是编辑开始，
      // 操作要保留到提交/取消（否则 edit 入口会提前解锁并允许第二次点击）。
      if (queueEditOperationRef.current?.mode !== "lock-edit") {
        clearQueueEditOperation();
      }
    },
    [clearQueueEditOperation],
  );

  // ── U03 底部 Composer 编辑态：队列锁 / 提交路由 / 草稿 scope ──
  // 端口只做命令适配：编辑态身份、失效裁决与切换确认都在 composer-edit-mode 模块内。
  const composerEditLockQueueItem = useCallback(
    async (
      target: ComposerQueueItemEditTarget,
    ): Promise<"locked" | "lockedByOther" | "missing" | "failed"> => {
      const current = snapshotRef.current;
      if (!sessionId || !current || current.sessionId !== target.sessionId) return "failed";
      if (target.workspaceKey !== workspaceKey) return "failed";
      const item = current.queue.items.find(
        (candidate) => candidate.queueItemId === target.queueItemId,
      );
      if (!item) return "missing";
      const editorId = getV4EditorId();
      if (item.editLock && item.editLock.editorId !== editorId) return "lockedByOther";
      if (item.editLock?.editorId === editorId) {
        setQueueEditOperation({
          queueItemId: target.queueItemId,
          sessionId,
          workspaceKey,
          mode: "lock-edit",
        });
        setLocalQueueEditLock({ queueItemId: target.queueItemId, editorId });
        return "locked";
      }
      try {
        // editQueueItem 不再走 CAS：锁就是并发守卫，因此加锁只带会话身份。
        const ack = await dispatchCommand(
          "lockQueueItemEdit",
          { queueItemId: target.queueItemId, editorId },
          sessionId,
        );
        if (!shouldRestoreQueuedComposerFromAck(ack.status)) {
          logger.warn(`[v4-pane] lockQueueItemEdit 被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`);
          return ack.reasonCode === "guard.queueItemEditLocked" ? "lockedByOther" : "failed";
        }
        const currentBinding = composerBindingRef.current;
        if (
          currentBinding.sessionId !== sessionId ||
          currentBinding.workspaceKey !== workspaceKey
        ) {
          logger.warn("[v4-pane] queue 编辑未开始：ACK 返回前 composer 已切换", {
            queueItemId: target.queueItemId,
            sessionId,
            workspaceKey,
          });
          void dispatchCommand(
            "releaseQueueItemEdit",
            { queueItemId: target.queueItemId },
            sessionId,
          ).catch((error: unknown) => {
            logger.warn("[v4-pane] queue 编辑切走后释放锁失败", error);
          });
          return "failed";
        }
        setQueueEditOperation({
          queueItemId: target.queueItemId,
          sessionId,
          workspaceKey,
          mode: "lock-edit",
        });
        setLocalQueueEditLock({ queueItemId: target.queueItemId, editorId });
        return "locked";
      } catch (error) {
        logger.warn("[v4-pane] lockQueueItemEdit 命令失败", error);
        return "failed";
      }
    },
    [composerBindingRef, dispatchCommand, sessionId, snapshotRef, workspaceKey],
  );

  const composerEditReleaseQueueItem = useCallback(
    async (target: ComposerQueueItemEditTarget): Promise<void> => {
      if (!sessionId || target.sessionId !== sessionId) return;
      try {
        const ack = await dispatchCommand(
          "releaseQueueItemEdit",
          { queueItemId: target.queueItemId },
          sessionId,
        );
        if (ack.status !== "accepted" && ack.status !== "duplicate" && ack.status !== "noop") {
          logger.warn(
            `[v4-pane] releaseQueueItemEdit 被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`,
          );
        }
      } catch (error) {
        logger.warn("[v4-pane] releaseQueueItemEdit 命令失败", error);
      }
      if (queueEditOperationRef.current?.queueItemId === target.queueItemId) {
        clearQueueEditOperation();
      } else if (localQueueEditLockRef.current?.queueItemId === target.queueItemId) {
        localQueueEditLockRef.current = null;
        setLocalQueueEditLock(null);
      }
    },
    [clearQueueEditOperation, dispatchCommand, sessionId],
  );

  const handleDeleteQueueItem = useCallback(
    (queueItemId: string) => {
      const current = snapshotRef.current;
      if (!sessionId || current === null) return;
      const sourceCommandId = current.queue.items.find(
        (item) => item.queueItemId === queueItemId,
      )?.sourceCommandId;
      void dispatchCommand("deleteQueueItem", { queueItemId }, sessionId, current.revision).then(
        (ack) => {
          if (ack.status !== "accepted" && ack.status !== "noop") {
            logger.warn(`[v4-pane] deleteQueueItem 被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`);
            return;
          }
          if (sourceCommandId) pendingCommandRegistry.settle(sessionId, sourceCommandId);
        },
      );
    },
    [dispatchCommand, sessionId, snapshotRef],
  );

  const handleEditQueueItem = useCallback(
    async (queueItemId: string): Promise<void> => {
      const current = snapshotRef.current;
      if (!sessionId || current === null) return;
      // 新路径允许在两个队列项之间切换目标（hook 负责确认/释放旧锁）；
      // 旧路径仍只允许一次一个撤回操作。
      if (!ENABLE_COMPOSER_EDIT_MODE && queueEditOperationRef.current) return;
      if (
        !composerEditModeIsActiveRef.current &&
        (composerDraftStateRef.current.hasContent || composerDraftStateRef.current.busy)
      ) {
        toast(intl.formatMessage({ id: "chat.queue.editDraftConflict" }));
        return;
      }
      const restoreTarget = resolveQueuedComposerRestore(current, queueItemId);
      if (!restoreTarget) {
        logger.warn(`[v4-pane] queue 编辑跳过：queue item 不存在或不可编辑 ${queueItemId}`);
        return;
      }
      if (ENABLE_COMPOSER_EDIT_MODE) {
        // U03：锁 → Composer 编辑 scope → editQueueItem → release。
        const item = current.queue.items.find((candidate) => candidate.queueItemId === queueItemId);
        if (!item) return;
        const draft = resolveQueueItemEditDraft(item);
        if (!draft || !beginQueueItemEditRef.current) return;
        const editTarget: ComposerQueueItemEditTarget = {
          kind: "queueItem",
          sessionId,
          workspaceKey,
          queueItemId,
        };
        void beginQueueItemEditRef.current(editTarget, draft).then((result) => {
          if (result === "lockedByOther") {
            toast(intl.formatMessage({ id: "chat.composerEdit.lockedByOther" }));
          } else if (result === "missing") {
            toast(intl.formatMessage({ id: "chat.composerEdit.invalid.queueItemRemoved" }));
          } else if (result === "failed") {
            toast(intl.formatMessage({ id: "chat.queue.editLockFailed" }));
          }
        });
        return;
      }
      if (!ENABLE_QUEUE_EDIT_LOCK) {
        // 旧路径（一个发布周期内可回退）：deleteQueueItem 成功后把项撤回 composer。
        const operation = {
          queueItemId,
          sessionId,
          workspaceKey,
          mode: "restore" as const,
        };
        queueEditOperationRef.current = operation;
        setQueueEditOperation(operation);
        try {
          const ack = await dispatchCommand(
            "deleteQueueItem",
            { queueItemId },
            sessionId,
            restoreTarget.baseRevision,
          );
          if (!shouldRestoreQueuedComposerFromAck(ack.status)) {
            logger.warn(`[v4-pane] queue 撤回编辑被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`);
            toast(intl.formatMessage({ id: "chat.queue.editRestoreFailed" }));
            clearQueueEditOperation();
            return;
          }
          pendingCommandRegistry.settle(sessionId, restoreTarget.sourceCommandId);
          const currentBinding = composerBindingRef.current;
          if (
            currentBinding.sessionId !== sessionId ||
            currentBinding.workspaceKey !== workspaceKey
          ) {
            // delete ACK 异步返回时 pane 可能已切 task；旧实现若直接 setText，
            // 会把原 session 的 queue payload 写进新 task。权威删除保留，但本地恢复必须放弃。
            logger.warn("[v4-pane] queue 撤回编辑未恢复：ACK 返回前 composer 已切换", {
              queueItemId,
              sessionId,
              workspaceKey,
            });
            clearQueueEditOperation();
            return;
          }
          setComposerRestoreRequest({
            requestId: nextComposerRestoreRequestIdRef.current++,
            sessionId,
            workspaceKey,
            inputKind: restoreTarget.inputKind,
            text: restoreTarget.text,
            attachments: restoreTarget.attachments,
            config: restoreTarget.config,
          });
        } catch (error) {
          logger.warn("[v4-pane] queue 撤回编辑命令失败", error);
          toast(intl.formatMessage({ id: "chat.queue.editRestoreFailed" }));
          clearQueueEditOperation();
        }
        return;
      }
      // 新路径：先冻结（lockQueueItemEdit），项留在队列里；composer 进入编辑态，
      // 提交时走 editQueueItem，成功由内核释放锁。
      const item = current.queue.items.find((candidate) => candidate.queueItemId === queueItemId);
      if (!item) return;
      const editorId = getV4EditorId();
      if (item.editLock && item.editLock.editorId !== editorId) {
        toast(intl.formatMessage({ id: "chat.queue.editLockedByOther" }));
        return;
      }
      if (item.editLock?.editorId === editorId) {
        // 本端已有锁（重连/重渲染）：不重复加锁，直接进入 composer 编辑态。
        const existing = {
          queueItemId,
          sessionId,
          workspaceKey,
          mode: "lock-edit" as const,
        };
        queueEditOperationRef.current = existing;
        setQueueEditOperation(existing);
        setLocalQueueEditLock({ queueItemId, editorId });
        setComposerRestoreRequest({
          requestId: nextComposerRestoreRequestIdRef.current++,
          sessionId,
          workspaceKey,
          inputKind: restoreTarget.inputKind,
          text: restoreTarget.text,
          attachments: restoreTarget.attachments,
          config: restoreTarget.config,
        });
        return;
      }
      const operation = {
        queueItemId,
        sessionId,
        workspaceKey,
        mode: "lock-edit" as const,
      };
      queueEditOperationRef.current = operation;
      setQueueEditOperation(operation);
      try {
        // editQueueItem 不再走 CAS：锁就是并发守卫，因此加锁/编辑都只带会话身份。
        const ack = await dispatchCommand(
          "lockQueueItemEdit",
          { queueItemId, editorId },
          sessionId,
        );
        if (!shouldRestoreQueuedComposerFromAck(ack.status)) {
          logger.warn(`[v4-pane] lockQueueItemEdit 被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`);
          toast(
            intl.formatMessage({
              id:
                ack.reasonCode === "guard.queueItemEditLocked"
                  ? "chat.queue.editLockedByOther"
                  : "chat.queue.editLockFailed",
            }),
          );
          clearQueueEditOperation();
          return;
        }
        const currentBinding = composerBindingRef.current;
        if (
          currentBinding.sessionId !== sessionId ||
          currentBinding.workspaceKey !== workspaceKey
        ) {
          logger.warn("[v4-pane] queue 编辑未开始：ACK 返回前 composer 已切换", {
            queueItemId,
            sessionId,
            workspaceKey,
          });
          void dispatchCommand("releaseQueueItemEdit", { queueItemId }, sessionId).catch(
            (error: unknown) => {
              logger.warn("[v4-pane] queue 编辑切走后释放锁失败", error);
            },
          );
          clearQueueEditOperation();
          return;
        }
        setLocalQueueEditLock({ queueItemId, editorId });
        setComposerRestoreRequest({
          requestId: nextComposerRestoreRequestIdRef.current++,
          sessionId,
          workspaceKey,
          inputKind: restoreTarget.inputKind,
          text: restoreTarget.text,
          attachments: restoreTarget.attachments,
          config: restoreTarget.config,
        });
      } catch (error) {
        logger.warn("[v4-pane] lockQueueItemEdit 命令失败", error);
        toast(intl.formatMessage({ id: "chat.queue.editLockFailed" }));
        clearQueueEditOperation();
      }
    },
    [
      beginQueueItemEditRef,
      clearQueueEditOperation,
      composerBindingRef,
      composerEditModeIsActiveRef,
      dispatchCommand,
      intl,
      sessionId,
      snapshotRef,
      workspaceKey,
    ],
  );

  /** 释放编辑锁：other 端的「释放」与本端取消共用；release 任意端幂等。 */
  const handleReleaseQueueEditLock = useCallback(
    async (queueItemId: string): Promise<void> => {
      if (!sessionId) return;
      try {
        const ack = await dispatchCommand("releaseQueueItemEdit", { queueItemId }, sessionId);
        if (ack.status !== "accepted" && ack.status !== "duplicate" && ack.status !== "noop") {
          logger.warn(
            `[v4-pane] releaseQueueItemEdit 被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`,
          );
          return;
        }
      } catch (error) {
        logger.warn("[v4-pane] releaseQueueItemEdit 命令失败", error);
      }
      if (queueEditOperationRef.current?.queueItemId === queueItemId) {
        clearQueueEditOperation();
      } else if (localQueueEditLockRef.current?.queueItemId === queueItemId) {
        localQueueEditLockRef.current = null;
        setLocalQueueEditLock(null);
      }
    },
    [clearQueueEditOperation, dispatchCommand, sessionId],
  );

  const handleSendQueuedNow = useCallback(
    (queueItemId: string) => {
      const current = snapshotRef.current;
      if (!sessionId || current === null) return;
      // 用户明确点击“立即发送”时，视觉意图等价于点击“滚动到底部”；command 的
      // reserve/stop/promote 生命周期仍由 CLI 裁决，不把滚动状态混入协议。
      focusTimelineToLatest();
      void (async () => {
        const latest = snapshotRef.current;
        const latestQueueItem = latest?.queue.items.find(
          (item) => item.queueItemId === queueItemId,
        );
        if (!latest || latest.sessionId !== sessionId || !latestQueueItem) {
          logger.warn("[v4-pane] sendQueuedNow 跳过：队列状态已变化", {
            queueItemId,
          });
          return null;
        }
        return dispatchCommand("sendQueuedNow", { queueItemId }, sessionId, latest.revision);
      })().then((ack) => {
        if (!ack) return;
        if (ack.status !== "accepted" && ack.status !== "noop") {
          logger.warn(`[v4-pane] sendQueuedNow 被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`);
        }
      });
    },
    [dispatchCommand, focusTimelineToLatest, sessionId, snapshotRef],
  );

  const handleReorderQueueItem = useCallback(
    (queueItemId: string, beforeQueueItemId: string | null) => {
      const current = snapshotRef.current;
      if (!sessionId || current === null) return;
      void dispatchCommand(
        "reorderQueueItem",
        { queueItemId, beforeQueueItemId },
        sessionId,
        current.revision,
      ).then((ack) => {
        if (ack.status !== "accepted" && ack.status !== "noop") {
          logger.warn(`[v4-pane] reorderQueueItem 被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`);
        }
      });
    },
    [dispatchCommand, sessionId, snapshotRef],
  );

  const handleResumeQueue = useCallback(async () => {
    const current = snapshotRef.current;
    if (!sessionId || !current || current.queue.autoDrain || current.queue.items.length === 0) {
      return;
    }
    const ack = await dispatchCommand(
      "setAutoDrain",
      { autoDrain: true },
      sessionId,
      current.revision,
    );
    if (ack.status !== "accepted" && ack.status !== "noop") {
      logger.warn(`[v4-pane] 恢复暂停队列被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`);
    }
  }, [dispatchCommand, sessionId, snapshotRef]);

  return useStableObject({
    queueEditOperation,
    queueEditOperationRef,
    localQueueEditLock,
    composerRestoreRequest,
    clearQueueEditOperation,
    handleComposerDraftStateChange,
    handleComposerRestoreApplied,
    composerEditLockQueueItem,
    composerEditReleaseQueueItem,
    handleDeleteQueueItem,
    handleEditQueueItem,
    handleReleaseQueueEditLock,
    handleSendQueuedNow,
    handleReorderQueueItem,
    handleResumeQueue,
  });
}
