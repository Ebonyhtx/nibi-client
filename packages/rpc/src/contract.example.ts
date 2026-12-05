import type { RpcChannelClientPort } from "./contract.js";
import { CancellationToken } from "./foundation.js";

export async function pingRpcChannel(client: RpcChannelClientPort): Promise<string> {
  const channel = client.getChannel("health");
  return channel.call<string, { source: string }>(
    "ping",
    { source: "example" },
    CancellationToken.None,
  );
}
