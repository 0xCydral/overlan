//! Test knob `OVERLAN_PLAY_AUDIO_WAV=<path>`: writes what the sound device is
//! given (before the volume, so a muted test run still records the sound) to a
//! WAV file (32-bit float, stereo), and what was queued for it to
//! `<path>.in.wav`, to look for gaps and clicks in a run that nobody listens
//! to: whatever is silent in the first and not in the second is a break.
//!
//! The audio threads only store samples into a lock-free queue; a thread of
//! its own writes them out.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Samples (both channels) the queue to the writer holds: over a second.
const CAPACITY: usize = 1 << 17;
/// How often the writer looks.
const WRITE_EVERY: Duration = Duration::from_millis(20);

struct Tap {
    data: Box<[AtomicU32]>,
    write: AtomicUsize,
}

type Cell = OnceLock<Option<Tap>>;

/// What the device is given, and what went into the queue before it.
static OUT: Cell = OnceLock::new();
static IN: Cell = OnceLock::new();

/// Starts recording when the knob is set (once per process; later calls do
/// nothing).
pub(crate) fn start() {
    start_one(&OUT, "");
    start_one(&IN, ".in.wav");
}

fn start_one(cell: &'static Cell, suffix: &str) {
    cell.get_or_init(|| {
        let mut path = std::env::var_os("OVERLAN_PLAY_AUDIO_WAV")?;
        path.push(suffix);
        let mut file = File::create(&path).ok()?;
        write_header(&mut file, 0).ok()?;
        let tap = Tap {
            data: (0..CAPACITY).map(|_| AtomicU32::new(0)).collect(),
            write: AtomicUsize::new(0),
        };
        std::thread::Builder::new()
            .name("audio-wav".into())
            .spawn(move || writer(cell, file))
            .ok()?;
        Some(tap)
    });
}

/// Whether the recording is going on (the volume is then applied after it).
pub(crate) fn active() -> bool {
    OUT.get().is_some_and(Option::is_some)
}

/// Device thread: stores what was just rendered.
pub(crate) fn record(samples: &[f32]) {
    store(&OUT, samples);
}

/// Queue side: stores what is about to be queued.
pub(crate) fn record_input(samples: &[f32]) {
    store(&IN, samples);
}

fn store(cell: &Cell, samples: &[f32]) {
    let Some(Some(tap)) = cell.get() else {
        return;
    };
    let write = tap.write.load(Ordering::Relaxed);
    for (i, sample) in samples.iter().enumerate() {
        tap.data[write.wrapping_add(i) & (CAPACITY - 1)].store(sample.to_bits(), Ordering::Relaxed);
    }
    tap.write
        .store(write.wrapping_add(samples.len()), Ordering::Release);
}

fn writer(cell: &'static Cell, mut file: File) {
    let Some(Some(tap)) = cell.get() else {
        return;
    };
    let mut read = 0usize;
    let mut written = 0u64;
    let mut header_at = Instant::now();
    let mut bytes = Vec::new();
    loop {
        std::thread::sleep(WRITE_EVERY);
        let write = tap.write.load(Ordering::Acquire);
        let mut count = write.wrapping_sub(read);
        if count > CAPACITY {
            // Too far behind: the oldest was overwritten.
            read = write.wrapping_sub(CAPACITY);
            count = CAPACITY;
        }
        if count == 0 {
            continue;
        }
        bytes.clear();
        for i in 0..count {
            let bits = tap.data[read.wrapping_add(i) & (CAPACITY - 1)].load(Ordering::Relaxed);
            bytes.extend_from_slice(&bits.to_le_bytes());
        }
        read = write;
        if file.write_all(&bytes).is_err() {
            return;
        }
        written += bytes.len() as u64;
        if header_at.elapsed() >= Duration::from_millis(500) {
            header_at = Instant::now();
            // The header says how long the file is, in case the process is
            // killed (tests do that).
            let ok = file.seek(SeekFrom::Start(0)).is_ok()
                && write_header(&mut file, written).is_ok()
                && file.seek(SeekFrom::End(0)).is_ok();
            if !ok {
                return;
            }
        }
    }
}

/// A 48 kHz header (the rate of the devices tests run on).
fn write_header(file: &mut File, data_bytes: u64) -> std::io::Result<()> {
    const RATE: u32 = 48_000;
    let data = u32::try_from(data_bytes).unwrap_or(u32::MAX);
    let mut header = Vec::with_capacity(44);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&data.saturating_add(36).to_le_bytes());
    header.extend_from_slice(b"WAVEfmt ");
    header.extend_from_slice(&16u32.to_le_bytes());
    header.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
    header.extend_from_slice(&2u16.to_le_bytes());
    header.extend_from_slice(&RATE.to_le_bytes());
    header.extend_from_slice(&(RATE * 8).to_le_bytes());
    header.extend_from_slice(&8u16.to_le_bytes());
    header.extend_from_slice(&32u16.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data.to_le_bytes());
    file.write_all(&header)
}
