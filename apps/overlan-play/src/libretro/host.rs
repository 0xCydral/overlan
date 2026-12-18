//! The frontend side of the libretro callbacks.
//!
//! libretro callbacks are plain C functions without a user pointer, so the
//! state they touch lives in a thread-local [`Host`]. A core only calls them
//! from inside its own entry points, which the frontend calls from one
//! thread, so the thread-local is always the right one.
//!
//! Callbacks never panic: a re-entrant call (the core calling back while the
//! frontend holds the state) is answered with a neutral value instead.

#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_uint, c_void};
use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender};

use crate::pad::Pad;
use crate::pointer::{Buttons, Touch};

use super::ffi::{
    self, GameGeometry, HwRenderCallback, NetpacketCallback, SystemAvInfo, env, hw, input, pixel,
};

/// Controller ports the frontend serves (a SNES with a Multitap has five).
pub(crate) const MAX_PORTS: usize = 5;

thread_local! {
    static HOST: RefCell<Host> = RefCell::new(Host::default());
    /// Whether a core runs on this thread (see [`reset`]).
    static CORE_THREAD: Cell<bool> = const { Cell::new(false) };
}

/// Sound a core hands over from a thread of its own (Dolphin mixes on its
/// emulation thread), kept until the thread that runs the core takes it
/// with the frame (see [`take_audio`]).
static FOREIGN_AUDIO: Mutex<Vec<i16>> = Mutex::new(Vec::new());
/// At most a second of stereo sound waits there (if nothing takes it).
const FOREIGN_AUDIO_MAX: usize = 2 * 48_000;

/// The last picture of the core, as `0x00RRGGBB` pixels.
#[derive(Debug, Default, Clone)]
pub(crate) struct Frame {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<u32>,
}

/// A packet for (or from) another player in link-cable play: the player id
/// and the bytes.
pub(crate) type Packet = (u16, Vec<u8>);

/// Everything the callbacks read and write.
#[derive(Debug)]
pub(crate) struct Host {
    pixel_format: i32,
    pub(crate) frame: Frame,
    /// The picture is in the graphics card, not in `frame` (a viewer whose
    /// video decoder is the card's).
    pub(crate) surface: Option<crate::share::decoder::Surface>,
    /// A new picture arrived since the flag was last cleared.
    pub(crate) frame_ready: bool,
    /// Pictures the core has handed over so far (a counter: tells whether a
    /// frame drew anything new).
    pub(crate) serial: u64,
    /// Pictures handed over, and "same as last time" calls (debug log).
    pub(crate) pictures: (u32, u32),
    /// Interleaved stereo samples produced since the buffer was last drained.
    pub(crate) audio: Vec<i16>,
    /// The controls held on each port.
    pub(crate) inputs: [Pad; MAX_PORTS],
    /// This PC's own touch (the mouse over the picture).
    pub(crate) touch: Touch,
    /// Where this PC's mouse aims the Wii remote, when it does: read in
    /// place of the right stick (see [`crate::pointer::Aim`]).
    pub(crate) aim: Option<(i16, i16)>,
    /// The mouse buttons the core may read (the Wii's A, B and shake).
    pub(crate) mouse: Buttons,
    /// `GET_AUDIO_VIDEO_ENABLE` bits: 1 = video, 2 = audio.
    pub(crate) av_enable: i32,
    options: Options,
    /// The devices each port takes (`SET_CONTROLLER_INFO`): name and id.
    pub(crate) controllers: Vec<Vec<(String, c_uint)>>,
    system_dir: CString,
    save_dir: CString,
    /// The player's name (cores show it, and the DS derives its wireless
    /// address from it, so every player's console is told apart).
    username: CString,
    /// New timing or geometry announced by the core.
    pub(crate) av_info: Option<SystemAvInfo>,
    pub(crate) geometry: Option<GameGeometry>,
    /// The core supports link-cable play.
    pub(crate) netpacket: Option<NetpacketCallback>,
    /// Packets the core wants to send.
    pub(crate) outbox: Vec<Packet>,
    inbox: Option<Receiver<Packet>>,
    /// Where packets the core sends go at once (the cable's writer).
    outbound: Option<Sender<Packet>>,
    /// The core asked to quit.
    pub(crate) shutdown: bool,
    /// The core draws with OpenGL.
    pub(crate) hw: Option<HwRenderCallback>,
    /// The framebuffer the core draws into (OpenGL name).
    pub(crate) hw_framebuffer: u32,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            pixel_format: pixel::RGB1555,
            frame: Frame::default(),
            surface: None,
            frame_ready: false,
            serial: 0,
            pictures: (0, 0),
            audio: Vec::new(),
            inputs: [Pad::default(); MAX_PORTS],
            touch: Touch::default(),
            aim: None,
            mouse: Buttons::default(),
            av_enable: 3,
            options: Options::default(),
            controllers: Vec::new(),
            system_dir: CString::default(),
            save_dir: CString::default(),
            username: CString::default(),
            av_info: None,
            geometry: None,
            netpacket: None,
            outbox: Vec::new(),
            inbox: None,
            outbound: None,
            shutdown: false,
            hw: None,
            hw_framebuffer: 0,
        }
    }
}

/// Core options (`SET_VARIABLES` / `GET_VARIABLE`).
#[derive(Debug, Default)]
struct Options {
    values: BTreeMap<String, CString>,
    overrides: BTreeMap<String, String>,
    updated: bool,
}

/// Resets the state for a new core.
pub(crate) fn reset(system_dir: &Path, save_dir: &Path, username: &str, overrides: BTreeMap<String, String>) {
    CORE_THREAD.set(true);
    let path = |p: &Path| CString::new(p.to_string_lossy().into_owned()).unwrap_or_default();
    HOST.with_borrow_mut(|host| {
        *host = Host {
            system_dir: path(system_dir),
            save_dir: path(save_dir),
            username: CString::new(username.replace(char::from(0), "")).unwrap_or_default(),
            options: Options {
                overrides,
                ..Options::default()
            },
            ..Host::default()
        };
    });
}

/// Runs `f` with the state. Never call it from inside a core entry point's
/// callback chain (the callbacks themselves use the state).
pub(crate) fn with<R>(f: impl FnOnce(&mut Host) -> R) -> R {
    HOST.with_borrow_mut(f)
}

/// Where the core's link-cable packets go the moment it sends them. A
/// wireless DS waits for the answer within the same frame, so holding
/// packets until the frame ends makes every exchange time out.
pub(crate) fn set_outbound(outbound: Option<Sender<Packet>>) {
    with(|host| host.outbound = outbound);
}

/// Where incoming link-cable packets come from.
pub(crate) fn set_inbox(inbox: Option<Receiver<Packet>>) {
    with(|host| host.inbox = inbox);
}

/// Hands every packet that arrived to the core.
pub(crate) fn deliver_inbound() {
    let Some((receive, packets)) = try_with(None, |host| {
        let packets: Vec<Packet> = host
            .inbox
            .as_ref()
            .map(|inbox| inbox.try_iter().collect())
            .unwrap_or_default();
        Some((host.netpacket.and_then(|n| n.receive)?, packets))
    }) else {
        return;
    };
    for (from, data) in packets {
        // SAFETY: `receive` is the core's callback; the buffer outlives the call.
        unsafe { receive(data.as_ptr().cast(), data.len(), from) };
    }
}

fn try_with<R>(fallback: R, f: impl FnOnce(&mut Host) -> R) -> R {
    HOST.with(|cell| match cell.try_borrow_mut() {
        Ok(mut host) => f(&mut host),
        Err(_) => fallback,
    })
}

/// Writes `value` through the core's out pointer, if it is not null.
///
/// # Safety
/// `data` must be null or point to a writable `T`.
unsafe fn put<T>(data: *mut c_void, value: T) {
    if !data.is_null() {
        // SAFETY: guaranteed by the caller.
        unsafe { data.cast::<T>().write(value) };
    }
}

pub(crate) unsafe extern "C" fn environment(cmd: c_uint, data: *mut c_void) -> bool {
    try_with(false, |host| {
        // SAFETY: each command's `data` has the type `libretro.h` documents for it.
        unsafe { host.environment(cmd, data) }
    })
}

impl Host {
    /// # Safety
    /// `data` must match the type `libretro.h` documents for `cmd`.
    unsafe fn environment(&mut self, cmd: c_uint, data: *mut c_void) -> bool {
        // SAFETY (whole block): see the function contract.
        unsafe {
            match cmd {
                env::GET_CAN_DUPE => put(data, true),
                env::SET_MESSAGE => {
                    if let Some(message) = data.cast::<ffi::Message>().as_ref() {
                        tracing::info!(target: "core", "{}", string(message.msg));
                    }
                }
                env::SHUTDOWN => self.shutdown = true,
                env::GET_SYSTEM_DIRECTORY => put(data, self.system_dir.as_ptr()),
                env::GET_SAVE_DIRECTORY => put(data, self.save_dir.as_ptr()),
                env::GET_USERNAME if !self.username.is_empty() => put(data, self.username.as_ptr()),
                env::SET_PIXEL_FORMAT => {
                    let Some(&format) = data.cast::<i32>().as_ref() else {
                        return false;
                    };
                    if !matches!(format, pixel::RGB1555 | pixel::XRGB8888 | pixel::RGB565) {
                        return false;
                    }
                    self.pixel_format = format;
                }
                env::SET_VARIABLES => self.set_variables(data.cast()),
                env::SET_CONTROLLER_INFO => self.set_controller_info(data.cast()),
                env::GET_VARIABLE => return self.get_variable(data.cast()),
                env::GET_VARIABLE_UPDATE => put(data, std::mem::take(&mut self.options.updated)),
                env::GET_INPUT_DEVICE_CAPABILITIES => {
                    put(
                        data,
                        (1u64 << input::DEVICE_JOYPAD) | (1u64 << input::DEVICE_ANALOG),
                    );
                }
                env::GET_AUDIO_VIDEO_ENABLE => put(data, self.av_enable),
                env::GET_FASTFORWARDING => put(data, false),
                env::GET_INPUT_MAX_USERS => {
                    #[allow(clippy::cast_possible_truncation)] // a small constant
                    put(data, MAX_PORTS as c_uint);
                }
                env::SET_SYSTEM_AV_INFO => {
                    let Some(&info) = data.cast::<SystemAvInfo>().as_ref() else {
                        return false;
                    };
                    self.av_info = Some(info);
                }
                env::SET_GEOMETRY => {
                    let Some(&geometry) = data.cast::<GameGeometry>().as_ref() else {
                        return false;
                    };
                    self.geometry = Some(geometry);
                }
                env::SET_HW_RENDER => return self.set_hw_render(data.cast()),
                env::GET_LOG_INTERFACE => put(data, ffi::LogCallback { log: core_log }),
                env::GET_PERF_INTERFACE => put(
                    data,
                    ffi::PerfCallback {
                        get_time_usec: perf_time_usec,
                        get_cpu_features: perf_cpu_features,
                        get_perf_counter: perf_counter,
                        perf_register: perf_noop,
                        perf_start: perf_noop,
                        perf_stop: perf_noop,
                        perf_log,
                    },
                ),
                env::GET_PREFERRED_HW_RENDER => put(data, hw::OPENGL_CORE as c_uint),
                env::SET_NETPACKET_INTERFACE => {
                    self.netpacket = data.cast::<NetpacketCallback>().as_ref().copied();
                }
                env::GET_INPUT_BITMASKS
                | env::SET_ROTATION
                | env::SET_PERFORMANCE_LEVEL
                | env::SET_INPUT_DESCRIPTORS
                | env::SET_SUPPORT_NO_GAME
                | env::SET_SUBSYSTEM_INFO
                | env::SET_MEMORY_MAPS
                | env::SET_SUPPORT_ACHIEVEMENTS
                | env::SET_SERIALIZATION_QUIRKS
                | env::SET_CORE_OPTIONS_DISPLAY => {}
                _ => {
                    tracing::trace!(cmd, "environment call not supported");
                    return false;
                }
            }
        }
        true
    }

    /// Accepts OpenGL (any version this PC offers); other APIs are refused,
    /// so cores that can fall back to another one do.
    ///
    /// # Safety
    /// `callback` must be null or point to a writable
    /// `retro_hw_render_callback`.
    unsafe fn set_hw_render(&mut self, callback: *mut HwRenderCallback) -> bool {
        // SAFETY: guaranteed by the caller.
        let Some(callback) = (unsafe { callback.as_mut() }) else {
            return false;
        };
        if !matches!(callback.context_type, hw::OPENGL | hw::OPENGL_CORE) {
            tracing::info!(kind = callback.context_type, "graphics API not supported");
            return false;
        }
        callback.get_current_framebuffer = Some(hw_current_framebuffer);
        callback.get_proc_address = Some(hw_proc_address);
        tracing::info!(
            core_profile = callback.context_type == hw::OPENGL_CORE,
            major = callback.version_major,
            minor = callback.version_minor,
            "the core draws with OpenGL"
        );
        self.hw = Some(*callback);
        true
    }

    /// # Safety
    /// `list` must be null or a `retro_variable` array ending in a null key.
    unsafe fn set_variables(&mut self, mut list: *const ffi::Variable) {
        // SAFETY: guaranteed by the caller.
        unsafe {
            while let Some(variable) = list.as_ref() {
                if variable.key.is_null() {
                    break;
                }
                let key = string(variable.key);
                let spec = string(variable.value);
                let value = self
                    .options
                    .overrides
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| default_choice(&spec).to_owned());
                tracing::debug!(%key, %value, "core option");
                self.options
                    .values
                    .insert(key, CString::new(value).unwrap_or_default());
                list = list.add(1);
            }
        }
        self.options.updated = true;
    }

    /// # Safety
    /// `list` must be null or a `retro_controller_info` array ending in an
    /// entry without types.
    unsafe fn set_controller_info(&mut self, mut list: *const ffi::ControllerInfo) {
        self.controllers.clear();
        // SAFETY: guaranteed by the caller.
        unsafe {
            while let Some(port) = list.as_ref() {
                if port.types.is_null() || self.controllers.len() >= 16 {
                    break;
                }
                let types = std::slice::from_raw_parts(port.types, port.num_types as usize);
                self.controllers
                    .push(types.iter().map(|t| (string(t.desc), t.id)).collect());
                list = list.add(1);
            }
        }
        tracing::debug!(controllers = ?self.controllers, "the core's controllers");
    }

    /// Where the core finds its system files.
    pub(crate) fn system_dir(&self) -> std::path::PathBuf {
        std::path::PathBuf::from(self.system_dir.to_string_lossy().into_owned())
    }

    /// Where the core keeps its saves.
    pub(crate) fn save_dir(&self) -> std::path::PathBuf {
        std::path::PathBuf::from(self.save_dir.to_string_lossy().into_owned())
    }

    /// The core options set by the frontend (not the core's defaults).
    pub(crate) fn option_overrides(&self) -> BTreeMap<String, String> {
        self.options.overrides.clone()
    }

    /// Changes a core option while the game runs (the core picks it up on
    /// its next frame).
    pub(crate) fn set_option(&mut self, key: &str, value: &str) {
        if self
            .options
            .values
            .get(key)
            .is_some_and(|v| v.to_bytes() == value.as_bytes())
        {
            return;
        }
        tracing::debug!(%key, %value, "core option changed");
        self.options.overrides.insert(key.to_owned(), value.to_owned());
        self.options
            .values
            .insert(key.to_owned(), CString::new(value).unwrap_or_default());
        self.options.updated = true;
    }

    /// # Safety
    /// `variable` must be null or point to a `retro_variable` with a valid key.
    unsafe fn get_variable(&self, variable: *mut ffi::Variable) -> bool {
        // SAFETY: guaranteed by the caller; the returned pointer stays valid
        // until the options are set again.
        unsafe {
            let Some(variable) = variable.as_mut() else {
                return false;
            };
            match self.options.values.get(&string(variable.key)) {
                Some(value) => {
                    variable.value = value.as_ptr();
                    true
                }
                None => false,
            }
        }
    }
}

/// The default of a `"Description; first|second|..."` option: the first choice.
fn default_choice(spec: &str) -> &str {
    let choices = spec.split_once(';').map_or(spec, |(_, choices)| choices);
    choices.trim_start().split('|').next().unwrap_or_default()
}

pub(crate) unsafe extern "C" fn video_refresh(
    data: *const c_void,
    width: c_uint,
    height: c_uint,
    pitch: usize,
) {
    // A console nobody watches (see `pair`) has its picture dropped here:
    // what the core draws has already shaped its state by now.
    if try_with(false, |host| host.av_enable & 1 == 0) {
        return;
    }
    // Null means "same picture as last time".
    if data.is_null() {
        try_with((), |host| host.pictures.1 += 1);
        return;
    }
    try_with((), |host| {
        host.pictures.0 += 1;
        host.serial += 1;
    });
    // -1: the picture is in the OpenGL framebuffer.
    if data as usize == usize::MAX {
        try_with((), |host| {
            if (host.frame.width, host.frame.height) != (width, height) {
                tracing::debug!(width, height, "the core's picture changed size");
            }
            host.frame.width = width;
            host.frame.height = height;
            host.frame.pixels.clear();
            host.frame_ready = true;
        });
        return;
    }
    try_with((), |host| {
        // SAFETY: the core passes `height` rows of `pitch` bytes.
        let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), pitch * height as usize) };
        host.frame.width = width;
        host.frame.height = height;
        convert(
            bytes,
            width as usize,
            height as usize,
            pitch,
            host.pixel_format,
            &mut host.frame.pixels,
        );
        host.frame_ready = true;
    });
}

/// Converts one picture to `0x00RRGGBB`.
fn convert(bytes: &[u8], width: usize, height: usize, pitch: usize, format: i32, out: &mut Vec<u32>) {
    let expand5 = |v: u16| u32::from((v << 3) | (v >> 2));
    let expand6 = |v: u16| u32::from((v << 2) | (v >> 4));
    out.clear();
    out.reserve(width * height);
    for row in bytes.chunks(pitch).take(height) {
        if format == pixel::XRGB8888 {
            out.extend(
                row.as_chunks::<4>()
                    .0
                    .iter()
                    .take(width)
                    .map(|&p| u32::from_ne_bytes(p) & 0x00FF_FFFF),
            );
        } else {
            out.extend(row.as_chunks::<2>().0.iter().take(width).map(|&p| {
                let v = u16::from_ne_bytes(p);
                if format == pixel::RGB565 {
                    (expand5(v >> 11) << 16) | (expand6((v >> 5) & 0x3F) << 8) | expand5(v & 0x1F)
                } else {
                    (expand5((v >> 10) & 0x1F) << 16) | (expand5((v >> 5) & 0x1F) << 8) | expand5(v & 0x1F)
                }
            }));
        }
    }
}

pub(crate) unsafe extern "C" fn audio_sample(left: i16, right: i16) {
    push_audio(&[left, right]);
}

pub(crate) unsafe extern "C" fn audio_sample_batch(data: *const i16, frames: usize) -> usize {
    if data.is_null() {
        return 0;
    }
    // SAFETY: the core passes `frames` stereo frames.
    let samples = unsafe { std::slice::from_raw_parts(data, frames * 2) };
    push_audio(samples);
    frames
}

pub(crate) unsafe extern "C" fn input_poll() {
    if trace_inputs() {
        log_input_changes();
    }
}

/// Test knob: with a fake controller on (`OVERLAN_PLAY_FAKE_PAD`) every change
/// of what the core is handed, per player, is logged.
fn trace_inputs() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OVERLAN_PLAY_FAKE_PAD").is_some())
}

fn log_input_changes() {
    thread_local! {
        static LAST: Cell<[u16; MAX_PORTS]> = const { Cell::new([0; MAX_PORTS]) };
    }
    try_with((), |host| {
        let mut last = LAST.get();
        for (port, pad) in host.inputs.iter().enumerate() {
            if last[port] != pad.buttons {
                last[port] = pad.buttons;
                tracing::info!(
                    port,
                    buttons = format!("{:016b}", pad.buttons),
                    "game input changed"
                );
            }
        }
        LAST.set(last);
    });
}

/// The core's log, formatted with its first few arguments.
unsafe extern "C" fn core_log(level: c_uint, format: *const c_char, a: usize, b: usize, c: usize, d: usize) {
    // SAFETY: the core passes a NUL-terminated format string and the
    // arguments it names.
    let text = unsafe { super::printf::format(&string(format), [a, b, c, d]) };
    let text = text.trim_end();
    match level {
        3 => tracing::warn!(target: "core", "{text}"),
        2 => tracing::info!(target: "core", "{text}"),
        _ => tracing::debug!(target: "core", "{text}"),
    }
}

/// Microseconds since the frontend started.
unsafe extern "C" fn perf_time_usec() -> i64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(std::time::Instant::now);
    i64::try_from(start.elapsed().as_micros()).unwrap_or(i64::MAX)
}

unsafe extern "C" fn perf_cpu_features() -> u64 {
    0
}

unsafe extern "C" fn perf_counter() -> u64 {
    // SAFETY: reads a clock; no pointers involved.
    u64::try_from(unsafe { perf_time_usec() }).unwrap_or_default()
}

unsafe extern "C" fn perf_noop(_counter: *mut ffi::PerfCounter) {}

unsafe extern "C" fn perf_log() {}

/// Looks up an OpenGL function by name.
pub(crate) type GlLoader = Box<dyn Fn(&CStr) -> *const c_void>;

thread_local! {
    /// Looks up OpenGL functions for the core (set when the context exists).
    static GL_LOADER: RefCell<Option<GlLoader>> = RefCell::new(None);
}

/// Installs the OpenGL function lookup the core will use.
pub(crate) fn set_gl_loader(loader: GlLoader) {
    GL_LOADER.with_borrow_mut(|slot| *slot = Some(loader));
}

unsafe extern "C" fn hw_current_framebuffer() -> usize {
    try_with(0, |host| host.hw_framebuffer as usize)
}

unsafe extern "C" fn hw_proc_address(symbol: *const c_char) -> *const c_void {
    if symbol.is_null() {
        return std::ptr::null();
    }
    // SAFETY: the core passes a NUL-terminated name.
    let name = unsafe { CStr::from_ptr(symbol) };
    GL_LOADER.with(|slot| match slot.try_borrow() {
        Ok(loader) => loader.as_ref().map_or(std::ptr::null(), |load| load(name)),
        Err(_) => std::ptr::null(),
    })
}

pub(crate) unsafe extern "C" fn input_state(port: c_uint, device: c_uint, index: c_uint, id: c_uint) -> i16 {
    let device = device & input::DEVICE_MASK;
    if device != input::DEVICE_JOYPAD {
        log_device_once(device);
    }
    if device == input::DEVICE_POINTER {
        return try_with(0, |host| pointer_state(host.touch, port, index, id));
    }
    if device == input::DEVICE_MOUSE {
        return try_with(0, |host| mouse_state(host.mouse, port, id));
    }
    if device != input::DEVICE_JOYPAD && device != input::DEVICE_ANALOG {
        return 0;
    }
    try_with(0, |host| {
        let Some(pad) = host.inputs.get(port as usize) else {
            return 0;
        };
        if device == input::DEVICE_ANALOG {
            // The mouse aims in place of the first player's right stick.
            if let (0, input::STICK_RIGHT, Some((x, y))) = (port, index, host.aim) {
                return if id == 0 { x } else { y };
            }
            return pad.axis(index, id);
        }
        let mask = pad.buttons;
        if id == input::JOYPAD_MASK {
            i16::from_ne_bytes(mask.to_ne_bytes())
        } else if id < 16 {
            i16::from((mask >> id) & 1 == 1)
        } else {
            0
        }
    })
}

/// Logs, once per device kind, that the core reads it (which controls a
/// core really uses is otherwise invisible).
fn log_device_once(device: c_uint) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEEN: AtomicU32 = AtomicU32::new(0);
    let bit = 1u32 << device.min(31);
    if SEEN.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        tracing::info!(device, "the core reads an input device");
    }
}

/// The mouse buttons, for the first player only. Its motion is never read:
/// the pointer follows the cursor's place (see [`Host::aim`]).
fn mouse_state(mouse: Buttons, port: c_uint, id: c_uint) -> i16 {
    if port != 0 {
        return 0;
    }
    i16::from(match id {
        input::MOUSE_LEFT => mouse.left,
        input::MOUSE_RIGHT => mouse.right,
        input::MOUSE_MIDDLE => mouse.middle,
        _ => false,
    })
}

/// The touch, for the first player only (each PC touches its own screen).
fn pointer_state(touch: Touch, port: c_uint, index: c_uint, id: c_uint) -> i16 {
    if port != 0 || index != 0 {
        return 0;
    }
    match id {
        input::POINTER_X => touch.x,
        input::POINTER_Y => touch.y,
        // One finger at most: the count is 1 while it touches.
        input::POINTER_PRESSED | input::POINTER_COUNT => {
            if touch.pressed {
                tracing::trace!(?touch, "the core reads a touch");
            }
            i16::from(touch.pressed)
        }
        _ => 0,
    }
}

pub(crate) unsafe extern "C" fn netpacket_send(_flags: i32, buf: *const c_void, len: usize, client_id: u16) {
    if buf.is_null() || len == 0 {
        return; // only a flush request: packets always leave at once
    }
    // SAFETY: the core passes `len` readable bytes.
    let data = unsafe { std::slice::from_raw_parts(buf.cast::<u8>(), len) }.to_vec();
    try_with((), |host| match &host.outbound {
        Some(outbound) => {
            if let Err(error) = outbound.send((client_id, data)) {
                host.outbound = None;
                host.outbox.push(error.0);
            }
        }
        None => host.outbox.push((client_id, data)),
    });
}

pub(crate) unsafe extern "C" fn netpacket_poll_receive() {
    deliver_inbound();
}

/// Reads a C string the core owns.
///
/// # Safety
/// `ptr` must be null or a valid NUL-terminated string.
pub(crate) unsafe fn string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        // SAFETY: guaranteed by the caller.
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }
}

/// Keeps sound from the core: on the thread that runs it, with the frame;
/// from any other thread, aside until [`take_audio`].
fn push_audio(samples: &[i16]) {
    if CORE_THREAD.get() {
        try_with((), |host| {
            if host.av_enable & 2 != 0 {
                host.audio.extend_from_slice(samples);
            }
        });
    } else if let Ok(mut waiting) = FOREIGN_AUDIO.lock()
        && waiting.len() + samples.len() <= FOREIGN_AUDIO_MAX
    {
        waiting.extend_from_slice(samples);
    }
}

/// The sound of the last frame (see [`push_audio`]), including what the
/// core's own threads handed over meanwhile.
pub(crate) fn take_audio(host: &mut Host) -> Vec<i16> {
    let mut audio = std::mem::take(&mut host.audio);
    if let Ok(mut waiting) = FOREIGN_AUDIO.lock()
        && !waiting.is_empty()
    {
        audio.append(&mut waiting);
    }
    audio
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_choice_is_the_default() {
        assert_eq!(default_choice("Link Cable; auto|disabled|rfu"), "auto");
        assert_eq!(default_choice("enabled|disabled"), "enabled");
        assert_eq!(default_choice(""), "");
    }

    #[test]
    fn pixels_become_xrgb() {
        let mut out = Vec::new();
        // RGB565 pure red and pure blue, then padding up to the pitch.
        convert(
            &[0x00, 0xF8, 0x1F, 0x00, 0xAA, 0xAA],
            2,
            1,
            6,
            pixel::RGB565,
            &mut out,
        );
        assert_eq!(out, vec![0x00FF_0000, 0x0000_00FF]);
        convert(&[0x00, 0x7C], 1, 1, 2, pixel::RGB1555, &mut out);
        assert_eq!(out, vec![0x00FF_0000]);
        convert(&[0x11, 0x22, 0x33, 0xFF], 1, 1, 4, pixel::XRGB8888, &mut out);
        assert_eq!(out, vec![u32::from_ne_bytes([0x11, 0x22, 0x33, 0])]);
    }
}
