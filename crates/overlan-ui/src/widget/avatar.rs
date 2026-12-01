//! Avatars and keyboard keys.

use iced::widget::{container, space, stack, text};
use iced::{Alignment, Element, Length};

use crate::style::container as shapes;
use crate::theme::{color, font};

/// A person's initial in a neutral circle of `size` pixels. With
/// `online`, a small dot at the bottom right tells whether they are
/// connected (green) or not (nothing).
pub fn avatar<'a, Message: 'a>(
    name: &str,
    size: f32,
    online: Option<bool>,
    ring: iced::Color,
) -> Element<'a, Message> {
    let initial: String = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect());
    let circle = container(
        text(initial)
            .size((size * 0.45).round())
            .font(font::MEDIUM)
            .color(color::TEXT_2),
    )
    .width(size)
    .height(size)
    .center(size)
    .style(move |_theme| shapes::filled(color::ACTIVE, size / 2.0));
    let dot = (size * 0.36).round().max(7.0);
    let mark: Element<'a, Message> = match online {
        Some(true) => {
            container(
                container(space())
                    .width(dot)
                    .height(dot)
                    .style(move |_theme| container::Style {
                        background: Some(color::SUCCESS.into()),
                        border: iced::Border {
                            color: ring,
                            width: 2.0,
                            radius: (dot / 2.0).into(),
                        },
                        ..container::Style::default()
                    }),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::End)
            .align_y(Alignment::End)
            .into()
        }
        _ => space().into(),
    };
    let outer = size + 2.0;
    container(stack![container(circle).center(outer), mark])
        .width(outer)
        .height(outer)
        .into()
}

/// A keyboard key or shortcut ("Ctrl K").
pub fn kbd<'a, Message: 'a>(keys: impl Into<String>) -> Element<'a, Message> {
    container(text(keys.into()).size(10.5).color(color::MUTED))
        .padding([0.0, 4.0])
        .style(shapes::key)
        .into()
}
