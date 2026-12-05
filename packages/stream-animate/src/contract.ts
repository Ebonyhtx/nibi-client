import type { FrameForecast, FrameScenario, RunMetrics } from "./shared/types.js";

export type { FrameForecast, FrameScenario, RunMetrics };

export interface StreamAnimateForecastPort {
  estimate(scenario: FrameScenario): FrameForecast | undefined;
}
