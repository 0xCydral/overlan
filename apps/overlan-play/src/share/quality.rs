//! How good the shared picture is: a choice of the host, and in automatic
//! mode a bitrate that backs off when viewers lose pictures and climbs back
//! while they don't.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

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

    /// Spanish name for the menu.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automática",
            Self::High => "Alta",
            Self::Medium => "Media",
            Self::Low => "Baja",
        }
    }
}

/// A viewer's report older than this no longer counts.
pub(crate) const REPORT_FRESH: Duration = Duration::from_secs(3);

/// The lowest and highest automatic scale of the base bitrate.
const AUTO_RANGE: (f64, f64) = (0.4, MAX_SCALE);

/// The highest scale of the base bitrate any quality uses (the encoder is
/// set up for it, so the bitrate can always go back up in place).
pub(crate) const MAX_SCALE: f64 = 1.8;
/// Losses closer than this count once.
const LOSS_GAP: Duration = Duration::from_secs(2);
/// No loss for this long: try a higher bitrate.
const CALM: Duration = Duration::from_secs(10);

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
    /// Until when the connection counts as full.
    congested_until: Option<Instant>,
}

impl Rate {
    pub(crate) fn new(quality: Quality) -> Self {
        Self::at(quality, Instant::now())
    }

    fn at(quality: Quality, now: Instant) -> Self {
        Self {
            quality,
            auto: 1.0,
            last_loss: None,
            last_change: now,
            loss_average: 0.0,
            queued_reports: 0,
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
        // Random loss without a queue is for parity and repairs; only loss
        // that comes with a growing queue means the link carries too much.
        if dropping || self.queued_reports >= 2 {
            self.loss(now);
        } else if self.loss_average >= 10.0 || queued_ms >= 15 {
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

/// Feedback belongs to a seat, not to the shared encoder. A returning
/// viewer starts fresh rather than inheriting a stale queue or loss burst.
#[cfg(feature = "nightly-streaming")]
#[derive(Debug, Default)]
pub(crate) struct ViewerRate {
    sample: Option<(Instant, Rate)>,
}

#[cfg(feature = "nightly-streaming")]
impl ViewerRate {
    fn observe(&mut self, now: Instant) -> &mut Rate {
        let (last, rate) = self
            .sample
            .get_or_insert_with(|| (now, Rate::at(Quality::Auto, now)));
        if now.duration_since(*last) >= REPORT_FRESH {
            *rate = Rate::at(Quality::Auto, now);
        }
        *last = now;
        rate
    }

    pub(crate) fn report(&mut self, loss: u16, queue: u16, now: Instant) {
        self.observe(now).report(loss, queue, now);
    }

    pub(crate) fn loss(&mut self, now: Instant) {
        self.observe(now).loss(now);
    }

    pub(crate) fn congested(&self, now: Instant) -> bool {
        self.sample.as_ref().is_some_and(|(_, rate)| rate.congested(now))
    }
}

#[cfg(feature = "nightly-streaming")]
impl Rate {
    /// One encode for everyone: use the tightest recent limit. With no
    /// feedback use the base bitrate, not the last departed viewer's cap.
    pub(crate) fn shared_scale<'a>(
        &mut self,
        viewers: impl IntoIterator<Item = &'a mut ViewerRate>,
        now: Instant,
    ) -> f64 {
        if self.quality != Quality::Auto {
            return self.scale(now);
        }
        self.auto = viewers
            .into_iter()
            .filter_map(|viewer| viewer.sample.as_mut())
            .filter(|(last, _)| now.duration_since(*last) < REPORT_FRESH)
            .map(|(_, rate)| rate.scale(now))
            .reduce(f64::min)
            .unwrap_or(1.0);
        self.auto
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(feature = "nightly-streaming")]
    fn interleaving_does_not_hide_a_queue_or_block_healthy_repairs() {
        let now = Instant::now();
        let mut shared = Rate::new(Quality::Auto);
        let mut slow = ViewerRate::default();
        let mut fast = ViewerRate::default();
        for _ in 0..2 {
            slow.report(0, 60, now);
            fast.report(0, 0, now);
        }
        assert!(slow.congested(now));
        assert!(!fast.congested(now));
        assert!(shared.shared_scale([&mut slow, &mut fast], now) < 0.8);
        for second in 1..=11 {
            let later = now + Duration::from_secs(second);
            slow.report(0, 0, later);
            fast.report(0, 0, later);
        }
        let later = now + Duration::from_secs(11);
        assert!(!slow.congested(later));
        assert!(shared.shared_scale([&mut slow, &mut fast], later) > 0.8);
    }

    #[test]
    #[cfg(feature = "nightly-streaming")]
    fn a_returning_viewer_starts_at_base_even_after_a_long_pause() {
        let now = Instant::now();
        let mut shared = Rate::new(Quality::Auto);
        let mut viewer = ViewerRate::default();
        viewer.loss(now);
        let later = now + CALM + REPORT_FRESH;
        assert!((shared.shared_scale([&mut viewer], later) - 1.0).abs() < f64::EPSILON);
        viewer.report(0, 0, later);
        assert!((shared.shared_scale([&mut viewer], later) - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    #[cfg(feature = "nightly-streaming")]
    fn expired_feedback_neither_caps_the_encoder_nor_carries_into_new_reports() {
        let now = Instant::now();
        let mut shared = Rate::new(Quality::Auto);
        let mut slow = ViewerRate::default();
        let mut fast = ViewerRate::default();
        slow.report(80, 50, now);
        assert!(shared.shared_scale([&mut slow], now) < 0.8);
        let later = now + REPORT_FRESH;
        fast.report(0, 0, later);
        assert!(shared.shared_scale([&mut slow, &mut fast], later) >= 1.0);
        assert!(!slow.congested(later));
        slow.report(0, 50, later);
        assert!(shared.shared_scale([&mut slow], later) >= 1.0);
        slow.loss(later);
        assert!(shared.shared_scale([&mut slow], later) < 0.8);
        for (quality, expected) in [
            (Quality::Low, 0.5),
            (Quality::Medium, 1.0),
            (Quality::High, MAX_SCALE),
        ] {
            let mut fixed = Rate::new(quality);
            assert!((fixed.shared_scale([&mut slow], later) - expected).abs() < f64::EPSILON);
        }
    }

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
        assert!(rate.scale(later) < 0.8);
        assert!(parity_group(0) > parity_group(20));
        assert!(parity_group(20) > parity_group(200));
    }

    #[test]
    fn sustained_random_loss_does_not_lower_the_picture_quality() {
        let start = Instant::now();
        let mut rate = Rate::new(Quality::Auto);
        for report in 0..10 {
            rate.report(180, 0, start + Duration::from_millis(report * 500));
        }
        assert!((rate.scale(start + Duration::from_secs(5)) - 1.0).abs() < f64::EPSILON);
        assert!(!rate.congested(start + Duration::from_secs(5)));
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
