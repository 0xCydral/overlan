# Operations guide

How to run an Overlan network: the server on a VPS, the owner's tasks,
members, updates, backups and moving to another VPS.

There are three roles:

| Role | Runs | Does |
|---|---|---|
| Server | `overlan-server` on a Linux VPS (systemd) | Introduces members, relays traffic when no direct path exists |
| Owner | The app on their PC (holds the owner key) | Creates invites, removes members, announces server moves |
| Member | The app on their PC | Joins with an invite code, plays |

The owner key never leaves the owner's PC
(`%ProgramData%\Overlan\owner.key`, readable only by SYSTEM and
administrators). Losing it means losing the owner tools; back up that
folder if that matters to you.

## 1. Install the server

Requirements: a Linux VPS with systemd and a public IPv4 address. One UDP and
TCP port must be reachable from the internet (443 by default; the TCP
listener is the fallback for networks that block UDP). Open it in the
provider's firewall panel if there is one.

Copy the release files (`overlan-server`, `overlan-server.sh`,
`overlan-server.service`) to the VPS, then as root:

```sh
./overlan-server.sh install --name "Friday LAN" [--port 443] [--ip PUBLIC_IP]
```

The script installs the binary to `/usr/local/bin`, creates the
`overlan-server` system user, stores the network in
`/var/lib/overlan-server` (mode 0700), starts the sandboxed systemd unit,
opens the port in `ufw` when it is active, and prints the **owner code**.
`--ip` is needed only when the VPS sits behind NAT (the script warns when the
detected address is private).

Other commands:

| Command | Purpose |
|---|---|
| `overlan-server.sh status` | Service state and a JSON summary of the network |
| `overlan-server.sh owner-code` | A new owner code, while no owner has joined yet |
| `overlan-server.sh set-address [--ip IP] [--port P]` | Change the address written into new invites |
| `overlan-server.sh backup FILE` | Copy of the network state (contains the server's private key) |
| `overlan-server.sh uninstall [--purge]` | Remove the server (`--purge` also deletes the network) |

Logs: `journalctl -u overlan-server`.

## 2. Install the app on a PC

Owners and members install the same way: send them `Overlan-Setup.exe` (the
Windows job of the *Build* workflow produces it; see
[`apps/overlan-setup`](../apps/overlan-setup/README.md)) and ask them to
double-click it. Windows asks for administrator rights, a dialog asks to
confirm, and the app opens when it is done. The installer puts the app, the
background service and the Wintun driver library in `C:\Program Files\Overlan`,
adds a Start menu shortcut and an entry in *Apps & features*. Nothing else is
needed.

- **Update:** run the new `Overlan-Setup.exe` over the old install (section 5).
- **Uninstall:** *Settings → Apps → Installed apps → Overlan → Uninstall*. It
  asks whether to also delete the network data in `%ProgramData%\Overlan`.
  The default keeps it, so installing again returns to the same network. For
  the owner, deleting it means losing the owner key (back it up first,
  section 6).
- **Silent install** (scripts, remote support): `Overlan-Setup.exe --quiet`
  from an elevated shell; `Overlan-Setup.exe --uninstall --quiet [--purge]`
  removes it. The exit code is 0 on success. The setup log is
  `%ProgramData%\Overlan\logs\setup.log`.

## 3. The owner joins

Install the app (section 2), choose "I'm creating this network" and paste the
owner code. The owner code works once.

## 4. Invite members

Owner tools → *Invite a friend*: type the friend's name and send them the
generated message. Each code works once and expires after 7 days; pending
codes can be revoked. Members install the app (section 2), paste the code and
choose a name. Nothing else is needed on their side: no port forwarding, no
other software.

The owner can rename the network at any time in Settings → Network; every
member sees the new name and new invites use it.

Removing a member (Owner tools → Members) disconnects them immediately and
their device can no longer authenticate. Invite them again with a new code if
needed.

## 5. Update

- **Server:** copy the new release files to the VPS and run
  `./overlan-server.sh install` again (without `--name`). The network, port
  and members are kept.
- **Apps:** run the new `Overlan-Setup.exe` over the old install. It offers to
  update, closes the app, replaces the service and the files and opens the app
  again. Membership and settings are kept.

## 6. Back up

The whole network (server key, members, pending invites) is one file:

```sh
./overlan-server.sh backup /root/overlan-backup.json
```

Keep it somewhere private: whoever has it can impersonate the server. A copy
taken after every invite batch is enough; members who joined after the last
backup must be invited again if the backup is ever restored.

## 7. Move to another VPS

Members keep working without new invites. The order matters:

1. **Back up** the network on the old VPS:
   `./overlan-server.sh backup /root/overlan-backup.json`, and copy the file
   to the new VPS (for example with `scp`, straight between the two servers).
2. **Restore** on the new VPS with the release files next to the script:
   `./overlan-server.sh install --restore overlan-backup.json [--port 443]`.
   New invites now point to the new address.
3. **Announce** the move from the owner's app: Owner tools → *Server address*
   → enter `NEW_IP:PORT` → *Announce*. The notice is signed with the owner key;
   every online member reconnects to the new server within seconds.
4. **Keep the old server running for a few days.** Members who were offline
   during the announcement receive the notice the next time they connect to
   it. After that, stop it (`./overlan-server.sh uninstall --purge`).

Members who stayed offline the whole time need a new invite.

Things to know:

- Do not run `init` on the new VPS: a new network has a new server key and
  every member would need a new invite.
- The old and new servers do not sync. Do not invite or remove members
  between steps 1 and 3; do it before the backup or after the move.
- The announcement travels through the old server, so it must still be
  running at step 3. If the old VPS disappeared first, restore the backup on
  the new one and send every member a new invite (they choose *Leave network*
  in Settings and join again).

## 8. Troubleshooting

| Symptom | Check |
|---|---|
| App says "service not running" | Windows: `Get-Service Overlan`; run `Overlan-Setup.exe` again to repair |
| "Connecting…" for a long time | The server port (UDP and TCP) is reachable; `overlan-server.sh status` |
| Members see each other but a game does not | Settings → *Repair network*; the game may need the host's Overlan IP typed in |
| Traffic goes through the relay | Normal behind strict NATs; it still works, with a little more latency |

The service log is in `%ProgramData%\Overlan\logs\service.log` (Windows) or
`journalctl -u overlan` (Linux). `overlan-service ctl status` prints the
current state from a terminal.
