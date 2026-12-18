//! How late sound from a network comes, and how much queue that takes.
//!
//! A shared game's sound arrives in bursts (a video frame's worth at a time)
//! that the network delays by different amounts. The device plays at a steady
//! rate, so the queue before it must be long enough that even a late burst
//! finds sound still playing. How long that is cannot be read off the queue
//! itself (a queue that ran dry says only "not enough"), so each block is
//! compared with the clock instead.
//!
//! Sound that was played in a row on the sender plays in a row here: the
//! block that starts `cum` milliseconds into the stream should be there
//! `cum` milliseconds after the first one. Its lateness is how much later than
//! that it came: `late = (arrival - first arrival) - cum`. The least lateness
//! of the last few seconds is the "on time" reference (the network's best
//! case); what is above it is jitter. The queue needed is what the late ones
//! reach: a high quantile of that jitter, with older sound counting less
//! and less so a calm link lets the queue shrink again, slowly.
//!
//! The estimate is made from the receiver's clock only, so it works the same
//! for every codec and needs no help from the sender or a shared clock.

use std::collections::VecDeque;
use std::time::Instant;

/// Lateness is counted in whole milliseconds up to this one; later sound is
/// a stall, not jitter.
const BINS: usize = 64;
/// The share of the sound the queue must cover (high: a miss is a break).
const QUANTILE: f64 = 0.999;
/// Seconds after which an observation counts half as much.
const HALF_LIFE_SECS: f64 = 8.0;
/// The reference (least lateness) is the least over this many seconds. It is
/// long enough to hold the network's best moments and short enough to follow
/// a slow drift between the sender's clock and this one.
const REFERENCE_SECS: u64 = 6;
/// Observations needed before the estimate is used over [`INITIAL_MS`].
const MIN_OBSERVATIONS: f64 = 150.0;
/// Sound later than this is a stall (a game that hitched, a link that went
/// away), not jitter: no queue worth having covers it, and counting it would
/// keep the queue long for a minute after (milliseconds).
const STALL_MS: f64 = 60.0;
/// A stream's first seconds are not counted: a game that is starting up (or a
/// viewer joining) is late in ways that say nothing about the link.
const START_SECS: f64 = 3.0;
/// When not one block of this long came within [`LEVEL_SHIFT_MS`] of the
/// reference, the reference is stale and starts over.
const LEVEL_WINDOW: std::time::Duration = std::time::Duration::from_millis(300);
/// How far above the reference even the best block of a window may be before
/// the reference is stale (milliseconds): far above any jitter's spread.
const LEVEL_SHIFT_MS: f64 = 20.0;
/// What the stream is assumed to need until it has been heard for a while.
pub(crate) const INITIAL_MS: f64 = 30.0;

/// Measures the jitter of one stream.
#[derive(Debug)]
pub(crate) struct Jitter {
    /// When the stream's first block arrived, and the length of the sound
    /// before the next block (milliseconds).
    origin: Option<(Instant, f64)>,
    /// Least lateness per second, newest last: `(second, least)`.
    least: VecDeque<(u64, f64)>,
    /// The lateness of the last [`LEVEL_WINDOW`] as a sliding minimum (the
    /// front is the least of them).
    recent: VecDeque<(Instant, f64)>,
    /// Weight of the observations by whole milliseconds of jitter.
    bins: Box<[f64; BINS]>,
    weight: f64,
    last: Option<Instant>,
    /// Lateness of the last block above the reference (milliseconds).
    latest_ms: f64,
}

impl Default for Jitter {
    fn default() -> Self {
        Self {
            origin: None,
            least: VecDeque::new(),
            recent: VecDeque::new(),
            bins: Box::new([0.0; BINS]),
            weight: 0.0,
            last: None,
            latest_ms: 0.0,
        }
    }
}

impl Jitter {
    /// Starts the stream over: the clock reference and what it has seen of
    /// the last few seconds are dropped, the shape of the jitter kept.
    pub(crate) fn restart(&mut self) {
        self.origin = None;
        self.least.clear();
        self.recent.clear();
        self.last = None;
        self.latest_ms = 0.0;
    }

    /// A block of `block_ms` milliseconds of sound arrived `now`. Returns how
    /// much later than the best case it is (milliseconds).
    pub(crate) fn observe(&mut self, now: Instant, block_ms: f64) -> f64 {
        let (origin, cum_ms) = self.origin.get_or_insert((now, 0.0));
        let late = now.duration_since(*origin).as_secs_f64() * 1000.0 - *cum_ms;
        *cum_ms += block_ms;
        let second = now.duration_since(*origin).as_secs();
        match self.least.back_mut() {
            Some((s, least)) if *s == second => *least = least.min(late),
            _ => {
                self.least.push_back((second, late));
                while self
                    .least
                    .front()
                    .is_some_and(|&(s, _)| s + REFERENCE_SECS < second)
                {
                    self.least.pop_front();
                }
            }
        }
        // The least lateness of the last moments.
        while self.recent.back().is_some_and(|&(_, l)| l >= late) {
            self.recent.pop_back();
        }
        self.recent.push_back((now, late));
        while self
            .recent
            .front()
            .is_some_and(|&(t, _)| now.duration_since(t) > LEVEL_WINDOW)
        {
            self.recent.pop_front();
        }
        let mut reference = self.least.iter().map(|&(_, l)| l).fold(f64::INFINITY, f64::min);
        let floor = self.recent.front().map_or(late, |&(_, l)| l);
        if now.duration_since(*origin) >= LEVEL_WINDOW && floor > reference + LEVEL_SHIFT_MS {
            // Not one block of a good while came near the reference: the
            // sound's timeline moved (a gap in the stream, as a game or a
            // viewer starts up), the old best case is not the network's any
            // more. What came before cannot be waited for, so go on from here.
            self.least.clear();
            self.least.push_back((second, floor));
            reference = floor;
        }
        let jitter = (late - reference).max(0.0);
        // Older sound counts less.
        if let Some(last) = self.last.replace(now) {
            let gone = now.duration_since(last).as_secs_f64();
            let keep = (-gone * std::f64::consts::LN_2 / HALF_LIFE_SECS).exp();
            self.weight *= keep;
            for bin in &mut *self.bins {
                *bin *= keep;
            }
        }
        let started = now.duration_since(*origin).as_secs_f64() >= START_SECS;
        if started && jitter <= STALL_MS {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a small positive figure
            let at = (jitter as usize).min(BINS - 1);
            self.bins[at] += 1.0;
            self.weight += 1.0;
        }
        self.latest_ms = jitter;
        jitter
    }

    /// The jitter of the last block (see [`observe`](Self::observe)).
    #[cfg(test)]
    pub(crate) fn latest_ms(&self) -> f64 {
        self.latest_ms
    }

    /// The jitter that nearly all sound stays within (milliseconds).
    pub(crate) fn need_ms(&self) -> f64 {
        if self.weight < MIN_OBSERVATIONS {
            return INITIAL_MS;
        }
        let wanted = self.weight * QUANTILE;
        let mut seen = 0.0;
        for (ms, weight) in self.bins.iter().enumerate() {
            seen += weight;
            if seen >= wanted {
                // The top of the bin: the sound in it came this late.
                #[allow(clippy::cast_precision_loss)] // a bin number
                return ms as f64 + 1.0;
            }
        }
        f64::from(u8::try_from(BINS).unwrap_or(u8::MAX))
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)] // test figures
mod tests {
    use super::*;
    use std::time::Duration;

    /// A tiny deterministic generator (the tests need no randomness crate).
    struct Lcg(u64);
    impl Lcg {
        fn unit(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// Feeds `secs` seconds of 5 ms blocks, each late by `delay(second, i)`
    /// ms (the network's delay), sent in bursts of `burst` blocks.
    fn feed(
        jitter: &mut Jitter,
        start: Instant,
        from: f64,
        secs: f64,
        burst: usize,
        mut delay: impl FnMut(f64) -> f64,
    ) {
        let blocks = (secs * 200.0) as usize;
        let mut sent = 0.0;
        let mut i = 0;
        while i < blocks {
            // A burst leaves together at the end of the sound's time span.
            let at = from + (i + burst) as f64 * 5.0 / 1000.0;
            let wait = delay(at);
            for k in 0..burst.min(blocks - i) {
                let _ = k;
                jitter.observe(start + Duration::from_secs_f64(at + wait / 1000.0), 5.0);
                sent += 1.0;
            }
            i += burst;
        }
        assert!(sent > 0.0);
    }

    #[test]
    fn a_steady_stream_needs_nothing_but_its_burst() {
        let mut jitter = Jitter::default();
        let start = Instant::now();
        feed(&mut jitter, start, 0.0, 20.0, 3, |_| 30.0);
        // Blocks of a burst of three come together: the first is 10 ms
        // "late" against the last one's slot.
        let need = jitter.need_ms();
        assert!((10.0..=12.0).contains(&need), "{need}");
    }

    #[test]
    fn jitter_is_covered_and_a_calm_link_gives_it_back_slowly() {
        let mut jitter = Jitter::default();
        let start = Instant::now();
        let mut rng = Lcg(7);
        // 30 ms of delay and up to 20 ms more.
        feed(&mut jitter, start, 0.0, 20.0, 3, |_| 30.0 + rng.unit() * 20.0);
        let rough = jitter.need_ms();
        assert!((28.0..=34.0).contains(&rough), "{rough}");
        // Calm again: not gone after 3 seconds, gone after a minute and a half.
        feed(&mut jitter, start, 20.0, 3.0, 3, |_| 30.0);
        assert!(jitter.need_ms() > 25.0, "{}", jitter.need_ms());
        feed(&mut jitter, start, 23.0, 90.0, 3, |_| 30.0);
        assert!(jitter.need_ms() < 14.0, "{}", jitter.need_ms());
    }

    #[test]
    fn nothing_is_assumed_before_enough_has_been_heard() {
        let mut jitter = Jitter::default();
        assert_eq!(jitter.need_ms(), INITIAL_MS);
        let start = Instant::now();
        feed(&mut jitter, start, 0.0, 0.2, 1, |_| 30.0);
        assert_eq!(jitter.need_ms(), INITIAL_MS);
    }

    #[test]
    fn a_slow_clock_drift_does_not_look_like_jitter() {
        let mut jitter = Jitter::default();
        let start = Instant::now();
        // The sender's clock runs 0.05% slow: 0.5 ms of drift a second.
        feed(&mut jitter, start, 0.0, 60.0, 1, |at| 30.0 + at * 0.5);
        let need = jitter.need_ms();
        assert!(need < 8.0, "{need}");
    }

    #[test]
    fn a_stall_does_not_keep_the_queue_long_afterwards() {
        let mut jitter = Jitter::default();
        let start = Instant::now();
        feed(&mut jitter, start, 0.0, 10.0, 3, |_| 30.0);
        // The game hitches for 200 ms twice, and the sound is that much late.
        let mut at = 10.0;
        for _ in 0..2 {
            feed(&mut jitter, start, at, 0.5, 3, |_| 230.0);
            at += 0.5;
            feed(&mut jitter, start, at, 4.0, 3, |_| 30.0);
            at += 4.0;
        }
        let need = jitter.need_ms();
        assert!(need < 15.0, "{need}");
    }

    /// Sound the device holds ahead of the speakers, which a late block can still use.
    const DEVICE_CUSHION_MS: f64 = 6.0;

    /// A game that sends 16.7 ms of sound per frame in three blocks, over a
    /// link that delays each by `30 + 0..spread` ms (in order), into the queue
    /// the controller steers: returns (breaks after 12 s, mean queue in ms
    /// after 12 s).
    fn simulate_link(spread: f64, seconds: u64, seed: u64) -> (u32, f64) {
        simulate_start(spread, seconds, seed, 0.0, 12_000)
    }

    /// Like [`simulate_link`], but the sound's first block comes `hole_ms` before
    /// the rest (a viewer joining as the game starts: the stream has a gap right
    /// after its first block) and breaks count from `count_from` ms on.
    fn simulate_start(spread: f64, seconds: u64, seed: u64, hole_ms: f64, count_from: u64) -> (u32, f64) {
        use super::super::rate::RateControl;
        let mut rng = Lcg(seed);
        let start = Instant::now();
        // (arrival ms, block ms)
        let mut arrivals: Vec<(f64, f64)> = Vec::new();
        let mut last = 0.0f64;
        let mut frame = 0.0;
        while frame < seconds as f64 * 1000.0 {
            for block in [5.0, 5.0, 16.667 - 10.0] {
                let hole = if arrivals.is_empty() { 0.0 } else { hole_ms };
                let at = (frame + 16.667 + 30.0 + hole + rng.unit() * spread).max(last);
                last = at;
                arrivals.push((at, block));
            }
            frame += 16.667;
        }
        let mut jitter = Jitter::default();
        let mut control = RateControl::default();
        control.set_floor(2.0);
        let (mut queue, mut playing, mut breaks) = (0.0f64, false, 0u32);
        let (mut sum, mut n) = (0.0, 0u32);
        let mut next = 0;
        for ms in 0..seconds * 1000 {
            #[allow(clippy::cast_precision_loss)]
            let t = ms as f64;
            while next < arrivals.len() && arrivals[next].0 <= t {
                let (_, block) = arrivals[next];
                next += 1;
                let now = start + Duration::from_secs_f64(t / 1000.0);
                let late = jitter.observe(now, block);
                control.set_live_need(jitter.need_ms());
                let steer = control.steer(queue + late, 0.0, block);
                queue += block / steer.bend;
                if !playing && queue >= jitter.need_ms() / 2.0 + 3.0 + block {
                    playing = true;
                }
            }
            if playing {
                queue -= 1.0;
                // (The device holds a few milliseconds more than the queue.)
                if queue <= -DEVICE_CUSHION_MS {
                    queue = 0.0;
                    playing = false;
                    if ms > count_from {
                        breaks += 1;
                    }
                }
            }
            if ms > count_from {
                sum += queue;
                n += 1;
            }
        }
        (breaks, sum / f64::from(n.max(1)))
    }

    #[test]
    fn a_jittery_stream_plays_without_breaks_at_a_queue_that_follows_the_jitter() {
        let (breaks, calm) = simulate_link(2.0, 40, 11);
        assert_eq!(breaks, 0, "a calm link");
        assert!(calm < 30.0, "{calm}");
        for seed in [1, 2, 3] {
            let (breaks, rough) = simulate_link(25.0, 40, seed);
            assert!(breaks <= 1, "a rough link broke {breaks} times");
            assert!(
                rough > calm + 5.0 && rough < 70.0,
                "queue {rough} ms against {calm} ms calm"
            );
        }
    }
    #[test]
    fn a_gap_after_the_first_block_is_not_jitter() {
        let mut jitter = Jitter::default();
        let start = Instant::now();
        // The first block comes alone, and the rest of the sound 120 ms later
        // (the host was starting up): from then on it flows in real time.
        jitter.observe(start, 5.0);
        feed(&mut jitter, start, 0.125, 2.0, 3, |_| 30.0);
        // Judged against that first block, every later one looks 120 ms late
        // for as long as the reference remembers it (six seconds).
        assert!(jitter.latest_ms() < 11.0, "{}", jitter.latest_ms());
    }

    #[test]
    fn a_stream_that_starts_with_a_gap_plays_from_the_start_without_breaks() {
        for hole in [80.0, 120.0, 190.0] {
            for seed in [1, 2, 3] {
                // Breaks from the first second on (the gap itself is a few
                // hundred ms of sound that never existed).
                let (breaks, queue) = simulate_start(10.0, 30, seed, hole, 1_000);
                assert_eq!(breaks, 0, "gap {hole} ms, seed {seed}");
                assert!(queue > 5.0, "the queue holds something: {queue}");
            }
        }
    }

    #[test]
    fn a_gap_mid_stream_that_stays_moves_the_reference_too() {
        let mut jitter = Jitter::default();
        let start = Instant::now();
        feed(&mut jitter, start, 0.0, 10.0, 3, |_| 30.0);
        // The game hitches for 100 ms and the sound is 100 ms behind from then on.
        feed(&mut jitter, start, 10.0, 3.0, 3, |_| 130.0);
        assert!(jitter.latest_ms() < 11.0, "{}", jitter.latest_ms());
    }

    #[test]
    fn restarting_forgets_the_reference() {
        let mut jitter = Jitter::default();
        let start = Instant::now();
        feed(&mut jitter, start, 0.0, 10.0, 3, |_| 30.0);
        jitter.restart();
        // A pause of 5 s and the sound goes on: nothing counts as late.
        feed(&mut jitter, start, 15.0, 1.0, 3, |_| 30.0);
        assert!(jitter.latest_ms() < 11.0, "{}", jitter.latest_ms());
    }
}
