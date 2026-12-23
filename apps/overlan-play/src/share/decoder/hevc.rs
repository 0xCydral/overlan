//! Reads the headers of an HEVC stream (Main profile, Annex B), and keeps
//! track of the pictures that later ones may refer to.
//!
//! A graphics card decodes the pictures but not their headers: it is told
//! what the parameter sets and the first slice header say, and which decoded
//! picture is in which texture. This module works that out, without touching
//! the card. The names of the fields are those of the specification (ITU-T
//! H.265, sections 7.3 and 8.3).
//!
//! The streams come from the network: every read is checked and every count
//! has a limit.

use std::fmt;
use std::sync::Arc;

use super::stream::{Bits, unescape, units};

/// The largest picture decoded.
const MOST_WIDTH: u32 = 4096;
const MOST_HEIGHT: u32 = 2304;
/// The most pictures one may keep for reference, by the specification.
const MOST_REFERENCES: u32 = 16;
/// As many as the card can be told about (`RefPicList`).
const MOST_HELD: usize = 15;
/// The most references of one kind the picture itself may use (`RefPicSetStCurrBefore`...).
const MOST_USED: usize = 8;
const MOST_SHORT_SETS: u32 = 64;
const MOST_LONG_SETS: u32 = 32;
/// More slices than any level allows.
const MOST_SLICES: usize = 600;
/// The slice header is read from this many bytes: the part needed is far
/// shorter, and the rest of the slice is the card's business.
const SLICE_HEADER: usize = 1024;

const BLA_FIRST: u8 = 16;
const BLA_LAST: u8 = 18;
const IDR_FIRST: u8 = 19;
const IDR_LAST: u8 = 20;
const CRA: u8 = 21;
const SPS: u8 = 33;
const PPS: u8 = 34;

/// Why a picture cannot be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Error {
    /// A header ends too soon.
    Truncated,
    /// Something no stream may contain.
    Invalid(&'static str),
    /// Something these streams do not use.
    Unsupported(&'static str),
    /// There is no picture in the data.
    NoPicture,
    /// Decoding can only start at a key picture.
    NoKey,
    /// The picture is predicted from one that is not here.
    MissingReference,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("an HEVC header ends too soon"),
            Self::Invalid(what) => write!(f, "invalid HEVC: {what}"),
            Self::Unsupported(what) => write!(f, "HEVC not supported here: {what}"),
            Self::NoPicture => f.write_str("no HEVC picture in the data"),
            Self::NoKey => f.write_str("waiting for an HEVC key picture"),
            Self::MissingReference => f.write_str("the picture refers to one that is missing"),
        }
    }
}

impl std::error::Error for Error {}

type Result<T, E = Error> = std::result::Result<T, E>;

/// [`Bits`] with errors, and a range for every number.
struct Reader<'a>(Bits<'a>);

impl Reader<'_> {
    fn flag(&mut self) -> Result<bool> {
        self.0.bit().ok_or(Error::Truncated)
    }

    /// A flag, as a bit at `shift`.
    fn flag_at(&mut self, shift: u32) -> Result<u32> {
        Ok(u32::from(self.flag()?) << shift)
    }

    fn bits(&mut self, count: u32) -> Result<u32> {
        self.0.bits(count).ok_or(Error::Truncated)
    }

    fn skip(&mut self, count: u32) -> Result<()> {
        for _ in 0..count {
            self.flag()?;
        }
        Ok(())
    }

    /// An unsigned number no larger than `most`.
    fn ue<T: TryFrom<u32>>(&mut self, most: u32, what: &'static str) -> Result<T> {
        let value = self.0.ue().ok_or(Error::Truncated)?;
        if value > most {
            return Err(Error::Invalid(what));
        }
        T::try_from(value).map_err(|_| Error::Invalid(what))
    }

    /// A signed number from `least` to `most`.
    fn se<T: TryFrom<i32>>(&mut self, least: i32, most: i32, what: &'static str) -> Result<T> {
        let value = self.0.se().ok_or(Error::Truncated)?;
        if !(least..=most).contains(&value) {
            return Err(Error::Invalid(what));
        }
        T::try_from(value).map_err(|_| Error::Invalid(what))
    }
}

/// A short-term reference picture set: how far each picture's number is from
/// the current one's, and whether the current one is predicted from it (or
/// it is only kept for later ones). The nearest come first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ShortSet {
    before: Vec<(i32, bool)>,
    after: Vec<(i32, bool)>,
}

impl ShortSet {
    fn len(&self) -> usize {
        self.before.len() + self.after.len()
    }
}

/// `st_ref_pic_set(index)`. A slice header's own set has the index after the
/// last of `sets`. Also gives the size of the set it is predicted from.
fn short_set(
    bits: &mut Reader<'_>,
    sets: &[ShortSet],
    index: usize,
    in_slice: bool,
) -> Result<(ShortSet, u8)> {
    let mut set = ShortSet::default();
    let mut predicted_from = 0;
    if index != 0 && bits.flag()? {
        let back = if in_slice {
            bits.ue::<usize>(MOST_SHORT_SETS, "delta_idx_minus1")? + 1
        } else {
            1
        };
        let negative = bits.flag()?;
        let delta = bits.ue::<i32>(0x7fff, "abs_delta_rps_minus1")? + 1;
        let delta = if negative { -delta } else { delta };
        let from = index
            .checked_sub(back)
            .and_then(|from| sets.get(from))
            .ok_or(Error::Invalid("delta_idx_minus1"))?;
        predicted_from = u8::try_from(from.len()).map_err(|_| Error::Invalid("reference picture set"))?;
        // Whether each picture of the other set, and that set's own picture
        // (the last), is used by this one; `None` when it is left out.
        let mut kept = Vec::with_capacity(from.len() + 1);
        for _ in 0..=from.len() {
            let used = bits.flag()?;
            kept.push((used || bits.flag()?).then_some(used));
        }
        let own = (delta, kept.last().copied().flatten());
        let moved = |list: &[(i32, bool)], first: usize| -> Vec<(i32, Option<bool>)> {
            let kept = kept.iter().skip(first);
            list.iter()
                .zip(kept)
                .map(|(&(poc, _), &used)| (poc + delta, used))
                .collect()
        };
        let (before, after) = (moved(&from.before, 0), moved(&from.after, from.before.len()));
        let choose = |(poc, used): (i32, Option<bool>)| Some((poc, used?));
        set.before = (after.iter().rev().chain([&own]).chain(&before).copied())
            .filter(|&(poc, _)| poc < 0)
            .filter_map(choose)
            .collect();
        set.after = (before.iter().rev().chain([&own]).chain(&after).copied())
            .filter(|&(poc, _)| poc > 0)
            .filter_map(choose)
            .collect();
    } else {
        let before: u32 = bits.ue(MOST_REFERENCES, "num_negative_pics")?;
        let after: u32 = bits.ue(MOST_REFERENCES - before, "num_positive_pics")?;
        for (count, sign, list) in [(before, -1, &mut set.before), (after, 1, &mut set.after)] {
            let mut poc = 0;
            for _ in 0..count {
                poc += sign * (bits.ue::<i32>(0x7fff, "delta_poc_minus1")? + 1);
                list.push((poc, bits.flag()?));
            }
        }
    }
    if set.len() > MOST_REFERENCES as usize {
        return Err(Error::Invalid("too many references"));
    }
    Ok((set, predicted_from))
}

/// Scaling lists in the order they are coded in: by size (4x4 to 32x32) and
/// matrix. The 32x32 ones are matrices 0 and 3.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ScalingLists {
    pub(super) lists: [[[u8; 64]; 6]; 4],
    /// The first coefficient of the 16x16 and 32x32 ones.
    pub(super) dc: [[u8; 6]; 2],
}

/// Table 7-6: the default lists for blocks of 8x8 and more.
const DEFAULT_INTRA: [u8; 64] = [
    16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 16, 17, 16, 17, 18, 17, 18, 18, 17, 18, 21, 19, 20, 21, 20,
    19, 21, 24, 22, 22, 24, 24, 22, 22, 24, 25, 25, 27, 30, 27, 25, 25, 29, 31, 35, 35, 31, 29, 36, 41, 44,
    41, 36, 47, 54, 54, 47, 65, 70, 65, 88, 88, 115,
];
const DEFAULT_INTER: [u8; 64] = [
    16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 17, 17, 17, 17, 18, 18, 18, 18, 18, 18, 20, 20, 20, 20, 20,
    20, 20, 24, 24, 24, 24, 24, 24, 24, 24, 25, 25, 25, 25, 25, 25, 25, 28, 28, 28, 28, 28, 28, 33, 33, 33,
    33, 33, 41, 41, 41, 41, 54, 54, 54, 71, 71, 91,
];

impl Default for ScalingLists {
    fn default() -> Self {
        let (a, b) = (DEFAULT_INTRA, DEFAULT_INTER);
        let large = [a, a, a, b, b, b];
        Self {
            lists: [[[16; 64]; 6], large, large, large],
            dc: [[16; 6]; 2],
        }
    }
}

/// `scaling_list_data()`.
fn scaling_lists(bits: &mut Reader<'_>) -> Result<ScalingLists> {
    let defaults = ScalingLists::default();
    let mut all = defaults.clone();
    for size in 0..4 {
        let step = if size == 3 { 3 } else { 1 };
        for matrix in (0..6usize).step_by(step) {
            if !bits.flag()? {
                // A copy of an earlier list, or the default one.
                let back = bits.ue::<usize>(5, "scaling_list_pred_matrix_id_delta")? * step;
                let from = matrix
                    .checked_sub(back)
                    .ok_or(Error::Invalid("scaling_list_pred_matrix_id_delta"))?;
                let source = if back == 0 { &defaults } else { &all };
                let list = source.lists[size][from];
                let dc = (size > 1).then(|| source.dc[size - 2][from]);
                all.lists[size][matrix] = list;
                if let Some(dc) = dc {
                    all.dc[size - 2][matrix] = dc;
                }
                continue;
            }
            let mut value = 8i32;
            if size > 1 {
                value += bits.se::<i32>(-7, 247, "scaling_list_dc_coef_minus8")?;
                all.dc[size - 2][matrix] = value.to_le_bytes()[0];
            }
            let count = if size == 0 { 16 } else { 64 };
            for coefficient in &mut all.lists[size][matrix][..count] {
                value = (value + bits.se::<i32>(-128, 127, "scaling_list_delta_coef")?) & 255;
                *coefficient = value.to_le_bytes()[0];
            }
        }
    }
    Ok(all)
}

/// Left, top, width and height.
type Window = (u32, u32, u32, u32);

/// A sequence parameter set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Sps {
    id: u8,
    /// The size decoded, in luma samples.
    pub(super) size: (u32, u32),
    /// The part of it that is shown.
    pub(super) window: Window,
    pub(super) log2_max_poc_lsb: u8,
    pub(super) max_dec_pic_buffering_minus1: u8,
    pub(super) log2_min_cb_minus3: u8,
    pub(super) log2_diff_max_min_cb: u8,
    pub(super) log2_min_tb_minus2: u8,
    pub(super) log2_diff_max_min_tb: u8,
    pub(super) max_transform_hierarchy_depth_inter: u8,
    pub(super) max_transform_hierarchy_depth_intra: u8,
    short_sets: Vec<ShortSet>,
    long_present: bool,
    /// The low bits of a long-term reference's number, and whether the picture uses it.
    long_sets: Vec<(u32, bool)>,
    pub(super) scaling: Option<ScalingLists>,
    /// Its flags, as `dwCodingParamToolFlags` of `DXVA_PicParams_HEVC` has them.
    pub(super) tools: u32,
}

impl Sps {
    pub(super) fn short_sets(&self) -> usize {
        self.short_sets.len()
    }

    pub(super) fn long_sets(&self) -> usize {
        self.long_sets.len()
    }

    /// The size in coding tree blocks.
    fn blocks(&self) -> (u32, u32) {
        let log2 = u32::from(self.log2_min_cb_minus3) + 3 + u32::from(self.log2_diff_max_min_cb);
        (self.size.0.div_ceil(1 << log2), self.size.1.div_ceil(1 << log2))
    }

    #[allow(clippy::similar_names)] // the specification's
    fn parse(rbsp: &[u8]) -> Result<Self> {
        let mut bits = Reader(Bits::new(rbsp));
        let bits = &mut bits;
        bits.skip(4)?; // sps_video_parameter_set_id
        let sub_layers = bits.bits(3)?;
        if sub_layers > 6 {
            return Err(Error::Invalid("sps_max_sub_layers_minus1"));
        }
        bits.skip(1)?; // sps_temporal_id_nesting_flag
        profile(bits, sub_layers)?;
        let id = bits.ue(15, "sps_seq_parameter_set_id")?;
        if bits.ue::<u32>(3, "chroma_format_idc")? != 1 {
            return Err(Error::Unsupported("a chroma format other than 4:2:0"));
        }
        let (size, window) = dimensions(bits)?;
        if bits.ue::<u32>(8, "bit_depth_luma_minus8")? != 0
            || bits.ue::<u32>(8, "bit_depth_chroma_minus8")? != 0
        {
            return Err(Error::Unsupported("more than 8 bits"));
        }
        let log2_max_poc_lsb = bits.ue::<u8>(12, "log2_max_pic_order_cnt_lsb_minus4")? + 4;
        let every_layer = bits.flag()?;
        let mut max_dec_pic_buffering_minus1 = 0;
        for _ in 0..=if every_layer { sub_layers } else { 0 } {
            // The last one, of the highest layer, is the one that counts.
            max_dec_pic_buffering_minus1 = bits.ue(15, "sps_max_dec_pic_buffering_minus1")?;
            bits.ue::<u32>(15, "sps_max_num_reorder_pics")?;
            bits.ue::<u32>(u32::MAX, "sps_max_latency_increase_plus1")?;
        }
        let log2_min_cb_minus3: u8 = bits.ue(3, "log2_min_luma_coding_block_size_minus3")?;
        let log2_diff_max_min_cb: u8 = bits.ue(3, "log2_diff_max_min_luma_coding_block_size")?;
        let log2_min_tb_minus2: u8 = bits.ue(3, "log2_min_luma_transform_block_size_minus2")?;
        let log2_diff_max_min_tb: u8 = bits.ue(3, "log2_diff_max_min_luma_transform_block_size")?;
        let log2_smallest = log2_min_cb_minus3 + 3;
        let log2_ctb = log2_smallest + log2_diff_max_min_cb;
        let log2_min_tb = log2_min_tb_minus2 + 2;
        if !(4..=6).contains(&log2_ctb)
            || log2_min_tb >= log2_smallest
            || log2_min_tb + log2_diff_max_min_tb > log2_ctb.min(5)
        {
            return Err(Error::Invalid("block sizes"));
        }
        let smallest = (1u32 << log2_smallest) - 1;
        if size.0 & smallest != 0 || size.1 & smallest != 0 {
            return Err(Error::Invalid("a picture that is not whole blocks"));
        }
        let depth = u32::from(log2_ctb - log2_min_tb);
        let max_transform_hierarchy_depth_inter = bits.ue(depth, "max_transform_hierarchy_depth_inter")?;
        let max_transform_hierarchy_depth_intra = bits.ue(depth, "max_transform_hierarchy_depth_intra")?;
        let mut scaling = None;
        if bits.flag()? {
            scaling = Some(if bits.flag()? {
                scaling_lists(bits)?
            } else {
                ScalingLists::default()
            });
        }
        let mut tools = u32::from(scaling.is_some());
        tools |= bits.flag_at(1)?; // amp_enabled_flag
        tools |= bits.flag_at(2)?; // sample_adaptive_offset_enabled_flag
        tools |= pcm(bits, log2_smallest, log2_ctb)?;
        let count: usize = bits.ue(MOST_SHORT_SETS, "num_short_term_ref_pic_sets")?;
        let mut short_sets = Vec::with_capacity(count);
        for index in 0..count {
            let (set, _) = short_set(bits, &short_sets, index, false)?;
            short_sets.push(set);
        }
        let long_present = bits.flag()?;
        tools |= u32::from(long_present) << 17;
        let mut long_sets = Vec::new();
        if long_present {
            for _ in 0..bits.ue::<u32>(MOST_LONG_SETS, "num_long_term_ref_pics_sps")? {
                long_sets.push((bits.bits(log2_max_poc_lsb.into())?, bits.flag()?));
            }
        }
        tools |= bits.flag_at(18)?; // sps_temporal_mvp_enabled_flag
        tools |= bits.flag_at(19)?; // strong_intra_smoothing_enabled_flag
        // What follows (how to show the pictures) does not change the
        // decoding, and Main profile has no extensions.
        Ok(Self {
            id,
            size,
            window,
            log2_max_poc_lsb,
            max_dec_pic_buffering_minus1,
            log2_min_cb_minus3,
            log2_diff_max_min_cb,
            log2_min_tb_minus2,
            log2_diff_max_min_tb,
            max_transform_hierarchy_depth_inter,
            max_transform_hierarchy_depth_intra,
            short_sets,
            long_present,
            long_sets,
            scaling,
            tools,
        })
    }
}

/// The size decoded and the part of it that is shown (see [`Sps`]).
fn dimensions(bits: &mut Reader<'_>) -> Result<((u32, u32), Window)> {
    let size: (u32, u32) = (bits.ue(u32::MAX, "width")?, bits.ue(u32::MAX, "height")?);
    if size.0 == 0 || size.1 == 0 {
        return Err(Error::Invalid("a picture of no size"));
    }
    if size.0 > MOST_WIDTH || size.1 > MOST_HEIGHT {
        return Err(Error::Unsupported("a picture this large"));
    }
    let mut window = (0, 0, size.0, size.1);
    if bits.flag()? {
        // In chroma samples: two luma ones each way.
        let mut edge = || Ok(2 * bits.ue::<u32>(MOST_WIDTH / 2, "conformance window")?);
        let (left, right, top, bottom) = (edge()?, edge()?, edge()?, edge()?);
        if left + right >= size.0 || top + bottom >= size.1 {
            return Err(Error::Invalid("conformance window"));
        }
        window = (left, top, size.0 - left - right, size.1 - top - bottom);
    }
    Ok((size, window))
}

/// The flags for blocks stored as they are, as `tools` of [`Sps`] has them.
/// `log2_smallest` and `log2_ctb` are the coding block sizes they must fit.
fn pcm(bits: &mut Reader<'_>, log2_smallest: u8, log2_ctb: u8) -> Result<u32> {
    if !bits.flag()? {
        return Ok(0);
    }
    let mut tools = 1 << 3; // pcm_enabled_flag
    let luma_depth = bits.bits(4)?; // pcm_sample_bit_depth_luma_minus1
    let chroma_depth = bits.bits(4)?; // pcm_sample_bit_depth_chroma_minus1
    // At most the picture's 8 bits: the card is never handed more.
    if luma_depth > 7 || chroma_depth > 7 {
        return Err(Error::Invalid("PCM bit depth"));
    }
    tools |= luma_depth << 4 | chroma_depth << 8;
    let smallest = bits.ue::<u32>(2, "log2_min_pcm_luma_coding_block_size_minus3")?;
    let more = bits.ue::<u32>(2, "log2_diff_max_min_pcm_luma_coding_block_size")?;
    // Between the smallest coding block and the tree's, both at most 32.
    let (low, high) = (smallest + 3, smallest + 3 + more);
    if low < u32::from(log2_smallest.min(5)) || high > u32::from(log2_ctb.min(5)) {
        return Err(Error::Invalid("PCM block sizes"));
    }
    tools |= smallest << 12 | more << 14;
    tools |= bits.flag_at(16)?; // pcm_loop_filter_disabled_flag
    Ok(tools)
}

/// `profile_tier_level()`: only Main will do.
fn profile(bits: &mut Reader<'_>, sub_layers: u32) -> Result<()> {
    bits.skip(3)?; // general_profile_space, general_tier_flag
    let profile = bits.bits(5)?;
    let compatible = bits.bits(32)?;
    if profile != 1 && compatible & (1 << 30) == 0 {
        return Err(Error::Unsupported("a profile other than Main"));
    }
    bits.skip(48 + 8)?; // the other constraint flags and the level
    let mut present = Vec::new();
    for _ in 0..sub_layers {
        present.push((bits.flag()?, bits.flag()?));
    }
    if sub_layers > 0 {
        bits.skip(2 * (8 - sub_layers))?;
    }
    for (profile, level) in present {
        bits.skip(if profile { 88 } else { 0 } + if level { 8 } else { 0 })?;
    }
    Ok(())
}

/// A picture parameter set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Pps {
    id: u8,
    sps: u8,
    output_flag_present: bool,
    num_extra_slice_header_bits: u32,
    pub(super) num_ref_idx_default_active_minus1: [u8; 2],
    pub(super) init_qp_minus26: i8,
    pub(super) diff_cu_qp_delta_depth: u8,
    pub(super) cb_qp_offset: i8,
    pub(super) cr_qp_offset: i8,
    pub(super) num_tile_columns_minus1: u8,
    pub(super) num_tile_rows_minus1: u8,
    /// Zero when the tiles are spaced evenly.
    pub(super) column_width_minus1: [u16; 19],
    pub(super) row_height_minus1: [u16; 21],
    pub(super) beta_offset_div2: i8,
    pub(super) tc_offset_div2: i8,
    pub(super) scaling: Option<ScalingLists>,
    pub(super) log2_parallel_merge_level_minus2: u8,
    /// Its flags, as `dwCodingParamToolFlags` of `DXVA_PicParams_HEVC` has them.
    pub(super) tools: u32,
    /// The same for `dwCodingSettingPicturePropertyFlags`.
    pub(super) settings: u32,
}

impl Pps {
    fn parse(rbsp: &[u8]) -> Result<Self> {
        let mut bits = Reader(Bits::new(rbsp));
        let bits = &mut bits;
        let id = bits.ue(63, "pps_pic_parameter_set_id")?;
        let sps = bits.ue(15, "pps_seq_parameter_set_id")?;
        let mut tools = bits.flag_at(20)?; // dependent_slice_segments_enabled_flag
        let output_flag_present = bits.flag()?;
        tools |= u32::from(output_flag_present) << 21;
        let num_extra_slice_header_bits = bits.bits(3)?;
        tools |= num_extra_slice_header_bits << 22;
        tools |= bits.flag_at(25)?; // sign_data_hiding_enabled_flag
        tools |= bits.flag_at(26)?; // cabac_init_present_flag
        let num_ref_idx_default_active_minus1 = [
            bits.ue(14, "num_ref_idx_l0_default_active_minus1")?,
            bits.ue(14, "num_ref_idx_l1_default_active_minus1")?,
        ];
        let init_qp_minus26 = bits.se(-26, 25, "init_qp_minus26")?;
        let mut settings = bits.flag_at(0)?; // constrained_intra_pred_flag
        settings |= bits.flag_at(1)?; // transform_skip_enabled_flag
        let mut diff_cu_qp_delta_depth = 0;
        if bits.flag()? {
            settings |= 1 << 2; // cu_qp_delta_enabled_flag
            diff_cu_qp_delta_depth = bits.ue(3, "diff_cu_qp_delta_depth")?;
        }
        let cb_qp_offset = bits.se(-12, 12, "pps_cb_qp_offset")?;
        let cr_qp_offset = bits.se(-12, 12, "pps_cr_qp_offset")?;
        settings |= bits.flag_at(3)?; // pps_slice_chroma_qp_offsets_present_flag
        settings |= bits.flag_at(4)?; // weighted_pred_flag
        settings |= bits.flag_at(5)?; // weighted_bipred_flag
        settings |= bits.flag_at(6)?; // transquant_bypass_enabled_flag
        let tiles = bits.flag()?;
        settings |= bits.flag_at(8)?; // entropy_coding_sync_enabled_flag
        let (mut num_tile_columns_minus1, mut num_tile_rows_minus1) = (0, 0);
        let (mut column_width_minus1, mut row_height_minus1) = ([0; 19], [0; 21]);
        if tiles {
            settings |= 1 << 7; // tiles_enabled_flag
            num_tile_columns_minus1 = bits.ue(19, "num_tile_columns_minus1")?;
            num_tile_rows_minus1 = bits.ue(21, "num_tile_rows_minus1")?;
            if bits.flag()? {
                settings |= 1 << 9; // uniform_spacing_flag
            } else {
                let columns = column_width_minus1
                    .iter_mut()
                    .take(num_tile_columns_minus1.into());
                let rows = row_height_minus1.iter_mut().take(num_tile_rows_minus1.into());
                for size in columns.chain(rows) {
                    *size = bits.ue(MOST_WIDTH / 16, "tile size")?;
                }
            }
            settings |= bits.flag_at(10)?; // loop_filter_across_tiles_enabled_flag
        }
        settings |= bits.flag_at(11)?; // pps_loop_filter_across_slices_enabled_flag
        let (mut beta_offset_div2, mut tc_offset_div2) = (0, 0);
        if bits.flag()? {
            settings |= bits.flag_at(12)?; // deblocking_filter_override_enabled_flag
            if bits.flag()? {
                settings |= 1 << 13; // pps_deblocking_filter_disabled_flag
            } else {
                beta_offset_div2 = bits.se(-6, 6, "pps_beta_offset_div2")?;
                tc_offset_div2 = bits.se(-6, 6, "pps_tc_offset_div2")?;
            }
        }
        let scaling = if bits.flag()? {
            Some(scaling_lists(bits)?)
        } else {
            None
        };
        settings |= bits.flag_at(14)?; // lists_modification_present_flag
        let log2_parallel_merge_level_minus2 = bits.ue(4, "log2_parallel_merge_level_minus2")?;
        settings |= bits.flag_at(15)?; // slice_segment_header_extension_present_flag
        if bits.flag()? && bits.bits(8)? != 0 {
            return Err(Error::Unsupported("extensions"));
        }
        Ok(Self {
            id,
            sps,
            output_flag_present,
            num_extra_slice_header_bits,
            num_ref_idx_default_active_minus1,
            init_qp_minus26,
            diff_cu_qp_delta_depth,
            cb_qp_offset,
            cr_qp_offset,
            num_tile_columns_minus1,
            num_tile_rows_minus1,
            column_width_minus1,
            row_height_minus1,
            beta_offset_div2,
            tc_offset_div2,
            scaling,
            log2_parallel_merge_level_minus2,
            tools,
            settings,
        })
    }

    /// Whether it can go with `sps`, which may come after it.
    fn check(&self, sps: &Sps) -> Result<()> {
        let (columns, rows) = sps.blocks();
        let fits = |count: u8, sizes: &[u16], blocks: u32| {
            // The last tile takes what is left, which must not be nothing.
            let used: u32 = (sizes.iter().take(count.into()))
                .map(|&size| u32::from(size) + 1)
                .sum();
            used < blocks && u32::from(count) < blocks
        };
        if !fits(self.num_tile_columns_minus1, &self.column_width_minus1, columns)
            || !fits(self.num_tile_rows_minus1, &self.row_height_minus1, rows)
        {
            return Err(Error::Invalid("tiles"));
        }
        if self.diff_cu_qp_delta_depth > sps.log2_diff_max_min_cb {
            return Err(Error::Invalid("diff_cu_qp_delta_depth"));
        }
        let log2_ctb = u32::from(sps.log2_min_cb_minus3) + 3 + u32::from(sps.log2_diff_max_min_cb);
        if u32::from(self.log2_parallel_merge_level_minus2) + 2 > log2_ctb {
            return Err(Error::Invalid("log2_parallel_merge_level_minus2"));
        }
        Ok(())
    }
}

/// How a long-term reference is named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LongPoc {
    /// Only the low bits of its number, with this mask.
    Low {
        poc: i32,
        mask: i32,
    },
    Full(i32),
}

/// The pictures one may be predicted from, or that later ones may be: every
/// other picture is let go. Each with whether this picture uses it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ReferenceSet {
    before: Vec<(i32, bool)>,
    after: Vec<(i32, bool)>,
    long: Vec<(LongPoc, bool)>,
}

/// One picture, as its headers describe it.
#[derive(Debug, Clone)]
pub(super) struct Picture<'a> {
    pub(super) sps: Arc<Sps>,
    pub(super) pps: Arc<Pps>,
    /// Its slices, each from its header byte on (no start code).
    pub(super) slices: Vec<&'a [u8]>,
    /// Every slice is intra and decoding may start here.
    pub(super) irap: bool,
    pub(super) idr: bool,
    /// Its number in the order the pictures are shown.
    pub(super) poc: i32,
    pub(super) references: ReferenceSet,
    /// The size of the short-term set in the slice header, if it has its own,
    /// and how many pictures the set it was predicted from has.
    pub(super) short_set_bits: u16,
    pub(super) short_set_from: u8,
}

/// Follows a stream's parameter sets and picture numbers.
#[derive(Debug, Clone, Default)]
pub(super) struct Parser {
    sps: Vec<Arc<Sps>>,
    pps: Vec<Arc<Pps>>,
    /// The one in use since the last key picture.
    active: Option<Arc<Sps>>,
    /// The number the next picture's is counted from (`prevTid0Pic`).
    previous_poc: i32,
}

impl Parser {
    /// Reads the headers of one picture (one access unit). After an error
    /// nothing but a key picture is accepted.
    pub(super) fn picture<'a>(&mut self, bitstream: &'a [u8]) -> Result<Picture<'a>> {
        let picture = self.read(bitstream);
        if picture.is_err() {
            self.active = None;
        }
        picture
    }

    fn read<'a>(&mut self, bitstream: &'a [u8]) -> Result<Picture<'a>> {
        let mut picture: Option<Picture<'a>> = None;
        for unit in units(bitstream) {
            let &[first, second, ref payload @ ..] = unit else {
                continue;
            };
            let kind = first >> 1 & 0x3f;
            let layer = (first & 1) << 5 | second >> 3;
            let Some(temporal) = (second & 7).checked_sub(1) else {
                return Err(Error::Invalid("nuh_temporal_id_plus1"));
            };
            if first & 0x80 != 0 || layer != 0 {
                continue;
            }
            match kind {
                SPS => {
                    let sps = Sps::parse(&unescape(payload))?;
                    self.sps.retain(|s| s.id != sps.id);
                    self.sps.push(Arc::new(sps));
                }
                PPS => {
                    let pps = Pps::parse(&unescape(payload))?;
                    self.pps.retain(|p| p.id != pps.id);
                    self.pps.push(Arc::new(pps));
                }
                0..=9 | BLA_FIRST..=CRA => {
                    let starts = payload.first().ok_or(Error::Truncated)? & 0x80 != 0;
                    match (&mut picture, starts) {
                        (None, true) => picture = Some(self.slice(kind, temporal, unit, payload)?),
                        (Some(picture), false) if picture.slices.len() < MOST_SLICES => {
                            picture.slices.push(unit);
                        }
                        (Some(_), false) => return Err(Error::Invalid("too many slices")),
                        (None, false) => return Err(Error::Invalid("a picture without its first slice")),
                        (Some(_), true) => return Err(Error::Invalid("two pictures in one")),
                    }
                }
                _ => {}
            }
        }
        picture.ok_or(Error::NoPicture)
    }

    /// The first slice header, as far as the reference pictures.
    fn slice<'a>(&mut self, kind: u8, temporal: u8, unit: &'a [u8], payload: &[u8]) -> Result<Picture<'a>> {
        let idr = (IDR_FIRST..=IDR_LAST).contains(&kind);
        let irap = idr || kind == CRA;
        if (BLA_FIRST..=BLA_LAST).contains(&kind) {
            return Err(Error::Unsupported("a spliced stream"));
        }
        let header = unescape(payload.get(..SLICE_HEADER).unwrap_or(payload));
        let mut bits = Reader(Bits::new(&header));
        let bits = &mut bits;
        bits.skip(1)?; // first_slice_segment_in_pic_flag
        if irap {
            bits.skip(1)?; // no_output_of_prior_pics_flag
        }
        let pps_id: u8 = bits.ue(63, "slice_pic_parameter_set_id")?;
        let pps = (self.pps.iter().find(|p| p.id == pps_id))
            .cloned()
            .ok_or(Error::NoKey)?;
        let sps = (self.sps.iter().find(|s| s.id == pps.sps))
            .cloned()
            .ok_or(Error::NoKey)?;
        // The sequence's parameters only change at a key picture.
        if !idr && self.active.as_ref() != Some(&sps) {
            return Err(Error::NoKey);
        }
        pps.check(&sps)?;
        bits.skip(pps.num_extra_slice_header_bits)?;
        let slice_type: u32 = bits.ue(2, "slice_type")?;
        if irap && slice_type != 2 {
            return Err(Error::Invalid("a key picture that is predicted"));
        }
        if pps.output_flag_present {
            bits.skip(1)?; // pic_output_flag
        }
        let mut picture = Picture {
            sps: sps.clone(),
            pps,
            slices: vec![unit],
            irap,
            idr,
            poc: 0,
            references: ReferenceSet::default(),
            short_set_bits: 0,
            short_set_from: 0,
        };
        if !idr {
            let lsb = low_bits(bits.bits(sps.log2_max_poc_lsb.into())?)?;
            picture.poc = full_poc(lsb, self.previous_poc, 1 << sps.log2_max_poc_lsb);
            references(bits, &sps, &mut picture)?;
        }
        // Pictures that others are not counted from: of higher layers, and
        // those that may be left out (even types to 14, and 6 to 9).
        if temporal == 0 && !(kind <= 14 && kind.is_multiple_of(2) || (6..=9).contains(&kind)) {
            self.previous_poc = picture.poc;
        }
        self.active = Some(sps);
        Ok(picture)
    }
}

fn low_bits(value: u32) -> Result<i32> {
    i32::try_from(value).map_err(|_| Error::Invalid("picture number"))
}

/// 8.3.1: the number whose low bits are `lsb` that is nearest to `previous`.
fn full_poc(lsb: i32, previous: i32, range: i32) -> i32 {
    let previous_lsb = previous & (range - 1);
    let high = previous.wrapping_sub(previous_lsb);
    let high = if lsb < previous_lsb && previous_lsb - lsb >= range / 2 {
        high.wrapping_add(range)
    } else if lsb > previous_lsb && lsb - previous_lsb > range / 2 {
        high.wrapping_sub(range)
    } else {
        high
    };
    high.wrapping_add(lsb)
}

/// The reference picture sets in a slice header.
fn references(bits: &mut Reader<'_>, sps: &Sps, picture: &mut Picture<'_>) -> Result<()> {
    let count = sps.short_sets.len();
    let own;
    let short = if bits.flag()? {
        let index = if count > 1 {
            bits.bits(usize::BITS - (count - 1).leading_zeros())?
        } else {
            0
        };
        sps.short_sets
            .get(index as usize)
            .ok_or(Error::Invalid("short_term_ref_pic_set_idx"))?
    } else {
        let start = bits.0.at;
        (own, picture.short_set_from) = short_set(bits, &sps.short_sets, count, true)?;
        picture.short_set_bits =
            u16::try_from(bits.0.at - start).map_err(|_| Error::Invalid("reference picture set"))?;
        &own
    };
    let numbered = |list: &[(i32, bool)]| {
        (list.iter())
            .map(|&(delta, used)| (picture.poc.wrapping_add(delta), used))
            .collect()
    };
    let mut set = ReferenceSet {
        before: numbered(&short.before),
        after: numbered(&short.after),
        long: Vec::new(),
    };
    if sps.long_present {
        let known = sps.long_sets.len();
        let from_sps: usize = if known > 0 {
            bits.ue(MOST_REFERENCES, "num_long_term_sps")?
        } else {
            0
        };
        let more: usize = bits.ue(MOST_REFERENCES, "num_long_term_pics")?;
        let range = 1i64 << sps.log2_max_poc_lsb;
        let mut cycles = 0i64;
        for i in 0..from_sps + more {
            let (lsb, used) = if i < from_sps {
                let index = if known > 1 {
                    bits.bits(usize::BITS - (known - 1).leading_zeros())?
                } else {
                    0
                };
                *(sps.long_sets.get(index as usize)).ok_or(Error::Invalid("lt_idx_sps"))?
            } else {
                (bits.bits(sps.log2_max_poc_lsb.into())?, bits.flag()?)
            };
            let high = bits.flag()?;
            // Each is counted from the one before; the two groups apart.
            if i == 0 || i == from_sps {
                cycles = 0;
            }
            if high {
                cycles += bits.ue::<i64>(u32::MAX, "delta_poc_msb_cycle_lt")?;
            }
            let poc = if high {
                let current = i64::from(picture.poc);
                let poc = current - (current & (range - 1)) - cycles * range + i64::from(lsb);
                LongPoc::Full(i32::try_from(poc).map_err(|_| Error::Invalid("delta_poc_msb_cycle_lt"))?)
            } else {
                LongPoc::Low {
                    poc: low_bits(lsb)?,
                    mask: (1 << sps.log2_max_poc_lsb) - 1,
                }
            };
            set.long.push((poc, used));
        }
    }
    if set.before.len() + set.after.len() + set.long.len() > MOST_REFERENCES as usize {
        return Err(Error::Invalid("too many references"));
    }
    picture.references = set;
    Ok(())
}

/// A decoded picture that is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Held {
    /// The texture it is in.
    pub(super) slot: u8,
    pub(super) poc: i32,
    pub(super) long: bool,
}

/// What a picture is decoded with: where to, and the pictures kept. `before`,
/// `after` and `long` are those it uses, as places in `held`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Plan {
    pub(super) slot: u8,
    pub(super) held: Vec<Held>,
    pub(super) before: Vec<u8>,
    pub(super) after: Vec<u8>,
    pub(super) long: Vec<u8>,
}

/// The decoded pictures that later ones may refer to.
#[derive(Debug, Default)]
pub(super) struct Decoded {
    held: Vec<Held>,
    slots: u8,
}

impl Decoded {
    /// Nothing decoded yet, and `slots` textures to decode into.
    pub(super) fn new(slots: u8) -> Self {
        Self {
            held: Vec::new(),
            slots,
        }
    }

    /// The last picture decoded.
    #[cfg(test)]
    pub(super) fn last(&self) -> Option<Held> {
        self.held.last().copied()
    }

    /// Lets go of the pictures not in `set` and finds a texture for the next
    /// one. An error when one it uses is missing, or when more than one could
    /// be meant (after losses): never a wrong picture.
    pub(super) fn plan(&mut self, set: &ReferenceSet) -> Result<Plan> {
        let mut plan = Plan::default();
        let mut missing = false;
        let old = std::mem::take(&mut self.held);
        let mut find = |wanted: &dyn Fn(&Held) -> bool, long: bool, used: bool| -> Result<Option<u8>> {
            let mut matches = old.iter().filter(|held| wanted(held));
            let (Some(&found), None) = (matches.next(), matches.next()) else {
                missing |= used;
                return Ok(None);
            };
            if self.held.iter().any(|held| held.slot == found.slot) {
                return Err(Error::Invalid("one reference twice"));
            }
            let place = u8::try_from(self.held.len()).map_err(|_| Error::Invalid("too many references"))?;
            self.held.push(Held { long, ..found });
            Ok(used.then_some(place))
        };
        for &(poc, used) in &set.long {
            let wanted = |held: &Held| match poc {
                LongPoc::Low { poc, mask } => held.poc & mask == poc,
                LongPoc::Full(poc) => held.poc == poc,
            };
            plan.long.extend(find(&wanted, true, used)?);
        }
        for (list, places) in [(&set.before, &mut plan.before), (&set.after, &mut plan.after)] {
            for &(poc, used) in list {
                // A long-term reference never becomes a short-term one again.
                places.extend(find(&|held| !held.long && held.poc == poc, false, used)?);
            }
        }
        if missing {
            return Err(Error::MissingReference);
        }
        if self.held.len() > MOST_HELD
            || [&plan.before, &plan.after, &plan.long]
                .iter()
                .any(|l| l.len() > MOST_USED)
        {
            return Err(Error::Invalid("too many references"));
        }
        plan.slot = (0..self.slots)
            .find(|slot| self.held.iter().all(|held| held.slot != *slot))
            .ok_or(Error::Invalid("more references than announced"))?;
        plan.held.clone_from(&self.held);
        Ok(plan)
    }

    /// The picture was decoded into `slot`.
    pub(super) fn keep(&mut self, slot: u8, poc: i32) {
        self.held.push(Held {
            slot,
            poc,
            long: false,
        });
    }
}

/// The streams the tests decode.
#[cfg(test)]
pub(crate) mod samples {
    use super::units;

    pub(crate) struct Sample {
        pub(crate) name: &'static str,
        pub(crate) stream: &'static [u8],
        /// `framemd5` of the decoded NV12 pictures, by `FFmpeg`.
        pub(crate) md5: &'static str,
    }

    macro_rules! sample {
        ($name:literal) => {
            Sample {
                name: $name,
                stream: include_bytes!(concat!("../../../tests/data/hevc/", $name, ".h265")),
                md5: include_str!(concat!("../../../tests/data/hevc/", $name, ".md5")),
            }
        };
    }

    /// AMD's and NVIDIA's encoders, 24 pictures each.
    pub(crate) const CARDS: [Sample; 2] = [sample!("amf"), sample!("nvenc")];
    /// x265, 8 pictures each: three slices a picture, weighted prediction and
    /// the default scaling lists; and scaling lists of its own.
    pub(crate) const OTHERS: [Sample; 2] = [sample!("slices"), sample!("lists")];

    impl Sample {
        /// The stream, picture by picture.
        pub(crate) fn pictures(&self) -> Vec<Vec<u8>> {
            let mut pictures: Vec<Vec<u8>> = Vec::new();
            let mut sliced = true;
            for unit in units(self.stream) {
                let slice = unit[0] >> 1 < 32;
                if sliced && (!slice || unit[2] & 0x80 != 0) {
                    pictures.push(Vec::new());
                    sliced = false;
                }
                sliced |= slice;
                if let Some(picture) = pictures.last_mut() {
                    picture.extend([0, 0, 0, 1]);
                    picture.extend(unit);
                }
            }
            pictures
        }

        /// The checksum of each picture.
        pub(crate) fn checksums(&self) -> Vec<&'static str> {
            (self.md5.lines())
                .filter(|line| !line.starts_with('#'))
                .filter_map(|line| line.rsplit(", ").next())
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::samples::{CARDS, OTHERS};
    use super::*;

    #[test]
    fn the_card_encoders_streams_are_read() -> Result<()> {
        for sample in CARDS {
            let pictures = sample.pictures();
            assert_eq!(pictures.len(), 24, "{}", sample.name);
            assert_eq!(sample.checksums().len(), 24, "{}", sample.name);
            let mut parser = Parser::default();
            let mut decoded = Decoded::new(8);
            for (i, bitstream) in (0..).zip(&pictures) {
                let picture = parser.picture(bitstream)?;
                assert_eq!(picture.sps.window, (0, 0, 322, 182), "{}", sample.name);
                assert_eq!((picture.idr, picture.irap), (i == 0, i == 0));
                assert_eq!(picture.poc, i, "{}", sample.name);
                assert_eq!(picture.slices.len(), 1);
                let plan = decoded.plan(&picture.references)?;
                let used: Vec<i32> = (plan.before.iter())
                    .map(|&at| plan.held[usize::from(at)].poc)
                    .collect();
                assert_eq!(used.is_empty(), i == 0, "{} {i}", sample.name);
                assert!(i == 0 || used.contains(&(i - 1)), "{} {i}: {used:?}", sample.name);
                decoded.keep(plan.slot, picture.poc);
            }
        }
        Ok(())
    }

    #[test]
    fn slices_and_scaling_lists_are_read() -> Result<()> {
        let [slices, lists] = OTHERS;
        let mut parser = Parser::default();
        for bitstream in slices.pictures() {
            let picture = parser.picture(&bitstream)?;
            assert_eq!(picture.slices.len(), 3);
            assert_eq!(picture.sps.scaling, Some(ScalingLists::default()));
        }
        let first = &lists.pictures()[0];
        let sps = Parser::default().picture(first)?.sps;
        let scaling = sps.scaling.as_ref().ok_or(Error::NoPicture)?;
        assert_ne!(*scaling, ScalingLists::default());
        Ok(())
    }

    /// Whatever arrives, the answer is a picture or an error.
    #[test]
    fn damaged_streams_do_no_harm() {
        let begun = Instant::now();
        let mut seed = 0x2545_f491_u32;
        let mut random = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize % below
        };
        let read = |parser: &mut Parser, bitstream: &[u8]| {
            if let Ok(picture) = parser.picture(bitstream) {
                let _ = Decoded::new(8).plan(&picture.references);
            }
        };
        for sample in CARDS {
            let pictures = &sample.pictures()[..3];
            // What the parser knew before each picture.
            let mut parser = Parser::default();
            let mut before = Vec::new();
            for picture in pictures {
                before.push(parser.clone());
                assert!(parser.picture(picture).is_ok());
            }
            for (parser, picture) in before.iter().zip(pictures) {
                for length in 0..picture.len() {
                    read(&mut parser.clone(), &picture[..length]);
                }
            }
            for i in 0..20_000 {
                let which = random(pictures.len());
                let mut picture = pictures[which].clone();
                // Every other one in the headers, where it matters most.
                let length = if i % 2 == 0 {
                    picture.len().min(160)
                } else {
                    picture.len()
                };
                picture[random(length)] = random(256).to_le_bytes()[0];
                let mut parser = before[which].clone();
                read(&mut parser, &picture);
                if let Some(next) = pictures.get(which + 1) {
                    read(&mut parser, next);
                }
            }
        }
        let took = begun.elapsed();
        assert!(took < Duration::from_secs(10), "{took:?}");
    }

    #[test]
    fn a_stream_starts_and_starts_again_at_a_key_picture() -> Result<()> {
        let pictures = CARDS[0].pictures();
        let mut parser = Parser::default();
        assert_eq!(parser.picture(&pictures[1]).err(), Some(Error::NoKey));
        parser.picture(&pictures[0])?;
        parser.picture(&pictures[1])?;
        assert_eq!(parser.picture(&[]).err(), Some(Error::NoPicture));
        assert_eq!(parser.picture(&pictures[2]).err(), Some(Error::NoKey));
        parser.picture(&pictures[0])?;
        parser.picture(&pictures[1])?;
        Ok(())
    }

    #[test]
    fn picture_numbers_go_on_past_their_low_bits() {
        let mut previous = 0;
        for poc in 1..100 {
            previous = full_poc(poc % 16, previous, 16);
            assert_eq!(previous, poc);
        }
        assert_eq!(full_poc(15, 16, 16), 15);
    }

    /// 7.4.8, by hand: {-1, -3, +2} seen from a picture one later is
    /// {-2, -4, +1}, and the other set's own picture is -1.
    #[test]
    fn a_reference_set_is_predicted_from_another() -> Result<()> {
        let from = ShortSet {
            before: vec![(-1, true), (-3, true)],
            after: vec![(2, true)],
        };
        // inter 1, delta_idx_minus1 0 ("1"), sign 1, abs minus1 0 ("1"), then
        // for each: used; not used but kept ("01"); used; used.
        let mut bits = Reader(Bits::new(&[0b1111_1011, 0b1000_0000]));
        let (set, count) = short_set(&mut bits, &[from], 1, true)?;
        assert_eq!(set.before, [(-1, true), (-2, true), (-4, false)]);
        assert_eq!(set.after, [(1, true)]);
        assert_eq!((count, bits.0.at), (3, 9));
        Ok(())
    }

    fn short(pocs: &[i32]) -> ReferenceSet {
        ReferenceSet {
            before: pocs.iter().map(|&poc| (poc, true)).collect(),
            ..ReferenceSet::default()
        }
    }

    fn low(poc: i32) -> LongPoc {
        LongPoc::Low {
            poc: poc & 255,
            mask: 255,
        }
    }

    #[test]
    fn a_long_term_reference_outlives_hundreds_of_pictures() -> Result<()> {
        let mut decoded = Decoded::new(4);
        let plan = decoded.plan(&ReferenceSet::default())?;
        let first = plan.slot;
        decoded.keep(plan.slot, 0);
        for poc in 1..=300 {
            // Named by its low bits, or in full once another has the same.
            let name = if poc < 200 { low(0) } else { LongPoc::Full(0) };
            let set = ReferenceSet {
                before: if poc == 1 { vec![] } else { vec![(poc - 1, true)] },
                long: vec![(name, poc == 1)],
                ..ReferenceSet::default()
            };
            let plan = decoded.plan(&set)?;
            assert_ne!(plan.slot, first, "picture {poc}");
            decoded.keep(plan.slot, poc);
        }
        // Pictures 301 to 340 were lost: only the long-term one is needed.
        let set = ReferenceSet {
            before: vec![(340, false)],
            long: vec![(LongPoc::Full(0), true)],
            ..ReferenceSet::default()
        };
        let plan = decoded.plan(&set)?;
        let long = Held {
            slot: first,
            poc: 0,
            long: true,
        };
        assert_eq!((plan.held, plan.long), (vec![long], vec![0]));
        Ok(())
    }

    #[test]
    fn a_missing_reference_is_an_error_until_a_key_picture() -> Result<()> {
        let mut decoded = Decoded::new(4);
        let plan = decoded.plan(&ReferenceSet::default())?;
        decoded.keep(plan.slot, 0);
        assert_eq!(decoded.plan(&short(&[1])), Err(Error::MissingReference));
        assert_eq!(decoded.plan(&short(&[2])), Err(Error::MissingReference));
        let plan = decoded.plan(&ReferenceSet::default())?;
        decoded.keep(plan.slot, 0);
        assert_eq!(decoded.plan(&short(&[0]))?.before, [0]);
        Ok(())
    }

    #[test]
    fn a_reference_that_could_be_two_pictures_is_an_error() -> Result<()> {
        let mut decoded = Decoded::new(4);
        for poc in [0, 256] {
            let plan = decoded.plan(&short(if poc == 0 { &[] } else { &[0] }))?;
            decoded.keep(plan.slot, poc);
        }
        let set = ReferenceSet {
            long: vec![(low(0), true)],
            ..ReferenceSet::default()
        };
        assert_eq!(decoded.plan(&set), Err(Error::MissingReference));
        Ok(())
    }

    #[test]
    fn a_key_picture_frees_every_texture() -> Result<()> {
        let mut decoded = Decoded::new(3);
        for poc in 0..3 {
            let kept: Vec<i32> = (0..poc).collect();
            let plan = decoded.plan(&short(&kept))?;
            decoded.keep(plan.slot, poc);
        }
        assert_eq!(
            decoded.plan(&short(&[0, 1, 2])),
            Err(Error::Invalid("more references than announced"))
        );
        let plan = decoded.plan(&ReferenceSet::default())?;
        assert_eq!(plan, Plan::default());
        Ok(())
    }
}
