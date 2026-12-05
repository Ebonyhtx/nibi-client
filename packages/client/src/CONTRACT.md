# client

Renderer and browser-side RPC client accessors (`RemoteServiceAccess`), WebSocket / MessagePort connectors, and acknowledged web-remote relay protocols.

Invariants:

- Declares `requires: ["rpc", "services", "shared", "web-remote-relay"]`; never imports Electron main-process modules or Node server internals directly.
- Transport connectors return disposable channel bindings (`IDisposable`) backed by `@nibi/rpc`.
- Consumers import via `@nibi/client` (`src/index.ts`), `@nibi/client/globals` (`src/globals.d.ts`), or `src/contract.ts`.
