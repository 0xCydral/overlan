# Roadmap

Windows is the primary platform, Linux second, macOS last.

## Phase 0 — Foundations
- [x] Architecture, protocol and security design
- [x] Workspace, lints, formatting, CI

## Phase 1 — Protocol and crypto
- [x] `overlan-proto`: datagram framing, handshake payloads, control messages, invites
- [x] `overlan-crypto`: identities, Noise IK sessions, transport encryption, replay window, rekeying, move-notice signatures, admin backup sealing

## Phase 2 — Server and relay
- [x] Member registry and persistent state (atomic writes)
- [x] Client sessions, invites, bootstrap owner
- [x] Relay forwarding, peer list updates, presence, chat
- [x] Rate limiting and bounded resources
- [x] TCP/443 fallback listener

## Phase 3 — Client engine
- [x] Engine with in-memory TUN for tests
- [x] Server session, peer sessions over relay
- [x] Routing, anti-spoofing, broadcast/multicast fan-out
- [x] Hole punching and direct paths with fallback
- [x] Latency and loss statistics
- [x] In-process integration tests (server + clients)

## Phase 4 — Platform
- [x] `overlan-tun`: Wintun (Windows), TUN (Linux), utun (macOS)
- [x] `overlan-sys`: address, metric, firewall rules, network profile (Windows), equivalents on Linux
- [x] `overlan-ipc`: GUI-service protocol over a restricted named pipe / Unix socket
- [x] `overlan-service`: Windows service, systemd unit, IPC server
- [x] Verified on real hardware: Windows PC (Wintun, metric, broadcast routes, firewall, Private profile) and a Linux VPS member (TUN, routes), direct path by hole punching, broadcast both ways, blocked SMB/RDP from the overlay, restarts and a server move
- [ ] Linux `ufw` rules on a host where ufw is active

## Phase 5 — Application
- [x] `overlan-ui`: theme, tokens and reusable widgets
- [x] `overlan` GUI: onboarding, group list, hosting, chat, owner tools, settings, i18n (en/es)
- [ ] Help screen, app icon
- [ ] Tray, autostart, notifications

## Phase 6 — Administration
- [x] Server installer script (`packaging/linux/overlan-server.sh`): install, update, restore, backup
- [x] Invites, member management, server statistics, signed server moves
- [ ] Server install/repair/move over SSH from the app
- [ ] Encrypted owner backup (owner key) and restore
- [ ] Move codes: a signed notice members can paste when the old server is already gone

## Phase 7 — Distribution
- [x] Windows installer bundling Wintun and the service (`apps/overlan-setup`: one `Overlan-Setup.exe` that installs, updates and uninstalls)
- [x] Installer verified elevated: update over an existing install, uninstall keeping data, reinstall
- [ ] Code signing (Windows SmartScreen warns about unsigned downloads)
- [x] Signed auto-updates: signed manifest, hash-pinned installer, background download, install on request, at start or when idle, app reopened afterwards (`crates/overlan-update`, `apps/overlan-service/src/updater`, `scripts/publish-release.ps1`)
- [ ] Auto-update verified elevated on a real release (update over an install, reopen of the app in the user's session)
- [ ] Reproducible builds, so the signed installer can be compared with a local build
- [ ] Linux packages; macOS later
