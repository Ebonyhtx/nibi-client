// 已结束活动保留的协议面：activitySummaryDismissed / completedActivityCount 的三态与
// additive optional 兼容（旧 CLI 不发这两个键，旧桌面照常解析）。
import { describe, expect, it } from "vitest";
import {
  activitySummaryDismissedSchema,
  conversationSnapshotSchema,
  statePatchSchema,
  type ConversationSnapshot,
} from "../src/nibi-protocol-v4/index.js";

function makeSnapshot(): ConversationSnapshot {
  return {
    protocolVersion: 1,
    sessionId: "s-1",
    logEpoch: "epoch-1",
    seq: 0,
    revision: 0,
    control: {
      phase: "running",
      sessionEnded: false,
      canStop: true,
      stopState: "stoppable",
      stopTargetKind: "assistant",
      activeWorks: [{ kind: "primaryTurn", startedAt: 1000 }],
      lastError: null,
      apiRetry: null,
    },
    availability: {
      fork: { allowed: true },
      compact: { allowed: false, reasonCode: "guard.manualCompact" },
      switchModelConfig: { allowed: true },
      setFollowupMode: { allowed: true },
      queueEdit: { allowed: true },
      sendQueuedNow: { allowed: false, reasonCode: "guard.sendQueuedNowStopsBeforeDrain" },
      pauseGoal: { allowed: false, reasonCode: "guard.noGoal" },
      resumeGoal: { allowed: false, reasonCode: "guard.stopPausesActiveGoalTarget" },
    },
    inputRouting: { mode: "enqueue" },
    meta: { title: "", titleSource: "default" },
    config: {
      provider: "nibi-agent",
      model: "glm-5",
      thought: "medium",
      thoughtLevels: ["medium", "high", "max"],
      followupMode: "queue",
      mode: "build",
    },
    modelTransition: null,
    usage: {
      contextWindow: { usedTokens: 100, maxTokens: 200000, autoCompactThresholdTokens: null },
      cumulative: { inputTokens: 1, outputTokens: 2, cacheReadTokens: 0, cacheWriteTokens: 0 },
    },
    queue: { items: [], autoDrain: true },
    pendingInteractions: [],
    pendingCommands: [],
    backgroundWorks: [],
    workspaceHookAdmission: null,
    goal: null,
    plan: null,
    rows: { window: [], totalCount: 0, firstRowId: null },
  };
}

describe("activitySummaryDismissed / completedActivityCount 协议面", () => {
  const base = makeSnapshot();

  it("旧帧兼容：两个键缺席时快照照常解析", () => {
    const parsed = conversationSnapshotSchema.parse(base);
    expect(parsed.activitySummaryDismissed).toBeUndefined();
    expect(parsed.completedActivityCount).toBeUndefined();
  });

  it("新帧：边界对象与三态计数都接受", () => {
    expect(
      conversationSnapshotSchema.parse({
        ...base,
        activitySummaryDismissed: {
          at: 1_700_000_000_000,
          workIds: ["bash-1"],
          subagentIds: ["sess_child-1"],
          workflowRunIds: ["dwfrun-1"],
        },
        completedActivityCount: 7,
      }).activitySummaryDismissed,
    ).toEqual({
      at: 1_700_000_000_000,
      workIds: ["bash-1"],
      subagentIds: ["sess_child-1"],
      workflowRunIds: ["dwfrun-1"],
    });
    // null = 完整历史读取失败；0 = 权威零值。
    expect(
      conversationSnapshotSchema.parse({ ...base, completedActivityCount: null })
        .completedActivityCount,
    ).toBeNull();
    expect(
      conversationSnapshotSchema.parse({ ...base, completedActivityCount: 0 })
        .completedActivityCount,
    ).toBe(0);
    // 负数与浮点拒绝（int nonnegative）。
    expect(
      conversationSnapshotSchema.safeParse({ ...base, completedActivityCount: -1 }).success,
    ).toBe(false);
    expect(
      conversationSnapshotSchema.safeParse({ ...base, completedActivityCount: 1.5 }).success,
    ).toBe(false);
  });

  it("边界 schema 只认身份清单 + 时间戳", () => {
    expect(
      activitySummaryDismissedSchema.safeParse({
        at: 1_700_000_000_000,
        workIds: [],
        subagentIds: [],
        workflowRunIds: [],
      }).success,
    ).toBe(true);
    // 缺身份清单或缺时间戳拒绝。
    expect(activitySummaryDismissedSchema.safeParse({ at: 1 }).success).toBe(false);
    expect(
      activitySummaryDismissedSchema.safeParse({
        at: 1_700_000_000_000,
        subagentIds: [],
        workflowRunIds: [],
      }).success,
    ).toBe(false);
    // 容器与上游同形（plain z.object）：未知键剥离而不是整帧拒绝。
    expect(
      activitySummaryDismissedSchema.parse({
        at: 1_700_000_000_000,
        workIds: [],
        subagentIds: [],
        workflowRunIds: [],
        extra: true,
      }),
    ).toEqual({
      at: 1_700_000_000_000,
      workIds: [],
      subagentIds: [],
      workflowRunIds: [],
    });
  });

  it("delta patch：新键可选、旧 patch 不受影响", () => {
    expect(statePatchSchema.safeParse({ backgroundWorks: [] }).success).toBe(true);
    expect(
      statePatchSchema.safeParse({
        activitySummaryDismissed: {
          at: 1_700_000_000_000,
          workIds: [],
          subagentIds: [],
          workflowRunIds: [],
        },
        completedActivityCount: null,
      }).success,
    ).toBe(true);
    expect(statePatchSchema.safeParse({ completedActivityCount: -2 }).success).toBe(false);
  });
});
