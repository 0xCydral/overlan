//! H.264 for the shared screen (`OpenH264`, BSD): the host encodes each
//! picture, viewers decode it. Low-latency settings: no frame skipping, no
//! B-frames (baseline), key frames on request.

use anyhow::{Context, Result};
use openh264::OpenH264API;
use openh264::decoder::Decoder;
use openh264::encoder::{
    BitRate, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, RateControlMode, UsageType,
};
use openh264::formats::{ArgbSliceU32, YUVBuffer, YUVSource};

use crate::libretro::host::Frame;

/// A periodic key frame even without requests, so a lost one heals.
const KEY_EVERY_FRAMES: u32 = 300;

/// Bits per second for a picture size: enough for sharp pixel art while
/// staying light on the network (and on the relay, if it is used).
pub(crate) fn bitrate(width: u32, height: u32) -> u32 {
    match width * height {
        0..=70_000 => 1_200_000,
        70_001..=330_000 => 2_500_000,
        _ => 4_500_000,
    }
}

/// [`bitrate`] scaled.
fn bits_per_second(size: (u32, u32), scale: f64) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few Mbit/s
    let bps = (f64::from(bitrate(size.0, size.1)) * scale).round() as u32;
    bps
}

/// Encodes the host's pictures.
pub(crate) struct VideoEncoder {
    encoder: Encoder,
    size: (u32, u32),
    /// The scale of [`bitrate`] in use.
    scale: f64,
    yuv: YUVBuffer,
    cropped: Vec<u32>,
}

impl std::fmt::Debug for VideoEncoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoEncoder")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl VideoEncoder {
    fn new(width: u32, height: u32, scale: f64) -> Result<Self> {
        let bps = bits_per_second((width, height), scale);
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(bps))
            .max_frame_rate(FrameRate::from_hz(60.0))
            .usage_type(UsageType::CameraVideoRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .skip_frames(false)
            .intra_frame_period(IntraFramePeriod::from_num_frames(KEY_EVERY_FRAMES));
        let encoder = Encoder::with_api_config(OpenH264API::from_source(), config)
            .context("cannot start the video encoder")?;
        tracing::debug!(width, height, bps, "video encoder ready");
        Ok(Self {
            encoder,
            size: (width, height),
            scale,
            yuv: YUVBuffer::new(width as usize, height as usize),
            cropped: Vec::new(),
        })
    }

    /// An encoder for `frame`'s size (even width and height: H.264's colour
    /// planes are half size) at `scale` times the usual bitrate.
    pub(crate) fn for_frame(current: Option<Self>, frame: &Frame, scale: f64) -> Result<Option<Self>> {
        let size = (frame.width & !1, frame.height & !1);
        if size.0 == 0 || size.1 == 0 {
            return Ok(None);
        }
        match current {
            Some(encoder) if encoder.size == size && (encoder.scale - scale).abs() < 0.01 => {
                Ok(Some(encoder))
            }
            Some(mut encoder) if encoder.size == size => {
                if encoder.set_scale(scale) {
                    Ok(Some(encoder))
                } else {
                    // Once, rather than trying again on every picture.
                    Self::new(size.0, size.1, scale).map(Some)
                }
            }
            _ => Self::new(size.0, size.1, scale).map(Some),
        }
    }

    /// Changes the bitrate to `scale` times the usual one, keeping the
    /// encoder: a new encoder would start with a (large) key frame.
    #[allow(unsafe_code)] // the crate has no safe way to change the bitrate
    fn set_scale(&mut self, scale: f64) -> bool {
        let bps = bits_per_second(self.size, scale);
        // OpenH264 refuses a bitrate above the layer's maximum, which starts
        // as the first bitrate: raise it to the highest quality's first, or
        // a better connection could never get a sharper picture back.
        let mut most = openh264_sys2::SBitrateInfo {
            iLayer: openh264_sys2::SPATIAL_LAYER_0,
            iBitrate: i32::try_from(bits_per_second(self.size, super::quality::MAX_SCALE))
                .unwrap_or(i32::MAX),
        };
        // SAFETY: as below.
        let _ = unsafe {
            self.encoder
                .raw_api()
                .set_option(openh264_sys2::ENCODER_OPTION_MAX_BITRATE, (&raw mut most).cast())
        };
        let mut info = openh264_sys2::SBitrateInfo {
            iLayer: openh264_sys2::SPATIAL_LAYER_ALL,
            iBitrate: i32::try_from(bps).unwrap_or(i32::MAX),
        };
        // SAFETY: the option takes a pointer to an `SBitrateInfo` that
        // lives through the call.
        let result = unsafe {
            self.encoder
                .raw_api()
                .set_option(openh264_sys2::ENCODER_OPTION_BITRATE, (&raw mut info).cast())
        };
        if result == 0 {
            tracing::debug!(bps, "video bitrate changed");
            self.scale = scale;
            true
        } else {
            tracing::warn!(result, bps, "cannot change the video bitrate in place");
            false
        }
    }

    /// Encodes `frame`; returns the bitstream and whether it is a key frame.
    pub(crate) fn encode(&mut self, frame: &Frame, key: bool) -> Result<(Vec<u8>, bool)> {
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let source = frame.width as usize;
        let pixels: &[u32] = if source == width && frame.pixels.len() >= width * height {
            &frame.pixels[..width * height]
        } else {
            self.cropped.clear();
            for row in frame.pixels.chunks(source).take(height) {
                self.cropped.extend_from_slice(row.get(..width).unwrap_or(row));
            }
            &self.cropped
        };
        if pixels.len() != width * height {
            anyhow::bail!("the picture is smaller than it says");
        }
        self.yuv.read_rgb(ArgbSliceU32::new(pixels, (width, height)));
        if key {
            self.encoder.force_intra_frame();
        }
        let stream = self
            .encoder
            .encode(&self.yuv)
            .context("cannot encode the picture")?;
        let is_key = matches!(stream.frame_type(), FrameType::IDR | FrameType::I);
        Ok((stream.to_vec(), is_key))
    }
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

    /// Encoding speed on a busy 720p picture that changes every frame:
    /// `cargo test --release -p overlan-play encode_speed -- --ignored --nocapture`.
    #[test]
    fn the_bitrate_changes_in_place_both_ways() -> Result<()> {
        for (width, height) in [(256, 224), (1280, 702)] {
            let frame = picture(width, height, 40);
            let mut encoder = VideoEncoder::for_frame(None, &frame, 1.0)?.context("no encoder")?;
            encoder.encode(&frame, true)?;
            for scale in [0.5, 1.0, 1.5, 1.8, 0.4] {
                assert!(encoder.set_scale(scale), "{width}x{height} at {scale}");
                assert!(
                    (encoder.scale - scale).abs() < 0.01,
                    "{width}x{height} at {scale}"
                );
                encoder.encode(&frame, false)?;
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "a measurement, not a check"]
    #[allow(clippy::print_stdout)] // the measurement is the output
    fn encode_speed() -> Result<()> {
        let (width, height) = (1280u32, 720u32);
        let mut seed = 0x2545_f491_u32;
        let mut frame = picture(width, height, 0);
        let mut encoder = VideoEncoder::for_frame(None, &frame, 1.0)?.context("no encoder")?;
        let frames = 120;
        let started = std::time::Instant::now();
        for n in 0..frames {
            // Scroll the picture and scatter fresh 16x16 blocks, like a race.
            frame.pixels.rotate_left(width as usize * 4 + 3);
            for _ in 0..400 {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let (bx, by) = (seed % (width / 16), (seed >> 8) % (height / 16));
                for y in 0..16 {
                    let row = ((by * 16 + y) * width + bx * 16) as usize;
                    frame.pixels[row..row + 16].fill(seed & 0x00ff_ffff);
                }
            }
            encoder.encode(&frame, n == 0)?;
        }
        let per_frame = started.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
        println!("encode 1280x720: {per_frame:.1} ms per frame");
        Ok(())
    }

    fn picture(width: u32, height: u32, shade: u32) -> Frame {
        let pixels = (0..width * height)
            .map(|i| {
                let (x, y) = (i % width, i / width);
                ((x * 255 / width) << 16) | ((y * 255 / height) << 8) | shade
            })
            .collect();
        Frame {
            width,
            height,
            pixels,
        }
    }

    #[test]
    fn a_picture_survives_encoding() -> Result<()> {
        let source = picture(256, 224, 80);
        let mut encoder = VideoEncoder::for_frame(None, &source, 1.0)?.context("no encoder")?;
        let mut decoder = VideoDecoder::new()?;
        let mut shown = Frame::default();
        let (bitstream, key) = encoder.encode(&source, true)?;
        assert!(key);
        assert!(decoder.decode(&bitstream, &mut shown)?);
        assert_eq!((shown.width, shown.height), (256, 224));
        // Lossy, but close: compare the green channel in the middle.
        let at = 112 * 256 + 128;
        let (a, b) = ((source.pixels[at] >> 8) & 255, (shown.pixels[at] >> 8) & 255);
        assert!(a.abs_diff(b) < 24, "{a} vs {b}");
        // The next picture is a small change, not a key frame.
        let (next, key) = encoder.encode(&picture(256, 224, 90), false)?;
        assert!(!key);
        assert!(decoder.decode(&next, &mut shown)?);
        Ok(())
    }

    #[test]
    fn odd_sizes_are_cropped_to_even() -> Result<()> {
        let source = picture(161, 145, 0);
        let mut encoder = VideoEncoder::for_frame(None, &source, 0.5)?.context("no encoder")?;
        let (bitstream, _) = encoder.encode(&source, true)?;
        let mut shown = Frame::default();
        assert!(VideoDecoder::new()?.decode(&bitstream, &mut shown)?);
        assert_eq!((shown.width, shown.height), (160, 144));
        Ok(())
    }

    #[test]
    fn a_lower_quality_sends_fewer_bytes() -> Result<()> {
        let sizes: Vec<usize> = [0.4, 1.8]
            .into_iter()
            .map(|scale| -> Result<usize> {
                let mut encoder =
                    VideoEncoder::for_frame(None, &picture(320, 240, 0), scale)?.context("no encoder")?;
                let mut total = 0;
                for i in 0..60u32 {
                    let mut frame = picture(320, 240, i * 4 % 256);
                    // Busy content, as in a game.
                    for (j, p) in (0u32..).zip(frame.pixels.iter_mut()) {
                        *p ^= j.wrapping_mul(2_654_435_761).wrapping_add(i * 7919) & 0x003F_3F3F;
                    }
                    total += encoder.encode(&frame, i == 0)?.0.len();
                }
                Ok(total)
            })
            .collect::<Result<_>>()?;
        assert!(sizes[0] * 2 < sizes[1], "{sizes:?}");
        Ok(())
    }

    #[test]
    fn bigger_pictures_get_more_bits() {
        assert!(bitrate(256, 224) < bitrate(640, 480));
        assert!(bitrate(640, 480) < bitrate(1280, 720));
    }
}
