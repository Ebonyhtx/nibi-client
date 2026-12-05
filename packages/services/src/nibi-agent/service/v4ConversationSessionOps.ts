import {
  isAuxiliarySessionKind,
  NIBI_AGENT_PROVIDER,
  nibiProtocolMethods,
  nibiSessionListResultSchema,
  resolveWorkspaceKey,
} from "@nibi/shared";
import {
  clientHelloSchema,
  commandAckSchema,
  commandPayloadSchemas,
  commandsQueryParamsSchema,
  commandsQueryResultSchema,
  conversationTopic,
  MAX_LEGACY_TASK_IDS_PER_SUBSCRIBE,
  sessionsIndexReconcileResultSchema,
  sessionsIndexTopic,
  V4_METHODS,
  V4_WIRE_PROTOCOL_VERSION,
  v4ConnectionFlowResultSchema,
  v4ConversationSubscribeResultSchema,
  v4SessionsIndexSubscribeResultSchema,
  v4WorkspaceConfigSubscribeResultSchema,
  workspaceConfigTopic,
  type CommandAck,
  type CommandKey,
} from "@nibi/shared/nibi-protocol-v4";
import { ensureIndependentPlanSupport, supportsHistoryFirst } from "../independentPlanSupport.js";
import type {
  INibiAgentService,
  NibiAgentCommandsQueryParams,
  NibiAgentConnectionFlowParams,
  NibiAgentConversationCommandParams,
  NibiAgentConversationResyncParams,
  NibiAgentConversationSubscribeParams,
  NibiAgentConversationUnsubscribeParams,
  NibiAgentSessionsIndexSubscribeParams,
  NibiAgentWorkspaceConfigSubscribeParams,
  NibiAgentWorkspaceTarget,
} from "../nibiAgent.js";
import { collectBrowserAmbientContext } from "../nibiAgentBrowserAmbientContext.js";
import { readTrustedNibiAgentV4Connection } from "../nibiAgentConnectionScope.js";
import type { ClientPoolOps } from "./clientPool.js";
import {
  buildWorkspaceRef,
  guardPluginPromptMentionsUsable,
  requiresProviderRegistryRefresh,
  supportsLegacyRemoteTaskAllowlist,
} from "./helpers.js";
import type { ProviderAuthAndPreferencesOps } from "./providerAuthAndPreferences.js";
import { logger, type NibiAgentRuntimeState } from "./types.js";
import type { V4RoutingAndWorkflowOps } from "./v4RoutingAndWorkflow.js";

export type V4ConversationSessionPublicOps = Pick<
  INibiAgentService,
  | "helloConversationV4"
  | "initializeConversationV4"
  | "setConnectionFlowStateV4"
  | "subscribeConversationV4"
  | "unsubscribeConversationV4"
  | "resyncConversationV4"
  | "sendConversationCommandV4"
  | "queryConversationCommandsV4"
  | "queryCommandResult"
  | "reconcileSessionsIndexV4"
  | "subscribeSessionsIndexV4"
  | "unsubscribeSessionsIndexV4"
  | "resyncSessionsIndexV4"
  | "subscribeWorkspaceConfigV4"
  | "unsubscribeWorkspaceConfigV4"
  | "resyncWorkspaceConfigV4"
>;

export function createV4ConversationSessionOps(
  state: NibiAgentRuntimeState,
  deps: {
    clientPool: Pick<ClientPoolOps, "getClient" | "getReadOnlyClient">;
    authOps: Pick<ProviderAuthAndPreferencesOps, "ensureAccountProviderConfigSynced">;
    v4Routing: V4RoutingAndWorkflowOps;
  },
): V4ConversationSessionPublicOps {
  return {
    // ── v4 conversation 通道（竖切）：host 只做透传，不落任何业务状态 ──
    async helloConversationV4() {
      return {
        kind: "hello" as const,
        protocolVersion: V4_WIRE_PROTOCOL_VERSION,
        connectionId: state.v4ConnectionId,
        clientMode: "desktop-continuous" as const,
        deliveryProfile: "continuous" as const,
        serverTime: Date.now(),
        capabilities: {
          nativeDialogs: true,
          localTerminal: true,
          binaryFrames: false,
          compression: "none" as const,
          workspaceHookReview: true,
          independentPlanState: true,
          // 与 connection scope 的 hello 同一份能力集：直连 base service 的宿主内部消费者
          // 也能收到 `workflowRun.*` 增量（是否真收由它自己的 clientHello 决定）。
          workflowRunDeltas: true,
          historyFirst: true,
        },
        auth: {},
      };
    },

    async initializeConversationV4(rawClientHello) {
      clientHelloSchema.parse(rawClientHello);
    },

    async setConnectionFlowStateV4(params: NibiAgentConnectionFlowParams) {
      const trusted = readTrustedNibiAgentV4Connection(params);
      if (!trusted) throw new Error("fault.connection.flowControlUntrusted");
      const client = await deps.clientPool.getReadOnlyClient(params);
      await client.request(
        V4_METHODS.connectionFlow,
        { connectionId: trusted.connectionId, state: params.state },
        v4ConnectionFlowResultSchema,
      );
    },

    async subscribeConversationV4(params: NibiAgentConversationSubscribeParams) {
      const subscribeStartedAt = performance.now();
      const existingClient = state.processManager.getExistingClient(params);
      const cliProcessState: "reused" | "spawned" =
        existingClient && !existingClient.isDisposed ? "reused" : "spawned";
      const cliBootstrapStartedAt = performance.now();
      // 历史 topic 是任务列表点击后的只读事实源。provider/model 未配置时若复用
      // 模型执行门禁，列表虽然能出现但点击后仍无法打开；订阅只启动 CLI，不提升写能力。
      const taskMetaStartedAt = performance.now();
      const resumeThoughtLevelPromise = state.automationTaskIndexRepo
        .getTaskMeta({
          workspacePath: params.workspacePath,
          workspaceIdentity: params.workspaceIdentity,
          taskId: params.sessionId,
        })
        .then((meta) => meta?.thoughtLevel?.trim() || undefined)
        .catch((error) => {
          // desktop-continuous 的 V4 冷订阅绕过 task adapter，旧 session 没有
          // Agent durable selection 时也就丢了 task-local thought。索引读取失败仍允许只读恢复。
          logger.warn(undefined, "读取 V4 cold resume thought hint 失败，继续无 hint 订阅", {
            error: error instanceof Error ? error.message : String(error),
            event: "v4.conversation.subscribe.resume_thought_hint_failed",
            sessionId: params.sessionId,
            workspaceIdentity: params.workspaceIdentity ?? null,
            workspaceKey: resolveWorkspaceKey(params),
            workspacePath: params.workspacePath,
          });
          return undefined;
        });
      const client = await deps.clientPool.getReadOnlyClient(params);
      const cliBootstrapMs =
        cliProcessState === "spawned"
          ? Math.max(0, Math.round(performance.now() - cliBootstrapStartedAt))
          : undefined;
      // conversation 冷订阅会在 CLI 内部直接恢复历史 Session 并立即发布首帧。
      // 若 Account Config 尚未到达，首帧会先按缺少 Account Overlay 的 Registry 解析；这里只建立
      // Account Config 顺序屏障，不提升模型执行权限。Nibi Built-in / Personal 仍由 Worker 维护。
      const connection = deps.v4Routing.resolveV4Connection(params);
      const topic = conversationTopic(params.sessionId);
      const resolveDirectories = async () => {
        const resolveSessionDirectories = state.options?.resolveSessionDirectories;
        if (!resolveSessionDirectories) {
          return undefined;
        }
        let directorySessionId = params.sessionId;
        // 子会话按设计不进主任务索引；直接查 child 的项目会被远端必选项目校验拒绝。
        // 旧 child 索引也不能证明主任务身份；只信 Agent 持久化父链，再执行原项目校验。
        const visited = new Set<string>();
        while (true) {
          if (visited.has(directorySessionId)) throw new Error("project.session-lineage-invalid");
          visited.add(directorySessionId);
          const { sessions } = await client.request(
            nibiProtocolMethods.sessionList,
            { workspace: buildWorkspaceRef(params), sessionIds: [directorySessionId] },
            nibiSessionListResultSchema,
          );
          const session = sessions.find((entry) => entry.sessionId === directorySessionId);
          if (!session) {
            if (directorySessionId !== params.sessionId) {
              throw new Error("project.session-lineage-invalid");
            }
            break;
          }
          if (
            resolveWorkspaceKey(session.workspace) !== resolveWorkspaceKey(params) ||
            session.workspace.workspacePath !== params.workspacePath
          ) {
            throw new Error("project.session-lineage-invalid");
          }
          if (!isAuxiliarySessionKind(session.sessionKind)) break;
          if (!session.parentSessionId) throw new Error("project.session-lineage-invalid");
          directorySessionId = session.parentSessionId;
        }
        return resolveSessionDirectories({
          ...params,
          sessionId: directorySessionId,
        });
      };
      const providerRegistryStartedAt = performance.now();
      let providerRegistrySyncMs = 0;
      const [resumeThoughtLevel, , historyFirst, additionalDirectories] = await Promise.all([
        resumeThoughtLevelPromise,
        deps.authOps
          .ensureAccountProviderConfigSynced({
            client,
            reason: "conversation_subscribe",
            workspace: params,
            refreshRegistry: true,
          })
          .then(() => {
            providerRegistrySyncMs = Math.max(
              0,
              Math.round(performance.now() - providerRegistryStartedAt),
            );
          }),
        connection.historyFirst === true ? supportsHistoryFirst(client) : Promise.resolve(false),
        resolveDirectories(),
      ]);
      const taskMetaReadMs = Math.max(0, Math.round(performance.now() - taskMetaStartedAt));
      const cliRequestStartedAt = performance.now();
      const result = await client.request(
        V4_METHODS.conversationSubscribe,
        {
          topic,
          connectionId: connection.connectionId,
          clientMode: connection.clientMode,
          // 与 clientMode 同族的可信位（10 §3.1）：只由这里从连接的 clientHello 注入。
          // 缺席即 CLI 按旧消费者发整键 patch，并先裁到旧界——重订阅、recovery、手机
          // relay attachment 都走这一条 subscribe，所以这一处写全即可。
          ...(connection.workflowRunDeltas === true ? { workflowRunDeltas: true } : {}),
          ...(historyFirst
            ? {
                historyFirst: true,
                ...(params.retryInitialization
                  ? { retryInitialization: params.retryInitialization }
                  : {}),
              }
            : {}),
          // Bug 根因：冷订阅过去只传 sessionId，CLI 只能从历史 session.path 反推
          // workspace 身份；该路径已可能被 path.resolve 改写。当前 attachment 才是权威来源。
          workspace: buildWorkspaceRef(params),
          ...(resumeThoughtLevel ? { resumeThoughtLevel } : {}),
          ...(additionalDirectories !== undefined ? { additionalDirectories } : {}),
          ...(params.base ? { base: params.base } : {}),
          ...(params.visibility ? { visibility: params.visibility } : {}),
        },
        v4ConversationSubscribeResultSchema,
      );
      const cliRequestMs = Math.max(0, Math.round(performance.now() - cliRequestStartedAt));
      const hostPrepareMs = Math.max(0, Math.round(cliRequestStartedAt - subscribeStartedAt));
      const openTiming = {
        ...(result.ack.openTiming ? result.ack.openTiming : {}),
        version: 1 as const,
        hostPrepareMs,
        ...(cliBootstrapMs !== undefined ? { cliBootstrapMs } : {}),
        cliProcessState,
        providerRegistrySyncMs,
        taskMetaReadMs,
        cliRequestMs,
      };
      deps.v4Routing.rememberV4SubscriptionRoute(
        params,
        topic,
        result.ack.subscriptionId,
        connection.connectionId,
      );
      return {
        ...result,
        ack: {
          ...result.ack,
          openTiming,
        },
      };
    },

    async unsubscribeConversationV4(params: NibiAgentConversationUnsubscribeParams) {
      await deps.v4Routing.unsubscribeV4Route(params, "conversation/");
    },

    async resyncConversationV4(params: NibiAgentConversationResyncParams) {
      return deps.v4Routing.resyncV4Route(params, "conversation/");
    },

    async sendConversationCommandV4(params: NibiAgentConversationCommandParams) {
      const client = await deps.clientPool.getClient(params);
      const planPayload = params.envelope.payload as {
        planEnabled?: boolean;
        config?: { planEnabled?: boolean };
        firstInput?: { planEnabled?: boolean };
      };
      if (
        planPayload.planEnabled ||
        planPayload.config?.planEnabled ||
        planPayload.firstInput?.planEnabled
      ) {
        await ensureIndependentPlanSupport(client);
      }
      // RPC facade 会清掉调用方可伪造的顶层 clientMode，再用 trusted carrier 注入 host
      // 真值；host 内部 adapter 直调仍兼容显式 clientMode。
      const commandClientMode =
        readTrustedNibiAgentV4Connection(params)?.clientMode ??
        params.clientMode ??
        "desktop-continuous";
      let envelope = await deps.v4Routing.buildConversationCommandEnvelope(params);
      if (envelope.type === "sendText") {
        // 发送侧兜底：Plugin mention 只能引用当前可用（已启用且有权限）的插件。
        // UI 已挡住商店试用入口，这里覆盖旧界面/快捷键/远控命令等绕过路径。
        const text = (envelope.payload as { text?: unknown }).text;
        if (typeof text === "string") {
          await guardPluginPromptMentionsUsable(client, params, text);
        }
      }
      if (requiresProviderRegistryRefresh(envelope.type)) {
        await deps.authOps.ensureAccountProviderConfigSynced({
          client,
          reason: "v4_command",
          workspace: params,
          refreshRegistry: true,
        });
      }
      // TTFT 首版只允许可信桌面本地 continuous，手机/远端透传不能开启本地观测。
      if (
        commandClientMode !== "desktop-continuous" ||
        params.workspaceIdentity?.trim() ||
        params.remoteSessionId
      ) {
        const { ttft: _ttft, ...withoutTtft } = envelope;
        envelope = withoutTtft;
      }
      if (envelope.type === "sendText" && envelope.sessionId) {
        const sessionId = envelope.sessionId;
        const payload = {
          ...commandPayloadSchemas.sendText.parse(envelope.payload),
          inputOrigin:
            commandClientMode === "web-remote-replayable"
              ? ("mobile" as const)
              : ("desktop" as const),
        };
        envelope = { ...envelope, payload };
        const browserAmbientContext = await collectBrowserAmbientContext(
          state.options?.browserControlExecutor,
          {
            sessionId,
            workspacePath: params.workspacePath,
            ...(params.workspaceIdentity ? { workspaceIdentity: params.workspaceIdentity } : {}),
            ...(params.remoteSessionId ? { remoteSessionId: params.remoteSessionId } : {}),
            clientMode: commandClientMode,
          },
        );
        if (browserAmbientContext) {
          envelope = {
            ...envelope,
            payload: { ...payload, browserAmbientContext },
          };
        }
      }
      const discardPreparedSession = (taskId: string) => {
        const discard = state.options?.discardPreparedSession;
        if (!discard) return;
        void discard({
          workspacePath: params.workspacePath,
          ...(params.workspaceIdentity ? { workspaceIdentity: params.workspaceIdentity } : {}),
          taskId,
        }).catch((error: unknown) => {
          logger.warn(undefined, "清理 createSession 占位行失败", {
            taskId,
            error: error instanceof Error ? error.message : String(error),
          });
        });
      };
      const ack: CommandAck = await client.request(V4_METHODS.command, envelope, commandAckSchema);
      // createSession 被明确拒绝时不可能产生 CLI 会话，预留行必须立刻回收；transport
      // 异常不在此列（命令可能已被处理，等 reconcile 证据）。deleteSession 确认回收后，
      // draft prewarm 的占位行也失去存在理由。
      if (envelope.type === "createSession") {
        const preparedSessionId =
          typeof envelope.payload === "object" && envelope.payload !== null
            ? (envelope.payload as { sessionId?: unknown }).sessionId
            : undefined;
        if (
          typeof preparedSessionId === "string" &&
          (ack.status === "rejected" || ack.status === "stale" || ack.status === "failed")
        ) {
          discardPreparedSession(preparedSessionId);
        }
      } else if (
        envelope.type === "deleteSession" &&
        envelope.sessionId &&
        (ack.status === "accepted" || ack.status === "noop" || ack.status === "duplicate")
      ) {
        discardPreparedSession(envelope.sessionId);
      }
      // Prompt command 在 committed TurnStarted 或 committed WorkspaceHookReviewRequested
      // 任一 authority 到达后即返回；人工审核不能占用 Host RPC，因此继续使用统一默认
      // timeout/watchdog。放宽到审核领域 deadline 只会掩盖串行协议队列死锁。
      // duplicate 只证明 commandId 曾处理过，不证明其目标仍是当前 session 配置。
      // 旧 B 命令在用户已切 C 后重放时，不能借 duplicate 把派生缓存再改回 B。
      return ack;
    },

    async queryConversationCommandsV4(params: NibiAgentCommandsQueryParams) {
      if (!readTrustedNibiAgentV4Connection(params)) {
        throw new Error("fault.command.queryConnectionUntrusted");
      }
      const query = commandsQueryParamsSchema.parse({
        commands: params.commands,
        ...(params.clock ? { clock: true } : {}),
      });
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(V4_METHODS.commandsQuery, query, commandsQueryResultSchema);
    },

    async queryCommandResult(params: NibiAgentWorkspaceTarget & { key: CommandKey }) {
      // 命令结果是 CLI 的事实；Host 内部查询不经 RPC 可信 carrier，直接使用只读连接。
      // 进程已退出时以只读方式拉起，读取持久化的命令记录。
      const client = await deps.clientPool.getReadOnlyClient(params);
      const result = await client.request(
        V4_METHODS.commandsQuery,
        commandsQueryParamsSchema.parse({ commands: [params.key] }),
        commandsQueryResultSchema,
      );
      return result.results[0]?.result ?? "unknown";
    },

    // ── sessions-index 通道（列表活性）：复用 conversationSubscribe RPC，
    // 按 topic 前缀由 CLI server 分派 ──
    async reconcileSessionsIndexV4(params) {
      const client = await deps.clientPool.getReadOnlyClient(params, "existing-only");
      return client.request(
        V4_METHODS.sessionsIndexReconcile,
        { workspaceId: resolveWorkspaceKey(params), sessionIds: params.sessionIds },
        sessionsIndexReconcileResultSchema,
      );
    },

    async subscribeSessionsIndexV4(params: NibiAgentSessionsIndexSubscribeParams) {
      // 侧栏会同时登记所有 restored workspace。被动订阅若使用启动型 client，
      // workspace 数量会直接放大成 CLI 数量；existing-only 缺 runtime 时只进入 dormant。
      const client = await deps.clientPool.getReadOnlyClient(params, params.runtimePolicy);
      const connection = deps.v4Routing.resolveV4Connection(
        params,
        deps.v4Routing.v4ConnectionIdFor(params.subscriberScope),
      );
      const topic = sessionsIndexTopic(resolveWorkspaceKey(params));
      // 3.3.6 的 CLI session 未写 remote workspace_id，但同版本 host task index
      // 已按完整 identity 隔离。升级时必须用当前 workspaceKey 下的 taskId 作归属证明；
      // 禁止只把 workspacePath 传给 CLI，否则同路径不同 SSH/WSL authority 会互相认领历史。
      let legacyTaskIds: string[] = [];
      if (supportsLegacyRemoteTaskAllowlist(params.workspaceIdentity)) {
        try {
          legacyTaskIds = (
            await state.automationTaskIndexRepo.listTaskMetas({
              workspacePath: params.workspacePath,
              workspaceIdentity: params.workspaceIdentity,
              provider: NIBI_AGENT_PROVIDER,
            })
          )
            .slice(0, MAX_LEGACY_TASK_IDS_PER_SUBSCRIBE)
            .map((task) => task.taskId);
        } catch (error) {
          // 归属证明只用于升级迁移；task index 不可用时仍要让已有完整
          // identity 的 3.4 会话走严格查询，不能让兼容读取故障变成整个列表不可用。
          logger.warn(undefined, "读取远端历史任务归属证明失败，继续按严格 identity 订阅", {
            error: error instanceof Error ? error.message : String(error),
            event: "sessions_index.legacy_remote_allowlist_read_failed",
            workspaceIdentity: params.workspaceIdentity,
            workspacePath: params.workspacePath,
          });
        }
      }
      const result = await client.request(
        V4_METHODS.conversationSubscribe,
        {
          topic,
          connectionId: connection.connectionId,
          clientMode: connection.clientMode,
          ...(legacyTaskIds.length > 0 ? { legacyTaskIds } : {}),
          ...(params.base ? { base: params.base } : {}),
          ...(params.visibility ? { visibility: params.visibility } : {}),
        },
        v4SessionsIndexSubscribeResultSchema,
      );
      deps.v4Routing.rememberV4SubscriptionRoute(
        params,
        topic,
        result.ack.subscriptionId,
        connection.connectionId,
      );
      return result;
    },

    async unsubscribeSessionsIndexV4(params: NibiAgentConversationUnsubscribeParams) {
      await deps.v4Routing.unsubscribeV4Route(params, "sessions-index/");
    },

    async resyncSessionsIndexV4(params: NibiAgentConversationResyncParams) {
      return deps.v4Routing.resyncV4Route(params, "sessions-index/");
    },

    // ── workspace-config 通道（配置目录活性）：复用 conversationSubscribe RPC，
    // 按 topic 前缀由 CLI server 分派 ──
    async subscribeWorkspaceConfigV4(params: NibiAgentWorkspaceConfigSubscribeParams) {
      const client = await deps.clientPool.getReadOnlyClient(params, params.runtimePolicy);
      const connection = deps.v4Routing.resolveV4Connection(
        params,
        deps.v4Routing.v4ConnectionIdFor(params.subscriberScope),
      );
      const topic = workspaceConfigTopic(resolveWorkspaceKey(params));
      const result = await client.request(
        V4_METHODS.conversationSubscribe,
        {
          topic,
          connectionId: connection.connectionId,
          clientMode: connection.clientMode,
          ...(params.base ? { base: params.base } : {}),
          ...(params.visibility ? { visibility: params.visibility } : {}),
        },
        v4WorkspaceConfigSubscribeResultSchema,
      );
      deps.v4Routing.rememberV4SubscriptionRoute(
        params,
        topic,
        result.ack.subscriptionId,
        connection.connectionId,
      );
      return result;
    },

    async unsubscribeWorkspaceConfigV4(params: NibiAgentConversationUnsubscribeParams) {
      await deps.v4Routing.unsubscribeV4Route(params, "workspace-config/");
    },

    async resyncWorkspaceConfigV4(params: NibiAgentConversationResyncParams) {
      return deps.v4Routing.resyncV4Route(params, "workspace-config/");
    },
  };
}
