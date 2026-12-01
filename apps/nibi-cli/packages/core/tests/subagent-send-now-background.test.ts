// 立即发送抢占前台 Agent：只有前台等待中（child 运行中）才转后台，结果经 task-notification 送回；
// 启动阶段、收尾阶段（child 已出结果）、禁止后台、任务已结束和其他停止照旧取消。
// 闲时运行允许后台，同样转后台。每个用例结束都关闭它建的 port / runtime。
// 移植自上游 subagent-send-now-background.test.ts（turn-steering.md「前台子代理转后台」）。
import { describe, expect, it, vi } from "vitest";
import {
  createInputPreemptionAbortReason,
  createSessionId,
  createToolCallId,
  createTurnId,
  isInputPreemptionAbortReason,
  type SessionId,
} from "@nibi/contracts";
import { createExploreSubagentPort } from "../src/subagent/runner.js";
import type { ExploreSubagentPortOptions } from "../src/subagent/runner.js";
import { createInputPreemptionSlot } from "../src/tool/executor/timeout.js";
import { stopActiveForegroundExecution } from "../src/runtime/methods/runtime-command-queue.js";
import { createToolExecutor } from "../src/tool/executor.js";
import { createToolRegistry } from "../src/tool/registry.js";
import { agentToolEntry } from "../src/tool/handlers/agent.js";
import { PermissionService } from "../src/permission/service.js";
import type { ToolEntry } from "../src/tool/types.js";
import { createTestAgentRuntime } from "./test-agent-runtime.js";
import { createTestModelFactory } from "./test-runtime-model.js";
import { createTestSessionEventStore } from "./test-event-store.js";

const SEND_NOW_REASON = "v4 sendText startNow preempts active turn";

function createDeferred<T>(): {
  promise: Promise<T>;
  resolve: (value: T) => void;
} {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((innerResolve) => {
    resolve = innerResolve;
  });
  return { promise, resolve };
}

async function waitForMacrotask(): Promise<void> {
  await new Promise<void>((resolve) => {
    setTimeout(resolve, 0);
  });
}

async function waitForCondition(predicate: () => boolean | Promise<boolean>): Promise<void> {
  const startedAt = Date.now();
  while (Date.now() - startedAt < 2000) {
    if (await predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
  throw new Error("Timed out waiting for condition");
}

function createSubagentRunRequest(input: { sessionId: SessionId; key: string }) {
  return {
    agentType: "general-purpose",
    description: "Send now background test",
    parentToolCallId: `call_${input.key}`,
    prompt: "Run while the user sends a new message",
    sessionId: input.sessionId,
    trace: {
      traceId: `trace_${input.key}`,
      spanId: `span_${input.key}`,
      sessionId: input.sessionId,
      turnId: createTurnId(`${input.key}-turn`),
    },
    turnId: createTurnId(`${input.key}-turn`),
    workingDirectory: "/tmp/nibi-subagent-send-now",
    workspaceRoot: "/tmp/nibi-subagent-send-now",
  };
}

interface GatedChildHarness {
  port: ReturnType<typeof createExploreSubagentPort>;
  childGate: ReturnType<typeof createDeferred<void>>;
  notifications: string[];
  ready: Promise<void>;
  releaseSessionReady: () => void;
}

function createGatedPort(
  agentId: string,
  inactivityTimeoutMs?: number,
  gateOptions?: { holdSessionReady?: boolean },
): GatedChildHarness {
  const childGate = createDeferred<void>();
  const sessionReadyGate = createDeferred<void>();
  const readyDeferred = createDeferred<void>();
  const notifications: string[] = [];
  const portOptions: ExploreSubagentPortOptions = {
    createAgentId: () => agentId,
    emitParentEvent: async () => {},
    enqueueParentTaskNotification: ({ text }) => {
      notifications.push(text);
    },
    ...(inactivityTimeoutMs !== undefined ? { inactivityTimeoutMs } : {}),
    runExploreAgent: async (request) => {
      // holdSessionReady：child 在报告 session ready 之前停住，让「启动阶段取消」用例
      // 不依赖 readyGate 武装与 abort 谁先发生的调度时序。
      if (gateOptions?.holdSessionReady) await sessionReadyGate.promise;
      await request.onSessionReady?.();
      readyDeferred.resolve();
      await childGate.promise;
      return { events: [], response: "child finished", traceId: `trace_${agentId}` };
    },
  };
  return {
    port: createExploreSubagentPort(portOptions),
    childGate,
    notifications,
    ready: readyDeferred.promise,
    releaseSessionReady: () => sessionReadyGate.resolve(),
  };
}

describe("subagent runner send-now background", () => {
  it("moves a ready foreground agent to background when send-now preempts", async () => {
    const agentId = "agent_send_now_ready";
    const sessionId = createSessionId("send-now-ready");
    const { port, childGate, notifications, ready } = createGatedPort(agentId);
    const parentAbort = new AbortController();
    const slot = createInputPreemptionSlot();
    let decideDuringAbort: string | undefined;
    try {
      const run = port.run(createSubagentRunRequest({ sessionId, key: agentId }), {
        signal: parentAbort.signal,
        inputPreemption: slot,
      });
      await ready;
      // readyGate 之后 race 还要几个微任务才武装（claimable=true）。
      await waitForMacrotask();

      // executor 在同一次 abort 里调用注册的判断函数；测试监听器按加入顺序晚于 runner 的
      // onParentAbort 触发，两次结果必须一致。
      parentAbort.signal.addEventListener("abort", () => {
        decideDuringAbort = slot.decide();
      });
      parentAbort.abort(createInputPreemptionAbortReason(SEND_NOW_REASON));

      await expect(run).resolves.toMatchObject({
        status: "async_launched",
        agentId,
        backgroundTaskId: agentId,
        isAsync: true,
      });
      expect(decideDuringAbort).toBe("wait");
      // 等待出口之后的再调用：认领已关闭，按 cancel 处理（新的一次调用不再代表同一次 abort）。
      expect(slot.decide()).toBe("cancel");
      expect(await port.getTask(agentId)).toMatchObject({ isBackgrounded: true, status: "running" });

      childGate.resolve();
      await waitForCondition(() => notifications.length === 1);
      expect(notifications[0]).toContain("<status>completed</status>");
      expect(await port.getTask(agentId)).toMatchObject({ isBackgrounded: true, status: "completed" });
    } finally {
      childGate.resolve();
    }
  });

  it("keeps a consistent backgrounded outcome when send-now and child completion race", async () => {
    const agentId = "agent_send_now_race_registry";
    const sessionId = createSessionId("send-now-race-registry");
    const notifications: string[] = [];
    const readyDeferred = createDeferred<void>();
    const childGate = createDeferred<void>();
    const parentAbort = new AbortController();
    const slot = createInputPreemptionSlot();
    const port = createExploreSubagentPort({
      createAgentId: () => agentId,
      emitParentEvent: async () => {},
      enqueueParentTaskNotification: ({ text }) => {
        notifications.push(text);
      },
      runExploreAgent: async (request) => {
        await request.onSessionReady?.();
        readyDeferred.resolve();
        // 等 race 武装后，在 child 返回前发起立即发送：registry 标为后台与 child 完成
        // 几乎同时，裁决以 registry 为准——不出现「已结束却标为后台」的状态。
        await new Promise((resolve) => setTimeout(resolve, 5));
        parentAbort.abort(createInputPreemptionAbortReason(SEND_NOW_REASON));
        await childGate.promise;
        return { events: [], response: "child raced", traceId: "trace_send_now_race" };
      },
    });
    try {
      const run = port.run(createSubagentRunRequest({ sessionId, key: agentId }), {
        signal: parentAbort.signal,
        inputPreemption: slot,
      });
      await readyDeferred.promise;
      await waitForMacrotask();
      childGate.resolve();

      await expect(run).resolves.toMatchObject({ status: "async_launched", agentId });
      // 等待出口之后认领已关闭：再调用按 cancel 处理。
      expect(slot.decide()).toBe("cancel");
      await waitForCondition(() => notifications.length === 1);
      expect(notifications[0]).toContain("<status>completed</status>");
      const task = await port.getTask(agentId);
      expect(task).toMatchObject({ isBackgrounded: true });
      expect(["running", "completed"]).toContain(task?.status);
      await waitForCondition(async () => (await port.getTask(agentId))?.status === "completed");
    } finally {
      childGate.resolve();
    }
  });

  it("finishes a moved agent with the known error when the wait ends by inactivity timeout", async () => {
    const agentId = "agent_send_now_inactive";
    const sessionId = createSessionId("send-now-inactive");
    const INACTIVITY_TIMEOUT_MS = 40;
    const notifications: string[] = [];
    const readyDeferred = createDeferred<void>();
    const childGate = createDeferred<void>();
    const parentAbort = new AbortController();
    const slot = createInputPreemptionSlot();
    let sendNowFired = false;
    const port = createExploreSubagentPort({
      createAgentId: () => agentId,
      inactivityTimeoutMs: INACTIVITY_TIMEOUT_MS,
      emitParentEvent: async () => {},
      enqueueParentTaskNotification: ({ text }) => {
        notifications.push(text);
      },
      runExploreAgent: async (request, childOptions) => {
        await request.onSessionReady?.();
        readyDeferred.resolve();
        // 闲置超时 abort 的同一次同步分发里模拟立即发送到达：executor 的 decide 在
        // 认领关闭前被调用 → requestBackground → wait；等待随后以超时异常结束。
        // 修复后所有出口先关认领、读 registry，按已知错误直接在后台收尾。
        childOptions?.signal?.addEventListener(
          "abort",
          () => {
            sendNowFired = true;
            parentAbort.abort(createInputPreemptionAbortReason(SEND_NOW_REASON));
          },
          { once: true },
        );
        await childGate.promise;
        return { events: [], response: "never", traceId: "trace_send_now_inactive" };
      },
    });
    try {
      const run = port.run(createSubagentRunRequest({ sessionId, key: agentId }), {
        signal: parentAbort.signal,
        inputPreemption: slot,
      });
      await readyDeferred.promise;
      await waitForMacrotask();

      await expect(run).resolves.toMatchObject({ status: "async_launched", agentId });
      expect(sendNowFired).toBe(true);
      // 等待出口之后认领已关闭：再调用按 cancel 处理。
      expect(slot.decide()).toBe("cancel");
      await waitForCondition(() => notifications.length === 1);
      expect(notifications[0]).toContain("<status>failed</status>");
      expect(notifications[0]).toContain(`Subagent was inactive for ${INACTIVITY_TIMEOUT_MS}ms`);
      expect(await port.getTask(agentId)).toMatchObject({ isBackgrounded: true, status: "failed" });
    } finally {
      childGate.resolve();
    }
  });

  it("cancels on other stop reasons even when the control is registered", async () => {
    const agentId = "agent_send_now_other_stop";
    const sessionId = createSessionId("send-now-other-stop");
    const { port, childGate, ready } = createGatedPort(agentId);
    const parentAbort = new AbortController();
    const slot = createInputPreemptionSlot();
    try {
      const run = port.run(createSubagentRunRequest({ sessionId, key: agentId }), {
        signal: parentAbort.signal,
        inputPreemption: slot,
      });
      await ready;
      await waitForMacrotask();

      parentAbort.abort(new Error("v4 session stopped"));

      await expect(run).rejects.toThrow("Agent was cancelled");
      expect(slot.decide()).toBe("cancel");
      expect(await port.getTask(agentId)).toMatchObject({ isBackgrounded: false });
    } finally {
      childGate.resolve();
    }
  });

  it("cancels when the child is not ready yet", async () => {
    const agentId = "agent_send_now_not_ready";
    const sessionId = createSessionId("send-now-not-ready");
    const { port, childGate, notifications, releaseSessionReady } = createGatedPort(
      agentId,
      undefined,
      { holdSessionReady: true },
    );
    const parentAbort = new AbortController();
    const slot = createInputPreemptionSlot();
    try {
      const run = port.run(createSubagentRunRequest({ sessionId, key: agentId }), {
        signal: parentAbort.signal,
        inputPreemption: slot,
      });
      // 启动元数据写入 / child 启动阶段：认领还没开门，照旧取消。
      await waitForMacrotask();
      expect(await port.getTask(agentId)).toMatchObject({ status: "running" });

      parentAbort.abort(createInputPreemptionAbortReason(SEND_NOW_REASON));

      await expect(run).rejects.toThrow("Agent was cancelled");
      expect(slot.decide()).toBe("cancel");
      expect(notifications).toEqual([]);
    } finally {
      // 放行被刻意停在启动阶段的 child，让挂起的 runExploreAgent 收尾后再结束用例。
      releaseSessionReady();
      childGate.resolve();
      await waitForMacrotask();
    }
  });

  it("cancels when this run denies background", async () => {
    const agentId = "agent_send_now_deny";
    const sessionId = createSessionId("send-now-deny");
    const { port, childGate, ready } = createGatedPort(agentId);
    const parentAbort = new AbortController();
    const slot = createInputPreemptionSlot();
    try {
      const run = port.run(createSubagentRunRequest({ sessionId, key: agentId }), {
        signal: parentAbort.signal,
        inputPreemption: slot,
        modelOverride: {
          selection: { providerId: "idle", modelId: "idle-model" },
          background: "deny",
        },
      });
      await ready;
      await waitForMacrotask();

      parentAbort.abort(createInputPreemptionAbortReason(SEND_NOW_REASON));

      await expect(run).rejects.toThrow("Agent was cancelled");
      expect(slot.decide()).toBe("cancel");
      expect(await port.getTask(agentId)).toMatchObject({ isBackgrounded: false });
    } finally {
      childGate.resolve();
    }
  });

  it("cancels when the task is already stopped", async () => {
    const agentId = "agent_send_now_stopped_task";
    const sessionId = createSessionId("send-now-stopped-task");
    const { port, childGate, ready } = createGatedPort(agentId);
    const parentAbort = new AbortController();
    const slot = createInputPreemptionSlot();
    try {
      const run = port.run(createSubagentRunRequest({ sessionId, key: agentId }), {
        signal: parentAbort.signal,
        inputPreemption: slot,
      });
      await ready;
      await waitForMacrotask();

      const stopped = await port.stopTask(agentId, {});
      expect(stopped).toMatchObject({ status: "killed" });
      await expect(run).rejects.toThrow();
      // 任务已结束（registry 终态）→ requestBackground 拒绝 → 照旧取消。
      expect(slot.decide()).toBe("cancel");
      expect(await port.getTask(agentId)).toMatchObject({ isBackgrounded: false });
    } finally {
      childGate.resolve();
    }
  });

  it("allows an idle-run foreground agent to move to background", async () => {
    const agentId = "agent_send_now_idle_run";
    const sessionId = createSessionId("send-now-idle-run");
    const { port, childGate, notifications, ready } = createGatedPort(agentId);
    const parentAbort = new AbortController();
    const slot = createInputPreemptionSlot();
    try {
      const run = port.run(createSubagentRunRequest({ sessionId, key: agentId }), {
        signal: parentAbort.signal,
        inputPreemption: slot,
        modelOverride: {
          selection: { providerId: "idle", modelId: "idle-model" },
          background: "allow",
        },
      });
      await ready;
      await waitForMacrotask();

      parentAbort.abort(createInputPreemptionAbortReason(SEND_NOW_REASON));

      await expect(run).resolves.toMatchObject({ status: "async_launched", agentId });
      expect(await port.getTask(agentId)).toMatchObject({ isBackgrounded: true, status: "running" });
      childGate.resolve();
      await waitForCondition(() => notifications.length === 1);
      expect(notifications[0]).toContain("<status>completed</status>");
    } finally {
      childGate.resolve();
    }
  });
});

function createProbeToolEntry() {
  const handlerCalls: number[] = [];
  const entry: ToolEntry = {
    capability: "probe tool for batch scheduling",
    metadata: {
      name: "Probe",
      readOnly: true,
      destructive: false,
      concurrentSafe: true,
      sideEffectScope: "none",
      riskLevel: "low",
      needsApproval: false,
      providerVisible: true,
    },
    handler: async () => {
      handlerCalls.push(1);
      return { ok: true };
    },
    inputSchema: { type: "object", properties: {}, additionalProperties: true },
    outputSchema: { type: "object", properties: { ok: { type: "boolean" } } },
    permission: {
      permission: "probe",
      reason: "probe",
      riskLevel: "low",
      sideEffectScope: "none",
      needsApproval: false,
      patternSources: [],
      denyPriority: "beforeAsk",
    },
    resultBudget: { maxInlineBytes: 4096, maxModelBytes: 4096, strategy: "inline" },
    timeout: { kind: "none" },
    cancellation: { supported: true, cleanup: "none", userVisibleMessage: "Probe was cancelled" },
    trace: {
      required: false,
      propagateToAdapters: false,
      recordInput: "none",
      recordOutput: "none",
    },
  };
  return { entry, handlerCalls };
}

describe("tool executor input preemption", () => {
  function createExecutorHarness(agentId: string) {
    const registry = createToolRegistry();
    const { port, childGate, notifications, ready } = createGatedPort(agentId);
    registry.register({ ...agentToolEntry, outputSchema: undefined } as ToolEntry);
    const probe = createProbeToolEntry();
    registry.register(probe.entry);
    const executor = createToolExecutor({
      registry,
      getMode: () => "yolo",
      getWorkingDirectory: () => "/tmp/nibi-subagent-send-now",
      sessionId: createSessionId(`send-now-executor-${agentId}`),
      permissionService: new PermissionService(),
      sessionModePort: {
        getMode: () => "yolo",
        getPrePlanMode: () => undefined,
        isPlanEnabled: () => false,
      } as never,
      sessionStore: {
        getSession: async () => ({ projectID: "send-now-project" }),
        getProjectPermission: async () => ({ allow: [] }),
      } as never,
      hookRunner: {
        run: async () => ({ additionalContexts: [] }),
      } as never,
      subagentPort: port as never,
      emitEvent: async () => {},
    });
    return { executor, childGate, notifications, ready, probeHandlerCalls: probe.handlerCalls };
  }

  it("waits for the handler when the runner claims the preemption", async () => {
    const agentId = "agent_executor_wait";
    const { executor, childGate, notifications, ready } = createExecutorHarness(agentId);
    const turnAbort = new AbortController();
    try {
      const resultPromise = executor.execute(
        {
          id: createToolCallId("executor_wait"),
          name: "Agent",
          input: { description: "wait case", prompt: "child work" },
        },
        { signal: turnAbort.signal },
      );
      await ready;
      await waitForMacrotask();

      turnAbort.abort(createInputPreemptionAbortReason(SEND_NOW_REASON));

      const result = await resultPromise;
      expect(result.success).toBe(true);
      expect(result.error).toBeUndefined();
      expect(result.output).toMatchObject({ status: "async_launched", agentId });
      expect(await portTaskIsBackgrounded(executor, agentId)).toBe(true);

      childGate.resolve();
      await waitForCondition(() => notifications.length === 1);
      expect(notifications[0]).toContain("<status>completed</status>");
    } finally {
      childGate.resolve();
    }
  });

  it("cancels as before on other stop reasons", async () => {
    const agentId = "agent_executor_other_stop";
    const { executor, childGate, notifications, ready } = createExecutorHarness(agentId);
    const turnAbort = new AbortController();
    try {
      const resultPromise = executor.execute(
        {
          id: createToolCallId("executor_other_stop"),
          name: "Agent",
          input: { description: "other stop", prompt: "child work" },
        },
        { signal: turnAbort.signal },
      );
      await ready;
      await waitForMacrotask();

      turnAbort.abort(new Error("v4 session stopped"));

      const result = await resultPromise;
      expect(result.success).toBe(false);
      expect(result.error?.type).toBe("tool_cancelled");
      expect(notifications).toEqual([]);
      expect(await portTaskIsBackgrounded(executor, agentId)).toBe(false);
    } finally {
      childGate.resolve();
    }
  });

  it("cancels tools without a registered control as before", async () => {
    const registry = createToolRegistry();
    const neverGate = createDeferred<void>();
    const probe = createProbeToolEntry();
    registry.register({
      ...probe.entry,
      handler: async () => {
        probe.handlerCalls.push(1);
        await neverGate.promise;
        return { ok: true };
      },
    });
    const executor = createToolExecutor({
      registry,
      getMode: () => "yolo",
      getWorkingDirectory: () => "/tmp/nibi-subagent-send-now",
      sessionId: createSessionId("send-now-executor-no-control"),
      permissionService: new PermissionService(),
      sessionModePort: {
        getMode: () => "yolo",
        getPrePlanMode: () => undefined,
        isPlanEnabled: () => false,
      } as never,
      hookRunner: { run: async () => ({ additionalContexts: [] }) } as never,
      emitEvent: async () => {},
    });
    const turnAbort = new AbortController();
    const resultPromise = executor.execute(
      { id: createToolCallId("no_control"), name: "Probe", input: {} },
      { signal: turnAbort.signal },
    );
    await waitForCondition(() => probe.handlerCalls.length === 1);
    turnAbort.abort(createInputPreemptionAbortReason(SEND_NOW_REASON));
    const result = await resultPromise;
    expect(result.success).toBe(false);
    expect(result.error?.type).toBe("tool_cancelled");
  });

  it("does not start later scheduled tools after the preemption", async () => {
    const agentId = "agent_executor_batch";
    const { executor, childGate, ready, probeHandlerCalls } = createExecutorHarness(agentId);
    const turnAbort = new AbortController();
    try {
      const agentCall = {
        id: createToolCallId("batch_agent"),
        name: "Agent",
        input: { description: "batch agent", prompt: "child work" },
      };
      const probeCall = {
        id: createToolCallId("batch_probe"),
        name: "Probe",
        input: {},
      };
      const schedule = {
        items: [],
        parallelGroups: [[agentCall.id], [probeCall.id]],
        executionOrder: [agentCall.id, probeCall.id],
      };
      const generator = executor.executeSchedule([agentCall, probeCall], schedule as never, {
        signal: turnAbort.signal,
      });
      const iterator = generator[Symbol.asyncIterator]();
      const firstBatchStart = await iterator.next();
      expect(firstBatchStart.value).toMatchObject({
        type: "batch_start",
        toolCallIds: [agentCall.id],
      });

      // 第一组开始执行后再等待 child 就绪；抢占在第一组执行中到达，
      // Agent 被认领转后台，第一组照常结算。
      const groupOneSettled = iterator.next();
      await ready;
      await waitForMacrotask();
      turnAbort.abort(createInputPreemptionAbortReason(SEND_NOW_REASON));
      const firstBatchComplete = await groupOneSettled;
      const agentResult = (
        firstBatchComplete.value as { results: Array<{ success: boolean; output: unknown }> }
      ).results[0];
      expect(agentResult).toMatchObject({ success: true });
      expect(agentResult.output).toMatchObject({ status: "async_launched", agentId });

      // 第二组还没开始执行的工具照旧不执行：handler 不被调用，结果按取消结算。
      const secondBatchStart = await iterator.next();
      expect(secondBatchStart.value).toMatchObject({
        type: "batch_start",
        toolCallIds: [probeCall.id],
      });
      const secondBatchComplete = await iterator.next();
      const probeResult = (
        secondBatchComplete.value as { results: Array<{ success: boolean; error?: { type: string } }> }
      ).results[0];
      expect(probeResult.success).toBe(false);
      expect(probeResult.error?.type).toBe("tool_cancelled");
      expect(probeHandlerCalls).toEqual([]);
      await iterator.next();
    } finally {
      childGate.resolve();
    }
  });

  it("cancels a settling agent as before without waiting for its result files", async () => {
    const agentId = "agent_executor_settle";
    const actualFs = await vi.importActual<typeof import("node:fs/promises")>("node:fs/promises");
    const blockedArtifactWrite = createDeferred<void>();
    let outputWriteStarted = false;
    vi.resetModules();
    vi.doMock("node:fs/promises", () => ({
      ...actualFs,
      writeFile: vi.fn(async (...args: Parameters<typeof actualFs.writeFile>) => {
        const [path] = args;
        if (
          String(path).replaceAll(String.fromCharCode(92), "/").endsWith("/output.txt") &&
          !outputWriteStarted
        ) {
          outputWriteStarted = true;
          await blockedArtifactWrite.promise;
        }
        return actualFs.writeFile(...args);
      }),
    }));
    try {
      const { createExploreSubagentPort: createPortWhileWritesBlocked } = await import(
        "../src/subagent/runner.js"
      );
      const { createToolExecutor: createExecutorWhileWritesBlocked } = await import(
        "../src/tool/executor.js"
      );
      const { createToolRegistry: createRegistryWhileWritesBlocked } = await import(
        "../src/tool/registry.js"
      );
      const { agentToolEntry: agentToolEntryWhileWritesBlocked } = await import(
        "../src/tool/handlers/agent.js"
      );
      const childGate = createDeferred<void>();
      const readyDeferred = createDeferred<void>();
      const notifications: string[] = [];
      const port = createPortWhileWritesBlocked({
        createAgentId: () => agentId,
        emitParentEvent: async () => {},
        enqueueParentTaskNotification: ({ text }) => {
          notifications.push(text);
        },
        runExploreAgent: async (request) => {
          await request.onSessionReady?.();
          readyDeferred.resolve();
          await childGate.promise;
          return { events: [], response: "settling child", traceId: "trace_send_now_settle" };
        },
      });
      const registry = createRegistryWhileWritesBlocked();
      registry.register({
        ...agentToolEntryWhileWritesBlocked,
        outputSchema: undefined,
      } as ToolEntry);
      const executor = createExecutorWhileWritesBlocked({
        registry,
        getMode: () => "yolo",
        getWorkingDirectory: () => "/tmp/nibi-subagent-send-now",
        sessionId: createSessionId("send-now-executor-settle"),
        permissionService: new PermissionService(),
        sessionModePort: {
          getMode: () => "yolo",
          getPrePlanMode: () => undefined,
          isPlanEnabled: () => false,
        } as never,
        sessionStore: {
          getSession: async () => ({ projectID: "send-now-project" }),
          getProjectPermission: async () => ({ allow: [] }),
        } as never,
        hookRunner: { run: async () => ({ additionalContexts: [] }) } as never,
        subagentPort: port as never,
        emitEvent: async () => {},
      });
      const turnAbort = new AbortController();
      const resultPromise = executor.execute(
        {
          id: createToolCallId("executor_settle"),
          name: "Agent",
          input: { description: "settle case", prompt: "child work" },
        },
        { signal: turnAbort.signal },
      );
      await readyDeferred.promise;
      await waitForMacrotask();

      // child 正常完成，前台收尾卡在结果文件写入上：立即发送此刻到达必须照旧取消，
      // 且不能等收尾写完（磁盘慢时用户按 Stop 也打断不了的场景）。
      childGate.resolve();
      await waitForCondition(() => outputWriteStarted);
      turnAbort.abort(createInputPreemptionAbortReason(SEND_NOW_REASON));

      const result = await resultPromise;
      expect(result.success).toBe(false);
      expect(result.error?.type).toBe("tool_cancelled");
      expect(notifications).toEqual([]);

      blockedArtifactWrite.resolve();
      await waitForCondition(async () => (await port.getTask(agentId))?.status === "completed");
      expect(await port.getTask(agentId)).toMatchObject({ isBackgrounded: false, status: "completed" });
    } finally {
      blockedArtifactWrite.resolve();
      vi.doUnmock("node:fs/promises");
      vi.resetModules();
    }
  });
});

describe("runtime send-now preemption", () => {
  it("keeps both foreground agents alive when send-now preempts the turn", async () => {
    const sessionId = createSessionId("send-now-runtime-two-agents");
    const readyCount = { value: 0 };
    const childGates = [createDeferred<void>(), createDeferred<void>()];
    let gateIndex = 0;
    const agentIdA = "agent_runtime_two_a";
    const agentIdB = "agent_runtime_two_b";
    const agentIds = [agentIdA, agentIdB];
    let agentIndex = 0;
    const port = createExploreSubagentPort({
      createAgentId: () => agentIds[agentIndex++] ?? agentIdA,
      emitParentEvent: async () => {},
      runExploreAgent: async (request) => {
        const gate = childGates[gateIndex++] ?? childGates[0];
        await request.onSessionReady?.();
        readyCount.value += 1;
        await gate.promise;
        return { events: [], response: "child done", traceId: "trace_runtime_two" };
      },
    });
    let modelCallCount = 0;
    const runtime = createTestAgentRuntime(
      sessionId,
      { mode: "yolo", workingDirectory: "/tmp/nibi-subagent-send-now" },
      {
        eventStore: createTestSessionEventStore(),
        modelFactory: createTestModelFactory({
          async generateText() {
            modelCallCount += 1;
            if (modelCallCount === 1) {
              return {
                finishReason: "tool-calls",
                providerMetadata: undefined,
                text: "",
                toolCalls: [
                  {
                    id: "toolu_runtime_two_a",
                    name: "Agent",
                    input: { description: "first agent", prompt: "work a" },
                  },
                  {
                    id: "toolu_runtime_two_b",
                    name: "Agent",
                    input: { description: "second agent", prompt: "work b" },
                  },
                ],
                usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 },
              };
            }
            return {
              finishReason: "stop",
              providerMetadata: undefined,
              text: "handled the new user message",
              usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 },
            };
          },
        } as never),
        toolRegistry: createAgentOnlyRegistry(),
        subagentPort: port as never,
      },
    );

    const firstTurn = runtime.executeTurn("launch two agents");
    try {
      await waitForCondition(() => readyCount.value === 2);
      await waitForMacrotask();

      const stopResult = runtime.stopActiveForegroundExecution({
        reason: SEND_NOW_REASON,
        preserveQueueAutoDrainOnCancel: true,
      });
      expect(stopResult).toMatchObject({ kind: "stopped" });
      await expect(firstTurn).rejects.toThrow();

      expect(await port.getTask(agentIdA)).toMatchObject({ isBackgrounded: true, status: "running" });
      expect(await port.getTask(agentIdB)).toMatchObject({ isBackgrounded: true, status: "running" });

      childGates[0].resolve();
      childGates[1].resolve();
      await waitForCondition(
        async () =>
          (await port.getTask(agentIdA))?.status === "completed" &&
          (await port.getTask(agentIdB))?.status === "completed",
      );

      await expect(runtime.executeTurn("new user message")).resolves.toMatchObject({});
      expect(modelCallCount).toBe(2);
    } finally {
      childGates[0].resolve();
      childGates[1].resolve();
    }
  });

  it("cancels the foreground agent as before on a manual stop", async () => {
    const sessionId = createSessionId("send-now-runtime-manual-stop");
    const agentId = "agent_runtime_manual_stop";
    const childGate = createDeferred<void>();
    let childAbortObserved = false;
    const readyDeferred = createDeferred<void>();
    const port = createExploreSubagentPort({
      createAgentId: () => agentId,
      emitParentEvent: async () => {},
      runExploreAgent: async (request, childOptions) => {
        await request.onSessionReady?.();
        readyDeferred.resolve();
        childOptions?.signal?.addEventListener("abort", () => {
          childAbortObserved = true;
        });
        await childGate.promise;
        return { events: [], response: "never", traceId: "trace_runtime_manual" };
      },
    });
    let modelCallCount = 0;
    const runtime = createTestAgentRuntime(
      sessionId,
      { mode: "yolo", workingDirectory: "/tmp/nibi-subagent-send-now" },
      {
        eventStore: createTestSessionEventStore(),
        modelFactory: createTestModelFactory({
          async generateText() {
            modelCallCount += 1;
            if (modelCallCount === 1) {
              return {
                finishReason: "tool-calls",
                providerMetadata: undefined,
                text: "",
                toolCalls: [
                  {
                    id: "toolu_runtime_manual",
                    name: "Agent",
                    input: { description: "manual stop agent", prompt: "work" },
                  },
                ],
                usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 },
              };
            }
            return {
              finishReason: "stop",
              providerMetadata: undefined,
              text: "after stop",
              usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 },
            };
          },
        } as never),
        toolRegistry: createAgentOnlyRegistry(),
        subagentPort: port as never,
      },
    );

    const firstTurn = runtime.executeTurn("launch one agent");
    try {
      await readyDeferred.promise;
      await waitForMacrotask();

      const stopResult = runtime.stopActiveForegroundExecution({ reason: "v4 session stopped" });
      expect(stopResult).toMatchObject({ kind: "stopped" });
      await expect(firstTurn).rejects.toThrow();

      expect(childAbortObserved).toBe(true);
      expect(await port.getTask(agentId)).toMatchObject({ isBackgrounded: false });
      await waitForCondition(async () => (await port.getTask(agentId))?.status === "failed");

      await expect(runtime.executeTurn("after stop")).resolves.toMatchObject({});
    } finally {
      childGate.resolve();
    }
  });

  it("marks only send-now stops with the input preemption reason", () => {
    const createState = () => ({
      controller: new AbortController(),
      disposeParentAbort: () => {},
      foregroundExecutionId: "cmd_send_now_reason",
      preserveQueueAutoDrainOnCancel: false,
    });

    const preserved = createState();
    const preservedResult = stopActiveForegroundExecution.call(
      { activeForegroundExecution: preserved } as never,
      { reason: SEND_NOW_REASON, preserveQueueAutoDrainOnCancel: true },
    );
    expect(preservedResult).toMatchObject({
      kind: "stopped",
      foregroundExecutionId: "cmd_send_now_reason",
    });
    expect(preserved.preserveQueueAutoDrainOnCancel).toBe(true);
    expect(isInputPreemptionAbortReason(preserved.controller.signal.reason)).toBe(true);
    expect(preserved.controller.signal.reason).toMatchObject({ message: SEND_NOW_REASON });

    const plain = createState();
    stopActiveForegroundExecution.call(
      { activeForegroundExecution: plain } as never,
      { reason: "v4 session stopped" },
    );
    expect(plain.preserveQueueAutoDrainOnCancel).toBe(false);
    expect(isInputPreemptionAbortReason(plain.controller.signal.reason)).toBe(false);

    expect(
      stopActiveForegroundExecution.call({ activeForegroundExecution: undefined } as never, {}),
    ).toMatchObject({ kind: "idle" });

    const mismatch = createState();
    expect(
      stopActiveForegroundExecution.call({ activeForegroundExecution: mismatch } as never, {
        expectedForegroundExecutionId: "cmd_other",
        reason: SEND_NOW_REASON,
        preserveQueueAutoDrainOnCancel: true,
      }),
    ).toMatchObject({ kind: "mismatch", activeForegroundExecutionId: "cmd_send_now_reason" });
    expect(mismatch.controller.signal.aborted).toBe(false);
  });
});

function createAgentOnlyRegistry() {
  const registry = createToolRegistry();
  registry.register({ ...agentToolEntry, outputSchema: undefined } as ToolEntry);
  return registry;
}

async function portTaskIsBackgrounded(
  executor: unknown,
  agentId: string,
): Promise<boolean> {
  const subagentPort = (
    executor as {
      deps?: {
        subagentPort?: {
          getTask?: (id: string) => { isBackgrounded?: boolean } | undefined;
        };
      };
    }
  ).deps?.subagentPort;
  return (await subagentPort?.getTask?.(agentId))?.isBackgrounded === true;
}
