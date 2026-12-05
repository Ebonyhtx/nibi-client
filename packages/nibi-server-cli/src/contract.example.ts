import type { ServerSupervisorControlPort } from "./contract.js";
import { createStoppedServerStatus } from "./contracts.js";

export async function isServerHealthy(port: ServerSupervisorControlPort): Promise<boolean> {
  const status = await port.readStatus().catch(() => createStoppedServerStatus("0.0.0"));
  return status.state === "ready";
}
