//! Just enough of the HEVC byte stream (Annex B, as H.264's: see
//! [`super::h264`]) to check what a hardware encoder produces.

use super::h264;

/// Unit types.
const IDR_W_RADL: u8 = 19;
const IDR_N_LP: u8 = 20;
pub(super) const SPS: u8 = 33;
const FILLER: u8 = 38;

/// Main profile: 8 bit, 4:2:0.
pub(super) const MAIN: u8 = 1;

fn kind(unit: &[u8]) -> u8 {
    unit.first().map_or(0, |first| (first >> 1) & 0x3f)
}

/// The type of each unit of `stream`.
pub(super) fn kinds(stream: &[u8]) -> impl Iterator<Item = u8> {
    h264::units(stream).map(kind)
}

/// Whether `stream` holds a key picture (an IDR slice).
pub(super) fn is_key(stream: &[u8]) -> bool {
    kinds(stream).any(|kind| kind == IDR_W_RADL || kind == IDR_N_LP)
}

/// `stream` without filler units (see [`h264::without_filler`]).
pub(super) fn without_filler(stream: Vec<u8>) -> Vec<u8> {
    h264::without(stream, |unit| kind(unit) == FILLER)
}

/// The profile of the first sequence parameter set in `stream`: after the
/// unit's two header bytes and one of identifiers, the low five bits.
pub(super) fn profile(stream: &[u8]) -> Option<u8> {
    h264::units(stream)
        .find(|unit| kind(unit) == SPS)
        .and_then(|sps| sps.get(3))
        .map(|byte| byte & 0x1f)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AMF: &[u8] = include_bytes!("../../../tests/data/hevc/amf.h265");
    const NVENC: &[u8] = include_bytes!("../../../tests/data/hevc/nvenc.h265");

    #[test]
    fn real_streams_are_main_with_one_key_picture() {
        for stream in [AMF, NVENC] {
            assert_eq!(profile(stream), Some(MAIN));
            assert!(is_key(stream));
            // 24 pictures of one slice each: one key picture, 23 predicted.
            let slices: Vec<u8> = kinds(stream).filter(|kind| *kind < 32).collect();
            assert_eq!(slices.len(), 24);
            assert!(is_key(&[0, 0, 1, slices[0] << 1, 1]));
            assert!(slices[1..].iter().all(|kind| *kind == 1));
        }
    }

    #[test]
    fn a_predicted_picture_is_no_key_and_has_no_profile() {
        let stream = [0, 0, 0, 1, 0x02, 0x01, 0xd0];
        assert!(!is_key(&stream));
        assert_eq!(profile(&stream), None);
        // A sequence set cut short says nothing.
        assert_eq!(profile(&[0, 0, 1, 0x42, 0x01]), None);
    }

    #[test]
    fn filler_is_dropped() {
        let stream = vec![0, 0, 0, 1, 0x02, 0x01, 0xd0, 0, 0, 0, 1, 0x4c, 0x01, 0xff, 0x80];
        assert_eq!(without_filler(stream), [0, 0, 0, 1, 0x02, 0x01, 0xd0]);
    }
}
