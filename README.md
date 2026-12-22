# Overlan

A self-hosted virtual LAN for playing games with friends over the internet.

- **Always connects** — direct peer-to-peer when possible, relayed otherwise,
  TCP/443 as a last resort. No port forwarding.
- **One app** — a single installer on Windows, one script on Linux; no
  third-party VPN clients or services.
- **Your server** — a tiny coordination/relay server on your own VPS,
  installed with one script (see [operations](docs/OPERATIONS.md)).
- **Fast and native** — Rust end to end, including the UI ([iced]).

[iced]: https://iced.rs

## Repository layout

| Path | Contents |
|---|---|
| `crates/overlan-proto` | Wire types and encoding |
| `crates/overlan-crypto` | Noise sessions, replay protection, identities, invites |
| `crates/overlan-core` | Client network engine |
| `crates/overlan-compat` | Cross-version tests: the last release and this build in one simulated network (test-only) |
| `crates/overlan-tun` | Platform virtual network devices |
| `crates/overlan-sys` | Platform network configuration |
| `crates/overlan-ipc` | GUI ↔ service protocol |
| `crates/overlan-ui` | Reusable iced components and theme |
| `crates/overlan-update` | Signed update manifests, version and apply rules, restricted downloader |
| `apps/overlan` | Desktop application |
| `apps/overlan-service` | Background service |
| `apps/overlan-setup` | Windows installer (`Overlan-Setup.exe`) |
| `apps/overlan-server` | Coordination and relay server |
| `packaging/linux` | Linux app installer (`overlan.sh`) and server installer |
| `tools/overlan-sign` | Release tool: signs `latest.json` |
| `scripts/` | `publish-release.ps1`: tag, build, sign and publish a release |
| `docs/` | [Operations](docs/OPERATIONS.md), [architecture](docs/ARCHITECTURE.md), [protocol](docs/PROTOCOL.md), [security](docs/SECURITY.md), [roadmap](docs/ROADMAP.md) |

## Development

Requirements:

- The Rust stable toolchain (selected by `rust-toolchain.toml`).
- CMake and a C/C++ compiler, for the emulator and video encoder that Overlan
  Play builds in. `nasm` is optional; without it the encoder is slower.
- On Linux, the development packages. On Debian and Ubuntu:
  `sudo apt-get install cmake build-essential pkg-config libxkbcommon-dev libwayland-dev libasound2-dev libudev-dev`

```sh
git submodule update --init   # third_party/mgba, needed to build Overlan Play
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for conventions.
