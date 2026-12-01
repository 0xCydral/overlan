//! IMA ADPCM for the shared screen's sound: 4 bits per sample, a quarter of
//! plain 16-bit audio, plenty for console sound and simple enough to need
//! no library.
//!
//! A block is self-contained: per channel the starting predictor (`i16`)
//! and step index (`u8`), then one byte per stereo sample (left in the low
//! nibble, right in the high one).

const INDEX_TABLE: [i8; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

const STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88,
    97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658,
    724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024, 3327, 3660,
    4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818,
    18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

/// Bytes before the samples: two channels of predictor and index.
const HEADER: usize = 6;

/// One channel's running state.
#[derive(Debug, Clone, Copy, Default)]
struct Channel {
    predictor: i32,
    index: usize,
}

impl Channel {
    fn encode(&mut self, sample: i16) -> u8 {
        let step = STEP_TABLE[self.index];
        let mut diff = i32::from(sample) - self.predictor;
        let mut code = 0u8;
        if diff < 0 {
            code = 8;
            diff = -diff;
        }
        let mut delta = step >> 3;
        if diff >= step {
            code |= 4;
            diff -= step;
            delta += step;
        }
        if diff >= step >> 1 {
            code |= 2;
            diff -= step >> 1;
            delta += step >> 1;
        }
        if diff >= step >> 2 {
            code |= 1;
            delta += step >> 2;
        }
        self.apply(code, delta);
        code
    }

    fn decode(&mut self, code: u8) -> i16 {
        let step = STEP_TABLE[self.index];
        let mut delta = step >> 3;
        if code & 4 != 0 {
            delta += step;
        }
        if code & 2 != 0 {
            delta += step >> 1;
        }
        if code & 1 != 0 {
            delta += step >> 2;
        }
        self.apply(code, delta);
        #[allow(clippy::cast_possible_truncation)] // clamped to the i16 range
        let sample = self.predictor as i16;
        sample
    }

    fn apply(&mut self, code: u8, delta: i32) {
        self.predictor = if code & 8 == 0 {
            self.predictor + delta
        } else {
            self.predictor - delta
        }
        .clamp(i32::from(i16::MIN), i32::from(i16::MAX));
        let index =
            isize::try_from(self.index).unwrap_or(0) + isize::from(INDEX_TABLE[usize::from(code & 15)]);
        self.index = usize::try_from(index.clamp(0, 88)).unwrap_or(0);
    }

    fn write_header(&self, out: &mut Vec<u8>) {
        #[allow(clippy::cast_possible_truncation)] // the predictor stays in the i16 range
        out.extend_from_slice(&(self.predictor as i16).to_le_bytes());
        out.push(u8::try_from(self.index).unwrap_or(0));
    }

    fn read_header(bytes: &[u8]) -> Option<Self> {
        let predictor = i32::from(i16::from_le_bytes([*bytes.first()?, *bytes.get(1)?]));
        let index = usize::from(*bytes.get(2)?);
        (index <= 88).then_some(Self { predictor, index })
    }
}

/// Encodes stereo sound block by block, carrying the state over.
#[derive(Debug, Default)]
pub(crate) struct Encoder {
    channels: [Channel; 2],
}

impl Encoder {
    /// Encodes interleaved stereo samples into one block.
    pub(crate) fn encode(&mut self, samples: &[i16]) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER + samples.len() / 2);
        self.channels[0].write_header(&mut out);
        self.channels[1].write_header(&mut out);
        for &[l, r] in samples.as_chunks::<2>().0 {
            let left = self.channels[0].encode(l);
            let right = self.channels[1].encode(r);
            out.push(left | (right << 4));
        }
        out
    }
}

/// Decodes one block into interleaved stereo samples.
pub(crate) fn decode(block: &[u8], out: &mut Vec<i16>) -> bool {
    let (Some(left), Some(right)) = (
        Channel::read_header(block),
        block.get(3..).and_then(Channel::read_header),
    ) else {
        return false;
    };
    let mut channels = [left, right];
    for &byte in block.get(HEADER..).unwrap_or_default() {
        out.push(channels[0].decode(byte & 15));
        out.push(channels[1].decode(byte >> 4));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_survives_with_small_error() {
        #[allow(clippy::cast_possible_truncation)]
        let samples: Vec<i16> = (0..2000)
            .flat_map(|i| {
                let v = (f64::from(i) * 0.05).sin() * 12000.0;
                [v as i16, (-v) as i16]
            })
            .collect();
        let mut encoder = Encoder::default();
        let mut decoded = Vec::new();
        for chunk in samples.chunks(534 * 2) {
            let block = encoder.encode(chunk);
            assert_eq!(block.len(), HEADER + chunk.len() / 2);
            assert!(decode(&block, &mut decoded));
        }
        assert_eq!(decoded.len(), samples.len());
        let worst = samples
            .iter()
            .zip(&decoded)
            .skip(200)
            .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
            .max()
            .unwrap_or_default();
        assert!(worst < 1500, "worst error {worst}");
    }

    #[test]
    fn broken_blocks_are_refused() {
        let mut out = Vec::new();
        assert!(!decode(&[1, 2], &mut out));
        assert!(!decode(&[0, 0, 200, 0, 0, 0], &mut out));
        assert_eq!(out, Vec::<i16>::new());
    }
}
