import { describe, expect, it } from "vitest";
import {
  diagnosticLogExample,
  tokenCountKeyExample,
  uploadLogExample,
} from "./contract.example.js";

describe("feedback-privacy contract", () => {
  it("keeps allowlisted token counts while redacting credentials in diagnostic and upload logs", () => {
    expect(tokenCountKeyExample).toEqual([true, false]);
    expect(diagnosticLogExample).toContain('"inputTokens":812345');
    expect(diagnosticLogExample).toContain('"hasAccessToken":false');
    expect(diagnosticLogExample).not.toContain("sk-example");
    expect(uploadLogExample).toContain(
      "https://api.example.com/v1/chat?access_token=***REDACTED***",
    );
    expect(uploadLogExample).toContain("next line kept");
    expect(uploadLogExample).not.toContain("FAKE_SECRET");
  });
});
