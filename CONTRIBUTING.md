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
- Network behaviour is tested on the deterministic simulator in
  `crates/overlan-core/tests/support` (loss, NATs, restarts, sleep).
- Members update at different times: `crates/overlan-compat` runs the last
  release (frozen in `crates/overlan-compat/v0.13.0`) and this build together,
  around either server, and a mixed pair must do as well as a pair of the
  sending member's version. A change that breaks it breaks real games.

## Branches

`main` is always releasable. Work happens on short-lived branches merged
with a clean, linear history.
