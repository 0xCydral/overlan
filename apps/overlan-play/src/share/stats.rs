//! Figures of the shared screen, logged every few seconds: what tests
//! measure and what a bug report shows.

use std::time::{Duration, Instant};

/// How often the figures are logged.
pub(crate) const EVERY: Duration = Duration::from_secs(5);

/// A running average and maximum of durations.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Timing {
    count: u32,
    total: Duration,
    worst: Duration,
}

impl Timing {
    pub(crate) fn add(&mut self, took: Duration) {
        self.count += 1;
        self.total += took;
        self.worst = self.worst.max(took);
    }

    /// Average and worst, in milliseconds, for the log.
    pub(crate) fn show(&self) -> String {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        format!("{:.1}/{:.1}", ms(self.total / self.count.max(1)), ms(self.worst))
    }
}

/// A running average and maximum of plain numbers (milliseconds).
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Spread {
    count: u32,
    total: f64,
    worst: f64,
}

impl Spread {
    pub(crate) fn add(&mut self, value: f64) {
        // (Delays between two clocks can all be below zero.)
        self.worst = if self.count == 0 {
            value
        } else {
            self.worst.max(value)
        };
        self.count += 1;
        self.total += value;
    }

    /// Average and worst so far (`None` when empty).
    pub(crate) fn avg_max(&self) -> Option<(f64, f64)> {
        (self.count > 0).then(|| (self.total / f64::from(self.count), self.worst))
    }

    /// Average and worst of delays measured between two clocks that need not
    /// agree, as an estimate: what they are above the `quickest` one of the
    /// last seconds, plus half the round trip.
    pub(crate) fn estimate(&self, quickest: i32, ping_ms: u32) -> Option<(f64, f64)> {
        let above = |delay: f64| (delay - f64::from(quickest)).max(0.0) + f64::from(ping_ms) / 2.0;
        self.avg_max().map(|(avg, max)| (above(avg), above(max)))
    }

    pub(crate) fn show(&self) -> String {
        if self.count == 0 {
            return "-".to_owned();
        }
        format!("{:.0}/{:.0}", self.total / f64::from(self.count), self.worst)
    }
}

/// How often a viewer hands its counters to the window.
pub(crate) const PUBLISH_EVERY: Duration = Duration::from_millis(250);

/// Whether the figures started at `since` are due for the log.
pub(crate) fn due(since: Instant, now: Instant) -> bool {
    now.duration_since(since) >= EVERY
}

/// Kilobits a second of `bytes` over `since..now`.
pub(crate) fn kbps(bytes: u64, since: Instant, now: Instant) -> u64 {
    let seconds = now.duration_since(since).as_secs_f64().max(0.001);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let kbps = (bytes as f64 * 8.0 / 1000.0 / seconds) as u64;
    kbps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latency_shown_does_not_depend_on_the_clocks() {
        for shift in [-2000, 0, 2000] {
            let mut delays = Spread::default();
            for delay in [70, 80, 120] {
                delays.add(f64::from(delay + shift));
            }
            // The quickest took 60 ms by these clocks, and half a ping is 20.
            assert_eq!(delays.estimate(60 + shift, 40), Some((50.0, 80.0)), "{shift}");
        }
        assert_eq!(Spread::default().estimate(0, 40), None);
    }

    #[test]
    fn figures_add_up() {
        let mut timing = Timing::default();
        timing.add(Duration::from_millis(2));
        timing.add(Duration::from_millis(4));
        assert_eq!(timing.show(), "3.0/4.0");
        let mut spread = Spread::default();
        assert_eq!(spread.show(), "-");
        spread.add(10.0);
        spread.add(30.0);
        assert_eq!(spread.show(), "20/30");
        let mut below = Spread::default();
        below.add(-300.0);
        below.add(-280.0);
        assert_eq!(below.avg_max(), Some((-290.0, -280.0)));
        let start = Instant::now();
        assert_eq!(kbps(1000, start, start + Duration::from_secs(1)), 8);
    }
}
