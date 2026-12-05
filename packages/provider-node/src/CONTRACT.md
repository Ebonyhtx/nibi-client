# provider-node

Node.js runtime adapters for `@nibi/provider`: personal/builtin provider repositories, file locking, release download/caching, and Node model selection facade construction.

Invariants:

- Depends strictly on `provider` and `shared` (`requires: ["provider", "shared"]`).
- Builtin provider synchronization and Start Plan vs. ordinary provider classification happen exclusively through Node runtime facades (`createNodeModelSelectionFacade`).
- Consumers import via `@nibi/provider-node` (`src/index.ts`) or `src/contract.ts`.
