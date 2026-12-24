//! A thin bar that shows how far some work is.

use iced::widget::{column, container, row, space};
use iced::{Element, Length};

use crate::style::container as shapes;
use crate::style::light::across;
use crate::theme::color;

/// Height of the bar.
const HEIGHT: f32 = 5.0;
/// The part of the bar that travels while the end is not known, in percent.
const TRAVELS: f32 = 30.0;
/// Seconds one crossing takes.
const CROSSING: f32 = 1.5;

/// Work that is `fraction` (0 to 1) done.
pub fn progress<'a, Message: 'a>(fraction: f32) -> Element<'a, Message> {
    bar(0.0, fraction.clamp(0.0, 1.0) * 100.0)
}

/// Work with no known end: a piece that crosses the bar. `seconds` is the
/// animation time, see [`crate::anim`].
pub fn waiting<'a, Message: 'a>(seconds: f32) -> Element<'a, Message> {
    let at = (seconds / CROSSING + 0.5).fract() * (100.0 + TRAVELS) - TRAVELS;
    let (from, to) = (at.max(0.0), (at + TRAVELS).min(100.0));
    bar(from, to - from)
}

/// A bar filled for `length` percent, starting at `from` percent.
fn bar<'a, Message: 'a>(from: f32, length: f32) -> Element<'a, Message> {
    // Tenths of a percent, as shares of the width.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let share = |percent: f32| (percent.max(0.0) * 10.0).round() as u16;
    let (before, filled) = (share(from), share(length));
    let after = 1000_u16.saturating_sub(before + filled);
    let gap = |part: u16| (part > 0).then(|| space().width(Length::FillPortion(part)));
    let fill = (filled > 0).then(|| {
        container(space())
            .width(Length::FillPortion(filled))
            .height(HEIGHT)
            .style(|_theme| container::Style {
                background: Some(across(color::TEXT_SOFT, color::PRIMARY_TOP)),
                ..shapes::filled(color::TEXT_SOFT, HEIGHT / 2.0)
            })
    });
    column![
        container(row![].push(gap(before)).push(fill).push(gap(after)))
            .width(Length::Fill)
            .height(HEIGHT)
            .style(|_theme| shapes::filled(color::white(0.07), HEIGHT / 2.0))
    ]
    .into()
}
