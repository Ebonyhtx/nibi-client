import { DatabaseSync } from "node:sqlite";
import { existsSync } from "node:fs";
import { join } from "node:path";
import {
  DRIVE_PERMISSION_TEXT,
  DRIVE_PLAN_TEXT,
  DRIVE_QUESTION_ANSWER,
  DRIVE_QUESTION_TEXT,
} from "./drive-provider-mock.mjs";

export async function runInteractionPhases({
  phases,
  workspace,
  journalDbPath,
  checks,
  send,
  ack,
  waitFor,
  buildState,
  TOOL_RESULTS,
}) {
  // 非 yolo 的权限交互（P0-1 收尾）：默认模式下 Write 先落 v4 `pendingInteractions`（kind=permission），
  // 驱动用前向 `resolveInteraction`（allowOnce）收口，工具再执行、tool_result 回灌。与 M4 真机门禁
  // `conversation-session-v4-permission` 走同一条协议路径；这里做双内核对拍。
  if (phases.includes("permission")) {
    const permissionOutput = join(workspace, "permission-probe.txt");
    const created = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000b0",
        clientId: "drive",
        sessionId: null,
        type: "createSession",
        payload: {
          workspaceId: workspace,
          // 默认模式（非 yolo）：Write 需要用户批准。
          config: { mode: "default" },
          firstInput: { text: "permission probe seed" },
        },
        issuedAt: Date.now(),
      }),
      "createSession(permission)",
    );
    const permissionSession = created.result?.sessionId;
    if (!permissionSession) throw new Error("createSession(permission) returned no sessionId");
    const topic = `conversation/${permissionSession}`;
    await send("v4/conversation/subscribe", {
      topic,
      connectionId: "drive",
      visibility: "foreground",
      clientMode: "desktop-continuous",
    });
    const turn = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000b1",
        clientId: "drive",
        sessionId: permissionSession,
        type: "sendText",
        payload: { text: DRIVE_PERMISSION_TEXT },
        issuedAt: Date.now(),
      }),
      "sendText(permission)",
    );
    if (turn.status !== "accepted") {
      throw new Error(`sendText(permission) ${turn.status}/${turn.reasonCode}`);
    }
    const prompt = await waitFor(
      () =>
        buildState(topic).pendingInteractions.find(
          (pending) => pending.payload?.kind === "permission",
        ),
      "permission interaction",
      60_000,
    );
    checks.permissionPromptKind = prompt.payload.kind;
    checks.permissionPromptTool = prompt.payload.toolName;
    checks.permissionAnchorRow = Boolean(prompt.anchorRowId);
    checks.permissionFreeText = prompt.payload.freeText === true;
    const optionIds = (prompt.payload.options ?? []).map((option) => option.optionId);
    if (!optionIds.includes("allowOnce")) {
      throw new Error(`permission options lack allowOnce: ${JSON.stringify(optionIds)}`);
    }
    const resolved = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000b2",
        clientId: "drive",
        sessionId: permissionSession,
        type: "resolveInteraction",
        payload: {
          interactionId: prompt.interactionId,
          answer: { optionId: "allowOnce" },
        },
        issuedAt: Date.now(),
      }),
      "resolveInteraction",
    );
    checks.permissionResolveStatus = resolved.status;
    await waitFor(
      () => (existsSync(permissionOutput) ? true : undefined),
      "permission tool writes the file",
      60_000,
    );
    checks.permissionToolExecuted = true;
    console.log(
      `permission: kind=${checks.permissionPromptKind} tool=${checks.permissionPromptTool} resolve=${checks.permissionResolveStatus} wrote=${checks.permissionToolExecuted}`,
    );
    if (checks.permissionResolveStatus !== "accepted") {
      throw new Error(`resolveInteraction ${checks.permissionResolveStatus}`);
    }
  }

  // 提问交互（v4 userInput）：AskUserQuestion 的等待态必须以结构化 questions 出现在
  // pendingInteractions；驱动按 Host 的 `{action:"accept", content:{answers}}` 作答，工具拿到答案。
  if (phases.includes("question")) {
    const created = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000c0",
        clientId: "drive",
        sessionId: null,
        type: "createSession",
        payload: {
          workspaceId: workspace,
          config: { mode: "default" },
          firstInput: { text: "question probe seed" },
        },
        issuedAt: Date.now(),
      }),
      "createSession(question)",
    );
    const questionSession = created.result?.sessionId;
    if (!questionSession) throw new Error("createSession(question) returned no sessionId");
    const topic = `conversation/${questionSession}`;
    await send("v4/conversation/subscribe", {
      topic,
      connectionId: "drive",
      visibility: "foreground",
      clientMode: "desktop-continuous",
    });
    const turn = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000c1",
        clientId: "drive",
        sessionId: questionSession,
        type: "sendText",
        payload: { text: DRIVE_QUESTION_TEXT },
        issuedAt: Date.now(),
      }),
      "sendText(question)",
    );
    if (turn.status !== "accepted") {
      throw new Error(`sendText(question) ${turn.status}/${turn.reasonCode}`);
    }
    const prompt = await waitFor(
      () =>
        buildState(topic).pendingInteractions.find(
          (pending) => pending.payload?.kind === "userInput",
        ),
      "question interaction",
      60_000,
    );
    checks.questionPromptKind = prompt.payload.kind;
    checks.questionPromptTool = prompt.payload.toolName ?? null;
    checks.questionSchemaTool = prompt.payload.schema?.toolName ?? null;
    checks.questionCount = (prompt.payload.questions ?? []).length;
    checks.questionOptionLabels = (prompt.payload.questions?.[0]?.options ?? [])
      .map((option) => option.label)
      .join(",");
    const questionText = prompt.payload.questions?.[0]?.question;
    if (!questionText) throw new Error("question interaction carries no question text");
    const seen = TOOL_RESULTS.length;
    const resolved = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000c2",
        clientId: "drive",
        sessionId: questionSession,
        type: "resolveInteraction",
        payload: {
          interactionId: prompt.interactionId,
          answer: {
            action: "accept",
            content: { answers: { [questionText]: DRIVE_QUESTION_ANSWER } },
          },
        },
        issuedAt: Date.now(),
      }),
      "resolveInteraction(question)",
    );
    checks.questionResolveStatus = resolved.status;
    await waitFor(
      () =>
        TOOL_RESULTS.slice(seen).some((text) => text.includes(DRIVE_QUESTION_ANSWER))
          ? true
          : undefined,
      "question answer reaches the tool result",
      60_000,
    );
    checks.questionAnswered = true;
    console.log(
      `question: kind=${checks.questionPromptKind} tool=${checks.questionPromptTool} labels=${checks.questionOptionLabels} resolve=${checks.questionResolveStatus} answered=${checks.questionAnswered}`,
    );
    if (checks.questionResolveStatus !== "accepted") {
      throw new Error(`resolveInteraction(question) ${checks.questionResolveStatus}`);
    }
  }

  // 计划审批（v4 plan_approval）：plan 模式下 ExitPlanMode 的等待态进 pendingInteractions，
  // Host 用 `{action:"accept", content:{answer:"approve"}}` 批准，工具返回批准文案、plan 关掉。
  if (phases.includes("planApproval")) {
    const created = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000d0",
        clientId: "drive",
        sessionId: null,
        type: "createSession",
        payload: {
          workspaceId: workspace,
          config: { mode: "plan" },
          firstInput: { text: "plan probe seed" },
        },
        issuedAt: Date.now(),
      }),
      "createSession(plan)",
    );
    const planSession = created.result?.sessionId;
    if (!planSession) throw new Error("createSession(plan) returned no sessionId");
    const topic = `conversation/${planSession}`;
    await send("v4/conversation/subscribe", {
      topic,
      connectionId: "drive",
      visibility: "foreground",
      clientMode: "desktop-continuous",
    });
    const turn = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000d1",
        clientId: "drive",
        sessionId: planSession,
        type: "sendText",
        payload: { text: DRIVE_PLAN_TEXT },
        issuedAt: Date.now(),
      }),
      "sendText(plan)",
    );
    if (turn.status !== "accepted") {
      throw new Error(`sendText(plan) ${turn.status}/${turn.reasonCode}`);
    }
    const prompt = await waitFor(
      () =>
        buildState(topic).pendingInteractions.find(
          (pending) => pending.payload?.schema?.interaction === "plan_approval",
        ),
      "plan approval interaction",
      60_000,
    );
    checks.planPromptKind = prompt.payload.kind;
    checks.planPromptTool = prompt.payload.toolName ?? null;
    checks.planSchemaInteraction = prompt.payload.schema?.interaction ?? null;
    checks.planHeader = prompt.payload.questions?.[0]?.header ?? null;
    checks.planOptionValue = prompt.payload.questions?.[0]?.options?.[0]?.value ?? null;
    const seen = TOOL_RESULTS.length;
    const resolved = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000d2",
        clientId: "drive",
        sessionId: planSession,
        type: "resolveInteraction",
        payload: {
          interactionId: prompt.interactionId,
          answer: { action: "accept", content: { answer: "approve" } },
        },
        issuedAt: Date.now(),
      }),
      "resolveInteraction(plan)",
    );
    checks.planResolveStatus = resolved.status;
    await waitFor(
      () => (TOOL_RESULTS.slice(seen).some((text) => /approved/iu.test(text)) ? true : undefined),
      "plan approval reaches the tool result",
      60_000,
    );
    checks.planApproved = true;
    console.log(
      `plan approval: kind=${checks.planPromptKind} tool=${checks.planPromptTool} schema=${checks.planSchemaInteraction} header=${checks.planHeader} resolve=${checks.planResolveStatus} approved=${checks.planApproved}`,
    );
    if (checks.planResolveStatus !== "accepted") {
      throw new Error(`resolveInteraction(plan) ${checks.planResolveStatus}`);
    }
  }

  // 群协作会话（createSession.permissionScope: "session"）：双内核的会话行 permission 与
  // "改模式只写会话行、不动工作区缺省"逐字段一致（P0-3 的剩余验收）。
  if (phases.includes("permissionScope")) {
    const readProjectMode = () => {
      const db = new DatabaseSync(journalDbPath);
      try {
        const row = db
          .prepare(
            "select value from local_setting where scope = 'project' and namespace = 'permission' and key = 'mode'",
          )
          .get();
        return row?.value ?? null;
      } finally {
        db.close();
      }
    };
    const readPermission = (id) => {
      const db = new DatabaseSync(journalDbPath);
      try {
        const row = db.prepare("select permission from session where id = ?").get(id);
        if (!row?.permission) return null;
        return JSON.parse(row.permission);
      } finally {
        db.close();
      }
    };
    const beforeProjectMode = readProjectMode();
    const created = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000e0",
        clientId: "drive",
        sessionId: null,
        type: "createSession",
        payload: {
          workspaceId: workspace,
          permissionScope: "session",
          config: { mode: "default" },
        },
        issuedAt: Date.now(),
      }),
      "createSession(permissionScope)",
    );
    const scopedSession = created.result?.sessionId;
    if (!scopedSession) throw new Error("createSession(permissionScope) returned no sessionId");
    const topic = `conversation/${scopedSession}`;
    await send("v4/conversation/subscribe", {
      topic,
      connectionId: "drive",
      visibility: "foreground",
      clientMode: "desktop-continuous",
    });
    const permission = await waitFor(
      () => readPermission(scopedSession) ?? undefined,
      "scoped session permission row",
      30_000,
    );
    checks.permissionScopeRow = `${permission.version}:${permission.scope}:${permission.mode}`;
    // 订阅的 snapshot 到了才有 revision/logEpoch；CAS 的 epoch 必须是字符串。
    await waitFor(
      () => (buildState(topic).logEpoch ? true : undefined),
      "scoped session state",
      30_000,
    );
    // 改模式：CAS 带这个会话的 revision/epoch；stale 重试。
    let switched;
    for (let attempt = 0; attempt < 6; attempt += 1) {
      const state = buildState(topic);
      if (state.logEpoch === null) {
        await new Promise((resolve) => setTimeout(resolve, 200));
        continue;
      }
      switched = ack(
        await send("v4/command", {
          commandId: `0197d3f0-0000-7000-8000-0000000000e${attempt + 1}`,
          clientId: "drive",
          sessionId: scopedSession,
          baseRevision: state.revision,
          baseLogEpoch: state.logEpoch,
          type: "switchCollaborationMode",
          payload: { mode: "edit" },
          issuedAt: Date.now(),
        }),
        "switchCollaborationMode(permissionScope)",
      );
      if (switched.status !== "stale" && switched.status !== "duplicate") break;
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
    checks.permissionScopeSwitchStatus = switched?.status ?? null;
    const persisted = await waitFor(
      () => {
        const row = readPermission(scopedSession);
        return row?.mode === "edit" ? row : undefined;
      },
      "scoped mode persisted",
      30_000,
    );
    checks.permissionScopedMode = persisted.mode;
    checks.permissionScopedProjectModeUnchanged = readProjectMode() === beforeProjectMode;
    console.log(
      `permissionScope: row=${checks.permissionScopeRow} switch=${checks.permissionScopeSwitchStatus} mode=${checks.permissionScopedMode} project-untouched=${checks.permissionScopedProjectModeUnchanged}`,
    );
  }
}
