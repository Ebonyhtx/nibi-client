# nibi-server-cli

CLI entrypoint, supervisor lifecycle/crash-budget manager, control socket framing, and remote server release staging (`@nibi/server-cli`).

Invariants:

- Depends only on `rpc`, `services`, and `shared` (`requires: ["rpc", "services", "shared"]`).
- All control socket frames and persisted status schemas are validated with `contracts.ts` (`SERVER_CLI_PROTOCOL_VERSION`, `MAX_CONTROL_FRAME_BYTES`).
- Core handoff, update preparation, and uninstallation guard acquire explicit data-root locks before mutating installation directories.
