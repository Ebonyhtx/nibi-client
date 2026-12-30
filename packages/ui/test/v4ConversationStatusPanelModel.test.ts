import { describe, expect, it } from "vitest";
import type { GitRepositorySummary } from "@nibi/shared";
import type {
  BackgroundWorkSummary,
  GoalState,
  PlanState,
  WorkflowRunNode,
  WorkflowRunState,
} from "@nibi/shared/nibi-protocol-v4";
import {
  buildActivityCapsuleSummary,
  buildConversationStatusPanelModel,
  collectWorkflowChildSessionIds,
  workflowRunOpenTarget,
} from "@/v4/conversationStatusPanelModel.js";
import type { ActivitySummaryDismissed } from "@nibi/shared/nibi-protocol-v4";

function gitSummary(overrides: Partial<GitRepositorySummary> = {}): GitRepositorySummary {
  return {
    workspacePath: "/repo",
    repoRoot: "/repo",
    workspaceInRepoPath: "",
    autoRefreshWatchPaths: [],
    branchName: "main",
    trackingBranchName: "origin/main",
    headRefType: "branch",
    ahead: 0,
    behind: 0,
    isDirty: true,
    isGitAvailable: true,
    isRepository: true,
    ...overrides,
  };
}

function goalState(overrides: Partial<GoalState> = {}): GoalState {
  return {
    objective: "修好聊天渲染",
    status: "active",
    iteration: 2,
    verifications: [],
    ...overrides,
  };
}

function planState(overrides: Partial<PlanState> = {}): PlanState {
  return {
    updatedAt: 1_700_000_000_000,
    items: [
      { id: "1", content: "看旧实现", status: "completed" },
      { id: "2", content: "补状态卡", status: "inProgress" },
      { id: "3", content: "跑校验", status: "pending" },
    ],
    ...overrides,
  };
}

function backgroundWork(overrides: Partial<BackgroundWorkSummary> = {}): BackgroundWorkSummary {
  return {
    workId: "work-1",
    kind: "subagent",
    title: "探索代码",
    status: "running",
    startedAt: 1_700_000_000_000,
    anchorRowId: null,
    ...overrides,
  };
}

function workflowNode(
  overrides: Partial<WorkflowRunNode> & Pick<WorkflowRunNode, "phase">,
): WorkflowRunNode {
  return { siteId: "ask#1", ordinal: 1, ...overrides };
}

function workflowRun(overrides: Partial<WorkflowRunState> = {}): WorkflowRunState {
  return {
    runId: "dwfrun-1",
    toolCallId: "tool-wf-1",
    status: "running",
    usage: { spentTokens: 0, nodesUsed: 0 },
    actors: [],
    nodes: [],
    lastEventSequence: 0,
    ...overrides,
  };
}

describe("buildConversationStatusPanelModel", () => {
  it("aggregates git, goal, todo, and running background work", () => {
    const model = buildConversationStatusPanelModel({
      gitSummary: gitSummary(),
      gitDirtyFileCount: 3,
      gitWorktreeChangeSummary: { added: 42, removed: 0 },
      goal: goalState(),
      plan: planState(),
      backgroundWorks: [
        backgroundWork(),
        backgroundWork({ workId: "work-bash", kind: "bash" }),
        backgroundWork({ workId: "work-2", status: "resultPending" }),
      ],
      runningSubagents: [
        {
          childSessionId: "child-1",
          subagentType: "Explore",
          title: "探索代码",
          status: "running",
          startedAt: 1_700_000_000_000,
        },
      ],
    });

    expect(model.hasContent).toBe(true);
    expect(model.git).toMatchObject({
      added: 42,
      removed: 0,
      dirtyFileCount: 3,
      isClean: false,
    });
    expect(model.goal?.objective).toBe("修好聊天渲染");
    expect(model.plan).toMatchObject({
      completedCount: 1,
      waitingCount: 2,
      totalCount: 3,
    });
    expect(model.runningBashWorks.map((work) => work.workId)).toEqual(["work-bash"]);
    expect(model.runningSubagentWorks.map((work) => work.childSessionId)).toEqual(["child-1"]);
  });

  // 回归：dwf run 的停止入口在任何投影形态下都不许消失——面板的停止是 spec 里三个取消入口
  // 之一（取消只有一条实现）。旧版把 workflow work 塞进 Terminals（runningBashWorks）来保住
  // 它，那个错标现在由 Workflows 分区取代；这条用例因此反过来钉「不在 Terminals 里」。
  it("routes a running dwf workflow work into the workflow section instead of Terminals", () => {
    const model = buildConversationStatusPanelModel({
      backgroundWorks: [backgroundWork({ workId: "dwfrun-1", kind: "workflow" })],
      workflowRuns: [workflowRun({ runId: "dwfrun-1" })],
    });

    expect(model.hasContent).toBe(true);
    expect(model.runningWorkflowRuns.map((row) => row.runId)).toEqual(["dwfrun-1"]);
    expect(model.runningBashWorks).toEqual([]);
  });

  it("joins each active run with its background work by workId ≡ runId", () => {
    const model = buildConversationStatusPanelModel({
      backgroundWorks: [
        backgroundWork({
          workId: "dwfrun-1",
          kind: "workflow",
          title: "重构状态胶囊",
          startedAt: 1_700_000_000_500,
          cancellable: true,
        }),
      ],
      workflowRuns: [
        workflowRun({
          runId: "dwfrun-1",
          toolCallId: "tool-wf-9",
          nodes: [
            workflowNode({ phase: "settled" }),
            workflowNode({ ordinal: 2, phase: "queued" }),
          ],
        }),
      ],
    });

    expect(model.runningWorkflowRuns).toEqual([
      {
        runId: "dwfrun-1",
        toolCallId: "tool-wf-9",
        status: "running",
        nodesSettled: 1,
        nodesTotal: 2,
        phases: [],
        title: "重构状态胶囊",
        startedAt: 1_700_000_000_500,
        workId: "dwfrun-1",
        cancellable: true,
      },
    ]);
  });

  // 无 work 的 run 照常成行：状态词与步数来自投影本身，只有时长和 Stop 依赖 work。
  it("keeps a run without background work as a status-only row", () => {
    const model = buildConversationStatusPanelModel({
      workflowRuns: [
        workflowRun({ runId: "dwfrun-lonely", nodes: [workflowNode({ phase: "settled" })] }),
      ],
    });

    expect(model.hasContent).toBe(true);
    expect(model.runningWorkflowRuns).toEqual([
      {
        runId: "dwfrun-lonely",
        toolCallId: "tool-wf-1",
        status: "running",
        nodesSettled: 1,
        nodesTotal: 1,
        phases: [],
      },
    ]);
  });

  // 偏斜兜底：旧 CLI 不发 workflowRuns 投影键，只有 backgroundWorks 那一条 workflow work。
  // 降级行没有状态词与步数（无从得知），但题名/时长/Stop 齐全——cancel 入口在任何偏斜下不消失。
  it("degrades a workflow work with no matching run into a title-and-stop row", () => {
    const model = buildConversationStatusPanelModel({
      backgroundWorks: [
        backgroundWork({
          workId: "dwfrun-skew",
          kind: "workflow",
          title: "旧 CLI 的 run",
          startedAt: 1_700_000_001_000,
        }),
      ],
      workflowRuns: [],
    });

    expect(model.runningWorkflowRuns).toEqual([
      {
        runId: "dwfrun-skew",
        workId: "dwfrun-skew",
        title: "旧 CLI 的 run",
        startedAt: 1_700_000_001_000,
        // cancellable 缺省即可停（与 Agent 行同款 `!== false` 语义）。
        cancellable: true,
      },
    ]);
    expect(model.runningWorkflowRuns[0]).not.toHaveProperty("status");
    expect(model.runningWorkflowRuns[0]).not.toHaveProperty("nodesSettled");
    expect(model.runningWorkflowRuns[0]).not.toHaveProperty("phases");
    expect(model.runningWorkflowRuns[0]).not.toHaveProperty("toolCallId");
    expect(model.hasContent).toBe(true);
  });

  // 站点表与侧栏运行行同一条推导（shared 的 deriveSessionWorkflowPhases）：声明表在场用声明表，
  // 当前站 running、进入过的 done、其余 pending；任务岛不另写第二套。
  it("carries the sidebar's phase list and the current phase on a live row", () => {
    const model = buildConversationStatusPanelModel({
      workflowRuns: [
        workflowRun({
          runId: "dwfrun-1",
          phaseNames: ["盘点", "计划", "构建"],
          phases: [{ name: "盘点", rounds: 1 }],
          currentPhase: "计划",
        }),
      ],
    });

    expect(model.runningWorkflowRuns[0]?.phases).toEqual([
      { name: "盘点", status: "done" },
      { name: "计划", status: "running" },
      { name: "构建", status: "pending" },
    ]);
    expect(model.runningWorkflowRuns[0]?.currentPhase).toBe("计划");
  });

  // 降级行排在 run 支撑的行之后：投影序是启动序，偏斜行没有位置可言，追加是唯一不撒谎的落位。
  it("appends degraded skew rows after the run-backed rows", () => {
    const model = buildConversationStatusPanelModel({
      backgroundWorks: [
        backgroundWork({ workId: "dwfrun-skew", kind: "workflow" }),
        backgroundWork({ workId: "dwfrun-2", kind: "workflow" }),
      ],
      workflowRuns: [workflowRun({ runId: "dwfrun-1" }), workflowRun({ runId: "dwfrun-2" })],
    });

    expect(model.runningWorkflowRuns.map((row) => row.runId)).toEqual([
      "dwfrun-1",
      "dwfrun-2",
      "dwfrun-skew",
    ]);
  });

  it("counts pending as active and drops terminal runs from the section", () => {
    const model = buildConversationStatusPanelModel({
      workflowRuns: [
        workflowRun({ runId: "dwfrun-pending", status: "pending" }),
        workflowRun({ runId: "dwfrun-running", status: "running" }),
        workflowRun({ runId: "dwfrun-completed", status: "completed" }),
        workflowRun({ runId: "dwfrun-failed", status: "failed" }),
        workflowRun({ runId: "dwfrun-cancelled", status: "cancelled" }),
      ],
    });

    expect(model.runningWorkflowRuns.map((row) => row.runId)).toEqual([
      "dwfrun-pending",
      "dwfrun-running",
    ]);
    expect(model.runningWorkflowRuns[0]?.status).toBe("pending");
  });

  // 顺序 = 投影 runs 序 = 启动序；模型不排序（重排会让面板行在每次投影更新时跳位）。
  it("preserves projection order for active runs", () => {
    const model = buildConversationStatusPanelModel({
      workflowRuns: [
        workflowRun({ runId: "dwfrun-c" }),
        workflowRun({ runId: "dwfrun-a", status: "completed" }),
        workflowRun({ runId: "dwfrun-b", status: "pending" }),
      ],
    });

    expect(model.runningWorkflowRuns.map((row) => row.runId)).toEqual(["dwfrun-c", "dwfrun-b"]);
  });

  // 步数与聊天紧凑卡同源（workflowRunCardJoin 的共享 helper）：分母是**已排程**节点数，
  // 动态工作流没有静态总数，未结算的相位一律不计入 settled。
  it("counts settled over observed nodes through the shared card helper", () => {
    const model = buildConversationStatusPanelModel({
      workflowRuns: [
        workflowRun({
          nodes: [
            workflowNode({ phase: "settled", outcome: "ok" }),
            workflowNode({ ordinal: 2, phase: "settled", outcome: "failed" }),
            workflowNode({ ordinal: 3, phase: "settled", outcome: "cancelled" }),
            workflowNode({ ordinal: 4, phase: "dispatched" }),
            workflowNode({ ordinal: 5, phase: "repairing" }),
            workflowNode({ ordinal: 6, phase: "nudged" }),
            workflowNode({ ordinal: 7, phase: "queued" }),
          ],
        }),
      ],
    });

    expect(model.runningWorkflowRuns[0]).toMatchObject({ nodesSettled: 3, nodesTotal: 7 });
  });

  // 联接按**字段含义**分簇，而不是按 work 的 status 一刀切：title / startedAt 是静态元数据，
  // work 走到 resultPending 时把它们一起丢掉，行会当场闪成 fallbackName 并失去时长——run 还
  // 在跑，这就是纯视觉故障。只有 Stop 真的没了：已结束的 work 没有可取消的东西。
  it("keeps title and elapsed from a settled work while dropping only its Stop control", () => {
    const model = buildConversationStatusPanelModel({
      backgroundWorks: [
        backgroundWork({
          workId: "dwfrun-1",
          kind: "workflow",
          status: "resultPending",
          title: "结果待投递的工作流",
          startedAt: 1_700_000_002_000,
          cancellable: true,
        }),
        backgroundWork({ workId: "work-bash", kind: "bash" }),
      ],
      workflowRuns: [workflowRun({ runId: "dwfrun-1" })],
    });

    expect(model.runningWorkflowRuns).toEqual([
      {
        runId: "dwfrun-1",
        toolCallId: "tool-wf-1",
        status: "running",
        nodesSettled: 0,
        nodesTotal: 0,
        phases: [],
        title: "结果待投递的工作流",
        startedAt: 1_700_000_002_000,
      },
    ]);
    // Stop 的两个前提字段一起缺席：渲染层只看 workId 就能判断这行停不了。
    expect(model.runningWorkflowRuns[0]).not.toHaveProperty("workId");
    expect(model.runningWorkflowRuns[0]).not.toHaveProperty("cancellable");
    expect(model.runningBashWorks.map((work) => work.workId)).toEqual(["work-bash"]);
  });

  // 反向：running 的 work 把 Stop 的两个字段一起带上（与上一条共同钉住这条分簇线）。
  it("gates the Stop control on the work still running", () => {
    const model = buildConversationStatusPanelModel({
      backgroundWorks: [
        backgroundWork({ workId: "dwfrun-1", kind: "workflow", cancellable: false }),
      ],
      workflowRuns: [workflowRun({ runId: "dwfrun-1" })],
    });

    expect(model.runningWorkflowRuns[0]).toMatchObject({
      workId: "dwfrun-1",
      cancellable: false,
    });
  });

  // 降级行只收 running 的 work：既没有 run、work 也已结束，这行没有任何可操作的东西，
  // 显示它等于在面板上留一条永不消失的死行。
  it("does not degrade a settled workflow work with no run into a row", () => {
    const model = buildConversationStatusPanelModel({
      backgroundWorks: [
        backgroundWork({ workId: "dwfrun-gone", kind: "workflow", status: "resultPending" }),
        backgroundWork({ workId: "dwfrun-failed", kind: "workflow", status: "failed" }),
        backgroundWork({ workId: "dwfrun-cancelled", kind: "workflow", status: "cancelled" }),
      ],
      workflowRuns: [],
    });

    expect(model.runningWorkflowRuns).toEqual([]);
    expect(model.hasContent).toBe(false);
  });

  it("stays empty without repository or session status", () => {
    const model = buildConversationStatusPanelModel({
      gitSummary: gitSummary({ isRepository: false }),
      gitDirtyFileCount: 0,
      gitWorktreeChangeSummary: { added: 0, removed: 0 },
      goal: null,
      plan: null,
      backgroundWorks: [],
    });

    expect(model.hasContent).toBe(false);
    expect(model.git).toBeNull();
  });

  it("keeps the complete Todo projection in snapshot order when statuses are mixed", () => {
    const model = buildConversationStatusPanelModel({
      plan: planState({
        items: [
          { id: "done-1", content: "已完成一", status: "completed" },
          { id: "active", content: "进行中", status: "inProgress" },
          { id: "pending", content: "待处理", status: "pending" },
          { id: "done-2", content: "已完成二", status: "completed" },
          { id: "pending-2", content: "待处理二", status: "pending" },
        ],
      }),
    });

    expect(model.plan?.displayItems.map((item) => item.id)).toEqual([
      "done-1",
      "active",
      "pending",
      "done-2",
      "pending-2",
    ]);
  });

  it("joins running Agent controls only by exact child session identity", () => {
    const model = buildConversationStatusPanelModel({
      backgroundWorks: [
        backgroundWork({
          workId: "agent-control-work",
          childSessionId: "child-match",
          cancellable: true,
        }),
        backgroundWork({
          workId: "agent-disabled-work",
          childSessionId: "child-disabled",
          cancellable: false,
        }),
        backgroundWork({
          workId: "agent-terminal-work",
          childSessionId: "child-terminal",
          status: "cancelled",
        }),
        backgroundWork({
          workId: "agent-ambiguous-a",
          childSessionId: "child-ambiguous",
        }),
        backgroundWork({
          workId: "agent-ambiguous-b",
          childSessionId: "child-ambiguous",
        }),
      ],
      runningSubagents: [
        {
          childSessionId: "child-match",
          subagentType: "Explore",
          title: "相同标题",
          status: "running",
        },
        {
          childSessionId: "child-disabled",
          subagentType: "Explore",
          title: "不可停止",
          status: "running",
        },
        {
          childSessionId: "child-foreground",
          subagentType: "Explore",
          title: "相同标题",
          status: "running",
        },
        {
          childSessionId: "child-ambiguous",
          subagentType: "Explore",
          title: "身份重复",
          status: "running",
        },
      ],
    });

    expect(model.runningSubagentWorks).toMatchObject([
      {
        childSessionId: "child-match",
        controlWorkId: "agent-control-work",
        cancellable: true,
      },
      {
        childSessionId: "child-disabled",
        controlWorkId: "agent-disabled-work",
        cancellable: false,
      },
      {
        childSessionId: "child-foreground",
      },
      {
        childSessionId: "child-ambiguous",
      },
    ]);
    expect(model.runningSubagentWorks[2]).not.toHaveProperty("controlWorkId");
    expect(model.runningSubagentWorks[3]).not.toHaveProperty("controlWorkId");
  });

  it("keeps a uniquely identified running Agent controllable while directory projection catches up", () => {
    const model = buildConversationStatusPanelModel({
      backgroundWorks: [
        backgroundWork({
          workId: "agent-runtime-work",
          childSessionId: "child-runtime",
          title: "运行中的 Agent",
          blocked: true,
          cancellable: true,
        }),
        backgroundWork({
          workId: "ambiguous-a",
          childSessionId: "child-ambiguous",
        }),
        backgroundWork({
          workId: "ambiguous-b",
          childSessionId: "child-ambiguous",
        }),
      ],
      runningSubagents: [],
    });

    expect(model.runningSubagentWorks).toEqual([
      expect.objectContaining({
        agentId: "agent-runtime-work",
        childSessionId: "child-runtime",
        controlWorkId: "agent-runtime-work",
        status: "blocked",
        title: "运行中的 Agent",
      }),
    ]);
  });

  it("does not show git tools for a clean repository without worktree line changes", () => {
    const model = buildConversationStatusPanelModel({
      gitSummary: gitSummary({ isDirty: false, ahead: 0 }),
      gitDirtyFileCount: 0,
      gitWorktreeChangeSummary: { added: 0, removed: 0 },
      goal: null,
      plan: null,
      backgroundWorks: [],
    });

    expect(model.hasContent).toBe(false);
    expect(model.git).toBeNull();
  });

});

// Workflow actor 的归属集合：actors[].sessionId 是协议事实；缺席即无关联，不猜测。
describe("collectWorkflowChildSessionIds", () => {
  it("collects actor session ids across runs and skips runs without identity", () => {
    const ids = collectWorkflowChildSessionIds([
      workflowRun({
        actors: [
          { siteId: "a", ordinal: 0, sessionId: "child-1", status: "running" },
          { siteId: "b", ordinal: 1, status: "completed" },
        ] as WorkflowRunState["actors"],
      }),
      workflowRun({
        runId: "dwfrun-2",
        actors: [{ siteId: "a", ordinal: 0, sessionId: "child-2", status: "waiting" }] as WorkflowRunState["actors"],
      }),
    ]);

    expect([...ids].sort()).toEqual(["child-1", "child-2"]);
  });
});

// Activity 胶囊的归一化汇总：ended 明细过滤、三态完成计数、目录共存资格。
describe("buildActivityCapsuleSummary", () => {
  // 汇总吃的 model 与投影必须同源：先建模型（模型自己过滤 running 闸门），再喂同一份投影。
  function capsuleModel(input: Parameters<typeof buildConversationStatusPanelModel>[0] = {}) {
    return buildConversationStatusPanelModel(input);
  }

  function dismissed(
    overrides: Partial<ActivitySummaryDismissed> = {},
  ): ActivitySummaryDismissed {
    return { at: 1_000, workIds: [], subagentIds: [], workflowRunIds: [], ...overrides };
  }

  it("keeps only running works in the running list and routes terminal bash works to ended", () => {
    const backgroundWorks = [
      backgroundWork({ workId: "bash-run", kind: "bash" }),
      backgroundWork({ workId: "bash-done", kind: "bash", status: "resultPending", endedAt: 900 }),
      backgroundWork({ workId: "bash-fail", kind: "bash", status: "failed", endedAt: 900 }),
      backgroundWork({ workId: "agent-done", kind: "subagent", status: "cancelled" }),
    ];
    const summary = buildActivityCapsuleSummary({
      model: capsuleModel({ backgroundWorks }),
      backgroundWorks,
      workflowRuns: [],
    });

    expect(summary.runningBashWorks.map((work) => work.workId)).toEqual(["bash-run"]);
    expect(summary.endedBashWorks.map((work) => work.workId)).toEqual(["bash-done", "bash-fail"]);
    expect(summary.failedCount).toBe(1);
    expect(summary.completedBashCount).toBe(1);
    // 已结束的 subagent 不进明细（NIBI 无 ended 子代理投影，历史走目录）。
    expect(summary.endedCount).toBe(2);
  });

  it("keeps terminal workflow runs out of the running list and into ended details", () => {
    const workflowRuns = [
      workflowRun({ runId: "dwfrun-live", status: "running" }),
      workflowRun({ runId: "dwfrun-pending", status: "pending" }),
      workflowRun({ runId: "dwfrun-ok", status: "completed" }),
      workflowRun({ runId: "dwfrun-err", status: "errored" }),
      workflowRun({ runId: "dwfrun-stop", status: "stopped" }),
    ];
    const summary = buildActivityCapsuleSummary({
      model: capsuleModel({ workflowRuns }),
      workflowRuns,
    });

    expect(summary.runningWorkflowRuns.map((row) => row.runId)).toEqual([
      "dwfrun-live",
      "dwfrun-pending",
    ]);
    expect(summary.endedWorkflowRuns.map((run) => run.runId)).toEqual([
      "dwfrun-ok",
      "dwfrun-err",
      "dwfrun-stop",
    ]);
    expect(summary.previewCompletedCount).toBe(1);
    expect(summary.failedCount).toBe(1);
    expect(summary.stoppedCount).toBe(1);
  });

  it("hides dismissed ended details by identity list", () => {
    const backgroundWorks = [
      backgroundWork({ workId: "bash-old", kind: "bash", status: "failed", endedAt: 500 }),
      backgroundWork({ workId: "bash-new", kind: "bash", status: "failed", endedAt: 2_000 }),
    ];
    const workflowRuns = [
      workflowRun({ runId: "dwfrun-old", status: "completed" }),
      workflowRun({ runId: "dwfrun-new", status: "stopped" }),
    ];
    const summary = buildActivityCapsuleSummary({
      model: capsuleModel({ backgroundWorks, workflowRuns }),
      backgroundWorks,
      workflowRuns,
      activitySummaryDismissed: dismissed({
        workIds: ["bash-old"],
        workflowRunIds: ["dwfrun-old"],
      }),
    });

    expect(summary.endedBashWorks.map((work) => work.workId)).toEqual(["bash-new"]);
    expect(summary.endedWorkflowRuns.map((run) => run.runId)).toEqual(["dwfrun-new"]);
    // 失败数只属于当前展示批次：旧失败已收起，不再计数。
    expect(summary.failedCount).toBe(1);
  });

  it("projects the completed count in three states", () => {
    // undefined = 旧 CLI：回退预览计数（completed run 数）。
    const legacy = buildActivityCapsuleSummary({
      model: capsuleModel(),
      workflowRuns: [workflowRun({ runId: "dwfrun-ok", status: "completed" })],
    });
    expect(legacy.completedCount).toBe(1);

    // 数值 = CLI 权威总数 + 本轮 Bash 成功；跨轮成功不被下一轮清零。
    const authoritative = buildActivityCapsuleSummary({
      model: capsuleModel(),
      backgroundWorks: [
        backgroundWork({ workId: "bash-done", kind: "bash", status: "resultPending" }),
      ],
      workflowRuns: [workflowRun({ runId: "dwfrun-ok", status: "completed" })],
      completedActivityCount: 105,
    });
    expect(authoritative.completedCount).toBe(106);

    // null = 完整历史读取失败：不显示数字，但已观察到的成功状态不能被抹掉。
    const unknown = buildActivityCapsuleSummary({
      model: capsuleModel(),
      workflowRuns: [workflowRun({ runId: "dwfrun-ok", status: "completed" })],
      completedActivityCount: null,
    });
    expect(unknown.completedCount).toBeNull();
    expect(unknown.hasCompletedResult).toBe(true);
    expect(unknown.result).toBe("completed");
  });

  it("ranks running above failed, and keeps stopped only when nothing succeeded", () => {
    const runningWorks = [backgroundWork({ workId: "bash-run", kind: "bash" })];
    const running = buildActivityCapsuleSummary({
      model: capsuleModel({ backgroundWorks: runningWorks }),
      backgroundWorks: runningWorks,
    });
    expect(running.result).toBe("running");

    const failedWorks = [
      backgroundWork({ workId: "bash-fail", kind: "bash", status: "failed", endedAt: 900 }),
    ];
    const failed = buildActivityCapsuleSummary({
      model: capsuleModel({ backgroundWorks: failedWorks }),
      backgroundWorks: failedWorks,
    });
    expect(failed.result).toBe("failed");

    const stoppedWorks = [
      backgroundWork({ workId: "bash-stop", kind: "bash", status: "cancelled", endedAt: 900 }),
    ];
    const stopped = buildActivityCapsuleSummary({
      model: capsuleModel({ backgroundWorks: stoppedWorks }),
      backgroundWorks: stoppedWorks,
    });
    expect(stopped.result).toBe("stopped");

    // 成功在场（哪怕停止也在场）→ 已完成；停止不算成功。
    const mixedWorks = [
      backgroundWork({ workId: "bash-stop", kind: "bash", status: "cancelled", endedAt: 900 }),
      backgroundWork({ workId: "bash-done", kind: "bash", status: "resultPending", endedAt: 900 }),
    ];
    const completed = buildActivityCapsuleSummary({
      model: capsuleModel({ backgroundWorks: mixedWorks }),
      backgroundWorks: mixedWorks,
    });
    expect(completed.result).toBe("completed");
    expect(completed.completedCount).toBe(1);
  });

  it("marks directory eligibility from archived identities only", () => {
    const none = buildActivityCapsuleSummary({ model: capsuleModel() });
    expect(none.hasArchivedSubagents).toBe(false);
    expect(none.hasArchivedWorkflowRuns).toBe(false);

    const archived = buildActivityCapsuleSummary({
      model: capsuleModel(),
      activitySummaryDismissed: dismissed({
        subagentIds: ["child-1"],
        workflowRunIds: ["dwfrun-1"],
      }),
    });
    expect(archived.hasArchivedSubagents).toBe(true);
    expect(archived.hasArchivedWorkflowRuns).toBe(true);
  });

  it("shares the row-to-target conversion with the panel row", () => {
    expect(workflowRunOpenTarget({ runId: "r", toolCallId: "t", title: "名字" })).toEqual({
      runId: "r",
      toolCallId: "t",
      workflowName: "名字",
    });
    expect(workflowRunOpenTarget({ runId: "r", toolCallId: "t", title: "r" })).toEqual({
      runId: "r",
      toolCallId: "t",
    });
    expect(workflowRunOpenTarget({ runId: "r", title: "名字" })).toBeNull();
  });

  it("joins human-readable workflow titles onto ended runs and drops placeholder runId titles", () => {
    const backgroundWorks = [
      backgroundWork({
        workId: "dwfrun-named",
        kind: "workflow",
        title: "文档发布工作流",
        status: "resultPending",
        endedAt: 900,
      }),
      backgroundWork({
        workId: "dwfrun-placeholder",
        kind: "workflow",
        title: "dwfrun-placeholder",
        status: "resultPending",
        endedAt: 900,
      }),
    ];
    const workflowRuns = [
      workflowRun({ runId: "dwfrun-named", toolCallId: "tool-1", status: "completed" }),
      workflowRun({ runId: "dwfrun-placeholder", toolCallId: "tool-2", status: "errored" }),
    ];
    const summary = buildActivityCapsuleSummary({
      model: capsuleModel({ backgroundWorks, workflowRuns }),
      backgroundWorks,
      workflowRuns,
    });

    expect(summary.endedWorkflowTitleByRunId).toEqual({
      "dwfrun-named": "文档发布工作流",
    });
  });
});

describe("通用模式 Git 投影", () => {
  it("隐藏 Git 但保留目标和计划，切回后恢复原始 Git 数据", () => {
    const input = {
      gitSummary: gitSummary(),
      gitWorktreeChangeSummary: { added: 7, removed: 2 },
      goal: goalState(),
      plan: planState(),
    };
    const original = JSON.stringify(input);
    const coding = buildConversationStatusPanelModel(input);
    const general = buildConversationStatusPanelModel({ ...input, isOfficeMode: true });
    expect(general.git).toBeNull();
    expect(general.goal).toEqual(coding.goal);
    expect(general.plan).toEqual(coding.plan);
    expect(general.hasContent).toBe(true);
    expect(buildConversationStatusPanelModel(input).git).toMatchObject({ added: 7, removed: 2 });
    expect(JSON.stringify(input)).toBe(original);
  });
});
