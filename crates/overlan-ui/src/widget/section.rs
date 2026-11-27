//! Section headers, list titles, key-value rows and dividers.

use iced::widget::{row, space};
use iced::{Alignment, Element, Length};

use crate::theme::metrics::{TEXT_BASE, TEXT_CAPTION, TEXT_SMALL};
use crate::theme::{color, font};
use crate::widget::text::{body, small};

/// A section header: small uppercase semibold muted title, with an optional
/// action (typically a ghost [small button](crate::widget::button::Size::Small)
/// or a [link](crate::widget::button::link)) aligned to the right.
pub fn section_header<'a, Message: 'a>(
    title: &str,
    action: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut header = row![
        iced::widget::text(title.to_uppercase())
            .size(TEXT_CAPTION)
            .font(font::SEMIBOLD)
            .color(color::MUTED),
        space::horizontal(),
    ]
    .align_y(Alignment::Center)
    .width(Length::Fill);

    if let Some(action) = action {
        header = header.push(action);
    }
    header.into()
}

/// A list title such as `Online   2`: a label followed by a muted count.
pub fn list_title<'a, Message: 'a>(label: &str, count: usize) -> Element<'a, Message> {
    row![
        iced::widget::text(label.to_owned())
            .size(TEXT_BASE)
            .font(font::SEMIBOLD)
            .color(color::TEXT),
        iced::widget::text(count.to_string())
            .size(TEXT_SMALL)
            .color(color::MUTED),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

/// A key-value row: muted key on the left, `value` on the right.
pub fn key_value_with<'a, Message: 'a>(
    key: &str,
    value: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    row![
        small(key.to_owned()).color(color::MUTED),
        space::horizontal(),
        value.into()
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .into()
}

/// A key-value row with a text value.
pub fn key_value<'a, Message: 'a>(key: &str, value: &str) -> Element<'a, Message> {
    key_value_with(key, body(value.to_owned()).size(TEXT_SMALL))
}

/// A key-value row with a monospace value, for IP addresses and keys.
pub fn key_value_mono<'a, Message: 'a>(key: &str, value: &str) -> Element<'a, Message> {
    key_value_with(
        key,
        iced::widget::text(value.to_owned())
            .size(TEXT_SMALL)
            .font(font::MONO)
            .color(color::TEXT),
    )
}

/// A 1px horizontal rule in the border color.
pub fn divider<'a, Message: 'a>() -> Element<'a, Message> {
    iced::widget::container("")
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(|_theme| crate::style::container::filled(color::BORDER, 0.0))
        .into()
}
