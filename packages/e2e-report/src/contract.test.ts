import { describe, expect, it, vi } from "vitest";
import { formatReportViewerLink } from "./contract.example.js";
import { e2eReportModule } from "./module.js";
import type { E2EReportSummary } from "./shared/types.js";

describe("e2e-report contract", () => {
  it("declares zero external module dependencies", () => {
    expect(e2eReportModule.id).toBe("e2e-report");
    expect(e2eReportModule.requires).toEqual([]);
  });

  it("reads summary metadata before formatting viewer URL", () => {
    const readSummary = vi.fn(() => ({}) as E2EReportSummary);
    const url = formatReportViewerLink(
      {
        readSummary,
        createViewerUrl: ({ summaryJsonPath }) =>
          `http://127.0.0.1:4173/?summary=${encodeURIComponent(summaryJsonPath)}`,
      },
      "out/summary.json",
    );
    expect(readSummary).toHaveBeenCalledWith("out/summary.json");
    expect(url).toContain("summary=out%2Fsummary.json");
  });
});
