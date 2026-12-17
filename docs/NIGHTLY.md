# Opt-in Nightly updates

This branch adds the channel support. It does not publish a feed, sign a
release or change any existing installation.

## Windows testers

Install a channel-aware app **and service** first. Older services have no
selector. Open **Settings → Updates** and select **Nightly**. The service
saves this machine-wide preference under `%ProgramData%\Overlan\updates\channel`.
Missing or unrecognized preferences select **Stable**. Linux updates stay manual.

A switch waits for any in-flight download, clears the previous offer and
requests a fresh check. The channel shown is the service's saved choice.
It selects future updates, not the running player. Nightly builds are
experimental and use the same automatic installation policy as Stable.
An unpublished feed offers nothing. There is no fallback to another feed.
**Returning to Stable needs a strictly newer Stable build.** Switching back
does not downgrade, reinstall an equal version or disable an installed feature.

## Local build and tests

Use the workspace Rust toolchain, the platform dependencies from
`.github/workflows/build.yml` and a checkout with the pinned mGBA submodule.
Use separate output directories to keep the two players apart:

```sh
cargo build --locked --release --target-dir target/stable -p overlan-play
cargo build --locked --release --target-dir target/nightly -p overlan-play --features nightly-streaming
cargo test --locked -p overlan-update -p overlan-sign -p overlan-ipc
cargo test --locked -p overlan-service updater
cargo test --locked -p overlan-service --test service update
cargo test --locked -p overlan
cargo test --locked -p overlan-play share::
cargo test --locked -p overlan-play --features nightly-streaming share::
```

For the Windows test installer, use the Windows packaging job on the
`nightly` branch. For a local equivalent, build the payload first:

```powershell
cargo build --release --locked -p overlan-service -p overlan -p overlan-play --features overlan-play/nightly-streaming
# Place the verified amd64 wintun.dll in target/release as in build.yml.
cargo build --release --locked -p overlan-setup --features payload
$env:OVERLAN_SNAPSHOTS = 'settings-updates'
cargo test --locked -p overlan snapshots -- --nocapture
```

The experiment belongs to the **host**. With an authorized core and game,
run the Nightly player on the host and a compatible player on two guests:

```sh
target/nightly/release/overlan-play --core <core> --game <game> --host --mode share --players 3
overlan-play --join <host-ip>
```

Use Auto quality. Compare the same game and network with the Stable host.
Impair only one guest. Check the host log for bitrate scale, NACKs and
resends, then restore that link and disconnect the guest. Each viewer has
its own loss history and repair suppression. The single encoder uses the
lowest fresh Auto scale. Samples expire after three seconds. Everyone still
receives the same picture and parity. Repeat with fixed quality, a supported
external emulator and a rollback game before promotion. No packet format,
rollback algorithm or codec changed. Unit tests do not measure WAN performance.

## Release operator

Use the existing Windows signing environment, a clean source checkout
synced with its matching origin branch, and authorized GitHub access.
Choose a fresh numeric triple greater than both channels' tags. Do not run
concurrent publishers. Example commands below use illustrative versions.

```powershell
# Local rehearsal only. Still requires the signing key; placeholders are not installable.
.\scripts\publish-release.ps1 -Nightly -Version 0.14.2 -DryRun -Notes 'Shared-screen feedback test'
# Real publication from nightly only. Creates and pushes a version commit and tag.
.\scripts\publish-release.ps1 -Nightly -Version 0.14.2 -Notes 'Shared-screen feedback test'
# Verify a downloaded pair without a private key:
cargo run --locked -p overlan-sign -- --nightly verify latest.json --installer Overlan-Setup.exe
```

The workflow selects `nightly-streaming` only for the exact Nightly tag
or a manual run on `nightly`. The publisher requires a successful tag build
at the release commit and an exact installer version. It creates the
versioned prerelease `v0.14.2-nightly`, verifies its assets, then creates
or updates only `latest.json` on the separate `nightly` prerelease. The
release repository must allow asset updates on that rolling prerelease.
Never reuse a versioned tag. If pointer verification fails, inspect both
public assets before retrying; do not redirect Latest or replace an installer.

The fixed Nightly manifest path in `Jchnc/overlan-releases` is
`releases/download/nightly/latest.json`. The signed installer path is
`releases/download/v0.14.2-nightly/Overlan-Setup.exe`. The verifier chooses
the Ed25519 domain locally: `overlan/update/nightly/1\0` for Nightly,
`overlan/update/1\0` for Stable. Stable retains `releases/latest/download/latest.json`
and `vX.Y.Z`. For a separately approved Stable release, use `main` without
`-Nightly` and a higher version. Promoting the streaming feature requires
an explicit change to Stable packaging after validation.
