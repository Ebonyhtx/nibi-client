import type { RemoteTarget } from "@nibi/shared";
import type { ServerRemoteTransportPort } from "./contract.js";
import type { TransportContext } from "./source-server/sourceServerTransportTypes.js";

export async function checkRemoteTargetInstalled(
  port: ServerRemoteTransportPort,
  target: RemoteTarget,
  context: TransportContext = {},
): Promise<boolean> {
  const probe = await port.probeTarget(target, context);
  return probe.installed;
}
