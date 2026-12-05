import { INibiSessionService, type ServiceCollection } from "@nibi/services";
import {
  HostResponseTypes,
  resolveWorkspaceKey,
  type NibiPromptAttachment,
  type NibiStreamEvent,
  type NibiTaskMeta,
  type TaskStreamMirrorableEvent,
  type TraceId,
} from "@nibi/shared";
import { createHostRemoteWorkspaceProxyState } from "../hostRemoteWorkspaceProxyState.js";
import type { createHostWorkspaceTaskTracker } from "../hostWorkspaceTaskTracker.js";
import type { createTaskRealtimeBridgeForHostInit } from "../taskRealtimeBridge.js";
import type { HostLogger } from "./types.js";

function isNibiTaskMeta(value: unknown): value is NibiTaskMeta {
  return (
    typeof value === "object" &&
    value !== null &&
    "taskId" in value &&
    "workspacePath" in value &&
    "traceId" in value &&
    typeof (value as { taskId?: unknown }).taskId === "string" &&
    typeof (value as { workspacePath?: unknown }).workspacePath === "string" &&
    typeof (value as { traceId?: unknown }).traceId === "string"
  );
}

function isRemoteMirrorableStreamEvent(event: NibiStreamEvent): event is TaskStreamMirrorableEvent {
  return event.type !== "task_stream_mirror_batch" && event.type !== "task_snapshot_updated";
}

export function createRemoteTaskReportingFactory(deps: {
  parentPort: Electron.ParentPort | undefined;
  logger: HostLogger;
  workspaceTaskTracker: ReturnType<typeof createHostWorkspaceTaskTracker>;
  incrementUntrackedPromptRpcCount: () => void;
  decrementUntrackedPromptRpcCount: () => void;
}) {
  const { parentPort, logger, workspaceTaskTracker } = deps;

  function createReportingRemoteNibiTaskService<T extends object>(
    service: T,
    options?: {
      reportRunningPromptCount?: boolean;
      taskRealtimePort?: ReturnType<typeof createTaskRealtimeBridgeForHostInit>;
      materializePromptAttachments?: (params: {
        taskId: string;
        traceId: TraceId;
        content: string;
        attachments?: NibiPromptAttachment[];
      }) => Promise<{ content: string; attachments?: NibiPromptAttachment[] }>;
    },
  ): T {
    const workspaceProxyState = createHostRemoteWorkspaceProxyState();

    function forwardSessionMessageRequest(request: unknown): void {
      parentPort?.postMessage({
        type: HostResponseTypes.SessionMessageSendRequested,
        request,
      });
    }

    function subscribeSessionMessageRequests(target: T, meta: NibiTaskMeta): void {
      const onDynamicWorkspaceEvent = Reflect.get(target, "onDynamicWorkspaceEvent");
      if (typeof onDynamicWorkspaceEvent !== "function") {
        return;
      }
      const subscribe = onDynamicWorkspaceEvent.call(target, {
        workspacePath: meta.workspacePath,
        ...(meta.workspaceIdentity ? { workspaceIdentity: meta.workspaceIdentity } : {}),
      });
      if (typeof subscribe !== "function") {
        return;
      }
      workspaceProxyState.ensureWorkspaceSubscription(meta, () =>
        subscribe((event: unknown) => {
          if (
            typeof event === "object" &&
            event !== null &&
            (event as { type?: unknown }).type === "workspace_session_message_send_requested"
          ) {
            forwardSessionMessageRequest((event as { request?: unknown }).request);
          }
        }),
      );
    }

    function rememberTaskMeta(result: unknown): void {
      if (isNibiTaskMeta(result)) {
        workspaceProxyState.rememberTaskMeta(result);
        subscribeSessionMessageRequests(service, result);
        parentPort?.postMessage({
          type: HostResponseTypes.SessionRouteAnnounce,
          route: {
            sessionId: result.taskId,
          },
        });
      }
    }

    function rememberTaskMetasFromResult(result: unknown): void {
      if (Array.isArray(result)) {
        for (const item of result) {
          rememberTaskMetasFromResult(item);
        }
        return;
      }
      rememberTaskMeta(result);
      if (typeof result !== "object" || result === null) {
        return;
      }
      const items = (result as { items?: unknown }).items;
      if (Array.isArray(items)) {
        for (const item of items) {
          rememberTaskMeta(item);
        }
      }
      const snapshot = (result as { snapshot?: unknown }).snapshot;
      if (typeof snapshot === "object" && snapshot !== null) {
        rememberTaskMeta((snapshot as { meta?: unknown }).meta);
      }
      rememberTaskMeta((result as { meta?: unknown }).meta);
    }

    async function prepareRemotePromptParams(params: {
      taskId: string;
      traceId: TraceId;
      content: string;
      attachments?: NibiPromptAttachment[];
    }): Promise<{
      taskId: string;
      traceId: TraceId;
      content: string;
      attachments?: NibiPromptAttachment[];
    }> {
      if (!options?.materializePromptAttachments) {
        return params;
      }
      return {
        ...params,
        ...(await options.materializePromptAttachments(params)),
      };
    }

    async function mirrorRemotePrompt(
      target: T,
      sendPrompt: (...args: unknown[]) => Promise<unknown>,
      params: {
        taskId: string;
        traceId: TraceId;
        content: string;
        attachments?: NibiPromptAttachment[];
      },
    ): Promise<unknown> {
      const taskRealtimePort = options?.taskRealtimePort;
      const meta = workspaceProxyState.getTaskMeta(params.taskId);
      if (!taskRealtimePort || !meta) {
        return sendPrompt.call(target, params);
      }

      const mirrorTarget = {
        workspacePath: meta.workspacePath,
        workspaceIdentity: meta.workspaceIdentity,
        workspaceKey: resolveWorkspaceKey(meta),
        taskId: params.taskId,
        runId: params.traceId,
        traceId: params.traceId,
      };
      const leaseResult = await taskRealtimePort
        .acquireTaskRunLease(mirrorTarget)
        .catch((error: unknown) => {
          logger.warn("Bot remote runtime realtime lease failed:", error);
          return null;
        });
      if (!leaseResult?.acquired) {
        return sendPrompt.call(target, params);
      }

      taskRealtimePort.publishStreamOp(mirrorTarget, {
        kind: "user_message",
        messageId: `user-${params.traceId}`,
        content: params.content,
        attachments: params.attachments,
        timestamp: Date.now(),
      });

      // 写路径（send/stop/交互回执）已收敛 v4 命令面；本镜像属**读路径**：
      // taskRealtimePort → taskRealtimeBus → 订阅该 workspace 的**另一台 Host**（observer/relay_owner）。
      //
      // 订阅必须走 `onDynamicTaskEvent`：它会在 legacy `session/subscribe` 返回 -32601 时激活
      // v4 帧投影；`onDynamicStreamEvent` 只读本地 emitter，永远不会触发那次激活，Rust 内核下
      // 镜像因此收不到任何事件。`deliveryKind: "replayable"` 让首帧带上运行中回合的现状。
      //
      // 注意 1：手机远控不走这里。手机端经 Relay V2 的 RPC 隧道直接收发 v4 协议帧
      // （subscribeConversation / row.appended / pendingInteractions 都在手机端 bundle 里）。
      // 注意 2：目前没有任何调用方给 createReportingRemoteNibiTaskService 传
      // `taskRealtimePort`，所以 mirrorRemotePrompt 在函数入口就返回——这段是 Host 间镜像的
      // 预留路径，不是活链。改它不会影响线上行为，别据此推断手机端被修过。
      const dynamicTaskEvent = Reflect.get(target, "onDynamicTaskEvent");
      const streamDisposable =
        typeof dynamicTaskEvent === "function"
          ? dynamicTaskEvent.call(target, {
              workspacePath: meta.workspacePath,
              workspaceIdentity: meta.workspaceIdentity,
              taskId: params.taskId,
              // observer 是跨 Host 的镜像订阅：首帧要能补上运行中回合的现状。
              deliveryKind: "replayable",
            })((event: NibiStreamEvent) => {
              if (isRemoteMirrorableStreamEvent(event)) {
                taskRealtimePort.publishStreamOp(mirrorTarget, {
                  kind: "stream_event",
                  event,
                });
              }
            })
          : null;

      try {
        return await sendPrompt.call(target, params);
      } finally {
        // 远端 nibi-server 没有 desktop realtime port；由窗口 Host 内的
        // remote facade 接管 lease 和 stream mirror，确保 UI 能持续收到远端会话流。
        streamDisposable?.dispose();
        taskRealtimePort.releaseTaskRunLease(mirrorTarget);
      }
    }

    function finishWorkspaceTask(taskId: string, meta: NibiTaskMeta): void {
      workspaceProxyState.disposeTaskReadySubscription(taskId);
      workspaceTaskTracker.finish(taskId, meta);
    }

    function beginWorkspaceTask(target: T, taskId: string, meta: NibiTaskMeta): boolean {
      const started = workspaceTaskTracker.begin(taskId, meta);
      if (!started) {
        return false;
      }
      const onDynamicTaskReady = Reflect.get(target, "onDynamicTaskReady");
      if (typeof onDynamicTaskReady !== "function") {
        workspaceTaskTracker.finish(taskId, meta);
        throw new Error("remote NIBI task service does not expose onDynamicTaskReady");
      }
      const subscribe = onDynamicTaskReady.call(target, taskId);
      if (typeof subscribe !== "function") {
        workspaceTaskTracker.finish(taskId, meta);
        throw new Error("remote NIBI task ready event is not subscribable");
      }
      workspaceProxyState.trackTaskReady(
        taskId,
        meta,
        (listener) => subscribe(listener),
        () => finishWorkspaceTask(taskId, meta),
      );
      return true;
    }

    // remote workspace 的 Nibi Agent manager 跑在远端 server，desktop main 不能直接看到
    // `handles` 状态。sendPrompt Promise 只是远端 ACK，必须等待 task ready 才能允许回收 workspace。
    return new Proxy(service, {
      get(target, property, receiver) {
        const value = Reflect.get(target, property, receiver);
        if (
          (property === "createTask" || property === "resumeTask") &&
          typeof value === "function"
        ) {
          return async (...args: unknown[]) => {
            const result = await value.apply(target, args);
            rememberTaskMeta(result);
            return result;
          };
        }
        if (
          (property === "listTasks" ||
            property === "listPinnedTasks" ||
            property === "listTaskList" ||
            property === "listArchivedTasks" ||
            property === "getTaskMeta" ||
            property === "getTaskSnapshot" ||
            property === "getTaskSnapshotWithEtag") &&
          typeof value === "function"
        ) {
          return async (...args: unknown[]) => {
            const result = await value.apply(target, args);
            rememberTaskMetasFromResult(result);
            return result;
          };
        }
        if (property === "releaseWorkspacePreparation" && typeof value === "function") {
          return async (...args: unknown[]) => {
            const result = await value.apply(target, args);
            const context = args[0];
            if (
              typeof context === "object" &&
              context !== null &&
              typeof (context as { workspacePath?: unknown }).workspacePath === "string"
            ) {
              const workspaceContext = context as {
                workspacePath: string;
                workspaceIdentity?: string;
              };
              // pooled Host 不随 tab 退出；runtime 成功释放后必须同步解除 Host 代理层引用，
              // 否则 task meta 和动态事件 listener 会在整个应用生命周期内单调增长。
              workspaceProxyState.clearWorkspace(workspaceContext);
              workspaceTaskTracker.clearWorkspace(workspaceContext);
            }
            return result;
          };
        }
        const shouldWrapSendPrompt =
          options?.reportRunningPromptCount !== false ||
          Boolean(options?.taskRealtimePort) ||
          Boolean(options?.materializePromptAttachments);
        if (property !== "sendPrompt" || typeof value !== "function" || !shouldWrapSendPrompt) {
          return value;
        }

        return async (...args: unknown[]) => {
          let trackedTask: { taskId: string; meta: NibiTaskMeta; started: boolean } | undefined;
          let tracksOnlyRpcLifetime = false;
          try {
            const params = args[0];
            if (
              typeof params === "object" &&
              params !== null &&
              typeof (params as { taskId?: unknown }).taskId === "string" &&
              typeof (params as { traceId?: unknown }).traceId === "string" &&
              typeof (params as { content?: unknown }).content === "string"
            ) {
              const promptParams = params as {
                taskId: string;
                traceId: TraceId;
                content: string;
                attachments?: NibiPromptAttachment[];
              };
              const taskMeta = workspaceProxyState.getTaskMeta(promptParams.taskId) as
                | NibiTaskMeta
                | undefined;
              if (taskMeta) {
                trackedTask = {
                  taskId: promptParams.taskId,
                  meta: taskMeta,
                  started: beginWorkspaceTask(target, promptParams.taskId, taskMeta),
                };
              } else if (options?.reportRunningPromptCount !== false) {
                // task meta 缺失时无法安全伪造 workspace identity；仅保留 ACK 期间的 Host 退出诊断，
                // 不让该 fallback 参与 workspace runtime 的释放裁决。
                tracksOnlyRpcLifetime = true;
                deps.incrementUntrackedPromptRpcCount();
              }
              const preparedParams = await prepareRemotePromptParams(promptParams);
              return await mirrorRemotePrompt(
                target,
                value.bind(target) as (...promptArgs: unknown[]) => Promise<unknown>,
                preparedParams,
              );
            }
            if (options?.reportRunningPromptCount !== false) {
              tracksOnlyRpcLifetime = true;
              deps.incrementUntrackedPromptRpcCount();
            }
            return await value.apply(target, args);
          } catch (error) {
            if (trackedTask?.started) {
              finishWorkspaceTask(trackedTask.taskId, trackedTask.meta);
            }
            throw error;
          } finally {
            if (tracksOnlyRpcLifetime) {
              deps.decrementUntrackedPromptRpcCount();
            }
          }
        };
      },
    });
  }

  function warmUpNibiAgent(
    services: ServiceCollection,
    context: { workspacePath?: string; workspaceIdentity?: string },
    reason: string,
  ): void {
    if (!context.workspacePath) {
      return;
    }
    const workspacePath = context.workspacePath;
    const workspaceIdentity = context.workspaceIdentity;
    const nibiSessionService = services.getOptional(INibiSessionService);
    if (!nibiSessionService) {
      return;
    }
    void nibiSessionService
      .initializeWorkspace({
        workspacePath,
        ...(workspaceIdentity ? { workspaceIdentity } : {}),
      })
      .then((result) => {
        if (!result.available) {
          if (result.reasonCode === "provider_not_ready") {
            logger.info(
              `Nibi agent warmup waiting for provider/model (${reason}) workspace=${workspacePath}`,
            );
            return;
          }
          logger.warn(
            `Nibi agent warmup unavailable (${reason}) workspace=${workspacePath} reason=${result.reason ?? "unknown"}`,
          );
          return;
        }
        // 模型候选和首选项已经由目标 Host ModelSelectionView 提供；workspace
        // presentation 只剩 mode 与 slash commands。预热不能为读取 presentation 额外创建
        // Agent App，否则其 MCP close 会占住协议通道并阻塞真正的 Session 初始化。
        logger.info(
          `Nibi agent warmup ready (${reason}) workspace=${workspacePath} transport=${result.transportKind ?? "unknown"}`,
        );
      })
      .catch((error) => {
        logger.warn(`Nibi agent warmup failed (${reason}) workspace=${workspacePath}:`, error);
      });
  }

  return {
    createReportingRemoteNibiTaskService,
    warmUpNibiAgent,
  };
}
