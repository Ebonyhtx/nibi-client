import type {
  NibiTaskIndexReadyEvent,
  NibiTaskIndexTerminalEvent,
} from "#src/nibi-agent/nibiTaskIndexSyncer.js";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import {
  generateTraceId,
  resolveWorkspaceKey,
  type InputId,
  type NibiCancelTaskCommandResult,
  type NibiEnqueueTaskCommandResult,
  type NibiPromptAttachment,
  type NibiStreamEvent,
  type NibiTaskClientMode,
  type NibiTaskRuntimeCommand,
  type TraceId,
} from "@nibi/shared";
import type { CommandPayloadMap } from "@nibi/shared/nibi-protocol-v4";
import {
  createTaskOwnerCommandError,
  taskKey,
  turnAttributionOf,
  workspaceKey,
  type NibiSendPromptRuntimeCommand,
  type NibiTerminalStreamEvent,
  type ServiceLogger,
  type TaskTarget,
} from "./types.js";

export type SendPromptToAgentFn = (
  target: TaskTarget,
  params: {
    traceId: TraceId;
    queryId?: string;
    messageId?: string;
    content: string;
    attachments?: NibiPromptAttachment[];
    toolDenylist?: string[];
    clientId?: string;
    clientMode?: NibiTaskClientMode;
    logReason?: string;
    modelSelection?: CommandPayloadMap["sendText"]["modelSelection"];
    modelExecution?: CommandPayloadMap["sendText"]["modelExecution"];
  } & { automationId?: string },
) => Promise<void>;

export function createCommandQueueController(deps: {
  logger: ServiceLogger;
  activePromptInputIds: Map<string, InputId>;
  emitTaskEvent: (params: TaskTarget, event: NibiStreamEvent) => void;
  sendPromptToAgent: SendPromptToAgentFn;
}) {
  const runtimeCommands = new Map<string, NibiTaskRuntimeCommand[]>();
  const runtimeCommandDrains = new Map<string, Promise<void>>();

  function assertCurrentOwnerRun(params: TaskTarget, ownerRunId: TraceId | undefined): void {
    if (!ownerRunId) {
      return;
    }
    const key = taskKey(params);
    const activeRunId = deps.activePromptInputIds.get(key);
    if (!activeRunId) {
      // 手机端 owner command 到达 host 时，task 可能已经终态收口。
      // 没有 active run 时不能再把旧 command 写入 host 队列，否则会在桌面 shared host 上误发旧输入。
      throw createTaskOwnerCommandError("No active task owner.", "NO_ACTIVE_TASK_OWNER");
    }
    if (activeRunId !== ownerRunId) {
      // ownerRunId 是远控请求的 stale 防护边界。
      // 旧 run 的 enqueue/promote 不能修改当前 task command queue。
      throw createTaskOwnerCommandError("Stale task owner command.", "STALE_TASK_OWNER_COMMAND");
    }
  }

  function setRuntimeCommands(params: TaskTarget, commands: NibiTaskRuntimeCommand[]): void {
    const key = taskKey(params);
    if (commands.length === 0) {
      runtimeCommands.delete(key);
      return;
    }
    runtimeCommands.set(key, commands);
  }

  function markRuntimeCommandRunning(
    params: TaskTarget,
    command: NibiSendPromptRuntimeCommand,
  ): NibiSendPromptRuntimeCommand {
    const key = taskKey(params);
    const runningCommand: NibiSendPromptRuntimeCommand = {
      ...command,
      status: "running",
      updatedAt: Date.now(),
    };
    runtimeCommands.set(
      key,
      (runtimeCommands.get(key) ?? []).map((item) =>
        item.commandId === command.commandId ? runningCommand : item,
      ),
    );
    return runningCommand;
  }

  function markRuntimeCommandFailed(
    params: TaskTarget,
    command: NibiSendPromptRuntimeCommand,
    error: unknown,
  ): void {
    const key = taskKey(params);
    const failedCommand: NibiSendPromptRuntimeCommand = {
      ...command,
      status: "failed",
      updatedAt: Date.now(),
      error: error instanceof Error ? error.message : String(error),
    };
    runtimeCommands.set(
      key,
      (runtimeCommands.get(key) ?? []).map((item) =>
        item.commandId === command.commandId ? failedCommand : item,
      ),
    );
  }

  function removeRuntimeCommand(params: TaskTarget, commandId: string): void {
    setRuntimeCommands(
      params,
      (runtimeCommands.get(taskKey(params)) ?? []).filter(
        (command) => command.commandId !== commandId,
      ),
    );
  }

  function emitRuntimeCommandSnapshotUpdated(params: TaskTarget, traceId?: TraceId): void {
    deps.emitTaskEvent(params, {
      type: "task_snapshot_updated",
      workspacePath: params.workspacePath,
      workspaceIdentity: params.workspaceIdentity,
      workspaceKey: workspaceKey(params),
      taskId: params.taskId,
      traceId: traceId ?? generateTraceId(params.taskId),
      reason: "task_status_changed",
    });
  }

  function completeRuntimeCommandByInputId(
    params: TaskTarget,
    terminalInputId: string | undefined,
    terminalType: string,
  ): void {
    if (!terminalInputId) {
      return;
    }
    const command = (runtimeCommands.get(taskKey(params)) ?? []).find(
      (candidate) =>
        candidate.type === "send_prompt" &&
        candidate.status === "running" &&
        candidate.traceId === terminalInputId,
    );
    if (!command) {
      return;
    }
    // 手机 host command 在 sendPrompt ACK 后仍要保持 running，
    // 否则手机刷新拿不到“已开始发送”的 pendingCommands。只有真实终态到达后才能从 host 队列移除。
    removeRuntimeCommand(params, command.commandId);
    deps.logger.info(command.traceId, "Nibi task command 终态收口", {
      commandId: command.commandId,
      terminalType,
      taskId: params.taskId,
      workspaceIdentity: params.workspaceIdentity ?? null,
      workspaceKey: resolveWorkspaceKey(params),
      workspacePath: params.workspacePath,
    });
  }

  function completeRuntimeCommandForTerminalEvent(
    params: TaskTarget,
    event: NibiTerminalStreamEvent,
  ): void {
    completeRuntimeCommandByInputId(params, event.inputId ?? event.traceId, event.type);
  }

  async function drainRuntimeCommands(params: TaskTarget, reason: string): Promise<void> {
    const key = taskKey(params);
    if (deps.activePromptInputIds.has(key)) {
      return;
    }
    const commands = runtimeCommands.get(key) ?? [];
    if (commands.some((command) => command.status === "running")) {
      return;
    }
    const command = commands.find(
      (candidate): candidate is NibiSendPromptRuntimeCommand =>
        candidate.type === "send_prompt" && candidate.status === "accepted",
    );
    if (!command) {
      return;
    }

    const runningCommand = markRuntimeCommandRunning(params, command);
    deps.logger.info(runningCommand.traceId, "Nibi task command drain 开始", {
      commandId: runningCommand.commandId,
      queryId: runningCommand.queryId ?? null,
      reason,
      taskId: params.taskId,
      workspaceIdentity: params.workspaceIdentity ?? null,
      workspaceKey: resolveWorkspaceKey(params),
      workspacePath: params.workspacePath,
    });
    try {
      await deps.sendPromptToAgent(params, {
        traceId: runningCommand.traceId,
        queryId: runningCommand.queryId,
        messageId: runningCommand.commandId,
        content: runningCommand.content,
        attachments: runningCommand.attachments,
        ...turnAttributionOf(
          runningCommand.automationId ? { automationId: runningCommand.automationId } : {},
        ),
        // v4 sendText 信封保留手机提交端 clientId（pendingCommands 展示与幂等表按提交端区分）。
        clientId: runningCommand.clientId,
        logReason: "host-command-drain",
      });
    } catch (error) {
      markRuntimeCommandFailed(params, runningCommand, error);
      deps.logger.warn(runningCommand.traceId, "Nibi task command drain 失败", {
        commandId: runningCommand.commandId,
        error: error instanceof Error ? error.message : String(error),
        reason,
        taskId: params.taskId,
        workspaceIdentity: params.workspaceIdentity ?? null,
        workspaceKey: resolveWorkspaceKey(params),
        workspacePath: params.workspacePath,
      });
    }
  }

  async function drainRuntimeCommandsSafely(params: TaskTarget, reason: string): Promise<void> {
    try {
      await drainRuntimeCommands(params, reason);
    } catch (error) {
      deps.logger.warn(undefined, "Nibi task command drain 调度失败", {
        error: error instanceof Error ? error.message : String(error),
        reason,
        taskId: params.taskId,
        workspaceIdentity: params.workspaceIdentity ?? null,
        workspaceKey: resolveWorkspaceKey(params),
        workspacePath: params.workspacePath,
      });
    }
  }

  function scheduleRuntimeCommandDrain(params: TaskTarget, reason: string): void {
    const key = taskKey(params);
    const existingDrain = runtimeCommandDrains.get(key);
    if (existingDrain) {
      const nextDrainPromise = existingDrain
        .finally(() => drainRuntimeCommandsSafely(params, reason))
        .finally(() => {
          if (runtimeCommandDrains.get(key) === nextDrainPromise) {
            runtimeCommandDrains.delete(key);
          }
        });
      runtimeCommandDrains.set(key, nextDrainPromise);
      return;
    }
    const drainPromise = (async () => {
      await drainRuntimeCommandsSafely(params, reason);
    })().finally(() => {
      if (runtimeCommandDrains.get(key) === drainPromise) {
        runtimeCommandDrains.delete(key);
      }
    });
    runtimeCommandDrains.set(key, drainPromise);
  }

  function handleTaskIndexTerminalEvent(event: NibiTaskIndexTerminalEvent): void {
    const params: TaskTarget = {
      taskId: event.target.sessionId,
      workspacePath: event.target.workspacePath,
      workspaceIdentity: event.target.workspaceIdentity,
    };
    const key = taskKey(params);
    if (!deps.activePromptInputIds.has(key) && !runtimeCommands.has(key)) {
      return;
    }
    // 终态事件源换成 v4 sessions-index 的 phase 迁移，摘要不携带 inputId，
    // 一律用本地记录的 active input 收口（旧协议 payload.inputId 缺失时的兜底路径，语义不变）。
    const terminalInputId = deps.activePromptInputIds.get(key);
    completeRuntimeCommandByInputId(params, terminalInputId, event.kind);
    // turn 终态只说明 stream 收口已到，不代表 agent server 的 active lock 已释放。
    // 这里仅收口当前 input；下一条 host command 必须等 ready 事件触发。
    deps.activePromptInputIds.delete(key);
  }

  function handleTaskIndexReadyEvent(event: NibiTaskIndexReadyEvent): void {
    const params: TaskTarget = {
      taskId: event.target.sessionId,
      workspacePath: event.target.workspacePath,
      workspaceIdentity: event.target.workspaceIdentity,
    };
    const key = taskKey(params);
    if (!deps.activePromptInputIds.has(key) && !runtimeCommands.has(key)) {
      return;
    }
    const activeInputId = deps.activePromptInputIds.get(key);
    completeRuntimeCommandByInputId(params, activeInputId, event.reason);
    // prompt_completed/prompt_failed 由 agent server 在释放 activeAbortController 后发出。
    // 手机 host command queue 以它作为“下一条可以发送”的 ready 边界，避免 fixed delay 重试，
    // 也不改变桌面 continuous 的 renderer-local queue。
    deps.activePromptInputIds.delete(key);
    scheduleRuntimeCommandDrain(params, "session-ready");
  }

  async function enqueueTaskCommand(
    params: Parameters<INibiTaskService["enqueueTaskCommand"]>[0],
  ): Promise<NibiEnqueueTaskCommandResult> {
    assertCurrentOwnerRun(params, params.ownerRunId);
    const workspaceKeyValue = workspaceKey(params);
    const command: NibiTaskRuntimeCommand = {
      commandId: params.commandId,
      taskId: params.taskId,
      traceId: params.traceId,
      queryId: params.queryId,
      workspacePath: params.workspacePath,
      workspaceIdentity: params.workspaceIdentity,
      workspaceKey: workspaceKeyValue,
      status: "accepted",
      createdAt: Date.now(),
      updatedAt: Date.now(),
      clientId: params.clientId,
      clientLabel: params.clientLabel,
      type: "send_prompt",
      content: params.content,
      attachments: params.attachments,
      // manual run / 手机 replayable 的 prompt 可能先进入 host command queue；
      // 若这里丢 automationId，drain 时会按普通用户输入发送，CronCreate 会重新暴露。
      automationId: params.automationId,
    };
    const key = taskKey(params);
    runtimeCommands.set(key, [...(runtimeCommands.get(key) ?? []), command]);
    // 手机 replayable host command 被 accepted 后，前端本地 drain 会主动跳过 hostCommand。
    // 因此 host 需要在当前 task 已空闲时自行触发消费；桌面 continuous 不调用该入口，不会受影响。
    scheduleRuntimeCommandDrain(params, "enqueue");
    return { accepted: true, command };
  }

  async function promoteTaskCommand(
    params: Parameters<INibiTaskService["promoteTaskCommand"]>[0],
  ): Promise<NibiEnqueueTaskCommandResult> {
    assertCurrentOwnerRun(params, params.ownerRunId);
    const key = taskKey(params);
    const commands = runtimeCommands.get(key) ?? [];
    const command = commands.find((candidate) => candidate.commandId === params.commandId);
    if (!command) {
      throw Object.assign(new Error("Task command not found."), {
        code: "OWNER_COMMAND_FAILED",
      });
    }
    if (command.status === "running") {
      return { accepted: true, command };
    }
    const nextCommand = {
      ...command,
      status: "accepted" as const,
      updatedAt: Date.now(),
    };
    runtimeCommands.set(key, [nextCommand, ...commands.filter((item) => item !== command)]);
    scheduleRuntimeCommandDrain(params, "promote");
    return { accepted: true, command: nextCommand };
  }

  async function cancelTaskCommand(
    params: Parameters<INibiTaskService["cancelTaskCommand"]>[0],
  ): Promise<NibiCancelTaskCommandResult> {
    assertCurrentOwnerRun(params, params.ownerRunId);
    const key = taskKey(params);
    const commands = runtimeCommands.get(key) ?? [];
    const command = commands.find((candidate) => candidate.commandId === params.commandId);
    if (!command) {
      deps.logger.info(undefined, "Nibi task command 取消时已不存在", {
        commandId: params.commandId,
        taskId: params.taskId,
        workspaceIdentity: params.workspaceIdentity ?? null,
        workspaceKey: resolveWorkspaceKey(params),
        workspacePath: params.workspacePath,
      });
      return {
        canceled: true,
        commandId: params.commandId,
        reason: "not_found",
      };
    }
    if (command.status === "running") {
      deps.logger.info(command.traceId, "Nibi task command 已开始运行，跳过取消", {
        commandId: command.commandId,
        taskId: params.taskId,
        workspaceIdentity: params.workspaceIdentity ?? null,
        workspaceKey: resolveWorkspaceKey(params),
        workspacePath: params.workspacePath,
      });
      return {
        canceled: false,
        commandId: command.commandId,
        reason: "already_running",
        status: command.status,
      };
    }
    // 手机 replayable 队列的事实源在 host runtime command queue。
    // 删除按钮不能只清 renderer 本地 store，否则下一次 snapshot 会把已 accepted 的命令恢复回来。
    setRuntimeCommands(
      params,
      commands.filter((item) => item.commandId !== command.commandId),
    );
    emitRuntimeCommandSnapshotUpdated(params, command.traceId);
    deps.logger.info(command.traceId, "Nibi task command 已取消", {
      commandId: command.commandId,
      status: command.status,
      taskId: params.taskId,
      workspaceIdentity: params.workspaceIdentity ?? null,
      workspaceKey: resolveWorkspaceKey(params),
      workspacePath: params.workspacePath,
    });
    return {
      canceled: true,
      commandId: command.commandId,
      status: command.status,
    };
  }

  return {
    getPendingCommands: (params: TaskTarget) => runtimeCommands.get(taskKey(params)) ?? [],
    getSize: () => runtimeCommands.size,
    deleteTask: (params: TaskTarget) => runtimeCommands.delete(taskKey(params)),
    deleteWorkspacePrefix: (keyPrefix: string) => {
      for (const key of runtimeCommands.keys()) {
        if (key.startsWith(keyPrefix)) runtimeCommands.delete(key);
      }
    },
    clearAll: () => {
      runtimeCommands.clear();
      runtimeCommandDrains.clear();
    },
    completeRuntimeCommandByInputId,
    completeRuntimeCommandForTerminalEvent,
    handleTaskIndexTerminalEvent,
    handleTaskIndexReadyEvent,
    enqueueTaskCommand,
    promoteTaskCommand,
    cancelTaskCommand,
  };
}
