// Header 标题区主体（状态控制器与任务菜单已拆至 WorkspaceHeaderSections/* 子模块，避免菜单链路回归并保持单文件简洁）。
import { Folder, GitBranch, LoaderIcon } from "lucide-react";
import { remoteHostIdFromWorkspaceIdentity } from "@nibi/shared";
import { TID_WORKSPACE_PATH, TID_WORKSPACE_TITLE } from "@nibi/shared/test-ids";
import { ControlHintTooltip } from "@/ControlHintTooltip.js";
import { TaskRenameDialog } from "@/TaskRenameDialog.js";
import {
  WorkspaceContextPath,
  WorkspaceHeaderActionSection,
  WorkspaceHeaderTaskMenu,
  WorkspaceLastActivity,
  useWorkspaceHeaderTitleController,
  type WorkspaceHeaderActionSectionProps,
  type WorkspaceHeaderState,
  type WorkspaceHeaderTitleSectionProps,
} from "@/WorkspaceHeaderSections/index.js";
import { cn } from "@/components/lib/utils.js";
import { Button } from "@/components/ui/button.js";
import { useOptionalProjectDirectory } from "@/project-sidebar/index.js";
import { RemoteConnectionStateIcon } from "@/remote-connection/RemoteConnectionStateIcon.js";

export type {
  WorkspaceHeaderActionSectionProps,
  WorkspaceHeaderState,
  WorkspaceHeaderTitleSectionProps,
};
export { WorkspaceHeaderActionSection };

export function WorkspaceHeaderTitleSection({
  variant,
  readOnlyReason,
  workspaceAbsPath,
  remoteSessionId,
  workspaceIdentity,
  remoteTarget,
  projectName,
  activeTaskTitle,
  activeTaskChangeSummary: _activeTaskChangeSummary,
  activeTaskId,
  activeTraceId: _activeTraceId,
  activeSessionId,
  activeTaskProvider,
  resolvedActiveTaskMeta,
  gitSummary,
  gitDirtyFileCount: _gitDirtyFileCount,
  sessionLogPath: _sessionLogPath,
  nativeSessionLogProvider: _nativeSessionLogProvider,
  nativeSessionLogPath: _nativeSessionLogPath,
  nativeSessionLogExists: _nativeSessionLogExists,
  nativeSessionLogLoading: _nativeSessionLogLoading,
  providerWorkspaceConfigPath: _providerWorkspaceConfigPath,
  providerWorkspaceConfigExists: _providerWorkspaceConfigExists,
  providerWorkspaceConfigLoading: _providerWorkspaceConfigLoading,
  reloadSessionPending,
  workspaceHeaderState,
  onRefreshGit: _onRefreshGit,
  isMacDesktop: _isMacDesktop,
  isMacFullscreen: _isMacFullscreen,
  isWindowsDesktop: _isWindowsDesktop,
  isWebRemoteControl = false,
  selectedEditor: _selectedEditor,
  simplifyForNarrowRemote = false,
  compact = false,
  folioBar = false,
}: WorkspaceHeaderTitleSectionProps) {
  // 远控没有 Source 管理服务，设备名称复用窗口目录；由外部读取 project-sidebar，避免子模块反向依赖产生环。
  const projectDirectory = useOptionalProjectDirectory();
  const hostId = remoteHostIdFromWorkspaceIdentity(workspaceIdentity ?? "");
  const directoryTarget = projectDirectory?.directory.hosts.find(
    (host) => host.id === hostId,
  )?.target;

  const controller = useWorkspaceHeaderTitleController({
    variant,
    workspaceAbsPath,
    remoteSessionId,
    workspaceIdentity,
    remoteTarget,
    directoryTarget: directoryTarget ?? undefined,
    projectName,
    activeTaskTitle,
    activeTaskId,
    activeSessionId,
    activeTaskProvider,
    resolvedActiveTaskMeta,
    gitSummary,
    reloadSessionPending,
    workspaceHeaderState,
    isWebRemoteControl,
  });

  const { intl } = controller;

  return (
    <div
      className={cn(
        // 标题区必须按内容占宽，不能 flex-1 铺满整条 header；父级 header 是 drag 区域。
        "flex min-w-0 items-center overflow-hidden [app-region:no-drag]",
        folioBar ? "h-7 gap-1.5 rounded-lg px-1.5 transition-colors hover:bg-hover/60" : "gap-2",
        simplifyForNarrowRemote && "max-md:gap-1",
      )}
    >
      <TaskRenameDialog
        open={!controller.isDraftNewTask && controller.renamingTaskId !== null}
        value={controller.renameDraft}
        inputRef={controller.renameInputRef}
        intl={intl}
        onOpenChange={(open) => {
          if (!open) {
            controller.handleCancelRenameTask();
          }
        }}
        onChange={controller.setRenameDraft}
        onCancel={controller.handleCancelRenameTask}
        onConfirm={() => {
          void controller.handleSubmitRenameTask();
        }}
      />
      {!controller.isDraftNewTask || controller.isRemoteWorkspace ? (
        <ControlHintTooltip
          open={controller.workspaceContextOpen}
          onOpenChange={controller.setWorkspaceContextOpen}
          side="bottom"
          align="start"
          className="w-72 items-start border-popover-border bg-popover p-3 text-popover-foreground shadow-[var(--nibi-shadow-popover)] [&>span:first-child]:min-w-0 [&>span:first-child]:flex-1 [&>span:first-child]:text-ui-base [&>span:first-child]:text-popover-foreground"
          title={
            <span
              data-workspace-header-context-info=""
              className="flex w-full min-w-0 flex-col gap-3 text-left"
            >
              <span className="flex min-w-0 items-start gap-2">
                {controller.isRemoteWorkspace ? (
                  <RemoteConnectionStateIcon presentation={controller.presentation} project />
                ) : (
                  <Folder className="size-4 shrink-0" />
                )}
                <span className="flex min-w-0 flex-1 flex-col gap-1">
                  <span className="min-w-0 break-words [overflow-wrap:anywhere]">
                    {controller.workspaceContextLabel}
                  </span>
                  {controller.isRemoteWorkspace ? (
                    <span className="inline-flex w-fit min-w-0 max-w-full items-center gap-1 rounded-full bg-surface py-px pl-1.5 pr-2 text-ui-sm font-normal text-foreground-subtle">
                      <span
                        className={cn(
                          "size-1.5 shrink-0 rounded-full",
                          controller.presentation.dot,
                        )}
                      />
                      <span className="truncate">{controller.remoteDeviceName}</span>
                      {controller.presentation.status !== "online" ? (
                        <span>{controller.remoteStatusLabel}</span>
                      ) : null}
                    </span>
                  ) : null}
                  {controller.workspaceContextOpen && controller.isRemoteWorkspace ? (
                    <span
                      data-workspace-context-path=""
                      className="break-all font-mono text-ui-sm text-foreground-subtle"
                    >
                      {workspaceAbsPath}
                    </span>
                  ) : controller.workspaceContextOpen ? (
                    <WorkspaceContextPath
                      workspacePath={workspaceAbsPath}
                      workspaceIdentity={workspaceIdentity}
                      remoteSessionId={remoteSessionId}
                    />
                  ) : null}
                </span>
              </span>
              {controller.workspaceContextOpen ? (
                <WorkspaceLastActivity
                  task={
                    controller.activeTaskMeta?.taskId === activeTaskId
                      ? controller.activeTaskMeta
                      : null
                  }
                />
              ) : null}
              {controller.workspaceBranchLabel ? (
                <span className="flex min-w-0 items-center gap-2 border-t border-border/50 pt-3 font-normal">
                  <GitBranch className="size-4 shrink-0" />
                  <span className="min-w-0 break-words [overflow-wrap:anywhere]">
                    {controller.workspaceBranchLabel}
                  </span>
                </span>
              ) : null}
            </span>
          }
        >
          <Button
            type="button"
            variant="ghost"
            size={controller.isRemoteWorkspace ? "sm" : compact || folioBar ? "icon-sm" : "icon-md"}
            className={
              controller.isRemoteWorkspace
                ? "min-w-0 max-w-40 gap-1.5 px-1.5 text-foreground-subtle"
                : undefined
            }
            data-testid={TID_WORKSPACE_PATH}
            // 上下文信息改为 tooltip 承载后，用数据属性暴露绝对路径供 e2e 定位。
            data-workspace-abs-path={workspaceAbsPath}
            aria-description={
              controller.isRemoteWorkspace ? controller.remoteStatusLabel : undefined
            }
            aria-label={[controller.workspaceContextLabel, controller.workspaceBranchLabel]
              .filter(Boolean)
              .join(" · ")}
            onClick={() => controller.setWorkspaceContextOpen(true)}
          >
            {controller.isRemoteWorkspace ? (
              <>
                <RemoteConnectionStateIcon presentation={controller.presentation} project />
                <span data-workspace-device-name="" className="min-w-0 truncate text-ui-sm">
                  {controller.remoteDeviceName}
                </span>
              </>
            ) : (
              <Folder className={cn("text-foreground-subtle", folioBar ? "size-3.5" : "size-4")} />
            )}
          </Button>
        </ControlHintTooltip>
      ) : null}
      {!controller.isDraftNewTask ? (
        <h1
          data-testid={TID_WORKSPACE_TITLE}
          className={cn(
            "flex min-w-12 max-w-100 shrink items-center gap-2 truncate @max-[660px]/workspace-header:max-w-[48cqw] @max-[560px]/workspace-header:max-w-[40cqw] @max-[420px]/workspace-header:max-w-[26cqw] @max-[340px]/workspace-header:min-w-0",
            simplifyForNarrowRemote && "max-md:max-w-[42cqw]",
            folioBar
              ? "font-display text-[14.5px] font-semibold leading-[1.45] tracking-[-0.005em] text-foreground translate-y-[0.5px]"
              : cn("font-semibold text-foreground", compact ? "text-[0.92rem]" : "text-ui-base"),
          )}
          title={activeTaskTitle}
        >
          <span className="min-w-0 truncate">{activeTaskTitle}</span>
        </h1>
      ) : null}
      <div className="flex min-w-0 shrink-0 items-center gap-1">
        {!controller.isDraftNewTask ? (
          <WorkspaceHeaderTaskMenu
            intl={intl}
            open={controller.taskMenuOpen}
            onOpenChange={controller.setTaskMenuOpen}
            compact={compact}
            folioBar={folioBar}
            showDataSyncEntry={controller.showDataSyncEntry}
            remoteTarget={remoteTarget}
            isPinned={controller.isPinned}
            fileManagerLabel={controller.fileManagerLabel}
            taskSessionFile={controller.taskSessionFile}
            activeSessionId={activeSessionId}
            taskNativeSessionLogFile={controller.taskNativeSessionLogFile}
            providerConfigFile={controller.providerConfigFile}
            disableTaskTargetActions={controller.disableTaskTargetActions}
            taskMenuMembershipLoading={controller.taskMenuMembershipLoading}
            readOnlyReason={readOnlyReason}
            simplifyForNarrowRemote={simplifyForNarrowRemote}
            workspaceAbsPath={workspaceAbsPath}
            workspaceIdentity={workspaceIdentity}
            resolvedTaskActionTaskId={controller.resolvedTaskActionTaskId}
            activeTaskMeta={controller.activeTaskMeta}
            restartPending={controller.taskRestart.pending}
            onRestartTask={() => {
              void controller.taskRestart.restart();
            }}
            onTogglePinTask={controller.handleTogglePinTask}
            onStartRenameTask={controller.handleStartRenameTask}
            onArchiveTask={() => {
              void controller.handleArchiveTask();
            }}
            onMarkTaskAsUnread={controller.handleMarkTaskAsUnread}
            onOpenTaskFeedback={() => {
              void controller.handleOpenTaskFeedback();
            }}
            onOpenTaskPathInFileManager={() => {
              void controller.handleOpenTaskPathInFileManager();
            }}
            onCopyText={(label, value) => {
              void controller.handleCopyText(label, value);
            }}
            onOpenProviderConfig={() => {
              void controller.handleOpenProviderConfig();
            }}
          />
        ) : null}
        {!controller.isDraftNewTask && controller.workspaceActionLoading ? (
          <ControlHintTooltip
            title={controller.workspaceActionLoadingTitle}
            side="bottom"
            align="start"
            className="max-w-84 items-start px-2 py-1.5"
          >
            <span
              role="img"
              aria-label={controller.workspaceActionLoadingTitle}
              className={cn(
                "inline-flex items-center justify-center rounded-full text-foreground-subtle",
                compact ? "size-6" : "size-7",
              )}
            >
              <LoaderIcon className={cn("animate-spin", compact ? "size-3.5" : "size-4")} />
            </span>
          </ControlHintTooltip>
        ) : null}
      </div>
    </div>
  );
}
