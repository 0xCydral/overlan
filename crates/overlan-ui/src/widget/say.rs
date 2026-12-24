//! Text in the roles of the design, sized by [`Metrics`].
//!
//! Each returns stock [`Text`], so a color, a width or an alignment can
//! follow. Text that may not fit its column goes in
//! [`truncate`](crate::widget::truncate::truncate) instead.

use iced::Pixels;
use iced::widget::text::{IntoFragment, Text, Wrapping};

use crate::theme::metrics::Metrics;
use crate::theme::{color, font};

/// The title of a page or panel, on one line.
pub fn title<'a>(m: &Metrics, content: impl IntoFragment<'a>) -> Text<'a> {
    Text::new(content)
        .size(m.title)
        .line_height(Pixels(28.0))
        .font(font::BOLD)
        .color(color::TEXT)
        .wrapping(Wrapping::None)
}

/// The title of a section, or a value that leads its card.
pub fn lead<'a>(m: &Metrics, content: impl IntoFragment<'a>) -> Text<'a> {
    Text::new(content)
        .size(m.lead)
        .line_height(Pixels(22.0))
        .font(font::BOLD)
        .color(color::TEXT)
}

/// A name or a value: semibold, primary color.
pub fn strong<'a>(m: &Metrics, content: impl IntoFragment<'a>) -> Text<'a> {
    plain(m, content).font(font::SEMIBOLD).color(color::TEXT)
}

/// Text to read: a message, what someone plays.
pub fn plain<'a>(m: &Metrics, content: impl IntoFragment<'a>) -> Text<'a> {
    Text::new(content)
        .size(m.body)
        .line_height(Pixels(20.0))
        .color(color::TEXT_SOFT)
}

/// An explanation next to something else.
pub fn quiet<'a>(m: &Metrics, content: impl IntoFragment<'a>) -> Text<'a> {
    plain(m, content).color(color::TEXT_2)
}

/// A second line or a label over a value.
pub fn small<'a>(m: &Metrics, content: impl IntoFragment<'a>) -> Text<'a> {
    Text::new(content)
        .size(m.small)
        .line_height(Pixels(18.0))
        .color(color::TEXT_2)
}
