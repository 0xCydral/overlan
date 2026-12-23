//! The HEVC encoders of this PC's graphics cards, for real.
//!
//! Each card is tested in a process of its own ([`on_each_card`]): what failed
//! is remembered for the life of a program, and once NVIDIA's encoder was used
//! through Media Foundation the driver refuses this program's older NVENC
//! version in the same process.
//!
//! A card that cannot do it is skipped, with the reason printed.
//! `OVERLAN_PLAY_TEST_CARDS=nvenc,amf` names the cards that must be tested:
//! those alone run, and anything missing is a failure.

#![allow(clippy::print_stderr)] // what the tests say

use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};

use super::amf::Amf;
use super::backend::{Choice, Kind, Vendor};
use super::native::HardwareEncoder;
use super::nvenc::Nvenc;
use super::selftest::{Viewer, psnr};
use super::slots::Step;
use super::tests::{cpu_encoder, hardware_encoder};
use super::{Backend, Codec, Encoded, Request, VideoEncoder, gpu, hardware};
use crate::libretro::host::Frame;
use crate::share::decoder::d3d11_hevc::HevcDecoder;

const CARDS: &str = "OVERLAN_PLAY_TEST_CARDS";
const SIZE: (u32, u32) = (1280, 720);
const BPS: u32 = 4_500_000;
const PICTURES: u32 = 120;

/// Whether the cards were named, and so may not be skipped.
fn required() -> bool {
    std::env::var_os(CARDS).is_some()
}

/// Runs the test `name` of [`on_one_card`] for each card, one process each.
fn on_each_card(name: &str) -> Result<()> {
    let cards: Vec<Kind> = match std::env::var(CARDS) {
        Ok(names) => names
            .split(',')
            .map(|name| match Choice::parse(name) {
                Some(Choice::Only(kind @ (Kind::Nvenc | Kind::Amf))) => Ok(kind),
                _ => bail!("{CARDS}: {name} is neither nvenc nor amf"),
            })
            .collect::<Result<_>>()?,
        Err(_) => [(Vendor::Nvidia, Kind::Nvenc), (Vendor::Amd, Kind::Amf)]
            .into_iter()
            .filter(|(vendor, _)| gpu::card_of(*vendor).is_some())
            .map(|(_, kind)| kind)
            .collect(),
    };
    if cards.is_empty() {
        eprintln!("no card with NVENC or AMF here: skipped");
    }
    for card in cards {
        let test = format!("share::encoder::hevc_tests::on_one_card::{name}");
        let output = Command::new(std::env::current_exe()?)
            .args(["--exact", &test, "--ignored", "--nocapture"])
            .env("OVERLAN_PLAY_ENCODER", card.name())
            .output()?;
        let said = String::from_utf8_lossy(&output.stderr);
        for line in said.lines().filter(|line| !line.contains("[OpenH264]")) {
            eprintln!("{card}: {line}");
        }
        let ran = String::from_utf8_lossy(&output.stdout).contains("1 passed");
        ensure!(output.status.success() && ran, "{card}: {name} failed");
    }
    Ok(())
}

#[test]
fn hevc_looks_no_worse_than_h264_at_the_same_rate() -> Result<()> {
    on_each_card("quality")
}

#[test]
fn hevc_repairs_a_loss_from_a_long_term_reference() -> Result<()> {
    on_each_card("repair")
}

#[test]
fn hevc_keeps_repairing_through_a_long_session() -> Result<()> {
    on_each_card("session")
}

#[test]
fn the_codec_follows_the_viewers_and_a_failure_lands_on_h264() -> Result<()> {
    on_each_card("switches")
}

/// A game-like scene: a textured background that scrolls, things that move
/// over it, and some of it new in each picture.
fn scene(size: (u32, u32), i: u32) -> Frame {
    let (width, height) = size;
    let hash = |a: u32, b: u32| {
        let h = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77);
        (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D) >> 8
    };
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (x + i * 3, y + i);
            let grain = hash(u / 2, v / 2) % 24;
            let tile = hash(u / 40, v / 40) & 0x7f;
            let red = tile + grain + 40;
            let green = (u % 256) / 2 + grain + 30;
            let blue = (v % 256) / 2 + grain + 50;
            pixels.push((red << 16) | (green << 8) | blue);
        }
    }
    for n in 0..24 {
        let (speed_x, speed_y) = (hash(n, 1) % 9 + 1, hash(n, 2) % 5 + 1);
        let left = (hash(n, 3) + i * speed_x) % (width - 48);
        let top = (hash(n, 4) + i * speed_y) % (height - 48);
        // Every sprite changes its looks four times a second.
        let colour = hash(n, i / 15) & 0x00ff_ffff;
        for y in top..top + 48 {
            for x in left..left + 48 {
                let shade = ((x - left) ^ (y - top)) & 0x1f;
                pixels[(y * width + x) as usize] = colour ^ (shade | (shade << 8) | (shade << 16));
            }
        }
    }
    Frame {
        width,
        height,
        pixels,
    }
}

/// [`PICTURES`] of it.
fn scenes() -> Vec<Frame> {
    let mut frames = vec![Frame::default(); PICTURES as usize];
    std::thread::scope(|threads| {
        for (part, frames) in (0u32..).zip(frames.chunks_mut(30)) {
            threads.spawn(move || {
                for (i, frame) in (part * 30..).zip(frames) {
                    *frame = scene(SIZE, i);
                }
            });
        }
    });
    frames
}

/// A stream and how it was made.
struct Stream {
    name: String,
    codec: Codec,
    pictures: Vec<Vec<u8>>,
    /// Milliseconds for each picture but the first ones.
    times: Vec<f64>,
}

impl Stream {
    fn kbps(&self) -> f64 {
        let bytes: usize = self.pictures.iter().map(Vec::len).sum();
        #[allow(clippy::cast_precision_loss)] // small numbers
        let bits = (bytes * 8) as f64;
        #[allow(clippy::cast_precision_loss)]
        let seconds = self.pictures.len() as f64 / 60.0;
        bits / seconds / 1000.0
    }

    fn median_ms(&self) -> f64 {
        let mut times = self.times.clone();
        times.sort_by(f64::total_cmp);
        times.get(times.len() / 2).copied().unwrap_or_default()
    }
}

fn make(encoder: &mut dyn HardwareEncoder, source: &[Frame], step: impl Fn(usize) -> Step) -> Result<Stream> {
    let mut stream = Stream {
        name: encoder.name().to_owned(),
        codec: encoder.kind().codec(),
        pictures: Vec::new(),
        times: Vec::new(),
    };
    for (i, frame) in source.iter().enumerate() {
        let begun = Instant::now();
        let (picture, key) = encoder.encode_with(&frame.pixels, i == 0, step(i))?;
        if i >= 10 {
            stream.times.push(begun.elapsed().as_secs_f64() * 1000.0);
        }
        // (The second H.264 picture of a new encoder is a key picture too.)
        let expected = i == 0 || (i == 1 && stream.codec == Codec::H264 && key);
        ensure!(key == expected, "picture {i}: key {key}");
        stream.pictures.push(picture);
    }
    Ok(stream)
}

/// The mean PSNR of `shown` against `source`.
fn mean_psnr(source: &[Frame], shown: &[Frame]) -> f64 {
    let sum: f64 = std::thread::scope(|threads| {
        let parts: Vec<_> = source
            .chunks(source.len().div_ceil(4))
            .zip(shown.chunks(source.len().div_ceil(4)))
            .map(|(a, b)| {
                threads.spawn(move || {
                    a.iter()
                        .zip(b)
                        .map(|(a, b)| psnr(&a.pixels, &b.pixels))
                        .sum::<f64>()
                })
            })
            .collect();
        parts
            .into_iter()
            .map(|part| part.join().unwrap_or(f64::NAN))
            .sum()
    });
    #[allow(clippy::cast_precision_loss)] // small numbers
    let count = source.len() as f64;
    sum / count
}

/// Decodes `stream` with what the viewers decode with.
fn viewed(stream: &Stream) -> Result<Vec<Frame>> {
    let mut viewer = Viewer::new(stream.codec)?;
    stream
        .pictures
        .iter()
        .enumerate()
        .map(|(i, picture)| {
            let mut shown = Frame::default();
            let any = viewer
                .show(picture, &mut shown)
                .with_context(|| format!("{}: picture {i}", stream.name))?;
            ensure!(any, "{}: no picture {i}", stream.name);
            Ok(shown)
        })
        .collect()
}

/// Both of a card's encoders at the same bit rate: the rates and the quality
/// are what the host counts on.
fn compare(
    source: &[Frame],
    h264: &Stream,
    hevc: &Stream,
    decode: impl Fn(&Stream) -> Result<Vec<Frame>>,
) -> Result<()> {
    let mut quality = Vec::new();
    for stream in [h264, hevc] {
        let shown = decode(stream)?;
        ensure!(
            shown.len() == source.len(),
            "{}: {} pictures",
            stream.name,
            shown.len()
        );
        let mean = mean_psnr(source, &shown);
        eprintln!(
            "{}: {:.0} kbit/s of {}, {mean:.2} dB, {:.2} ms a picture",
            stream.name,
            stream.kbps(),
            BPS / 1000,
            stream.median_ms(),
        );
        quality.push(mean);
    }
    let off = (hevc.kbps() * 1000.0 / f64::from(BPS) - 1.0).abs();
    ensure!(off < 0.1, "the HEVC rate is {:.0} % off", off * 100.0);
    ensure!(quality[1] >= quality[0], "HEVC looks worse: {quality:?}");
    Ok(())
}

/// The tests themselves, for the card `OVERLAN_PLAY_ENCODER` names. Run by
/// [`on_each_card`], hence ignored.
mod on_one_card {
    use super::*;

    /// The card under test: its H.264 encoder and its HEVC one.
    fn card() -> Result<(Kind, Kind)> {
        // What the encoders say of a failure.
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_writer(std::io::stderr)
            .without_time()
            .try_init();
        match Choice::get() {
            Choice::Only(Kind::Nvenc) => Ok((Kind::Nvenc, Kind::NvencHevc)),
            Choice::Only(Kind::Amf) => Ok((Kind::Amf, Kind::AmfHevc)),
            _ => bail!("OVERLAN_PLAY_ENCODER must be nvenc or amf"),
        }
    }

    /// `kind` opened and checked as the host does it, if this PC can.
    fn open(kind: Kind) -> Result<Option<Box<dyn HardwareEncoder>>> {
        match hardware::open(kind, SIZE, BPS) {
            Err(error) if !required() => {
                eprintln!("skipped: {error:#}");
                Ok(None)
            }
            opened => opened.map(Some),
        }
    }

    #[test]
    #[ignore = "run for each card by the tests above"]
    fn quality() -> Result<()> {
        let (h264, hevc) = card()?;
        let (Some(mut h264), Some(mut hevc)) = (open(h264)?, open(hevc)?) else {
            return Ok(());
        };
        let source = scenes();
        let h264 = make(h264.as_mut(), &source, |_| Step::Nothing)?;
        let hevc = make(hevc.as_mut(), &source, |_| Step::Nothing)?;
        compare(&source, &h264, &hevc, viewed)
    }

    /// The whole way: the host learns from the encoder which picture was
    /// marked, and a loss of three is repaired without a key picture. Then a
    /// loss so long that AMF's picture numbers (four bits) no longer tell how
    /// long: that repair may fail, but never show a wrong picture, and the key
    /// picture the viewer then asks for puts all right.
    #[test]
    #[ignore = "run for each card by the tests above"]
    fn repair() -> Result<()> {
        let (_, kind) = card()?;
        let Some(mut encoder) = hardware_encoder(kind, &scene(SIZE, 0), 1.0) else {
            ensure!(!required(), "no {kind} encoder");
            return Ok(());
        };
        ensure!(encoder.recovers(), "{} keeps no references", encoder.label());
        let mut viewer = Viewer::new(Codec::Hevc)?;
        let mut shown = Frame::default();
        let (mut marks, mut before) = (0, 0.0);
        for n in 0..70 {
            let frame = scene(SIZE, n);
            let request = match n {
                0 => Request::Key,
                33 => Request::Recover,
                _ => Request::Next,
            };
            let picture = encoder.encode_with(&frame, request, n)?;
            ensure!(picture.codec == Codec::Hevc, "picture {n}");
            ensure!(picture.key == (n == 0), "picture {n}");
            ensure!(picture.recovery == (n == 33), "picture {n}");
            if (30..33).contains(&n) {
                continue;
            }
            viewer
                .show(&picture.bitstream, &mut shown)
                .with_context(|| format!("picture {n}"))?;
            let quality = psnr(&frame.pixels, &shown.pixels);
            if n < 30 {
                before = quality;
            } else {
                ensure!(
                    quality > before - 4.0,
                    "picture {n}: {quality:.1} dB after {before:.1}"
                );
            }
            if picture.marked {
                marks += 1;
                encoder.ltr_confirmed(n, 0, 0);
            }
        }
        ensure!(marks > 1, "{marks} marks");
        eprintln!("{}: three lost pictures repaired", encoder.label());
        for n in 70..100 {
            let frame = scene(SIZE, n);
            let request = match n {
                82 => Request::Recover,
                90 => Request::Key,
                _ => Request::Next,
            };
            let picture = encoder.encode_with(&frame, request, n)?;
            if n < 82 {
                continue;
            }
            match viewer.show(&picture.bitstream, &mut shown) {
                Ok(_) => {
                    let quality = psnr(&frame.pixels, &shown.pixels);
                    ensure!(
                        quality > before - 4.0,
                        "picture {n}: {quality:.1} dB after {before:.1}"
                    );
                }
                Err(error) => {
                    ensure!(n < 90, "picture {n}: {error:#}");
                    if n == 82 {
                        eprintln!("{}: twelve lost pictures are not: {error:#}", encoder.label());
                    }
                }
            }
        }
        Ok(())
    }

    /// Fifteen seconds with a loss every now and then: marks that everybody
    /// holds, marks that are lost, a long time in which none is confirmed, and
    /// late confirmations. Lost pictures never reach the decoder, which
    /// refuses a picture that so much as lists one it does not have, and one
    /// whose reference could be either of two.
    #[test]
    #[ignore = "run for each card by the tests above"]
    fn session() -> Result<()> {
        const SMALL: (u32, u32) = (384, 256);
        let (_, kind) = card()?;
        let Some(mut encoder) = hardware_encoder(kind, &scene(SMALL, 0), 1.0) else {
            ensure!(!required(), "no {kind} encoder");
            return Ok(());
        };
        let mut viewer = Viewer::new(Codec::Hevc)?;
        let mut shown = Frame::default();
        // Marks the viewer decoded: when the host hears of it.
        let mut heard: Vec<(u32, u32)> = Vec::new();
        let (mut repairs, mut keys, mut marks, mut lost_marks) = (0, 0, 0, 0);
        let mut repair_at = 1;
        let mut worst = f64::MAX;
        let mut stream = Vec::new();
        for n in 0..900u32 {
            heard.retain(|(due, mark)| {
                if *due == n {
                    encoder.ltr_confirmed(*mark, 0, 0);
                }
                *due > n
            });
            let request = match n {
                0 => Request::Key,
                _ if n == repair_at => Request::Recover,
                _ => Request::Next,
            };
            let frame = scene(SMALL, n);
            let picture = encoder.encode_with(&frame, request, n)?;
            ensure!(picture.codec == Codec::Hevc, "picture {n}");
            // (While nothing is confirmed, a loss does cost a key picture.)
            keys += u32::from(picture.key && !(200..600).contains(&n));
            repairs += u32::from(picture.recovery);
            // Three pictures are lost now and then, and with every third mark.
            marks += u32::from(picture.marked);
            let with_mark = picture.marked && marks % 3 == 0;
            if n > repair_at && (with_mark || (n > 20 && n % 37 == 0)) {
                repair_at = n + 3;
            }
            if (n..n + 3).contains(&(repair_at - 1)) && n < repair_at {
                lost_marks += u32::from(picture.marked);
                continue;
            }
            stream.extend_from_slice(&picture.bitstream);
            viewer
                .show(&picture.bitstream, &mut shown)
                .with_context(|| format!("picture {n} (key {}, repair {})", picture.key, picture.recovery))?;
            worst = worst.min(psnr(&frame.pixels, &shown.pixels));
            // Nothing is confirmed for six seconds; then late.
            if picture.marked && !(200..560).contains(&n) {
                heard.push((n + if n < 560 { 4 } else { 15 }, n));
            }
        }
        if let Some(folder) = std::env::var_os("OVERLAN_PLAY_TEST_STREAMS") {
            std::fs::write(
                std::path::Path::new(&folder).join(format!("session-{kind}.hevc")),
                stream,
            )?;
        }
        eprintln!(
            "{}: {repairs} repairs, {keys} key pictures, {lost_marks} marks lost, never under {worst:.1} dB",
            encoder.label()
        );
        ensure!(repairs > 10 && lost_marks > 2, "a session without trouble");
        ensure!(keys < 4, "{keys} key pictures");
        ensure!(worst > 20.0, "{worst:.1} dB");
        Ok(())
    }

    /// Encodes pictures, each of which must come out and decode, until `done`.
    struct Show {
        encoder: VideoEncoder,
        viewer: Option<(Codec, Viewer)>,
        next: u32,
    }

    impl Show {
        fn picture(&mut self) -> Result<Encoded> {
            let n = self.next;
            self.next += 1;
            let frame = scene((640, 480), n);
            let picture = self.encoder.encode_with(&frame, Request::Next, n)?;
            ensure!(!picture.bitstream.is_empty(), "nothing for picture {n}");
            if self
                .viewer
                .as_ref()
                .is_none_or(|(codec, _)| *codec != picture.codec)
            {
                ensure!(picture.key, "picture {n} changes the codec and is no key picture");
                self.viewer = Some((picture.codec, Viewer::new(picture.codec)?));
            }
            let (_, viewer) = self.viewer.as_mut().context("a viewer")?;
            let mut shown = Frame::default();
            let any = viewer
                .show(&picture.bitstream, &mut shown)
                .with_context(|| format!("picture {n}"))?;
            ensure!(any && (shown.width, shown.height) == (640, 480), "picture {n}");
            Ok(picture)
        }

        /// Pictures until one is `codec` from a graphics card.
        fn until_hardware(&mut self, codec: Codec) -> Result<()> {
            let begun = Instant::now();
            loop {
                let picture = self.picture()?;
                let hardware = matches!(self.encoder.backend, Backend::Hardware(_));
                if hardware && picture.codec == codec {
                    let named = self.encoder.label().contains("HEVC");
                    ensure!(named == (codec == Codec::Hevc), "{}", self.encoder.label());
                    return Ok(());
                }
                ensure!(picture.codec == Codec::H264, "HEVC from {}", self.encoder.label());
                ensure!(
                    begun.elapsed() < Duration::from_secs(90),
                    "no {codec:?}: still {}",
                    self.encoder.label()
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[test]
    #[ignore = "run for each card by the tests above"]
    fn switches() -> Result<()> {
        let (h264, _) = card()?;
        let choice = Choice::Only(h264);
        let mut show = Show {
            encoder: cpu_encoder(&scene((640, 480), 0), 1.0)?,
            viewer: None,
            next: 0,
        };
        show.picture()?;
        show.encoder.allow_hevc(true, choice)?;
        if !HevcDecoder::supported() {
            ensure!(!required(), "this PC's graphics card cannot decode HEVC");
            // Nothing to check HEVC with: H.264 of the same card.
            show.until_hardware(Codec::H264)?;
            eprintln!("no HEVC decoder here: {} instead", show.encoder.label());
            return Ok(());
        }
        show.until_hardware(Codec::Hevc)?;
        for _ in 0..20 {
            ensure!(show.picture()?.codec == Codec::Hevc, "HEVC goes on");
        }

        // A viewer without HEVC: the very next picture is for it.
        show.encoder.allow_hevc(false, choice)?;
        let picture = show.picture()?;
        ensure!(picture.key && picture.codec == Codec::H264, "{picture:?}");
        show.until_hardware(Codec::H264)?;
        let h264_label = show.encoder.label().to_owned();

        // It left: H.264 goes on until HEVC is ready.
        show.encoder.allow_hevc(true, choice)?;
        ensure!(show.picture()?.codec == Codec::H264, "no gap");
        show.until_hardware(Codec::Hevc)?;

        // HEVC fails: the picture is not lost, and the same card goes on.
        if let Backend::Hardware(run) = &mut show.encoder.backend {
            run.fail_after = Some(0);
        }
        let picture = show.picture()?;
        ensure!(picture.key && picture.codec == Codec::H264, "{picture:?}");
        show.until_hardware(Codec::H264)?;
        ensure!(show.encoder.label() == h264_label, "{}", show.encoder.label());
        eprintln!("{} pictures, none lost, now {h264_label}", show.next);
        Ok(())
    }

    /// Decodes `pictures` with `FFmpeg` (on the path), which may not complain.
    fn ffmpeg(name: &str, codec: Codec, pictures: &[Vec<u8>]) -> Result<Vec<Frame>> {
        let format = if codec == Codec::Hevc { "hevc" } else { "h264" };
        let folder = std::env::var_os("OVERLAN_PLAY_TEST_STREAMS")
            .map_or_else(std::env::temp_dir, std::path::PathBuf::from);
        let path = folder.join(format!("overlan-{}-{name}.{format}", card()?.0));
        std::fs::write(&path, pictures.concat())?;
        let output = Command::new("ffmpeg")
            .args(["-v", "error", "-f", format, "-i"])
            .arg(&path)
            .args([
                "-vf",
                "scale=in_color_matrix=bt601:in_range=tv:out_range=pc",
                "-fps_mode",
                "passthrough",
                "-pix_fmt",
                "bgr0",
                "-f",
                "rawvideo",
                "-",
            ])
            .output()
            .context("ffmpeg")?;
        let said = String::from_utf8_lossy(&output.stderr);
        ensure!(output.status.success() && said.is_empty(), "{name}: {said}");
        Ok(output
            .stdout
            .as_chunks::<4>()
            .0
            .chunks((SIZE.0 * SIZE.1) as usize)
            .map(|picture| Frame {
                width: SIZE.0,
                height: SIZE.1,
                pixels: picture
                    .iter()
                    .map(|p| u32::from_le_bytes(*p) & 0x00ff_ffff)
                    .collect(),
            })
            .collect())
    }

    /// A second opinion that needs no HEVC decoder of ours: `FFmpeg` decodes
    /// the card's streams without a complaint, also with three pictures lost
    /// before a repair. Needs `ffmpeg` on the path:
    /// `OVERLAN_PLAY_ENCODER=amf cargo test -p overlan-play --bins against_ffmpeg -- --ignored --nocapture`
    /// (`OVERLAN_PLAY_TEST_STREAMS`: a folder to keep the streams in).
    #[test]
    #[ignore = "needs FFmpeg and a named card"]
    fn against_ffmpeg() -> Result<()> {
        let (kind, _) = card()?;
        let open = |codec| -> Result<Box<dyn HardwareEncoder>> {
            Ok(match kind {
                Kind::Nvenc => Box::new(Nvenc::open(codec, SIZE, BPS, true)?),
                _ => Box::new(Amf::open(codec, SIZE, BPS, true)?),
            })
        };
        let source = scenes();
        let h264 = make(open(Codec::H264)?.as_mut(), &source, |_| Step::Nothing)?;
        let hevc = make(open(Codec::Hevc)?.as_mut(), &source, |_| Step::Nothing)?;
        compare(&source, &h264, &hevc, |stream| {
            ffmpeg("plain", stream.codec, &stream.pictures)
        })?;

        // A loss before a repair from each slot; the first takes a mark with it.
        let mut encoder = open(Codec::Hevc)?;
        ensure!(encoder.has_ltr(), "{} keeps no references", encoder.name());
        let repaired = make(encoder.as_mut(), &source[..80], |i| match i {
            8 => Step::Mark(0),
            21 | 40 => Step::Mark(1),
            23 => Step::Refer(0),
            63 => Step::Refer(1),
            _ => Step::Nothing,
        })?;
        let kept = |i: &usize| !(20..23).contains(i) && !(60..63).contains(i);
        let sent: Vec<Vec<u8>> = (0..80)
            .filter(kept)
            .map(|i| repaired.pictures[i].clone())
            .collect();
        let shown = ffmpeg("repaired", Codec::Hevc, &sent)?;
        ensure!(shown.len() == 74, "{} pictures", shown.len());
        for (i, shown) in (0..80).filter(kept).zip(&shown) {
            let quality = psnr(&source[i].pixels, &shown.pixels);
            if [19, 23, 24, 59, 63, 64].contains(&i) {
                eprintln!(
                    "picture {i}: {quality:.2} dB, {} bytes",
                    repaired.pictures[i].len()
                );
            }
            ensure!(quality > 24.0, "picture {i}: {quality:.2} dB");
        }
        Ok(())
    }
}
