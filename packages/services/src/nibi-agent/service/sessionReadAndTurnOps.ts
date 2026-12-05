import { randomUUID } from "node:crypto";
import {
  nibiProtocolMethods,
  nibiProviderTestModelConnectivityResultSchema,
  nibiSessionCloseResultSchema,
  nibiSessionCompactResultSchema,
  nibiSessionEventsResultSchema,
  nibiSessionGoalResultSchema,
  nibiSessionMessagesResultSchema,
  nibiSessionReleaseUnderDirectoryResultSchema,
  nibiSessionSendResultSchema,
  nibiSessionStateSnapshotSchema,
  nibiWorkspaceCancelGenerateTextResultSchema,
  nibiWorkspaceGenerateTextResultSchema,
  nibiWorkspaceHookTrustGrantResultSchema,
  nibiWorkspacePresentationSchema,
  resolveWorkspaceKey,
  sessionDebugSnapshotSchema,
  type NibiSessionStateSnapshot,
  type NibiWorkspacePresentation,
  type TraceId,
} from "@nibi/shared";
import type {
  INibiAgentService,
  NibiAgentCompactParams,
  NibiAgentGenerateWorkspaceTextParams,
  NibiAgentGoalParams,
  NibiAgentGrantWorkspaceHookTrustParams,
  NibiAgentReadSessionEventsParams,
  NibiAgentReadSessionMessagesParams,
  NibiAgentReadSessionParams,
  NibiAgentReadWorkspacePresentationParams,
  NibiAgentSendPromptParams,
  NibiAgentSessionTarget,
  NibiAgentSetModeParams,
  NibiAgentSetModelParams,
  NibiAgentSetThoughtLevelParams,
  NibiAgentTestModelConnectivityParams,
  NibiAgentWorkspaceTarget,
} from "../nibiAgent.js";
import { collectBrowserAmbientContext } from "../nibiAgentBrowserAmbientContext.js";
import type { ClientPoolOps } from "./clientPool.js";
import {
  buildSessionCompactParams,
  buildSessionSendParams,
  buildWorkspaceRef,
  formatModelSelectionForLog,
  getSessionSendCompatFields,
  guardPluginPromptMentionsUsable,
  isClosedStdioTransportError,
} from "./helpers.js";
import type { ProviderAuthAndPreferencesOps } from "./providerAuthAndPreferences.js";
import { logger, SESSION_COMPACT_REQUEST_TIMEOUT_MS, type NibiAgentRuntimeState } from "./types.js";

export type SessionReadAndTurnPublicOps = Pick<
  INibiAgentService,
  | "readSession"
  | "readSessionMessages"
  | "readSessionDebug"
  | "readSessionEvents"
  | "readWorkspacePresentation"
  | "grantWorkspaceHookTrust"
  | "generateWorkspaceText"
  | "testModelConnectivity"
  | "sendPrompt"
  | "compactSession"
  | "goalSession"
  | "closeSession"
  | "releaseSessionsUnderDirectory"
  | "setModel"
  | "setThoughtLevel"
  | "setMode"
>;

export function createSessionReadAndTurnOps(
  state: NibiAgentRuntimeState,
  deps: {
    clientPool: Pick<
      ClientPoolOps,
      "getClient" | "getReadOnlyClient" | "invalidateWorkspaceClient"
    >;
    authOps: Pick<ProviderAuthAndPreferencesOps, "ensureAccountProviderConfigSynced">;
    rememberSessionTrace: (
      target: NibiAgentSessionTarget,
      snapshot: NibiSessionStateSnapshot,
    ) => TraceId | undefined;
    getSessionTraceId: (target: NibiAgentSessionTarget) => TraceId | undefined;
  },
): SessionReadAndTurnPublicOps {
  return {
    async readSession(params: NibiAgentReadSessionParams) {
      const client = await deps.clientPool.getReadOnlyClient(params, params.runtimePolicy);
      // task-index 为补正文索引调用 readSession 时，默认策略会在 runtime
      // 已被回收后重新拉起 Agent；这条观察路径不应改变 session 生命周期。只有显式
      // 的普通读取才同步 provider registry，existing-only 读取必须保持纯观察语义。
      if (params.runtimePolicy !== "existing-only") {
        await deps.authOps.ensureAccountProviderConfigSynced({
          client,
          reason: "session_read",
          workspace: params,
        });
      }
      const snapshot = await client.request(
        nibiProtocolMethods.sessionRead,
        {
          sessionId: params.sessionId,
          deliveryKind: params.deliveryKind,
          messageLimit: params.messageLimit,
          afterSeq: params.afterSeq,
          contentProfile: params.contentProfile,
        },
        nibiSessionStateSnapshotSchema,
      );
      deps.rememberSessionTrace(params, snapshot);
      return snapshot;
    },

    async readSessionMessages(params: NibiAgentReadSessionMessagesParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      const result = await client.request(
        nibiProtocolMethods.sessionMessages,
        {
          sessionId: params.sessionId,
          afterMessageId: params.afterMessageId,
          limit: params.limit,
        },
        nibiSessionMessagesResultSchema,
      );
      return result.messages;
    },

    async readSessionDebug(params) {
      const client = await deps.clientPool.getReadOnlyClient(params, "existing-only");
      return client.request(
        nibiProtocolMethods.sessionDebug,
        { sessionId: params.sessionId },
        sessionDebugSnapshotSchema,
      );
    },

    async readSessionEvents(params: NibiAgentReadSessionEventsParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      const result = await client.request(
        nibiProtocolMethods.sessionEvents,
        {
          sessionId: params.sessionId,
          afterSeq: params.afterSeq,
          limit: params.limit,
        },
        nibiSessionEventsResultSchema,
      );
      return result.events;
    },

    async readWorkspacePresentation(params: NibiAgentReadWorkspacePresentationParams) {
      const startedAt = Date.now();
      logger.info(undefined, "开始请求 NIBI Protocol workspace/readPresentation", {
        workspaceKey: resolveWorkspaceKey(params),
        workspacePath: params.workspacePath,
      });
      try {
        let presentation: NibiWorkspacePresentation | undefined;
        for (let attempt = 0; attempt < 2; attempt += 1) {
          const client = await deps.clientPool.getReadOnlyClient(params);
          try {
            await deps.authOps.ensureAccountProviderConfigSynced({
              client,
              reason: "workspace_read_presentation",
              workspace: params,
            });
            presentation = await client.request(
              nibiProtocolMethods.workspaceReadPresentation,
              { workspace: buildWorkspaceRef(params) },
              nibiWorkspacePresentationSchema,
            );
            break;
          } catch (error) {
            if (attempt > 0 || !isClosedStdioTransportError(error)) {
              throw error;
            }
            // 读取 workspace 状态时，配置更新可能正好重启该 workspace Agent。
            // 旧 client 已取得但尚未发送请求，stdio transport 就被关闭；只读请求重新获取
            // 当前 client 并重试一次，避免把生命周期竞态直接暴露给用户。
            logger.warn(
              undefined,
              "workspace/readPresentation 命中已关闭 transport，重新获取 Agent",
              {
                workspaceKey: resolveWorkspaceKey(params),
                workspacePath: params.workspacePath,
              },
            );
            const workspaceKey = resolveWorkspaceKey(params);
            if (state.activeClientsByWorkspaceKey.get(workspaceKey)?.client === client) {
              // transport.send 可能先观察到关闭，而 onClose 清理尚未执行；统一走 identity-
              // guarded invalidation，避免只删 active entry 却遗留 preference/model sync 状态。
              deps.clientPool.invalidateWorkspaceClient(workspaceKey, client);
            }
          }
        }
        if (!presentation) {
          throw new Error("NIBI Protocol workspace/readPresentation did not return a result");
        }
        logger.info(undefined, "NIBI Protocol workspace/readPresentation 完成", {
          durationMs: Date.now() - startedAt,
          slashCommandCount: presentation.slashCommands.length,
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        return presentation;
      } catch (error) {
        logger.warn(undefined, "NIBI Protocol workspace/readPresentation 失败", {
          durationMs: Date.now() - startedAt,
          message: error instanceof Error ? error.message : String(error),
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        throw error;
      }
    },

    async grantWorkspaceHookTrust(params: NibiAgentGrantWorkspaceHookTrustParams) {
      // 没有 task 时仍允许显式预信任，但只启动 read-only Agent 控制面；不能为了
      // Settings 操作伪造 session，也不能要求 provider/model 已就绪。
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.workspaceHookTrustGrant,
        {
          workspace: buildWorkspaceRef(params),
          bundleDigest: params.bundleDigest,
          hookDeclarationDigest: params.hookDeclarationDigest,
        },
        nibiWorkspaceHookTrustGrantResultSchema,
      );
    },

    async generateWorkspaceText(params: NibiAgentGenerateWorkspaceTextParams) {
      const client = await deps.clientPool.getClient(params);
      // Worker 自己读取 Nibi Built-in / Personal Config；Host 只在执行前确保账号状态形成的
      // Account Config Overlay 已同步，避免新进程先按旧套餐状态创建 Model。
      await deps.authOps.ensureAccountProviderConfigSynced({
        client,
        reason: "workspace_generate_text",
        workspace: params,
        refreshRegistry: true,
      });
      const operationId = params.signal ? randomUUID() : undefined;
      const cancel = () => {
        if (!operationId) return;
        void client
          .request(
            nibiProtocolMethods.workspaceCancelGenerateText,
            { operationId },
            nibiWorkspaceCancelGenerateTextResultSchema,
            { timeoutMs: 5_000 },
          )
          .catch((error: unknown) => {
            // 取消是 best-effort 控制面操作，失败不能覆盖调用方原本的 AbortError；
            // 保留 debug 轨迹用于区分“本地停止等待”和“CLI 已收到取消”。
            logger.debug(undefined, "workspace 模型请求取消通知失败", {
              operationId,
              workspaceKey: resolveWorkspaceKey(params),
              error: error instanceof Error ? error.message : String(error),
            });
          });
      };
      params.signal?.addEventListener("abort", cancel, { once: true });
      try {
        return await client.request(
          nibiProtocolMethods.workspaceGenerateText,
          {
            workspace: buildWorkspaceRef(params),
            selection: params.selection,
            ...(params.prompt ? { prompt: params.prompt } : {}),
            ...(params.messages ? { messages: params.messages } : {}),
            ...(params.tools ? { tools: params.tools } : {}),
            querySource: params.querySource,
            ...(params.maxOutputTokens ? { maxOutputTokens: params.maxOutputTokens } : {}),
            ...(operationId ? { operationId } : {}),
          },
          nibiWorkspaceGenerateTextResultSchema,
          // 不传 timeoutMs 时协议 client 默认 3 分钟超时会对 thinking 模型的长请求
          // 先于调用方自身 deadline 触发，并被 onRequestTimeout 误判 stale 杀进程。
          // 调用方显式传入 requestTimeoutMs（自身 deadline + 取消缓冲）时以其为准。
          {
            signal: params.signal,
            ...(params.requestTimeoutMs ? { timeoutMs: params.requestTimeoutMs } : {}),
          },
        );
      } finally {
        params.signal?.removeEventListener("abort", cancel);
      }
    },

    async testModelConnectivity(params: NibiAgentTestModelConnectivityParams) {
      const client = await deps.clientPool.getClient(params);
      await deps.authOps.ensureAccountProviderConfigSynced({
        client,
        reason: "provider_test_model_connectivity",
        workspace: params,
        refreshRegistry: true,
      });
      return client.request(
        nibiProtocolMethods.providerTestModelConnectivity,
        {
          workspace: buildWorkspaceRef(params),
          selection: params.selection,
        },
        nibiProviderTestModelConnectivityResultSchema,
        { signal: params.signal },
      );
    },

    async sendPrompt(params: NibiAgentSendPromptParams) {
      const startedAt = Date.now();
      const client = await deps.clientPool.getClient(params);
      // 插件引用门禁先于任何报文：未启用/不可用的插件引用在这里直接拒发。
      await guardPluginPromptMentionsUsable(client, params, params.content);
      await deps.authOps.ensureAccountProviderConfigSynced({
        client,
        reason: "session_send",
        workspace: params,
        refreshRegistry: true,
      });
      const sessionTraceId = params.sessionTraceId?.trim() || deps.getSessionTraceId(params);
      const logTraceId = sessionTraceId ?? params.inputId;
      const browserAmbientContext =
        params.browserAmbientContext ??
        (await collectBrowserAmbientContext(state.options?.browserControlExecutor, {
          sessionId: params.sessionId,
          workspacePath: params.workspacePath,
          ...(params.workspaceIdentity ? { workspaceIdentity: params.workspaceIdentity } : {}),
          ...(params.remoteSessionId ? { remoteSessionId: params.remoteSessionId } : {}),
          ...(params.clientMode ? { clientMode: params.clientMode } : {}),
        }));
      const protocolParams: NibiAgentSendPromptParams = {
        ...params,
        ...(browserAmbientContext ? { browserAmbientContext } : {}),
      };
      logger.info(logTraceId, "Nibi Agent session/send 开始", {
        attachmentCount: params.attachments?.length ?? 0,
        hasBrowserAmbientContext: browserAmbientContext !== undefined,
        inputId: params.inputId,
        queryId: params.queryId ?? null,
        sessionId: params.sessionId,
        sessionTraceId: sessionTraceId ?? null,
        textLength: params.content.length,
        workspaceKey: resolveWorkspaceKey(params),
        workspacePath: params.workspacePath,
      });
      try {
        const result = await client.request(
          nibiProtocolMethods.sessionSend,
          buildSessionSendParams(protocolParams),
          nibiSessionSendResultSchema,
        );
        logger.info(logTraceId, "Nibi Agent session/send ACK", {
          durationMs: Date.now() - startedAt,
          inputId: params.inputId,
          queryId: params.queryId ?? null,
          sessionId: params.sessionId,
          sessionTraceId: sessionTraceId ?? null,
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        return result;
      } catch (error) {
        const compatFields = getSessionSendCompatFields(error);
        if (compatFields.length > 0) {
          logger.warn(logTraceId, "Nibi Agent session/send 命中新旧协议兼容重试", {
            compatFields,
            durationMs: Date.now() - startedAt,
            sessionId: params.sessionId,
            workspaceKey: resolveWorkspaceKey(params),
            workspacePath: params.workspacePath,
          });
          return await client.request(
            nibiProtocolMethods.sessionSend,
            buildSessionSendParams(protocolParams, new Set(compatFields)),
            nibiSessionSendResultSchema,
          );
        }
        logger.warn(logTraceId, "Nibi Agent session/send 失败", {
          durationMs: Date.now() - startedAt,
          error: error instanceof Error ? error.message : String(error),
          inputId: params.inputId,
          queryId: params.queryId ?? null,
          sessionId: params.sessionId,
          sessionTraceId: sessionTraceId ?? null,
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        throw error;
      }
    },

    async compactSession(params: NibiAgentCompactParams) {
      const startedAt = Date.now();
      const client = await deps.clientPool.getClient(params);
      const sessionTraceId = deps.getSessionTraceId(params);
      logger.info(sessionTraceId ?? params.inputId, "NIBI Protocol session/compact 开始", {
        inputId: params.inputId,
        sessionId: params.sessionId,
        workspaceKey: resolveWorkspaceKey(params),
        workspacePath: params.workspacePath,
      });
      try {
        const result = await client.request(
          nibiProtocolMethods.sessionCompact,
          buildSessionCompactParams(params),
          nibiSessionCompactResultSchema,
          // compact 的模型维护态可能进入分钟级窗口；这里放宽的是 ACK 边界，
          // 终态仍由 session timeline / snapshot 推送，不能把它当作同步 compact 结果。
          { timeoutMs: SESSION_COMPACT_REQUEST_TIMEOUT_MS },
        );
        logger.info(sessionTraceId ?? params.inputId, "NIBI Protocol session/compact ACK", {
          durationMs: Date.now() - startedAt,
          inputId: params.inputId,
          sessionId: params.sessionId,
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        return result;
      } catch (error) {
        logger.warn(sessionTraceId ?? params.inputId, "NIBI Protocol session/compact 失败", {
          durationMs: Date.now() - startedAt,
          error: error instanceof Error ? error.message : String(error),
          inputId: params.inputId,
          sessionId: params.sessionId,
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        throw error;
      }
    },

    async goalSession(params: NibiAgentGoalParams) {
      const startedAt = Date.now();
      const client = await deps.clientPool.getClient(params);
      logger.info(params.inputId, "开始请求 NIBI Protocol session/goal", {
        action: params.action,
        hasObjective: Boolean(params.objective?.trim()),
        sessionId: params.sessionId,
        workspaceKey: resolveWorkspaceKey(params),
        workspacePath: params.workspacePath,
      });
      try {
        const result = await client.request(
          nibiProtocolMethods.sessionGoal,
          {
            sessionId: params.sessionId,
            inputId: params.inputId,
            action: params.action,
            objective: params.objective,
            expectedRevision: params.expectedRevision,
          },
          nibiSessionGoalResultSchema,
        );
        logger.info(params.inputId, "NIBI Protocol session/goal 完成", {
          action: params.action,
          durationMs: Date.now() - startedAt,
          messageCount: result.snapshot.messages.length,
          responseLength: result.response?.length ?? 0,
          sessionId: params.sessionId,
          startedTurn: result.startedTurn,
          status: result.snapshot.session.status,
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        return result;
      } catch (error) {
        logger.warn(params.inputId, "NIBI Protocol session/goal 失败", {
          action: params.action,
          durationMs: Date.now() - startedAt,
          message: error instanceof Error ? error.message : String(error),
          sessionId: params.sessionId,
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        throw error;
      }
    },

    async closeSession(
      params: NibiAgentSessionTarget & {
        expectedPersistence?: "deferred" | "immediate";
      },
    ): Promise<boolean> {
      // 关闭不得为"关闭"而拉起 CLI：没有驻留 runtime 时没有任何会话级连接可释放，
      // 拉起只会凭空新建一整套插件宿主子进程（2026-11-26 资源占用事故）。
      // 归档/切走路径会高频调用本方法，必须只作用于已经存在的进程。
      const client = state.processManager.getExistingClient(params);
      if (!client || client.isDisposed) return true;
      const result = await client.request(
        nibiProtocolMethods.sessionClose,
        {
          sessionId: params.sessionId,
          ...(params.expectedPersistence
            ? { expectedPersistence: params.expectedPersistence }
            : {}),
        },
        nibiSessionCloseResultSchema,
      );
      // 兼容尚未返回 closed 字段、但已成功执行普通 close 的 Agent。
      return result.closed ?? true;
    },

    async releaseSessionsUnderDirectory(
      params: NibiAgentWorkspaceTarget & { directory: string },
    ): Promise<{ released: string[]; busy: string[] }> {
      // 绝不为卸载拉起 CLI：没有进程时没有驻留会话。
      const client = state.processManager.getExistingClient(params);
      if (!client || client.isDisposed) return { released: [], busy: [] };
      return await client.request(
        nibiProtocolMethods.sessionReleaseUnderDirectory,
        { directory: params.directory },
        nibiSessionReleaseUnderDirectoryResultSchema,
      );
    },

    async setModel(params: NibiAgentSetModelParams) {
      const startedAt = Date.now();
      const client = await deps.clientPool.getClient(params);
      logger.info(undefined, "开始请求 NIBI Protocol session/setModel", {
        expectedRevision: params.expectedRevision ?? null,
        persistAsWorkspaceLastUsed: params.persistAsWorkspaceLastUsed ?? null,
        requestedModel: formatModelSelectionForLog(params.model),
        sessionId: params.sessionId,
        workspaceKey: resolveWorkspaceKey(params),
        workspacePath: params.workspacePath,
      });
      try {
        const snapshot = await client.request(
          nibiProtocolMethods.sessionSetModel,
          {
            sessionId: params.sessionId,
            model: params.model,
            expectedRevision: params.expectedRevision,
            persistAsWorkspaceLastUsed: params.persistAsWorkspaceLastUsed,
          },
          nibiSessionStateSnapshotSchema,
        );
        logger.info(undefined, "NIBI Protocol session/setModel 完成", {
          durationMs: Date.now() - startedAt,
          requestedModel: formatModelSelectionForLog(params.model),
          sessionId: params.sessionId,
          snapshotModel: formatModelSelectionForLog(snapshot.settings.model.current),
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        return snapshot;
      } catch (error) {
        logger.warn(undefined, "NIBI Protocol session/setModel 失败", {
          durationMs: Date.now() - startedAt,
          message: error instanceof Error ? error.message : String(error),
          requestedModel: formatModelSelectionForLog(params.model),
          sessionId: params.sessionId,
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        throw error;
      }
    },

    async setThoughtLevel(params: NibiAgentSetThoughtLevelParams) {
      const client = await deps.clientPool.getClient(params);
      return client.request(
        nibiProtocolMethods.sessionSetThoughtLevel,
        {
          sessionId: params.sessionId,
          thoughtLevel: params.thoughtLevel,
          expectedRevision: params.expectedRevision,
          persistAsWorkspaceLastUsed: params.persistAsWorkspaceLastUsed,
        },
        nibiSessionStateSnapshotSchema,
      );
    },

    async setMode(params: NibiAgentSetModeParams) {
      const client = await deps.clientPool.getClient(params);
      return client.request(
        nibiProtocolMethods.sessionSetMode,
        {
          sessionId: params.sessionId,
          mode: params.mode,
          expectedRevision: params.expectedRevision,
        },
        nibiSessionStateSnapshotSchema,
      );
    },
  };
}
