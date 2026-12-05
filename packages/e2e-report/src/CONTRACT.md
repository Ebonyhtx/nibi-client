# e2e-report

Node reader helpers (`src/node/index.ts`) and React report viewer (`src/viewer/App.tsx`) for rendering E2E run summaries and trend metrics.

Invariants:

- Self-contained reporting package with zero dependencies on workspace runtime modules (`requires: []`).
- Node summary serialization and browser viewer share strict data shapes from `src/shared/types.ts`.
