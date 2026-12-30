import type { NibiMessageWithParts } from "../nibi-protocol-legacy-types.js";
import { projectNibiMessageToPersistedMessage } from "./timelinesAndAttachments.js";

export function projectSessionMessageSummary(message: NibiMessageWithParts) {
  return projectNibiMessageToPersistedMessage(message, undefined, undefined, {
    respectTimelineOnlyPolicy: true,
    includePdfAttachmentKind: true,
    includeCompactionPhase: true,
    includeTimelinePart: true,
  });
}
