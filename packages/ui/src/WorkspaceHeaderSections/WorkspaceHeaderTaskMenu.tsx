import { Ellipsis } from "lucide-react";
import type { NibiTaskMeta, RemoteTarget } from "@nibi/shared";
import { TID_WORKSPACE_MORE_BUTTON } from "@nibi/shared/test-ids";
import { TaskActionMenuContent } from "@/TaskActionMenuContent.js";
import { Button } from "@/components/ui/button.js";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu.js";
import type { useNibiIntl } from "@/i18n/IntlProvider.js";
import { DataSyncEntryMenuItems } from "@/settings/DataSyncEntry.js";
import { useModelTrajectoryStore } from "@/store/modelTrajectoryStore.js";

interface WorkspaceTaskMenuFileEntry {
  loading: boolean;
  path: string | null;
  exists: boolean;
}

export interface WorkspaceHeaderTaskMenuProps {
  intl: ReturnType<typeof useNibiIntl>["intl"];
  open: boolean;
  onOpenChange: (open: boolean) => void;
  compact: boolean;
  folioBar: boolean;
  showDataSyncEntry: boolean;
  remoteTarget?: RemoteTarget;
  isPinned: boolean;
  fileManagerLabel: string;
  taskSessionFile: WorkspaceTaskMenuFileEntry;
  activeSessionId: string | null;
  taskNativeSessionLogFile: WorkspaceTaskMenuFileEntry;
  providerConfigFile: WorkspaceTaskMenuFileEntry;
  disableTaskTargetActions: boolean;
  taskMenuMembershipLoading: boolean;
  readOnlyReason?: string;
  simplifyForNarrowRemote: boolean;
  workspaceAbsPath: string;
  workspaceIdentity?: string;
  resolvedTaskActionTaskId: string | null;
  activeTaskMeta: NibiTaskMeta | null;
  restartPending: boolean;
  onRestartTask: () => void;
  onTogglePinTask: () => void;
  onStartRenameTask: () => void;
  onArchiveTask: () => void;
  onMarkTaskAsUnread: () => void;
  onOpenTaskFeedback: () => void;
  onOpenTaskPathInFileManager: () => void;
  onCopyText: (label: string, value: string | null) => void;
  onOpenProviderConfig: () => void;
}

export function WorkspaceHeaderTaskMenu({
  intl,
  open,
  onOpenChange,
  compact,
  folioBar,
  showDataSyncEntry,
  remoteTarget,
  isPinned,
  fileManagerLabel,
  taskSessionFile,
  activeSessionId,
  taskNativeSessionLogFile,
  providerConfigFile,
  disableTaskTargetActions,
  taskMenuMembershipLoading,
  readOnlyReason,
  simplifyForNarrowRemote,
  workspaceAbsPath,
  workspaceIdentity,
  resolvedTaskActionTaskId,
  activeTaskMeta,
  restartPending,
  onRestartTask,
  onTogglePinTask,
  onStartRenameTask,
  onArchiveTask,
  onMarkTaskAsUnread,
  onOpenTaskFeedback,
  onOpenTaskPathInFileManager,
  onCopyText,
  onOpenProviderConfig,
}: WorkspaceHeaderTaskMenuProps) {
  return (
    <DropdownMenu open={open} onOpenChange={onOpenChange}>
      <DropdownMenuTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          size={compact || folioBar ? "icon-sm" : "icon-md"}
          data-testid={TID_WORKSPACE_MORE_BUTTON}
          aria-label={intl.formatMessage({ id: "common.more" })}
        >
          <Ellipsis className={folioBar ? "size-3.5" : "size-4"} />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-48">
        {showDataSyncEntry && remoteTarget ? (
          <>
            <DataSyncEntryMenuItems />
            <DropdownMenuSeparator />
          </>
        ) : null}
        <TaskActionMenuContent
          intl={intl}
          isPinned={isPinned}
          fileManagerLabel={fileManagerLabel}
          taskSessionFile={taskSessionFile}
          activeSessionId={activeSessionId}
          taskNativeSessionLogFile={taskNativeSessionLogFile}
          providerConfigFile={providerConfigFile}
          disableTaskTargetActions={disableTaskTargetActions || taskMenuMembershipLoading}
          disableTaskActions={Boolean(readOnlyReason)}
          disabledReason={readOnlyReason}
          disablePinTaskAction={taskMenuMembershipLoading}
          hideMobileUnsupportedActions={simplifyForNarrowRemote}
          Item={DropdownMenuItem}
          Separator={DropdownMenuSeparator}
          onRestartTask={activeSessionId && !readOnlyReason ? onRestartTask : undefined}
          restartPending={restartPending}
          onTogglePinTask={onTogglePinTask}
          onStartRenameTask={onStartRenameTask}
          onArchiveTask={onArchiveTask}
          onMarkTaskAsUnread={onMarkTaskAsUnread}
          onOpenTaskFeedback={onOpenTaskFeedback}
          onOpenTaskPathInFileManager={onOpenTaskPathInFileManager}
          onCopyWorkspacePath={() => {
            onCopyText(intl.formatMessage({ id: "appHeader.copyPath" }), workspaceAbsPath);
          }}
          onCopyTaskPath={() => {
            onCopyText(intl.formatMessage({ id: "appHeader.copyTaskPath" }), taskSessionFile.path);
          }}
          onCopyTaskLogPath={() => {
            onCopyText(
              intl.formatMessage({ id: "appHeader.copyLogPath" }),
              taskNativeSessionLogFile.path,
            );
          }}
          onCopySessionId={() => {
            onCopyText(intl.formatMessage({ id: "appHeader.copySessionId" }), activeSessionId);
          }}
          onViewModelTrajectory={
            resolvedTaskActionTaskId
              ? () => {
                  useModelTrajectoryStore.getState().requestOpen({
                    taskId: resolvedTaskActionTaskId,
                    workspaceKey: workspaceIdentity?.trim() || workspaceAbsPath,
                    title: activeTaskMeta?.title ?? null,
                  });
                }
              : undefined
          }
          onOpenProviderConfig={onOpenProviderConfig}
        />
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
