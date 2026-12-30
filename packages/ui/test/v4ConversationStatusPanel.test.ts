// @vitest-environment jsdom
import { createElement, type ReactElement, type ReactNode } from "react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { GitRepositorySummary, NibiSessionRunningSubagent } from "@nibi/shared";
import type {
  ActivitySummaryDismissed,
  BackgroundWorkSummary,
  GoalState,
  PlanState,
  WorkflowRunState,
} from "@nibi/shared/nibi-protocol-v4";
import { DEFAULT_CODE_PREVIEW_SETTINGS } from "@/lib/codePreviewSettings.js";

// jsdom 没有 ResizeObserver，Range 也没有几何接口；ComposerStatusRow 的宽度测量
// 与胶囊标题的溢出测量都按能力探测，补零值桩即可让测量路径走通（结果=不折叠）。
beforeAll(() => {
  class ResizeObserverStub {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  Object.defineProperty(window, "ResizeObserver", {
    writable: true,
    value: ResizeObserverStub,
  });
  Object.defineProperty(globalThis, "ResizeObserver", {
    writable: true,
    value: ResizeObserverStub,
  });
  const zeroRect = () => ({
    width: 0,
    height: 0,
    top: 0,
    left: 0,
    right: 0,
    bottom: 0,
    x: 0,
    y: 0,
    toJSON: () => ({}),
  });
  const RangeWithGeometry = Range.prototype as unknown as {
    getBoundingClientRect?: () => DOMRect;
    getClientRects?: () => DOMRectList;
  };
  if (!RangeWithGeometry.getBoundingClientRect) {
    RangeWithGeometry.getBoundingClientRect = zeroRect as () => DOMRect;
  }
  if (!RangeWithGeometry.getClientRects) {
    RangeWithGeometry.getClientRects = () => [zeroRect()] as unknown as DOMRectList;
  }
});

vi.mock("@/ControlHintTooltip.js", () => ({
  ControlHintTooltip: ({ children }: { children: ReactNode }) => children,
}));

vi.mock("@/GitActionMenu.js", () => ({
  GitActionMenu: () => createElement("div", { "data-testid": "mock-git-action-menu" }),
}));

const gitBranchSwitcherCapture: Array<Record<string, unknown>> = [];

vi.mock("@/GitBranchSwitcher.js", () => ({
  GitBranchSwitcher: (props: Record<string, unknown>) => {
    gitBranchSwitcherCapture.push(props);
    return createElement("div", { "data-testid": "mock-git-branch-switcher" });
  },
}));

vi.mock("@/components/workflow-timeline/WorkflowAgentFace.js", async (importOriginal) => {
  // SUBAGENT_WORKFLOW_COLOR 从本模块的 FACE_COLORS 派生，必须保留原模块的常量导出。
  const actual = await importOriginal<
    typeof import("@/components/workflow-timeline/WorkflowAgentFace.js")
  >();
  return {
    ...actual,
    WorkflowAgentFace: () => createElement("div", { "data-testid": "mock-agent-face" }),
    SubagentCollectionIcon: () =>
      createElement("div", { "data-testid": "mock-subagent-collection" }),
  };
});

vi.mock("@/i18n/IntlProvider.js", () => ({
  useNibiIntl: () => ({
    intl: {
      // 键名直出 + 值尾拼，既验证键选择，也让 count 插值可断言。
      formatMessage: ({ id }: { id: string }, values?: Record<string, string | number>) =>
        values && Object.keys(values).length > 0
          ? `${id}:${Object.values(values).join("/")}`
          : id,
    },
    locale: "zh-CN",
  }),
}));

const repositorySummary: GitRepositorySummary = {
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
};

function goalState(overrides: Partial<GoalState> = {}): GoalState {
  return {
    targetId: "target-1",
    objective: "修好聊天渲染",
    summaryTitle: "修复渲染",
    timeUsedSeconds: 125,
    // 置空活动起点：耗时只取累计值（125s → 「2分 5秒」），测试不追真实时钟。
    activeRunStartedAtMs: null,
    status: "active",
    iteration: 2,
    verifications: [],
    iterations: [],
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
    kind: "bash",
    title: "跑测试",
    status: "running",
    startedAt: 1_700_000_000_000,
    anchorRowId: null,
    ...overrides,
  };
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

function runningSubagent(
  overrides: Partial<NibiSessionRunningSubagent> = {},
): NibiSessionRunningSubagent {
  return {
    childSessionId: "child-1",
    subagentType: "Explore",
    title: "探索代码",
    status: "running",
    startedAt: 1_700_000_000_000,
    ...overrides,
  };
}

function dismissed(overrides: Partial<ActivitySummaryDismissed> = {}): ActivitySummaryDismissed {
  return { at: 1_000, workIds: [], subagentIds: [], workflowRunIds: [], ...overrides };
}

async function renderPanel(props: Record<string, unknown>) {
  const { ComposerStatusRow, ConversationStatusPanel } = await import(
    "@/v4/ConversationStatusPanel.js"
  );
  return render(
    createElement(
      ComposerStatusRow,
      null,
      createElement(ConversationStatusPanel, props) as ReactElement,
    ),
  );
}

function capsule(id: string): HTMLElement {
  const element = document.querySelector(`[data-status-capsule="${id}"]`);
  expect(element).not.toBeNull();
  return element as HTMLElement;
}

async function openCapsule(id: string) {
  fireEvent.click(capsule(id));
  await waitFor(() => {
    expect(document.querySelector(`[data-status-capsule-content="${id}"]`)).not.toBeNull();
  });
}

afterEach(() => {
  cleanup();
  gitBranchSwitcherCapture.length = 0;
});

describe("ComposerStatusRow", () => {
  it("renders an empty row placeholder when no capsule has content", async () => {
    const { ComposerStatusRow, ConversationStatusPanel } = await import(
      "@/v4/ConversationStatusPanel.js"
    );
    render(
      createElement(
        ComposerStatusRow,
        null,
        createElement(ConversationStatusPanel, { workspacePath: "/repo" }),
      ),
    );

    const row = document.querySelector('[data-testid="composer-status-row"]');
    expect(row).not.toBeNull();
    // 全部为空时状态栏不占高度：empty:hidden 兜底。
    expect(row?.className).toContain("empty:hidden");
    expect(document.querySelector("[data-status-capsule]")).toBeNull();
  });

  it("opens one popover at a time and switches directly between capsules", async () => {
    const { ComposerStatusRow, StatusCapsule } = await import("@/v4/ConversationStatusPanel.js");
    render(
      createElement(
        ComposerStatusRow,
        null,
        createElement(
          StatusCapsule,
          { id: "alpha", label: "甲", icon: createElement("span", null) },
          createElement("div", null, "详情甲"),
        ),
        createElement(
          StatusCapsule,
          { id: "beta", label: "乙", icon: createElement("span", null) },
          createElement("div", null, "详情乙"),
        ),
      ),
    );

    await openCapsule("alpha");
    expect(screen.getByText("详情甲")).toBeTruthy();

    // 点击另一颗胶囊直接切换详情，同时最多打开一个。
    fireEvent.click(capsule("beta"));
    await waitFor(() => {
      expect(document.querySelector('[data-status-capsule-content="alpha"]')).toBeNull();
    });
    expect(screen.getByText("详情乙")).toBeTruthy();

    // 再点同一颗关闭。
    fireEvent.click(capsule("beta"));
    await waitFor(() => {
      expect(document.querySelector('[data-status-capsule-content="beta"]')).toBeNull();
    });
  });

  it("clears a capsule's open identity when it unmounts", async () => {
    const { ComposerStatusRow, StatusCapsule } = await import("@/v4/ConversationStatusPanel.js");
    const view = render(
      createElement(
        ComposerStatusRow,
        null,
        createElement(
          StatusCapsule,
          { id: "alpha", label: "甲", icon: createElement("span", null) },
          createElement("div", null, "详情甲"),
        ),
      ),
    );

    await openCapsule("alpha");
    view.rerender(
      createElement(
        ComposerStatusRow,
        null,
        createElement(
          StatusCapsule,
          { id: "beta", label: "乙", icon: createElement("span", null) },
          createElement("div", null, "详情乙"),
        ),
      ),
    );

    // 状态消失时清除展开身份：同类状态再次出现不会自动展开。
    expect(document.querySelector('[data-status-capsule-content="beta"]')).toBeNull();
    fireEvent.click(capsule("beta"));
    expect(document.querySelector('[data-status-capsule-content="beta"]')).not.toBeNull();
  });
});

describe("ConversationStatusPanel capsules", () => {
  it("renders the goal capsule with title and elapsed, and a status word when paused", async () => {
    await renderPanel({
      workspacePath: "/repo",
      goal: goalState(),
    });

    expect(capsule("goal")).toBeTruthy();
    expect(screen.getByText("修复渲染")).toBeTruthy();
    // active 的次要槽是累计耗时，不显示「进行中」文案。
    expect(document.querySelector("[data-status-capsule-secondary]")?.textContent).toContain(
      "2chat.summaryPanel.duration.minutes",
    );

    cleanup();
    await renderPanel({
      workspacePath: "/repo",
      goal: goalState({ status: "paused" }),
    });
    expect(screen.getByText("chat.capsule.goal.paused")).toBeTruthy();
  });

  it("renders the todo capsule with status word and n/m counter", async () => {
    await renderPanel({
      workspacePath: "/repo",
      plan: planState(),
    });

    expect(screen.getByText("chat.capsule.todo.running")).toBeTruthy();
    expect(document.querySelector("[data-status-capsule-secondary]")?.textContent).toBe("1/3");
  });

  it("gates the git capsule on worktree line changes", async () => {
    await renderPanel({
      workspacePath: "/repo",
      gitSummary: repositorySummary,
      gitDirtyFileCount: 2,
      gitWorktreeChangeSummary: { added: 0, removed: 0 },
      onRefreshGit: vi.fn(),
    });
    expect(document.querySelector('[data-status-capsule="git"]')).toBeNull();

    cleanup();
    await renderPanel({
      workspacePath: "/repo",
      gitSummary: repositorySummary,
      gitDirtyFileCount: 2,
      gitWorktreeChangeSummary: { added: 12, removed: 3 },
      onRefreshGit: vi.fn(),
      onOpenGitReview: vi.fn(),
    });
    expect(capsule("git")).toBeTruthy();
    expect(screen.getByText("chat.capsule.files:2")).toBeTruthy();
  });

  it("prefers the latest turn file changes and opens the Last turn review", async () => {
    const onOpenGitReview = vi.fn();
    const fetchFileChanges = vi.fn(async () => ({
      files: 1,
      additions: 5,
      deletions: 2,
      items: [
        {
          path: "/repo/a.ts",
          additions: 5,
          deletions: 2,
          writeCount: 1,
          toolNames: ["Edit"],
          patches: [{ oldStart: 1, oldLines: 1, newStart: 1, newLines: 2, lines: ["+x"] }],
        },
      ],
    }));
    await renderPanel({
      workspacePath: "/repo",
      latestFileChanges: {
        rowId: 4,
        entityId: "turn-header-1",
        turnId: "turn-1",
        createdAt: 1,
        createdAtSeq: 1,
        kind: "turnHeader",
        origin: "userInput",
        state: "completedSuccess",
        startedAt: 1,
        fileChanges: { files: 1, additions: 5, deletions: 2, state: "active" },
      },
      fileChangesContext: {
        workspacePath: "/repo",
        theme: "system",
        codePreviewSettings: DEFAULT_CODE_PREVIEW_SETTINGS,
        onOpenCodeViewer: vi.fn(),
        fetchFileChanges,
      },
      gitSummary: repositorySummary,
      gitDirtyFileCount: 2,
      gitWorktreeChangeSummary: { added: 12, removed: 3 },
      onRefreshGit: vi.fn(),
      onOpenGitReview,
    });

    expect(screen.getByText("chat.changeSummary.filesChanged.one:1")).toBeTruthy();
    await openCapsule("git");
    expect(screen.getByText("chat.changeSummary.latest")).toBeTruthy();
    await waitFor(() => expect(fetchFileChanges).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(
        (screen.getByRole("button", { name: /chat\.statusPanel\.viewAllChanges/u }) as HTMLButtonElement)
          .disabled,
      ).toBe(false),
    );
    fireEvent.click(
      screen.getByRole("button", { name: /chat\.statusPanel\.viewAllChanges/u }),
    );
    expect(onOpenGitReview).toHaveBeenCalledWith("last-turn");
    await waitFor(() => {
      expect(document.querySelector('[data-status-capsule-content="git"]')).toBeNull();
    });
  });

  it("exposes deduped running counts on the activity capsule", async () => {
    await renderPanel({
      workspacePath: "/repo",
      backgroundWorks: [
        backgroundWork({ workId: "bash-1" }),
        backgroundWork({ workId: "agent-work", kind: "subagent", status: "running" }),
      ],
      runningSubagents: [runningSubagent()],
      workflowRuns: [workflowRun()],
    });

    const activity = capsule("activity");
    // 去重模型：Workflow 内部子代理与控制 work 不重复计数；计数与列表共用同一份结果。
    expect(activity.getAttribute("data-background-bash-count")).toBe("1");
    expect(activity.getAttribute("data-background-workflow-count")).toBe("1");
    expect(activity.getAttribute("data-background-subagent-count")).toBe("1");
    expect(activity.getAttribute("data-background-total-count")).toBe("3");
    expect(screen.getByText("chat.capsule.activity.running")).toBeTruthy();
  });

  it("labels a parked running subagent as waiting on its own background work", async () => {
    await renderPanel({
      workspacePath: "/repo",
      runningSubagents: [
        runningSubagent({ childSessionId: "child-parked", parked: true }),
        runningSubagent({ childSessionId: "child-running" }),
      ],
    });
    await openCapsule("activity");

    // parked 行仍在运行、仍可停止，只是这一轮已结束、在等自己的后台工作：用等待状态词区分。
    const parkedRow = document.querySelector('[data-child-session-id="child-parked"]');
    expect(parkedRow?.getAttribute("data-work-status")).toBe("running");
    expect(parkedRow?.getAttribute("data-subagent-status")).toBe("parked");
    expect(screen.getAllByTestId("v4-running-subagent-parked")).toHaveLength(1);
    expect(screen.getByTestId("v4-running-subagent-parked").textContent).toBe(
      "subagentDirectory.status.parked",
    );
    expect(
      document
        .querySelector('[data-child-session-id="child-running"]')
        ?.getAttribute("data-subagent-status"),
    ).toBe("running");
  });

  it("filters ended details by the dismissed identity list", async () => {
    await renderPanel({
      workspacePath: "/repo",
      backgroundWorks: [
        backgroundWork({ workId: "bash-old", status: "failed", endedAt: 500 }),
        backgroundWork({ workId: "bash-new", status: "failed", endedAt: 2_000 }),
      ],
      activitySummaryDismissed: dismissed({ workIds: ["bash-old"] }),
    });

    expect(capsule("activity")).toBeTruthy();
    expect(screen.getByText("chat.capsule.activity.failed")).toBeTruthy();
    await openCapsule("activity");
    // 已收起身份的旧明细不渲染；新结束明细保留。
    expect(screen.queryByTestId("v4-background-work-item-bash-old")).toBeNull();
    expect(screen.getByText("跑测试")).toBeTruthy();
  });

  it("shows directory entries only with archived identities, counts, and host callbacks", async () => {
    // 首次完成（无收起身份）不提前显示目录；目录入口住在浮层底部，展开后断言。
    await renderPanel({
      workspacePath: "/repo",
      backgroundWorks: [
        backgroundWork({ workId: "bash-done", status: "resultPending", endedAt: 900 }),
      ],
      endedSubagentCount: 4,
      endedWorkflowRunCount: 2,
      parentSessionId: "session-1",
      rootSessionId: "session-1",
      onOpenSubagentDirectory: vi.fn(),
      onOpenWorkflowRunDirectory: vi.fn(),
    });
    expect(screen.getByText("chat.capsule.activity.completed")).toBeTruthy();
    // completedActivityCount 缺省回退预览计数（本轮 Bash 成功 1）。
    expect(capsule("activity").textContent).toContain("1");
    await openCapsule("activity");
    expect(document.querySelector('[data-testid="activity-subagent-directory"]')).toBeNull();

    cleanup();
    // 已收起身份 + 计数 + 回调齐备 → 目录入口与本轮结果共存（仅剩历史也有胶囊）。
    await renderPanel({
      workspacePath: "/repo",
      activitySummaryDismissed: dismissed({
        subagentIds: ["child-1"],
        workflowRunIds: ["dwfrun-1"],
      }),
      endedSubagentCount: 4,
      endedWorkflowRunCount: 2,
      parentSessionId: "session-1",
      rootSessionId: "session-1",
      onOpenSubagentDirectory: vi.fn(),
      onOpenWorkflowRunDirectory: vi.fn(),
    });
    await openCapsule("activity");
    expect(document.querySelector('[data-testid="activity-subagent-directory"]')).not.toBeNull();
    expect(document.querySelector('[data-testid="workflow-run-directory-trigger"]')).not.toBeNull();

    cleanup();
    // 缺宿主回调 → 只剩打不开的目录历史：不渲染点了没反应的入口，也不挂空胶囊。
    await renderPanel({
      workspacePath: "/repo",
      activitySummaryDismissed: dismissed({
        subagentIds: ["child-1"],
        workflowRunIds: ["dwfrun-1"],
      }),
      endedSubagentCount: 4,
      endedWorkflowRunCount: 2,
      parentSessionId: "session-1",
    });
    expect(document.querySelector('[data-status-capsule="activity"]')).toBeNull();
  });

  it("opens the git review via the capsule popover and closes the popover first", async () => {
    const onOpenGitReview = vi.fn();
    await renderPanel({
      workspacePath: "/repo",
      gitSummary: repositorySummary,
      gitDirtyFileCount: 2,
      gitWorktreeChangeSummary: { added: 12, removed: 3 },
      gitWorktreeReviewSourceId: "staged",
      onRefreshGit: vi.fn(),
      onOpenGitReview,
    });

    await openCapsule("git");
    expect(screen.getByTestId("mock-git-branch-switcher")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /chat\.statusPanel\.changes/u }));

    expect(onOpenGitReview).toHaveBeenCalledOnce();
    expect(onOpenGitReview).toHaveBeenCalledWith("staged");
    // 导航前关浮层：导航发生时 Portal 已关闭，避免失去锚点。
    await waitFor(() => {
      expect(document.querySelector('[data-status-capsule-content="git"]')).toBeNull();
    });
  });

  it("mounts exactly one capsule per state and keeps the fixed order goal→todo→git→activity", async () => {
    await renderPanel({
      workspacePath: "/repo",
      goal: goalState(),
      plan: planState(),
      gitSummary: repositorySummary,
      gitDirtyFileCount: 2,
      gitWorktreeChangeSummary: { added: 12, removed: 3 },
      onRefreshGit: vi.fn(),
      backgroundWorks: [backgroundWork()],
    });

    const ids = [...document.querySelectorAll("[data-status-capsule]")].map((element) =>
      element.getAttribute("data-status-capsule"),
    );
    expect(ids).toEqual(["goal", "todo", "git", "activity"]);
  });

  it("distinguishes partial todo completion from full completion", async () => {
    await renderPanel({
      workspacePath: "/repo",
      plan: planState({
        items: [
          { id: "1", content: "第一步已完成", status: "completed" },
          { id: "2", content: "第二步待开始", status: "pending" },
        ],
      }),
    });

    expect(screen.getByText("chat.capsule.todo.partial")).toBeTruthy();
    expect(capsule("todo").getAttribute("data-capsule-tone")).toBeNull();
    expect(document.querySelector("[data-status-capsule-secondary]")?.textContent).toBe("1/2");

    cleanup();
    await renderPanel({
      workspacePath: "/repo",
      plan: planState({
        items: [
          { id: "1", content: "第一步已完成", status: "completed" },
          { id: "2", content: "第二步已完成", status: "completed" },
        ],
      }),
    });

    expect(screen.getByText("chat.capsule.todo.completed")).toBeTruthy();
    expect(capsule("todo").getAttribute("data-capsule-tone")).toBe("verified");
  });

  it("renders joined workflow title or fallback name on ended runs without exposing toolCallId", async () => {
    await renderPanel({
      workspacePath: "/repo",
      backgroundWorks: [
        backgroundWork({
          workId: "dwfrun-named",
          kind: "workflow",
          title: "多代理归档任务",
          status: "resultPending",
          endedAt: 900,
        }),
      ],
      workflowRuns: [
        workflowRun({
          runId: "dwfrun-named",
          toolCallId: "internal-tool-call-1",
          status: "completed",
        }),
        workflowRun({
          runId: "dwfrun-unnamed",
          toolCallId: "internal-tool-call-2",
          status: "errored",
        }),
      ],
    });

    await openCapsule("activity");
    const popoverText =
      document.querySelector('[data-status-capsule-content="activity"]')?.textContent ?? "";
    expect(popoverText).toContain("多代理归档任务");
    expect(popoverText).toContain("chat.toolCall.workflow.fallbackName");
    expect(popoverText).not.toContain("internal-tool-call-1");
    expect(popoverText).not.toContain("internal-tool-call-2");
  });

  it("expands and collapses long goal objectives inside the goal popover", async () => {
    const longObjective = `${"长目标说明段落。".repeat(20)}结尾验证`;
    await renderPanel({
      workspacePath: "/repo",
      goal: goalState({ objective: longObjective }),
    });

    await openCapsule("goal");
    const objectiveEl = document.querySelector("[data-goal-objective]") as HTMLElement;
    expect(objectiveEl.className).toContain("line-clamp-3");

    const toggle = document.querySelector("[data-goal-objective-toggle]") as HTMLButtonElement;
    expect(toggle).not.toBeNull();
    fireEvent.click(toggle);
    expect(objectiveEl.className).not.toContain("line-clamp-3");

    fireEvent.click(toggle);
    expect(objectiveEl.className).toContain("line-clamp-3");
  });

  it("preserves secondary count in aria-label when capsule label collapses and sets distinct diff hints", async () => {
    const RangeProto = Range.prototype as unknown as {
      getBoundingClientRect: () => DOMRect;
    };
    const originalRect = RangeProto.getBoundingClientRect;
    RangeProto.getBoundingClientRect = () =>
      ({
        width: 180,
        height: 16,
        top: 0,
        left: 0,
        right: 180,
        bottom: 16,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }) as DOMRect;

    try {
      await renderPanel({
        workspacePath: "/repo",
        plan: planState(),
        gitSummary: repositorySummary,
        gitDirtyFileCount: 2,
        gitWorktreeChangeSummary: { added: 12, removed: 3 },
        onRefreshGit: vi.fn(),
      });

      await waitFor(() => {
        expect(capsule("todo").getAttribute("aria-label")).toBe("chat.capsule.todo.running · 1/3");
      });
      expect(capsule("git").getAttribute("aria-label")).toBe("chat.capsule.files:2 · +12 -3");
      expect(document.querySelector(".text-diff-added")?.getAttribute("title")).toBe(
        "chat.capsule.diffAdded:12",
      );
      expect(document.querySelector(".text-diff-removed")?.getAttribute("title")).toBe(
        "chat.capsule.diffRemoved:3",
      );
    } finally {
      RangeProto.getBoundingClientRect = originalRect;
    }
  });

  it("closes the goal popover and triggers composer goal edit mode without in-popover textarea", async () => {
    const onEditGoal = vi.fn();
    await renderPanel({
      workspacePath: "/repo",
      goal: goalState({ objective: "旧长目标文案" }),
      onEditGoal,
    });

    await openCapsule("goal");
    expect(document.querySelector('[data-status-capsule-content="goal"]')).not.toBeNull();
    const editTrigger = document.querySelector<HTMLButtonElement>('[data-goal-action="edit"]');
    expect(editTrigger).not.toBeNull();
    fireEvent.click(editTrigger!);

    expect(onEditGoal).toHaveBeenCalledTimes(1);
    expect(document.querySelector("[data-goal-edit-input]")).toBeNull();
    await waitFor(() => {
      expect(document.querySelector('[data-status-capsule-content="goal"]')).toBeNull();
    });
  });

  it("handles 0, 1, 2, and 4 visible segments cleanly on the shared rail", async () => {
    // 0 颗：空轨道兜底隐藏，无胶囊节点。
    await renderPanel({ workspacePath: "/repo" });
    const emptyRow = screen.getByTestId("composer-status-row");
    expect(emptyRow.className).toContain("nibi-capsule-rail");
    expect(emptyRow.className).toContain("empty:hidden");
    expect(document.querySelectorAll("[data-status-capsule]")).toHaveLength(0);

    // 1 颗：仅 Goal。
    cleanup();
    await renderPanel({ workspacePath: "/repo", goal: goalState() });
    expect(document.querySelectorAll("[data-status-capsule]")).toHaveLength(1);
    expect(capsule("goal")).toBeTruthy();

    // 2 颗子集：仅 Goal + Activity（Todo 与 Git 均缺席）。
    cleanup();
    await renderPanel({
      workspacePath: "/repo",
      goal: goalState(),
      backgroundWorks: [backgroundWork({ workId: "bash-subset" })],
    });
    const twoCapsules = Array.from(document.querySelectorAll("[data-status-capsule]")).map(
      (node) => node.getAttribute("data-status-capsule"),
    );
    expect(twoCapsules).toEqual(["goal", "activity"]);

    // 4 颗全显并可直接跨分段无缝切换详情浮层。
    cleanup();
    await renderPanel({
      workspacePath: "/repo",
      goal: goalState(),
      plan: planState(),
      gitSummary: repositorySummary,
      gitDirtyFileCount: 1,
      gitWorktreeChangeSummary: { added: 3, removed: 1 },
      onRefreshGit: vi.fn(),
      backgroundWorks: [backgroundWork({ workId: "bash-full" })],
    });
    const fourCapsules = Array.from(document.querySelectorAll("[data-status-capsule]")).map(
      (node) => node.getAttribute("data-status-capsule"),
    );
    expect(fourCapsules).toEqual(["goal", "todo", "git", "activity"]);

    await openCapsule("goal");
    fireEvent.click(capsule("todo"));
    await waitFor(() => {
      expect(document.querySelector('[data-status-capsule-content="goal"]')).toBeNull();
      expect(document.querySelector('[data-status-capsule-content="todo"]')).not.toBeNull();
    });
  });
});
