# server

Node HTTP/WebSocket RPC server, stdio RPC server, SSH/WSL/Docker remote execution backends, and Source Server transport adapter (`@nibi/server`).

Invariants:

- Depends only on `rpc`, `services`, and `shared` (`requires: ["rpc", "services", "shared"]`).
- Shared Source Server transport types live in `source-server/sourceServerTransportTypes.ts` and never import implementation modules (`sourceServerProbe.ts`, `sourceServerReleaseDownload.ts`, `transportAdapter.ts`), keeping the transport layer cycle-free.
- All HTTP, stdio, remote backend (`./remote/*`), and Source Server (`./source-server/*`) entrypoints declare explicit public exports matching `package.json`.
