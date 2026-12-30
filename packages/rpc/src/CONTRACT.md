# rpc

In-process and transport-agnostic IPC/RPC primitives modeled after VS Code channels (`Event`, `Emitter`, `VSBuffer`, `ChannelClient`, `ChannelServer`, `ProxyChannel`, `PersistentProtocol`).

Invariants:

- `rpc` sits at the bottom of the workspace dependency graph (`requires: []`); it must never import domain services, Electron, or React.
- All channel requests support cooperative cancellation via `CancellationToken`, and events follow `Event<T>` disposable subscription semantics.
- Consumers import only `@nibi/rpc` (`src/index.ts`) or `src/contract.ts`.
