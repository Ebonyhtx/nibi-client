import { describe, expect, it } from "vitest";
import { nibiSessionProjectionModule } from "./module.js";
import { contextUsageFromPayload, mapToolUpdated } from "./index.js";

describe("nibi-session-projection contract", () => {
  it("declares only shared as its module dependency", () => {
    expect(nibiSessionProjectionModule.id).toBe("nibi-session-projection");
    expect(nibiSessionProjectionModule.requires).toEqual(["shared"]);
  });

  it("normalizes context usage from main turn payloads and skips sidecars", () => {
    expect(
      contextUsageFromPayload({
        querySource: "title_generation",
        contextWindow: 128_000,
        contextUsed: 1200,
      }),
    ).toEqual({
      used: 1200,
      size: 128_000,
      cost: null,
    });
    expect(
      mapToolUpdated("task-1", "trace-1", undefined, {
        toolCallId: "tool-1",
        toolName: "Read",
        input: { file_path: "a.ts" },
      }),
    ).toHaveLength(1);
  });
});
