import { describe, expect, it } from "vitest";
import { readForecastLimit } from "./contract.example.js";
import { streamAnimateModule } from "./module.js";
import type { FrameScenario } from "./shared/types.js";

describe("stream-animate contract", () => {
  it("declares zero external module dependencies", () => {
    expect(streamAnimateModule.id).toBe("stream-animate");
    expect(streamAnimateModule.requires).toEqual([]);
  });

  it("extracts forecast peak limits via StreamAnimateForecastPort", () => {
    const scenario: FrameScenario = {
      avgChars: 4,
      buckets: [],
      fps: 60,
      frameMs: 16.67,
      maxChars: 8,
      nonEmptyFrames: 1,
      totalFrames: 1,
      forecast: {
        horizonFrames: 3,
        observed: [],
        predicted: [],
        peakLimit: 12,
        windowFrames: 5,
      },
    };
    expect(readForecastLimit({ estimate: (item) => item.forecast }, scenario)).toBe(12);
  });
});
