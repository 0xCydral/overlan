//! Pictures handed over by the shared program itself (Overlan's Ryubing
//! build, see `third_party/ryubing/README.md`), instead of captured from its
//! window: no compositor step, no dependence on the window being visible.
//!
//! The program is told a secret name (`--overlan-frames <name>`). It
//! announces over the controls connection ([`super::pads`]) how the pictures
//! come ([`Setup`]) and then, for each picture, fills a slot of a
//! shared-memory block named after the secret and sets an event:
//!
//! * [`Mode::Texture`]: the slots are GPU textures. This side creates them
//!   as Direct3D 11 shared textures on the program's GPU (found by the LUID in
//!   its announcement), passes their NT handles to the program
//!   ([`texture_record`]), which imports them into Vulkan (every desktop GPU
//!   can import Direct3D 11 textures; few can export them) and blits each
//!   picture straight into one. Then the textures are copied for the encoder.
//! * [`Mode::Pixels`]: the slots hold the pixels (`B8G8R8A8`) in the block.
//!
//! The block's header says which slot is the newest, how big its picture is
//! and when the program presented it (`QueryPerformanceCounter` ticks, the
//! same clock in both processes), so the latency is measured from the
//! program's own `Present`. Layout (little endian), see `OverlanFrames.cs`:
//!
//! | offset | meaning                                                  |
//! |--------|----------------------------------------------------------|
//! | 0      | `"OLFR"`, `u32` version (1), mode, slots, max width, max height |
//! | 24     | `u64` clock frequency, `u64` newest sequence number     |
//! | 40     | `u32` newest slot, `u32` slot being read (this side writes it) |
//! | 64 + 64 × slot | `u64` sequence (0 while written), width, height, stride (`u32`), `u32`, present ticks, ready ticks, pixel offset (`u64`) |

use std::fmt;

/// `"OLFR"`, little endian.
const MAGIC: u32 = 0x5246_4C4F;
const VERSION: u32 = 1;
const HEADER: usize = 4096;
const SLOT_HEADERS: usize = 64;
const SLOT_HEADER: usize = 64;
const MAX_SLOTS: usize = 8;
const OFFSET_FREQUENCY: usize = 24;
const OFFSET_LATEST_SEQ: usize = 32;
const OFFSET_LATEST_SLOT: usize = 40;
const OFFSET_READING: usize = 44;
/// No slot is being read.
pub(crate) const NO_SLOT: u32 = 0xFFFF_FFFF;
/// `DXGI_FORMAT_B8G8R8A8_UNORM`.
pub(crate) const DXGI_B8G8R8A8: u32 = 87;
/// The biggest picture a block may carry.
const LIMIT: u32 = 4096;

/// Control messages of the program (after the controls hello of version 2).
pub(crate) const MESSAGE_SETUP: u8 = 1;
pub(crate) const MESSAGE_STOPPED: u8 = 2;
/// Commands to the program: records of the controls connection whose
/// player number is 0.
pub(crate) const COMMAND_USE_PIXELS: u8 = 1;
pub(crate) const COMMAND_STOP: u8 = 2;
/// A texture for a slot: byte 2 is the slot, bytes 8 to 15 the NT handle
/// (a number valid in the program's process).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const COMMAND_TEXTURE: u8 = 3;

/// The command record that gives the program the texture of `slot`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn texture_record(slot: usize, handle: u64) -> [u8; 16] {
    let mut record = [0u8; 16];
    record[1] = COMMAND_TEXTURE;
    record[2] = u8::try_from(slot).unwrap_or(u8::MAX);
    record[8..16].copy_from_slice(&handle.to_le_bytes());
    record
}

/// How the program hands the pictures over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Texture,
    Pixels,
}

/// The program's announcement of how pictures come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Setup {
    pub(crate) mode: Mode,
    pub(crate) slots: usize,
    /// The GPU the textures live on.
    pub(crate) luid: Option<[u8; 8]>,
    pub(crate) max: (u32, u32),
    /// The program's process id (the handles are its own).
    pub(crate) pid: u32,
    pub(crate) format: u32,
    /// Part of the shared names: a new setup of the same program has a new one.
    pub(crate) generation: u32,
}

/// A message of the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Message {
    Setup(Setup),
    /// The program will hand over no more pictures.
    Stopped,
}

/// A message that cannot be understood: the connection is not trusted
/// for pictures any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Malformed(&'static str);

impl fmt::Display for Malformed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "malformed frame message: {}", self.0)
    }
}

impl std::error::Error for Malformed {}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

impl Setup {
    /// Reads a setup payload; `None` if it makes no sense.
    pub(crate) fn parse(payload: &[u8]) -> Option<Self> {
        let mode = match *payload.first()? {
            1 => Mode::Texture,
            2 => Mode::Pixels,
            _ => return None,
        };
        let slots = usize::from(*payload.get(2)?);
        if !(2..=MAX_SLOTS).contains(&slots) {
            return None;
        }
        let luid = if *payload.get(3)? == 1 {
            Some(<[u8; 8]>::try_from(payload.get(16..24)?).ok()?)
        } else {
            None
        };
        let max = (u32_at(payload, 4)?, u32_at(payload, 8)?);
        if max.0 == 0 || max.1 == 0 || max.0 > LIMIT || max.1 > LIMIT {
            return None;
        }
        Some(Self {
            mode,
            slots,
            luid,
            max,
            pid: u32_at(payload, 12)?,
            format: u32_at(payload, 24)?,
            generation: u32_at(payload, 28)?,
        })
    }

    #[cfg(test)]
    fn to_payload(&self) -> Vec<u8> {
        let mut payload = vec![0u8; 32];
        payload[0] = if self.mode == Mode::Texture { 1 } else { 2 };
        payload[2] = u8::try_from(self.slots).unwrap_or(0);
        if let Some(luid) = self.luid {
            payload[3] = 1;
            payload[16..24].copy_from_slice(&luid);
        }
        payload[4..8].copy_from_slice(&self.max.0.to_le_bytes());
        payload[8..12].copy_from_slice(&self.max.1.to_le_bytes());
        payload[12..16].copy_from_slice(&self.pid.to_le_bytes());
        payload[24..28].copy_from_slice(&self.format.to_le_bytes());
        payload[28..32].copy_from_slice(&self.generation.to_le_bytes());
        payload
    }
}

/// Cuts the program's byte stream into messages: type (`u8`), reserved
/// (`u8`), payload length (`u16` LE), payload.
#[derive(Debug, Default)]
pub(crate) struct Messages {
    buffer: Vec<u8>,
}

impl Messages {
    pub(crate) fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// The next complete message, if any. Messages of a kind not known
    /// are skipped (a newer program may say more).
    pub(crate) fn next(&mut self) -> Result<Option<Message>, Malformed> {
        loop {
            if self.buffer.len() < 4 {
                return Ok(None);
            }
            let len = usize::from(u16::from_le_bytes([self.buffer[2], self.buffer[3]]));
            if self.buffer.len() < 4 + len {
                return Ok(None);
            }
            let kind = self.buffer[0];
            let payload: Vec<u8> = self.buffer[4..4 + len].to_vec();
            self.buffer.drain(..4 + len);
            match kind {
                MESSAGE_SETUP => {
                    return Setup::parse(&payload)
                        .map(|setup| Some(Message::Setup(setup)))
                        .ok_or(Malformed("setup"));
                }
                MESSAGE_STOPPED => return Ok(Some(Message::Stopped)),
                _ => {}
            }
        }
    }
}

/// The program's name for the block and event: `Local\olf-<secret>-<gen>`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn block_name(secret: &str, generation: u32) -> String {
    format!("Local\\olf-{secret}-{generation}")
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn event_name(secret: &str, generation: u32) -> String {
    format!("Local\\olf-{secret}-ev-{generation}")
}

/// One picture in a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Slot {
    pub(crate) index: usize,
    pub(crate) sequence: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) stride: u32,
    /// When the program presented the picture (clock ticks).
    pub(crate) present: i64,
    /// When the picture was complete in its slot (clock ticks).
    pub(crate) ready: i64,
    pixels: u64,
}

/// The shared block, read through a pointer so it can be a mapped view or,
/// in tests, a buffer.
#[derive(Debug)]
pub(crate) struct Block {
    base: *mut u8,
    len: usize,
    mode: Mode,
    slots: usize,
    max: (u32, u32),
    frequency: i64,
}

// SAFETY: the block is only read and the reading slot written through
// atomics; the pointer stays valid as long as the `Block` is (its owner
// holds the mapping).
#[allow(unsafe_code)]
unsafe impl Send for Block {}

#[allow(unsafe_code)] // reads of shared memory
impl Block {
    /// Wraps the memory at `base`.
    ///
    /// # Safety
    /// `base` must point to `len` bytes that stay valid and mapped for as
    /// long as the block is used, 8-byte aligned.
    pub(crate) unsafe fn new(base: *mut u8, len: usize, setup: &Setup) -> Result<Self, Malformed> {
        let mut block = Self {
            base,
            len,
            mode: setup.mode,
            slots: setup.slots,
            max: setup.max,
            frequency: 0,
        };
        if len < HEADER {
            return Err(Malformed("block too small"));
        }
        let word = |at: usize| block.read_u32(at);
        if word(0) != MAGIC || word(4) != VERSION {
            return Err(Malformed("not a frame block"));
        }
        let mode = match word(8) {
            1 => Mode::Texture,
            2 => Mode::Pixels,
            _ => return Err(Malformed("mode")),
        };
        if mode != setup.mode || word(12) as usize != setup.slots || (word(16), word(20)) != setup.max {
            return Err(Malformed("block disagrees with the setup"));
        }
        let frequency = i64::from_le_bytes(block.read_u64(OFFSET_FREQUENCY).to_le_bytes());
        if frequency <= 0 {
            return Err(Malformed("clock"));
        }
        if mode == Mode::Pixels {
            let needed = HEADER + setup.slots * (setup.max.0 as usize) * (setup.max.1 as usize) * 4;
            if len < needed {
                return Err(Malformed("pixel area too small"));
            }
        }
        block.frequency = frequency;
        Ok(block)
    }

    pub(crate) fn frequency(&self) -> i64 {
        self.frequency
    }

    #[allow(clippy::cast_ptr_alignment)] // the mapping is page aligned, so are the offsets
    fn read_u32(&self, at: usize) -> u32 {
        // SAFETY: callers keep `at + 4` inside the block (the constants and
        // `slot` guarantee it); volatile because the program writes it.
        unsafe { self.base.add(at).cast::<u32>().read_volatile() }
    }

    #[allow(clippy::cast_ptr_alignment)]
    fn read_u64(&self, at: usize) -> u64 {
        // SAFETY: as above, 8-byte aligned offsets.
        unsafe { self.base.add(at).cast::<u64>().read_volatile() }
    }

    /// The newest picture, if one was published.
    pub(crate) fn latest(&self) -> Option<Slot> {
        let sequence = self.read_u64(OFFSET_LATEST_SEQ);
        if sequence == 0 {
            return None;
        }
        let index = self.read_u32(OFFSET_LATEST_SLOT) as usize;
        let slot = self.slot(index)?;
        // The slot may have been taken for a newer picture since.
        (slot.sequence >= sequence).then_some(slot)
    }

    /// The header of a slot, if it holds a sane, complete picture.
    pub(crate) fn slot(&self, index: usize) -> Option<Slot> {
        if index >= self.slots {
            return None;
        }
        let at = SLOT_HEADERS + index * SLOT_HEADER;
        let sequence = self.read_u64(at);
        let (width, height, stride) = (
            self.read_u32(at + 8),
            self.read_u32(at + 12),
            self.read_u32(at + 16),
        );
        if sequence == 0
            || width < 2
            || height < 2
            || width > self.max.0
            || height > self.max.1
            || u64::from(stride) < u64::from(width) * 4
        {
            return None;
        }
        let pixels = self.read_u64(at + 40);
        if self.mode == Mode::Pixels {
            let end = pixels.checked_add(u64::from(stride) * u64::from(height))?;
            if pixels < HEADER as u64 || end > self.len as u64 {
                return None;
            }
        }
        Some(Slot {
            index,
            sequence,
            width,
            height,
            stride,
            present: i64::from_le_bytes(self.read_u64(at + 24).to_le_bytes()),
            ready: i64::from_le_bytes(self.read_u64(at + 32).to_le_bytes()),
            pixels,
        })
    }

    /// Says which slot is being read (the program keeps off it).
    pub(crate) fn set_reading(&self, slot: Option<usize>) {
        let value = slot.map_or(NO_SLOT, |s| u32::try_from(s).unwrap_or(NO_SLOT));
        // SAFETY: offset 44 is 4-byte aligned inside the header.
        let reading = unsafe { std::sync::atomic::AtomicU32::from_ptr(self.base.add(OFFSET_READING).cast()) };
        reading.store(value, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether `slot` still holds the picture it held (nobody started
    /// overwriting it).
    pub(crate) fn still(&self, slot: &Slot) -> bool {
        std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
        self.read_u64(SLOT_HEADERS + slot.index * SLOT_HEADER) == slot.sequence
    }

    /// Copies a pixel-mode picture out as `0x00RRGGBB`, into `pixels`.
    /// `false` if the slot was overwritten meanwhile.
    pub(crate) fn read_pixels(&self, slot: &Slot, pixels: &mut Vec<u32>) -> bool {
        if self.mode != Mode::Pixels {
            return false;
        }
        let (width, height) = (slot.width as usize, slot.height as usize);
        pixels.clear();
        pixels.reserve(width * height);
        for row in 0..height {
            let at = usize::try_from(slot.pixels).unwrap_or(usize::MAX) + row * slot.stride as usize;
            // SAFETY: `slot()` checked that all rows lie inside the block;
            // rows start 4-byte aligned (the stride is a multiple of 4).
            #[allow(clippy::cast_ptr_alignment)]
            let line = unsafe { std::slice::from_raw_parts(self.base.add(at).cast::<u32>(), width) };
            pixels.extend(line.iter().map(|p| p & 0x00FF_FFFF));
        }
        self.still(slot)
    }
}

#[cfg(windows)]
pub(crate) use source::Frames;

#[cfg(windows)]
mod source {
    #![allow(unsafe_code)] // Windows APIs and shared memory

    use std::time::{Duration, Instant};

    use anyhow::{Context, Result, bail};
    use windows::Win32::Foundation::{
        CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HMODULE, WAIT_OBJECT_0,
    };
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_READ,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
        D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION,
        D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device,
        ID3D11DeviceContext, ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory1, IDXGIResource1};
    use windows::Win32::System::Memory::{
        FILE_MAP_ALL_ACCESS, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
        OpenFileMappingW, UnmapViewOfFile, VirtualQuery,
    };
    use windows::Win32::System::Performance::QueryPerformanceCounter;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
    };
    use windows::core::{Interface, PCWSTR};

    use super::{Block, DXGI_B8G8R8A8, Mode, Setup, Slot, block_name, event_name, texture_record};
    use crate::libretro::host::Frame;
    use crate::share::external::capture::Captured;

    /// `DXGI_SHARED_RESOURCE_READ | DXGI_SHARED_RESOURCE_WRITE`.
    const DXGI_SHARED_RESOURCE_READ_WRITE: u32 = 0x8000_0001;

    /// A handle that is closed on drop.
    struct Owned(HANDLE);

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: a handle this struct owns.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    struct Gpu {
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        textures: Vec<ID3D11Texture2D>,
        staging: Option<(ID3D11Texture2D, (u32, u32))>,
    }

    // SAFETY: the device is free-threaded; the context is used by one
    // thread at a time (the sharing loop owns `Frames`).
    unsafe impl Send for Gpu {}

    /// The program's pictures, as they arrive.
    pub(crate) struct Frames {
        view: MEMORY_MAPPED_VIEW_ADDRESS,
        _mapping: Owned,
        event: Owned,
        block: Block,
        gpu: Option<Gpu>,
        last: u64,
        mode: Mode,
    }

    // SAFETY: the view and handles are only used through `&mut self`.
    unsafe impl Send for Frames {}

    impl std::fmt::Debug for Frames {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Frames")
                .field("mode", &self.mode)
                .finish_non_exhaustive()
        }
    }

    impl Drop for Frames {
        fn drop(&mut self) {
            // The program must not wait for a slot nobody reads.
            self.block.set_reading(None);
            // SAFETY: the view this struct mapped.
            let _ = unsafe { UnmapViewOfFile(self.view) };
        }
    }

    fn now_ticks() -> i64 {
        let mut ticks = 0;
        // SAFETY: an out-pointer to a local.
        let _ = unsafe { QueryPerformanceCounter(&raw mut ticks) };
        ticks
    }

    fn ticks_to_duration(ticks: i64, frequency: i64) -> Duration {
        let ticks = u128::try_from(ticks.max(0)).unwrap_or(0);
        let nanos = ticks * 1_000_000_000 / u128::try_from(frequency.max(1)).unwrap_or(1);
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }

    impl Frames {
        pub(crate) fn mode(&self) -> Mode {
            self.mode
        }

        /// Clock ticks per second (the program's and this side's clock).
        pub(crate) fn frequency(&self) -> i64 {
            self.block.frequency()
        }

        /// The clock, now.
        pub(crate) fn now() -> i64 {
            now_ticks()
        }

        /// Opens what the program announced. `program` is the program's
        /// process (the textures' handles are duplicated into it). Returns
        /// the command records that give the program its textures.
        pub(crate) fn open(secret: &str, setup: &Setup, program: HANDLE) -> Result<(Self, Vec<[u8; 16]>)> {
            let name = wide(&block_name(secret, setup.generation));
            // SAFETY: a valid, terminated name.
            let mapping = Owned(
                unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, PCWSTR(name.as_ptr())) }
                    .context("cannot open the program's frame block")?,
            );
            // SAFETY: a mapping we just opened.
            let view = unsafe { MapViewOfFile(mapping.0, FILE_MAP_ALL_ACCESS, 0, 0, 0) };
            if view.Value.is_null() {
                bail!("cannot map the program's frame block");
            }
            let opened = Self::open_mapped(secret, setup, program, view, mapping);
            if opened.is_err() {
                // SAFETY: just mapped.
                let _ = unsafe { UnmapViewOfFile(view) };
            }
            opened
        }

        fn open_mapped(
            secret: &str,
            setup: &Setup,
            program: HANDLE,
            view: MEMORY_MAPPED_VIEW_ADDRESS,
            mapping: Owned,
        ) -> Result<(Self, Vec<[u8; 16]>)> {
            let mut info = MEMORY_BASIC_INFORMATION::default();
            // SAFETY: querying the view just mapped.
            let queried = unsafe {
                VirtualQuery(
                    Some(view.Value),
                    &raw mut info,
                    size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            };
            if queried == 0 {
                bail!("cannot size the program's frame block");
            }
            // SAFETY: a mapped view of `RegionSize` bytes, page aligned.
            let block = unsafe { Block::new(view.Value.cast(), info.RegionSize, setup) }?;
            let event_name = wide(&event_name(secret, setup.generation));
            // SAFETY: a valid, terminated name.
            let event = Owned(
                unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(event_name.as_ptr())) }
                    .context("cannot open the program's frame event")?,
            );
            let (gpu, records) = if setup.mode == Mode::Texture {
                let (gpu, records) = Gpu::open(setup, program)?;
                (Some(gpu), records)
            } else {
                (None, Vec::new())
            };
            Ok((
                Self {
                    view,
                    _mapping: mapping,
                    event,
                    block,
                    gpu,
                    last: 0,
                    mode: setup.mode,
                },
                records,
            ))
        }

        /// Waits up to `wait` for a new picture and returns it.
        pub(crate) fn next(&mut self, wait: Duration) -> Option<Captured> {
            let millis = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
            // SAFETY: a handle this struct owns.
            let signalled = unsafe { WaitForSingleObject(self.event.0, millis) } == WAIT_OBJECT_0;
            // The event may belong to a picture taken already, or come
            // late: the block says what is new.
            let slot = self.block.latest().filter(|slot| slot.sequence > self.last);
            if !signalled && slot.is_none() {
                return None;
            }
            let slot = slot?;
            let start = Instant::now();
            self.block.set_reading(Some(slot.index));
            let frame = if self.block.still(&slot) {
                self.copy(&slot)
            } else {
                None
            };
            self.block.set_reading(None);
            let frame = frame?;
            self.last = slot.sequence;
            let copy = start.elapsed();
            let frequency = self.block.frequency();
            let age = ticks_to_duration(now_ticks() - slot.present, frequency);
            Some(Captured {
                frame,
                // The picture counts from the program's present.
                arrived: Instant::now().checked_sub(age).unwrap_or(start),
                copy,
                age: Some(age),
                fork: Some(ticks_to_duration(slot.ready - slot.present, frequency)),
                present: Some(slot.present),
                composed: None,
            })
        }

        fn copy(&mut self, slot: &Slot) -> Option<Frame> {
            if let Some(gpu) = &mut self.gpu {
                return gpu
                    .read(slot)
                    .inspect_err(|error| tracing::debug!(%error, "cannot read a shared picture"))
                    .ok();
            }
            let mut pixels = Vec::new();
            self.block.read_pixels(slot, &mut pixels).then_some(Frame {
                width: slot.width,
                height: slot.height,
                pixels,
            })
        }
    }

    impl Gpu {
        fn open(setup: &Setup, program: HANDLE) -> Result<(Self, Vec<[u8; 16]>)> {
            if setup.format != DXGI_B8G8R8A8 {
                bail!(
                    "the program's textures have a format ({}) this side does not read",
                    setup.format
                );
            }
            let adapter = find_adapter(setup.luid)?;
            let mut device = None;
            let mut context = None;
            // SAFETY: out-pointers to our own options.
            unsafe {
                D3D11CreateDevice(
                    adapter.as_ref(),
                    if adapter.is_some() {
                        D3D_DRIVER_TYPE_UNKNOWN
                    } else {
                        windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE
                    },
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&raw mut device),
                    None,
                    Some(&raw mut context),
                )
            }
            .context("cannot use the program's graphics card")?;
            let device = device.context("no Direct3D device")?;
            let context = context.context("no Direct3D context")?;
            let desc = D3D11_TEXTURE2D_DESC {
                Width: setup.max.0,
                Height: setup.max.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0) as u32,
            };
            let mut textures = Vec::new();
            let mut records = Vec::new();
            for slot in 0..setup.slots {
                let mut texture = None;
                // SAFETY: a valid description, our own out-pointer.
                unsafe { device.CreateTexture2D(&raw const desc, None, Some(&raw mut texture)) }
                    .context("cannot create a shared texture")?;
                let texture = texture.context("no shared texture")?;
                let resource: IDXGIResource1 = texture.cast().context("the texture cannot be shared")?;
                // SAFETY: a shareable resource; an unnamed handle for the program only.
                let mine = Owned(
                    unsafe {
                        resource.CreateSharedHandle(None, DXGI_SHARED_RESOURCE_READ_WRITE, PCWSTR::null())
                    }
                    .context("cannot share a texture")?,
                );
                let mut theirs = HANDLE::default();
                // SAFETY: gives the program we started its own copy of the handle.
                unsafe {
                    DuplicateHandle(
                        GetCurrentProcess(),
                        mine.0,
                        program,
                        &raw mut theirs,
                        0,
                        false,
                        DUPLICATE_SAME_ACCESS,
                    )
                }
                .context("cannot give a texture to the program")?;
                records.push(texture_record(slot, theirs.0 as usize as u64));
                textures.push(texture);
            }
            tracing::info!(slots = textures.len(), "created shared textures for the program");
            Ok((
                Self {
                    device,
                    context,
                    textures,
                    staging: None,
                },
                records,
            ))
        }

        fn staging(&mut self, size: (u32, u32)) -> Result<ID3D11Texture2D> {
            if let Some((texture, made)) = &self.staging
                && *made == size
            {
                return Ok(texture.clone());
            }
            let desc = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut texture = None;
            // SAFETY: a valid description, our own out-pointer.
            unsafe {
                self.device
                    .CreateTexture2D(&raw const desc, None, Some(&raw mut texture))
            }?;
            let texture = texture.context("no staging texture")?;
            self.staging = Some((texture.clone(), size));
            Ok(texture)
        }

        /// Copies the slot's picture to memory.
        fn read(&mut self, slot: &Slot) -> Result<Frame> {
            let source = self.textures.get(slot.index).context("no such slot")?.clone();
            let staging = self.staging((slot.width, slot.height))?;
            let region = D3D11_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: slot.width,
                bottom: slot.height,
                back: 1,
            };
            // SAFETY: both textures exist, the box lies inside the source.
            unsafe {
                self.context
                    .CopySubresourceRegion(&staging, 0, 0, 0, 0, &source, 0, Some(&raw const region));
            }
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            // SAFETY: a CPU-readable texture, unmapped below.
            unsafe {
                self.context
                    .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))
            }?;
            let (w, h) = (slot.width as usize, slot.height as usize);
            let pitch = mapped.RowPitch as usize;
            let mut pixels = Vec::with_capacity(w * h);
            for row in 0..h {
                // SAFETY: each row of the mapped texture holds `w` BGRA pixels
                // (0xAARRGGBB as little-endian u32), rows are 4-byte aligned.
                #[allow(clippy::cast_ptr_alignment)]
                let line = unsafe {
                    std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(row * pitch).cast::<u32>(), w)
                };
                pixels.extend(line.iter().map(|p| p & 0x00FF_FFFF));
            }
            // SAFETY: mapped above.
            unsafe { self.context.Unmap(&staging, 0) };
            Ok(Frame {
                width: slot.width,
                height: slot.height,
                pixels,
            })
        }
    }

    /// The adapter with the given LUID (the default one when none is given).
    fn find_adapter(luid: Option<[u8; 8]>) -> Result<Option<IDXGIAdapter>> {
        let Some(luid) = luid else {
            return Ok(None);
        };
        let low = u32::from_le_bytes([luid[0], luid[1], luid[2], luid[3]]);
        let high = i32::from_le_bytes([luid[4], luid[5], luid[6], luid[7]]);
        // SAFETY: plain factory creation.
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.context("no DXGI factory")?;
        let mut index = 0;
        // SAFETY: enumerating adapters until the factory runs out.
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(index) } {
            // SAFETY: a valid adapter.
            let desc = unsafe { adapter.GetDesc1() }?;
            if desc.AdapterLuid.LowPart == low && desc.AdapterLuid.HighPart == high {
                return Ok(Some(adapter.cast()?));
            }
            index += 1;
        }
        bail!("the program's graphics card is not among this PC's adapters")
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)] // a failed expectation is the test failing
    use super::*;

    fn setup(mode: Mode) -> Setup {
        Setup {
            mode,
            slots: 4,
            luid: Some([1, 2, 3, 4, 5, 6, 7, 8]),
            max: (1280, 720),
            pid: 4242,
            format: DXGI_B8G8R8A8,
            generation: 3,
        }
    }

    fn message(kind: u8, payload: &[u8]) -> Vec<u8> {
        let mut bytes = vec![kind, 0];
        bytes.extend_from_slice(&u16::try_from(payload.len()).unwrap_or(0).to_le_bytes());
        bytes.extend_from_slice(payload);
        bytes
    }

    #[test]
    fn a_setup_survives_the_wire() {
        for mode in [Mode::Texture, Mode::Pixels] {
            let setup = setup(mode);
            assert_eq!(Setup::parse(&setup.to_payload()), Some(setup));
        }
    }

    #[test]
    fn nonsense_setups_are_refused() {
        let good = setup(Mode::Texture).to_payload();
        for (at, value) in [(0, 9), (2, 1), (2, 200)] {
            let mut bad = good.clone();
            bad[at] = value;
            assert_eq!(Setup::parse(&bad), None, "byte {at} = {value}");
        }
        // Cut short, sizes absurd.
        assert_eq!(Setup::parse(&good[..20]), None);
        let mut huge = good.clone();
        huge[4..8].copy_from_slice(&100_000u32.to_le_bytes());
        assert_eq!(Setup::parse(&huge), None);
        assert_eq!(Setup::parse(&[]), None);
    }

    #[test]
    fn messages_are_cut_from_the_stream() {
        let setup = setup(Mode::Pixels);
        let mut wire = message(MESSAGE_SETUP, &setup.to_payload());
        wire.extend(message(77, b"from the future"));
        wire.extend(message(MESSAGE_STOPPED, &[]));
        let mut messages = Messages::default();
        // Fed byte by byte: nothing comes out early.
        for &byte in &wire[..wire.len() - 1] {
            messages.push(&[byte]);
        }
        assert_eq!(messages.next(), Ok(Some(Message::Setup(setup))));
        assert_eq!(messages.next(), Ok(None));
        messages.push(&wire[wire.len() - 1..]);
        assert_eq!(messages.next(), Ok(Some(Message::Stopped)));
        assert_eq!(messages.next(), Ok(None));
    }

    #[test]
    fn a_bad_setup_is_reported() {
        let mut messages = Messages::default();
        messages.push(&message(MESSAGE_SETUP, &[1, 2, 3]));
        assert_eq!(messages.next(), Err(Malformed("setup")));
    }

    #[test]
    fn a_texture_goes_to_the_program_in_one_record() {
        let record = texture_record(2, 0x1234_5678_9ABC);
        assert_eq!(record[..3], [0, COMMAND_TEXTURE, 2]);
        assert_eq!(
            u64::from_le_bytes(record[8..16].try_into().expect("8 bytes")),
            0x1234_5678_9ABC
        );
        assert_eq!(record[3..8], [0; 5]);
    }

    #[test]
    fn names_follow_the_secret() {
        assert_eq!(block_name("ab12", 3), r"Local\olf-ab12-3");
        assert_eq!(event_name("ab12", 3), r"Local\olf-ab12-ev-3");
    }

    /// A block as the program writes it, in a buffer.
    struct Written {
        memory: Vec<u64>,
        setup: Setup,
    }

    impl Written {
        fn new(setup: Setup) -> Self {
            let pixels = if setup.mode == Mode::Pixels {
                setup.slots * 1280 * 720 * 4
            } else {
                0
            };
            let mut written = Self {
                memory: vec![0; (HEADER + pixels).div_ceil(8)],
                setup,
            };
            written.u32(0, MAGIC);
            written.u32(4, VERSION);
            written.u32(8, if written.setup.mode == Mode::Texture { 1 } else { 2 });
            written.u32(12, u32::try_from(written.setup.slots).unwrap_or(0));
            written.u32(16, 1280);
            written.u32(20, 720);
            written.u64(OFFSET_FREQUENCY, 10_000_000);
            written.u32(OFFSET_LATEST_SLOT, NO_SLOT);
            written.u32(OFFSET_READING, NO_SLOT);
            for slot in 0..written.setup.slots {
                let at = HEADER + slot * 1280 * 720 * 4;
                written.u64(SLOT_HEADERS + slot * SLOT_HEADER + 40, at as u64);
            }
            written
        }

        #[allow(unsafe_code)]
        fn bytes(&mut self) -> &mut [u8] {
            let len = self.memory.len() * 8;
            // SAFETY: the same memory seen as bytes.
            unsafe { std::slice::from_raw_parts_mut(self.memory.as_mut_ptr().cast(), len) }
        }

        fn u32(&mut self, at: usize, value: u32) {
            self.bytes()[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }

        fn u64(&mut self, at: usize, value: u64) {
            self.bytes()[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }

        /// Publishes a picture of one colour in `slot`.
        fn publish(&mut self, slot: usize, sequence: u64, width: u32, height: u32, colour: u32) {
            let at = SLOT_HEADERS + slot * SLOT_HEADER;
            self.u64(at, 0);
            self.u32(at + 8, width);
            self.u32(at + 12, height);
            self.u32(at + 16, width * 4);
            self.u64(at + 24, 1000);
            self.u64(at + 32, 1500);
            if self.setup.mode == Mode::Pixels {
                let start = HEADER + slot * 1280 * 720 * 4;
                for pixel in 0..(width * height) as usize {
                    let to = start + pixel * 4;
                    self.bytes()[to..to + 4].copy_from_slice(&colour.to_le_bytes());
                }
            }
            self.u64(at, sequence);
            self.u32(OFFSET_LATEST_SLOT, u32::try_from(slot).unwrap_or(0));
            self.u64(OFFSET_LATEST_SEQ, sequence);
        }

        #[allow(unsafe_code)]
        fn block(&mut self) -> Result<Block, Malformed> {
            let len = self.memory.len() * 8;
            let base = self.memory.as_mut_ptr().cast();
            // SAFETY: the buffer outlives the block in these tests.
            unsafe { Block::new(base, len, &self.setup) }
        }
    }

    #[test]
    fn the_block_gives_the_newest_picture() {
        let mut written = Written::new(setup(Mode::Pixels));
        let block = written.block().expect("a valid block");
        assert_eq!(block.latest(), None);
        assert_eq!(block.frequency(), 10_000_000);
        written.publish(0, 1, 4, 2, 0xFF11_2233);
        written.publish(1, 2, 8, 4, 0x0044_5566);
        let newest = block.latest().expect("a picture");
        assert_eq!(
            (newest.index, newest.sequence, newest.width, newest.height),
            (1, 2, 8, 4)
        );
        assert_eq!((newest.present, newest.ready), (1000, 1500));
        let mut pixels = Vec::new();
        assert!(block.read_pixels(&newest, &mut pixels));
        assert_eq!(pixels.len(), 32);
        assert!(pixels.iter().all(|&p| p == 0x0044_5566));
        // The alpha byte is dropped.
        let older = block.slot(0).expect("the older picture is still there");
        assert!(block.read_pixels(&older, &mut pixels));
        assert!(pixels.iter().all(|&p| p == 0x0011_2233));
    }

    #[test]
    fn a_slot_being_rewritten_is_noticed() {
        let mut written = Written::new(setup(Mode::Pixels));
        written.publish(2, 5, 16, 16, 7);
        let block = written.block().expect("a valid block");
        let slot = block.latest().expect("a picture");
        assert!(block.still(&slot));
        // The program takes the slot for a new picture: sequence 0 first.
        written.u64(SLOT_HEADERS + 2 * SLOT_HEADER, 0);
        assert!(!block.still(&slot));
        assert_eq!(block.slot(2), None);
        let mut pixels = Vec::new();
        assert!(!block.read_pixels(&slot, &mut pixels));
        // And later a newer picture in it.
        written.publish(2, 9, 16, 16, 8);
        assert!(!block.still(&slot));
    }

    #[test]
    fn what_is_read_is_marked() {
        let mut written = Written::new(setup(Mode::Pixels));
        let block = written.block().expect("a valid block");
        let reading = |written: &mut Written| {
            u32::from_le_bytes(
                written.bytes()[OFFSET_READING..OFFSET_READING + 4]
                    .try_into()
                    .expect("4 bytes"),
            )
        };
        block.set_reading(Some(3));
        assert_eq!(reading(&mut written), 3);
        block.set_reading(None);
        assert_eq!(reading(&mut written), NO_SLOT);
    }

    #[test]
    fn insane_slots_are_refused() {
        let mut written = Written::new(setup(Mode::Pixels));
        let block = written.block().expect("a valid block");
        let header = SLOT_HEADERS;
        // Too wide, too tall, a stride that cannot hold a row, a slot that does not exist.
        written.publish(0, 1, 16, 16, 1);
        written.u32(header + 8, 5000);
        assert_eq!(block.slot(0), None);
        written.publish(0, 2, 16, 16, 1);
        written.u32(header + 12, 5000);
        assert_eq!(block.slot(0), None);
        written.publish(0, 3, 16, 16, 1);
        written.u32(header + 16, 8);
        assert_eq!(block.slot(0), None);
        written.publish(0, 4, 16, 16, 1);
        assert!(block.slot(0).is_some());
        assert_eq!(block.slot(4), None);
        // Pixels pointing outside the block.
        written.u64(header + 40, u64::MAX - 8);
        assert_eq!(block.slot(0), None);
    }

    #[test]
    fn a_block_that_disagrees_is_refused() {
        let mut written = Written::new(setup(Mode::Pixels));
        written.u32(0, 0xDEAD_BEEF);
        assert!(written.block().is_err());
        let mut written = Written::new(setup(Mode::Pixels));
        written.u32(12, 3);
        assert!(written.block().is_err());
        let mut written = Written::new(setup(Mode::Pixels));
        written.u64(OFFSET_FREQUENCY, 0);
        assert!(written.block().is_err());
        let mut written = Written::new(setup(Mode::Pixels));
        written.memory.truncate(HEADER / 8 + 10);
        assert!(written.block().is_err());
    }
}
