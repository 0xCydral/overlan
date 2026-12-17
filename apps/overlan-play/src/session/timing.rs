//! Keeping rollback games in step: how much to slow down when this game
//! runs ahead of the others, and how many frames of input delay the
//! connection and this PC call for.
//!
//! GGRS's own estimate of "frames ahead" is an integer of half the
//! difference, so a game up to almost two frames ahead is never slowed
//! down, and the other player rewinds that much more on every surprise.
//! Here the same measurements are smoothed instead, and the pace bends in
//! proportion.

/// How much of each new measurement the smoothed value takes.
const SMOOTHING: f64 = 0.05;
/// Below this many frames ahead the games count as in step (the
/// measurement itself wobbles by about this much).
const DEAD_ZONE: f64 = 0.3;
/// Slow-down per frame ahead (beyond the dead zone).
const GAIN: f64 = 0.05;
/// Never slow down more than this.
const MAX_SLOWDOWN: f64 = 0.12;

/// The smoothed number of frames this game runs ahead of the others.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Ahead {
    frames: Option<f64>,
}

impl Ahead {
    /// A new measurement: GGRS's `local_frames_behind` (how far the other
    /// game is ahead, as seen here) and `remote_frames_behind` (the same, as
    /// the other game sees it).
    pub(crate) fn measure(&mut self, local_behind: i32, remote_behind: i32) {
        let sample = f64::from(remote_behind - local_behind) / 2.0;
        self.frames = Some(match self.frames {
            Some(frames) => frames + (sample - frames) * SMOOTHING,
            None => sample,
        });
    }

    pub(crate) fn frames(self) -> f64 {
        self.frames.unwrap_or(0.0)
    }

    /// How much longer than usual the next frame should take.
    pub(crate) fn pace(self) -> f64 {
        let ahead = self.frames() - DEAD_ZONE;
        if ahead <= 0.0 {
            1.0
        } else {
            1.0 + (ahead * GAIN).min(MAX_SLOWDOWN)
        }
    }
}

/// Most frames of input delay ever used (GGRS predicts at most 8).
pub(crate) const MAX_DELAY: usize = 6;
/// Rewinds deeper than this are worth trading for a frame of delay.
const COMFORTABLE_REWIND: usize = 2;
/// The share of a frame's time rewinds may take (the rest is for drawing
/// and everything else).
const REWIND_BUDGET: f64 = 0.5;

/// The input delay the connection calls for.
///
/// `base` is the delay chosen for the console (never less), `ping_ms` the
/// round trip and `jitter_ms` how much it varies, `frame_ms` the length of
/// a frame and `frame_cost_ms` what running one frame (and saving it) costs
/// on this PC.
pub(crate) fn wanted_delay(
    base: usize,
    ping_ms: f64,
    jitter_ms: f64,
    frame_ms: f64,
    frame_cost_ms: f64,
) -> usize {
    let frame_ms = frame_ms.max(1.0);
    // The other player's buttons arrive this many frames after they were
    // pressed. GGRS's ping already counts both sides reading the network
    // once a frame.
    let late = (ping_ms / 2.0 + jitter_ms) / frame_ms;
    // Rewinds deeper than this PC can replay in time are not affordable.
    let affordable = if frame_cost_ms > 0.0 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few frames
        let frames = (frame_ms * REWIND_BUDGET / frame_cost_ms).floor().max(0.0) as usize;
        frames.saturating_sub(1)
    } else {
        COMFORTABLE_REWIND
    };
    let rewind = affordable.clamp(1, COMFORTABLE_REWIND);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few frames
    let late = late.round().max(0.0) as usize;
    late.saturating_sub(rewind).max(base).min(MAX_DELAY.max(base))
}

/// Frames this game still owes the others after GGRS said it runs ahead.
///
/// Sitting the frames out at once freezes the picture and drains the sound;
/// instead the debt is paid by running slower (as [`Ahead`] does) until it
/// is gone. A new recommendation replaces an older one, never adds to it.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Debt {
    frames: f64,
}

impl Debt {
    /// GGRS recommends sitting out `frames`.
    pub(crate) fn owe(&mut self, frames: u32) {
        self.frames = self.frames.max(f64::from(frames));
    }

    pub(crate) fn owed(self) -> bool {
        self.frames > 0.0
    }

    /// How much longer than usual the next frame should take.
    pub(crate) fn pace(self) -> f64 {
        if self.owed() { 1.0 + MAX_SLOWDOWN } else { 1.0 }
    }

    /// A frame ran at `pace`: what it took beyond a frame pays the debt.
    pub(crate) fn pay(&mut self, pace: f64) {
        self.frames = (self.frames - (pace - 1.0).max(0.0)).max(0.0);
    }
}

/// Raises the delay at once when the connection needs more, lowers it only
/// after `CALM_CHECKS` checks in a row that need less (each change is felt).
#[derive(Debug, Clone, Copy)]
pub(crate) struct DelayControl {
    pub(crate) delay: usize,
    calm: u32,
}

const CALM_CHECKS: u32 = 3;

impl DelayControl {
    pub(crate) fn new(delay: usize) -> Self {
        Self { delay, calm: 0 }
    }

    /// The delay to use after a check that wants `wanted`; `Some` when it
    /// changed.
    pub(crate) fn check(&mut self, wanted: usize) -> Option<usize> {
        if wanted > self.delay {
            self.calm = 0;
            self.delay += 1;
            return Some(self.delay);
        }
        if wanted < self.delay {
            self.calm += 1;
            if self.calm >= CALM_CHECKS {
                self.calm = 0;
                self.delay -= 1;
                return Some(self.delay);
            }
        } else {
            self.calm = 0;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_ahead_slows_down_in_proportion() {
        let mut ahead = Ahead::default();
        assert!((ahead.pace() - 1.0).abs() < f64::EPSILON);
        // One frame ahead: GGRS would not react (it truncates to 0).
        for _ in 0..200 {
            ahead.measure(-1, 1);
        }
        assert!((ahead.frames() - 1.0).abs() < 0.01);
        assert!(ahead.pace() > 1.02 && ahead.pace() < 1.05, "{}", ahead.pace());
        // Far ahead: capped.
        for _ in 0..400 {
            ahead.measure(-20, 20);
        }
        assert!((ahead.pace() - (1.0 + MAX_SLOWDOWN)).abs() < 1e-9);
        // Behind: never faster than normal.
        for _ in 0..400 {
            ahead.measure(3, -3);
        }
        assert!((ahead.pace() - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn the_delay_follows_the_ping() {
        let frame = 1000.0 / 60.0;
        // Home network and ordinary internet: the console's delay.
        assert_eq!(wanted_delay(2, 10.0, 1.0, frame, 1.0), 2);
        assert_eq!(wanted_delay(2, 60.0, 5.0, frame, 1.0), 2);
        assert_eq!(wanted_delay(2, 100.0, 5.0, frame, 1.0), 2);
        // Far away: more delay instead of deep rewinds.
        assert_eq!(wanted_delay(2, 150.0, 5.0, frame, 1.0), 3);
        assert_eq!(wanted_delay(2, 250.0, 10.0, frame, 1.0), 6);
        // Never above the cap, never below the console's.
        assert_eq!(wanted_delay(2, 900.0, 0.0, frame, 1.0), MAX_DELAY);
        assert_eq!(wanted_delay(3, 0.0, 0.0, frame, 1.0), 3);
    }

    #[test]
    fn a_slow_pc_takes_more_delay_than_a_fast_one() {
        let frame = 1000.0 / 60.0;
        let fast = wanted_delay(2, 120.0, 5.0, frame, 1.0);
        // Running a frame takes 6 ms: one rewound frame is all it affords.
        let slow = wanted_delay(2, 120.0, 5.0, frame, 6.0);
        assert!(slow > fast, "{slow} vs {fast}");
    }

    #[test]
    fn the_delay_rises_at_once_and_falls_slowly() {
        let mut control = DelayControl::new(2);
        assert_eq!(control.check(4), Some(3));
        assert_eq!(control.check(4), Some(4));
        assert_eq!(control.check(2), None);
        assert_eq!(control.check(2), None);
        assert_eq!(control.check(4), None);
        assert_eq!(control.check(2), None);
        assert_eq!(control.check(2), None);
        assert_eq!(control.check(2), Some(3));
    }

    #[test]
    fn a_wait_is_paid_by_running_slower_not_by_freezing() {
        let mut debt = Debt::default();
        assert!((debt.pace() - 1.0).abs() < f64::EPSILON);
        debt.owe(3);
        debt.owe(1); // a smaller, later advice does not add up
        let mut frames = 0;
        while debt.owed() {
            let pace = debt.pace();
            assert!(pace <= 1.0 + MAX_SLOWDOWN + f64::EPSILON);
            debt.pay(pace);
            frames += 1;
        }
        // Three frames at 12% slower: about 25 frames, half a second.
        assert!((24..=26).contains(&frames), "{frames}");
    }
}
