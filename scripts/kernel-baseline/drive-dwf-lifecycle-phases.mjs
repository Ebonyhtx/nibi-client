import { DatabaseSync } from "node:sqlite";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { join } from "node:path";
import { DRIVE_AMEND_HOLD_TEXT } from "./drive-provider-mock.mjs";

export async function runDwfLifecyclePhases({
  phases,
  workspace,
  home,
  dotDir,
  checks,
  send,
  ack,
  simpleCommand,
  waitFor,
  buildState,
  REQUESTS,
  releaseHold,
  releaseAmendHold,
}) {
  // DWF 引擎（路线 C）：起 sidecar、跑一个已保存工作流，断言 ACK 与 journal 行。
  // 用一个**新会话**：Node 的 startSavedWorkflowRun 只对空闲会话工作（GUI 同样只对空会话发它）。
  if (phases.includes("dwfEngine")) {
    mkdirSync(join(workspace, ".nibi", "workflows"), { recursive: true });
    writeFileSync(
      join(workspace, ".nibi", "workflows", "probe.dwf.ts"),
      [
        "/* nibi-workflow",
        "description: drive probe",
        "*/",
        'const worker = agent("worker", "You answer questions.");',
        'return await worker.ask("Say hi.");',
      ].join(String.fromCharCode(10)) + String.fromCharCode(10),
    );
    const created = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000a2",
        clientId: "drive",
        sessionId: null,
        type: "createSession",
        payload: { workspaceId: workspace },
        issuedAt: Date.now(),
      }),
      "createSession(dwf)",
    );
    const dwfSession = created.result?.sessionId;
    if (!dwfSession) throw new Error("createSession(dwf) returned no sessionId");
    await send("v4/conversation/subscribe", {
      topic: `conversation/${dwfSession}`,
      connectionId: "drive",
      visibility: "foreground",
      clientMode: "desktop-continuous",
    });
    const missing = await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000a1",
      "startSavedWorkflow",
      { name: "no_such_workflow" },
      dwfSession,
    );
    checks.dwfMissingStatus = missing.status;
    checks.dwfMissingCode = missing.reasonCode;
    const started = await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000a0",
      "startSavedWorkflow",
      { name: "probe" },
      dwfSession,
    );
    checks.dwfStartStatus = started.status;
    checks.dwfStartRunPrefix =
      typeof started.result?.runId === "string" ? started.result.runId.slice(0, 7) : null;
    checks.dwfStartToolCall =
      typeof started.result?.toolCallId === "string" && started.result.toolCallId.length > 0;
    if (started.status !== "accepted" || !started.result?.runId) {
      throw new Error(
        `startSavedWorkflow ${started.status}/${started.reasonCode}: ${started.message}`,
      );
    }
    const dbPath = join(home, dotDir, "cli", "db", "db.sqlite");
    const waitRow = async () => {
      for (let attempt = 0; attempt < 1200; attempt += 1) {
        if (!existsSync(dbPath)) {
          await new Promise((r) => setTimeout(r, 100));
          continue;
        }
        const db = new DatabaseSync(dbPath);
        const row = db
          .prepare("select status, parent_session_id from dwf_run where id = ?")
          .get(started.result.runId);
        db.close();
        if (row && row.status !== "pending" && row.status !== "running") return row;
        await new Promise((r) => setTimeout(r, 100));
      }
      return null;
    };
    const row = await waitRow();
    checks.dwfRunStatus = row?.status ?? null;
    checks.dwfRunParent = row?.parent_session_id === dwfSession;
    if (checks.dwfRunStatus !== "completed") {
      throw new Error(`dwf run settled as ${checks.dwfRunStatus}`);
    }
    const noticeTextOf = () => {
      if (!existsSync(dbPath)) return null;
      const db = new DatabaseSync(dbPath);
      const row = db
        .prepare(
          "select m.data as info, p.data as part from part p join message m on m.id = p.message_id where m.session_id = ? " +
            "and json_extract(m.data,'$.metadata.source') in ('task-notification','background_task') " +
            "order by p.rowid desc limit 1",
        )
        .get(dwfSession);
      db.close();
      if (!row) return null;
      const info = JSON.parse(row.info);
      return JSON.stringify({
        text: JSON.parse(row.part).text ?? null,
        originMeta: info.metadata?.originMeta ?? null,
      });
    };
    await waitFor(
      () => (noticeTextOf() ? true : undefined),
      "terminal notification text",
      30_000,
    ).catch(() => {});
    checks.dwfNoticeText = (() => {
      const raw = noticeTextOf();
      if (!raw) return "absent";
      const payload = JSON.parse(raw);
      const text = (payload.text ?? "")
        .replace(/<\/?system-reminder>\n?/g, "")
        .replace(/(dwfrun|launch|resume)-[0-9a-f-]+/g, "$1-X")
        .trim();
      const originMeta = {
        ...payload.originMeta,
        workId: "dwfrun-X",
        title:
          payload.originMeta?.title?.replace(/(dwfrun|launch|resume)-[0-9a-f-]+/g, "$1-X") ?? null,
      };
      if (originMeta?.workflowNotification?.durationMs !== undefined) {
        originMeta.workflowNotification.durationMs = "D";
      }
      const normalized = JSON.stringify({ text, originMeta });
      let hash = 0;
      for (const ch of normalized) hash = (hash * 31 + ch.codePointAt(0)) | 0;
      return `${normalized.length}/${hash >>> 0}`;
    })();
    console.log(
      `dwf engine: run=${started.result.runId} completed; missing=${checks.dwfMissingCode} notice=${checks.dwfNoticeText}`,
    );
  }

  // DWF 的取消与恢复：hold 住的 run → 在飞时 resume 被拒 → cancel → stopped → resume → 完成。
  if (phases.includes("dwfResume")) {
    mkdirSync(join(workspace, ".nibi", "workflows"), { recursive: true });
    writeFileSync(
      join(workspace, ".nibi", "workflows", "hold.dwf.ts"),
      [
        "/* nibi-workflow",
        "description: hold probe",
        "*/",
        'const worker = agent("worker", "You answer questions.");',
        'return await worker.ask("hold this turn");',
      ].join(String.fromCharCode(10)) + String.fromCharCode(10),
    );
    const created = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000b0",
        clientId: "drive",
        sessionId: null,
        type: "createSession",
        payload: { workspaceId: workspace },
        issuedAt: Date.now(),
      }),
      "createSession(dwfResume)",
    );
    const session = created.result?.sessionId;
    if (!session) throw new Error("createSession(dwfResume) returned no sessionId");
    const started = await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000b1",
      "startSavedWorkflow",
      { name: "hold" },
      session,
    );
    checks.dwfHoldStart = started.status;
    if (started.status !== "accepted" || !started.result?.runId) {
      throw new Error(`startSavedWorkflow(hold) ${started.status}/${started.reasonCode}`);
    }
    const runId = started.result.runId;
    const dbPath = join(home, dotDir, "cli", "db", "db.sqlite");
    const waitStatus = async (status) => {
      for (let attempt = 0; attempt < 1200; attempt += 1) {
        if (existsSync(dbPath)) {
          const db = new DatabaseSync(dbPath);
          const row = db.prepare("select status from dwf_run where id = ?").get(runId);
          db.close();
          if (row?.status === status) return true;
        }
        await new Promise((r) => setTimeout(r, 100));
      }
      return false;
    };
    if (!(await waitStatus("running"))) throw new Error("held run never reached running");
    const live = await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000b2",
      "resumeWorkflowRun",
      { workId: runId },
      session,
    );
    checks.dwfResumeLiveCode = live.reasonCode ?? null;
    const cancelled = await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000b3",
      "cancelBackgroundWork",
      { workId: runId },
      session,
    );
    checks.dwfCancelStatus = cancelled.status;
    if (!(await waitStatus("cancelled"))) throw new Error("held run never cancelled after cancel");
    const resumed = await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000b4",
      "resumeWorkflowRun",
      { workId: runId },
      session,
    );
    checks.dwfResumeStatus = resumed.status;
    checks.dwfResumeCode = resumed.reasonCode ?? null;
    releaseHold();
    const completed = await waitStatus("completed");
    checks.dwfResumedStatus = completed ? "completed" : "timeout";
    console.log(
      `dwf resume: live=${checks.dwfResumeLiveCode} cancel=${checks.dwfCancelStatus} resumed=${checks.dwfResumeStatus}/${checks.dwfResumedStatus}`,
    );
  }

  // DWF 的修订（amendWorkflowRunSettings）：在飞的 run 只改并发 → 就地生效（同一个 runId、
  // 不铸后继）；再改子代理模型 → 前驱 stopped/superseded、后继带 lineage 指针跑完。
  if (phases.includes("dwfAmend")) {
    mkdirSync(join(workspace, ".nibi", "workflows"), { recursive: true });
    writeFileSync(
      join(workspace, ".nibi", "workflows", "amend.dwf.ts"),
      [
        "/* nibi-workflow",
        "description: amend probe",
        "*/",
        'const worker = agent("worker", { system: "You answer questions.", model: "fake-model-b" });',
        `return await worker.ask("${DRIVE_AMEND_HOLD_TEXT}");`,
      ].join(String.fromCharCode(10)) + String.fromCharCode(10),
    );
    const created = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000c0",
        clientId: "drive",
        sessionId: null,
        type: "createSession",
        payload: { workspaceId: workspace },
        issuedAt: Date.now(),
      }),
      "createSession(dwfAmend)",
    );
    const session = created.result?.sessionId;
    if (!session) throw new Error("createSession(dwfAmend) returned no sessionId");
    await send("v4/conversation/subscribe", {
      topic: `conversation/${session}`,
      connectionId: "drive",
      visibility: "foreground",
      clientMode: "desktop-continuous",
    });
    const started = await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000c1",
      "startSavedWorkflow",
      { name: "amend" },
      session,
    );
    checks.dwfAmendStart = started.status;
    if (started.status !== "accepted" || !started.result?.runId) {
      throw new Error(`startSavedWorkflow(amend) ${started.status}/${started.reasonCode}`);
    }
    const runId = started.result.runId;
    const dbPath = join(home, dotDir, "cli", "db", "db.sqlite");
    const rowOf = (id) => {
      if (!existsSync(dbPath)) return undefined;
      const db = new DatabaseSync(dbPath);
      const row = db
        .prepare(
          "select status, caps_max_concurrency, resumed_from, failure_json from dwf_run where id = ?",
        )
        .get(id);
      db.close();
      return row;
    };
    const waitRow = async (id, predicate) => {
      for (let attempt = 0; attempt < 1200; attempt += 1) {
        const row = rowOf(id);
        if (row !== undefined && predicate(row)) return row;
        await new Promise((r) => setTimeout(r, 100));
      }
      return undefined;
    };

    if (!(await waitRow(runId, (row) => row.status === "running"))) {
      throw new Error("amended run never reached running");
    }
    const launchedOf = (id) => {
      const db = new DatabaseSync(dbPath);
      const launched = db
        .prepare(
          "select payload_json from dwf_event where run_id = ? and type = 'run-launched' order by sequence limit 1",
        )
        .get(id);
      db.close();
      return JSON.parse(launched?.payload_json ?? "{}");
    };
    const waitActorRequest = async () => {
      for (let attempt = 0; attempt < 300; attempt += 1) {
        if (REQUESTS.some((request) => request.model === "fake-model-b")) return true;
        await new Promise((r) => setTimeout(r, 100));
      }
      return false;
    };
    checks.dwfBindingsLaunch = JSON.stringify(launchedOf(runId).modelBindings ?? null);
    checks.dwfBindingsActorModel = await waitActorRequest();
    const retuned = await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000c2",
      "amendWorkflowRunSettings",
      { workId: runId, maxConcurrency: 2 },
      session,
    );
    checks.dwfAmendRetuneStatus = retuned.status;
    checks.dwfAmendRetuneSameRun =
      retuned.result?.runId === runId && retuned.result?.supersededRunId === undefined;
    checks.dwfAmendRetuneCaps = rowOf(runId)?.caps_max_concurrency ?? null;

    const amended = await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000c3",
      "amendWorkflowRunSettings",
      { workId: runId, subagentModel: "drive-fake/fake-model-b$enabled" },
      session,
    );
    checks.dwfAmendStatus = amended.status;
    const nextRun = amended.result?.runId;
    checks.dwfAmendChangedRun = typeof nextRun === "string" && nextRun !== runId;
    checks.dwfAmendSuperseded = amended.result?.supersededRunId === runId;
    if (amended.status !== "accepted" || !nextRun) {
      throw new Error(
        `amendWorkflowRunSettings ${amended.status}/${amended.reasonCode}: ${amended.message}`,
      );
    }
    const oldRow = await waitRow(
      runId,
      (row) => row.status === "cancelled" || row.status === "failed",
    );
    checks.dwfAmendOldStop = oldRow
      ? `${oldRow.status}/${JSON.parse(oldRow.failure_json ?? "{}").stopReason ?? "?"}`
      : null;
    const newRow = await waitRow(nextRun, () => true);
    checks.dwfAmendLineage = newRow?.resumed_from === runId;
    {
      const db = new DatabaseSync(dbPath);
      const launched = db
        .prepare(
          "select payload_json from dwf_event where run_id = ? and type = 'run-launched' order by sequence limit 1",
        )
        .get(nextRun);
      db.close();
      const payload = JSON.parse(launched?.payload_json ?? "{}");
      checks.dwfAmendStoredModel = payload.subagentModel ?? null;
      checks.dwfBindingsAmend = JSON.stringify(payload.modelBindings ?? null);
    }

    releaseAmendHold();
    const done = await waitRow(nextRun, (row) => row.status === "completed");
    checks.dwfAmendCompleted = done ? "completed" : "timeout";
    checks.dwfAmendActorModel = REQUESTS.some((request) => request.model === "fake-model-b");
    {
      const db = new DatabaseSync(dbPath);
      const rows = db
        .prepare(
          "select message_boundary from dwf_node where run_id = ? and kind = 'ask' and status = 'completed'",
        )
        .all(nextRun);
      db.close();
      checks.dwfImportBoundary = JSON.stringify(
        rows.map((row) => ({
          hasBoundary: typeof row.message_boundary === "number" && row.message_boundary > 0,
        })),
      );
    }
    console.log(
      `dwf amend: retune=${checks.dwfAmendRetuneStatus}/${checks.dwfAmendRetuneCaps} ` +
        `amend=${checks.dwfAmendStatus} old=${checks.dwfAmendOldStop} ` +
        `lineage=${checks.dwfAmendLineage} next=${checks.dwfAmendCompleted} ` +
        `model=${checks.dwfAmendStoredModel}`,
    );

    const launchRows = () => {
      const db = new DatabaseSync(dbPath);
      const rows = db
        .prepare(
          "select id, data from message where session_id = ? and json_extract(data,'$.source')='workflow_launch' order by time_created, id",
        )
        .all(session);
      const parts = db
        .prepare(
          "select message_id, data from part where message_id in (select id from message where session_id = ?) and json_extract(data,'$.type')='text'",
        )
        .all(session);
      db.close();
      const textOf = new Map(
        parts.map((part) => [part.message_id, JSON.parse(part.data).text ?? null]),
      );
      return rows.map((row) => {
        const info = JSON.parse(row.data);
        return { info, text: textOf.get(row.id) ?? null };
      });
    };
    const waitLaunch = async (count) => {
      for (let attempt = 0; attempt < 600; attempt += 1) {
        const rows = launchRows();
        if (rows.length >= count) return rows;
        await new Promise((r) => setTimeout(r, 100));
      }
      return launchRows();
    };
    const DEFAULT_D = Math.max(4, Math.min(16, availableParallelism() - 2));
    const turns = await waitLaunch(3);
    checks.dwfSettingsTurnCount = turns.length;
    const [launchTurn, retuneTurn, successorTurn] = turns;
    const launchText = launchTurn?.text ?? "";
    checks.dwfLaunchTurnText =
      launchText.startsWith(
        'Started the saved workflow "amend" (project) from the workflows hub as run ',
      ) &&
      launchText.endsWith(
        "Progress and results arrive as background notifications; do not start it again.",
      )
        ? "ok"
        : launchText.slice(0, 140) || null;
    const launchMeta = launchTurn?.info?.metadata?.workflowLaunch;
    checks.dwfLaunchTurnMeta =
      launchMeta?.name === "amend" &&
      launchMeta?.scope === "project" &&
      launchMeta?.runId === runId &&
      String(launchMeta?.toolCallId ?? "").startsWith("launch-") &&
      launchMeta?.path === join(workspace, ".nibi", "workflows", "amend.dwf.ts") &&
      typeof launchMeta?.script === "string"
        ? "ok"
        : JSON.stringify(launchMeta ?? null)?.slice(0, 140);
    const retuneText = retuneTurn?.text ?? "";
    checks.dwfSettingsTurnRetuneInPlace =
      retuneText.includes("at most 2 of its subagents run at once") &&
      retuneText.includes("nothing was stopped and no new run was started")
        ? "ok"
        : retuneText.slice(0, 140) || null;
    const retuneAmend = retuneTurn?.info?.metadata?.workflowLaunch?.amend;
    checks.dwfSettingsTurnRetuneMeta = retuneAmend
      ? `${retuneAmend.maxConcurrency?.to ?? "?"}|${retuneAmend.predecessorRunId ?? "-"}|${
          retuneAmend.ceiling === DEFAULT_D ? "D" : String(retuneAmend.ceiling ?? "?")
        }`
      : null;
    const successorText = successorTurn?.text ?? "";
    checks.dwfSettingsTurnName =
      retuneText.includes('("amend")') && successorText.includes('("amend")') ? "ok" : "missing";
    checks.dwfSettingsTurnAmendModel = successorText.includes(
      "its subagents now run on drive-fake/fake-model-b$enabled",
    )
      ? "ok"
      : successorText.slice(0, 140) || null;
    checks.dwfSettingsTurnAmendSupersedes = successorText.includes("supersedes run")
      ? "ok"
      : "missing";
    const successorAmend = successorTurn?.info?.metadata?.workflowLaunch?.amend;
    checks.dwfSettingsTurnAmendMeta = successorAmend
      ? `${successorAmend.predecessorRunId === runId ? "pred" : "?"}|${
          successorAmend.subagentModel?.to ?? "?"
        }|${successorAmend.ceiling === DEFAULT_D ? "D" : String(successorAmend.ceiling ?? "?")}|${
          successorAmend.maxConcurrency === undefined ? "nobound" : "bound"
        }`
      : null;
    checks.dwfSettingsTurnSource = turns.every(
      (turn) =>
        turn.info.source === "workflow_launch" &&
        turn.info.semantics?.source === "workflow_launch" &&
        turn.info.semantics?.origin === "real_user" &&
        typeof turn.info.metadata?.workflowLaunch?.runId === "string" &&
        typeof turn.info.metadata?.workflowLaunch?.toolCallId === "string",
    )
      ? "ok"
      : "shape";
    console.log(
      `dwf settings turn: count=${checks.dwfSettingsTurnCount} launch=${checks.dwfLaunchTurnText}/${checks.dwfLaunchTurnMeta} ` +
        `retune=${checks.dwfSettingsTurnRetuneInPlace}/${checks.dwfSettingsTurnRetuneMeta} ` +
        `next=${checks.dwfSettingsTurnAmendModel}/${checks.dwfSettingsTurnAmendMeta}`,
    );

    const dwfTopic = `conversation/${session}`;
    const controlRowsOf = () =>
      [...buildState(dwfTopic).rows].filter((row) => row.executionKind === "controlOnly");
    await waitFor(
      () => (controlRowsOf().length >= 3 ? true : undefined),
      "controlOnly projection rows",
      30_000,
    ).catch(() => {});
    const controlRows = controlRowsOf();
    checks.dwfControlRows = controlRows.length;
    checks.dwfControlRowShape = controlRows.every(
      (row) =>
        row.origin === "workflowLaunch" &&
        typeof row.workflowLaunch?.runId === "string" &&
        (row.kind === "turnHeader"
          ? row.state === "completedSuccess" && row.activeMs === undefined
          : row.kind === "userInput"),
    )
      ? "ok"
      : JSON.stringify(
          controlRows.map((row) => [row.kind, row.origin, row.state, row.activeMs]),
        ).slice(0, 140);
    console.log(
      `dwf control rows: count=${checks.dwfControlRows} shape=${checks.dwfControlRowShape}`,
    );
  }
}
