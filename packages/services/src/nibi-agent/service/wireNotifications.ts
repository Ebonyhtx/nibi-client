import {
  isRemoteWorkspaceIdentity,
  localTtftFactsSchema,
  nibiComputerUseOperationEventSchema,
  nibiMcpResourceSamplesSchema,
  nibiMcpTelemetryEventSchema,
  nibiPluginOperationProgressNotificationSchema,
  nibiProcessResourceSampleSchema,
  nibiProtocolMethods,
  nibiProtocolNotifications,
  nibiProviderRuntimeHeadersCancelledSchema,
  nibiSessionEventSchema,
  nibiStateUpdatedNotificationSchema,
  nibiToolExecResourceSchema,
  resolveWorkspaceKey,
  type NibiSessionEvent,
  type NibiStateUpdatedNotification,
  type ProcessResourceCliLane,
} from "@nibi/shared";
import { pluginUiToolResultNotificationSchema } from "@nibi/shared/mcp-apps";
import {
  conversationTelemetryFactSchema,
  conversationTopicWireCandidateSchema,
  cuaPermissionObservationSchema,
  sessionsIndexTopicWireCandidateSchema,
  V4_NOTIFICATIONS,
  workspaceConfigTopicWireCandidateSchema,
} from "@nibi/shared/nibi-protocol-v4";
import type { NibiAgentWorkspaceTarget } from "../nibiAgent.js";
import type { NibiProtocolClient } from "../nibiProtocolClient.js";
import { providerRuntimeHeadersRequestKey } from "./helpers.js";
import type { ProviderAuthAndPreferencesOps } from "./providerAuthAndPreferences.js";
import { logger, type NibiAgentRuntimeState } from "./types.js";

export function attachClientNotificationRouter(
  state: NibiAgentRuntimeState,
  deps: {
    authOps: Pick<ProviderAuthAndPreferencesOps, "cancelProviderRuntimeHeaders">;
    handleSessionEvent: (workspace: NibiAgentWorkspaceTarget, event: NibiSessionEvent) => void;
    handleStateUpdated: (
      workspace: NibiAgentWorkspaceTarget,
      notification: NibiStateUpdatedNotification,
    ) => void;
  },
  client: NibiProtocolClient,
  workspace: NibiAgentWorkspaceTarget,
  lane: ProcessResourceCliLane,
) {
  return client.onNotification((message) => {
    if (message.method === nibiProtocolNotifications.providerRuntimeHeadersCancelled) {
      const parsed = nibiProviderRuntimeHeadersCancelledSchema.safeParse(message.params);
      if (
        !parsed.success ||
        resolveWorkspaceKey(parsed.data.workspace) !== resolveWorkspaceKey(workspace)
      )
        return;
      const key = providerRuntimeHeadersRequestKey({
        ...workspace,
        sessionId: parsed.data.sessionId,
        requestId: parsed.data.requestId,
      });
      const pending = state.pendingProviderRuntimeHeaders.get(key);
      // 旧 client 或同路径不同 identity 的取消不能删除新 runtime/其他工作区的请求。
      if (pending?.client === client) deps.authOps.cancelProviderRuntimeHeaders(key, pending);
      return;
    }
    if (message.method === nibiProtocolNotifications.processResourceSample) {
      const parsed = nibiProcessResourceSampleSchema.safeParse(message.params);
      if (parsed.success) {
        state.processResourceSampleEmitter.fire({ ...parsed.data, lane });
      } else {
        logger.debug(undefined, "丢弃无效 Nibi CLI 资源样本", {
          issues: parsed.error.issues.map((issue) => ({
            code: issue.code,
            path: issue.path.join("."),
          })),
        });
      }
      return;
    }

    if (message.method === nibiProtocolNotifications.toolExecResource) {
      const parsed = nibiToolExecResourceSchema.safeParse(message.params);
      if (parsed.success) state.toolExecResourceEmitter.fire(parsed.data);
      return;
    }
    if (message.method === nibiProtocolNotifications.mcpResourceSamples) {
      const parsed = nibiMcpResourceSamplesSchema.safeParse(message.params);
      if (parsed.success) state.mcpResourceSamplesEmitter.fire(parsed.data);
      else logger.debug(undefined, "丢弃无效 MCP 资源样本");
      return;
    }

    if (message.method === nibiProtocolNotifications.mcpTelemetry) {
      const parsed = nibiMcpTelemetryEventSchema.safeParse(message.params);
      if (parsed.success) {
        state.mcpTelemetryEmitter.fire(parsed.data);
      } else {
        logger.debug(undefined, "丢弃无效 Nibi CLI MCP 遥测事件", {
          issues: parsed.error.issues.map((issue) => ({
            code: issue.code,
            path: issue.path.join("."),
          })),
        });
      }
      return;
    }

    if (message.method === nibiProtocolNotifications.pluginOperationProgress) {
      const parsed = nibiPluginOperationProgressNotificationSchema.safeParse(message.params);
      if (parsed.success) {
        state.pluginOperationProgressEmitters.get(parsed.data.operationId)?.fire(parsed.data);
      } else {
        logger.warn(undefined, "丢弃无效 NIBI Protocol 插件操作进度", {
          issues: parsed.error.issues.map((issue) => ({
            code: issue.code,
            message: issue.message,
            path: issue.path.join("."),
          })),
        });
      }
      return;
    }

    if (message.method === nibiProtocolMethods.computerUseOperationEvent) {
      const parsed = nibiComputerUseOperationEventSchema.safeParse(message.params);
      if (parsed.success) {
        // v4 会话不会投影 legacy session/event，CUA 提示必须直接消费 runtime sideband，
        // 避免把两条独立事件流的 sequenceNumber/seq 混为同一顺序域。
        state.cuaOperationTurnTracker?.accept(workspace, parsed.data);
      } else {
        logger.warn(undefined, "丢弃无效 NIBI Protocol Computer Use operation event", {
          issues: parsed.error.issues.map((issue) => ({
            code: issue.code,
            message: issue.message,
            path: issue.path.join("."),
          })),
          workspaceKey: resolveWorkspaceKey(workspace),
        });
      }
      return;
    }

    if (message.method === "session/event") {
      const parsed = nibiSessionEventSchema.safeParse(message.params);
      if (parsed.success) {
        deps.handleSessionEvent(workspace, parsed.data);
      } else {
        const rawParams =
          typeof message.params === "object" && message.params !== null
            ? (message.params as Record<string, unknown>)
            : {};
        logger.warn(
          typeof rawParams.traceId === "string" ? rawParams.traceId : undefined,
          "丢弃无效 NIBI Protocol session event",
          {
            eventId: rawParams.eventId,
            issues: parsed.error.issues.map((issue) => ({
              code: issue.code,
              message: issue.message,
              path: issue.path.join("."),
            })),
            sessionId: rawParams.sessionId,
            type: rawParams.type,
          },
        );
      }
      return;
    }

    if (message.method === "state.updated") {
      const parsed = nibiStateUpdatedNotificationSchema.safeParse(message.params);
      if (parsed.success) {
        deps.handleStateUpdated(workspace, parsed.data);
      }
      return;
    }

    if (message.method === V4_NOTIFICATIONS.localTtftFacts) {
      const parsed = localTtftFactsSchema.safeParse(message.params);
      if (parsed.success && !workspace.remoteSessionId && !workspace.workspaceIdentity?.trim())
        state.localTtftFactsEmitter.fire({
          workspaceKey: resolveWorkspaceKey(workspace),
          facts: parsed.data,
        });
      return;
    }
    if (message.method === V4_NOTIFICATIONS.conversationTelemetryFact) {
      const parsed = conversationTelemetryFactSchema.safeParse(message.params);
      if (parsed.success) {
        state.conversationTelemetryFactEmitters
          .get(resolveWorkspaceKey(workspace))
          ?.fire(parsed.data);
      } else {
        // 严格丢弃未知字段，避免 CLI runtime 新字段未经审计穿透到 renderer reporter。
        logger.warn(undefined, "丢弃无效 v4 conversation telemetry fact", {
          issues: parsed.error.issues.map((issue) => ({
            code: issue.code,
            message: issue.message,
            path: issue.path.join("."),
          })),
          workspaceKey: resolveWorkspaceKey(workspace),
        });
      }
      return;
    }
    if (message.method === V4_NOTIFICATIONS.pluginUiToolResult) {
      const parsed = pluginUiToolResultNotificationSchema.safeParse(message.params);
      // 只接受当前本地 runtime；旧进程迟到结果和远程客户端不能在本窗口创建 UI。
      if (
        parsed.success &&
        !workspace.remoteSessionId &&
        !isRemoteWorkspaceIdentity(workspace.workspaceIdentity ?? "") &&
        state.activeClientsByWorkspaceKey.get(resolveWorkspaceKey(workspace))?.client === client
      ) {
        state.pluginUiToolResultEmitter.fire({
          ...parsed.data,
          workspacePath: workspace.workspacePath,
          ...(workspace.workspaceIdentity
            ? { workspaceIdentity: workspace.workspaceIdentity }
            : {}),
        });
      }
      return;
    }
    if (message.method === V4_NOTIFICATIONS.cuaPermissionObservation) {
      const parsed = cuaPermissionObservationSchema.safeParse(message.params);
      if (
        parsed.success &&
        !workspace.remoteSessionId &&
        !(workspace.workspaceIdentity && isRemoteWorkspaceIdentity(workspace.workspaceIdentity))
      ) {
        state.cuaPermissionObservationEmitter.fire({
          ...parsed.data,
          workspacePath: workspace.workspacePath,
          ...(workspace.workspaceIdentity
            ? { workspaceIdentity: workspace.workspaceIdentity }
            : {}),
        });
      } else if (!parsed.success) {
        // 原因：权限观察会触发 renderer 副作用，未知字段必须 fail closed，不能宽松透传。
        logger.warn(undefined, "丢弃无效 v4 CUA 权限观察", {
          issues: parsed.error.issues.map((issue) => ({
            code: issue.code,
            message: issue.message,
            path: issue.path.join("."),
          })),
          workspaceKey: resolveWorkspaceKey(workspace),
        });
      }
      return;
    }

    if (message.method === V4_NOTIFICATIONS.conversationFrame) {
      // 同一通知也载 sessions-index 帧，按 topic 前缀分流到列表 emitter
      // （否则会被 conversation schema 校验丢弃）。
      const topic = (message.params as { topic?: unknown } | null)?.topic;
      if (typeof topic === "string" && topic.startsWith("sessions-index/")) {
        const indexParsed = sessionsIndexTopicWireCandidateSchema.safeParse(message.params);
        if (indexParsed.success) {
          state.sessionsIndexFrameEmitters
            .get(resolveWorkspaceKey(workspace))
            ?.fire(indexParsed.data);
        } else {
          logger.warn(undefined, "丢弃无效 v4 sessions-index frame", {
            issues: indexParsed.error.issues.map((issue) => ({
              code: issue.code,
              message: issue.message,
              path: issue.path.join("."),
            })),
            workspaceKey: resolveWorkspaceKey(workspace),
          });
        }
        return;
      }
      if (typeof topic === "string" && topic.startsWith("workspace-config/")) {
        const configParsed = workspaceConfigTopicWireCandidateSchema.safeParse(message.params);
        if (configParsed.success) {
          state.workspaceConfigFrameEmitters
            .get(resolveWorkspaceKey(workspace))
            ?.fire(configParsed.data);
        } else {
          logger.warn(undefined, "丢弃无效 v4 workspace-config frame", {
            issues: configParsed.error.issues.map((issue) => ({
              code: issue.code,
              message: issue.message,
              path: issue.path.join("."),
            })),
            workspaceKey: resolveWorkspaceKey(workspace),
          });
        }
        return;
      }
      const parsed = conversationTopicWireCandidateSchema.safeParse(message.params);
      if (parsed.success) {
        state.conversationFrameEmitters.get(resolveWorkspaceKey(workspace))?.fire(parsed.data);
      } else {
        logger.warn(undefined, "丢弃无效 v4 conversation frame", {
          issues: parsed.error.issues.map((issue) => ({
            code: issue.code,
            message: issue.message,
            path: issue.path.join("."),
          })),
          workspaceKey: resolveWorkspaceKey(workspace),
        });
      }
      return;
    }
  });
}
