//! Skeleton placeholder block with a pulsing opacity.

use iced::Length;
use iced::widget::{Container, container};

use crate::anim;
use crate::style::container as shapes;
use crate::theme::color;
use crate::theme::metrics::RADIUS;

/// A flat placeholder block of `width` x `height`.
///
/// `seconds` is the animation time (see [`crate::anim`]); the block fades
/// between [`anim::PULSE_MIN`] and full opacity every [`anim::PULSE_PERIOD`]
/// seconds. It is a single flat color: no shimmer, no gradient.
#[must_use]
pub fn skeleton<'a, Message: 'a>(
    width: impl Into<Length>,
    height: impl Into<Length>,
    seconds: f32,
) -> Container<'a, Message> {
    let fill = color::with_alpha(color::ACTIVE, anim::pulse(seconds));

    container("")
        .width(width)
        .height(height)
        .style(move |_theme| shapes::filled(fill, RADIUS))
}
