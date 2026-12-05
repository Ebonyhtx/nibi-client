import {
  NIBI_AGENT_PROVIDER,
  nibiMcpListResultSchema,
  nibiMcpReadResourceResultSchema,
  nibiMcpUiAppToolAcceptedResultSchema,
  nibiMcpUiCallToolResultSchema,
  nibiMcpUiCancelCallResultSchema,
  nibiMcpUiCloseInstanceResultSchema,
  nibiMcpUiListResourceTemplatesResultSchema,
  nibiMcpUiListResourcesResultSchema,
  nibiMcpUiOpenInstanceResultSchema,
  nibiMcpUiReadResourceResultSchema,
  nibiMcpUiRegisterAppToolsResultSchema,
  nibiMcpUiResourceSubscriptionResultSchema as mcpUiEmptyResultSchema,
  nibiMcpUiSamplingResultSchema,
  nibiMcpUiUnregisterAppToolsResultSchema,
  nibiPluginsListResultSchema,
  nibiPluginsListUiSurfacesResultSchema,
  nibiProcessChildProcessesResultSchema,
  nibiProtocolMethods,
  nibiSkillsReferenceCatalogResultSchema,
  resolveWorkspaceKey,
  type NibiProcessChildProcess,
} from "@nibi/shared";
import { MCP_APPS_SAMPLING_TRANSPORT_TIMEOUT_MS } from "@nibi/shared/mcp-apps";
import type {
  INibiAgentService,
  NibiAgentAppToolCallForUiParams,
  NibiAgentAppToolInstanceForUiParams,
  NibiAgentCallMcpToolForUiParams,
  NibiAgentCancelMcpToolCallForUiParams,
  NibiAgentListMcpResourcesForUiParams,
  NibiAgentListMcpServerStatusesParams,
  NibiAgentMcpResourceSubscriptionForUiParams,
  NibiAgentPluginReferenceCatalogParams,
  NibiAgentPluginViewParams,
  NibiAgentReadMcpResourceForUiParams,
  NibiAgentReadMcpResourceParams,
  NibiAgentRegisterAppToolsForUiParams,
  NibiAgentResolveAppToolCallForUiParams,
  NibiAgentSkillReferenceCatalogParams,
  NibiAgentWorkspaceTarget,
} from "../nibiAgent.js";
import { NibiAgentMcpStatusModeUnsupportedError } from "../nibiAgentErrors.js";
import { requestPluginReferenceCatalog } from "../pluginReferenceCatalogRequest.js";
import type { ClientPoolOps } from "./clientPool.js";
import {
  buildWorkspaceRef,
  getUnrecognizedTopLevelKeys,
  isProtocolRequestTimeout,
} from "./helpers.js";
import { CHILD_PROCESSES_REQUEST_TIMEOUT_MS, logger, type NibiAgentRuntimeState } from "./types.js";

export type McpUiAndResourcePublicOps = Pick<
  INibiAgentService,
  | "listMcpServerStatuses"
  | "listPlugins"
  | "getPluginReferenceCatalog"
  | "getSkillReferenceCatalog"
  | "openMcpUiInstance"
  | "validateMcpUiInstance"
  | "recycleMcpUiInstance"
  | "closeMcpUiInstance"
  | "readMcpResource"
  | "sampleMcpApp"
  | "cancelMcpAppSampling"
  | "callMcpToolForUi"
  | "cancelMcpToolCallForUi"
  | "readMcpResourceForUi"
  | "listMcpResourcesForUi"
  | "listMcpResourceTemplatesForUi"
  | "subscribeMcpResourceForUi"
  | "unsubscribeMcpResourceForUi"
  | "registerAppToolsForUi"
  | "unregisterAppToolsForUi"
  | "claimAppToolCallForUi"
  | "resolveAppToolCallForUi"
  | "listPluginUiSurfaces"
  | "collectLocalRuntimeChildProcesses"
>;

export function createMcpUiAndResourceOps(
  state: NibiAgentRuntimeState,
  deps: {
    clientPool: Pick<
      ClientPoolOps,
      "getMcpStatusClient" | "getPluginManagementClient" | "getReadOnlyClient"
    >;
  },
): McpUiAndResourcePublicOps {
  return {
    async listMcpServerStatuses(params: NibiAgentListMcpServerStatusesParams) {
      const requestMcpList = async (options?: { omitMcpServers?: boolean; omitMode?: boolean }) => {
        const client = await deps.clientPool.getMcpStatusClient();
        return client.request(
          nibiProtocolMethods.mcpList,
          {
            workspace: buildWorkspaceRef(params),
            ...(params.mcpServers !== undefined && !options?.omitMcpServers
              ? { mcpServers: params.mcpServers }
              : {}),
            ...(params.mode !== undefined && !options?.omitMode ? { mode: params.mode } : {}),
          },
          nibiMcpListResultSchema,
        );
      };
      try {
        return await requestMcpList();
      } catch (error) {
        const unrecognizedKeys = getUnrecognizedTopLevelKeys(error);
        if (params.mode === "status" && unrecognizedKeys.includes("mode")) {
          // 旧 Agent 不认识 status-only 时，省略 mode 重试会退回默认 connect，
          // 重新执行 replace 收敛并可能断开 UI 显式下发但旧 Agent 配置中不存在的 MCP；
          // 稳定错误码会跨 host RPC 保留，供 UI 停止不可能成功的轮询。
          logger.warn(undefined, "旧 Agent 不支持 MCP status-only，跳过会改变连接集合的兼容重试", {
            workspaceKey: resolveWorkspaceKey(params),
            workspacePath: params.workspacePath,
          });
          throw new NibiAgentMcpStatusModeUnsupportedError();
        }
        if (
          (params.mode !== undefined && unrecognizedKeys.includes("mode")) ||
          (params.mcpServers !== undefined && unrecognizedKeys.includes("mcpServers"))
        ) {
          const omitMode = unrecognizedKeys.includes("mode");
          const omitMcpServers = unrecognizedKeys.includes("mcpServers");
          logger.warn(undefined, "MCP 状态列表命中新旧协议兼容重试", {
            omittedKeys: [...(omitMode ? ["mode"] : []), ...(omitMcpServers ? ["mcpServers"] : [])],
            workspaceKey: resolveWorkspaceKey(params),
            workspacePath: params.workspacePath,
          });
          return await requestMcpList({
            omitMcpServers,
            omitMode,
          });
        }
        if (!isProtocolRequestTimeout(error, nibiProtocolMethods.mcpList)) {
          throw error;
        }
        logger.warn(undefined, "MCP 状态列表请求超时，重启无响应 agent 后重试一次", {
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
          message: error instanceof Error ? error.message : String(error),
        });
        return await requestMcpList();
      }
    },

    async listPlugins(params: NibiAgentPluginViewParams) {
      const requestPluginsList = async () => {
        const client = await deps.clientPool.getPluginManagementClient();
        // plugins/list 只读取本地 plugin metadata，与 mcp/list 一样走默认协议超时，
        // 这样 stale client 能在合理时间内触发回收并重试，而不是被 5 分钟市场 I/O 超时拖住。
        return client.request(
          nibiProtocolMethods.pluginsList,
          {
            workspace: buildWorkspaceRef(params),
            ...(params.configScope ? { configScope: params.configScope } : {}),
          },
          nibiPluginsListResultSchema,
        );
      };
      try {
        return await requestPluginsList();
      } catch (error) {
        if (!isProtocolRequestTimeout(error, nibiProtocolMethods.pluginsList)) {
          throw error;
        }
        logger.warn(undefined, "插件列表请求超时，重启无响应 agent 后重试一次", {
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
          message: error instanceof Error ? error.message : String(error),
        });
        // 插件列表只读取 CLI plugin metadata。若旧 agent 进程还活着但协议不回包，
        // 第一次 plugins/list 超时后不能继续复用 stale client。process manager 会在超时时回收该 client，
        // 这里对幂等的列表请求重试一次，让设置页可从重新拉起的 app-server 自动恢复。
        return await requestPluginsList();
      }
    },

    async getPluginReferenceCatalog(params: NibiAgentPluginReferenceCatalogParams) {
      // Plugin 引用 catalog 必须打到持有 session 记录的 workspace agent client
      // （getReadOnlyClient 优先复用 active client），不能走独立 plugin management 进程——
      // 那个进程没有任何 session，session-owned catalog 会永远查不到。
      const client = await deps.clientPool.getReadOnlyClient(params);
      return requestPluginReferenceCatalog(client, {
        workspace: buildWorkspaceRef(params),
        ...(params.sessionId ? { sessionId: params.sessionId } : {}),
      });
    },

    async getSkillReferenceCatalog(params: NibiAgentSkillReferenceCatalogParams) {
      // 与 Plugin 引用一样，Session 快照只存在于 workspace agent 进程；独立管理进程
      // 没有 resident Session，不能作为对话 authority。
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.skillsReferenceCatalog,
        {
          workspace: buildWorkspaceRef(params),
          ...(params.sessionId ? { sessionId: params.sessionId } : {}),
        },
        nibiSkillsReferenceCatalogResultSchema,
      );
    },

    async openMcpUiInstance(params) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.mcpUiOpenInstance,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          pluginId: params.pluginId,
          serverName: params.serverName,
          scopeId: params.scopeId,
          accountContext: params.accountContext,
          resourceUri: params.resourceUri,
          ownerWebContentsId: params.ownerWebContentsId,
        },
        nibiMcpUiOpenInstanceResultSchema,
      );
    },

    async validateMcpUiInstance(params) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      await client.request(
        nibiProtocolMethods.mcpUiValidateInstance,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          pluginId: params.pluginId,
          serverName: params.serverName,
          instance: params.instance,
        },
        mcpUiEmptyResultSchema,
      );
    },

    async recycleMcpUiInstance(params) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      const result = await client.request(
        nibiProtocolMethods.mcpUiCloseInstance,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          pluginId: params.pluginId,
          serverName: params.serverName,
          instance: params.instance,
          onlyIfIdle: true,
        },
        nibiMcpUiCloseInstanceResultSchema,
      );
      return result.closed;
    },

    async closeMcpUiInstance(params) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      await client.request(
        nibiProtocolMethods.mcpUiCloseInstance,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          pluginId: params.pluginId,
          serverName: params.serverName,
          instance: params.instance,
        },
        nibiMcpUiCloseInstanceResultSchema,
      );
    },

    async readMcpResource(params: NibiAgentReadMcpResourceParams) {
      // 与 Skill / Plugin 引用一样，session 冻结 catalog 只存在于 workspace agent 进程。
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.mcpReadResource,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          instance: params.instance,
          pluginId: params.pluginId,
          serverName: params.serverName,
          uri: params.uri,
        },
        nibiMcpReadResourceResultSchema,
      );
    },

    async sampleMcpApp(params) {
      const client = await deps.clientPool.getReadOnlyClient(params, "existing-only");
      const { workspacePath: _path, workspaceIdentity: _identity, ...bound } = params;
      const wire = { ...bound, workspace: buildWorkspaceRef(params) };
      try {
        return await client.request(
          nibiProtocolMethods.mcpUiSampling,
          wire,
          nibiMcpUiSamplingResultSchema,
          { timeoutMs: MCP_APPS_SAMPLING_TRANSPORT_TIMEOUT_MS },
        );
      } catch (error) {
        // 超时/通道失败只取消原调用，不能恢复 Agent 并重新发起采样。
        const { request: _request, ...cancelParams } = wire;
        void client
          .request(
            nibiProtocolMethods.mcpUiCancelSampling,
            cancelParams,
            nibiMcpUiCancelCallResultSchema,
          )
          .catch(() => undefined);
        throw error;
      }
    },

    async cancelMcpAppSampling(params) {
      const client = await deps.clientPool.getReadOnlyClient(params, "existing-only");
      const { workspacePath: _path, workspaceIdentity: _identity, ...bound } = params;
      return client.request(
        nibiProtocolMethods.mcpUiCancelSampling,
        { ...bound, workspace: buildWorkspaceRef(params) },
        nibiMcpUiCancelCallResultSchema,
      );
    },

    async callMcpToolForUi(params: NibiAgentCallMcpToolForUiParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.mcpUiCallTool,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          instance: params.instance,
          pluginId: params.pluginId,
          serverName: params.serverName,
          toolName: params.toolName,
          ...(params.arguments ? { arguments: params.arguments } : {}),
          callId: params.callId,
        },
        nibiMcpUiCallToolResultSchema,
      );
    },

    async cancelMcpToolCallForUi(params: NibiAgentCancelMcpToolCallForUiParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.mcpUiCancelCall,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          instance: params.instance,
          pluginId: params.pluginId,
          serverName: params.serverName,
          callId: params.callId,
        },
        nibiMcpUiCancelCallResultSchema,
      );
    },

    async readMcpResourceForUi(params: NibiAgentReadMcpResourceForUiParams) {
      // 与 callMcpToolForUi 同一进程：归属（pluginId ↔ serverName）、mimeType 白名单与 8 MiB 上限都在 agent 侧 fail closed。
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.mcpUiReadResource,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          instance: params.instance,
          pluginId: params.pluginId,
          serverName: params.serverName,
          uri: params.uri,
        },
        nibiMcpUiReadResourceResultSchema,
      );
    },

    async listMcpResourcesForUi(params: NibiAgentListMcpResourcesForUiParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.mcpUiListResources,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          instance: params.instance,
          pluginId: params.pluginId,
          serverName: params.serverName,
          ...(params.cursor ? { cursor: params.cursor } : {}),
        },
        nibiMcpUiListResourcesResultSchema,
      );
    },

    async listMcpResourceTemplatesForUi(params: NibiAgentListMcpResourcesForUiParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.mcpUiListResourceTemplates,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          instance: params.instance,
          pluginId: params.pluginId,
          serverName: params.serverName,
          ...(params.cursor ? { cursor: params.cursor } : {}),
        },
        nibiMcpUiListResourceTemplatesResultSchema,
      );
    },

    async subscribeMcpResourceForUi(params: NibiAgentMcpResourceSubscriptionForUiParams) {
      // 订阅登记在 agent 侧（按 server / uri 引用计数并随重连重放）；host 只转发身份三元组。
      const client = await deps.clientPool.getReadOnlyClient(params);
      await client.request(
        nibiProtocolMethods.mcpUiSubscribeResource,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          instance: params.instance,
          pluginId: params.pluginId,
          serverName: params.serverName,
          scopeId: params.scopeId,
          generation: params.generation,
          uri: params.uri,
        },
        mcpUiEmptyResultSchema,
      );
    },

    async unsubscribeMcpResourceForUi(params: NibiAgentMcpResourceSubscriptionForUiParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      await client.request(
        nibiProtocolMethods.mcpUiUnsubscribeResource,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          instance: params.instance,
          pluginId: params.pluginId,
          serverName: params.serverName,
          scopeId: params.scopeId,
          generation: params.generation,
          uri: params.uri,
        },
        mcpUiEmptyResultSchema,
      );
    },

    async registerAppToolsForUi(params: NibiAgentRegisterAppToolsForUiParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.mcpUiRegisterAppTools,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          instance: params.instance,
          pluginId: params.pluginId,
          serverName: params.serverName,
          scopeId: params.scopeId,
          generation: params.generation,
          tools: params.tools,
        },
        nibiMcpUiRegisterAppToolsResultSchema,
      );
    },

    async unregisterAppToolsForUi(params: NibiAgentAppToolInstanceForUiParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.mcpUiUnregisterAppTools,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          instance: params.instance,
          pluginId: params.pluginId,
          serverName: params.serverName,
          scopeId: params.scopeId,
          generation: params.generation,
        },
        nibiMcpUiUnregisterAppToolsResultSchema,
      );
    },

    async claimAppToolCallForUi(params: NibiAgentAppToolCallForUiParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.mcpUiClaimAppToolCall,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          instance: params.instance,
          pluginId: params.pluginId,
          serverName: params.serverName,
          scopeId: params.scopeId,
          generation: params.generation,
          callId: params.callId,
        },
        nibiMcpUiAppToolAcceptedResultSchema,
      );
    },

    async resolveAppToolCallForUi(params: NibiAgentResolveAppToolCallForUiParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.mcpUiResolveAppToolCall,
        {
          workspace: buildWorkspaceRef(params),
          sessionId: params.sessionId,
          instance: params.instance,
          pluginId: params.pluginId,
          serverName: params.serverName,
          scopeId: params.scopeId,
          generation: params.generation,
          callId: params.callId,
          ...(params.result ? { result: params.result } : {}),
          ...(params.error ? { error: params.error } : {}),
        },
        nibiMcpUiAppToolAcceptedResultSchema,
      );
    },

    async listPluginUiSurfaces(params: NibiAgentWorkspaceTarget) {
      // 面板只在已有会话时可打开，此时 workspace agent 必然存在；走 read-only client 读它解析好的清单，
      // 不用独立插件管理进程（那边没有本 workspace 的启停状态上下文，与 mcp/readResource 同理）。
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.pluginsListUiSurfaces,
        { workspace: buildWorkspaceRef(params) },
        nibiPluginsListUiSurfacesResultSchema,
      );
    },

    async collectLocalRuntimeChildProcesses(signal?: AbortSignal) {
      const managed = [
        state.processManager,
        state.pluginProcessManager,
        state.mcpStatusProcessManager,
      ]
        .flatMap((manager) => manager.listManagedProcesses())
        .filter(
          (runtime) => !runtime.client.isDisposed && !runtime.client.storageStartup.isWaiting,
        );
      return Promise.all(
        managed.map(async (runtime) => {
          let children: NibiProcessChildProcess[] = [];
          try {
            const result = await runtime.client.request(
              nibiProtocolMethods.processChildProcesses,
              {},
              nibiProcessChildProcessesResultSchema,
              { timeoutMs: CHILD_PROCESSES_REQUEST_TIMEOUT_MS, lifecycle: "observation", signal },
            );
            children = result.processes;
          } catch {
            // 旧 CLI 不认识该方法或 runtime 正忙：本轮该 Agent 的后代全部归 cli，不影响其它 runtime。
          }
          return {
            pid: runtime.pid,
            provider: NIBI_AGENT_PROVIDER,
            workspacePath: runtime.workspacePath,
            ...(runtime.lane ? { lane: runtime.lane } : {}),
            children,
          };
        }),
      );
    },
  };
}
