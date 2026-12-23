//! What a picture's bitstream says about long-term references.
//!
//! `OpenH264` tells which picture a decoded one marked as a long-term
//! reference ([`Marking`]); a hardware decoder does not, so the numbers are
//! read from the picture's own headers: the sequence and picture parameter
//! sets, and the slice header with its reference picture marking. This is
//! a small reader of exactly that, and it answers the way `OpenH264` does.

use crate::share::video::Marking;

const SLICE: u8 = 1;
const IDR: u8 = 5;
const SPS: u8 = 7;
const PPS: u8 = 8;

/// The parts of a sequence parameter set the slice header depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sps {
    log2_max_frame_num: u32,
    poc_type: u32,
    log2_max_poc_lsb: u32,
    delta_pic_order_always_zero: bool,
    frame_mbs_only: bool,
}

/// The parts of a picture parameter set the slice header depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pps {
    id: u32,
    sps: u32,
    bottom_field_poc_present: bool,
    weighted_pred: bool,
    redundant_pic_cnt_present: bool,
}

/// Follows a stream's parameter sets and reads what each picture marks.
#[derive(Debug, Default)]
pub(crate) struct Parser {
    sps: Vec<(u32, Sps)>,
    pps: Vec<Pps>,
    /// The `idr_pic_id` of the last key picture.
    idr: u32,
}

impl Parser {
    /// What the picture in `bitstream` (one access unit, with its parameter
    /// sets if it brings them) says about long-term references. `None`
    /// when it cannot be read: an unusual stream, which `marking` then
    /// leaves unmarked.
    pub(crate) fn marking(&mut self, bitstream: &[u8]) -> Option<Marking> {
        let mut result = None;
        for unit in units(bitstream) {
            let Some(&header) = unit.first() else {
                continue;
            };
            let kind = header & 0x1f;
            match kind {
                SPS => {
                    if let Some(sps) = parse_sps(&unescape(&unit[1..])) {
                        self.sps.retain(|(id, _)| *id != sps.0);
                        self.sps.push(sps);
                    }
                }
                PPS => {
                    if let Some(pps) = parse_pps(&unescape(&unit[1..])) {
                        self.pps.retain(|p| p.id != pps.id);
                        self.pps.push(pps);
                    }
                }
                SLICE | IDR if result.is_none() => {
                    result = self.slice(kind == IDR, header >> 5 & 3, &unescape(&unit[1..]));
                }
                _ => {}
            }
        }
        result
    }

    fn slice(&mut self, idr: bool, ref_idc: u8, rbsp: &[u8]) -> Option<Marking> {
        let mut bits = Bits::new(rbsp);
        bits.ue()?; // first_mb_in_slice
        let slice_type = bits.ue()? % 5;
        let pps_id = bits.ue()?;
        let pps = *self.pps.iter().find(|p| p.id == pps_id)?;
        let sps = self.sps.iter().find(|(id, _)| *id == pps.sps)?.1;
        let frame_num = bits.bits(sps.log2_max_frame_num)?;
        let mut field = false;
        if !sps.frame_mbs_only {
            field = bits.bit()?;
            if field {
                bits.bit()?; // bottom_field_flag
            }
        }
        let mut idr_pic_id = self.idr;
        if idr {
            idr_pic_id = bits.ue()?;
        }
        if sps.poc_type == 0 {
            bits.bits(sps.log2_max_poc_lsb)?;
            if pps.bottom_field_poc_present && !field {
                bits.se()?;
            }
        } else if sps.poc_type == 1 && !sps.delta_pic_order_always_zero {
            bits.se()?;
            if pps.bottom_field_poc_present && !field {
                bits.se()?;
            }
        }
        if pps.redundant_pic_cnt_present {
            bits.ue()?;
        }
        // P (0) and SP (3) slices; B slices (1) do not occur in these streams.
        let predicted = matches!(slice_type, 0 | 3);
        if slice_type == 1 {
            return None;
        }
        if predicted && bits.bit()? {
            bits.ue()?; // num_ref_idx_l0_active_minus1
        }
        if slice_type != 2 && slice_type != 4 && bits.bit()? {
            // ref_pic_list_modification
            loop {
                match bits.ue()? {
                    0..=2 => {
                        bits.ue()?;
                    }
                    3 => break,
                    _ => return None,
                }
            }
        }
        if predicted && pps.weighted_pred {
            return None; // a weight table: not something the encoders write
        }
        let mut marked = None;
        if ref_idc != 0 {
            if idr {
                bits.bit()?; // no_output_of_prior_pics_flag
                bits.bit()?; // long_term_reference_flag
            } else if bits.bit()? {
                // adaptive_ref_pic_marking_mode_flag
                let max_frame_num = 1u32.checked_shl(sps.log2_max_frame_num)?;
                loop {
                    match bits.ue()? {
                        0 => break,
                        1 | 2 | 4 => {
                            bits.ue()?;
                        }
                        3 => {
                            // A short-term picture becomes a long-term one.
                            let back = bits.ue()?.checked_add(1)?;
                            bits.ue()?;
                            marked = Some(frame_num.wrapping_sub(back) & (max_frame_num - 1));
                        }
                        5 => {}
                        6 => {
                            // This picture becomes a long-term one.
                            bits.ue()?;
                            marked = Some(frame_num);
                        }
                        _ => return None,
                    }
                }
            }
        }
        if idr {
            self.idr = idr_pic_id;
        }
        Some(Marking {
            idr: self.idr,
            frame_num: i32::try_from(frame_num).ok()?,
            marked: marked.and_then(|n| i32::try_from(n).ok()),
        })
    }
}

fn parse_sps(rbsp: &[u8]) -> Option<(u32, Sps)> {
    let mut bits = Bits::new(rbsp);
    let profile = bits.bits(8)?;
    bits.bits(16)?; // constraint flags and level
    let id = bits.ue()?;
    // The high profiles carry more before the part read here; these streams
    // are Constrained Baseline.
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        return None;
    }
    let log2_max_frame_num = bits.ue()?.checked_add(4)?;
    let poc_type = bits.ue()?;
    let mut log2_max_poc_lsb = 0;
    let mut delta_pic_order_always_zero = false;
    match poc_type {
        0 => log2_max_poc_lsb = bits.ue()?.checked_add(4)?,
        1 => {
            delta_pic_order_always_zero = bits.bit()?;
            bits.se()?;
            bits.se()?;
            for _ in 0..bits.ue()? {
                bits.se()?;
            }
        }
        _ => {}
    }
    bits.ue()?; // max_num_ref_frames
    bits.bit()?; // gaps_in_frame_num_value_allowed_flag
    bits.ue()?; // width
    bits.ue()?; // height
    let frame_mbs_only = bits.bit()?;
    if log2_max_frame_num > 16 || log2_max_poc_lsb > 16 {
        return None;
    }
    Some((
        id,
        Sps {
            log2_max_frame_num,
            poc_type,
            log2_max_poc_lsb,
            delta_pic_order_always_zero,
            frame_mbs_only,
        },
    ))
}

fn parse_pps(rbsp: &[u8]) -> Option<Pps> {
    let mut bits = Bits::new(rbsp);
    let id = bits.ue()?;
    let sps = bits.ue()?;
    bits.bit()?; // entropy_coding_mode_flag
    let bottom_field_poc_present = bits.bit()?;
    if bits.ue()? != 0 {
        return None; // slice groups
    }
    bits.ue()?; // num_ref_idx_l0_default_active_minus1
    bits.ue()?; // num_ref_idx_l1_default_active_minus1
    let weighted_pred = bits.bit()?;
    bits.bits(2)?; // weighted_bipred_idc
    bits.se()?; // pic_init_qp
    bits.se()?; // pic_init_qs
    bits.se()?; // chroma_qp_index_offset
    bits.bit()?; // deblocking_filter_control_present_flag
    bits.bit()?; // constrained_intra_pred_flag
    let redundant_pic_cnt_present = bits.bit()?;
    Some(Pps {
        id,
        sps,
        bottom_field_poc_present,
        weighted_pred,
        redundant_pic_cnt_present,
    })
}

/// The units of an Annex B byte stream, each from its header byte on.
pub(super) fn units(stream: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = stream;
    std::iter::from_fn(move || {
        let start = start_code(rest)?;
        let unit = &rest[start..];
        let end = start_code(unit).map_or(unit.len(), |next| next - 3);
        rest = &unit[end..];
        // A four-byte start code leaves a zero at the end of the unit before.
        Some(unit[..end].strip_suffix(&[0]).unwrap_or(&unit[..end]))
    })
}

fn start_code(stream: &[u8]) -> Option<usize> {
    stream.windows(3).position(|w| w == [0, 0, 1]).map(|at| at + 3)
}

/// `unit` without the emulation prevention bytes.
pub(super) fn unescape(unit: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(unit.len());
    let mut zeros = 0;
    for &byte in unit {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    out
}

pub(super) struct Bits<'a> {
    data: &'a [u8],
    /// Bits read so far.
    pub(super) at: usize,
}

impl<'a> Bits<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    pub(super) fn bit(&mut self) -> Option<bool> {
        let byte = *self.data.get(self.at / 8)?;
        let bit = (byte >> (7 - self.at % 8)) & 1;
        self.at += 1;
        Some(bit == 1)
    }

    pub(super) fn bits(&mut self, count: u32) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..count {
            value = (value << 1) | u32::from(self.bit()?);
        }
        Some(value)
    }

    pub(super) fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while !self.bit()? {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let rest = self.bits(zeros)?;
        u32::try_from((1u64 << zeros) - 1 + u64::from(rest)).ok()
    }

    pub(super) fn se(&mut self) -> Option<i32> {
        let n = self.ue()?;
        let magnitude = i32::try_from(n.div_ceil(2)).ok()?;
        Some(if n % 2 == 1 { magnitude } else { -magnitude })
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Context;

    use super::*;
    use crate::libretro::host::Frame;

    #[test]
    fn exp_golomb_numbers_are_read() {
        // 1 | 010 | 011 | 00100 | 00101 = 0, 1, 2, 3, 4
        let mut bits = Bits::new(&[0b1010_0110, 0b0100_0010, 0b1000_0000]);
        let read: Vec<u32> = (0..5).filter_map(|_| bits.ue()).collect();
        assert_eq!(read, [0, 1, 2, 3, 4]);
        // se: 1 -> 0, 010 -> +1, 011 -> -1
        let mut bits = Bits::new(&[0b1010_0110]);
        assert_eq!((bits.se(), bits.se(), bits.se()), (Some(0), Some(1), Some(-1)));
    }

    #[test]
    fn units_are_split_and_unescaped() {
        let stream = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 9];
        let found: Vec<&[u8]> = units(&stream).collect();
        assert_eq!(found, [&[0x67, 1, 2][..], &[0x68, 9][..]]);
        assert_eq!(unescape(&[1, 0, 0, 3, 1]), [1, 0, 0, 1]);
    }

    #[test]
    fn a_picture_without_parameter_sets_is_unknown() {
        let mut parser = Parser::default();
        assert_eq!(parser.marking(&[0, 0, 0, 1, 0x41, 0x9a, 0x02]), None);
    }

    /// A busy picture, as in a game.
    fn scene(width: u32, height: u32, i: u32) -> Frame {
        let mut pixels: Vec<u32> = (0..width * height)
            .map(|p| {
                let (x, y) = ((p % width + i * 2) % width, p / width);
                (if (x / 6 + y / 6) % 2 == 0 {
                    0x00c0_8040
                } else {
                    0x0020_5090
                }) ^ ((x * 255 / width) << 8)
            })
            .collect();
        let mut seed = 0x2545_f491_u32 ^ i;
        for _ in 0..(width * height / 3000) {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let (bx, by) = (seed % (width / 16), (seed >> 8) % (height / 16));
            for y in 0..16 {
                let row = ((by * 16 + y) * width + bx * 16) as usize;
                pixels[row..row + 16].fill(seed & 0x00ff_ffff);
            }
        }
        Frame {
            width,
            height,
            pixels,
        }
    }

    /// The marks read from the bitstream are those `OpenH264` reports, for
    /// key pictures, ordinary ones, marking ones and a repair that refers to
    /// a long-term reference after pictures were lost.
    #[test]
    fn marks_read_from_the_stream_are_openh264s() -> anyhow::Result<()> {
        use crate::share::encoder::{Request, Role, VideoEncoder};
        use crate::share::video::VideoDecoder;

        let first = scene(320, 240, 0);
        let mut encoder =
            VideoEncoder::for_stream(None, &first, 1.0, Role::Cpu, false)?.context("an encoder")?;
        let mut decoder = VideoDecoder::new()?;
        let mut parser = Parser::default();
        let mut shown = Frame::default();
        let (mut marks, mut repairs) = (0, 0);
        for i in 0..260u32 {
            let request = match i {
                0 | 200 => Request::Key,
                140 => Request::Recover,
                _ => Request::Next,
            };
            let picture = encoder.encode_with(&scene(320, 240, i), request, i)?;
            if (137..140).contains(&i) {
                continue; // lost on the way
            }
            let read = parser.marking(&picture.bitstream);
            if decoder.decode(&picture.bitstream, &mut shown)? {
                let expected = decoder.marking();
                assert_eq!(read, Some(expected), "picture {i}");
                if let Some(num) = expected.marked {
                    marks += 1;
                    encoder.ltr_confirmed(i, expected.idr, num);
                }
                repairs += usize::from(picture.recovery);
            }
        }
        assert!(marks >= 4, "{marks} marks");
        assert_eq!(repairs, 1, "the repair came as a repair");
        Ok(())
    }
}
