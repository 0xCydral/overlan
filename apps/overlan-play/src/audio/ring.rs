//! The queue between the game (which pushes a frame's sound at a time) and
//! the sound device (which pulls a few milliseconds at a time).
//!
//! It is a lock-free single-producer, single-consumer ring: the device's
//! thread runs at a high priority and must never wait for the game's thread
//! (which, on a weak PC, may be preempted at any moment) to give a lock back.
//!
//! The consumer side ([`Player`]) also decides what the device hears when the
//! queue runs dry: the sound fades out instead of cutting to zero (a click),
//! stays silent until enough has been queued again, and fades back in.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Samples (both channels) the ring holds: a power of two, a few hundred
/// milliseconds at any usual rate.
const CAPACITY: usize = 1 << 17;
/// How long a fade takes, in stereo frames (about a millisecond).
const FADE: usize = 64;
/// How fast a held sound dies away once the queue is empty, per frame.
const RELEASE: f32 = 0.92;

/// The shared state: samples, and the figures the two sides tell each other.
#[derive(Debug)]
pub(crate) struct Ring {
    data: Box<[AtomicU32]>,
    /// Samples written so far (only the producer stores).
    write: AtomicUsize,
    /// Samples read so far (only the consumer stores).
    read: AtomicUsize,
    /// Samples the producer wants dropped (a pile-up; see [`Ring::skip`]).
    skip: AtomicUsize,
    /// Samples to gather after running dry before playing again.
    refill: AtomicUsize,
    /// Callbacks in which the queue ran dry (the silence that follows, a pause
    /// of the game for one, is not counted again).
    underruns: AtomicU64,
    /// Times the sound broke off (each one gap, however long).
    breaks: AtomicU64,
    /// Total breaks, never reset (the producer watches it).
    break_total: AtomicU64,
    /// When the last break began, in microseconds after `epoch` (plus one).
    break_micros: AtomicU64,
    epoch: Instant,
    /// Frames the device must be able to take at once without a glitch: what it
    /// asks for per callback (`usize::MAX`: not known yet; 0: it takes whatever
    /// there is).
    callback_frames: AtomicUsize,
    /// Microseconds of sound the device itself holds ahead of the speakers.
    device_micros: AtomicU32,
    /// The device stopped working (unplugged, or its stream failed).
    broken: AtomicBool,
    /// The volume the player applies at the very end, as `f32` bits: always
    /// 1.0 except while a test records the sound (see [`super::tap`]), which
    /// takes it before the volume.
    out_gain: AtomicU32,
}

impl Ring {
    pub(crate) fn new() -> Self {
        Self {
            data: (0..CAPACITY).map(|_| AtomicU32::new(0)).collect(),
            write: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
            skip: AtomicUsize::new(0),
            refill: AtomicUsize::new(0),
            underruns: AtomicU64::new(0),
            breaks: AtomicU64::new(0),
            break_total: AtomicU64::new(0),
            break_micros: AtomicU64::new(0),
            epoch: Instant::now(),
            callback_frames: AtomicUsize::new(usize::MAX),
            device_micros: AtomicU32::new(0),
            broken: AtomicBool::new(false),
            out_gain: AtomicU32::new(1.0f32.to_bits()),
        }
    }

    /// Samples (both channels) queued now.
    pub(crate) fn queued(&self) -> usize {
        self.write
            .load(Ordering::Acquire)
            .wrapping_sub(self.read.load(Ordering::Acquire))
    }

    /// Stereo frames queued, not counting what is already due to be dropped.
    pub(crate) fn queued_frames(&self) -> usize {
        self.queued().saturating_sub(self.skip.load(Ordering::Relaxed)) / 2
    }

    /// Producer: appends interleaved stereo samples (what does not fit is
    /// dropped: the consumer is far behind).
    pub(crate) fn push(&self, samples: &[f32]) {
        let write = self.write.load(Ordering::Relaxed);
        let read = self.read.load(Ordering::Acquire);
        let free = CAPACITY - write.wrapping_sub(read);
        let count = samples.len().min(free) & !1;
        for (i, sample) in samples[..count].iter().enumerate() {
            self.data[write.wrapping_add(i) & (CAPACITY - 1)].store(sample.to_bits(), Ordering::Relaxed);
        }
        self.write.store(write.wrapping_add(count), Ordering::Release);
    }

    /// Producer: asks the consumer to drop the oldest `samples` (with a fade
    /// on both sides of the cut, so it is a short dip instead of a click).
    pub(crate) fn skip(&self, samples: usize) {
        self.skip.fetch_add(samples & !1, Ordering::Relaxed);
    }

    /// Sets how many stereo frames to gather after running dry.
    pub(crate) fn set_refill(&self, frames: usize) {
        self.refill.store(frames, Ordering::Relaxed);
    }

    /// Callbacks short and breaks not yet taken (see [`take_trouble`](Self::take_trouble)).
    pub(crate) fn pending_trouble(&self) -> (u64, u64) {
        (
            self.underruns.load(Ordering::Relaxed),
            self.breaks.load(Ordering::Relaxed),
        )
    }

    /// Callbacks short and breaks since the last call.
    pub(crate) fn take_trouble(&self) -> (u64, u64) {
        (
            self.underruns.swap(0, Ordering::Relaxed),
            self.breaks.swap(0, Ordering::Relaxed),
        )
    }

    fn mark_break(&self) {
        let micros = u64::try_from(self.epoch.elapsed().as_micros()).unwrap_or(u64::MAX - 1);
        self.break_micros.store(micros + 1, Ordering::Relaxed);
    }

    /// How long ago the last break began.
    pub(crate) fn since_break(&self) -> Option<Duration> {
        let at = self.break_micros.load(Ordering::Relaxed).checked_sub(1)?;
        self.epoch.elapsed().checked_sub(Duration::from_micros(at))
    }

    /// Breaks since the start (the producer compares it with its last look).
    pub(crate) fn break_total(&self) -> u64 {
        self.break_total.load(Ordering::Relaxed)
    }

    /// See the field; `None` while not known.
    pub(crate) fn callback_frames(&self) -> Option<usize> {
        Some(self.callback_frames.load(Ordering::Relaxed)).filter(|&frames| frames != usize::MAX)
    }

    pub(crate) fn set_callback_frames(&self, frames: usize) {
        self.callback_frames.store(frames, Ordering::Relaxed);
    }

    /// Microseconds the device holds ahead of the speakers.
    pub(crate) fn device_micros(&self) -> u32 {
        self.device_micros.load(Ordering::Relaxed)
    }

    pub(crate) fn set_device_micros(&self, micros: u32) {
        self.device_micros.store(micros, Ordering::Relaxed);
    }

    pub(crate) fn set_out_gain(&self, gain: f32) {
        self.out_gain.store(gain.to_bits(), Ordering::Relaxed);
    }

    pub(crate) fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }

    pub(crate) fn set_broken(&self) {
        self.broken.store(true, Ordering::Relaxed);
    }

    /// Consumer: takes one stereo frame, if there is one.
    fn pop(&self, read: &mut usize, write: usize) -> Option<[f32; 2]> {
        if write.wrapping_sub(*read) < 2 {
            return None;
        }
        let at = |i: usize| {
            f32::from_bits(self.data[read.wrapping_add(i) & (CAPACITY - 1)].load(Ordering::Relaxed))
        };
        let frame = [at(0), at(1)];
        *read = read.wrapping_add(2);
        Some(frame)
    }
}

/// What the player is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Nothing was ever queued: silence is not a break.
    Idle,
    /// Playing the queue.
    Playing,
    /// The queue ran dry: silent until it holds `refill` again.
    Starved,
}

/// How much of a fade is left, as a gain: 1 at its start, 0 at its end.
#[allow(clippy::cast_precision_loss)] // at most FADE
fn fade_gain(left: usize) -> f32 {
    left as f32 / FADE as f32
}

/// The consumer: fills the device's buffers from the ring.
#[derive(Debug)]
pub(crate) struct Player {
    phase: Phase,
    /// The last frame played, held and faded out when the queue runs dry.
    tail: [f32; 2],
    /// Frames of fade-in left.
    fade_in: usize,
    /// A drop requested by the producer in progress: frames of fade-out left
    /// before it, then the samples to drop.
    cut: Option<(usize, usize)>,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            tail: [0.0; 2],
            fade_in: 0,
            cut: None,
        }
    }
}

impl Player {
    /// Fills `out` (interleaved stereo, a whole number of frames) from `ring`.
    pub(crate) fn render(&mut self, ring: &Ring, out: &mut [f32]) {
        let frames = out.len() / 2;
        let write = ring.write.load(Ordering::Acquire);
        let mut read = ring.read.load(Ordering::Relaxed);
        let queued = write.wrapping_sub(read) / 2;

        if self.cut.is_none() {
            let wanted = ring.skip.swap(0, Ordering::Relaxed);
            if wanted > 0 && self.phase == Phase::Playing {
                // Keep a little: never cut into what the device needs now.
                let drop = wanted.min(write.wrapping_sub(read).saturating_sub((frames + FADE) * 2)) & !1;
                if drop > 0 {
                    self.cut = Some((FADE, drop));
                }
            }
        }
        match self.phase {
            Phase::Idle if queued > 0 && queued >= frames.max(ring.refill.load(Ordering::Relaxed)) => {
                self.phase = Phase::Playing;
                self.fade_in = FADE;
            }
            Phase::Starved if queued >= frames.max(ring.refill.load(Ordering::Relaxed)) => {
                self.phase = Phase::Playing;
                self.fade_in = FADE;
            }
            _ => {}
        }
        let mut short = false;
        for frame in out.as_chunks_mut::<2>().0 {
            let sound = match self.phase {
                Phase::Idle => [0.0; 2],
                Phase::Starved => self.release(),
                Phase::Playing => {
                    if let Some(sound) = self.next(ring, &mut read, write) {
                        sound
                    } else {
                        short = true;
                        self.phase = Phase::Starved;
                        ring.breaks.fetch_add(1, Ordering::Relaxed);
                        ring.break_total.fetch_add(1, Ordering::Relaxed);
                        ring.mark_break();
                        self.release()
                    }
                }
            };
            frame.copy_from_slice(&sound);
        }
        if short {
            ring.underruns.fetch_add(1, Ordering::Relaxed);
        }
        ring.read.store(read, Ordering::Release);
        super::tap::record(out);
        let gain = f32::from_bits(ring.out_gain.load(Ordering::Relaxed));
        if gain.to_bits() != 1.0f32.to_bits() {
            for sample in out.iter_mut() {
                *sample *= gain;
            }
        }
    }

    /// The next frame to play, with fades applied.
    fn next(&mut self, ring: &Ring, read: &mut usize, write: usize) -> Option<[f32; 2]> {
        if let Some((0, drop)) = self.cut {
            // The fade-out is over: skip the sound to drop (if that much
            // is there) and come back in.
            let available = write.wrapping_sub(*read).saturating_sub(2);
            *read = read.wrapping_add(drop.min(available) & !1);
            self.cut = None;
            self.fade_in = FADE;
        }
        let mut frame = ring.pop(read, write)?;
        if let Some((left, _)) = &mut self.cut {
            let gain = fade_gain(*left);
            *left = left.saturating_sub(1);
            frame = [frame[0] * gain, frame[1] * gain];
        } else if self.fade_in > 0 {
            let gain = 1.0 - fade_gain(self.fade_in);
            self.fade_in -= 1;
            frame = [frame[0] * gain, frame[1] * gain];
        }
        self.tail = frame;
        Some(frame)
    }

    /// The last sound, dying away.
    fn release(&mut self) -> [f32; 2] {
        let out = self.tail;
        self.tail = [out[0] * RELEASE, out[1] * RELEASE];
        out
    }
}

#[cfg(test)]
#[allow(clippy::cast_possible_wrap)] // test figures
mod tests {
    use super::*;

    fn ramp(ring: &Ring, frames: usize, value: f32) {
        let block: Vec<f32> = vec![value; frames * 2];
        ring.push(&block);
    }

    #[test]
    fn plays_what_was_queued_and_stays_silent_before_any() {
        let ring = Ring::new();
        let mut player = Player::default();
        let mut out = vec![1.0; 64];
        player.render(&ring, &mut out);
        assert!(out.iter().all(|&s| s == 0.0));
        assert_eq!(
            ring.take_trouble(),
            (0, 0),
            "silence before any sound is no break"
        );
        ramp(&ring, 1000, 0.5);
        let mut out = vec![0.0; 2 * 512];
        player.render(&ring, &mut out);
        assert!(out[0].abs() < 0.01, "fades in");
        assert!((out[2 * 300] - 0.5).abs() < 1e-6);
        assert_eq!(ring.queued_frames(), 488);
    }

    #[test]
    fn running_dry_fades_instead_of_clicking_and_waits_to_refill() {
        let ring = Ring::new();
        ring.set_refill(400);
        let mut player = Player::default();
        ramp(&ring, 450, 0.8);
        let mut out = vec![0.0; 2 * 512];
        let (first, second) = out.split_at_mut(2 * 256);
        player.render(&ring, first);
        player.render(&ring, second);
        // 450 frames of sound, then a decay, never a step from 0.8 to 0.
        let step = |i: usize| (out[2 * i] - out[2 * (i - 1)]).abs();
        let worst = (1..512).map(step).fold(0.0, f32::max);
        assert!(worst < 0.25, "no click: biggest step {worst}");
        assert_eq!(ring.take_trouble(), (1, 1));
        let mut after = vec![1.0; 2 * 256];
        player.render(&ring, &mut after);
        assert!(after[2 * 255].abs() < 1e-3, "silent in the end");
        // 200 frames queued is not enough to restart (400 wanted).
        ramp(&ring, 200, 0.3);
        let mut out = vec![0.0; 2 * 64];
        player.render(&ring, &mut out);
        assert!(out.iter().all(|&s| s.abs() < 1e-3));
        assert_eq!(ring.take_trouble().1, 0, "still the same break");
        ramp(&ring, 300, 0.3);
        player.render(&ring, &mut out);
        assert!(out[2 * 63] > 0.0, "playing again, fading in");
    }

    #[test]
    fn a_pause_counts_as_one_break_however_long() {
        let ring = Ring::new();
        let mut player = Player::default();
        ramp(&ring, 300, 0.5);
        let mut out = vec![0.0; 2 * 256];
        for _ in 0..102 {
            player.render(&ring, &mut out);
        }
        assert_eq!(ring.take_trouble(), (1, 1));
    }

    #[test]
    fn a_pile_up_is_cut_with_fades() {
        let ring = Ring::new();
        let mut player = Player::default();
        ramp(&ring, 6000, 0.6);
        let mut out = vec![0.0; 2 * 256];
        player.render(&ring, &mut out); // starts playing
        ring.skip(2 * 3000);
        let mut quiet = 0usize;
        let mut worst = 0.0f32;
        let mut last = out[2 * 255];
        for _ in 0..4 {
            player.render(&ring, &mut out);
            for frame in out.as_chunks::<2>().0 {
                worst = worst.max((frame[0] - last).abs());
                last = frame[0];
                if frame[0] < 0.05 {
                    quiet += 1;
                }
            }
        }
        assert!(worst < 0.1, "a dip, not a step: {worst}");
        assert!(quiet > 0, "the cut dips to silence");
        // 3000 frames were dropped from 6000 - 256 - 4 * 256.
        assert!((ring.queued_frames() as i64 - (6000 - 256 - 1024 - 3000)).abs() <= 2 * FADE as i64);
    }

    #[test]
    fn the_ring_wraps_around() {
        let ring = Ring::new();
        let mut player = Player::default();
        let mut out = vec![0.0; 2 * 4096];
        for round in 0..100 {
            ramp(&ring, 4096, 0.25);
            player.render(&ring, &mut out);
            assert_eq!(ring.queued_frames(), 0, "round {round}");
        }
        assert_eq!(ring.take_trouble(), (0, 0));
    }
}
