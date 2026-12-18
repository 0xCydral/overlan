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
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_QUERY_DESC, D3D11_QUERY_EVENT, D3D11_SDK_VERSION, D3D11_TEX2D_VPIV,
    D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
    ID3D11Query, ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor,
    ID3D11VideoProcessorEnumerator,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_RATIONAL, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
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

use super::surface::{Image, Pool, Surface};
use crate::libretro::host::Frame;

/// The H.264 decoder that comes with Windows (`CLSID_CMSH264DecoderMFT`).
const H264_DECODER: GUID = GUID::from_u128(0x62ce7e72_4c71_4d20_b15d_452831a87d9d);

/// Pictures a second the decoder is told to expect.
const RATE: i64 = 60;
const PICTURE_TICKS: i64 = 10_000_000 / RATE;

/// How long the graphics card may take over a picture before it counts as hung.
const GPU_WAIT: Duration = Duration::from_millis(500);

/// `D3D11_VIDEO_PROCESSOR_COLOR_SPACE` bits: BT.601 (matrix 0), nominal
/// range 16-235 (1 at bit 4) for the decoder's pictures; full range RGB
/// (0) out.
const YUV_LIMITED_BT601: u32 = 1 << 4;
const RGB_FULL: u32 = 0;

/// The hardware decoder.
pub(super) struct Hardware {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    video_context: ID3D11VideoContext,
    video_device: ID3D11VideoDevice,
    /// Released on a thread of its own (see `Drop`).
    transform: ManuallyDrop<IMFTransform>,
    manager: ManuallyDrop<IMFDXGIDeviceManager>,
    name: String,
    /// The size the decoder says it decodes (the picture size).
    size: (u32, u32),
    converter: Option<Converter>,
    pool: Option<Arc<Pool>>,
    staging: Option<(ID3D11Texture2D, (u32, u32))>,
    query: Option<ID3D11Query>,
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
            .field("name", &self.name)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// The video processor that turns NV12 into BGRA at one picture size.
struct Converter {
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    size: (u32, u32),
}

impl Hardware {
    /// Starts the decoder on the default graphics card.
    pub(super) fn new() -> Result<Self> {
        start_media_foundation()?;
        let (device, context) = create_device()?;
        let name = adapter_name(&device);
        let video_device: ID3D11VideoDevice = device
            .cast()
            .context("this graphics card has no video decoding")?;
        let video_context: ID3D11VideoContext = context
            .cast()
            .context("this graphics card has no video decoding")?;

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
                .ResetDevice(&device, token)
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
            device,
            context,
            video_context,
            video_device,
            transform: ManuallyDrop::new(transform),
            manager: ManuallyDrop::new(manager),
            name,
            size: (0, 0),
            converter: None,
            pool: None,
            staging: None,
            query: None,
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
        &self.name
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

    /// Converts a decoded NV12 picture into a BGRA texture of the pool.
    fn convert(&mut self, output: &IMFSample) -> Result<Option<Surface>> {
        let (width, height) = self.size;
        if width == 0 || height == 0 {
            bail!("the decoder gave a picture of no size");
        }
        // SAFETY: plain COM calls on the decoder's texture and ours.
        unsafe {
            let buffer = output.GetBufferByIndex(0)?;
            let dxgi: IMFDXGIBuffer = buffer.cast().context("the decoded picture is not a texture")?;
            let mut raw = std::ptr::null_mut();
            dxgi.GetResource(&ID3D11Texture2D::IID, &raw mut raw)?;
            let source = ID3D11Texture2D::from_raw(raw);
            let slice = dxgi.GetSubresourceIndex()?;

            if self.converter.as_ref().is_none_or(|c| c.size != (width, height)) {
                self.converter = Some(self.make_converter(width, height)?);
                self.pool = Some(Pool::new(self.device.clone(), (width, height)));
            }
            let (Some(converter), Some(pool)) = (&self.converter, &self.pool) else {
                bail!("no converter");
            };
            let Some(surface) = pool.take(|| {
                make_image(
                    &self.device,
                    &self.video_device,
                    &converter.enumerator,
                    (width, height),
                )
            })?
            else {
                tracing::debug!("no free texture: a picture is not shown");
                return Ok(None);
            };

            let mut view = None;
            self.video_device.CreateVideoProcessorInputView(
                &source,
                &converter.enumerator,
                &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPIV {
                            MipSlice: 0,
                            ArraySlice: slice,
                        },
                    },
                },
                Some(&raw mut view),
            )?;
            let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(view),
                ..Default::default()
            };
            let blt = self.video_context.VideoProcessorBlt(
                &converter.processor,
                &surface.image_of().view,
                0,
                std::slice::from_ref(&stream),
            );
            drop(ManuallyDrop::into_inner(stream.pInputSurface));
            blt.context("cannot convert the picture")?;
            // Hand the commands to the card now: the window waits for them.
            self.context.Flush();
            Ok(Some(surface))
        }
    }

    fn make_converter(&self, width: u32, height: u32) -> Result<Converter> {
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL {
                Numerator: 60,
                Denominator: 1,
            },
            InputWidth: width,
            InputHeight: height,
            OutputFrameRate: DXGI_RATIONAL {
                Numerator: 60,
                Denominator: 1,
            },
            OutputWidth: width,
            OutputHeight: height,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let rect = RECT {
            left: 0,
            top: 0,
            right: i32::try_from(width)?,
            bottom: i32::try_from(height)?,
        };
        // SAFETY: plain COM calls.
        unsafe {
            let enumerator = self
                .video_device
                .CreateVideoProcessorEnumerator(&raw const content)?;
            let processor = self.video_device.CreateVideoProcessor(&enumerator, 0)?;
            let ctx = &self.video_context;
            ctx.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            ctx.VideoProcessorSetStreamColorSpace(
                &processor,
                0,
                &windows::Win32::Graphics::Direct3D11::D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: YUV_LIMITED_BT601,
                },
            );
            ctx.VideoProcessorSetOutputColorSpace(
                &processor,
                &windows::Win32::Graphics::Direct3D11::D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: RGB_FULL,
                },
            );
            ctx.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&raw const rect));
            ctx.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&raw const rect));
            ctx.VideoProcessorSetOutputTargetRect(&processor, true, Some(&raw const rect));
            ctx.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            Ok(Converter {
                enumerator,
                processor,
                size: (width, height),
            })
        }
    }

    /// Waits until the graphics card finished what it was given.
    pub(super) fn wait(&mut self) {
        // SAFETY: plain COM calls.
        unsafe {
            if self.query.is_none() {
                let mut query = None;
                let desc = D3D11_QUERY_DESC {
                    Query: D3D11_QUERY_EVENT,
                    MiscFlags: 0,
                };
                if self
                    .device
                    .CreateQuery(&raw const desc, Some(&raw mut query))
                    .is_ok()
                {
                    self.query = query;
                }
            }
            let Some(query) = &self.query else { return };
            self.context.End(query);
            self.context.Flush();
            let start = Instant::now();
            while start.elapsed() < GPU_WAIT {
                let mut done = 0u32;
                let got = self.context.GetData(query, Some((&raw mut done).cast()), 4, 0);
                if got.is_ok() && done != 0 {
                    return;
                }
                std::hint::spin_loop();
            }
        }
    }

    /// Copies a converted picture into memory (`0x00RRGGBB`).
    pub(super) fn read(&mut self, surface: &Surface, frame: &mut Frame) -> Result<()> {
        let (width, height) = surface.size();
        if self
            .staging
            .as_ref()
            .is_none_or(|(_, size)| *size != (width, height))
        {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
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
            // SAFETY: plain COM call.
            unsafe {
                self.device
                    .CreateTexture2D(&raw const desc, None, Some(&raw mut texture))
            }
            .context("no staging texture")?;
            self.staging = Some((texture.context("no staging texture")?, (width, height)));
        }
        let Some((staging, _)) = &self.staging else {
            bail!("no staging texture");
        };
        let (w, h) = (width as usize, height as usize);
        // SAFETY: plain COM calls; the mapped memory holds `height` rows of
        // `RowPitch` bytes while it is mapped.
        unsafe {
            self.context.CopyResource(staging, surface.texture());
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))
                .context("cannot read the picture back")?;
            frame.width = width;
            frame.height = height;
            frame.pixels.clear();
            frame.pixels.reserve(w * h);
            let base = mapped.pData.cast::<u8>();
            for row in 0..h {
                let line = std::slice::from_raw_parts(base.add(row * mapped.RowPitch as usize), w * 4);
                frame.pixels.extend(
                    line.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|&pixel| u32::from_le_bytes(pixel) & 0x00ff_ffff),
                );
            }
            self.context.Unmap(staging, 0);
        }
        Ok(())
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

/// A BGRA texture the converter draws into.
fn make_image(
    device: &ID3D11Device,
    video: &ID3D11VideoDevice,
    enumerator: &ID3D11VideoProcessorEnumerator,
    (width, height): (u32, u32),
) -> Result<Image> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: plain COM calls.
    unsafe {
        device.CreateTexture2D(&raw const desc, None, Some(&raw mut texture))?;
        let texture = texture.context("no texture")?;
        let mut view = None;
        video.CreateVideoProcessorOutputView(
            &texture,
            enumerator,
            &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            },
            Some(&raw mut view),
        )?;
        Ok(Image {
            texture,
            view: view.context("no output view")?,
        })
    }
}

fn create_device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let levels = [D3D_FEATURE_LEVEL_11_0];
    let mut device = None;
    let mut context = None;
    // SAFETY: plain COM calls; the out parameters are filled on success.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            Some(&raw mut context),
        )
        .context("no Direct3D 11 graphics card")?;
        let device: ID3D11Device = device.context("no Direct3D 11 device")?;
        let context = context.context("no Direct3D 11 context")?;
        // The decoder works on its own threads, and so does the window.
        let multithread: ID3D11Multithread = device.cast().context("the device cannot be shared")?;
        let _ = multithread.SetMultithreadProtected(true);
        Ok((device, context))
    }
}

fn adapter_name(device: &ID3D11Device) -> String {
    // SAFETY: plain COM calls.
    unsafe {
        let name = device
            .cast::<IDXGIDevice>()
            .and_then(|dxgi| dxgi.GetAdapter())
            .and_then(|adapter| adapter.GetDesc())
            .map(|desc| {
                let end = desc
                    .Description
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(desc.Description.len());
                String::from_utf16_lossy(&desc.Description[..end])
            });
        name.unwrap_or_else(|_| "unknown graphics card".to_owned())
    }
}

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
