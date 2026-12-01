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

/// The lowest and highest automatic scale of the base bitrate.
const AUTO_RANGE: (f64, f64) = (0.4, 1.8);
/// Losses closer than this count once.
const LOSS_GAP: Duration = Duration::from_secs(2);
/// No loss for this long: try a higher bitrate.
const CALM: Duration = Duration::from_secs(10);

/// The bitrate scale in effect.
#[derive(Debug)]
pub(crate) struct Rate {
    quality: Quality,
    /// Automatic mode's current scale.
    auto: f64,
    last_loss: Option<Instant>,
    last_change: Instant,
}

impl Rate {
    pub(crate) fn new(quality: Quality) -> Self {
        Self {
            quality,
            auto: 1.0,
            last_loss: None,
            last_change: Instant::now(),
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
            Quality::High => 1.8,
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
    fn fixed_qualities_ignore_losses() {
        let now = Instant::now();
        let mut rate = Rate::new(Quality::High);
        rate.loss(now);
        assert!((rate.scale(now) - 1.8).abs() < f64::EPSILON);
        assert_eq!(Rate::new(Quality::Low).send_every(), 2);
    }
}
