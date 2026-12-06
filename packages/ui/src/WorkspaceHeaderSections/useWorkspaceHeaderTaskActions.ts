import { useRef, useState } from "react";
import type { NibiTaskMeta } from "@nibi/shared";
import { toast } from "@/components/ui/toast.js";
import { useFeedbackStore } from "@/feedback/feedbackStore.js";
import { useConfirmDialog } from "@/hooks/useConfirmDialog.js";
import type { useNibiIntl } from "@/i18n/IntlProvider.js";
import { buildTaskFeedbackDescription } from "@/lib/taskFeedbackDraft.js";
import { useNibiSessionStore } from "@/store/nibiSessionStore.js";
import { applyTaskQueryCacheMutation } from "@/store/taskQueryCacheStore.js";
import type { useWorkspaceServices } from "@/hooks/useWorkspaceServices.js";

interface UseWorkspaceHeaderTaskActionsParams {
  intl: ReturnType<typeof useNibiIntl>["intl"];
  services: ReturnType<typeof useWorkspaceServices>;
  workspaceAbsPath: string;
  workspaceIdentity?: string;
  activeTaskTitle: string;
  activeTaskMeta: NibiTaskMeta | null;
  resolvedTaskActionTaskId: string | null;
  isPinned: boolean;
  taskSessionFilePath: string | null;
  taskNativeSessionLogFilePath: string | null;
}

export function useWorkspaceHeaderTaskActions({
  intl,
  services,
  workspaceAbsPath,
  workspaceIdentity,
  activeTaskTitle,
  activeTaskMeta,
  resolvedTaskActionTaskId,
  isPinned,
  taskSessionFilePath,
  taskNativeSessionLogFilePath,
}: UseWorkspaceHeaderTaskActionsParams) {
  const openFeedbackSubmit = useFeedbackStore((state) => state.openSubmit);
  const confirmDialog = useConfirmDialog();
  const removeTaskState = useNibiSessionStore((state) => state.removeTaskState);
  const upsertOptimisticTaskListItem = useNibiSessionStore(
    (state) => state.upsertOptimisticTaskListItem,
  );
  const removeOptimisticTaskListItem = useNibiSessionStore(
    (state) => state.removeOptimisticTaskListItem,
  );
  const setTaskUnreadIndicator = useNibiSessionStore((state) => state.setTaskUnreadIndicator);
  const [renamingTaskId, setRenamingTaskId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const renameInputRef = useRef<HTMLInputElement | null>(null);

  const buildHeaderTaskSnapshot = (
    fallbackTask: NibiTaskMeta,
    overrides?: Partial<NibiTaskMeta>,
  ): NibiTaskMeta => {
    if (activeTaskMeta) {
      return { ...activeTaskMeta, ...overrides };
    }
    return {
      ...fallbackTask,
      title: activeTaskTitle ?? fallbackTask.title,
      ...overrides,
    };
  };

  const handleOpenTaskFeedback = async () => {
    const taskTitle =
      activeTaskTitle ||
      intl.formatMessage({
        id: activeTaskMeta?.forkedFromTaskId ? "taskList.forkedUntitled" : "taskList.untitled",
      });
    openFeedbackSubmit({
      title: intl
        .formatMessage(
          { id: "feedback.submit.template.section.taskFeedbackTitle" },
          { title: taskTitle },
        )
        .slice(0, 80),
      type: "bug",
      module: "Agent任务执行失败",
      severity: "P2-中",
      includeLogs: true,
      description: buildTaskFeedbackDescription({
        taskTitle,
        taskId: resolvedTaskActionTaskId ?? undefined,
        workspacePath: workspaceAbsPath,
        taskSessionPath: taskSessionFilePath,
        taskLogPath: taskNativeSessionLogFilePath,
        formatMessage: (id: string, values?: Record<string, string>) =>
          intl.formatMessage({ id }, values),
      }),
      screenshots: [],
    });
    toast(intl.formatMessage({ id: "taskList.feedbackOpened" }));
  };

  const handleStartRenameTask = () => {
    if (!resolvedTaskActionTaskId) return;
    setRenamingTaskId(resolvedTaskActionTaskId);
    setRenameDraft(activeTaskMeta?.title ?? activeTaskTitle ?? "");
  };

  const handleCancelRenameTask = () => {
    setRenamingTaskId(null);
    setRenameDraft("");
  };

  const handleSubmitRenameTask = async () => {
    if (!renamingTaskId) return;
    const normalizedTitle = renameDraft.trim();
    const currentTitle = activeTaskMeta?.title ?? activeTaskTitle ?? "";
    if (normalizedTitle === currentTitle.trim()) {
      handleCancelRenameTask();
      return;
    }
    try {
      const renamedTask = await services.nibiTaskService.renameTask({
        taskId: renamingTaskId,
        workspacePath: workspaceAbsPath,
        title: normalizedTitle,
        ...(workspaceIdentity ? { workspaceIdentity } : {}),
      });
      upsertOptimisticTaskListItem(workspaceAbsPath, renamedTask, workspaceIdentity);
      applyTaskQueryCacheMutation({
        previousTask: buildHeaderTaskSnapshot(renamedTask, { title: currentTitle }),
        nextTask: renamedTask,
        previousState: { pinned: isPinned, archived: false },
        nextState: { pinned: isPinned, archived: false },
      });
      handleCancelRenameTask();
    } catch {
      toast(intl.formatMessage({ id: "taskList.renameFailed" }));
    }
  };

  const handleArchiveTask = async () => {
    if (!resolvedTaskActionTaskId) return;
    const confirmed = await confirmDialog({
      title: intl.formatMessage({ id: "confirmDialog.taskArchiveTitle" }),
      description: intl.formatMessage(
        { id: "confirmDialog.taskArchiveDescription" },
        {
          taskTitle:
            activeTaskMeta?.title?.trim() ||
            activeTaskTitle?.trim() ||
            intl.formatMessage({ id: "taskList.untitled" }),
        },
      ),
      confirmLabel: intl.formatMessage({ id: "taskList.archive" }),
    });
    if (!confirmed) return;

    handleCancelRenameTask();
    void services.nibiTaskService
      .archiveTask({
        taskId: resolvedTaskActionTaskId,
        workspacePath: workspaceAbsPath,
        ...(workspaceIdentity ? { workspaceIdentity } : {}),
      })
      .then((meta) => {
        removeTaskState(workspaceAbsPath, resolvedTaskActionTaskId, workspaceIdentity);
        applyTaskQueryCacheMutation({
          previousTask: buildHeaderTaskSnapshot(meta),
          nextTask: meta,
          previousState: { pinned: isPinned, archived: false },
          nextState: { pinned: false, archived: true },
        });
      });
  };

  const handleTogglePinTask = () => {
    if (!resolvedTaskActionTaskId) return;
    const optimisticTask = activeTaskMeta ?? null;
    if (optimisticTask) {
      applyTaskQueryCacheMutation({
        previousTask: optimisticTask,
        nextTask: optimisticTask,
        previousState: { pinned: isPinned, archived: false },
        nextState: { pinned: !isPinned, archived: false },
      });
    }
    void services.nibiTaskService
      .setTaskPinned({
        taskId: resolvedTaskActionTaskId,
        workspacePath: workspaceAbsPath,
        pinned: !isPinned,
        ...(workspaceIdentity ? { workspaceIdentity } : {}),
      })
      .then((meta) => {
        removeOptimisticTaskListItem(workspaceAbsPath, resolvedTaskActionTaskId, workspaceIdentity);
        applyTaskQueryCacheMutation({
          previousTask: buildHeaderTaskSnapshot(meta),
          nextTask: meta,
          previousState: { pinned: !isPinned, archived: false },
          nextState: { pinned: !isPinned, archived: false },
        });
      })
      .catch(() => {
        if (optimisticTask) {
          applyTaskQueryCacheMutation({
            previousTask: optimisticTask,
            nextTask: optimisticTask,
            previousState: { pinned: !isPinned, archived: false },
            nextState: { pinned: isPinned, archived: false },
          });
        }
        toast(intl.formatMessage({ id: "taskList.pinFailed" }));
      });
  };

  const handleMarkTaskAsUnread = () => {
    if (!resolvedTaskActionTaskId) return;
    void services.nibiTaskService
      .setTaskUnread({
        taskId: resolvedTaskActionTaskId,
        workspacePath: workspaceAbsPath,
        unread: true,
        ...(workspaceIdentity ? { workspaceIdentity } : {}),
      })
      .then((meta) => {
        setTaskUnreadIndicator(workspaceAbsPath, resolvedTaskActionTaskId, true, workspaceIdentity);
        upsertOptimisticTaskListItem(workspaceAbsPath, meta, workspaceIdentity);
        applyTaskQueryCacheMutation({
          previousTask: buildHeaderTaskSnapshot(meta),
          nextTask: meta,
          previousState: { pinned: isPinned, archived: false },
          nextState: { pinned: isPinned, archived: false },
        });
      });
  };

  return {
    renamingTaskId,
    renameDraft,
    setRenameDraft,
    renameInputRef,
    handleOpenTaskFeedback,
    handleStartRenameTask,
    handleCancelRenameTask,
    handleSubmitRenameTask,
    handleArchiveTask,
    handleTogglePinTask,
    handleMarkTaskAsUnread,
  };
}
