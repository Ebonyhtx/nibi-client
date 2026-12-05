import type {
  BotActor,
  BotConfig,
  BotContextState,
  BotDraftOptions,
  BotOutboundMessage,
  BotWorkspaceRef,
  Locale,
  ModelSelection,
  NibiConfigOption,
} from "@nibi/shared";
import type { ModelSelectionView } from "#src/model-provider/providerFacadeServices.js";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import { BOT_MENU_COMMAND_ORDER } from "../commandOrder.js";
import type { BotMessageId } from "../messages.js";
import {
  formatStatusTaskLine,
  formatTaskRunningDuration,
  readLatestTaskProgress,
  readTaskWorkedDurationMs,
  taskStatus,
} from "../statusFormatting.js";
import { getWorkspaceLabel } from "../workspaceHelpers.js";
import {
  createOutbound,
  formatBotModelSelectionValue,
  helpMessageByCommand,
  msg,
} from "./helpers.js";
import type { BotsRuntimeState } from "./types.js";

export interface StatusAndHelpFormattingOps {
  buildStatusText(context: BotContextState, locale: Locale | undefined): Promise<string>;
  createStatusReply(
    actor: BotActor,
    context: BotContextState,
    locale: Locale | undefined,
  ): Promise<BotOutboundMessage[]>;
  buildHelpText(
    locale: Locale | undefined,
    bot: Pick<BotConfig, "allowedCommands">,
    groupRole?: "owner" | "member",
  ): string;
}

export function createStatusAndHelpFormattingOps(
  state: BotsRuntimeState,
  deps: {
    listWorkspaceRefs: () => Promise<BotWorkspaceRef[]>;
    isRemoteWorkspaceConnected: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<boolean>;
    formatStatusModelLabel: (
      model: string | undefined,
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<string>;
    resolveNibiTaskServiceForContext: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<INibiTaskService>;
    listActiveTaskConfigOptions: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
      taskId: string,
    ) => Promise<NibiConfigOption[]>;
    ensureDraftOptions: (context: BotContextState) => Promise<BotDraftOptions>;
    readModelSelectionView: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
      selection?: ModelSelection,
    ) => Promise<ModelSelectionView | null>;
    readConfigSelectCurrentValue: (
      options: readonly NibiConfigOption[],
      configId: "model" | "mode" | "thoughtLevel",
    ) => string | undefined;
  },
): StatusAndHelpFormattingOps {
  function formatStatusLine(
    locale: Locale | undefined,
    labelId: BotMessageId,
    value: string,
  ): string {
    // Bugfix: /status 文案由服务层拼接，标签和值都要跟随 bot 当前 locale。
    return `${msg(locale, labelId)}: ${value}`;
  }

  function formatStatusStateValue(locale: Locale | undefined, statusState: string): string {
    if (locale === "en-US") return statusState;
    switch (statusState) {
      case "draft":
        return msg(locale, "statusDraft");
      case "remote disconnected":
        return msg(locale, "statusRemoteDisconnected");
      case "running":
        return msg(locale, "streamingStatusRunning");
      case "completed":
        return msg(locale, "streamingStatusCompleted");
      case "error":
      case "failed":
        return msg(locale, "streamingStatusFailed");
      case "cancelled":
        return msg(locale, "statusCancelled");
      case "stopped":
        return msg(locale, "statusStopped");
      default:
        return statusState;
    }
  }

  async function buildStatusText(
    context: BotContextState,
    locale: Locale | undefined,
  ): Promise<string> {
    const workspace = (await deps.listWorkspaceRefs()).find(
      (item) => item.id === context.workspaceId,
    );
    if (!(await deps.isRemoteWorkspaceConnected(context))) {
      const draftOptions = context.draftOptions;
      return [
        formatStatusLine(locale, "statusWorkspace", workspace?.label ?? context.workspacePath),
        formatStatusLine(
          locale,
          "statusModel",
          await deps.formatStatusModelLabel(
            formatBotModelSelectionValue(draftOptions?.modelSelection),
            context,
          ),
        ),
        "------",
        formatStatusLine(locale, "statusTask", context.activeTaskId ?? msg(locale, "statusDraft")),
        formatStatusLine(
          locale,
          "statusState",
          formatStatusStateValue(locale, "remote disconnected"),
        ),
        msg(locale, "remoteDisconnectedStatus", { workspacePath: context.workspacePath }),
      ].join("\n");
    }
    const nibiTaskService = await deps.resolveNibiTaskServiceForContext(context);
    const tasks = await nibiTaskService.listTasks({
      workspacePath: context.workspacePath,
      workspaceIdentity: context.workspaceIdentity,
    });
    const activeTask = context.activeTaskId
      ? tasks.find((task) => task.taskId === context.activeTaskId)
      : null;
    const activeTaskSnapshot = context.activeTaskId
      ? await nibiTaskService
          .getTaskSnapshot({
            taskId: context.activeTaskId,
            workspacePath: context.workspacePath,
            workspaceIdentity: context.workspaceIdentity,
          })
          .catch(() => null)
      : null;
    // Bugfix: activeTaskId 来自 bot context，不应依赖 listTasks 必然返回同一条任务。
    // 某些筛选/索引时序下 listTasks 找不到 active task，之前会跳过 snapshot，导致 Progress 永远缺失。
    const statusTask = activeTask ?? activeTaskSnapshot?.meta ?? null;
    // Bugfix: 任务结束后 /status 只保留最终状态，避免把最后一次工具/思考进度误看成仍在执行。
    const latestProgress =
      context.activeTaskId && (!statusTask || taskStatus(statusTask) === "running")
        ? (state.liveStatusProgressByTaskId.get(context.activeTaskId)?.text ??
          readLatestTaskProgress(activeTaskSnapshot))
        : null;
    const workedDurationMs = statusTask
      ? readTaskWorkedDurationMs(activeTaskSnapshot, statusTask)
      : null;
    const activeTaskConfigOptions = context.activeTaskId
      ? await deps.listActiveTaskConfigOptions(context, context.activeTaskId)
      : [];
    const isDraftStatus = context.mode === "draft" || !context.activeTaskId;
    const draftOptions =
      !statusTask && isDraftStatus ? await deps.ensureDraftOptions(context) : null;
    // Bot Draft 属于 Select：未显式固定模型时只展示目标 Host 当前首选，不把默认值写回配置。
    const draftView = draftOptions
      ? await deps.readModelSelectionView(context, draftOptions.modelSelection)
      : null;
    const draftEffectiveSelection = draftOptions?.modelSelection
      ? draftView?.effectiveSelection
      : draftView?.preferredSelection;
    const statusModel =
      deps.readConfigSelectCurrentValue(activeTaskConfigOptions, "model") ??
      statusTask?.model ??
      formatBotModelSelectionValue(draftEffectiveSelection ?? undefined) ??
      "-";
    const statusModelLabel = await deps.formatStatusModelLabel(statusModel, context);
    return (
      [
        formatStatusLine(locale, "statusWorkspace", workspace?.label ?? context.workspacePath),
        // Bugfix: active task 显示真实 task 状态；草稿态显示 draftOptions。
        // /new 后草稿继承自当前 task，继续显示 "-" 会让用户误以为继承失败。
        formatStatusLine(locale, "statusModel", statusModelLabel),
        "------",
        statusTask
          ? formatStatusTaskLine(statusTask, msg(locale, "statusTask"))
          : formatStatusLine(locale, "statusTask", msg(locale, "statusDraft")),
        formatStatusLine(
          locale,
          "statusState",
          formatStatusStateValue(locale, statusTask ? taskStatus(statusTask) : "draft"),
        ),
        workedDurationMs !== null
          ? formatStatusLine(locale, "statusWorked", formatTaskRunningDuration(workedDurationMs))
          : null,
        latestProgress ? formatStatusLine(locale, "statusProgress", latestProgress) : null,
      ].filter(Boolean) as string[]
    ).join("\n");
  }

  async function createStatusReply(
    actor: BotActor,
    context: BotContextState,
    locale: Locale | undefined,
  ): Promise<BotOutboundMessage[]> {
    return [
      createOutbound(
        actor,
        context.group
          ? (await buildStatusText(context, locale))
              .split(context.workspacePath)
              .join(getWorkspaceLabel(context.workspacePath))
          : await buildStatusText(context, locale),
        undefined,
        { locale },
      ),
    ];
  }

  function buildHelpText(
    locale: Locale | undefined,
    bot: Pick<BotConfig, "allowedCommands">,
    groupRole?: "owner" | "member",
  ): string {
    const lines = [msg(locale, "helpTitle")];
    if (groupRole) {
      lines.push(
        locale === "en-US"
          ? "Mention this bot to submit a request. /answer answers your active question."
          : "@当前机器人提交需求；/answer 回答自己发起请求中的问题。",
      );
      if (groupRole === "owner") {
        lines.push("/enable · /disable · /task · /stop · /approve · /deny · /reconnect");
        if (bot.allowedCommands.workspace !== false) lines.push("/history on|off");
      }
    }
    for (const command of BOT_MENU_COMMAND_ORDER) {
      if (
        groupRole &&
        (command === "bind" ||
          command === "reply" ||
          (groupRole === "member" && command !== "help" && command !== "status"))
      ) {
        continue;
      }
      if (command === "help" || command === "bind") {
        lines.push(msg(locale, helpMessageByCommand[command]));
        continue;
      }
      if (bot.allowedCommands[command] === false) continue;
      lines.push(msg(locale, helpMessageByCommand[command]));
    }
    return lines.join("\n");
  }

  return {
    buildStatusText,
    createStatusReply,
    buildHelpText,
  };
}
