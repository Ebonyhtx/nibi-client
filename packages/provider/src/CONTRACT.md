# provider

Platform-independent provider configuration schemas, layered overlays, registry projection, and effective model-selection logic.

Invariants:

- Pure TypeScript + Zod domain/app logic with only `@nibi/shared` as an internal workspace dependency (`requires: ["shared"]`).
- Must stay free of Node filesystem/process APIs so browser, worker, desktop host, and CLI consumers share identical resolution semantics.
- Consumers import via `@nibi/provider` (`src/index.ts`) or `src/contract.ts`.
