import { botsServiceHelpers } from "./contract.js";

const formatted = botsServiceHelpers.formatAttachmentSize(2048);
const sessionExpired = botsServiceHelpers.isSessionExpiredError(new Error("Session not found: t1"));

export const exampleUsage = {
  formatted,
  sessionExpired,
};
