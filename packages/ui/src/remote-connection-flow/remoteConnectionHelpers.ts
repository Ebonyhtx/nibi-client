import {
  DEFAULT_REMOTE_ASSET_INSTALL_MODE,
  NIBI_VERSION,
  resolveWorkspaceKey,
  type ConnectionProfile,
  type RemoteTarget,
} from "@nibi/shared";
import type { RemoteConnectionOpenPreference } from "@/app-shell/types.js";
import type { useConfirmDialog } from "@/hooks/useConfirmDialog.js";
import type { useRemoteConnectionForm } from "@/hooks/useRemoteConnectionForm.js";
import type { useRemoteConnectionLogs } from "@/hooks/useRemoteConnectionLogs.js";
import type { useSourceServerManagementSnapshot } from "@/hooks/useSourceServerManagementSnapshot.js";
import type { useSourceServerOperationLogs } from "@/hooks/useSourceServerOperationLogs.js";
import type { useNibiIntl } from "@/i18n/IntlProvider.js";
import type { RemoteWizardStep } from "@/RemoteConnectionWizardChrome.js";
import { profileMatchesRemoteTarget } from "@/lib/remoteConnectionWizard.js";
import {
  getRemoteDevicePresentationInput,
  resolveRemoteConnectionPresentation,
} from "@/lib/remoteConnectionPresentation.js";
import { resolveSourceServerReinstallAvailability } from "@/lib/sourceServerUpdateAction.js";
import { formatTaskRelativeTime } from "@/lib/taskListItemPresentation.js";

type RemoteForm = ReturnType<typeof useRemoteConnectionForm>;

export interface RemoteConnectionCompletionIntent {
  preferredDirectoryPath?: string;
  options?: {
    initialFailure?: RemoteConnectionOpenPreference["initialFailure"];
    directToDirectory?: boolean;
    localWorkspacePath?: string;
    announceReusedConnection?: boolean;
  };
}

export interface RemoteTargetFormSetters {
  setKind: RemoteForm["setKind"];
  setHost: RemoteForm["setHost"];
  setPort: RemoteForm["setPort"];
  setUsername: RemoteForm["setUsername"];
  setPassword: RemoteForm["setPassword"];
  setPrivateKeyPath: RemoteForm["setPrivateKeyPath"];
  setPrivateKeyPassphrase: RemoteForm["setPrivateKeyPassphrase"];
  setSshAuthMethod: RemoteForm["setSshAuthMethod"];
  setAssetInstallMode: RemoteForm["setAssetInstallMode"];
  setWslDistro: RemoteForm["setWslDistro"];
  setWslUser: RemoteForm["setWslUser"];
  setDockerContainer: RemoteForm["setDockerContainer"];
  setManualDockerContainer: RemoteForm["setManualDockerContainer"];
  setServerUrl: RemoteForm["setServerUrl"];
  setServerName: RemoteForm["setServerName"];
  setServerToken: RemoteForm["setServerToken"];
  setServerWorkspacePath: RemoteForm["setServerWorkspacePath"];
}

export function applyRemoteTargetToForm(
  target: RemoteTarget,
  setters: RemoteTargetFormSetters,
  options?: { includeServerToken?: boolean },
): void {
  setters.setKind(target.kind);
  if (target.kind === "ssh") {
    setters.setHost(target.host);
    setters.setPort(String(target.port ?? 22));
    setters.setUsername(target.username);
    setters.setPassword(target.password ?? "");
    setters.setPrivateKeyPath(target.privateKeyPath ?? "");
    setters.setPrivateKeyPassphrase(target.privateKeyPassphrase ?? "");
    setters.setSshAuthMethod(target.privateKeyPath ? "privateKey" : "password");
    setters.setAssetInstallMode(target.assetInstallMode ?? DEFAULT_REMOTE_ASSET_INSTALL_MODE);
    return;
  }
  if (target.kind === "wsl") {
    setters.setWslDistro(target.distro ?? "");
    setters.setWslUser(target.user ?? "");
    return;
  }
  if (target.kind === "docker") {
    setters.setDockerContainer(target.container);
    setters.setManualDockerContainer(target.container);
    return;
  }
  setters.setServerUrl(target.url);
  setters.setServerName(target.name ?? "");
  if (options?.includeServerToken) {
    setters.setServerToken(target.token ?? "");
  }
}

type ConnectionLogs = ReturnType<typeof useRemoteConnectionLogs>["connectionLogs"];
type ManagementSnapshot = ReturnType<typeof useSourceServerManagementSnapshot>["snapshot"];
type SourceOperationLogs = ReturnType<typeof useSourceServerOperationLogs>["logsByProfileId"];
type IntlHandle = ReturnType<typeof useNibiIntl>["intl"];

export function buildVisibleConnectionLogs(options: {
  connectingRequestId: string | null;
  connectionLogs: ConnectionLogs;
  initialFailure?: RemoteConnectionOpenPreference["initialFailure"];
  rawError?: string;
  updateProfileId: string | null;
  sourceOperationLogs: SourceOperationLogs;
  locale: string;
}) {
  const {
    connectingRequestId,
    connectionLogs,
    initialFailure,
    rawError,
    updateProfileId,
    sourceOperationLogs,
    locale,
  } = options;
  const updateLogs = updateProfileId ? (sourceOperationLogs[updateProfileId] ?? []) : [];
  return [
    ...(connectingRequestId
      ? connectionLogs
      : rawError === initialFailure?.message
        ? (initialFailure?.logs ?? [])
        : []),
    ...updateLogs.map((entry, index) => ({
      id: `source-update-${entry.timestamp}-${entry.phase}-${index}`,
      level: entry.level,
      message: `[source-server:${entry.phase}] ${entry.message}${
        entry.progress === undefined || entry.message.startsWith("upload progress:")
          ? ""
          : ` ${(entry.progress * 100).toFixed(1)}%`
      }`,
      timestamp: new Date(entry.timestamp).toLocaleTimeString(locale, {
        hour12: false,
        hour: "2-digit",
        minute: "2-digit",
        second: "2-digit",
      }),
    })),
  ];
}

export function buildQuickOpenDirectoryData(options: {
  recognizedSourceServerId?: string;
  sourceManagementSnapshot: ManagementSnapshot;
  remoteConversationWorkspaceBySourceServerId: Record<
    string,
    { workspacePath?: string } | undefined
  >;
  intl: IntlHandle;
}) {
  const {
    recognizedSourceServerId,
    sourceManagementSnapshot,
    remoteConversationWorkspaceBySourceServerId,
    intl,
  } = options;
  if (!recognizedSourceServerId || !sourceManagementSnapshot) {
    return {
      paths: [] as Array<{ path: string; label?: string }>,
      entries: [] as Array<{ path: string; label?: string }>,
    };
  }
  const localEntries = sourceManagementSnapshot.workspaceHistory
    .filter(
      (entry) =>
        entry.sourceServerId === recognizedSourceServerId &&
        remoteConversationWorkspaceBySourceServerId[recognizedSourceServerId]?.workspacePath !==
          entry.workspacePath,
    )
    .sort((left, right) => right.lastOpenedAt - left.lastOpenedAt);
  const localKeys = new Set(localEntries.map((entry) => resolveWorkspaceKey(entry)));
  const server = sourceManagementSnapshot.servers.find(
    (candidate) => candidate.sourceServerId === recognizedSourceServerId,
  );
  return {
    paths: localEntries.slice(0, 3).map((entry) => ({
      path: entry.workspacePath,
      // 原型 q-time：本地记录显示相对时间（昨天 / 8月20日），远端记录显示「远端记录」。
      label: formatTaskRelativeTime(entry.lastOpenedAt, intl),
    })),
    entries: (server?.declaredWorkspaces ?? [])
      .filter((entry) => !localKeys.has(resolveWorkspaceKey(entry)))
      .map((entry) => ({
        path: entry.workspacePath,
        label: intl.formatMessage({ id: "remote.remoteRecord" }),
      })),
  };
}

export function findCurrentRemoteConnectionState(options: {
  snapshot: ManagementSnapshot;
  upgradeProfileId: string | null;
  pendingRemoteTarget: RemoteTarget | null;
}) {
  const { snapshot, upgradeProfileId, pendingRemoteTarget } = options;
  return snapshot?.states.find(
    (state) =>
      state.profileId === upgradeProfileId ||
      snapshot.profiles.some(
        (profile) =>
          profile.profileId === state.profileId &&
          pendingRemoteTarget &&
          pendingRemoteTarget.kind !== "server" &&
          profileMatchesRemoteTarget(profile, pendingRemoteTarget),
      ),
  );
}

export function findMatchingRemoteProfileId(options: {
  snapshot: ManagementSnapshot;
  preferredProfileId?: string;
  pendingRemoteTarget: RemoteTarget | null;
}): string | undefined {
  const { snapshot, preferredProfileId, pendingRemoteTarget } = options;
  return (
    preferredProfileId ??
    snapshot?.profiles.find(
      (profile) =>
        pendingRemoteTarget &&
        pendingRemoteTarget.kind !== "server" &&
        profileMatchesRemoteTarget(profile, pendingRemoteTarget),
    )?.profileId
  );
}

export function computeReinstallAvailability(options: {
  reinstallProfile?: ConnectionProfile;
  sourceManagementSnapshot: ManagementSnapshot;
}): boolean {
  const { reinstallProfile, sourceManagementSnapshot } = options;
  const reinstallServer = reinstallProfile?.sourceServerId
    ? sourceManagementSnapshot?.servers.find(
        (server) => server.sourceServerId === reinstallProfile.sourceServerId,
      )
    : undefined;
  // 设备是否忙改读 Host 管理快照，与设备卡同一投影；失败页只在失败面板渲染，状态仍按“连接失败”判断。
  const reinstallDeviceBusy =
    Boolean(reinstallProfile) &&
    resolveRemoteConnectionPresentation(
      reinstallProfile?.sourceServerId
        ? getRemoteDevicePresentationInput(
            sourceManagementSnapshot,
            reinstallProfile.sourceServerId,
          )
        : (sourceManagementSnapshot?.states.find(
            (state) => state.profileId === reinstallProfile?.profileId,
          ) ?? {}),
    ).status === "connecting";
  const reinstallAvailability = resolveSourceServerReinstallAvailability({
    status: "failed",
    deviceBusy: reinstallDeviceBusy,
    installState: reinstallServer?.installState,
    lastSeenVersion: reinstallServer?.lastSeenVersion,
    localVersion: NIBI_VERSION,
  });
  return (
    Boolean(reinstallProfile) && reinstallAvailability.visible && reinstallAvailability.enabled
  );
}

export async function confirmRemoteFlowDiscardDialog(options: {
  confirmDialog: ReturnType<typeof useConfirmDialog>;
  intl: IntlHandle;
  currentStep: RemoteWizardStep;
  loading: boolean;
  connectedSessionId: string | null;
}): Promise<boolean> {
  const { confirmDialog, intl, currentStep, loading, connectedSessionId } = options;
  if (currentStep === "connecting" && loading) {
    return confirmDialog({
      title: intl.formatMessage({ id: "remote.connectingConfirmTitle" }),
      description: intl.formatMessage({
        id: "remote.connectingConfirmDescription",
      }),
      confirmLabel: intl.formatMessage({ id: "remote.stopConnecting" }),
      cancelLabel: intl.formatMessage({ id: "common.cancel" }),
    });
  }
  if (!connectedSessionId) {
    return true;
  }
  return confirmDialog({
    title: intl.formatMessage({ id: "remote.connectedConfirmTitle" }),
    description: intl.formatMessage({
      id: "remote.connectedConfirmDescription",
    }),
    confirmLabel: intl.formatMessage({ id: "remote.leaveConnectedSession" }),
    cancelLabel: intl.formatMessage({ id: "common.cancel" }),
  });
}

export function pickRemoteFormSnapshot(form: RemoteForm) {
  return {
    kind: form.kind,
    host: form.host,
    port: form.port,
    username: form.username,
    sshAuthMethod: form.sshAuthMethod,
    assetInstallMode: form.assetInstallMode,
    password: form.password,
    privateKeyPath: form.privateKeyPath,
    privateKeyPassphrase: form.privateKeyPassphrase,
    selectedSshConfigAlias: form.selectedSshConfigAlias,
    wslDistro: form.wslDistro,
    wslUser: form.wslUser,
    dockerContainer: form.dockerContainer,
    manualDockerContainer: form.manualDockerContainer,
    serverUrl: form.serverUrl,
    serverName: form.serverName,
    serverToken: form.serverToken,
    serverWorkspacePath: form.serverWorkspacePath,
  };
}

export function pickRemoteFormSetters(form: RemoteForm): RemoteTargetFormSetters {
  return {
    setKind: form.setKind,
    setHost: form.setHost,
    setPort: form.setPort,
    setUsername: form.setUsername,
    setPassword: form.setPassword,
    setPrivateKeyPath: form.setPrivateKeyPath,
    setPrivateKeyPassphrase: form.setPrivateKeyPassphrase,
    setSshAuthMethod: form.setSshAuthMethod,
    setAssetInstallMode: form.setAssetInstallMode,
    setWslDistro: form.setWslDistro,
    setWslUser: form.setWslUser,
    setDockerContainer: form.setDockerContainer,
    setManualDockerContainer: form.setManualDockerContainer,
    setServerUrl: form.setServerUrl,
    setServerName: form.setServerName,
    setServerToken: form.setServerToken,
    setServerWorkspacePath: form.setServerWorkspacePath,
  };
}

export function toDisplayRemoteTarget(
  pendingRemoteTarget: RemoteTarget | null,
): RemoteTarget | null {
  if (pendingRemoteTarget?.kind === "ssh") {
    return {
      kind: "ssh" as const,
      host: pendingRemoteTarget.host,
      username: pendingRemoteTarget.username,
      port: pendingRemoteTarget.port,
    };
  }
  if (pendingRemoteTarget?.kind === "server") {
    return {
      kind: "server" as const,
      url: pendingRemoteTarget.url,
      name: pendingRemoteTarget.name,
    };
  }
  return pendingRemoteTarget;
}
