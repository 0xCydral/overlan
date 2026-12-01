# Overlan Play

Overlan Play is the built-in game player: a small libretro frontend
(`apps/overlan-play`) that runs emulator cores and connects players over the
Overlan network. Overlan starts it as a separate program; the network,
service, server and protocol do not change for it.

## Ways of playing

| Mode | Who runs the game | What travels | Used for |
| --- | --- | --- | --- |
| Rollback | Every player | Button presses (2 bytes a frame) | NES, SNES, Genesis, GB/GBA, later N64/PS1 |
| Lockstep | Every player | Button presses | GameCube/Wii (later; GGRS with no prediction) |
| Linked GBAs | Every player runs every GBA of the game | Button presses (rollback) | GBA multiplayer: Kirby & The Amazing Mirror, Mario Kart, Four Swords… |
| Link cable | Every player, each with their own save | The emulated cable's data | GBA trades and battles in Pokémon and Advance Wars (gpSP) |
| Screen share | The host only | Video and sound out, buttons in | Every console; friends need no copy |

### Rollback

[GGRS](https://github.com/gschup/ggrs) runs a peer-to-peer session over UDP
between the players' Overlan addresses. Each frame the local buttons go into
the session; when a remote player's buttons arrive late, GGRS asks the
frontend to load an older save state, replay the frames with the real
buttons and continue, all within one frame. Replayed frames are silent and
only the newest picture is shown.

Both games must start identical: same core build, same game file, same core
options and no cartridge save (rollback sessions neither load nor write
saves). A 128-bit fingerprint of the console's main memory
(`RETRO_MEMORY_SYSTEM_RAM`, or the whole save state when a core does not
expose it) is compared every second; a mismatch stops the session and says
so. Save states are not compared directly: several cores (Gambatte, gpSP,
PCSX ReARMed) write bookkeeping into them that differs between otherwise
identical runs.

`--synctest` checks a core for this: every frame is rewound and replayed
seven frames later with random buttons, and the replay must match. Cores
that pass play rollback without desyncs.

### Screen share

Only the host runs the game (`--host --mode share`); up to three friends
join without a copy of the game or an emulator (`--join <ip>` alone). Each
frame the host encodes the picture with OpenH264 (BSD, built from source:
baseline profile, no frame skipping, key frames every 300 frames and on
request) and the sound with IMA ADPCM, and sends both over UDP to every
seated viewer. Video frames are cut into datagrams of at most 1100 bytes
(under the tunnel MTU) and put back together by the viewer; a frame with a
missing piece is dropped and the viewer asks for a key frame. Viewers send
their buttons every frame; the host feeds them into the game as players 2,
3 and 4, so no virtual controller driver is involved. Bit rate follows the
picture size: 1.2 Mbit/s up to ~256x240, 2.5 Mbit/s up to 640x480, 4.5
Mbit/s above.

Packets: `"OS" | version | kind`, then per kind: video (frame, index, count,
key flag, width, height, aspect x1000, data), audio (seq, sample rate,
ADPCM block), input (seq, buttons), key request, hello (every second),
bye. The host only listens to the addresses that took a seat in its room.

### Link cable

Cores that emulate a link cable implement libretro's netpacket interface
(`RETRO_ENVIRONMENT_SET_NETPACKET_INTERFACE`). Each PC runs its own game with
its own save; the core hands the frontend the bytes that cross the cable and
the frontend delivers them to the other player's core. Packets travel over
the room's TCP connection (reliable and ordered, as the interface requires), framed
as `u32 length | u16 sender id | payload`. The host is player 0 and the one
who joins is player 1.

gpSP's `gpsp_serial` option picks the cable protocol: `mul_poke` (Pokémon
generation 3 cable), `rfu` (wireless adapter), `mul_aw1`/`mul_aw2` (Advance
Wars), or `auto`.

The first time a save file is used, a copy is kept next to it
(`<save>.overlan-backup`), and saves are written through a temporary file, so
a session can never cost anyone their save.

## In the app

The **Play** tab (`apps/overlan/src/screen/play.rs`, `src/play/`, `src/app/playing.rs`):

- **Games folder.** Chosen once with the system folder dialog; scanned
  (four levels deep) for known extensions and grouped by console. Titles drop
  the usual dump tags.
- **Consoles (components).** One emulator core per console, downloaded on
  demand from the `components-1` release of the releases repository into the
  user's data folder (`%LOCALAPPDATA%\Overlan\Overlan\data\play\components`,
  `~/.local/share/overlan/play/components`). Sizes and SHA-256 hashes are
  pinned in `src/play/catalog.rs`, so a core is trusted for its bytes; it is
  written under a temporary name and renamed, so a broken download never
  counts as installed. The first visit with games shows a picker with the
  consoles that have games preselected; Settings lists every console with
  Install/Remove, the games folder and the credits.
- **Create game** starts the player with `--host` and announces the room as
  this member "hosting" the game on port 7312 (the existing presence; no
  protocol change). The announcement is withdrawn when the player closes (or,
  after a crash of the app, at its next start).
- **Join** (Play tab, or the member's details) looks into the room, finds the
  local copy by size and fingerprint, installs the console if needed and
  starts the player with `--join`. Problems become plain messages: no copy of
  that game, room full, game gone, different version.

| Console | Core | Together |
| --- | --- | --- |
| NES | FCEUmm | Rollback |
| Super Nintendo | Snes9x | Rollback |
| Genesis / Mega Drive | Genesis Plus GX | Rollback |
| Game Boy / Color | Gambatte | Screen share (no two-controller games; link play later) |
| Game Boy Advance | mGBA, built in (together); gpSP (alone, shared) | Linked GBAs; Pokémon and Advance Wars: link cable |
| PlayStation | PCSX ReARMed | Rollback (`.cue`, `.chd`, `.pbp`, `.iso`; a cue sheet is identified by its data track) |
| Nintendo 64 | Mupen64Plus-Next (OpenGL) | Rollback with 3 frames of input delay (heavier to rewind) |
| GameCube / Wii | Dolphin | Not yet: the core freezes in this frontend (needs shared OpenGL contexts) |
| PlayStation 2 | LRPS2 (PCSX2, OpenGL 4.3+) | Screen share (rollback would rewind 32 MB of memory every frame) |

Every console can also be shared (screen share) or played alone.

PS1 and PS2 discs share extensions (`.iso`, `.cue`, `.chd`), so the library
looks inside: a disc whose `SYSTEM.CNF` names a `BOOT2` program is a PS2
game; a `.chd` says whether it holds a CD or a DVD. `.cso`/`.zso` are PS2
only, `.pbp` PS1 only.

### BIOS files

Some consoles need the BIOS of the owner's console, which cannot ship with
Overlan. The game detail asks for it (and Settings > Consoles can change
it): the user picks the `.bin`, or a `.zip` holding it. Overlan keeps only
files that really are one (PS2: 4 MiB with a `RESET`/`ROMDIR` module
directory near the start), copies them to `<data>/system/pcsx2/bios` and
shows the region and version from its `ROMVER` module ("PAL v2.00").

## Linked GBAs

Most GBA multiplayer games talk over the link cable many times a frame and
expect an answer within microseconds, so the cable itself cannot cross the
internet. Instead every PC runs all the GBAs of the game, joined by a cable
inside Overlan Play, and only button presses travel, with the same rollback
as the other consoles. Each player sees and hears their own GBA.

The GBAs are [mGBA](https://mgba.io) 0.10 (MPL-2.0, the `third_party/mgba`
submodule, built as a static library by `apps/overlan-play/build.rs`; CMake
and a C compiler are needed, and `CMAKE` may point at one off the PATH). The
cable is `apps/overlan-play/native/ol_link.c`, a deterministic mGBA serial
driver:

- Everything runs on one thread. The first GBA (the one that clocks the
  cable) runs at most 256 cycles ahead; the others then catch up to the
  same cycle. A timing event every 256 cycles hands control back.
- A transfer the first GBA starts at cycle T is latched by every GBA when
  its own clock reaches T and ends for every GBA at T plus the transfer time
  (mGBA's table per baud rate and player count), with the SIO interrupt.
  Multiplayer (16-bit) and normal (8/32-bit) modes are supported.
- Each GBA's clock is the link's own 64-bit count: mGBA's 32-bit one wraps
  and can step back a few cycles inside an event.
- A state is the cable, each GBA's mGBA state and its cartridge save memory
  (games write it mid-play and mGBA's states leave it out). Cable events are
  placed again after a state is loaded, at the same cycles, so a replay is
  identical (checked by `--synctest`).

Saves start blank on every PC, so they match. Pokémon and Advance Wars,
which trade with each player's own save, keep the gpSP link cable (the app
picks it from the game code in the ROM header). Rollback is two-player, so
two GBAs are linked.

## Graphics and controls

Most cores hand over plain pixels, drawn in software (softbuffer). Cores that
draw with the GPU (`RETRO_ENVIRONMENT_SET_HW_RENDER`, OpenGL or OpenGL core
profile) get a window with an OpenGL context of the requested kind
(glutin), an offscreen framebuffer (colour texture plus depth/stencil when
asked) whose name they draw into, and a function lookup for their OpenGL
calls. Each frame is copied to the window with `glBlitFramebuffer`, flipped
when the core uses a top-left origin; when the screen is shared it is read
back with `glReadPixels`. The core's `context_reset` runs once the window
exists and `context_destroy` before it closes. Log and performance
interfaces are provided because some cores use them unchecked.

Core-profile contexts are asked for at the newest version first (4.6, 4.5,
4.3, then what the core requested): some drivers give exactly the version
asked for, and PS2's renderer needs 4.3 features its 3.3 request does not
name. Between frames the core's framebuffer stays bound with a viewport of
its size, because some cores (PS2) take the drawing size from that state.

The core's log messages are formatted with their first four integer or
string arguments (the variadic arguments travel like ordinary ones on the
64-bit ABIs Overlan runs on); a message with floating-point arguments is
logged as its format string.

Each player's controls are a `Pad`: the 16 joypad buttons plus both analog
sticks (-127..127 per axis), served to cores as `RETRO_DEVICE_ANALOG`. Keys:
arrows also move the left stick; I/J/K/L move the right stick.

## Game rooms

The player who starts a game opens a room (`crates/overlan-lobby`): a TCP
listener on port 7312 of their Overlan address. Friends can ask what it
offers (title, fingerprints of the game and core, mode, free seat) and take
the seat. The host checks that the game is the same file (SHA-256) and, for
rollback, the same core build, then answers with the player number, its UDP
port, the input delay and its core options (rollback needs identical
settings). For the link cable the joined connection then carries the cable;
for rollback the players switch to UDP (7310). A rollback host waits at the
first frame until someone joins, so both games start from the same moment.

The lobby crate is MIT/Apache: the proprietary app uses it to look into
rooms, the GPL player to open and join them.

## Running it by hand

```text
overlan-play --core snes9x_libretro.dll --game game.sfc                 # alone
overlan-play --core … --game … --host                                   # open a room
overlan-play --core … --game … --join 10.88.0.2                         # join it
overlan-play --core … --game … --host --mode rollback                   # force a mode
overlan-play --core … --game … --host --mode share                      # share the screen
overlan-play --join 10.88.0.2                                           # watch and play
overlan-play --core … --game … --synctest                               # determinism check
```

The mode defaults to the link cable when the core has one (GBA), otherwise
rollback. `--room-port` and `--udp-port` change the ports (two players on one
PC need different UDP ports). `--option key=value` sets a core option, `--save`
picks a save file, `--system-dir` the BIOS folder. Keys: arrows, Z/X/A/S,
Q/W, Enter (Start), Backspace (Select); any gamepad works too. F11 toggles
full screen.

### Guided start (test builds)

Dropping a game on `overlan-play.exe` (only argument: an existing file)
starts a short console conversation instead: create a room or join one at
the friend's Overlan IP (remembered in `ultimo-amigo.txt`). SNES games use rollback
with `cores/snes9x_libretro.dll`, GBA games the link cable with
`cores/gpsp_libretro.dll` and the `.sav` next to the game. The log goes to
`registro.txt` next to the program. Build it with the console kept:

```text
cargo build --release -p overlan-play --features console
```

Overlan itself will start the player with full arguments.

## Code

| Module | Role |
| --- | --- |
| `libretro` | The only `unsafe` code: core loading, the C callbacks (thread-local state), the netpacket calls |
| `session` | Solo, waiting room, rollback (GGRS), link cable and the self-check |
| `video` | Software scaling into the window (softbuffer), aspect-correct, sharp pixels |
| `audio` | cpal output with linear resampling and dynamic rate control |
| `input` | Keyboard and gamepads (gilrs) as a libretro joypad mask |
| `save` | Cartridge saves with a one-time backup |
| `guide` | The guided console start for testers |

## License

Overlan Play loads GPL emulator cores into its own process, so it is licensed
under the GPL version 3 or later (`apps/overlan-play/LICENSE`); its source is
published with it. The rest of Overlan is proprietary and only starts Overlan
Play as a separate program. Each bundled core keeps its own license, listed in
the app's About section.
