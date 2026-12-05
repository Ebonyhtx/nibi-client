import type { StreamAnimateForecastPort } from "./contract.js";
import type { FrameScenario } from "./shared/types.js";

export function readForecastLimit(
  port: StreamAnimateForecastPort,
  scenario: FrameScenario,
): number | null {
  return port.estimate(scenario)?.peakLimit ?? null;
}
