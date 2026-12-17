//! H.264 encoding of the shared screen: on the GPU where Windows has a
//! hardware encoder that suits (see [`media_foundation`]), else `OpenH264`
//! on the CPU ([`cpu`]). Either way the stream is Constrained Baseline, so
//! every viewer's `OpenH264` decoder takes it.
//!
//! The hardware encoder is only kept while it helps: if it cannot be set
//! up, fails a picture, or turns out slower than the CPU in its first
//! seconds ([`trial`]), the CPU encoder takes over at once with a key
//! picture. After a failure the hardware encoder is not tried again while
//! the program runs; after proving too slow, not for pictures up to that
//! size.
//!
//! `OVERLAN_PLAY_ENCODER=cpu|hardware|auto` (default `auto`) picks the
//! encoder for tests; `hardware` skips the speed check. For fallback drills,
//! `OVERLAN_PLAY_ENCODER_FAIL_AFTER=N` makes the hardware encoder fail after
//! N pictures.

mod cpu;
#[cfg(any(windows, test))]
mod h264;
#[cfg(windows)]
mod media_foundation;
#[cfg(any(windows, test))]
mod trial;
mod yuv;

use std::sync::OnceLock;

use anyhow::Result;

use self::cpu::Cpu;
use super::quality::MAX_SCALE;
use super::video::bits_per_second;
use crate::libretro::host::Frame;

/// A periodic key frame even without requests, so a lost one heals.
const KEY_EVERY_FRAMES: u32 = 300;

/// The encoder the tester asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    /// The hardware encoder if it suits and keeps up, else the CPU.
    Auto,
    Cpu,
    /// The hardware encoder whatever its speed (the CPU if it fails).
    Hardware,
}

impl Choice {
    fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Some(Self::Auto),
            "cpu" | "software" | "openh264" => Some(Self::Cpu),
            "hardware" | "gpu" => Some(Self::Hardware),
            _ => None,
        }
    }

    /// `OVERLAN_PLAY_ENCODER`, read once.
    fn get() -> Self {
        static CHOICE: OnceLock<Choice> = OnceLock::new();
        *CHOICE.get_or_init(|| {
            let text = std::env::var("OVERLAN_PLAY_ENCODER").unwrap_or_default();
            Self::parse(&text).unwrap_or_else(|| {
                tracing::warn!(%text, "unknown OVERLAN_PLAY_ENCODER (cpu, hardware or auto): auto");
                Self::Auto
            })
        })
    }
}

/// Encodes the host's pictures.
pub(crate) struct VideoEncoder {
    backend: Backend,
    size: (u32, u32),
    /// The scale of the usual bitrate in use.
    scale: f64,
    cropped: Vec<u32>,
    /// The next picture must be a key picture: the encoder changed.
    key_next: bool,
}

enum Backend {
    Cpu(Box<Cpu>),
    #[cfg(windows)]
    Hardware(Box<hardware::Run>),
}

impl std::fmt::Debug for VideoEncoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoEncoder")
            .field("encoder", &self.label())
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl VideoEncoder {
    fn new(size: (u32, u32), scale: f64) -> Result<Self> {
        let bps = bits_per_second(size, scale);
        let choice = Choice::get();
        let backend = match choice {
            Choice::Cpu => {
                tracing::info!(
                    width = size.0,
                    height = size.1,
                    "video encoder: OpenH264 on the CPU (as asked)"
                );
                None
            }
            #[cfg(windows)]
            Choice::Auto | Choice::Hardware => hardware::start(size, bps, choice == Choice::Auto),
            #[cfg(not(windows))]
            Choice::Auto | Choice::Hardware => {
                tracing::info!(
                    width = size.0,
                    height = size.1,
                    "video encoder: OpenH264 on the CPU"
                );
                None
            }
        };
        let backend = match backend {
            Some(backend) => backend,
            None => Backend::Cpu(Box::new(Cpu::new(size, bps)?)),
        };
        Ok(Self {
            backend,
            size,
            scale,
            cropped: Vec::new(),
            key_next: false,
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
                    Self::new(size, scale).map(Some)
                }
            }
            _ => Self::new(size, scale).map(Some),
        }
    }

    /// Which encoder is at work, for the logs.
    pub(crate) fn label(&self) -> &str {
        match &self.backend {
            Backend::Cpu(_) => "OpenH264 (CPU)",
            #[cfg(windows)]
            Backend::Hardware(run) => run.name(),
        }
    }

    /// Changes the bitrate to `scale` times the usual one, keeping the
    /// encoder: a new encoder would start with a (large) key frame.
    fn set_scale(&mut self, scale: f64) -> bool {
        let bps = bits_per_second(self.size, scale);
        let changed = match &mut self.backend {
            Backend::Cpu(cpu) => cpu.set_bitrate(bps, bits_per_second(self.size, MAX_SCALE)),
            #[cfg(windows)]
            Backend::Hardware(run) => run.set_bitrate(bps, bits_per_second(self.size, MAX_SCALE)),
        };
        if changed {
            tracing::debug!(bps, "video bitrate changed");
            self.scale = scale;
        }
        changed
    }

    /// Encodes `frame`; returns the bitstream and whether it is a key frame.
    pub(crate) fn encode(&mut self, frame: &Frame, key: bool) -> Result<(Vec<u8>, bool)> {
        let mut cropped = std::mem::take(&mut self.cropped);
        let result = even_pixels(frame, self.size, &mut cropped).and_then(|pixels| {
            let key = key || std::mem::take(&mut self.key_next);
            self.encode_pixels(pixels, key)
        });
        self.cropped = cropped;
        result
    }

    fn encode_pixels(&mut self, pixels: &[u32], key: bool) -> Result<(Vec<u8>, bool)> {
        match &mut self.backend {
            Backend::Cpu(cpu) => cpu.encode(pixels, key),
            #[cfg(windows)]
            Backend::Hardware(run) => match run.encode(pixels, key, self.scale) {
                hardware::Outcome::Encoded(encoded) => Ok(encoded),
                hardware::Outcome::SwitchAfter(encoded, cpu) => {
                    self.backend = Backend::Cpu(Box::new(cpu));
                    self.key_next = true;
                    Ok(encoded)
                }
                hardware::Outcome::Failed(mut cpu) => {
                    let encoded = cpu.encode(pixels, true);
                    self.backend = Backend::Cpu(Box::new(cpu));
                    encoded
                }
            },
        }
    }
}

/// `frame`'s pixels cut to `size` (one row or column less when odd).
fn even_pixels<'a>(frame: &'a Frame, size: (u32, u32), cropped: &'a mut Vec<u32>) -> Result<&'a [u32]> {
    let (width, height) = (size.0 as usize, size.1 as usize);
    let source = frame.width as usize;
    let pixels: &[u32] = if source == width && frame.pixels.len() >= width * height {
        &frame.pixels[..width * height]
    } else {
        cropped.clear();
        for row in frame.pixels.chunks(source.max(1)).take(height) {
            cropped.extend_from_slice(row.get(..width).unwrap_or(row));
        }
        cropped
    };
    if pixels.len() != width * height {
        anyhow::bail!("the picture is smaller than it says");
    }
    Ok(pixels)
}

/// The hardware encoder at work, and what replaces it when it does not do.
#[cfg(windows)]
mod hardware {
    use std::sync::{Mutex, OnceLock, PoisonError};
    use std::time::Instant;

    use anyhow::{Result, anyhow};

    use super::cpu::Cpu;
    use super::media_foundation::Hardware;
    use super::trial::{Trial, Verdict, Watch};
    use super::{Backend, bits_per_second};

    /// Why the hardware encoder is not tried again while the program runs:
    /// it failed.
    static RULED_OUT: Mutex<Option<String>> = Mutex::new(None);
    /// The largest picture (in pixels) the hardware encoder was too slow
    /// for, and why: it is not tried again for pictures up to that size
    /// (larger ones cost the CPU more, so it may well win there).
    static TOO_SLOW: Mutex<Option<(u32, String)>> = Mutex::new(None);

    fn rule_out(reason: &str) {
        RULED_OUT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(|| reason.to_owned());
    }

    fn too_slow(size: (u32, u32), reason: &str) {
        let mut slow = TOO_SLOW.lock().unwrap_or_else(PoisonError::into_inner);
        if slow.as_ref().is_none_or(|(pixels, _)| *pixels < size.0 * size.1) {
            *slow = Some((size.0 * size.1, format!("too slow: {reason}")));
        }
    }

    /// Why the hardware encoder is not to be tried for `size` pictures.
    fn ruled_out(size: (u32, u32)) -> Option<String> {
        let failed = RULED_OUT.lock().unwrap_or_else(PoisonError::into_inner).clone();
        failed.or_else(|| {
            let slow = TOO_SLOW.lock().unwrap_or_else(PoisonError::into_inner);
            slow.as_ref()
                .filter(|(pixels, _)| size.0 * size.1 <= *pixels)
                .map(|(_, reason)| reason.clone())
        })
    }

    /// `OVERLAN_PLAY_ENCODER_FAIL_AFTER`: a failure drill.
    fn fail_after() -> Option<u64> {
        static AFTER: OnceLock<Option<u64>> = OnceLock::new();
        *AFTER.get_or_init(|| {
            std::env::var("OVERLAN_PLAY_ENCODER_FAIL_AFTER")
                .ok()
                .and_then(|n| n.trim().parse().ok())
        })
    }

    /// The hardware encoder for `size` pictures at `bps`, if one suits;
    /// `timed`: dropped if it turns out slower than the CPU.
    pub(super) fn start(size: (u32, u32), bps: u32, timed: bool) -> Option<Backend> {
        let (width, height) = size;
        if let Some(reason) = ruled_out(size) {
            tracing::info!(width, height, %reason, "video encoder: OpenH264 on the CPU (the hardware encoder was dropped)");
            return None;
        }
        let begun = Instant::now();
        match Hardware::new(size, bps) {
            Ok(encoder) => {
                tracing::info!(
                    encoder = encoder.name(),
                    width,
                    height,
                    bps,
                    setup_ms = begun.elapsed().as_millis(),
                    "video encoder: hardware"
                );
                Some(Backend::Hardware(Box::new(Run::new(encoder, timed))))
            }
            Err(error) => {
                let reason = format!("{error:#}");
                tracing::info!(width, height, %reason, "video encoder: OpenH264 on the CPU (no suitable hardware encoder)");
                rule_out(&reason);
                None
            }
        }
    }

    /// A hardware encoder at work.
    #[derive(Debug)]
    pub(super) struct Run {
        encoder: Hardware,
        /// Its first seconds' timings.
        trial: Option<Trial>,
        /// The CPU encoder it is compared with.
        rival: Option<Cpu>,
        /// Its timings after the trial.
        watch: Option<Watch>,
        /// Pictures encoded.
        pictures: u64,
        /// A drill: fail after this many pictures.
        pub(super) fail_after: Option<u64>,
    }

    /// How a picture went.
    pub(super) enum Outcome {
        Encoded((Vec<u8>, bool)),
        /// Encoded, but the CPU encoder takes over from the next picture.
        SwitchAfter((Vec<u8>, bool), Cpu),
        /// Not encoded: the CPU encoder takes over with this picture.
        Failed(Cpu),
    }

    impl Run {
        pub(super) fn new(encoder: Hardware, timed: bool) -> Self {
            Self {
                encoder,
                trial: timed.then(Trial::default),
                rival: None,
                watch: None,
                pictures: 0,
                fail_after: fail_after(),
            }
        }

        pub(super) fn name(&self) -> &str {
            self.encoder.name()
        }

        pub(super) fn set_bitrate(&mut self, bps: u32, most: u32) -> bool {
            if let Some(rival) = &mut self.rival {
                rival.set_bitrate(bps, most);
            }
            self.encoder.set_bitrate(bps)
        }

        /// Encodes `pixels`; on failure (or when the CPU proves quicker) a
        /// CPU encoder for `scale` comes back to take over. Only when even
        /// that cannot start is the picture lost (as an error).
        pub(super) fn encode(&mut self, pixels: &[u32], key: bool, scale: f64) -> Outcome {
            let begun = Instant::now();
            let result = if self.fail_after.is_some_and(|after| self.pictures >= after) {
                Err(anyhow!("a drill failure (OVERLAN_PLAY_ENCODER_FAIL_AFTER)"))
            } else {
                self.encoder.encode(pixels, key)
            };
            let took = begun.elapsed();
            match result {
                Ok(encoded) => {
                    self.pictures += 1;
                    match self.judge(pixels, took, scale) {
                        Some(cpu) => Outcome::SwitchAfter(encoded, cpu),
                        None => Outcome::Encoded(encoded),
                    }
                }
                Err(error) => {
                    let reason = format!("{error:#}");
                    tracing::warn!(
                        encoder = self.name(),
                        pictures = self.pictures,
                        %reason,
                        "the hardware encoder failed: OpenH264 on the CPU takes over"
                    );
                    rule_out(&reason);
                    match self.cpu(scale) {
                        Ok(cpu) => Outcome::Failed(cpu),
                        Err(error) => {
                            tracing::error!("{error:#}");
                            // Nothing else to do: keep trying the hardware.
                            Outcome::Encoded((Vec::new(), false))
                        }
                    }
                }
            }
        }

        /// A CPU encoder to take over.
        fn cpu(&mut self, scale: f64) -> Result<Cpu> {
            match self.rival.take() {
                Some(rival) => Ok(rival),
                None => Cpu::new(self.encoder.size(), bits_per_second(self.encoder.size(), scale)),
            }
        }

        /// Times the picture just encoded in `took`; a CPU encoder when it
        /// should take over.
        fn judge(&mut self, pixels: &[u32], took: std::time::Duration, scale: f64) -> Option<Cpu> {
            let verdict = if let Some(trial) = &mut self.trial {
                match &mut self.rival {
                    Some(rival) => {
                        let begun = Instant::now();
                        if let Err(error) = rival.encode(pixels, false) {
                            tracing::debug!("{error:#}");
                        }
                        trial.cpu(begun.elapsed())
                    }
                    None => trial.hardware(took, Instant::now()),
                }
            } else {
                match self.watch.as_mut()?.add(took) {
                    Some(reason) => Verdict::TooSlow { reason },
                    None => Verdict::Wait,
                }
            };
            match verdict {
                Verdict::Wait => None,
                Verdict::CompareCpu => {
                    // Its first picture is a slow key picture: not timed.
                    match Cpu::new(self.encoder.size(), bits_per_second(self.encoder.size(), scale)) {
                        Ok(mut rival) => {
                            let _ = rival.encode(pixels, true);
                            self.rival = Some(rival);
                        }
                        Err(error) => {
                            tracing::debug!("{error:#}");
                            self.trial = None;
                        }
                    }
                    None
                }
                Verdict::Keep { hardware_ms } => {
                    tracing::info!(
                        encoder = self.name(),
                        ms = format!("{hardware_ms:.2}"),
                        "the hardware encoder keeps up"
                    );
                    self.trial = None;
                    self.rival = None;
                    self.watch = Some(Watch::default());
                    None
                }
                Verdict::TooSlow { reason } => {
                    tracing::info!(
                        encoder = self.name(),
                        %reason,
                        "the hardware encoder is too slow here: OpenH264 on the CPU takes over"
                    );
                    too_slow(self.encoder.size(), &reason);
                    self.trial = None;
                    self.watch = None;
                    self.cpu(scale)
                        .inspect_err(|error| tracing::error!("{error:#}"))
                        .ok()
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Context;

    use super::*;
    use crate::share::video::VideoDecoder;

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

    /// `picture` with busy content, as in a game.
    fn busy(width: u32, height: u32, i: u32) -> Frame {
        let mut frame = picture(width, height, i * 4 % 256);
        for (j, p) in (0u32..).zip(frame.pixels.iter_mut()) {
            *p ^= j.wrapping_mul(2_654_435_761).wrapping_add(i * 7919) & 0x003F_3F3F;
        }
        frame
    }

    /// Each test encoder: the CPU one, and the hardware one where this PC
    /// has a suitable one.
    fn encoders(frame: &Frame, scale: f64) -> Result<Vec<VideoEncoder>> {
        let hardware = hardware_encoder(frame, scale);
        if hardware.is_none() {
            eprintln!("no hardware encoder here: only the CPU one is tested");
        }
        Ok(std::iter::once(cpu_encoder(frame, scale)?)
            .chain(hardware)
            .collect())
    }

    fn cpu_encoder(frame: &Frame, scale: f64) -> Result<VideoEncoder> {
        let size = (frame.width & !1, frame.height & !1);
        Ok(VideoEncoder {
            backend: Backend::Cpu(Box::new(Cpu::new(size, bits_per_second(size, scale))?)),
            size,
            scale,
            cropped: Vec::new(),
            key_next: false,
        })
    }

    #[cfg(not(windows))]
    fn hardware_encoder(_: &Frame, _: f64) -> Option<VideoEncoder> {
        None
    }

    /// The hardware encoder, untimed, if this PC has a suitable one.
    #[cfg(windows)]
    fn hardware_encoder(frame: &Frame, scale: f64) -> Option<VideoEncoder> {
        let size = (frame.width & !1, frame.height & !1);
        // Straight to the encoder: a drill elsewhere may have ruled the
        // hardware out for the rest of the program.
        let encoder = media_foundation::Hardware::new(size, bits_per_second(size, scale))
            .inspect_err(|error| eprintln!("no hardware encoder: {error:#}"))
            .ok()?;
        Some(VideoEncoder {
            backend: Backend::Hardware(Box::new(hardware::Run::new(encoder, false))),
            size,
            scale,
            cropped: Vec::new(),
            key_next: false,
        })
    }

    #[test]
    fn choices_parse() {
        assert_eq!(Choice::parse(""), Some(Choice::Auto));
        assert_eq!(Choice::parse(" CPU "), Some(Choice::Cpu));
        assert_eq!(Choice::parse("hardware"), Some(Choice::Hardware));
        assert_eq!(Choice::parse("quantum"), None);
    }

    #[test]
    fn a_picture_survives_encoding() -> Result<()> {
        let source = picture(256, 224, 80);
        for mut encoder in encoders(&source, 1.0)? {
            let label = encoder.label().to_owned();
            let mut decoder = VideoDecoder::new()?;
            let mut shown = Frame::default();
            let (bitstream, key) = encoder.encode(&source, true)?;
            assert!(key, "{label}");
            assert!(decoder.decode(&bitstream, &mut shown)?, "{label}");
            assert_eq!((shown.width, shown.height), (256, 224), "{label}");
            // Lossy, but close: compare the green channel in the middle.
            let at = 112 * 256 + 128;
            let (a, b) = ((source.pixels[at] >> 8) & 255, (shown.pixels[at] >> 8) & 255);
            assert!(a.abs_diff(b) < 24, "{label}: {a} vs {b}");
            // The next pictures are small changes, not key frames; a key
            // frame comes on request.
            for (n, request) in [false, false, true, false].into_iter().enumerate() {
                let shade = 90 + u32::try_from(n)? * 5;
                let (next, key) = encoder.encode(&picture(256, 224, shade), request)?;
                // (A hardware encoder may add a key picture after a scene
                // change, as the first picture here is.)
                assert!(key || !request, "{label}: picture {n}");
                if n == 3 {
                    assert!(!key, "{label}: picture {n}");
                }
                assert!(decoder.decode(&next, &mut shown)?, "{label}: picture {n}");
            }
        }
        Ok(())
    }

    #[test]
    fn odd_sizes_are_cropped_to_even() -> Result<()> {
        for (width, height) in [(161, 145), (1281, 703)] {
            let source = picture(width, height, 0);
            for mut encoder in encoders(&source, 0.5)? {
                let (bitstream, _) = encoder.encode(&source, true)?;
                let mut shown = Frame::default();
                assert!(
                    VideoDecoder::new()?.decode(&bitstream, &mut shown)?,
                    "{}",
                    encoder.label()
                );
                assert_eq!((shown.width, shown.height), (width & !1, height & !1));
            }
        }
        Ok(())
    }

    #[test]
    fn the_bitrate_changes_in_place_both_ways() -> Result<()> {
        for (width, height) in [(256, 224), (1280, 702)] {
            let frame = picture(width, height, 40);
            for mut encoder in encoders(&frame, 1.0)? {
                let label = encoder.label().to_owned();
                encoder.encode(&frame, true)?;
                for scale in [0.5, 1.0, 1.5, 1.8, 0.4] {
                    assert!(encoder.set_scale(scale), "{label} {width}x{height} at {scale}");
                    assert!(
                        (encoder.scale - scale).abs() < 0.01,
                        "{label} {width}x{height} at {scale}"
                    );
                    encoder.encode(&frame, false)?;
                }
            }
        }
        Ok(())
    }

    #[test]
    fn a_lower_quality_sends_fewer_bytes() -> Result<()> {
        let first = picture(320, 240, 0);
        let count = encoders(&first, 1.0)?.len();
        for which in 0..count {
            let mut encoder = encoders(&first, 1.8)?.swap_remove(which);
            let label = encoder.label().to_owned();
            // Both ways in place, as the automatic quality does.
            let mut sizes = Vec::new();
            for (step, scale) in [1.8, 0.4, 1.8].into_iter().enumerate() {
                // (OpenH264 only takes a new bitrate once it has started.)
                assert!(step == 0 || encoder.set_scale(scale), "{label}");
                let mut total = 0;
                for i in 0..60u32 {
                    total += encoder.encode(&busy(320, 240, i), i == 0)?.0.len();
                }
                sizes.push(total);
            }
            assert!(sizes[1] * 2 < sizes[0], "{label}: {sizes:?}");
            assert!(sizes[1] * 2 < sizes[2], "{label}: {sizes:?}");
        }
        Ok(())
    }

    /// The hardware encoder's stream: Baseline, one picture out for each in,
    /// and a long run of it decodes with `OpenH264`.
    #[test]
    #[cfg(windows)]
    fn the_hardware_stream_decodes_with_openh264() -> Result<()> {
        let first = busy(1280, 720, 0);
        let Some(mut encoder) = hardware_encoder(&first, 1.0) else {
            eprintln!("no hardware encoder here: skipped");
            return Ok(());
        };
        let mut decoder = VideoDecoder::new()?;
        let mut shown = Frame::default();
        for i in 0..120 {
            let (stream, key) = encoder.encode(&busy(1280, 720, i), i == 0)?;
            assert!(!stream.is_empty(), "picture {i}");
            if key {
                assert_eq!(h264::profile(&stream), Some(h264::BASELINE));
            }
            assert!(decoder.decode(&stream, &mut shown)?, "picture {i}");
            assert_eq!((shown.width, shown.height), (1280, 720));
        }
        Ok(())
    }

    /// A failing hardware encoder hands over to the CPU without losing a
    /// picture, and the stream goes on with a key picture.
    #[test]
    #[cfg(windows)]
    fn a_failing_hardware_encoder_hands_over_to_the_cpu() -> Result<()> {
        let first = picture(256, 224, 0);
        let Some(mut encoder) = hardware_encoder(&first, 1.0) else {
            eprintln!("no hardware encoder here: skipped");
            return Ok(());
        };
        let hardware_label = encoder.label().to_owned();
        if let Backend::Hardware(run) = &mut encoder.backend {
            run.fail_after = Some(3);
        }
        let mut decoder = VideoDecoder::new()?;
        let mut shown = Frame::default();
        for i in 0..8 {
            let (stream, key) = encoder.encode(&picture(256, 224, i * 9), i == 0)?;
            // Not one picture lost, and the CPU's first one is a key one.
            assert!(!stream.is_empty(), "picture {i}");
            if i == 0 || i == 3 {
                assert!(key, "picture {i}");
            } else if i > 4 {
                assert!(!key, "picture {i}");
            }
            assert!(decoder.decode(&stream, &mut shown)?, "picture {i}");
            let expected = if i < 3 {
                hardware_label.as_str()
            } else {
                "OpenH264 (CPU)"
            };
            assert_eq!(encoder.label(), expected, "picture {i}");
        }
        Ok(())
    }

    /// Codec time and RGB fidelity on synthetic motion. Payload rate assumes
    /// 60 pictures/s and excludes packet headers, parity and retransmission.
    /// `cargo test --release -p overlan-play encode_speed -- --ignored --nocapture`.
    #[test]
    #[ignore = "run the codec measurement in release mode"]
    #[allow(clippy::print_stdout)] // the measurement is the output
    fn encode_speed() -> Result<()> {
        use std::time::{Duration, Instant};

        const FRAMES: usize = 240;
        fn percentiles(times: &mut [Duration]) -> String {
            assert_eq!(times.len(), FRAMES);
            times.sort_unstable();
            let [p50, p95, p99] = [50, 95, 99].map(|p| {
                let rank = (times.len() * p).div_ceil(100);
                times[rank - 1].as_secs_f64() * 1000.0
            });
            format!("{p50:.2}/{p95:.2}/{p99:.2}")
        }

        for (width, height, scale) in [(256, 224, 1.0), (1280, 720, 1.0), (1280, 720, MAX_SCALE)] {
            let first = picture(width, height, 0);
            for mut encoder in encoders(&first, scale)? {
                let label = encoder.label().to_owned();
                // The same pictures for each encoder.
                let mut seed = 0x2545_f491_u32;
                let mut frame = first.clone();
                let mut decoder = VideoDecoder::new()?;
                let mut shown = Frame::default();
                let mut encode = Vec::with_capacity(FRAMES);
                let mut decode = Vec::with_capacity(FRAMES);
                let (mut bytes, mut error, mut samples) = (0u64, 0.0, 0u32);
                for n in 0..FRAMES {
                    // Scroll the picture and scatter fresh 16x16 blocks, like a race.
                    frame.pixels.rotate_left(width as usize * 4 + 3);
                    for _ in 0..(width * height / 2300) {
                        seed ^= seed << 13;
                        seed ^= seed >> 17;
                        seed ^= seed << 5;
                        let (bx, by) = (seed % (width / 16), (seed >> 8) % (height / 16));
                        for y in 0..16 {
                            let row = ((by * 16 + y) * width + bx * 16) as usize;
                            frame.pixels[row..row + 16].fill(seed & 0x00ff_ffff);
                        }
                    }
                    let begun = Instant::now();
                    let (stream, _) = encoder.encode(&frame, n == 0)?;
                    encode.push(begun.elapsed());
                    assert_eq!(encoder.label(), label, "encoder changed on picture {n}");
                    assert!(!stream.is_empty(), "{label}: no bitstream for picture {n}");
                    bytes += stream.len() as u64;
                    let begun = Instant::now();
                    let ready = decoder.decode(&stream, &mut shown)?;
                    decode.push(begun.elapsed());
                    assert!(ready, "{label}: no decoded picture {n}");
                    assert_eq!(
                        (shown.width, shown.height),
                        (width, height),
                        "{label}: picture {n}"
                    );
                    assert_eq!(shown.pixels.len(), frame.pixels.len(), "{label}: picture {n}");
                    // Quality: squared error of every colour channel.
                    for (&a, &b) in frame.pixels.iter().zip(&shown.pixels) {
                        for shift in [0, 8, 16] {
                            let d = f64::from((a >> shift) & 255) - f64::from((b >> shift) & 255);
                            error += d * d;
                            samples += 1;
                        }
                    }
                }
                assert_eq!(samples, width * height * 3 * u32::try_from(FRAMES)?);
                let psnr = 10.0 * (255.0 * 255.0 / (error / f64::from(samples))).log10();
                let kbps = bytes * 8 * 60 / FRAMES as u64 / 1000;
                println!(
                    "{width}x{height} {label} {scale:.1}x: {FRAMES} frames, p50/95/99 ms encode {}, decode {}, {kbps} kbit/s @60 fps, RGB PSNR {psnr:.2} dB",
                    percentiles(&mut encode),
                    percentiles(&mut decode),
                );
            }
        }
        Ok(())
    }

    #[test]
    fn pictures_too_small_for_their_size_are_refused() {
        let frame = Frame {
            width: 4,
            height: 4,
            pixels: vec![0; 8],
        };
        let mut cropped = Vec::new();
        assert!(
            even_pixels(&frame, (4, 4), &mut cropped)
                .context("refused")
                .is_err()
        );
    }
}
