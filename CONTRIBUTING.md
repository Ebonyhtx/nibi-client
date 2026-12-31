# Contributing to NIBI

Thanks for taking the time to contribute. This repository is the public,
100% pure-Rust NIBI client; it is meant to be buildable, testable, and
understandable without any private service, credential, Electron shell, or
Node.js workspace toolchain.

## Before you start

- Read [AGENTS.md](AGENTS.md) for repository conventions, workspace toolchains,
  and validation rules.
- Read [DESIGN.md](DESIGN.md) before changing desktop UI.
- Read [CONTEXT.md](CONTEXT.md) before changing plugin store behavior.
- Read `kernel/clippy.toml` before editing any crate under `kernel/`.
- For security issues, follow [SECURITY.md](SECURITY.md) instead of opening a
  public issue.

## Development setup

Requirements: Rustup and Git (also listed in [mise.toml](mise.toml)):

- `kernel/` pins Rust `1.95.0` (`kernel/rust-toolchain.toml`).
- `apps/nibi-desktop-gpui/` pins Rust `1.100.0` (`apps/nibi-desktop-gpui/rust-toolchain.toml`).
- `tools/nibi-xtask/` pins Rust `1.100.0` (`tools/nibi-xtask/rust-toolchain.toml`, zero external dependencies).

Enter each directory before invoking `cargo` so `rustup` activates the pinned
toolchain automatically:

```bash
# Build the pure-Rust kernel
cd kernel
cargo build --locked -p nibi-kernel-cli --bin nibi-rs --release

# Run the native GPUI desktop shell
cd ../apps/nibi-desktop-gpui
cargo run --release
```

On Linux, install desktop build libraries first:
`libxkbcommon-dev libxkbcommon-x11-dev libx11-dev libxcb1-dev libwayland-dev libvulkan-dev libfontconfig1-dev pkg-config`.

Useful validation commands:

```bash
# Pure-Rust policy, cleanliness, Actions SHA pinning & CHANGELOG gate
(cd tools/nibi-xtask && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked && cargo run --locked -- check-policy)

# Rust kernel check & clippy
(cd kernel && cargo check --locked --workspace && cargo clippy --locked --workspace --all-targets -- -D warnings)

# GPUI desktop format, lint & tests
(cd apps/nibi-desktop-gpui && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked)

# @nibi-studio/cli npm OIDC launcher unit tests (only needed if touching scripts/rust-cli/npm/)
node --test scripts/rust-cli/npm/package.test.mjs scripts/rust-cli/npm/meta-package.test.mjs
```

Run the checks relevant to your change before opening a pull request. If a check
cannot run in your local environment, say so in the pull request and verify it
in GitHub Actions CI instead of reporting it as passing locally.

## Pull requests

- Keep each pull request focused on one behavior or refactor.
- Describe the background, the design intent, and the behavior before/after.
- For bug fixes, include the trigger, the root-cause evidence, the fix, and the
  regression test.
- Add or update tests when behavior changes. End-to-end kernel/desktop changes
  should update `apps/nibi-desktop-gpui/tests/fake_kernel_contract.rs` or
  `apps/nibi-desktop-gpui/tests/real_kernel_e2e.rs`.
- Do not include generated build output, local data directories, logs, or
  screenshots containing personal paths or credentials.
- By submitting a pull request you agree that your contribution is licensed
  under the Apache License 2.0.

## Public repository rules

These rules are enforced by CI (`tools/nibi-xtask check-policy`) and review:

1. **No secrets or credentials.** Never commit tokens, private keys, cookies,
   signing material, or real provider keys. Test fixtures must use obviously
   fake values.
2. **No internal infrastructure.** Do not add private IP addresses, internal
   hostnames, VPN/SSH details, server paths, or operator runbooks. Public
   product endpoints are fine; private deployment details are not.
3. **No private paths.** Do not commit machine-specific absolute paths (Windows
   drive-letter paths, user home directories, or local cache paths).
4. **100% pure-Rust repository cleanliness.** Do not reintroduce legacy
   Electron/Node/pnpm directories or root configs (`packages/`, `apps/nibi-cli/`,
   `package.json`, `pnpm-lock.yaml`, etc.). Pure-Rust Computer Use lives in
   `apps/nibi-desktop-gpui/src/cua_native_broker.rs` and
   `kernel/crates/cli/src/host_mcp_bridge.rs`.
5. **No self-hosted runners in public workflows.** Public CI runs on
   GitHub-hosted runners only. Do not add `runs-on: [self-hosted, ...]`.
6. **Use `pull_request`, never `pull_request_target`.** Fork pull requests must
   not receive repository secrets.
7. **Least privilege.** Workflows declare `permissions: contents: read` unless a
   step genuinely needs more; document why if it does.
8. **Pin actions.** Third-party actions are pinned to a full 40-char commit SHA.
9. **Public-facing documentation.** Do not document internal business plans,
   pricing, incidents, customer data, or private service topology.

Run `cd tools/nibi-xtask && cargo run --locked -- check-policy` before pushing.

## Code conventions

- Respect `kernel/clippy.toml` inside `kernel/` (no `unwrap()`, `expect()`,
  `unsafe`, `println!`, direct `std::fs`/`std::env`/`std::net`/`tokio::net`).
- Do not add a second state owner or a second write path. Make ownership,
  ordering, and idempotency explicit.
- Keep comments about constraints and root causes, not about mechanical edits.
- Format all Rust files with `rustfmt --edition 2024` (or `cargo fmt`).
- Match the surrounding crate's naming and error-handling conventions.

## Commit messages

Write the subject in English imperative mood as `type(scope): summary` (scope is
optional), using `feat`, `fix`, `docs`, `refactor`, `test`, `chore`, `build`,
`ci`, `perf`, `style`, or `revert`. Keep it at most 72 characters and describe
the user-visible change. Put internal notes in the body.

```text
Good: feat(gpui): add workspace switcher
Bad:  fix: step 3 cleanup
```

You can validate commit messages with:

```bash
cd tools/nibi-xtask && cargo run --locked -- check-commit-msg "feat(gpui): add workspace switcher"
```

## Tests

- Kernel crate unit tests live alongside their modules under `kernel/crates/`.
- GPUI desktop unit tests live under `apps/nibi-desktop-gpui/src/`; integration
  and real-kernel E2E suites live in
  `apps/nibi-desktop-gpui/tests/{fake_kernel_contract,real_kernel_e2e}.rs`.
- Build/packaging/policy CLI tests live in `tools/nibi-xtask/src/`.
- A test that skips due to a missing optional external binary must fail closed
  when `NIBI_REQUIRE_REAL_KERNEL=1` is set in CI.

## Review and merge

- A pull request needs green public CI (`client-gates`, `gpui-desktop`,
  `gpui-desktop-package`, and `rust-gates` / `source-server-release` when
  triggered) and review approval.
- Squash or rebase to keep the history readable.
- Maintainers may ask for a smaller change or a design note before implementation.

## Contact

For non-security questions, open a GitHub issue. For security reports, use the
private channel described in [SECURITY.md](SECURITY.md).
