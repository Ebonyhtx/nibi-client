import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { configDefaults, defineConfig } from "vitest/config";

const forkIsolatedTests = [
  // pdfjs-dist legacy build can trigger native crashes inside threads workers; isolate to forks pool.
  "packages/ui/test/pdfJsCMapSupport.test.ts",
];

const waitForDefaults = fileURLToPath(new URL("./vitest.wait-for-defaults.ts", import.meta.url));

export default defineConfig({
  define: {
    __NIBI_ARMS_RUM_ENDPOINT__: JSON.stringify(""),
    __NIBI_TELEMETRY_REPORT_ENDPOINT__: JSON.stringify(""),
    __NIBI_AUTO_UPDATE_ENABLED__: JSON.stringify(true),
  },
  resolve: {
    alias: {
      "@": resolve(import.meta.dirname, "packages/ui/src"),
      "@desktop": resolve(import.meta.dirname, "packages/desktop/src"),
    },
  },
  test: {
    setupFiles: [waitForDefaults, "./vitest.setup.ts"],
    forceRerunTriggers: [
      ...configDefaults.forceRerunTriggers,
      "**/{vitest,vite}.config.*",
      "**/vitest.setup.ts",
    ],
    silent: "passed-only",
    hookTimeout: 30_000,
    maxWorkers: 4,
    testTimeout: 30_000,
    projects: [
      {
        extends: true,
        test: {
          name: "unit",
          include: [
            "packages/*/test/**/*.test.ts",
            "packages/ui/src/**/contract.test.ts",
            "packages/design-runtime/src/**/*.test.ts",
            "packages/client/src/remoteServiceAccess.sampling.test.ts",
            "packages/desktop/src/renderer/**/*.test.ts",
          ],
          exclude: [
            "packages/ui/test/browser/**",
            ...forkIsolatedTests,
          ],
          pool: process.env.NIBI_TEST_POOL === "forks" ? "forks" : "threads",
          maxWorkers: process.env.NIBI_TEST_POOL === "forks" ? 2 : 4,
          sequence: { groupOrder: 0 },
        },
      },
      {
        extends: true,
        test: {
          name: "fork-isolated",
          include: forkIsolatedTests,
          pool: "forks",
          fileParallelism: false,
          maxWorkers: 1,
          sequence: { groupOrder: 1 },
        },
      },
    ],
    coverage: {
      provider: "v8",
      include: ["packages/*/src/**/*.ts"],
    },
  },
});
