//! The CPU encoder (`OpenH264`, BSD): works on every PC. Low-latency
//! settings: no frame skipping, no B-frames (baseline), key frames on
//! request.

use super::KEY_EVERY_FRAMES;
use super::yuv::I420;
use anyhow::{Context, Result};
use openh264::OpenH264API;
use openh264::encoder::{
    BitRate, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, RateControlMode, UsageType,
};

/// `OpenH264` at one picture size.
pub(super) struct Cpu {
    encoder: Encoder,
    size: (u32, u32),
    yuv: I420,
}

impl std::fmt::Debug for Cpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cpu")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl Cpu {
    /// An encoder for `size` (even) pictures at `bps` bits per second.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) fn new(size: (u32, u32), bps: u32) -> Result<Self> {
        Self::at(size, bps, 60.0)
    }

    /// An encoder for `size` (even) pictures at `bps` bits per second that
    /// gets `fps` pictures a second (its rate control spreads the bits over
    /// them).
    pub(super) fn at(size: (u32, u32), bps: u32, fps: f32) -> Result<Self> {
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(bps))
            .max_frame_rate(FrameRate::from_hz(fps))
            .usage_type(UsageType::CameraVideoRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .skip_frames(false)
            .long_term_reference(true)
            .scene_change_detect(false)
            .intra_frame_period(IntraFramePeriod::from_num_frames(KEY_EVERY_FRAMES));
        let encoder = Encoder::with_api_config(OpenH264API::from_source(), config)
            .context("cannot start the video encoder")?;
        Ok(Self {
            encoder,
            size,
            yuv: I420::new(size.0 as usize, size.1 as usize),
        })
    }

    /// Changes the bitrate to `bps` in place; `most` is the highest bitrate
    /// it may ever be asked for.
    #[allow(unsafe_code)] // the crate has no safe way to change the bitrate
    pub(super) fn set_bitrate(&mut self, bps: u32, most: u32) -> bool {
        // OpenH264 refuses a bitrate above the layer's maximum, which starts
        // as the first bitrate: raise it to the highest quality's first, or
        // a better connection could never get a sharper picture back.
        let mut most = openh264_sys2::SBitrateInfo {
            iLayer: openh264_sys2::SPATIAL_LAYER_0,
            iBitrate: i32::try_from(most).unwrap_or(i32::MAX),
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
        if result != 0 {
            tracing::warn!(result, bps, "cannot change the video bitrate in place");
        }
        result == 0
    }

    /// Tells the encoder that every viewer decoded the frame it marked as a
    /// long-term reference (`frame_num` in IDR period `idr`): from now on it
    /// can be referred to to recover from a loss.
    pub(super) fn ltr_confirmed(&mut self, idr: u32, frame_num: i32) {
        self.ltr_feedback(openh264_sys2::LTR_MARKING_SUCCESS, idr, frame_num);
    }

    /// The marked frame did not arrive everywhere: forget it and mark another.
    pub(super) fn ltr_failed(&mut self, idr: u32, frame_num: i32) {
        self.ltr_feedback(openh264_sys2::LTR_MARKING_FAILED, idr, frame_num);
    }

    #[allow(unsafe_code)] // the crate has no safe way to send feedback
    fn ltr_feedback(&mut self, kind: openh264_sys2::KEY_FRAME_REQUEST_TYPE, idr: u32, frame_num: i32) {
        let mut feedback = openh264_sys2::SLTRMarkingFeedback {
            uiFeedbackType: u32::try_from(kind).unwrap_or(0),
            uiIDRPicId: idr,
            iLTRFrameNum: frame_num,
            iLayerId: 0,
        };
        // SAFETY: the option takes a pointer to an `SLTRMarkingFeedback` that
        // lives through the call.
        let _ = unsafe {
            self.encoder.raw_api().set_option(
                openh264_sys2::ENCODER_LTR_MARKING_FEEDBACK,
                (&raw mut feedback).cast(),
            )
        };
    }

    /// The next picture refers to the confirmed long-term reference
    /// (`frame_num` in IDR period `idr`) instead of the picture before it.
    #[allow(unsafe_code)] // as above
    pub(super) fn recover_from(&mut self, idr: u32, frame_num: i32) {
        let mut request = openh264_sys2::SLTRRecoverRequest {
            uiFeedbackType: u32::try_from(openh264_sys2::LTR_RECOVERY_REQUEST).unwrap_or(0),
            uiIDRPicId: idr,
            iLastCorrectFrameNum: frame_num,
            iCurrentFrameNum: -1,
            iLayerId: 0,
        };
        // SAFETY: the option takes a pointer to an `SLTRRecoverRequest` that
        // lives through the call.
        let _ = unsafe {
            self.encoder.raw_api().set_option(
                openh264_sys2::ENCODER_LTR_RECOVERY_REQUEST,
                (&raw mut request).cast(),
            )
        };
    }

    /// Encodes `pixels` (`0x00RRGGBB`, exactly the encoder's size); returns
    /// the bitstream and whether it is a key frame.
    pub(super) fn encode(&mut self, pixels: &[u32], key: bool) -> Result<(Vec<u8>, bool)> {
        self.yuv.read(pixels);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::libretro::host::Frame;
    use crate::share::video::VideoDecoder;

    fn scene(width: u32, height: u32, i: u32) -> Vec<u32> {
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
        pixels
    }

    fn psnr(a: &[u32], b: &[u32]) -> f64 {
        let (mut error, mut n) = (0.0, 0.0);
        for (&a, &b) in a.iter().zip(b) {
            for shift in [0, 8, 16] {
                let d = f64::from((a >> shift) & 255) - f64::from((b >> shift) & 255);
                error += d * d;
                n += 1.0;
            }
        }
        10.0 * (255.0 * 255.0 / (error / n).max(1e-9)).log10()
    }

    /// A lost picture is repaired by a small picture that refers to the
    /// confirmed long-term reference, not by a key picture, and the
    /// decoder (which never saw the lost one) shows a clean picture again.
    #[test]
    fn a_lost_picture_is_repaired_without_a_key_picture() -> Result<()> {
        let size = (640u32, 480u32);
        let mut encoder = Cpu::at(size, 2_500_000, 60.0)?;
        let mut decoder = VideoDecoder::new()?;
        let mut shown = Frame::default();
        let mut reference = (0u32, 0i32);
        let mut recovered = false;
        let mut clean = 0.0;
        for i in 0..200u32 {
            let source = scene(size.0, size.1, i);
            if i == 103 {
                encoder.recover_from(reference.0, reference.1);
            }
            let (stream, key) = encoder.encode(&source, i == 0)?;
            if (100..103).contains(&i) {
                continue; // lost on the way
            }
            if i == 103 {
                assert!(!key, "the repair must not be a key picture");
            }
            if let Ok(true) = decoder.decode(&stream, &mut shown) {
                let marking = decoder.marking();
                if let Some(marked) = marking.marked {
                    encoder.ltr_confirmed(marking.idr, marked);
                    reference = (marking.idr, marked);
                }
                if i == 99 {
                    clean = psnr(&source, &shown.pixels);
                }
                if i >= 103 && psnr(&source, &shown.pixels) > clean - 3.0 {
                    recovered = true;
                }
            }
        }
        assert!(recovered, "the picture never became clean again");
        Ok(())
    }
}
