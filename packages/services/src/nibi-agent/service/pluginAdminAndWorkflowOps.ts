import {
  nibiPluginsAuditResultSchema,
  nibiPluginsCancelOperationResultSchema,
  nibiPluginsConfigureResultSchema,
  nibiPluginsConsentResultSchema,
  nibiPluginsDescribeResultSchema,
  nibiPluginsInstallResultSchema,
  nibiPluginsMarketplaceMutationResultSchema,
  nibiPluginsOverviewResultSchema,
  nibiPluginsResolveSuggestedReferenceResultSchema,
  nibiPluginsRestoreBuiltinResultSchema,
  nibiPluginsSetEnabledResultSchema,
  nibiPluginsUninstallResultSchema,
  nibiPluginsValidateResultSchema,
  nibiPluginsWorkspaceTrustResultSchema,
  nibiProtocolMethods,
  nibiWorkflowsDeleteResultSchema,
  nibiWorkflowsForRunResultSchema,
  nibiWorkflowsGetResultSchema,
  nibiWorkflowsListResultSchema,
  nibiWorkflowsMoveResultSchema,
  nibiWorkflowsRunsResultSchema,
  nibiWorkflowsSaveResultSchema,
  nibiWorkflowsUpdateMetaResultSchema,
  type NibiTaskMode,
} from "@nibi/shared";
import type {
  INibiAgentService,
  NibiAgentAddPluginMarketplaceParams,
  NibiAgentAutomationIdParams,
  NibiAgentCancelPluginOperationParams,
  NibiAgentConfigurePluginParams,
  NibiAgentCreateAutomationParams,
  NibiAgentDeleteAutomationRunParams,
  NibiAgentDeleteSavedWorkflowParams,
  NibiAgentDescribePluginParams,
  NibiAgentFindSavedWorkflowForRunParams,
  NibiAgentGetSavedWorkflowParams,
  NibiAgentInstallPluginParams,
  NibiAgentListSavedWorkflowRunsParams,
  NibiAgentListSavedWorkflowsParams,
  NibiAgentMoveSavedWorkflowParams,
  NibiAgentPluginConsentParams,
  NibiAgentPluginViewParams,
  NibiAgentPluginWorkspaceTrustParams,
  NibiAgentPluginsAuditParams,
  NibiAgentRemovePluginMarketplaceParams,
  NibiAgentResetPluginConfigParams,
  NibiAgentResolveSuggestedPluginReferenceParams,
  NibiAgentRestoreBuiltinPluginParams,
  NibiAgentSaveSavedWorkflowFromRunParams,
  NibiAgentSetAutomationEnabledParams,
  NibiAgentSetPluginEnabledParams,
  NibiAgentUninstallPluginParams,
  NibiAgentUpdateAutomationParams,
  NibiAgentUpdatePluginMarketplaceParams,
  NibiAgentUpdatePluginParams,
  NibiAgentUpdateSavedWorkflowMetaParams,
  NibiAgentValidatePluginParams,
  NibiAgentWorkspaceTarget,
} from "../nibiAgent.js";
import type { ClientPoolOps } from "./clientPool.js";
import { buildWorkspaceRef, savedWorkflowScopeParam } from "./helpers.js";
import type { SessionEventRouterOps } from "./sessionEventRouter.js";
import {
  PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS,
  PLUGIN_OPERATION_CANCEL_REQUEST_TIMEOUT_MS,
  type NibiAgentRuntimeState,
} from "./types.js";

export type PluginAdminAndWorkflowPublicOps = Pick<
  INibiAgentService,
  | "listSavedWorkflows"
  | "getSavedWorkflow"
  | "updateSavedWorkflowMeta"
  | "deleteSavedWorkflow"
  | "listSavedWorkflowRuns"
  | "moveSavedWorkflow"
  | "saveSavedWorkflowFromRun"
  | "findSavedWorkflowForRun"
  | "resolveSuggestedPluginReference"
  | "onDynamicPluginOperationProgress"
  | "getPluginsOverview"
  | "getPluginsAudit"
  | "addPluginMarketplace"
  | "removePluginMarketplace"
  | "updatePluginMarketplace"
  | "installPlugin"
  | "cancelPluginOperation"
  | "uninstallPlugin"
  | "updatePlugin"
  | "restoreBuiltinPlugin"
  | "configurePlugin"
  | "resetPluginConfig"
  | "validatePlugin"
  | "describePlugin"
  | "setPluginEnabled"
  | "setPluginConsent"
  | "setPluginWorkspaceTrust"
  | "listAutomations"
  | "listAllAutomations"
  | "createAutomation"
  | "updateAutomation"
  | "deleteAutomation"
  | "setAutomationEnabled"
  | "restartAutomation"
  | "runAutomationNow"
  | "listAutomationRuns"
  | "deleteAutomationRun"
>;

export function createPluginAdminAndWorkflowOps(
  state: NibiAgentRuntimeState,
  deps: {
    clientPool: Pick<
      ClientPoolOps,
      "resolveSavedWorkflowCarrier" | "getReadOnlyClient" | "getPluginManagementClient"
    >;
    eventRouter: Pick<SessionEventRouterOps, "getPluginOperationProgressEmitter">;
  },
): PluginAdminAndWorkflowPublicOps {
  return {
    // 已保存工作流的 GUI 中枢：与 Skill catalog 同一条
    // workspace agent client 路径；文件在 workspace 里，远程 workspace 就在远端进程里扫。
    // 全局档：载体由 resolveSavedWorkflowCarrier 选，
    // `scope` 只在有定义时下推。
    async listSavedWorkflows(params: NibiAgentListSavedWorkflowsParams) {
      const { client, workspace } = await deps.clientPool.resolveSavedWorkflowCarrier(params);
      return client.request(
        nibiProtocolMethods.workflowsList,
        { workspace, ...savedWorkflowScopeParam(params) },
        nibiWorkflowsListResultSchema,
      );
    },

    async getSavedWorkflow(params: NibiAgentGetSavedWorkflowParams) {
      const { client, workspace } = await deps.clientPool.resolveSavedWorkflowCarrier(params);
      return client.request(
        nibiProtocolMethods.workflowsGet,
        { workspace, name: params.name, ...savedWorkflowScopeParam(params) },
        nibiWorkflowsGetResultSchema,
      );
    },

    async updateSavedWorkflowMeta(params: NibiAgentUpdateSavedWorkflowMetaParams) {
      const { client, workspace } = await deps.clientPool.resolveSavedWorkflowCarrier(params);
      return client.request(
        nibiProtocolMethods.workflowsUpdateMeta,
        { workspace, name: params.name, meta: params.meta, ...savedWorkflowScopeParam(params) },
        nibiWorkflowsUpdateMetaResultSchema,
      );
    },

    async deleteSavedWorkflow(params: NibiAgentDeleteSavedWorkflowParams) {
      const { client, workspace } = await deps.clientPool.resolveSavedWorkflowCarrier(params);
      return client.request(
        nibiProtocolMethods.workflowsDelete,
        { workspace, name: params.name, ...savedWorkflowScopeParam(params) },
        nibiWorkflowsDeleteResultSchema,
      );
    },

    async listSavedWorkflowRuns(params: NibiAgentListSavedWorkflowRunsParams) {
      const { client, workspace } = await deps.clientPool.resolveSavedWorkflowCarrier(params);
      return client.request(
        nibiProtocolMethods.workflowsRuns,
        {
          workspace,
          ...(params.name === undefined ? {} : { name: params.name }),
          limit: params.limit,
          ...savedWorkflowScopeParam(params),
        },
        nibiWorkflowsRunsResultSchema,
      );
    },

    // 把全局档搬回项目档（只此一向）：
    // `workspace` 必带，既是载体又是目标项目（协议处理器据它算项目根），因此走
    // getReadOnlyClient(params) 直通，不经全局载体选择。
    async moveSavedWorkflow(params: NibiAgentMoveSavedWorkflowParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.workflowsMove,
        { workspace: buildWorkspaceRef(params), name: params.name },
        nibiWorkflowsMoveResultSchema,
      );
    },

    // 完成卡的「直接保存」（docs/dynamic-workflow/transcript-and-notifications.md）：必须打到
    // **这次 run 所属 workspace** 的 agent client——脚本从那个进程的 journal 里读，全局档也一样
    // （落点由 agent 按 scope 算，与载体无关）。因此走 getReadOnlyClient 直通，不经全局载体选择。
    async saveSavedWorkflowFromRun(params: NibiAgentSaveSavedWorkflowFromRunParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.workflowsSave,
        {
          workspace: buildWorkspaceRef(params),
          runId: params.runId,
          name: params.name,
          meta: params.meta,
          ...(params.scope === undefined ? {} : { scope: params.scope }),
          ...(params.overwrite === undefined ? {} : { overwrite: params.overwrite }),
        },
        nibiWorkflowsSaveResultSchema,
      );
    },

    async findSavedWorkflowForRun(params: NibiAgentFindSavedWorkflowForRunParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.workflowsForRun,
        {
          workspace: buildWorkspaceRef(params),
          runId: params.runId,
          ...(params.candidates === undefined ? {} : { candidates: [...params.candidates] }),
        },
        nibiWorkflowsForRunResultSchema,
      );
    },

    async resolveSuggestedPluginReference(params: NibiAgentResolveSuggestedPluginReferenceParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsResolveSuggestedReference,
        {
          workspace: buildWorkspaceRef(params),
          stableId: params.stableId,
          operationId: params.operationId,
          clientMode: params.clientMode,
          deliveryKind: params.deliveryKind,
        },
        nibiPluginsResolveSuggestedReferenceResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    onDynamicPluginOperationProgress(operationId: string) {
      return (listener) =>
        deps.eventRouter.getPluginOperationProgressEmitter(operationId).event(listener);
    },

    async getPluginsOverview(params: NibiAgentPluginViewParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsOverview,
        {
          workspace: buildWorkspaceRef(params),
          ...(params.configScope ? { configScope: params.configScope } : {}),
        },
        nibiPluginsOverviewResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async getPluginsAudit(params: NibiAgentPluginsAuditParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      // 审计查询是纯本地读：走默认协议超时即可，不需要市场 I/O 的 5 分钟预算。
      return client.request(
        nibiProtocolMethods.pluginsAudit,
        {
          workspace: buildWorkspaceRef(params),
          ...(params.pluginId ? { pluginId: params.pluginId } : {}),
          ...(params.limit ? { limit: params.limit } : {}),
        },
        nibiPluginsAuditResultSchema,
      );
    },

    async addPluginMarketplace(params: NibiAgentAddPluginMarketplaceParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsMarketplaceAdd,
        {
          workspace: buildWorkspaceRef(params),
          source: params.source,
          ...(params.dryRun !== undefined ? { dryRun: params.dryRun } : {}),
          ...(params.operationId ? { operationId: params.operationId } : {}),
        },
        nibiPluginsMarketplaceMutationResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async removePluginMarketplace(params: NibiAgentRemovePluginMarketplaceParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsMarketplaceRemove,
        {
          workspace: buildWorkspaceRef(params),
          marketplace: params.marketplace,
        },
        nibiPluginsMarketplaceMutationResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async updatePluginMarketplace(params: NibiAgentUpdatePluginMarketplaceParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsMarketplaceUpdate,
        {
          workspace: buildWorkspaceRef(params),
          ...(params.marketplace ? { marketplace: params.marketplace } : {}),
          ...(params.operationId ? { operationId: params.operationId } : {}),
        },
        nibiPluginsMarketplaceMutationResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async installPlugin(params: NibiAgentInstallPluginParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsInstall,
        {
          workspace: buildWorkspaceRef(params),
          pluginName: params.pluginName,
          marketplace: params.marketplace,
          ...(params.scope ? { scope: params.scope } : {}),
          ...(params.dryRun !== undefined ? { dryRun: params.dryRun } : {}),
          ...(params.operationId ? { operationId: params.operationId } : {}),
        },
        nibiPluginsInstallResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async cancelPluginOperation(params: NibiAgentCancelPluginOperationParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsCancelOperation,
        { operationId: params.operationId },
        nibiPluginsCancelOperationResultSchema,
        { timeoutMs: PLUGIN_OPERATION_CANCEL_REQUEST_TIMEOUT_MS },
      );
    },

    async uninstallPlugin(params: NibiAgentUninstallPluginParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsUninstall,
        {
          workspace: buildWorkspaceRef(params),
          ...(params.pluginId ? { pluginId: params.pluginId } : {}),
          ...(params.pluginName ? { pluginName: params.pluginName } : {}),
          ...(params.marketplace ? { marketplace: params.marketplace } : {}),
          ...(params.removeCache !== undefined ? { removeCache: params.removeCache } : {}),
        },
        nibiPluginsUninstallResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async updatePlugin(params: NibiAgentUpdatePluginParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsUpdate,
        {
          workspace: buildWorkspaceRef(params),
          ...(params.pluginId ? { pluginId: params.pluginId } : {}),
          ...(params.marketplace ? { marketplace: params.marketplace } : {}),
        },
        nibiPluginsInstallResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async restoreBuiltinPlugin(params: NibiAgentRestoreBuiltinPluginParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsRestoreBuiltin,
        {
          workspace: buildWorkspaceRef(params),
          pluginId: params.pluginId,
        },
        nibiPluginsRestoreBuiltinResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async configurePlugin(params: NibiAgentConfigurePluginParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsConfigure,
        {
          workspace: buildWorkspaceRef(params),
          pluginId: params.pluginId,
          options: params.options,
          ...(params.clearOptionKeys?.length ? { clearOptionKeys: params.clearOptionKeys } : {}),
          ...(params.scope ? { scope: params.scope } : {}),
          ...(params.dryRun !== undefined ? { dryRun: params.dryRun } : {}),
        },
        nibiPluginsConfigureResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async resetPluginConfig(params: NibiAgentResetPluginConfigParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsResetConfig,
        {
          workspace: buildWorkspaceRef(params),
          pluginId: params.pluginId,
          ...(params.scope ? { scope: params.scope } : {}),
        },
        nibiPluginsConfigureResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async validatePlugin(params: NibiAgentValidatePluginParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsValidate,
        {
          workspace: buildWorkspaceRef(params),
          ...(params.pluginName ? { pluginName: params.pluginName } : {}),
          ...(params.marketplace ? { marketplace: params.marketplace } : {}),
          ...(params.source ? { source: params.source } : {}),
        },
        nibiPluginsValidateResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async describePlugin(params: NibiAgentDescribePluginParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsDescribe,
        {
          workspace: buildWorkspaceRef(params),
          marketplace: params.marketplace,
          pluginName: params.pluginName,
        },
        nibiPluginsDescribeResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async setPluginEnabled(params: NibiAgentSetPluginEnabledParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsSetEnabled,
        {
          workspace: buildWorkspaceRef(params),
          pluginId: params.pluginId,
          enabled: params.enabled,
          ...(params.operationId ? { operationId: params.operationId } : {}),
          ...(params.scope ? { scope: params.scope } : {}),
        },
        nibiPluginsSetEnabledResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async setPluginConsent(params: NibiAgentPluginConsentParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsConsent,
        {
          workspace: buildWorkspaceRef(params),
          pluginId: params.pluginId,
          granted: params.granted,
        },
        nibiPluginsConsentResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async setPluginWorkspaceTrust(params: NibiAgentPluginWorkspaceTrustParams) {
      const client = await deps.clientPool.getPluginManagementClient();
      return client.request(
        nibiProtocolMethods.pluginsWorkspaceTrust,
        {
          workspace: buildWorkspaceRef(params),
          pluginRoot: params.pluginRoot,
          declarationDigest: params.declarationDigest,
          trusted: params.trusted,
        },
        nibiPluginsWorkspaceTrustResultSchema,
        { timeoutMs: PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS },
      );
    },

    async listAutomations(params: NibiAgentWorkspaceTarget) {
      return state.automationService.list(params);
    },

    async listAllAutomations() {
      return state.automationService.list();
    },

    async createAutomation(params: NibiAgentCreateAutomationParams) {
      return state.automationService.create({
        projectId: params.projectId,
        title: params.title,
        cronExpr: params.cronExpr,
        relativeDelayMinutes: params.relativeDelayMinutes,
        prompt: params.prompt,
        modelSelection: params.modelSelection,
        mode: params.mode as NibiTaskMode | undefined,
        workspacePath: params.workspacePath,
        workspaceIdentity: params.workspaceIdentity,
        recurring: params.recurring ?? true,
        maxRuns: params.maxRuns,
        endAt: params.endAt,
        scheduleRule: params.scheduleRule,
      });
    },

    async updateAutomation(params: NibiAgentUpdateAutomationParams) {
      return state.automationService.update(
        params.automationId,
        {
          title: params.title,
          cronExpr: params.cronExpr,
          prompt: params.prompt,
          modelSelection: params.modelSelection,
          mode: params.mode === null ? null : (params.mode as NibiTaskMode | undefined),
          recurring: params.recurring,
          maxRuns: params.maxRuns,
          endAt: params.endAt,
          scheduleRule: params.scheduleRule,
          scheduleEditedByUser: params.scheduleEditedByUser,
        },
        // 归属校验：写操作必须限定在调用方当前 workspace，禁止跨 workspace 越权。
        {
          workspacePath: params.workspacePath,
          workspaceIdentity: params.workspaceIdentity,
        },
      );
    },

    async deleteAutomation(params: NibiAgentAutomationIdParams) {
      await state.automationService.delete(params.automationId, {
        workspacePath: params.workspacePath,
        workspaceIdentity: params.workspaceIdentity,
      });
    },

    async setAutomationEnabled(params: NibiAgentSetAutomationEnabledParams) {
      return state.automationService.setEnabled(params.automationId, params.enabled, {
        workspacePath: params.workspacePath,
        workspaceIdentity: params.workspaceIdentity,
      });
    },

    async restartAutomation(params: NibiAgentAutomationIdParams) {
      return state.automationService.restart(params.automationId, {
        workspacePath: params.workspacePath,
        workspaceIdentity: params.workspaceIdentity,
      });
    },

    async runAutomationNow(params: NibiAgentAutomationIdParams) {
      const dispatch = state.options?.onAutomationManualRunRequested;
      if (!dispatch) {
        // runNow 会先写 manual run 并占用 single-flight claim；dispatcher
        // 缺失是同步可判定的配置错误，必须在认领前失败，不能依赖 stale 崩溃回收。
        throw new Error("Automation immediate dispatcher is unavailable.");
      }
      const claimed = await state.automationService.runNow(params.automationId, {
        workspacePath: params.workspacePath,
        workspaceIdentity: params.workspaceIdentity,
      });
      if (!claimed) {
        // single-flight 已拒绝重复运行时，旧的空成功返回会被 UI 误判为
        // 新 run 已入队，导致每次重复点击都展示一次“已触发”。
        return { status: "duplicate" as const };
      }
      await dispatch(claimed);
      return { status: "queued" as const };
    },

    async listAutomationRuns(params: NibiAgentAutomationIdParams) {
      return state.automationService.listRuns(params.automationId, {
        workspacePath: params.workspacePath,
        workspaceIdentity: params.workspaceIdentity,
      });
    },

    async deleteAutomationRun(params: NibiAgentDeleteAutomationRunParams) {
      return state.automationService.deleteRun(params.runId, {
        workspacePath: params.workspacePath,
        workspaceIdentity: params.workspaceIdentity,
      });
    },
  };
}
