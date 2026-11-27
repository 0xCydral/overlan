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
- [ ] Privileged verification on real hardware (Wintun + firewall + routes, Linux TUN + ufw)

## Phase 5 — Application
- [x] `overlan-ui`: theme, tokens and reusable widgets
- [ ] `overlan` GUI: onboarding, group list, hosting, chat, help, settings, i18n (en/es)
- [ ] Tray, autostart, notifications

## Phase 6 — Administration
- [ ] Server install/repair/move over SSH from the app
- [ ] Invites, member management, server statistics
- [ ] Encrypted admin backup and restore

## Phase 7 — Distribution
- [x] Windows installer bundling Wintun and the service (`apps/overlan-setup`: one `Overlan-Setup.exe` that installs, updates and uninstalls)
- [ ] Verify the installer on a clean Windows PC (elevated: service, shortcut, Apps & features, uninstall)
- [ ] Signed auto-updates
- [ ] Linux packages; macOS later
