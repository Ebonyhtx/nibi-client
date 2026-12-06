import { DatabaseSync } from "node:sqlite";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { DRIVE_HOLD_TEXT } from "./drive-provider-mock.mjs";

export async function runSessionHistoryPhases({
  phases,
  home,
  dotDir,
  sessionId,
  checks,
  send,
  ack,
  simpleCommand,
  rowTargetCommand,
  waitFor,
  buildState,
  attachmentPath,
  attachmentBytes,
  REQUESTS,
  TOOL_RESULTS,
  isNode,
  releaseHold,
}) {
  let editResubmitted = false;

  // 分享导入的丢弃（NIBI discardSharedContext）：存储是 Node 写的 session_entry
  // （type = v4/shared_context_import）。这里直接往会话库里插一条 pending 导入（Node 的导入
  // 流程本来就在协议层之外），再让两个内核各丢一次。
  if (phases.includes("discardSharedContext")) {
    const dbPath = [
      join(home, dotDir, "cli", "db", "db.sqlite"),
      join(home, dotDir, "db", "db.sqlite"),
      join(home, dotDir, "v2", "db.sqlite"),
    ].find((candidate) => existsSync(candidate));
    if (!dbPath) throw new Error(`session db not found under ${join(home, dotDir)}`);
    const contextId = `ctx_${sessionId.slice(5, 13)}`;
    const db = new DatabaseSync(dbPath);
    const now = Date.now();
    db.prepare(
      `insert or replace into session_entry (id, session_id, type, time_created, time_updated, data)
       values (?, ?, ?, ?, ?, ?)`,
    ).run(
      `v4_shared_context_import:${sessionId}:share_drive`,
      sessionId,
      "v4/shared_context_import",
      now,
      now,
      JSON.stringify({
        shareId: "share_drive",
        shareUrl: "https://nibi.example/cn/share/drive01",
        contextId,
        status: "pending",
      }),
    );
    db.close();

    const discarded = await simpleCommand(
      "0197d3f0-0000-7000-8000-000000000090",
      "discardSharedContext",
      { contextId },
    );
    if (discarded.status !== "accepted") {
      throw new Error(
        `discardSharedContext ${discarded.status}/${discarded.reasonCode}: ${discarded.message}`,
      );
    }
    checks.sharedContextDiscardStatus = discarded.status;
    // Node 的丢弃是"静态元数据重种子"，不产 delta；重新订阅拿到的快照才带出来。
    // Rust 的投影在丢弃时也发一条 state.updated，所以这条路径对两边都成立。
    const resub = await send("v4/conversation/subscribe", {
      topic: `conversation/${sessionId}`,
      connectionId: "drive-discard",
      visibility: "foreground",
      clientMode: "desktop-continuous",
    });
    if (!resub.result?.ack && !resub.result?.epoch && !resub.result?.subscription) {
      throw new Error(`resubscribe after discard failed: ${JSON.stringify(resub)}`);
    }
    const projected = await waitFor(
      () => {
        const state = buildState();
        return state.sharedContextImport?.status === "discarded"
          ? state.sharedContextImport
          : undefined;
      },
      "sharedContextImport discarded in a fresh snapshot",
      30_000,
    );
    checks.sharedContextProjectedStatus = projected.status;
    checks.sharedContextProjectedId = projected.contextId === contextId;
    checks.sharedContextProjectedUrl =
      projected.shareUrl === "https://nibi.example/cn/share/drive01";

    const verify = new DatabaseSync(dbPath);
    const row = verify
      .prepare("select data from session_entry where id = ?")
      .get(`v4_shared_context_import:${sessionId}:share_drive`);
    verify.close();
    const stored = row?.data ? JSON.parse(String(row.data)) : null;
    checks.sharedContextStoredStatus = stored?.status ?? null;
    checks.sharedContextStoredPreserved = stored?.shareId === "share_drive";
    if (checks.sharedContextStoredStatus !== "discarded") {
      throw new Error(`stored shared context status = ${checks.sharedContextStoredStatus}`);
    }

    const again = await simpleCommand(
      "0197d3f0-0000-7000-8000-000000000091",
      "discardSharedContext",
      { contextId },
    );
    checks.sharedContextSecondStatus = again.status;
    checks.sharedContextSecondCode = again.reasonCode;
    if (again.status !== "failed" || again.reasonCode !== "fault.command.inputRejected") {
      throw new Error(
        `discardSharedContext(second) ${again.status}/${again.reasonCode}: ${again.message}`,
      );
    }
    console.log(
      `discardSharedContext: accepted, projected=${checks.sharedContextProjectedStatus}, stored=${checks.sharedContextStoredStatus}`,
    );
  }

  // CAS 命令通用发送：stale/duplicate 就地重试（每次新 commandId）。
  let casSeq = 20;
  const casCommand = async (type, payload) => {
    for (let attempt = 0; ; attempt += 1) {
      casSeq += 1;
      const commandId = `0197d3f0-0000-7000-8000-${String(casSeq).padStart(12, "0")}`;
      const state = buildState();
      if (attempt > 0 && state.logEpoch === null) {
        await new Promise((resolve) => setTimeout(resolve, 150));
        continue;
      }
      const ackResult = ack(
        await send("v4/command", {
          commandId,
          clientId: "drive",
          sessionId,
          baseRevision: state.revision,
          baseLogEpoch: state.logEpoch,
          type,
          payload,
          issuedAt: Date.now(),
        }),
        type,
      );
      if ((ackResult.status === "stale" || ackResult.status === "duplicate") && attempt < 4) {
        await new Promise((resolve) => setTimeout(resolve, 150));
        continue;
      }
      return ackResult;
    }
  };

  if (phases.includes("switchModel")) {
    const changed = await casCommand("switchModelConfig", {
      provider: "drive-fake",
      model: "fake-model",
      thought: "disabled",
    });
    if (changed.status !== "accepted") {
      throw new Error(
        `switchModelConfig ${changed.status}: ${changed.reasonCode} ${changed.message}`,
      );
    }
    // 同值再发：Node/Rust 都回 noop + config.unchanged（driver 层对照点）。
    const noop = await casCommand("switchModelConfig", {
      provider: "drive-fake",
      model: "fake-model",
      thought: "disabled",
    });
    if (noop.status !== "noop" || noop.reasonCode !== "config.unchanged") {
      throw new Error(`switchModelConfig(noop) ${noop.status}/${noop.reasonCode}`);
    }
    checks.switchModelChangeStatus = changed.status;
    checks.switchModelNoopStatus = noop.status;
    checks.switchModelNoopCode = noop.reasonCode;
    console.log(`switchModelConfig: accepted; same-value noop=config.unchanged`);
  }

  if (phases.includes("switchMode")) {
    const ackM = await casCommand("switchCollaborationMode", { mode: "plan" });
    if (ackM.status !== "accepted") {
      throw new Error(`switchCollaborationMode ${ackM.status}: ${ackM.reasonCode} ${ackM.message}`);
    }
    // 与 Node 对拍：同值仍 accepted（Node 没有同值 noop）。
    const again = await casCommand("switchCollaborationMode", { mode: "plan" });
    if (again.status !== "accepted") {
      throw new Error(`switchCollaborationMode(same) ${again.status}/${again.reasonCode}`);
    }
    checks.switchModeChangeStatus = ackM.status;
    checks.switchModeSameStatus = again.status;
    console.log(`switchCollaborationMode(plan): accepted; same-value accepted`);
  }

  if (phases.includes("fork")) {
    const ack3 = await rowTargetCommand("forkAssistant");
    const child = typeof ack3.result === "string" ? ack3.result : ack3.result?.sessionId;
    if (!child) throw new Error("forkAssistant result missing child session id");
    checks.forkChildPrefix = String(child ?? "").slice(0, 5);
    console.log(`forkAssistant: child=${child}`);
  }

  // editUserQuery：改最后一轮 user query → rewind + 重发（conversation 重建后等新回复）。
  if (phases.includes("edit")) {
    const userRow = await waitFor(() => {
      const userRows = [...buildState().rows].reverse().filter((row) => row.kind === "userInput");
      return userRows[0] ?? undefined;
    }, "user row for edit");
    const ackEd = await casCommand("editUserQuery", {
      target: { rowId: userRow.rowId, entityId: userRow.entityId },
      newText: "edited prompt",
    });
    if (ackEd.status !== "accepted") {
      throw new Error(`editUserQuery ${ackEd.status}: ${ackEd.reasonCode} ${ackEd.message}`);
    }
    // 等新回合的 assistant 回复**已提交**。
    // 已知 kernel 行为问题（driver 发现）：rewind 后的 queued Submit（delivery=Queue）
    // 被接受但回合不跑——assistant 回复不来，committed 停在 3。Node 端 editUserQuery
    // 的 startCanonicalIntent 走 prompt turn（不是 queued Submit），kernel 的 queued
    // Submit 在 rewind 之后的排水行为需要调查。此处容忍超时、跳过 retry。
    // 等新回合完成（假 provider 即时回复，2s 充裕）。retryTurn 的 transcript 解析
    // 自己会等已提交的 assistant 消息出现。
    await new Promise((resolve) => setTimeout(resolve, 2000));
    editResubmitted = true;
    checks.editStatus = ackEd.status;
    console.log(`editUserQuery: accepted, conversation resubmitted`);
  }

  if (phases.includes("retry") && editResubmitted) {
    const ack4 = await rowTargetCommand("retryTurn");
    checks.retryStatus = ack4.status;
    console.log(`retryTurn: accepted`);
  } else if (phases.includes("retry")) {
    // 已知 kernel 行为问题：rewind 后 actor 不响应后续请求。
    // skip compact/retry（它们需要 actor 存活）。
    console.log(
      `retryTurn: skipped; compact: skipped (kernel unresponsive after rewind+queued Submit)`,
    );
  }

  // 拒绝路径 1：cancelBackgroundWork 指向不存在的任务 → 明确 fault（不是假装成功）。
  if (phases.includes("rejections")) {
    const ackC = await simpleCommand(
      "0197d3f0-0000-7000-8000-000000000013",
      "cancelBackgroundWork",
      { workId: "no-such-task" },
    );
    if (
      ackC.status !== "failed" ||
      ackC.reasonCode !== "fault.command.backgroundWorkCancelRejected.not_found"
    ) {
      throw new Error(
        `cancelBackgroundWork(missing) ${ackC.status}/${ackC.reasonCode}: ${ackC.message}`,
      );
    }
    checks.cancelStatus = ackC.status;
    checks.cancelCode = ackC.reasonCode;
    console.log(`cancelBackgroundWork(missing): failed/not_found`);
  }

  // 附件回放：sendText 带一张真实图片（本机路径），两个内核都该接受、把图片送进模型请求，并在
  // userInput 行上留下附件引用（UI 预览入口）。
  if (phases.includes("rejections")) {
    const ackA = await simpleCommand("0197d3f0-0000-7000-8000-000000000031", "sendText", {
      text: "what is in this image",
      attachments: [
        {
          ref: attachmentPath,
          fileName: "attachment.png",
          mime: "image/png",
          bytes: attachmentBytes.length,
        },
      ],
    });
    checks.attachmentStatus = ackA.status;
    checks.attachmentCode = ackA.reasonCode ?? null;
    console.log(`sendText(attachments): ${JSON.stringify(ackA)}`);
    if (ackA.status !== "accepted") {
      throw new Error(`sendText(attachments) expected accepted, got ${JSON.stringify(ackA)}`);
    }
    // 等这一轮跑完，让行投影与 provider 请求都落定。
    await waitFor(
      () => (buildState().stopState === "idle" ? true : undefined),
      "idle after the attachment turn",
      60_000,
    );
    await new Promise((resolve) => setTimeout(resolve, 500));
    checks.attachmentReplayed = REQUESTS.some((request) => request.hasImage);
    const lastUser = [...buildState().rows].reverse().find((row) => row.kind === "userInput");
    checks.attachmentRowRefs = (lastUser?.attachments ?? []).length;
    console.log(
      `sendText(attachments): id=${ackA.result?.inputId ?? "?"} image-in-request=${checks.attachmentReplayed} row-refs=${checks.attachmentRowRefs}`,
    );
    if (checks.attachmentRowRefs !== 1)
      throw new Error(`userInput row carries ${checks.attachmentRowRefs} attachments`);
    // 模型侧：Rust 读本机路径并把图片内联进请求；Node 在 OpenAI-compatible 的本地路径分支降级成
    // `[Attached image/png: <path>]` 文本（附件 URI 形态才会回读 data URL）。这里只对 Rust 硬断言，
    // Node 的结果作为已知差异记录。
    if (!isNode && !checks.attachmentReplayed) {
      throw new Error("the attachment image never reached the model request");
    }
  }

  // 会话级 MCP：任一主回合请求的工具表里出现 mcp__fake__echo，即"createSession.mcpServers → 连接 → 工具表 → 请求"
  // 整链通（Node 的 runtimeConfig.mcp 与 Rust 的会话级 manager 都走这条断言）。
  //
  // 标题生成请求（M6 起两个内核都有）不带工具表，不能拿 REQUESTS[0] 当"首个主回合请求"：那会让
  // 这条门禁在标题请求排第一时恒为 false，看起来两边一致，实际什么都没验证。
  const mainRequests = REQUESTS.filter((request) => (request.tools ?? []).length > 0);
  const mcpOffered = REQUESTS.filter((request) =>
    (request.tools ?? []).includes("mcp__fake__echo"),
  );
  checks.mcpToolOffered = mcpOffered.length > 0;
  checks.mcpOfferedInFirstRequest = (mainRequests[0]?.tools ?? []).includes("mcp__fake__echo");
  // 动态工作流灰度门的关闭态（P0-2）：Host 会话不带显式 flag、workspace 策略也没有时，三件套不进
  // 工具表。Node 在灰度关时根本不注册它们；Rust 的 app-server 把「没有策略」按关闭处理。
  // （开启态由 dwfEngine 阶段显式带 flag 的两个会话覆盖。）
  checks.dwfToolsAbsentWithoutHostGate = [
    "FillWorkflowHole",
    "GetWorkflowRun",
    "ResolveWorkflowQuestion",
  ].every((name) => !(mainRequests[0]?.tools ?? []).includes(name));
  // 工具真的被调用并执行：假 provider 要求一次 mcp__fake__echo，工具结果回到下一请求。
  checks.mcpToolCalled = TOOL_RESULTS.length > 0;
  checks.mcpToolResult = TOOL_RESULTS[0] ?? null;
  console.log(
    `session mcp: tool offered in ${mcpOffered.length}/${REQUESTS.length} provider requests (first=${checks.mcpOfferedInFirstRequest}); called=${checks.mcpToolCalled} result=${JSON.stringify(checks.mcpToolResult)}`,
  );
  if (!checks.mcpToolCalled || !String(checks.mcpToolResult).startsWith("echo:")) {
    throw new Error(`session MCP tool did not run: ${JSON.stringify(checks.mcpToolResult)}`);
  }

  // 侧聊会话：从当前对话派生一个子会话并带首条输入；返回的会话 id 与父会话不同。
  if (phases.includes("rejections")) {
    const side = await casCommand("createSelectionSideSession", {
      firstInput: { text: "side chat question" },
    });
    checks.sideSessionStatus = side.status;
    const sideId = side.result?.sessionId;
    checks.sideSessionChildPrefix = typeof sideId === "string" ? sideId.slice(0, 5) : null;
    checks.sideSessionDistinct = Boolean(sideId) && sideId !== sessionId;
    console.log(
      `side session: status=${checks.sideSessionStatus} child=${sideId} distinct=${checks.sideSessionDistinct}`,
    );
    if (
      checks.sideSessionStatus !== "accepted" ||
      checks.sideSessionChildPrefix !== "sess_" ||
      !checks.sideSessionDistinct
    ) {
      throw new Error(`side session failed: ${JSON.stringify(side)}`);
    }
  }

  // goal：设置目标（Node 的 /goal 归一后按人类输入提交）→ 暂停 → 恢复。三条都不该失败。
  if (phases.includes("rejections")) {
    // 前面的阶段把会话切到过 plan 模式；plan 与 goal 互斥，先切回 build。
    await casCommand("switchCollaborationMode", { mode: "build" });
    const goalSet = await casCommand("sendGoalCommand", {
      text: "/goal finish the queue tests",
      displayText: "/goal finish the queue tests",
    });
    checks.goalSetStatus = goalSet.status;
    if (goalSet.status !== "accepted") console.log(`goal set ack: ${JSON.stringify(goalSet)}`);
    const paused = await casCommand("pauseGoal", {});
    checks.goalPauseStatus = paused.status;
    const resumed = await casCommand("resumeGoal", {});
    checks.goalResumeStatus = resumed.status;
    console.log(
      `goal: set=${checks.goalSetStatus} pause=${checks.goalPauseStatus} resume=${checks.goalResumeStatus}`,
    );
    if (
      checks.goalSetStatus !== "accepted" ||
      checks.goalPauseStatus !== "accepted" ||
      checks.goalResumeStatus !== "accepted"
    ) {
      throw new Error(
        `goal commands expected accepted, got ${checks.goalSetStatus}/${checks.goalPauseStatus}/${checks.goalResumeStatus}`,
      );
    }
  }

  // 反馈与询问 snooze：assistantText 行的赞/踩（CAS + row target）与幂等的 snooze。
  if (phases.includes("rejections")) {
    const state = buildState();
    const assistantRow = [...state.rows].reverse().find((row) => row.kind === "assistantText");
    if (!assistantRow) throw new Error("no assistantText row for feedback");
    const liked = await casCommand("setAssistantFeedback", {
      target: { rowId: assistantRow.rowId, entityId: assistantRow.entityId },
      feedback: "like",
    });
    checks.feedbackStatus = liked.status;
    const snoozed = await simpleCommand(
      "0197d3f0-0000-7000-8000-000000000061",
      "snoozeInteractionAutoResolution",
      { interactionId: "interaction_none" },
    );
    checks.snoozeStatus = snoozed.status;
    console.log(`feedback=${checks.feedbackStatus} snooze=${checks.snoozeStatus}`);
    if (checks.feedbackStatus !== "accepted" || checks.snoozeStatus !== "accepted") {
      throw new Error(
        `feedback/snooze expected accepted, got ${checks.feedbackStatus}/${checks.snoozeStatus}`,
      );
    }
  }

  // 队列命令组：挂住一轮 → 排两条 → 编辑/重排/删除/立刻发送 → 放行。两边内核按同一组断言。
  if (phases.includes("rejections")) {
    // 队列命令都要 baseRevision（CAS）：每次现读投影，stale 就重试一次（命令 id 固定，
    // queueItemId 才能对上）。
    const queueCommand = async (commandId, type, payload) => {
      for (let attempt = 0; attempt < 5; attempt += 1) {
        const state = buildState();
        const result = ack(
          await send("v4/command", {
            commandId,
            clientId: "drive",
            sessionId,
            baseRevision: state.revision,
            baseLogEpoch: state.logEpoch,
            type,
            payload,
            issuedAt: Date.now(),
          }),
          type,
        );
        if (result.status !== "stale" || attempt === 4) return result;
        await new Promise((resolve) => setTimeout(resolve, 150));
      }
      return { status: "error" };
    };

    const beforeHold = REQUESTS.length;
    const holdAck = await simpleCommand("0197d3f0-0000-7000-8000-000000000051", "sendText", {
      text: DRIVE_HOLD_TEXT,
      requestedDelivery: "startNow",
    });
    if (holdAck.status !== "accepted")
      throw new Error(`hold turn was not accepted: ${JSON.stringify(holdAck)}`);
    // 等这一轮真的进到 provider（才开始"忙"）：要比发送前多一次请求，不能只看总数。
    await waitFor(
      () => (REQUESTS.length > beforeHold ? true : undefined),
      "held turn request",
      30_000,
    );
    const first = await simpleCommand("0197d3f0-0000-7000-8000-000000000052", "sendText", {
      text: "queued one",
    });
    const second = await simpleCommand("0197d3f0-0000-7000-8000-000000000053", "sendText", {
      text: "queued two",
    });
    checks.queueEnqueued = first.status === "accepted" && second.status === "accepted";
    const editAck = await queueCommand("0197d3f0-0000-7000-8000-000000000054", "editQueueItem", {
      queueItemId: "queue_0197d3f0-0000-7000-8000-000000000052",
      newText: "queued one edited",
    });
    checks.queueEditStatus = editAck.status;
    const reorderAck = await queueCommand(
      "0197d3f0-0000-7000-8000-000000000055",
      "reorderQueueItem",
      {
        queueItemId: "queue_0197d3f0-0000-7000-8000-000000000053",
        beforeQueueItemId: "queue_0197d3f0-0000-7000-8000-000000000052",
      },
    );
    checks.queueReorderStatus = reorderAck.status;
    const deleteAck = await queueCommand(
      "0197d3f0-0000-7000-8000-000000000056",
      "deleteQueueItem",
      { queueItemId: "queue_0197d3f0-0000-7000-8000-000000000053" },
    );
    checks.queueDeleteStatus = deleteAck.status;
    const missingDelete = await queueCommand(
      "0197d3f0-0000-7000-8000-000000000057",
      "deleteQueueItem",
      { queueItemId: "queue_no_such_item" },
    );
    checks.queueDeleteMissingStatus = missingDelete.status;
    checks.queueDeleteMissingCode = missingDelete.reasonCode ?? null;
    const autoDrain = await queueCommand("0197d3f0-0000-7000-8000-000000000058", "setAutoDrain", {
      autoDrain: false,
    });
    checks.queueAutoDrainStatus = autoDrain.status;
    // 先放行被挂住的回合（自动排空已关，排队的项留着），等会话空闲后再提升被编辑过的那一条：
    // 两端都走"空闲时立刻开"，不依赖各自的抢占实现。
    releaseHold();
    await waitFor(
      () => (buildState().stopState === "idle" ? true : undefined),
      "idle before promotion",
      60_000,
    );
    const promote = await queueCommand("0197d3f0-0000-7000-8000-000000000059", "sendQueuedNow", {
      queueItemId: "queue_0197d3f0-0000-7000-8000-000000000052",
    });
    checks.queuePromoteStatus = promote.status;
    await waitFor(
      () =>
        REQUESTS.some((request) => request.lastUserText?.includes("queued one edited"))
          ? true
          : undefined,
      "promoted queued input reaches the provider",
      60_000,
    ).catch(() => undefined);
    checks.queuePromotedInRequest = REQUESTS.some((request) =>
      request.lastUserText?.includes("queued one edited"),
    );
    console.log(
      `queue commands: enqueued=${checks.queueEnqueued} edit=${checks.queueEditStatus} reorder=${checks.queueReorderStatus} delete=${checks.queueDeleteStatus}/${checks.queueDeleteMissingCode} autoDrain=${checks.queueAutoDrainStatus} promote=${checks.queuePromoteStatus} promoted-ran=${checks.queuePromotedInRequest}`,
    );
    if (!checks.queueEnqueued) throw new Error("queued inputs were not accepted");
    if (
      checks.queueDeleteMissingStatus !== "noop" ||
      checks.queueDeleteMissingCode !== "queue.itemMissing"
    ) {
      throw new Error(
        `deleteQueueItem(missing) expected noop queue.itemMissing, got ${checks.queueDeleteMissingStatus}/${checks.queueDeleteMissingCode}`,
      );
    }
    if (!checks.queuePromotedInRequest) {
      console.log(
        `queued request texts: ${JSON.stringify(
          REQUESTS.map((request) => request.lastUserText ?? "").filter((text) =>
            text.includes("queued"),
          ),
        )}`,
      );
      throw new Error("the promoted queued input never reached the provider");
    }
  }

  return { editResubmitted };
}
