//! The C interface of a libretro core (`libretro.h`, API version 1).
//!
//! Only the parts this frontend uses are declared. Names follow the header
//! with the `RETRO_` / `retro_` prefixes dropped.

#![allow(non_camel_case_types, dead_code)]

use std::ffi::{c_char, c_uint, c_void};

/// The libretro API version the frontend speaks.
pub(crate) const API_VERSION: c_uint = 1;

/// Marks environment calls that may change without notice.
pub(crate) const EXPERIMENTAL: c_uint = 0x10000;

/// Environment commands.
#[allow(clippy::decimal_bitwise_operands)] // numbered as in libretro.h
pub(crate) mod env {
    use super::EXPERIMENTAL;
    use std::ffi::c_uint;

    pub(crate) const SET_ROTATION: c_uint = 1;
    pub(crate) const GET_CAN_DUPE: c_uint = 3;
    pub(crate) const SET_MESSAGE: c_uint = 6;
    pub(crate) const SHUTDOWN: c_uint = 7;
    pub(crate) const SET_PERFORMANCE_LEVEL: c_uint = 8;
    pub(crate) const GET_SYSTEM_DIRECTORY: c_uint = 9;
    pub(crate) const SET_PIXEL_FORMAT: c_uint = 10;
    pub(crate) const SET_INPUT_DESCRIPTORS: c_uint = 11;
    pub(crate) const GET_VARIABLE: c_uint = 15;
    pub(crate) const SET_VARIABLES: c_uint = 16;
    pub(crate) const GET_VARIABLE_UPDATE: c_uint = 17;
    pub(crate) const SET_SUPPORT_NO_GAME: c_uint = 18;
    pub(crate) const GET_INPUT_DEVICE_CAPABILITIES: c_uint = 24;
    pub(crate) const GET_USERNAME: c_uint = 38;
    pub(crate) const GET_SAVE_DIRECTORY: c_uint = 31;
    pub(crate) const SET_SYSTEM_AV_INFO: c_uint = 32;
    pub(crate) const SET_SUBSYSTEM_INFO: c_uint = 34;
    pub(crate) const SET_CONTROLLER_INFO: c_uint = 35;
    pub(crate) const SET_MEMORY_MAPS: c_uint = 36 | EXPERIMENTAL;
    pub(crate) const SET_GEOMETRY: c_uint = 37;
    pub(crate) const SET_SUPPORT_ACHIEVEMENTS: c_uint = 42 | EXPERIMENTAL;
    pub(crate) const SET_SERIALIZATION_QUIRKS: c_uint = 44;
    pub(crate) const GET_AUDIO_VIDEO_ENABLE: c_uint = 47 | EXPERIMENTAL;
    pub(crate) const GET_FASTFORWARDING: c_uint = 49 | EXPERIMENTAL;
    pub(crate) const GET_INPUT_BITMASKS: c_uint = 51 | EXPERIMENTAL;
    pub(crate) const SET_CORE_OPTIONS_DISPLAY: c_uint = 55;
    pub(crate) const GET_INPUT_MAX_USERS: c_uint = 61;
    pub(crate) const SET_NETPACKET_INTERFACE: c_uint = 78;
    pub(crate) const SET_HW_RENDER: c_uint = 14;
    pub(crate) const GET_LOG_INTERFACE: c_uint = 27;
    pub(crate) const GET_PERF_INTERFACE: c_uint = 28;
    pub(crate) const GET_PREFERRED_HW_RENDER: c_uint = 56;
}

/// `retro_pixel_format`.
pub(crate) mod pixel {
    pub(crate) const RGB1555: i32 = 0;
    pub(crate) const XRGB8888: i32 = 1;
    pub(crate) const RGB565: i32 = 2;
}

/// Input devices and joypad buttons.
pub(crate) mod input {
    use std::ffi::c_uint;

    pub(crate) const DEVICE_JOYPAD: c_uint = 1;
    pub(crate) const DEVICE_MOUSE: c_uint = 2;
    pub(crate) const MOUSE_LEFT: c_uint = 2;
    pub(crate) const MOUSE_RIGHT: c_uint = 3;
    pub(crate) const MOUSE_MIDDLE: c_uint = 6;
    pub(crate) const DEVICE_ANALOG: c_uint = 5;
    /// The analog index of the right stick.
    pub(crate) const STICK_RIGHT: c_uint = 1;
    /// A touch screen or mouse pointer (the DS touch screen).
    pub(crate) const DEVICE_POINTER: c_uint = 6;
    pub(crate) const POINTER_X: c_uint = 0;
    pub(crate) const POINTER_Y: c_uint = 1;
    pub(crate) const POINTER_PRESSED: c_uint = 2;
    pub(crate) const POINTER_COUNT: c_uint = 3;
    pub(crate) const DEVICE_MASK: c_uint = 0xFF;
    /// Asks for all 16 joypad buttons at once (with `GET_INPUT_BITMASKS`).
    pub(crate) const JOYPAD_MASK: c_uint = 256;

    pub(crate) const B: u16 = 0;
    pub(crate) const Y: u16 = 1;
    pub(crate) const SELECT: u16 = 2;
    pub(crate) const START: u16 = 3;
    pub(crate) const UP: u16 = 4;
    pub(crate) const DOWN: u16 = 5;
    pub(crate) const LEFT: u16 = 6;
    pub(crate) const RIGHT: u16 = 7;
    pub(crate) const A: u16 = 8;
    pub(crate) const X: u16 = 9;
    pub(crate) const L: u16 = 10;
    pub(crate) const R: u16 = 11;
    pub(crate) const L2: u16 = 12;
    pub(crate) const R2: u16 = 13;
    pub(crate) const L3: u16 = 14;
    pub(crate) const R3: u16 = 15;
}

/// `struct retro_log_callback`. The real `log` is variadic; the frontend's
/// version declares the first variadic arguments as plain integers, which
/// the 64-bit C ABIs Overlan runs on pass the same way (see
/// [`super::printf`]).
#[repr(C)]
pub(crate) struct LogCallback {
    pub(crate) log: unsafe extern "C" fn(level: c_uint, format: *const c_char, usize, usize, usize, usize),
}

/// `struct retro_perf_counter`.
#[repr(C)]
pub(crate) struct PerfCounter {
    pub(crate) ident: *const c_char,
    pub(crate) start: u64,
    pub(crate) total: u64,
    pub(crate) call_cnt: u64,
    pub(crate) registered: bool,
}

/// `struct retro_perf_callback`.
#[repr(C)]
pub(crate) struct PerfCallback {
    pub(crate) get_time_usec: unsafe extern "C" fn() -> i64,
    pub(crate) get_cpu_features: unsafe extern "C" fn() -> u64,
    pub(crate) get_perf_counter: unsafe extern "C" fn() -> u64,
    pub(crate) perf_register: unsafe extern "C" fn(*mut PerfCounter),
    pub(crate) perf_start: unsafe extern "C" fn(*mut PerfCounter),
    pub(crate) perf_stop: unsafe extern "C" fn(*mut PerfCounter),
    pub(crate) perf_log: unsafe extern "C" fn(),
}

/// `retro_hw_context_type` values the frontend supports.
pub(crate) mod hw {
    /// OpenGL 2.x, or a compatibility profile.
    pub(crate) const OPENGL: i32 = 1;
    /// OpenGL 3.2+ core profile (`version_major`/`version_minor`).
    pub(crate) const OPENGL_CORE: i32 = 3;
}

pub(crate) type HwContextResetFn = unsafe extern "C" fn();
pub(crate) type HwGetFramebufferFn = unsafe extern "C" fn() -> usize;
pub(crate) type HwGetProcAddressFn = unsafe extern "C" fn(*const c_char) -> *const c_void;

/// `struct retro_hw_render_callback`: a core that draws with the GPU.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct HwRenderCallback {
    pub(crate) context_type: i32,
    pub(crate) context_reset: Option<HwContextResetFn>,
    pub(crate) get_current_framebuffer: Option<HwGetFramebufferFn>,
    pub(crate) get_proc_address: Option<HwGetProcAddressFn>,
    pub(crate) depth: bool,
    pub(crate) stencil: bool,
    pub(crate) bottom_left_origin: bool,
    pub(crate) version_major: c_uint,
    pub(crate) version_minor: c_uint,
    pub(crate) cache_context: bool,
    pub(crate) context_destroy: Option<HwContextResetFn>,
    pub(crate) debug_context: bool,
}

/// `RETRO_MEMORY_SAVE_RAM`.
pub(crate) const MEMORY_SAVE_RAM: c_uint = 0;
/// `RETRO_MEMORY_RTC`: the cartridge's clock, kept apart from the save.
pub(crate) const MEMORY_RTC: c_uint = 1;
/// `RETRO_MEMORY_SYSTEM_RAM`: the console's main memory.
pub(crate) const MEMORY_SYSTEM_RAM: c_uint = 2;

/// Netpacket flags and ids.
pub(crate) mod netpacket {
    pub(crate) const BROADCAST: u16 = 0xFFFF;
}

#[repr(C)]
pub(crate) struct SystemInfo {
    pub(crate) library_name: *const c_char,
    pub(crate) library_version: *const c_char,
    pub(crate) valid_extensions: *const c_char,
    pub(crate) need_fullpath: bool,
    pub(crate) block_extract: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct GameGeometry {
    pub(crate) base_width: c_uint,
    pub(crate) base_height: c_uint,
    pub(crate) max_width: c_uint,
    pub(crate) max_height: c_uint,
    pub(crate) aspect_ratio: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SystemTiming {
    pub(crate) fps: f64,
    pub(crate) sample_rate: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SystemAvInfo {
    pub(crate) geometry: GameGeometry,
    pub(crate) timing: SystemTiming,
}

#[repr(C)]
pub(crate) struct GameInfo {
    pub(crate) path: *const c_char,
    pub(crate) data: *const c_void,
    pub(crate) size: usize,
    pub(crate) meta: *const c_char,
}

/// `struct retro_controller_description`.
#[repr(C)]
pub(crate) struct ControllerDescription {
    pub(crate) desc: *const c_char,
    pub(crate) id: c_uint,
}

/// `struct retro_controller_info`: the devices a port takes.
#[repr(C)]
pub(crate) struct ControllerInfo {
    pub(crate) types: *const ControllerDescription,
    pub(crate) num_types: c_uint,
}

#[repr(C)]
pub(crate) struct Variable {
    pub(crate) key: *const c_char,
    pub(crate) value: *const c_char,
}

#[repr(C)]
pub(crate) struct Message {
    pub(crate) msg: *const c_char,
    pub(crate) frames: c_uint,
}

pub(crate) type EnvironmentFn = unsafe extern "C" fn(cmd: c_uint, data: *mut c_void) -> bool;
pub(crate) type VideoRefreshFn =
    unsafe extern "C" fn(data: *const c_void, width: c_uint, height: c_uint, pitch: usize);
pub(crate) type AudioSampleFn = unsafe extern "C" fn(left: i16, right: i16);
pub(crate) type AudioSampleBatchFn = unsafe extern "C" fn(data: *const i16, frames: usize) -> usize;
pub(crate) type InputPollFn = unsafe extern "C" fn();
pub(crate) type InputStateFn =
    unsafe extern "C" fn(port: c_uint, device: c_uint, index: c_uint, id: c_uint) -> i16;

pub(crate) type NetpacketSendFn =
    unsafe extern "C" fn(flags: i32, buf: *const c_void, len: usize, client_id: u16);
pub(crate) type NetpacketPollReceiveFn = unsafe extern "C" fn();

/// `struct retro_netpacket_callback`: the core's side of link-cable play.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct NetpacketCallback {
    pub(crate) start: Option<unsafe extern "C" fn(u16, NetpacketSendFn, NetpacketPollReceiveFn)>,
    pub(crate) receive: Option<unsafe extern "C" fn(*const c_void, usize, u16)>,
    pub(crate) stop: Option<unsafe extern "C" fn()>,
    pub(crate) poll: Option<unsafe extern "C" fn()>,
    pub(crate) connected: Option<unsafe extern "C" fn(u16) -> bool>,
    pub(crate) disconnected: Option<unsafe extern "C" fn(u16)>,
    pub(crate) protocol_version: *const c_char,
}
