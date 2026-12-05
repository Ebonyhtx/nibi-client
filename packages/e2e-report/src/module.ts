export const e2eReportModule = {
  id: "e2e-report",
  requires: [],
  provides: ["e2e-report-reader", "e2e-report-viewer"],
  publicEntrypoints: ["node/index.ts", "viewer/App.tsx", "contract.ts"],
} as const;
