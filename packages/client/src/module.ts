export const clientModule = {
  id: "client",
  requires: ["rpc", "services", "shared", "web-remote-relay"],
  provides: ["remote-service-access", "client-rpc-transports"],
  publicEntrypoints: ["index.ts", "globals.d.ts", "contract.ts"],
} as const;
