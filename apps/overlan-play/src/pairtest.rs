//! A test of the linked DS consoles without a window (`--pair-test`): runs
//! every console from a script of touches and buttons, as fast as the PC
//! allows, and prints fingerprints of every console's memory and picture.
//! Two runs fed the same script must print the same fingerprints, on any
//! PC, however busy: that is what lets every PC run every console.
//!
//! Script lines (`#` starts a comment):
//!
//! ```text
//! <frame> <console> touch <x> <y>   touch the bottom screen at (x, y)
//! <frame> <console> up              stop touching
//! <frame> <console> keys <mask>     hold these libretro buttons (0 = none)
//! <frame> shot <name>               save every console's picture as PNG
//! <frame> hash                      print the fingerprints
//! <frame> end                       stop
//! ```
//!
//! Options: `OVERLAN_PAIR_HASH_EVERY` (frames between fingerprints, 0 =
//! only when the script asks), `OVERLAN_PAIR_OUT` (where pictures go),
//! `OVERLAN_PAIR_CONSOLES` (how many consoles, 2 to 4; default 2),
//! `OVERLAN_PAIR_VIEW` (the console this PC watches, 1-based; default 1),
//! `OVERLAN_PAIR_WATCH_ALL` (set: every console keeps its picture, which
//! the fingerprints of the pictures need; by default only the watched
//! one's is kept, as in the game).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail};

use crate::libretro::host::{self, Frame};
use crate::libretro::pair::{self, DsPair};
use crate::pad::Pad;
use crate::pointer::Touch;

/// The DS picture: both screens, one above the other.
const SCREEN_W: f64 = 256.0;
const SCREEN_H: f64 = 192.0;

#[derive(Debug)]
enum Step {
    Touch(usize, i16, i16),
    Up(usize),
    Keys(usize, u16),
    Shot(String),
    Hash,
    End,
}

#[allow(clippy::too_many_lines)] // a linear test runner
pub(crate) fn run(
    core: &Path,
    game: &Path,
    system_dir: &Path,
    save_dir: &Path,
    options: BTreeMap<String, String>,
    script: &Path,
) -> Result<()> {
    let env_number = |name: &str, default: usize| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let consoles = env_number("OVERLAN_PAIR_CONSOLES", 2).clamp(2, pair::MAX_CONSOLES);
    let view = env_number("OVERLAN_PAIR_VIEW", 1);
    let steps = parse(
        &std::fs::read_to_string(script).context("cannot read the script")?,
        consoles,
    )?;
    let hash_every: u64 = std::env::var("OVERLAN_PAIR_HASH_EVERY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60);
    let out = std::env::var_os("OVERLAN_PAIR_OUT").map_or_else(|| PathBuf::from("."), PathBuf::from);
    let started = Instant::now();
    let mut ds = DsPair::start(&pair::Config {
        core: core.to_path_buf(),
        game: game.to_path_buf(),
        system_dir: system_dir.to_path_buf(),
        save_dir: save_dir.to_path_buf(),
        options,
        names: ["Jean", "Akira", "Mei", "Lars"][..consoles]
            .iter()
            .map(|&name| name.to_owned())
            .collect(),
        saves: vec![None; consoles],
        clock_ms: 1_797_519_845_000,
    })?;
    ds.set_view(view.saturating_sub(1));
    if std::env::var_os("OVERLAN_PAIR_WATCH_ALL").is_some() {
        ds.watch_all();
    }
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "started in {} ms", started.elapsed().as_millis())?;
    let mut pads = vec![Pad::default(); consoles];
    let mut touches = vec![Touch::default(); consoles];
    let mut steps = steps.into_iter().peekable();
    let mut frame: u64 = 0;
    let mut window = Instant::now();
    let started = Instant::now();
    loop {
        frame += 1;
        let mut hash = hash_every > 0 && frame.is_multiple_of(hash_every);
        let mut end = false;
        while let Some((at, _)) = steps.peek() {
            if *at > frame {
                break;
            }
            let Some((_, step)) = steps.next() else { break };
            match step {
                Step::Touch(console, x, y) => {
                    touches[console] = Touch { x, y, pressed: true };
                }
                Step::Up(console) => touches[console].pressed = false,
                Step::Keys(console, mask) => pads[console].buttons = mask,
                Step::Shot(name) => {
                    for (index, picture) in ds.pictures().iter().enumerate() {
                        let path = out.join(format!("{name}-{}.png", index + 1));
                        write_png(&path, picture)?;
                    }
                }
                Step::Hash => hash = true,
                Step::End => end = true,
            }
        }
        host::with(|h| {
            h.inputs = [Pad::default(); host::MAX_PORTS];
            for (port, pad) in pads.iter().enumerate() {
                h.inputs[port] = pair::pack_touch(*pad, touches[port]);
            }
            h.audio.clear();
        });
        ds.run();
        if hash {
            let prints = ds.fingerprints();
            let text: Vec<String> = prints
                .iter()
                .map(|(memory, picture)| format!("{memory:032x} {picture:032x}"))
                .collect();
            writeln!(stdout, "hash {frame} {}", text.join(" "))?;
        }
        if frame.is_multiple_of(600) {
            let elapsed = window.elapsed().as_secs_f64();
            writeln!(
                stdout,
                "speed {frame} {:.1} fps {}",
                600.0 / elapsed,
                ds.last_report().summary(consoles)
            )?;
            window = Instant::now();
        }
        if end {
            break;
        }
    }
    let elapsed = started.elapsed().as_secs_f64();
    #[allow(clippy::cast_precision_loss)] // frame counts are small
    let fps = frame as f64 / elapsed;
    writeln!(stdout, "done {frame} frames in {elapsed:.1} s ({fps:.1} fps)")?;
    Ok(())
}

fn parse(script: &str, consoles: usize) -> Result<Vec<(u64, Step)>> {
    let mut steps = Vec::new();
    for (number, line) in script.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let bad = || anyhow::anyhow!("line {}: cannot read `{line}`", number + 1);
        let frame: u64 = words.first().and_then(|w| w.parse().ok()).ok_or_else(bad)?;
        let console = |word: Option<&&str>| -> Result<usize> {
            let index: usize = word.and_then(|w| w.parse().ok()).ok_or_else(bad)?;
            if !(1..=consoles).contains(&index) {
                bail!("line {}: this test has consoles 1 to {consoles}", number + 1);
            }
            Ok(index - 1)
        };
        let step = match words.as_slice() {
            [_, "shot", name] => Step::Shot((*name).to_owned()),
            [_, "hash"] => Step::Hash,
            [_, "end"] => Step::End,
            [_, _, "up"] => Step::Up(console(words.get(1))?),
            [_, _, "keys", mask] => Step::Keys(console(words.get(1))?, mask.parse().map_err(|_| bad())?),
            [_, _, "touch", x, y] => {
                let x: f64 = x.parse().map_err(|_| bad())?;
                let y: f64 = y.parse().map_err(|_| bad())?;
                let (x, y) = to_pointer(x, y);
                Step::Touch(console(words.get(1))?, x, y)
            }
            _ => return Err(bad()),
        };
        steps.push((frame, step));
    }
    steps.sort_by_key(|(frame, _)| *frame);
    Ok(steps)
}

/// A point of the bottom screen in libretro pointer coordinates over the
/// whole picture (top screen above the bottom one).
fn to_pointer(x: f64, y: f64) -> (i16, i16) {
    #[allow(clippy::cast_possible_truncation)] // within -32767..=32767
    let scale = |pos: f64, len: f64| {
        (((pos + 0.5) / len).clamp(0.0, 1.0).mul_add(2.0, -1.0) * 32767.0).round() as i16
    };
    (scale(x, SCREEN_W), scale(SCREEN_H + y, SCREEN_H * 2.0))
}

/// Saves a picture as an uncompressed PNG.
fn write_png(path: &Path, frame: &Frame) -> Result<()> {
    let (width, height) = (frame.width as usize, frame.height as usize);
    if width == 0 || frame.pixels.len() < width * height {
        return Ok(());
    }
    let mut raw = Vec::with_capacity((width * 3 + 1) * height);
    for row in frame.pixels.chunks(width).take(height) {
        raw.push(0);
        for &p in row {
            #[allow(clippy::cast_possible_truncation)] // one byte of each colour
            raw.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
        }
    }
    // zlib with stored deflate blocks.
    let mut zlib = vec![0x78, 0x01];
    for (index, block) in raw.chunks(65_535).enumerate() {
        let last = index == raw.len().div_ceil(65_535) - 1;
        zlib.push(u8::from(last));
        #[allow(clippy::cast_possible_truncation)] // at most 65535
        let len = block.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &raw {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    #[allow(clippy::cast_possible_truncation)] // DS pictures are small
    {
        header.extend_from_slice(&(width as u32).to_be_bytes());
        header.extend_from_slice(&(height as u32).to_be_bytes());
    }
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut png, *b"IHDR", &header);
    chunk(&mut png, *b"IDAT", &zlib);
    chunk(&mut png, *b"IEND", &[]);
    std::fs::write(path, png).with_context(|| format!("cannot write {}", path.display()))
}

fn chunk(png: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    #[allow(clippy::cast_possible_truncation)] // chunks are small
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend_from_slice(&kind);
    png.extend_from_slice(data);
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in &png[start..] {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    png.extend_from_slice(&(!crc).to_be_bytes());
}
