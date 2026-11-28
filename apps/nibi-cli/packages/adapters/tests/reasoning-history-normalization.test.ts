import { APICallError } from "ai";
import { describe, expect, it } from "vitest";
import type { ModelInputMessage } from "@nibi/contracts";
import { ProviderBusinessError } from "../src/model/model-execution.js";
import {
  isOpenAiEncryptedReasoningRejection,
  isThinkingSignatureRejection,
  normalizeOpenAiReasoningHistory,
  normalizeReasoningHistory,
  removeRejectedReasoning,
  repairReasoningHistoryAfterRejection,
} from "../src/model/reasoning-history-normalization.js";

describe("reasoning history normalization", () => {
  it("preserves signed and redacted reasoning for the same model identity", () => {
    const messages: ModelInputMessage[] = [
      assistantWithReasoning(
        [
          reasoning("signed", { signature: "sig_1" }),
          reasoning("redacted", { redactedData: "redacted_1" }),
          { type: "text", text: "answer" },
        ],
        modelIdentity("provider-a/model-a"),
      ),
      { role: "user", content: "next" },
    ];

    expect(normalizeReasoningHistory(messages, modelIdentity("provider-a/model-a"))).toBe(messages);
  });

  it("removes signed and redacted reasoning across model identities but preserves unsigned blocks", () => {
    const messages: ModelInputMessage[] = [
      assistantWithReasoning(
        [
          reasoning("signed", { signature: "sig_1" }),
          reasoning("unsigned"),
          reasoning("empty signature", { signature: "" }),
          reasoning("redacted", { redactedData: "redacted_1" }),
          { type: "text", text: "answer" },
        ],
        modelIdentity("provider-a/shared-model"),
      ),
      { role: "user", content: "next" },
    ];

    expect(normalizeReasoningHistory(messages, modelIdentity("provider-b/shared-model"))).toEqual([
      {
        role: "assistant",
        ...modelIdentity("provider-a/shared-model"),
        content: [
          reasoning("unsigned"),
          reasoning("empty signature", { signature: "" }),
          { type: "text", text: "answer" },
        ],
      },
      { role: "user", content: "next" },
    ]);
  });

  it("preserves a non-final assistant envelope when cross-model stripping makes it empty", () => {
    const messages: ModelInputMessage[] = [
      assistantWithReasoning(
        [reasoning("signed", { signature: "sig_1" })],
        modelIdentity("provider-a/model-a"),
      ),
      { role: "user", content: "next" },
    ];

    expect(normalizeReasoningHistory(messages, modelIdentity("provider-b/model-b"))).toEqual([
      {
        role: "assistant",
        ...modelIdentity("provider-a/model-a"),
        content: [{ type: "text", text: "(no content)" }],
      },
      { role: "user", content: "next" },
    ]);
  });

  it("removes a whitespace-only assistant exposed by stripping and merges adjacent users", () => {
    const messages: ModelInputMessage[] = [
      { role: "user", content: "first" },
      assistantWithReasoning(
        [reasoning("signed", { signature: "sig_1" }), { type: "text", text: "  \n" }],
        modelIdentity("provider-a/model-a"),
      ),
      { role: "user", content: "second" },
    ];

    expect(normalizeReasoningHistory(messages, modelIdentity("provider-b/model-b"))).toEqual([
      {
        role: "user",
        content: [
          { type: "text", text: "first\n" },
          { type: "text", text: "second" },
        ],
      },
    ]);
  });

  it("does not merge a tool-result user carrier after removing a whitespace assistant", () => {
    const messages: ModelInputMessage[] = [
      {
        role: "user",
        content: "tool result",
        toolCallId: "call_1",
        toolName: "Read",
      },
      { role: "assistant", content: [{ type: "text", text: " " }] },
      { role: "user", content: "next" },
    ];

    expect(normalizeReasoningHistory(messages)).toEqual([
      {
        role: "user",
        content: "tool result",
        toolCallId: "call_1",
        toolName: "Read",
      },
      { role: "user", content: "next" },
    ]);
  });

  it("does not merge into a later tool-result user carrier", () => {
    const messages: ModelInputMessage[] = [
      { role: "user", content: "first" },
      { role: "assistant", content: [{ type: "text", text: " " }] },
      {
        role: "user",
        content: "tool result",
        toolCallId: "call_1",
        toolName: "Read",
      },
    ];

    expect(normalizeReasoningHistory(messages)).toEqual([
      { role: "user", content: "first" },
      {
        role: "user",
        content: "tool result",
        toolCallId: "call_1",
        toolName: "Read",
      },
    ]);
  });

  it.each([
    {
      expected: { type: "ephemeral" as const },
      first: { type: "ephemeral" as const, ttl: "1h" as const },
      name: "prefers the later user cache control",
      second: { type: "ephemeral" as const },
    },
    {
      expected: { type: "ephemeral" as const, ttl: "1h" as const },
      first: { type: "ephemeral" as const, ttl: "1h" as const },
      name: "falls back to the earlier user cache control",
      second: undefined,
    },
  ])("$name when whitespace cleanup merges users", ({ expected, first, second }) => {
    const messages: ModelInputMessage[] = [
      { role: "user", content: "first", cacheControl: first },
      { role: "assistant", content: [{ type: "text", text: " " }] },
      {
        role: "user",
        content: "second",
        ...(second ? { cacheControl: second } : {}),
      },
    ];

    const normalized = normalizeReasoningHistory(messages);

    expect(normalized).toEqual([
      {
        role: "user",
        content: [
          { type: "text", text: "first\n" },
          { type: "text", text: "second" },
        ],
        cacheControl: expected,
      },
    ]);
    expect(normalized[0]?.cacheControl).not.toBe(first);
    if (second) expect(normalized[0]?.cacheControl).not.toBe(second);
  });

  it("preserves mixed string and block user content without inventing a text separator", () => {
    const image = {
      type: "image" as const,
      dataUrl: "data:image/png;base64,aW1hZ2U=",
      mediaType: "image/png",
    };
    const messages: ModelInputMessage[] = [
      { role: "user", content: "first" },
      { role: "assistant", content: [{ type: "text", text: " " }] },
      { role: "user", content: [image] },
    ];

    expect(normalizeReasoningHistory(messages)).toEqual([
      {
        role: "user",
        content: [{ type: "text", text: "first" }, image],
      },
    ]);
  });

  it("does not infer a model mismatch when assistant provenance is missing", () => {
    const messages: ModelInputMessage[] = [
      {
        role: "assistant",
        content: [reasoning("signed", { signature: "sig_1" }), { type: "text", text: "answer" }],
      },
      { role: "user", content: "next" },
    ];

    expect(normalizeReasoningHistory(messages, modelIdentity("provider-b/model-b"))).toBe(messages);
  });

  it("removes orphan reasoning-only assistant messages", () => {
    const messages: ModelInputMessage[] = [
      { role: "user", content: "first" },
      { role: "assistant", content: [reasoning("orphan")] },
      { role: "user", content: "second" },
    ];

    expect(normalizeReasoningHistory(messages)).toEqual([
      { role: "user", content: "first" },
      { role: "user", content: "second" },
    ]);
  });

  it("removes a final reasoning-only assistant before trailing cleanup", () => {
    const messages: ModelInputMessage[] = [
      { role: "user", content: "question" },
      { role: "assistant", content: [reasoning("orphan")] },
    ];

    expect(normalizeReasoningHistory(messages)).toEqual([{ role: "user", content: "question" }]);
  });

  it("removes only the final assistant's consecutive trailing reasoning", () => {
    const messages: ModelInputMessage[] = [
      { role: "user", content: "question" },
      {
        role: "assistant",
        content: [
          reasoning("kept"),
          { type: "text", text: "answer" },
          reasoning("trailing one"),
          reasoning("trailing two"),
        ],
      },
    ];

    expect(normalizeReasoningHistory(messages)).toEqual([
      { role: "user", content: "question" },
      {
        role: "assistant",
        content: [reasoning("kept"), { type: "text", text: "answer" }],
      },
    ]);
  });

  it("keeps tool calls when trailing reasoning leaves assistant content empty", () => {
    const messages: ModelInputMessage[] = [
      { role: "user", content: "question" },
      {
        role: "assistant",
        content: [reasoning("trailing")],
        toolCalls: [{ id: "call_1", name: "Read", input: { file_path: "README.md" } }],
      },
    ];

    expect(normalizeReasoningHistory(messages)).toEqual([
      { role: "user", content: "question" },
      {
        role: "assistant",
        content: [],
        toolCalls: [{ id: "call_1", name: "Read", input: { file_path: "README.md" } }],
      },
    ]);
  });

  it("does not mutate canonical history and preserves the original reference when unchanged", () => {
    const messages: ModelInputMessage[] = [
      { role: "assistant", content: [{ type: "text", text: "answer" }] },
      { role: "user", content: "next" },
    ];
    const snapshot = structuredClone(messages);

    expect(normalizeReasoningHistory(messages)).toBe(messages);
    expect(messages).toEqual(snapshot);
  });

  it("removes only signed and redacted reasoning after a signature rejection", () => {
    const messages: ModelInputMessage[] = [
      {
        role: "assistant",
        content: [
          reasoning("signed", { signature: "sig_1" }),
          reasoning("unsigned"),
          reasoning("redacted", { redactedData: "redacted_1" }),
          { type: "text", text: "answer" },
        ],
      },
      { role: "user", content: "next" },
    ];
    const snapshot = structuredClone(messages);

    expect(removeRejectedReasoning(messages)).toEqual([
      {
        role: "assistant",
        content: [reasoning("unsigned"), { type: "text", text: "answer" }],
      },
      { role: "user", content: "next" },
    ]);
    expect(messages).toEqual(snapshot);
    expect(
      removeRejectedReasoning([
        { role: "assistant", content: [reasoning("unsigned"), { type: "text", text: "answer" }] },
        { role: "user", content: "next" },
      ]),
    ).toEqual([
      { role: "assistant", content: [reasoning("unsigned"), { type: "text", text: "answer" }] },
      { role: "user", content: "next" },
    ]);
  });

  it("adds the [Thinking removed] placeholder when only unsigned reasoning remains", () => {
    const messages: ModelInputMessage[] = [
      {
        role: "assistant",
        content: [
          reasoning("signed", { signature: "sig_1" }),
          reasoning("unsigned"),
          { type: "text", text: "  " },
        ],
      },
      { role: "user", content: "next" },
    ];

    expect(removeRejectedReasoning(messages)).toEqual([
      {
        role: "assistant",
        content: [reasoning("unsigned"), { type: "text", text: "[Thinking removed]" }],
      },
      { role: "user", content: "next" },
    ]);
  });

  it("does not add a rejection placeholder when a tool call remains", () => {
    const messages: ModelInputMessage[] = [
      {
        role: "assistant",
        content: [reasoning("signed", { signature: "sig_1" }), { type: "text", text: " " }],
        toolCalls: [{ id: "call_1", name: "Read", input: { file_path: "README.md" } }],
      },
      { role: "user", content: "next" },
    ];

    expect(removeRejectedReasoning(messages)).toEqual([
      {
        role: "assistant",
        content: [],
        toolCalls: [{ id: "call_1", name: "Read", input: { file_path: "README.md" } }],
      },
      { role: "user", content: "next" },
    ]);
  });
});

describe("thinking signature rejection", () => {
  it.each([
    "signature in thinking block is invalid",
    "thinking block cannot be modified",
    "`thinking` has an invalid signature",
    "redacted_thinking cannot be modified",
  ])("accepts the supported HTTP 400 message: %s", (message) => {
    expect(isThinkingSignatureRejection(apiError(message, 400))).toBe(true);
  });

  it.each([
    apiError("signature in thinking block is invalid", 500),
    apiError("unrelated invalid request", 400),
    apiError("thinking budget is invalid", 400),
  ])("rejects unrelated errors", (error) => {
    expect(isThinkingSignatureRejection(error)).toBe(false);
  });
});

function assistantWithReasoning(
  content: Extract<ModelInputMessage["content"], unknown[]>,
  model: Pick<ModelInputMessage, "providerId" | "modelId">,
): ModelInputMessage {
  return { role: "assistant", content, ...model };
}

function modelIdentity(input: string): Pick<ModelInputMessage, "providerId" | "modelId"> {
  const separator = input.indexOf("/");
  return {
    providerId: input.slice(0, separator) as never,
    modelId: input.slice(separator + 1) as never,
  };
}

function reasoning(
  text: string,
  anthropic?: Record<string, unknown>,
): Extract<ModelInputMessage["content"], unknown[]>[number] {
  return {
    type: "reasoning",
    text,
    ...(anthropic ? { providerOptions: { anthropic } } : {}),
  };
}

function apiError(message: string, statusCode: number): Error & { statusCode: number } {
  return Object.assign(new Error(message), { statusCode });
}

const BAD_REQUEST = 400;
const INVALID_ENCRYPTED_CONTENT_CODE = "invalid_encrypted_content";

describe("repair marker projection", () => {
  it("keeps reasoning removed by a successful repair out of later requests", () => {
    const target = modelIdentity("provider-a/model-a");
    const beforeRepair: ModelInputMessage[] = [
      { role: "user", content: "first" },
      assistantWithReasoning(
        [
          reasoning("signed", { signature: "sig_1" }),
          reasoning("unsigned"),
          { type: "text", text: " " },
        ],
        target,
      ),
      { role: "user", content: "second" },
      {
        role: "assistant",
        content: [reasoning("redacted", { redactedData: "redacted_1" })],
        toolCalls: [{ id: "call_1", name: "Read", input: { file_path: "README.md" } }],
        ...target,
      },
      { role: "user", content: "read", toolCallId: "call_1", toolName: "Read" },
    ];
    const repairedRetry = removeRejectedReasoning(normalizeReasoningHistory(beforeRepair, target));
    const marked: ModelInputMessage = {
      ...assistantWithReasoning(
        [reasoning("after repair", { signature: "sig_2" }), { type: "text", text: "done" }],
        target,
      ),
      signedReasoningReset: true,
    };
    const later: ModelInputMessage[] = [
      ...beforeRepair,
      marked,
      { role: "user", content: "third" },
      assistantWithReasoning(
        [reasoning("later", { signature: "sig_3" }), { type: "text", text: "ok" }],
        target,
      ),
      { role: "user", content: "fourth" },
    ];
    const snapshot = structuredClone(later);

    const projected = normalizeReasoningHistory(later, target);

    // 标记之前的前缀必须和修复那次重发的前缀逐字节相同，后续请求才不会再被拒，缓存也能接上。
    expect(JSON.stringify(projected.slice(0, beforeRepair.length))).toBe(
      JSON.stringify(repairedRetry),
    );
    expect(projected[1]!.content).toEqual([
      reasoning("unsigned"),
      { type: "text", text: "[Thinking removed]" },
    ]);
    expect(projected.slice(beforeRepair.length)).toEqual(later.slice(beforeRepair.length));
    expect(later).toEqual(snapshot);
  });

  it("uses the last repair marker and leaves history without a marker unchanged", () => {
    const target = modelIdentity("provider-a/model-a");
    const signedAnswer = (text: string, signature: string) =>
      assistantWithReasoning(
        [reasoning(text, { signature }), { type: "text", text: text + " answer" }],
        target,
      );
    const unmarked: ModelInputMessage[] = [
      { role: "user", content: "first" },
      signedAnswer("one", "sig_1"),
      { role: "user", content: "second" },
    ];
    expect(normalizeReasoningHistory(unmarked, target)).toBe(unmarked);

    const messages: ModelInputMessage[] = [
      ...unmarked,
      { ...signedAnswer("two", "sig_2"), signedReasoningReset: true },
      { role: "user", content: "third" },
      { ...signedAnswer("three", "sig_3"), signedReasoningReset: true },
      { role: "user", content: "fourth" },
    ];

    const projected = normalizeReasoningHistory(messages, target);

    expect(projected[1]!.content).toEqual([{ type: "text", text: "one answer" }]);
    expect(projected[3]!.content).toEqual([{ type: "text", text: "two answer" }]);
    expect(projected[5]).toBe(messages[5]);
  });
});

describe("thinking signature rejection message variants", () => {
  it.each([
    "Invalid `signature` in `thinking` block … bound to a different conversation",
    "thinking block was not created in this conversation",
  ])("accepts the gateway wording: %s", (message) => {
    expect(isThinkingSignatureRejection(apiError(message, 400))).toBe(true);
  });
});

describe("OpenAI Responses encrypted reasoning", () => {
  it.each([
    [
      "ProviderBusinessError 的 providerCode",
      businessError(BAD_REQUEST, INVALID_ENCRYPTED_CONTENT_CODE, "Bad Request"),
    ],
    [
      "未归一的错误体 code",
      apiCallError(BAD_REQUEST, "Bad Request", { code: INVALID_ENCRYPTED_CONTENT_CODE }),
    ],
    [
      "没有 code 的校验失败文案",
      apiCallError(BAD_REQUEST, "The encrypted content for item rs_1 could not be verified."),
    ],
    [
      "没有 code 的过期文案",
      apiCallError(BAD_REQUEST, "reasoning `encrypted_content` has expired"),
    ],
  ])("识别 %s", (_name, error) => {
    expect(isOpenAiEncryptedReasoningRejection(error)).toBe(true);
  });

  it.each([
    [
      "非推理模型不支持密文",
      apiCallError(BAD_REQUEST, "Encrypted content is not supported with this model."),
    ],
    ["非 400 状态", businessError(500, INVALID_ENCRYPTED_CONTENT_CODE)],
    ["其他 400", businessError(BAD_REQUEST, "invalid_value", "Invalid value for 'input'.")],
  ])("不把 %s 当成密文被拒", (_name, error) => {
    expect(isOpenAiEncryptedReasoningRejection(error)).toBe(false);
  });

  it("只有 openai 类型执行密文修复", () => {
    const messages = encryptedHistory();
    const error = businessError(BAD_REQUEST, INVALID_ENCRYPTED_CONTENT_CODE);

    expect(repairReasoningHistoryAfterRejection(messages, error, "anthropic")).toBe(undefined);
    expect(repairReasoningHistoryAfterRejection(messages, error, "openai-compatible")).toBe(
      undefined,
    );
    expect(repairReasoningHistoryAfterRejection(messages, error, "openai")).toEqual([
      messages[0],
      { ...messages[1], content: [{ type: "text", text: "done" }] },
    ]);
  });

  it("normalizeOpenAiReasoningHistory 删跨模型密文、保留同模型", () => {
    const target = modelIdentity("provider-a/model-a");
    const sameModel = encryptedHistory();
    const crossModel: ModelInputMessage[] = [
      { role: "user", content: "hi" },
      {
        role: "assistant",
        content: [
          {
            type: "reasoning",
            text: "elsewhere",
            providerOptions: { openai: { itemId: "rs_9", reasoningEncryptedContent: "enc" } },
          },
          { type: "text", text: "from another model" },
        ],
        ...modelIdentity("provider-b/model-b"),
      },
    ];
    const combined = [...crossModel, ...sameModel];
    const projected = normalizeOpenAiReasoningHistory(combined, target);
    expect(projected[1]!.content).toEqual([{ type: "text", text: "from another model" }]);
    expect(projected[3]!.content).toEqual(sameModel[1]!.content);
  });
});

function businessError(
  status: number,
  providerCode: string,
  message = "The encrypted content for item rs_1 could not be verified.",
): ProviderBusinessError {
  return new ProviderBusinessError({
    providerCode,
    providerId: "fixture",
    providerKind: "openai",
    providerMessage: message,
    responseStatus: status,
  } as never);
}

function apiCallError(
  status: number,
  message: string,
  error: { code?: string } = {},
): APICallError {
  const body = {
    error: { message, type: "invalid_request_error", param: null, code: null, ...error },
  };
  return new APICallError({
    data: body,
    message,
    requestBodyValues: {},
    responseBody: JSON.stringify(body),
    statusCode: status,
    url: "https://gateway.example.com/v1/responses",
  });
}

function encryptedHistory(): ModelInputMessage[] {
  return [
    { role: "user", content: "hi" },
    {
      role: "assistant",
      content: [
        {
          type: "reasoning",
          text: "thought",
          providerOptions: { openai: { itemId: "rs_1", reasoningEncryptedContent: "enc" } },
        },
        { type: "text", text: "done" },
      ],
    },
  ];
}
