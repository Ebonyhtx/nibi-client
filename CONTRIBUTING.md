# Contributing to NIBI

Thanks for taking the time to contribute. This repository is the public NIBI
client; it is meant to be buildable, testable, and understandable without any
private service or credential.

## Before you start

- Read [AGENTS.md](AGENTS.md) for repository conventions and validation rules.
- Read [docs/architecture/architecture-governance.md](docs/architecture/architecture-governance.md)
  before changing module boundaries.
- Read [DESIGN.md](DESIGN.md) before changing UI.
- Read [CONTEXT.md](CONTEXT.md) before changing plugin store behavior.
- For security issues, follow [SECURITY.md](SECURITY.md) instead of opening a
  public issue.

## Development setup

Requirements: Node.js 24.22.1, pnpm 10.33.2, and Git (pinned in
[mise.toml](mise.toml)); the Rust kernel uses Rust 1.95.0
(`kernel/rust-toolchain.toml`), and the GPUI shell pins Rust 1.100.0
(`apps/nibi-desktop-gpui/rust-toolchain.toml`).

```bash
pnpm bootstrap
pnpm dev:desktop
```

Useful commands:

```bash
pnpm lint
pnpm typecheck
pnpm test:architecture
pnpm test:unit:changed   # local changes only; fastest everyday loop
pnpm test:unit           # full unit suite before a release
pnpm check:public-repo
```

See [docs/testing/test-command-guide.md](docs/testing/test-command-guide.md) for
which command to use while iterating, before pushing, and before a release, plus
measured timings.

Run the checks relevant to your change before opening a pull request. If a check
cannot run in your environment, say so in the pull request instead of reporting
it as passing.

## Pull requests

- Keep each pull request focused on one behavior or refactor.
- Describe the background, the design intent, and the behavior before/after.
- For bug fixes, include the trigger, the root-cause evidence, the fix, and the
  regression test.
- Add or update tests when behavior changes. UI interaction changes need a
  rendered or end-to-end check where practical.
- Do not include generated build output, local data directories, logs, or
  screenshots containing personal paths or credentials.
- By submitting a pull request you agree that your contribution is licensed
  under the Apache License 2.0.

## Public repository rules

These rules are enforced by CI and review:

1. **No secrets or credentials.** Never commit tokens, private keys, cookies,
   signing material, or real provider keys. Test fixtures must use obviously
   fake values.
2. **No internal infrastructure.** Do not add private IP addresses, internal
   hostnames, VPN/SSH details, server paths, or operator runbooks. Public
   product endpoints are fine; private deployment details are not.
3. **No private paths.** Do not commit absolute paths such as `D:\...`,
   `/Users/<name>/...`, or machine-specific cache locations.
4. **Computer Use is part of the public product.** `packages/computer-use` is the
   Apache-2.0 implementation (Helper, runtime, engine adapter, tests); it uses
   the MIT `@trycua/cua-driver` and keeps vendor provenance. The private repo
   only holds release signing, internal runbooks, and publishing operations —
   it is not where the CUA code lives.
5. **No self-hosted runners in public workflows.** Public CI runs on
   GitHub-hosted runners only. Do not add `runs-on: [self-hosted, ...]`.
6. **Use `pull_request`, never `pull_request_target`.** Fork pull requests must
   not receive repository secrets.
7. **Least privilege.** Workflows declare `permissions: contents: read` unless a
   step genuinely needs more; document why if it does.
8. **Pin actions.** Third-party actions are pinned to a full commit SHA.
9. **Public-facing documentation.** Do not document internal business plans,
   pricing, incidents, customer data, or private service topology.

Run `pnpm check:public-repo` before pushing. It scans tracked text files for the
patterns above and fails with file/line details.

## Code conventions

- Prefer the existing module boundaries and public entry points.
- Do not add a second state owner or a second write path. Make ownership,
  ordering, and idempotency explicit.
- Use the shared UI primitives and semantic tokens.
- Keep comments about constraints, not about the change itself.
- Use asynchronous file and network I/O.
- Do not introduce circular dependencies or cross-domain implementation imports.
- Match the surrounding code's naming and comment density.

## Commit messages

Write the subject in English imperative mood as `type(scope): summary` (scope is
optional), using `feat`, `fix`, `docs`, `refactor`, `test`, `chore`, `build`,
`ci`, `perf`, `style`, or `revert`. Keep it at most 72 characters and describe
the user-visible change. Put internal bookkeeping, step numbers, and phase notes
in the body.

```text
Good: feat(desktop): add workspace switcher
Bad:  fix: 第 3 步 收口插件商店
```

The `commit-msg` hook checks the first line; the rules live in
`scripts/check-commit-message.mjs`.

## Tests

- Unit tests live next to the package they cover.
- Desktop interaction tests live under `packages/desktop/test/e2e/`.
- Architecture tests live under `scripts/test/`.
- A test that silently skips must say why; do not turn a missing dependency into
  a passing test.

## Review and merge

- A pull request needs a green public CI run and review approval.
- Squash or rebase to keep the history readable.
- Maintainers may ask for a smaller change or a design note before implementation.

## Contact

For non-security questions, open a GitHub issue. For security reports, use the
private channel described in [SECURITY.md](SECURITY.md).
