import { randomUUID } from "node:crypto";
import {
  IBroadcastService,
  IFileService,
  IModelSelectionService,
  INibiAgentService,
  INibiTaskService,
  type ServiceCollection,
} from "@nibi/services";
import type { BotProjectConnection } from "@nibi/services/node";
import {
  buildRemoteHostWorkspaceIdentity,
  HostResponseTypes,
  isRemoteWorkspaceIdentity,
  NIBI_AGENT_PROVIDER,
  parseRemoteWorkspaceIdentity,
  type WindowHostAttachmentScope,
} from "@nibi/shared";
import { bindBotGroupTaskScope } from "../botGroupTaskScope.js";
import { prepareRemoteWorkspaceIdentity } from "../remoteWorkspacePreparation.js";
import type { SourceServerConnectionManager } from "../sourceServerConnectionManager.js";
import { createWindowHostControllerRuntime } from "../windowHostControllerService.js";
import { createWindowRemoteConnectionRegistry } from "../windowRemoteConnectionRegistry.js";
import type { HostLogger, HostRemoteConnectionCapabilities, HostMutableState } from "./types.js";

export function createControllerRuntimeWiring(deps: {
  parentPort: Electron.ParentPort | undefined;
  logger: HostLogger;
  state: HostMutableState;
  getSourceServerManager: () => SourceServerConnectionManager | null;
  connect: Parameters<
    typeof createWindowRemoteConnectionRegistry<ServiceCollection, HostRemoteConnectionCapabilities>
  >[0]["connect"];
  detachRemoteSessionAttachments: (remoteSessionId: string) => void;
  logWindowHostTopology: (reason: string) => void;
}) {
  const { parentPort, logger, state } = deps;

  function notifyProjectChange(): void {
    void state.activeServices
      ?.get(IBroadcastService)
      .send({ channel: "state:projects", payload: {} })
      .catch((error) => logger.warn("failed to notify project change", error));
  }

  let windowRemoteConnectionRegistry!: ReturnType<
    typeof createWindowRemoteConnectionRegistry<ServiceCollection, HostRemoteConnectionCapabilities>
  >;

  const windowHostControllerRuntime = createWindowHostControllerRuntime({
    createId: randomUUID,
    onSourceError: (scope, operation, error) => {
      logger.warn(
        `window Controller source ${operation} failed, scope=${scope.kind}, workspaceKey=${scope.workspaceIdentity?.trim() || scope.workspacePath}`,
        error,
      );
    },
    resolveSource: (scope) => {
      const remoteSession = windowRemoteConnectionRegistry.findSessionForWorkspace(scope);
      if (remoteSession?.workspacePath && remoteSession.workspaceIdentity) {
        const controllerScope = {
          kind: "remote" as const,
          ...(remoteSession.sourceServerId ? { sourceServerId: remoteSession.sourceServerId } : {}),
          ...(remoteSession.sourceServerId &&
          state.sourceServerDisplayNameById.get(remoteSession.sourceServerId)
            ? {
                serverDisplayName: state.sourceServerDisplayNameById.get(
                  remoteSession.sourceServerId,
                ),
              }
            : {}),
          remoteSessionId: remoteSession.remoteSessionId,
          workspacePath: remoteSession.workspacePath,
          workspaceIdentity: remoteSession.workspaceIdentity,
        };
        if (remoteSession.sourceAvailability !== "online") {
          return {
            scope: controllerScope,
            sourceAvailability: "offline" as const,
          };
        }
        const services = windowRemoteConnectionRegistry.resolveScopedServices(controllerScope);
        return {
          scope: controllerScope,
          taskService: services.get(INibiTaskService),
          agentService: services.getOptional(INibiAgentService),
          sourceAvailability: "online" as const,
        };
      }
      // 远程 history scope 未连接或已被移除时，绝不能落回本地 tasks-index。
      if (scope.workspaceIdentity && isRemoteWorkspaceIdentity(scope.workspaceIdentity)) {
        // 项目树不要求打开 workspace tab；列表命令可复用稳定 Source 的现有物理连接，不能伪造 logical session。
        const identity = parseRemoteWorkspaceIdentity(scope.workspaceIdentity);
        const sourceServerConnectionManager = deps.getSourceServerManager();
        const connection =
          identity?.kind === "server" &&
          identity.sourceServerId &&
          identity.workspacePath === scope.workspacePath
            ? sourceServerConnectionManager?.getOnlineConnection(identity.sourceServerId)
            : undefined;
        const registered =
          identity?.kind === "server" &&
          identity.sourceServerId &&
          identity.workspacePath === scope.workspacePath
            ? windowRemoteConnectionRegistry.getOnlineSource(identity.sourceServerId)
            : undefined;
        if (identity?.kind === "server" && identity.sourceServerId && (connection || registered))
          return {
            scope: {
              kind: "remote" as const,
              sourceServerId: identity.sourceServerId,
              workspacePath: scope.workspacePath,
              workspaceIdentity: scope.workspaceIdentity,
            },
            taskService:
              connection?.services.nibiTaskService ?? registered!.services.get(INibiTaskService),
            agentService:
              connection?.services.nibiAgentService ??
              registered!.services.getOptional(INibiAgentService),
            sourceAvailability: "online" as const,
          };
        return null;
      }
      const taskService = state.activeServices?.getOptional(INibiTaskService);
      if (!taskService) {
        return null;
      }
      return {
        scope: {
          kind: "local" as const,
          workspacePath: scope.workspacePath,
          ...(scope.workspaceIdentity ? { workspaceIdentity: scope.workspaceIdentity } : {}),
        },
        taskService,
        agentService: state.activeServices?.getOptional(INibiAgentService),
        sourceAvailability: "online" as const,
      };
    },
  });

  windowRemoteConnectionRegistry = createWindowRemoteConnectionRegistry<
    ServiceCollection,
    HostRemoteConnectionCapabilities
  >({
    connect: deps.connect,
    createId: randomUUID,
    onConnectionChanged: notifyProjectChange,
    resolveSourceServerId: (handle) => handle.capabilities?.sourceServerId,
    shouldKeepConnectionAlive: (handle) => handle.capabilities?.persistentSourceConnection === true,
    prepareWorkspaceIdentity: async (handle, input) => {
      await prepareRemoteWorkspaceIdentity(
        handle.services.get(IFileService),
        input,
        handle.capabilities?.bindWorkspaceIdentity,
      );
    },
    releaseWorkspace: async (services, context) => {
      await services.get(INibiTaskService).releaseWorkspacePreparation({
        workspacePath: context.workspacePath,
        ...(context.workspaceIdentity ? { workspaceIdentity: context.workspaceIdentity } : {}),
        provider: NIBI_AGENT_PROVIDER,
      });
      logger.info(
        `released WSL workspace runtime, workspaceKey=${context.workspaceIdentity?.trim() || context.workspacePath}`,
      );
    },
    onWorkspaceReleaseError: (context, error) => {
      logger.warn(
        `failed to release WSL workspace runtime, workspaceKey=${context.workspaceIdentity?.trim() || context.workspacePath}`,
        error,
      );
    },
    onSessionClosed: (event) => {
      // logical session 已离线时 attachment 仍持有旧 services/订阅；后续 sessionId
      // 换代只释放 transport，无法按旧 ID 找回这些端口。Host 在失效源头统一关闭所有 clientMode。
      deps.detachRemoteSessionAttachments(event.remoteSessionId);
      const session = windowRemoteConnectionRegistry.getSession(event.remoteSessionId);
      if (session?.workspacePath && session.workspaceIdentity) {
        windowHostControllerRuntime.disconnectSource({
          kind: "remote",
          ...(session.sourceServerId ? { sourceServerId: session.sourceServerId } : {}),
          remoteSessionId: event.remoteSessionId,
          workspacePath: session.workspacePath,
          workspaceIdentity: session.workspaceIdentity,
        });
      }
      parentPort?.postMessage({
        type: HostResponseTypes.RemoteWorkspaceClosed,
        remoteSessionId: event.remoteSessionId,
        reason: "connection-closed",
        exitCode: event.exitCode,
        signal: event.signal,
        ...(event.recoverable !== undefined ? { recoverable: event.recoverable } : {}),
        ...(event.error ? { error: event.error } : {}),
        ...(event.recoveryAttempt ? { recoveryAttempt: event.recoveryAttempt } : {}),
        ...(event.recoveryLimit ? { recoveryLimit: event.recoveryLimit } : {}),
        ...(event.recoveryBudgetExhausted !== undefined
          ? { recoveryBudgetExhausted: event.recoveryBudgetExhausted }
          : {}),
        ...(event.reasonCode ? { reasonCode: event.reasonCode } : {}),
        ...(event.retryable !== undefined ? { retryable: event.retryable } : {}),
      });
      deps.logWindowHostTopology("remote-connection-closed");
    },
    onSessionReconnected: async ({
      previous,
      current,
      services: currentServices,
      isCurrent,
      commit,
    }) => {
      if (
        !previous.workspacePath ||
        !previous.workspaceIdentity ||
        !current.workspacePath ||
        !current.workspaceIdentity
      ) {
        throw new Error("Source 重连换代缺少 workspace scope");
      }
      const previousScope = {
        kind: "remote" as const,
        ...(previous.sourceServerId ? { sourceServerId: previous.sourceServerId } : {}),
        remoteSessionId: previous.remoteSessionId,
        workspacePath: previous.workspacePath,
        workspaceIdentity: previous.workspaceIdentity,
      };
      const currentScope = {
        kind: "remote" as const,
        ...(current.sourceServerId ? { sourceServerId: current.sourceServerId } : {}),
        ...(current.sourceServerId && state.sourceServerDisplayNameById.get(current.sourceServerId)
          ? {
              serverDisplayName: state.sourceServerDisplayNameById.get(current.sourceServerId),
            }
          : {}),
        remoteSessionId: current.remoteSessionId,
        workspacePath: current.workspacePath,
        workspaceIdentity: current.workspaceIdentity,
      };
      await windowHostControllerRuntime.replaceDisconnectedSource(
        previousScope,
        {
          scope: currentScope,
          taskService: currentServices.get(INibiTaskService),
          agentService: currentServices.getOptional(INibiAgentService),
          sourceAvailability: "online",
        },
        {
          canCommit: isCurrent,
          rollbackOnFailure: true,
        },
      );
      if (!commit()) {
        throw new Error("Source 重连换代在 Controller 提交后失去 Registry owner");
      }
      try {
        parentPort?.postMessage({
          type: HostResponseTypes.RemoteWorkspaceReconnected,
          previousRemoteSessionId: previous.remoteSessionId,
          descriptor: {
            ...(current.sourceServerId ? { sourceServerId: current.sourceServerId } : {}),
            remoteSessionId: current.remoteSessionId,
            target: current.target,
            workspacePath: current.workspacePath,
            workspaceIdentity: current.workspaceIdentity,
            generation: current.generation,
          },
        });
      } catch (error) {
        // Controller 已提交新 generation 后不能再让 Registry 回滚；parentPort 失效意味着
        // Window Host 与 Main 的进程通道正在终止，交给既有 Host shutdown 回收全部 owner。
        logger.error("failed to publish committed remote workspace replacement", error);
      }
      deps.logWindowHostTopology("remote-connection-reconnected");
    },
    onSessionReconnectError: (error) => {
      logger.warn("failed to replace Source Server logical sessions after reconnect", error);
    },
  });

  function createControllerRoutedTaskService(
    base: INibiTaskService,
    attachmentScope: WindowHostAttachmentScope,
  ): INibiTaskService {
    const route = async (
      params: {
        taskId: string;
        workspacePath: string;
        workspaceIdentity?: string;
      },
      mutation:
        | { kind: "pin"; pinned: boolean }
        | { kind: "archive"; archived: boolean }
        | { kind: "delete" }
        | { kind: "mark-read"; expectedUnreadAt?: number }
        | { kind: "mark-unread" },
    ) =>
      windowHostControllerRuntime.service.mutateTask({
        address: await windowHostControllerRuntime.resolveTaskAddress({
          taskId: params.taskId,
          workspacePath: params.workspacePath,
          ...(params.workspaceIdentity ? { workspaceIdentity: params.workspaceIdentity } : {}),
          attachmentScope,
        }),
        mutation,
      });

    return new Proxy(base, {
      get(target, property, receiver) {
        if (property === "setTaskPinned") {
          return async (params: Parameters<INibiTaskService["setTaskPinned"]>[0]) => {
            const meta = await route(params, {
              kind: "pin",
              pinned: params.pinned,
            });
            if (!meta) throw new Error("pin mutation 后 task 投影缺失");
            return meta;
          };
        }
        if (property === "archiveTask" || property === "unarchiveTask") {
          return async (
            params:
              | Parameters<INibiTaskService["archiveTask"]>[0]
              | Parameters<INibiTaskService["unarchiveTask"]>[0],
          ) => {
            const meta = await route(params, {
              kind: "archive",
              archived: property === "archiveTask",
            });
            if (!meta) throw new Error("archive mutation 后 task 投影缺失");
            return meta;
          };
        }
        if (property === "deleteTask") {
          return async (params: Parameters<INibiTaskService["deleteTask"]>[0]) => {
            await route(params, { kind: "delete" });
          };
        }
        if (property === "deleteArchivedTasks") {
          return async (params: Parameters<INibiTaskService["deleteArchivedTasks"]>[0]) => {
            if (params.taskIds.length === 0) {
              return { deletedTaskIds: [], skippedTaskIds: [], failedTaskIds: [] };
            }
            return windowHostControllerRuntime.service.deleteArchivedTasks({
              address: await windowHostControllerRuntime.resolveTaskAddress({
                workspacePath: params.workspacePath,
                workspaceIdentity: params.workspaceIdentity,
                taskId: params.taskIds[0]!,
                attachmentScope,
                allowMissingTask: true,
              }),
              taskIds: params.taskIds,
            });
          };
        }
        if (property === "deleteArchivedTask") {
          return async (params: Parameters<INibiTaskService["deleteArchivedTask"]>[0]) =>
            windowHostControllerRuntime.service.deleteArchivedTask({
              address: await windowHostControllerRuntime.resolveTaskAddress({
                ...params,
                attachmentScope,
                allowMissingTask: true,
              }),
            });
        }
        if (property === "previewArchivedTaskDeletion") {
          return async (params: Parameters<INibiTaskService["previewArchivedTaskDeletion"]>[0]) =>
            windowHostControllerRuntime.service.previewArchivedTaskDeletion({
              address: await windowHostControllerRuntime.resolveTaskAddress({
                ...params,
                attachmentScope,
                allowMissingTask: true,
              }),
            });
        }
        if (property === "permanentlyDeleteArchivedTask") {
          return async (params: Parameters<INibiTaskService["permanentlyDeleteArchivedTask"]>[0]) =>
            windowHostControllerRuntime.service.permanentlyDeleteArchivedTask({
              address: await windowHostControllerRuntime.resolveTaskAddress({
                ...params,
                attachmentScope,
                allowMissingTask: true,
              }),
              revision: params.revision,
              operationId: params.operationId,
            });
        }
        if (property === "setTaskUnread") {
          return async (params: Parameters<INibiTaskService["setTaskUnread"]>[0]) => {
            const meta = await route(
              params,
              params.unread
                ? { kind: "mark-unread" }
                : {
                    kind: "mark-read",
                    ...(params.expectedUnreadAt != null
                      ? { expectedUnreadAt: params.expectedUnreadAt }
                      : {}),
                  },
            );
            if (!meta) throw new Error("unread mutation 后 task 投影缺失");
            return meta;
          };
        }
        const value = Reflect.get(target, property, receiver) as unknown;
        if (
          typeof value === "function" &&
          [
            "getBotGroupTaskBlockReason",
            "cancelBotGroupInput",
            "submitBotGroupInput",
            "readBotTopicSummaries",
          ].includes(String(property))
        ) {
          return (params: Record<string, unknown>) =>
            value.call(target, bindBotGroupTaskScope(params, attachmentScope));
        }
        return typeof value === "function" ? value.bind(target) : value;
      },
    });
  }

  /** Bot 只取得当前 Source 代际，不拥有连接，也不创建 logical tab。 */
  function resolveBotProjectConnection(hostId: string): BotProjectConnection | undefined {
    const serverId = parseRemoteWorkspaceIdentity(
      buildRemoteHostWorkspaceIdentity(hostId, "/"),
    )?.sourceServerId;
    if (!serverId) return undefined;
    const registered = windowRemoteConnectionRegistry.getOnlineSource(serverId);
    if (registered) {
      const services = registered.services;
      return {
        owner: registered.capabilities?.physicalOwner?.() ?? services,
        taskService: createControllerRoutedTaskService(services.get(INibiTaskService), {
          kind: "local",
        }),
        modelSelectionService: services.get(IModelSelectionService),
        agentService: services.get(INibiAgentService),
        bindWorkspace: async (target) => {
          await registered.capabilities?.bindWorkspaceIdentity?.({
            workspacePath: target.workspacePath,
            stableWorkspaceIdentity: target.workspaceIdentity,
            legacyRouteHint: target.workspaceIdentity,
          });
        },
      };
    }
    const connection = deps.getSourceServerManager()?.getOnlineConnection(serverId);
    if (!connection) return undefined;
    return {
      owner: connection.services,
      taskService: createControllerRoutedTaskService(connection.services.nibiTaskService, {
        kind: "local",
      }),
      modelSelectionService: connection.services.modelSelectionService,
      agentService: connection.services.nibiAgentService,
      bindWorkspace: async (target) => {
        await connection.services.sourceServerWorkspaceService.resolveWorkspace({
          workspacePath: target.workspacePath,
          legacyRouteHint: target.workspaceIdentity,
        });
      },
    };
  }

  return {
    notifyProjectChange,
    windowHostControllerRuntime,
    windowRemoteConnectionRegistry,
    createControllerRoutedTaskService,
    resolveBotProjectConnection,
  };
}
