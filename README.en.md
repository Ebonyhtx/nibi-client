# NIBI

<div align="center">
  <img src="public/logo/icons/1024x1024.png" alt="NIBI" width="120" height="120" />

  <p><strong>Bring long, dense development work into one window.</strong></p>

  <p>
    <a href="README.md">简体中文</a> ·
    <a href="docs/README.md">Documentation</a> ·
    <a href="CHANGELOG.md">Changelog</a> ·
    <a href="docs/release-process.md">Release process</a>
  </p>
</div>

NIBI is a 100% pure-Rust AI workspace for real development work. Its native GPUI desktop client and `nibi-rs` kernel share one low-overhead context across conversations, terminals, files, Git, plugins, remote workspaces, and mobile remote control—with zero Electron and zero Node.js runtime bundled.

It is built for long-running coding sessions and for developers who move between multiple projects, conversations, and machines.

## Download and install

- Official download: <https://nibistudio.cn>
- Windows: NSIS installer (bundled pure-Rust kernel, zero Node.js runtime)
- Linux: zero-FUSE pure-Rust AppImage, `.deb`, `.rpm`, and `.pkg.tar.zst` (zero `curl`, zero Node.js)
- CLI (Linux, macOS, and Windows): `npm install -g @nibi-studio/cli` (distributes prebuilt pure-Rust `nibi-rs` binaries)
- The Android npm platform package is no longer published as of 4.1.1 (NIBI-GO builds its own kernel).

See [CHANGELOG.md](CHANGELOG.md) for changes and [GitHub Releases](https://github.com/Ebonyhtx/nibi-client/releases) for previous versions.

## Why NIBI

- **Go from conversation to work**: read files, run commands, inspect diffs, and preview artifacts without copying results into another tool.
- **Long sessions stay together**: tasks, queues, subagents, background work, scheduled automations, and recovery live in one workspace.
- **The same experience local and remote**: local projects, SSH, WSL, Docker, and pure-Rust `nibi-rs serve` remote workspaces share session and permission semantics.
- **Continue away from the desk**: scan a QR code via Relay V2 to inspect progress, answer questions, and handle waiting work from your phone.
- **Extend your own way**: pure-Rust plugin sandbox, built-in Host MCP bridge (`nibi-rs __internal-host-mcp`), skills, hooks, and the built-in `RustWorkflowEngine`.
- **Full-stack pure Rust**: native GPUI desktop shell + `nibi-rs` kernel + zero-dependency `tools/nibi-xtask` build, packaging, SBOM, and compliance CLI.

## What you can do

| Scenario                 | What NIBI provides                                                        |
| ------------------------ | ------------------------------------------------------------------------- |
| Write code and fix bugs  | Locate, change, run, and verify in one conversation                       |
| Maintain large codebases | Multi-workspace tabs, tasks, and sessions with their context preserved    |
| Run long tasks           | Queues, subagents, background execution, automations, recovery, and alerts |
| Develop remotely         | SSH, WSL, Docker, and pure-Rust `nibi-rs serve` in one place              |
| Stay in the loop         | Mobile control for progress, replies, and pending actions                 |
| Extend workflows         | Plugins, MCP, skills, hooks, pure-Rust native CUA, and dynamic workflows  |

## Product principles

- **Local-first**: projects, sessions, and configuration stay on your device by default; remote access is explicit.
- **Results must be inspectable**: tool calls, file changes, and execution results can be reviewed; "the model says it is done" is not completion.
- **Capabilities have boundaries**: unavailable capabilities are stated clearly; NIBI does not fake success or silently take another path.
- **Recoverable**: long tasks, sessions, and subagents have recovery paths instead of forcing a restart from scratch.

## Repository layout (100% Pure Rust)

| Path | Role | Toolchain |
| --- | --- | --- |
| `apps/nibi-desktop-gpui/` | Native GPUI + gpui-kit desktop application (pure-Rust CUA broker, embedded WebView2 browser, zero-Node plugin host) | Rust `1.100.0` |
| `kernel/` | Pure-Rust `nibi-rs` kernel (CLI / TUI / `app-server` / `serve` zero-Node gateway & embedded Web UI / `__internal-host-mcp` built-in MCP bridge / `RustWorkflowEngine`) | Rust `1.95.0` |
| `tools/nibi-xtask/` | Zero-dependency pure-`std` CLI for policy checks, desktop packaging (NSIS / zero-FUSE `.AppImage` / `.deb` / `.rpm` / `.pkg.tar.zst`), Source Server packaging, CycloneDX SBOM, compliance, and installer E2E | Rust `1.100.0` |
| `VERSION` | Single product version source (`4.3.0`) | — |
| `scripts/rust-cli/npm/` | `@nibi-studio/cli` npm OIDC launcher templates and packager | npm distribution only |

> The legacy Electron / TypeScript / Node.js desktop codebase has been retired under `W4-07` and archived in `NIBI-Client-archive`.

## Platforms

- Desktop builds are provided for Windows (x64) and Linux (x64), and Source Server archives for Linux (`x64` and `arm64`).
- macOS supports source builds and CI verification; package distribution is deferred.
- Public-source builds are unsigned. Official distribution uses the official release channel.

## Build from source

Requirements: Rustup and Git. `kernel/` pins Rust `1.95.0` (`kernel/rust-toolchain.toml`), while `apps/nibi-desktop-gpui/` and `tools/nibi-xtask/` pin Rust `1.100.0`. Enter each workspace directory before invoking `cargo` so `rustup` selects the pinned toolchain automatically.

```bash
# 1. Build the pure-Rust kernel (Rust 1.95.0)
cd kernel
cargo build --locked -p nibi-kernel-cli --bin nibi-rs --release

# 2. Launch the native GPUI desktop client (Rust 1.100.0)
cd ../apps/nibi-desktop-gpui
cargo run --release
```

To isolate application data via `NIBI_*` / `ShellPaths` (see [docs/desktop/gpui-shell-paths.md](docs/desktop/gpui-shell-paths.md)):

```bash
NIBI_DATA_BASE_DIR="$HOME/.nibi-dev" cargo run --release
```

Common engineering and packaging commands via pure-Rust `tools/nibi-xtask` (zero Node.js):

| Command | Purpose |
| --- | --- |
| `cd tools/nibi-xtask && cargo run --locked -- check-policy` | Public repo policy, pure-Rust cleanliness, pinned Actions SHA, and CHANGELOG cadence gate |
| `cd tools/nibi-xtask && cargo run --locked -- package-desktop --os linux --arch x64` | Linux packaging (zero-FUSE `.AppImage` / `.deb` / `.rpm` / `.pkg.tar.zst` + SBOM + compliance) |
| `cd tools/nibi-xtask && cargo run --locked -- package-desktop --os windows --arch x64` | Windows NSIS packaging + SBOM + zero-Node compliance gate |
| `cd tools/nibi-xtask && cargo run --locked -- package-server --target linux-x64 --kernel ../../kernel/target/release/nibi-rs --out ../../dist-server --smoke` | Pure-Rust `nibi-rs serve` Source Server tarball and manifest smoke test |
| `cd tools/nibi-xtask && cargo run --locked -- generate-notices --write ../../THIRD-PARTY-NOTICES.md` | Generate unified pure-Rust third-party notices |

On Linux, install system libraries before building the GPUI desktop app: `libxkbcommon-dev libxkbcommon-x11-dev libx11-dev libxcb1-dev libwayland-dev libvulkan-dev libfontconfig1-dev pkg-config`.

See [apps/nibi-desktop-gpui/README.md](apps/nibi-desktop-gpui/README.md), the [GPUI migration plan](docs/desktop/gpui-desktop-migration-plan.md), and the [local handoff guide](docs/desktop/gpui-local-handoff.md).

## Documentation

- [Development docs](docs/README.md)
- [GPUI desktop README](apps/nibi-desktop-gpui/README.md)
- [Phase 4 release compliance](docs/desktop/gpui-phase4-release-compliance.md)
- [Release process](docs/release-process.md)

## Contributing

- Read [CONTRIBUTING.md](CONTRIBUTING.md) and [AGENTS.md](AGENTS.md) before opening a pull request.
- Report security issues privately as described in [SECURITY.md](SECURITY.md); do not open a public issue.
- The code of conduct is in [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## License

First-party code is released under the [Apache License 2.0](LICENSE). Upstream provenance, third-party components, and redistribution boundaries are described in [LICENSING.md](LICENSING.md), [NOTICE.md](NOTICE.md), and [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). NIBI names and marks are covered by [TRADEMARKS.md](TRADEMARKS.md).
