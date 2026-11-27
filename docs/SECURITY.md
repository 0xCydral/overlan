# Overlan — Security Model

Overlan is built for groups of friends, not for adversarial enterprise
environments. Still, it must not leak traffic, let strangers in, or put a
member's PC at risk. This document states what we protect against and how.

## Assets

1. Game and chat traffic between members.
2. Membership: only invited devices may join.
3. Member devices: being in a group must not expose a PC's other services.
4. Owner authority: only the owner administers the group or moves the server.

## Principles

- Only well-known primitives through maintained libraries: Noise (`snow`),
  X25519, ChaCha20-Poly1305, BLAKE2s, Ed25519, Argon2id. No custom crypto.
- Mutual authentication on every session; no unauthenticated data path.
- End-to-end encryption between peers, including relayed traffic.
- Least privilege: the GUI never runs elevated; the server runs as a
  dedicated unprivileged system user with only the capabilities it needs.
- Secure defaults; nothing to configure to be safe.

## Threats and mitigations

| Threat | Mitigation |
|---|---|
| Passive eavesdropper on the internet | All traffic is encrypted (Noise transport keys). |
| Active man-in-the-middle impersonating the server | The server's static public key is inside the invite; Noise IK fails without the matching private key. |
| Stranger or port scanner probing the server | Datagrams that are not valid handshakes for the known server key get no response. Handshakes are rate-limited per source address. |
| Leaked invite code | Tokens are single-use, expire after 7 days, and are stored hashed on the server. The owner can revoke pending invites. |
| Replay of captured packets | Per-session counters with a 2048-entry sliding window; sessions expire after 180 s. |
| Member spoofing another member's overlay address | The receiver drops any packet whose source address does not belong to the authenticated sending peer. |
| Member attacking other members' PCs | The service only routes the overlay subnet. On Windows it installs firewall rules that allow inbound traffic from the overlay but block file sharing, RPC, remote desktop and remote management ports. |
| Removed member reconnecting | Removal deletes the device key from the registry and closes its sessions; the device cannot complete a new handshake. Peers drop sessions with removed nodes on the next peer list update. |
| Malicious or compromised relay server | Peer traffic is end-to-end encrypted; the server sees only metadata (who talks to whom, volume). A compromised server could admit rogue members, so the server must be kept as secure as the owner's own account (see hardening). |
| Forged server move | Move notices must be signed by the owner's Ed25519 key and carry a higher sequence number. |
| Stolen owner PC / admin backup | Admin backups are encrypted with Argon2id + XChaCha20-Poly1305 and a user password. Device and owner keys at rest live in a directory readable only by SYSTEM and administrators (protected DACL, owner reset to Administrators so a folder pre-created by another user cannot keep access) or by root (`0700`/`0600`). |
| Malicious local user talking to the service | On Windows the named pipe rejects remote clients and its DACL grants interactive users only read/write data (not `FILE_CREATE_PIPE_INSTANCE`), so they cannot add a rogue server instance; the service creates the first instance at boot. On Linux the socket lives in a root-owned runtime directory. The protocol exposes no secrets and cannot export keys. |
| Tampered update | Updates are signed; the updater verifies the signature against a public key compiled into the app. |
| Denial of service against the server | Rate limits on handshakes and relay bandwidth per member; bounded queues; malformed input never panics. |

## Server hardening (applied by the installer)

- Dedicated `overlan` system user; systemd sandboxing (`NoNewPrivileges`,
  `ProtectSystem=strict`, `ProtectHome`, `PrivateTmp`, restricted address
  families, `AmbientCapabilities=CAP_NET_BIND_SERVICE` only for port 443).
- SSH: key-only authentication, `fail2ban`, automatic security updates.
- Only the Overlan ports (UDP and TCP 443 by default) and SSH are exposed.

## Out of scope

- Traffic analysis resistance (packet sizes and timing are visible).
- Defending against a fully compromised member device.
- Anonymity: the server operator knows members' public IP addresses.

## Reporting

This is a private project. Report issues directly to the owner.
