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

Requirements: a Linux VPS (x86_64 or aarch64) with systemd and a public IPv4
address. One UDP and TCP port must be reachable from the internet (443 by
default; the TCP listener is the fallback for networks that block UDP), plus
the next port up on UDP only (444 by default) for the NAT check. Open them in the provider's
firewall panel if there is one. Without the NAT check port everything still
works, but members behind strict NATs stay on the relay more often. Some
images (Oracle Cloud's Ubuntu) ship their own iptables rules that reject
everything but SSH; there, allow the ports in iptables too and save them with
`netfilter-persistent save`.

Copy the release files (`overlan-server`, `overlan-server.sh`,
`overlan-server.service`, from the tarball that matches the VPS: `x86_64` or
`aarch64`) to the VPS, then as root:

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
| `overlan-server.sh set-address [--ip IP] [--port P]` | Change the address written into new invites. `--port` also moves the port the server listens on: see [Change the port](#change-the-port) first |
| `overlan-server.sh backup FILE` | Copy of the network state (contains the server's private key) |
| `overlan-server.sh update` | Install the latest public release (checksum verified; keeps the network) |
| `overlan-server.sh uninstall [--purge]` | Remove the server and the `ufw` rules it added (`--purge` also deletes the network) |

Logs: `journalctl -u overlan-server`.

## 2. Install the app on a PC

### Windows

Owners and members install the same way: send them the link to the latest
installer,
<https://github.com/Jchnc/overlan/releases/latest/download/Overlan-Setup.exe>
(see [`apps/overlan-setup`](../apps/overlan-setup/README.md)), and ask them to
double-click it. The installer is not code-signed, so Windows SmartScreen may
show "Windows protected your PC": *More info → Run anyway*. Windows asks for administrator rights, a dialog asks to
confirm, and the app opens when it is done. The installer puts the app, the
background service and the Wintun driver library in `C:\Program Files\Overlan`,
adds a Start menu shortcut and an entry in *Apps & features*. Nothing else is
needed.

- **Update:** nothing to do, installed apps update themselves (section 5).
  Running a newer `Overlan-Setup.exe` over the old install also works.
- **Uninstall:** *Settings → Apps → Installed apps → Overlan → Uninstall*. It
  asks whether to also delete the network data in `%ProgramData%\Overlan`.
  The default keeps it, so installing again returns to the same network. For
  the owner, deleting it means losing the owner key (back it up first,
  section 6).
- **Silent install** (scripts, remote support): `Overlan-Setup.exe --quiet`
  from an elevated shell; `Overlan-Setup.exe --uninstall --quiet [--purge]`
  removes it. The exit code is 0 on success. The setup log is
  `%ProgramData%\Overlan\logs\setup.log`.

### Linux

Any 64-bit x86 distribution with systemd: Ubuntu, Debian, Mint, Fedora,
Arch, Bazzite and the like. In a terminal:

```sh
curl -fsSL https://github.com/Jchnc/overlan/releases/latest/download/overlan-linux-x86_64.tar.gz | tar -xz -C /tmp
sudo sh /tmp/overlan/overlan.sh install
```

This puts the app and the background service in `/usr/local/bin`, starts the
`overlan` systemd unit and adds *Overlan* to the applications menu. The
network membership lives in `/var/lib/overlan`.

- **Update:** `sudo overlan-linux update` (checks the published SHA-256 and
  keeps the membership). Linux installs do not update themselves.
- **Uninstall:** `sudo overlan-linux uninstall`, or `--purge` to also delete
  the membership. It also deletes the `ufw` rules the service added.
- **Status and log:** `overlan-linux status`, `journalctl -u overlan`.

There is no AppImage or Flatpak on purpose: both run as the user, and
Overlan needs a background service with network administrator rights (to
create the virtual adapter and its routes) that runs before anyone opens the
app.

The service opens the overlay in `ufw` when it is active. With `firewalld`
(Fedora and derivatives such as Bazzite) the desktop's default zone usually
allows the high ports most games use; a game on a low port needs it opened
by hand.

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

## 5. Updates

### Apps: automatic

Installed apps update themselves; members do nothing.

- The background service looks for a new release about two minutes after it
  starts and then every six hours. *Settings → Updates → Check for updates*
  looks right away.
- A newer release is downloaded and checked in the background (signature of
  the release list, then the installer's size and SHA-256; see
  [SECURITY.md](SECURITY.md)); while a game is open the download waits, unless
  the member asked for the check. The app then shows *"Overlan X is ready — Update
  now"*.
- It is installed when the member presses **Update now**, or by itself when the
  service starts with a downloaded update waiting (typically after a reboot),
  or when the virtual adapter has carried no real traffic for 30 minutes and
  no game is open on this PC. Other members being online does not hold it back.
  A join in progress is never interrupted.
- Installing closes the app, replaces the service (the connection drops for a
  few seconds) and opens the app again. Membership and settings are kept. If
  the installer fails before that, the app opens again within five minutes and
  the reason is in `setup.log`.
- The log shows every step: `%ProgramData%\Overlan\logs\service.log` (lines
  about "update" and "installer") and, for the installer itself,
  `setup.log` next to it. Downloads wait in `%ProgramData%\Overlan\updates`
  (only SYSTEM and administrators can open it).
- From a terminal: `overlan-service ctl check-update` prints the release on
  offer (`null` when up to date) and `overlan-service ctl update` installs the
  downloaded one.

Only the Windows service updates itself. Without a published release, or when
GitHub cannot be reached, nothing happens and the check is simply tried again.

### Publishing a release (maintainer)

Prerequisites: the signing key at `%USERPROFILE%\.overlan\update-signing.pem`
(see [SECURITY.md](SECURITY.md#update-signing) for what it is and how to keep
it), `git`, `cargo` and the GitHub CLI logged in with access to both
`Jchnc/overlan` (and `Jchnc/overlan-releases` for the one release that
moves older apps over, below).

```powershell
# On a clean, pushed main:
.\scripts\publish-release.ps1 -Version 0.2.0 -Notes "What changed, in plain text."
```

The script, in order: checks the tree, branch, tag and that the version is
newer; raises the version in `Cargo.toml` and `Cargo.lock`; commits
`chore: release v0.2.0`, tags it and pushes; waits for the *Build* workflow of
the tag and downloads the installer and the server tarball; signs
`latest.json` (refusing a key that is not the one built into the apps) and
verifies it the way an app will; creates the release in
`Jchnc/overlan` as a draft with `Overlan-Setup.exe`, `latest.json`,
`overlan-server-linux-x86_64.tar.gz`, `overlan-server-linux-aarch64.tar.gz` and
their `.sha256` files, publishes it, and
downloads the public files once more to check them. Installed apps pick it up
within hours. Without `-Notes` the notes are the `feat:` and `fix:` commit
subjects since the previous tag.

Apps of 0.21 and earlier look for updates in `Jchnc/overlan-releases`. Right
after the first Stable and the first Nightly release of 0.22 or later, publish
that same release there too, from the same `dist` folder:

```powershell
.\scripts\publish-bridge.ps1 -Version 0.22.0
.\scripts\publish-bridge.ps1 -Version 0.22.1 -Nightly
```

It checks that the installer is the one released in `Jchnc/overlan`, signs a
manifest that names the old repository (`overlan-sign --legacy`), publishes
it there and verifies it the way an old app will. Once those apps have
updated they read `Jchnc/overlan`; the old repository stays as it is so that
an app that was off for months still finds its way.

`-DryRun` rehearses everything that stays on this PC: version bump (put back
afterwards), notes, a signed and verified `latest.json` over placeholder
files (or real ones with `-ArtifactsDir`), and prints what it would release.
Nothing is committed, tagged, pushed or released.

If the Build workflow fails, the version commit and the tag are already pushed:

- **For a reason outside the code** (a network timeout): run it again with
  `gh run rerun <id> --failed` and finish with the same command plus `-Resume`.
- **Because of the code:** delete the tag
  (`git push origin :refs/tags/vX.Y.Z; git tag -d vX.Y.Z`), fix main and release
  the **next** version number. The script refuses the same one, which main
  already carries.

### Server

The release carries the server files in one tarball. As root on the VPS, in
the folder that holds `overlan-server.sh`:

```sh
./overlan-server.sh update
```

It downloads the latest release, checks it against the published
`.sha256`, and reinstalls the binary keeping the network, port and members. If
the new server does not start, the previous one is put back.

### Diagnostic reports

A server from this version on keeps the diagnostics members send (game
summaries, crash reports, problem descriptions) in `/var/lib/overlan-server/reports`,
one folder per member, 20 MiB each, 1 GiB in all, 30 days (the oldest go first);
nothing to install or open on the firewall, and the unit file already lets the
server write under its data directory. Updating the server is all it takes
(`./overlan-server.sh update`, on the live one too: the network, port and members
stay, and it needs no new option); members on older apps simply send nothing, and
members on newer apps keep their reports until the server takes them.

`./overlan-server.sh status` shows how many are kept and how much space they
use. The owner reads them from their own PC, not from the VPS:

```sh
overlan-service ctl reports                  # the list, newest first
overlan-service ctl reports get <id> --out .  # the report (and crash dump) as files
```

or in the app: *Manage*, *Reports*.

Only when the defaults do not suit, put flags of `overlan-server run` in
`/etc/default/overlan-server` as one line (an update keeps it):

```sh
OVERLAN_ARGS=--report-quota-mib 50 --report-total-mib 2048 --report-retention-days 14
```

The flags: `--reports-dir DIR` (it must be under `/var/lib/overlan-server`, the
only place the unit lets the server write), `--report-quota-mib N` (per member),
`--report-total-mib N` (all members together), `--report-retention-days N` and
`--no-reports`. Then `systemctl restart overlan-server`. If the folder cannot be
created the server logs it and does not announce reports, so members keep theirs.
A full disk makes uploads fail without leaving half-written files; members retry
later on their own. The reports are not part of `backup`: they are for fixing bugs
now, not worth keeping.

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
   New invites now point to the new address. If that VPS already had a network,
   it is kept in `/var/lib/overlan-server/state.json.old` (it contains that
   network's private key: delete it when you no longer need it).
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

### Change the port

The server listens on one port, and members only try the one they know, so the
order matters here too:

1. **Announce** `SAME_IP:NEW_PORT` from the owner's app (Owner tools →
   *Server address*). Online members, the owner included, switch to the new
   port and wait there.
2. **Move the server** at once:
   `./overlan-server.sh set-address --ip SAME_IP --port NEW_PORT --announced`,
   and open the new port (UDP and TCP, plus the next one up on UDP) in the
   provider's firewall panel. Everyone is back within a minute or so.

Members who were offline during the announcement keep trying the old port and
need a new invite. Without `--announced` the script refuses to move the port
of a network that has members.

## 8. Troubleshooting

| Symptom | Check |
|---|---|
| App says "service not running" | Windows: `Get-Service Overlan`; run `Overlan-Setup.exe` again to repair |
| "Connecting…" for a long time | The server port (UDP and TCP) is reachable; `overlan-server.sh status` |
| Members see each other but a game does not | Settings → *Repair network*; the game may need the host's Overlan IP typed in |
| Traffic goes through the relay | Normal behind strict NATs; it still works, with a little more latency |
| "TCP" shown as the connection for a long time | The network blocks UDP; the app keeps trying UDP and moves back on its own. Settings → Network → *Server connection* shows when it tries next and lets you force UDP or TCP |

The service log is in `%ProgramData%\Overlan\logs\service.log` (Windows) or
`journalctl -u overlan` (Linux). `overlan-service ctl status` prints the
current state from a terminal.
