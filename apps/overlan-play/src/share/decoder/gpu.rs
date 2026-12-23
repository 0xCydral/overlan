//! What every decoder of the graphics card needs besides decoding: the
//! device, the conversion of its NV12 pictures to BGRA textures (BT.601,
//! limited range, like the CPU decoder), and reading those back.

#![allow(unsafe_code)] // Direct3D

use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0,
};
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
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice};
use windows::core::Interface;

use super::surface::{Image, Pool, Surface};
use crate::libretro::host::Frame;

/// How long the graphics card may take over a picture before it counts as hung.
const GPU_WAIT: Duration = Duration::from_millis(500);

/// `D3D11_VIDEO_PROCESSOR_COLOR_SPACE` bits: BT.601 (matrix 0), nominal
/// range 16-235 (1 at bit 4) for the decoder's pictures; full range RGB
/// (0) out.
const YUV_LIMITED_BT601: u32 = 1 << 4;
const RGB_FULL: u32 = 0;

/// A graphics card, and what turns its decoded pictures into textures the
/// window shows.
pub(super) struct Gpu {
    pub(super) device: ID3D11Device,
    pub(super) context: ID3D11DeviceContext,
    pub(super) video_context: ID3D11VideoContext,
    pub(super) video_device: ID3D11VideoDevice,
    pub(super) name: String,
    converter: Option<Converter>,
    pool: Option<Arc<Pool>>,
    staging: Option<(ID3D11Texture2D, (u32, u32))>,
    query: Option<ID3D11Query>,
}

/// The part of a decoded texture that is the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Crop {
    pub(super) left: u32,
    pub(super) top: u32,
    pub(super) width: u32,
    pub(super) height: u32,
}

/// The video processor that turns NV12 into BGRA for one crop.
struct Converter {
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    crop: Crop,
}

impl Gpu {
    /// The default graphics card, or `adapter`.
    pub(super) fn new(adapter: Option<&IDXGIAdapter>) -> Result<Self> {
        let (device, context) = create_device(adapter)?;
        let name = adapter_name(&device);
        let video_device: ID3D11VideoDevice = device
            .cast()
            .context("this graphics card has no video decoding")?;
        let video_context: ID3D11VideoContext = context
            .cast()
            .context("this graphics card has no video decoding")?;
        Ok(Self {
            device,
            context,
            video_context,
            video_device,
            name,
            converter: None,
            pool: None,
            staging: None,
            query: None,
        })
    }

    /// Converts a decoded NV12 picture, in `slice` of `source`, into a BGRA
    /// texture of the pool; `None` when the window holds them all.
    pub(super) fn convert(
        &mut self,
        source: &ID3D11Texture2D,
        slice: u32,
        crop: Crop,
    ) -> Result<Option<Surface>> {
        let Crop { width, height, .. } = crop;
        if width == 0 || height == 0 {
            bail!("the decoder gave a picture of no size");
        }
        // SAFETY: plain COM calls on the decoder's texture and ours.
        unsafe {
            if self.converter.as_ref().is_none_or(|c| c.crop != crop) {
                self.converter = Some(self.make_converter(crop)?);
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
                source,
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

    fn make_converter(&self, crop: Crop) -> Result<Converter> {
        let Crop {
            left,
            top,
            width,
            height,
        } = crop;
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL {
                Numerator: 60,
                Denominator: 1,
            },
            InputWidth: left + width,
            InputHeight: top + height,
            OutputFrameRate: DXGI_RATIONAL {
                Numerator: 60,
                Denominator: 1,
            },
            OutputWidth: width,
            OutputHeight: height,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let picture = RECT {
            left: i32::try_from(left)?,
            top: i32::try_from(top)?,
            right: i32::try_from(left + width)?,
            bottom: i32::try_from(top + height)?,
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
            ctx.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&raw const picture));
            ctx.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&raw const rect));
            ctx.VideoProcessorSetOutputTargetRect(&processor, true, Some(&raw const rect));
            ctx.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            Ok(Converter {
                enumerator,
                processor,
                crop,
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

fn create_device(adapter: Option<&IDXGIAdapter>) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let levels = [D3D_FEATURE_LEVEL_11_0];
    let mut device = None;
    let mut context = None;
    // SAFETY: plain COM calls; the out parameters are filled on success.
    unsafe {
        D3D11CreateDevice(
            adapter,
            if adapter.is_some() {
                D3D_DRIVER_TYPE_UNKNOWN
            } else {
                D3D_DRIVER_TYPE_HARDWARE
            },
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
