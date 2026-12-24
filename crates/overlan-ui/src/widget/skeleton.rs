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
    block(width, height, RADIUS, seconds)
}

/// A round [`skeleton`] of `size` pixels: where a face will be.
#[must_use]
pub fn disc<'a, Message: 'a>(size: f32, seconds: f32) -> Container<'a, Message> {
    block(size, size, size / 2.0, seconds)
}

/// A square [`skeleton`] of `size` pixels: where an icon or a tile will be.
#[must_use]
pub fn tile<'a, Message: 'a>(size: f32, seconds: f32) -> Container<'a, Message> {
    block(size, size, size / 4.0, seconds)
}

fn block<'a, Message: 'a>(
    width: impl Into<Length>,
    height: impl Into<Length>,
    radius: f32,
    seconds: f32,
) -> Container<'a, Message> {
    let fill = color::with_alpha(color::ACTIVE, anim::pulse(seconds));

    container("")
        .width(width)
        .height(height)
        .style(move |_theme| shapes::filled(fill, radius))
}
