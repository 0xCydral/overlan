//! Keyboard keys.

use iced::widget::{container, row, text};
use iced::{Alignment, Element, Length, Padding};

use crate::style::light;
use crate::theme::metrics::{BORDER_WIDTH, TEXT_CAPTION};
use crate::theme::{color, font};

/// A keyboard shortcut, one keycap per word: `Ctrl K`.
pub fn kbd<'a, Message: 'a>(keys: &str) -> Element<'a, Message> {
    let look = light::key();
    let caps = keys.split_whitespace().map(|key| {
        container(
            text(key.to_owned())
                .size(TEXT_CAPTION)
                .font(font::SEMIBOLD)
                .color(color::TEXT_SOFT)
                .line_height(1.0),
        )
        .height(20)
        .padding(Padding::from([0.0, 5.0]))
        .align_y(Alignment::Center)
        .width(Length::Shrink)
        .style(move |_theme| container::Style {
            background: Some(light::lit(look.top, look.bottom, color::BLOCK_EDGE, 2.0, 20.0)),
            border: iced::Border {
                color: color::BLOCK_RING,
                width: BORDER_WIDTH,
                radius: look.radius.into(),
            },
            shadow: look.shadow,
            ..container::Style::default()
        })
        .into()
    });
    row(caps).spacing(3).align_y(Alignment::Center).into()
}
