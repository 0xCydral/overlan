//! Nintendo DS wireless play with every player's console on every PC.
//!
//! Over the network a DS wireless game stalls: melonDS DS waits for the
//! other console's answer several times per frame (up to 25 ms each), so
//! anything above ~15 ms of ping slows the game to a crawl. Instead, every
//! PC runs every player's DS, linked in this process with no latency, and
//! only the players' buttons and touches travel (lockstep, see
//! `session::rollback`). Each player sees their own console; the others
//! run unseen.
//!
//! For that to work the consoles must compute exactly the same thing on
//! every PC, which takes three things:
//!
//! - **One copy of the core per console.** A libretro core keeps global
//!   state, so each console loads its own copy of the library (a file of
//!   its own, which Windows maps separately). Each runs on its own thread,
//!   and [`host`] state is per thread, so every callback lands on the right
//!   console without changing the callback interface.
//! - **Turns instead of parallel threads.** Only one console runs at a
//!   time; it hands over the turn only at points the emulation decides
//!   (when it waits for a wireless packet, or finishes a frame), and who
//!   runs next follows fixed rules ([`Sched::decide`]). What a console has
//!   received at any moment is thus the same on every PC, however fast the
//!   PCs and their threads are.
//! - **No wall clock.** melonDS DS waits for a packet in a loop bounded by
//!   `clock()`. Each copy's `clock` import is redirected to [`fake_clock`]:
//!   it marks the wait (so the frontend knows the console is blocked) and
//!   ends it exactly when the rules say the packet cannot come.

#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::{c_long, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};

use super::core::Libretro;
use super::ffi::{self, GameGeometry, SystemAvInfo};
use super::host::{self, Frame};
use super::{faults, imports, netpacket};
use crate::pad::Pad;
use crate::pointer::Touch;

/// Appended to the core's fingerprint in game rooms: only players who
/// also link DS consoles this way can join.
pub(crate) const IDENTITY_SUFFIX: &str = ":ds-link-1";

/// Consoles a pair links at most (each costs a CPU core's share).
pub(crate) const MAX_CONSOLES: usize = 4;

/// Frames a console may run ahead of the frame the frontend asked for.
/// When one console finishes its frame while the other still waits for a
/// packet that the first sends early in its next frame, it may start that
/// frame instead of making the other give up. Costs one frame of delay.
const LOOKAHEAD: u64 = 1;

/// Stack of a console's thread (the main thread's size).
const STACK_SIZE: usize = 8 << 20;

/// How long a thread watches for its turn before it sleeps.
const SPIN_FOR: Duration = Duration::from_micros(300);

/// Whether waiting threads may watch for their turn instead of sleeping
/// at once: only with CPU threads to spare (on fewer, watching takes the
/// time the other console needs).
fn spin_allowed() -> bool {
    static ALLOWED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ALLOWED.get_or_init(|| std::thread::available_parallelism().is_ok_and(|n| n.get() >= 4))
}

/// Frames between two traffic reports in the log.
const REPORT_EVERY: u64 = 600;

/// Whether `core` is a core this module knows how to link: melonDS DS,
/// whose wireless waits are understood (see the module docs).
pub(crate) fn supported(core: &Path) -> bool {
    cfg!(all(windows, target_pointer_width = "64"))
        && core.file_stem().is_some_and(|stem| {
            stem.to_string_lossy()
                .to_lowercase()
                .starts_with("melondsds_libretro")
        })
}

/// What every PC needs to start the same consoles.
#[derive(Debug, Clone)]
pub(crate) struct Config {
    pub(crate) core: PathBuf,
    pub(crate) game: PathBuf,
    pub(crate) system_dir: PathBuf,
    pub(crate) save_dir: PathBuf,
    /// The core options of the game (the host's).
    pub(crate) options: BTreeMap<String, String>,
    /// Every player's name, by player: each console's owner (the DS
    /// derives its wireless address from it).
    pub(crate) names: Vec<String>,
    /// Every player's cartridge save, by player.
    pub(crate) saves: Vec<Option<Vec<u8>>>,
    /// The consoles' clocks start here (Unix time in milliseconds, the
    /// host's), the same on every PC.
    pub(crate) clock_ms: i64,
}

/// Packs a touch into the pad's stick bytes, which a DS does not use, so
/// it travels with the buttons: X as is, Y with its lowest bit replaced by
/// "touching".
pub(crate) fn pack_touch(mut pad: Pad, touch: Touch) -> Pad {
    let y = (touch.y & !1) | i16::from(touch.pressed);
    let [x0, x1] = touch.x.to_le_bytes();
    let [y0, y1] = y.to_le_bytes();
    pad.sticks = [x0, x1, y0, y1].map(|b| i8::from_le_bytes([b]));
    pad
}

/// The opposite of [`pack_touch`]: the buttons alone and the touch.
fn unpack_touch(pad: Pad) -> (Pad, Touch) {
    let [x0, x1, y0, y1] = pad.sticks.map(|b| b.to_le_bytes()[0]);
    let y = i16::from_le_bytes([y0, y1]);
    let touch = Touch {
        x: i16::from_le_bytes([x0, x1]),
        y: y & !1,
        pressed: y & 1 == 1,
    };
    (
        Pad {
            buttons: pad.buttons,
            sticks: [0; 4],
        },
        touch,
    )
}

/// Who may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// The frontend's thread (between frames).
    Frontend,
    Console(usize),
}

impl Turn {
    /// The turn as a number, for [`Shared::turn`].
    fn code(self) -> usize {
        match self {
            Self::Frontend => usize::MAX,
            Self::Console(index) => index,
        }
    }
}

/// Where a console stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Between frames.
    Idle,
    /// Inside its frame, holding the turn.
    Running,
    /// Inside its frame, waiting for a packet.
    Blocked,
}

/// What the consoles share, behind one lock.
#[derive(Debug)]
struct Sched {
    turn: Turn,
    phase: Vec<Phase>,
    /// Frames each console finished.
    done: Vec<u64>,
    /// The frontend waits until every console finished this frame.
    target: u64,
    /// No console starts a frame after this one (its inputs are the last
    /// known).
    limit: u64,
    /// Every console's pad for each frame to come, oldest first.
    inputs: VecDeque<(u64, Vec<Pad>)>,
    /// Packets for each console: sender and bytes.
    inbox: Vec<VecDeque<(u16, Vec<u8>)>>,
    /// The console given the turn must stop waiting: nothing will come.
    give_up: Vec<bool>,
    /// Each console's latest picture.
    pictures: Vec<Frame>,
    /// A new picture arrived since the frontend took one.
    fresh: Vec<bool>,
    /// Sound of the console this PC hears, not yet played.
    audio: Vec<i16>,
    view: usize,
    geometry: Option<GameGeometry>,
    av_info: Option<SystemAvInfo>,
    /// Memories the frontend reads between frames: each console's save
    /// and main memory.
    memories: Vec<Memories>,
    quit: bool,
    stats: Stats,
}

/// A console's memories, as the core exposes them.
#[derive(Debug, Clone, Copy, Default)]
struct Memories {
    save: Region,
    main: Region,
}

/// A memory region of a console (address and length). Only read while
/// that console does not run.
#[derive(Debug, Clone, Copy, Default)]
struct Region {
    address: usize,
    len: usize,
}

impl Region {
    fn of(memory: Option<&mut [u8]>) -> Self {
        memory.map_or_else(Self::default, |m| Self {
            address: m.as_mut_ptr() as usize,
            len: m.len(),
        })
    }

    /// # Safety
    /// The console must be loaded and not running.
    unsafe fn bytes(&self) -> Option<&[u8]> {
        // SAFETY: guaranteed by the caller; the region came from the core.
        (self.address != 0 && self.len > 0)
            .then(|| unsafe { std::slice::from_raw_parts(self.address as *const u8, self.len) })
    }
}

/// How the consoles took turns.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Stats {
    /// Turns handed to another thread.
    pub(crate) switches: u64,
    /// Waits for a packet that had not arrived yet.
    pub(crate) waits: u64,
    /// Waits given up because the packet could not come.
    pub(crate) gave_up: u64,
    /// Packets sent between the consoles.
    pub(crate) packets: u64,
}

impl Sched {
    /// A fingerprint of every console's main memory. Only while the
    /// frontend holds the turn.
    fn memory_fingerprint(&self) -> u128 {
        let mut hash = Fingerprint::default();
        for memories in &self.memories {
            // SAFETY: the frontend holds the turn, so no console runs.
            if let Some(bytes) = unsafe { memories.main.bytes() } {
                hash.add(bytes);
            }
        }
        hash.finish()
    }

    /// Who runs next once the current runner stops (fixed rules, so every
    /// PC makes the same choices):
    /// 1. a waiting console whose packet arrived;
    /// 2. a console between frames that may start one (the one with the
    ///    fewest frames first, so the consoles stay together);
    /// 3. a waiting console, told to give up (nothing else can run, so its
    ///    packet cannot come);
    /// 4. the frontend.
    fn decide(&mut self) -> Turn {
        let consoles = 0..self.phase.len();
        if let Some(i) = consoles
            .clone()
            .find(|&i| self.phase[i] == Phase::Blocked && !self.inbox[i].is_empty())
        {
            return Turn::Console(i);
        }
        if let Some(i) = consoles
            .clone()
            .filter(|&i| self.phase[i] == Phase::Idle && self.done[i] < self.limit)
            .min_by_key(|&i| (self.done[i], i))
        {
            return Turn::Console(i);
        }
        if let Some(i) = consoles.clone().find(|&i| self.phase[i] == Phase::Blocked) {
            self.give_up[i] = true;
            self.stats.gave_up += 1;
            return Turn::Console(i);
        }
        Turn::Frontend
    }

    /// The turn after a stop: the frontend's once every console reached
    /// the target frame.
    fn next(&mut self) -> Turn {
        if self.done.iter().all(|&done| done >= self.target) {
            Turn::Frontend
        } else {
            self.decide()
        }
    }

    /// The pads of frame `frame`.
    fn pads(&self, frame: u64) -> Option<&[Pad]> {
        self.inputs
            .iter()
            .find(|(f, _)| *f == frame)
            .map(|(_, pads)| pads.as_slice())
    }
}

/// The lock and the bell of a pair.
#[derive(Debug)]
struct Shared {
    sched: Mutex<Sched>,
    bell: Condvar,
    /// A copy of `sched.turn` ([`Turn::code`]) that waiting threads watch
    /// without the lock for a moment before they sleep: waking a
    /// sleeping thread takes longer than a console needs for a turn.
    turn: AtomicUsize,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Sched> {
        self.sched.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until `who` has the turn (or the pair shuts down).
    fn wait_turn<'a>(&'a self, mut sched: MutexGuard<'a, Sched>, who: Turn) -> MutexGuard<'a, Sched> {
        if sched.turn == who || sched.quit {
            return sched;
        }
        drop(sched);
        let started = Instant::now();
        let mut spins = 0u32;
        while spin_allowed() && self.turn.load(Ordering::Acquire) != who.code() {
            spins += 1;
            if spins.is_multiple_of(64) {
                if started.elapsed() > SPIN_FOR {
                    break;
                }
                // Lets the other console run if they share a CPU.
                std::thread::yield_now();
            } else {
                std::hint::spin_loop();
            }
        }
        sched = self.lock();
        while sched.turn != who && !sched.quit {
            sched = self.bell.wait(sched).unwrap_or_else(PoisonError::into_inner);
        }
        sched
    }

    /// `me` stopped: passes the turn on.
    fn hand_over(&self, sched: &mut Sched, me: Turn) {
        let next = sched.next();
        sched.turn = next;
        self.turn.store(next.code(), Ordering::Release);
        if next != me {
            sched.stats.switches += 1;
            self.bell.notify_all();
        }
    }
}

/// Several DS consoles linked in this process.
pub(crate) struct DsPair {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
    /// Frames the frontend asked for.
    frame: u64,
    consoles: usize,
    /// Where the copies of the core live (removed at the end).
    copies: PathBuf,
    hash: [u8; 16],
}

impl std::fmt::Debug for DsPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DsPair")
            .field("consoles", &self.consoles)
            .field("frame", &self.frame)
            .finish_non_exhaustive()
    }
}

/// A console's thread knows its pair and its number.
struct Seat {
    shared: Arc<Shared>,
    index: usize,
}

thread_local! {
    static SEAT: RefCell<Option<Seat>> = const { RefCell::new(None) };
    /// The core called `clock()` since its last packet poll: it is inside
    /// a wait loop.
    static WAITING: Cell<bool> = const { Cell::new(false) };
    /// The next `clock()` ends the wait loop.
    static GIVE_UP: Cell<bool> = const { Cell::new(false) };
}

impl DsPair {
    /// Starts one console per player and links them.
    pub(crate) fn start(config: &Config) -> Result<Self> {
        let consoles = config.names.len();
        ensure!(
            (2..=MAX_CONSOLES).contains(&consoles),
            "a DS link takes two to {MAX_CONSOLES} consoles"
        );
        let copies = std::env::temp_dir().join(format!("overlan-play-{}", std::process::id()));
        std::fs::create_dir_all(&copies).with_context(|| format!("cannot create {}", copies.display()))?;
        let shared = Arc::new(Shared {
            sched: Mutex::new(Sched {
                turn: Turn::Frontend,
                phase: vec![Phase::Idle; consoles],
                done: vec![0; consoles],
                target: 0,
                limit: 0,
                inputs: VecDeque::new(),
                inbox: vec![VecDeque::new(); consoles],
                give_up: vec![false; consoles],
                pictures: vec![Frame::default(); consoles],
                fresh: vec![false; consoles],
                audio: Vec::new(),
                view: 0,
                geometry: None,
                av_info: None,
                memories: vec![Memories::default(); consoles],
                quit: false,
                stats: Stats::default(),
            }),
            bell: Condvar::new(),
            turn: AtomicUsize::new(Turn::Frontend.code()),
        });
        let options = pair_options(&config.options, config.clock_ms);
        let names = distinct_names(&config.names);
        let (ready_tx, ready) = mpsc::channel();
        let mut pair = Self {
            shared: shared.clone(),
            threads: Vec::new(),
            frame: 0,
            consoles,
            copies: copies.clone(),
            hash: [0; 16],
        };
        for (index, name) in names.into_iter().enumerate() {
            let copy = copies.join(format!("melondsds_libretro-{}.dll", index + 1));
            std::fs::copy(&config.core, &copy)
                .with_context(|| format!("cannot copy the core to {}", copy.display()))?;
            let console = Console {
                shared: shared.clone(),
                index,
                consoles,
                core: copy,
                game: config.game.clone(),
                system_dir: config.system_dir.clone(),
                save_dir: config.save_dir.clone(),
                options: options.clone(),
                name,
                save: config.saves.get(index).cloned().flatten(),
            };
            let ready = ready_tx.clone();
            let thread = std::thread::Builder::new()
                .name(format!("ds-{}", index + 1))
                // melonDS needs more than the 2 MiB a thread gets by default.
                .stack_size(STACK_SIZE)
                .spawn(move || console.run(&ready))
                .context("cannot start a console thread")?;
            pair.threads.push(thread);
        }
        drop(ready_tx);
        for _ in 0..consoles {
            match ready.recv() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => return Err(error),
                Err(_) => bail!("a console stopped while starting"),
            }
        }
        tracing::info!(consoles, "DS consoles linked in this process");
        Ok(pair)
    }

    /// Shows and plays the sound of console `index` (this PC's player).
    pub(crate) fn set_view(&mut self, index: usize) {
        let mut sched = self.shared.lock();
        sched.view = index.min(self.consoles - 1);
        sched.fresh.fill(true);
    }

    /// Runs one frame of every console with the pads on the frontend's
    /// ports (touches packed with [`pack_touch`]), and hands the frontend
    /// this PC's picture and sound.
    pub(crate) fn run(&mut self) {
        let pads = host::with(|h| h.inputs);
        self.frame += 1;
        let frame = self.frame;
        let mut sched = self.shared.lock();
        sched
            .inputs
            .push_back((frame, pads.iter().take(self.consoles).copied().collect()));
        sched.limit = frame;
        sched.target = frame.saturating_sub(LOOKAHEAD);
        self.shared.hand_over(&mut sched, Turn::Frontend);
        let mut sched = self.shared.wait_turn(sched, Turn::Frontend);
        let oldest = sched.done.iter().copied().min().unwrap_or(0);
        while sched.inputs.front().is_some_and(|(f, _)| *f <= oldest) {
            sched.inputs.pop_front();
        }
        let view = sched.view;
        let picture = std::mem::take(&mut sched.fresh[view]).then(|| sched.pictures[view].clone());
        let audio = std::mem::take(&mut sched.audio);
        let geometry = sched.geometry.take();
        let av_info = sched.av_info.take();
        if frame.is_multiple_of(REPORT_EVERY) {
            let stats = std::mem::take(&mut sched.stats);
            // Every PC logs the same memory at the same frame while their
            // games match.
            let memory = sched.memory_fingerprint();
            tracing::debug!(
                frame,
                ?stats,
                memory = format_args!("{memory:032x}"),
                "DS link: last {REPORT_EVERY} frames"
            );
        }
        drop(sched);
        host::with(|h| {
            if let Some(picture) = picture {
                h.frame = picture;
                h.frame_ready = true;
                h.pictures.0 += 1;
            }
            h.audio.extend_from_slice(&audio);
            if geometry.is_some() {
                h.geometry = geometry;
            }
            if av_info.is_some() {
                h.av_info = av_info;
            }
        });
    }

    /// Console `player`'s cartridge save, if the game has one.
    pub(crate) fn save(&self, player: usize) -> Option<Vec<u8>> {
        let sched = self.shared.lock();
        // SAFETY: the frontend holds the turn, so no console runs.
        unsafe { sched.memories.get(player)?.save.bytes() }.map(<[u8]>::to_vec)
    }

    /// A fingerprint of every console's main memory, to compare PCs.
    pub(crate) fn fingerprint(&mut self) -> &[u8] {
        self.hash = self.shared.lock().memory_fingerprint().to_le_bytes();
        &self.hash
    }

    /// Each console's fingerprints: its main memory and its latest
    /// picture (tests).
    pub(crate) fn fingerprints(&self) -> Vec<(u128, u128)> {
        let sched = self.shared.lock();
        sched
            .memories
            .iter()
            .zip(&sched.pictures)
            .map(|(memories, picture)| {
                // SAFETY: the frontend holds the turn, so no console runs.
                let memory = unsafe { memories.main.bytes() }.map_or(0, fingerprint);
                let pixels: Vec<u8> = picture.pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
                (memory, fingerprint(&pixels))
            })
            .collect()
    }

    /// Every console's latest picture (tests).
    pub(crate) fn pictures(&self) -> Vec<Frame> {
        self.shared.lock().pictures.clone()
    }

    /// How the consoles took turns since the last report.
    pub(crate) fn take_stats(&self) -> Stats {
        std::mem::take(&mut self.shared.lock().stats)
    }
}

impl Drop for DsPair {
    fn drop(&mut self) {
        {
            let mut sched = self.shared.lock();
            sched.quit = true;
            self.shared.bell.notify_all();
        }
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        let _ = std::fs::remove_dir_all(&self.copies);
    }
}

/// One console, on its own thread.
struct Console {
    shared: Arc<Shared>,
    index: usize,
    consoles: usize,
    core: PathBuf,
    game: PathBuf,
    system_dir: PathBuf,
    save_dir: PathBuf,
    options: BTreeMap<String, String>,
    name: String,
    save: Option<Vec<u8>>,
}

impl Console {
    fn run(self, ready: &mpsc::Sender<Result<()>>) {
        let mut core = match self.load() {
            Ok(core) => {
                let _ = ready.send(Ok(()));
                core
            }
            Err(error) => {
                let _ = ready.send(Err(error.context(format!("console {}", self.index + 1))));
                return;
            }
        };
        let me = Turn::Console(self.index);
        loop {
            let pad = {
                let mut sched = self.shared.wait_turn(self.shared.lock(), me);
                if sched.quit {
                    break;
                }
                let frame = sched.done[self.index] + 1;
                let pad = sched
                    .pads(frame)
                    .and_then(|pads| pads.get(self.index).copied())
                    .unwrap_or_default();
                sched.phase[self.index] = Phase::Running;
                pad
            };
            tracing::trace!(console = self.index, "frame");
            let (buttons, touch) = unpack_touch(pad);
            host::with(|h| {
                h.inputs = [Pad::default(); host::MAX_PORTS];
                h.inputs[0] = buttons;
                h.touch = touch;
            });
            core.run();
            let (mut picture, fresh, audio, geometry, av_info) = host::with(|h| {
                let fresh = std::mem::take(&mut h.frame_ready);
                (
                    std::mem::take(&mut h.frame),
                    fresh,
                    std::mem::take(&mut h.audio),
                    h.geometry.take(),
                    h.av_info.take(),
                )
            });
            let mut sched = self.shared.lock();
            sched.done[self.index] += 1;
            sched.phase[self.index] = Phase::Idle;
            if fresh {
                std::mem::swap(&mut sched.pictures[self.index], &mut picture);
                sched.fresh[self.index] = true;
            }
            if sched.view == self.index {
                sched.audio.extend_from_slice(&audio);
                if geometry.is_some() {
                    sched.geometry = geometry;
                }
                if av_info.is_some() {
                    sched.av_info = av_info;
                }
            }
            self.shared.hand_over(&mut sched, me);
            drop(sched);
            // Keep the buffer for the next picture.
            host::with(|h| h.frame = picture);
        }
        netpacket::stop();
        SEAT.with_borrow_mut(|seat| *seat = None);
        drop(core);
    }

    /// Loads this console's copy of the core with its clock redirected,
    /// puts its player's save in and plugs it into the others.
    fn load(&self) -> Result<Libretro> {
        faults::enter(self.index);
        host::reset(&self.system_dir, &self.save_dir, &self.name, self.options.clone());
        let (mut core, _info, _av) = Libretro::open(&self.core, &self.game, |inside| {
            // SAFETY: `fake_clock` has the signature of the C `clock` and
            // lives as long as the program.
            let redirected = unsafe { imports::redirect(inside, "clock", fake_clock as *const c_void)? };
            ensure!(redirected > 0, "this core does not wait with clock()");
            if let Some(adder) = faults::adder(self.index) {
                // SAFETY: the shim has the signature of the function it
                // replaces and lives as long as the program.
                unsafe { imports::redirect(inside, "AddVectoredExceptionHandler", adder)? };
            }
            Ok(())
        })?;
        ensure!(netpacket::supported(), "this core has no wireless interface");
        if let Some(save) = &self.save
            && let Some(memory) = core.memory(ffi::MEMORY_SAVE_RAM)
        {
            let len = save.len().min(memory.len());
            memory[..len].copy_from_slice(&save[..len]);
            if save.len() != memory.len() {
                tracing::warn!(
                    player = self.index + 1,
                    save = save.len(),
                    cartridge = memory.len(),
                    "this player's save has another size than the cartridge's"
                );
            }
        }
        {
            let mut sched = self.shared.lock();
            sched.memories[self.index] = Memories {
                save: Region::of(core.memory(ffi::MEMORY_SAVE_RAM)),
                main: Region::of(core.memory(ffi::MEMORY_SYSTEM_RAM)),
            };
        }
        SEAT.with_borrow_mut(|seat| {
            *seat = Some(Seat {
                shared: self.shared.clone(),
                index: self.index,
            });
        });
        #[allow(clippy::cast_possible_truncation)] // at most MAX_CONSOLES
        netpacket::start_with(self.index as u16, send, poll_receive);
        if self.index == 0 {
            for other in 1..self.consoles {
                #[allow(clippy::cast_possible_truncation)] // at most MAX_CONSOLES
                netpacket::connected(other as u16);
            }
        }
        Ok(core)
    }
}

/// The options every console of the pair runs with: the game's, plus what
/// keeps the consoles identical on every PC.
fn pair_options(game: &BTreeMap<String, String>, clock_ms: i64) -> BTreeMap<String, String> {
    let mut options = game.clone();
    let (year, month, day, hour, minute, second) = civil(clock_ms);
    for (key, value) in [
        // Software drawing: the pair has no OpenGL context, and the
        // picture of a console nobody watches must not differ by PC.
        ("melonds_render_mode", "software".to_owned()),
        // The same built-in BIOS and firmware on every PC, whatever files
        // one of them has.
        ("melonds_sysfile_mode", "builtin".to_owned()),
        // Each console's wireless address comes from its player's name.
        ("melonds_mac_address_mode", "from-username".to_owned()),
        // The clock starts at the same moment on every PC.
        ("melonds_start_time_mode", "absolute".to_owned()),
        ("melonds_start_time_absolute_year", year.to_string()),
        ("melonds_start_time_absolute_month", month.to_string()),
        ("melonds_start_time_absolute_day", day.to_string()),
        ("melonds_start_time_absolute_hour", hour.to_string()),
        ("melonds_start_time_absolute_minute", minute.to_string()),
        ("melonds_start_time_absolute_second", second.to_string()),
        // No microphone: a real one would differ by PC.
        ("melonds_mic_input", "silence".to_owned()),
    ] {
        options.insert(key.to_owned(), value);
    }
    options
}

/// The date and time of a Unix time in milliseconds (UTC), clamped to the
/// years the core accepts (2000 to 2099).
fn civil(unix_ms: i64) -> (i64, i64, i64, i64, i64, i64) {
    let seconds = unix_ms.div_euclid(1000);
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Howard Hinnant's days-to-civil algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    if !(2000..=2099).contains(&year) {
        return (2000, 1, 1, 0, 0, 0);
    }
    (year, month, day, rest / 3600, rest % 3600 / 60, rest % 60)
}

/// Player names made distinct (each console's wireless address comes from
/// its name): empty ones become "Jugador N", repeated ones get a number.
fn distinct_names(names: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(names.len());
    for (index, name) in names.iter().enumerate() {
        let mut name = if name.trim().is_empty() {
            crate::i18n::tn(crate::i18n::Key::DefaultPlayerName, index + 1)
        } else {
            name.clone()
        };
        if out.contains(&name) {
            name = format!("{name} {}", index + 1);
        }
        out.push(name);
    }
    out
}

/// `clock()` for a console's copy of the core. melonDS DS only uses it to
/// bound its wait for a packet: `start = clock(); while (clock() < start +
/// 25 ms) { poll }`. Time stands still, which marks the wait for
/// [`poll_receive`]; to end the wait, the next call jumps a second ahead.
unsafe extern "C" fn fake_clock() -> c_long {
    if GIVE_UP.take() {
        return 1000;
    }
    WAITING.set(true);
    0
}

/// A console sends a packet: it reaches the others' inboxes at once (they
/// read it when they next look).
unsafe extern "C" fn send(_flags: i32, buf: *const c_void, len: usize, to: u16) {
    if buf.is_null() || len == 0 {
        return; // only a flush request
    }
    // SAFETY: the core passes `len` readable bytes.
    let data = unsafe { std::slice::from_raw_parts(buf.cast::<u8>(), len) };
    SEAT.with_borrow(|seat| {
        let Some(seat) = seat else { return };
        let mut sched = seat.shared.lock();
        sched.stats.packets += 1;
        for other in 0..sched.inbox.len() {
            if other != seat.index && (to == ffi::netpacket::BROADCAST || usize::from(to) == other) {
                #[allow(clippy::cast_possible_truncation)] // at most MAX_CONSOLES
                sched.inbox[other].push_back((seat.index as u16, data.to_vec()));
            }
        }
    });
}

/// A console looks for packets. Inside a wait loop with nothing there, it
/// hands the turn over until a packet arrives or the rules say none will.
unsafe extern "C" fn poll_receive() {
    let waiting = WAITING.take();
    tracing::trace!(waiting, "poll");
    let packets = SEAT.with_borrow(|seat| {
        let seat = seat.as_ref()?;
        let me = Turn::Console(seat.index);
        let mut sched = seat.shared.lock();
        if sched.inbox[seat.index].is_empty() && waiting {
            if sched.quit {
                GIVE_UP.set(true);
                return None;
            }
            sched.phase[seat.index] = Phase::Blocked;
            sched.stats.waits += 1;
            seat.shared.hand_over(&mut sched, me);
            sched = seat.shared.wait_turn(sched, me);
            sched.phase[seat.index] = Phase::Running;
            if std::mem::take(&mut sched.give_up[seat.index]) || sched.quit {
                GIVE_UP.set(true);
            }
        }
        Some(sched.inbox[seat.index].drain(..).collect::<Vec<_>>())
    });
    for (from, data) in packets.unwrap_or_default() {
        netpacket::receive(&data, from);
    }
}

/// A 128-bit fingerprint of memory (fast, not cryptographic).
#[derive(Debug)]
struct Fingerprint {
    a: u64,
    b: u64,
    len: u64,
}

impl Default for Fingerprint {
    fn default() -> Self {
        Self {
            a: 0,
            b: 0x9E37_79B9_7F4A_7C15,
            len: 0,
        }
    }
}

impl Fingerprint {
    fn add(&mut self, bytes: &[u8]) {
        const K: u64 = 0x51_7c_c1_b7_27_22_0a_95;
        let (words, rest) = bytes.as_chunks::<8>();
        for &word in words {
            let w = u64::from_le_bytes(word);
            self.a = (self.a.rotate_left(5) ^ w).wrapping_mul(K);
            self.b = (self.b ^ w).rotate_left(29).wrapping_add(self.a);
        }
        for &byte in rest {
            self.a = (self.a.rotate_left(5) ^ u64::from(byte)).wrapping_mul(K);
        }
        self.len += bytes.len() as u64;
    }

    fn finish(&self) -> u128 {
        (u128::from(self.a) << 64) | u128::from(self.b ^ self.len)
    }
}

/// The fingerprint of some bytes (tests and tools).
pub(crate) fn fingerprint(bytes: &[u8]) -> u128 {
    let mut hash = Fingerprint::default();
    hash.add(bytes);
    hash.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touches_travel_in_the_pad() {
        let pad = Pad {
            buttons: 0x0101,
            sticks: [0; 4],
        };
        for touch in [
            Touch {
                x: -32767,
                y: 32766,
                pressed: true,
            },
            Touch {
                x: 1234,
                y: -20000,
                pressed: false,
            },
            Touch::default(),
        ] {
            let (buttons, back) = unpack_touch(pack_touch(pad, touch));
            assert_eq!(buttons.buttons, pad.buttons);
            assert_eq!(back, touch);
        }
        // Odd Y values lose their lowest bit, nothing else.
        let (_, back) = unpack_touch(pack_touch(
            pad,
            Touch {
                x: 0,
                y: 101,
                pressed: true,
            },
        ));
        assert_eq!(back.y, 100);
    }

    #[test]
    fn dates_come_out_right() {
        assert_eq!(civil(946_684_800_000), (2000, 1, 1, 0, 0, 0));
        // 2026-12-17 15:04:05 UTC.
        assert_eq!(civil(1_797_519_845_000), (2026, 12, 17, 15, 4, 5));
        assert_eq!(civil(0), (2000, 1, 1, 0, 0, 0));
    }

    #[test]
    fn every_console_gets_its_own_name() {
        let names = distinct_names(&["Jean".into(), "Jean".into(), String::new()]);
        assert_eq!(names, ["Jean", "Jean 2", "Jugador 3"]);
    }

    #[test]
    fn only_melonds_ds_is_linked_here() {
        assert_eq!(
            supported(Path::new("cores/melondsds_libretro.dll")),
            cfg!(all(windows, target_pointer_width = "64"))
        );
        assert!(!supported(Path::new("cores/melonds_libretro.dll")));
        assert!(!supported(Path::new("cores/mgba_libretro.dll")));
    }

    fn sched(consoles: usize) -> Sched {
        Sched {
            turn: Turn::Frontend,
            phase: vec![Phase::Idle; consoles],
            done: vec![0; consoles],
            target: 0,
            limit: 0,
            inputs: VecDeque::new(),
            inbox: vec![VecDeque::new(); consoles],
            give_up: vec![false; consoles],
            pictures: vec![Frame::default(); consoles],
            fresh: vec![false; consoles],
            audio: Vec::new(),
            view: 0,
            geometry: None,
            av_info: None,
            memories: vec![Memories::default(); consoles],
            quit: false,
            stats: Stats::default(),
        }
    }

    #[test]
    fn turns_follow_the_rules() {
        let mut s = sched(2);
        s.limit = 2;
        s.target = 1;
        // Both between frames: the first console starts.
        assert_eq!(s.next(), Turn::Console(0));
        // Console 0 waits for a packet; console 1 has not run yet.
        s.phase[0] = Phase::Blocked;
        assert_eq!(s.next(), Turn::Console(1));
        // Console 1 sent the packet and goes on: the waiting one resumes.
        s.phase[1] = Phase::Running;
        s.inbox[0].push_back((1, vec![1]));
        s.phase[1] = Phase::Blocked;
        assert_eq!(s.next(), Turn::Console(0));
        // Console 0 finishes its frame; console 1 still waits with nothing
        // there: console 0 may run its next frame (up to the limit).
        s.inbox[0].clear();
        s.phase[0] = Phase::Idle;
        s.done[0] = 1;
        assert_eq!(s.next(), Turn::Console(0));
        // At the limit, console 1 gives up waiting.
        s.done[0] = 2;
        assert_eq!(s.next(), Turn::Console(1));
        assert!(s.give_up[1]);
        // Everyone reached the target: back to the frontend.
        s.phase[1] = Phase::Idle;
        s.done[1] = 1;
        assert_eq!(s.next(), Turn::Frontend);
    }
}
