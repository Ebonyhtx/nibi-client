import type { NibiMessageWithParts } from "../nibi-protocol-legacy-types.js";
import type { NibiPersistedMessage, NibiStreamEvent } from "../nibi-task-types-core.js";
import type { NibiToolProjectionMemory } from "../nibi-tool-projection-memory.js";
import type { PersistedMessageProjectionOptions } from "./timelinesAndAttachments.js";

export interface SharedSessionProjectionPort {
  projectMessage(
    message: NibiMessageWithParts,
    options?: PersistedMessageProjectionOptions,
  ): NibiPersistedMessage;
  projectToolUpdate(
    taskId: string,
    traceId: string,
    payload: Record<string, unknown>,
    memory?: NibiToolProjectionMemory,
  ): NibiStreamEvent[];
}
