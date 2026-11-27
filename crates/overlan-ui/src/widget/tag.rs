//! Small status pill: a short label on a tinted background.

use iced::widget::container;
use iced::widget::text::Wrapping;
use iced::{Color, Element, Padding};

use crate::style::container as shapes;
use crate::theme::color;
use crate::theme::metrics::TEXT_CAPTION;

/// The tone of a [`tag`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    /// Neutral grey: plain facts.
    Neutral,
    /// Accent blue: informative.
    Accent,
    /// Green: healthy or active.
    Success,
    /// Amber: degraded.
    Warn,
    /// Red: failing.
    Danger,
}

impl Tone {
    /// The color of the label and of the tinted border and fill.
    #[must_use]
    pub const fn color(self) -> Color {
        match self {
            Self::Neutral => color::TEXT_2,
            Self::Accent => color::ACCENT,
            Self::Success => color::SUCCESS,
            Self::Warn => color::WARN,
            Self::Danger => color::DANGER_TEXT,
        }
    }
}

/// A single-line pill with `label` in the given [`Tone`].
///
/// Wrap it with [`crate::widget::tooltip::tip`] to explain it.
pub fn tag<'a, Message: 'a>(label: impl Into<String>, tone: Tone) -> Element<'a, Message> {
    let tone = tone.color();
    container(
        iced::widget::text(label.into())
            .size(TEXT_CAPTION - 1.0)
            .wrapping(Wrapping::None),
    )
    .padding(Padding::from([1.0, 7.0]))
    .style(move |_theme| shapes::tinted(tone, 9.0))
    .into()
}

#[cfg(test)]
mod tests {
    use super::Tone;

    #[test]
    fn tones_have_distinct_colors() {
        let tones = [
            Tone::Neutral,
            Tone::Accent,
            Tone::Success,
            Tone::Warn,
            Tone::Danger,
        ];
        for (i, a) in tones.iter().enumerate() {
            for b in &tones[i + 1..] {
                assert_ne!(a.color(), b.color());
            }
        }
    }
}
