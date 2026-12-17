# Overlan v0.13.0, frozen

The engine, server and the crates they need exactly as released in v0.13.0
(tag `v0.13.0`, commit `2f8db4b46adcec00a75b2a9b028f79a734d36657`), used only by
the cross-version tests in `../tests`. Nothing here is built for a release.

- `overlan-proto`, `overlan-crypto`, `overlan-core`: `crates/<name>/src` of the tag.
- `overlan-server`: `apps/overlan-server/src` of the tag, without `main.rs`
  (only the library is needed).

Every `.rs` file is byte-for-byte the tag's; `SHA256SUMS` lists their hashes,
taken from the tag's git objects, and a test (`../tests/frozen.rs`) checks
them, so the copy cannot drift. Only the `Cargo.toml` files are new: each
package gets a `-v013` suffix so it can sit next to the current crate of the
same name, and its dependencies are spelled out because the folder is excluded
from the workspace (see the root `Cargo.toml`), which also keeps the copy out of
`cargo clippy --workspace`.

Why a copy rather than a git dependency on the tag: a git dependency on this
repository makes Cargo fetch it with its submodules (third_party/mgba, tens of
megabytes) on every machine and CI runner that resolves the workspace,
including release builds, and needs the network. A path dependency works
offline, in CI and in `--locked` builds alike.

## Adding the next release

When a later release has to be tested against too, copy its sources the same
way into a sibling folder, for example:

```sh
mkdir -p crates/overlan-compat/v0.14.0
git archive v0.14.0 crates/overlan-proto/src crates/overlan-crypto/src \
  crates/overlan-core/src apps/overlan-server/src | tar -x -C crates/overlan-compat/v0.14.0
```

then move the crates up one level, drop `overlan-server/src/main.rs`, write
manifests like these, generate `SHA256SUMS` from the tag
(`git show v0.14.0:<path> | sha256sum`), add the folder to the workspace's
`exclude`, and add the version to the tests.
