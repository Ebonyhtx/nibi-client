import { existsSync } from "node:fs";
import { readModelTrajectory } from "#src/nibi-agent/modelTrajectory.js";
import type { INibiAgentService } from "#src/nibi-agent/nibiAgent.js";
import {
  MODE_CONFIG_ID,
  MODEL_CONFIG_ID,
  THOUGHT_LEVEL_CONFIG_ID,
  settingsToConfigOptions,
} from "#src/nibi-agent/nibiConfigOptions.js";
import type { NibiTaskIndexSyncer } from "#src/nibi-agent/nibiTaskIndexSyncer.js";
import type {
  INibiTaskService,
  NibiTaskListQuery,
  NibiTaskListResult,
} from "#src/session/nibiTaskService.js";
import type { TaskIndexRepo } from "#src/session/taskIndexRepo.js";
import {
  resolveWorkspaceKey,
  type ModelSelection,
  type NibiAssistantMessageFeedback,
  type NibiConfigOption,
  type NibiSessionFile,
  type NibiSessionMode,
  type NibiSessionStateSnapshot,
  type NibiTaskMeta,
  type NibiTaskMode,
  type NibiTaskSnapshot,
  type NibiTaskTokenUsageResult,
  type NibiWorkspaceTaskListChanged,
} from "@nibi/shared";
import type { CommandPayloadMap } from "@nibi/shared/nibi-protocol-v4";
import {
  parseProjectionModelPickerValue,
  toNibiTaskMode,
} from "@nibi/shared/nibi-session-projection";
import {
  NIBI_AGENT_RUNTIME_PROVIDER,
  normalizeWorkspaceParams,
  resolveNibiAgentCurrentLogFilePath,
  workspaceKey,
  type ServiceLogger,
  type TaskTarget,
  type TaskTargetStore,
  type TaskTargetWithMcpServers,
} from "./types.js";

export function createTaskMetadataAndConfigOps(deps: {
  nibiAgentService: INibiAgentService;
  taskIndexRepo: TaskIndexRepo;
  taskIndexSyncer: NibiTaskIndexSyncer;
  logger: ServiceLogger;
  targetStore: TaskTargetStore;
  unsupported: (name: string) => never;
  clearTaskTransientCaches: (params: TaskTarget) => void;
  getTaskSnapshot: (
    params: Parameters<INibiTaskService["getTaskSnapshot"]>[0],
  ) => Promise<NibiTaskSnapshot | null>;
  resumeSnapshot: (params: TaskTargetWithMcpServers) => Promise<NibiSessionStateSnapshot>;
  sendConfigCasCommandV4: <T extends "switchModelConfig" | "switchCollaborationMode">(
    target: TaskTarget,
    type: T,
    payload: CommandPayloadMap[T],
    contextMessage: string,
  ) => Promise<void>;
  switchCollaborationModeViaProtocol: (target: TaskTarget, mode: NibiSessionMode) => Promise<void>;
  syncTaskIndexSnapshot: (
    snapshot: NibiSessionStateSnapshot,
    broadcastReason?: NibiWorkspaceTaskListChanged["reason"] | null,
  ) => Promise<NibiTaskMeta>;
  updateIndexedTaskState: (
    params: TaskTarget,
    patch: { pinned?: boolean; archived?: boolean; unreadAt?: number },
  ) => Promise<NibiTaskMeta>;
  emitWorkspaceTaskListChanged: (
    params: { workspacePath: string; workspaceIdentity?: string; taskId?: string },
    taskMeta: NibiTaskMeta | undefined,
    reason: NibiWorkspaceTaskListChanged["reason"],
  ) => void;
}) {
  async function listTasks(
    params: Parameters<INibiTaskService["listTasks"]>[0],
  ): Promise<NibiTaskMeta[]> {
    const tasks = await deps.taskIndexRepo.listTaskMetas({
      workspacePath: params.workspacePath,
      workspaceIdentity: params.workspaceIdentity,
      provider: NIBI_AGENT_RUNTIME_PROVIDER,
      pinned: false,
      archived: false,
    });
    return tasks.map((task) => deps.targetStore.rememberIndexedTaskMeta(task));
  }

  async function listPinnedTaskIds(): Promise<string[]> {
    const tasks = await deps.taskIndexRepo.listTaskMetas({
      provider: NIBI_AGENT_RUNTIME_PROVIDER,
      pinned: true,
      archived: false,
    });
    return tasks.map((task) => task.taskId);
  }

  async function listPinnedTasks(
    params: Parameters<INibiTaskService["listPinnedTasks"]>[0],
  ): Promise<NibiTaskMeta[]> {
    const tasks = await deps.taskIndexRepo.listTaskMetas({
      workspacePath: params.workspacePath,
      workspaceIdentity: params.workspaceIdentity,
      provider: NIBI_AGENT_RUNTIME_PROVIDER,
      pinned: true,
      archived: false,
    });
    return tasks.map((task) => deps.targetStore.rememberIndexedTaskMeta(task));
  }

  async function listDeletedTaskIds(
    params: Parameters<INibiTaskService["listDeletedTaskIds"]>[0],
  ): Promise<string[]> {
    return deps.taskIndexRepo.listDeletedTaskIds({
      workspacePath: params.workspacePath,
      workspaceIdentity: params.workspaceIdentity,
      provider: NIBI_AGENT_RUNTIME_PROVIDER,
    });
  }

  async function listActiveTaskIds(
    params: Parameters<INibiTaskService["listActiveTaskIds"]>[0],
  ): Promise<string[]> {
    const key = workspaceKey(params);
    return deps.taskIndexSyncer
      .activeTaskRefs()
      .filter((ref) => workspaceKey(ref) === key)
      .map((ref) => ref.taskId);
  }

  // 保留全局搜索与 Controller 的显式 scopes 查询；项目侧栏不再维护旧远端列表镜像。
  async function listTaskList(params: NibiTaskListQuery): Promise<NibiTaskListResult> {
    const result = await deps.taskIndexRepo.queryTaskList({
      ...params,
      provider: NIBI_AGENT_RUNTIME_PROVIDER,
    });
    return {
      ...result,
      items: result.items.map((task) => deps.targetStore.rememberIndexedTaskMeta(task)),
    };
  }

  async function listArchivedTasks(
    params: Parameters<INibiTaskService["listArchivedTasks"]>[0],
  ): Promise<NibiTaskMeta[]> {
    const tasks = await deps.taskIndexRepo.listTaskMetas({
      workspacePath: params.workspacePath,
      workspaceIdentity: params.workspaceIdentity,
      provider: NIBI_AGENT_RUNTIME_PROVIDER,
      archived: true,
    });
    return tasks.map((task) => deps.targetStore.rememberIndexedTaskMeta(task));
  }

  async function getTaskMeta(
    params: Parameters<INibiTaskService["getTaskMeta"]>[0],
  ): Promise<NibiTaskMeta | null> {
    const meta = await deps.taskIndexRepo.getTaskMeta(params);
    return meta ? deps.targetStore.rememberIndexedTaskMeta(meta) : null;
  }

  async function getTaskConfigOptions(
    params: Parameters<INibiTaskService["getTaskConfigOptions"]>[0],
  ): Promise<NibiConfigOption[]> {
    const snapshot = await deps.resumeSnapshot(deps.targetStore.getTaskTarget(params.taskId));
    return settingsToConfigOptions(snapshot.settings);
  }

  async function getTaskModelSelection(
    params: Parameters<INibiTaskService["getTaskModelSelection"]>[0],
  ): Promise<ModelSelection | null> {
    const target = deps.targetStore.getTaskTarget(params.taskId);
    const snapshot = await deps.nibiAgentService.readSession({
      workspacePath: target.workspacePath,
      workspaceIdentity: target.workspaceIdentity,
      sessionId: params.taskId,
    });
    return snapshot.settings.model.current ?? null;
  }

  async function setAssistantMessageFeedback(
    params: Parameters<INibiTaskService["setAssistantMessageFeedback"]>[0],
  ): Promise<NibiSessionFile> {
    const snapshot = await deps.getTaskSnapshot(params);
    if (!snapshot) {
      deps.unsupported("setAssistantMessageFeedback");
    }
    const assistantMessages = snapshot.messages.filter((message) => message.role === "assistant");
    const targetMessage = assistantMessages[params.turnIndex];
    if (targetMessage) {
      targetMessage.feedback = params.feedback as NibiAssistantMessageFeedback | undefined;
    }
    return snapshot;
  }

  async function setMode(params: Parameters<INibiTaskService["setMode"]>[0]): Promise<void> {
    // session/setMode → v4 switchCollaborationMode（CAS，revision 收敛见
    // sendHostCasCommandV4）。v4 handler 不发旧 state.updated，观察端一致性与桌面
    // v4 工具条切换同批（读路径 v4 store 收口）；发起端由下方 resumeSnapshot 保真。
    const target = deps.targetStore.getTaskTarget(params.taskId);
    await deps.switchCollaborationModeViaProtocol(target, toNibiTaskMode(params.mode) ?? "build");
    const snapshot = await deps.resumeSnapshot(target);
    await deps.syncTaskIndexSnapshot(snapshot);
  }

  async function setModel(
    params: Parameters<INibiTaskService["setModel"]>[0],
  ): Promise<NibiConfigOption[]> {
    // replayable facade 仍依赖 legacy op 返回的 Session
    // Snapshot；模型执行事实已经收敛到目标 Worker Registry，Host 只发送 Selection。
    // 过渡归宿 = task facade 原生消费 V4 config 投影与 revision。
    const target = deps.targetStore.getTaskTarget(params.taskId);
    await deps.nibiAgentService.setModel({
      workspacePath: target.workspacePath,
      workspaceIdentity: target.workspaceIdentity,
      sessionId: params.taskId,
      // replayable/legacy facade 的 modelId 可能只是 UI 运行态模型名（如 gpt-5.5）。
      // 多个自定义 provider 同名时只能信任 UI 传入的结构化 ModelSelection。
      model: params.modelSelection,
    });
    const snapshot = await deps.resumeSnapshot(target);
    await deps.syncTaskIndexSnapshot(snapshot);
    return settingsToConfigOptions(snapshot.settings);
  }

  async function setConfigOption(
    params: Parameters<INibiTaskService["setConfigOption"]>[0],
  ): Promise<NibiConfigOption[]> {
    const target = deps.targetStore.getTaskTarget(params.taskId);
    if (params.configId === MODEL_CONFIG_ID) {
      return setModel({
        taskId: params.taskId,
        traceId: params.traceId,
        modelSelection: parseProjectionModelPickerValue(params.value),
      });
    }
    if (params.configId === THOUGHT_LEVEL_CONFIG_ID) {
      // session/setThoughtLevel → v4 switchModelConfig（v4 无独立思考深度命令，
      // thought 字段承载；provider/model 取当前会话选型，与桌面 v4 工具条同一命令面）。
      // 同 provider 同 model 直切，不涉及 runtimeModel（provider 凭据）解析——这正是
      // setModel 尚不能迁移的原因（见下方 setModel 标注）。
      const current = await deps.nibiAgentService.readSession({
        workspacePath: target.workspacePath,
        workspaceIdentity: target.workspaceIdentity,
        sessionId: params.taskId,
      });
      const model = current.settings.model.current;
      // 未绑定会话可以查看，但单独切档位不能猜测 Provider/Model。
      if (!model) throw new Error("Select a model before changing the reasoning level.");
      await deps.sendConfigCasCommandV4(
        target,
        "switchModelConfig",
        {
          provider: model.providerId,
          model: model.modelId,
          thought: params.value,
        },
        `session=${params.taskId} thought=${params.value}`,
      );
    } else if (params.configId === MODE_CONFIG_ID) {
      await deps.switchCollaborationModeViaProtocol(
        target,
        toNibiTaskMode(params.value as NibiTaskMode) ?? "build",
      );
    }
    const snapshot = await deps.resumeSnapshot(target);
    await deps.syncTaskIndexSnapshot(snapshot);
    return settingsToConfigOptions(snapshot.settings);
  }

  async function setAutomationSessionConfig(
    params: Parameters<INibiTaskService["setAutomationSessionConfig"]>[0],
  ): Promise<NibiConfigOption[]> {
    const target = deps.targetStore.getTaskTarget(params.taskId);
    const model = params.modelSelection;
    const thoughtLevel = params.thoughtLevel?.trim() ?? "";
    // automation 过去先走 legacy session/setModel，再发 V4 Think。若目标模型
    // 已带相同默认 Think，第二步会 noop 且不产 ModelSelected，导致 runtime 已切换但
    // conversation 投影仍显示旧模型。这里用一条 V4 命令原子更新 runtime 与投影。
    await deps.sendConfigCasCommandV4(
      target,
      "switchModelConfig",
      {
        provider: model.providerId,
        model: model.modelId,
        thought: thoughtLevel,
      },
      `automation session=${params.taskId} model=${model.providerId}/${model.modelId} thought=${thoughtLevel}`,
    );
    if (thoughtLevel) {
      // 跨模型 switchModelConfig 会先采用目标模型默认 Think，避免误用源模型档位。
      // automation 的 thought 已由创建/编辑表单按目标模型校验，可在模型事件落地后
      // 再以同模型命令显式收敛；同默认值时 noop，非默认值时发布第二个 config delta。
      await deps.sendConfigCasCommandV4(
        target,
        "switchModelConfig",
        {
          provider: model.providerId,
          model: model.modelId,
          thought: thoughtLevel,
        },
        `automation session=${params.taskId} thought=${thoughtLevel}`,
      );
    }
    if (params.mode?.trim()) {
      await deps.switchCollaborationModeViaProtocol(target, toNibiTaskMode(params.mode) ?? "build");
    }
    const snapshot = await deps.resumeSnapshot(target);
    await deps.syncTaskIndexSnapshot(snapshot);
    return settingsToConfigOptions(snapshot.settings);
  }

  async function getWorkspaceProviderConfigFile(
    params: Parameters<INibiTaskService["getWorkspaceProviderConfigFile"]>[0],
  ) {
    return {
      provider: NIBI_AGENT_RUNTIME_PROVIDER,
      path: params.workspacePath,
      exists: false,
    };
  }

  async function getTaskNativeSessionLogFile() {
    const path = resolveNibiAgentCurrentLogFilePath();
    // 返回 Nibi Agent 的结构化日志 JSONL；日志行中的 sessionId 用于按当前任务排查。
    return { provider: NIBI_AGENT_RUNTIME_PROVIDER, path, exists: existsSync(path) };
  }

  async function getModelTrajectory(params: Parameters<INibiTaskService["getModelTrajectory"]>[0]) {
    // Nibi Agent 把 taskId 当作 sessionId 落盘 model-io（见本文件其它 sessionId: params.taskId 用法），
    // 这里按 sessionId 还原该 task 的模型调用轨迹，供 UI 侧边栏可视化。
    const trajectory = await readModelTrajectory(params.taskId, params.limit);
    deps.logger.info(
      `[NibiTaskService] getModelTrajectory taskId=${params.taskId} records=${trajectory.records.length} files=${trajectory.sourceFiles.length} truncated=${trajectory.truncated}`,
    );
    return trajectory;
  }

  async function getTaskTokenUsage(
    params: Parameters<INibiTaskService["getTaskTokenUsage"]>[0],
  ): Promise<NibiTaskTokenUsageResult> {
    // 摘要面板需要展示 task 的累计模型消耗，不能复用 usage_update 的 context window。
    // 这里通过 NIBI Protocol 读 agent SQLite 的 model_usage 聚合，保持桌面和远控同一事实源。
    return deps.nibiAgentService.getTaskTokenUsage({
      workspacePath: params.workspacePath,
      workspaceIdentity: params.workspaceIdentity,
      sessionId: params.taskId,
    });
  }

  async function getTaskSessionFilePath(
    params: Parameters<INibiTaskService["getTaskSessionFilePath"]>[0],
  ) {
    return {
      path: `${params.workspacePath}/${params.taskId}.nibi-session`,
      exists: false,
    };
  }

  async function restartWorkspaceProcess(
    params: Parameters<INibiTaskService["restartWorkspaceProcess"]>[0],
  ): Promise<void> {
    await deps.nibiAgentService.disposeWorkspace(normalizeWorkspaceParams(params));
  }

  async function renameTask(
    params: Parameters<INibiTaskService["renameTask"]>[0],
  ): Promise<NibiTaskMeta> {
    const meta = await deps.taskIndexSyncer.mutateSessionFacts(
      { ...params, sessionId: params.taskId },
      { type: "rename", title: params.title },
    );
    if (!meta) throw new Error("task.not-found");
    return meta;
  }

  async function setTaskPinned(
    params: Parameters<INibiTaskService["setTaskPinned"]>[0],
  ): Promise<NibiTaskMeta> {
    const meta = await deps.updateIndexedTaskState(params, {
      pinned: params.pinned,
    });
    deps.emitWorkspaceTaskListChanged(
      params,
      meta,
      params.pinned ? "task_pinned" : "task_unpinned",
    );
    return meta;
  }

  async function setTaskUnread(
    params: Parameters<INibiTaskService["setTaskUnread"]>[0],
  ): Promise<NibiTaskMeta> {
    if (!params.unread && typeof params.expectedUnreadAt === "number") {
      const result = await deps.taskIndexRepo.clearTaskUnreadIfMatches({
        taskId: params.taskId,
        workspacePath: params.workspacePath,
        workspaceIdentity: params.workspaceIdentity,
        expectedUnreadAt: params.expectedUnreadAt,
      });
      // Bug 原因：旧手机点击可能晚于新的终态未读到达。CAS 未命中时必须把当前 meta
      // 广播出去让 renderer 对账，不能先乐观清除后留下 renderer-only 已读状态。
      if (result.cleared) {
        deps.emitWorkspaceTaskListChanged(params, result.meta, "task_meta_changed");
      }
      return result.meta;
    }

    const unreadAt = params.unread ? Date.now() : undefined;
    const meta = await deps.updateIndexedTaskState(params, { unreadAt });
    // Bug 原因：repository 可能为避免同毫秒 CAS 版本碰撞而推进 unreadAt；
    // 必须把最终持久值广播给 renderer 对账，否则后续 snapshot 会继续暴露旧 marker。
    // unread 归属在 tasks-index、sessions-index 不携带，必须走 task_meta_changed 触发 membership 重拉。
    deps.emitWorkspaceTaskListChanged(params, meta, "task_meta_changed");
    return meta;
  }

  async function archiveTask(
    params: Parameters<INibiTaskService["archiveTask"]>[0],
  ): Promise<NibiTaskMeta> {
    const meta = await deps.updateIndexedTaskState(params, { archived: true });
    deps.emitWorkspaceTaskListChanged(params, meta, "task_archived");
    // 归档保留记录、释放运行资源：会话级 MCP（插件宿主）随 runtime 关闭回收，恢复归档会话时
    // 冷启动。归档此前只写 index 标记，内核不知情，会话继续 resident 并占着 4~6 个插件子进程
    // 直到 idle 之后才可能回收（2026-11-26 资源占用事故）。
    // closeSession 只作用于已存在的 client，不会为归档拉起 CLI；远端会话在本机没有 client，直接跳过。
    try {
      await deps.nibiAgentService.closeSession({
        sessionId: params.taskId,
        workspacePath: params.workspacePath,
        workspaceIdentity: params.workspaceIdentity,
      });
    } catch (error) {
      // 归档已落库：释放失败不回滚归档，idle 回收仍是兜底。
      deps.logger.warn(undefined, "归档后释放会话运行资源失败", {
        error: error instanceof Error ? error.message : String(error),
        taskId: params.taskId,
        workspaceIdentity: params.workspaceIdentity ?? null,
        workspaceKey: resolveWorkspaceKey(params),
      });
    }
    deps.clearTaskTransientCaches(params);
    return meta;
  }

  async function unarchiveTask(
    params: Parameters<INibiTaskService["unarchiveTask"]>[0],
  ): Promise<NibiTaskMeta> {
    const meta = await deps.updateIndexedTaskState(params, { archived: false });
    deps.emitWorkspaceTaskListChanged(params, meta, "task_unarchived");
    return meta;
  }

  return {
    listTasks,
    listPinnedTaskIds,
    listPinnedTasks,
    listDeletedTaskIds,
    listActiveTaskIds,
    listTaskList,
    listArchivedTasks,
    getTaskMeta,
    getTaskConfigOptions,
    getTaskModelSelection,
    setAssistantMessageFeedback,
    setMode,
    setConfigOption,
    setModel,
    setAutomationSessionConfig,
    getWorkspaceProviderConfigFile,
    getTaskNativeSessionLogFile,
    getModelTrajectory,
    getTaskTokenUsage,
    getTaskSessionFilePath,
    restartWorkspaceProcess,
    renameTask,
    setTaskPinned,
    setTaskUnread,
    archiveTask,
    unarchiveTask,
  };
}
