//! A loaded emulator with a game running in it: a libretro core, or the
//! built-in linked GBAs (see [`crate::gba`]).

#![allow(unsafe_code)]

use std::ffi::{CString, c_uint, c_void};
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail, ensure};
use libloading::Library;

use super::ffi::{self, GameInfo, SystemAvInfo, SystemInfo};
use super::host::{self, MAX_PORTS};
use super::pair::{self, DsPair};
use super::sockets;
use crate::gba::{self, GbaLink};
use crate::pad::Pad;

/// libretro cores keep global state: only one may be loaded per process.
static LOADED: AtomicBool = AtomicBool::new(false);

/// The entry points of a core.
#[derive(Clone, Copy)]
#[allow(clippy::struct_field_names)] // named after the `retro_*` symbols
struct Api {
    set_environment: unsafe extern "C" fn(ffi::EnvironmentFn),
    set_video_refresh: unsafe extern "C" fn(ffi::VideoRefreshFn),
    set_audio_sample: unsafe extern "C" fn(ffi::AudioSampleFn),
    set_audio_sample_batch: unsafe extern "C" fn(ffi::AudioSampleBatchFn),
    set_input_poll: unsafe extern "C" fn(ffi::InputPollFn),
    set_input_state: unsafe extern "C" fn(ffi::InputStateFn),
    init: unsafe extern "C" fn(),
    deinit: unsafe extern "C" fn(),
    api_version: unsafe extern "C" fn() -> c_uint,
    get_system_info: unsafe extern "C" fn(*mut SystemInfo),
    get_system_av_info: unsafe extern "C" fn(*mut SystemAvInfo),
    set_controller_port_device: unsafe extern "C" fn(c_uint, c_uint),
    run: unsafe extern "C" fn(),
    serialize_size: unsafe extern "C" fn() -> usize,
    serialize: unsafe extern "C" fn(*mut c_void, usize) -> bool,
    unserialize: unsafe extern "C" fn(*const c_void, usize) -> bool,
    load_game: unsafe extern "C" fn(*const GameInfo) -> bool,
    unload_game: unsafe extern "C" fn(),
    get_memory_data: unsafe extern "C" fn(c_uint) -> *mut c_void,
    get_memory_size: unsafe extern "C" fn(c_uint) -> usize,
}

/// What a core says about itself.
#[derive(Debug, Clone)]
pub(crate) struct CoreInfo {
    pub(crate) name: String,
    pub(crate) version: String,
}

/// A core with a game loaded.
pub(crate) struct Core {
    engine: Engine,
    pub(crate) info: CoreInfo,
    pub(crate) av: SystemAvInfo,
    /// The console's short id (`snes`…), to set up its multiplayer adapter.
    console: Option<String>,
    /// The game file (the linked GBAs restart with it).
    game: std::path::PathBuf,
    /// The core library (the DS pair loads its own copies of it).
    library: std::path::PathBuf,
    /// The device on each port that is not a plain joypad.
    plugs: Vec<(usize, c_uint)>,
    /// The players whose save their linked console did not take.
    refused_saves: Vec<usize>,
}

enum Engine {
    Libretro(Box<Libretro>),
    Gba(Box<GbaLink>),
    /// Nintendo DS consoles linked in this process (see [`super::pair`]).
    DsPair(Box<DsPair>),
}

/// A libretro core library with its game.
pub(super) struct Libretro {
    api: Api,
    /// This is the process's one ordinary core (see [`LOADED`]); private
    /// copies of a core (the DS pair) do not count.
    exclusive: bool,
    // Kept alive for the core: the game path and, when the core reads the
    // game from memory, its bytes.
    _path: CString,
    _data: Vec<u8>,
    // Last field: the library unloads after everything else is dropped.
    _library: Library,
}

impl std::fmt::Debug for Core {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Core")
            .field("info", &self.info)
            .field("av", &self.av)
            .finish_non_exhaustive()
    }
}

impl Core {
    /// Loads the core at `core_path` and starts `game` of `console`.
    ///
    /// [`host::reset`] must have been called first.
    pub(crate) fn load(
        core_path: &Path,
        game: &Path,
        console: Option<&str>,
        network: Option<Ipv4Addr>,
    ) -> Result<Self> {
        let mut core = Self::load_engine(core_path, game, network)?;
        core.console = console.map(str::to_owned);
        core.game = game.to_path_buf();
        core.library = core_path.to_path_buf();
        Ok(core)
    }

    fn load_engine(core_path: &Path, game: &Path, network: Option<Ipv4Addr>) -> Result<Self> {
        if gba::is_builtin(core_path) {
            return Ok(Self {
                engine: Engine::Gba(Box::new(GbaLink::new(game, gba::PLAYERS)?)),
                info: CoreInfo {
                    name: "mGBA (linked GBAs)".into(),
                    version: env!("CARGO_PKG_VERSION").into(),
                },
                av: GbaLink::av(),
                console: None,
                game: game.to_path_buf(),
                library: std::path::PathBuf::new(),
                plugs: Vec::new(),
                refused_saves: Vec::new(),
            });
        }
        if LOADED.swap(true, Ordering::SeqCst) {
            bail!("a core is already loaded");
        }
        // A core that plays over the network is kept to the Overlan address.
        let confine = |inside| match network {
            Some(address) => sockets::confine(inside, address),
            None => Ok(()),
        };
        match Libretro::open(core_path, game, confine) {
            Ok((mut core, info, av)) => {
                core.exclusive = true;
                Ok(Self {
                    engine: Engine::Libretro(Box::new(core)),
                    info,
                    av,
                    console: None,
                    game: game.to_path_buf(),
                    library: std::path::PathBuf::new(),
                    plugs: Vec::new(),
                    refused_saves: Vec::new(),
                })
            }
            Err(error) => {
                LOADED.store(false, Ordering::SeqCst);
                Err(error)
            }
        }
    }

    /// Sets the consoles up for `players` players before (or while) a game
    /// played together runs: the linked GBAs get one console per player,
    /// other consoles their multiplayer adapter when more than two play.
    /// Every PC of a rollback game calls it the same way before the first
    /// frame.
    pub(crate) fn prepare_players(&mut self, players: usize) {
        let console = self.console.clone().unwrap_or_default();
        if let Engine::Gba(link) = &mut self.engine {
            let players = players.clamp(1, gba::MAX_PLAYERS);
            if link.players() != players {
                match GbaLink::new(&self.game, players) {
                    Ok(mut new) => {
                        new.set_view(link.view());
                        **link = new;
                    }
                    Err(error) => tracing::error!(%error, "cannot link {players} GBAs"),
                }
            }
            return;
        }
        let many = players > 2;
        match console.as_str() {
            // Multitap in port 2: players 2 to 5 are ports 2 to 5.
            "snes" => self.plug(1, if many { "multitap" } else { "" }),
            // Four Score: players 3 and 4 on ports 3 and 4.
            "nes" => {
                for port in [2, 3] {
                    self.plug(port, if many { "gamepad" } else { "" });
                }
            }
            // Team Player in port 2: player 1 on port 1, players 2 to 5 on
            // the adapter.
            "genesis" => self.plug(1, if many { "teamplayer" } else { "" }),
            // Multitap in port 1: players 1 to 4.
            "ps1" => host::with(|h| {
                h.set_option("pcsx_rearmed_multitap", if many { "port 1" } else { "disabled" });
            }),
            _ => {}
        }
        tracing::info!(players, %console, "controllers set up");
    }

    /// Starts a game played together, the same way on every PC before its
    /// first frame: linked GBAs get each player's cartridge save and start
    /// their clocks at `clock_ms`; a DS that can be linked in this process
    /// becomes one console per player (see [`DsPair`]).
    pub(crate) fn start_link(&mut self, names: &[String], saves: &[Option<Vec<u8>>], clock_ms: i64) {
        match &mut self.engine {
            Engine::Gba(link) => {
                link.set_clock(clock_ms);
                for (player, save) in saves.iter().enumerate() {
                    if let Some(save) = save
                        && !link.set_save(player, save)
                    {
                        tracing::warn!(player = player + 1, "this player's save does not fit: blank save");
                        self.refused_saves.push(player);
                    }
                }
            }
            Engine::Libretro(_) if pair::supported(&self.library) && names.len() >= 2 => {
                let config = pair::Config {
                    core: self.library.clone(),
                    game: self.game.clone(),
                    system_dir: host::with(|h| h.system_dir()),
                    save_dir: host::with(|h| h.save_dir()),
                    options: host::with(|h| h.option_overrides()),
                    names: names.to_vec(),
                    saves: saves.to_vec(),
                    clock_ms,
                };
                match DsPair::start(&config) {
                    Ok(pair) => self.engine = Engine::DsPair(Box::new(pair)),
                    // Every other PC runs the pair: this game will not match theirs.
                    Err(error) => tracing::error!("cannot start the linked consoles: {error:#}"),
                }
            }
            Engine::Libretro(_) | Engine::DsPair(_) => {}
        }
    }

    /// What each linked console's emulation costs per frame (ms) and one
    /// hand-over of the turn (us), when the DS pair runs.
    pub(crate) fn link_cost(&self) -> Option<(Vec<f64>, f64)> {
        match &self.engine {
            Engine::DsPair(pair) => pair.cost(),
            Engine::Libretro(_) | Engine::Gba(_) => None,
        }
    }

    /// The cartridge save of player `player`'s console, when every PC runs
    /// every player's console (linked GBAs, the DS pair).
    pub(crate) fn link_save(&mut self, player: usize) -> Option<Vec<u8>> {
        match &mut self.engine {
            Engine::Gba(link) => link.save(player),
            Engine::DsPair(pair) => pair.save(player),
            Engine::Libretro(_) => None,
        }
    }

    /// Whether `player`'s linked console started without the save it was given
    /// (true once).
    pub(crate) fn take_refused_save(&mut self, player: usize) -> bool {
        let refused = self.refused_saves.contains(&player);
        self.refused_saves.retain(|p| *p != player);
        refused
    }

    /// Whether every player's console runs here now (linked GBAs, or a DS
    /// link that started): the cartridge saves are each console's own.
    pub(crate) fn runs_every_console(&self) -> bool {
        matches!(self.engine, Engine::Gba(_) | Engine::DsPair(_))
    }

    /// Whether a game played together runs every player's console on every
    /// PC, each starting with its player's own save (linked GBAs, and a DS
    /// whose wireless is linked in this process).
    pub(crate) fn links_consoles(&self) -> bool {
        match self.engine {
            Engine::Gba(_) | Engine::DsPair(_) => true,
            Engine::Libretro(_) => pair::supported(&self.library),
        }
    }

    /// Packs this PC's touch into its pad, when the touch has to travel
    /// (every PC runs every player's DS).
    pub(crate) fn with_touch(&self, pad: Pad) -> Pad {
        if matches!(self.engine, Engine::DsPair(_)) {
            pair::pack_touch(pad, host::with(|h| h.touch))
        } else {
            pad
        }
    }

    /// Holds the Wii remote of `port` the way `style` says.
    pub(crate) fn plug_wiimote(&mut self, port: usize, style: crate::wiimote::Style) {
        self.plug(port, style.core_name());
    }

    /// Plugs the device whose name contains `name` (any case) into `port`;
    /// an empty name means a plain joypad.
    fn plug(&mut self, port: usize, name: &str) {
        let Engine::Libretro(core) = &self.engine else {
            return;
        };
        let device = if name.is_empty() {
            Some(ffi::input::DEVICE_JOYPAD)
        } else {
            host::with(|h| {
                h.controllers.get(port).and_then(|types| {
                    types
                        .iter()
                        .find(|(desc, _)| desc.to_lowercase().contains(name))
                        .map(|(_, id)| *id)
                })
            })
        };
        let Some(device) = device else {
            tracing::warn!(port, name, "the core has no such controller");
            return;
        };
        core.plug(port, device);
        self.plugs.retain(|(p, _)| *p != port);
        self.plugs.push((port, device));
        tracing::debug!(port, device, name, "controller plugged");
    }

    /// Shows this PC's player (linked consoles show one of several; other
    /// cores have one picture).
    pub(crate) fn set_view(&mut self, player: usize) {
        match &mut self.engine {
            Engine::Gba(link) => link.set_view(player),
            Engine::DsPair(pair) => pair.set_view(player),
            Engine::Libretro(_) => {}
        }
    }

    /// What a second copy of this core needs to start (see [`super::shadow`]):
    /// only an ordinary libretro core has one.
    pub(crate) fn shadow_config(&self) -> Option<super::shadow::Config> {
        if !self.can_run_ahead() || self.library.as_os_str().is_empty() {
            return None;
        }
        Some(super::shadow::Config {
            core: self.library.clone(),
            game: self.game.clone(),
            system_dir: host::with(|h| h.system_dir()),
            options: host::with(|h| h.option_overrides()),
            plugs: self.plugs.clone(),
        })
    }

    /// The devices plugged into the ports (see [`shadow_config`](Self::shadow_config)).
    pub(crate) fn plugs(&self) -> &[(usize, c_uint)] {
        &self.plugs
    }

    /// Whether run-ahead may use this core: an ordinary libretro core that
    /// draws in software (an OpenGL core keeps its picture on the graphics
    /// card, and the linked consoles run several emulators).
    pub(crate) fn can_run_ahead(&self) -> bool {
        matches!(self.engine, Engine::Libretro(_)) && host::with(|h| h.hw.is_none())
    }

    /// Runs one video frame.
    pub(crate) fn run(&mut self) {
        match &mut self.engine {
            Engine::Libretro(core) => core.run(),
            Engine::Gba(link) => link.run(),
            Engine::DsPair(pair) => pair.run(),
        }
    }

    /// The whole emulated machine, for rollback, into `state` (resized as
    /// needed): rollback saves every frame, and reusing the buffer of an old
    /// state spares a large allocation each time.
    pub(crate) fn save_state_into(&mut self, state: &mut Vec<u8>) -> bool {
        match &mut self.engine {
            Engine::Libretro(core) => core.save_state_into(state),
            Engine::Gba(link) => match link.save_state() {
                Some(saved) => {
                    *state = saved;
                    true
                }
                None => false,
            },
            // Lockstep only: the consoles may be stopped mid-frame.
            Engine::DsPair(_) => false,
        }
    }

    /// Restores a state from [`save_state_into`](Self::save_state_into).
    pub(crate) fn load_state(&mut self, state: &[u8]) -> bool {
        match &mut self.engine {
            Engine::Libretro(core) => core.load_state(state),
            Engine::Gba(link) => link.load_state(state),
            Engine::DsPair(_) => false,
        }
    }

    /// The console's main memory, when the core exposes it: what the game
    /// actually computes, without the bookkeeping a save state also holds.
    pub(crate) fn system_ram(&mut self) -> Option<&[u8]> {
        match &mut self.engine {
            Engine::Gba(link) => Some(link.fingerprint()),
            Engine::DsPair(pair) => Some(pair.fingerprint()),
            Engine::Libretro(core) => core.memory(ffi::MEMORY_SYSTEM_RAM).map(|m| &*m),
        }
    }

    /// The cartridge's clock, when the core keeps it apart from the save
    /// (a Game Boy's: when it started, in Unix time).
    pub(crate) fn clock_ram(&mut self) -> Option<&mut [u8]> {
        match &mut self.engine {
            Engine::Libretro(core) => core.memory(ffi::MEMORY_RTC),
            Engine::Gba(_) | Engine::DsPair(_) => None,
        }
    }

    /// The battery-backed save memory of the cartridge, if it has one.
    pub(crate) fn save_ram(&mut self) -> Option<&mut [u8]> {
        match &mut self.engine {
            Engine::Libretro(core) => core.memory(ffi::MEMORY_SAVE_RAM),
            Engine::Gba(_) | Engine::DsPair(_) => None,
        }
    }
}

impl Libretro {
    /// Loads the core library at `core_path`, lets `prepare` adjust it
    /// before any of its code runs (besides the library's own
    /// initializers; `prepare` gets an address inside the library), and starts `game` with the calling thread's
    /// [`host`] state, which [`host::reset`] must have set up.
    pub(super) fn open(
        core_path: &Path,
        game: &Path,
        prepare: impl FnOnce(*const c_void) -> Result<()>,
    ) -> Result<(Self, CoreInfo, SystemAvInfo)> {
        // SAFETY: loading a core runs its initializers; cores are libraries
        // Overlan ships (or the user chose) for exactly this purpose.
        let library = unsafe { Library::new(core_path) }
            .with_context(|| format!("cannot load the core {}", core_path.display()))?;
        let api = Api::resolve(&library)?;
        prepare(api.run as *const c_void)?;

        // SAFETY: the entry points come from the core and follow libretro.h;
        // the callbacks are the frontend's `extern "C"` functions.
        unsafe {
            let version = (api.api_version)();
            ensure!(
                version == ffi::API_VERSION,
                "the core speaks libretro API {version}"
            );
            (api.set_environment)(host::environment);
            (api.init)();
            (api.set_video_refresh)(host::video_refresh);
            (api.set_audio_sample)(host::audio_sample);
            (api.set_audio_sample_batch)(host::audio_sample_batch);
            (api.set_input_poll)(host::input_poll);
            (api.set_input_state)(host::input_state);
        }

        let mut system = SystemInfo {
            library_name: std::ptr::null(),
            library_version: std::ptr::null(),
            valid_extensions: std::ptr::null(),
            need_fullpath: false,
            block_extract: false,
        };
        // SAFETY: the core fills the struct with static strings.
        let info = unsafe {
            (api.get_system_info)(&raw mut system);
            CoreInfo {
                name: host::string(system.library_name),
                version: host::string(system.library_version),
            }
        };

        let path =
            CString::new(game.to_string_lossy().into_owned()).context("the game path contains a NUL byte")?;
        let data = if system.need_fullpath {
            Vec::new()
        } else {
            std::fs::read(game).with_context(|| format!("cannot read {}", game.display()))?
        };
        let game_info = GameInfo {
            path: path.as_ptr(),
            data: if data.is_empty() {
                std::ptr::null()
            } else {
                data.as_ptr().cast()
            },
            size: data.len(),
            meta: std::ptr::null(),
        };
        let mut av = SystemAvInfo::default();
        // SAFETY: `game_info` and the buffers it points to outlive the call
        // (they are stored in the returned `Libretro`).
        unsafe {
            if !(api.load_game)(&raw const game_info) {
                (api.deinit)();
                bail!("{} could not start {}", info.name, game.display());
            }
            (api.get_system_av_info)(&raw mut av);
            for port in 0..MAX_PORTS {
                #[allow(clippy::cast_possible_truncation)] // MAX_PORTS is small
                (api.set_controller_port_device)(port as c_uint, ffi::input::DEVICE_JOYPAD);
            }
        }
        tracing::info!(core = %info.name, version = %info.version, fps = av.timing.fps, rate = av.timing.sample_rate, "game started");
        tracing::debug!(geometry = ?av.geometry, "the core's picture");
        let core = Self {
            api,
            exclusive: false,
            _path: path,
            _data: data,
            _library: library,
        };
        Ok((core, info, av))
    }

    /// Runs one video frame.
    pub(super) fn run(&mut self) {
        // SAFETY: the game is loaded; callbacks are installed.
        unsafe { call_guarded(self.api.run) }
    }

    pub(super) fn plug(&self, port: usize, device: c_uint) {
        #[allow(clippy::cast_possible_truncation)] // a port number
        // SAFETY: the game is loaded; the device id comes from the core.
        unsafe {
            (self.api.set_controller_port_device)(port as c_uint, device);
        }
    }

    pub(super) fn save_state_into(&mut self, state: &mut Vec<u8>) -> bool {
        // SAFETY: the buffer has the size the core asked for.
        unsafe {
            let size = (self.api.serialize_size)();
            state.resize(size, 0);
            (self.api.serialize)(state.as_mut_ptr().cast(), size)
        }
    }

    pub(super) fn load_state(&mut self, state: &[u8]) -> bool {
        // SAFETY: the core only reads `state.len()` bytes.
        unsafe { (self.api.unserialize)(state.as_ptr().cast(), state.len()) }
    }

    /// One of the core's memories (`MEMORY_*`), if it exposes it.
    pub(super) fn memory(&mut self, id: c_uint) -> Option<&mut [u8]> {
        // SAFETY: the core owns this memory for as long as the game runs; the
        // borrow of `self` keeps it from being unloaded meanwhile.
        unsafe {
            let size = (self.api.get_memory_size)(id);
            let data = (self.api.get_memory_data)(id);
            if data.is_null() || size == 0 {
                None
            } else {
                Some(std::slice::from_raw_parts_mut(data.cast::<u8>(), size))
            }
        }
    }
}

impl Drop for Libretro {
    fn drop(&mut self) {
        // SAFETY: the game is loaded and nothing calls the core afterwards.
        unsafe {
            (self.api.unload_game)();
            (self.api.deinit)();
        }
        if self.exclusive {
            LOADED.store(false, Ordering::SeqCst);
        }
    }
}

impl Api {
    fn resolve(library: &Library) -> Result<Self> {
        macro_rules! symbol {
            ($name:literal) => {
                // SAFETY: the symbol has the signature libretro.h declares;
                // the pointer is copied out and only used while `library` lives.
                *unsafe { library.get(concat!($name, "\0").as_bytes()) }
                    .with_context(|| format!("the core has no {}", $name))?
            };
        }
        Ok(Self {
            set_environment: symbol!("retro_set_environment"),
            set_video_refresh: symbol!("retro_set_video_refresh"),
            set_audio_sample: symbol!("retro_set_audio_sample"),
            set_audio_sample_batch: symbol!("retro_set_audio_sample_batch"),
            set_input_poll: symbol!("retro_set_input_poll"),
            set_input_state: symbol!("retro_set_input_state"),
            init: symbol!("retro_init"),
            deinit: symbol!("retro_deinit"),
            api_version: symbol!("retro_api_version"),
            get_system_info: symbol!("retro_get_system_info"),
            get_system_av_info: symbol!("retro_get_system_av_info"),
            set_controller_port_device: symbol!("retro_set_controller_port_device"),
            run: symbol!("retro_run"),
            serialize_size: symbol!("retro_serialize_size"),
            serialize: symbol!("retro_serialize"),
            unserialize: symbol!("retro_unserialize"),
            load_game: symbol!("retro_load_game"),
            unload_game: symbol!("retro_unload_game"),
            get_memory_data: symbol!("retro_get_memory_data"),
            get_memory_size: symbol!("retro_get_memory_size"),
        })
    }
}

/// Calls a core function that runs emulated code, keeping this program's
/// vector registers safe from it.
///
/// On 64-bit Windows `xmm6` to `xmm15` belong to the caller: a function must
/// give them back as it found them. Some cores' recompilers break that rule
/// (PCSX `ReARMed`'s `lightrec` emits code that overwrites them), and a value
/// the compiler kept there across the call (such as the frame time) comes
/// back as garbage. Declaring them overwritten makes the compiler save what
/// it needs around the call: a few stores a frame.
///
/// # Safety
///
/// `f` must be safe to call now.
#[cfg(all(windows, target_arch = "x86_64"))]
unsafe fn call_guarded(f: unsafe extern "C" fn()) {
    // SAFETY: a plain call of a C function with no arguments. The stack is
    // aligned to 16 bytes with the 32-byte home area the Windows calling
    // convention requires, through `r12`, which the call keeps (the core
    // breaks only the vector registers; the others it would break are all
    // the program's, and it would not run at all then). Every register the
    // convention lets the callee change, and the vector registers it should
    // not, are declared changed.
    unsafe {
        std::arch::asm!(
            "mov r12, rsp",
            "and rsp, -16",
            "sub rsp, 32",
            "call {f}",
            "mov rsp, r12",
            f = in(reg) f,
            out("r12") _,
            out("xmm6") _, out("xmm7") _, out("xmm8") _, out("xmm9") _, out("xmm10") _,
            out("xmm11") _, out("xmm12") _, out("xmm13") _, out("xmm14") _, out("xmm15") _,
            clobber_abi("C"),
        );
    }
}

/// See the Windows version: elsewhere the vector registers all belong to the
/// callee, so nothing can be kept in them across a call.
///
/// # Safety
///
/// `f` must be safe to call now.
#[cfg(not(all(windows, target_arch = "x86_64")))]
unsafe fn call_guarded(f: unsafe extern "C" fn()) {
    // SAFETY: as the caller promises.
    unsafe { f() }
}

#[cfg(all(test, windows, target_arch = "x86_64"))]
mod tests {
    use std::hint::black_box;

    use super::call_guarded;

    /// Behaves like PCSX `ReARMed`'s recompiled code: overwrites the vector
    /// registers the caller owns.
    #[unsafe(naked)]
    unsafe extern "C" fn rude() {
        std::arch::naked_asm!(
            "pcmpeqd xmm6, xmm6",
            "pcmpeqd xmm7, xmm7",
            "pcmpeqd xmm8, xmm8",
            "pcmpeqd xmm9, xmm9",
            "pcmpeqd xmm10, xmm10",
            "pcmpeqd xmm11, xmm11",
            "pcmpeqd xmm12, xmm12",
            "pcmpeqd xmm13, xmm13",
            "pcmpeqd xmm14, xmm14",
            "pcmpeqd xmm15, xmm15",
            "ret",
        );
    }

    #[test]
    fn values_kept_across_a_rude_core_survive() {
        // Many values live across the calls, so the compiler would keep
        // some in the caller's vector registers.
        let v: [f64; 12] = std::array::from_fn(|i| black_box(f64::from(u8::try_from(i).unwrap_or(0)) + 0.5));
        let mut total = 0.0;
        for _ in 0..100 {
            // SAFETY: `rude` takes nothing and only changes registers.
            unsafe { call_guarded(rude) };
            total += v.iter().sum::<f64>();
        }
        let expected = 100.0 * (0..12).map(|i| f64::from(i) + 0.5).sum::<f64>();
        assert!((total - expected).abs() < 1e-6, "{total} != {expected}");
    }
}
