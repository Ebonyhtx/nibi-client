import { createBrowserGuestRuntime } from "./contract.js";

export function createExampleGuestRuntime() {
  return createBrowserGuestRuntime({
    attachTimeoutMs: 10_000,
    residencyOptions: {},
    cdpIdleReleaseMs: 1_500,
  });
}
