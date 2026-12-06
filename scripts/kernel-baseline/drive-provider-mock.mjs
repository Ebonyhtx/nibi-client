import { createServer } from "node:http";
import { join } from "node:path";

export const DRIVE_HOLD_TEXT = "hold this turn";
export const DRIVE_AMEND_HOLD_TEXT = "hold amend turn";
export const DRIVE_PIN_HOLD_TEXT = "hold pin turn";
export const DRIVE_ESCALATE_TEXT = "escalate this turn";
export const DRIVE_ESCALATE_ANSWER = "drive escalation answer";
export const DRIVE_PERMISSION_TEXT = "ask permission for the probe";
export const DRIVE_QUESTION_TEXT = "ask the user a question";
export const DRIVE_QUESTION_ANSWER = "Blue";
export const DRIVE_PLAN_TEXT = "show me the plan";
export const DRIVE_MCP_TOOL = "mcp__fake__echo";

function textOf(content) {
  if (typeof content === "string") return content;
  if (Array.isArray(content)) {
    return content.map((part) => (typeof part === "string" ? part : (part?.text ?? ""))).join("");
  }
  return content === undefined || content === null ? "" : JSON.stringify(content);
}

function sendChunkedSse(res, delta, finishReason) {
  res.write(
    `data: ${JSON.stringify({
      choices: [{ delta, index: 0 }],
      id: "drive",
      object: "chat.completion.chunk",
    })}\n\n`,
  );
  res.write(
    `data: ${JSON.stringify({
      choices: [{ delta: {}, finish_reason: finishReason, index: 0 }],
      id: "drive",
      object: "chat.completion.chunk",
    })}\n\n`,
  );
  res.write("data: [DONE]\n\n");
  res.end();
}

function sendToolCallSse(res, { id, name, args }) {
  sendChunkedSse(
    res,
    {
      role: "assistant",
      tool_calls: [
        {
          index: 0,
          id,
          type: "function",
          function: {
            name,
            arguments: typeof args === "string" ? args : JSON.stringify(args),
          },
        },
      ],
    },
    "tool_calls",
  );
}

export function buildDriveProviderConfig(port) {
  return {
    schemaVersion: 1,
    config: {
      providerOrder: ["drive-fake"],
      providerConfigRules: {
        providerRules: [
          {
            providerId: "drive-fake",
            providerName: "Drive Fake",
            config: {
              group: "standard-personal",
              access: { type: "api-key", apiKey: "fake-key" },
              api: { type: "openai-chat-completions", baseUrl: `http://127.0.0.1:${port}/v1` },
              personalModelIds: ["fake-model", "fake-model-b"],
              modelOrder: ["fake-model", "fake-model-b"],
            },
          },
        ],
      },
      modelConfigRules: {
        providerModelRules: [
          {
            modelId: "fake-model",
            providerId: "drive-fake",
            config: {
              enabled: true,
              properties: {
                contextWindow: 200000,
                // 视觉模型：附件回放要求图片真的进请求（否则内核按 model.md §10.5 换成占位文字）。
                inputFormat: { supportsImage: true, supportsPdf: true },
                supportsToolCall: true,
                supportsJsonSchemaOutput: true,
                supportsNativeWebSearch: false,
                supportsMidConversationSystem: true,
                requiresMfjsToolSchema: false,
              },
              optionSpecs: {
                maxOutputTokens: { max: 128000 },
                reasoningLevel: { values: ["disabled", "enabled"], map: "{}" },
              },
            },
          },
          // amend 探针的第二个模型：修订只改子代理模型时，actor 的 provider 请求必须切到它
          // （这是「run 级 subagentModel 真进了 actor 轮」的唯一端到端证据）。
          {
            modelId: "fake-model-b",
            providerId: "drive-fake",
            config: {
              enabled: true,
              properties: {
                contextWindow: 200000,
                supportsToolCall: true,
                supportsJsonSchemaOutput: true,
                supportsNativeWebSearch: false,
                supportsMidConversationSystem: true,
                requiresMfjsToolSchema: false,
              },
              optionSpecs: {
                maxOutputTokens: { max: 128000 },
                reasoningLevel: { values: ["disabled", "enabled"], map: "{}" },
              },
            },
          },
        ],
        manualProviderModelRules: [],
      },
      defaultModelSelection: { providerId: "drive-fake", modelId: "fake-model" },
    },
  };
}

export async function createDriveProviderMock({ workspace, extraDirectory, resumeDirectory }) {
  const REQUESTS = [];
  const TOOL_RESULTS = [];
  const T0 = Date.now();

  let releaseHold = () => {};
  const holdGate = new Promise((resolve) => {
    releaseHold = resolve;
  });
  let releaseAmendHold = () => {};
  const amendHoldGate = new Promise((resolve) => {
    releaseAmendHold = resolve;
  });
  let releasePinHold = () => {};
  const pinHoldGate = new Promise((resolve) => {
    releasePinHold = resolve;
  });

  const state = {
    escalationRaised: false,
    escalationResolved: false,
    escalationAnswered: false,
    escalationQid: null,
    inspectRunId: null,
    inspectAttempt: 0,
    holeFillStage: "idle", // idle → skill-emitted → done
    holeFillText: null,
    holeFillCompileFailed: null,
  };

  const server = createServer((req, res) => {
    let raw = "";
    req.on("data", (chunk) => (raw += chunk));
    req.on("end", async () => {
      let parsed = null;
      try {
        parsed = JSON.parse(raw);
      } catch {}
      const messages = Array.isArray(parsed?.messages) ? parsed.messages : [];
      const tools = Array.isArray(parsed?.tools)
        ? parsed.tools.map((tool) => tool?.function?.name ?? tool?.name ?? null)
        : [];
      const hasImage = messages.some((message) => {
        const content = message.content;
        if (!Array.isArray(content)) return false;
        return content.some(
          (part) => part?.type === "image_url" || part?.type === "image" || part?.image_url,
        );
      });
      const toolMessages = messages.filter((message) => message.role === "tool");
      const toolResult = toolMessages.length
        ? textOf(toolMessages[toolMessages.length - 1].content)
        : null;
      if (toolResult !== null) TOOL_RESULTS.push(toolResult);
      // 补全结果的捕获（dwfHole）：技能结果到达时 stage 还是 skill-emitted，不会误捕技能正文里
      // 引述的同款句子。
      if (toolResult !== null && toolResult.includes("The fill joined run")) {
        state.holeFillText = toolResult;
      }
      if (
        state.holeFillStage === "done" &&
        toolResult !== null &&
        toolResult.includes("The effective script does not compile")
      ) {
        state.holeFillCompileFailed = toolResult;
      }
      // 按文本比较：JSON 里的反斜杠会转义，直接 includes 路径会永远为假。
      const messageText = messages
        .map((message) =>
          typeof message.content === "string"
            ? message.content
            : (message.content ?? [])
                .map((part) => (typeof part?.text === "string" ? part.text : ""))
                .join(" "),
        )
        .join(" ");
      const mentionsExtraDir =
        messageText.includes(extraDirectory) || messageText.includes(resumeDirectory);
      REQUESTS.push({
        at: Date.now(),
        path: req.url,
        model: parsed?.model ?? null,
        tools,
        hasImage,
        mentionsExtraDir,
        lastUserText: messages
          .filter((message) => message.role === "user")
          .map((message) => textOf(message.content))
          .join(" ")
          .slice(-400),
      });
      if (process.env.NIBI_DRIVE_DEBUG === "1") {
        const system = messages.find((m) => m.role === "system")?.content;
        const systemText = textOf(system);
        const lastUser = [...messages].reverse().find((message) => message.role === "user");
        const lastShape = Array.isArray(lastUser?.content)
          ? lastUser.content.map((part) => `${part?.type}:${String(part?.text ?? "").slice(0, 40)}`)
          : [String(lastUser?.content ?? "").slice(0, 40)];
        console.error(
          `provider request #${REQUESTS.length} at+${Date.now() - T0}ms: model=${parsed?.model ?? "?"} tools=${tools.length} workflowTools=${JSON.stringify(tools.filter((name) => /workflow|escalate/i.test(String(name))))} mcp=${tools.includes(DRIVE_MCP_TOOL)} resolveTool=${tools.includes("ResolveWorkflowQuestion")} roles=${messages.map((m) => m.role).join(",")} image=${hasImage} lastUser=${JSON.stringify(lastShape)} system=${JSON.stringify(systemText.slice(0, 40))} escalation=${messageText.includes("<workflow-escalation>")} toolResult=${JSON.stringify(toolResult?.slice(0, 160))}`,
        );
      }
      const lastUserText = (() => {
        const lastUser = [...messages].reverse().find((message) => message.role === "user");
        return textOf(lastUser?.content).trim();
      })();
      if (lastUserText.includes(DRIVE_HOLD_TEXT)) await holdGate;
      if (lastUserText.includes(DRIVE_AMEND_HOLD_TEXT)) await amendHoldGate;
      if (lastUserText.includes(DRIVE_PIN_HOLD_TEXT)) await pinHoldGate;

      res.writeHead(200, { "Content-Type": "text/event-stream; charset=utf-8" });

      if (
        toolResult === null &&
        lastUserText.includes(DRIVE_ESCALATE_TEXT) &&
        tools.includes("escalate")
      ) {
        state.escalationRaised = true;
        sendToolCallSse(res, {
          id: "call_drive_escalate_1",
          name: "escalate",
          args: {
            question: "What should I return for the probe?",
            context: "I have nothing else to go on.",
          },
        });
        return;
      }
      if (lastUserText.includes("inspect the run") && state.inspectRunId !== null) {
        state.inspectAttempt += 1;
        sendToolCallSse(res, {
          id: `call_drive_inspect_${state.inspectAttempt}`,
          name: "GetWorkflowRun",
          args: { run_id: state.inspectRunId },
        });
        return;
      }
      if (toolResult === null && lastUserText.includes(DRIVE_PERMISSION_TEXT)) {
        sendToolCallSse(res, {
          id: "call_drive_permission_1",
          name: "Write",
          args: {
            file_path: join(workspace, "permission-probe.txt"),
            content: "permission probe\n",
          },
        });
        return;
      }
      if (toolResult === null && lastUserText.includes(DRIVE_QUESTION_TEXT)) {
        sendToolCallSse(res, {
          id: "call_drive_question_1",
          name: "AskUserQuestion",
          args: {
            questions: [
              {
                question: "Which color should the probe use?",
                header: "Color",
                options: [
                  { label: "Blue", description: "Use blue." },
                  { label: "Green", description: "Use green." },
                ],
                multiSelect: false,
              },
            ],
          },
        });
        return;
      }
      if (toolResult === null && lastUserText.includes(DRIVE_PLAN_TEXT)) {
        sendToolCallSse(res, {
          id: "call_drive_plan_1",
          name: "ExitPlanMode",
          args: { plan: "# plan\n\n1. do the thing" },
        });
        return;
      }
      if (toolResult === null && messageText.includes("<workflow-escalation>")) {
        const qid = /<question-id>([^<]+)<\/question-id>/u.exec(messageText)?.[1] ?? "";
        state.escalationQid = qid;
        state.escalationResolved = qid.length > 0;
        sendToolCallSse(res, {
          id: "call_drive_resolve_1",
          name: "ResolveWorkflowQuestion",
          args: { question_id: qid, answer: DRIVE_ESCALATE_ANSWER },
        });
        return;
      }
      if (toolResult !== null && toolResult.includes(DRIVE_ESCALATE_ANSWER)) {
        state.escalationAnswered = true;
      }
      if (messageText.includes("<workflow-hole>") && state.holeFillStage !== "done") {
        const holeRunId = /<run-id>([^<]+)<\/run-id>/u.exec(messageText)?.[1] ?? "";
        const holeId = /<hole-id>([^<]+)<\/hole-id>/u.exec(messageText)?.[1] ?? "";
        if (state.holeFillStage !== "skill-emitted") {
          state.holeFillStage = "skill-emitted";
          sendToolCallSse(res, {
            id: "call_drive_skill_1",
            name: "Skill",
            args: { skill: "dynamic-workflows" },
          });
          return;
        }
        state.holeFillStage = "done";
        sendToolCallSse(res, {
          id: "call_drive_fill_1",
          name: "FillWorkflowHole",
          args: {
            run_id: holeRunId,
            hole_id: holeId,
            script: 'return "probe-verdict";',
          },
        });
        return;
      }
      if (toolResult === null && lastUserText.includes("SHELL-PROBE") && tools.includes("Bash")) {
        sendToolCallSse(res, {
          id: "call_drive_shell_1",
          name: "Bash",
          args: { command: "echo CMD-PROBE", description: "shell probe" },
        });
        return;
      }
      if (
        toolResult === null &&
        lastUserText.includes("NATIVE-SEARCH-PROBE") &&
        tools.includes("Bash")
      ) {
        sendToolCallSse(res, {
          id: "call_drive_native_search_1",
          name: "Bash",
          args: {
            command: "echo NATIVE-SEARCH-MARKER; type grep",
            description: "native search probe",
          },
        });
        return;
      }
      const freshTurn = !messages.some((message) => message.role === "assistant");
      if (freshTurn && toolResult === null && tools.includes(DRIVE_MCP_TOOL)) {
        sendToolCallSse(res, {
          id: "call_drive_mcp_1",
          name: DRIVE_MCP_TOOL,
          args: { text: "ping" },
        });
        return;
      }
      sendChunkedSse(res, { content: "RUST-DRIVE-REPLY", role: "assistant" }, "stop");
    });
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = server.address().port;

  return {
    port,
    server,
    REQUESTS,
    TOOL_RESULTS,
    releaseHold,
    releaseAmendHold,
    releasePinHold,
    state,
    close: () => server.close(),
  };
}
