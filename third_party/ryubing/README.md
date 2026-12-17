# Ryubing for Overlan

Overlan ships [Ryubing](https://git.ryujinx.app/ryubing/ryujinx) (MIT), the
Switch emulator, with one small addition: **remote controllers**. When a
Switch game's screen is shared, Overlan Play streams Ryubing's window to the
friends and hands their controls to Ryubing as players 2 and up, while the
host keeps playing with their own controller as player 1.

`overlan.patch` is that addition, against Ryubing's `1.4.0` tag (the version
in `apps/overlan/src/play/catalog.rs`). It only adds code paths that are
taken with its own command-line options; without them the emulator behaves
exactly like upstream, data folder (`--root-data-dir`) included.

## What it changes

| File | Change |
|------|--------|
| `src/Ryujinx.Input/Overlan/*.cs` | New: the remote controllers (driver, gamepad, loopback client). |
| `src/Ryujinx.Input/HLE/NpadManager.cs` | 2 lines: the input configuration gets the remote players. |
| `src/Ryujinx/UI/Windows/MainWindow.axaml.cs` | Starts the remote controllers, wraps the gamepad driver. |
| `src/Ryujinx/Utilities/CommandLineState.cs` | The options below. |

Options (all given by Overlan Play, never by a person):

- `--overlan-pads <port>`: the loopback TCP port Overlan Play listens on.
- `--overlan-token <token>`: the secret the emulator proves itself with.
- `--overlan-players <n>`: players 2 to `n` get remote controllers (default 4).

The emulator connects to `127.0.0.1:<port>` (it never listens itself, so no
other program can drive its controllers), sends `"OLRP"`, version 1, the
token's length and the token, then reads 16-byte records: player number,
flags (bit 0: connected), buttons (`u32`, Switch layout), four `i16` stick
axes (up positive) and two reserved bytes. A controller is connected while a
friend holds it, so games see players come and go as on a real console. See
`RemotePads.cs` and `apps/overlan-play/src/share/external/pads.rs`.

## Building the component

Needs the .NET 10 SDK (see Ryubing's `global.json`).

```sh
git clone --depth 1 --branch 1.4.0 https://git.ryujinx.app/ryubing/ryujinx.git ryubing
cd ryubing
git apply /path/to/overlan/third_party/ryubing/overlan.patch

# Into an EMPTY folder: publishing over an older output can leave the
# native libraries out.
dotnet publish -c Release -r win-x64 --self-contained \
  -p:Version=1.4.0 -p:DebugType=embedded \
  -o out/publish src/Ryujinx
```

For Linux use `-r linux-x64`. Then package it like Ryubing's own archives,
with the `publish` folder at the top (Overlan runs `publish/Ryujinx.exe` or
`publish/Ryujinx`):

```sh
cd out
rm publish/libarmeilleure-jitsupport.dylib   # macOS only
7z a ryujinx-1.4.0-overlan1-win_x64.zip publish          # Windows
tar -czf ryujinx-1.4.0-overlan1-linux_x64.tar.gz publish # Linux
```

The Windows archive holds 12 files (about 100 MB unpacked, 37 MB zipped).
Make sure no `Logs` folder from a test run ends up in it.

Overlan Play puts the options before Ryubing's own arguments, so an older
Ryubing, which takes any argument it does not know as the game path, still
opens the game given last (without remote controllers).

Finally pin the archives' sizes and SHA-256 in `catalog.rs` (the Switch's
`Core`), publish them with the other components and release the app.

## Moving to a newer Ryubing

```sh
git checkout -b overlan <new tag>
git apply --3way /path/to/overlan.patch
```

Outside its new files the patch changes a handful of upstream lines. Afterwards
regenerate it with `git diff <new tag> overlan > overlan.patch`, and update
`ryubing-config.json`/`CONFIG_VERSION` in `apps/overlan/src/play/switch/` if
the configuration version changed.
