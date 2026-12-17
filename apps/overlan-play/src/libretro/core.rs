//! A loaded emulator with a game running in it: a libretro core, or the
//! built-in linked GBAs (see [`crate::gba`]).

#![allow(unsafe_code)]

use std::ffi::{CString, c_uint, c_void};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail, ensure};
use libloading::Library;

use super::ffi::{self, GameInfo, SystemAvInfo, SystemInfo};
use super::host::{self, MAX_PORTS};
use crate::gba::{self, GbaLink};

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
}

enum Engine {
    Libretro(Libretro),
    Gba(Box<GbaLink>),
}

/// A libretro core library with its game.
struct Libretro {
    api: Api,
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
    pub(crate) fn load(core_path: &Path, game: &Path, console: Option<&str>) -> Result<Self> {
        let mut core = Self::load_engine(core_path, game)?;
        core.console = console.map(str::to_owned);
        core.game = game.to_path_buf();
        Ok(core)
    }

    fn load_engine(core_path: &Path, game: &Path) -> Result<Self> {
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
            });
        }
        if LOADED.swap(true, Ordering::SeqCst) {
            bail!("a core is already loaded");
        }
        let loaded = Self::load_inner(core_path, game);
        if loaded.is_err() {
            LOADED.store(false, Ordering::SeqCst);
        }
        loaded
    }

    fn load_inner(core_path: &Path, game: &Path) -> Result<Self> {
        // SAFETY: loading a core runs its initializers; cores are libraries
        // Overlan ships (or the user chose) for exactly this purpose.
        let library = unsafe { Library::new(core_path) }
            .with_context(|| format!("cannot load the core {}", core_path.display()))?;
        let api = Api::resolve(&library)?;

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
        // (they are stored in the returned `Core`).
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
        Ok(Self {
            engine: Engine::Libretro(Libretro {
                api,
                _path: path,
                _data: data,
                _library: library,
            }),
            info,
            av,
            console: None,
            game: game.to_path_buf(),
        })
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

    /// Linked GBAs: puts each player's cartridge save in their GBA and
    /// starts the cartridge clocks at `clock_ms`, the same on every PC.
    pub(crate) fn start_link(&mut self, saves: &[Option<Vec<u8>>], clock_ms: i64) {
        let Engine::Gba(link) = &mut self.engine else {
            return;
        };
        link.set_clock(clock_ms);
        for (player, save) in saves.iter().enumerate() {
            if let Some(save) = save
                && !link.set_save(player, save)
            {
                tracing::warn!(player = player + 1, "this player's save does not fit: blank save");
            }
        }
    }

    /// Linked GBAs: the cartridge save of GBA `player`.
    pub(crate) fn link_save(&mut self, player: usize) -> Option<Vec<u8>> {
        match &mut self.engine {
            Engine::Gba(link) => link.save(player),
            Engine::Libretro(_) => None,
        }
    }

    /// Whether this is the built-in linked GBAs.
    pub(crate) fn is_linked_gba(&self) -> bool {
        matches!(self.engine, Engine::Gba(_))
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
        #[allow(clippy::cast_possible_truncation)] // a port number
        // SAFETY: the game is loaded; the device id comes from the core.
        unsafe {
            (core.api.set_controller_port_device)(port as c_uint, device);
        }
        tracing::debug!(port, device, name, "controller plugged");
    }

    /// Shows this PC's player (linked GBAs show one of several consoles;
    /// other cores have one picture).
    pub(crate) fn set_view(&mut self, player: usize) {
        if let Engine::Gba(link) = &mut self.engine {
            link.set_view(player);
        }
    }

    /// Runs one video frame.
    pub(crate) fn run(&mut self) {
        match &mut self.engine {
            // SAFETY: the game is loaded; callbacks are installed.
            Engine::Libretro(core) => unsafe { (core.api.run)() },
            Engine::Gba(link) => link.run(),
        }
    }

    /// The whole emulated machine, for rollback, into `state` (resized as
    /// needed): rollback saves every frame, and reusing the buffer of an old
    /// state spares a large allocation each time.
    pub(crate) fn save_state_into(&mut self, state: &mut Vec<u8>) -> bool {
        let core = match &mut self.engine {
            Engine::Libretro(core) => core,
            Engine::Gba(link) => {
                return match link.save_state() {
                    Some(saved) => {
                        *state = saved;
                        true
                    }
                    None => false,
                };
            }
        };
        // SAFETY: the buffer has the size the core asked for.
        unsafe {
            let size = (core.api.serialize_size)();
            state.resize(size, 0);
            (core.api.serialize)(state.as_mut_ptr().cast(), size)
        }
    }

    /// Restores a state from [`save_state_into`](Self::save_state_into).
    pub(crate) fn load_state(&mut self, state: &[u8]) -> bool {
        match &mut self.engine {
            // SAFETY: the core only reads `state.len()` bytes.
            Engine::Libretro(core) => unsafe { (core.api.unserialize)(state.as_ptr().cast(), state.len()) },
            Engine::Gba(link) => link.load_state(state),
        }
    }

    /// The console's main memory, when the core exposes it: what the game
    /// actually computes, without the bookkeeping a save state also holds.
    pub(crate) fn system_ram(&mut self) -> Option<&[u8]> {
        if matches!(self.engine, Engine::Gba(_)) {
            let Engine::Gba(link) = &mut self.engine else {
                return None;
            };
            return Some(link.fingerprint());
        }
        self.memory(ffi::MEMORY_SYSTEM_RAM).map(|m| &*m)
    }

    /// The battery-backed save memory of the cartridge, if it has one.
    pub(crate) fn save_ram(&mut self) -> Option<&mut [u8]> {
        self.memory(ffi::MEMORY_SAVE_RAM)
    }

    fn memory(&mut self, id: c_uint) -> Option<&mut [u8]> {
        let Engine::Libretro(core) = &mut self.engine else {
            return None;
        };
        // SAFETY: the core owns this memory for as long as the game runs; the
        // borrow of `self` keeps it from being unloaded meanwhile.
        unsafe {
            let size = (core.api.get_memory_size)(id);
            let data = (core.api.get_memory_data)(id);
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
        LOADED.store(false, Ordering::SeqCst);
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
