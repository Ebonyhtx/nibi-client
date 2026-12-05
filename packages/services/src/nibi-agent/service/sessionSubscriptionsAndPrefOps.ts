import type { AccountRequestAuthMaterial } from "#src/model-provider/accountRequestAuthService.js";
import {
  allowRequestVerificationHeaders,
  formatLogPrefix,
  nibiProtocolMethods,
  nibiSessionRuntimePreferencesResultSchema,
  nibiSessionSubscribeResultSchema,
  resolveWorkspaceKey,
  type LocalTtftFacts,
  type NibiSessionRuntimePreferencesResult,
} from "@nibi/shared";
import type {
  INibiAgentService,
  NibiAgentRespondProviderRuntimeHeadersParams,
  NibiAgentRespondSessionRuntimePreferencesParams,
  NibiAgentRuntimeLifecycleEvent,
  NibiAgentServiceEvent,
  NibiAgentSessionSubscribeParams,
  NibiAgentSessionTarget,
  NibiAgentWorkspaceTarget,
} from "../nibiAgent.js";
import { createBackgroundSessionEventCoalescer } from "../nibiSessionEventCoalescer.js";
import type { ClientPoolOps } from "./clientPool.js";
import {
  isProtocolMethodNotFound,
  providerRuntimeHeadersRequestKey,
  rememberBoundedEventId,
  sessionEventKey,
} from "./helpers.js";
import type { ProviderAuthAndPreferencesOps } from "./providerAuthAndPreferences.js";
import type { SessionEventRouterOps } from "./sessionEventRouter.js";
import {
  logger,
  SESSION_SUBSCRIBE_MAX_ATTEMPTS,
  SESSION_SUBSCRIBE_RETRY_BASE_DELAY_MS,
  SESSION_SUBSCRIBE_RETRY_MAX_DELAY_MS,
  type NibiAgentRuntimeState,
} from "./types.js";

export type SessionSubscriptionsAndPrefPublicOps = Pick<
  INibiAgentService,
  | "respondSessionRuntimePreferences"
  | "onDynamicWorkspaceProviderRuntimeHeadersCancelled"
  | "onDynamicSessionRuntimePreferencesRequest"
  | "respondProviderRuntimeHeaders"
  | "onDynamicProviderRuntimeHeadersRequest"
  | "onDynamicWorkspaceProviderRuntimeHeadersRequest"
  | "onDynamicSessionEvent"
  | "onDynamicConversationFrame"
  | "onDynamicLocalTtftFacts"
  | "onDynamicConversationTelemetryFact"
  | "onDynamicPluginUiToolResult"
  | "onDynamicCuaPermissionObservation"
  | "onDynamicSessionsIndexFrame"
  | "onDynamicWorkspaceConfigFrame"
  | "onDynamicProcessResourceSample"
  | "onDynamicToolExecResource"
  | "onDynamicMcpResourceSamples"
  | "onDynamicMcpTelemetry"
  | "onAgentRuntimeRestarted"
  | "onAgentRuntimeLifecycle"
  | "onAgentRuntimeExited"
>;

export function createSessionSubscriptionsAndPrefOps(
  state: NibiAgentRuntimeState,
  deps: {
    clientPool: Pick<ClientPoolOps, "getReadOnlyClient">;
    authOps: Pick<
      ProviderAuthAndPreferencesOps,
      "takePendingSessionRuntimePreferences" | "resolveAccountRequestAuth"
    >;
    eventRouter: SessionEventRouterOps;
  },
): SessionSubscriptionsAndPrefPublicOps {
  return {
    async respondSessionRuntimePreferences(
      params: NibiAgentRespondSessionRuntimePreferencesParams,
    ): Promise<void> {
      const pending = deps.authOps.takePendingSessionRuntimePreferences(params.requestId);
      if (!pending) {
        logger.warn(undefined, "运行时偏好响应找不到 pending 请求", {
          event: "nibi_agent.runtime_preferences.response_without_pending",
          module: "services.nibi_agent",
          requestId: params.requestId,
        });
        throw new Error(`NIBI session runtime preferences request not found: ${params.requestId}`);
      }
      const responseContext = {
        event: "nibi_agent.runtime_preferences.host_response_received",
        module: "services.nibi_agent",
        requestId: params.requestId,
        scope: pending.request.scope,
        sessionId: pending.request.sessionId,
        workspaceKey: pending.workspaceKey,
      };
      if (params.resolution.status === "failed") {
        logger.warn(undefined, "Host 返回运行时偏好失败", {
          ...responseContext,
          error: params.resolution.message,
        });
        await pending.client.respondError(pending.protocolRequestId, {
          code: -32603,
          message: params.resolution.message,
        });
        return;
      }
      let preferences: NibiSessionRuntimePreferencesResult;
      try {
        preferences = nibiSessionRuntimePreferencesResultSchema.parse(
          params.resolution.preferences,
        );
        // 远端组织态由远端 Host 读取；客户端设置回包不能覆盖本机目录事实。
        if (
          pending.request.scope === "runtime-materialization" &&
          state.options?.resolveSessionDirectories
        ) {
          preferences.additionalDirectories = await state.options.resolveSessionDirectories({
            ...pending.workspace,
            sessionId: pending.request.sessionId,
          });
        }
      } catch (error) {
        logger.warn(undefined, "Host 返回运行时偏好格式非法", {
          ...responseContext,
          error: error instanceof Error ? error.message : String(error),
        });
        await pending.client.respondError(pending.protocolRequestId, {
          code: -32603,
          message: error instanceof Error ? error.message : String(error),
        });
        return;
      }
      // 发送失败表示 transport 已关闭，不能误判为偏好校验失败并发送第二个响应。
      await pending.client.respond(pending.protocolRequestId, preferences);
      logger.info(undefined, "运行时偏好响应已回传 Agent", responseContext);
    },

    onDynamicWorkspaceProviderRuntimeHeadersCancelled(params: NibiAgentWorkspaceTarget) {
      const key = resolveWorkspaceKey(params);
      return (listener) =>
        deps.eventRouter
          .getSelfPruningEmitter(state.providerRuntimeHeadersCancelledEmitters, key)
          .event(listener);
    },

    onDynamicSessionRuntimePreferencesRequest() {
      return (listener) => {
        const disposable = state.sessionRuntimePreferencesRequestEmitter.event(listener);
        for (const pending of state.pendingSessionRuntimePreferences.values()) {
          listener(pending.request);
        }
        return disposable;
      };
    },

    async respondProviderRuntimeHeaders(
      params: NibiAgentRespondProviderRuntimeHeadersParams,
    ): Promise<void> {
      const key = providerRuntimeHeadersRequestKey(params);
      const pending = state.pendingProviderRuntimeHeaders.get(key);
      if (!pending) {
        throw new Error(`Nibi provider runtime headers request not found: ${params.requestId}`);
      }
      if (pending.responding) {
        throw new Error(
          `Nibi provider runtime headers response already pending: ${params.requestId}`,
        );
      }
      // 不能在等待账号 IO 前删除 pending，否则新合入的取消通知找不到请求；
      // 保留身份直到解析完成，同时避免 workspace/session 两个消费者重复应答。
      pending.responding = true;
      if (!params.response.headersApplied) {
        state.pendingProviderRuntimeHeaders.delete(key);
        await pending.client.respond(pending.protocolRequestId, {
          headersApplied: false,
          ...(params.response.errorMessage ? { errorMessage: params.response.errorMessage } : {}),
        });
        return;
      }
      let accountRequestAuth: AccountRequestAuthMaterial | undefined;
      try {
        accountRequestAuth = await deps.authOps.resolveAccountRequestAuth(pending.request);
      } catch (error) {
        if (state.pendingProviderRuntimeHeaders.get(key) !== pending) return;
        state.pendingProviderRuntimeHeaders.delete(key);
        logger.warn(undefined, "Nibi provider runtime headers 应用失败", {
          modelId: pending.request.modelSelection.modelId,
          providerId: pending.request.providerId,
          requestId: pending.request.requestId,
          sessionId: pending.request.sessionId,
          error: error instanceof Error ? error.message : String(error),
          workspaceKey: resolveWorkspaceKey(pending.request.workspace),
        });
        await pending.client.respond(pending.protocolRequestId, {
          headersApplied: false,
          errorMessage: error instanceof Error ? error.message : String(error),
        });
        return;
      }
      if (state.pendingProviderRuntimeHeaders.get(key) !== pending) return;
      state.pendingProviderRuntimeHeaders.delete(key);
      const requestHeaders = {
        ...accountRequestAuth?.headers,
      };
      Object.assign(
        requestHeaders,
        allowRequestVerificationHeaders(params.response.runtimeProviderHeaders ?? {}),
      );
      const requestAuth =
        accountRequestAuth?.apiKey || Object.keys(requestHeaders).length > 0
          ? {
              ...(accountRequestAuth?.apiKey ? { apiKey: accountRequestAuth.apiKey } : {}),
              ...(accountRequestAuth?.apiKeyId ? { apiKeyId: accountRequestAuth.apiKeyId } : {}),
              ...(accountRequestAuth?.accountScope
                ? { accountScope: accountRequestAuth.accountScope }
                : {}),
              ...(Object.keys(requestHeaders).length > 0 ? { headers: requestHeaders } : {}),
            }
          : undefined;
      await pending.client.respond(
        pending.protocolRequestId,
        requestAuth
          ? { headersApplied: true, requestAuth }
          : { headersApplied: false, errorMessage: "Provider request auth is missing" },
      );
      const logContext = {
        modelId: pending.request.modelSelection.modelId,
        providerId: pending.request.providerId,
        requestId: pending.request.requestId,
        sessionId: pending.request.sessionId,
        ...(params.response.errorMessage ? { error: params.response.errorMessage } : {}),
        workspaceKey: resolveWorkspaceKey(pending.request.workspace),
      };
      if (requestAuth) {
        logger.info(undefined, "Nibi provider runtime headers 已应用", logContext);
      } else {
        logger.warn(undefined, "Nibi provider runtime headers 应用失败", logContext);
      }
    },

    onDynamicProviderRuntimeHeadersRequest(params: NibiAgentSessionTarget) {
      return (listener) => {
        const emitter = deps.eventRouter.getSessionEmitter(params);
        const disposable = emitter.event((event) => {
          if (event.type !== "providerRuntimeHeaders.request") {
            return;
          }
          listener(event.request);
        });
        // Bug 原因：draft 首发会先启动 turn，再把新 sessionId 绑定到 React pane；
        // provider runtime headers 请求可能早于 pane 的 live 订阅，旧实现只 fire event，
        // 导致请求虽留在 pending map，请求校验消费者却永远收不到，真实模型请求无法发出。
        // 必须先注册 live listener，再补投递当前 session 的 pending 请求，封住前后两个窗口。
        const pendingSessionPrefix = `${sessionEventKey(params)}\u0000`;
        for (const [key, pending] of state.pendingProviderRuntimeHeaders) {
          if (key.startsWith(pendingSessionPrefix)) {
            listener(pending.request);
          }
        }
        return disposable;
      };
    },

    onDynamicWorkspaceProviderRuntimeHeadersRequest(params: NibiAgentWorkspaceTarget) {
      return (listener) => {
        const emitter = deps.eventRouter.getProviderRuntimeHeadersWorkspaceEmitter(params);
        const disposable = emitter.event((request) => {
          listener(request);
        });
        // Bug 原因（2026-08-16 web 远控卡死）：session 级入口要求订阅方知道 sessionId，
        // 而 web 远控新建的会话在桌面没有任何 pane，桌面侧无人订阅，headers 请求
        // 永远滞留 pending。workspace 级订阅与 session 级同语义：先注册 live listener，
        // 再按 workspaceKey 前缀补投 pending，封住请求先于订阅到达的窗口；
        // 隔离按 workspaceKey（identity 优先），禁止把远程同路径 workspace 的请求互投。
        const pendingWorkspacePrefix = `${resolveWorkspaceKey(params)}\u0000`;
        for (const [key, pending] of state.pendingProviderRuntimeHeaders) {
          if (key.startsWith(pendingWorkspacePrefix)) {
            listener(pending.request);
          }
        }
        return disposable;
      };
    },

    onDynamicSessionEvent(params: NibiAgentSessionSubscribeParams) {
      return (listener) => {
        const emitter = deps.eventRouter.getSessionEmitter(params);
        // cancelled / retryTimer 的作用域是单个订阅者：调用方 dispose 时取消自己的重试，
        // 不影响共享 emitter 上的其他订阅者。
        let cancelled = false;
        let retryTimer: ReturnType<typeof setTimeout> | undefined;
        let subscriptionReady = false;
        const pendingLiveEvents: NibiAgentServiceEvent[] = [];
        const deliveredEventIds = new Set<string>();
        const deliveredEventIdOrder: string[] = [];
        const eventCoalescer =
          params.eventCoalescing?.mode === "background-summary"
            ? createBackgroundSessionEventCoalescer({
                emit: listener,
                flushDelayMs: params.eventCoalescing.intervalMs,
              })
            : null;

        const deliverToListener = (event: NibiAgentServiceEvent): void => {
          if (cancelled) {
            return;
          }
          if (event.type === "session.event") {
            const firstDelivery = rememberBoundedEventId(
              deliveredEventIds,
              deliveredEventIdOrder,
              event.event.eventId,
            );
            if (!firstDelivery) {
              return;
            }
          }
          // 性能优化：后台 task 只需要低频摘要，不能让不可见任务的 token/progress
          // 同频唤醒 renderer；active 订阅没有 eventCoalescing，仍保持实时 continuous。
          if (eventCoalescer) {
            eventCoalescer.accept(event);
            return;
          }
          listener(event);
        };

        const releaseBufferedLiveEvents = (): void => {
          if (subscriptionReady) {
            return;
          }
          subscriptionReady = true;
          const bufferedEvents = pendingLiveEvents.splice(0);
          for (const event of bufferedEvents) {
            deliverToListener(event);
          }
        };

        const subscription = emitter.event((event) => {
          if (cancelled) {
            return;
          }
          if (!subscriptionReady) {
            pendingLiveEvents.push(event);
            return;
          }
          deliverToListener(event);
        });

        const establishSubscription = async (attempt: number): Promise<void> => {
          if (cancelled) {
            return;
          }
          try {
            const client = await deps.clientPool.getReadOnlyClient(params);
            if (cancelled) {
              return;
            }
            const result = await client.request(
              nibiProtocolMethods.sessionSubscribe,
              {
                sessionId: params.sessionId,
                deliveryKind: params.deliveryKind,
                afterSeq: params.afterSeq,
                includeSnapshot: params.includeSnapshot ?? false,
              },
              nibiSessionSubscribeResultSchema,
            );
            if (cancelled) {
              return;
            }
            const replayEvents = result.events
              .map((event) => deps.eventRouter.normalizeSessionEventSeq(params, event))
              .sort((left, right) => left.seq - right.seq || left.timestamp - right.timestamp);
            // session/subscribe 返回的是当前订阅者自己的 replay 缺口。
            // replay 不能 fire 到共享 emitter：会把历史事件重新广播给其他 live 订阅者，
            // 造成 UI 时间线里已完成工具被插回到当前模型输出之后。
            for (const event of replayEvents) {
              deliverToListener({ type: "session.event", event });
            }
            if (result.snapshot) {
              deliverToListener({
                type: "snapshot",
                snapshot: result.snapshot,
              });
            }
            releaseBufferedLiveEvents();
          } catch (error) {
            if (cancelled) {
              return;
            }
            if (isProtocolMethodNotFound(error)) {
              // 内核没有这个旧方法：订阅方仍可用 v4 conversation 帧自建投影
              // （nibiTaskServiceAdapter → taskStreamFromV4）；没有订阅方时就是纯本地事件。
              console.warn(
                formatLogPrefix("nibi-agent", process.pid),
                "内核未实现旧 session/subscribe，task/bot 实时投影改用 v4 帧（无 v4 订阅方时降级为本地事件）",
                {
                  sessionId: params.sessionId,
                  workspaceKey: resolveWorkspaceKey(params),
                  message: error instanceof Error ? error.message : String(error),
                },
              );
              releaseBufferedLiveEvents();
              params.onLegacyStreamUnavailable?.();
              return;
            }
            if (attempt >= SESSION_SUBSCRIBE_MAX_ATTEMPTS - 1) {
              // 彻底失败时打 warn 让问题可观测，而不是无声失效。
              console.warn(
                formatLogPrefix("nibi-agent", process.pid),
                "session 订阅建立失败，已达最大重试次数，放弃",
                {
                  sessionId: params.sessionId,
                  workspaceKey: resolveWorkspaceKey(params),
                  attempts: attempt + 1,
                  message: error instanceof Error ? error.message : String(error),
                },
              );
              // 订阅失败后不再无限压住 live 事件；此时没有 replay 权威补洞，只能恢复 continuous 流。
              releaseBufferedLiveEvents();
              return;
            }
            const delayMs = Math.min(
              SESSION_SUBSCRIBE_RETRY_BASE_DELAY_MS * 2 ** attempt,
              SESSION_SUBSCRIBE_RETRY_MAX_DELAY_MS,
            );
            retryTimer = setTimeout(() => {
              retryTimer = undefined;
              void establishSubscription(attempt + 1);
            }, delayMs);
          }
        };

        void establishSubscription(0);

        return {
          dispose() {
            cancelled = true;
            if (retryTimer) {
              clearTimeout(retryTimer);
              retryTimer = undefined;
            }
            pendingLiveEvents.length = 0;
            eventCoalescer?.dispose();
            subscription.dispose();
          },
        };
      };
    },

    onDynamicConversationFrame(params: NibiAgentWorkspaceTarget) {
      return (listener) => deps.eventRouter.getConversationFrameEmitter(params).event(listener);
    },

    onDynamicLocalTtftFacts(params: NibiAgentWorkspaceTarget) {
      return (listener: (facts: LocalTtftFacts) => void) =>
        state.localTtftFactsEmitter.event((event) => {
          if (event.workspaceKey === resolveWorkspaceKey(params)) listener(event.facts);
        });
    },

    onDynamicConversationTelemetryFact(params: NibiAgentWorkspaceTarget) {
      return (listener) =>
        deps.eventRouter.getConversationTelemetryFactEmitter(params).event(listener);
    },

    onDynamicPluginUiToolResult() {
      return state.pluginUiToolResultEmitter.event;
    },

    onDynamicCuaPermissionObservation() {
      return state.cuaPermissionObservationEmitter.event;
    },

    onDynamicSessionsIndexFrame(params: NibiAgentWorkspaceTarget) {
      return (listener) => deps.eventRouter.getSessionsIndexFrameEmitter(params).event(listener);
    },

    onDynamicWorkspaceConfigFrame(params: NibiAgentWorkspaceTarget) {
      return (listener) => deps.eventRouter.getWorkspaceConfigFrameEmitter(params).event(listener);
    },

    onDynamicProcessResourceSample() {
      return state.processResourceSampleEmitter.event;
    },

    onDynamicToolExecResource() {
      return state.toolExecResourceEmitter.event;
    },

    onDynamicMcpResourceSamples() {
      return state.mcpResourceSamplesEmitter.event;
    },

    onDynamicMcpTelemetry() {
      return state.mcpTelemetryEmitter.event;
    },

    // （CLI 重连重订）：进程换代直通 process manager；v4 订阅方（task-index
    // syncer 等）据此重发 subscribe——订阅活在 CLI 进程内存，换代即静默失活。
    onAgentRuntimeRestarted(listener) {
      return state.processManager.onRuntimeRestarted(listener);
    },

    onAgentRuntimeLifecycle(listener: (event: NibiAgentRuntimeLifecycleEvent) => void) {
      return state.processManager.onRuntimeLifecycle(listener);
    },

    onAgentRuntimeExited(listener) {
      return state.processManager.onRuntimeExited(listener);
    },
  };
}
