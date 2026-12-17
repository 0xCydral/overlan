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
    pub(super) fn new(size: (u32, u32), bps: u32) -> Result<Self> {
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(bps))
            .max_frame_rate(FrameRate::from_hz(60.0))
            .usage_type(UsageType::CameraVideoRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .skip_frames(false)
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
