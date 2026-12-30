import { describe, expect, it, vi } from "vitest";
import type { INibiTaskService, IWindowControllerService } from "@nibi/services";
import {
  collectArchivedTaskDeletion,
  controllerArchivedTaskDeletionService,
  deleteArchivedTaskSelection,
  type ArchivedTaskDeletionWorkspace,
} from "@/lib/archivedTaskDeletion.js";

function workspace(identity?: string, count = 25): ArchivedTaskDeletionWorkspace {
  return {
    workspacePath: "/repo",
    workspaceIdentity: identity,
    label: identity ?? "local",
    service: {
      listArchivedTasks: vi.fn(async () =>
        Array.from({ length: count }, (_, index) => ({
          taskId: `task-${index}`,
          workspacePath: "/repo",
          workspaceIdentity: identity,
        })),
      ) as unknown as INibiTaskService["listArchivedTasks"],
      deleteArchivedTasks: vi.fn(async ({ taskIds }: { taskIds: string[] }) => ({
        deletedTaskIds: taskIds,
        skippedTaskIds: [],
        failedTaskIds: [],
      })),
    },
  };
}

describe("归档任务批量删除", () => {
  it("完整收集跨 workspace 目标，重复 workspace 去重，超过 20 条也不截断；收集不写入", async () => {
    const local = workspace();
    const remote = workspace("remote:ssh:host:/repo", 2);
    const selection = await collectArchivedTaskDeletion([local, local, remote]);
    expect(selection.count).toBe(27);
    expect(local.service!.listArchivedTasks).toHaveBeenCalledTimes(1);
    expect(local.service!.deleteArchivedTasks).not.toHaveBeenCalled();
    expect(remote.service!.listArchivedTasks).toHaveBeenCalledWith({
      workspacePath: "/repo",
      workspaceIdentity: remote.workspaceIdentity,
    });
  });

  it("不连接不可访问项目，单 source 查询失败不阻断其它 source", async () => {
    const failed = workspace("remote:ssh:failed:/repo");
    vi.mocked(failed.service!.listArchivedTasks).mockRejectedValue(new Error("offline"));
    const offline = { ...workspace("remote:ssh:offline:/repo"), service: undefined };
    const selection = await collectArchivedTaskDeletion([workspace(), failed, offline]);
    expect(selection.count).toBe(25);
    expect(selection.unavailableWorkspaces).toEqual([failed.label, offline.label]);
  });

  it("只提交确认时的集合；跳过项和失败项不移除，后续项继续处理", async () => {
    const local = workspace(undefined, 4);
    const selection = await collectArchivedTaskDeletion([local]);
    vi.mocked(local.service!.listArchivedTasks).mockResolvedValue([]);
    vi.mocked(local.service!.deleteArchivedTasks).mockResolvedValueOnce({
      deletedTaskIds: ["task-0", "task-3"],
      skippedTaskIds: ["task-1"],
      failedTaskIds: ["task-2"],
    });
    const onDeleted = vi.fn();
    const result = await deleteArchivedTaskSelection(selection, onDeleted);
    expect(result).toMatchObject({ deleted: 2, skipped: 1, failed: 1 });
    expect(onDeleted.mock.calls.map(([target]) => target.taskId)).toEqual(["task-0", "task-3"]);
    expect(local.service!.listArchivedTasks).toHaveBeenCalledTimes(1);
    expect(local.service!.deleteArchivedTasks).toHaveBeenCalledExactlyOnceWith({
      workspacePath: "/repo",
      workspaceIdentity: undefined,
      taskIds: ["task-0", "task-1", "task-2", "task-3"],
    });
  });

  it("每个 workspace 只提交一次批次；一个 source 失败不阻断同路径其它 identity", async () => {
    const local = workspace(undefined, 72);
    const remote = workspace("remote:ssh:host:/repo", 8);
    vi.mocked(remote.service!.deleteArchivedTasks).mockRejectedValueOnce(new Error("offline"));
    const selection = await collectArchivedTaskDeletion([local, remote]);
    const onDeleted = vi.fn();
    expect(await deleteArchivedTaskSelection(selection, onDeleted)).toMatchObject({
      deleted: 72,
      skipped: 0,
      failed: 8,
    });
    expect(onDeleted).toHaveBeenCalledTimes(72);
    expect(local.service!.deleteArchivedTasks).toHaveBeenCalledTimes(1);
    expect(remote.service!.deleteArchivedTasks).toHaveBeenCalledExactlyOnceWith({
      workspacePath: "/repo",
      workspaceIdentity: remote.workspaceIdentity,
      taskIds: Array.from({ length: 8 }, (_, i) => `task-${i}`),
    });
  });

  it("空 workspace 不发送删除请求", async () => {
    const empty = workspace(undefined, 0);
    const selection = await collectArchivedTaskDeletion([empty]);
    expect(await deleteArchivedTaskSelection(selection, vi.fn())).toMatchObject({
      deleted: 0,
      skipped: 0,
      failed: 0,
    });
    expect(empty.service!.deleteArchivedTasks).not.toHaveBeenCalled();
  });
});

describe("Controller 归档批删适配", () => {
  function controllerDouble() {
    return {
      listTaskList: vi.fn(async () => ({
        items: [{ taskId: "task-0" }, { taskId: "task-1" }],
        total: 2,
        hasMore: false,
      })),
      deleteArchivedTasks: vi.fn(async ({ taskIds }: { taskIds: string[] }) => ({
        deletedTaskIds: taskIds,
        skippedTaskIds: [],
        failedTaskIds: [],
      })),
    };
  }

  it("读取走 Controller 投影且不带 limit，删除按地址路由并返回三分类结果", async () => {
    const controller = controllerDouble();
    const service = controllerArchivedTaskDeletionService({
      controller: controller as unknown as IWindowControllerService,
      workspacePath: "/repo",
    });
    const tasks = await service.listArchivedTasks({ workspacePath: "/repo" });
    expect(tasks.map((task) => task.taskId)).toEqual(["task-0", "task-1"]);
    expect(controller.listTaskList).toHaveBeenCalledExactlyOnceWith({
      kind: "archived",
      workspaceScopes: [{ workspacePath: "/repo" }],
      sortBy: "updated",
    });
    const result = await service.deleteArchivedTasks({
      workspacePath: "/repo",
      taskIds: ["task-0", "task-1"],
    });
    expect(result).toEqual({
      deletedTaskIds: ["task-0", "task-1"],
      skippedTaskIds: [],
      failedTaskIds: [],
    });
    expect(controller.deleteArchivedTasks).toHaveBeenCalledExactlyOnceWith({
      address: { workspacePath: "/repo", workspaceIdentity: undefined, taskId: "task-0" },
      taskIds: ["task-0", "task-1"],
    });
  });

  it("远端 workspace 携带 identity 与 sourceServerId，remoteSessionId 在每次删除时重新解析", async () => {
    const controller = controllerDouble();
    const identity = "remote:server:r:/repo";
    const service = controllerArchivedTaskDeletionService({
      controller: controller as unknown as IWindowControllerService,
      workspacePath: "/repo",
      workspaceIdentity: identity,
      resolveRemoteSessionId: vi
        .fn<(ctx: unknown) => string | null>()
        .mockReturnValueOnce("session-1")
        .mockReturnValueOnce("session-2"),
    });
    await service.deleteArchivedTasks({ workspacePath: "/repo", workspaceIdentity: identity, taskIds: ["a"] });
    await service.deleteArchivedTasks({ workspacePath: "/repo", workspaceIdentity: identity, taskIds: ["b"] });
    expect(controller.deleteArchivedTasks).toHaveBeenNthCalledWith(1, {
      address: {
        workspacePath: "/repo",
        workspaceIdentity: identity,
        taskId: "a",
        remoteSessionId: "session-1",
        sourceServerId: "r",
      },
      taskIds: ["a"],
    });
    expect(controller.deleteArchivedTasks).toHaveBeenNthCalledWith(2, {
      address: {
        workspacePath: "/repo",
        workspaceIdentity: identity,
        taskId: "b",
        remoteSessionId: "session-2",
        sourceServerId: "r",
      },
      taskIds: ["b"],
    });
  });

  it("空批次不调用 Controller", async () => {
    const controller = controllerDouble();
    const service = controllerArchivedTaskDeletionService({
      controller: controller as unknown as IWindowControllerService,
      workspacePath: "/repo",
    });
    expect(
      await service.deleteArchivedTasks({ workspacePath: "/repo", taskIds: [] }),
    ).toEqual({ deletedTaskIds: [], skippedTaskIds: [], failedTaskIds: [] });
    expect(controller.deleteArchivedTasks).not.toHaveBeenCalled();
  });
});
