import { createHash } from "node:crypto";
import {
  applyDynamicWorkflowUserMode,
  createDynamicWorkflowClientConfig,
  DEFAULT_DYNAMIC_WORKFLOW_MODE,
  isDynamicWorkflowModeEnabled,
  nibiProtocolEmptyResultSchema,
  nibiProtocolMethods,
  nibiWorkspaceUpdateDynamicWorkflowPolicyResultSchema,
  normalizeDynamicWorkflowMode,
  resolveWorkspaceKey,
  type DynamicWorkflowClientConfig,
  type DynamicWorkflowMode,
} from "@nibi/shared";
import {
  commandPayloadSchemas,
  V4_METHODS,
  v4ConversationResyncResultSchema,
  type CommandEnvelope,
} from "@nibi/shared/nibi-protocol-v4";
import { mergeAutomationMutationToolDenylist } from "#src/nibi-agent/automationToolPolicy.js";
import { HOST_WORKTREE_COMMAND } from "../nibiAgent.js";
import type {
  NibiAgentConversationCommandParams,
  NibiAgentConversationResyncParams,
  NibiAgentConversationUnsubscribeParams,
  NibiAgentWorkspaceTarget,
} from "../nibiAgent.js";
import {
  readTrustedNibiAgentV4Connection,
  readTrustedNibiAgentV4UnsubscribeRoute,
  type NibiAgentV4ConnectionContext,
} from "../nibiAgentConnectionScope.js";
import type { NibiProtocolClient } from "../nibiProtocolClient.js";
import { buildWorkspaceRef, isProtocolMethodNotFoundError } from "./helpers.js";
import {
  logger,
  type ActiveWorkspaceClient,
  type NibiAgentRuntimeState,
  type V4SubscriptionRoute,
} from "./types.js";

export interface V4RoutingAndWorkflowOps {
  v4ConnectionIdFor(subscriberScope?: string): string;
  resolveV4Connection(params: unknown, fallbackConnectionId?: string): NibiAgentV4ConnectionContext;
  rememberV4SubscriptionRoute(
    workspace: NibiAgentWorkspaceTarget,
    topic: string,
    subscriptionId: string,
    connectionId: string,
  ): void;
  clearV4SubscriptionRoutes(workspaceKey?: string): void;
  unsubscribeV4Route(
    params: NibiAgentConversationUnsubscribeParams,
    topicPrefix: string,
  ): Promise<void>;
  resyncV4Route(
    params: NibiAgentConversationResyncParams,
    topicPrefix: string,
  ): Promise<import("@nibi/shared/nibi-protocol-v4").V4ConversationResyncResult>;
  resolveDynamicWorkflowUserMode(): Promise<DynamicWorkflowMode | undefined>;
  enqueueDynamicWorkflowPolicySync(entry: ActiveWorkspaceClient): Promise<void>;
  resolveDynamicWorkflowSessionFlags(): Promise<{
    dynamicWorkflowEnabled: boolean;
    dynamicWorkflowMode?: DynamicWorkflowMode;
  }>;
  buildConversationCommandEnvelope(
    params: NibiAgentConversationCommandParams,
  ): Promise<CommandEnvelope>;
}

export function createV4RoutingAndWorkflowOps(
  state: NibiAgentRuntimeState,
  deps: {
    getReadOnlyClient: (
      params: NibiAgentWorkspaceTarget,
      runtimePolicy?: "start-if-needed" | "existing-only",
    ) => Promise<NibiProtocolClient>;
  },
): V4RoutingAndWorkflowOps {
  /** v4 订阅 connectionId：同 host 进程内多个独立消费者（renderer/syncer）用 scope 后缀区分。 */
  function v4ConnectionIdFor(subscriberScope?: string): string {
    return subscriberScope ? `${state.v4ConnectionId}#${subscriberScope}` : state.v4ConnectionId;
  }

  function resolveV4Connection(
    params: unknown,
    fallbackConnectionId: string = state.v4ConnectionId,
  ): NibiAgentV4ConnectionContext {
    return (
      readTrustedNibiAgentV4Connection(params) ?? {
        // 没有可信 carrier 就是宿主内部直调：按旧消费者订阅（整键 patch），不猜能力。
        connectionId: fallbackConnectionId,
        clientMode: "desktop-continuous" as const,
      }
    );
  }

  function v4SubscriptionRouteKey(route: V4SubscriptionRoute): string {
    return `${route.workspaceKey}\0${route.topic}\0${route.subscriptionId}\0${route.connectionId}`;
  }

  function v4SubscriptionOwnershipKey(route: V4SubscriptionRoute): string {
    return `${route.workspaceKey}\0${route.topic}\0${route.connectionId}`;
  }

  function rememberV4SubscriptionRoute(
    workspace: NibiAgentWorkspaceTarget,
    topic: string,
    subscriptionId: string,
    connectionId: string,
  ): void {
    const route: V4SubscriptionRoute = {
      workspaceKey: resolveWorkspaceKey(workspace),
      topic,
      subscriptionId,
      connectionId,
    };
    const ownershipKey = v4SubscriptionOwnershipKey(route);
    const previous = state.v4RouteKeyByOwnership.get(ownershipKey);
    if (previous) state.v4SubscriptionRoutes.delete(previous);
    const routeKey = v4SubscriptionRouteKey(route);
    state.v4RouteKeyByOwnership.set(ownershipKey, routeKey);
    state.v4SubscriptionRoutes.set(routeKey, route);
  }

  function forgetV4SubscriptionRoute(route: V4SubscriptionRoute): void {
    const routeKey = v4SubscriptionRouteKey(route);
    state.v4SubscriptionRoutes.delete(routeKey);
    const ownershipKey = v4SubscriptionOwnershipKey(route);
    if (state.v4RouteKeyByOwnership.get(ownershipKey) === routeKey) {
      state.v4RouteKeyByOwnership.delete(ownershipKey);
    }
  }

  function isCurrentV4SubscriptionRoute(route: V4SubscriptionRoute): boolean {
    return state.v4SubscriptionRoutes.get(v4SubscriptionRouteKey(route)) === route;
  }

  function clearV4SubscriptionRoutes(workspaceKey?: string): void {
    for (const route of state.v4SubscriptionRoutes.values()) {
      if (workspaceKey !== undefined && route.workspaceKey !== workspaceKey) {
        continue;
      }
      forgetV4SubscriptionRoute(route);
    }
  }

  function resolveV4UnsubscribeRoute(
    params: NibiAgentConversationUnsubscribeParams | NibiAgentConversationResyncParams,
    topicPrefix: string,
  ): V4SubscriptionRoute | null {
    const expectedWorkspaceKey = resolveWorkspaceKey(params);
    const trusted = readTrustedNibiAgentV4UnsubscribeRoute(params);
    if (trusted) {
      if (!trusted.topic.startsWith(topicPrefix)) return null;
      const route: V4SubscriptionRoute = {
        workspaceKey: expectedWorkspaceKey,
        topic: trusted.topic,
        subscriptionId: params.subscriptionId,
        connectionId: trusted.connectionId,
      };
      return state.v4SubscriptionRoutes.get(v4SubscriptionRouteKey(route)) ?? null;
    }
    // base service 的内部直连消费者没有 facade carrier；只在 method topic 域内唯一
    // 命中时兼容，碰撞则拒绝猜测，更不能多 publisher 广播删除。
    const matches = [...state.v4SubscriptionRoutes.values()].filter(
      (route) =>
        route.workspaceKey === expectedWorkspaceKey &&
        route.subscriptionId === params.subscriptionId &&
        route.topic.startsWith(topicPrefix),
    );
    return matches.length === 1 ? matches[0]! : null;
  }

  async function unsubscribeV4Route(
    params: NibiAgentConversationUnsubscribeParams,
    topicPrefix: string,
  ): Promise<void> {
    const route = resolveV4UnsubscribeRoute(params, topicPrefix);
    if (!route) return;
    const client = await deps.getReadOnlyClient(params, params.runtimePolicy);
    // getReadOnlyClient 可能在 await 中拉起新 runtime；restart listener 已清旧 route，且新
    // runtime 可能复用相同 key/subId。必须以对象身份复核，不能拿局部旧 route 发给新 CLI。
    if (!isCurrentV4SubscriptionRoute(route)) return;
    await client.request(
      V4_METHODS.conversationUnsubscribe,
      {
        topic: route.topic,
        subscriptionId: route.subscriptionId,
        connectionId: route.connectionId,
      },
      nibiProtocolEmptyResultSchema,
    );
    // request 在途时 runtime restart/重订阅可用相同 route key 建立新对象；
    // 迟到旧 response 只能清理它自己的 generation，不能按复合 key 删除新 route。
    if (isCurrentV4SubscriptionRoute(route)) forgetV4SubscriptionRoute(route);
  }

  async function resyncV4Route(params: NibiAgentConversationResyncParams, topicPrefix: string) {
    const route = resolveV4UnsubscribeRoute(params, topicPrefix);
    if (!route) throw new Error("fault.subscription.notOwned");
    const client = await deps.getReadOnlyClient(params, params.runtimePolicy);
    if (!isCurrentV4SubscriptionRoute(route)) {
      throw new Error("fault.subscription.notOwned");
    }
    const result = await client.request(
      V4_METHODS.conversationResync,
      {
        topic: route.topic,
        connectionId: route.connectionId,
        subscriptionId: route.subscriptionId,
        base: params.base,
        ...(params.forceSnapshot !== undefined ? { forceSnapshot: params.forceSnapshot } : {}),
      },
      v4ConversationResyncResultSchema,
    );
    // resync ACK 只对发起时的 route generation 有效。若 await 期间已 restart/重订阅，
    // 返回 stale success 会让 consumer 把旧 recovery 当作新 subscription 的恢复结果。
    if (!isCurrentV4SubscriptionRoute(route)) {
      throw new Error("fault.subscription.notOwned");
    }
    return result;
  }

  /**
   * 服务端「提供」（docs/dynamic-workflow/launch.md「Gray release」）：Host 读取一次并在本进程内固定。
   * 三点理由：
   *   1. 判定落在 client 就绪路径上，不能每次建会话都等远端——3.12.2 已因此回归过一次；
   *   2. 读取失败 fail-closed 且不再重试，避免离线时每条 create 都赔上一次请求超时；
   *   3. 服务端翻转灰度按设计在下一个 Host 进程生效（provider 侧另有 1h 快照与 forceRefresh）。
   * 远程 workspace 同样可用，所以这里不看 workspaceIdentity / remoteSessionId。
   */
  function resolveDynamicWorkflowOffer(): Promise<DynamicWorkflowClientConfig | undefined> {
    const resolve = state.options?.resolveDynamicWorkflowClientConfig;
    if (!resolve) return Promise.resolve(undefined);
    state.dynamicWorkflowOffer ??= (async () => {
      try {
        return await resolve();
      } catch (error) {
        logger.warn(undefined, "动态工作流灰度读取失败，按关闭处理", {
          errorMessage: error instanceof Error ? error.message : String(error),
        });
        return undefined;
      }
    })();
    return state.dynamicWorkflowOffer;
  }

  /** 用户选择（launch.md「The user's choice」）：本机设置权威每次现读；否则用 desktop 推来的值。 */
  async function resolveDynamicWorkflowUserMode(): Promise<DynamicWorkflowMode | undefined> {
    const read = state.options?.resolveDynamicWorkflowUserMode;
    if (!read) return state.pushedDynamicWorkflowUserMode;
    try {
      return normalizeDynamicWorkflowMode(await read());
    } catch (error) {
      // 设置读失败不能把功能关掉，也不能阻断建会话：按「跟随服务端」处理。
      logger.warn(undefined, "动态工作流用户选择读取失败，按跟随服务端处理", {
        errorMessage: error instanceof Error ? error.message : String(error),
      });
      return undefined;
    }
  }

  /**
   * 生效模式 = 闩住的「提供」+ 此刻的用户选择。策略同步与三条创建路径同源调用，所以不会出现
   * "策略说开、create 说关"的裂口；选择不闩，改设置后下一次建会话立刻拿到新值。
   * `onDemand` 原样送到 CLI：它决定十个工具是首请求就注册还是等首次 `/workflow`。
   *
   * 用户选择永远生效（launch.md「The user's choice」）：提供读取失败或拿不到值时按默认 disabled
   * 处理，再套用户选择——过去这里直接返回 disabled，离线启动的 Host 会连用户明确打开的功能一起关掉。
   * 没装配 resolver 的 Host 不接这个功能，选择不生效。
   */
  async function resolveDynamicWorkflowGate(): Promise<DynamicWorkflowMode> {
    if (!state.options?.resolveDynamicWorkflowClientConfig) return "disabled";
    const offer =
      (await resolveDynamicWorkflowOffer()) ??
      createDynamicWorkflowClientConfig(DEFAULT_DYNAMIC_WORKFLOW_MODE, "default");
    return applyDynamicWorkflowUserMode(offer, await resolveDynamicWorkflowUserMode()).mode;
  }

  /**
   * 把生效模式同步给一个 workspace 的 CLI（launch.md「The user's choice」）。同一 workspace 串行：
   * 每一步在执行时才读生效模式，后入队的步骤必然读到更新的选择，慢请求不会在新结论之后落地。
   * 与 CLI 已持有的策略相同就不发；关闭时发 enabled:false，让在线 CLI 的斜杠目录去掉 workflow。
   */
  function enqueueDynamicWorkflowPolicySync(entry: ActiveWorkspaceClient): Promise<void> {
    const workspaceKey = resolveWorkspaceKey(entry.workspace);
    const previous =
      state.dynamicWorkflowPolicySyncByWorkspaceKey.get(workspaceKey) ?? Promise.resolve();
    const current = previous
      .catch(() => {
        // 前一步异常已在下面消化；兜底保护避免队列链条中断。
      })
      .then(async () => {
        try {
          const mode = await resolveDynamicWorkflowGate();
          if (mode === entry.dynamicWorkflowPolicyMode) return;
          const enabled = isDynamicWorkflowModeEnabled(mode);
          await entry.client.request(
            nibiProtocolMethods.workspaceUpdateDynamicWorkflowPolicy,
            // mode 与布尔同行（launch.md「On demand: activation」）；只认布尔的旧 CLI 的 strict
            // schema 会拒绝 mode，走下面的 warn 分支保持缺省关闭——与其它非 -32601 错误同判。
            {
              workspace: buildWorkspaceRef(entry.workspace),
              enabled,
              ...(enabled ? { mode } : {}),
            },
            nibiWorkspaceUpdateDynamicWorkflowPolicyResultSchema,
          );
          entry.dynamicWorkflowPolicyMode = mode;
        } catch (error) {
          // -32601 是旧 CLI 的正常降级（其 z.object 也会丢掉 session flag，整体退回 disabled）；
          // 其它错误只记 warn，不阻断客户端就绪。
          if (!isProtocolMethodNotFoundError(error)) {
            logger.warn(undefined, "动态工作流策略同步失败，CLI 维持原策略", {
              workspaceKey,
              errorMessage: error instanceof Error ? error.message : String(error),
            });
          }
        }
      });
    state.dynamicWorkflowPolicySyncByWorkspaceKey.set(workspaceKey, current);
    return current;
  }

  /** 三条创建路径共用：布尔 + mode 的下发对（关闭时两者都缺席）。 */
  async function resolveDynamicWorkflowSessionFlags(): Promise<{
    dynamicWorkflowEnabled: boolean;
    dynamicWorkflowMode?: DynamicWorkflowMode;
  }> {
    const mode = await resolveDynamicWorkflowGate();
    return isDynamicWorkflowModeEnabled(mode)
      ? { dynamicWorkflowEnabled: true, dynamicWorkflowMode: mode }
      : { dynamicWorkflowEnabled: false };
  }

  function isHostWorktreeCommand(params: NibiAgentConversationCommandParams): boolean {
    return (params as { [HOST_WORKTREE_COMMAND]?: unknown })[HOST_WORKTREE_COMMAND] === true;
  }

  function assertNoHostOnlyWorktreeFields(envelope: CommandEnvelope): void {
    const payload = (envelope.payload ?? {}) as Record<string, unknown>;
    const forbidden =
      envelope.type === "createSession"
        ? payload.cwd !== undefined || payload.worktreeCreation !== undefined
        : envelope.type === "forkAssistant" && payload.targetCwd !== undefined;
    if (forbidden) throw new Error("worktree.host-only-field");
  }

  async function buildConversationCommandEnvelope(
    params: NibiAgentConversationCommandParams,
  ): Promise<CommandEnvelope> {
    const envelope = params.envelope;
    // cwd / worktreeCreation / targetCwd 只允许 Host 的 worktree 服务设置：渲染进程与手机经
    // RPC 传来的 JSON 无法携带 Symbol 键，因此不能伪造。
    if (!isHostWorktreeCommand(params)) assertNoHostOnlyWorktreeFields(envelope);
    if (envelope.type === "createSession") {
      const { dynamicWorkflowEnabled, dynamicWorkflowMode } =
        await resolveDynamicWorkflowSessionFlags();
      const payload = commandPayloadSchemas.createSession.parse(envelope.payload);
      const sessionId =
        params.projectId !== undefined || state.options?.prepareSessionCreation
          ? `session_${createHash("sha256")
              .update(
                JSON.stringify([
                  resolveWorkspaceKey(params),
                  envelope.clientId,
                  envelope.commandId,
                ]),
              )
              .digest("hex")
              .slice(0, 32)}`
          : payload.sessionId;
      const additionalDirectories =
        params.projectId !== undefined || state.options?.prepareSessionCreation
          ? await state.options?.prepareSessionCreation?.({
              ...params,
              sessionId: sessionId!,
              projectId: params.projectId ?? null,
              additionalDirectories: payload.additionalDirectories,
            })
          : payload.additionalDirectories;
      if (params.projectId !== undefined && !state.options?.prepareSessionCreation)
        throw new Error("project.creation-unavailable");
      return {
        ...envelope,
        payload: {
          ...payload,
          ...(dynamicWorkflowEnabled ? { dynamicWorkflowEnabled: true, dynamicWorkflowMode } : {}),
          ...(sessionId ? { sessionId } : {}),
          ...(additionalDirectories !== undefined ? { additionalDirectories } : {}),
        },
      };
    }
    if (envelope.type !== "sendText") return envelope;

    const payload = commandPayloadSchemas.sendText.parse(envelope.payload);
    // 读取持久化 cronAutomationId 后不能把整个绑定会话永久视为 automation
    // 执行上下文。用户后续主动输入也因此丢失 CronUpdate/CronDelete。这里只认本轮 payload；
    // automation runId 漏传 payload 的兼容识别由 CLI 的 resolveTurnAutomationId 兜底。
    if (payload.automationId) {
      // desktop continuous 的 automation 派发不一定经过 task adapter；在协议信封处合并本轮
      // denylist，且不覆盖调用方已有策略。
      return {
        ...envelope,
        payload: {
          ...payload,
          toolDisallowlist: mergeAutomationMutationToolDenylist(payload.toolDisallowlist ?? []),
        },
      };
    }
    return envelope;
  }

  return {
    v4ConnectionIdFor,
    resolveV4Connection,
    rememberV4SubscriptionRoute,
    clearV4SubscriptionRoutes,
    unsubscribeV4Route,
    resyncV4Route,
    resolveDynamicWorkflowUserMode,
    enqueueDynamicWorkflowPolicySync,
    resolveDynamicWorkflowSessionFlags,
    buildConversationCommandEnvelope,
  };
}
