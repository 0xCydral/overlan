//! What the native GPU encoders share: a Direct3D 11 device on the right
//! graphics card and the conversion of a picture to NV12 on the GPU.
//!
//! A picture (`0x00RRGGBB` pixels in memory, or a texture the program
//! handed over) is uploaded once as a BGRA texture; two draws turn it into
//! an NV12 texture, luma at full size and the colour planes at half size.
//! The arithmetic is exactly that of [`super::yuv`] (BT.601, limited
//! range, a 2x2 box for the colour), so the picture looks the same whichever
//! encoder takes it and the viewers' decoder turns it back the same way.

#![allow(unsafe_code)] // Direct3D 11

use std::sync::OnceLock;

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_FORMAT_SUPPORT_RENDER_TARGET,
    D3D11_RENDER_TARGET_VIEW_DESC, D3D11_RENDER_TARGET_VIEW_DESC_0, D3D11_RTV_DIMENSION_TEXTURE2D,
    D3D11_SDK_VERSION, D3D11_TEX2D_RTV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11PixelShader,
    ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1,
};
use windows::core::{Interface, PCSTR};

use super::backend::Vendor;

/// A graphics card.
#[derive(Clone)]
pub(super) struct Card {
    pub(super) adapter: IDXGIAdapter1,
    pub(super) vendor: Vendor,
    pub(super) name: String,
    /// Dedicated video memory: a discrete card has gigabytes, an integrated
    /// one next to none.
    pub(super) memory: usize,
    /// The graphics driver's version as DXGI reports it (hex), or
    /// `unknown`: it names the crash notes ([`super::probe`]).
    pub(super) driver: String,
    /// The adapter's locally unique id (low, high).
    luid: (u32, i32),
}

impl Card {
    /// The folder of the driver's user mode files in the driver store,
    /// where the Intel runtime lives on current drivers. Only a folder
    /// under `%SystemRoot%\System32\DriverStore` is believed.
    pub(super) fn driver_folder(&self) -> Option<std::path::PathBuf> {
        let umd = kmt::umd_name(self.luid)?;
        let path = std::path::PathBuf::from(umd);
        let folder = path.parent()?.to_path_buf();
        let root = std::path::PathBuf::from(std::env::var_os("SystemRoot")?)
            .join("System32")
            .join("DriverStore");
        let (a, b) = (
            folder.to_string_lossy().to_lowercase(),
            root.to_string_lossy().to_lowercase(),
        );
        (a.starts_with(&b) && !a.contains("..")).then_some(folder)
    }
}

/// `gdi32`'s kernel mode thunks, for the driver's own file name (they are
/// not in the `windows` crate).
mod kmt {
    #[repr(C)]
    struct OpenAdapterFromLuid {
        luid_low: u32,
        luid_high: i32,
        adapter: u32,
    }
    #[repr(C)]
    struct QueryAdapterInfo {
        adapter: u32,
        kind: u32,
        data: *mut core::ffi::c_void,
        size: u32,
    }
    #[repr(C)]
    struct UmdFileName {
        version: u32,
        name: [u16; 260],
    }
    #[repr(C)]
    struct CloseAdapter {
        adapter: u32,
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn D3DKMTOpenAdapterFromLuid(arg: *mut OpenAdapterFromLuid) -> i32;
        fn D3DKMTQueryAdapterInfo(arg: *mut QueryAdapterInfo) -> i32;
        fn D3DKMTCloseAdapter(arg: *mut CloseAdapter) -> i32;
    }

    /// `KMTQAITYPE_UMDRIVERNAME`.
    const UM_DRIVER_NAME: u32 = 1;

    /// The full name of the adapter's user mode driver DLL.
    pub(super) fn umd_name(luid: (u32, i32)) -> Option<String> {
        let mut open = OpenAdapterFromLuid {
            luid_low: luid.0,
            luid_high: luid.1,
            adapter: 0,
        };
        // SAFETY: plain thunks with structures of the headers' layout.
        unsafe {
            if D3DKMTOpenAdapterFromLuid(&raw mut open) != 0 {
                return None;
            }
            // KMTUMDVERSION_DX10 and DX11 (the same driver file on today's GPUs).
            let mut found = None;
            for version in [1u32, 2] {
                let mut info = UmdFileName {
                    version,
                    name: [0; 260],
                };
                let mut query = QueryAdapterInfo {
                    adapter: open.adapter,
                    kind: UM_DRIVER_NAME,
                    data: (&raw mut info).cast(),
                    size: u32::try_from(size_of::<UmdFileName>()).unwrap_or(0),
                };
                if D3DKMTQueryAdapterInfo(&raw mut query) == 0 {
                    let end = info.name.iter().position(|&c| c == 0).unwrap_or(info.name.len());
                    if end > 0 {
                        found = Some(String::from_utf16_lossy(&info.name[..end]));
                        break;
                    }
                }
            }
            let mut close = CloseAdapter {
                adapter: open.adapter,
            };
            let _ = D3DKMTCloseAdapter(&raw mut close);
            found
        }
    }
}

/// The driver version of `adapter` in hex.
fn driver_version(adapter: &IDXGIAdapter1) -> String {
    // SAFETY: a plain DXGI call with a live adapter.
    unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }
        .map_or_else(|_| "unknown".to_owned(), |version| format!("{version:016x}"))
}

/// A driver version as DXGI reports it (16 hex digits: four 16-bit parts)
/// written the usual way, `31.0.101.4502`.
pub(super) fn dotted(driver: &str) -> String {
    u64::from_str_radix(driver, 16).map_or_else(
        |_| driver.to_owned(),
        |v| {
            format!(
                "{}.{}.{}.{}",
                v >> 48,
                (v >> 32) & 0xFFFF,
                (v >> 16) & 0xFFFF,
                v & 0xFFFF
            )
        },
    )
}

/// What names the graphics drivers of every card (for the crash note of an
/// encoder that is not one maker's, such as Media Foundation's).
pub(super) fn all_drivers() -> String {
    cards()
        .iter()
        .map(|card| card.driver.as_str())
        .collect::<Vec<_>>()
        .join("-")
}

/// The hardware graphics cards, the strongest first (the one with the most
/// memory of its own).
pub(super) fn cards() -> Vec<Card> {
    // SAFETY: plain DXGI calls; every adapter is an owned reference.
    let mut found = unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return Vec::new();
        };
        let mut found = Vec::new();
        let mut index = 0;
        while let Ok(adapter) = factory.EnumAdapters1(index) {
            index += 1;
            let Ok(desc) = adapter.GetDesc1() else { continue };
            #[allow(clippy::cast_sign_loss)] // flag bits
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let end = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let driver = driver_version(&adapter);
            found.push(Card {
                adapter,
                vendor: Vendor::from_id(desc.VendorId),
                name: String::from_utf16_lossy(&desc.Description[..end]),
                memory: desc.DedicatedVideoMemory,
                driver,
                luid: (desc.AdapterLuid.LowPart, desc.AdapterLuid.HighPart),
            });
        }
        found
    };
    found.sort_by_key(|card| std::cmp::Reverse(card.memory));
    found
}

/// The first card of `vendor`.
pub(super) fn card_of(vendor: Vendor) -> Option<Card> {
    cards().into_iter().find(|card| card.vendor == vendor)
}

/// A Direct3D 11 device on one card. The encoders use it from their own
/// threads too, so it is multithread protected.
#[allow(clippy::struct_field_names)] // `device` is the Direct3D device
pub(super) struct Device {
    pub(super) device: ID3D11Device,
    pub(super) context: ID3D11DeviceContext,
    pub(super) card: Card,
}

impl Device {
    pub(super) fn open(card: Card) -> Result<Self> {
        let mut device = None;
        let mut context = None;
        let mut result = Err(windows::core::Error::empty());
        // Video support first: some drivers want it for their encoder.
        for flags in [
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        ] {
            // SAFETY: out-pointers to our own options.
            result = unsafe {
                D3D11CreateDevice(
                    &card.adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    flags as D3D11_CREATE_DEVICE_FLAG,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&raw mut device),
                    None,
                    Some(&raw mut context),
                )
            };
            if result.is_ok() {
                break;
            }
        }
        result.with_context(|| format!("cannot use {}", card.name))?;
        let device = device.context("no Direct3D device")?;
        let context = context.context("no Direct3D context")?;
        if let Ok(multithread) = device.cast::<ID3D11Multithread>() {
            // SAFETY: plain COM call.
            let _ = unsafe { multithread.SetMultithreadProtected(true) };
        }
        Ok(Self {
            device,
            context,
            card,
        })
    }

    /// A 2D texture.
    pub(super) fn texture(
        &self,
        size: (u32, u32),
        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
        bind: u32,
    ) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: a valid description and our own out-pointer.
        unsafe {
            self.device
                .CreateTexture2D(&raw const desc, None, Some(&raw mut texture))
        }
        .with_context(|| format!("cannot create a {}x{} texture", size.0, size.1))?;
        texture.context("no texture")
    }
}

/// The shaders' source: one vertex shader (a triangle over the target)
/// and one pixel shader for each plane.
const SHADERS: &str = r"
Texture2D<float4> source : register(t0);

float4 vertex(uint id : SV_VertexID) : SV_Position {
    float2 corner = float2((id << 1) & 2, id & 2);
    return float4(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0, 0.0, 1.0);
}

float3 rgb(int2 at) {
    return round(source.Load(int3(at, 0)).rgb * 255.0);
}

// BT.601, limited range: the integer arithmetic of the CPU conversion.
float luma(float4 position : SV_Position) : SV_Target {
    float3 c = rgb(int2(position.xy));
    return (floor((66.0 * c.r + 129.0 * c.g + 25.0 * c.b) / 256.0) + 16.0) / 255.0;
}

float2 colour(float4 position : SV_Position) : SV_Target {
    int2 at = int2(position.xy) * 2;
    float3 sum = rgb(at) + rgb(at + int2(1, 0)) + rgb(at + int2(0, 1)) + rgb(at + int2(1, 1));
    float3 c = floor((sum + 2.0) / 4.0);
    float u = floor((-38.0 * c.r - 74.0 * c.g + 112.0 * c.b) / 256.0) + 128.0;
    float v = floor((112.0 * c.r - 94.0 * c.g - 18.0 * c.b) / 256.0) + 128.0;
    return float2(u, v) / 255.0;
}
";

/// Compiled shaders, for any number of converters.
struct Compiled {
    vertex: Vec<u8>,
    luma: Vec<u8>,
    colour: Vec<u8>,
}

fn compiled() -> Result<&'static Compiled> {
    static SHADER_CODE: OnceLock<Result<Compiled, String>> = OnceLock::new();
    SHADER_CODE
        .get_or_init(|| {
            let build = |entry: &str, target: &str| -> Result<Vec<u8>> {
                let entry = format!("{entry}\0");
                let target = format!("{target}\0");
                let mut code: Option<ID3DBlob> = None;
                let mut errors: Option<ID3DBlob> = None;
                // SAFETY: the source and names outlive the call; the blobs
                // are our own out-pointers.
                let result = unsafe {
                    D3DCompile(
                        SHADERS.as_ptr().cast(),
                        SHADERS.len(),
                        PCSTR::null(),
                        None,
                        None,
                        PCSTR(entry.as_ptr()),
                        PCSTR(target.as_ptr()),
                        D3DCOMPILE_OPTIMIZATION_LEVEL3,
                        0,
                        &raw mut code,
                        Some(&raw mut errors),
                    )
                };
                if let Err(error) = result {
                    // SAFETY: the blob holds `GetBufferSize` bytes.
                    let detail = errors.map(|blob| unsafe {
                        String::from_utf8_lossy(std::slice::from_raw_parts(
                            blob.GetBufferPointer().cast::<u8>(),
                            blob.GetBufferSize(),
                        ))
                        .into_owned()
                    });
                    bail!(
                        "cannot compile the picture converter: {error} {}",
                        detail.unwrap_or_default()
                    );
                }
                let code = code.context("no shader code")?;
                // SAFETY: as above.
                Ok(unsafe {
                    std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize())
                }
                .to_vec())
            };
            (|| {
                Ok(Compiled {
                    vertex: build("vertex", "vs_5_0")?,
                    luma: build("luma", "ps_5_0")?,
                    colour: build("colour", "ps_5_0")?,
                })
            })()
            .map_err(|error: anyhow::Error| format!("{error:#}"))
        })
        .as_ref()
        .map_err(|error| anyhow::anyhow!("{error}"))
}

/// An NV12 texture and the views a draw into its two planes needs.
struct Target {
    texture: ID3D11Texture2D,
    luma: ID3D11RenderTargetView,
    colour: ID3D11RenderTargetView,
}

/// Turns pictures into NV12 textures on the GPU. Its textures take turns,
/// so the one an encoder still holds is not drawn over.
pub(super) struct Converter {
    gpu: std::rc::Rc<Device>,
    size: (u32, u32),
    source: ID3D11Texture2D,
    source_view: ID3D11ShaderResourceView,
    targets: Vec<Target>,
    next: usize,
    vertex: ID3D11VertexShader,
    luma: ID3D11PixelShader,
    colour: ID3D11PixelShader,
}

/// NV12 textures kept in turn (an encoder holds at most the last two).
const TARGETS: usize = 3;

impl Converter {
    /// A converter for `size` (even) pictures on `gpu`.
    pub(super) fn new(gpu: std::rc::Rc<Device>, size: (u32, u32)) -> Result<Self> {
        let shaders = compiled()?;
        // SAFETY: plain COM calls.
        unsafe {
            let support = gpu.device.CheckFormatSupport(DXGI_FORMAT_NV12)?;
            #[allow(clippy::cast_sign_loss)] // flag bits
            if support & D3D11_FORMAT_SUPPORT_RENDER_TARGET.0 as u32 == 0 {
                bail!("{} cannot draw into NV12 textures", gpu.card.name);
            }
        }
        let source = gpu.texture(
            size,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            D3D11_BIND_SHADER_RESOURCE.0 as u32,
        )?;
        let mut source_view = None;
        // SAFETY: plain COM call, our own out-pointer.
        unsafe {
            gpu.device
                .CreateShaderResourceView(&source, None, Some(&raw mut source_view))
        }
        .context("cannot view the picture")?;
        let mut targets = Vec::new();
        for _ in 0..TARGETS {
            let texture = gpu.texture(
                size,
                DXGI_FORMAT_NV12,
                (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            )?;
            let view = |format| -> Result<ID3D11RenderTargetView> {
                let desc = D3D11_RENDER_TARGET_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 },
                    },
                };
                let mut view = None;
                // SAFETY: a valid description, our own out-pointer.
                unsafe {
                    gpu.device
                        .CreateRenderTargetView(&texture, Some(&raw const desc), Some(&raw mut view))
                }
                .context("cannot draw into the NV12 texture")?;
                view.context("no render target")
            };
            targets.push(Target {
                luma: view(DXGI_FORMAT_R8_UNORM)?,
                colour: view(DXGI_FORMAT_R8G8_UNORM)?,
                texture,
            });
        }
        let (mut vertex, mut luma, mut colour) = (None, None, None);
        // SAFETY: plain COM calls on the compiled code, our own out-pointers.
        unsafe {
            gpu.device
                .CreateVertexShader(&shaders.vertex, None, Some(&raw mut vertex))?;
            gpu.device
                .CreatePixelShader(&shaders.luma, None, Some(&raw mut luma))?;
            gpu.device
                .CreatePixelShader(&shaders.colour, None, Some(&raw mut colour))?;
        }
        Ok(Self {
            size,
            source,
            source_view: source_view.context("no view")?,
            targets,
            next: 0,
            vertex: vertex.context("no shader")?,
            luma: luma.context("no shader")?,
            colour: colour.context("no shader")?,
            gpu,
        })
    }

    #[cfg(test)]
    pub(super) fn device(&self) -> &Device {
        &self.gpu
    }

    /// The NV12 textures (for an encoder that registers them up front).
    pub(super) fn targets(&self) -> impl Iterator<Item = &ID3D11Texture2D> {
        self.targets.iter().map(|target| &target.texture)
    }

    /// Uploads `pixels` (exactly the converter's size) and converts them;
    /// the NV12 texture they land in, and its place among the targets.
    pub(super) fn convert(&mut self, pixels: &[u32]) -> Result<(&ID3D11Texture2D, usize)> {
        let (width, height) = self.size;
        if pixels.len() != (width * height) as usize {
            bail!("the picture is not the size the converter was made for");
        }
        // SAFETY: the pixels are `width * height` long, as the texture is.
        unsafe {
            self.gpu
                .context
                .UpdateSubresource(&self.source, 0, None, pixels.as_ptr().cast(), width * 4, 0);
        }
        Ok(self.draw())
    }

    #[allow(clippy::cast_precision_loss)] // picture sizes are far below 2^24
    fn draw(&mut self) -> (&ID3D11Texture2D, usize) {
        let turn = self.next;
        self.next = (self.next + 1) % self.targets.len();
        let target = &self.targets[turn];
        let context = &self.gpu.context;
        let (width, height) = self.size;
        let viewport = |width: u32, height: u32| D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: width as f32,
            Height: height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        // SAFETY: plain COM calls on live objects of this device.
        unsafe {
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.IASetInputLayout(None);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShaderResources(0, Some(&[Some(self.source_view.clone())]));
            context.OMSetRenderTargets(Some(&[Some(target.luma.clone())]), None);
            context.RSSetViewports(Some(&[viewport(width, height)]));
            context.PSSetShader(&self.luma, None);
            context.Draw(3, 0);
            context.OMSetRenderTargets(Some(&[Some(target.colour.clone())]), None);
            context.RSSetViewports(Some(&[viewport(width / 2, height / 2)]));
            context.PSSetShader(&self.colour, None);
            context.Draw(3, 0);
            // Nothing stays bound: the encoder will use the texture.
            context.OMSetRenderTargets(None, None);
            context.PSSetShaderResources(0, Some(&[None]));
            context.Flush();
        }
        (&self.targets[turn].texture, turn)
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    #[test]
    fn a_packed_driver_version_reads_the_way_drivers_show_it() {
        let packed = (31u64 << 48) | (0x65 << 16) | 0x1196;
        assert_eq!(super::dotted(&format!("{packed:016x}")), "31.0.101.4502");
        assert_eq!(super::dotted("unknown"), "unknown");
    }

    /// The driver's folder, where the system gives one, is in the driver store.
    #[test]
    fn a_cards_driver_folder_is_in_the_driver_store() {
        for card in super::cards() {
            eprintln!(
                "{}: driver {} folder {:?}",
                card.name,
                card.driver,
                card.driver_folder()
            );
            if let Some(folder) = card.driver_folder() {
                assert!(folder.to_string_lossy().to_lowercase().contains("driverstore"));
            }
        }
    }

    use super::*;
    use crate::share::encoder::yuv;

    /// Reads an NV12 texture back (for the tests only).
    fn read_nv12(converter: &Converter, texture: &ID3D11Texture2D) -> Result<Vec<u8>> {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_USAGE_STAGING,
        };
        let (width, height) = (converter.size.0 as usize, converter.size.1 as usize);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: converter.size.0,
            Height: converter.size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let gpu = converter.device();
        let mut staging = None;
        // SAFETY: valid description, our own out-pointer; the mapped memory
        // holds `height * 3 / 2` rows of `pitch` bytes while mapped.
        unsafe {
            gpu.device
                .CreateTexture2D(&raw const desc, None, Some(&raw mut staging))?;
            let staging = staging.context("no staging texture")?;
            gpu.context.CopyResource(&staging, texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))?;
            let pitch = mapped.RowPitch as usize;
            let mut out = Vec::new();
            for row in 0..height * 3 / 2 {
                out.extend_from_slice(std::slice::from_raw_parts(
                    mapped.pData.cast::<u8>().add(row * pitch),
                    width,
                ));
            }
            gpu.context.Unmap(&staging, 0);
            Ok(out)
        }
    }

    /// The GPU's NV12 equals the CPU's byte for byte (when this PC has a
    /// GPU that can draw into NV12).
    #[test]
    fn the_gpu_conversion_matches_the_cpu_one() -> Result<()> {
        let Some(card) = cards().into_iter().next() else {
            eprintln!("no graphics card here: skipped");
            return Ok(());
        };
        let gpu = Rc::new(Device::open(card)?);
        let (width, height) = (64u32, 48u32);
        let mut converter = match Converter::new(gpu, (width, height)) {
            Ok(converter) => converter,
            Err(error) => {
                eprintln!("no GPU conversion here: {error:#}");
                return Ok(());
            }
        };
        let mut seed = 0x1234_5678_u32;
        let pixels: Vec<u32> = (0..width * height)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed & 0x00ff_ffff
            })
            .collect();
        let (texture, _) = converter.convert(&pixels)?;
        let texture = texture.clone();
        let from_gpu = read_nv12(&converter, &texture)?;
        let mut reference = vec![0; (width * height * 3 / 2) as usize];
        yuv::nv12(&pixels, width as usize, height as usize, &mut reference);
        let worst = from_gpu
            .iter()
            .zip(&reference)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert_eq!(worst, 0, "the GPU and the CPU disagree by {worst}");
        Ok(())
    }
}
