import type { IDisposable } from "@nibi/rpc";
import type { IServiceAccessor } from "@nibi/services";

export interface ClientServiceConnectionPort extends IDisposable {
  readonly services: IServiceAccessor;
}

export interface ClientTransportConnector {
  connect(endpoint: string): Promise<ClientServiceConnectionPort>;
}
