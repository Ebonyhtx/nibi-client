import { describe, expect, it } from "vitest";
import {
  NIBI_REPLY_LANGUAGE_REQUEST_TIMEOUT_MS,
  nibiProtocolMethods,
  nibiSessionReadReplyLanguageParamsSchema,
  nibiSessionReadReplyLanguageResultSchema,
  REPLY_LANGUAGE_MAX_LENGTH,
  replyLanguageSchema,
} from "../index.js";

describe("session/readReplyLanguage contract", () => {
  it("keeps the upstream method name, params strictness and 2s timeout", () => {
    expect(nibiProtocolMethods.sessionReadReplyLanguage).toBe("session/readReplyLanguage");
    expect(NIBI_REPLY_LANGUAGE_REQUEST_TIMEOUT_MS).toBe(2_000);

    expect(
      nibiSessionReadReplyLanguageParamsSchema.safeParse({ sessionId: "sess_1" }).success,
    ).toBe(true);
    // strict：多余键与缺键都拒绝。
    expect(
      nibiSessionReadReplyLanguageParamsSchema.safeParse({
        sessionId: "sess_1",
        workspacePath: "/w",
      }).success,
    ).toBe(false);
    expect(nibiSessionReadReplyLanguageParamsSchema.safeParse({}).success).toBe(false);
    expect(
      nibiSessionReadReplyLanguageParamsSchema.safeParse({ sessionId: "   " }).success,
    ).toBe(false);
  });

  it("accepts an in-range language or null and rejects anything else", () => {
    expect(
      nibiSessionReadReplyLanguageResultSchema.safeParse({ language: "Deutsch" }).success,
    ).toBe(true);
    expect(nibiSessionReadReplyLanguageResultSchema.safeParse({ language: null }).success).toBe(
      true,
    );
    // strict：多余键拒绝。
    expect(
      nibiSessionReadReplyLanguageResultSchema.safeParse({
        language: null,
        extra: true,
      }).success,
    ).toBe(false);
    // 超界长度与缺失键拒绝。
    expect(
      nibiSessionReadReplyLanguageResultSchema.safeParse({
        language: "x".repeat(REPLY_LANGUAGE_MAX_LENGTH + 1),
      }).success,
    ).toBe(false);
    expect(nibiSessionReadReplyLanguageResultSchema.safeParse({}).success).toBe(false);
    expect(
      nibiSessionReadReplyLanguageResultSchema.safeParse({ language: 42 }).success,
    ).toBe(false);
  });

  it("trims and bounds the reply language schema", () => {
    expect(replyLanguageSchema.safeParse("  简体中文  ").success).toBe(true);
    expect(replyLanguageSchema.safeParse("   ").success).toBe(false);
    expect(replyLanguageSchema.safeParse("").success).toBe(false);
    expect(
      replyLanguageSchema.safeParse("x".repeat(REPLY_LANGUAGE_MAX_LENGTH)).success,
    ).toBe(true);
    expect(
      replyLanguageSchema.safeParse("x".repeat(REPLY_LANGUAGE_MAX_LENGTH + 1)).success,
    ).toBe(false);
    expect(REPLY_LANGUAGE_MAX_LENGTH).toBe(256);
  });
});
