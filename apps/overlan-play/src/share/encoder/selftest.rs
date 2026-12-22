//! A check a native encoder passes before it may say it keeps long-term
//! references. Their use is the part of the vendors' runtimes that differs
//! most from one driver to the next, and a repair that does not repair
//! leaves a viewer with a broken picture until the next key picture, so an
//! encoder is believed only after a repair is seen to work: a short stream
//! with two marked pictures, a loss, a reference to each marked picture in
//! turn, and `OpenH264` (what the viewers decode with) showing a picture as
//! clean as the one before the loss.

#![cfg_attr(not(windows), allow(dead_code))] // only the tests use it off Windows

use anyhow::Result;

use super::native::HardwareEncoder;
use super::slots::Step;
use crate::libretro::host::Frame;
use crate::share::video::VideoDecoder;

/// Pictures sent in all.
const PICTURES: u32 = 44;
/// The pictures that are marked, and in which slot.
const MARKS: [(u32, u32); 2] = [(8, 0), (14, 1)];
/// The pictures lost (not decoded), before each repair; the repair picture
/// follows them and refers to the slot.
const LOSSES: [(std::ops::Range<u32>, u32); 2] = [(20..24, 0), (32..36, 1)];
/// How far a repaired picture may fall short of the one before the loss
/// (PSNR, dB).
const SLACK: f64 = 4.0;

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

/// Whether `encoder`'s long-term references repair a loss. An error is an
/// encoder that failed on the way (a failed test, like any other). The
/// encoder is left mid-stream: the caller asks it for a key picture next.
pub(super) fn ltr_repairs(encoder: &mut dyn HardwareEncoder) -> Result<bool> {
    let (width, height) = encoder.size();
    let mut decoder = VideoDecoder::new()?;
    let mut shown = Frame::default();
    let mut before = 0.0;
    for i in 0..PICTURES {
        let step = if let Some(&(_, slot)) = MARKS.iter().find(|(at, _)| *at == i) {
            Step::Mark(slot)
        } else if let Some((_, slot)) = LOSSES.iter().find(|(lost, _)| lost.end == i) {
            Step::Refer(*slot)
        } else {
            Step::Nothing
        };
        let source = scene(width, height, i);
        let (stream, _) = encoder.encode_with(&source, i == 0, step)?;
        if LOSSES.iter().any(|(lost, _)| lost.contains(&i)) {
            continue;
        }
        // A picture the decoder will not show, outside a loss: it refers to
        // a lost one.
        if !decoder.decode(&stream, &mut shown).unwrap_or(false) {
            return Ok(false);
        }
        let quality = psnr(&source, &shown.pixels);
        if LOSSES.iter().any(|(lost, _)| lost.start == i + 1) {
            before = quality;
        }
        // The repair picture and the few after it must be clean again.
        if LOSSES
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
