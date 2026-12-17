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
    if !kinds(&stream).any(|kind| kind == FILLER) {
        return stream;
    }
    let mut kept = Vec::with_capacity(stream.len());
    for unit in units(&stream).filter(|unit| unit[0] & 0x1f != FILLER) {
        kept.extend_from_slice(&[0, 0, 0, 1]);
        kept.extend_from_slice(unit);
    }
    kept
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
