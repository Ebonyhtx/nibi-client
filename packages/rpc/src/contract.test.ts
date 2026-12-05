import { describe, expect, it } from "vitest";
import { pingRpcChannel } from "./contract.example.js";
import type { RpcChannelPort } from "./contract.js";
import { CancellationToken, Event } from "./foundation.js";
import { rpcModule } from "./module.js";

describe("rpc contract", () => {
  it("declares zero external module dependencies", () => {
    expect(rpcModule.id).toBe("rpc");
    expect(rpcModule.requires).toEqual([]);
  });

  it("forwards typed command calls with CancellationToken through RpcChannelClientPort", async () => {
    const calls: unknown[][] = [];
    const call: RpcChannelPort["call"] = async (...args) => {
      calls.push(args);
      return "pong" as never;
    };
    const result = await pingRpcChannel({
      getChannel: () => ({
        call,
        listen: () => Event.None,
      }),
    });
    expect(result).toBe("pong");
    expect(calls).toEqual([["ping", { source: "example" }, CancellationToken.None]]);
  });
});
