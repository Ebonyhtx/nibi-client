# NIBI

<div align="center">
  <img src="public/logo/icons/1024x1024.png" alt="NIBI" width="120" height="120" />

  <p><strong>Local-first, pure-Rust host, zero-Electron / zero-Node-runtime open-source desktop AI workspace.</strong></p>

  <p>
    <a href="README.md">简体中文</a> ·
    <a href="SELF_HOSTING.md">Self-Hosting</a> ·
    <a href="ROADMAP.md">Roadmap</a> ·
    <a href="docs/README.md">Documentation</a> ·
    <a href="CHANGELOG.md">Changelog</a> ·
    <a href="docs/release-process.md">Release process</a>
  </p>
</div>

NIBI is an independent open-source AI workspace and general-purpose desktop agent built on the **Route B pure-Rust host architecture**: a `tao` + `wry` desktop host (native Windows WebView2 / Linux `webkit2gtk-4.1`) embeds the compile-time Vite Folio Desk frontend directly into a single Rust binary alongside the pure-Rust `nibi-rs` kernel—delivering conversations, syntax-highlighted diffs, terminals, file trees, Git, MCP/plugins, remote workspaces, and self-hosted mobile remote control with zero Electron, zero Node.js runtime, zero centralized official backend, zero telemetry, and zero paid plugin locks.

All model requests go 100% directly to your own API keys, custom OpenAI/Anthropic-compatible Base URLs, or local models (Ollama, vLLM, llama.cpp, etc.).

## Download and install

- **Official releases**: [GitHub Releases](https://github.com/Ebonyhtx/nibi-client/releases) (auto-updater queries GitHub Releases directly by default, with optional `NIBI_UPDATE_FEED_URL` override for self-hosted mirrors)
- **Windows (`x64`)**: NSIS installer (bundled pure-Rust `nibi-rs` kernel, zero Node.js runtime)
- **Linux (`x64`)**: zero-FUSE pure-Rust `.AppImage`, `.deb`, `.rpm`, and `.pkg.tar.zst` (zero `curl`, zero Node.js)
- **Remote Source Server (Linux `x64` / `arm64`)**: standalone `nibi-rs serve` archive — see [SELF_HOSTING.md](SELF_HOSTING.md)
- **CLI (Linux `x64`/`arm64` and Windows `x64`)**: `npm install -g @nibi-studio/cli` (distributes prebuilt pure-Rust `nibi-rs` binaries; macOS and Android npm platform packages are not published)

See [CHANGELOG.md](CHANGELOG.md) for release history.

### Integrity Verification (`SHA256SUMS.txt`) & Windows SmartScreen

As an independent open-source project, NIBI has **cancelled the commercial Windows code-signing certificate plan (former `W4-04` certificate procurement)**. All public binaries are built transparently via GitHub Actions and published alongside `SHA256SUMS.txt` and CycloneDX SBOM files. Always verify the SHA-256 digest before running a downloaded installer:

- **Windows (PowerShell)**:
  ```powershell
  Get-FileHash .\NIBI-*-windows-x64-setup.exe -Algorithm SHA256
  # or with certutil:
  certutil -hashfile .\NIBI-*-windows-x64-setup.exe SHA256
  ```
  Compare the digest character-for-character against `SHA256SUMS.txt` on the matching GitHub Release page.
- **Linux**:
  ```bash
  sha256sum -c SHA256SUMS.txt --ignore-missing
  ```
- **Windows SmartScreen notice**: Because installers are unsigned, Windows Defender SmartScreen may show *"Windows protected your PC"* on first launch. After verifying the `SHA256SUMS.txt` digest matches, click **More info → Run anyway** to proceed, or build directly from source below.

## Why NIBI

- **Decentralized & local-first**: No mandatory cloud account, no background polling of centralized servers, and no default telemetry. Conversation sharing defaults to local standalone single-file HTML / Markdown export; diagnostics export a local redacted `.zip` bundle and link to GitHub Issues.
- **Go from conversation to work**: Read files, run commands, inspect syntax-highlighted diffs, and preview artifacts in one window.
- **Long sessions stay together**: Tasks, queues, subagents, background work, scheduled automations, and recovery live in one workspace.
- **The same experience local and remote**: Local projects, SSH, WSL, Docker, and pure-Rust `nibi-rs serve` remote workspaces share session and permission semantics.
- **BYO-Relay / LAN / Tailscale remote control**: Zero official relay servers. Connect your phone via a self-hosted `wss://` relay, LAN `ws://192.168.x.x`, or Tailscale (`100.x.y.z` / `*.ts.net`). Pairing QR codes carry only a one-time CSPRNG ticket—never long-lived secrets. See [SELF_HOSTING.md](SELF_HOSTING.md).
- **Open, unlocked plugin ecosystem**: Pure-Rust plugin sandbox, built-in Host MCP bridge (`nibi-rs __internal-host-mcp`), skills, hooks, and `RustWorkflowEngine`. Free built-in skills work offline out of the box with zero built-in remote marketplace URL; users can add any custom GitHub, HTTPS (`marketplace.json`), or local folder plugin source while retaining full SHA-256 package integrity verification, revocation checks, and local permission toggles.
- **Pure-Rust desktop host + compile-time static UI**: `tao` + `wry` (WebView2 / webkit2gtk-4.1) pure-Rust host embedding the compile-time Vite Folio Desk bundle, paired with the `nibi-rs` kernel and zero-dependency `tools/nibi-xtask` packaging/policy CLI—zero Electron and zero Node.js runtime in shipped binaries.

## What you can do

| Scenario                 | What NIBI provides                                                                 |
| ------------------------ | ---------------------------------------------------------------------------------- |
| Write code and fix bugs  | Locate, change, run, and verify in one conversation with inline highlighted diffs  |
| Maintain large codebases | Multi-workspace tabs, multi-level file tree, Git inspector, and parallel sessions  |
| Run long tasks           | Queues, subagents, background execution, automations, recovery, and alerts         |
| Develop & host remotely  | SSH, WSL, Docker, and pure-Rust `nibi-rs serve` in one place                       |
| Stay in the loop         | Self-hosted BYO-Relay / LAN / Tailscale mobile remote control with NIBI-GO         |
| Extend workflows         | Built-in skills, custom GitHub/HTTPS/local plugin sources, MCP, hooks, CUA, workflows |

## Product principles

- **Local-first & self-owned**: Projects, sessions, and configuration stay on your device by default; every remote endpoint is explicitly opt-in.
- **Results must be inspectable**: Tool calls, file changes, and execution results can be reviewed; "the model says it is done" is not completion.
- **Capabilities have boundaries**: Unavailable capabilities are stated clearly; NIBI does not fake success or silently take another path.
- **Recoverable**: Long tasks, sessions, and subagents have recovery paths instead of forcing a restart from scratch.

## Repository layout (Pure-Rust Host + Compile-Time Static Frontend)

| Path | Role | Toolchain |
| --- | --- | --- |
| `packages/*` | Whitelisted compile-time pure-browser frontend workspace (`@nibi/ui`, `@nibi/client`, `@nibi/rpc`, `@nibi/shared`, `@nibi/provider`, `@nibi/design-runtime`, `@nibi/model-option-map`, browser subset of `@nibi/services`, pure-renderer subset of `@nibi/desktop`; compiled into static assets via Vite at build time only—zero Electron or Node runtime backend) | Node 24 + `pnpm` (build-time only) |
| `apps/nibi-desktop-gpui/` | Pure-Rust `tao` + `wry` (WebView2 / webkit2gtk-4.1) desktop host embedding `packages/desktop/out/renderer/` at compile time (pure-Rust CUA broker, embedded browser, zero-Node plugin host, local RPC bridge) | Rust `1.100.0` |
| `kernel/` | Pure-Rust `nibi-rs` kernel (CLI / TUI / `app-server` / `serve` zero-Node gateway & embedded Web UI / `__internal-host-mcp` built-in MCP bridge / `RustWorkflowEngine`) | Rust `1.95.0` |
| `tools/nibi-xtask/` | Zero-dependency pure-`std` CLI for policy checks, desktop packaging (NSIS / zero-FUSE `.AppImage` / `.deb` / `.rpm` / `.pkg.tar.zst`), Source Server packaging, CycloneDX SBOM, compliance, and installer E2E | Rust `1.100.0` |
| `VERSION` | Single product version source (`4.3.0`) | — |
| `scripts/rust-cli/npm/` | `@nibi-studio/cli` npm OIDC launcher templates and packager (`linux-x64` / `linux-arm64` / `win32-x64`) | npm distribution only |

> Legacy Electron and Node.js desktop backend code has been removed and is permanently blocked by `nibi-xtask check-policy`; shipped desktop binaries contain zero Electron or Node.js runtime.

## Platforms

- **Windows (`x64`)**: Desktop NSIS installer and `@nibi-studio/cli` prebuilt CLI binary.
- **Linux (`x64` / `arm64`)**: Desktop `.AppImage` / `.deb` / `.rpm` / `.pkg.tar.zst` (`x64`), `nibi-rs serve` Source Server archives (`x64` and `arm64`), and `@nibi-studio/cli` prebuilt CLI binaries (`x64` and `arm64`).
- **macOS**: Not included in the active CI matrix or prebuilt distribution; the open-source release focuses on Windows and Linux.

## Build from source

Requirements: Rustup, Git, and build-time Node.js 24 + `pnpm` (only for compiling the static Vite renderer bundle; no Node.js is required at runtime). `kernel/` pins Rust `1.95.0` (`kernel/rust-toolchain.toml`), while `apps/nibi-desktop-gpui/` and `tools/nibi-xtask/` pin Rust `1.100.0`. Enter each workspace directory before invoking `cargo` so `rustup` selects the pinned toolchain automatically.

```bash
# 1. Build the compile-time static frontend bundle (outputs packages/desktop/out/renderer/)
pnpm install --frozen-lockfile
pnpm run build:renderer

# 2. Build the pure-Rust kernel (Rust 1.95.0)
cd kernel
cargo build --locked -p nibi-kernel-cli --bin nibi-rs --release

# 3. Launch the pure-Rust WebView desktop host (Rust 1.100.0)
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
| `cd tools/nibi-xtask && cargo run --locked -- check-policy` | Public repo policy, Route B frontend whitelist & zero-Electron/Node-backend gate, retired-domain & private-repo-name guard, pinned Actions SHA, and CHANGELOG cadence gate |
| `cd tools/nibi-xtask && cargo run --locked -- package-desktop --os linux --arch x64` | Linux packaging (zero-FUSE `.AppImage` / `.deb` / `.rpm` / `.pkg.tar.zst` + `SHA256SUMS.txt` + SBOM + compliance) |
| `cd tools/nibi-xtask && cargo run --locked -- package-desktop --os windows --arch x64` | Windows NSIS packaging + `SHA256SUMS.txt` + SBOM + zero-Node compliance gate |
| `cd tools/nibi-xtask && cargo run --locked -- package-server --target linux-x64 --kernel ../../kernel/target/release/nibi-rs --out ../../dist-server --smoke` | Pure-Rust `nibi-rs serve` Source Server tarball and manifest smoke test |
| `cd tools/nibi-xtask && cargo run --locked -- generate-notices --write ../../THIRD-PARTY-NOTICES.md` | Generate unified pure-Rust third-party notices |

On Linux, install system libraries before building the desktop host: `libgtk-3-dev libwebkit2gtk-4.1-dev libjavascriptcoregtk-4.1-dev libsoup-3.0-dev libxkbcommon-dev libx11-dev libxcb1-dev libfontconfig1-dev pkg-config`.

## Documentation

- [Self-hosting & BYO-Relay guide](SELF_HOSTING.md)
- [Open-source roadmap](ROADMAP.md)
- [Development docs](docs/README.md)
- [GPUI desktop README](apps/nibi-desktop-gpui/README.md)
- [Phase 4 release compliance](docs/desktop/gpui-phase4-release-compliance.md)
- [Release process](docs/release-process.md)

## Contributing

- Read [CONTRIBUTING.md](CONTRIBUTING.md) and [AGENTS.md](AGENTS.md) before opening a pull request.
- Report security issues privately via GitHub Security Advisories as described in [SECURITY.md](SECURITY.md); do not open a public issue.
- The code of conduct is in [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## License

First-party code is released under the [Apache License 2.0](LICENSE). Upstream provenance, third-party components, and redistribution boundaries are described in [LICENSING.md](LICENSING.md), [NOTICE.md](NOTICE.md), and [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). NIBI names and marks are covered by [TRADEMARKS.md](TRADEMARKS.md).
