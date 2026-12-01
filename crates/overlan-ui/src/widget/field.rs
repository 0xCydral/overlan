//! Values the user can select and copy, choices and sliders.
//!
//! - [`selectable`]: a value (an address, a code, a path) drawn as plain text
//!   that can still be selected with the mouse and copied with Ctrl+C.
//! - [`select`]: a compact drop-down.
//! - [`filter`]: a drop-down with a muted label in front ("Console  All").
//! - [`slider`]: a thin slider.

use std::borrow::Borrow;

use iced::widget::{TextInput, container, pick_list, row, text, text_input};
use iced::{Alignment, Background, Border, Element, Length, Padding, Pixels, Shadow, Theme};

use crate::icon::Icon;
use crate::style::input as input_style;
use crate::theme::metrics::{BORDER_WIDTH, RADIUS, TEXT_BASE, TEXT_SMALL};
use crate::theme::{color, font};

/// Average advance of the monospace font, in ems.
const MONO_ADVANCE: f32 = 0.6;
/// Average advance of the text font, in ems (a generous estimate).
const TEXT_ADVANCE: f32 = 0.58;

/// A read-only value drawn as text that can be selected and copied.
///
/// `on_noop` is emitted while the user types into it and must change
/// nothing, so the value stays as it is. With `mono` the value uses the
/// monospace font, and its width is exact.
pub fn selectable<'a, Message: Clone + 'a>(
    value: &str,
    size: f32,
    mono: bool,
    on_noop: Message,
) -> TextInput<'a, Message> {
    let advance = if mono { MONO_ADVANCE } else { TEXT_ADVANCE };
    #[allow(clippy::cast_precision_loss)]
    let width = value.chars().count() as f32 * size * advance + 4.0;
    text_input("", value)
        .on_input(move |_| on_noop.clone())
        .size(size)
        .font(if mono { font::MONO } else { font::REGULAR })
        .padding(Padding::ZERO)
        .line_height(Pixels(size + 4.0))
        .width(Length::Fixed(width))
        .style(input_style::plain)
}

fn select_style(_theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let border = match status {
        pick_list::Status::Opened { .. } => color::PRIMARY,
        pick_list::Status::Hovered => color::BORDER_STRONGER,
        pick_list::Status::Active => color::BORDER_STRONG,
    };
    pick_list::Style {
        text_color: color::TEXT,
        placeholder_color: color::MUTED,
        handle_color: color::MUTED,
        background: Background::Color(color::RAISED),
        border: Border {
            color: border,
            width: BORDER_WIDTH,
            radius: RADIUS.into(),
        },
    }
}

fn bare_select_style(theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    pick_list::Style {
        background: Background::Color(iced::Color::TRANSPARENT),
        border: Border::default(),
        ..select_style(theme, status)
    }
}

fn menu_style(_theme: &Theme) -> iced::overlay::menu::Style {
    iced::overlay::menu::Style {
        background: Background::Color(color::RAISED),
        border: Border {
            color: color::BORDER_STRONG,
            width: BORDER_WIDTH,
            radius: RADIUS.into(),
        },
        text_color: color::TEXT_2,
        selected_text_color: color::TEXT,
        selected_background: Background::Color(color::ACTIVE),
        shadow: Shadow {
            color: iced::Color::from_rgba8(0, 0, 0, 0.6),
            offset: iced::Vector::new(0.0, 8.0),
            blur_radius: 24.0,
        },
    }
}

/// A compact drop-down of `options`.
pub fn select<'a, T, L, V, Message>(
    options: L,
    selected: Option<V>,
    on_select: impl Fn(T) -> Message + 'a,
) -> Element<'a, Message>
where
    T: ToString + PartialEq + Clone + 'a,
    L: Borrow<[T]> + 'a,
    V: Borrow<T> + 'a,
    Message: Clone + 'a,
{
    pick_list(options, selected, on_select)
        .width(Length::Shrink)
        .text_size(TEXT_BASE)
        .padding(Padding::from([6.0, 11.0]))
        .style(select_style)
        .menu_style(menu_style)
        .into()
}

/// A drop-down with an icon and a muted label in front of the value, for
/// filtering and sorting a list.
pub fn filter<'a, T, L, V, Message>(
    icon: Icon,
    label: impl Into<String>,
    options: L,
    selected: Option<V>,
    on_select: impl Fn(T) -> Message + 'a,
) -> Element<'a, Message>
where
    T: ToString + PartialEq + Clone + 'a,
    L: Borrow<[T]> + 'a,
    V: Borrow<T> + 'a,
    Message: Clone + 'a,
{
    let list = pick_list(options, selected, on_select)
        .width(Length::Fixed(150.0))
        .text_size(TEXT_SMALL)
        .font(font::MEDIUM)
        .padding(Padding::from([5.0, 8.0]))
        .style(bare_select_style)
        .menu_style(menu_style);
    container(
        row![
            icon.view(12.0, color::MUTED),
            text(label.into()).size(TEXT_SMALL).color(color::TEXT_2),
            list,
        ]
        .spacing(5)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([0.0, 0.0]).left(10.0))
    .style(|_theme| container::Style {
        background: Some(Background::Color(color::RAISED)),
        border: Border {
            color: color::BORDER_STRONG,
            width: BORDER_WIDTH,
            radius: RADIUS.into(),
        },
        ..container::Style::default()
    })
    .into()
}

/// A thin slider over `range`.
pub fn slider<'a, Message: Clone + 'a>(
    range: std::ops::RangeInclusive<f32>,
    value: f32,
    on_change: impl Fn(f32) -> Message + 'a,
) -> Element<'a, Message> {
    iced::widget::slider(range, value, on_change)
        .step(0.01_f32)
        .width(150)
        .style(|_theme, status| {
            let handle = match status {
                iced::widget::slider::Status::Active => color::TEXT,
                iced::widget::slider::Status::Hovered | iced::widget::slider::Status::Dragged => {
                    color::PRIMARY_HOVER
                }
            };
            iced::widget::slider::Style {
                rail: iced::widget::slider::Rail {
                    backgrounds: (
                        Background::Color(color::PRIMARY),
                        Background::Color(color::BORDER_STRONG),
                    ),
                    width: 4.0,
                    border: Border {
                        radius: 2.0.into(),
                        ..Border::default()
                    },
                },
                handle: iced::widget::slider::Handle {
                    shape: iced::widget::slider::HandleShape::Circle { radius: 7.0 },
                    background: Background::Color(handle),
                    border_width: 0.0,
                    border_color: iced::Color::TRANSPARENT,
                },
            }
        })
        .into()
}

/// A search box: a magnifier, then the text field, in one bordered box.
pub fn search_box<'a, Message: Clone + 'a>(
    placeholder: &str,
    value: &str,
    on_input: impl Fn(String) -> Message + 'a,
) -> Element<'a, Message> {
    let glass: Element<'a, Message> = Icon::Search.view(15.0, color::MUTED).into();
    container(
        row![
            glass,
            text_input(placeholder, value)
                .on_input(on_input)
                .size(TEXT_BASE)
                .padding(Padding::from([7.0, 0.0]))
                .style(input_style::plain),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([0.0, 12.0]))
    .width(Length::Fill)
    .style(|_theme| container::Style {
        background: Some(Background::Color(color::RAISED)),
        border: Border {
            color: color::BORDER_STRONG,
            width: BORDER_WIDTH,
            radius: RADIUS.into(),
        },
        ..container::Style::default()
    })
    .into()
}
