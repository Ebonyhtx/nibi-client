import type { ClientTransportConnector } from "./contract.js";
import { connectViaWebSocket } from "./websocket.js";

export const webSocketClientConnector: ClientTransportConnector = {
  connect: async (endpoint: string) => {
    const services = await connectViaWebSocket(endpoint);
    return {
      services,
      dispose: () => {},
    };
  },
};
