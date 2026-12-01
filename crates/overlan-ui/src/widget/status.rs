//! Connection quality and the status dot.

use iced::widget::{Container, container};
use iced::{Color, Length};

use crate::style::container as shapes;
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

/// State shown by a [`status_dot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dot {
    /// Solid green: connected, good latency.
    Good,
    /// Solid amber: connected, medium latency.
    Mid,
    /// Solid red: connected, bad latency.
    Bad,
    /// Amber ring: connecting.
    Connecting,
    /// Grey ring: offline.
    Offline,
}

impl From<Quality> for Dot {
    fn from(quality: Quality) -> Self {
        match quality {
            Quality::Good => Self::Good,
            Quality::Mid => Self::Mid,
            Quality::Bad => Self::Bad,
        }
    }
}

impl Dot {
    /// Whether the dot is drawn as an outline instead of a filled disc.
    #[must_use]
    pub const fn is_ring(self) -> bool {
        matches!(self, Self::Connecting | Self::Offline)
    }

    /// The color of the dot.
    #[must_use]
    pub const fn color(self) -> Color {
        match self {
            Self::Good => color::SUCCESS,
            Self::Mid | Self::Connecting => color::WARN,
            Self::Bad => color::DANGER,
            Self::Offline => color::MUTED,
        }
    }
}

/// Diameter of the status dot, in pixels.
pub const DOT_SIZE: f32 = 8.0;

/// A small status dot: solid for good/mid/bad, a ring for connecting and
/// offline.
#[must_use]
pub fn status_dot<'a, Message: 'a>(dot: impl Into<Dot>) -> Container<'a, Message> {
    let dot = dot.into();
    let tone = dot.color();
    let radius = DOT_SIZE / 2.0;

    container("")
        .width(Length::Fixed(DOT_SIZE))
        .height(Length::Fixed(DOT_SIZE))
        .style(move |_theme| {
            if dot.is_ring() {
                shapes::ring(tone, 1.5, radius)
            } else {
                shapes::filled(tone, radius)
            }
        })
}

/// Four small bars standing for a round-trip time: all four in the
/// secondary color when it is good, fewer and tinted as it gets worse, none
/// lit while it is unknown.
pub fn signal_bars<'a, Message: 'a>(ping_ms: Option<u32>) -> iced::Element<'a, Message> {
    let (lit, tone) = match ping_ms.map(Quality::from_ping_ms) {
        None => (0, color::MUTED),
        Some(Quality::Good) => (4, color::SUCCESS),
        Some(Quality::Mid) => (2, color::WARN),
        Some(Quality::Bad) => (1, color::DANGER),
    };
    let mut bars = iced::widget::row![].spacing(1.5).align_y(iced::Alignment::End);
    for (index, height) in [4.0, 6.5, 9.0, 11.5].into_iter().enumerate() {
        let fill = if index < lit { tone } else { color::BORDER_STRONG };
        bars = bars.push(
            container("")
                .width(Length::Fixed(2.5))
                .height(Length::Fixed(height))
                .style(move |_theme| shapes::filled(fill, 1.0)),
        );
    }
    container(bars)
        .height(Length::Fixed(12.0))
        .align_y(iced::Alignment::End)
        .into()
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

    #[test]
    fn only_connecting_and_offline_are_rings() {
        assert!(Dot::Connecting.is_ring());
        assert!(Dot::Offline.is_ring());
        assert!(!Dot::Good.is_ring());
        assert_eq!(Dot::from(Quality::Bad), Dot::Bad);
    }
}
