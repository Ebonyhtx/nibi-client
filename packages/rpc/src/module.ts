export const rpcModule = {
  id: "rpc",
  requires: [],
  provides: ["rpc-transport", "rpc-channels", "rpc-proxy"],
  publicEntrypoints: ["index.ts", "contract.ts"],
} as const;
