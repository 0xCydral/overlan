//! When may a downloaded update be applied?
//!
//! Applying an update restarts the service and the app, which drops the
//! connection for a few seconds. Nobody should lose a game session to that,
//! so the service applies on its own only when nothing is going on. These
//! rules are pure: time is passed in, never read.

use std::time::{Duration, Instant};

use crate::Version;

/// How long the virtual adapter must stay quiet before an update is applied
/// without being asked.
pub const IDLE_BEFORE_APPLY: Duration = Duration::from_secs(30 * 60);

/// Traffic per minute (both directions) that counts as somebody using the
/// network. The adapter is never completely silent: Windows announces
/// itself with a few small broadcasts, which must not keep an update from
/// ever being applied.
pub const ACTIVE_BYTES_PER_MINUTE: u64 = 8 * 1024;

/// The measuring window of [`ActivityMeter`].
const WINDOW: Duration = Duration::from_secs(60);

/// How many times the same release may be launched before the service stops
/// trying by itself (an installer that keeps failing must not loop).
pub const MAX_ATTEMPTS: u32 = 3;

/// Tells for how long the adapter has been quiet.
#[derive(Debug, Clone, Copy)]
pub struct ActivityMeter {
    window_start: Instant,
    window_bytes: u64,
    last_active: Instant,
}

impl ActivityMeter {
    /// Starts measuring at `now`; the adapter counts as quiet since then.
    #[must_use]
    pub fn new(now: Instant) -> Self {
        Self {
            window_start: now,
            window_bytes: 0,
            last_active: now,
        }
    }

    /// Records `bytes` carried by the adapter at `now`.
    pub fn record(&mut self, bytes: usize, now: Instant) {
        if now.saturating_duration_since(self.window_start) >= WINDOW {
            self.window_start = now;
            self.window_bytes = 0;
        }
        self.window_bytes = self.window_bytes.saturating_add(bytes as u64);
        if self.window_bytes >= ACTIVE_BYTES_PER_MINUTE {
            self.last_active = now;
        }
    }

    /// How long the adapter has been quiet at `now`.
    #[must_use]
    pub fn idle_for(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.last_active)
    }
}

/// What the service knows when deciding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // independent facts, not a state machine
pub struct ApplyContext {
    /// A verified installer for a newer release is on disk.
    pub ready: bool,
    /// It was already on disk when the service started.
    pub found_at_startup: bool,
    /// A join is in progress: never interrupt it.
    pub joining: bool,
    /// How long the adapter has been quiet.
    pub idle_for: Duration,
    /// A game is open on this PC (Overlan Play), alone or online.
    pub game_open: bool,
    /// How many times this release was already launched.
    pub attempts: u32,
}

/// Whether the service should launch the installer now, unasked.
///
/// - never without a ready installer, during a join, or after
///   [`MAX_ATTEMPTS`] launches of the same release;
/// - never while a game is open on this PC;
/// - at once when the installer was left from before the start (typically
///   after a restart, when nobody is connected yet);
/// - otherwise after [`IDLE_BEFORE_APPLY`] of quiet on this PC's adapter.
///   Other members being online does not hold it back: in a group where
///   someone is always connected, updates would never be applied, and
///   then rooms refuse the outdated player.
#[must_use]
pub fn should_apply(context: &ApplyContext) -> bool {
    if !context.ready || context.joining || context.game_open || context.attempts >= MAX_ATTEMPTS {
        return false;
    }
    context.found_at_startup || context.idle_for >= IDLE_BEFORE_APPLY
}

/// The last release the service launched and how many times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attempt {
    /// The release.
    pub version: Version,
    /// Launches so far.
    pub count: u32,
}

impl Attempt {
    /// Parses the stored `"<version> <count>"`; anything else is `None`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (version, count) = text.trim().split_once(' ')?;
        Some(Self {
            version: Version::parse(version).ok()?,
            count: count.parse().ok()?,
        })
    }

    /// The text to store.
    #[must_use]
    pub fn to_text(self) -> String {
        format!("{} {}", self.version, self.count)
    }

    /// Launches of `version` recorded in `last`.
    #[must_use]
    pub fn count_for(last: Option<Self>, version: Version) -> u32 {
        last.filter(|a| a.version == version).map_or(0, |a| a.count)
    }

    /// The record after launching `version` once more.
    #[must_use]
    pub fn after_launch(last: Option<Self>, version: Version) -> Self {
        Self {
            version,
            count: Self::count_for(last, version).saturating_add(1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    fn context() -> ApplyContext {
        ApplyContext {
            ready: true,
            found_at_startup: false,
            joining: false,
            idle_for: Duration::ZERO,
            game_open: false,
            attempts: 0,
        }
    }

    #[test]
    fn never_while_a_game_is_open() {
        let mut c = context();
        c.idle_for = IDLE_BEFORE_APPLY * 4;
        c.game_open = true;
        assert!(!should_apply(&c));
        c.found_at_startup = true;
        assert!(!should_apply(&c));
        c.game_open = false;
        assert!(should_apply(&c));
    }

    #[test]
    fn waits_for_half_an_hour_of_quiet() {
        let mut c = context();
        c.idle_for = Duration::from_secs(30 * 60 - 1);
        assert!(!should_apply(&c));
        c.idle_for = IDLE_BEFORE_APPLY;
        assert!(should_apply(&c));
    }

    #[test]
    fn applies_at_once_when_the_installer_was_left_from_before_the_start() {
        let mut c = context();
        c.found_at_startup = true;
        assert!(should_apply(&c));
    }

    #[test]
    fn never_without_an_installer_or_during_a_join() {
        let mut c = context();
        c.idle_for = IDLE_BEFORE_APPLY * 10;
        c.found_at_startup = true;
        c.ready = false;
        assert!(!should_apply(&c));
        c.ready = true;
        c.joining = true;
        assert!(!should_apply(&c));
        c.joining = false;
        assert!(should_apply(&c));
    }

    #[test]
    fn stops_after_repeated_failed_launches() {
        let mut c = context();
        c.found_at_startup = true;
        c.attempts = MAX_ATTEMPTS - 1;
        assert!(should_apply(&c));
        c.attempts = MAX_ATTEMPTS;
        assert!(!should_apply(&c));
    }

    #[test]
    fn meter_starts_quiet_and_idle_time_grows() {
        let t0 = Instant::now();
        let meter = ActivityMeter::new(t0);
        assert_eq!(meter.idle_for(t0), Duration::ZERO);
        assert_eq!(meter.idle_for(t0 + 5 * MIN), 5 * MIN);
        // Time going backwards never panics.
        assert_eq!(meter.idle_for(t0), Duration::ZERO);
    }

    #[test]
    fn background_chatter_does_not_count_as_activity() {
        let t0 = Instant::now();
        let mut meter = ActivityMeter::new(t0);
        // A 200-byte broadcast every 10 seconds for 40 minutes.
        for i in 1..=240 {
            meter.record(200, t0 + Duration::from_secs(10 * i));
        }
        assert!(meter.idle_for(t0 + 40 * MIN) >= IDLE_BEFORE_APPLY);
    }

    #[test]
    fn real_traffic_resets_the_idle_time() {
        let t0 = Instant::now();
        let mut meter = ActivityMeter::new(t0);
        // 100 packets of 1 KiB within one minute: somebody is playing.
        for i in 0..100 {
            meter.record(1024, t0 + 20 * MIN + Duration::from_millis(100 * i));
        }
        let now = t0 + 20 * MIN + Duration::from_secs(10);
        assert!(meter.idle_for(now) < Duration::from_secs(11));
        assert!(meter.idle_for(t0 + 49 * MIN) < IDLE_BEFORE_APPLY);
        assert!(meter.idle_for(t0 + 51 * MIN) >= IDLE_BEFORE_APPLY);
    }

    #[test]
    fn a_new_window_forgets_the_previous_bytes() {
        let t0 = Instant::now();
        let mut meter = ActivityMeter::new(t0);
        // Just below the threshold, then again after the window ended.
        meter.record(6 * 1024, t0 + Duration::from_secs(10));
        meter.record(6 * 1024, t0 + Duration::from_secs(70));
        assert!(meter.idle_for(t0 + Duration::from_secs(80)) >= Duration::from_secs(80));
    }

    #[test]
    fn attempts_round_trip_and_count_per_release() {
        let v1 = Version::new(0, 2, 0);
        let v2 = Version::new(0, 3, 0);
        assert_eq!(Attempt::count_for(None, v1), 0);
        let first = Attempt::after_launch(None, v1);
        assert_eq!(first.count, 1);
        let second = Attempt::after_launch(Some(first), v1);
        assert_eq!(second.count, 2);
        assert_eq!(Attempt::count_for(Some(second), v1), 2);
        assert_eq!(
            Attempt::count_for(Some(second), v2),
            0,
            "another release starts fresh"
        );
        assert_eq!(Attempt::after_launch(Some(second), v2).count, 1);
        assert_eq!(Attempt::parse(&second.to_text()), Some(second));
        assert_eq!(Attempt::parse("garbage"), None);
        assert_eq!(Attempt::parse("0.2.0 x"), None);
        assert_eq!(Attempt::parse(""), None);
    }
}
