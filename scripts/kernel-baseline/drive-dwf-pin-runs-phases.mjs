import { DatabaseSync } from "node:sqlite";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { DRIVE_PIN_HOLD_TEXT } from "./drive-provider-mock.mjs";

export async function runDwfPinAndRunsPhases({
  phases,
  workspace,
  home,
  dotDir,
  checks,
  send,
  ack,
  simpleCommand,
  REQUESTS,
  releasePinHold,
}) {
  // resume 的模型 pin（Node resumeDynamicWorkflowRun 同一条读）：run 的身份包含它跑在哪个
  // 模型上——修订把 subagentModel 写进 run-launched，取消再恢复之后，恢复出来的那次 ask 必须
  // 还跑在同一个模型上。无 persona 点名的 fixture（hold 家族）：run 级子代理模型是唯一选型
  // 来源，恢复后的 actor 落在 fake-model-b 就是 pin 端到端的证据；掉回会话默认（fake-model）
  // 即 pin 丢失。
  if (phases.includes("dwfResumePin")) {
    mkdirSync(join(workspace, ".nibi", "workflows"), { recursive: true });
    writeFileSync(
      join(workspace, ".nibi", "workflows", "pinhold.dwf.ts"),
      [
        "/* nibi-workflow",
        "description: resume pin probe",
        "*/",
        'const worker = agent("worker", "You answer questions.");',
        `return await worker.ask("${DRIVE_PIN_HOLD_TEXT}");`,
      ].join(String.fromCharCode(10)) + String.fromCharCode(10),
    );
    const created = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-0000000000d8",
        clientId: "drive",
        sessionId: null,
        type: "createSession",
        payload: { workspaceId: workspace },
        issuedAt: Date.now(),
      }),
      "createSession(dwfResumePin)",
    );
    const session = created.result?.sessionId;
    if (!session) throw new Error("createSession(dwfResumePin) returned no sessionId");
    const started = await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000d9",
      "startSavedWorkflow",
      { name: "pinhold" },
      session,
    );
    checks.dwfPinStart = started.status;
    if (started.status !== "accepted" || !started.result?.runId) {
      throw new Error(`startSavedWorkflow(pinhold) ${started.status}/${started.reasonCode}`);
    }
    const runId = started.result.runId;
    const dbPath = join(home, dotDir, "cli", "db", "db.sqlite");
    const waitRow = async (id, predicate) => {
      for (let attempt = 0; attempt < 1200; attempt += 1) {
        if (existsSync(dbPath)) {
          const db = new DatabaseSync(dbPath);
          const row = db.prepare("select status from dwf_run where id = ?").get(id);
          db.close();
          if (row !== undefined && predicate(row)) return row;
        }
        await new Promise((r) => setTimeout(r, 100));
      }
      return undefined;
    };
    if (!(await waitRow(runId, (row) => row.status === "running"))) {
      throw new Error("pin probe run never reached running");
    }
    // 在飞的 run 改子代理模型：前驱 stopped(superseded)，后继带 pin 起来、停在自己的 ask 上。
    const amended = await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000da",
      "amendWorkflowRunSettings",
      { workId: runId, subagentModel: "drive-fake/fake-model-b$enabled" },
      session,
    );
    checks.dwfPinAmend = amended.status;
    const nextRun = amended.result?.runId;
    if (amended.status !== "accepted" || !nextRun) {
      throw new Error(`amend(pin) ${amended.status}/${amended.reasonCode}: ${amended.message}`);
    }
    // actor 请求的判别用工具表（escalate 只在 actor 的清单里）：lastUserText 被截到最后 400
    // 字符，actor 的 ask 正文会被收尾的 deferred-tools 提示挤出去，按正文过滤永远扑空。
    const pinRequests = () =>
      REQUESTS.filter(
        (request) => request.model === "fake-model-b" && request.tools.includes("escalate"),
      ).length;
    for (let attempt = 0; attempt < 300 && pinRequests() === 0; attempt += 1) {
      await new Promise((r) => setTimeout(r, 100));
    }
    // 后继停住：取消 → stopped(user)。
    const cancelled = await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000db",
      "cancelBackgroundWork",
      { workId: nextRun },
      session,
    );
    checks.dwfPinCancel = cancelled.status;
    // 后继的行（前驱物理态本来就是 cancelled，等它没有意义）。
    if (!(await waitRow(nextRun, (row) => row.status === "cancelled"))) {
      throw new Error("pin probe successor never cancelled");
    }
    // 恢复：恢复出来的那次 ask 是 pin 的证据。快照**先于**命令（恢复出的 ask 可能赶在 ACK
    // 回程之前到达），轮询窗口收短到 10s——挂住的 ask 不能超过 provider 空闲耐受，观察到就放行。
    const before = pinRequests();
    const resumed = await simpleCommand(
      "0197d3f0-0000-7000-8000-0000000000dc",
      "resumeWorkflowRun",
      { workId: nextRun },
      session,
    );
    checks.dwfPinResume = resumed.status;
    if (resumed.status !== "accepted") {
      throw new Error(`resume(pin) ${resumed.status}/${resumed.reasonCode}: ${resumed.message}`);
    }
    let after = before;
    for (let attempt = 0; attempt < 100 && after === before; attempt += 1) {
      await new Promise((r) => setTimeout(r, 100));
      after = pinRequests();
    }
    checks.dwfPinResumedActor = after > before;
    // 放行：两次挂住的 ask（后继第一世 + 恢复世）一起走完，run 跑到 completed。
    releasePinHold();
    const done = await waitRow(nextRun, (row) => row.status === "completed");
    checks.dwfPinResumed = done ? "completed" : "timeout";
    {
      const db = new DatabaseSync(dbPath);
      const launched = db
        .prepare(
          "select payload_json from dwf_event where run_id = ? and type = 'run-launched' order by sequence limit 1",
        )
        .get(nextRun);
      db.close();
      const payload = JSON.parse(launched?.payload_json ?? "{}");
      checks.dwfPinStored = payload.subagentModel ?? null;
    }
    console.log(
      `dwf resume pin: amend=${checks.dwfPinAmend} cancel=${checks.dwfPinCancel} ` +
        `resume=${checks.dwfPinResume} actor=${checks.dwfPinResumedActor} ` +
        `resumed=${checks.dwfPinResumed} stored=${checks.dwfPinStored}`,
    );
  }

  // NIBI 协议中枢（workflows/runs，Node listSavedWorkflowRunsOp 同一契约）：run 历史页只读
  // journal、跨会话。到这里 dwf 各阶段已在同一工作区造出多个 run（completed/stopped 各态），
  // 页码、名字过滤、截断与参数违规都有实体可查。指纹归一：run/会话锚点遮 uuid、墙钟遮 D、
  // 工作区路径遮 <ws>、用量只比类型（两内核的记账可能差在四舍五入）。
  if (phases.includes("dwfRuns")) {
    const normalizeRuns = (result) =>
      JSON.stringify(
        (result?.runs ?? []).map((run) => ({
          name: run.name ?? null,
          status: run.status,
          stopReason: run.stopReason ?? null,
          cwd: typeof run.cwd === "string" ? run.cwd.replaceAll(workspace, "<ws>") : null,
          hasParent:
            typeof run.parentSessionId === "string" && run.parentSessionId.startsWith("sess_"),
          hasToolCall: typeof run.toolCallId === "string",
          hasArgs: run.args !== undefined,
          artifactsShape:
            run.artifacts === undefined
              ? "absent"
              : Array.isArray(run.artifacts)
                ? `array:${run.artifacts.length}`
                : "invalid",
          spentTokensIsNumber: typeof run.spentTokens === "number",
        })),
      );
    // workspace ref 的契约要求 workspaceKey（strict；GUI 用稳定键标识工作区，op 只读 workspacePath）。
    const workspaceRef = { workspacePath: workspace, workspaceKey: workspace };
    const full = ack(
      await send("workflows/runs", { workspace: workspaceRef, limit: 50 }),
      "workflows/runs(full)",
    );
    checks.dwfRunsCount = full?.runs?.length ?? null;
    checks.dwfRunsOrder = normalizeRuns(full);
    const named = ack(
      await send("workflows/runs", {
        workspace: workspaceRef,
        name: "holeprobe",
        limit: 50,
      }),
      "workflows/runs(named)",
    );
    checks.dwfRunsNamed = normalizeRuns(named);
    const truncated = ack(
      await send("workflows/runs", { workspace: workspaceRef, limit: 1 }),
      "workflows/runs(truncated)",
    );
    checks.dwfRunsTruncated = JSON.stringify({
      pageLength: truncated?.runs?.length ?? null,
      truncated: truncated?.truncated === true,
    });
    const invalid = await send("workflows/runs", {
      workspace: workspaceRef,
      limit: 0,
    });
    checks.dwfRunsInvalid = String(invalid?.error?.code ?? "no-error");
    // GUI 中枢的已保存工作流读面（workflows/list|get，Node listSavedWorkflowsOp /
    // getSavedWorkflowOp 同一契约）：项目档列出各阶段的夹具，get 读 holeprobe 的脚本本体，
    // 缺名按四态 not_found 拒绝，全局档在隔离 HOME 下是空页 + 可 watch 的目录。
    const hubList = ack(
      await send("workflows/list", { workspace: workspaceRef }),
      "workflows/list",
    );
    checks.dwfHubList = JSON.stringify({
      names: (hubList?.workflows ?? []).map((entry) => entry.name).sort(),
      scopes: [...new Set((hubList?.workflows ?? []).map((entry) => entry.scope))],
      invalidEmpty: Array.isArray(hubList?.invalid) && hubList.invalid.length === 0,
      dirIsWorkflows:
        typeof hubList?.dir === "string" &&
        hubList.dir.replaceAll("\\", "/").endsWith(".nibi/workflows"),
      entriesHaveArgs: (hubList?.workflows ?? []).every(
        (entry) => typeof entry.description === "string" && entry.path.endsWith(".dwf.ts"),
      ),
    });
    const hubGet = ack(
      await send("workflows/get", { workspace: workspaceRef, name: "holeprobe" }),
      "workflows/get",
    );
    checks.dwfHubGet = JSON.stringify({
      ok: hubGet?.ok === true,
      name: hubGet?.name ?? null,
      scope: hubGet?.scope ?? null,
      scriptHasHole: typeof hubGet?.script === "string" && hubGet.script.includes("hole<string>"),
      hasMeta: hubGet?.meta !== undefined && typeof hubGet.meta === "object",
    });
    const hubMissing = await send("workflows/get", {
      workspace: workspaceRef,
      name: "no-such-workflow",
    });
    checks.dwfHubGetMissing = ack(hubMissing, "workflows/get(missing)")?.reason ?? "no-reply";
    const hubGlobal = ack(
      await send("workflows/list", { workspace: workspaceRef, scope: "global" }),
      "workflows/list(global)",
    );
    checks.dwfHubListGlobal = JSON.stringify({
      empty: Array.isArray(hubGlobal?.workflows) && hubGlobal.workflows.length === 0,
      dirIsWorkflows:
        typeof hubGlobal?.dir === "string" &&
        hubGlobal.dir.replaceAll("\\", "/").endsWith(".nibi/workflows"),
    });
    // GUI 中枢的已保存工作流写面（workflows/save / updateMeta / delete / move，Node 四个
    // write op 同一契约）：save 从完结 run 的 journal 脚本落盘（名字先验、覆盖闸与类型检查
    // 都在 agent 一侧），updateMeta 读-改-写，move 只此一向（全局→项目，不覆盖），delete 按
    // scope 选根。路径断言归一（工作区遮 <ws>、HOME 遮 <home>），两内核逐字节对拍。
    const homePosix = home.replaceAll("\\", "/");
    const isGlobalWorkflowsPath = (path) =>
      typeof path === "string" &&
      path.replaceAll("\\", "/").startsWith(`${homePosix}/.nibi/workflows/`);
    const isProjectWorkflowsPath = (path) =>
      typeof path === "string" &&
      path.replaceAll("\\", "/").startsWith(`${workspace.replaceAll("\\", "/")}/.nibi/workflows/`);
    const holeprobeRunId = (full?.runs ?? []).find(
      (run) => run.name === "holeprobe" && run.status === "completed",
    )?.runId;
    const saveOk = ack(
      await send("workflows/save", {
        workspace: workspaceRef,
        runId: holeprobeRunId,
        name: "fromrun",
        meta: { description: "Saved from the holeprobe run" },
      }),
      "workflows/save",
    );
    checks.dwfSaveOk = JSON.stringify({
      ok: saveOk?.ok === true,
      name: saveOk?.name ?? null,
      scope: saveOk?.scope ?? null,
      overwritten: saveOk?.overwritten ?? null,
      shadowing: saveOk?.shadowing ?? null,
      pathIsWorkflows: isProjectWorkflowsPath(saveOk?.path),
    });
    const saveAgain = ack(
      await send("workflows/save", {
        workspace: workspaceRef,
        runId: holeprobeRunId,
        name: "fromrun",
        meta: { description: "Saved from the holeprobe run" },
      }),
      "workflows/save(again)",
    );
    checks.dwfSaveTargetExists = JSON.stringify({
      reason: saveAgain?.reason ?? "no-reply",
      hasPath: typeof saveAgain?.path === "string",
    });
    const saveOverwrite = ack(
      await send("workflows/save", {
        workspace: workspaceRef,
        runId: holeprobeRunId,
        name: "fromrun",
        meta: { description: "Saved from the holeprobe run" },
        overwrite: true,
      }),
      "workflows/save(overwrite)",
    );
    checks.dwfSaveOverwrite = JSON.stringify({
      ok: saveOverwrite?.ok === true,
      overwritten: saveOverwrite?.overwritten ?? null,
    });
    const saveGet = ack(
      await send("workflows/get", { workspace: workspaceRef, name: "fromrun" }),
      "workflows/get(saved)",
    );
    checks.dwfGetSaved = JSON.stringify({
      ok: saveGet?.ok === true,
      scope: saveGet?.scope ?? null,
      scriptMatchesRun:
        typeof saveGet?.script === "string" && saveGet.script.includes("hole<string>"),
    });
    const updateMeta = ack(
      await send("workflows/updateMeta", {
        workspace: workspaceRef,
        name: "fromrun",
        meta: { description: "Updated description", whenToUse: "When the hub needs it" },
      }),
      "workflows/updateMeta",
    );
    checks.dwfUpdateMetaOk = JSON.stringify({
      ok: updateMeta?.ok === true,
      pathIsWorkflows: isProjectWorkflowsPath(updateMeta?.path),
    });
    const updatedGet = ack(
      await send("workflows/get", { workspace: workspaceRef, name: "fromrun" }),
      "workflows/get(updated)",
    );
    checks.dwfUpdateMetaApplied = JSON.stringify({
      ok: updatedGet?.ok === true,
      description: updatedGet?.meta?.description ?? null,
      whenToUse: updatedGet?.meta?.whenToUse ?? null,
    });
    const updateMetaInvalid = await send("workflows/updateMeta", {
      workspace: workspaceRef,
      name: "fromrun",
      meta: { description: "x", bogus: 1 },
    });
    checks.dwfUpdateMetaInvalid = String(updateMetaInvalid?.error?.code ?? "no-error");
    const saveBadName = ack(
      await send("workflows/save", {
        workspace: workspaceRef,
        runId: holeprobeRunId,
        name: "../escape",
        meta: { description: "x" },
      }),
      "workflows/save(bad name)",
    );
    checks.dwfSaveInvalidName = saveBadName?.reason ?? "no-reply";
    const saveNoRun = ack(
      await send("workflows/save", {
        workspace: workspaceRef,
        runId: "run_nope",
        name: "fromrun2",
        meta: { description: "x" },
      }),
      "workflows/save(no run)",
    );
    checks.dwfSaveRunNotFound = saveNoRun?.reason ?? "no-reply";
    // 遮蔽事实与 move 的两个失败分支：全局档存同名（项目档已有）→ shadowing；move 撞项目档
    // → target_exists。move 的成功分支另存一份再搬。
    const saveGlobal = ack(
      await send("workflows/save", {
        workspace: workspaceRef,
        runId: holeprobeRunId,
        name: "holeprobe",
        meta: { description: "Global shadow of the project fixture" },
        scope: "global",
      }),
      "workflows/save(global)",
    );
    checks.dwfSaveGlobalShadowing = JSON.stringify({
      ok: saveGlobal?.ok === true,
      scope: saveGlobal?.scope ?? null,
      shadowing: saveGlobal?.shadowing ?? null,
      pathIsGlobalWorkflows: isGlobalWorkflowsPath(saveGlobal?.path),
    });
    const moveClash = ack(
      await send("workflows/move", { workspace: workspaceRef, name: "holeprobe" }),
      "workflows/move(clash)",
    );
    checks.dwfMoveTargetExists = JSON.stringify({
      reason: moveClash?.reason ?? "no-reply",
      hasPath: typeof moveClash?.path === "string",
    });
    const saveMoveMe = ack(
      await send("workflows/save", {
        workspace: workspaceRef,
        runId: holeprobeRunId,
        name: "moveme",
        meta: { description: "Global candidate to move back" },
        scope: "global",
      }),
      "workflows/save(moveme)",
    );
    checks.dwfSaveMove = JSON.stringify({
      ok: saveMoveMe?.ok === true,
      scope: saveMoveMe?.scope ?? null,
      pathIsGlobalWorkflows: isGlobalWorkflowsPath(saveMoveMe?.path),
    });
    const moveOk = ack(
      await send("workflows/move", { workspace: workspaceRef, name: "moveme" }),
      "workflows/move",
    );
    checks.dwfMoveOk = JSON.stringify({
      ok: moveOk?.ok === true,
      fromIsGlobal: isGlobalWorkflowsPath(moveOk?.from),
      toIsProject: isProjectWorkflowsPath(moveOk?.to),
    });
    const moveAgain = ack(
      await send("workflows/move", { workspace: workspaceRef, name: "moveme" }),
      "workflows/move(again)",
    );
    checks.dwfMoveAgain = moveAgain?.reason ?? "no-reply";
    const movedGet = ack(
      await send("workflows/get", { workspace: workspaceRef, name: "moveme" }),
      "workflows/get(moved)",
    );
    checks.dwfGetMoved = JSON.stringify({
      ok: movedGet?.ok === true,
      scope: movedGet?.scope ?? null,
    });
    const deleteOk = ack(
      await send("workflows/delete", { workspace: workspaceRef, name: "moveme" }),
      "workflows/delete",
    );
    checks.dwfDeleteOk = JSON.stringify({
      ok: deleteOk?.ok === true,
      pathIsWorkflows: isProjectWorkflowsPath(deleteOk?.path),
    });
    const deleteAgain = ack(
      await send("workflows/delete", { workspace: workspaceRef, name: "moveme" }),
      "workflows/delete(again)",
    );
    checks.dwfDeleteAgain = deleteAgain?.reason ?? "no-reply";
    const deleteMissing = ack(
      await send("workflows/delete", { workspace: workspaceRef, name: "no-such-workflow" }),
      "workflows/delete(missing)",
    );
    checks.dwfDeleteMissing = deleteMissing?.reason ?? "no-reply";
    const deleteBadName = ack(
      await send("workflows/delete", { workspace: workspaceRef, name: ".." }),
      "workflows/delete(bad name)",
    );
    checks.dwfDeleteInvalidName = deleteBadName?.reason ?? "no-reply";
    // 「这次 run 对应哪个已保存工作流」（workflows/forRun，Node findSavedWorkflowForRunOp 同一
    // 契约）：三规则按序——候选（对话说的）→ 脚本（run 跑的，项目档先于全局档、按文件名序）
    // → 名字（run 叫的）。holeprobe 的 journal 记录先补上实参（与真跑带实参的 run 同形——
    // DB 直写是本 driver 的既有夹具手法），runArgs-present 路径才有实体可查。脚本规则的
    // 命中是 fromrun 而不是 holeprobe：fromrun 是从这次 run 存出来的（脚本逐字节相同），
    // 且文件名序排在前头——两内核同序才可对拍。
    const journalDb = new DatabaseSync(join(home, dotDir, "cli", "db", "db.sqlite"));
    journalDb
      .prepare("update dwf_run set args_json = ? where id = ?")
      .run(JSON.stringify({ pr: "main" }), holeprobeRunId);
    journalDb.close();
    const forRunScript = ack(
      await send("workflows/forRun", { workspace: workspaceRef, runId: holeprobeRunId }),
      "workflows/forRun",
    );
    checks.dwfForRunScript = JSON.stringify({
      match: forRunScript?.match ?? null,
      entryName: forRunScript?.entry?.name ?? null,
      entryScope: forRunScript?.entry?.scope ?? null,
      noScriptKey: forRunScript?.entry !== undefined && forRunScript.entry.script === undefined,
      runArgs: forRunScript?.runArgs ?? null,
    });
    // 候选规则最优先，且非法名字跳过（不是错误）：trim 后的 hold 命中，".." 被跳过。
    const forRunCandidate = ack(
      await send("workflows/forRun", {
        workspace: workspaceRef,
        runId: holeprobeRunId,
        candidates: [{ name: " hold " }],
      }),
      "workflows/forRun(candidate)",
    );
    checks.dwfForRunCandidate = JSON.stringify({
      match: forRunCandidate?.match ?? null,
      entryName: forRunCandidate?.entry?.name ?? null,
      hasRunArgs: forRunCandidate?.runArgs !== undefined,
    });
    const forRunSkip = ack(
      await send("workflows/forRun", {
        workspace: workspaceRef,
        runId: holeprobeRunId,
        candidates: [{ name: ".." }, { name: "hold" }],
      }),
      "workflows/forRun(skip)",
    );
    checks.dwfForRunCandidateSkip = forRunSkip?.match ?? "no-reply";
    // 查不到 run：只跳过脚本与名字两条（候选仍然算数）；这里候选为空 → 空对象原形。
    const forRunEmpty = ack(
      await send("workflows/forRun", { workspace: workspaceRef, runId: "run_nope" }),
      "workflows/forRun(empty)",
    );
    checks.dwfForRunEmpty = JSON.stringify({
      hasEntry: forRunEmpty?.entry !== undefined,
      hasMatch: forRunEmpty?.match !== undefined,
      hasRunArgs: forRunEmpty?.runArgs !== undefined,
    });
    const forRunTooMany = await send("workflows/forRun", {
      workspace: workspaceRef,
      runId: holeprobeRunId,
      candidates: Array.from({ length: 9 }, (_, index) => ({ name: `w${index}` })),
    });
    checks.dwfForRunTooMany = String(forRunTooMany?.error?.code ?? "no-error");
    const forRunCandidateBad = await send("workflows/forRun", {
      workspace: workspaceRef,
      runId: holeprobeRunId,
      candidates: [{ name: "hold", nope: 1 }],
    });
    checks.dwfForRunCandidateBad = String(forRunCandidateBad?.error?.code ?? "no-error");
    const forRunInvalid = await send("workflows/forRun", {
      workspace: workspaceRef,
      runId: holeprobeRunId,
      bogus: 1,
    });
    checks.dwfForRunInvalid = String(forRunInvalid?.error?.code ?? "no-error");
    console.log(
      `dwf runs: count=${checks.dwfRunsCount} named=${checks.dwfRunsNamed} ` +
        `truncated=${checks.dwfRunsTruncated} invalid=${checks.dwfRunsInvalid}`,
    );
    console.log(
      `dwf hub writes: save=${checks.dwfSaveOk} update=${checks.dwfUpdateMetaApplied} ` +
        `move=${checks.dwfMoveOk} delete=${checks.dwfDeleteOk}`,
    );
    console.log(
      `dwf hub forRun: script=${checks.dwfForRunScript} candidate=${checks.dwfForRunCandidate}`,
    );
  }
}
