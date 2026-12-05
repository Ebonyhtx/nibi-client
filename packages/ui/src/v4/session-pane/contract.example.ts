import { createSessionErrorKey, shouldRestoreQueuedComposerFromAck } from "./contract.js";

const errorKey = createSessionErrorKey("session-1", {
  code: "E_TEST",
  message: "failed",
  recoverable: false,
  source: "runtime",
  at: 1,
});
const restores = shouldRestoreQueuedComposerFromAck("accepted");

export const exampleUsage = {
  errorKey,
  restores,
};
