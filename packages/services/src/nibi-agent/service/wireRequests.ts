import { randomUUID } from "node:crypto";
import {
  channelReplyRequestSchema,
  isRemoteWorkspaceIdentity,
  NIBI_SESSION_RUNTIME_PREFERENCES_REQUEST_TIMEOUT_MS,
  nibiBrowserExecuteParamsSchema,
  nibiBrowserListParamsSchema,
  nibiPermissionRequestParamsSchema,
  nibiProtocolMethods,
  nibiProviderRuntimeHeadersRequestParamsSchema,
  nibiSessionReadReplyLanguageParamsSchema,
  nibiSessionRequestRuntimePreferencesParamsSchema,
  nibiSessionRuntimePreferencesResultSchema,
  nibiSubagentsReadRuntimeConfigParamsSchema,
  nibiTopicResourceCancelParamsSchema,
  nibiUserInputRequestParamsSchema,
  requestVerificationInteractionAvailable,
  requiresRequestVerification,
  resolveWorkspaceKey,
  subagentRuntimeConfigSchema,
  type NibiSessionRuntimePreferencesResult,
  type SubagentRuntimeConfig,
} from "@nibi/shared";
import { APP_CONTROL_METHOD_NAMES } from "#src/app-control/contract.js";
import type {
  NibiAgentServiceEvent,
  NibiAgentSessionRuntimePreferencesRequest,
  NibiAgentWorkspaceTarget,
} from "../nibiAgent.js";
import type { NibiProtocolClient } from "../nibiProtocolClient.js";
import type { createTopicResourceBridge } from "../topicResourceBridge.js";
import {
  permissionRequestKey,
  providerRuntimeHeadersRequestKey,
  userInputRequestKey,
} from "./helpers.js";
import type { ProviderAuthAndPreferencesOps } from "./providerAuthAndPreferences.js";
import { logger, type NibiAgentRuntimeState } from "./types.js";
import { handleAutomationProtocolRequest } from "./wireAutomationRequests.js";

export function attachClientRequestRouter(
  state: NibiAgentRuntimeState,
  deps: {
    authOps: Pick<
      ProviderAuthAndPreferencesOps,
      "expireSessionRuntimePreferencesRequest" | "respondAccountRequestAuthWithoutInteraction"
    >;
    emitSessionEvent: (
      workspace: NibiAgentWorkspaceTarget,
      sessionId: string,
      event: NibiAgentServiceEvent,
    ) => void;
    topicResources: ReturnType<typeof createTopicResourceBridge>;
  },
  client: NibiProtocolClient,
  workspace: NibiAgentWorkspaceTarget,
) {
  return client.onRequest((request) => {
    try {
      // App-exclusive 会话控制（ListProjects / OpenSession / 归档 / 置顶）：白名单方法转发给
      // Host 的 app-control 服务；错误也走 `{ok:false,error}` 信封，内核只认一种形状。
      if (APP_CONTROL_METHOD_NAMES.has(request.method)) {
        const executor = state.options?.appControlExecutor;
        const response = executor
          ? executor.handle(request.method, request.params)
          : Promise.resolve({
              ok: false as const,
              error: {
                code: "unavailable" as const,
                message: "App control is not available in this host",
              },
            });
        void response
          .then((result) => client.respond(request.id, result))
          .catch((error: unknown) => {
            void client.respond(request.id, {
              ok: false,
              error: {
                code: "unavailable",
                message: error instanceof Error ? error.message : String(error),
              },
            });
          });
        return;
      }
      // 回复语言是 Host 级的值，不按 workspace 路由；放在路由守卫之前，服务多个 workspace 的
      // CLI 才不会被误拒。从内存同步应答，不做 IO（docs/i18n/agent-reply-language.md 的 NIBI 对应语义）。
      if (request.method === nibiProtocolMethods.sessionReadReplyLanguage) {
        if (!nibiSessionReadReplyLanguageParamsSchema.safeParse(request.params).success) {
          void client
            .respondError(request.id, {
              code: -32602,
              message: "Invalid reply language request",
            })
            .catch(() => {});
          return;
        }
        // 注入的值已在 Host 收消息时按 replyLanguageSchema 校验，这里不再重复。
        void client
          .respond(request.id, {
            language: state.options?.resolveReplyLanguage?.() ?? null,
          })
          .catch(() => {});
        return;
      }
      if (request.method === nibiProtocolMethods.subagentsReadRuntimeConfig) {
        void (async () => {
          const parsed = nibiSubagentsReadRuntimeConfigParamsSchema.safeParse(request.params);
          if (!parsed.success) {
            await client.respondError(request.id, {
              code: -32602,
              message: "Invalid subagent runtime config request",
            });
            return;
          }
          let configuration: SubagentRuntimeConfig;
          try {
            if (!state.options?.readSubagentRuntimeConfig)
              throw new Error("Subagent runtime config is unavailable on this Host");
            configuration = subagentRuntimeConfigSchema.parse(
              await state.options.readSubagentRuntimeConfig(workspace),
            );
          } catch (error) {
            await client.respondError(request.id, {
              code: -32603,
              message: error instanceof Error ? error.message : String(error),
            });
            return;
          }
          await client.respond(request.id, configuration);
        })().catch((error) =>
          logger.debug(undefined, "Subagent 配置响应发送失败", { error: String(error) }),
        );
        return;
      }
      if (request.method === nibiProtocolMethods.channelReply) {
        void (async () => {
          const params = channelReplyRequestSchema.parse(request.params);
          if (!state.options?.channelReplyExecutor) throw new Error("Channel reply unavailable");
          const active = state.activeClientsByWorkspaceKey.get(resolveWorkspaceKey(workspace));
          if (active?.client !== client)
            throw new Error("Channel reply client is no longer active");
          const currentWorkspace = active.workspace;
          const result = await state.options.channelReplyExecutor({
            ...params,
            // 活跃连接还携带 V4 envelope 等内部字段；跨回复契约只能投影工作区身份，不能展开整个对象。
            workspacePath: currentWorkspace.workspacePath,
            workspaceIdentity: currentWorkspace.workspaceIdentity,
            remoteSessionId: currentWorkspace.remoteSessionId,
            trace: request.trace,
          });
          await client.respond(request.id, result);
        })().catch((error: unknown) =>
          client.respondError(request.id, {
            code: -32603,
            message: error instanceof Error ? error.message : "Channel reply failed",
          }),
        );
        return;
      }
      if (request.method === nibiProtocolMethods.topicResourceRead) {
        void deps.topicResources
          .read(request.params, request.trace)
          .then((result) => client.respond(request.id, result))
          .catch((error: unknown) =>
            client.respondError(request.id, {
              code: -32603,
              message: error instanceof Error ? error.message : "Topic resource read failed",
            }),
          );
        return;
      }
      if (request.method === nibiProtocolMethods.topicResourceCancel) {
        const parsed = nibiTopicResourceCancelParamsSchema.safeParse(request.params);
        void client.respond(request.id, {
          cancelled: parsed.success && deps.topicResources.cancel(parsed.data),
        });
        return;
      }
      if (request.method === nibiProtocolMethods.sessionRequestRuntimePreferences) {
        const reportResponseFailure = (error: unknown): void => {
          logger.debug(undefined, "运行时偏好响应发送失败", {
            error: error instanceof Error ? error.message : String(error),
            workspaceKey: resolveWorkspaceKey(workspace),
          });
        };
        const parsed = nibiSessionRequestRuntimePreferencesParamsSchema.safeParse(request.params);
        if (!parsed.success) {
          void client
            .respondError(request.id, {
              code: -32602,
              message: "Invalid session runtime preferences request params",
              data: parsed.error.flatten(),
            })
            .catch(reportResponseFailure);
          return;
        }
        if (state.sessionRuntimePreferencesAuthority === "local") {
          void (async () => {
            let preferences: NibiSessionRuntimePreferencesResult;
            try {
              preferences = nibiSessionRuntimePreferencesResultSchema.parse(
                // 同一 RPC 承载 runtime 创建与首次执行两个时机；必须继续传递
                // 已校验的 scope，避免首次执行为了 Shell 再次等待远端 client config。
                (await state.resolveSessionRuntimePreferences?.(parsed.data.scope)) ?? {
                  askUserQuestionAutoResolutionEnabled: true,
                  nativeSearchEnhancementsEnabled: true,
                  memoryEnabled: false,
                },
              );
              if (
                parsed.data.scope === "runtime-materialization" &&
                state.options?.resolveSessionDirectories
              ) {
                preferences.additionalDirectories = await state.options.resolveSessionDirectories({
                  ...workspace,
                  sessionId: parsed.data.sessionId,
                });
              }
              preferences.subagentRuntimeConfigEnabled =
                Boolean(state.options?.readSubagentRuntimeConfig) &&
                !(
                  workspace.workspaceIdentity &&
                  isRemoteWorkspaceIdentity(workspace.workspaceIdentity)
                );
            } catch (error) {
              await client.respondError(request.id, {
                code: -32603,
                message: error instanceof Error ? error.message : String(error),
              });
              return;
            }
            // 响应发送失败表示 transport 已关闭，不能再把它当成设置读取失败
            // 并尝试发送第二个 error response。
            await client.respond(request.id, preferences);
          })().catch(reportResponseFailure);
          return;
        }

        const requestId = randomUUID();
        const dynamicRequest: NibiAgentSessionRuntimePreferencesRequest = {
          ...parsed.data,
          requestId,
        };
        state.pendingSessionRuntimePreferences.set(requestId, {
          client,
          protocolRequestId: request.id,
          request: dynamicRequest,
          workspace,
          timeout: setTimeout(
            () => deps.authOps.expireSessionRuntimePreferencesRequest(requestId),
            NIBI_SESSION_RUNTIME_PREFERENCES_REQUEST_TIMEOUT_MS,
          ),
          workspaceKey: resolveWorkspaceKey(workspace),
        });
        logger.info(undefined, "运行时偏好请求已转发给 Host", {
          event: "nibi_agent.runtime_preferences.host_request_dispatched",
          module: "services.nibi_agent",
          requestId,
          scope: dynamicRequest.scope,
          sessionId: dynamicRequest.sessionId,
          workspaceKey: resolveWorkspaceKey(workspace),
        });
        state.sessionRuntimePreferencesRequestEmitter.fire(dynamicRequest);
        return;
      }

      if (request.method === nibiProtocolMethods.interactionRequestPermission) {
        const parsed = nibiPermissionRequestParamsSchema.safeParse(request.params);
        if (!parsed.success) {
          void client.respondError(request.id, {
            code: -32602,
            message: "Invalid permission request params",
            data: parsed.error.flatten(),
          });
          return;
        }
        const key = permissionRequestKey({
          ...workspace,
          sessionId: parsed.data.sessionId,
          requestId: parsed.data.requestId,
        });
        const wasPending = state.pendingPermissions.has(key);
        state.pendingPermissions.set(key, {
          client,
          protocolRequestId: request.id,
        });
        if (!wasPending) {
          deps.emitSessionEvent(workspace, parsed.data.sessionId, {
            type: "permission.request",
            request: parsed.data,
          });
        }
        return;
      }

      if (request.method === nibiProtocolMethods.interactionRequestUserInput) {
        const parsed = nibiUserInputRequestParamsSchema.safeParse(request.params);
        if (!parsed.success) {
          void client.respondError(request.id, {
            code: -32602,
            message: "Invalid user input request params",
            data: parsed.error.flatten(),
          });
          return;
        }
        const key = userInputRequestKey({
          ...workspace,
          sessionId: parsed.data.sessionId,
          requestId: parsed.data.requestId,
        });
        const wasPending = state.pendingUserInputs.has(key);
        state.pendingUserInputs.set(key, { client, protocolRequestId: request.id });
        if (!wasPending) {
          // agent 为恢复丢失的 protocol id 会重发同一业务 requestId。
          // host 需要刷新可响应的 protocolRequestId，但不能重复广播给 UI，
          // 否则多问题 AskUserQuestion 会在用户翻到后续问题时被重置回第一页。
          deps.emitSessionEvent(workspace, parsed.data.sessionId, {
            type: "userInput.request",
            request: parsed.data,
          });
        }
        return;
      }

      if (request.method === nibiProtocolMethods.interactionRequestProviderRuntimeHeaders) {
        const parsed = nibiProviderRuntimeHeadersRequestParamsSchema.safeParse(request.params);
        if (!parsed.success) {
          void client.respondError(request.id, {
            code: -32602,
            message: "Invalid provider runtime headers request params",
            data: parsed.error.flatten(),
          });
          return;
        }
        const pendingKey = providerRuntimeHeadersRequestKey({
          ...workspace,
          sessionId: parsed.data.sessionId,
          requestId: parsed.data.requestId,
        });
        const pending = {
          client,
          protocolRequestId: request.id,
          request: parsed.data,
        };
        state.pendingProviderRuntimeHeaders.set(pendingKey, pending);
        logger.info(request.trace?.traceId, "收到 Nibi provider runtime headers 请求", {
          modelId: parsed.data.modelSelection.modelId,
          providerId: parsed.data.providerId,
          requestId: parsed.data.requestId,
          sessionId: parsed.data.sessionId,
          turnId: parsed.data.turnId ?? null,
          workspaceKey: resolveWorkspaceKey(workspace),
          workspacePath: workspace.workspacePath,
        });
        const accountAccess = parsed.data.accountAccess;
        if (
          state.accountRequestAuthService &&
          accountAccess &&
          !requiresRequestVerification(accountAccess)
        ) {
          // Account API Key / Team Runtime Key 不需要 Renderer 交互。Host 按 Model
          // 固定的 Account Access 自动应答，避免后台任务和无 pane 会话依赖 UI 订阅者。
          void deps.authOps.respondAccountRequestAuthWithoutInteraction({
            key: pendingKey,
            pending,
          });
          return;
        }
        if (!requestVerificationInteractionAvailable) {
          state.pendingProviderRuntimeHeaders.delete(pendingKey);
          void pending.client.respond(pending.protocolRequestId, {
            headersApplied: false,
            errorMessage: "Provider request auth is unavailable",
          });
          return;
        }
        deps.emitSessionEvent(workspace, parsed.data.sessionId, {
          type: "providerRuntimeHeaders.request",
          request: parsed.data,
        });
        // workspace 级镜像投递：桌面窗口常驻应答方（每个打开的 workspace tab 一个）
        // 不感知 sessionId，必须在这里按 workspaceKey 收到同一请求。
        state.providerRuntimeHeadersWorkspaceEmitters
          .get(resolveWorkspaceKey(workspace))
          ?.fire(parsed.data);
        return;
      }

      // browser-use discovery：backend 在线状态与 plugin/skill 是否暴露是两层状态。
      // executor 缺省时返回空列表，禁止 facade 伪造 IAB available。
      if (request.method === nibiProtocolMethods.interactionBrowserList) {
        const parsed = nibiBrowserListParamsSchema.safeParse(request.params);
        if (!parsed.success) {
          void client.respondError(request.id, {
            code: -32602,
            message: "Invalid interaction/browserList params",
            data: parsed.error.flatten(),
          });
          return;
        }
        const executor = state.options?.browserControlExecutor;
        if (!executor) {
          void client.respond(request.id, { browsers: [] });
          return;
        }
        void executor
          .list(parsed.data)
          .then((browsers) => client.respond(request.id, { browsers }))
          .catch((error: unknown) => {
            void client.respondError(request.id, {
              code: -32603,
              message: error instanceof Error ? error.message : String(error),
            });
          });
        return;
      }

      // browser-use：agent 的 agent.browsers.* 经 interaction/browserExecute 到达这里。
      // 纯 RPC 中继——转发给 main（WebContentsView+CDP）执行后 respondResult，不 emitSessionEvent、
      // 不进 pending map（区别于 permission 的 UI 阻塞语义）。executor 缺省则 backend_unavailable。
      if (request.method === nibiProtocolMethods.interactionBrowserExecute) {
        const parsed = nibiBrowserExecuteParamsSchema.safeParse(request.params);
        if (!parsed.success) {
          void client.respondError(request.id, {
            code: -32602,
            message: "Invalid interaction/browserExecute params",
            data: parsed.error.flatten(),
          });
          return;
        }
        const executor = state.options?.browserControlExecutor;
        if (!executor) {
          void client.respond(request.id, {
            ok: false,
            error: {
              code: "backend_unavailable",
              message: "browser control not available",
            },
            elapsedMs: 0,
          });
          return;
        }
        void executor
          .execute({
            requestId: parsed.data.requestId,
            ...(parsed.data.browserId ? { browserId: parsed.data.browserId } : {}),
            ...(parsed.data.browserGeneration !== undefined
              ? { browserGeneration: parsed.data.browserGeneration }
              : {}),
            sessionId: parsed.data.sessionId,
            ...(parsed.data.turnId ? { turnId: parsed.data.turnId } : {}),
            workspaceKey: parsed.data.workspaceKey ?? resolveWorkspaceKey(workspace),
            workspacePath: parsed.data.workspacePath ?? workspace.workspacePath,
            ...((parsed.data.workspaceIdentity ?? workspace.workspaceIdentity)
              ? {
                  workspaceIdentity: parsed.data.workspaceIdentity ?? workspace.workspaceIdentity,
                }
              : {}),
            ...(parsed.data.remoteSessionId
              ? { remoteSessionId: parsed.data.remoteSessionId }
              : {}),
            clientMode: parsed.data.clientMode ?? "desktop-continuous",
            sessionContext: parsed.data.sessionContext ?? "live",
            command: parsed.data.command,
          })
          .then((result) => client.respond(request.id, result))
          .catch((error: unknown) => {
            void client.respond(request.id, {
              ok: false,
              error: {
                code: "execution_error",
                message: error instanceof Error ? error.message : String(error),
              },
              elapsedMs: 0,
            });
          });
        return;
      }

      if (handleAutomationProtocolRequest(state, client, workspace, request)) {
        return;
      }

      void client
        .respondError(request.id, {
          code: -32601,
          message: `Unsupported NIBI Protocol request: ${request.method}`,
        })
        .catch(() => {});
    } catch (error) {
      logger.warn(request.trace?.traceId, "NIBI Protocol 反向 RPC 请求处理异常", {
        method: request.method,
        workspaceKey: resolveWorkspaceKey(workspace),
        errorMessage: error instanceof Error ? error.message : String(error),
      });
      void client
        .respondError(request.id, {
          code: -32603,
          message: error instanceof Error ? error.message : String(error),
        })
        .catch(() => {});
    }
  });
}
