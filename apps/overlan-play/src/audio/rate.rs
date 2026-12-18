//! Resampling and dynamic rate control.
//!
//! The core makes sound at its own rate (32040 Hz, 44100 Hz, ...) in bursts
//! of one video frame; the device takes it at its rate, in small steady
//! pieces. The [`Resampler`] converts, and the [`RateControl`] bends its
//! ratio by a few thousandths (inaudible) so the queue between the two
//! neither runs dry nor grows: the same trick `RetroArch` uses.

/// How much the resampling rate may bend to steer the queue (0.5%).
pub(crate) const MAX_BEND: f64 = 0.005;
/// How much it may bend to catch up after a big pile-up (2.5%: a quarter of
/// a semitone, for a second or so).
const CATCH_UP_BEND: f64 = 0.025;
/// The queue is this much over its target to start catching up, and under
/// this to stop (milliseconds).
const CATCH_UP_START_MS: f64 = 40.0;
const CATCH_UP_STOP_MS: f64 = 15.0;
/// The queue is cut back (with fades) when this much over its target.
const PILE_UP_MS: f64 = 160.0;
/// The error that bends the rate by [`MAX_BEND`] (milliseconds).
const FULL_BEND_MS: f64 = 20.0;
/// How quickly the measured queue follows each look (per push).
const LEVEL_SMOOTHING: f64 = 0.1;
/// How quickly the bend follows what the controller wants (per push).
const BEND_SMOOTHING: f64 = 0.1;
/// How fast the slow trim learns, per push, as a share of the full bend at a
/// full error.
const TRIM_RATE: f64 = 0.004;

/// Margin above what the device pulls in one callback, in milliseconds: the
/// room for the game being late with a frame. It grows after every glitch
/// and shrinks again while the sound plays cleanly.
const MIN_MARGIN_MS: f64 = 3.0;
const START_MARGIN_MS: f64 = 5.0;
const MAX_MARGIN_MS: f64 = 60.0;
/// Sound later than this after the queue ran dry is a stall (milliseconds)...
const MAX_LATE_MS: f64 = 25.0;
/// ...and adds just this much to the margin.
const STALL_MARGIN_MS: f64 = 3.0;
/// Seconds of clean sound before the margin gives a little back.
const RELAX_AFTER_SECS: f64 = 8.0;
/// What a stream over a network keeps on top of its measured jitter, so a
/// block that comes right at the worst delay still finds sound playing
/// (milliseconds).
const LIVE_SAFETY_MS: f64 = 3.0;
/// What a break adds to the margin of a stream whose jitter is measured, and
/// the most those additions come to (milliseconds).
const LIVE_GLITCH_ADD_MS: f64 = 5.0;
const LIVE_GLITCH_MAX_MS: f64 = 10.0;
/// The most the rate bends to make a stream's queue longer when its jitter
/// grew (it must not run dry before the queue got there).
const GROW_BEND: f64 = 0.015;
/// The queue is this much under its target to start growing faster.
const GROW_START_MS: f64 = 6.0;

/// Steers the queue's length.
#[derive(Debug, Clone)]
pub(crate) struct RateControl {
    margin_ms: f64,
    /// The margin never relaxes below this (a stream over a network needs more
    /// than a game running here).
    floor_ms: f64,
    /// The queue's length, smoothed (milliseconds).
    level_ms: Option<f64>,
    bend: f64,
    /// The slow part of the bend: what it takes to cancel a steady drift
    /// between the game's clock and the device's.
    trim: f64,
    catching_up: bool,
    /// Sound pushed since the last glitch or relaxation (seconds).
    clean_secs: f64,
    /// How much jitter a stream over a network has (see [`Jitter`](super::jitter::Jitter)):
    /// the margin is then built on it, not only on what glitches taught.
    need_ms: Option<f64>,
}

impl Default for RateControl {
    fn default() -> Self {
        Self {
            margin_ms: START_MARGIN_MS,
            floor_ms: MIN_MARGIN_MS,
            level_ms: None,
            bend: 1.0,
            trim: 0.0,
            catching_up: false,
            clean_secs: 0.0,
            need_ms: None,
        }
    }
}

/// What the controller decided for one push.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Steer {
    /// Multiplies the resampling step: below 1 makes more sound (the queue
    /// is short), above 1 less.
    pub(crate) bend: f64,
    /// Milliseconds of the queue to drop right now (a pile-up), else 0.
    pub(crate) cut_ms: f64,
}

impl RateControl {
    /// The queue length to hold (measured just before a push, the lowest
    /// point of its saw tooth), given what the device takes per callback.
    pub(crate) fn target_ms(&self, callback_ms: f64) -> f64 {
        callback_ms + self.margin_ms()
    }

    /// The margin in use: built on the jitter measured when there is any (the
    /// glitches learnt since then add to it), else what glitches taught.
    pub(crate) fn margin_ms(&self) -> f64 {
        match self.need_ms {
            Some(need) => need + LIVE_SAFETY_MS + (self.margin_ms - self.floor_ms).max(0.0),
            None => self.margin_ms,
        }
    }

    /// Tells the jitter a stream over a network has now (milliseconds).
    pub(crate) fn set_live_need(&mut self, need_ms: f64) {
        if self.need_ms.is_none() {
            // Measured, not guessed, from here on: what glitches taught
            // before it was known is not carried over.
            self.margin_ms = self.floor_ms;
        }
        self.need_ms = Some(need_ms);
    }

    /// The queue to wait for after running dry, for a stream over a network
    /// (milliseconds, before the block that ends the wait).
    pub(crate) fn live_refill_ms(&self) -> f64 {
        self.need_ms.unwrap_or(0.0) / 2.0 + LIVE_SAFETY_MS
    }

    /// Whether the margin follows a measured jitter.
    pub(crate) fn is_live(&self) -> bool {
        self.need_ms.is_some()
    }

    /// Sets how low the margin may go, lifting it to that now.
    pub(crate) fn set_floor(&mut self, floor_ms: f64) {
        self.floor_ms = floor_ms.clamp(MIN_MARGIN_MS, MAX_MARGIN_MS);
        self.margin_ms = self.margin_ms.max(self.floor_ms);
    }

    /// Forgets what was measured (the sound stopped and starts again), keeping
    /// the margin that was learnt.
    pub(crate) fn restart(&mut self) {
        self.level_ms = None;
        self.bend = 1.0;
        self.catching_up = false;
    }

    /// The sound broke up although the game was running, and the next sound
    /// came `late_ms` after the queue ran empty: had the margin been that
    /// much longer (and a little more) there would have been no break.
    pub(crate) fn glitch(&mut self, late_ms: f64) {
        // Sound that came this much later is a stall, not jitter: no margin
        // would have saved it at a latency worth having.
        let add = if late_ms > MAX_LATE_MS {
            STALL_MARGIN_MS
        } else {
            late_ms.max(0.0) + 2.0
        };
        self.margin_ms = if self.need_ms.is_some() {
            // The jitter is measured: a break is a miss of that measure, worth
            // a little more, not a new guess.
            (self.margin_ms + add.min(LIVE_GLITCH_ADD_MS)).min(self.floor_ms + LIVE_GLITCH_MAX_MS)
        } else {
            (self.margin_ms + add).min(MAX_MARGIN_MS)
        };
        self.clean_secs = 0.0;
    }

    /// One push: `queue_ms` is the queue before it, `callback_ms` what the
    /// device pulls at a time, `block_ms` the length of the block pushed.
    pub(crate) fn steer(&mut self, queue_ms: f64, callback_ms: f64, block_ms: f64) -> Steer {
        self.clean_secs += block_ms / 1000.0;
        if self.clean_secs >= RELAX_AFTER_SECS {
            self.clean_secs = 0.0;
            self.margin_ms = (self.margin_ms * 0.9 - 0.3).max(self.floor_ms);
        }
        let target = self.target_ms(callback_ms);
        let level = match self.level_ms {
            // A queue that jumped (a stall, or a burst of frames run at once)
            // is believed at once; small changes are averaged.
            Some(level) if (queue_ms - level).abs() < 30.0 => level + (queue_ms - level) * LEVEL_SMOOTHING,
            _ => queue_ms,
        };
        self.level_ms = Some(level);
        let over = level - target;
        if over > CATCH_UP_START_MS {
            self.catching_up = true;
        } else if over < CATCH_UP_STOP_MS {
            self.catching_up = false;
        }
        let limit = if self.catching_up {
            CATCH_UP_BEND
        } else if self.need_ms.is_some() && over < -GROW_START_MS {
            // A stream whose jitter just grew must get its queue there
            // before the next late block does.
            GROW_BEND
        } else {
            MAX_BEND
        };
        // Short queue: bend below 1 (more sound out per sound in).
        let error = (over / FULL_BEND_MS).clamp(-1.0, 1.0);
        if !self.catching_up {
            self.trim = (self.trim + error * MAX_BEND * TRIM_RATE).clamp(-MAX_BEND, MAX_BEND);
        }
        let wanted = 1.0 + (self.trim + error * limit).clamp(-limit, limit);
        self.bend += (wanted - self.bend) * BEND_SMOOTHING;
        let cut_ms = if queue_ms > target + PILE_UP_MS {
            // Leave a little over the target: the bend takes it from there.
            queue_ms - target - 10.0
        } else {
            0.0
        };
        if cut_ms > 0.0 {
            self.level_ms = None;
            self.bend = 1.0;
        }
        Steer {
            bend: self.bend,
            cut_ms,
        }
    }
}

/// Stereo resampler with 4-point cubic (Catmull-Rom) interpolation, which
/// carries its position across blocks.
#[derive(Debug)]
pub(crate) struct Resampler {
    step: f64,
    /// Input frames: the last ones of the previous block, then the new block.
    frames: Vec<[f32; 2]>,
    /// Where the next output sample falls in `frames` (always at least 1: the
    /// interpolation looks one frame back).
    position: f64,
}

impl Resampler {
    pub(crate) fn new(in_rate: f64, out_rate: f64) -> Self {
        Self {
            step: in_rate.max(1.0) / out_rate.max(1.0),
            frames: vec![[0.0; 2]],
            position: 1.0,
        }
    }

    /// Resamples `samples` (interleaved stereo `i16`, scaled by a gain going
    /// from `gain.0` to `gain.1` over the block), stretching the output by
    /// `1 / bend`, and appends the result to `out`.
    pub(crate) fn process(&mut self, samples: &[i16], bend: f64, gain: (f32, f32), out: &mut Vec<f32>) {
        let count = samples.len() / 2;
        #[allow(clippy::cast_precision_loss)] // a few thousand frames at most
        let slope = (gain.1 - gain.0) / count.max(1) as f32;
        self.frames
            .extend(samples.as_chunks::<2>().0.iter().enumerate().map(|(i, &[l, r])| {
                #[allow(clippy::cast_precision_loss)] // a few thousand frames at most
                let g = (gain.0 + slope * i as f32) / 32768.0;
                [f32::from(l) * g, f32::from(r) * g]
            }));
        let step = self.step * bend;
        #[allow(clippy::cast_precision_loss)] // a few thousand frames at most
        let end = (self.frames.len() - 2) as f64;
        while self.position < end {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 1 <= position < end
            let index = self.position as usize;
            #[allow(clippy::cast_possible_truncation)] // a fraction in 0..1
            let t = (self.position - self.position.floor()) as f32;
            let [x0, x1, x2, x3] = [
                self.frames[index - 1],
                self.frames[index],
                self.frames[index + 1],
                self.frames[index + 2],
            ];
            for channel in 0..2 {
                out.push(cubic(x0[channel], x1[channel], x2[channel], x3[channel], t));
            }
            self.position += step;
        }
        // Keep the frame before the position and what follows.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a position in the block
        let used = (self.position as usize)
            .saturating_sub(1)
            .min(self.frames.len() - 1);
        self.frames.drain(..used);
        #[allow(clippy::cast_precision_loss)] // a few thousand frames at most
        {
            self.position -= used as f64;
        }
    }
}

/// Catmull-Rom spline through `x1` and `x2` at `t` in 0..1.
fn cubic(x0: f32, x1: f32, x2: f32, x3: f32, t: f32) -> f32 {
    x1 + 0.5 * t * (x2 - x0 + t * (2.0 * x0 - 5.0 * x1 + 4.0 * x2 - x3 + t * (3.0 * (x1 - x2) + x3 - x0)))
}

#[cfg(test)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)] // test signals
mod tests {
    use super::*;

    fn run(resampler: &mut Resampler, samples: &[i16], bend: f64) -> Vec<f32> {
        let mut out = Vec::new();
        resampler.process(samples, bend, (1.0, 1.0), &mut out);
        out
    }

    #[test]
    fn resampling_keeps_the_duration() {
        let mut resampler = Resampler::new(32_000.0, 48_000.0);
        let second = vec![1000i16; 32_000 * 2];
        let produced = run(&mut resampler, &second, 1.0).len() / 2;
        assert!((47_990..=48_010).contains(&produced), "{produced}");
        // In small blocks, as the game pushes them, it adds up the same.
        let mut resampler = Resampler::new(32_040.0, 48_000.0);
        let block = vec![1000i16; 534 * 2];
        let total: usize = (0..60).map(|_| run(&mut resampler, &block, 1.0).len() / 2).sum();
        let expected = 534.0 * 60.0 * 48_000.0 / 32_040.0;
        assert!((total as f64 - expected).abs() < 4.0, "{total} vs {expected}");
    }

    #[test]
    fn bending_changes_the_output_length() {
        let mut slow = Resampler::new(48_000.0, 48_000.0);
        let mut fast = Resampler::new(48_000.0, 48_000.0);
        let chunk = vec![0i16; 4800 * 2];
        let a = run(&mut slow, &chunk, 0.995);
        let b = run(&mut fast, &chunk, 1.005);
        assert!(a.len() > b.len());
        let ratio = a.len() as f64 / b.len() as f64;
        assert!((ratio - 1.01).abs() < 0.002, "{ratio}");
    }

    #[test]
    fn a_sine_passes_cleanly_and_a_constant_stays_constant() {
        let mut resampler = Resampler::new(44_100.0, 48_000.0);
        let sine: Vec<i16> = (0..44_100)
            .flat_map(|n| {
                let v = (f64::from(n) * 2.0 * std::f64::consts::PI * 1000.0 / 44_100.0).sin() * 16_000.0;
                [v as i16, v as i16]
            })
            .collect();
        let out = run(&mut resampler, &sine, 1.0);
        // The output starts on the first input frame, so it matches the ideal
        // 1 kHz sine at 48 kHz.
        let mut worst = 0.0f32;
        for n in 100..out.len() / 2 - 100 {
            let ideal = (n as f64 * 2.0 * std::f64::consts::PI * 1000.0 / 48_000.0).sin() as f32 * 0.488;
            worst = worst.max((out[2 * n] - ideal).abs());
        }
        assert!(worst < 0.02, "worst error {worst}");
        let mut resampler = Resampler::new(32_000.0, 48_000.0);
        let flat = run(&mut resampler, &vec![8192i16; 4000], 1.0);
        assert!(
            flat[200..flat.len() - 200]
                .iter()
                .all(|&s| (s - 0.25).abs() < 1e-4)
        );
    }

    #[test]
    fn gain_ramps_instead_of_stepping() {
        let mut resampler = Resampler::new(48_000.0, 48_000.0);
        let mut out = Vec::new();
        resampler.process(&vec![16_384i16; 960], 1.0, (0.0, 1.0), &mut out);
        let worst = out.windows(4).map(|w| (w[2] - w[0]).abs()).fold(0.0, f32::max);
        assert!(worst < 0.005, "{worst}");
        assert!(out[out.len() - 4] > 0.45);
    }

    /// A game thread pushing 60 frames a second and a device pulling steadily,
    /// the device's clock `drift` faster than the game's.
    fn simulate(drift: f64, seconds: usize, glitch_at: Option<usize>) -> (RateControl, Vec<f64>) {
        let (in_rate, out_rate) = (32_000.0f64, 48_000.0f64);
        let mut control = RateControl::default();
        let mut resampler = Resampler::new(in_rate, out_rate);
        let mut queue = 0.0f64; // frames at the output rate
        let block = vec![0i16; 2 * (in_rate / 60.0) as usize];
        let callback_ms = 5.0;
        let mut levels = Vec::new();
        for frame in 0..seconds * 60 {
            let queue_ms = queue * 1000.0 / out_rate;
            let steer = control.steer(queue_ms, callback_ms, 1000.0 / 60.0);
            if steer.cut_ms > 0.0 {
                queue -= steer.cut_ms * out_rate / 1000.0;
            }
            let mut out = Vec::new();
            resampler.process(&block, steer.bend, (1.0, 1.0), &mut out);
            queue += (out.len() / 2) as f64;
            // The device drains one video frame's worth of time.
            queue -= out_rate / 60.0 * (1.0 + drift);
            if Some(frame) == glitch_at {
                queue -= out_rate * 0.05; // the game stalled for 50 ms
            }
            queue = queue.max(0.0);
            levels.push(queue_ms);
        }
        (control, levels)
    }

    #[test]
    fn the_queue_settles_at_its_target_whatever_the_clock_drift() {
        for drift in [-0.003, -0.0005, 0.0, 0.0005, 0.003] {
            let (control, levels) = simulate(drift, 60, None);
            let target = control.target_ms(5.0);
            let tail = &levels[levels.len() - 600..];
            let mean = tail.iter().sum::<f64>() / tail.len() as f64;
            assert!(
                (mean - target).abs() < 6.0,
                "drift {drift}: mean {mean:.1} ms, target {target:.1} ms"
            );
            assert!(tail.iter().all(|&l| l > 0.0), "drift {drift}: ran dry");
        }
    }

    #[test]
    fn a_glitch_makes_room_and_clean_sound_gives_it_back() {
        let mut control = RateControl::default();
        let start = control.margin_ms();
        control.glitch(10.0);
        assert!(
            (control.margin_ms() - (start + 12.0)).abs() < 1e-9,
            "the margin covers what was late"
        );
        control.glitch(1000.0);
        assert!(
            control.margin_ms() <= start + 12.0 + MAX_LATE_MS + 2.0 + 1e-9,
            "one glitch adds a bounded amount"
        );
        for _ in 0..200 {
            control.glitch(30.0);
        }
        assert!((control.margin_ms() - MAX_MARGIN_MS).abs() < 1e-9, "capped");
        for _ in 0..(60 * 60 * 20) {
            control.steer(30.0, 5.0, 1000.0 / 60.0);
        }
        assert!((control.margin_ms() - MIN_MARGIN_MS).abs() < 1e-9, "relaxed back");
    }

    #[test]
    fn a_pile_up_is_cut_and_a_stall_does_not_run_away() {
        let mut control = RateControl::default();
        for _ in 0..10 {
            control.steer(10.0, 5.0, 16.7);
        }
        let steer = control.steer(400.0, 5.0, 16.7);
        assert!(steer.cut_ms > 200.0, "{steer:?}");
        // A moderate excess catches up faster than the normal bend, within
        // its own limit.
        let mut control = RateControl::default();
        let mut last = 1.0;
        for _ in 0..200 {
            last = control.steer(70.0, 5.0, 16.7).bend;
        }
        assert!(
            last > 1.0 + MAX_BEND && last <= 1.0 + CATCH_UP_BEND + 1e-9,
            "{last}"
        );
        // And the normal bend never exceeds its limit.
        let mut control = RateControl::default();
        for _ in 0..200 {
            let bend = control.steer(25.0, 5.0, 16.7).bend;
            assert!((bend - 1.0).abs() <= MAX_BEND + 1e-9, "{bend}");
        }
    }
}
