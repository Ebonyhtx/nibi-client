import {
  NIBI_SESSION_RUNTIME_PREFERENCES_REQUEST_TIMEOUT_MS,
  nibiProtocolMethods,
  nibiProviderRefreshRegistryResultSchema,
  nibiProviderUpdateAccountConfigResultSchema,
  nibiWorkspaceUpdateInteractionPreferencesResultSchema,
  nibiWorkspaceUpdateModelIoPreferencesResultSchema,
  resolveWorkspaceKey,
  type NibiProviderRuntimeHeadersRequestParams,
} from "@nibi/shared";
import type { AccountRequestAuthMaterial } from "#src/model-provider/accountRequestAuthService.js";
import type { NibiAgentAppRuntimePreferences, NibiAgentWorkspaceTarget } from "../nibiAgent.js";
import type { NibiProtocolClient } from "../nibiProtocolClient.js";
import {
  buildWorkspaceRef,
  createProviderReadinessSnapshotFromSelectionView,
  isProtocolMethodNotFoundError,
  isProviderNotReadyError,
} from "./helpers.js";
import {
  logger,
  type NibiAgentProviderReadinessSnapshot,
  type NibiAgentRuntimeState,
  type PendingProviderRuntimeHeadersRequest,
  type PendingSessionRuntimePreferencesRequest,
} from "./types.js";

export interface ProviderAuthAndPreferencesOps {
  cancelProviderRuntimeHeaders(key: string, pending: PendingProviderRuntimeHeadersRequest): void;
  resolveAccountRequestAuth(
    request: NibiProviderRuntimeHeadersRequestParams,
  ): Promise<AccountRequestAuthMaterial | undefined>;
  respondAccountRequestAuthWithoutInteraction(params: {
    key: string;
    pending: PendingProviderRuntimeHeadersRequest;
  }): Promise<void>;
  takePendingSessionRuntimePreferences(
    requestId: string,
  ): PendingSessionRuntimePreferencesRequest | undefined;
  expireSessionRuntimePreferencesRequest(requestId: string): void;
  syncAccountProviderConfigToClient(params: {
    client: NibiProtocolClient;
    reason: string;
    refreshRegistry?: boolean;
  }): Promise<void>;
  ensureAccountProviderConfigSynced(params: {
    client: NibiProtocolClient;
    reason: string;
    workspace: NibiAgentWorkspaceTarget;
    refreshRegistry?: boolean;
  }): Promise<void>;
  enqueueInteractionPreferenceSync(params: {
    client: NibiProtocolClient;
    preferences: NibiAgentAppRuntimePreferences;
    workspace: NibiAgentWorkspaceTarget;
  }): Promise<void>;
  attachAccountSyncListeners(): void;
}

export function createProviderAuthAndPreferencesOps(
  state: NibiAgentRuntimeState,
  deps: {
    getClient: (params: NibiAgentWorkspaceTarget) => Promise<NibiProtocolClient>;
  },
): ProviderAuthAndPreferencesOps {
  function cancelProviderRuntimeHeaders(
    key: string,
    pending: PendingProviderRuntimeHeadersRequest,
  ): void {
    state.pendingProviderRuntimeHeaders.delete(key);
    const { requestId, sessionId, workspace } = pending.request;
    // 先删除再投递，确保晚订阅不会重新启动已取消的请求校验。
    state.providerRuntimeHeadersCancelledEmitters
      .get(resolveWorkspaceKey(workspace))
      ?.fire({ requestId, sessionId, workspace });
    logger.info(undefined, "请求校验已取消", {
      requestId,
      sessionId,
      workspaceKey: resolveWorkspaceKey(workspace),
    });
  }

  async function resolveAccountRequestAuth(
    request: NibiProviderRuntimeHeadersRequestParams,
  ): Promise<AccountRequestAuthMaterial | undefined> {
    if (!request.accountAccess || !state.accountRequestAuthService) {
      return undefined;
    }
    return state.accountRequestAuthService.resolveCurrent({
      providerId: request.providerId,
      modelId: request.modelSelection.modelId,
      accountAccess: request.accountAccess,
      expectedAccountScope: request.expectedAccountScope,
      rejectedProjectTokenFingerprint: request.rejectedProjectTokenFingerprint,
      reason: request.reason,
    });
  }

  async function respondAccountRequestAuthWithoutInteraction(params: {
    key: string;
    pending: PendingProviderRuntimeHeadersRequest;
  }): Promise<void> {
    params.pending.responding = true;
    try {
      const requestAuth = await resolveAccountRequestAuth(params.pending.request);
      // 账号解析是异步 IO；取消/进程退出后不能把迟到材料发给已撤销的请求。
      if (state.pendingProviderRuntimeHeaders.get(params.key) !== params.pending) return;
      if (!requestAuth) {
        throw new Error("Account request auth resolver returned no material");
      }
      await params.pending.client.respond(params.pending.protocolRequestId, {
        headersApplied: true,
        requestAuth,
      });
      logger.info(undefined, "Nibi provider runtime headers 已应用", {
        modelId: params.pending.request.modelSelection.modelId,
        providerId: params.pending.request.providerId,
        requestId: params.pending.request.requestId,
        sessionId: params.pending.request.sessionId,
        workspaceKey: resolveWorkspaceKey(params.pending.request.workspace),
      });
    } catch (error) {
      if (state.pendingProviderRuntimeHeaders.get(params.key) !== params.pending) return;
      logger.warn(undefined, "Nibi provider runtime headers 应用失败", {
        modelId: params.pending.request.modelSelection.modelId,
        providerId: params.pending.request.providerId,
        requestId: params.pending.request.requestId,
        sessionId: params.pending.request.sessionId,
        error: error instanceof Error ? error.message : String(error),
        workspaceKey: resolveWorkspaceKey(params.pending.request.workspace),
      });
      await params.pending.client.respond(params.pending.protocolRequestId, {
        headersApplied: false,
        errorMessage: error instanceof Error ? error.message : String(error),
      });
    } finally {
      if (state.pendingProviderRuntimeHeaders.get(params.key) === params.pending) {
        state.pendingProviderRuntimeHeaders.delete(params.key);
      }
    }
  }

  function takePendingSessionRuntimePreferences(
    requestId: string,
  ): PendingSessionRuntimePreferencesRequest | undefined {
    const pending = state.pendingSessionRuntimePreferences.get(requestId);
    if (!pending) {
      return undefined;
    }
    state.pendingSessionRuntimePreferences.delete(requestId);
    clearTimeout(pending.timeout);
    return pending;
  }

  function expireSessionRuntimePreferencesRequest(requestId: string): void {
    const pending = takePendingSessionRuntimePreferences(requestId);
    if (!pending) {
      return;
    }
    // 远端 Host transport 仍存活但设置 responder 不返回时，旧 pending
    // 没有终止条件，会阻塞 Session 生命周期。超时只结束本次请求，不重试或降级。
    logger.warn(undefined, "运行时偏好请求等待 Host 响应超时", {
      event: "nibi_agent.runtime_preferences.host_response_timeout",
      module: "services.nibi_agent",
      requestId,
      scope: pending.request.scope,
      sessionId: pending.request.sessionId,
      timeoutMs: NIBI_SESSION_RUNTIME_PREFERENCES_REQUEST_TIMEOUT_MS,
      workspaceKey: pending.workspaceKey,
    });
    void pending.client
      .respondError(pending.protocolRequestId, {
        code: -32022,
        message: "Session runtime preferences request timed out",
        data: {
          timeoutMs: NIBI_SESSION_RUNTIME_PREFERENCES_REQUEST_TIMEOUT_MS,
        },
      })
      .catch((error: unknown) => {
        logger.debug(undefined, "运行时偏好超时响应发送失败", {
          error: error instanceof Error ? error.message : String(error),
          requestId,
          scope: pending.request.scope,
          sessionId: pending.request.sessionId,
        });
      });
  }

  async function syncAccountProviderConfigToClient(params: {
    client: NibiProtocolClient;
    reason: string;
    refreshRegistry?: boolean;
  }): Promise<void> {
    if (!state.accountProviderConfigSource) return;
    const previous = state.accountConfigSyncByClient.get(params.client) ?? Promise.resolve();
    const current = previous
      .catch(() => {
        // 前一次失败不能阻断后续较新的 Account Config；当前调用会重新尝试。
      })
      .then(async () => {
        // 排队前异步读取可能晚返回，把旧结果排在新结果之后。读取与交付
        // 共用现有 Client 串行队列；不新增发送屏障，也不按内容 revision 猜测时间先后。
        const snapshot = await state.accountProviderConfigSource!.read();
        if (state.accountConfigReceivedRevisionByClient.get(params.client) !== snapshot.revision) {
          const result = await params.client.request(
            nibiProtocolMethods.providerUpdateAccountConfig,
            {
              revision: snapshot.revision,
              basedOnNibiBuiltinRevision: snapshot.basedOnNibiBuiltinRevision,
              // Account 是运行时事实信封，不是磁盘 Provider 规则集合；保持原有协议字典。
              providers: Object.fromEntries(
                [...snapshot.providers.entries()].map(([providerId, config]) => [
                  providerId,
                  config.toJSON(),
                ]),
              ),
              states: snapshot.states ?? {},
            },
            nibiProviderUpdateAccountConfigResultSchema,
          );
          if (result.receivedRevision !== snapshot.revision) {
            throw new Error("Account Config 接收回执版本与交付版本不一致");
          }
          state.accountConfigReceivedRevisionByClient.set(params.client, result.receivedRevision);
          logger.info(undefined, "account provider config 已交付到 Nibi agent", {
            providerCount: result.providerCount,
            reason: params.reason,
            receivedRevision: result.receivedRevision,
            status: result.status,
          });
        }
        if (params.refreshRegistry) {
          await params.client.request(
            nibiProtocolMethods.providerRefreshRegistry,
            { reason: params.reason },
            nibiProviderRefreshRegistryResultSchema,
          );
        }
      });
    state.accountConfigSyncByClient.set(params.client, current);
    try {
      await current;
    } finally {
      if (state.accountConfigSyncByClient.get(params.client) === current) {
        state.accountConfigSyncByClient.delete(params.client);
      }
    }
  }

  async function ensureAccountProviderConfigSynced(params: {
    client: NibiProtocolClient;
    reason: string;
    workspace: NibiAgentWorkspaceTarget;
    refreshRegistry?: boolean;
  }): Promise<void> {
    await syncAccountProviderConfigToClient({
      client: params.client,
      reason: params.reason,
      refreshRegistry: params.refreshRegistry,
    });
  }

  async function handleAccountProviderConfigChanged(reason: string): Promise<void> {
    await Promise.all(
      Array.from(state.activeClientsByWorkspaceKey.values()).map(async (active) => {
        await syncAccountProviderConfigToClient({
          client: active.client,
          reason,
        });
      }),
    );
  }

  async function handleProviderReadinessChanged(event: {
    reason: string;
    snapshot: NibiAgentProviderReadinessSnapshot;
  }): Promise<void> {
    if (event.snapshot.readiness.ready) {
      await Promise.allSettled(
        Array.from(state.waitingWorkspaceStartups.entries()).map(
          async ([workspaceKey, waiting]) => {
            // ready 事件可能赶在旧 readiness 读取返回前到达。先收口旧尝试，再读取新状态，
            // 避免事件复用一个即将以 provider-not-ready 失败的 Promise 而丢失唯一的 ready 通知。
            try {
              await waiting.starting;
            } catch (error) {
              if (!isProviderNotReadyError(error)) throw error;
            }
            // Bug 根因：provider-ready 事件会先快照 waiting 列表再异步启动；workspace 在
            // await 期间被移除后，旧快照仍会把已释放的 Agent 重新拉起。只允许当前
            // waiting identity 对应的 generation 继续，删除或换代后的回调必须失效。
            if (waiting.cancelled || state.waitingWorkspaceStartups.get(workspaceKey) !== waiting) {
              return;
            }
            const { workspace } = waiting;
            const client = await deps.getClient(workspace);
            await ensureAccountProviderConfigSynced({
              client,
              reason: `startup_ready:${event.reason}`,
              workspace,
              refreshRegistry: true,
            });
            logger.info(undefined, "provider/model 就绪后已启动等待中的 Nibi agent", {
              providerCount: event.snapshot.providerCount,
              reason: event.reason,
              revision: event.snapshot.revision,
              workspaceKey: resolveWorkspaceKey(workspace),
              workspacePath: workspace.workspacePath,
            });
          },
        ),
      );
    }
  }

  function enqueueInteractionPreferenceSync(params: {
    client: NibiProtocolClient;
    preferences: NibiAgentAppRuntimePreferences;
    workspace: NibiAgentWorkspaceTarget;
  }): Promise<void> {
    const workspaceKey = resolveWorkspaceKey(params.workspace);
    const previous =
      state.interactionPreferenceSyncByWorkspaceKey.get(workspaceKey) ?? Promise.resolve();
    const current = previous
      .catch(() => {
        // 前一次失败不能打乱之后开关提交的顺序；当前快照仍需继续尝试。
      })
      .then(async () => {
        await params.client.request(
          nibiProtocolMethods.workspaceUpdateInteractionPreferences,
          {
            workspace: buildWorkspaceRef(params.workspace),
            preferences: {
              askUserQuestionAutoResolutionEnabled:
                params.preferences.askUserQuestionAutoResolutionEnabled,
            },
          },
          nibiWorkspaceUpdateInteractionPreferencesResultSchema,
        );
        try {
          await params.client.request(
            nibiProtocolMethods.workspaceUpdateModelIoPreferences,
            {
              workspace: buildWorkspaceRef(params.workspace),
              preferences: {
                fullRetentionEnabled: params.preferences.modelIoFullRetentionEnabled === true,
              },
            },
            nibiWorkspaceUpdateModelIoPreferencesResultSchema,
          );
        } catch (error) {
          // 新 Host 兼容尚未升级的 CLI：只有 method-not-found 可降级，其他同步失败仍需上抛。
          if (!isProtocolMethodNotFoundError(error)) throw error;
        }
      });
    state.interactionPreferenceSyncByWorkspaceKey.set(workspaceKey, current);
    void current.then(
      () => {
        if (state.interactionPreferenceSyncByWorkspaceKey.get(workspaceKey) === current) {
          state.interactionPreferenceSyncByWorkspaceKey.delete(workspaceKey);
        }
      },
      () => {
        if (state.interactionPreferenceSyncByWorkspaceKey.get(workspaceKey) === current) {
          state.interactionPreferenceSyncByWorkspaceKey.delete(workspaceKey);
        }
      },
    );
    return current;
  }

  function attachAccountSyncListeners(): void {
    state.modelSelectionSubscription = state.modelSelectionReadinessSource?.onDidChange?.(
      (view) => {
        void handleProviderReadinessChanged({
          reason: "model_selection_changed",
          snapshot: createProviderReadinessSnapshotFromSelectionView(view),
        }).catch((error) => {
          logger.warn(undefined, "model selection readiness 热同步失败", {
            message: error instanceof Error ? error.message : String(error),
          });
        });
      },
    );
    state.accountProviderConfigUnsubscribe = state.accountProviderConfigSource?.onDidChange(
      (reason) => {
        void handleAccountProviderConfigChanged(reason).catch((error) => {
          logger.warn(undefined, "account provider config 热同步失败", {
            message: error instanceof Error ? error.message : String(error),
            reason,
          });
        });
      },
    );
  }

  return {
    cancelProviderRuntimeHeaders,
    resolveAccountRequestAuth,
    respondAccountRequestAuthWithoutInteraction,
    takePendingSessionRuntimePreferences,
    expireSessionRuntimePreferencesRequest,
    syncAccountProviderConfigToClient,
    ensureAccountProviderConfigSynced,
    enqueueInteractionPreferenceSync,
    attachAccountSyncListeners,
  };
}
