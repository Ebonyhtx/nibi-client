import { useCallback, useEffect, useRef, useState } from "react";
import type {
  DeviceAdditionResult,
  DeviceAdditionReturnTarget,
  RemoteConnectionOpenPreference,
} from "@/app-shell/types.js";
import { useRemoteConnectionLogs } from "@/hooks/useRemoteConnectionLogs.js";
import { setPendingSettingsSectionIntent } from "@/lib/settingsNavigation.js";
import { logger } from "@/logger.js";
import { attachRemoteProjectWorkspace, resolveEntryProject } from "@/project-sidebar/index.js";
import { useRemoteWorkspaceSessionStore } from "@/store/remoteWorkspaceSessionStore.js";
import { useTabStoreApi } from "@/store/TabStoreProvider.js";
import type { IServiceAccessor, RemoteProjectHost } from "@nibi/services";
import {
  buildRemoteWorkspaceIdentity,
  buildServerRemoteWorkspaceIdentity,
  remoteHostIdFromWorkspaceIdentity,
  type RemoteTarget,
} from "@nibi/shared";

export interface RemoteProjectSelectionState {
  host: RemoteProjectHost;
  path: string;
  sessionId: string;
}

export interface RemoteWorkspaceConnectionDeps {
  handleConnectRemote: (
    target: RemoteTarget,
    requestId?: string,
    context?: { confirmSourceServerInstall?: boolean },
    feedback?: unknown,
  ) => Promise<string>;
  handleCancelRemoteProject: (sessionId: string) => Promise<void>;
  dispatchWorkspaceCommand: (action: {
    type: "open-project" | "close-workspace";
    sourceServerId?: string;
    path?: string;
    localWorkspacePath?: string;
    remoteSessionId?: string;
    draftProjectId?: string | null;
    preparedWorkspaceIdentity?: string;
    workspaceKey?: string;
    origin?: "user-close";
    isCurrent?: () => boolean | Promise<boolean>;
  }) => Promise<void>;
}

export function useRootRemoteConnectionController({
  services,
  depsRef,
}: {
  services: IServiceAccessor;
  depsRef: React.RefObject<RemoteWorkspaceConnectionDeps | null>;
}) {
  const tabStoreApi = useTabStoreApi();
  const [remoteConnectionDialogOpen, setRemoteConnectionDialogOpen] = useState(false);
  const [remoteConnectionOpenPreference, setRemoteConnectionOpenPreference] =
    useState<RemoteConnectionOpenPreference | null>(null);
  const [remoteConnectionOpenIntentId, setRemoteConnectionOpenIntentId] = useState(0);
  const [directoryBrowserOpen, setDirectoryBrowserOpen] = useState(false);
  const [remoteConnectionInProgress, setRemoteConnectionInProgress] = useState(false);
  const [remoteConnectionRequestId, setRemoteConnectionRequestId] = useState<string | null>(null);
  const { connectionLogs: remoteConnectionLogs, resetConnectionLogs: resetRemoteConnectionLogs } =
    useRemoteConnectionLogs(remoteConnectionRequestId);
  const previousRemoteConnectionInProgressRef = useRef(false);
  const remoteProjectIntentEpoch = useRef(0);
  const [remoteProjectSelection, setRemoteProjectSelection] =
    useState<RemoteProjectSelectionState | null>(null);
  const deviceAdditionReturn = useRef<{
    target: DeviceAdditionReturnTarget;
    completion?: "checking" | "delivered";
    tabId: string | null;
    workspaceKey?: string;
  } | null>(null);

  const finishDeviceAddition = useCallback(
    async (
      result: DeviceAdditionResult,
      background = false,
      canDeliver: () => boolean = () => true,
    ) => {
      const pending = deviceAdditionReturn.current;
      // 同步消费；异步资格校验仍保留同一 owner 标识，新入口替换后旧结果无权导航。
      if (!pending) return false;
      if (pending.completion && result.kind === "connected") return true;
      pending.completion = "checking";
      const isCurrent = () =>
        deviceAdditionReturn.current === pending && pending.target.isCurrent();
      const deliver = (value: DeviceAdditionResult, inBackground: boolean) => {
        if (!isCurrent()) return;
        const tabs = tabStoreApi.getState();
        const tab = tabs.tabs.find((item) => item.id === pending.tabId);
        const workspaceKey =
          tab?.kind === "workspace"
            ? tab.workspaceIdentity?.trim() || tab.workspacePath
            : undefined;
        if ((pending.tabId && !tab) || pending.workspaceKey !== workspaceKey) return;
        if (pending.tabId && !inBackground) tabs.activateTab(pending.tabId);
        logger.debug("[Root] return from device addition", {
          kind: value.kind,
          tabId: pending.tabId,
        });
        pending.completion = "delivered";
        return pending.target.finish(value);
      };
      try {
        if (result.kind === "connected" && pending.target.canFinish) {
          const valid = await pending.target.canFinish(result);
          if (!isCurrent()) return true;
          if (!valid) {
            await deliver({ kind: "cancelled", background: true }, true);
            return true;
          }
        }
        if (result.kind === "connected" && !canDeliver()) {
          pending.completion = undefined;
          return true;
        }
        const finished = deliver(result, background);
        // 显式取消必须撤销在途校验；迟到成功不能再使用同一返回引用恢复旧聊天。
        if (result.kind === "cancelled" && deviceAdditionReturn.current === pending) {
          deviceAdditionReturn.current = null;
        }
        await finished;
      } catch (error) {
        if (!isCurrent()) return true;
        // 读取失败不是取消。保留原 owner 和禁发约束，让连接 flow 显示原因并提供重试/取消。
        pending.completion = undefined;
        throw error;
      }
      return true;
    },
    [tabStoreApi],
  );

  const handleOpenRemoteConnection = useCallback(
    (preference?: RemoteConnectionOpenPreference) => {
      if (
        preference?.returnTarget &&
        (remoteConnectionInProgress ||
          (deviceAdditionReturn.current && !deviceAdditionReturn.current.completion))
      ) {
        return false;
      }
      if (!remoteConnectionInProgress) {
        // 新入口替换尚在资格校验的旧返回，先解除旧 owner 的门禁，再使其迟到结果失效。
        deviceAdditionReturn.current?.target.onVisibilityChange?.(false);
        const tabs = tabStoreApi.getState();
        const tab = tabs.tabs.find((item) => item.id === tabs.activeTabId);
        deviceAdditionReturn.current = preference?.returnTarget
          ? {
              target: preference.returnTarget,
              tabId: tabs.activeTabId,
              workspaceKey:
                tab?.kind === "workspace"
                  ? tab.workspaceIdentity?.trim() || tab.workspacePath
                  : undefined,
            }
          : null;
        // 返回目标曾被等同于新增设备，导致已有设备重连也切到设置。
        if (preference?.returnTarget?.kind === "add-device") {
          setPendingSettingsSectionIntent("remoteDevices");
          tabStoreApi.getState().openSettingsTab();
        }
      }
      // 明确入口与卡片恢复分离：空闲流程接受新意图，即使 Profile/目标值相同也重新读取。
      if (!remoteConnectionInProgress) {
        setRemoteConnectionOpenPreference(preference ?? null);
        setRemoteConnectionOpenIntentId((current) => current + 1);
      }
      deviceAdditionReturn.current?.target.onVisibilityChange?.(true);
      setRemoteConnectionDialogOpen(true);
    },
    [remoteConnectionInProgress, tabStoreApi],
  );

  const openPreparedRemoteProjectWorkspace = useCallback(
    async (target: {
      expectedMembershipId?: string;
      hostId: string;
      workspacePath: string;
      workspaceIdentity?: string;
      projectId: string | null;
      isCurrent?: () => boolean;
    }): Promise<void> => {
      const deps = depsRef.current;
      if (!deps) throw new Error("remote-project.controller-unavailable");
      if (!target.workspaceIdentity) throw new Error("project.workspace-identity-required");
      if (!services.remoteProjectService) throw new Error("remote-project.service-unavailable");
      await attachRemoteProjectWorkspace({
        ...target,
        workspaceIdentity: target.workspaceIdentity,
        remoteService: services.remoteProjectService,
        ...(target.expectedMembershipId ? { projectService: services.projectService } : {}),
        findSession: (identity) =>
          Object.values(useRemoteWorkspaceSessionStore.getState().sessionsById).find(
            (session) => session.workspaceIdentity === identity,
          ),
        connect: deps.handleConnectRemote as Parameters<
          typeof attachRemoteProjectWorkspace
        >[0]["connect"],
        cancel: deps.handleCancelRemoteProject,
        bind: async (remoteSessionId, path, isCurrent) => {
          const session = useRemoteWorkspaceSessionStore.getState().sessionsById[remoteSessionId];
          await deps.dispatchWorkspaceCommand({
            type: "open-project",
            sourceServerId: session?.sourceServerId ?? "",
            path,
            remoteSessionId,
            draftProjectId: target.projectId,
            preparedWorkspaceIdentity: target.workspaceIdentity,
            isCurrent,
          });
        },
      });
    },
    [depsRef, services.projectService, services.remoteProjectService],
  );

  const selectDirectoryForRemoteProject = useCallback(
    async (sessionId: string, path: string, localWorkspacePath?: string) => {
      const deps = depsRef.current;
      if (!deps) throw new Error("remote-project.controller-unavailable");
      const epoch = remoteProjectIntentEpoch.current;
      const session = useRemoteWorkspaceSessionStore.getState().sessionsById[sessionId];
      if (!session?.target || !services.remoteProjectService) {
        throw new Error("project.connection-unavailable");
      }
      const identity = session.sourceServerId
        ? buildServerRemoteWorkspaceIdentity({
            serverId: session.sourceServerId,
            workspacePath: path,
          })
        : buildRemoteWorkspaceIdentity(path, session.target);
      const hostId = remoteHostIdFromWorkspaceIdentity(identity);
      const directory = await services.remoteProjectService.readDirectory();
      if (epoch !== remoteProjectIntentEpoch.current) throw new Error("project.creation-cancelled");
      const host = directory.hosts.find((item) => item.id === hostId);
      if (!host) throw new Error("remote-project.host-removed");
      if (
        remoteConnectionOpenPreference?.preferredWorkspaceTabId ||
        remoteConnectionOpenPreference?.preferredProjectEntryId
      ) {
        // 原项目的认证/安装/升级完成应回到原目录，不能误入新建项目编辑。
        const retained = directory.entries.find(
          (entry) =>
            entry.hostId === host.id &&
            (!remoteConnectionOpenPreference.preferredProjectEntryId ||
              entry.id === remoteConnectionOpenPreference.preferredProjectEntryId) &&
            (entry.roots.some((root) => root.rootPath === path) ||
              entry.legacyWorkspace?.workspacePath === path),
        );
        if (!retained) {
          throw Object.assign(new Error("remote-project.entry-not-found"), {
            code: "remote-connection-canceled",
          });
        }
        let draftProjectId: string | undefined;
        // 会话重连只恢复原选择；打开项目才解析草稿归属，避免阻止已删除项目的历史会话重连。
        if (!remoteConnectionOpenPreference.preferredWorkspaceTabId) {
          if (!services.projectService) throw new Error("project.service-unavailable");
          // 入口 ID 只校验成员，不会初始化草稿归属；不能沿用本地同目录旧缓存。
          const project = resolveEntryProject(
            retained,
            await services.projectService.readTree({ hostId: host.id }),
          );
          if (
            !project ||
            project.deleted ||
            !project.roots.some((root) => root.rootPath === path)
          ) {
            throw new Error("project.not-found");
          }
          draftProjectId = project.id;
        }
        await deps.dispatchWorkspaceCommand({
          type: "open-project",
          sourceServerId: session.sourceServerId ?? "",
          remoteSessionId: sessionId,
          path,
          localWorkspacePath,
          preparedWorkspaceIdentity: identity,
          draftProjectId,
          isCurrent: async () => {
            if (epoch !== remoteProjectIntentEpoch.current) return false;
            // bind 会等待远端 IO；初检快照不能授权迟到结果复活已移除/换代的成员。
            const current = await services.remoteProjectService!.readDirectory();
            return (
              epoch === remoteProjectIntentEpoch.current &&
              current.hosts.some(
                (item) => item.id === host.id && item.membershipId === host.membershipId,
              ) &&
              current.entries.some(
                (entry) =>
                  entry.id === retained.id &&
                  entry.hostId === host.id &&
                  (entry.roots.some((root) => root.rootPath === path) ||
                    entry.legacyWorkspace?.workspacePath === path),
              )
            );
          },
        });
        return;
      }
      // 选目录只进入项目编辑，保存与入口登记完成之前不打开会话。
      setRemoteProjectSelection({ host, path, sessionId });
    },
    [
      depsRef,
      remoteConnectionOpenPreference,
      services.projectService,
      services.remoteProjectService,
    ],
  );

  const handleRemoteConnectionDialogOpenChange = useCallback((open: boolean) => {
    const target =
      deviceAdditionReturn.current?.completion === "delivered"
        ? undefined
        : deviceAdditionReturn.current?.target;
    if (target?.isCurrent()) target.onVisibilityChange?.(open);
    if (!open) remoteProjectIntentEpoch.current++;
    setRemoteConnectionDialogOpen(open);
  }, []);

  const handleRemoteProjectIntentCleared = useCallback(() => {
    // 改选新连接只清除原项目恢复意图；从设置进入仍须独立完成设备管理。
    setRemoteConnectionOpenPreference((current) =>
      current?.completion === "device-management"
        ? { completion: "device-management", returnTarget: current.returnTarget }
        : null,
    );
  }, []);

  const handleCancelSelectedRemoteProject = useCallback(() => {
    if (!remoteProjectSelection) return;
    remoteProjectIntentEpoch.current++;
    const sessionId = remoteProjectSelection.sessionId;
    setRemoteProjectSelection(null);
    const cancel = depsRef.current?.handleCancelRemoteProject;
    if (cancel) {
      void cancel(sessionId).catch((error) =>
        logger.warn("[Root] 释放项目创建 attachment 失败", error),
      );
    }
  }, [depsRef, remoteProjectSelection]);

  useEffect(() => {
    const wasInProgress = previousRemoteConnectionInProgressRef.current;
    if (!wasInProgress && remoteConnectionInProgress) {
      resetRemoteConnectionLogs();
    }
    previousRemoteConnectionInProgressRef.current = remoteConnectionInProgress;
  }, [remoteConnectionInProgress, resetRemoteConnectionLogs]);

  return {
    remoteConnectionDialogOpen,
    remoteConnectionOpenPreference,
    remoteConnectionOpenIntentId,
    directoryBrowserOpen,
    setDirectoryBrowserOpen,
    remoteConnectionInProgress,
    setRemoteConnectionInProgress,
    setRemoteConnectionRequestId,
    remoteConnectionLogs,
    remoteProjectSelection,
    finishDeviceAddition,
    handleOpenRemoteConnection,
    openPreparedRemoteProjectWorkspace,
    selectDirectoryForRemoteProject,
    handleRemoteConnectionDialogOpenChange,
    handleRemoteProjectIntentCleared,
    handleCancelSelectedRemoteProject,
  };
}
