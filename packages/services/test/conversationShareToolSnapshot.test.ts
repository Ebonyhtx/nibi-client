import { describe, expect, it } from "vitest";
import {
  buildConversationSharePublicProjection,
  collectLegacyToolPresentationWarnings,
} from "../src/conversation-share/conversationSharePublicProjection.js";
import type { ConversationRow } from "@nibi/shared/nibi-protocol-v4";
const rows: ConversationRow[] = [
  {
    kind: "turnHeader",
    rowId: 1,
    turnId: "t",
    productTurnId: "p",
    createdAt: 1,
    createdAtSeq: 1,
    origin: "userInput",
    state: "completedSuccess",
    startedAt: 1,
  },
  {
    kind: "toolCall",
    rowId: 2,
    turnId: "t",
    entityId: "e",
    productTurnId: "p",
    createdAt: 2,
    createdAtSeq: 2,
    toolCallId: "tool",
    toolName: "Bash",
    status: "success",
    inputText: "{}",
    input: { command: "echo hello" },
    output: {
      text: "hello",
      display: {
        kind: "bash_output",
        output: "hello",
        truncated: false,
        outputPath: "/Users/dev/private.log",
      },
    },
  },
];
describe("public tool snapshots", () => {
  it("keeps typed result facts outside the legacy row and strips local output paths", () => {
    const result = buildConversationSharePublicProjection({
      rows,
      selectedProductTurnIds: ["p"],
      toolPresentation: true,
    });
    expect(result.contentBlocks?.[0]).toMatchObject({
      type: "tool-presentation",
      fallback_row_id: 2,
      payload: { display: { kind: "bash_output", output: "hello", truncated: false } },
    });
    expect(JSON.stringify(result)).not.toContain("private.log");
  });
  it("does not change old-server payloads", () =>
    expect(
      buildConversationSharePublicProjection({ rows, selectedProductTurnIds: ["p"] }).contentBlocks,
    ).toBeUndefined());

  it("工具块超过内容块上限时回退原行文字并报告省略数", () => {
    const manyRows: ConversationRow[] = [
      rows[0]!,
      ...Array.from({ length: 205 }, (_, index) => ({
        ...(rows[1] as Extract<ConversationRow, { kind: "toolCall" }>),
        rowId: index + 2,
        createdAtSeq: index + 2,
        toolCallId: `tool-${index}`,
        entityId: `entity-${index}`,
      })),
    ];
    const result = buildConversationSharePublicProjection({
      rows: manyRows,
      selectedProductTurnIds: ["p"],
      toolPresentation: true,
    });
    expect(result.contentBlocks).toHaveLength(200);
    expect(result.omittedToolPresentationCount).toBe(5);
  });

  it("旧服务端只按轮汇总结果侧与调用侧不同的工具展示降级", () => {
    const callDisplay = {
      kind: "node_repl_images" as const,
      images: [{ base64: "aGVsbG8=", mimeType: "image/png" }],
    };
    const outputDisplay = {
      kind: "bash_output" as const,
      output: "x",
      truncated: false,
    };
    const warningRows = [
      rows[0]!,
      {
        ...(rows[1] as Extract<ConversationRow, { kind: "toolCall" }>),
        rowId: 2,
        toolCallId: "t1",
        display: callDisplay,
        output: { text: "", display: outputDisplay },
      },
      {
        ...(rows[1] as Extract<ConversationRow, { kind: "toolCall" }>),
        rowId: 3,
        toolCallId: "t2",
        display: callDisplay,
        output: { text: "" },
      },
      {
        ...(rows[1] as Extract<ConversationRow, { kind: "toolCall" }>),
        rowId: 4,
        toolCallId: "t3",
        output: { text: "", display: outputDisplay },
      },
    ];
    expect(collectLegacyToolPresentationWarnings(warningRows, new Map([["p", 1]]))).toEqual([
      {
        code: "tool_presentation_unavailable",
        scope: "turn",
        productTurnId: "p",
        turnOrdinal: 1,
        actual: 2,
      },
    ]);
  });
});
