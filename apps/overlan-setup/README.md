# overlan-setup

The Windows installer: one file, `Overlan-Setup.exe`. Double-click, confirm,
done. It installs, updates and removes Overlan; it is written in Rust and uses
no installer framework, so nothing but the file itself is needed on the PC.

## What the user sees

1. Windows asks for administrator rights (the installer's manifest requests
   them).
2. A dialog asks *"Install Overlan?"* (or *"Update Overlan to version …?"*).
   Texts are in English or Spanish, following the Windows display language.
3. A dialog says the installation finished and the app opens.

Uninstall is in *Settings → Apps → Installed apps → Overlan*. It asks whether
to also delete the network data; the default is to keep it.

## What it installs

| What | Where |
|---|---|
| `overlan.exe` (the app, runs as the user) | `%ProgramFiles%\Overlan` |
| `overlan-service.exe` (the service, `LocalSystem`) | `%ProgramFiles%\Overlan` |
| `overlan-play.exe` (Overlan Play, the game player the app starts) | `%ProgramFiles%\Overlan` |
| `wintun.dll` (official signed WireGuard build 0.14.1 amd64) | `%ProgramFiles%\Overlan` |
| `overlan-setup.exe` (a copy of the installer, used to uninstall) | `%ProgramFiles%\Overlan` |
| Start menu shortcut | `%ProgramData%\Microsoft\Windows\Start Menu\Programs\Overlan.lnk` |
| "Apps & features" entry | `HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\Overlan` |
| Log | `%ProgramData%\Overlan\logs\setup.log` |

`%ProgramFiles%` is writable only by administrators, which is why the
service may live there: nobody can replace a binary that runs as `LocalSystem`.
The service's own state (`%ProgramData%\Overlan`: identity, network, owner key)
is never touched by an install or an update.

## Steps

Installing and updating are the same sequence, safe to repeat after any
failure:

1. Check that the bundled `wintun.dll` has the pinned SHA-256 (see below).
2. Write the new files next to the old ones under a `.new` name. A full disk
   fails here, before anything is closed.
3. Close the running app (`overlan.exe` from the install folder) and a game in
   progress: first by asking their windows to close, then by ending them after
   five seconds.
4. If the service exists, run `overlan-service.exe uninstall` (stops and
   deletes the service; keeps its data). A service that does not stop in time
   (up to 0.21.0, one that is downloading an update) is ended with
   `taskkill`; if it still cannot be removed, it is left running.
5. Rename the new files over the old ones. A file that is in use produces an
   error that names the file; fix it and run the installer again. The old file
   stays in place when the new one cannot replace it.
6. Run `overlan-service.exe install` (registers the service for the installed
   executable and starts it).
7. Create the Start menu shortcut (`IShellLinkW`), write the "Apps & features"
   entry, and open the app (see below).

Uninstalling: close the app, `overlan-service.exe uninstall`, remove the
firewall rule group `Overlan` (`overlan_sys::remove_firewall_rules`, which
deletes exactly that group), delete the shortcut and the program files, and
remove the registry entry. The installed copy of the installer cannot delete
itself while it runs: after its last dialog it starts a hidden `cmd.exe` that
waits about two seconds and then removes the folder.

The app is opened through `explorer.exe <path>`, so it runs at the integrity
level of the user's desktop and not elevated like the installer.

## Command line

```text
Overlan-Setup.exe               install or update, with dialogs
Overlan-Setup.exe --quiet       install or update, no dialogs
Overlan-Setup.exe --uninstall   remove (asks whether to delete the data)
Overlan-Setup.exe --uninstall --quiet [--purge]
```

`--quiet` shows no dialogs and does not open the app; the result is the exit
code (0 done, 1 failed, 2 invalid arguments) and the log. This is how the
service updates an install: it downloads and verifies a release, then starts
`%ProgramData%\Overlan\updates\Overlan-Setup-<version>.exe --quiet` as
`LocalSystem`, detached. The installer replaces the service (ending the old
process); the new service reopens the app for the console user when it was open.
See [`docs/OPERATIONS.md`](../../docs/OPERATIONS.md#5-updates). An interactive
cancel also exits 0. `--purge` (only with `--uninstall`) deletes
`%ProgramData%\Overlan` without asking; without it `--quiet` keeps the data.

## Trust and security notes

- **Wintun.** The service loads `wintun.dll` as `LocalSystem`. The installer
  refuses to install any DLL whose SHA-256 is not the one pinned in
  [`wintun.sha256`](wintun.sha256): the amd64 DLL of the official
  `wintun-0.14.1.zip` (zip SHA-256 `07C256185D6EE3652E09FA55C0B673E2624B565E02C4B9091C79CA7D2F24EF51`,
  DLL SHA-256 `e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce`,
  signed by WireGuard LLC). `build.rs` checks it at build time and the installer
  again at run time. To move to another Wintun version, update the file.
- **Unsafe code** is confined to `src/win32/`, one small function per Win32
  call, each with a `SAFETY:` comment. The registry is written with the safe
  `windows-registry` crate and the service is queried with `windows-service`.
- **No `PATH` lookups.** `cmd.exe`, `ping.exe`, `taskkill.exe` and `explorer.exe` are
  started by absolute path from the Windows folders, and the process restricts DLL loading
  to `System32` (`SetDefaultDllDirectories`) because it runs elevated from a
  folder (Downloads) that other programs can write to.
- **Only its own processes.** The installer closes `overlan.exe` only when its
  image path is exactly the one in the install folder.
- **Log.** `%ProgramData%\Overlan\logs` is restricted by the service to
  SYSTEM and administrators when it starts. Any user can pre-create folders in
  `%ProgramData%`, so the installer refuses to log through a symbolic link or
  junction. Before the service runs for the first time the folder has the
  default `%ProgramData%` permissions; the log holds no secrets.

## Build

The installer embeds four files (the three programs and `wintun.dll`), so they
must exist first and the installer must be built in a **separate** `cargo`
invocation after them.

```powershell
cargo build --release -p overlan -p overlan-service -p overlan-play

# The official Wintun DLL (see crates/overlan-tun/README.md): take
# wintun/bin/amd64/wintun.dll from https://www.wintun.net/builds/wintun-0.14.1.zip
# and put it next to the executables. The build verifies its hash.
Copy-Item path\to\wintun\bin\amd64\wintun.dll target\release\

cargo build --release -p overlan-setup --features payload
# -> target\release\overlan-setup.exe  (publish it as Overlan-Setup.exe)
```

`OVERLAN_SETUP_PAYLOAD_DIR` points the build at another directory that holds
`overlan.exe`, `overlan-service.exe`, `overlan-play.exe` and `wintun.dll`
(relative paths are relative to the workspace root; the default is `target/release`).

With the `payload` feature on, the build **fails** with a message listing
the missing files, or the hash mismatch. Without the feature (the default),
nothing is embedded: `cargo check`, `clippy` and `test --workspace` work
anywhere (including Linux, where the crate is a stub that prints "Windows
only"), and a binary built that way refuses to install.

The installer is about the size of the four files together (the release
profile uses fat LTO and stripping). The build script uses `embed-resource`
(build-time only) to compile the manifest (`requireAdministrator`,
per-monitor DPI so dialogs are crisp) and the version information into the
executable.

CI (`.github/workflows/build.yml`, Windows job) does all of this, downloads
Wintun from the official URL, verifies the zip and DLL hashes and the
WireGuard signature, and uploads `Overlan-Setup.exe` as an artifact.

## Tests

```text
cargo test -p overlan-setup
```

covers the pure logic (command line, language selection, hash verification,
paths, registry values, file staging and replacement in a temp folder, log
format). The Windows-integrated steps (service, shortcut, registry, closing
processes) change the machine, so they are verified by hand from an elevated
session:

1. `Overlan-Setup.exe` → the app opens; `Get-Service Overlan` is *Running*;
   the shortcut and the Apps & features entry exist.
2. Run it again: it offers an update, keeps `%ProgramData%\Overlan`, and
   works while the app is open.
3. Uninstall from Apps & features, with and without deleting the data; the
   firewall group is gone (`Get-NetFirewallRule -Group Overlan`) and
   `%ProgramFiles%\Overlan` disappears a couple of seconds after the dialog.
