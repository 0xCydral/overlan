//! Bottom toolbar button: an icon above a label, with an optional badge.

use iced::widget::{button, column, container, stack};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::icon::Icon;
use crate::theme::color;
use crate::theme::metrics::{RADIUS, TEXT_CAPTION};
use crate::widget::badge::badge;

/// Height of a toolbar button, in pixels.
pub const HEIGHT: f32 = 50.0;

/// A toolbar button.
///
/// `active` highlights the current destination. `badge_count` shows an
/// unread badge over the top-right corner when it is `Some(n)` with `n > 0`.
/// The button takes the width its container gives it; put several in a
/// `row` with `Length::Fill` widths to share a toolbar evenly.
pub fn toolbar_button<'a, Message: Clone + 'a>(
    icon: Icon,
    label: &str,
    active: bool,
    badge_count: Option<u32>,
    on_press: Message,
) -> Element<'a, Message> {
    let tone = if active { color::ACCENT } else { color::TEXT_2 };

    let content = column![
        icon.view(18.0, tone),
        iced::widget::text(label.to_owned())
            .size(TEXT_CAPTION)
            .color(tone),
    ]
    .spacing(3)
    .align_x(Alignment::Center);

    let button = button(
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .center(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(HEIGHT))
    .padding(0)
    .on_press(on_press)
    .style(move |_theme, status| {
        let background = match status {
            button::Status::Hovered => Some(color::HOVER),
            button::Status::Pressed => Some(color::ACTIVE),
            _ if active => Some(color::ACCENT_SOFT),
            _ => None,
        };
        button::Style {
            background: background.map(Background::Color),
            text_color: tone,
            border: Border {
                radius: RADIUS.into(),
                ..Border::default()
            },
            ..button::Style::default()
        }
    });

    match badge_count.filter(|count| *count > 0) {
        None => button.into(),
        Some(count) => stack![
            button,
            container(badge(count))
                .width(Length::Fill)
                .padding(Padding::ZERO.top(5).right(10))
                .align_x(Alignment::End),
        ]
        .into(),
    }
}
