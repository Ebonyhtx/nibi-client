/**
 * 无头驱动 Rust app-server（Step 2 的第一次 Node/Rust 行为对照预演）。
 *
 *   node scripts/kernel-baseline/drive-rust-app-server.mjs [--keep] [--phases create,compact,fork,retry]
 *
 * 做法：隔离 HOME + 本地假 provider（与 collect-kernel-baseline.mjs 同款），起
 * `kernel/target/debug/nibi-rs.exe app-server --stdio`，按 LF-JSON 协议驱动：
 *   startup/storageState → v4/command createSession → sendText →（流式帧）→ turn 完成
 *   → compact → forkAssistant → retryTurn，每步断言 ACK。
 * 不写真实 ~/.nibi / ~/.nibi；不调用真实模型。
 */
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { runDwfEscalateAndHolePhases } from "./drive-dwf-escalate-hole-phases.mjs";
import { runDwfLifecyclePhases } from "./drive-dwf-lifecycle-phases.mjs";
import { runDwfPinAndRunsPhases } from "./drive-dwf-pin-runs-phases.mjs";
import { runHookReviewPhase } from "./drive-hook-review-phase.mjs";
import { runInteractionPhases } from "./drive-interaction-phases.mjs";
import { buildDriveProviderConfig, createDriveProviderMock } from "./drive-provider-mock.mjs";
import { runSessionHistoryPhases } from "./drive-session-history-phases.mjs";
import { runStoragePreparePhase } from "./storage-prepare-probe.mjs";

const repo = resolve(import.meta.dirname, "../..");
const args = process.argv.slice(2);
const keep = args.includes("--keep");
const kernel = (args.find((a) => a.startsWith("--kernel")) ?? "--kernel=rust").split("=")[1];
const isNode = kernel === "node";
const bin = isNode ? process.execPath : join(repo, "kernel/target/debug/nibi-rs.exe");
const binArgs = isNode
  ? [join(repo, "apps/nibi-cli/packages/cli/dist/nibi.cjs"), "app-server", "--stdio"]
  : ["app-server", "--stdio"];
// Rust 内核的用户根从 2026-10-29 起与 Node 共用 `~/.nibi`（nibi-platform `DOT_DIR`），
// 驱动脚本曾按旧 `.zcode` 落 provider_config.json，导致会话拿不到模型、整条对拍超时。
const dotDir = ".nibi";
// 设置页三项的执行探针（NIBI 2026-11 对齐）：
// - `NIBI_DRIVE_SHELL=git-bash` 让 user-execution 档给 Git Bash（默认给 cmd），
// - `NIBI_DRIVE_NATIVE_SEARCH=off` 让 materialization 档关掉增强 Find/Grep。
const shellDialect = process.env.NIBI_DRIVE_SHELL === "git-bash" ? "git-bash" : "cmd";
const gitBashPath = process.env.NIBI_DRIVE_GIT_BASH || "C:\\Program Files\\Git\\bin\\bash.exe";
const nativeSearchEnabled = process.env.NIBI_DRIVE_NATIVE_SEARCH !== "off";
const phases = (
  args.find((a) => a.startsWith("--phases")) ??
  "--phases=create,hookReview,rename,discardSharedContext,switchModel,switchMode,fork,edit,retry,compact,rejections,storagePrepare,permission,question,planApproval,permissionScope"
)
  .split("=")[1]
  .split(",");
// 冷恢复模式：`--resume=<sessionId>` 配上 `--home=<上一次的隔离目录>`，起一个新进程只做
// subscribe（带 additionalDirectories/resumeThoughtLevel）+ sendText，验证冷打开的恢复提示。
const resumeSession = args
  .find((a) => a.startsWith("--resume="))
  ?.split("=")
  .slice(1)
  .join("=");
const fixedHome = args
  .find((a) => a.startsWith("--home="))
  ?.split("=")
  .slice(1)
  .join("=");
// 会话级的 MCP 服务器（NIBI createSession.mcpServers）：一个只提供 echo 的 stdio 服务器。两边内核都
// 用同一个脚本，工具名 mcp__fake__echo；它出现在 provider 请求的 tools 里就证明"建会话 → 连上 → 进工具表"整链通。
const fakeMcpScript = join(import.meta.dirname, "fake-mcp-server.mjs");

if (!process.version.startsWith("v24")) {
  console.error(`warning: running on ${process.version}`);
}

const home = fixedHome ?? mkdtempSync(join(tmpdir(), "nibi-rust-drive-"));
const dataV2 = join(home, dotDir, "v2");
mkdirSync(dataV2, { recursive: true });
const workspace = join(home, "workspace");
mkdirSync(workspace, { recursive: true });
// 工作区钩子评审（NIBI 的 request/respond/revoke）：项目配置在 `.nibi/config.json`（两个内核同一个
// 发现规则）。开局就写：信任前它不运行，只在订阅会话时以 `workspaceHookAdmission` 提示待审。
if (phases.includes("hookReview")) {
  mkdirSync(join(workspace, ".nibi"), { recursive: true });
  writeFileSync(
    join(workspace, ".nibi", "config.json"),
    `${JSON.stringify(
      {
        hooks: {
          enabled: true,
          events: {
            PreToolUse: [
              { matcher: "Bash", hooks: [{ type: "command", command: "node guard.js" }] },
            ],
          },
        },
      },
      null,
      2,
    )}\n`,
  );
}
// 会话的附加工作目录（NIBI createSession.additionalDirectories）：环境段该列出它。
const extraDirectory = join(home, "extra-workspace");
mkdirSync(extraDirectory, { recursive: true });
writeFileSync(join(extraDirectory, "note.txt"), "extra directory note");
// 冷恢复时新加的附加目录：只出现在 resume 的 subscribe 参数里，能证明订阅提示被消费。
const resumeDirectory = join(home, "extra-resume");
mkdirSync(resumeDirectory, { recursive: true });
// 附件回放用的真实图片（1x1 PNG）：两个内核都从本机路径读，不再用假 ref。
const attachmentPath = join(home, "attachment.png");
const attachmentBytes = Buffer.from(
  "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c6360000000020001e221bc330000000049454e44ae426082",
  "hex",
);
writeFileSync(attachmentPath, attachmentBytes);

const providerMock = await createDriveProviderMock({
  workspace,
  extraDirectory,
  resumeDirectory,
});
const {
  REQUESTS,
  TOOL_RESULTS,
  releaseHold,
  releaseAmendHold,
  releasePinHold,
  state: providerState,
} = providerMock;
writeFileSync(
  join(dataV2, "provider_config.json"),
  JSON.stringify(buildDriveProviderConfig(providerMock.port), null, 2),
);

// ── 进程与协议 ──
const child = spawn(bin, binArgs, {
  cwd: workspace,
  env: {
    ...process.env,
    ...(isNode ? {} : { RUST_LOG: process.env.RUST_LOG ?? "debug" }),
    USERPROFILE: home,
    HOME: home,
    ...(isNode
      ? {
          NIBI_DATA_BASE_DIR: home,
          NIBI_STORAGE_DIR: join(home, dotDir),
          NIBI_SETTINGS_DIR: dataV2,
          NIBI_ENDPOINT_ORIGIN: "http://127.0.0.1:9",
        }
      : {
          NIBI_DATA_BASE_DIR: home,
          NIBI_STORAGE_DIR: join(home, dotDir),
          // 与 Node 分支同一个死端点：Rust 同样只按 NIBI 名解析服务地址，不能让对拍进程默认
          // 打到真实的 api.nibistudio.cn。
          NIBI_ENDPOINT_ORIGIN: "http://127.0.0.1:9",
          // DWF sidecar（路线 C）：设置后 Rust 内核才会注入引擎；没设时三条命令回 capabilityUnsupported。
          ...(process.env.NIBI_DWF_ENGINE_CMD
            ? { NIBI_DWF_ENGINE_CMD: process.env.NIBI_DWF_ENGINE_CMD }
            : {}),
        }),
  },
  stdio: ["pipe", "pipe", "pipe"],
});
let stderr = "";
child.stderr.on("data", (chunk) => (stderr += chunk));

const frames = [];
const notifications = [];
const pending = new Map();
let nextId = 1;
let buffer = "";

function send(method, params) {
  const id = nextId++;
  const line = JSON.stringify({ id, method, params });
  child.stdin.write(`${line}\n`);
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      pending.delete(id);
      reject(new Error(`timeout waiting for ${method} (id=${id})`));
    }, 60_000);
    pending.set(id, {
      resolve: (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      method,
    });
  });
}

function parseLine(line) {
  if (!line.trim()) return;
  let value;
  try {
    value = JSON.parse(line);
  } catch {
    console.error(`[non-json] ${line.slice(0, 200)}`);
    return;
  }
  // 内核 → Host 的反向请求：必须应答（Node 的 createSession 会反向问 runtime preferences）。
  if (value.method !== undefined && value.id !== undefined) {
    if (typeof value.method === "string" && value.method.startsWith("interaction/")) {
      // 交互类反向通道与 v4 `resolveInteraction` 竞速（interaction-response-race）：真实桌面不在这条
      // 通道上立刻作答，驱动也不作——否则立即的 -32601 会让竞速在 v4 应答到达前失败
      // （工具结果变成 "Permission request failed"）。挂住，等 v4 命令赢。
      return;
    }
    const reply =
      value.method === "session/requestRuntimePreferences"
        ? {
            result: {
              askUserQuestionAutoResolutionEnabled: true,
              memoryEnabled: false,
              nativeSearchEnhancementsEnabled: nativeSearchEnabled,
              toolSearchMode: "off",
              // `user-execution` 档才给集成终端 Shell（Node 的同一档位语义）；探针按 env 选 cmd / Git Bash。
              ...(value.params?.scope === "user-execution"
                ? {
                    integratedTerminalShell:
                      shellDialect === "git-bash"
                        ? {
                            mode: "shell",
                            dialect: "git-bash",
                            id: "git-bash:probe",
                            label: "Git Bash",
                            path: gitBashPath,
                          }
                        : {
                            mode: "shell",
                            dialect: "cmd",
                            id: "cmd:probe",
                            label: "CMD",
                            path: process.env.ComSpec || "cmd.exe",
                          },
                  }
                : {}),
            },
          }
        : { error: { code: -32601, message: `drive: ${value.method} not supported` } };
    child.stdin.write(`${JSON.stringify({ id: value.id, ...reply })}
`);
    return;
  }
  if (value.method !== undefined && value.id === undefined) {
    notifications.push(value);
    if (value.method === "v4/conversation/frame") {
      frames.push(value.params);
    }
    return;
  }
  if (value.id !== undefined && value.method === undefined && pending.has(value.id)) {
    const entry = pending.get(value.id);
    pending.delete(value.id);
    entry.resolve(value);
    return;
  }
  console.error(`[unmatched] ${line.slice(0, 200)}`);
}

child.stdout.on("data", (chunk) => {
  buffer += chunk;
  const lines = buffer.split(/\r?\n/);
  buffer = lines.pop() ?? "";
  for (const line of lines) parseLine(line);
});

const exit = new Promise((resolve) => child.on("close", (code) => resolve(code)));

async function waitFor(predicate, label, timeoutMs = 30_000) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const found = await predicate();
    if (found !== undefined && found !== false) return found;
    if (Date.now() > deadline) {
      throw new Error(
        `timeout waiting for ${label}; frames=${frames.length} notifications=${notifications.length}`,
      );
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
}

function ack(value, label) {
  if (value.error) {
    throw new Error(`${label} got error: ${JSON.stringify(value.error)}`);
  }
  return value.result;
}

let editResubmitted = false;
const checks = {};
const journalDbPath = join(home, dotDir, "cli", "db", "db.sqlite");
try {
  // 1) startup/storageState：等 ready（先来的是 checking）
  const startup = await waitFor(
    () =>
      notifications.find((n) => n.method === "startup/storageState" && n.params.phase === "ready"),
    "startup/storageState ready",
  );
  checks.startupMs = startup.params.elapsedMs;
  console.log(`startup: ready elapsed=${startup.params.elapsedMs}ms`);

  if (resumeSession) {
    // 冷恢复：不建会话，直接订阅一个持久化会话（带两个恢复提示），发一条输入看环境段。
    const sub = await send("v4/conversation/subscribe", {
      topic: `conversation/${resumeSession}`,
      connectionId: "drive",
      visibility: "foreground",
      clientMode: "desktop-continuous",
      workspace: { workspaceKey: workspace, workspacePath: workspace },
      additionalDirectories: [resumeDirectory],
      resumeThoughtLevel: "enabled",
    });
    if (!sub.result?.ack) throw new Error(`cold subscribe failed: ${JSON.stringify(sub)}`);
    console.log(`cold subscribe: ${JSON.stringify(sub.result.ack).slice(0, 120)}`);
    const ackSend = await send("v4/command", {
      commandId: "0197d3f0-0000-7000-8000-000000000041",
      clientId: "drive",
      sessionId: resumeSession,
      type: "sendText",
      payload: { text: "after cold resume" },
      issuedAt: Date.now(),
    });
    console.log(`resume sendText ack: ${JSON.stringify(ackSend)}`);
    console.log(`resume frames: ${frames.length}`);
    // 不能拿重放的历史帧当"回复"：等一个**新的** provider 请求（快照里本来就有上一轮的
    // RUST-DRIVE-REPLY）。
    await waitFor(
      () => (REQUESTS.length > 0 ? true : undefined),
      "a model request after cold resume",
      60_000,
    );
    checks.resumeAdditionalDir = REQUESTS.some((request) => request.mentionsExtraDir);
    checks.resumeReplied = REQUESTS.length > 0;
    console.log(
      `cold resume: replied=${checks.resumeReplied} resume-dir-in-prompt=${checks.resumeAdditionalDir}`,
    );
    if (!checks.resumeReplied) throw new Error("cold resume produced no reply");
    if (!checks.resumeAdditionalDir) {
      throw new Error("the subscribe additionalDirectories hint never reached the prompt");
    }
    // NIBI_DRIVE_DUMP_SNAPSHOT=1：把冷投影快照里的行打成 (kind, origin, executionKind, state,
    // activeMs, workflowLaunch.runId)——controlOnly 冷面的开发期对拍用（只读快照帧，不掺后续增量）。
    if (process.env.NIBI_DRIVE_DUMP_SNAPSHOT) {
      const snapshot = frames
        .map((frame) => frame.frame?.payload)
        .filter((payload) => payload?.kind === "snapshot")
        .map((payload) => payload.snapshot)[0];
      const rows = snapshot?.rows?.window ?? [];
      console.log(
        `cold rows: ${JSON.stringify(
          rows.map((row) => [
            row.kind,
            row.origin,
            row.executionKind,
            row.state,
            row.activeMs ?? null,
            row.workflowLaunch?.runId ?? null,
          ]),
        )}`,
      );
    }

    console.log(
      `RESULT:${JSON.stringify({ kernel, checks, metrics: { providerRequests: REQUESTS.length } })}`,
    );
    console.log("PHASES OK");
    throw { done: true };
  }

  // 2) createSession（带 firstInput）
  const ack1 = ack(
    await send("v4/command", {
      commandId: "0197d3f0-0000-7000-8000-000000000001",
      clientId: "drive",
      sessionId: null,
      type: "createSession",
      payload: {
        workspaceId: workspace,
        // 附加工作目录：环境段要列出它（判决链也按它放行工作区之外的路径）。
        additionalDirectories: [extraDirectory],
        firstInput: { text: "hello rust kernel", mode: "yolo" },
        // 会话级 MCP：两边内核都该连上并在首发请求前把工具放进工具表（Node 的实现是 runtimeConfig.mcp）。
        mcpServers: [
          {
            name: "fake",
            command: process.execPath,
            args: [fakeMcpScript],
            env: [],
            alwaysLoad: true,
          },
        ],
      },
      issuedAt: Date.now(),
    }),
    "createSession",
  );
  const sessionId = ack1.result?.sessionId;
  if (!sessionId)
    throw new Error(`createSession result missing sessionId: ${JSON.stringify(ack1)}`);
  checks.createSessionPrefix = sessionId.slice(0, 5);
  console.log(`createSession: ${sessionId}`);

  // 2.4) 订阅会话主题（Host 正常流程：订阅后泵才会发帧）
  const sub = await send("v4/conversation/subscribe", {
    topic: `conversation/${sessionId}`,
    connectionId: "drive",
    visibility: "foreground",
    clientMode: "desktop-continuous",
  });
  const epoch = sub.result?.epoch;
  console.log(`subscribe: sub=${sub.result?.subscription} epoch=${epoch}`);

  // 2.5) sendText
  const send1 = await send("v4/command", {
    commandId: "0197d3f0-0000-7000-8000-00000000000a",
    clientId: "drive",
    sessionId,
    type: "sendText",
    payload: { text: "hello rust kernel" },
    issuedAt: Date.now(),
  });
  console.log(`sendText ack: ${JSON.stringify(send1)}`);

  // 3) 等 assistant 回复（假 provider 即时返回）
  //
  // 不能只搜帧里的 RUST-DRIVE-REPLY：标题生成请求也拿到同一句默认回复，`meta.title` 会先把它带进
  // 帧；Rust 从 M6 起会先流式发标题请求，于是"回复可见"会在主回合的 provider 请求之前就成立，
  // 后续 additionalDirectories 断言读到的是标题请求。这里只认真正的 assistantText 行。
  const assistantReplyRow = () => {
    const rowsById = new Map();
    for (const frame of frames) {
      const payload = frame.frame?.payload ?? {};
      if (payload.kind === "snapshot") {
        for (const row of payload.snapshot?.rows?.window ?? []) rowsById.set(row.rowId, row);
      }
      for (const delta of payload.deltas ?? []) {
        if (delta.op === "row.removed") {
          const from = delta.fromRowId ?? 0;
          for (const key of Array.from(rowsById.keys())) if (key >= from) rowsById.delete(key);
        } else if (delta.op === "row.appended" || delta.op === "row.upserted") {
          rowsById.set(delta.row.rowId, { ...rowsById.get(delta.row.rowId), ...delta.row });
        }
      }
    }
    return [...rowsById.values()].find(
      (row) => row.kind === "assistantText" && String(row.text ?? "").includes("RUST-DRIVE-REPLY"),
    );
  };
  await waitFor(() => assistantReplyRow(), "assistant reply row", 60_000);
  checks.sendTextStatus = send1.result?.status;
  checks.additionalDirInPrompt = REQUESTS.some((request) => request.mentionsExtraDir);
  // NIBI 设置页「工具搜索 = 关闭」：Host 的 runtime preferences 里 toolSearchMode=off，内核必须
  // 不发 ToolSearch、全部工具内联（Node 的同一档位语义）。
  checks.toolSearchOffRemovesTool = REQUESTS.every(
    (request) => !request.tools.includes("ToolSearch"),
  );
  console.log(
    `sendText: assistant reply visible, frames=${frames.length}; extra dir in prompt=${checks.additionalDirInPrompt}; tool-search-off=${checks.toolSearchOffRemovesTool}`,
  );
  if (!checks.additionalDirInPrompt) {
    throw new Error("createSession.additionalDirectories never reached the prompt");
  }
  if (!checks.toolSearchOffRemovesTool) {
    throw new Error("toolSearchMode=off still sent ToolSearch to the provider");
  }

  // 上下文分项：每轮结束时 Rust 用自己的 /context 分析器发 contextWindow.breakdown。
  const breakdownOf = () => {
    for (const frame of frames) {
      for (const delta of frame.frame?.payload?.deltas ?? []) {
        const breakdown = delta.patch?.usage?.contextWindow?.breakdown;
        if (Array.isArray(breakdown) && breakdown.length > 0) return breakdown;
      }
    }
    return undefined;
  };
  const breakdown = await waitFor(breakdownOf, "a context usage breakdown", 10_000);
  checks.contextBreakdownSources = [...new Set(breakdown.map((item) => item.source))];
  console.log(`context breakdown: ${checks.contextBreakdownSources.join(",")}`);

  // 3.1) 集成终端 Shell 探针：新会话的 user-execution 档给 cmd，模型跑一条 Bash 工具命令。
  const shellAck = ack(
    await send("v4/command", {
      commandId: "0197d3f0-0000-7000-8000-00000000000b",
      clientId: "drive",
      sessionId: null,
      type: "createSession",
      payload: {
        workspaceId: workspace,
        firstInput: { text: "SHELL-PROBE", mode: "yolo" },
      },
      issuedAt: Date.now(),
    }),
    "createSession(shell probe)",
  );
  const shellSessionId = shellAck.result?.sessionId;
  if (!shellSessionId) {
    throw new Error(`shell probe createSession missing sessionId: ${JSON.stringify(shellAck)}`);
  }
  await send("v4/conversation/subscribe", {
    topic: `conversation/${shellSessionId}`,
    connectionId: "drive",
    visibility: "foreground",
    clientMode: "desktop-continuous",
  });
  await waitFor(
    () => TOOL_RESULTS.some((text) => text.includes("CMD-PROBE")),
    "the cmd shell probe result",
    60_000,
  );
  checks.cmdShellProbe = true;
  console.log("shell probe: the Bash tool ran through the user-selected cmd.exe");

  // 3.2) 增强 Find/Grep 探针（只在 Git Bash 下有意义）：`type grep` 是函数（内嵌 ugrep）还是系统二进制。
  if (shellDialect === "git-bash") {
    const nativeAck = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-00000000000c",
        clientId: "drive",
        sessionId: null,
        type: "createSession",
        payload: {
          workspaceId: workspace,
          firstInput: { text: "NATIVE-SEARCH-PROBE", mode: "yolo" },
        },
        issuedAt: Date.now(),
      }),
      "createSession(native search probe)",
    );
    const nativeSessionId = nativeAck.result?.sessionId;
    if (!nativeSessionId) {
      throw new Error(
        `native search probe createSession missing sessionId: ${JSON.stringify(nativeAck)}`,
      );
    }
    await send("v4/conversation/subscribe", {
      topic: `conversation/${nativeSessionId}`,
      connectionId: "drive",
      visibility: "foreground",
      clientMode: "desktop-continuous",
    });
    const probe = await waitFor(
      () => TOOL_RESULTS.find((text) => text.includes("NATIVE-SEARCH-MARKER")),
      "the native search probe result",
      60_000,
    );
    const isFunction = probe.includes("grep is a function");
    checks.nativeSearchProbeIsFunction = isFunction;
    checks.nativeSearchMatchesSetting = isFunction === nativeSearchEnabled;
    console.log(
      `native search probe: enabled=${nativeSearchEnabled} grep-is-function=${isFunction}`,
    );
    if (!checks.nativeSearchMatchesSetting) {
      throw new Error(
        `nativeSearchEnhancementsEnabled=${nativeSearchEnabled} but the Bash prelude ${isFunction ? "wrapped" : "did not wrap"} grep`,
      );
    }
  }

  // 轻量回放：snapshot.rows + deltas（row.appended / row.upserted / state.updated.patch）。
  // topic 给定时只回放该会话主题的帧（多会话的行 rowId 各自从头编号，不能混进一张 Map）。
  const buildState = (topic = null) => {
    let logEpoch = null;
    let revision = 0;
    let stopState = null;
    let pendingInteractions = [];
    let workspaceHookAdmission = null;
    let sharedContextImport = null;
    const rows = new Map();
    for (const frame of frames) {
      if (topic && (frame.topic ?? frame.frame?.topic) !== topic) continue;
      const payload = frame.frame?.payload ?? {};
      if (payload.kind === "snapshot") {
        const snap = payload.snapshot ?? {};
        if (logEpoch !== null && snap.logEpoch && snap.logEpoch !== logEpoch) {
          rows.clear();
        }
        logEpoch = snap.logEpoch ?? logEpoch;
        revision = snap.revision ?? revision;
        pendingInteractions = snap.pendingInteractions ?? [];
        workspaceHookAdmission = snap.workspaceHookAdmission ?? null;
        sharedContextImport = snap.sharedContextImport ?? null;
        for (const row of snap.rows?.window ?? []) rows.set(row.rowId, row);
      } else if (payload.kind === "deltas") {
        for (const delta of payload.deltas ?? []) {
          if (delta.op === "row.removed") {
            const from = delta.fromRowId ?? 0;
            for (const key of Array.from(rows.keys())) {
              if (key >= from) rows.delete(key);
            }
          }
          if (delta.patch?.control?.stopState) stopState = delta.patch.control.stopState;
          if (delta.patch?.availability)
            stopState = delta.patch.availability?.stopState ?? stopState;
          if (delta.op === "row.appended") {
            rows.set(delta.row.rowId, { ...rows.get(delta.row.rowId), ...delta.row });
          } else if (delta.op === "row.upserted") {
            rows.set(delta.row.rowId, { ...rows.get(delta.row.rowId), ...delta.row });
          } else if (delta.op === "state.updated" && delta.patch) {
            if (Number.isFinite(delta.patch.revision)) revision = delta.patch.revision;
            if (delta.patch.meta?.logEpoch) logEpoch = delta.patch.meta.logEpoch;
            if (delta.patch.pendingInteractions) {
              pendingInteractions = delta.patch.pendingInteractions;
            }
            if ("workspaceHookAdmission" in delta.patch) {
              workspaceHookAdmission = delta.patch.workspaceHookAdmission;
            }
            if ("sharedContextImport" in delta.patch) {
              sharedContextImport = delta.patch.sharedContextImport;
            }
          }
        }
      }
    }
    return {
      logEpoch,
      revision,
      stopState,
      rows: [...rows.values()],
      pendingInteractions,
      workspaceHookAdmission,
      sharedContextImport,
    };
  };
  // 4) compact
  if (phases.includes("compact") && (editResubmitted || !phases.includes("edit"))) {
    await waitFor(
      () => {
        const built = buildState();
        return built.stopState === "idle" ? true : undefined;
      },
      "phase idle before compact",
      60_000,
    );
    const ack2 = ack(
      await send("v4/command", {
        commandId: "0197d3f0-0000-7000-8000-000000000002",
        clientId: "drive",
        sessionId,
        type: "compact",
        payload: {},
        issuedAt: Date.now(),
      }),
      "compact",
    );
    if (ack2.status !== "accepted")
      throw new Error(`compact status=${ack2.status}: ${ack2.reasonCode} ${ack2.message}`);
    console.log(`compact: accepted`);
  }

  // 5/6) forkAssistant + retryTurn：CAS stale 就地重试（协议设计的用法）。
  let rowTargetSeq = 0;
  const rowTargetCommand = async (type) => {
    for (let attempt = 0; ; attempt += 1) {
      rowTargetSeq += 1;
      const commandId = `0197d3f0-0000-7000-8000-${String(rowTargetSeq).padStart(12, "0")}`;
      // 权威目标解析（与 Node 的 projection resolver 同构）：只取 assistantResponseId
      // 已在 transcript 里的最后一行——rewind 切掉的旧行/流式中未结算的行都不选。
      await new Promise((resolve) => setTimeout(resolve, 200));
      const legacy = await send("session/read", { sessionId });
      // Node 同构：目标行从 transcript 的消息列表直接解析（不经投影 rows），
      // 因为 rewind 后投影可能还没重放（HistoryRewritten → 新 snapshot 的链路未通）。
      const messages = legacy.result?.messages ?? [];
      const lastAssistant = [...messages]
        .reverse()
        .find((message) => message.info?.role === "assistant");
      if (!lastAssistant) {
        if (attempt < 10) {
          await new Promise((resolve) => setTimeout(resolve, 200));
          continue;
        }
        throw new Error(`no committed assistant message for ${type}`);
      }
      const assistantId = lastAssistant.info.messageId;
      // 从投影行里找 entityId（rowId 用于 CAS envelope）；
      // 找不到就合成一个（kernel 的 retry_target 按消息 id 定位，rowId 只过 schema 校验）。
      const state = buildState();
      const row = [...state.rows]
        .reverse()
        .find((candidate) => candidate.assistantResponseId === assistantId) ?? {
        rowId: 9999,
        entityId: assistantId,
        assistantResponseId: assistantId,
      };
      const ackResult = ack(
        await send("v4/command", {
          commandId,
          clientId: "drive",
          sessionId,
          baseRevision: state.revision,
          baseLogEpoch: state.logEpoch,
          type,
          payload: { target: { rowId: row.rowId, entityId: row.entityId } },
          issuedAt: Date.now(),
        }),
        type,
      );
      if ((ackResult.status === "stale" || ackResult.status === "duplicate") && attempt < 4) {
        await new Promise((resolve) => setTimeout(resolve, 150));
        continue;
      }
      if (ackResult.status !== "accepted") {
        throw new Error(
          `${type} ${ackResult.status}: ${ackResult.reasonCode} ${ackResult.message} raw=${JSON.stringify(ackResult)}`,
        );
      }
      return ackResult;
    }
  };
  // 通用命令发送（非 CAS 命令用；CAS/stale 重试走 rowTargetCommand）
  const simpleCommand = async (commandId, type, payload, sessionIdArg = sessionId) => {
    const ackResult = ack(
      await send("v4/command", {
        commandId,
        clientId: "drive",
        sessionId: sessionIdArg,
        type,
        payload,
        issuedAt: Date.now(),
      }),
      type,
    );
    return ackResult;
  };

  if (phases.includes("hookReview")) {
    await runHookReviewPhase({
      sessionId,
      workspace,
      home,
      dotDir,
      checks,
      simpleCommand,
      waitFor,
      buildState,
    });
  }

  await runDwfLifecyclePhases({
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
  });

  await runDwfEscalateAndHolePhases({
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
  });

  if (phases.includes("storagePrepare")) {
    await runStoragePreparePhase({ bin, binArgs, isNode, home, dotDir, checks });
  }

  if (phases.includes("rename")) {
    const ackR = await simpleCommand("0197d3f0-0000-7000-8000-000000000010", "renameSession", {
      title: "drive-renamed",
    });
    checks.renameStatus = ackR.status;
    if (ackR.status !== "accepted")
      throw new Error(`renameSession ${ackR.status}: ${ackR.reasonCode}`);
    const title = await waitFor(() => {
      const state = buildState();
      return JSON.stringify(state.rows).includes("drive-renamed") ||
        JSON.stringify(frames).includes("drive-renamed")
        ? true
        : undefined;
    }, "renamed title in projection");
    console.log(`renameSession: accepted, title visible=${title}`);
  }

  await runDwfPinAndRunsPhases({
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
  });

  const historyOutcome = await runSessionHistoryPhases({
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
  });
  editResubmitted = historyOutcome.editResubmitted;

  await runInteractionPhases({
    phases,
    workspace,
    journalDbPath,
    checks,
    send,
    ack,
    waitFor,
    buildState,
    TOOL_RESULTS,
  });

  console.log(
    `RESULT:${JSON.stringify({
      kernel,
      checks,
      metrics: {
        providerRequests: REQUESTS.length,
        frames: frames.length,
        notifications: notifications.length,
      },
    })}`,
  );
  console.log(`provider requests: ${REQUESTS.length}`);
  if (process.env.NIBI_DRIVE_DUMP_STDERR === "1") {
    console.error(`stderr:\n${stderr}`);
    console.error(`notifications: ${notifications.map((n) => n.method).join(", ")}`);
  }
  console.log(
    `final state: ${JSON.stringify(
      (() => {
        const st = buildState();
        return {
          logEpoch: st.logEpoch,
          revision: st.revision,
          stopState: st.stopState,
          rows: st.rows.map((r) => ({
            rowId: r.rowId,
            kind: r.kind,
            state: r.state,
            assistantResponseId: r.assistantResponseId,
          })),
        };
      })(),
    )}`,
  );
  console.log("PHASES OK");
} catch (error) {
  // 冷恢复分支用 `{ done: true }` 提前结束，不算失败。
  if (error?.done === true) {
    // 正常收尾（finally 负责关子进程）。
  } else {
    console.error(
      "FAILED: " +
        error.message +
        String(error.stack ?? "")
          .split(String.fromCharCode(10))
          .slice(0, 8)
          .join(String.fromCharCode(10)),
    );

    console.error(`stderr tail:\n${stderr.split(/\r?\n/).slice(-12).join("\n")}`);
    console.error(`notifications: ${notifications.map((n) => n.method).join(", ")}`);
    process.exitCode = 1;
  }
} finally {
  child.stdin.end();
  child.kill();
  providerMock.close();
  await exit;
  if (!keep) {
    // 隔离目录留 temp 自清理；--keep 时打印路径
  } else {
    console.log(`home: ${home}`);
  }
}
