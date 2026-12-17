# Overlan v0.14.0, frozen

The game room crate exactly as released in v0.14.0 (tag `v0.14.0`, commit
`345914f6d5aba81267513bed36bf26baf3b05302`), used only by the cross-version
tests in `../tests`. Nothing here is built for a release.

- `overlan-lobby`: `crates/overlan-lobby/src` of the tag (Overlan Play's game
  rooms: what players of different versions say over a seat).

As with `../v0.13.0` (whose README explains why this is a copy and not a git
dependency), every `.rs` file is byte-for-byte the tag's, `SHA256SUMS` lists
their hashes (taken with `git show v0.14.0:<path> | sha256sum`) and
`../tests/frozen.rs` checks them. Only `Cargo.toml` is new: the package is
named `overlan-lobby-v014` and the folder is excluded from the workspace.
