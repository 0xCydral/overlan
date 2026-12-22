//! How good the shared picture is: a choice of the host, and in automatic
//! mode a bitrate that backs off when viewers lose pictures and climbs back
//! while they don't.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::i18n::{Key, t};

/// The host's choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Quality {
    /// Adapts to the network.
    #[default]
    Auto,
    High,
    Medium,
    /// Fewer bits and 30 pictures a second, for weak connections.
    Low,
}

impl Quality {
    pub(crate) const ALL: [Self; 4] = [Self::Auto, Self::High, Self::Medium, Self::Low];

    /// Name for the menu, in the language in use.
    pub(crate) fn label(self) -> &'static str {
        t(match self {
            Self::Auto => Key::QualityAuto,
            Self::High => Key::QualityHigh,
            Self::Medium => Key::QualityMedium,
            Self::Low => Key::QualityLow,
        })
    }
}

/// The lowest and highest automatic scale of the base bitrate.
const AUTO_RANGE: (f64, f64) = (0.4, MAX_SCALE);

/// The highest scale of the base bitrate any quality uses (the encoder is
/// set up for it, so the bitrate can always go back up in place).
pub(crate) const MAX_SCALE: f64 = 1.8;
/// Losses closer than this count once.
const LOSS_GAP: Duration = Duration::from_secs(2);
/// No loss for this long: try a higher bitrate.
const CALM: Duration = Duration::from_secs(10);

/// Loss (per thousand) a viewer reports when the connection is full rather
/// than merely lossy: back off.
const CONGESTED_LOSS: f64 = 80.0;
/// Pictures arriving this much later than the quickest ones: a queue is
/// building up on the way.
const CONGESTED_QUEUE_MS: u16 = 40;
/// After a sign of a full connection, extra parity and copies stay off this
/// long: they would only add to what the connection cannot carry.
const CONGESTION_HOLD: Duration = Duration::from_secs(3);
/// Loss (per thousand) and queueing that together mean a full connection
/// dropping what does not fit.
const FULL_LOSS: u16 = 20;
const FULL_QUEUE_MS: u16 = 20;
/// Queueing that holds the bitrate where it is, when a second report shows it
/// this soon after the first (a viewer reports every half second; one late
/// report by itself is jitter).
const LATE_QUEUE_MS: u16 = 15;
const LATE_AGAIN: Duration = Duration::from_millis(750);

/// About how many data fragments share one parity fragment, for the loss a
/// viewer reports (per thousand): more loss, more parity.
pub(crate) fn parity_group(loss_permille: u16) -> usize {
    match loss_permille {
        0..=2 => 10,
        3..=10 => 6,
        11..=30 => 4,
        31..=80 => 3,
        _ => 2,
    }
}

/// The bitrate scale in effect.
#[derive(Debug)]
pub(crate) struct Rate {
    quality: Quality,
    /// Automatic mode's current scale.
    auto: f64,
    last_loss: Option<Instant>,
    last_change: Instant,
    /// Loss the viewers report, smoothed (per thousand).
    loss_average: f64,
    /// Reports in a row that saw pictures queue up.
    queued_reports: u32,
    /// When a report last showed [`LATE_QUEUE_MS`].
    last_late: Option<Instant>,
    /// Until when the connection counts as full.
    congested_until: Option<Instant>,
}

impl Rate {
    pub(crate) fn new(quality: Quality) -> Self {
        Self {
            quality,
            auto: 1.0,
            last_loss: None,
            last_change: Instant::now(),
            loss_average: 0.0,
            queued_reports: 0,
            last_late: None,
            congested_until: None,
        }
    }

    pub(crate) fn quality(&self) -> Quality {
        self.quality
    }

    /// A viewer lost a picture.
    pub(crate) fn loss(&mut self, now: Instant) {
        if self.quality != Quality::Auto || self.last_loss.is_some_and(|t| now.duration_since(t) < LOSS_GAP) {
            return;
        }
        self.last_loss = Some(now);
        self.last_change = now;
        self.auto = (self.auto * 0.75).max(AUTO_RANGE.0);
    }

    /// A viewer's report: fragments lost per thousand and how much the
    /// pictures queue up on the way (see [`super::wire::Packet::Report`]).
    /// Heavy loss or a growing queue means the connection carries less than
    /// is sent: back off before pictures start to go missing.
    pub(crate) fn report(&mut self, loss_permille: u16, queued_ms: u16, now: Instant) {
        // One report covers half a second: a few pictures. Random loss is
        // for parity and repairs to deal with; only lasting heavy loss or a
        // queue that stays means the connection is full.
        self.loss_average += (f64::from(loss_permille) - self.loss_average) * 0.25;
        self.queued_reports = if queued_ms >= CONGESTED_QUEUE_MS {
            self.queued_reports + 1
        } else {
            0
        };
        // A full connection queues and then drops; random loss does not
        // queue. Only the first calls for sending less.
        let dropping = loss_permille >= FULL_LOSS && queued_ms >= FULL_QUEUE_MS;
        if dropping || queued_ms >= CONGESTED_QUEUE_MS {
            self.congested_until = Some(now + CONGESTION_HOLD);
        }
        // By time and not in a row: the reports of several viewers mix here.
        let late = queued_ms >= LATE_QUEUE_MS;
        let stays_late = late
            && self
                .last_late
                .is_some_and(|t| now.duration_since(t) <= LATE_AGAIN);
        if late {
            self.last_late = Some(now);
        }
        if dropping || self.loss_average >= CONGESTED_LOSS || self.queued_reports >= 2 {
            self.loss(now);
        } else if self.loss_average >= f64::from(FULL_LOSS) || stays_late {
            // Not calm: no climbing for now.
            self.last_change = now;
        }
    }

    /// Whether the connection looks full: then lost pieces are not sent
    /// again and parity stays at its minimum.
    pub(crate) fn congested(&self, now: Instant) -> bool {
        self.congested_until.is_some_and(|until| now < until)
    }

    /// The automatic scale now (for the log).
    pub(crate) fn current(&self) -> f64 {
        self.auto
    }

    /// The scale of the base bitrate to use now.
    pub(crate) fn scale(&mut self, now: Instant) -> f64 {
        match self.quality {
            Quality::Auto => {
                if now.duration_since(self.last_change) >= CALM && self.auto < AUTO_RANGE.1 {
                    self.last_change = now;
                    self.auto = (self.auto * 1.15).min(AUTO_RANGE.1);
                }
                // Steps of 5%, so tiny changes do not restart the encoder.
                (self.auto * 20.0).round() / 20.0
            }
            Quality::High => MAX_SCALE,
            Quality::Medium => 1.0,
            Quality::Low => 0.5,
        }
    }

    /// Send one picture out of this many.
    pub(crate) fn send_every(&self) -> u32 {
        if self.quality == Quality::Low { 2 } else { 1 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_backs_off_on_loss_and_recovers_when_calm() {
        let start = Instant::now();
        let mut rate = Rate::new(Quality::Auto);
        assert!((rate.scale(start) - 1.0).abs() < f64::EPSILON);
        rate.loss(start);
        rate.loss(start + Duration::from_millis(500)); // same burst
        assert!((rate.scale(start) - 0.75).abs() < 0.03);
        let later = start + CALM + Duration::from_secs(1);
        assert!(rate.scale(later) > 0.8);
        for step in 0..100 {
            rate.loss(start + LOSS_GAP * (step + 2));
        }
        assert!(rate.scale(start) >= AUTO_RANGE.0 - 0.03);
    }

    #[test]
    fn reports_of_a_full_connection_back_off_and_mere_loss_does_not() {
        let start = Instant::now();
        let mut rate = Rate::new(Quality::Auto);
        rate.report(10, 5, start);
        assert!((rate.scale(start) - 1.0).abs() < f64::EPSILON);
        rate.report(10, 60, start);
        assert!(
            (rate.scale(start) - 1.0).abs() < f64::EPSILON,
            "one report is not enough"
        );
        rate.report(10, 60, start);
        assert!(rate.scale(start) < 0.8);
        // Some loss keeps it from climbing back.
        let later = start + CALM + Duration::from_secs(1);
        rate.report(60, 0, later);
        rate.report(60, 0, later);
        assert!(rate.scale(later) < 0.8);
        assert!(parity_group(0) > parity_group(20));
        assert!(parity_group(20) > parity_group(200));
    }

    /// The scale after two minutes of `reports` (loss, queue; one for each
    /// viewer) every half second, on a rate that had dropped to its lowest.
    fn after_two_minutes<const N: usize>(reports: impl Fn(u64) -> [(u16, u16); N]) -> f64 {
        let start = Instant::now();
        let mut rate = Rate::new(Quality::Auto);
        rate.auto = AUTO_RANGE.0;
        for half in 0..240 {
            let now = start + Duration::from_millis(500 * half);
            for (loss, queued) in reports(half) {
                rate.report(loss, queued, now);
            }
            rate.scale(now);
        }
        rate.current()
    }

    #[test]
    fn a_jittery_or_slightly_lossy_link_still_climbs_back() {
        let jittery = after_two_minutes(|half| [(0, if half % 18 == 0 { 16 } else { 5 })]);
        assert!(jittery > 0.8, "one late report in nine seconds: {jittery}");
        let lossy = after_two_minutes(|_| [(12, 5)]);
        assert!(lossy > 0.8, "steady 1.2% loss: {lossy}");
        // A queue that stays holds it, also when another viewer has none.
        let queue = after_two_minutes(|_| [(0, 20), (0, 0)]);
        assert!(queue < 0.5, "a lasting queue: {queue}");
    }

    #[test]
    fn fixed_qualities_ignore_losses() {
        let now = Instant::now();
        let mut rate = Rate::new(Quality::High);
        rate.loss(now);
        assert!((rate.scale(now) - 1.8).abs() < f64::EPSILON);
        assert_eq!(Rate::new(Quality::Low).send_every(), 2);
    }

    #[test]
    fn only_loss_with_a_queue_counts_as_a_full_connection() {
        let start = Instant::now();
        let mut rate = Rate::new(Quality::Auto);
        // Random loss, no queue: repairs stay on, the bitrate stays.
        rate.report(100, 0, start);
        assert!(!rate.congested(start));
        assert!((rate.scale(start) - 1.0).abs() < f64::EPSILON);
        // Loss while pictures queue up: the connection is full.
        let later = start + Duration::from_secs(1);
        rate.report(60, 30, later);
        assert!(rate.congested(later));
        assert!(rate.scale(later) < 0.8);
        assert!(!rate.congested(later + CONGESTION_HOLD + Duration::from_millis(1)));
    }
}
