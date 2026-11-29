import { describe, expect, it } from "vitest";
import { SessionEventType, type SessionEvent, type SessionEventUnion } from "@nibi/contracts";
import {
  activitySummaryDismissedSchema,
  conversationDeltaSchema,
  conversationSnapshotSchema,
} from "@nibi/shared/nibi-protocol-v4";
import { ProductProjection } from "../src/nibi-protocol-v4/index.js";

// ── 已结束活动保留（activitySummaryDismissed / completedActivityCount）──
// 边界语义：只有真实输入已接纳（新增 realUser userInput row）才收起上一轮结束明细；
// 权威记录与目录不删除；计数=成功独立 child + completed Workflow，排除 Workflow actor，
// 不含 Bash；同身份恢复运行先撤销旧成功。

class EventLog {
  private seq = 0;
  readonly events: SessionEvent[] = [];

  constructor(private readonly sessionId = "session-retention") {}

  push(
    type: SessionEventUnion["type"],
    payload: unknown,
    opts: { timestampMs?: number; turnId?: string } = {},
  ): SessionEvent {
    this.seq += 1;
    const event: SessionEvent = {
      id: `event-${this.seq}` as SessionEvent["id"],
      sessionId: this.sessionId as SessionEvent["sessionId"],
      turnId: opts.turnId as SessionEvent["turnId"],
      type,
      timestamp: new Date(opts.timestampMs ?? 1_700_000_000_000 + this.seq * 1000),
      traceId: "trace-1" as SessionEvent["traceId"],
      sequenceNumber: this.seq,
      payload,
    };
    this.events.push(event);
    return event;
  }
}

function runProjection(events: readonly SessionEvent[]): ProductProjection {
  const projection = new ProductProjection("session-retention", "epoch-1");
  for (const event of events) projection.applyEvent(event);
  return projection;
}

function realUserTurn(log: EventLog, turnId: string, input: string): void {
  log.push(
    SessionEventType.TurnStarted,
    { turnNumber: 1, input },
    { turnId },
  );
}

function workflowProgress(
  log: EventLog,
  eventType: string,
  payload: Record<string, unknown>,
  extra: Record<string, unknown> = {},
): void {
  log.push(SessionEventType.DynamicWorkflowRunProgress, {
    runId: "dwfrun-1",
    sequence: (workflowProgress.sequence = (workflowProgress.sequence ?? -1) + 1),
    eventType,
    payload,
    ...extra,
  });
}

function seedSubagents(
  projection: ProductProjection,
  childSessionIds: string[],
  running: { childSessionId: string; subagentType: string; title: string; status: string }[] = [],
): void {
  projection.seedSubagents({ revision: childSessionIds.length, childSessionIds, running: running as never });
}

describe("ProductProjection 已结束活动保留", () => {
  it("真实输入接纳后收起上一轮结束明细：终态身份进边界，运行项保留", () => {
    const log = new EventLog();
    realUserTurn(log, "turn-1", "第一轮");
    // 后台 Bash 结束（resultPending 投影）
    log.push(SessionEventType.BackgroundTaskStarted, {
      taskId: "bash-1",
      taskKind: "bash",
      status: "running",
    });
    log.push(SessionEventType.BackgroundTaskCompleted, {
      taskId: "bash-1",
      taskKind: "bash",
      status: "completed",
    });
    // 独立 child 成功
    log.push(SessionEventType.SubagentSpawned, {
      agentId: "agent-1",
      childSessionId: "sess_child-1",
      description: "review",
    });
    log.push(SessionEventType.SubagentStopped, {
      agentId: "agent-1",
      childSessionId: "sess_child-1",
      status: "success",
    });
    // 独立 child 仍在运行（不得收起）
    log.push(SessionEventType.SubagentSpawned, {
      agentId: "agent-2",
      childSessionId: "sess_child-2",
      description: "watch",
    });
    // workflow run completed
    workflowProgress(log, "run-started", { runId: "dwfrun-1", caps: { maxConcurrency: 1 } });
    workflowProgress(log, "run-settled", { status: "completed" });
    // workflow run 仍在运行（不得收起）
    log.push(SessionEventType.DynamicWorkflowRunProgress, {
      runId: "dwfrun-2",
      sequence: 0,
      eventType: "run-started",
      payload: { runId: "dwfrun-2", caps: { maxConcurrency: 1 } },
    });

    realUserTurn(log, "turn-2", "第二轮");
    const snapshot = runProjection(log.events).getSnapshot();
    expect(snapshot.activitySummaryDismissed).toEqual({
      at: expect.any(Number),
      workIds: ["bash-1"],
      subagentIds: ["sess_child-1"],
      workflowRunIds: ["dwfrun-1"],
    });
    expect(activitySummaryDismissedSchema.safeParse(snapshot.activitySummaryDismissed).success).toBe(
      true,
    );
    // 权威记录与目录不删除（backgroundWorks 只有 Bash 一条；workflow run 在自己的状态键里）
    expect(snapshot.backgroundWorks).toHaveLength(1);
    expect(snapshot.subagents?.childSessionIds).toEqual(["sess_child-1", "sess_child-2"]);
  });

  it("首个真实输入推进边界；系统续跑（model-only turn）与终态事件不推进", () => {
    const log = new EventLog();
    log.push(SessionEventType.SessionCreated, { mode: "default", contextWindow: 200_000 });
    log.push(SessionEventType.SubagentSpawned, {
      agentId: "agent-1",
      childSessionId: "sess_child-1",
      description: "review",
    });
    log.push(SessionEventType.SubagentStopped, {
      agentId: "agent-1",
      childSessionId: "sess_child-1",
      status: "success",
    });
    const projection = runProjection(log.events);
    expect(projection.getSnapshot().activitySummaryDismissed).toBeUndefined();

    // model-only turn（goal continuation 等）：没有 realUser userInput row，不推进。
    log.push(
      SessionEventType.TurnStarted,
      { turnNumber: 2, input: "goal continuation", inputVisibility: "model-only" },
      { turnId: "turn-model-only" },
    );
    const projectionWithModelOnly = runProjection(log.events);
    expect(projectionWithModelOnly.getSnapshot().activitySummaryDismissed).toBeUndefined();

    // 真实输入才推进。
    realUserTurn(log, "turn-2", "继续");
    const final = runProjection(log.events);
    expect(final.getSnapshot().activitySummaryDismissed?.subagentIds).toEqual(["sess_child-1"]);
  });

  it("跨轮成功数：独立 child + completed Workflow，Bash 不计", () => {
    const log = new EventLog();
    realUserTurn(log, "turn-1", "跑");
    log.push(SessionEventType.BackgroundTaskStarted, {
      taskId: "bash-1",
      taskKind: "bash",
      status: "running",
    });
    log.push(SessionEventType.BackgroundTaskCompleted, {
      taskId: "bash-1",
      taskKind: "bash",
      status: "completed",
    });
    log.push(SessionEventType.SubagentSpawned, {
      agentId: "agent-1",
      childSessionId: "sess_child-1",
    });
    log.push(SessionEventType.SubagentStopped, {
      agentId: "agent-1",
      childSessionId: "sess_child-1",
      status: "success",
    });
    workflowProgress(log, "run-started", { runId: "dwfrun-1", caps: { maxConcurrency: 1 } });
    workflowProgress(log, "run-settled", { status: "completed" });
    const snapshot = runProjection(log.events).getSnapshot();
    // 成功独立 child 1 + completed workflow 1；Bash 成功只属当前轮，不进总数。
    expect(snapshot.completedActivityCount).toBe(2);
  });

  it("Workflow actor 不重复计数：actor 的 sessionId 进排除表", () => {
    const log = new EventLog();
    realUserTurn(log, "turn-1", "跑");
    workflowProgress(log, "run-started", { runId: "dwfrun-1", caps: { maxConcurrency: 1 } });
    workflowProgress(
      log,
      "actor-created",
      { actor: { siteId: "actor#1", ordinal: 1 }, name: "planner" },
      { actorSessionId: "sess_dwf-1-actor.1" },
    );
    // 同一子代理的终态同时以独立 child 事件到达（run 内 actor 的转录投影）
    log.push(SessionEventType.SubagentSpawned, {
      agentId: "agent-actor",
      childSessionId: "sess_dwf-1-actor.1",
    });
    log.push(SessionEventType.SubagentStopped, {
      agentId: "agent-actor",
      childSessionId: "sess_dwf-1-actor.1",
      status: "success",
    });
    workflowProgress(log, "run-settled", { status: "completed" });
    const snapshot = runProjection(log.events).getSnapshot();
    // completed workflow 1；其 actor 的成功不重复计入。
    expect(snapshot.completedActivityCount).toBe(1);
  });

  it("同身份恢复运行先撤销旧成功，重新成功只计一次", () => {
    const log = new EventLog();
    realUserTurn(log, "turn-1", "跑");
    workflowProgress(log, "run-started", { runId: "dwfrun-1", caps: { maxConcurrency: 1 } });
    workflowProgress(log, "run-settled", { status: "completed" });
    const first = runProjection(log.events);
    expect(first.getSnapshot().completedActivityCount).toBe(1);

    // 恢复（同 runId 再次 run-started）：先移出成功集合。
    workflowProgress(log, "run-started", { runId: "dwfrun-1", caps: { maxConcurrency: 1 } });
    const resumed = runProjection(log.events);
    expect(resumed.getSnapshot().completedActivityCount).toBe(0);
    // 重新成功只计一次。
    workflowProgress(log, "run-settled", { status: "completed" });
    const again = runProjection(log.events);
    expect(again.getSnapshot().completedActivityCount).toBe(1);
  });

  it("journal 回放失败置 unknown（null），新种子解除", () => {
    const log = new EventLog();
    realUserTurn(log, "turn-1", "跑");
    workflowProgress(log, "run-started", { runId: "dwfrun-1", caps: { maxConcurrency: 1 } });
    workflowProgress(log, "run-settled", { status: "completed" });
    const projection = runProjection(log.events);
    expect(projection.getSnapshot().completedActivityCount).toBe(1);

    projection.seedWorkflowActivityHistory(null);
    expect(projection.getSnapshot().completedActivityCount).toBeNull();
    // unknown 期间权威终态事件不解除（上游：重新取得完整种子后恢复数字）。
    log.push(SessionEventType.SubagentSpawned, {
      agentId: "agent-1",
      childSessionId: "sess_child-1",
    });
    log.push(SessionEventType.SubagentStopped, {
      agentId: "agent-1",
      childSessionId: "sess_child-1",
      status: "success",
    });
    projection.applyEvent(log.events.at(-1)!);
    expect(projection.getSnapshot().completedActivityCount).toBeNull();

    // 新种子（重放/目录）解除 unknown：重算 = 成功 child 1 + completed workflow 1。
    seedSubagents(projection, ["sess_child-1"]);
    expect(projection.getSnapshot().completedActivityCount).toBe(2);
  });

  it("冷恢复：store 种子把回放窗口外的旧 child 归入历史，运行项保留", () => {
    const log = new EventLog();
    realUserTurn(log, "turn-1", "第一轮");
    realUserTurn(log, "turn-2", "第二轮");
    const projection = runProjection(log.events);
    expect(projection.getSnapshot().activitySummaryDismissed?.subagentIds).toEqual([]);

    // 回放窗口里没出现的旧 child（store 种子只给 manifest），不在运行 → 归入历史。
    seedSubagents(projection, ["sess_child-1", "sess_child-2", "sess_child-3"], [
      {
        childSessionId: "sess_child-3",
        subagentType: "subagent",
        title: "watch",
        status: "running",
      },
    ]);
    const snapshot = projection.getSnapshot();
    expect(snapshot.activitySummaryDismissed?.subagentIds).toEqual(["sess_child-1", "sess_child-2"]);
    expect(snapshot.subagents?.childSessionIds).toEqual([
      "sess_child-1",
      "sess_child-2",
      "sess_child-3",
    ]);
    expect(snapshot.subagents?.running).toHaveLength(1);
  });

  it("快照与 delta 全程过 strict schema（additive optional 兼容旧帧）", () => {
    const log = new EventLog();
    realUserTurn(log, "turn-1", "跑");
    log.push(SessionEventType.SubagentSpawned, {
      agentId: "agent-1",
      childSessionId: "sess_child-1",
    });
    log.push(SessionEventType.SubagentStopped, {
      agentId: "agent-1",
      childSessionId: "sess_child-1",
      status: "success",
    });
    realUserTurn(log, "turn-2", "再来");
    const projection = runProjection(log.events);
    const snapshot = projection.getSnapshot();
    expect(conversationSnapshotSchema.safeParse(snapshot).success).toBe(true);
    for (const event of log.events) {
      for (const delta of projection.applyEvent(event)) {
        expect(conversationDeltaSchema.parse(delta)).toEqual(delta);
      }
    }
  });
});
