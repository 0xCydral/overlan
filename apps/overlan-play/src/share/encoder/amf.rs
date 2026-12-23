//! AMD's own encoder (AMF), through `amfrt64.dll`, which the Radeon driver
//! installs. Loaded when needed; nothing of AMD's is shipped or linked.
//!
//! The picture is converted to NV12 on the GPU ([`super::gpu`]) and handed
//! to the encoder as the Direct3D 11 texture it is, so it never goes back
//! to memory. The encoder runs in its ultra low latency usage: constant
//! bit rate, a video buffer of a picture or two, no B-pictures, no frame
//! skipping, Constrained Baseline, and long-term references for the
//! repairs ([`super::slots`]). It makes HEVC (Main profile) with the same
//! settings, whose properties have other names and, some of them, other
//! values ([`Names`], [`hevc_settings`]).
//!
//! The interfaces are COM-like tables of functions, written out here in the
//! order of AMD's headers (checked against them by the tests that have the
//! SDK at hand: `AMF_SDK`).

#![allow(unsafe_code)] // AMD's runtime

use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows::core::Interface;

use super::backend::Kind;
use super::gpu::{self, Converter, Device};
use super::native::{
    FIRST_PICTURES, FIRST_WAIT, HardwareEncoder, RATE, WAIT, deferred, load_system_library, min_qp,
    output_len, picture_time, ready, vbv_bits,
};
use super::slots::Step;
use super::{Codec, KEY_EVERY_FRAMES};

// ---------------------------------------------------------------------
// AMD's types, as the headers have them.
// ---------------------------------------------------------------------

type Code = i32;
const OK: Code = 0;
const REPEAT: Code = 24;
const INPUT_FULL: Code = 25;

/// `AMF_FULL_VERSION` of the headers these tables follow (1.5.3).
const HEADER_VERSION: u64 = (1 << 48) | (5 << 32) | (3 << 16);
/// The oldest version asked for: runtimes older than the headers answer
/// for the version they are asked, and every call used here is in 1.4.
const OLDEST_VERSION: u64 = (1 << 48) | (4 << 32);

const SURFACE_NV12: i32 = 1;
const DX11_0: i32 = 110;
const DATA_BUFFER: i32 = 0;

const VARIANT_BOOL: i32 = 1;
const VARIANT_INT64: i32 = 2;
const VARIANT_SIZE: i32 = 5;
const VARIANT_RATE: i32 = 7;
const VARIANT_INTERFACE: i32 = 12;

/// `AMFVariantStruct`: a type and a union of 16 bytes.
#[repr(C)]
#[derive(Clone, Copy)]
struct Variant {
    kind: i32,
    value: [u64; 2],
}

impl Variant {
    fn empty() -> Self {
        Self {
            kind: 0,
            value: [0; 2],
        }
    }

    fn int(value: i64) -> Self {
        #[allow(clippy::cast_sign_loss)] // the bits are what is stored
        Self {
            kind: VARIANT_INT64,
            value: [value as u64, 0],
        }
    }

    fn boolean(value: bool) -> Self {
        Self {
            kind: VARIANT_BOOL,
            value: [u64::from(value), 0],
        }
    }

    fn rate(numerator: u32, denominator: u32) -> Self {
        Self {
            kind: VARIANT_RATE,
            value: [u64::from(numerator) | (u64::from(denominator) << 32), 0],
        }
    }

    fn size(width: u32, height: u32) -> Self {
        Self {
            kind: VARIANT_SIZE,
            value: [u64::from(width) | (u64::from(height) << 32), 0],
        }
    }

    #[cfg(test)]
    #[allow(clippy::cast_possible_wrap)] // the bits are what is stored
    fn as_int(&self) -> Option<i64> {
        (self.kind == VARIANT_INT64).then_some(self.value[0] as i64)
    }

    #[allow(clippy::cast_possible_truncation)] // a pointer fits the word it came from
    fn as_interface(&self) -> Option<*mut c_void> {
        (self.kind == VARIANT_INTERFACE && self.value[0] != 0)
            .then_some(self.value[0] as usize as *mut c_void)
    }
}

type Call0 = unsafe extern "system" fn(*mut c_void) -> Code;

/// The first entries of every AMF interface that holds properties.
#[repr(C)]
struct Storage {
    acquire: unsafe extern "system" fn(*mut c_void) -> i32,
    release: unsafe extern "system" fn(*mut c_void) -> i32,
    query_interface: usize,
    set_property: unsafe extern "system" fn(*mut c_void, *const u16, Variant) -> Code,
    get_property: unsafe extern "system" fn(*mut c_void, *const u16, *mut Variant) -> Code,
    has_property: unsafe extern "system" fn(*mut c_void, *const u16) -> u8,
    /// Count, at, clear, add to, copy to, add and remove observer.
    other: [usize; 7],
}

#[repr(C)]
struct FactoryTable {
    create_context: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Code,
    create_component:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *const u16, *mut *mut c_void) -> Code,
}

#[repr(C)]
struct ContextTable {
    storage: Storage,
    terminate: Call0,
    /// `InitDX9`, `GetDX9Device`, `LockDX9`, `UnlockDX9`.
    dx9: [usize; 4],
    init_dx11: unsafe extern "system" fn(*mut c_void, *mut c_void, i32) -> Code,
    get_dx11_device: usize,
    lock_dx11: Call0,
    unlock_dx11: Call0,
    /// `OpenCL`, OpenGL, XV and Gralloc: `InitOpenCL` to `UnlockGralloc`.
    others: [usize; 21],
    alloc_buffer: usize,
    alloc_surface: usize,
    alloc_audio_buffer: usize,
    create_buffer_from_host: usize,
    create_surface_from_host: usize,
    create_surface_from_dx9: usize,
    create_surface_from_dx11:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void, *mut c_void) -> Code,
}

#[repr(C)]
struct ComponentTable {
    storage: Storage,
    /// `GetPropertiesInfoCount`, `GetPropertyInfo`, `GetPropertyInfoAt`,
    /// `ValidateProperty`.
    info: [usize; 4],
    init: unsafe extern "system" fn(*mut c_void, i32, i32, i32) -> Code,
    reinit: usize,
    terminate: Call0,
    drain: Call0,
    flush: Call0,
    submit_input: unsafe extern "system" fn(*mut c_void, *mut c_void) -> Code,
    query_output: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Code,
    others: [usize; 4],
}

/// Pictures and buffers (`AMFData`, then `AMFSurface` or `AMFBuffer`).
#[repr(C)]
struct DataTable {
    storage: Storage,
    /// `GetMemoryType`, `Duplicate`, `Convert`, `Interop`.
    memory: [usize; 4],
    get_data_type: unsafe extern "system" fn(*mut c_void) -> i32,
    is_reusable: usize,
    set_pts: unsafe extern "system" fn(*mut c_void, i64),
    get_pts: usize,
    set_duration: unsafe extern "system" fn(*mut c_void, i64),
    get_duration: usize,
    // `AMFBuffer` goes on here (an `AMFSurface` has other things).
    set_size: usize,
    get_size: unsafe extern "system" fn(*mut c_void) -> usize,
    get_native: unsafe extern "system" fn(*mut c_void) -> *mut c_void,
}

/// An interface's tables: where its first entries are.
trait Table {
    fn storage(&self) -> &Storage;
}

macro_rules! tables {
    ($($name:ident),*) => {$(impl Table for $name { fn storage(&self) -> &Storage { &self.storage } })*};
}
tables!(ContextTable, ComponentTable, DataTable);

#[repr(C)]
struct Raw<T> {
    table: *const T,
}

/// A reference to an AMF object, released when dropped.
struct Object<T: Table>(NonNull<Raw<T>>);

impl<T: Table> Object<T> {
    /// Takes over the reference `pointer` holds.
    fn new(pointer: *mut c_void, what: &str) -> Result<Self> {
        NonNull::new(pointer.cast())
            .map(Self)
            .with_context(|| format!("AMF gave no {what}"))
    }

    fn table(&self) -> &T {
        // SAFETY: a live object's first field points to its function table,
        // which lives as long as the runtime is loaded.
        unsafe { &*(*self.0.as_ptr()).table }
    }

    fn this(&self) -> *mut c_void {
        self.0.as_ptr().cast()
    }

    fn set(&self, name: &str, value: Variant) -> Result<()> {
        let wide = wide(name);
        // SAFETY: a live object; the name is terminated.
        check(
            unsafe { (self.table().storage().set_property)(self.this(), wide.as_ptr(), value) },
            name,
        )
    }

    fn get(&self, name: &str) -> Option<Variant> {
        let wide = wide(name);
        let mut value = Variant::empty();
        // SAFETY: a live object; the name is terminated.
        (unsafe { (self.table().storage().get_property)(self.this(), wide.as_ptr(), &raw mut value) } == OK)
            .then_some(value)
    }

    fn has(&self, name: &str) -> bool {
        let wide = wide(name);
        // SAFETY: a live object; the name is terminated.
        unsafe { (self.table().storage().has_property)(self.this(), wide.as_ptr()) != 0 }
    }
}

impl<T: Table> Drop for Object<T> {
    fn drop(&mut self) {
        // SAFETY: the reference taken in `new` is given back once.
        unsafe { (self.table().storage().release)(self.this()) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// A short name for an AMF result, for the logs.
fn code_name(code: Code) -> &'static str {
    match code {
        0 => "AMF_OK",
        1 => "AMF_FAIL",
        4 => "AMF_INVALID_ARG",
        5 => "AMF_OUT_OF_RANGE",
        6 => "AMF_OUT_OF_MEMORY",
        8 => "AMF_NO_INTERFACE",
        9 => "AMF_NOT_IMPLEMENTED",
        10 => "AMF_NOT_SUPPORTED",
        11 => "AMF_NOT_FOUND",
        12 => "AMF_ALREADY_INITIALIZED",
        13 => "AMF_NOT_INITIALIZED",
        14 => "AMF_INVALID_FORMAT",
        15 => "AMF_WRONG_STATE",
        17 => "AMF_NO_DEVICE",
        18 => "AMF_DIRECTX_FAILED",
        23 => "AMF_EOF",
        24 => "AMF_REPEAT",
        25 => "AMF_INPUT_FULL",
        26 => "AMF_RESOLUTION_CHANGED",
        29 => "AMF_INVALID_RESOLUTION",
        30 => "AMF_CODEC_NOT_SUPPORTED",
        31 => "AMF_SURFACE_FORMAT_NOT_SUPPORTED",
        32 => "AMF_SURFACE_MUST_BE_SHARED",
        36 => "AMF_ENCODER_NOT_PRESENT",
        44 => "AMF_NEED_MORE_INPUT",
        _ => "an unknown AMF result",
    }
}

fn check(code: Code, what: &str) -> Result<()> {
    if code == OK {
        Ok(())
    } else {
        bail!("{what}: {} ({code})", code_name(code))
    }
}

// ---------------------------------------------------------------------
// The runtime.
// ---------------------------------------------------------------------

/// The loaded runtime and its factory (kept for the life of the program:
/// unloading a driver's DLL under its own threads is asking for trouble).
struct Runtime {
    factory: NonNull<c_void>,
    table: &'static FactoryTable,
}

// SAFETY: the factory is a process-wide singleton of the runtime.
unsafe impl Send for Runtime {}
// SAFETY: as above; its functions may be called from any thread.
unsafe impl Sync for Runtime {}

fn runtime() -> Result<&'static Runtime> {
    static RUNTIME: std::sync::OnceLock<Result<Runtime, String>> = std::sync::OnceLock::new();
    RUNTIME
        .get_or_init(|| load().map_err(|error| format!("{error:#}")))
        .as_ref()
        .map_err(|error| anyhow::anyhow!("{error}"))
}

fn load() -> Result<Runtime> {
    // SAFETY: loading the driver's own runtime from the system folder.
    let library = load_system_library("amfrt64.dll")
        .context("no AMD runtime (amfrt64.dll): this is not a Radeon with its driver")?;
    // The runtime must stay loaded for good.
    let library: &'static libloading::Library = Box::leak(Box::new(library));
    // SAFETY: the signatures are AMD's `AMFQueryVersion` and `AMFInit`.
    unsafe {
        let query: libloading::Symbol<'static, unsafe extern "C" fn(*mut u64) -> Code> = library
            .get(b"AMFQueryVersion\0")
            .context("the AMD runtime has no AMFQueryVersion")?;
        let init: libloading::Symbol<'static, unsafe extern "C" fn(u64, *mut *mut c_void) -> Code> = library
            .get(b"AMFInit\0")
            .context("the AMD runtime has no AMFInit")?;
        let mut version = 0u64;
        check(query(&raw mut version), "AMFQueryVersion")?;
        // The newest this code knows, or what the runtime has if older.
        let asked = version.min(HEADER_VERSION);
        if asked < OLDEST_VERSION {
            bail!("the AMD runtime is too old (version {version:#x})");
        }
        let mut factory = std::ptr::null_mut();
        check(init(asked, &raw mut factory), "AMFInit")?;
        let factory = NonNull::new(factory).context("AMF gave no factory")?;
        let table = &*(*factory.as_ptr().cast::<Raw<FactoryTable>>()).table;
        tracing::debug!(version = format!("{version:#x}"), "AMD runtime loaded");
        Ok(Runtime { factory, table })
    }
}

// ---------------------------------------------------------------------
// The encoder.
// ---------------------------------------------------------------------

/// Runs its closure when dropped, unless disarmed: ends a half-built AMF
/// object the way AMD wants (terminated before it is released) on every
/// failure of the setup.
struct OnFail<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> OnFail<F> {
    fn new(work: F) -> Self {
        Self(Some(work))
    }

    fn disarm(mut self) {
        self.0 = None;
    }
}

impl<F: FnOnce()> Drop for OnFail<F> {
    fn drop(&mut self) {
        if let Some(work) = self.0.take() {
            work();
        }
    }
}

/// What the runtime calls the encoder of a codec and the properties used one
/// by one (the rest are in [`settings`] and [`hevc_settings`]).
struct Names {
    component: &'static str,
    /// Target, peak and video buffer: what a new bit rate changes.
    rate: [&'static str; 3],
    frame_size: &'static str,
    most_references: &'static str,
    /// What becomes of the other long-term reference when a repair refers to
    /// one: it stays (1), so that it can still be confirmed, or it goes (0), as
    /// HEVC needs (see [`Step::Refer`]).
    reference_mode: (&'static str, i64),
    min_qp: &'static [&'static str],
    query_timeout: &'static str,
    header: &'static str,
    picture_type: &'static str,
    /// Set on a key picture, so that its parameter sets come with it.
    insert_header: &'static [&'static str],
    mark: &'static str,
    refer: &'static str,
}

const H264: Names = Names {
    component: "AMFVideoEncoderVCE_AVC",
    rate: ["TargetBitrate", "PeakBitrate", "VBVBufferSize"],
    frame_size: "FrameSize",
    most_references: "MaxOfLTRFrames",
    reference_mode: ("LTRMode", 1),
    min_qp: &["MinQP"],
    query_timeout: "QueryTimeout",
    header: "ExtraData",
    picture_type: "ForcePictureType",
    insert_header: &["InsertSPS", "InsertPPS"],
    mark: "MarkCurrentWithLTRIndex",
    refer: "ForceLTRReferenceBitfield",
};

const HEVC: Names = Names {
    component: "AMFVideoEncoderHW_HEVC",
    rate: ["HevcTargetBitrate", "HevcPeakBitrate", "HevcVBVBufferSize"],
    frame_size: "HevcFrameSize",
    most_references: "HevcMaxOfLTRFrames",
    reference_mode: ("HevcLTRMode", 0),
    min_qp: &["HevcMinQP_I", "HevcMinQP_P"],
    query_timeout: "HevcQueryTimeout",
    header: "HevcExtraData",
    picture_type: "HevcForcePictureType",
    insert_header: &["HevcInsertHeader"],
    mark: "HevcMarkCurrentWithLTRIndex",
    refer: "HevcForceLTRReferenceBitfield",
};

fn names(codec: Codec) -> &'static Names {
    match codec {
        Codec::H264 => &H264,
        Codec::Hevc => &HEVC,
    }
}

/// AMD's encoder at one picture size.
pub(super) struct Amf {
    codec: Codec,
    // Dropped in the background (see `Drop`).
    parts: Option<Parts>,
    name: String,
    size: (u32, u32),
    /// Its sequence and picture parameter sets, for key pictures that
    /// come without them.
    header: Vec<u8>,
    /// Pictures sent in (the time stamp of the next one).
    pictures: u64,
    /// The next picture must be a key picture (after the test pictures).
    key_next: bool,
    /// The encoder keeps long-term references.
    ltr: bool,
    /// Whether `QueryOutput` waits for the picture itself.
    waits: bool,
}

struct Parts {
    component: Object<ComponentTable>,
    context: Object<ContextTable>,
    converter: Converter,
}

impl std::fmt::Debug for Amf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Amf")
            .field("name", &self.name)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// The settings that are the same for every picture size (`bps` aside):
/// name, value. Kept apart from the calls so they can be read (and tested)
/// as a table.
fn settings(bps: u32) -> Vec<(&'static str, Variant)> {
    let rate = i64::from(bps);
    vec![
        // Usage resets the rest, so it goes first.
        ("Usage", Variant::int(1)), // ultra low latency
        ("QualityPreset", Variant::int(0)),
        ("RateControlMethod", Variant::int(1)), // constant bit rate
        ("TargetBitrate", Variant::int(rate)),
        ("PeakBitrate", Variant::int(rate)),
        ("VBVBufferSize", Variant::int(i64::from(vbv_bits(bps)))),
        // No dropped pictures: the receivers count on one picture per number.
        ("RateControlSkipFrameEnable", Variant::boolean(false)),
        ("FillerDataEnable", Variant::boolean(false)),
        ("EnforceHRD", Variant::boolean(true)),
        ("BPicturesPattern", Variant::int(0)),
        ("MaxConsecutiveBPictures", Variant::int(0)),
        ("IDRPeriod", Variant::int(i64::from(KEY_EVERY_FRAMES))),
        ("DeBlockingFilter", Variant::boolean(true)),
        ("SlicesPerFrame", Variant::int(1)),
        ("LowLatencyInternal", Variant::boolean(true)),
        ("FrameRate", Variant::rate(RATE, 1)),
    ]
}

/// [`settings`] for HEVC: the same stream, in the HEVC encoder's names and
/// values (constant bit rate is 3 there and not 1, the balanced preset 5 and
/// not 0).
fn hevc_settings(bps: u32) -> Vec<(&'static str, Variant)> {
    let rate = i64::from(bps);
    vec![
        ("HevcUsage", Variant::int(1)), // ultra low latency; first, as above
        ("HevcQualityPreset", Variant::int(5)),
        ("HevcRateControlMethod", Variant::int(3)), // constant bit rate
        ("HevcTargetBitrate", Variant::int(rate)),
        ("HevcPeakBitrate", Variant::int(rate)),
        ("HevcVBVBufferSize", Variant::int(i64::from(vbv_bits(bps)))),
        ("HevcRateControlSkipFrameEnable", Variant::boolean(false)),
        ("HevcFillerDataEnable", Variant::boolean(false)),
        ("HevcEnforceHRD", Variant::boolean(true)),
        // There are no B-pictures to turn off. A key picture starts each
        // group of pictures.
        ("HevcGOPSize", Variant::int(i64::from(KEY_EVERY_FRAMES))),
        ("HevcGOPSPerIDR", Variant::int(1)),
        ("HevcSlicesPerFrame", Variant::int(1)),
        ("LowLatencyInternal", Variant::boolean(true)),
        ("HevcFrameRate", Variant::rate(RATE, 1)),
        ("HevcProfile", Variant::int(1)), // Main
        ("HevcTier", Variant::int(0)),    // Main
        // The colours are BT.601, limited range, as they come in: left to
        // itself the encoder calls those of large pictures BT.709.
        ("HevcNominalRange", Variant::boolean(false)),
        ("HevcInColorProfile", Variant::int(0)),
        ("HevcOutColorProfile", Variant::int(0)),
    ]
}

/// Sets a new encoder up, before it is started; whether it keeps long-term
/// references (only if `want_ltr`) and whether `QueryOutput` waits.
fn configure(
    component: &Object<ComponentTable>,
    codec: Codec,
    size: (u32, u32),
    bps: u32,
    want_ltr: bool,
) -> Result<(bool, bool)> {
    let names = names(codec);
    let table = match codec {
        Codec::H264 => settings(bps),
        Codec::Hevc => hevc_settings(bps),
    };
    for (name, value) in table {
        if let Err(error) = component.set(name, value) {
            // The ones that matter fail the whole encoder below (the
            // test pictures check what came out); others are optional.
            tracing::debug!("{error:#}");
        }
    }
    component.set(names.frame_size, Variant::size(size.0, size.1))?;
    if codec == Codec::H264 {
        // Baseline: the viewers' decoder takes nothing more.
        if component.set("Profile", Variant::int(256)).is_err() {
            component
                .set("Profile", Variant::int(66))
                .context("the encoder refuses the Baseline profile")?;
        }
        component.set("ProfileLevel", Variant::int(42))?;
        // Full range off: limited, like the CPU conversion.
        let _ = component.set("FullRangeColor", Variant::boolean(false));
    }
    let ltr = want_ltr
        && std::env::var_os("OVERLAN_PLAY_HW_LTR").is_none_or(|v| v != "0")
        && component.set(names.most_references, Variant::int(2)).is_ok()
        // The one every viewer confirmed stays while the other is marked.
        && component.set(names.reference_mode.0, Variant::int(names.reference_mode.1)).is_ok();
    // A floor for the quantizer: easy pictures are not sent at a finer
    // quality than the eye can tell, which would only make them bigger.
    if let Some(qp) = min_qp() {
        for name in names.min_qp {
            let _ = component.set(name, Variant::int(i64::from(qp)));
        }
    }
    let waits =
        component.has(names.query_timeout) && component.set(names.query_timeout, Variant::int(20)).is_ok();
    Ok((ltr, waits))
}

impl Amf {
    /// An H.264 encoder for `size` (even) pictures at `bps` bits per second on
    /// the first Radeon, if it passes the test pictures.
    pub(super) fn new(size: (u32, u32), bps: u32) -> Result<Self> {
        Self::checked(Codec::H264, size, bps)
    }

    /// The same for HEVC.
    pub(super) fn hevc(size: (u32, u32), bps: u32) -> Result<Self> {
        Self::checked(Codec::Hevc, size, bps)
    }

    fn checked(codec: Codec, size: (u32, u32), bps: u32) -> Result<Self> {
        let mut encoder = Self::open(codec, size, bps, true)?.tested()?;
        if encoder.ltr && !super::selftest::repairs_or_say(&mut encoder) {
            encoder = Self::open(codec, size, bps, false)?.tested()?;
        }
        // (The front end asks for a key picture when it takes an encoder over.
        // Asked for here as well, H.264's second picture is one too.)
        encoder.key_next = codec == Codec::H264;
        Ok(encoder)
    }

    /// One that nothing was checked of yet.
    pub(super) fn open(codec: Codec, size: (u32, u32), bps: u32, want_ltr: bool) -> Result<Self> {
        let card = gpu::card_of(super::backend::Vendor::Amd).context("no Radeon graphics card")?;
        let runtime = runtime()?;
        let names = names(codec);
        let (name, what) = match codec {
            Codec::H264 => (format!("AMD AMF ({})", card.name), "H.264"),
            Codec::Hevc => (format!("AMD AMF HEVC ({})", card.name), "HEVC"),
        };
        let device = Rc::new(Device::open(card)?);
        let converter = Converter::new(device.clone(), size)?;
        let mut context = std::ptr::null_mut();
        // SAFETY: the factory is the runtime's; the out-pointer is ours.
        check(
            unsafe { (runtime.table.create_context)(runtime.factory.as_ptr(), &raw mut context) },
            "cannot create the AMF context",
        )?;
        let context = Object::<ContextTable>::new(context, "context")?;
        // SAFETY: a live context.
        let context_guard = OnFail::new(|| unsafe {
            let _ = (context.table().terminate)(context.this());
        });
        // SAFETY: a live context; the device is a live Direct3D 11 device.
        check(
            unsafe { (context.table().init_dx11)(context.this(), device.device.as_raw(), DX11_0) },
            "AMF cannot use the Direct3D 11 device",
        )?;
        let mut component = std::ptr::null_mut();
        let id = wide(names.component);
        // SAFETY: as above; the name is terminated.
        check(
            unsafe {
                (runtime.table.create_component)(
                    runtime.factory.as_ptr(),
                    context.this(),
                    id.as_ptr(),
                    &raw mut component,
                )
            },
            &format!("cannot create the AMD {what} encoder"),
        )?;
        let component = Object::<ComponentTable>::new(component, "encoder")?;
        // SAFETY: a live encoder.
        let component_guard = OnFail::new(|| unsafe {
            let _ = (component.table().terminate)(component.this());
        });

        let (ltr, waits) = configure(&component, codec, size, bps, want_ltr)?;
        // SAFETY: a live encoder.
        check(
            unsafe {
                (component.table().init)(
                    component.this(),
                    SURFACE_NV12,
                    i32::try_from(size.0)?,
                    i32::try_from(size.1)?,
                )
            },
            &format!("cannot start the AMD {what} encoder"),
        )?;
        let header = component
            .get(names.header)
            .and_then(|v| v.as_interface())
            .map_or_else(Vec::new, |pointer| {
                // The buffer is owned by the property, not by this reference.
                // SAFETY: an `AMFBuffer` the encoder keeps alive.
                unsafe { buffer_bytes(pointer) }
            });
        tracing::debug!(encoder = %name, header = header.len(), ltr, waits, "AMD encoder set up");
        component_guard.disarm();
        context_guard.disarm();
        Ok(Self {
            codec,
            parts: Some(Parts {
                component,
                context,
                converter,
            }),
            name,
            size,
            header,
            pictures: 0,
            key_next: false,
            ltr,
            waits,
        })
    }

    fn tested(mut self) -> Result<Self> {
        super::selftest::shows_pictures(&mut self)?;
        Ok(self)
    }
}

/// The bytes of an `AMFBuffer`.
///
/// # Safety
///
/// `pointer` is a live `AMFBuffer`.
unsafe fn buffer_bytes(pointer: *mut c_void) -> Vec<u8> {
    // SAFETY: as promised: its table is a `DataTable`, and the native
    // pointer holds `get_size` bytes.
    unsafe {
        let table = &*(*pointer.cast::<Raw<DataTable>>()).table;
        let size = (table.get_size)(pointer);
        let data = (table.get_native)(pointer);
        // A null pointer or an absurd size is no buffer: nothing.
        let Some(length) = output_len(data.is_null(), size as u64, None) else {
            return Vec::new();
        };
        std::slice::from_raw_parts(data.cast::<u8>(), length).to_vec()
    }
}

impl HardwareEncoder for Amf {
    fn kind(&self) -> Kind {
        match self.codec {
            Codec::H264 => Kind::Amf,
            Codec::Hevc => Kind::AmfHevc,
        }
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
        let Some(parts) = &self.parts else { return false };
        let rate = i64::from(bps);
        let mut done = true;
        let values = [rate, rate, i64::from(vbv_bits(bps))];
        for (name, value) in names(self.codec).rate.into_iter().zip(values) {
            if let Err(error) = parts.component.set(name, Variant::int(value)) {
                tracing::warn!("{error:#}");
                done = false;
            }
        }
        done
    }

    fn encode_with(&mut self, pixels: &[u32], key: bool, step: Step) -> Result<(Vec<u8>, bool)> {
        let key = key || std::mem::take(&mut self.key_next);
        let wait = if self.pictures < FIRST_PICTURES {
            FIRST_WAIT
        } else {
            WAIT
        };
        let names = names(self.codec);
        let parts = self.parts.as_mut().context("the encoder is closed")?;
        // SAFETY: a live context; unlocked below whatever happens.
        unsafe { (parts.context.table().lock_dx11)(parts.context.this()) };
        let submitted = (|| -> Result<()> {
            let (texture, _) = parts.converter.convert(pixels)?;
            let mut surface = std::ptr::null_mut();
            // SAFETY: a live context and texture; the out-pointer is ours.
            check(
                unsafe {
                    (parts.context.table().create_surface_from_dx11)(
                        parts.context.this(),
                        texture.as_raw(),
                        &raw mut surface,
                        std::ptr::null_mut(),
                    )
                },
                "AMF cannot take the picture",
            )?;
            let surface = Object::<DataTable>::new(surface, "picture")?;
            // SAFETY: a live picture.
            unsafe {
                (surface.table().set_pts)(surface.this(), picture_time(self.pictures));
                (surface.table().set_duration)(surface.this(), picture_time(1));
            }
            if key {
                surface.set(names.picture_type, Variant::int(2))?; // IDR
                for name in names.insert_header {
                    surface.set(name, Variant::boolean(true))?;
                }
            }
            match (step, self.ltr) {
                (Step::Mark(slot), true) => {
                    surface.set(names.mark, Variant::int(i64::from(slot)))?;
                }
                (Step::Refer(slot), true) => {
                    surface.set(names.refer, Variant::int(1 << slot))?;
                }
                _ => {}
            }
            let started = Instant::now();
            loop {
                // SAFETY: a live encoder and picture.
                let code =
                    unsafe { (parts.component.table().submit_input)(parts.component.this(), surface.this()) };
                match code {
                    OK => return Ok(()),
                    INPUT_FULL if started.elapsed() < wait => std::thread::sleep(Duration::from_micros(300)),
                    code => return check(code, "the encoder refuses the picture"),
                }
            }
        })();
        // SAFETY: locked above.
        unsafe { (parts.context.table().unlock_dx11)(parts.context.this()) };
        submitted?;
        self.pictures += 1;

        let parts = self.parts.as_ref().context("the encoder is closed")?;
        let started = Instant::now();
        let data = loop {
            let mut data = std::ptr::null_mut();
            // SAFETY: a live encoder; the out-pointer is ours.
            let code =
                unsafe { (parts.component.table().query_output)(parts.component.this(), &raw mut data) };
            match code {
                OK if !data.is_null() => break Object::<DataTable>::new(data, "picture")?,
                OK | REPEAT => {
                    if started.elapsed() >= wait {
                        bail!("the encoder did not answer within {} ms", wait.as_millis());
                    }
                    if !self.waits {
                        std::thread::sleep(Duration::from_micros(200));
                    }
                }
                code => return check(code, "cannot take the encoded picture").map(|()| unreachable!()),
            }
        };
        // SAFETY: a live output; AMF output pictures are buffers.
        let (kind, bytes) = unsafe {
            (
                (data.table().get_data_type)(data.this()),
                buffer_bytes(data.this()),
            )
        };
        if kind != DATA_BUFFER || bytes.is_empty() {
            bail!("the encoder gave no bitstream");
        }
        ready(self.codec, bytes, key, false, &self.header)
    }
}

impl Drop for Amf {
    fn drop(&mut self) {
        if let Some(parts) = self.parts.take() {
            deferred(parts, |parts| {
                // SAFETY: live objects; the encoder first, then its context.
                unsafe {
                    let _ = (parts.component.table().terminate)(parts.component.this());
                    let _ = (parts.context.table().terminate)(parts.context.this());
                }
                drop(parts);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variants_have_the_headers_layout() {
        assert_eq!(size_of::<Variant>(), 24);
        assert_eq!(std::mem::offset_of!(Variant, value), 8);
        let rate = Variant::rate(60, 1);
        assert_eq!(rate.value[0], 0x0000_0001_0000_003c);
        assert_eq!(Variant::int(-1).as_int(), Some(-1));
        assert_eq!(Variant::boolean(true).value[0], 1);
    }

    #[test]
    fn tables_have_the_headers_layout() {
        let slot = size_of::<usize>();
        // The property functions every interface starts with.
        assert_eq!(size_of::<Storage>(), 13 * slot);
        // AMFContext: Terminate is entry 13, InitDX11 18, the DX11 locks 20
        // and 21, CreateSurfaceFromDX11Native 49.
        assert_eq!(std::mem::offset_of!(ContextTable, terminate), 13 * slot);
        assert_eq!(std::mem::offset_of!(ContextTable, init_dx11), 18 * slot);
        assert_eq!(std::mem::offset_of!(ContextTable, lock_dx11), 20 * slot);
        assert_eq!(std::mem::offset_of!(ContextTable, unlock_dx11), 21 * slot);
        assert_eq!(
            std::mem::offset_of!(ContextTable, create_surface_from_dx11),
            49 * slot
        );
        // AMFComponent: Init is 17, Terminate 19, SubmitInput 22, QueryOutput 23.
        assert_eq!(std::mem::offset_of!(ComponentTable, init), 17 * slot);
        assert_eq!(std::mem::offset_of!(ComponentTable, terminate), 19 * slot);
        assert_eq!(std::mem::offset_of!(ComponentTable, submit_input), 22 * slot);
        assert_eq!(std::mem::offset_of!(ComponentTable, query_output), 23 * slot);
        // AMFData: GetDataType is 17, SetPts 19; AMFBuffer: GetSize 24, GetNative 25.
        assert_eq!(std::mem::offset_of!(DataTable, get_data_type), 17 * slot);
        assert_eq!(std::mem::offset_of!(DataTable, set_pts), 19 * slot);
        assert_eq!(std::mem::offset_of!(DataTable, get_size), 24 * slot);
        assert_eq!(std::mem::offset_of!(DataTable, get_native), 25 * slot);
    }

    #[test]
    fn results_have_names() {
        assert_eq!(code_name(0), "AMF_OK");
        assert_eq!(code_name(24), "AMF_REPEAT");
        assert_eq!(code_name(25), "AMF_INPUT_FULL");
        assert_eq!(code_name(36), "AMF_ENCODER_NOT_PRESENT");
        assert_eq!(code_name(9999), "an unknown AMF result");
        let error = check(10, "usage").map_err(|error| error.to_string());
        assert_eq!(error, Err("usage: AMF_NOT_SUPPORTED (10)".to_owned()));
        assert!(check(0, "usage").is_ok());
    }

    #[test]
    fn the_settings_ask_for_a_low_latency_stream() {
        let table = settings(2_500_000);
        let value = |name: &str| {
            table
                .iter()
                .find(|(n, _)| *n == name)
                .and_then(|(_, v)| v.as_int())
        };
        // Ultra low latency, constant bit rate, no B-pictures.
        assert_eq!(value("Usage"), Some(1));
        assert_eq!(value("RateControlMethod"), Some(1));
        assert_eq!(value("BPicturesPattern"), Some(0));
        assert_eq!(value("TargetBitrate"), Some(2_500_000));
        assert_eq!(value("PeakBitrate"), Some(2_500_000));
        // Usage comes first (it resets the rest).
        assert_eq!(table[0].0, "Usage");
        // Frame skipping is off: one picture out for each in.
        let skip = table
            .iter()
            .find(|(n, _)| *n == "RateControlSkipFrameEnable")
            .map(|(_, v)| v.value[0]);
        assert_eq!(skip, Some(0));
    }

    /// The numbers are those of AMD's `VideoEncoderHEVC.h`.
    #[test]
    fn the_hevc_settings_ask_for_the_same_stream_in_their_own_values() {
        let table = hevc_settings(2_500_000);
        let value = |name: &str| table.iter().find(|(n, _)| *n == name).map(|(_, v)| v.value[0]);
        assert_eq!(table[0].0, "HevcUsage");
        assert_eq!(value("HevcUsage"), Some(1), "ultra low latency");
        assert_eq!(value("HevcRateControlMethod"), Some(3), "constant bit rate");
        assert_eq!(value("HevcQualityPreset"), Some(5), "balanced");
        assert_eq!(value("HevcProfile"), Some(1), "Main");
        for name in HEVC.rate {
            assert!(value(name).is_some(), "{name}");
        }
        assert_eq!(value(HEVC.rate[0]), Some(2_500_000));
        assert_eq!(value("HevcRateControlSkipFrameEnable"), Some(0));
        assert_eq!(value("HevcFillerDataEnable"), Some(0));
        assert_eq!(value("HevcNominalRange"), Some(0), "limited range");
        assert_eq!(value("HevcOutColorProfile"), Some(0), "BT.601");
    }
}
