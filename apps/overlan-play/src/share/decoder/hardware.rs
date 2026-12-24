//! The GPU decoder on Windows: Media Foundation's H.264 decoder, which
//! decodes with the graphics card (DXVA, through Direct3D 11) whatever its
//! make: AMD, NVIDIA and Intel all take this one path.
//!
//! It runs in low-latency mode (one picture out for each picture in, no
//! wait to reorder: these streams have no B-frames) and hands out its
//! pictures as NV12 textures. A video processor then converts each one to
//! a BGRA texture (BT.601, limited range, like the CPU decoder), which
//! the window shows directly or this module reads back into memory.

#![allow(unsafe_code)] // Media Foundation and Direct3D

use std::mem::ManuallyDrop;
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_SHADER_RESOURCE, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::{
    IMFDXGIBuffer, IMFDXGIDeviceManager, IMFMediaType, IMFSample, IMFTransform,
    MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_LOW_LATENCY, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SA_D3D11_AWARE, MF_SA_D3D11_BINDFLAGS,
    MF_VERSION, MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFMediaType_Video, MFSTARTUP_LITE, MFStartup, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_END_OF_STREAM, MFT_MESSAGE_NOTIFY_END_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
    MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::{GUID, Interface};

use super::gpu::{Crop, Gpu};
use super::surface::Surface;
use crate::libretro::host::Frame;

/// The H.264 decoder that comes with Windows (`CLSID_CMSH264DecoderMFT`).
const H264_DECODER: GUID = GUID::from_u128(0x62ce7e72_4c71_4d20_b15d_452831a87d9d);

/// Pictures a second the decoder is told to expect.
const RATE: i64 = 60;
const PICTURE_TICKS: i64 = 10_000_000 / RATE;

/// The hardware decoder.
pub(super) struct Hardware {
    gpu: Gpu,
    /// Released on a thread of its own (see `Drop`).
    transform: ManuallyDrop<IMFTransform>,
    manager: ManuallyDrop<IMFDXGIDeviceManager>,
    /// The size the decoder says it decodes (the picture size).
    size: (u32, u32),
    /// Pictures put in and taken out.
    pub(super) inputs: u64,
    pub(super) outputs: u64,
    /// Pictures in a row that gave no picture out.
    pub(super) dry: u32,
    time: i64,
}

// SAFETY: the decoder is made and used on one thread; the type only has to be
// movable (unused) before that.
unsafe impl Send for Hardware {}

impl std::fmt::Debug for Hardware {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hardware")
            .field("name", &self.gpu.name)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl Hardware {
    /// Starts the decoder on the default graphics card.
    pub(super) fn new() -> Result<Self> {
        start_media_foundation()?;
        let gpu = Gpu::new(None)?;

        // SAFETY: plain COM calls on objects made here; the manager takes the
        // device and the decoder takes the manager.
        let (transform, manager) = unsafe {
            let mut token = 0u32;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&raw mut token, &raw mut manager)
                .context("no Direct3D manager for Media Foundation")?;
            let manager: IMFDXGIDeviceManager =
                manager.context("no Direct3D manager for Media Foundation")?;
            manager
                .ResetDevice(&gpu.device, token)
                .context("the decoder cannot use the graphics card")?;
            let transform: IMFTransform = CoCreateInstance(&H264_DECODER, None, CLSCTX_INPROC_SERVER)
                .context("no H.264 decoder in Media Foundation")?;
            let attributes = transform
                .GetAttributes()
                .context("the decoder has no attributes")?;
            // The decoder must be able to give pictures as textures.
            if attributes.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) == 0 {
                bail!("the H.264 decoder does not use Direct3D 11");
            }
            let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
            if let Ok(output) = transform.GetOutputStreamAttributes(0) {
                // Textures the converter may read (and a window could sample).
                let _ = output.SetUINT32(&MF_SA_D3D11_BINDFLAGS, D3D11_BIND_SHADER_RESOURCE.0 as u32);
            }
            transform
                .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)
                .context("the decoder refused the graphics card")?;
            (transform, manager)
        };
        let mut hardware = Self {
            gpu,
            transform: ManuallyDrop::new(transform),
            manager: ManuallyDrop::new(manager),
            size: (0, 0),
            inputs: 0,
            outputs: 0,
            dry: 0,
            time: 0,
        };
        hardware.configure()?;
        Ok(hardware)
    }

    /// The graphics card's name.
    pub(super) fn name(&self) -> &str {
        &self.gpu.name
    }

    /// Media types, and the start of streaming.
    fn configure(&mut self) -> Result<()> {
        // SAFETY: plain COM calls.
        unsafe {
            let input: IMFMediaType = MFCreateMediaType().context("no media type")?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            // The real size comes with the stream's own parameter sets.
            input.SetUINT64(&MF_MT_FRAME_SIZE, (640u64 << 32) | 0x01e0)?;
            self.transform
                .SetInputType(0, &input, 0)
                .context("the decoder refused H.264")?;
        }
        self.choose_output()?;
        // SAFETY: plain COM calls.
        unsafe {
            let info = self
                .transform
                .GetOutputStreamInfo(0)
                .context("no output stream info")?;
            if info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 == 0 {
                bail!("the decoder does not hand out its own pictures");
            }
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        }
        Ok(())
    }

    #[allow(clippy::cast_possible_truncation)] // two halves of a 64-bit word
    /// Picks NV12 for the output, and notes the picture size it says.
    fn choose_output(&mut self) -> Result<()> {
        // SAFETY: plain COM calls.
        unsafe {
            for index in 0.. {
                let Ok(kind) = self.transform.GetOutputAvailableType(0, index) else {
                    break;
                };
                if kind.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                    self.transform.SetOutputType(0, &kind, 0)?;
                    if let Ok(packed) = kind.GetUINT64(&MF_MT_FRAME_SIZE) {
                        self.size = ((packed >> 32) as u32, packed as u32);
                    }
                    return Ok(());
                }
            }
        }
        bail!("the decoder has no NV12 output")
    }

    /// Puts one picture's bitstream (Annex B) in and takes the decoded
    /// picture out, if one came: converted to a texture of its own.
    pub(super) fn decode(&mut self, bitstream: &[u8]) -> Result<Option<Surface>> {
        let sample = self.input_sample(bitstream)?;
        // SAFETY: plain COM calls.
        unsafe { self.transform.ProcessInput(0, &sample, 0) }.context("the decoder refused the picture")?;
        self.inputs += 1;
        let mut newest = None;
        loop {
            // SAFETY: plain COM calls; the output sample is owned here.
            let result = unsafe {
                let mut buffers = [MFT_OUTPUT_DATA_BUFFER::default()];
                let mut status = 0u32;
                let result = self.transform.ProcessOutput(0, &mut buffers, &raw mut status);
                let [buffer] = buffers;
                let sample = ManuallyDrop::into_inner(buffer.pSample);
                drop(ManuallyDrop::into_inner(buffer.pEvents));
                result.map(|()| sample)
            };
            match result {
                Ok(Some(output)) => {
                    self.outputs += 1;
                    newest = Some(output);
                }
                Ok(None) => {}
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    self.choose_output().context("the picture size changed")?;
                }
                Err(error) => return Err(error).context("the decoder failed"),
            }
        }
        self.dry = if newest.is_some() { 0 } else { self.dry + 1 };
        let Some(output) = newest else {
            return Ok(None);
        };
        self.convert(&output)
    }

    fn input_sample(&mut self, bitstream: &[u8]) -> Result<IMFSample> {
        let length = u32::try_from(bitstream.len()).context("a picture too big")?;
        // SAFETY: plain COM calls; the buffer holds `length` bytes.
        unsafe {
            let buffer = MFCreateMemoryBuffer(length)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&raw mut data, None, None)?;
            std::ptr::copy_nonoverlapping(bitstream.as_ptr(), data, bitstream.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(length)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(self.time)?;
            sample.SetSampleDuration(PICTURE_TICKS)?;
            self.time += PICTURE_TICKS;
            Ok(sample)
        }
    }

    /// Converts a decoded NV12 picture into a BGRA texture.
    fn convert(&mut self, output: &IMFSample) -> Result<Option<Surface>> {
        // SAFETY: plain COM calls on the decoder's own sample.
        let (source, slice) = unsafe {
            let buffer = output.GetBufferByIndex(0)?;
            let dxgi: IMFDXGIBuffer = buffer.cast().context("the decoded picture is not a texture")?;
            let mut raw = std::ptr::null_mut();
            dxgi.GetResource(&ID3D11Texture2D::IID, &raw mut raw)?;
            (ID3D11Texture2D::from_raw(raw), dxgi.GetSubresourceIndex()?)
        };
        let (width, height) = self.size;
        let crop = Crop {
            left: 0,
            top: 0,
            width,
            height,
        };
        self.gpu.convert(&source, slice, crop)
    }

    /// Whether the card can enlarge its pictures for the window.
    pub(super) fn enlarges(&self) -> bool {
        self.gpu.rtx()
    }

    /// The pictures are for the window from now on, not for comparing: the
    /// card may enlarge them (see `enhance`).
    pub(super) fn enhance(&mut self) {
        self.gpu.enhance();
    }

    /// Waits until the graphics card finished what it was given.
    pub(super) fn wait(&mut self) {
        self.gpu.wait();
    }

    /// Copies a converted picture into memory (`0x00RRGGBB`).
    pub(super) fn read(&mut self, surface: &Surface, frame: &mut Frame) -> Result<()> {
        self.gpu.read(surface, frame)
    }
}

impl Drop for Hardware {
    /// Shuts the decoder down on a thread of its own: that waits for the
    /// driver, which may be stuck, and must not hold up the window.
    fn drop(&mut self) {
        // SAFETY: taken once, here, and not used again.
        let (transform, manager) = unsafe {
            (
                ManuallyDrop::take(&mut self.transform),
                ManuallyDrop::take(&mut self.manager),
            )
        };
        let carried = Carry((transform, manager));
        let spawned = std::thread::Builder::new()
            .name("decoder teardown".to_owned())
            .spawn(move || {
                let carried = carried;
                let (transform, manager) = carried.0;
                // SAFETY: plain COM calls.
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
                    let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
                    let _ = transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
                }
                drop((transform, manager));
            });
        if let Err(error) = spawned {
            tracing::debug!(%error, "cannot start the decoder teardown thread");
        }
    }
}

/// Objects handed to the thread that lets go of them.
struct Carry<T>(T);
// SAFETY: the objects are free-threaded COM objects, used only by the thread
// they go to.
unsafe impl<T> Send for Carry<T> {}

fn start_media_foundation() -> Result<()> {
    static STARTED: OnceLock<Result<(), String>> = OnceLock::new();
    // SAFETY: plain calls; a thread already in another mode is fine.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    STARTED
        .get_or_init(|| {
            // SAFETY: plain call, never undone.
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.map_err(|error| error.to_string())
        })
        .clone()
        .map_err(|error| anyhow::anyhow!("cannot start Media Foundation: {error}"))
}
