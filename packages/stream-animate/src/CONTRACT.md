# stream-animate

Standalone developer playground and telemetry tool for inspecting token-streaming frame timing and pacing forecasts.

Invariants:

- Self-contained developer tool with zero dependencies on product runtime modules (`requires: []`).
- Shared metric types live in `src/shared/types.ts` and are consumed uniformly by both the Vite viewer (`App.tsx`) and local runner server (`server/index.ts`).
