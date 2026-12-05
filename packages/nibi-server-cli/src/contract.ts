import type { ControlRequest, ControlResponse, ServerStatus } from "./contracts.js";

export type { ControlRequest, ControlResponse, ServerStatus };

export interface ServerSupervisorControlPort {
  readStatus(): Promise<ServerStatus>;
  sendControl(request: ControlRequest): Promise<ControlResponse>;
}
