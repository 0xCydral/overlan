//! Copyable values: an inline chip for short values and a box for long codes.

use iced::widget::text::Wrapping;
use iced::widget::{button, container, row};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::icon::Icon;
use crate::style::container as shapes;
use crate::theme::metrics::{RADIUS, TEXT_SMALL};
use crate::theme::{color, font};
use crate::widget::tooltip::{Position, tip};

/// Horizontal padding inside a [`copy_chip`], in pixels. Text placed above or
/// below a chip can use it to line up with the chip's value.
pub const CHIP_PADDING_X: f32 = 6.0;

/// A monospace value followed by a copy glyph, pressable as one target.
///
/// `tooltip` names the action ("Copy address"). The chip is as wide as its
/// content; it is meant for short values such as IP addresses.
pub fn copy_chip<'a, Message: Clone + 'a>(
    value: impl Into<String>,
    tooltip: impl Into<String>,
    on_press: Message,
) -> Element<'a, Message> {
    let content = row![
        iced::widget::text(value.into())
            .size(TEXT_SMALL + 0.5)
            .font(font::MONO)
            .wrapping(Wrapping::None),
        Icon::Copy.view(13.0, color::MUTED),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let chip = button(content)
        .padding(Padding::from([3.0, CHIP_PADDING_X]))
        .on_press(on_press)
        .style(|_theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: hovered.then_some(Background::Color(color::HOVER)),
                text_color: if hovered { color::TEXT } else { color::TEXT_2 },
                border: Border {
                    radius: RADIUS.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }
        });

    tip(chip, tooltip, Position::Bottom)
}

/// A bordered box with a long monospace `code` that wraps at any width.
pub fn code_box<'a, Message: 'a>(code: impl Into<String>) -> Element<'a, Message> {
    container(
        iced::widget::text(code.into())
            .size(TEXT_SMALL)
            .font(font::MONO)
            .wrapping(Wrapping::WordOrGlyph)
            .width(Length::Fill),
    )
    .padding(10)
    .width(Length::Fill)
    .style(shapes::card)
    .into()
}
