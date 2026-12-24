//! Numbers with a unit, and the ping meter.

use iced::widget::{container, rich_text, row, space, span};
use iced::{Alignment, Color, Element, Length};

use crate::style::container as shapes;
use crate::style::light;
use crate::theme::metrics::Metrics;
use crate::theme::{color, font};
use crate::widget::status::PING_GOOD_BELOW_MS;

/// A number and its quieter, smaller unit on one baseline: `12 ms`.
pub fn quantity<'a, Message: 'a>(
    value: impl Into<String>,
    unit: impl Into<String>,
    size: f32,
    tone: Color,
) -> Element<'a, Message> {
    let unit_size = (size * if size > 30.0 { 0.45 } else { 0.86 }).round();
    let bold = size > 14.5;
    rich_text![
        span::<(), _>(value.into())
            .font(if bold { font::BOLD } else { font::SEMIBOLD })
            .color(tone),
        span(" ").size(size * 0.5),
        span(unit.into())
            .font(if bold { font::SEMIBOLD } else { font::BODY })
            .size(unit_size)
            .color(color::TEXT_2),
    ]
    .size(size)
    .wrapping(iced::widget::text::Wrapping::None)
    .into()
}

/// A small ruler of `width` pixels that fills up to 70 ms, where playing
/// stops being great.
pub fn meter<'a, Message: 'a>(ms: u32, width: f32) -> Element<'a, Message> {
    #[allow(clippy::cast_precision_loss)]
    let part = (ms as f32 / PING_GOOD_BELOW_MS as f32).clamp(0.06, 1.0);
    container(container(space()).width(width * part).height(4).style(|_theme| {
        iced::widget::container::Style {
            background: Some(light::across(color::METER_FROM, color::TEXT_SOFT)),
            border: iced::border::rounded(2),
            ..iced::widget::container::Style::default()
        }
    }))
    .width(width)
    .height(4)
    .style(|_theme| shapes::filled(color::white(0.07), 2.0))
    .into()
}

/// A ping for a table: the meter, then the number, lined up at the right.
pub fn ping<'a, Message: 'a>(m: &Metrics, ms: u32, meter_width: f32) -> Element<'a, Message> {
    row![
        meter(ms, meter_width),
        quantity(ms.to_string(), "ms", m.body, color::TEXT),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .width(Length::Shrink)
    .into()
}
