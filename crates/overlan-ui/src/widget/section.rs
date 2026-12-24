//! Section titles, dividers and the empty state.

use iced::widget::{column, container, row, space, text};
use iced::{Alignment, Element, Length};

use crate::icon::Icon;
use crate::style::light;
use crate::theme::color;
use crate::theme::metrics::{Metrics, SPACE_MD, SPACE_SM, SPACE_XM, SPACE_XS};
use crate::widget::cover::icon_tile;
use crate::widget::say;

/// Widest a centered explanation gets before it wraps.
const CALM_WIDTH: f32 = 400.0;

/// A 1px horizontal rule.
pub fn divider<'a, Message: 'a>() -> Element<'a, Message> {
    container(space())
        .width(Length::Fill)
        .height(1)
        .style(|_theme| crate::style::container::filled(color::LINE, 0.0))
        .into()
}

/// A rule across a pane that fades out at both ends.
pub fn rule<'a, Message: 'a>() -> Element<'a, Message> {
    container(space())
        .width(Length::Fill)
        .height(1)
        .style(|_theme| iced::widget::container::Style {
            background: Some(light::hairline(color::white(0.07), 24.0, 600.0)),
            ..iced::widget::container::Style::default()
        })
        .into()
}

/// The title of a section, with a quiet `note` beside it (a count) and
/// something at the right end.
pub fn heading<'a, Message: 'a>(
    m: &Metrics,
    title: impl Into<String>,
    note: Option<String>,
    end: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut line = row![say::lead(m, title.into()).wrapping(text::Wrapping::None)]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center);
    if let Some(note) = note {
        line = line.push(say::quiet(m, note).wrapping(text::Wrapping::None));
    }
    line.push(space::horizontal()).push(end).into()
}

/// A titled part of a page or panel: a [`heading`] over its content.
pub fn section<'a, Message: 'a>(
    m: &Metrics,
    title: impl Into<String>,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    column![heading(m, title, None, None), content.into()]
        .spacing(SPACE_MD)
        .into()
}

/// What a card says while there is nothing to show: an icon, a title, why,
/// and an optional way out.
pub fn empty<'a, Message: 'a>(
    m: &Metrics,
    icon: Icon,
    title: impl Into<String>,
    body: impl Into<String>,
    action: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut content = column![
        icon_tile(icon, 44.0),
        space().height(SPACE_SM),
        say::lead(m, title.into()),
        say::quiet(m, body.into()).wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(4);
    if let Some(action) = action {
        content = content.push(space().height(SPACE_SM)).push(action);
    }
    container(content).padding(SPACE_XM).width(Length::Fill).into()
}

/// Like [`empty`], centered: for a pane or a window with nothing else in it.
/// Put it in a container that fills the pane.
pub fn calm<'a, Message: 'a>(
    m: &Metrics,
    icon: Icon,
    title: impl Into<String>,
    body: impl Into<String>,
    action: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut content = column![
        icon_tile(icon, 44.0),
        space().height(SPACE_SM),
        say::lead(m, title.into())
            .align_x(Alignment::Center)
            .wrapping(text::Wrapping::WordOrGlyph),
        say::quiet(m, body.into())
            .align_x(Alignment::Center)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(6)
    .max_width(CALM_WIDTH)
    .align_x(Alignment::Center);
    if let Some(action) = action {
        content = content.push(space().height(SPACE_XS)).push(action);
    }
    container(content).padding(SPACE_XM).center_x(Length::Fill).into()
}
