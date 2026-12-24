//! HEVC decoding with the graphics card, straight through Direct3D 11: the
//! Media Foundation decoder is a Store add-on most PCs do not have.
//!
//! [`hevc`](super::hevc) reads the headers; the card gets them in the
//! structures of Microsoft's "DirectX Video Acceleration Specification for
//! High Efficiency Video Coding", and the slices as they came. The pictures
//! are decoded into the slices of one NV12 texture array, where they stay as
//! references, and converted from there like those of the H.264 decoder.

#![allow(unsafe_code)] // Direct3D

use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_DECODER, D3D11_DECODER_PROFILE_HEVC_VLD_MAIN, D3D11_TEX2D_VDOV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_VDOV_DIMENSION_TEXTURE2D, D3D11_VIDEO_DECODER_BUFFER_BITSTREAM,
    D3D11_VIDEO_DECODER_BUFFER_DESC, D3D11_VIDEO_DECODER_BUFFER_INVERSE_QUANTIZATION_MATRIX,
    D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS, D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL,
    D3D11_VIDEO_DECODER_BUFFER_TYPE, D3D11_VIDEO_DECODER_CONFIG, D3D11_VIDEO_DECODER_DESC,
    D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC, D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC_0, ID3D11Texture2D,
    ID3D11VideoDecoder, ID3D11VideoDecoderOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIAdapter;
use windows::core::BOOL;

use super::Surface;
use super::gpu::{Crop, Gpu};
use super::hevc::{Decoded, Parser, Picture, Plan, ScalingLists, Sps};
use crate::libretro::host::Frame;

/// The size the card is asked about before the stream's is known.
const USUAL_SIZE: (u32, u32) = (1920, 1088);
/// The specification of the structures asks for textures of whole 128x128 blocks.
const ALIGNMENT: u32 = 128;
/// Textures beyond what the stream says it needs, and the most it may need.
const SPARE_SLOTS: u8 = 2;
const MOST_SLOTS: u8 = 17;
/// The bitstream buffer is filled up to a multiple of this.
const PADDING: usize = 128;
/// A slice as the card gets it starts with this.
const START_CODE: [u8; 3] = [0, 0, 1];
/// How often, and how far apart, a busy card is asked to begin a picture.
const BEGIN_TRIES: u32 = 50;
const BEGIN_WAIT: Duration = Duration::from_millis(2);
/// `E_PENDING` and `D3DERR_WASSTILLDRAWING`: the card is busy.
const PENDING: i32 = 0x8000_000a_u32.cast_signed();
const STILL_DRAWING: i32 = 0x8876_021c_u32.cast_signed();

/// No picture (`bPicEntry`, and the places in the reference picture sets).
const NONE: u8 = 0xff;
/// `AssociatedFlag` of a reference: it is a long-term one.
const LONG_TERM: u8 = 0x80;

/// `DXVA_PicParams_HEVC` of dxva.h. The bit fields are whole words here.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
struct PicParams {
    pic_width_in_min_cbs_y: u16,
    pic_height_in_min_cbs_y: u16,
    format_and_sequence_info_flags: u16,
    curr_pic: u8,
    sps_max_dec_pic_buffering_minus1: u8,
    log2_min_luma_coding_block_size_minus3: u8,
    log2_diff_max_min_luma_coding_block_size: u8,
    log2_min_transform_block_size_minus2: u8,
    log2_diff_max_min_transform_block_size: u8,
    max_transform_hierarchy_depth_inter: u8,
    max_transform_hierarchy_depth_intra: u8,
    num_short_term_ref_pic_sets: u8,
    num_long_term_ref_pics_sps: u8,
    num_ref_idx_default_active_minus1: [u8; 2],
    init_qp_minus26: i8,
    num_delta_pocs_of_ref_rps_idx: u8,
    num_bits_for_short_term_rps_in_slice: u16,
    reserved2: u16,
    coding_param_tool_flags: u32,
    coding_setting_picture_property_flags: u32,
    pps_cb_qp_offset: i8,
    pps_cr_qp_offset: i8,
    num_tile_columns_minus1: u8,
    num_tile_rows_minus1: u8,
    column_width_minus1: [u16; 19],
    row_height_minus1: [u16; 21],
    diff_cu_qp_delta_depth: u8,
    pps_beta_offset_div2: i8,
    pps_tc_offset_div2: i8,
    log2_parallel_merge_level_minus2: u8,
    curr_pic_order_cnt_val: i32,
    ref_pic_list: [u8; 15],
    reserved5: u8,
    pic_order_cnt_val_list: [i32; 15],
    ref_pic_set_st_curr_before: [u8; 8],
    ref_pic_set_st_curr_after: [u8; 8],
    ref_pic_set_lt_curr: [u8; 8],
    reserved6: u16,
    reserved7: u16,
    status_report_feedback_number: u32,
}

/// `DXVA_Qmatrix_HEVC`.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
struct Qmatrix {
    lists_4x4: [[u8; 16]; 6],
    lists_8x8: [[u8; 64]; 6],
    lists_16x16: [[u8; 64]; 6],
    lists_32x32: [[u8; 64]; 2],
    dc_16x16: [u8; 6],
    dc_32x32: [u8; 2],
}

/// `DXVA_Slice_HEVC_Short`.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
struct SliceShort {
    location: u32,
    bytes: u32,
    bad_slice_chopping: u16,
}

const _: () = assert!(size_of::<PicParams>() == 232);
const _: () = assert!(size_of::<Qmatrix>() == 1000);
const _: () = assert!(size_of::<SliceShort>() == 10);

/// Memory with no gaps, that the card's buffers can be filled with.
///
/// # Safety
///
/// Every byte of the type is initialized: it has no padding.
unsafe trait Plain: Copy {}
// SAFETY: packed structures of integers.
unsafe impl Plain for PicParams {}
// SAFETY: as above.
unsafe impl Plain for Qmatrix {}
// SAFETY: as above.
unsafe impl Plain for SliceShort {}

fn bytes_of<T: Plain>(items: &[T]) -> &[u8] {
    // SAFETY: `Plain` types have no uninitialized bytes, and a byte has no alignment.
    unsafe { std::slice::from_raw_parts(items.as_ptr().cast(), size_of_val(items)) }
}

/// The card's HEVC decoder.
pub(crate) struct HevcDecoder {
    gpu: Gpu,
    parser: Parser,
    session: Option<Session>,
    /// Counts the pictures given to the card (`StatusReportFeedbackNumber`).
    fed: u32,
}

// SAFETY: the decoder is built on the setup thread and then moved to the
// thread that receives the stream, which alone uses it; the device is
// multithread protected (`create_device`), so the hand-over is sound.
unsafe impl Send for HevcDecoder {}

impl std::fmt::Debug for HevcDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HevcDecoder")
            .field("name", &self.gpu.name)
            .field("size", &self.session.as_ref().map(|s| s.size))
            .finish_non_exhaustive()
    }
}

/// The card's decoder for one picture size.
struct Session {
    decoder: ID3D11VideoDecoder,
    /// The decoded pictures, and how the decoder writes to each.
    texture: ID3D11Texture2D,
    views: Vec<ID3D11VideoDecoderOutputView>,
    size: (u32, u32),
    decoded: Decoded,
}

/// The picture was decoded, and later ones can refer to it, but it cannot be
/// shown: the window still holds every texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NoFreeTexture;

impl std::fmt::Display for NoFreeTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no free texture for the picture")
    }
}

impl std::error::Error for NoFreeTexture {}

impl HevcDecoder {
    /// A decoder on the default graphics card.
    pub(crate) fn new() -> Result<Self> {
        Self::on(None)
    }

    fn on(adapter: Option<&IDXGIAdapter>) -> Result<Self> {
        let mut gpu = Gpu::new(adapter)?;
        gpu.enhance();
        configuration(&gpu, USUAL_SIZE)?;
        Ok(Self {
            gpu,
            parser: Parser::default(),
            session: None,
            fed: 0,
        })
    }

    /// Whether the default graphics card decodes HEVC (asked once).
    pub(crate) fn supported() -> bool {
        static SUPPORTED: OnceLock<bool> = OnceLock::new();
        *SUPPORTED.get_or_init(|| {
            Self::new()
                .inspect_err(|error| tracing::info!("no HEVC decoder: {error:#}"))
                .is_ok()
        })
    }

    /// The graphics card's name.
    pub(crate) fn name(&self) -> &str {
        &self.gpu.name
    }

    /// Decodes one picture (Annex B): one picture out for each picture in, or
    /// [`NoFreeTexture`] when it cannot be shown.
    ///
    /// After an error, later pictures are decoded if the ones they are
    /// predicted from are here, and in any case from the next key picture
    /// on. What is missing is told by the picture numbers in the stream, of
    /// which an encoder may write as few as four bits: after 16 lost
    /// pictures the next one can look as if none was. The caller, who knows
    /// what was lost, must then wait for a key picture or a repair.
    pub(crate) fn decode(&mut self, bitstream: &[u8]) -> Result<Surface> {
        let picture = self.parser.picture(bitstream)?;
        if picture.idr {
            self.prepare(&picture.sps)?;
        }
        let session = self.session.as_mut().context("no HEVC key picture yet")?;
        let plan = session.decoded.plan(&picture.references)?;
        self.fed = self.fed.wrapping_add(1).max(1);
        submit(&self.gpu, session, &picture, &plan, self.fed)?;
        session.decoded.keep(plan.slot, picture.poc);
        let (left, top, width, height) = picture.sps.window;
        let crop = Crop {
            left,
            top,
            width,
            height,
        };
        self.gpu
            .convert(&session.texture, plan.slot.into(), crop)?
            .ok_or_else(|| NoFreeTexture.into())
    }

    /// Copies a decoded picture to memory (`0x00RRGGBB`).
    pub(crate) fn read(&mut self, picture: &Surface, frame: &mut Frame) -> Result<()> {
        self.gpu.read(picture, frame)
    }

    /// Makes the card's decoder for a key picture, unless the last one will do.
    fn prepare(&mut self, sps: &Sps) -> Result<()> {
        let slots = (sps.max_dec_pic_buffering_minus1 + 1 + SPARE_SLOTS).min(MOST_SLOTS);
        if (self.session.as_ref())
            .is_some_and(|session| session.size == sps.size && session.views.len() == usize::from(slots))
        {
            return Ok(());
        }
        self.session = None; // its memory first
        self.session = Some(Session::new(&self.gpu, sps.size, slots)?);
        Ok(())
    }
}

/// How the card decodes HEVC pictures of this size, if it does.
fn configuration(
    gpu: &Gpu,
    (width, height): (u32, u32),
) -> Result<(D3D11_VIDEO_DECODER_DESC, D3D11_VIDEO_DECODER_CONFIG)> {
    let desc = D3D11_VIDEO_DECODER_DESC {
        Guid: D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
        SampleWidth: width,
        SampleHeight: height,
        OutputFormat: DXGI_FORMAT_NV12,
    };
    let video = &gpu.video_device;
    // SAFETY: plain COM calls.
    unsafe {
        let known = video
            .CheckVideoDecoderFormat(&D3D11_DECODER_PROFILE_HEVC_VLD_MAIN, DXGI_FORMAT_NV12)
            .is_ok_and(BOOL::as_bool);
        ensure!(known, "{} does not decode HEVC", gpu.name);
        let count = video
            .GetVideoDecoderConfigCount(&raw const desc)
            .with_context(|| format!("{} does not decode HEVC of {width}x{height}", gpu.name))?;
        for index in 0..count {
            let mut config = D3D11_VIDEO_DECODER_CONFIG::default();
            video.GetVideoDecoderConfig(&raw const desc, index, &raw mut config)?;
            // The bitstream as it is, with the short slice structure.
            if config.ConfigBitstreamRaw == 1 {
                return Ok((desc, config));
            }
        }
    }
    bail!("{} does not decode HEVC of {width}x{height}", gpu.name)
}

impl Session {
    fn new(gpu: &Gpu, size: (u32, u32), slots: u8) -> Result<Self> {
        let (desc, config) = configuration(gpu, size)?;
        let texture_desc = D3D11_TEXTURE2D_DESC {
            Width: size.0.next_multiple_of(ALIGNMENT),
            Height: size.1.next_multiple_of(ALIGNMENT),
            MipLevels: 1,
            ArraySize: slots.into(),
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_DECODER.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        // SAFETY: plain COM calls; the out parameters are filled on success.
        unsafe {
            let decoder = (gpu.video_device)
                .CreateVideoDecoder(&raw const desc, &raw const config)
                .context("no HEVC decoder")?;
            let mut texture = None;
            gpu.device
                .CreateTexture2D(&raw const texture_desc, None, Some(&raw mut texture))
                .context("no textures for the HEVC decoder")?;
            let texture = texture.context("no textures for the HEVC decoder")?;
            let mut views = Vec::with_capacity(slots.into());
            for slot in 0..slots {
                let view_desc = D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC {
                    DecodeProfile: D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
                    ViewDimension: D3D11_VDOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VDOV {
                            ArraySlice: slot.into(),
                        },
                    },
                };
                let mut view = None;
                gpu.video_device
                    .CreateVideoDecoderOutputView(&texture, &raw const view_desc, Some(&raw mut view))
                    .context("no view for the HEVC decoder")?;
                views.push(view.context("no view for the HEVC decoder")?);
            }
            Ok(Self {
                decoder,
                texture,
                views,
                size,
                decoded: Decoded::new(slots),
            })
        }
    }
}

/// Has the card decode `picture` into its texture.
fn submit(gpu: &Gpu, session: &Session, picture: &Picture<'_>, plan: &Plan, number: u32) -> Result<()> {
    let view = (session.views.get(usize::from(plan.slot))).context("no texture for the picture")?;
    let (bitstream, slices) = bitstream(&picture.slices)?;
    let parameters = parameters(picture, plan, number)?;
    // The picture's own lists, or the sequence's.
    let matrix = (picture.sps.scaling.as_ref())
        .map(|sequence| quantization(picture.pps.scaling.as_ref().unwrap_or(sequence)));
    let context = &gpu.video_context;
    // SAFETY: plain COM calls on this session's objects.
    unsafe {
        let mut tries = 0;
        while let Err(error) = context.DecoderBeginFrame(&session.decoder, view, 0, None) {
            tries += 1;
            if tries == BEGIN_TRIES || ![PENDING, STILL_DRAWING].contains(&error.code().0) {
                return Err(error).context("the card cannot begin a picture");
            }
            std::thread::sleep(BEGIN_WAIT);
        }
    }
    let fill = || -> Result<()> {
        let mut buffers = vec![buffer(
            gpu,
            session,
            D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS,
            bytes_of(&[parameters]),
        )?];
        if let Some(matrix) = matrix {
            buffers.push(buffer(
                gpu,
                session,
                D3D11_VIDEO_DECODER_BUFFER_INVERSE_QUANTIZATION_MATRIX,
                bytes_of(&[matrix]),
            )?);
        }
        for (kind, bytes) in [
            (D3D11_VIDEO_DECODER_BUFFER_BITSTREAM, &bitstream[..]),
            (D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL, bytes_of(&slices)),
        ] {
            buffers.push(buffer(gpu, session, kind, bytes)?);
        }
        // SAFETY: a plain COM call; the buffers were just filled.
        unsafe { context.SubmitDecoderBuffers(&session.decoder, &buffers) }
            .context("the card refused the picture")
    };
    let filled = fill();
    // SAFETY: a plain COM call; ends the picture begun above, whatever became of it.
    let ended = unsafe { context.DecoderEndFrame(&session.decoder) };
    filled.and(ended.context("the card cannot end the picture"))
}

/// Copies `bytes` into the decoder's buffer of this kind.
fn buffer(
    gpu: &Gpu,
    session: &Session,
    kind: D3D11_VIDEO_DECODER_BUFFER_TYPE,
    bytes: &[u8],
) -> Result<D3D11_VIDEO_DECODER_BUFFER_DESC> {
    let context = &gpu.video_context;
    let (mut size, mut data) = (0u32, std::ptr::null_mut());
    // SAFETY: the buffer holds `size` bytes between getting and releasing it,
    // and no more than that are written.
    unsafe {
        context
            .GetDecoderBuffer(&session.decoder, kind, &raw mut size, &raw mut data)
            .context("no buffer for the decoder")?;
        let fits = !data.is_null() && bytes.len() <= size as usize;
        if fits {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len());
        }
        context
            .ReleaseDecoderBuffer(&session.decoder, kind)
            .context("cannot release the decoder's buffer")?;
        ensure!(fits, "{} bytes do not fit in the decoder's {size}", bytes.len());
    }
    Ok(D3D11_VIDEO_DECODER_BUFFER_DESC {
        BufferType: kind,
        DataSize: u32::try_from(bytes.len())?,
        ..Default::default()
    })
}

/// The slices one after another, and where each is.
fn bitstream(slices: &[&[u8]]) -> Result<(Vec<u8>, Vec<SliceShort>)> {
    let total: usize = slices.iter().map(|slice| START_CODE.len() + slice.len()).sum();
    let mut data = Vec::with_capacity(total + PADDING);
    let mut control = Vec::with_capacity(slices.len());
    for slice in slices {
        let location = u32::try_from(data.len())?;
        data.extend(START_CODE);
        data.extend(*slice);
        control.push(SliceShort {
            location,
            bytes: u32::try_from(START_CODE.len() + slice.len())?,
            bad_slice_chopping: 0,
        });
    }
    // The zeros at the end count as part of the last slice.
    let length = data.len();
    data.resize(length.next_multiple_of(PADDING), 0);
    if let Some(last) = control.last_mut() {
        last.bytes = (last.bytes.checked_add(u32::try_from(data.len() - length)?))
            .context("a picture too large for the card")?;
    }
    Ok((data, control))
}

/// What the headers say, as the card wants it.
fn parameters(picture: &Picture<'_>, plan: &Plan, number: u32) -> Result<PicParams> {
    let (sps, pps) = (&*picture.sps, &*picture.pps);
    let log2_min_cb = sps.log2_min_cb_minus3 + 3;
    let mut ref_pic_list = [NONE; 15];
    let mut pic_order_cnt_val_list = [0; 15];
    for ((entry, poc), held) in (ref_pic_list.iter_mut().zip(&mut pic_order_cnt_val_list)).zip(&plan.held) {
        *entry = held.slot | if held.long { LONG_TERM } else { 0 };
        *poc = held.poc;
    }
    let places = |used: &[u8]| {
        let mut places = [NONE; 8];
        places.iter_mut().zip(used).for_each(|(place, &at)| *place = at);
        places
    };
    Ok(PicParams {
        pic_width_in_min_cbs_y: u16::try_from(sps.size.0 >> log2_min_cb)?,
        pic_height_in_min_cbs_y: u16::try_from(sps.size.1 >> log2_min_cb)?,
        // chroma_format_idc 1 (4:2:0), and 8 bits.
        format_and_sequence_info_flags: 1 | u16::from(sps.log2_max_poc_lsb - 4) << 9,
        curr_pic: plan.slot,
        sps_max_dec_pic_buffering_minus1: sps.max_dec_pic_buffering_minus1,
        log2_min_luma_coding_block_size_minus3: sps.log2_min_cb_minus3,
        log2_diff_max_min_luma_coding_block_size: sps.log2_diff_max_min_cb,
        log2_min_transform_block_size_minus2: sps.log2_min_tb_minus2,
        log2_diff_max_min_transform_block_size: sps.log2_diff_max_min_tb,
        max_transform_hierarchy_depth_inter: sps.max_transform_hierarchy_depth_inter,
        max_transform_hierarchy_depth_intra: sps.max_transform_hierarchy_depth_intra,
        num_short_term_ref_pic_sets: u8::try_from(sps.short_sets())?,
        num_long_term_ref_pics_sps: u8::try_from(sps.long_sets())?,
        num_ref_idx_default_active_minus1: pps.num_ref_idx_default_active_minus1,
        init_qp_minus26: pps.init_qp_minus26,
        num_delta_pocs_of_ref_rps_idx: picture.short_set_from,
        num_bits_for_short_term_rps_in_slice: picture.short_set_bits,
        reserved2: 0,
        coding_param_tool_flags: sps.tools | pps.tools,
        // IrapPicFlag, IdrPicFlag and IntraPicFlag.
        coding_setting_picture_property_flags: pps.settings
            | u32::from(picture.irap) << 16
            | u32::from(picture.idr) << 17
            | u32::from(picture.irap) << 18,
        pps_cb_qp_offset: pps.cb_qp_offset,
        pps_cr_qp_offset: pps.cr_qp_offset,
        num_tile_columns_minus1: pps.num_tile_columns_minus1,
        num_tile_rows_minus1: pps.num_tile_rows_minus1,
        column_width_minus1: pps.column_width_minus1,
        row_height_minus1: pps.row_height_minus1,
        diff_cu_qp_delta_depth: pps.diff_cu_qp_delta_depth,
        pps_beta_offset_div2: pps.beta_offset_div2,
        pps_tc_offset_div2: pps.tc_offset_div2,
        log2_parallel_merge_level_minus2: pps.log2_parallel_merge_level_minus2,
        curr_pic_order_cnt_val: picture.poc,
        ref_pic_list,
        reserved5: 0,
        pic_order_cnt_val_list,
        ref_pic_set_st_curr_before: places(&plan.before),
        ref_pic_set_st_curr_after: places(&plan.after),
        ref_pic_set_lt_curr: places(&plan.long),
        reserved6: 0,
        reserved7: 0,
        status_report_feedback_number: number,
    })
}

fn quantization(scaling: &ScalingLists) -> Qmatrix {
    let [small, lists_8x8, lists_16x16, large] = scaling.lists;
    let [dc_16x16, dc_large] = scaling.dc;
    Qmatrix {
        lists_4x4: small.map(|list| std::array::from_fn(|i| list[i])),
        lists_8x8,
        lists_16x16,
        lists_32x32: [large[0], large[3]],
        dc_16x16,
        dc_32x32: [dc_large[0], dc_large[3]],
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

    use super::super::hevc::samples::{CARDS, OTHERS, Sample};
    use super::super::stream::{Bits, unescape, units};
    use super::*;

    /// A decoder on every graphics card of this PC that decodes HEVC.
    fn decoders() -> Result<Vec<HevcDecoder>> {
        let mut decoders = Vec::new();
        // SAFETY: plain COM calls.
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }?;
        for index in 0.. {
            // SAFETY: as above.
            let Ok(adapter) = (unsafe { factory.EnumAdapters(index) }) else {
                break;
            };
            match HevcDecoder::on(Some(&adapter)) {
                Ok(decoder) => decoders.push(decoder),
                Err(error) => eprintln!("skipped: graphics card {index}: {error:#}"),
            }
        }
        if decoders.is_empty() {
            eprintln!("skipped: no graphics card here decodes HEVC");
        }
        Ok(decoders)
    }

    /// The last decoded picture as the card made it: NV12, cropped.
    fn nv12(decoder: &HevcDecoder, (width, height): (u32, u32)) -> Result<Vec<u8>> {
        let session = decoder.session.as_ref().context("nothing decoded")?;
        let slot = session.decoded.last().context("nothing decoded")?.slot;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        let mut bytes = Vec::new();
        // SAFETY: plain COM calls; the mapped memory holds the luma rows and,
        // after all rows of the texture, the chroma ones.
        unsafe {
            session.texture.GetDesc(&raw mut desc);
            desc.ArraySize = 1;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut staging = None;
            (decoder.gpu.device).CreateTexture2D(&raw const desc, None, Some(&raw mut staging))?;
            let staging = staging.context("no staging texture")?;
            let context = &decoder.gpu.context;
            context.CopySubresourceRegion(&staging, 0, 0, 0, 0, &session.texture, slot.into(), None);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))?;
            for row in (0..height).chain(desc.Height..desc.Height + height / 2) {
                let line = (mapped.pData.cast::<u8>()).add(row as usize * mapped.RowPitch as usize);
                bytes.extend(std::slice::from_raw_parts(line, width as usize));
            }
            context.Unmap(&staging, 0);
        }
        Ok(bytes)
    }

    /// MD5 (RFC 1321), to compare with `FFmpeg`'s checksums.
    fn md5(data: &[u8]) -> String {
        const SHIFTS: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
        let mut message = data.to_vec();
        message.push(0x80);
        message.resize((message.len() + 8).next_multiple_of(64) - 8, 0);
        message.extend((data.len() as u64 * 8).to_le_bytes());
        let mut state = [0x6745_2301_u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
        for block in message.as_chunks::<64>().0 {
            let words = block.as_chunks::<4>().0;
            let [mut a, mut b, mut c, mut d] = state;
            for i in 0..64 {
                let (mix, word) = match i / 16 {
                    0 => (b & c | !b & d, i),
                    1 => (d & b | !d & c, 5 * i + 1),
                    2 => (b ^ c ^ d, 3 * i + 5),
                    _ => (c ^ (b | !d), 7 * i),
                };
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    clippy::cast_precision_loss
                )]
                let constant = (((i + 1) as f64).sin().abs() * 4_294_967_296.0) as u32;
                let sum = (a.wrapping_add(mix))
                    .wrapping_add(constant)
                    .wrapping_add(u32::from_le_bytes(words[word % 16]));
                (a, d, c) = (d, c, b);
                b = b.wrapping_add(sum.rotate_left(SHIFTS[i / 16][i % 4]));
            }
            for (state, value) in state.iter_mut().zip([a, b, c, d]) {
                *state = state.wrapping_add(value);
            }
        }
        // The digits of its bytes, the first byte first.
        state.map(|word| format!("{:08x}", word.swap_bytes())).concat()
    }

    fn check(decoder: &mut HevcDecoder, sample: &Sample) -> Result<()> {
        let (pictures, checksums) = (sample.pictures(), sample.checksums());
        assert_eq!(pictures.len(), checksums.len());
        for (i, (bitstream, expected)) in pictures.iter().zip(checksums).enumerate() {
            let surface = decoder
                .decode(bitstream)
                .with_context(|| format!("{} {i} on {}", sample.name, decoder.name()))?;
            assert_eq!(surface.size(), (322, 182));
            let found = md5(&nv12(decoder, surface.size())?);
            assert_eq!(found, expected, "{} {i} on {}", sample.name, decoder.name());
        }
        eprintln!(
            "{}: all {} pictures of {} match",
            decoder.name(),
            pictures.len(),
            sample.name
        );
        Ok(())
    }

    #[test]
    fn checksums_are_md5() {
        assert_eq!(md5(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5(&[b'a'; 64]), "014842d480b571495a4a0363793f7367");
    }

    #[test]
    fn every_card_decodes_every_picture_exactly() -> Result<()> {
        for mut decoder in decoders()? {
            // One decoder for all of them: each starts with a key picture.
            for sample in CARDS.iter().chain(&OTHERS) {
                check(&mut decoder, sample)?;
            }
        }
        Ok(())
    }

    #[test]
    fn a_lost_picture_is_an_error_until_the_next_key_picture() -> Result<()> {
        for mut decoder in decoders()? {
            for sample in CARDS {
                let pictures = sample.pictures();
                for bitstream in &pictures[..5] {
                    decoder.decode(bitstream)?;
                }
                for (i, bitstream) in pictures.iter().enumerate().skip(6) {
                    assert!(decoder.decode(bitstream).is_err(), "{} {i}", sample.name);
                }
                check(&mut decoder, &sample)?;
            }
        }
        Ok(())
    }

    /// The colours shown are the decoded ones, BT.601 and limited range.
    #[test]
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)] // small numbers
    fn the_picture_shown_is_the_decoded_one() -> Result<()> {
        for mut decoder in decoders()? {
            let mut frame = Frame::default();
            let surface = decoder.decode(&CARDS[0].pictures()[0])?;
            decoder.read(&surface, &mut frame)?;
            assert_eq!((frame.width, frame.height), (322, 182));
            let picture = nv12(&decoder, (322, 182))?;
            let (luma, chroma) = picture.split_at(322 * 182);
            let mut difference = [0.0; 3];
            for (i, &pixel) in frame.pixels.iter().enumerate() {
                let (x, y) = (i % 322, i / 322);
                let at = y / 2 * 322 + x / 2 * 2;
                let light = 1.164 * (f64::from(luma[i]) - 16.0);
                let (u, v) = (f64::from(chroma[at]) - 128.0, f64::from(chroma[at + 1]) - 128.0);
                let rgb = [
                    light + 1.596 * v,
                    light - 0.392 * u - 0.813 * v,
                    light + 2.017 * u,
                ];
                for ((sum, expected), shift) in difference.iter_mut().zip(rgb).zip([16, 8, 0]) {
                    *sum += f64::from(pixel >> shift & 255) - expected.clamp(0.0, 255.0);
                }
            }
            let bias = difference.map(|sum| sum / frame.pixels.len() as f64);
            eprintln!("{}: colours are {bias:.2?} off", decoder.name());
            assert!(bias.iter().all(|bias| bias.abs() < 2.0), "{bias:?}");
        }
        Ok(())
    }

    /// Bits written one by one.
    #[derive(Default)]
    struct Writer(Vec<bool>);

    impl Writer {
        fn bits(&mut self, value: u32, count: u32) {
            self.0.extend((0..count).rev().map(|bit| value >> bit & 1 == 1));
        }

        fn copy(&mut self, from: &mut Bits<'_>, count: usize) {
            self.0.extend((0..count).map_while(|_| from.bit()));
        }

        /// As a unit with its start code and emulation prevention.
        fn unit(mut self) -> Vec<u8> {
            self.0.resize(self.0.len().next_multiple_of(8), false);
            let mut out = vec![0, 0, 1];
            let mut zeros = 0;
            for byte in self.0.as_chunks::<8>().0 {
                let byte = byte.iter().fold(0, |byte, &bit| byte << 1 | u8::from(bit));
                if zeros >= 2 && byte <= 3 {
                    out.push(3);
                    zeros = 0;
                }
                zeros = if byte == 0 { zeros + 1 } else { 0 };
                out.push(byte);
            }
            out
        }
    }

    /// The first two pictures of `amf.h265`, made into a key picture and one
    /// that refers to it as a long-term reference, `poc` pictures later. The
    /// second decodes to the same picture as before: it has one reference
    /// and its motion does not depend on the distance.
    ///
    /// The places of the fields are those `FFmpeg`'s `trace_headers` tells.
    fn far_apart(poc: u32) -> (Vec<u8>, Vec<u8>) {
        let pictures = CARDS[0].pictures();
        let mut first = Vec::new();
        for unit in units(&pictures[0]) {
            if unit[0] >> 1 == 33 {
                let rbsp = unescape(unit);
                let (mut bits, mut sps) = (Bits::new(&rbsp), Writer::default());
                sps.copy(&mut bits, 219);
                bits.bit(); // long_term_ref_pics_present_flag, which was 0
                sps.bits(0b11, 2); // and num_long_term_ref_pics_sps: 0
                sps.copy(&mut bits, usize::MAX);
                first.extend(sps.unit());
            } else {
                first.extend([0, 0, 1]);
                first.extend(unit);
            }
        }
        let slice = units(&pictures[1])
            .find(|unit| unit[0] >> 1 == 1)
            .unwrap_or_default();
        let rbsp = unescape(slice);
        let (mut bits, mut far) = (Bits::new(&rbsp), Writer::default());
        far.copy(&mut bits, 21);
        bits.bits(5); // slice_pic_order_cnt_lsb and short_term_ref_pic_set_sps_flag
        far.bits(poc % 16, 4);
        // Its own short-term set: inter_ref_pic_set_prediction_flag 0,
        // num_negative_pics 0 and num_positive_pics 0.
        far.bits(0b0_0_1_1, 4);
        // num_long_term_pics 1, poc_lsb_lt 0, used_by_curr_pic_lt_flag 1 and
        // delta_poc_msb_present_flag 1.
        far.bits(0b010, 3);
        far.bits(0, 4);
        far.bits(0b11, 2);
        // delta_poc_msb_cycle_lt, in Exp-Golomb code.
        let code = poc / 16 + 1;
        far.bits(code, 2 * code.ilog2() + 1);
        far.copy(&mut bits, 36 - 26);
        far.bits(1, 1); // the slice data starts at the next whole byte
        far.0.resize(far.0.len().next_multiple_of(8), false);
        bits.bits(4); // where it did before: at bit 40
        far.copy(&mut bits, usize::MAX);
        (first, far.unit())
    }

    /// A repair refers to a picture from long ago; what came between is gone.
    #[test]
    fn a_long_term_reference_is_decoded_from() -> Result<()> {
        for mut decoder in decoders()? {
            let checksums = CARDS[0].checksums();
            // The numbers have four bits, so the picture must seem at most
            // 7 later than the last: the gap is made of steps.
            let (first, _) = far_apart(1);
            decoder.decode(&first)?;
            for poc in (7..=301).step_by(7) {
                let (_, far) = far_apart(poc);
                let surface = decoder.decode(&far).with_context(|| format!("picture {poc}"))?;
                let found = md5(&nv12(&decoder, surface.size())?);
                assert_eq!(found, checksums[1], "picture {poc} on {}", decoder.name());
            }
            eprintln!(
                "{}: a reference 301 pictures old gives the right picture",
                decoder.name()
            );
            // The same without the picture it refers to.
            for bitstream in &CARDS[1].pictures()[..2] {
                decoder.decode(bitstream)?;
            }
            assert!(decoder.decode(&far_apart(7).1).is_err());
        }
        Ok(())
    }
}
