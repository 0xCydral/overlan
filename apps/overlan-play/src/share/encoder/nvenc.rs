//! NVIDIA's own encoder (NVENC), through `nvEncodeAPI64.dll`, which the
//! `GeForce` driver installs. Loaded when needed; nothing of NVIDIA's is
//! shipped or linked, and the structures it takes are in [`super::nvenc_sys`]
//! (NVENC API 11.1, which every driver from 470 on understands; an older
//! one is refused up front).
//!
//! The picture is converted to NV12 on the GPU ([`super::gpu`]) and
//! registered with the encoder as the Direct3D 11 texture it is, so it
//! never goes back to memory. The settings are NVIDIA's own recipe for
//! streaming: preset P3 with the ultra low latency tuning, constant bit
//! rate with a video buffer of a picture or two, no B-pictures, no look
//! ahead, one slice, Baseline with CAVLC, and long-term references for the
//! repairs ([`super::slots`]).
//!
//! Everything that builds structures or reads results is plain Rust and
//! tested on any PC; what talks to the driver needs an NVIDIA card (this
//! code was written against the headers and checked against their layout,
//! not run on one: a driver that disagrees is a failed test picture and the
//! next encoder takes over).

#![allow(unsafe_code)] // NVIDIA's unions, and its runtime below
#![cfg_attr(not(windows), allow(dead_code))] // only the tests use it off Windows

use std::ffi::c_void;

use super::KEY_EVERY_FRAMES;
use super::native::{RATE, min_qp, vbv_bits};
use super::nvenc_sys as sys;
use super::slots::Step;

/// The API version this code speaks, the way the driver reports its own:
/// `(major << 4) | minor`.
const API_VERSION: u32 = (11 << 4) | 1;
/// Long-term reference slots asked for (see [`super::slots`]).
const LTR_FRAMES: u32 = 2;

/// Sets a bit field of `word`.
fn set_bits(word: &mut u32, (shift, width): (u32, u32), value: u32) {
    let mask = if width >= 32 { u32::MAX } else { (1 << width) - 1 };
    *word = (*word & !(mask << shift)) | ((value & mask) << shift);
}

/// Reads a bit field of `word`.
#[cfg(test)]
fn get_bits(word: u32, (shift, width): (u32, u32)) -> u32 {
    let mask = if width >= 32 { u32::MAX } else { (1 << width) - 1 };
    (word >> shift) & mask
}

/// A short name for an NVENC status, for the logs.
fn status_name(code: u32) -> &'static str {
    match code {
        sys::NV_ENC_SUCCESS => "NV_ENC_SUCCESS",
        sys::NV_ENC_ERR_NO_ENCODE_DEVICE => "NV_ENC_ERR_NO_ENCODE_DEVICE",
        sys::NV_ENC_ERR_UNSUPPORTED_DEVICE => "NV_ENC_ERR_UNSUPPORTED_DEVICE",
        sys::NV_ENC_ERR_INVALID_ENCODERDEVICE => "NV_ENC_ERR_INVALID_ENCODERDEVICE",
        sys::NV_ENC_ERR_INVALID_DEVICE => "NV_ENC_ERR_INVALID_DEVICE",
        sys::NV_ENC_ERR_DEVICE_NOT_EXIST => "NV_ENC_ERR_DEVICE_NOT_EXIST",
        sys::NV_ENC_ERR_INVALID_PTR => "NV_ENC_ERR_INVALID_PTR",
        sys::NV_ENC_ERR_INVALID_PARAM => "NV_ENC_ERR_INVALID_PARAM",
        sys::NV_ENC_ERR_INVALID_CALL => "NV_ENC_ERR_INVALID_CALL",
        sys::NV_ENC_ERR_OUT_OF_MEMORY => "NV_ENC_ERR_OUT_OF_MEMORY",
        sys::NV_ENC_ERR_ENCODER_NOT_INITIALIZED => "NV_ENC_ERR_ENCODER_NOT_INITIALIZED",
        sys::NV_ENC_ERR_UNSUPPORTED_PARAM => "NV_ENC_ERR_UNSUPPORTED_PARAM",
        sys::NV_ENC_ERR_LOCK_BUSY => "NV_ENC_ERR_LOCK_BUSY",
        sys::NV_ENC_ERR_NOT_ENOUGH_BUFFER => "NV_ENC_ERR_NOT_ENOUGH_BUFFER",
        sys::NV_ENC_ERR_INVALID_VERSION => "NV_ENC_ERR_INVALID_VERSION",
        sys::NV_ENC_ERR_MAP_FAILED => "NV_ENC_ERR_MAP_FAILED",
        sys::NV_ENC_ERR_NEED_MORE_INPUT => "NV_ENC_ERR_NEED_MORE_INPUT",
        sys::NV_ENC_ERR_ENCODER_BUSY => "NV_ENC_ERR_ENCODER_BUSY",
        sys::NV_ENC_ERR_GENERIC => "NV_ENC_ERR_GENERIC",
        sys::NV_ENC_ERR_RESOURCE_REGISTER_FAILED => "NV_ENC_ERR_RESOURCE_REGISTER_FAILED",
        sys::NV_ENC_ERR_RESOURCE_NOT_REGISTERED => "NV_ENC_ERR_RESOURCE_NOT_REGISTERED",
        sys::NV_ENC_ERR_RESOURCE_NOT_MAPPED => "NV_ENC_ERR_RESOURCE_NOT_MAPPED",
        _ => "an unknown NVENC status",
    }
}

/// What a status means for the user of the encoder, when it is not a bug
/// in this code but the PC: an old driver, no encoder on this card.
fn status_advice(code: u32) -> Option<&'static str> {
    match code {
        sys::NV_ENC_ERR_NO_ENCODE_DEVICE
        | sys::NV_ENC_ERR_UNSUPPORTED_DEVICE
        | sys::NV_ENC_ERR_DEVICE_NOT_EXIST => Some("this card has no NVENC encoder"),
        sys::NV_ENC_ERR_INVALID_VERSION => {
            Some("the NVIDIA driver is older than this program's NVENC (update the driver)")
        }
        sys::NV_ENC_ERR_OUT_OF_MEMORY | sys::NV_ENC_ERR_ENCODER_BUSY => {
            Some("the NVIDIA encoder is busy or short of memory (too many sessions?)")
        }
        _ => None,
    }
}

/// Fills in the settings of the stream on a preset's configuration:
/// `bps` bits per second, constant bit rate, a short video buffer, no
/// B-pictures, Baseline, and long-term references when `ltr`.
fn configure(config: &mut sys::NV_ENC_CONFIG, bps: u32, ltr: bool, small_buffer: bool) {
    config.profileGUID = sys::NV_ENC_H264_PROFILE_BASELINE_GUID;
    // The key pictures come when asked and, as a last resort, now and then.
    config.gopLength = KEY_EVERY_FRAMES;
    // One picture predicted from the one before: no B-pictures.
    config.frameIntervalP = 1;
    rate(config, bps, small_buffer);
    let rc = &mut config.rcParams;
    rc.rateControlMode = sys::NV_ENC_PARAMS_RC_CBR;
    rc.multiPass = sys::NV_ENC_MULTI_PASS_DISABLED;
    rc.lookaheadDepth = 0;
    set_bits(&mut rc.bits1, sys::NV_ENC_RC_PARAMS_enableLookahead, 0);
    set_bits(&mut rc.bits1, sys::NV_ENC_RC_PARAMS_zeroReorderDelay, 1);
    // A floor for the quantizer (see `native::MIN_QP`).
    if let Some(qp) = min_qp() {
        set_bits(&mut rc.bits1, sys::NV_ENC_RC_PARAMS_enableMinQP, 1);
        rc.minQP = sys::NV_ENC_QP {
            qpInterP: qp,
            qpInterB: qp,
            qpIntra: qp,
        };
    }
    // SAFETY: the codec configuration is a union; this one is H.264's.
    let h264 = unsafe { &mut config.encodeCodecConfig.h264Config };
    h264.level = sys::NV_ENC_LEVEL_AUTOSELECT;
    h264.idrPeriod = KEY_EVERY_FRAMES;
    h264.entropyCodingMode = sys::NV_ENC_H264_ENTROPY_CODING_MODE_CAVLC;
    h264.adaptiveTransformMode = sys::NV_ENC_H264_ADAPTIVE_TRANSFORM_DISABLE;
    // Mode 3: a fixed number of slices per picture, here one (mode 0 would
    // be "by macroblocks" with a count of none).
    h264.sliceMode = 3;
    h264.sliceModeData = 1;
    h264.chromaFormatIDC = 1;
    h264.disableDeblockingFilterIDC = 0;
    set_bits(&mut h264.bits1, sys::NV_ENC_CONFIG_H264_outputAUD, 0);
    set_bits(&mut h264.bits1, sys::NV_ENC_CONFIG_H264_disableSPSPPS, 0);
    // The sequence header with every key picture: a viewer that joins
    // later, or a repair that falls back to a key picture, needs it.
    set_bits(&mut h264.bits1, sys::NV_ENC_CONFIG_H264_repeatSPSPPS, 1);
    set_bits(
        &mut h264.bits1,
        sys::NV_ENC_CONFIG_H264_enableFillerDataInsertion,
        0,
    );
    set_bits(&mut h264.bits1, sys::NV_ENC_CONFIG_H264_enableIntraRefresh, 0);
    set_bits(&mut h264.bits1, sys::NV_ENC_CONFIG_H264_enableLTR, u32::from(ltr));
    if ltr {
        h264.ltrNumFrames = LTR_FRAMES;
        // "Per picture" mode: the host says which picture to mark.
        h264.ltrTrustMode = 0;
        // The marked pictures and the one in progress.
        h264.maxNumRefFrames = LTR_FRAMES + 1;
    } else {
        h264.ltrNumFrames = 0;
        h264.maxNumRefFrames = 1;
    }
}

/// The rate control's numbers for `bps` bits per second. The small video
/// buffer is only set where the encoder takes a custom one (`small_buffer`);
/// else the preset's stays.
fn rate(config: &mut sys::NV_ENC_CONFIG, bps: u32, small_buffer: bool) {
    let rc = &mut config.rcParams;
    rc.averageBitRate = bps;
    rc.maxBitRate = bps;
    if small_buffer {
        let buffer = vbv_bits(bps);
        rc.vbvBufferSize = buffer;
        rc.vbvInitialDelay = buffer;
    }
}

/// Whether the encoder's long-term reference slots (as it reports them)
/// are enough for this program's use.
fn ltr_fits(max_frames: u32) -> bool {
    max_frames >= LTR_FRAMES
}

/// The session's initialization for `size` pictures around `config`.
fn initialization(size: (u32, u32), config: *mut sys::NV_ENC_CONFIG) -> sys::NV_ENC_INITIALIZE_PARAMS {
    let mut init = sys::NV_ENC_INITIALIZE_PARAMS {
        version: sys::NV_ENC_INITIALIZE_PARAMS_VER,
        encodeGUID: sys::NV_ENC_CODEC_H264_GUID,
        presetGUID: sys::NV_ENC_PRESET_P3_GUID,
        encodeWidth: size.0,
        encodeHeight: size.1,
        darWidth: size.0,
        darHeight: size.1,
        frameRateNum: RATE,
        frameRateDen: 1,
        // Synchronous: the picture is there when the call returns.
        enableEncodeAsync: 0,
        // The encoder decides picture types (and obeys the key requests).
        enablePTD: 1,
        encodeConfig: config.cast::<c_void>(),
        maxEncodeWidth: size.0,
        maxEncodeHeight: size.1,
        tuningInfo: sys::NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY,
        bufferFormat: sys::NV_ENC_BUFFER_FORMAT_NV12,
        ..sys::NV_ENC_INITIALIZE_PARAMS::default()
    };
    set_bits(
        &mut init.bits1,
        sys::NV_ENC_INITIALIZE_PARAMS_enableOutputInVidmem,
        0,
    );
    init
}

/// What the picture does about the long-term references, in the encoder's
/// terms: (mark this picture, which slot, refer to the bitmap, the bitmap).
fn ltr_use(step: Step, ltr: bool) -> (bool, u32, bool, u32) {
    match (step, ltr) {
        (Step::Mark(slot), true) => (true, slot, false, 0),
        (Step::Refer(slot), true) => (false, 0, true, 1 << slot),
        _ => (false, 0, false, 0),
    }
}

/// The flags of a picture: a key picture is an IDR with its sequence header.
fn picture_flags(key: bool) -> u32 {
    if key {
        sys::NV_ENC_PIC_FLAG_FORCEIDR | sys::NV_ENC_PIC_FLAG_OUTPUT_SPSPPS
    } else {
        0
    }
}

/// Whether the picture type the encoder reports is a key picture.
fn is_key_type(kind: u32) -> bool {
    kind == sys::NV_ENC_PIC_TYPE_IDR
}

#[cfg(windows)]
pub(super) use session::Nvenc;

#[cfg(windows)]
mod session {
    #![allow(unsafe_code)] // NVIDIA's runtime

    use std::ffi::{CStr, c_char};
    use std::rc::Rc;

    use anyhow::{Context, Result, bail};
    use windows::core::Interface;

    use super::super::backend::{Kind, Vendor};
    use super::super::gpu::{self, Converter, Device};
    use super::super::native::{HardwareEncoder, load_system_library, output_len, picture_time};
    use super::super::{h264, nvenc_sys as sys};
    use super::{
        API_VERSION, c_void, configure, initialization, is_key_type, ltr_fits, ltr_use, picture_flags, rate,
        set_bits, status_advice, status_name,
    };
    use crate::share::encoder::slots::Step;
    use crate::share::video::VideoDecoder;

    type Status = u32;
    type OpenEx =
        unsafe extern "system" fn(*mut sys::NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS, *mut *mut c_void) -> Status;
    type PresetEx = unsafe extern "system" fn(
        *mut c_void,
        sys::Guid,
        sys::Guid,
        u32,
        *mut sys::NV_ENC_PRESET_CONFIG,
    ) -> Status;
    type Initialize = unsafe extern "system" fn(*mut c_void, *mut sys::NV_ENC_INITIALIZE_PARAMS) -> Status;
    type Reconfigure = unsafe extern "system" fn(*mut c_void, *mut sys::NV_ENC_RECONFIGURE_PARAMS) -> Status;
    type CreateBitstream =
        unsafe extern "system" fn(*mut c_void, *mut sys::NV_ENC_CREATE_BITSTREAM_BUFFER) -> Status;
    type Release = unsafe extern "system" fn(*mut c_void, *mut c_void) -> Status;
    type Register = unsafe extern "system" fn(*mut c_void, *mut sys::NV_ENC_REGISTER_RESOURCE) -> Status;
    type Map = unsafe extern "system" fn(*mut c_void, *mut sys::NV_ENC_MAP_INPUT_RESOURCE) -> Status;
    type Encode = unsafe extern "system" fn(*mut c_void, *mut sys::NV_ENC_PIC_PARAMS) -> Status;
    type Lock = unsafe extern "system" fn(*mut c_void, *mut sys::NV_ENC_LOCK_BITSTREAM) -> Status;
    type Destroy = unsafe extern "system" fn(*mut c_void) -> Status;
    type Caps =
        unsafe extern "system" fn(*mut c_void, sys::Guid, *mut sys::NV_ENC_CAPS_PARAM, *mut i32) -> Status;
    type LastError = unsafe extern "system" fn(*mut c_void) -> *const c_char;

    /// The driver's functions, taken from its table.
    struct Api {
        open: OpenEx,
        preset: PresetEx,
        initialize: Initialize,
        reconfigure: Reconfigure,
        create_bitstream: CreateBitstream,
        destroy_bitstream: Release,
        register: Register,
        unregister: Release,
        map: Map,
        unmap: Release,
        encode: Encode,
        lock: Lock,
        unlock: Release,
        destroy: Destroy,
        last_error: Option<LastError>,
        caps: Option<Caps>,
    }

    fn api() -> Result<&'static Api> {
        static API: std::sync::OnceLock<Result<Api, String>> = std::sync::OnceLock::new();
        API.get_or_init(|| load().map_err(|error| format!("{error:#}")))
            .as_ref()
            .map_err(|error| anyhow::anyhow!("{error}"))
    }

    fn load() -> Result<Api> {
        // SAFETY: loading the driver's own runtime from the system folder.
        let library = load_system_library("nvEncodeAPI64.dll")
            .context("no NVIDIA runtime (nvEncodeAPI64.dll): this is not a GeForce with its driver")?;
        // The runtime must stay loaded for good.
        let library: &'static libloading::Library = Box::leak(Box::new(library));
        // SAFETY: the signatures are NVIDIA's `NvEncodeAPIGetMaxSupportedVersion`
        // and `NvEncodeAPICreateInstance`.
        unsafe {
            let supported: libloading::Symbol<'static, unsafe extern "system" fn(*mut u32) -> Status> =
                library
                    .get(b"NvEncodeAPIGetMaxSupportedVersion\0")
                    .context("the NVIDIA runtime has no NvEncodeAPIGetMaxSupportedVersion")?;
            let create: libloading::Symbol<
                'static,
                unsafe extern "system" fn(*mut sys::NV_ENCODE_API_FUNCTION_LIST) -> Status,
            > = library
                .get(b"NvEncodeAPICreateInstance\0")
                .context("the NVIDIA runtime has no NvEncodeAPICreateInstance")?;
            let mut version = 0u32;
            check(supported(&raw mut version), "NvEncodeAPIGetMaxSupportedVersion")?;
            if version < API_VERSION {
                bail!(
                    "the NVIDIA driver is too old: it speaks NVENC {}.{}, this needs {}.{}",
                    version >> 4,
                    version & 15,
                    API_VERSION >> 4,
                    API_VERSION & 15
                );
            }
            let mut list = sys::NV_ENCODE_API_FUNCTION_LIST {
                version: sys::NV_ENCODE_API_FUNCTION_LIST_VER,
                ..sys::NV_ENCODE_API_FUNCTION_LIST::default()
            };
            check(create(&raw mut list), "NvEncodeAPICreateInstance")?;
            let entry = |pointer: *const c_void, name: &str| -> Result<*const c_void> {
                if pointer.is_null() {
                    bail!("the NVIDIA runtime lacks {name}");
                }
                Ok(pointer)
            };
            Ok(Api {
                open: std::mem::transmute::<*const c_void, OpenEx>(entry(
                    list.nvEncOpenEncodeSessionEx,
                    "nvEncOpenEncodeSessionEx",
                )?),
                preset: std::mem::transmute::<*const c_void, PresetEx>(entry(
                    list.nvEncGetEncodePresetConfigEx,
                    "nvEncGetEncodePresetConfigEx",
                )?),
                initialize: std::mem::transmute::<*const c_void, Initialize>(entry(
                    list.nvEncInitializeEncoder,
                    "nvEncInitializeEncoder",
                )?),
                reconfigure: std::mem::transmute::<*const c_void, Reconfigure>(entry(
                    list.nvEncReconfigureEncoder,
                    "nvEncReconfigureEncoder",
                )?),
                create_bitstream: std::mem::transmute::<*const c_void, CreateBitstream>(entry(
                    list.nvEncCreateBitstreamBuffer,
                    "nvEncCreateBitstreamBuffer",
                )?),
                destroy_bitstream: std::mem::transmute::<*const c_void, Release>(entry(
                    list.nvEncDestroyBitstreamBuffer,
                    "nvEncDestroyBitstreamBuffer",
                )?),
                register: std::mem::transmute::<*const c_void, Register>(entry(
                    list.nvEncRegisterResource,
                    "nvEncRegisterResource",
                )?),
                unregister: std::mem::transmute::<*const c_void, Release>(entry(
                    list.nvEncUnregisterResource,
                    "nvEncUnregisterResource",
                )?),
                map: std::mem::transmute::<*const c_void, Map>(entry(
                    list.nvEncMapInputResource,
                    "nvEncMapInputResource",
                )?),
                unmap: std::mem::transmute::<*const c_void, Release>(entry(
                    list.nvEncUnmapInputResource,
                    "nvEncUnmapInputResource",
                )?),
                encode: std::mem::transmute::<*const c_void, Encode>(entry(
                    list.nvEncEncodePicture,
                    "nvEncEncodePicture",
                )?),
                lock: std::mem::transmute::<*const c_void, Lock>(entry(
                    list.nvEncLockBitstream,
                    "nvEncLockBitstream",
                )?),
                unlock: std::mem::transmute::<*const c_void, Release>(entry(
                    list.nvEncUnlockBitstream,
                    "nvEncUnlockBitstream",
                )?),
                destroy: std::mem::transmute::<*const c_void, Destroy>(entry(
                    list.nvEncDestroyEncoder,
                    "nvEncDestroyEncoder",
                )?),
                last_error: (!list.nvEncGetLastErrorString.is_null())
                    .then(|| std::mem::transmute::<*const c_void, LastError>(list.nvEncGetLastErrorString)),
                caps: (!list.nvEncGetEncodeCaps.is_null())
                    .then(|| std::mem::transmute::<*const c_void, Caps>(list.nvEncGetEncodeCaps)),
            })
        }
    }

    fn failed(code: Status, what: &str) -> anyhow::Error {
        match status_advice(code) {
            Some(advice) => anyhow::anyhow!("{what}: {} ({code}): {advice}", status_name(code)),
            None => anyhow::anyhow!("{what}: {} ({code})", status_name(code)),
        }
    }

    fn check(code: Status, what: &str) -> Result<()> {
        if code == sys::NV_ENC_SUCCESS {
            Ok(())
        } else {
            Err(failed(code, what))
        }
    }

    /// The pieces that go to the background when the encoder is dropped.
    struct Session {
        api: &'static Api,
        encoder: *mut c_void,
        registered: Vec<*mut c_void>,
        bitstream: *mut c_void,
        converter: Converter,
    }

    impl Drop for Session {
        /// Lets go of everything the driver holds, in the order it wants
        /// (the registered textures and the stream buffer, then the session,
        /// whose count `GeForce` cards limit): also on every way out of a
        /// failed setup.
        fn drop(&mut self) {
            // SAFETY: a live session, closed once.
            unsafe {
                for registered in self.registered.drain(..) {
                    let _ = (self.api.unregister)(self.encoder, registered);
                }
                if !self.bitstream.is_null() {
                    let _ = (self.api.destroy_bitstream)(self.encoder, self.bitstream);
                    self.bitstream = std::ptr::null_mut();
                }
                if !self.encoder.is_null() {
                    let _ = (self.api.destroy)(self.encoder);
                    self.encoder = std::ptr::null_mut();
                }
            }
        }
    }

    impl Session {
        /// What the encoder says of one capability (0 when it cannot say).
        fn cap(&self, what: u32) -> i32 {
            let Some(caps) = self.api.caps else { return 0 };
            let mut query = sys::NV_ENC_CAPS_PARAM {
                version: sys::NV_ENC_CAPS_PARAM_VER,
                capsToQuery: what,
                ..sys::NV_ENC_CAPS_PARAM::default()
            };
            let mut value = 0i32;
            // SAFETY: a live session; the parameters and the out-pointer outlive the call.
            let status = unsafe {
                caps(
                    self.encoder,
                    sys::NV_ENC_CODEC_H264_GUID,
                    &raw mut query,
                    &raw mut value,
                )
            };
            if status == sys::NV_ENC_SUCCESS { value } else { 0 }
        }
    }

    /// NVIDIA's encoder at one picture size.
    pub(in crate::share::encoder) struct Nvenc {
        session: Option<Session>,
        name: String,
        size: (u32, u32),
        /// What the session was started with (the bitrate changes in it).
        init: Box<sys::NV_ENC_INITIALIZE_PARAMS>,
        config: Box<sys::NV_ENC_CONFIG>,
        /// Pictures sent in (the time stamp of the next one).
        pictures: u64,
        /// The next picture must be a key picture (after the test pictures).
        key_next: bool,
        ltr: bool,
        /// The small video buffer is in use (the encoder takes a custom one).
        small_buffer: bool,
    }

    impl std::fmt::Debug for Nvenc {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Nvenc")
                .field("name", &self.name)
                .field("size", &self.size)
                .finish_non_exhaustive()
        }
    }

    impl Nvenc {
        /// An encoder for `size` (even) pictures at `bps` bits per second on
        /// the first `GeForce`, if it passes the test pictures.
        pub(in crate::share::encoder) fn new(size: (u32, u32), bps: u32) -> Result<Self> {
            let card = gpu::card_of(Vendor::Nvidia).context("no GeForce graphics card")?;
            let mut encoder = match Self::open(card.clone(), size, bps, true).and_then(Self::tested) {
                Ok(encoder) => encoder,
                // A driver that dislikes the long-term references (or
                // anything about them) still has an encoder without.
                Err(error) => {
                    tracing::info!("NVENC with long-term references failed ({error:#}): trying without");
                    Self::open(card.clone(), size, bps, false).and_then(Self::tested)?
                }
            };
            if encoder.ltr && !super::super::selftest::repairs_or_say(&mut encoder) {
                encoder = Self::open(card, size, bps, false)?.tested()?;
            }
            encoder.key_next = true;
            Ok(encoder)
        }

        fn open(card: gpu::Card, size: (u32, u32), bps: u32, want_ltr: bool) -> Result<Self> {
            let api = api()?;
            let name = format!("NVIDIA NVENC ({})", card.name);
            let device = Rc::new(Device::open(card)?);
            let converter = Converter::new(device.clone(), size)?;
            let mut open = sys::NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS {
                version: sys::NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER,
                deviceType: sys::NV_ENC_DEVICE_TYPE_DIRECTX,
                device: device.device.as_raw(),
                apiVersion: sys::NVENCAPI_VERSION,
                ..sys::NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS::default()
            };
            let mut encoder = std::ptr::null_mut();
            // SAFETY: the parameters and the out-pointer outlive the call.
            check(
                unsafe { (api.open)(&raw mut open, &raw mut encoder) },
                "cannot open the NVENC session",
            )?;
            // From here on the session is released if anything fails.
            let mut session = Session {
                api,
                encoder,
                registered: Vec::new(),
                bitstream: std::ptr::null_mut(),
                converter,
            };
            let max_ltr = u32::try_from(session.cap(sys::NV_ENC_CAPS_NUM_MAX_LTR_FRAMES)).unwrap_or(0);
            let small_buffer = session.cap(sys::NV_ENC_CAPS_SUPPORT_CUSTOM_VBV_BUF_SIZE) > 0;
            let ltr = want_ltr
                && std::env::var_os("OVERLAN_PLAY_HW_LTR").is_none_or(|v| v != "0")
                && ltr_fits(max_ltr);
            tracing::debug!(max_ltr, small_buffer, ltr, "NVENC capabilities");
            let mut preset = sys::NV_ENC_PRESET_CONFIG {
                version: sys::NV_ENC_PRESET_CONFIG_VER,
                presetCfg: sys::NV_ENC_CONFIG {
                    version: sys::NV_ENC_CONFIG_VER,
                    ..sys::NV_ENC_CONFIG::default()
                },
                ..sys::NV_ENC_PRESET_CONFIG::default()
            };
            // SAFETY: a live session; the configuration outlives the call.
            check(
                unsafe {
                    (api.preset)(
                        encoder,
                        sys::NV_ENC_CODEC_H264_GUID,
                        sys::NV_ENC_PRESET_P3_GUID,
                        sys::NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY,
                        &raw mut preset,
                    )
                },
                "NVENC has no ultra low latency preset",
            )?;
            let mut config = Box::new(preset.presetCfg);
            config.version = sys::NV_ENC_CONFIG_VER;
            configure(&mut config, bps, ltr, small_buffer);
            let mut init = Box::new(initialization(size, &raw mut *config));
            // SAFETY: a live session; the parameters and configuration live
            // in boxes the encoder struct keeps.
            check(
                unsafe { (api.initialize)(encoder, &raw mut *init) },
                "cannot start the NVENC encoder",
            )?;
            // The encoder's textures are registered once.
            let textures: Vec<_> = session.converter.targets().cloned().collect();
            for texture in &textures {
                let mut register = sys::NV_ENC_REGISTER_RESOURCE {
                    version: sys::NV_ENC_REGISTER_RESOURCE_VER,
                    resourceType: sys::NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX,
                    width: size.0,
                    height: size.1,
                    pitch: 0,
                    resourceToRegister: texture.as_raw(),
                    bufferFormat: sys::NV_ENC_BUFFER_FORMAT_NV12,
                    bufferUsage: sys::NV_ENC_INPUT_IMAGE,
                    ..sys::NV_ENC_REGISTER_RESOURCE::default()
                };
                // SAFETY: a live session and texture.
                check(
                    unsafe { (api.register)(encoder, &raw mut register) },
                    "NVENC cannot take the NV12 texture",
                )?;
                session.registered.push(register.registeredResource);
            }
            let mut buffer = sys::NV_ENC_CREATE_BITSTREAM_BUFFER {
                version: sys::NV_ENC_CREATE_BITSTREAM_BUFFER_VER,
                ..sys::NV_ENC_CREATE_BITSTREAM_BUFFER::default()
            };
            // SAFETY: a live session.
            check(
                unsafe { (api.create_bitstream)(encoder, &raw mut buffer) },
                "NVENC has no room for the stream",
            )?;
            session.bitstream = buffer.bitstreamBuffer;
            tracing::debug!(encoder = %name, ltr, "NVIDIA encoder set up");
            Ok(Self {
                session: Some(session),
                name,
                size,
                init,
                config,
                pictures: 0,
                key_next: false,
                ltr,
                small_buffer,
            })
        }

        /// Encodes two test pictures and checks the stream: one picture out
        /// for each in, Baseline, and `OpenH264` decodes it.
        fn tested(mut self) -> Result<Self> {
            let (width, height) = self.size;
            let mut decoder = VideoDecoder::new()?;
            let mut shown = crate::libretro::host::Frame::default();
            for (n, shade) in [0x0040_6080_u32, 0x0048_6878].into_iter().enumerate() {
                let pixels = vec![shade; (width * height) as usize];
                let (stream, key) = self.encode_with(&pixels, n == 0, Step::Nothing)?;
                if n == 0 {
                    if !key {
                        bail!("the first picture is no key picture");
                    }
                    match h264::profile(&stream) {
                        Some(h264::BASELINE) => {}
                        profile => bail!("the stream is not Baseline (profile {profile:?})"),
                    }
                }
                if !decoder.decode(&stream, &mut shown)? || (shown.width, shown.height) != self.size {
                    bail!("OpenH264 cannot show test picture {n}");
                }
            }
            Ok(self)
        }

        fn last_error(&self) -> String {
            let Some(session) = &self.session else {
                return String::new();
            };
            let Some(last) = session.api.last_error else {
                return String::new();
            };
            // SAFETY: a live session; the text is NVIDIA's, kept by the session.
            unsafe {
                let text = last(session.encoder);
                if text.is_null() {
                    String::new()
                } else {
                    format!(" ({})", CStr::from_ptr(text).to_string_lossy())
                }
            }
        }
    }

    impl HardwareEncoder for Nvenc {
        fn kind(&self) -> Kind {
            Kind::Nvenc
        }

        fn name(&self) -> &str {
            &self.name
        }

        fn size(&self) -> (u32, u32) {
            self.size
        }

        fn has_ltr(&self) -> bool {
            self.ltr
        }

        fn set_bitrate(&mut self, bps: u32) -> bool {
            let Some(session) = &self.session else {
                return false;
            };
            rate(&mut self.config, bps, self.small_buffer);
            let mut again = sys::NV_ENC_RECONFIGURE_PARAMS {
                version: sys::NV_ENC_RECONFIGURE_PARAMS_VER,
                reInitEncodeParams: *self.init,
                ..sys::NV_ENC_RECONFIGURE_PARAMS::default()
            };
            // Neither a restart nor a key picture: only the rate changes.
            set_bits(&mut again.bits1, sys::NV_ENC_RECONFIGURE_PARAMS_resetEncoder, 0);
            set_bits(&mut again.bits1, sys::NV_ENC_RECONFIGURE_PARAMS_forceIDR, 0);
            // SAFETY: a live session; the copy of the initialization points
            // at the configuration this struct keeps.
            let status = unsafe { (session.api.reconfigure)(session.encoder, &raw mut again) };
            match check(status, "NVENC refuses the bitrate") {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!("{error:#}");
                    false
                }
            }
        }

        fn encode_with(&mut self, pixels: &[u32], key: bool, step: Step) -> Result<(Vec<u8>, bool)> {
            let key = key || std::mem::take(&mut self.key_next);
            let size = self.size;
            let number = self.pictures;
            let (mark, mark_slot, refer, refer_slots) = ltr_use(step, self.ltr);
            let session = self.session.as_mut().context("the encoder is closed")?;
            let api = session.api;
            let (texture, turn) = session.converter.convert(pixels)?;
            let _ = texture;
            let registered = session.registered[turn];
            let mut map = sys::NV_ENC_MAP_INPUT_RESOURCE {
                version: sys::NV_ENC_MAP_INPUT_RESOURCE_VER,
                registeredResource: registered,
                ..sys::NV_ENC_MAP_INPUT_RESOURCE::default()
            };
            // SAFETY: a live session and a texture it registered.
            check(
                unsafe { (api.map)(session.encoder, &raw mut map) },
                "NVENC cannot use the picture",
            )?;
            let mapped = map.mappedResource;
            let mut picture = sys::NV_ENC_PIC_PARAMS {
                version: sys::NV_ENC_PIC_PARAMS_VER,
                inputWidth: size.0,
                inputHeight: size.1,
                inputPitch: size.0,
                encodePicFlags: picture_flags(key),
                frameIdx: u32::try_from(number).unwrap_or(u32::MAX),
                inputTimeStamp: u64::try_from(picture_time(number)).unwrap_or(0),
                inputDuration: u64::try_from(picture_time(1)).unwrap_or(0),
                inputBuffer: mapped,
                outputBitstream: session.bitstream,
                bufferFmt: map.mappedBufferFmt,
                pictureStruct: sys::NV_ENC_PIC_STRUCT_FRAME,
                ..sys::NV_ENC_PIC_PARAMS::default()
            };
            // SAFETY: the codec parameters are a union; this one is H.264's.
            unsafe {
                let h264 = &mut picture.codecPicParams.h264PicParams;
                set_bits(
                    &mut h264.bits1,
                    sys::NV_ENC_PIC_PARAMS_H264_ltrMarkFrame,
                    u32::from(mark),
                );
                set_bits(
                    &mut h264.bits1,
                    sys::NV_ENC_PIC_PARAMS_H264_ltrUseFrames,
                    u32::from(refer),
                );
                h264.ltrMarkFrameIdx = mark_slot;
                h264.ltrUseFrameBitmap = refer_slots;
            }
            let (encoder, bitstream) = (session.encoder, session.bitstream);
            // SAFETY: a live session; the parameters live through the call.
            let status = unsafe { (api.encode)(encoder, &raw mut picture) };
            self.pictures += 1;
            // The input stays mapped until the picture is read out (as in
            // NVIDIA's samples), and is let go on every way out.
            let unmap = || {
                // SAFETY: the resource was mapped above.
                unsafe { (api.unmap)(encoder, mapped) };
            };
            if status != sys::NV_ENC_SUCCESS {
                unmap();
                let detail = self.last_error();
                bail!("{}{detail}", failed(status, "NVENC refuses the picture"));
            }
            let mut lock = sys::NV_ENC_LOCK_BITSTREAM {
                version: sys::NV_ENC_LOCK_BITSTREAM_VER,
                outputBitstream: bitstream,
                ..sys::NV_ENC_LOCK_BITSTREAM::default()
            };
            // SAFETY: a live session and its stream buffer; the driver keeps
            // the bytes until the unlock.
            let locked = unsafe { (api.lock)(encoder, &raw mut lock) };
            if let Err(error) = check(locked, "cannot take the encoded picture") {
                unmap();
                return Err(error);
            }
            let bytes = output_len(
                lock.bitstreamBufferPtr.is_null(),
                u64::from(lock.bitstreamSizeInBytes),
                None,
            )
            .map(|length| {
                // SAFETY: the buffer holds `bitstreamSizeInBytes` bytes while
                // locked, and the pointer and size were checked.
                unsafe { std::slice::from_raw_parts(lock.bitstreamBufferPtr.cast::<u8>(), length) }.to_vec()
            });
            let kind = lock.pictureType;
            // SAFETY: locked above.
            unsafe { (api.unlock)(encoder, bitstream) };
            unmap();
            let Some(bytes) = bytes else {
                bail!("the encoder gave no usable bitstream");
            };
            let stream = h264::without_filler(bytes);
            let is_key = h264::is_key(&stream) || is_key_type(kind);
            if key && !is_key {
                bail!("the encoder ignores key picture requests");
            }
            if is_key && !h264::kinds(&stream).any(|kind| kind == h264::SPS) {
                bail!("a key picture comes without its sequence header");
            }
            let stream = if is_key {
                h264::allow_frame_num_gaps(stream)
            } else {
                stream
            };
            Ok((stream, is_key))
        }
    }

    impl Drop for Nvenc {
        fn drop(&mut self) {
            if let Some(session) = self.session.take() {
                let boxes = (std::mem::take(&mut self.init), std::mem::take(&mut self.config));
                // The session's own drop does the closing, off the game's thread.
                super::super::native::deferred((session, boxes), |(session, _boxes)| drop(session));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configured(bps: u32, ltr: bool) -> sys::NV_ENC_CONFIG {
        let mut config = sys::NV_ENC_CONFIG::default();
        configure(&mut config, bps, ltr, true);
        config
    }

    #[test]
    fn the_stream_is_constant_rate_without_b_pictures() {
        let config = configured(2_500_000, true);
        assert_eq!(config.rcParams.rateControlMode, sys::NV_ENC_PARAMS_RC_CBR);
        assert_eq!(config.rcParams.averageBitRate, 2_500_000);
        assert_eq!(config.rcParams.maxBitRate, 2_500_000);
        // A picture or two of video buffer, full at the start.
        let buffer = config.rcParams.vbvBufferSize;
        assert!((55_000..70_000).contains(&buffer), "{buffer}");
        assert_eq!(config.rcParams.vbvInitialDelay, buffer);
        // Each picture predicted from the one before; nothing held back.
        assert_eq!(config.frameIntervalP, 1);
        assert_eq!(config.rcParams.lookaheadDepth, 0);
        assert_eq!(
            get_bits(config.rcParams.bits1, sys::NV_ENC_RC_PARAMS_enableLookahead),
            0
        );
        assert_eq!(
            get_bits(config.rcParams.bits1, sys::NV_ENC_RC_PARAMS_zeroReorderDelay),
            1
        );
        assert_eq!(config.rcParams.multiPass, sys::NV_ENC_MULTI_PASS_DISABLED);
        // A floor for the quantizer, so easy pictures are not sent fatter than needed.
        assert_eq!(
            get_bits(config.rcParams.bits1, sys::NV_ENC_RC_PARAMS_enableMinQP),
            1
        );
        assert_eq!(config.rcParams.minQP.qpIntra, 20);
        assert_eq!(config.profileGUID, sys::NV_ENC_H264_PROFILE_BASELINE_GUID);
        assert_eq!(config.gopLength, KEY_EVERY_FRAMES);
    }

    #[test]
    fn the_h264_settings_are_baseline_with_headers_on_key_pictures() {
        let config = configured(2_500_000, true);
        // SAFETY: the H.264 member of the union was the one set.
        let h264 = unsafe { config.encodeCodecConfig.h264Config };
        assert_eq!(h264.entropyCodingMode, sys::NV_ENC_H264_ENTROPY_CODING_MODE_CAVLC);
        assert_eq!(h264.idrPeriod, KEY_EVERY_FRAMES);
        assert_eq!(get_bits(h264.bits1, sys::NV_ENC_CONFIG_H264_repeatSPSPPS), 1);
        assert_eq!(get_bits(h264.bits1, sys::NV_ENC_CONFIG_H264_outputAUD), 0);
        assert_eq!(
            get_bits(h264.bits1, sys::NV_ENC_CONFIG_H264_enableIntraRefresh),
            0
        );
        assert_eq!(h264.sliceMode, 3, "a fixed number of slices");
        assert_eq!(h264.sliceModeData, 1, "one slice a picture");
        assert_eq!(h264.chromaFormatIDC, 1);
    }

    #[test]
    fn long_term_references_come_and_go_with_the_flag() {
        let on = configured(1_000_000, true);
        // SAFETY: the H.264 member of the union was the one set.
        let h264 = unsafe { on.encodeCodecConfig.h264Config };
        assert_eq!(get_bits(h264.bits1, sys::NV_ENC_CONFIG_H264_enableLTR), 1);
        assert_eq!(h264.ltrNumFrames, LTR_FRAMES);
        assert_eq!(h264.ltrTrustMode, 0);
        // Room for the marked pictures and the one before.
        assert!(h264.maxNumRefFrames > LTR_FRAMES);

        let off = configured(1_000_000, false);
        // SAFETY: as above.
        let h264 = unsafe { off.encodeCodecConfig.h264Config };
        assert_eq!(get_bits(h264.bits1, sys::NV_ENC_CONFIG_H264_enableLTR), 0);
        assert_eq!(h264.ltrNumFrames, 0);
    }

    #[test]
    fn the_rate_changes_without_touching_the_rest() {
        let mut config = configured(2_500_000, true);
        rate(&mut config, 800_000, true);
        assert_eq!(config.rcParams.averageBitRate, 800_000);
        assert_eq!(config.rcParams.maxBitRate, 800_000);
        assert_eq!(config.rcParams.rateControlMode, sys::NV_ENC_PARAMS_RC_CBR);
        assert!(config.rcParams.vbvBufferSize < 30_000);
    }

    #[test]
    fn long_term_references_need_enough_slots_and_the_buffer_a_capable_encoder() {
        assert!(!ltr_fits(0));
        assert!(!ltr_fits(1));
        assert!(ltr_fits(2));
        assert!(ltr_fits(4));
        // Without custom buffer support the preset's buffer stays.
        let mut config = sys::NV_ENC_CONFIG::default();
        config.rcParams.vbvBufferSize = 123;
        rate(&mut config, 2_500_000, false);
        assert_eq!(config.rcParams.vbvBufferSize, 123);
        assert_eq!(config.rcParams.averageBitRate, 2_500_000);
    }

    #[test]
    fn the_session_starts_for_the_picture_size() {
        let mut config = configured(2_500_000, false);
        let init = initialization((640, 480), &raw mut config);
        assert_eq!((init.encodeWidth, init.encodeHeight), (640, 480));
        assert_eq!((init.frameRateNum, init.frameRateDen), (RATE, 1));
        assert_eq!(init.enableEncodeAsync, 0);
        assert_eq!(init.enablePTD, 1);
        assert_eq!(init.tuningInfo, sys::NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY);
        assert_eq!(init.encodeGUID, sys::NV_ENC_CODEC_H264_GUID);
        assert_eq!(init.presetGUID, sys::NV_ENC_PRESET_P3_GUID);
        assert_eq!(init.bufferFormat, sys::NV_ENC_BUFFER_FORMAT_NV12);
        assert_eq!(init.encodeConfig, (&raw mut config).cast::<c_void>());
        assert_eq!(init.version, sys::NV_ENC_INITIALIZE_PARAMS_VER);
    }

    #[test]
    fn pictures_mark_and_refer_in_the_encoders_terms() {
        assert_eq!(ltr_use(Step::Mark(1), true), (true, 1, false, 0));
        assert_eq!(ltr_use(Step::Refer(1), true), (false, 0, true, 0b10));
        assert_eq!(ltr_use(Step::Refer(0), true), (false, 0, true, 0b01));
        assert_eq!(ltr_use(Step::Nothing, true), (false, 0, false, 0));
        // Without long-term references the steps do nothing.
        assert_eq!(ltr_use(Step::Mark(0), false), (false, 0, false, 0));
        assert_eq!(ltr_use(Step::Refer(0), false), (false, 0, false, 0));
    }

    #[test]
    fn key_pictures_are_idr_with_their_headers() {
        assert_eq!(picture_flags(false), 0);
        let flags = picture_flags(true);
        assert_ne!(flags & sys::NV_ENC_PIC_FLAG_FORCEIDR, 0);
        assert_ne!(flags & sys::NV_ENC_PIC_FLAG_OUTPUT_SPSPPS, 0);
        assert!(is_key_type(sys::NV_ENC_PIC_TYPE_IDR));
        assert!(!is_key_type(sys::NV_ENC_PIC_TYPE_P));
    }

    #[test]
    fn statuses_have_names_and_advice() {
        assert_eq!(status_name(0), "NV_ENC_SUCCESS");
        assert_eq!(
            status_name(sys::NV_ENC_ERR_INVALID_VERSION),
            "NV_ENC_ERR_INVALID_VERSION"
        );
        assert_eq!(status_name(9999), "an unknown NVENC status");
        assert!(status_advice(sys::NV_ENC_ERR_INVALID_VERSION).is_some_and(|text| text.contains("driver")));
        assert!(status_advice(sys::NV_ENC_ERR_NO_ENCODE_DEVICE).is_some());
        assert_eq!(status_advice(sys::NV_ENC_ERR_INVALID_PARAM), None);
    }

    #[test]
    fn bit_fields_are_set_without_touching_their_neighbours() {
        let mut word = 0u32;
        set_bits(&mut word, (3, 1), 1);
        set_bits(&mut word, (12, 4), 0b1010);
        assert_eq!(word, (1 << 3) | (0b1010 << 12));
        set_bits(&mut word, (3, 1), 0);
        assert_eq!(word, 0b1010 << 12);
        // A value wider than the field is cut to it.
        set_bits(&mut word, (0, 2), 0b111);
        assert_eq!(get_bits(word, (0, 2)), 0b11);
        assert_eq!(get_bits(word, (12, 4)), 0b1010);
    }

    #[test]
    fn the_api_version_is_the_headers() {
        assert_eq!(sys::NVENCAPI_VERSION, 0x0100_000b);
        assert_eq!(API_VERSION, 0xB1);
    }
}
