import { describe, expect, it } from "vitest";
import {
  backgroundWorkSummarySchema,
  statePatchSchema,
} from "../src/nibi-protocol-v4/index.js";

function work(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    workId: "agent_1",
    kind: "subagent",
    title: "Run explore",
    status: "running",
    startedAt: 1_700_000_000_000,
    anchorRowId: 12,
    childSessionId: "child_1",
    ...overrides,
  };
}

describe("backgroundWorkSummary stalled field", () => {
  // 旧 CLI 不发这个键：旧桌面必须照常解析整帧（optional，不是闭集加值）。
  it("parses a legacy entry without the stalled key", () => {
    const parsed = backgroundWorkSummarySchema.parse(work());
    expect(parsed.stalled).toBeUndefined();
    expect(statePatchSchema.parse({ backgroundWorks: [work()] })).toMatchObject({
      backgroundWorks: [{ workId: "agent_1" }],
    });
  });

  // 新 CLI 的停滞条目经 `state.updated` 的 backgroundWorks 整键到达：键内字段是
  // backgroundWorkSummarySchema 的同一份界，这里与条目层各验一次。
  it("parses an entry with stalled=true through the patch frame", () => {
    expect(backgroundWorkSummarySchema.parse(work({ stalled: true })).stalled).toBe(true);
    expect(
      statePatchSchema.parse({ backgroundWorks: [work({ stalled: true })] }),
    ).toMatchObject({ backgroundWorks: [{ stalled: true }] });
  });

  it("rejects a non-boolean stalled value instead of dropping it", () => {
    expect(() => backgroundWorkSummarySchema.parse(work({ stalled: "yes" }))).toThrow();
  });
});
