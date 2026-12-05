export const streamAnimateModule = {
  id: "stream-animate",
  requires: [],
  provides: ["stream-animate-server", "stream-animate-viewer"],
  publicEntrypoints: ["server/index.ts", "App.tsx", "contract.ts"],
} as const;
