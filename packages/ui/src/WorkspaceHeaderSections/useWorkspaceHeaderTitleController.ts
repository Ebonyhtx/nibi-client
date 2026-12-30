import { useMemo, useState } from "react";
import {
  parseRemoteWorkspaceIdentity,
  type GitRepositorySummary,
  type NibiProvider,
  type NibiTaskMeta,
  type RemoteTarget,
} from "@nibi/shared";
import { resolveGitBranchTriggerLabel } from "@/git-branch-switcher/display.js";
import { useGlobalTaskList } from "@/hooks/useGlobalTaskList.js";
import { useRemoteProjectPresentationFacts } from "@/hooks/RemoteProjectPresentationContext.js";
import { useSourceServerDisplayNames } from "@/hooks/useSourceServerDisplayNames.js";
import { useRemoteDevicePresentationInput } from "@/hooks/useSourceServerStatuses.js";
import { useBaseWorkspaceServices, useWorkspaceServices } from "@/hooks/useWorkspaceServices.js";
import { useSessionRuntimeRestart } from "@/app-shell/useWorkspaceSessionReload.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { shouldShowDataSyncEntry } from "@/lib/dataSyncEntry.js";
import {
  formatRemoteDeviceName,
  resolveRemoteConnectionPresentation,
} from "@/lib/remoteConnectionPresentation.js";
import {
  formatRemoteWorkspaceDisplayLabel,
  formatRemoteWorkspaceHeaderHostLabel,
} from "@/lib/remoteWorkspaceHistory.js";
import { resolveWorkspaceHeaderProvider } from "@/lib/workspaceHeaderProvider.js";
import { resolveWorkspaceRemoteSessionId } from "@/lib/workspaceServiceResolver.js";
import { useRemoteWorkspaceSessionStore } from "@/store/remoteWorkspaceSessionStore.js";
import { useTaskListItemContextActions } from "@/useTaskListItemContextActions.js";
import type { WorkspaceHeaderState, WorkspaceHeaderVariant } from "./shared.js";
import { useWorkspaceHeaderTaskActions } from "./useWorkspaceHeaderTaskActions.js";

export interface UseWorkspaceHeaderTitleControllerParams {
  variant?: WorkspaceHeaderVariant;
  workspaceAbsPath: string;
  remoteSessionId?: string;
  workspaceIdentity?: string;
  remoteTarget?: RemoteTarget;
  directoryTarget?: RemoteTarget;
  projectName: string;
  activeTaskTitle: string;
  activeTaskId: string | null;
  activeSessionId: string | null;
  activeTaskProvider: NibiProvider | null;
  resolvedActiveTaskMeta?: NibiTaskMeta | null;
  gitSummary: GitRepositorySummary;
  reloadSessionPending?: boolean;
  workspaceHeaderState: WorkspaceHeaderState;
  isWebRemoteControl?: boolean;
}

export function useWorkspaceHeaderTitleController({
  variant,
  workspaceAbsPath,
  remoteSessionId,
  workspaceIdentity,
  remoteTarget,
  directoryTarget,
  projectName,
  activeTaskTitle,
  activeTaskId,
  activeSessionId,
  activeTaskProvider,
  resolvedActiveTaskMeta,
  gitSummary,
  reloadSessionPending,
  workspaceHeaderState,
  isWebRemoteControl = false,
}: UseWorkspaceHeaderTitleControllerParams) {
  const { intl } = useNibiIntl();
  const [taskMenuOpen, setTaskMenuOpen] = useState(false);
  const [workspaceContextOpen, setWorkspaceContextOpen] = useState(false);

  const headerWorkspaceTabs = useMemo(
    () => [
      {
        id: `header-${workspaceIdentity?.trim() || workspaceAbsPath}`,
        kind: "workspace" as const,
        workspacePath: workspaceAbsPath,
        label: projectName,
        remoteSessionId,
        workspaceIdentity,
      },
    ],
    [projectName, remoteSessionId, workspaceAbsPath, workspaceIdentity],
  );
  const headerPinnedTaskList = useGlobalTaskList({
    kind: "pinned",
    // Header 常驻渲染，只有打开更多菜单时才需要 pinned 成员状态，减少首屏 listTaskList 查询。
    workspaceTabs: taskMenuOpen && activeTaskId ? headerWorkspaceTabs : [],
    sortBy: "updated",
    searchQuery: "",
    expanded: true,
    collapsedLimit: 20,
  });
  const pinnedTasks = headerPinnedTaskList.items;
  const activeTaskMeta = resolvedActiveTaskMeta ?? null;
  const isPinned = Boolean(
    activeTaskId && pinnedTasks.some((task) => task.taskId === activeTaskId),
  );
  const resolvedTaskActionTaskId = activeTaskMeta?.taskId ?? activeTaskId;
  // 新建任务在第一次写入数据库前没有稳定 taskId；只禁用依赖已落库 task 的动作。
  const disableTaskTargetActions = !resolvedTaskActionTaskId;
  const taskMenuMembershipLoading =
    taskMenuOpen && Boolean(resolvedTaskActionTaskId) && headerPinnedTaskList.loading;
  const workspaceHeaderProvider = resolveWorkspaceHeaderProvider(
    activeTaskProvider,
    workspaceHeaderState.selectedProvider,
  );
  const menuTaskProvider = activeTaskProvider ?? workspaceHeaderProvider;
  const contextActions = useTaskListItemContextActions({
    workspacePath: workspaceAbsPath,
    remoteSessionId,
    workspaceIdentity,
    taskId: activeTaskId ?? "",
    // 任务日志查询与 Header 当前展示态使用同一个 provider。
    provider: menuTaskProvider,
    intl,
  });

  const remoteWorkspaceHostLabel = remoteTarget
    ? formatRemoteWorkspaceHeaderHostLabel(remoteTarget)
    : null;
  const sourceServerDisplayNames = useSourceServerDisplayNames();
  const sourceServerId = parseRemoteWorkspaceIdentity(workspaceIdentity ?? "")?.sourceServerId;
  const sourceServerDisplayName = sourceServerId
    ? sourceServerDisplayNames.get(sourceServerId)?.trim()
    : undefined;
  const deviceInput = useRemoteDevicePresentationInput(sourceServerId);
  // 远控 tab 只携带身份，bridge 已在身份索引登记；直接读 tab sessionId 会误报断线。
  const attached = useRemoteWorkspaceSessionStore((state) => {
    const sessionId = resolveWorkspaceRemoteSessionId(
      { workspacePath: workspaceAbsPath, workspaceIdentity, remoteSessionId, remoteTarget },
      state,
    );
    return Boolean(sessionId && state.sessionsById[sessionId]?.services);
  });
  const projectFacts = useRemoteProjectPresentationFacts(
    workspaceIdentity?.trim() || workspaceAbsPath,
  );
  const presentation = resolveRemoteConnectionPresentation({
    ...deviceInput,
    attached,
    ...projectFacts,
  });
  const remoteStatusLabel = presentation.recovery
    ? intl.formatMessage({ id: presentation.recovery.messageId }, presentation.recovery.values)
    : intl.formatMessage({ id: presentation.shortMessageId });
  const workspaceContextLabel = formatRemoteWorkspaceDisplayLabel(projectName, remoteTarget);
  const remoteDeviceName =
    formatRemoteDeviceName(remoteTarget ?? directoryTarget ?? undefined, sourceServerDisplayName) ??
    intl.formatMessage({ id: "workspaceSidebar.remoteProject" });
  const workspaceBranchLabel = gitSummary.isRepository
    ? resolveGitBranchTriggerLabel({
        headRefType: gitSummary.headRefType,
        currentBranchName: gitSummary.branchName,
        detachedLabel: intl.formatMessage({ id: "git.head.detached" }),
        fallbackLabel: intl.formatMessage({ id: "git.branchSwitcher.label" }),
      })
    : null;
  const isRemoteWorkspace = Boolean(
    remoteWorkspaceHostLabel || workspaceIdentity?.trim() || remoteSessionId,
  );
  const baseServices = useBaseWorkspaceServices();
  const showDataSyncEntry = shouldShowDataSyncEntry({
    remoteSessionId,
    remoteTarget,
    clientMode: isWebRemoteControl ? "web-remote-replayable" : "desktop-continuous",
    hasLocalSourceService: Boolean(
      baseServices.skillSyncService &&
      baseServices.mcpSyncService &&
      baseServices.pluginSyncService,
    ),
  });
  const workspaceActionLoading = reloadSessionPending;
  const workspaceActionLoadingTitle = intl.formatMessage({
    id: "appHeader.workspaceSessionActionLoading",
  });
  const services = useWorkspaceServices(workspaceAbsPath, remoteSessionId, workspaceIdentity);
  const taskRestart = useSessionRuntimeRestart(
    workspaceAbsPath,
    activeSessionId,
    remoteSessionId,
    workspaceIdentity,
  );
  // 新任务草稿还没有稳定 task 作用域，隐藏上下文入口；已有 task 将工作区与分支收进名称前的图标提示。
  const isDraftNewTask = variant ? variant === "draft" : activeTaskId === null;
  const taskActions = useWorkspaceHeaderTaskActions({
    intl,
    services,
    workspaceAbsPath,
    workspaceIdentity,
    activeTaskTitle,
    activeTaskMeta,
    resolvedTaskActionTaskId,
    isPinned,
    taskSessionFilePath: contextActions.taskSessionFile.path,
    taskNativeSessionLogFilePath: contextActions.taskNativeSessionLogFile.path,
  });

  return {
    intl,
    taskRestart,
    taskMenuOpen,
    setTaskMenuOpen,
    workspaceContextOpen,
    setWorkspaceContextOpen,
    activeTaskMeta,
    isPinned,
    resolvedTaskActionTaskId,
    disableTaskTargetActions,
    taskMenuMembershipLoading,
    ...contextActions,
    presentation,
    remoteStatusLabel,
    workspaceContextLabel,
    remoteDeviceName,
    workspaceBranchLabel,
    isRemoteWorkspace,
    showDataSyncEntry,
    workspaceActionLoading,
    workspaceActionLoadingTitle,
    isDraftNewTask,
    ...taskActions,
  };
}
