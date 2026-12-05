import type { RemoteTarget } from "@nibi/shared";
import type { IRemoteBackend } from "./remote/backend.js";
import type {
  SourceServerProbeResult,
  TransportContext,
} from "./source-server/sourceServerTransportTypes.js";

export interface ServerRemoteTransportPort {
  createBackend(target: RemoteTarget): Promise<IRemoteBackend>;
  probeTarget(target: RemoteTarget, context: TransportContext): Promise<SourceServerProbeResult>;
}
