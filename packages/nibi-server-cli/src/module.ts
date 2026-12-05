export const nibiServerCliModule = {
  id: "nibi-server-cli",
  requires: ["rpc", "services", "shared"],
  provides: ["server-cli", "server-supervisor", "server-packaging"],
  publicEntrypoints: ["index.ts", "main.ts", "contracts.ts", "contract.ts"],
} as const;
