//! Intel's own encoder (oneVPL / Media SDK, Quick Sync), through the
//! runtime the Intel graphics driver installs. The dispatcher (`libvpl.dll`)
//! is used if the PC has it, else the driver's own `libmfxhw64.dll`; nothing
//! of Intel's is shipped or linked, and no GPU memory is shared with it:
//! the picture is converted to NV12 on the CPU ([`super::yuv`], the same
//! conversion the CPU encoder uses) and handed over in system memory, which
//! the runtime uploads itself. On Intel's integrated graphics that is the
//! same memory, so it costs a copy and no more.
//!
//! The settings are the ones Intel documents for game streaming: one
//! asynchronous operation at a time (`AsyncDepth` 1), the fastest target
//! usage, a constant bit rate with a video buffer of a picture or two, no
//! B-pictures, one slice and Baseline; the fixed-function "low power"
//! encoder when the hardware has it. Long-term references are left alone
//! (this encoder reports none, so repairs are key pictures).
//!
//! The structures are Intel's C ones. They are filled in as bytes at the
//! offsets the C compiler reported for the 2.x headers (the `layout`
//! module), so nothing here depends on a Rust guess of a C layout, and the
//! tests check what the builders write. Written against the headers and
//! never run on Intel hardware: any refusal is a failed test picture and the
//! next encoder takes over.

#![allow(unsafe_code)] // Intel's runtime, in `session`
#![allow(clippy::wildcard_imports)] // the layout table is used by name everywhere
#![cfg_attr(not(windows), allow(dead_code))] // only the tests use it off Windows

use super::KEY_EVERY_FRAMES;
use super::native::{RATE, vbv_bits};

/// Offsets and sizes in Intel's structures, as `offsetof` and `sizeof`
/// answered for the oneVPL 2.x headers (64 bits, packed as Intel packs).
#[allow(dead_code, non_upper_case_globals, clippy::unreadable_literal)] // the table is whole; not every entry is used
mod layout {
    pub(super) const SIZE_mfxVideoParam: usize = 208;
    pub(super) const SIZE_mfxInfoMFX: usize = 136;
    pub(super) const SIZE_mfxFrameInfo: usize = 68;
    pub(super) const SIZE_mfxFrameData: usize = 96;
    pub(super) const SIZE_mfxFrameSurface1: usize = 184;
    pub(super) const SIZE_mfxBitstream: usize = 72;
    pub(super) const SIZE_mfxEncodeCtrl: usize = 56;
    pub(super) const SIZE_mfxExtBuffer: usize = 8;
    pub(super) const SIZE_mfxExtCodingOption: usize = 64;
    pub(super) const SIZE_mfxExtCodingOption2: usize = 68;
    pub(super) const SIZE_mfxExtCodingOption3: usize = 512;
    pub(super) const VP_ASYNC_DEPTH: usize = 14;
    pub(super) const VP_MFX: usize = 16;
    pub(super) const VP_IO_PATTERN: usize = 186;
    pub(super) const VP_EXT_PARAM: usize = 192;
    pub(super) const VP_NUM_EXT_PARAM: usize = 200;
    pub(super) const MFX_LOW_POWER: usize = 28;
    pub(super) const MFX_BRC_MULTIPLIER: usize = 30;
    pub(super) const MFX_FRAME_INFO: usize = 32;
    pub(super) const MFX_CODEC_ID: usize = 100;
    pub(super) const MFX_CODEC_PROFILE: usize = 104;
    pub(super) const MFX_CODEC_LEVEL: usize = 106;
    pub(super) const MFX_NUM_THREAD: usize = 108;
    pub(super) const MFX_TARGET_USAGE: usize = 110;
    pub(super) const MFX_GOP_PIC_SIZE: usize = 112;
    pub(super) const MFX_GOP_REF_DIST: usize = 114;
    pub(super) const MFX_GOP_OPT_FLAG: usize = 116;
    pub(super) const MFX_IDR_INTERVAL: usize = 118;
    pub(super) const MFX_RATE_CONTROL: usize = 120;
    pub(super) const MFX_INITIAL_DELAY: usize = 122;
    pub(super) const MFX_BUFFER_SIZE: usize = 124;
    pub(super) const MFX_TARGET_KBPS: usize = 126;
    pub(super) const MFX_MAX_KBPS: usize = 128;
    pub(super) const MFX_NUM_SLICE: usize = 130;
    pub(super) const MFX_NUM_REF_FRAME: usize = 132;
    pub(super) const MFX_ENCODED_ORDER: usize = 134;
    pub(super) const FI_FOURCC: usize = 32;
    pub(super) const FI_WIDTH: usize = 36;
    pub(super) const FI_HEIGHT: usize = 38;
    pub(super) const FI_CROP_X: usize = 40;
    pub(super) const FI_CROP_Y: usize = 42;
    pub(super) const FI_CROP_W: usize = 44;
    pub(super) const FI_CROP_H: usize = 46;
    pub(super) const FI_RATE_N: usize = 48;
    pub(super) const FI_RATE_D: usize = 52;
    pub(super) const FI_ASPECT_W: usize = 58;
    pub(super) const FI_ASPECT_H: usize = 60;
    pub(super) const FI_PIC_STRUCT: usize = 62;
    pub(super) const FI_CHROMA: usize = 64;
    pub(super) const FI_BIT_DEPTH_LUMA: usize = 18;
    pub(super) const FI_BIT_DEPTH_CHROMA: usize = 20;
    pub(super) const FD_PITCH_LOW: usize = 46;
    pub(super) const FD_Y: usize = 48;
    pub(super) const FD_UV: usize = 56;
    pub(super) const FD_TIME_STAMP: usize = 32;
    pub(super) const FD_FRAME_ORDER: usize = 40;
    pub(super) const FS_INFO: usize = 16;
    pub(super) const FS_DATA: usize = 88;
    pub(super) const BS_DATA: usize = 40;
    pub(super) const BS_DATA_OFFSET: usize = 48;
    pub(super) const BS_DATA_LENGTH: usize = 52;
    pub(super) const BS_MAX_LENGTH: usize = 56;
    pub(super) const BS_TIME_STAMP: usize = 32;
    pub(super) const BS_FRAME_TYPE: usize = 62;
    pub(super) const EC_NUM_EXT_PARAM: usize = 34;
    pub(super) const EC_FRAME_TYPE: usize = 32;
    pub(super) const EC_EXT_PARAM: usize = 40;
    pub(super) const EC_SKIP_FRAME: usize = 28;
    pub(super) const CO_NAL_HRD: usize = 34;
    pub(super) const CO_VUI_NAL_HRD: usize = 62;
    pub(super) const CO_PIC_TIMING_SEI: usize = 60;
    pub(super) const CO_MAX_DEC_FRAME_BUFFERING: usize = 54;
    pub(super) const CO_AU_DELIMITER: usize = 56;
    pub(super) const CO_SINGLE_SEI_NAL: usize = 36;
    pub(super) const CO_VUI_VCL_HRD: usize = 38;
    pub(super) const CO2_INT_REF_TYPE: usize = 8;
    pub(super) const CO2_LOOKAHEAD: usize = 30;
    pub(super) const CO2_REPEAT_PPS: usize = 34;
    pub(super) const CO2_BREF: usize = 36;
    pub(super) const CO2_MBBRC: usize = 26;
    pub(super) const CO2_EXT_BRC: usize = 28;
    pub(super) const CO2_TRELLIS: usize = 32;
    pub(super) const CO2_SKIP_FRAME: usize = 46;
    pub(super) const CO3_LOW_DELAY_BRC: usize = 166;
    pub(super) const CO3_NUM_REF_ACTIVE_P: usize = 106;
    pub(super) const CO3_WINBRC_SIZE: usize = 16;
    pub(super) const CO3_WINBRC_MAX_AVG: usize = 14;
    pub(super) const CO3_PRED_WEIGHTED: usize = 32;
    pub(super) const MFX_IMPL_HW_ANY: i32 = 4;
    pub(super) const MFX_IMPL_D3D11: i32 = 768;
    pub(super) const MFX_PROFILE_CBASE: u16 = 578;
    pub(super) const MFX_EXTBUFF_CO: u32 = 0x504f4443;
    pub(super) const MFX_ERR_NOT_INITIALIZED: i32 = -8;
}

/// A C structure under construction: zeroed bytes with fields written at
/// the offsets of [`layout`].
#[repr(C, align(8))]
#[derive(Clone, Debug)]
struct Block<const N: usize>([u8; N]);

impl<const N: usize> Block<N> {
    fn new() -> Self {
        Self([0; N])
    }

    fn put16(&mut self, at: usize, value: u16) {
        self.0[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put32(&mut self, at: usize, value: u32) {
        self.0[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put64(&mut self, at: usize, value: u64) {
        self.0[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn get16(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.0[at], self.0[at + 1]])
    }

    fn get32(&self, at: usize) -> u32 {
        u32::from_le_bytes([self.0[at], self.0[at + 1], self.0[at + 2], self.0[at + 3]])
    }

    #[cfg(test)]
    fn get64(&self, at: usize) -> u64 {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&self.0[at..at + 8]);
        u64::from_le_bytes(bytes)
    }
}

type VideoParam = Block<{ layout::SIZE_mfxVideoParam }>;
type CodingOption = Block<{ layout::SIZE_mfxExtCodingOption }>;
type CodingOption2 = Block<{ layout::SIZE_mfxExtCodingOption2 }>;
type Bitstream = Block<{ layout::SIZE_mfxBitstream }>;
type Surface = Block<{ layout::SIZE_mfxFrameSurface1 }>;
type Control = Block<{ layout::SIZE_mfxEncodeCtrl }>;

const FOURCC_NV12: u32 = u32::from_le_bytes(*b"NV12");
const CODEC_AVC: u32 = u32::from_le_bytes(*b"AVC ");
const EXTBUFF_CODING_OPTION: u32 = u32::from_le_bytes(*b"CDOP");
const EXTBUFF_CODING_OPTION2: u32 = u32::from_le_bytes(*b"CDO2");
const CODING_OPTION_ON: u16 = 0x10;
const CODING_OPTION_OFF: u16 = 0x20;
const IO_PATTERN_IN_SYSTEM_MEMORY: u16 = 0x02;
const PIC_STRUCT_PROGRESSIVE: u16 = 1;
const CHROMA_YUV420: u16 = 1;
const RATE_CONTROL_CBR: u16 = 1;
const TARGET_USAGE_BEST_SPEED: u16 = 7;
const PROFILE_CONSTRAINED_BASELINE: u16 = 66 + (0x100 << 1);
const FRAME_TYPE_KEY: u16 = 0x0001 | 0x0040 | 0x0080;
/// Time stamps in the 90 kHz units of the runtime.
const TIME_BASE: u64 = 90_000;
/// Reserved size of the encoded picture's buffer, at the least.
const MIN_STREAM_BYTES: usize = 1 << 19;

/// `value` rounded up to a multiple of `to`.
fn aligned(value: u32, to: u32) -> u32 {
    value.div_ceil(to) * to
}

/// What the stream's rate becomes in the runtime's units: thousand bits per
/// second as a 16-bit number times a multiplier, so any rate fits.
fn kbps(bps: u32) -> (u16, u16) {
    let thousands = (u64::from(bps) / 1000).max(1);
    let multiplier = thousands.div_ceil(u64::from(u16::MAX)).max(1);
    let each = u16::try_from(thousands.div_ceil(multiplier)).unwrap_or(u16::MAX);
    (each, u16::try_from(multiplier).unwrap_or(u16::MAX))
}

/// The video buffer in the same units: thousand bytes (times the multiplier).
fn buffer_kilobytes(bps: u32, multiplier: u16) -> u16 {
    let bytes = u64::from(vbv_bits(bps)).div_ceil(8);
    let each = bytes.div_ceil(1000).div_ceil(u64::from(multiplier.max(1))).max(1);
    u16::try_from(each).unwrap_or(u16::MAX)
}

/// The picture's description (a frame info), at `info` in `block`.
fn put_frame_info<const N: usize>(block: &mut Block<N>, info: usize, size: (u32, u32)) {
    use layout::*;
    block.put32(info + FI_FOURCC, FOURCC_NV12);
    block.put16(
        info + FI_WIDTH,
        u16::try_from(aligned(size.0, 16)).unwrap_or(u16::MAX),
    );
    block.put16(
        info + FI_HEIGHT,
        u16::try_from(aligned(size.1, 16)).unwrap_or(u16::MAX),
    );
    block.put16(info + FI_CROP_W, u16::try_from(size.0).unwrap_or(u16::MAX));
    block.put16(info + FI_CROP_H, u16::try_from(size.1).unwrap_or(u16::MAX));
    block.put32(info + FI_RATE_N, RATE);
    block.put32(info + FI_RATE_D, 1);
    block.put16(info + FI_PIC_STRUCT, PIC_STRUCT_PROGRESSIVE);
    block.put16(info + FI_CHROMA, CHROMA_YUV420);
    block.put16(info + FI_BIT_DEPTH_LUMA, 8);
    block.put16(info + FI_BIT_DEPTH_CHROMA, 8);
}

/// The encoder's parameters for `size` pictures at `bps`.
fn video_param(size: (u32, u32), bps: u32, low_power: bool) -> VideoParam {
    use layout::*;
    let mut param = VideoParam::new();
    // One operation at a time: the picture is out when the call returns.
    param.put16(VP_ASYNC_DEPTH, 1);
    param.put16(VP_IO_PATTERN, IO_PATTERN_IN_SYSTEM_MEMORY);
    let (rate, multiplier) = kbps(bps);
    let buffer = buffer_kilobytes(bps, multiplier);
    let mfx = VP_MFX;
    param.put16(
        mfx + MFX_LOW_POWER,
        if low_power {
            CODING_OPTION_ON
        } else {
            CODING_OPTION_OFF
        },
    );
    param.put16(
        mfx + MFX_BRC_MULTIPLIER,
        if multiplier > 1 { multiplier } else { 0 },
    );
    param.put32(mfx + MFX_CODEC_ID, CODEC_AVC);
    param.put16(mfx + MFX_CODEC_PROFILE, PROFILE_CONSTRAINED_BASELINE);
    param.put16(mfx + MFX_TARGET_USAGE, TARGET_USAGE_BEST_SPEED);
    // Key pictures when asked, and now and then as a last resort.
    param.put16(
        mfx + MFX_GOP_PIC_SIZE,
        u16::try_from(KEY_EVERY_FRAMES).unwrap_or(u16::MAX),
    );
    // Each picture predicted from the one before: no B-pictures.
    param.put16(mfx + MFX_GOP_REF_DIST, 1);
    param.put16(mfx + MFX_RATE_CONTROL, RATE_CONTROL_CBR);
    param.put16(mfx + MFX_INITIAL_DELAY, buffer);
    param.put16(mfx + MFX_BUFFER_SIZE, buffer);
    param.put16(mfx + MFX_TARGET_KBPS, rate);
    param.put16(mfx + MFX_MAX_KBPS, rate);
    param.put16(mfx + MFX_NUM_SLICE, 1);
    param.put16(mfx + MFX_NUM_REF_FRAME, 1);
    // The picture, padded to what the hardware takes; the crop is the real size.
    put_frame_info(&mut param, mfx + MFX_FRAME_INFO, size);
    param
}

/// The coding options: no hypothetical decoder padding (the viewer does not
/// need conformance, and padding is bytes sent for nothing), no picture
/// timing messages, no access unit delimiters.
fn coding_option() -> CodingOption {
    use layout::*;
    let mut option = CodingOption::new();
    option.put32(0, EXTBUFF_CODING_OPTION);
    option.put32(4, u32::try_from(SIZE_mfxExtCodingOption).unwrap_or(0));
    option.put16(CO_NAL_HRD, CODING_OPTION_OFF);
    option.put16(CO_VUI_NAL_HRD, CODING_OPTION_OFF);
    option.put16(CO_VUI_VCL_HRD, CODING_OPTION_OFF);
    option.put16(CO_PIC_TIMING_SEI, CODING_OPTION_OFF);
    option.put16(CO_AU_DELIMITER, CODING_OPTION_OFF);
    option
}

/// The second set of options: the picture parameter set is sent with key
/// pictures only.
fn coding_option2() -> CodingOption2 {
    use layout::*;
    let mut option = CodingOption2::new();
    option.put32(0, EXTBUFF_CODING_OPTION2);
    option.put32(4, u32::try_from(SIZE_mfxExtCodingOption2).unwrap_or(0));
    option.put16(CO2_REPEAT_PPS, CODING_OPTION_OFF);
    option
}

/// A surface's description (not its pointers) for picture `number`.
fn surface_info(size: (u32, u32), pitch: u32, number: u64) -> Surface {
    use layout::*;
    let mut surface = Surface::new();
    put_frame_info(&mut surface, FS_INFO, size);
    surface.put16(FS_DATA + FD_PITCH_LOW, u16::try_from(pitch & 0xffff).unwrap_or(0));
    surface.put64(FS_DATA + FD_TIME_STAMP, number * TIME_BASE / u64::from(RATE));
    surface
}

/// The control of a picture: a key picture is an IDR; any other needs none.
fn control(key: bool) -> Option<Control> {
    key.then(|| {
        let mut control = Control::new();
        control.put16(layout::EC_FRAME_TYPE, FRAME_TYPE_KEY);
        control
    })
}

/// Checks that what the runtime reads back of the parameters (after a
/// successful start) is what was written: a layout of the structures that
/// differs from this code's would show up here as other numbers, and such
/// a runtime must not be trusted with pictures.
fn layout_matches(written: &VideoParam, read: &VideoParam) -> Result<(), String> {
    use layout::*;
    let mfx = VP_MFX;
    let crop = mfx + MFX_FRAME_INFO;
    let checks = [
        (
            "codec",
            written.get32(mfx + MFX_CODEC_ID),
            read.get32(mfx + MFX_CODEC_ID),
        ),
        (
            "width",
            u32::from(written.get16(crop + FI_CROP_W)),
            u32::from(read.get16(crop + FI_CROP_W)),
        ),
        (
            "height",
            u32::from(written.get16(crop + FI_CROP_H)),
            u32::from(read.get16(crop + FI_CROP_H)),
        ),
        (
            "bit rate",
            u32::from(written.get16(mfx + MFX_TARGET_KBPS)),
            u32::from(read.get16(mfx + MFX_TARGET_KBPS)),
        ),
        (
            "slices",
            u32::from(written.get16(mfx + MFX_NUM_SLICE)),
            u32::from(read.get16(mfx + MFX_NUM_SLICE)),
        ),
    ];
    for (what, wrote, got) in checks {
        if wrote != got {
            return Err(format!(
                "the Intel runtime reads the {what} back as {got}, not {wrote}: its structures are not the ones this program knows"
            ));
        }
    }
    Ok(())
}

/// A short name for an `mfxStatus`, for the logs.
fn status_name(code: i32) -> &'static str {
    match code {
        0 => "MFX_ERR_NONE",
        -1 => "MFX_ERR_UNKNOWN",
        -2 => "MFX_ERR_NULL_PTR",
        -3 => "MFX_ERR_UNSUPPORTED",
        -4 => "MFX_ERR_MEMORY_ALLOC",
        -5 => "MFX_ERR_NOT_ENOUGH_BUFFER",
        -6 => "MFX_ERR_INVALID_HANDLE",
        -7 => "MFX_ERR_LOCK_MEMORY",
        -8 => "MFX_ERR_NOT_INITIALIZED",
        -9 => "MFX_ERR_NOT_FOUND",
        -10 => "MFX_ERR_MORE_DATA",
        -11 => "MFX_ERR_MORE_SURFACE",
        -12 => "MFX_ERR_ABORTED",
        -13 => "MFX_ERR_DEVICE_LOST",
        -14 => "MFX_ERR_INCOMPATIBLE_VIDEO_PARAM",
        -15 => "MFX_ERR_INVALID_VIDEO_PARAM",
        -16 => "MFX_ERR_UNDEFINED_BEHAVIOR",
        -17 => "MFX_ERR_DEVICE_FAILED",
        -18 => "MFX_ERR_MORE_BITSTREAM",
        -21 => "MFX_ERR_GPU_HANG",
        -22 => "MFX_ERR_REALLOC_SURFACE",
        -24 => "MFX_ERR_NOT_IMPLEMENTED",
        1 => "MFX_WRN_IN_EXECUTION",
        2 => "MFX_WRN_DEVICE_BUSY",
        3 => "MFX_WRN_VIDEO_PARAM_CHANGED",
        4 => "MFX_WRN_PARTIAL_ACCELERATION",
        5 => "MFX_WRN_INCOMPATIBLE_VIDEO_PARAM",
        6 => "MFX_WRN_VALUE_NOT_CHANGED",
        7 => "MFX_WRN_OUT_OF_RANGE",
        _ => "an unknown mfxStatus",
    }
}

/// What a failure means for the user, when it is the PC and not this code.
fn status_advice(code: i32) -> Option<&'static str> {
    match code {
        -3 | -9 | -14 | -15 => Some("this Intel graphics driver does not offer the encoder in this form"),
        -13 | -17 | -21 => Some("the Intel graphics device failed or was reset"),
        _ => None,
    }
}

#[cfg(windows)]
pub(super) use session::Vpl;

#[cfg(windows)]
mod session {
    use std::ffi::c_void;
    use std::time::Duration;

    use anyhow::{Context, Result, bail};

    use super::super::backend::{Kind, Vendor};
    use super::super::native::{HardwareEncoder, deferred, load_system_library, output_len, wait_for};
    use super::super::slots::Step;
    use super::super::{gpu, h264, yuv};
    use super::{
        Bitstream, CodingOption, CodingOption2, Control, MIN_STREAM_BYTES, Surface, VideoParam, aligned,
        buffer_kilobytes, coding_option, coding_option2, control, layout, layout_matches, status_advice,
        status_name, surface_info, video_param,
    };
    use crate::share::video::VideoDecoder;

    type Status = i32;
    type Session = *mut c_void;
    type Init = unsafe extern "system" fn(i32, *const u8, *mut Session) -> Status;
    type Close = unsafe extern "system" fn(Session) -> Status;
    type WithParam = unsafe extern "system" fn(Session, *mut u8) -> Status;
    type Encode = unsafe extern "system" fn(Session, *const u8, *mut u8, *mut u8, *mut *mut c_void) -> Status;
    type Sync = unsafe extern "system" fn(Session, *mut c_void, u32) -> Status;

    /// The runtime's functions.
    struct Api {
        init: Init,
        close: Close,
        encoder_init: WithParam,
        encoder_reset: WithParam,
        encoder_param: WithParam,
        encoder_close: Close,
        encode: Encode,
        sync: Sync,
    }

    fn api() -> Result<&'static Api> {
        static API: std::sync::OnceLock<Result<Api, String>> = std::sync::OnceLock::new();
        API.get_or_init(|| load().map_err(|error| format!("{error:#}")))
            .as_ref()
            .map_err(|error| anyhow::anyhow!("{error}"))
    }

    fn load() -> Result<Api> {
        // The dispatcher or the driver's runtime in the system folder, else
        // the runtime in the Intel driver's own folder of the driver store
        // (where current drivers put it).
        let library = ["libvpl.dll", "libmfxhw64.dll"]
            .iter()
            .find_map(|name| load_system_library(name).ok())
            .or_else(from_driver_store)
            .context("no Intel runtime (libvpl.dll or libmfxhw64.dll): this PC has no Intel graphics driver with Quick Sync")?;
        // The runtime stays loaded for good.
        let library: &'static libloading::Library = Box::leak(Box::new(library));
        macro_rules! symbol {
            ($name:literal, $type:ty) => {
                // SAFETY: the signature is the one of Intel's header.
                *unsafe { library.get::<$type>(concat!($name, "\0").as_bytes()) }
                    .with_context(|| format!("the Intel runtime has no {}", $name))?
            };
        }
        Ok(Api {
            init: symbol!("MFXInit", Init),
            close: symbol!("MFXClose", Close),
            encoder_init: symbol!("MFXVideoENCODE_Init", WithParam),
            encoder_reset: symbol!("MFXVideoENCODE_Reset", WithParam),
            encoder_param: symbol!("MFXVideoENCODE_GetVideoParam", WithParam),
            encoder_close: symbol!("MFXVideoENCODE_Close", Close),
            encode: symbol!("MFXVideoENCODE_EncodeFrameAsync", Encode),
            sync: symbol!("MFXVideoCORE_SyncOperation", Sync),
        })
    }

    /// `libmfxhw64.dll` from the folder of the Intel adapter's driver in the
    /// driver store (a folder the system reports, under System32), with that
    /// folder searched for the runtime's own dependencies.
    fn from_driver_store() -> Option<libloading::Library> {
        use libloading::os::windows::{
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
        };
        let folder = gpu::card_of(Vendor::Intel)?.driver_folder()?;
        let path = folder.join("libmfxhw64.dll");
        if !path.is_file() {
            tracing::debug!(folder = %folder.display(), "no libmfxhw64.dll in the Intel driver's folder");
            return None;
        }
        // SAFETY: loading Intel's runtime from the driver store.
        unsafe {
            Library::load_with_flags(
                &path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        }
        .inspect_err(|error| tracing::debug!(%error, "cannot load the Intel driver's runtime"))
        .ok()
        .map(Into::into)
    }

    fn failed(code: Status, what: &str) -> anyhow::Error {
        match status_advice(code) {
            Some(advice) => anyhow::anyhow!("{what}: {} ({code}): {advice}", status_name(code)),
            None => anyhow::anyhow!("{what}: {} ({code})", status_name(code)),
        }
    }

    fn check(code: Status, what: &str) -> Result<()> {
        if code >= 0 {
            Ok(())
        } else {
            Err(failed(code, what))
        }
    }

    /// An open media session, closed in the background.
    struct Open {
        api: &'static Api,
        session: Session,
        encoder: bool,
    }

    /// What the runtime's parameters point to, kept alive with the session.
    struct Keep {
        param: Box<VideoParam>,
        options: Box<(CodingOption, CodingOption2)>,
        extra: Box<[*mut u8; 2]>,
    }

    /// The structures the runtime reads and writes during a picture. They
    /// live as long as the session does: a picture that does not finish in
    /// time is still being worked on by the runtime, and must find them
    /// where it left them until the encoder is closed.
    struct Work {
        surface: Surface,
        stream: Bitstream,
        /// The control of a key picture (never changes).
        key: Control,
    }

    /// Intel's encoder at one picture size.
    pub(in crate::share::encoder) struct Vpl {
        open: Option<Open>,
        work: Option<Box<Work>>,
        name: String,
        size: (u32, u32),
        keep: Option<Keep>,
        /// The picture in the runtime's layout (padded, 16-byte aligned).
        memory: Vec<u8>,
        start: usize,
        pitch: u32,
        luma_bytes: usize,
        /// The tight NV12 the conversion writes, when the surface is padded.
        tight: Vec<u8>,
        stream: Vec<u8>,
        pictures: u64,
        key_next: bool,
    }

    impl std::fmt::Debug for Vpl {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Vpl")
                .field("name", &self.name)
                .field("size", &self.size)
                .finish_non_exhaustive()
        }
    }

    impl Vpl {
        pub(in crate::share::encoder) fn new(size: (u32, u32), bps: u32) -> Result<Self> {
            let card = gpu::card_of(Vendor::Intel).context("no Intel graphics")?;
            let mut encoder = Self::open(&card, size, bps)?.tested()?;
            encoder.key_next = true;
            Ok(encoder)
        }

        fn open(card: &gpu::Card, size: (u32, u32), bps: u32) -> Result<Self> {
            let api = api()?;
            let name = format!("Intel Quick Sync ({})", card.name);
            let mut session: Session = std::ptr::null_mut();
            // Version 1.19, which every runtime that can do this speaks; the
            // bytes are `Minor` then `Major`.
            let version = [19u8, 0, 1, 0];
            // SAFETY: the version and the out-pointer outlive the call.
            check(
                unsafe {
                    (api.init)(
                        layout::MFX_IMPL_HW_ANY | layout::MFX_IMPL_D3D11,
                        version.as_ptr(),
                        &raw mut session,
                    )
                },
                "cannot open an Intel media session",
            )?;
            let mut open = Open {
                api,
                session,
                encoder: false,
            };
            let mut keep = Keep {
                param: Box::new(video_param(size, bps, true)),
                options: Box::new((coding_option(), coding_option2())),
                extra: Box::new([std::ptr::null_mut(); 2]),
            };
            // The fixed-function low power encoder first, then the other,
            // then without the options.
            let mut failure = None;
            let mut used_options = false;
            for (low_power, with_options) in [(true, true), (false, true), (false, false)] {
                *keep.param = video_param(size, bps, low_power);
                if with_options {
                    keep.extra[0] = keep.options.0.0.as_mut_ptr();
                    keep.extra[1] = keep.options.1.0.as_mut_ptr();
                    keep.param
                        .put64(layout::VP_EXT_PARAM, keep.extra.as_mut_ptr() as usize as u64);
                    keep.param.put16(layout::VP_NUM_EXT_PARAM, 2);
                }
                // SAFETY: a live session; the parameters and options live in boxes.
                let status = unsafe { (api.encoder_init)(session, keep.param.0.as_mut_ptr()) };
                if status >= 0 {
                    open.encoder = true;
                    used_options = with_options;
                    failure = None;
                    tracing::debug!(
                        encoder = %name, low_power, with_options, status = status_name(status),
                        "Intel encoder set up"
                    );
                    break;
                }
                failure = Some(failed(status, "the Intel encoder refuses the settings"));
            }
            if let Some(error) = failure {
                // The session is closed by the drop of `open`.
                drop(Self::closing(open, None));
                return Err(error);
            }
            if let Err(error) = Self::read_back(api, session, &keep.param, used_options, size) {
                drop(Self::closing(open, Some(keep)));
                return Err(error);
            }
            let pitch = aligned(size.0, 16);
            let rows = aligned(size.1, 16);
            let luma_bytes = (pitch * rows) as usize;
            let memory = vec![0u8; luma_bytes * 3 / 2 + 16];
            let start = memory.as_ptr().align_offset(16);
            let stream = vec![0u8; MIN_STREAM_BYTES.max((size.0 * size.1 * 3 / 2) as usize)];
            let mut key = Control::new();
            if let Some(control) = control(true) {
                key = control;
            }
            Ok(Self {
                open: Some(open),
                work: Some(Box::new(Work {
                    surface: Surface::new(),
                    stream: Bitstream::new(),
                    key,
                })),
                name,
                size,
                keep: Some(keep),
                memory,
                start,
                pitch,
                luma_bytes,
                tight: Vec::new(),
                stream,
                pictures: 0,
                key_next: false,
            })
        }

        /// Reads the parameters back from the started encoder and compares
        /// them with what was written (see [`layout_matches`]).
        fn read_back(
            api: &'static Api,
            session: Session,
            written: &VideoParam,
            with_options: bool,
            size: (u32, u32),
        ) -> Result<()> {
            let mut read = VideoParam::new();
            let mut options = (coding_option(), coding_option2());
            let mut extra = [std::ptr::null_mut::<u8>(); 2];
            if with_options {
                extra[0] = options.0.0.as_mut_ptr();
                extra[1] = options.1.0.as_mut_ptr();
                read.put64(layout::VP_EXT_PARAM, extra.as_mut_ptr() as usize as u64);
                read.put16(layout::VP_NUM_EXT_PARAM, 2);
            }
            // SAFETY: a live session; the structures live through the call.
            let status = unsafe { (api.encoder_param)(session, read.0.as_mut_ptr()) };
            check(status, "the Intel encoder cannot tell its settings")?;
            layout_matches(written, &read)
                .map_err(|reason| anyhow::anyhow!("{reason} (for {}x{})", size.0, size.1))
        }

        /// A session without an encoder, to be closed.
        fn closing(open: Open, keep: Option<Keep>) -> Self {
            Self {
                open: Some(open),
                work: None,
                name: String::new(),
                size: (0, 0),
                keep,
                memory: Vec::new(),
                start: 0,
                pitch: 0,
                luma_bytes: 0,
                tight: Vec::new(),
                stream: Vec::new(),
                pictures: 0,
                key_next: false,
            }
        }

        /// Encodes two test pictures and checks the stream.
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

        /// Puts the converted picture where the runtime reads it.
        fn fill(&mut self, pixels: &[u32]) {
            let (width, height) = (self.size.0 as usize, self.size.1 as usize);
            let pitch = self.pitch as usize;
            let rows = self.luma_bytes / pitch;
            let surface = &mut self.memory[self.start..self.start + self.luma_bytes * 3 / 2];
            if pitch == width && rows == height {
                yuv::nv12(pixels, width, height, surface);
                return;
            }
            self.tight.resize(width * height * 3 / 2, 0);
            yuv::nv12(pixels, width, height, &mut self.tight);
            let (luma, colour) = surface.split_at_mut(self.luma_bytes);
            for row in 0..height {
                luma[row * pitch..row * pitch + width]
                    .copy_from_slice(&self.tight[row * width..(row + 1) * width]);
            }
            let tight_colour = &self.tight[width * height..];
            for row in 0..height / 2 {
                colour[row * pitch..row * pitch + width]
                    .copy_from_slice(&tight_colour[row * width..(row + 1) * width]);
            }
        }
    }

    impl HardwareEncoder for Vpl {
        fn kind(&self) -> Kind {
            Kind::Vpl
        }

        fn name(&self) -> &str {
            &self.name
        }

        fn size(&self) -> (u32, u32) {
            self.size
        }

        fn has_ltr(&self) -> bool {
            false
        }

        fn set_bitrate(&mut self, bps: u32) -> bool {
            let (Some(open), Some(keep)) = (&self.open, &mut self.keep) else {
                return false;
            };
            let mfx = layout::VP_MFX;
            // The multiplier stays what the session started with, and the
            // buffer cannot grow past it.
            let kept = keep.param.get16(mfx + layout::MFX_BRC_MULTIPLIER).max(1);
            let thousands = (u64::from(bps) / 1000).max(1);
            let rate = u16::try_from(thousands.div_ceil(u64::from(kept))).unwrap_or(u16::MAX);
            let buffer = buffer_kilobytes(bps, kept).min(keep.param.get16(mfx + layout::MFX_BUFFER_SIZE));
            let mut next = (*keep.param).clone();
            next.put16(mfx + layout::MFX_TARGET_KBPS, rate);
            next.put16(mfx + layout::MFX_MAX_KBPS, rate);
            next.put16(mfx + layout::MFX_BUFFER_SIZE, buffer);
            next.put16(mfx + layout::MFX_INITIAL_DELAY, buffer);
            // SAFETY: a live session; the options the parameters point to
            // live in `keep`.
            let status = unsafe { (open.api.encoder_reset)(open.session, next.0.as_mut_ptr()) };
            if let Err(error) = check(status, "the Intel encoder refuses the bitrate") {
                tracing::warn!("{error:#}");
                return false;
            }
            *keep.param = next;
            true
        }

        fn encode_with(&mut self, pixels: &[u32], key: bool, _step: Step) -> Result<(Vec<u8>, bool)> {
            let key = key || std::mem::take(&mut self.key_next);
            let size = self.size;
            if pixels.len() != (size.0 * size.1) as usize {
                bail!("the picture is not the size the encoder was made for");
            }
            self.fill(pixels);
            let number = self.pictures;
            self.pictures += 1;
            let open = self.open.as_ref().context("the encoder is closed")?;
            let work = self.work.as_mut().context("the encoder is closed")?;
            let api = open.api;
            // The structures are the encoder's own (see `Work`), written anew.
            work.surface = surface_info(size, self.pitch, number);
            let luma = self.memory[self.start..].as_ptr();
            // SAFETY: both planes lie inside `memory`, which outlives the session.
            let colour = unsafe { luma.add(self.luma_bytes) };
            work.surface
                .put64(layout::FS_DATA + layout::FD_Y, luma as usize as u64);
            work.surface
                .put64(layout::FS_DATA + layout::FD_UV, colour as usize as u64);
            work.stream = Bitstream::new();
            work.stream
                .put64(layout::BS_DATA, self.stream.as_mut_ptr() as usize as u64);
            work.stream.put32(
                layout::BS_MAX_LENGTH,
                u32::try_from(self.stream.len()).unwrap_or(u32::MAX),
            );
            let control_ptr = if key {
                work.key.0.as_ptr()
            } else {
                std::ptr::null()
            };
            let mut sync: *mut c_void = std::ptr::null_mut();
            let mut tries = 0;
            let status = loop {
                // SAFETY: a live session; every pointer is to a structure the
                // encoder keeps until it is closed, and the stream buffer
                // holds `MaxLength` bytes.
                let status = unsafe {
                    (api.encode)(
                        open.session,
                        control_ptr,
                        work.surface.0.as_mut_ptr(),
                        work.stream.0.as_mut_ptr(),
                        &raw mut sync,
                    )
                };
                if status == 2 && tries < 200 {
                    // The device is busy: a moment, and again.
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                check(status, "the Intel encoder refuses the picture")?;
                break status;
            };
            if sync.is_null() {
                if status == 2 {
                    // Named, so that it counts as a passing failure.
                    return Err(failed(status, "the Intel encoder takes no picture"));
                }
                bail!("the Intel encoder gave no picture");
            }
            let wait = u32::try_from(wait_for(number).as_millis()).unwrap_or(u32::MAX);
            // Only "done" is done: a warning (still executing, after the
            // wait) means the runtime goes on using the picture's
            // structures, so the encoder is given up on and closed.
            // SAFETY: a live session and a sync point it just gave.
            let status = unsafe { (api.sync)(open.session, sync, wait) };
            if status != 0 {
                return Err(failed(status, "the Intel encoder did not finish the picture"));
            }
            let offset = work.stream.get32(layout::BS_DATA_OFFSET) as usize;
            let length = work.stream.get32(layout::BS_DATA_LENGTH);
            let window = self.stream.len().saturating_sub(offset) as u64;
            let Some(bytes) = output_len(false, u64::from(length), Some(window))
                .and_then(|length| self.stream.get(offset..offset + length))
            else {
                bail!("the Intel encoder gave an empty or impossible picture");
            };
            let stream = h264::without_filler(bytes.to_vec());
            let is_key = h264::is_key(&stream);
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

    impl Drop for Vpl {
        fn drop(&mut self) {
            if let Some(open) = self.open.take() {
                // The parameters and options stay alive until the runtime is done.
                let keep = (
                    self.keep.take(),
                    self.work.take(),
                    std::mem::take(&mut self.memory),
                    std::mem::take(&mut self.stream),
                );
                deferred((open, keep), |(open, _keep)| {
                    // SAFETY: a live session, closed once.
                    unsafe {
                        if open.encoder {
                            let _ = (open.api.encoder_close)(open.session);
                        }
                        let _ = (open.api.close)(open.session);
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::layout::*;
    use super::*;

    #[test]
    fn the_rate_fits_the_runtimes_numbers() {
        assert_eq!(kbps(2_500_000), (2500, 1));
        assert_eq!(kbps(500), (1, 1));
        // Over 65 535 kbit/s a multiplier takes over.
        let (each, multiplier) = kbps(200_000_000);
        assert_eq!(multiplier, 4);
        assert_eq!(u32::from(each) * u32::from(multiplier), 200_000);
    }

    #[test]
    fn the_video_buffer_is_a_picture_or_two() {
        // 2.5 Mbit/s at 60 pictures a second is 5.2 kB a picture.
        let kilobytes = buffer_kilobytes(2_500_000, 1);
        assert!((7..=10).contains(&kilobytes), "{kilobytes}");
        assert_eq!(buffer_kilobytes(1_000, 1), 1);
    }

    #[test]
    fn the_parameters_are_a_low_latency_constant_rate_baseline_stream() {
        let param = video_param((1280, 720), 2_500_000, true);
        assert_eq!(param.get16(VP_ASYNC_DEPTH), 1);
        assert_eq!(param.get16(VP_IO_PATTERN), IO_PATTERN_IN_SYSTEM_MEMORY);
        let mfx = VP_MFX;
        assert_eq!(param.get32(mfx + MFX_CODEC_ID), CODEC_AVC);
        assert_eq!(param.get16(mfx + MFX_CODEC_PROFILE), 578);
        assert_eq!(param.get16(mfx + MFX_TARGET_USAGE), 7);
        assert_eq!(param.get16(mfx + MFX_GOP_REF_DIST), 1);
        assert_eq!(param.get16(mfx + MFX_RATE_CONTROL), 1);
        assert_eq!(param.get16(mfx + MFX_TARGET_KBPS), 2500);
        assert_eq!(param.get16(mfx + MFX_MAX_KBPS), 2500);
        assert_eq!(param.get16(mfx + MFX_NUM_SLICE), 1);
        assert_eq!(param.get16(mfx + MFX_NUM_REF_FRAME), 1);
        assert_eq!(param.get16(mfx + MFX_LOW_POWER), CODING_OPTION_ON);
        assert_eq!(
            video_param((1280, 720), 2_500_000, false).get16(mfx + MFX_LOW_POWER),
            CODING_OPTION_OFF
        );
        let info = mfx + MFX_FRAME_INFO;
        assert_eq!(param.get32(info + FI_FOURCC), FOURCC_NV12);
        assert_eq!(param.get16(info + FI_WIDTH), 1280);
        assert_eq!(param.get16(info + FI_HEIGHT), 720);
        assert_eq!(param.get32(info + FI_RATE_N), 60);
        assert_eq!(param.get32(info + FI_RATE_D), 1);
    }

    #[test]
    fn sizes_are_padded_and_cropped() {
        let info = VP_MFX + MFX_FRAME_INFO;
        let param = video_param((854, 480), 1_000_000, true);
        assert_eq!(param.get16(info + FI_WIDTH), 864);
        assert_eq!(param.get16(info + FI_HEIGHT), 480);
        assert_eq!(param.get16(info + FI_CROP_W), 854);
        assert_eq!(param.get16(info + FI_CROP_H), 480);
        let param = video_param((320, 200), 1_000_000, true);
        assert_eq!(param.get16(info + FI_HEIGHT), 208);
        assert_eq!(param.get16(info + FI_CROP_H), 200);
    }

    #[test]
    fn options_have_their_headers() {
        let option = coding_option();
        assert_eq!(option.get32(0), 0x504f_4443);
        assert_eq!(option.get32(4) as usize, SIZE_mfxExtCodingOption);
        assert_eq!(option.get16(CO_NAL_HRD), CODING_OPTION_OFF);
        let option = coding_option2();
        assert_eq!(option.get32(0), 0x324f_4443);
        assert_eq!(option.get32(4) as usize, SIZE_mfxExtCodingOption2);
    }

    #[test]
    fn surfaces_carry_their_time_and_pitch() {
        let surface = surface_info((1280, 720), 1280, 60);
        assert_eq!(surface.get16(FS_DATA + FD_PITCH_LOW), 1280);
        assert_eq!(
            surface.get64(FS_DATA + FD_TIME_STAMP),
            90_000,
            "sixty pictures at sixty a second are a second of 90 kHz"
        );
        assert_eq!(surface.get16(FS_INFO + FI_CROP_W), 1280);
    }

    #[test]
    fn only_key_pictures_have_a_control() {
        assert!(control(false).is_none());
        let key = control(true).map_or(0, |key| key.get16(EC_FRAME_TYPE));
        assert_eq!(key, 0xC1);
    }

    #[test]
    fn statuses_have_names_and_advice() {
        assert_eq!(status_name(0), "MFX_ERR_NONE");
        assert_eq!(status_name(-3), "MFX_ERR_UNSUPPORTED");
        assert_eq!(status_name(2), "MFX_WRN_DEVICE_BUSY");
        assert_eq!(status_name(-999), "an unknown mfxStatus");
        assert!(status_advice(-3).is_some());
        assert!(status_advice(-13).is_some());
        assert_eq!(status_advice(-4), None);
    }

    #[test]
    fn the_layout_is_the_c_compilers() {
        assert_eq!(SIZE_mfxVideoParam, 208);
        assert_eq!(SIZE_mfxFrameSurface1, 184);
        assert_eq!(SIZE_mfxBitstream, 72);
        assert_eq!(MFX_IMPL_HW_ANY | MFX_IMPL_D3D11, 0x304);
        assert_eq!(PROFILE_CONSTRAINED_BASELINE, MFX_PROFILE_CBASE);
        assert_eq!(FOURCC_NV12, 0x3231_564e);
        assert_eq!(CODEC_AVC, 0x2043_5641);
        assert_eq!(EXTBUFF_CODING_OPTION, MFX_EXTBUFF_CO);
    }

    #[test]
    fn the_read_back_must_match_what_was_written() {
        let written = video_param((640, 480), 2_500_000, true);
        // A runtime that echoes the settings is believed.
        assert!(layout_matches(&written, &written.clone()).is_ok());
        // Zeros (a runtime that wrote nothing, or elsewhere) are not.
        let zeros = VideoParam::new();
        let error = layout_matches(&written, &zeros).err().unwrap_or_default();
        assert!(error.contains("codec"), "{error}");
        // Each checked number is checked.
        for at in [
            VP_MFX + MFX_TARGET_KBPS,
            VP_MFX + MFX_NUM_SLICE,
            VP_MFX + MFX_FRAME_INFO + FI_CROP_W,
            VP_MFX + MFX_FRAME_INFO + FI_CROP_H,
        ] {
            let mut read = written.clone();
            let was = read.get16(at);
            read.put16(at, was ^ 1);
            assert!(layout_matches(&written, &read).is_err(), "offset {at}");
        }
    }
}
