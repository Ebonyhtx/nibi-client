import { DatabaseSync } from "node:sqlite";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { DRIVE_ESCALATE_TEXT } from "./drive-provider-mock.mjs";

export async function runDwfEscalateAndHolePhases({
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
  TOOL_RESULTS,
  providerState,
}) {
  // DWF 的升级问答：actor 停在 escalate 上等父会话作答；答案原样回到 actor 的轮次，run 跑完。
  if (phases.includes("dwfEscalate")) {
    mkdirSync(join(workspace, ".nibi", "workflows"), { recursive: true });
    writeFileSync(
      join(workspace, ".nibi", "workflows", "escalate.dwf.ts"),
      [
        "/* nibi-workflow",
        "description: escalate probe",
        "*/",
        'const worker = agent("worker", "You answer questions.");',
        `return await worker.ask("${DRIVE_ESCALATE_TEXT}");`,
      ].join(String.fromCharCode(10)) + String.fromCharCode(10),
    );
    const created = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000d0",
        clientId: "drive",
        sessionId: null,
        type: "createSession",
        payload: {
          workspaceId: workspace,
          dynamicWorkflowEnabled: true,
          dynamicWorkflowMode: "alwaysOn",
        },
        issuedAt: Date.now(),
      }),
      "createSession(dwfEscalate)",
    );
    const session = created.result?.sessionId;
    if (!session) throw new Error("createSession(dwfEscalate) returned no sessionId");
    await send("v4/conversation/subscribe", {
      topic: `conversation/${session}`,
      connectionId: "drive",
      visibility: "foreground",
      clientMode: "desktop-continuous",
    });
    const seeded = REQUESTS.length;
    const seed = await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000d2",
      "sendText",
      { text: "hello escalate probe" },
      session,
    );
    if (seed.status !== "accepted") {
      throw new Error(`sendText(escalate seed) ${seed.status}/${seed.reasonCode}`);
    }
    for (let attempt = 0; attempt < 800 && REQUESTS.length === seeded; attempt += 1) {
      await new Promise((r) => setTimeout(r, 50));
    }
    await new Promise((r) => setTimeout(r, 1_500));
    let started = null;
    for (let attempt = 0; attempt < 1_200; attempt += 1) {
      started = await simpleCommand(
        "0197d3f0-0000-7000-8000-0000000000d1",
        "startSavedWorkflow",
        { name: "escalate" },
        session,
      );
      if (started.status === "accepted") break;
      if (!String(started.reasonCode ?? "").endsWith(".session_busy")) break;
      await new Promise((r) => setTimeout(r, 100));
    }
    checks.dwfEscalateStart = started?.status ?? null;
    if (started?.status !== "accepted" || !started.result?.runId) {
      throw new Error(`startSavedWorkflow(escalate) ${started?.status}/${started?.reasonCode}`);
    }
    const runId = started.result.runId;
    const dbPath = join(home, dotDir, "cli", "db", "db.sqlite");
    let settled = null;
    for (let attempt = 0; attempt < 1200; attempt += 1) {
      if (existsSync(dbPath)) {
        const db = new DatabaseSync(dbPath);
        const row = db.prepare("select status from dwf_run where id = ?").get(runId);
        db.close();
        if (row?.status === "completed") {
          settled = "completed";
          break;
        }
        if (row?.status === "failed") {
          settled = "failed";
          break;
        }
      }
      await new Promise((r) => setTimeout(r, 100));
    }
    checks.dwfEscalateStatus = settled ?? "timeout";
    checks.dwfEscalateRaised = providerState.escalationRaised;
    checks.dwfEscalateQidPrefix =
      typeof providerState.escalationQid === "string"
        ? providerState.escalationQid.slice(0, 5)
        : null;
    checks.dwfEscalateResolved = providerState.escalationResolved;
    checks.dwfEscalateAnswered = providerState.escalationAnswered;
    checks.dwfEscalateJournalTypes = null;
    checks.dwfEscalateJournalRaisedShape = false;
    checks.dwfEscalateJournalRaisedQuestion = null;
    checks.dwfEscalateJournalQidPrefix = null;
    checks.dwfEscalateJournalOrderOk = false;
    checks.dwfEscalateJournalAnswer = null;
    if (settled === "completed" && existsSync(dbPath)) {
      const db = new DatabaseSync(dbPath);
      const rows = db
        .prepare(
          "select sequence, type, payload_json from dwf_event where run_id = ? order by sequence, rowid",
        )
        .all(runId);
      db.close();
      const escalations = rows
        .map((row) => {
          try {
            return { type: row.type, payload: JSON.parse(row.payload_json) };
          } catch {
            return null;
          }
        })
        .filter((row) => row !== null && row.type.startsWith("escalation-"));
      const raised = escalations.find((row) => row.type === "escalation-raised");
      const resolved = escalations.find((row) => row.type === "escalation-resolved");
      checks.dwfEscalateJournalTypes = escalations.map((row) => row.type).join(",");
      checks.dwfEscalateJournalRaisedShape =
        raised !== undefined &&
        typeof raised.payload.qid === "string" &&
        typeof raised.payload.actor?.siteId === "string" &&
        typeof raised.payload.actor?.ordinal === "number" &&
        typeof raised.payload.question === "string" &&
        typeof raised.payload.askedAt === "number" &&
        (raised.payload.actorName === undefined || typeof raised.payload.actorName === "string") &&
        (raised.payload.context === undefined || typeof raised.payload.context === "string");
      checks.dwfEscalateJournalRaisedQuestion = raised?.payload.question ?? null;
      checks.dwfEscalateJournalQidPrefix =
        typeof raised?.payload.qid === "string" ? raised.payload.qid.slice(0, 5) : null;
      checks.dwfEscalateJournalOrderOk =
        raised !== undefined &&
        resolved !== undefined &&
        resolved.payload.qid === raised.payload.qid;
      checks.dwfEscalateJournalAnswer = resolved?.payload.answer ?? null;
    }
    const noticeHeader = () =>
      [...buildState(`conversation/${session}`).rows].find(
        (candidate) => candidate.kind === "turnHeader" && candidate.origin === "backgroundResult",
      );
    await waitFor(
      () => (noticeHeader()?.state === "completedSuccess" ? true : undefined),
      "backgroundResult escalation header",
      30_000,
    ).catch(() => {});
    const notice = noticeHeader();
    checks.dwfNoticeRow =
      notice && notice.executionKind === "agent" && notice.state === "completedSuccess"
        ? "ok"
        : notice
          ? `${notice.executionKind}/${notice.state}`
          : "absent";
    const escalationMetaOf = () => {
      if (!existsSync(dbPath)) return null;
      const db = new DatabaseSync(dbPath);
      const row = db
        .prepare(
          "select m.data as info from message m where m.session_id = ? " +
            "and json_extract(m.data,'$.metadata.originMeta.workflowNotification.kind') = 'escalation' " +
            "order by m.rowid desc limit 1",
        )
        .get(session);
      db.close();
      if (!row) return null;
      const info = JSON.parse(row.info);
      return info.metadata?.originMeta ?? null;
    };
    await waitFor(
      () => (escalationMetaOf() ? true : undefined),
      "escalation originMeta record",
      30_000,
    ).catch(() => {});
    checks.dwfEscalateMeta = (() => {
      const meta = escalationMetaOf();
      if (!meta) return "absent";
      const wf = meta.workflowNotification ?? {};
      const normalized = JSON.stringify({
        backgroundSource: meta.backgroundSource,
        title: meta.title,
        workId: "dwfrun-X",
        kind: wf.kind,
        qid: typeof wf.qid === "string" ? wf.qid.replace(/[0-9a-f-]{8,}/g, "X") : null,
        actor: wf.actor,
        question: wf.question,
        hasContext: wf.context !== undefined,
        askedAtIsNumber: typeof wf.askedAt === "number",
      });
      let hash = 0;
      for (const ch of normalized) hash = (hash * 31 + ch.codePointAt(0)) | 0;
      return `${normalized.length}/${hash >>> 0}`;
    })();
    console.log(
      `dwf escalate: run=${checks.dwfEscalateStatus} raised=${checks.dwfEscalateRaised} ` +
        `qid=${checks.dwfEscalateQidPrefix} resolved=${checks.dwfEscalateResolved} ` +
        `answered=${checks.dwfEscalateAnswered} journal=${checks.dwfEscalateJournalTypes} ` +
        `notice=${checks.dwfNoticeRow}`,
    );

    const inspectProbe = async (runIdForProbe) => {
      const seen = TOOL_RESULTS.length;
      providerState.inspectRunId = runIdForProbe;
      providerState.inspectAttempt += 1;
      const turn = await simpleCommand(
        `0197d3f0-0000-7000-8000-000000000d${providerState.inspectAttempt.toString(16).padStart(2, "0")}`,
        "sendText",
        { text: "inspect the run" },
        session,
      );
      if (turn.status !== "accepted") {
        throw new Error(`sendText(inspect) ${turn.status}/${turn.reasonCode}`);
      }
      for (let attempt = 0; attempt < 300; attempt += 1) {
        const fresh = TOOL_RESULTS.slice(seen);
        if (
          fresh.some((result) => result.includes("<status>") || result.includes("run_not_found"))
        ) {
          return fresh;
        }
        await new Promise((r) => setTimeout(r, 100));
      }
      throw new Error("the GetWorkflowRun probe never produced a tool result");
    };
    const detailResults = await inspectProbe(runId);
    const detailText = detailResults.find((result) => result.includes("<status>")) ?? "";
    const statusTag = /<status>([^<]+)<\/status>/u.exec(detailText)?.[1] ?? null;
    checks.dwfRunToolStatus = statusTag;
    checks.dwfRunToolCompletedSummary = /<summary>Completed in /.test(detailText);
    checks.dwfRunToolUsage = /<usage>spent_tokens=\d+ nodes_observed=\d+ /.test(detailText);
    checks.dwfRunToolOwned = detailText.includes(
      "<owned_by_this_session>true</owned_by_this_session>",
    );
    checks.dwfRunToolAmendable = detailText.includes("<amendable>");
    checks.dwfRunToolPendingAbsent = !detailText.includes("<pending_questions>");
    checks.dwfRunToolLogTailShape = detailText.includes("<log_tail>");
    const healthText = /<health>([\s\S]*?)<\/health>/u.exec(detailText)?.[1] ?? null;
    checks.dwfRunToolHealth =
      healthText !== null &&
      /last_progress=\S/.test(healthText) &&
      /consecutive_failures=\d+/.test(healthText) &&
      /cached_steps=\d+/.test(healthText) &&
      !healthText.includes("stalled=")
        ? "ok"
        : (healthText?.trim().slice(0, 90) ?? null);
    const subagentsText = /<subagents>([\s\S]*?)<\/subagents>/u.exec(detailText)?.[1] ?? "";
    const rosterRow = subagentsText.split("\n").find((line) => line.includes("@1"));
    checks.dwfRunToolSubagentRow = rosterRow
      ? /(done|failed|unfinished) /.test(rosterRow)
        ? "ok"
        : rosterRow.slice(0, 90)
      : subagentsText.includes("No subagents created yet.")
        ? "empty"
        : subagentsText.slice(0, 90);
    checks.dwfRunToolSubagentTokens =
      rosterRow && /\d[\d,]* tokens/.test(rosterRow) ? "ok" : rosterRow ? "notokens" : null;
    const journalRow = (() => {
      const db = new DatabaseSync(dbPath);
      const nodes = db
        .prepare("select count(*) as total from dwf_node where run_id = ? and status != 'running'")
        .get(runId);
      const phasesCount = db
        .prepare(
          "select count(distinct json_extract(payload_json,'$.name')) as total from dwf_event where run_id = ? and type='phase-entered'",
        )
        .get(runId);
      const reports = db
        .prepare("select count(*) as total from dwf_node where run_id = ? and kind='report'")
        .get(runId);
      db.close();
      return {
        settled: Number(nodes?.total ?? 0),
        phases: Number(phasesCount?.total ?? 0),
        reports: Number(reports?.total ?? 0),
      };
    })();
    const phasesText = /<phases>([\s\S]*?)<\/phases>/u.exec(detailText)?.[1] ?? null;
    checks.dwfRunToolPhases =
      journalRow.phases === 0
        ? phasesText === null
          ? "absent-as-expected"
          : "unexpected-present"
        : phasesText !== null &&
            /^\s*1\. /.test(phasesText) &&
            / (done|current|ahead|unfinished) /.test(phasesText)
          ? "ok"
          : (phasesText?.slice(0, 90) ?? "missing");
    const artifactsText = /<artifacts count="(\d+)">([\s\S]*?)<\/artifacts>/u.exec(detailText);
    checks.dwfRunToolArtifacts =
      journalRow.reports === 0
        ? artifactsText === null
          ? "absent-as-expected"
          : "unexpected-present"
        : artifactsText !== null &&
            Number(artifactsText[1]) >= 1 &&
            artifactsText[2].includes("items")
          ? "ok"
          : (artifactsText?.[2]?.slice(0, 90) ?? "missing");
    const beforeMissing = TOOL_RESULTS.length;
    await inspectProbe("dwfrun-does-not-exist");
    checks.dwfRunToolNotFound = await waitFor(
      () =>
        TOOL_RESULTS.slice(beforeMissing).some((result) => result.includes("run_not_found"))
          ? true
          : undefined,
      "the not-found probe's run_not_found result",
    ).then(
      () => true,
      () => false,
    );
    providerState.inspectRunId = null;
    console.log(
      `run detail: status=${checks.dwfRunToolStatus} summary=${checks.dwfRunToolCompletedSummary} ` +
        `owned=${checks.dwfRunToolOwned} pendingAbsent=${checks.dwfRunToolPendingAbsent} ` +
        `notFound=${checks.dwfRunToolNotFound}`,
    );
  }

  // 留白到达的通知链（dwfHole）
  if (phases.includes("dwfHole")) {
    mkdirSync(join(workspace, ".nibi", "workflows"), { recursive: true });
    writeFileSync(
      join(workspace, ".nibi", "workflows", "holeprobe.dwf.ts"),
      [
        "/* nibi-workflow",
        "description: hole probe",
        "*/",
        'return await hole<string>("fill the verdict", "What should I return for the probe?");',
      ].join(String.fromCharCode(10)) + String.fromCharCode(10),
    );
    mkdirSync(join(workspace, ".nibi", "skills", "dynamic-workflows"), { recursive: true });
    writeFileSync(
      join(workspace, ".nibi", "skills", "dynamic-workflows", "SKILL.md"),
      [
        "---",
        "name: dynamic-workflows",
        "description: probe fixture for the fill skill gate",
        "---",
        "",
        "The dynamic-workflows skill body for the drive probe.",
        "",
      ].join(String.fromCharCode(10)),
    );
    const created = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000e1",
        clientId: "drive",
        sessionId: null,
        type: "createSession",
        payload: {
          workspaceId: workspace,
          dynamicWorkflowEnabled: true,
          dynamicWorkflowMode: "alwaysOn",
        },
        issuedAt: Date.now(),
      }),
      "createSession(dwfHole)",
    );
    const session = created.result?.sessionId;
    if (!session) throw new Error("createSession(dwfHole) returned no sessionId");
    const seeded = REQUESTS.length;
    await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000e2",
      "sendText",
      { text: "hello hole probe" },
      session,
    );
    for (let attempt = 0; attempt < 800 && REQUESTS.length === seeded; attempt += 1) {
      await new Promise((r) => setTimeout(r, 50));
    }
    await new Promise((r) => setTimeout(r, 1_500));
    await send("v4/conversation/subscribe", {
      topic: `conversation/${session}`,
      connectionId: "drive",
      visibility: "foreground",
      clientMode: "desktop-continuous",
    });
    let started = null;
    for (let attempt = 0; attempt < 1_200; attempt += 1) {
      started = await simpleCommand(
        "0197d3f0-0000-7000-8000-0000000000e0",
        "startSavedWorkflow",
        { name: "holeprobe" },
        session,
      );
      if (started.status === "accepted") break;
      if (!String(started.reasonCode ?? "").endsWith(".session_busy")) break;
      await new Promise((r) => setTimeout(r, 100));
    }
    if (started?.status !== "accepted" || !started.result?.runId) {
      throw new Error(`startSavedWorkflow(holeprobe) ${started?.status}/${started?.reasonCode}`);
    }
    const runId = started.result.runId;
    const dbPath = join(home, dotDir, "cli", "db", "db.sqlite");
    const holeNoticeOf = () => {
      if (!existsSync(dbPath)) return null;
      const db = new DatabaseSync(dbPath);
      const row = db
        .prepare(
          "select m.data as info, p.data as part from part p join message m on m.id = p.message_id " +
            "where m.session_id = ? and json_extract(m.data,'$.metadata.source') in ('task-notification','background_task') " +
            "order by p.rowid desc limit 1",
        )
        .get(session);
      db.close();
      if (!row) return null;
      const info = JSON.parse(row.info);
      const part = JSON.parse(row.part);
      if (!String(part.text ?? "").includes("<workflow-hole>")) return null;
      return { text: part.text, originMeta: info.metadata?.originMeta ?? null };
    };
    await waitFor(
      () => (holeNoticeOf() ? true : undefined),
      "workflow-hole notification",
      60_000,
    ).catch(() => {});
    checks.dwfHoleNotice = (() => {
      const notice = holeNoticeOf();
      if (!notice) return "absent";
      const normalized = (notice.text ?? "")
        .replace(/<\/?system-reminder>\n?/g, "")
        .replaceAll(workspace, "<ws>")
        .replace(/(dwfrun|launch|resume)-[0-9a-f-]+/g, "$1-X")
        .replace(/reachedAt":\d+/g, 'reachedAt":"D"')
        .trim();
      let hash = 0;
      for (const ch of normalized) hash = (hash * 31 + ch.codePointAt(0)) | 0;
      return `${normalized.length}/${hash >>> 0}`;
    })();
    checks.dwfHoleMeta = (() => {
      const notice = holeNoticeOf();
      if (!notice) return "absent";
      const meta = notice.originMeta ?? {};
      const wf = meta.workflowNotification ?? {};
      const normalized = JSON.stringify({
        backgroundSource: meta.backgroundSource,
        title: meta.title,
        workId: "dwfrun-X",
        kind: wf.kind,
        siteId: wf.siteId,
        ordinal: wf.ordinal,
        name: wf.name,
        type: wf.type,
        prompt: wf.prompt,
        draftPath:
          typeof wf.draftPath === "string" ? wf.draftPath.replaceAll(workspace, "<ws>") : null,
        line: wf.line,
        before: wf.before ?? null,
        after: wf.after ?? null,
        reachedAtIsNumber: typeof wf.reachedAt === "number",
      });
      let hash = 0;
      for (const ch of normalized) hash = (hash * 31 + ch.codePointAt(0)) | 0;
      return `${normalized.length}/${hash >>> 0}`;
    })();
    await waitFor(
      () => (providerState.holeFillText ? true : undefined),
      "FillWorkflowHole result",
      90_000,
    ).catch(() => {});
    const settleNoticeOf = () => {
      if (!existsSync(dbPath)) return null;
      const db = new DatabaseSync(dbPath);
      const rows = db
        .prepare(
          "select m.data as info, p.data as part from part p join message m on m.id = p.message_id " +
            "where m.session_id = ? and json_extract(m.data,'$.metadata.source') in ('task-notification','background_task') " +
            "order by p.rowid desc limit 6",
        )
        .all(session);
      db.close();
      for (const row of rows) {
        const text = JSON.parse(row.part).text ?? "";
        if (text.includes("<task-notification>") && !text.includes("<workflow-hole>")) {
          return text;
        }
      }
      return null;
    };
    await waitFor(
      () => (settleNoticeOf() ? true : undefined),
      "settled notice after fill",
      90_000,
    ).catch(() => {});
    const normalizeFillText = (text) =>
      (text ?? "")
        .replace(/<\/?system-reminder>\n?/g, "")
        .replaceAll(workspace, "<ws>")
        .replace(/(dwfrun|launch|resume)-[0-9a-f-]+/g, "$1-X")
        .trim();
    const fingerprint = (normalized) => {
      let hash = 0;
      for (const ch of normalized) hash = (hash * 31 + ch.codePointAt(0)) | 0;
      return `${normalized.length}/${hash >>> 0}`;
    };
    checks.dwfHoleFill = providerState.holeFillText
      ? fingerprint(normalizeFillText(providerState.holeFillText))
      : providerState.holeFillCompileFailed
        ? "compile_failed"
        : "absent";
    const fillFilePath = join(
      workspace,
      ".nibi",
      "workflow-drafts",
      "holeprobe.fill-the-verdict.dwf.ts",
    );
    checks.dwfHoleFillFile = existsSync(fillFilePath)
      ? readFileSync(fillFilePath, "utf8") === 'return "probe-verdict";'
        ? "ok"
        : "wrong-bytes"
      : "missing";
    const draftPath = join(workspace, ".nibi", "workflow-drafts", "holeprobe.dwf.ts");
    checks.dwfHoleDraftRewritten = existsSync(draftPath)
      ? readFileSync(draftPath, "utf8").includes('return "probe-verdict";') &&
        readFileSync(draftPath, "utf8").includes("hole<string>")
        ? "ok"
        : "unspliced"
      : "missing";
    checks.dwfHoleJournal = null;
    checks.dwfHoleRunRow = null;
    if (existsSync(dbPath)) {
      const db = new DatabaseSync(dbPath);
      const rows = db
        .prepare(
          "select sequence, type, payload_json from dwf_event where run_id = ? order by sequence, rowid",
        )
        .all(runId);
      const run = db
        .prepare("select status, script_text, name from dwf_run where id = ?")
        .get(runId);
      db.close();
      const holes = rows
        .map((row) => {
          try {
            return { type: row.type, payload: JSON.parse(row.payload_json) };
          } catch {
            return null;
          }
        })
        .filter((row) => row !== null && row.type.startsWith("hole-"));
      const filled = holes.find((row) => row.type === "hole-filled");
      checks.dwfHoleJournal = JSON.stringify({
        types: holes.map((row) => row.type).join(","),
        orderOk:
          holes.findIndex((row) => row.type === "hole-filled") >
          holes.findIndex((row) => row.type === "hole-reached"),
        filledAtIsNumber: typeof filled?.payload?.filledAt === "number",
        filledByIsSession: filled?.payload?.filledBy === session,
        scriptPathIsDraft:
          typeof filled?.payload?.scriptPath === "string" &&
          filled.payload.scriptPath.endsWith("holeprobe.dwf.ts"),
      });
      checks.dwfHoleRunRow =
        run === undefined
          ? "missing"
          : JSON.stringify({
              status: run.status,
              spliced:
                typeof run.script_text === "string" && run.script_text.includes("probe-verdict"),
              name: run.name ?? null,
            });
    }
    checks.dwfHoleSettled = settleNoticeOf()
      ? fingerprint(
          normalizeFillText(settleNoticeOf()).replace(/"durationMs":\d+/g, '"durationMs":"D"'),
        )
      : "absent";
    console.log(
      `dwf hole: run=${runId.slice(0, 16)} notice=${checks.dwfHoleNotice} meta=${checks.dwfHoleMeta} ` +
        `fill=${checks.dwfHoleFill} file=${checks.dwfHoleFillFile} draft=${checks.dwfHoleDraftRewritten} ` +
        `journal=${checks.dwfHoleJournal} row=${checks.dwfHoleRunRow} settled=${checks.dwfHoleSettled}`,
    );
  }
}
