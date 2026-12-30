import type { NibiSessionEvent, NibiSessionStateSnapshot } from "@nibi/shared";
import { nibiSessionEventToNibiStreamEvents } from "./eventProjection.js";
import { nibiSessionSnapshotToNibiTaskSnapshot } from "./snapshotProjection.js";
import type { NibiSessionEventProjectionState } from "./streamingProjection.js";

export function projectSnapshotAndEvent(
  snapshot: NibiSessionStateSnapshot,
  event: NibiSessionEvent,
  state?: NibiSessionEventProjectionState,
) {
  return {
    snapshot: nibiSessionSnapshotToNibiTaskSnapshot(snapshot),
    events: nibiSessionEventToNibiStreamEvents({
      event,
      state,
      taskId: snapshot.session.sessionId,
    }),
  };
}
