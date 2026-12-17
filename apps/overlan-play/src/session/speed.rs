//! How fast every player's game runs, so a group can tell at once whose PC
//! holds the game back.
//!
//! Each PC measures its own speed ([`Meter`]) and tells the others once a
//! second: over the room seat's `Alive` (rollback, shared screen, see
//! `overlan_lobby::FrameRate`) or the link cable's heartbeat. The host of a
//! room passes everyone's on to everyone. What arrived is kept in
//! [`Rates`]; the overlay shows [`SpeedView`]s.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use overlan_lobby::FrameRate;

/// How often a PC measures and tells its speed.
pub(crate) const REPORT_EVERY: Duration = Duration::from_secs(1);
/// A rate older than this is no longer shown (that player stopped telling).
const STALE_AFTER: Duration = Duration::from_secs(5);

/// Measures how many frames a second this PC's game manages on its own.
///
/// In a rollback game every PC runs at the pace of the slowest: the others
/// wait for it (they run slower while ahead, or stand still for its
/// buttons). Counting only frames would make every PC look as slow as the
/// weakest. The meter leaves out the time spent waiting on purpose, so a
/// PC that keeps up shows full speed and the one that does not stands out.
#[derive(Debug)]
pub(crate) struct Meter {
    since: Instant,
    frames: u32,
    /// Time this PC deliberately waited for the others.
    waited: Duration,
}

impl Meter {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            since: now,
            frames: 0,
            waited: Duration::ZERO,
        }
    }

    /// One tick of the frame clock: `ran` frames ran in a tick scheduled to
    /// last `slot` (the frame time stretched by the session's pace), the
    /// game's frame time being `frame_time`. When `waits` (the session
    /// waits for others), a tick that ran nothing and the stretch of a slow
    /// tick were spent waiting.
    pub(crate) fn tick(&mut self, ran: u32, slot: Duration, frame_time: Duration, waits: bool) {
        self.frames += ran;
        if waits {
            self.waited += if ran == 0 {
                slot
            } else {
                slot.saturating_sub(frame_time)
            };
        }
    }

    /// Starts over (the game was paused: that is not slowness).
    pub(crate) fn reset(&mut self, now: Instant) {
        *self = Self::new(now);
    }

    /// Every [`REPORT_EVERY`], the frames per second this PC managed, or
    /// `None` when no frame ran (not playing yet).
    #[allow(clippy::option_option)] // not due yet, or due with or without a rate
    pub(crate) fn sample(&mut self, now: Instant) -> Option<Option<f64>> {
        let elapsed = now.duration_since(self.since);
        if elapsed < REPORT_EVERY {
            return None;
        }
        let working = elapsed.saturating_sub(self.waited);
        let fps = (self.frames > 0 && working >= Duration::from_millis(1))
            .then(|| f64::from(self.frames) / working.as_secs_f64());
        self.reset(now);
        Some(fps)
    }
}

/// The other players' rates, as last heard.
#[derive(Debug, Default)]
pub(crate) struct Rates {
    heard: BTreeMap<u8, (FrameRate, Instant)>,
}

impl Rates {
    /// Keeps `rates` (anyone's but player `me`'s: this PC knows its own).
    pub(crate) fn hear(&mut self, rates: &[FrameRate], me: u8, now: Instant) {
        for rate in rates.iter().filter(|r| r.player != me) {
            self.heard.insert(rate.player, (*rate, now));
        }
    }

    /// Player `player`'s rate, if heard lately.
    pub(crate) fn get(&self, player: u8, now: Instant) -> Option<FrameRate> {
        self.heard
            .get(&player)
            .filter(|(_, at)| now.duration_since(*at) < STALE_AFTER)
            .map(|(rate, _)| *rate)
    }

    /// Forgets player `player` (they left).
    pub(crate) fn forget(&mut self, player: u8) {
        self.heard.remove(&player);
    }
}

/// How fast the game should run, from a rate or this PC's own figure.
pub(crate) fn nominal_of(rate: Option<FrameRate>, own: Option<FrameRate>) -> Option<f64> {
    rate.and_then(|r| r.nominal())
        .or_else(|| own.and_then(|r| r.nominal()))
}

/// One player's speed, as the overlay shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpeedView {
    /// 1-based player number.
    pub(crate) number: usize,
    pub(crate) name: String,
    /// This PC's player.
    pub(crate) me: bool,
    /// Whole frames per second (never above the normal rate), or `None`
    /// when unknown (the player runs an Overlan Play that does not tell).
    pub(crate) fps: Option<u16>,
    pub(crate) pace: Pace,
}

/// How a speed compares with the game's normal rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pace {
    /// At (or near) full speed, or the normal rate is not known.
    Full,
    /// Clearly below: under 90 %.
    Slow,
    /// Far below: under 70 %.
    VerySlow,
}

impl SpeedView {
    /// `fps` frames per second of a game meant to run at `nominal`.
    pub(crate) fn new(number: usize, name: &str, me: bool, fps: Option<f64>, nominal: Option<f64>) -> Self {
        let nominal = nominal.filter(|n| n.is_finite() && *n >= 1.0);
        let fps = fps.filter(|f| f.is_finite() && *f >= 0.0);
        let pace = match (fps, nominal) {
            (Some(fps), Some(nominal)) if fps < nominal * 0.7 => Pace::VerySlow,
            (Some(fps), Some(nominal)) if fps < nominal * 0.9 => Pace::Slow,
            _ => Pace::Full,
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a small positive rate
        let fps = fps.map(|fps| fps.min(nominal.unwrap_or(fps)).round().min(999.0) as u16);
        Self {
            number,
            name: name.to_owned(),
            me,
            fps,
            pace,
        }
    }

    /// From a rate heard (or `None`), with `own` as the fallback for the
    /// normal rate.
    pub(crate) fn heard(number: usize, name: &str, rate: Option<FrameRate>, own: Option<FrameRate>) -> Self {
        Self::new(number, name, false, rate.map(|r| r.fps()), nominal_of(rate, own))
    }

    /// This PC's own.
    pub(crate) fn own(number: usize, name: &str, own: Option<FrameRate>) -> Self {
        Self::new(number, name, true, own.map(|r| r.fps()), nominal_of(own, None))
    }
}

/// A player number as the wire carries it.
pub(crate) fn wire_number(number: usize) -> u8 {
    u8::try_from(number).unwrap_or(u8::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_nanos(16_666_667);

    #[test]
    fn a_pc_that_keeps_up_shows_full_speed_even_while_it_waits() {
        let start = Instant::now();
        let mut meter = Meter::new(start);
        // A second at 45 fps: 45 ticks ran a frame, 15 waited for the
        // others (rollback stall), each tick a frame long.
        for tick in 0..60 {
            let ran = u32::from(tick % 4 != 0);
            meter.tick(ran, FRAME, FRAME, true);
        }
        assert_eq!(meter.sample(start + Duration::from_millis(500)), None, "not yet");
        let fps = meter
            .sample(start + Duration::from_secs(1))
            .flatten()
            .unwrap_or_default();
        assert!((fps - 60.0).abs() < 0.5, "{fps}");
    }

    #[test]
    fn a_pc_that_cannot_keep_up_shows_its_own_speed() {
        let start = Instant::now();
        let mut meter = Meter::new(start);
        // Only 40 frames ran in a second, every tick ran one: no waiting.
        for _ in 0..40 {
            meter.tick(1, FRAME, FRAME, true);
        }
        let fps = meter.sample(start + Duration::from_secs(1)).flatten();
        assert_eq!(fps.map(f64::round), Some(40.0));
        // Running slower on purpose (paced while ahead) is waiting too.
        let mut meter = Meter::new(start);
        for _ in 0..45 {
            meter.tick(1, FRAME.mul_f64(4.0 / 3.0), FRAME, true);
        }
        let fps = meter.sample(start + Duration::from_secs(1)).flatten();
        assert!(fps.is_some_and(|f| (f - 60.0).abs() < 0.5), "{fps:?}");
        // A session that never waits (playing alone, sharing) counts every
        // tick as its own.
        let mut meter = Meter::new(start);
        for _ in 0..30 {
            meter.tick(0, FRAME, FRAME, false);
            meter.tick(1, FRAME, FRAME, false);
        }
        let fps = meter.sample(start + Duration::from_secs(1)).flatten();
        assert_eq!(fps.map(f64::round), Some(30.0));
        // Nothing ran: nothing to tell.
        let mut meter = Meter::new(start);
        meter.tick(0, FRAME, FRAME, true);
        assert_eq!(meter.sample(start + Duration::from_secs(1)), Some(None));
    }

    #[test]
    fn speeds_are_coloured_against_the_normal_rate() {
        let view = |fps| SpeedView::new(2, "Ana", false, fps, Some(60.1));
        assert_eq!(view(Some(60.0)).pace, Pace::Full);
        assert_eq!(view(Some(55.0)).pace, Pace::Full);
        assert_eq!(view(Some(53.0)).pace, Pace::Slow);
        assert_eq!(view(Some(43.0)).pace, Pace::Slow, "71 %");
        assert_eq!(view(Some(41.0)).pace, Pace::VerySlow);
        assert_eq!(view(None).pace, Pace::Full);
        assert_eq!(view(None).fps, None);
        assert_eq!(view(Some(61.4)).fps, Some(60), "never shown above normal");
        assert_eq!(view(Some(41.6)).fps, Some(42));
        let unknown = SpeedView::new(2, "Ana", false, Some(12.0), None);
        assert_eq!((unknown.fps, unknown.pace), (Some(12), Pace::Full));
    }

    #[test]
    fn rates_are_kept_until_they_go_stale() {
        let now = Instant::now();
        let mut rates = Rates::default();
        let heard = [FrameRate::new(1, 59.0, 60.0), FrameRate::new(2, 30.0, 60.0)];
        rates.hear(&heard, 2, now);
        assert_eq!(rates.get(1, now), Some(heard[0]));
        assert_eq!(
            rates.get(2, now),
            None,
            "this PC's own is never taken from others"
        );
        assert_eq!(rates.get(1, now + STALE_AFTER), None);
        rates.forget(1);
        assert_eq!(rates.get(1, now), None);
        let view = SpeedView::heard(3, "Bruno", Some(FrameRate::new(3, 40.0, 0.0)), Some(heard[0]));
        assert_eq!(
            view.pace,
            Pace::VerySlow,
            "the normal rate falls back to this PC's"
        );
    }
}
