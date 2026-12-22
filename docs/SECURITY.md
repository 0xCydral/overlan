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
| Stolen owner PC / admin backup | Device and owner keys at rest live in a directory readable only by SYSTEM and administrators (protected DACL, owner reset to Administrators) or by root (`0700`/`0600`). Password-encrypted owner backups are planned, not available yet: a copy of that folder, or a file made by `overlan-server.sh backup`, holds private keys in the clear and must be kept private. |
| Local user who creates the data folder before Overlan is installed (Windows) | The folder is taken over at every start (owner and DACL, inherited by what is inside). `updates`, where installers are started from as the system, is deleted and created again when it is a link or its owner is not SYSTEM or Administrators; if that fails, automatic updates stay off. Not covered: `Overlan` itself being a junction, and other files or folders planted inside it, whose owner stays that user. Install Overlan before giving others an account on the PC, or delete an unknown `%ProgramData%\Overlan` first. |
| Malicious local user talking to the service | On Windows the named pipe rejects remote clients and its DACL grants interactive users only read/write data (not `FILE_CREATE_PIPE_INSTANCE`), so they cannot add a rogue server instance; the service creates the first instance at boot. On Linux the socket lives in a root-owned runtime directory. The protocol exposes no secrets and cannot export keys. |
| Tampered or forged update (Windows) | The release manifest is signed with Ed25519 and pins the installer by SHA-256 and size; the service verifies both against a public key compiled into it before it starts anything (see "Update signing"). |
| Denial of service against the server | Rate limits on handshakes and relay bandwidth per member; bounded queues; malformed input never panics. |

## Update signing

The service runs as `LocalSystem` and installs updates by itself, so an
update channel that can be forged is a remote code execution on every PC. The
installers are published in a public GitHub repository that clients cannot
authenticate, so the trust is placed in the signature, not in where a file came
from.

**What is checked, in order**

1. `latest.json` is fetched over HTTPS from `github.com`; redirects are followed
   by hand and only to `github.com` and `*.githubusercontent.com`. The body is
   capped at 64 KiB, every request has a deadline.
2. Its Ed25519 signature must verify (`verify_strict`) with the public key
   embedded in the service. The signature covers canonical bytes, not the JSON
   text: `"overlan/update/1\0"` followed by the version, installer URL, SHA-256,
   size and notes, each with a 32-bit length prefix. The domain prefix means a
   signature made for anything else can never validate as a manifest.
3. Even a correctly signed manifest is refused unless: the version is a strict
   `MAJOR.MINOR.PATCH`; the URL is exactly
   `https://github.com/Jchnc/overlan/releases/download/v<version>/<file>.exe`
   (0.21 and earlier: `Jchnc/overlan-releases`)
   for the same version; the hash is 64 lowercase hex digits; the size is at most
   64 MiB; the notes are at most 4 KiB.
4. The release must be strictly newer than the installed version: an old signed
   manifest cannot downgrade anyone.
5. The installer is downloaded through the same host rules, counted against the
   signed size while streaming, and its SHA-256 must equal the signed one. It
   is stored in `%ProgramData%\Overlan\updates`, which only SYSTEM and
   administrators can write, with the manifest it matched. After a restart it is
   verified again from scratch (signature, then hash).
6. Right before launch the installer is hashed once more.

| Threat | Result |
|---|---|
| Network attacker (even with a valid certificate for another host) | Cannot make the service contact another host; cannot produce a signature. |
| Someone replaces the installer asset or the manifest in the releases repository, or controls the CDN | The manifest is not signed by the key, or the hash does not match: refused. |
| Replaying an old, validly signed manifest | Refused unless newer than what is installed. It can keep a PC on an older release (withholding updates is possible for anyone who controls the download), never move it backwards. |
| A local user swaps the downloaded installer | The folder is not writable by users; the hash is checked again before launch. An administrator can do anything anyway. |
| An update that keeps failing | At most three launches of the same release are attempted by the service itself. |
| Malicious release notes | Plain text, at most 4 KiB, signed with the rest; nothing interprets them. |

**The key.** The private key is an Ed25519 PKCS#8 file,
`%USERPROFILE%\.overlan\update-signing.pem` on the maintainer's PC. It never
goes in the repository, in CI or in a release. `tools/overlan-sign` reads it,
prints no key material, and refuses to sign unless the key's public half is
the one compiled into the clients. Back it up somewhere offline and private:
without it no installed app can be updated again.

**If the key leaks.** Whoever has the key *and* can publish to the releases
repository can run code as `SYSTEM` on every PC that checks for updates, so
treat it as an emergency:

1. Revoke access to the releases repository (rotate the GitHub tokens, check
   its releases and delete anything unexpected) so nothing new can be served.
2. Generate a new key pair and build a release that embeds the new public key
   (`crates/overlan-update/src/lib.rs`).
3. There is no remote revocation: installed apps trust the old key until they
   run a build that contains the new one. If the old key was not abused yet,
   publish that build signed with the old key; otherwise members have to
   reinstall from a copy you give them directly.

A key that is merely lost (not leaked) needs the same manual reinstall.

**Limits.** The manifest has no expiry, so a frozen channel cannot be
distinguished from "no new release". The signature attests that the maintainer
released that installer; the installer comes from CI and builds are not yet
reproducible, so a compromised CI could get a bad build signed unless the
maintainer notices. The workflows pin third-party actions to commits and give
them a read-only token, which narrows that risk but does not remove it. Only
the Windows installer is signed: `overlan-linux update` and
`overlan-server.sh update` check a SHA-256 file published beside the download,
which catches a broken download but not a replaced one, and then run it as
root. Authenticode signing of the installer is still on the
roadmap; it is independent of this scheme. The update check tells GitHub the
PC's IP address and nothing else (the user agent is the generic
`overlan-updater`); there is no telemetry.

## Server hardening (applied by the installer)

- Dedicated `overlan-server` system user; systemd sandboxing (`NoNewPrivileges`,
  `ProtectSystem=strict`, `ProtectHome`, `PrivateTmp`, restricted address
  families, `AmbientCapabilities=CAP_NET_BIND_SERVICE` only for port 443).
- When `ufw` is already active, it opens the Overlan ports there (UDP and TCP
  443, and UDP 444 for the NAT check, by default). It never turns a firewall on.

The installer does not touch the rest of the VPS. **Do this yourself:**

- SSH: key-only authentication and `fail2ban`.
- Automatic security updates.
- A firewall that exposes only the Overlan ports and SSH.

## Out of scope

- Traffic analysis resistance (packet sizes and timing are visible).
- Defending against a fully compromised member device.
- Anonymity: the server operator knows members' public IP addresses.

## Reporting

This is a private project. Report issues directly to the owner.
