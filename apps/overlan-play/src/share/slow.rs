//! Whether a viewer's PC keeps up with the stream it gets.
//!
//! The PC, not its connection: what counts is the time decoding takes, and
//! only while pictures arrive on time. A PC that turned out too slow is only
//! believed to be quick enough after a long calm, longer each time it was
//! wrong, so the host never swings between two streams for it.

use std::time::{Duration, Instant};

/// Decode times are judged over this long.
const WINDOW: Duration = Duration::from_secs(2);
/// Fewer pictures than this say nothing (a screen that stands still).
const FEWEST: u32 = 20;
/// Decoding a picture takes longer than this on average: too slow (60 a
/// second leave 16.7 ms for everything).
const SLOW: Duration = Duration::from_millis(11);
/// Shorter than this: there is room for a bigger picture.
const QUICK: Duration = Duration::from_millis(5);
/// A slow PC must be quick for this long, and at most this long.
const CALM: Duration = Duration::from_secs(60);
const MOST_CALM: Duration = Duration::from_secs(480);

/// How the PC is doing.
#[derive(Debug)]
pub(crate) struct Pace {
    slow: bool,
    /// The pictures of this window and the time they took.
    since: Option<Instant>,
    pictures: u32,
    spent: Duration,
    /// How long it has been quick, and how long it must be.
    calm: Duration,
    wait: Duration,
    /// It was slow before.
    relapse: bool,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            slow: false,
            since: None,
            pictures: 0,
            spent: Duration::ZERO,
            calm: Duration::ZERO,
            wait: CALM,
            relapse: false,
        }
    }
}

impl Pace {
    pub(crate) fn slow(&self) -> bool {
        self.slow
    }

    /// A picture took `took` to decode. `true` when that made the PC too slow
    /// or quick enough again (see [`Self::slow`]).
    pub(crate) fn decoded(&mut self, took: Duration, on_time: bool, now: Instant) -> bool {
        let since = *self.since.get_or_insert(now);
        self.pictures += 1;
        self.spent += took;
        let length = now.duration_since(since);
        if length < WINDOW {
            return false;
        }
        let (pictures, spent) = (self.pictures, self.spent);
        self.look_again();
        if pictures < FEWEST {
            return false;
        }
        let average = spent / pictures;
        if average >= QUICK {
            self.calm = Duration::ZERO;
            return average > SLOW && on_time && self.turn_slow();
        }
        // (A window with a pause in it counts as no more than it is.)
        self.calm += length.min(WINDOW * 2);
        if self.slow && self.calm >= self.wait {
            self.slow = false;
            self.relapse = true;
            return true;
        }
        false
    }

    /// Pictures pile up in front of the decoder. `true` as above.
    pub(crate) fn behind(&mut self, on_time: bool) -> bool {
        self.look_again();
        self.calm = Duration::ZERO;
        on_time && self.turn_slow()
    }

    /// Starts judging afresh: something about the decoding changed.
    pub(crate) fn look_again(&mut self) {
        self.since = None;
        self.pictures = 0;
        self.spent = Duration::ZERO;
    }

    fn turn_slow(&mut self) -> bool {
        if self.slow {
            return false;
        }
        self.slow = true;
        if std::mem::take(&mut self.relapse) {
            self.wait = (self.wait * 2).min(MOST_CALM);
        }
        true
    }

    /// Takes a verdict back: another way to decode is tried first.
    pub(crate) fn pardon(&mut self) {
        self.slow = false;
        self.look_again();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PC and its clock: pictures come 60 times a second.
    struct Pc {
        pace: Pace,
        now: Instant,
    }

    impl Pc {
        /// Decodes for `length` at `ms` a picture; when each change came.
        fn run(&mut self, length: Duration, ms: u64, on_time: bool) -> Vec<Duration> {
            let begun = self.now;
            let mut changes = Vec::new();
            while self.now.duration_since(begun) < length {
                self.now += Duration::from_micros(16_667);
                if self.pace.decoded(Duration::from_millis(ms), on_time, self.now) {
                    changes.push(self.now.duration_since(begun));
                }
            }
            changes
        }
    }

    fn pc() -> Pc {
        Pc {
            pace: Pace::default(),
            now: Instant::now(),
        }
    }

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn a_pc_that_takes_too_long_is_slow_within_seconds() {
        let mut pc = pc();
        assert_eq!(
            pc.run(MINUTE, 9, true),
            [] as [Duration; 0],
            "9 ms fit in a picture's time"
        );
        let changes = pc.run(MINUTE, 14, true);
        assert!(
            changes.len() == 1 && changes[0] < Duration::from_secs(5),
            "{changes:?}"
        );
        assert!(pc.pace.slow());
    }

    #[test]
    fn a_late_link_or_a_still_screen_is_not_a_slow_pc() {
        let mut pc = pc();
        assert_eq!(pc.run(MINUTE, 14, false), [] as [Duration; 0]);
        assert!(!pc.pace.behind(false));
        // One picture a second.
        for _ in 0..60 {
            pc.now += Duration::from_secs(1);
            assert!(!pc.pace.decoded(Duration::from_millis(30), true, pc.now));
        }
        assert!(pc.pace.behind(true), "pictures on time pile up");
        assert!(!pc.pace.behind(true), "said once");
    }

    #[test]
    fn it_is_quick_again_after_a_calm_minute_and_later_each_time() {
        let mut pc = pc();
        pc.pace.behind(true);
        // Neither quick nor slow: it stays.
        assert_eq!(pc.run(MINUTE * 5, 8, true), [] as [Duration; 0]);
        for minutes in [1, 2, 4, 8, 8] {
            // A slow spell in the middle starts the count again.
            assert_eq!(pc.run(MINUTE / 2, 2, true), [] as [Duration; 0]);
            pc.run(Duration::from_secs(3), 7, true);
            let changes = pc.run(MINUTE * 10, 2, true);
            assert_eq!(changes.len(), 1);
            let late = changes[0].saturating_sub(MINUTE * minutes);
            assert!(
                changes[0] + WINDOW >= MINUTE * minutes && late < WINDOW * 3,
                "{changes:?}"
            );
            assert!(!pc.pace.slow());
            assert_eq!(pc.run(Duration::from_secs(5), 20, true).len(), 1);
        }
    }

    #[test]
    fn a_pardon_does_not_count_as_a_time_it_was_slow() {
        let mut pc = pc();
        assert!(pc.pace.behind(true));
        pc.pace.pardon();
        assert!(!pc.pace.slow());
        assert_eq!(pc.run(Duration::from_secs(5), 20, true).len(), 1);
        assert_eq!(pc.pace.wait, CALM);
    }
}
