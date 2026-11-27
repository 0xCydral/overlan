# Contributing

## Commits

[Conventional Commits](https://www.conventionalcommits.org/):
`<type>(<scope>): <summary>` in the imperative mood, lowercase, no period.

- Types: `feat`, `fix`, `refactor`, `perf`, `test`, `docs`, `build`, `ci`, `chore`.
- Scope: the crate or app without the `overlan-` prefix (`proto`, `crypto`,
  `core`, `tun`, `sys`, `ipc`, `ui`, `app`, `service`, `server`), or `workspace`.
- Keep commits focused; explain the *why* in the body when it is not obvious.

Example: `feat(crypto): add sliding replay window`

## Code

- `cargo fmt` and `cargo clippy --all-targets -- -D warnings` must pass.
- No `unsafe` outside platform FFI modules; every `unsafe` block needs a
  `// SAFETY:` comment explaining why it is sound.
- Libraries expose typed errors (`thiserror`); binaries may use `anyhow`.
- No `unwrap`/`expect` on data that comes from the network, disk or users.
  Parsing untrusted input must never panic.
- Public items are documented. Prefer small modules with a clear owner.
- Secrets live in types that zeroize on drop and never implement `Display`
  or print their contents in `Debug`.
- Logging through `tracing`; never log keys, tokens or packet payloads.

## Tests

- Unit tests next to the code (`#[cfg(test)] mod tests`).
- Cross-crate behaviour in `tests/` integration tests.
- Protocol parsers get round-trip tests and malformed-input tests.

## Branches

`main` is always releasable. Work happens on short-lived branches merged
with a clean, linear history.
