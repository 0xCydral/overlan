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
        self.count += 1;
        self.total += value;
        self.worst = self.worst.max(value);
    }

    /// Average and worst so far (`None` when empty).
    pub(crate) fn avg_max(&self) -> Option<(f64, f64)> {
        (self.count > 0).then(|| (self.total / f64::from(self.count), self.worst))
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
        let start = Instant::now();
        assert_eq!(kbps(1000, start, start + Duration::from_secs(1)), 8);
    }
}
