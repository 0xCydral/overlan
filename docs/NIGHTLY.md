# Opt-in Nightly updates

Overlan has two update channels. **Stable** is built from `main` and is the
default. **Nightly** is built from the `nightly` branch: experimental work
lands there first and moves to `main` once it has proven itself. Only the
owner of the signing key publishes either channel.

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
Use separate output directories to keep the two players apart. The branch makes
the difference: build the first from `main` and the second from `nightly`.

```sh
git switch main
cargo build --locked --release --target-dir target/stable -p overlan-play
git switch nightly
cargo build --locked --release --target-dir target/nightly -p overlan-play
cargo test --locked -p overlan-update -p overlan-sign -p overlan-ipc
cargo test --locked -p overlan-service updater
cargo test --locked -p overlan-service --test service update
cargo test --locked -p overlan
cargo test --locked -p overlan-play share::
cargo test --locked -p overlan-play --test hosted_latency --test frame_fidelity
```

For the Windows test installer, use the Windows packaging job on the
`nightly` branch. For a local equivalent, build the payload first:

```powershell
cargo build --release --locked -p overlan-service -p overlan -p overlan-play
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
Impair only one guest. Check the host log for bitrate scale, NACKs, resends
and `low_viewers`, then restore that link and disconnect the guest. Since
v0.16.0 a struggling viewer moves to the lower stream instead of lowering
everyone's picture (upstream's design; the earlier Nightly-only per-viewer
congestion experiment was dropped in its favour). Repeat with fixed quality,
a supported external emulator and a rollback game before promotion. Unit
tests do not measure WAN performance.

## Release operator

Use the existing Windows signing environment, a clean source checkout
synced with its matching origin branch, and authorized GitHub access.
Choose a fresh numeric triple greater than both channels' tags and the
workspace version. Do not run
concurrent publishers. Example commands below use illustrative versions.

```powershell
# Local rehearsal only. Still requires the signing key; placeholders are not installable.
.\scripts\publish-release.ps1 -Nightly -Version 0.16.1 -DryRun -Notes 'Shared-screen feedback test'
# Real publication from nightly only. Creates and pushes a version commit and tag.
.\scripts\publish-release.ps1 -Nightly -Version 0.16.1 -Notes 'Shared-screen feedback test'
# Verify a downloaded pair without a private key:
cargo run --locked -p overlan-sign -- --nightly verify latest.json --installer Overlan-Setup.exe
```

The publisher waits for the tag build at the release commit (or takes
files built elsewhere for a new version, with `-ArtifactsDir`) and requires an
exact installer version. It creates the
versioned prerelease `v0.16.1-nightly`, verifies its assets, then creates
or updates only `latest.json` on the separate `nightly` prerelease. The
release repository must allow asset updates on that rolling prerelease.
If the tag build fails for a reason outside the code (a network timeout),
run it again with `gh run rerun <id> --failed` and finish with the same
command plus `-Resume`. If the code has to change, fix it and release the
next version number. Never reuse a versioned tag. If pointer verification fails, inspect both
public assets before retrying; do not redirect Latest or replace an installer.

`-Resume` cannot finish a release that is already public. If the script
stopped after publishing `v0.16.1-nightly` but before updating the `nightly`
prerelease, verify the signed manifest and upload that same file by hand:

```powershell
cargo run --locked -p overlan-sign -- --nightly verify dist\release-0.16.1-nightly\latest.json --installer dist\release-0.16.1-nightly\Overlan-Setup.exe
gh release upload nightly --repo Jchnc/overlan-releases dist\release-0.16.1-nightly\latest.json --clobber
```

The fixed Nightly manifest path in `Jchnc/overlan-releases` is
`releases/download/nightly/latest.json`. The signed installer path is
`releases/download/v0.16.1-nightly/Overlan-Setup.exe`. The verifier chooses
the Ed25519 domain locally: `overlan/update/nightly/1\0` for Nightly,
`overlan/update/1\0` for Stable. Stable retains `releases/latest/download/latest.json`
and `vX.Y.Z`. For a separately approved Stable release, use `main` without
`-Nightly` and a higher version.
