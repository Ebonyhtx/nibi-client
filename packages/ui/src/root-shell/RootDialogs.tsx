import { lazy, Suspense, type ReactNode } from "react";
import { RefreshCw } from "lucide-react";
import type { DeviceAdditionResult, RemoteConnectionOpenPreference } from "@/app-shell/types.js";
import { Button } from "@/components/ui/button.js";
import { DirectoryBrowser } from "@/DirectoryBrowser.js";
import { ScopedErrorBoundary } from "@/ErrorBoundary.js";
import type { ModelSelectionState } from "@/hooks/useModelSelectionView.js";
import type { IntlInstance } from "@/i18n/IntlProvider.js";
import { setPendingSettingsSectionIntent } from "@/lib/settingsNavigation.js";
import { logger } from "@/logger.js";
import { useTabStoreApi } from "@/store/TabStoreProvider.js";
import type { IServiceAccessor } from "@nibi/services";
import type { RemoteTarget, RemoteWorkspaceSessionEntry } from "@nibi/shared";
import type { RemoteProjectSelectionState } from "./useRootRemoteConnectionController.js";

const SSHDialog = lazy(() =>
  import("@/SSHDialog.js").then((module) => ({ default: module.SSHDialog })),
);

export function RootModelSelectionErrorBanner({
  intl,
  state,
  onReload,
}: {
  intl: IntlInstance;
  state: ModelSelectionState;
  onReload: () => void;
}) {
  if (state.status !== "error") {
    return null;
  }
  return (
    <div className="fixed right-4 bottom-4 z-50 flex max-w-sm items-center gap-3 rounded-xl border border-destructive/35 bg-popover/96 px-3.5 py-2.5 text-ui-base text-foreground shadow-[var(--nibi-shadow-popover)] supports-[backdrop-filter]:backdrop-blur-md">
      <span className="min-w-0 flex-1">
        {intl.formatMessage({ id: "root.modelSelection.loadFailed" })}
      </span>
      <Button type="button" variant="ghost" size="sm" onClick={onReload}>
        <RefreshCw className="size-3.5" aria-hidden="true" />
        {intl.formatMessage({ id: "common.retry" })}
      </Button>
    </div>
  );
}

export function RootRemoteConnectionDialogHost({
  allowRemoteWorkspace,
  remoteProjectSelection,
  remoteProjectPickerNode,
  remoteConnectionDialogOpen,
  remoteConnectionInProgress,
  remoteConnectionOpenPreference,
  remoteConnectionOpenIntentId,
  localWorkspacePathForRemoteConnection,
  isWindowsDesktop,
  remoteWorkspaceSessions,
  finishDeviceAddition,
  onConnect,
  onSelectProject,
  onCancelSession,
  onOpenChange,
  onProjectIntentCleared,
  onFlowActiveChange,
  onFlowRequestIdChange,
  onFlowTargetChange,
}: {
  allowRemoteWorkspace: boolean;
  remoteProjectSelection: RemoteProjectSelectionState | null;
  remoteProjectPickerNode: ReactNode;
  remoteConnectionDialogOpen: boolean;
  remoteConnectionInProgress: boolean;
  remoteConnectionOpenPreference: RemoteConnectionOpenPreference | null;
  remoteConnectionOpenIntentId: number;
  localWorkspacePathForRemoteConnection?: string;
  isWindowsDesktop?: boolean;
  remoteWorkspaceSessions: RemoteWorkspaceSessionEntry[];
  finishDeviceAddition: (
    result: DeviceAdditionResult,
    background?: boolean,
    canDeliver?: () => boolean,
  ) => Promise<boolean>;
  onConnect: (
    target: RemoteTarget,
    requestId?: string,
    context?: { confirmSourceServerInstall?: boolean },
  ) => Promise<string>;
  onSelectProject: (sessionId: string, path: string, localWorkspacePath?: string) => Promise<void>;
  onCancelSession: (sessionId: string) => Promise<void>;
  onOpenChange: (open: boolean) => void;
  onProjectIntentCleared: () => void;
  onFlowActiveChange: (active: boolean) => void;
  onFlowRequestIdChange: (requestId: string | null) => void;
  onFlowTargetChange: (target: RemoteTarget | null) => void;
}) {
  const tabStoreApi = useTabStoreApi();
  if (!allowRemoteWorkspace) {
    return null;
  }
  return (
    <>
      {remoteProjectPickerNode}
      {remoteConnectionDialogOpen || remoteConnectionInProgress ? (
        <Suspense fallback={null}>
          <SSHDialog
            completion={remoteConnectionOpenPreference?.completion}
            onCancelled={(background) => {
              void finishDeviceAddition(
                { kind: "cancelled", ...(background ? { background: true } : {}) },
                background,
              ).catch((error) => logger.warn("[Root] device addition cancellation failed", error));
            }}
            onDeviceConnected={async (sourceServerId, canDeliver) => {
              if (
                await finishDeviceAddition({ kind: "connected", sourceServerId }, false, canDeliver)
              ) {
                return;
              }
              if (canDeliver?.() === false) return;
              setPendingSettingsSectionIntent("remoteDevices", { sourceServerId });
              tabStoreApi.getState().openSettingsTab();
            }}
            onConnect={onConnect}
            onSelectProject={onSelectProject}
            onCancelSession={onCancelSession}
            localWorkspacePath={localWorkspacePathForRemoteConnection}
            isWindowsDesktop={isWindowsDesktop}
            remoteWorkspaceSessions={remoteWorkspaceSessions}
            open={remoteConnectionDialogOpen && !remoteProjectSelection}
            onOpenChange={onOpenChange}
            onProjectIntentCleared={onProjectIntentCleared}
            onFlowActiveChange={onFlowActiveChange}
            onFlowRequestIdChange={onFlowRequestIdChange}
            onFlowTargetChange={onFlowTargetChange}
            openIntentId={remoteConnectionOpenIntentId}
            initialFailure={remoteConnectionOpenPreference?.initialFailure}
            preferredKind={remoteConnectionOpenPreference?.preferredKind}
            preferredWslDistro={remoteConnectionOpenPreference?.preferredWslDistro}
            preferredSourceServerId={remoteConnectionOpenPreference?.preferredSourceServerId}
            preferredProfileId={remoteConnectionOpenPreference?.preferredProfileId}
            preferredDirectoryPath={remoteConnectionOpenPreference?.preferredDirectoryPath}
            preferredTarget={remoteConnectionOpenPreference?.preferredTarget}
            hideTriggerWhenClosed
          />
        </Suspense>
      ) : null}
    </>
  );
}

export function RootDirectoryBrowserDialog({
  open,
  services,
  onClose,
  onSelectProject,
}: {
  open: boolean;
  services: IServiceAccessor;
  onClose: () => void;
  onSelectProject: (path: string) => Promise<void>;
}) {
  if (!open) {
    return null;
  }
  return (
    <ScopedErrorBoundary
      scope="directory-browser"
      resetKeys={["directory-browser"]}
      variant="silent"
    >
      <DirectoryBrowser
        services={services}
        onCancel={onClose}
        onSelect={(path) => {
          onClose();
          void onSelectProject(path);
        }}
      />
    </ScopedErrorBoundary>
  );
}
