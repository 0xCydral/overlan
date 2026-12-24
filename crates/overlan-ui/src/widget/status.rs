//! Connection quality.

use iced::Color;

use crate::theme::color;

/// Round-trip times below this are [`Quality::Good`], in milliseconds.
pub const PING_GOOD_BELOW_MS: u32 = 70;
/// Round-trip times below this (and not good) are [`Quality::Mid`], in
/// milliseconds.
pub const PING_MID_BELOW_MS: u32 = 150;

/// Quality of a connection, derived from its round-trip time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Quality {
    /// Below 70 ms.
    Good,
    /// 70 ms up to, but excluding, 150 ms.
    Mid,
    /// 150 ms and above.
    Bad,
}

impl Quality {
    /// Classifies a round-trip time in milliseconds.
    ///
    /// ```
    /// use overlan_ui::widget::status::Quality;
    ///
    /// assert_eq!(Quality::from_ping_ms(69), Quality::Good);
    /// assert_eq!(Quality::from_ping_ms(70), Quality::Mid);
    /// assert_eq!(Quality::from_ping_ms(150), Quality::Bad);
    /// ```
    #[must_use]
    pub const fn from_ping_ms(ms: u32) -> Self {
        if ms < PING_GOOD_BELOW_MS {
            Self::Good
        } else if ms < PING_MID_BELOW_MS {
            Self::Mid
        } else {
            Self::Bad
        }
    }

    /// The semantic color of the quality.
    #[must_use]
    pub const fn color(self) -> Color {
        match self {
            Self::Good => color::SUCCESS,
            Self::Mid => color::WARN,
            Self::Bad => color::DANGER,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_thresholds() {
        assert_eq!(Quality::from_ping_ms(0), Quality::Good);
        assert_eq!(Quality::from_ping_ms(69), Quality::Good);
        assert_eq!(Quality::from_ping_ms(70), Quality::Mid);
        assert_eq!(Quality::from_ping_ms(149), Quality::Mid);
        assert_eq!(Quality::from_ping_ms(150), Quality::Bad);
        assert_eq!(Quality::from_ping_ms(u32::MAX), Quality::Bad);
    }

    #[test]
    fn quality_colors_are_semantic() {
        assert_eq!(Quality::Good.color(), color::SUCCESS);
        assert_eq!(Quality::Mid.color(), color::WARN);
        assert_eq!(Quality::Bad.color(), color::DANGER);
    }
}
