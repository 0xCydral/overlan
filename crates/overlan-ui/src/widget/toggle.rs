//! Toggle switch: a 34x20 track with a 14px knob.

use iced::widget::{button, container};
use iced::{Alignment, Background, Border, Element, Length};

use crate::style::container as shapes;
use crate::theme::color;
use crate::theme::metrics::BORDER_WIDTH;

const TRACK_WIDTH: f32 = 32.0;
const TRACK_HEIGHT: f32 = 18.0;
const KNOB: f32 = 14.0;
const INSET: f32 = 2.0;

/// A toggle switch showing `is_on`. Pressing it emits `on_toggle(!is_on)`.
pub fn toggle<'a, Message: Clone + 'a>(
    is_on: bool,
    on_toggle: impl Fn(bool) -> Message,
) -> Element<'a, Message> {
    build(is_on, Some(on_toggle(!is_on)))
}

/// A toggle switch that ignores input.
pub fn toggle_disabled<'a, Message: Clone + 'a>(is_on: bool) -> Element<'a, Message> {
    build(is_on, None)
}

fn build<'a, Message: Clone + 'a>(is_on: bool, press: Option<Message>) -> Element<'a, Message> {
    let enabled = press.is_some();

    let knob_color = match (enabled, is_on) {
        (false, _) => color::MUTED,
        (true, true) => color::ON_PRIMARY,
        (true, false) => color::TEXT_2,
    };
    let knob = container("")
        .width(KNOB)
        .height(KNOB)
        .style(move |_| shapes::filled(knob_color, KNOB / 2.0));

    let side = if is_on { Alignment::End } else { Alignment::Start };
    let content = container(knob)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(INSET)
        .align_x(side)
        .align_y(Alignment::Center);

    button(content)
        .width(TRACK_WIDTH)
        .height(TRACK_HEIGHT)
        .padding(0)
        .on_press_maybe(press)
        .style(move |_theme, status| track(is_on, status))
        .into()
}

fn track(is_on: bool, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let (fill, border) = match (status, is_on) {
        (button::Status::Disabled, true) => (color::ACTIVE, color::BORDER),
        (button::Status::Disabled, false) => (color::RAISED, color::BORDER),
        (_, true) if hovered => (color::PRIMARY_HOVER, color::PRIMARY_HOVER),
        (_, true) => (color::PRIMARY, color::PRIMARY),
        (_, false) if hovered => (color::HOVER, color::BORDER_STRONGER),
        (_, false) => (color::ACTIVE, color::BORDER_STRONG),
    };

    button::Style {
        background: Some(Background::Color(fill)),
        text_color: color::TEXT,
        border: Border {
            color: border,
            width: BORDER_WIDTH,
            radius: (TRACK_HEIGHT / 2.0).into(),
        },
        ..button::Style::default()
    }
}
