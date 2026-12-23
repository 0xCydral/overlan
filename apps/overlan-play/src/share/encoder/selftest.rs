//! The checks a native encoder passes before it is used: two test pictures
//! that decode ([`shows_pictures`]), and one before it may say it keeps
//! long-term references ([`ltr_repairs`]). An HEVC encoder is checked with the
//! viewers' HEVC decoder on this PC's own card, so where that card decodes no
//! HEVC none is sent either.
//!
//! As for the references: their use is the part of the vendors' runtimes that differs
//! most from one driver to the next, and a repair that does not repair
//! leaves a viewer with a broken picture until the next key picture, so an
//! encoder is believed only after a repair is seen to work: a short stream
//! with two marked pictures, a loss, a reference to each marked picture in
//! turn, and what the viewers decode with ([`Viewer`]) showing a picture as
//! clean as the one before the loss.

#![cfg_attr(not(windows), allow(dead_code))] // only the tests use it off Windows

use anyhow::{Context, Result, bail};

use super::native::HardwareEncoder;
use super::slots::Step;
use super::{Codec, h264, hevc};
use crate::libretro::host::Frame;
#[cfg(windows)]
use crate::share::decoder::d3d11_hevc::HevcDecoder;
use crate::share::video::VideoDecoder;

/// Pictures sent in all.
const PICTURES: u32 = 44;
/// The pictures that are marked, and in which slot.
const MARKS: [(u32, u32); 2] = [(8, 0), (14, 1)];
/// The pictures lost (not decoded), before each repair; the repair picture
/// follows them and refers to the slot.
const LOSSES: [(std::ops::Range<u32>, u32); 2] = [(20..24, 0), (32..36, 1)];
/// The same for HEVC, where a mark is lost too: the repair must not list it (see
/// [`Step::Refer`]), and its slot is marked again before it is needed.
const HEVC_MARKS: [(u32, u32); 3] = [(8, 0), (14, 1), (26, 1)];
const HEVC_LOSSES: [(std::ops::Range<u32>, u32); 2] = [(12..16, 0), (32..36, 1)];
/// How far a repaired picture may fall short of the one before the loss
/// (PSNR, dB).
const SLACK: f64 = 4.0;

/// What a viewer decodes a stream with.
pub(super) enum Viewer {
    H264(Box<VideoDecoder>),
    #[cfg(windows)]
    Hevc(Box<HevcDecoder>),
}

impl Viewer {
    pub(super) fn new(codec: Codec) -> Result<Self> {
        match codec {
            Codec::H264 => Ok(Self::H264(Box::new(VideoDecoder::new()?))),
            #[cfg(windows)]
            Codec::Hevc => Ok(Self::Hevc(Box::new(
                HevcDecoder::new().context("this PC's graphics card cannot decode HEVC to check it")?,
            ))),
            #[cfg(not(windows))]
            Codec::Hevc => bail!("HEVC is decoded on Windows only"),
        }
    }

    /// Decodes a picture into `shown`; whether there is one to show.
    pub(super) fn show(&mut self, stream: &[u8], shown: &mut Frame) -> Result<bool> {
        match self {
            Self::H264(decoder) => decoder.decode(stream, shown),
            #[cfg(windows)]
            Self::Hevc(decoder) => {
                let surface = decoder.decode(stream)?;
                decoder.read(&surface, shown)?;
                Ok(true)
            }
        }
    }
}

/// Encodes two test pictures and checks the stream: one picture out for each
/// in, in the profile every viewer of the codec takes, and decoded.
pub(super) fn shows_pictures(encoder: &mut dyn HardwareEncoder) -> Result<()> {
    let (width, height) = encoder.size();
    let codec = encoder.kind().codec();
    let mut decoder = Viewer::new(codec)?;
    let mut shown = Frame::default();
    for (n, shade) in [0x0040_6080_u32, 0x0048_6878].into_iter().enumerate() {
        let pixels = vec![shade; (width * height) as usize];
        let (stream, key) = encoder.encode_with(&pixels, n == 0, Step::Nothing)?;
        if n == 0 {
            if !key {
                bail!("the first picture is no key picture");
            }
            let (profile, name, wanted) = match codec {
                Codec::H264 => (h264::profile(&stream), "Baseline", h264::BASELINE),
                Codec::Hevc => (hevc::profile(&stream), "Main", hevc::MAIN),
            };
            if profile != Some(wanted) {
                bail!("the stream is not {name} (profile {profile:?})");
            }
        }
        let any = decoder
            .show(&stream, &mut shown)
            .with_context(|| format!("test picture {n}"))?;
        if !any || (shown.width, shown.height) != (width, height) {
            bail!("the viewers' decoder cannot show test picture {n}");
        }
    }
    Ok(())
}

/// Some moving, textured content.
fn scene(width: u32, height: u32, i: u32) -> Vec<u32> {
    (0..width * height)
        .map(|p| {
            let (x, y) = ((p % width + i * 2) % width, p / width);
            (if (x / 6 + y / 6) % 2 == 0 {
                0x00c0_8040
            } else {
                0x0020_5090
            }) ^ ((x * 255 / width) << 8)
                ^ ((y * i) & 7)
        })
        .collect()
}

pub(super) fn psnr(a: &[u32], b: &[u32]) -> f64 {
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

/// Whether `encoder`'s long-term references repair a loss. An error is an
/// encoder that failed on the way (a failed test, like any other). The
/// encoder is left mid-stream: the caller asks it for a key picture next.
pub(super) fn ltr_repairs(encoder: &mut dyn HardwareEncoder) -> Result<bool> {
    let (width, height) = encoder.size();
    let codec = encoder.kind().codec();
    let (marks, losses) = match codec {
        Codec::H264 => (&MARKS[..], &LOSSES),
        Codec::Hevc => (&HEVC_MARKS[..], &HEVC_LOSSES),
    };
    let mut decoder = Viewer::new(codec)?;
    let mut shown = Frame::default();
    let mut before = 0.0;
    for i in 0..PICTURES {
        let step = if let Some(&(_, slot)) = marks.iter().find(|(at, _)| *at == i) {
            Step::Mark(slot)
        } else if let Some((_, slot)) = losses.iter().find(|(lost, _)| lost.end == i) {
            Step::Refer(*slot)
        } else {
            Step::Nothing
        };
        let source = scene(width, height, i);
        let (stream, _) = encoder.encode_with(&source, i == 0, step)?;
        if losses.iter().any(|(lost, _)| lost.contains(&i)) {
            continue;
        }
        // A picture the decoder will not show, outside a loss: it refers to
        // a lost one.
        if !decoder.show(&stream, &mut shown).unwrap_or(false) {
            return Ok(false);
        }
        let quality = psnr(&source, &shown.pixels);
        if losses.iter().any(|(lost, _)| lost.start == i + 1) {
            before = quality;
        }
        // The repair picture and the few after it must be clean again.
        if losses
            .iter()
            .any(|(lost, _)| (lost.end..lost.end + 4).contains(&i))
            && quality < before - SLACK
        {
            tracing::debug!(
                encoder = encoder.name(),
                picture = i,
                quality,
                before,
                "a long-term reference does not repair a loss"
            );
            return Ok(false);
        }
    }
    Ok(true)
}

/// [`ltr_repairs`], with the verdict logged: an encoder that errors or
/// fails the check goes on without long-term references.
pub(super) fn repairs_or_say(encoder: &mut dyn HardwareEncoder) -> bool {
    match ltr_repairs(encoder) {
        Ok(true) => true,
        Ok(false) => {
            tracing::warn!(
                encoder = encoder.name(),
                "long-term references do not repair a loss: key pictures instead"
            );
            false
        }
        Err(error) => {
            tracing::warn!(
                encoder = encoder.name(),
                "long-term reference check failed: {error:#}"
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::backend::Kind;
    use super::super::cpu::Cpu;
    use super::*;

    /// An encoder that takes every request about references and ignores it.
    struct Deaf {
        cpu: Cpu,
        /// Only key pictures, which need no reference.
        all_keys: bool,
    }

    impl HardwareEncoder for Deaf {
        fn kind(&self) -> Kind {
            Kind::MediaFoundation
        }
        fn name(&self) -> &'static str {
            "deaf"
        }
        fn size(&self) -> (u32, u32) {
            (320, 240)
        }
        fn has_ltr(&self) -> bool {
            true
        }
        fn set_bitrate(&mut self, _: u32) -> bool {
            true
        }
        fn encode_with(&mut self, pixels: &[u32], key: bool, _: Step) -> Result<(Vec<u8>, bool)> {
            self.cpu.encode(pixels, key || self.all_keys)
        }
    }

    #[test]
    fn an_encoder_that_ignores_its_references_fails_the_check() -> Result<()> {
        for all_keys in [false, true] {
            let cpu = Cpu::new((320, 240), 2_500_000)?;
            // A verdict, not an error: the encoder did encode.
            assert_eq!(ltr_repairs(&mut Deaf { cpu, all_keys })?, all_keys);
        }
        Ok(())
    }

    #[test]
    fn the_scene_moves_and_psnr_sees_it() {
        let a = scene(64, 48, 0);
        let b = scene(64, 48, 5);
        assert_eq!(a.len(), 64 * 48);
        assert!(psnr(&a, &a) > 90.0);
        assert!(psnr(&a, &b) < 30.0);
    }

    #[test]
    fn the_plan_marks_before_it_loses_and_repairs_after() {
        for (lost, slot) in &LOSSES {
            let mark = MARKS.iter().find(|(_, s)| s == slot).map_or(u32::MAX, |m| m.0);
            assert!(mark < lost.start, "slot {slot} is marked before the loss");
            assert!(lost.end < PICTURES - 4, "room to see the repair");
        }
        for (lost, slot) in &HEVC_LOSSES {
            let kept = |at: u32| at < lost.start && !HEVC_LOSSES.iter().any(|(lost, _)| lost.contains(&at));
            assert!(HEVC_MARKS.iter().any(|(at, s)| s == slot && kept(*at)));
        }
        assert!(HEVC_LOSSES[0].0.contains(&HEVC_MARKS[1].0), "a mark is lost");
    }
}

#[cfg(all(test, windows))]
mod hardware_tests {
    use super::super::amf::Amf;
    use super::*;

    /// On a Radeon the references are kept and repair a loss (skipped on a
    /// PC without one).
    #[test]
    fn the_amd_encoder_repairs_a_loss_with_its_references() {
        let Ok(encoder) = Amf::new((640, 480), 2_500_000) else {
            return;
        };
        assert!(
            encoder.has_ltr(),
            "{} lost its long-term references",
            encoder.name()
        );
    }
}
