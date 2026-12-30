import type {
  NibiSessionEvent,
  NibiSessionStateSnapshot,
  NibiStreamEvent,
  NibiTaskSnapshot,
} from "@nibi/shared";
import type { NibiSessionEventProjectionState } from "./streamingProjection.js";

export interface UiSessionProjectionPort {
  toTaskSnapshot(snapshot: NibiSessionStateSnapshot): NibiTaskSnapshot;
  toStreamEvents(params: {
    event: NibiSessionEvent;
    taskId: string;
    state?: NibiSessionEventProjectionState;
  }): NibiStreamEvent[];
}
