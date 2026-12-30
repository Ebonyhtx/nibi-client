import { describe, expect, it } from "vitest";
import { matchesRevealTask } from "@/project-sidebar/task-reveal.js";

describe("task reveal matching", () => {
  const target = {
    taskId: "task_1",
    workspacePath: "/Users/dev/project",
    workspaceIdentity: "local:/Users/dev/project",
  };

  it("matches by task id and workspace identity", () => {
    expect(matchesRevealTask({ ...target }, { ...target })).toBe(true);
  });

  it("does not match a different task or workspace", () => {
    expect(matchesRevealTask({ ...target, taskId: "task_2" }, target)).toBe(false);
    expect(
      matchesRevealTask({ ...target, workspaceIdentity: "local:/Users/dev/other" }, target),
    ).toBe(false);
    expect(matchesRevealTask({ ...target, workspaceIdentity: undefined }, target)).toBe(false);
  });
});
