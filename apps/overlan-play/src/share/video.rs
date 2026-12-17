//! H.264 for the shared screen: the bitrates the host encodes at (see
//! [`super::encoder`]) and the viewers' decoder (`OpenH264`, BSD), which
//! takes the Constrained Baseline streams of any of the host's encoders.

use anyhow::{Context, Result};
use openh264::decoder::Decoder;
use openh264::formats::YUVSource;

use crate::libretro::host::Frame;

/// Bits per second for a picture size: enough for sharp pixel art while
/// staying light on the network (and on the relay, if it is used).
pub(crate) fn bitrate(width: u32, height: u32) -> u32 {
    match width.saturating_mul(height) {
        0..=70_000 => 1_200_000,
        70_001..=330_000 => 2_500_000,
        330_001..=1_000_000 => 4_500_000,
        _ => 8_000_000,
    }
}

/// [`bitrate`] scaled.
pub(crate) fn bits_per_second(size: (u32, u32), scale: f64) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few Mbit/s
    let bps = (f64::from(bitrate(size.0, size.1)) * scale).round() as u32;
    bps
}

/// Decodes the shared pictures.
pub(crate) struct VideoDecoder {
    decoder: Decoder,
    rgb: Vec<u8>,
}

impl std::fmt::Debug for VideoDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoDecoder").finish_non_exhaustive()
    }
}

impl VideoDecoder {
    pub(crate) fn new() -> Result<Self> {
        Ok(Self {
            decoder: Decoder::new().context("cannot start the video decoder")?,
            rgb: Vec::new(),
        })
    }

    /// Decodes one frame's bitstream into `frame` (`0x00RRGGBB`); `false`
    /// when there is no picture (yet).
    pub(crate) fn decode(&mut self, bitstream: &[u8], frame: &mut Frame) -> Result<bool> {
        let Some(yuv) = self
            .decoder
            .decode(bitstream)
            .context("cannot decode the picture")?
        else {
            return Ok(false);
        };
        let (width, height) = yuv.dimensions();
        self.rgb.resize(width * height * 3, 0);
        yuv.write_rgb8(&mut self.rgb);
        frame.width = u32::try_from(width).unwrap_or_default();
        frame.height = u32::try_from(height).unwrap_or_default();
        frame.pixels.clear();
        frame.pixels.extend(
            self.rgb
                .as_chunks::<3>()
                .0
                .iter()
                .map(|&[r, g, b]| (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)),
        );
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bigger_pictures_get_more_bits() {
        assert!(bitrate(256, 224) < bitrate(640, 480));
        assert!(bitrate(640, 480) < bitrate(1280, 720));
        assert!(bitrate(1280, 720) < bitrate(1920, 1080));
    }
}
