//! Just enough of the H.264 byte stream (Annex B) to check what a hardware
//! encoder produces: which units a picture holds and its profile.

/// Unit types.
pub(super) const IDR: u8 = 5;
pub(super) const SPS: u8 = 7;
const FILLER: u8 = 12;

/// Baseline profile (Constrained Baseline is Baseline with a flag): the
/// only one the viewers' `OpenH264` decoder is sure to take.
pub(super) const BASELINE: u8 = 66;

/// The units of `stream`, each from its header byte on.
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
    .filter(|unit| !unit.is_empty())
}

/// Where the unit after the first start code (`00 00 01`) begins.
fn start_code(stream: &[u8]) -> Option<usize> {
    stream.windows(3).position(|w| w == [0, 0, 1]).map(|at| at + 3)
}

/// The type of each unit of `stream`.
pub(super) fn kinds(stream: &[u8]) -> impl Iterator<Item = u8> {
    units(stream).map(|unit| unit[0] & 0x1f)
}

/// Whether `stream` holds a key picture (an IDR slice).
pub(super) fn is_key(stream: &[u8]) -> bool {
    kinds(stream).any(|kind| kind == IDR)
}

/// `stream` without filler units: padding some encoders add to keep a
/// constant bitrate, which would only take up the network (decoders skip
/// it anyway).
pub(super) fn without_filler(stream: Vec<u8>) -> Vec<u8> {
    without(stream, |unit| unit[0] & 0x1f == FILLER)
}

/// `stream` without the units `unwanted` picks.
pub(super) fn without(stream: Vec<u8>, unwanted: impl Fn(&[u8]) -> bool) -> Vec<u8> {
    if !units(&stream).any(&unwanted) {
        return stream;
    }
    let mut kept = Vec::with_capacity(stream.len());
    for unit in units(&stream).filter(|unit| !unwanted(unit)) {
        kept.extend_from_slice(&[0, 0, 0, 1]);
        kept.extend_from_slice(unit);
    }
    kept
}

/// Reads an Exp-Golomb number from `data` at bit `at`, moving `at` past it.
fn exp_golomb(data: &[u8], at: &mut usize) -> Option<u32> {
    let bit = |at: usize| -> Option<u32> { data.get(at / 8).map(|b| u32::from((b >> (7 - at % 8)) & 1)) };
    let mut zeros = 0;
    while bit(*at)? == 0 {
        zeros += 1;
        *at += 1;
        if zeros > 31 {
            return None;
        }
    }
    *at += 1;
    let mut value = 1u32;
    for _ in 0..zeros {
        value = (value << 1) | bit(*at)?;
        *at += 1;
    }
    Some(value - 1)
}

/// `stream` with `gaps_in_frame_num_value_allowed_flag` set in every
/// Baseline sequence parameter set: a picture that refers to a long-term
/// reference leaves out the pictures between, and a viewer that never got
/// those must not take the jump in `frame_num` for an error.
pub(super) fn allow_frame_num_gaps(stream: Vec<u8>) -> Vec<u8> {
    if !kinds(&stream).any(|kind| kind == SPS) {
        return stream;
    }
    let mut patched = Vec::with_capacity(stream.len() + 4);
    for unit in units(&stream) {
        patched.extend_from_slice(&[0, 0, 0, 1]);
        if unit[0] & 0x1f == SPS && unit.get(1) == Some(&BASELINE) {
            let mut rbsp = Vec::with_capacity(unit.len());
            let mut zeros = 0;
            for &byte in unit {
                if zeros >= 2 && byte == 3 {
                    zeros = 0;
                    continue;
                }
                zeros = if byte == 0 { zeros + 1 } else { 0 };
                rbsp.push(byte);
            }
            // After the header byte, profile, constraints and level.
            let mut at = 4 * 8;
            let found = (|| {
                exp_golomb(&rbsp, &mut at)?; // seq_parameter_set_id
                exp_golomb(&rbsp, &mut at)?; // log2_max_frame_num_minus4
                let poc_type = exp_golomb(&rbsp, &mut at)?;
                match poc_type {
                    0 => {
                        exp_golomb(&rbsp, &mut at)?; // log2_max_pic_order_cnt_lsb_minus4
                    }
                    1 => return None,
                    _ => {}
                }
                exp_golomb(&rbsp, &mut at)?; // max_num_ref_frames
                Some(at)
            })();
            if let Some(at) = found.filter(|&at| at / 8 < rbsp.len()) {
                rbsp[at / 8] |= 0x80 >> (at % 8);
            }
            let mut zeros = 0;
            for byte in rbsp {
                if zeros >= 2 && byte <= 3 {
                    patched.push(3);
                    zeros = 0;
                }
                zeros = if byte == 0 { zeros + 1 } else { 0 };
                patched.push(byte);
            }
        } else {
            patched.extend_from_slice(unit);
        }
    }
    patched
}
/// The profile of the first sequence parameter set in `stream`.
pub(super) fn profile(stream: &[u8]) -> Option<u8> {
    units(stream)
        .find(|unit| unit[0] & 0x1f == SPS)
        .and_then(|sps| sps.get(1).copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_number_gaps_are_allowed_in_a_baseline_sequence_set() {
        // sps id 0, 4 bits of frame_num, poc type 2, one reference, gaps: 0
        let sps = [0, 0, 0, 1, 0x67, 66, 0xc0, 0x1e, 0xda, 0x00, 0x80];
        let mut stream = sps.to_vec();
        stream.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xce]);
        let patched = allow_frame_num_gaps(stream);
        assert_eq!(
            &patched[..11],
            &[0, 0, 0, 1, 0x67, 66, 0xc0, 0x1e, 0xda, 0x80, 0x80]
        );
        assert_eq!(&patched[11..], &[0, 0, 0, 1, 0x68, 0xce]);
        // Nothing to patch in a picture, nor in another profile.
        let picture = vec![0, 0, 0, 1, 0x41, 1, 2, 3];
        assert_eq!(allow_frame_num_gaps(picture.clone()), picture);
        let high = vec![0, 0, 0, 1, 0x67, 100, 0, 30, 0xda, 0, 0x80];
        assert_eq!(allow_frame_num_gaps(high.clone()), high);
    }

    #[test]
    fn units_are_found_after_three_and_four_byte_start_codes() {
        let stream = [
            0, 0, 0, 1, 0x67, 66, 0xc0, 0x1e, // SPS, Constrained Baseline
            0, 0, 1, 0x68, 0xce, // PPS
            0, 0, 0, 1, 0x65, 0x88, 0x84, // IDR slice
        ];
        let found_kinds: Vec<u8> = kinds(&stream).collect();
        assert_eq!(found_kinds, [SPS, 8, IDR]); // 8: picture parameters
        assert_eq!(profile(&stream), Some(BASELINE));
        assert!(is_key(&stream));
        let found: Vec<&[u8]> = units(&stream).collect();
        assert_eq!(found[1], [0x68, 0xce]);
        assert!(!is_key(&[0, 0, 1, 0x41, 0x9a]));
        assert_eq!(units(&[1, 2, 3]).count(), 0);
    }

    #[test]
    fn filler_is_dropped() {
        let stream = vec![
            0, 0, 0, 1, 0x41, 0x9a, 0x02, 0, 0, 0, 1, 0x0c, 0xff, 0xff, 0xff, 0x80,
        ];
        assert_eq!(without_filler(stream), [0, 0, 0, 1, 0x41, 0x9a, 0x02]);
        let plain = vec![0, 0, 1, 0x41, 0x9a];
        assert_eq!(without_filler(plain.clone()), plain);
    }
}
