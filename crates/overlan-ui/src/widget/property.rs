//! Properties and settings.
//!
//! A [`property`] is a label and a value side by side, as in the panel at the
//! right of a page. A [`setting`] is a row with a title, a one-line
//! explanation and a control; [`settings_group`] stacks them in a bordered
//! list. Labels that are not obvious take a help mark ([`help`]) whose
//! tooltip explains them.

use iced::widget::{column, container, row, space, text};
use iced::{Alignment, Element, Length};

use crate::icon::Icon;
use crate::style::container as shapes;
use crate::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_XS, TEXT_BASE, TEXT_SMALL};
use crate::theme::{color, font};
use crate::widget::section::divider;
use crate::widget::tooltip::Position;

/// Width of the label column of a property.
pub const LABEL_WIDTH: f32 = 172.0;
/// Smallest height of a property row.
pub const PROPERTY_HEIGHT: f32 = 30.0;

/// A label with a help mark: hovering the mark explains the label.
pub fn help<'a, Message: 'a>(
    label: impl Into<String>,
    explanation: impl Into<String>,
) -> Element<'a, Message> {
    let label = label.into();
    let mark: Element<'a, Message> = Icon::Help.view(13.0, color::MUTED).into();
    row![
        text(label.clone()).size(TEXT_SMALL).color(color::TEXT_2),
        crate::widget::tooltip::explain_with(mark, Some(Icon::Info), label, explanation, Position::Top),
    ]
    .spacing(5)
    .align_y(Alignment::Center)
    .into()
}

/// A property: a muted label on the left and `value` next to it.
pub fn property<'a, Message: 'a>(
    label: impl Into<Element<'a, Message>>,
    value: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let line = row![
        container(label).width(LABEL_WIDTH),
        container(value).width(Length::Fill).clip(true),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    // Labels that wrap make the row taller instead of overlapping.
    container(line)
        .padding([6.0, 0.0])
        .width(Length::Fill)
        .center_y(Length::Shrink)
        .into()
}

/// A property label: muted text.
pub fn label<'a, Message: 'a>(label: impl Into<String>) -> Element<'a, Message> {
    text(label.into()).size(TEXT_SMALL).color(color::TEXT_2).into()
}

/// A label above a long value (an address, a path) that gets the whole
/// width of the panel.
pub fn stacked<'a, Message: 'a>(
    label: impl Into<Element<'a, Message>>,
    value: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    column![label.into(), value.into()]
        .spacing(4)
        .padding([6.0, 0.0])
        .width(Length::Fill)
        .into()
}

/// A property value: primary text on one line.
pub fn value<'a, Message: 'a>(value: impl Into<String>) -> Element<'a, Message> {
    text(value.into())
        .size(TEXT_BASE)
        .color(color::TEXT)
        .wrapping(text::Wrapping::None)
        .into()
}

/// A settings row: title, a muted explanation under it and the control on
/// the right.
pub fn setting<'a, Message: 'a>(
    title: impl Into<String>,
    description: impl Into<String>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let description = description.into();
    let mut texts = column![
        text(title.into())
            .size(TEXT_BASE)
            .font(font::MEDIUM)
            .color(color::TEXT)
    ]
    .spacing(2)
    .width(Length::Fill);
    if !description.is_empty() {
        texts = texts.push(
            text(description)
                .size(TEXT_SMALL)
                .color(color::MUTED)
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill),
        );
    }
    container(
        row![texts, control.into()]
            .spacing(SPACE_LG)
            .align_y(Alignment::Center),
    )
    .padding([14.0, 16.0])
    .width(Length::Fill)
    .into()
}

/// A settings row whose explanation is any element (a path, a status).
pub fn setting_with<'a, Message: 'a>(
    title: impl Into<String>,
    detail: impl Into<Element<'a, Message>>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(
        row![
            column![
                text(title.into())
                    .size(TEXT_BASE)
                    .font(font::MEDIUM)
                    .color(color::TEXT),
                detail.into(),
            ]
            .spacing(2)
            .width(Length::Fill),
            control.into(),
        ]
        .spacing(SPACE_LG)
        .align_y(Alignment::Center),
    )
    .padding([14.0, 16.0])
    .width(Length::Fill)
    .into()
}

/// A bordered list of rows (settings, consoles, invites), with dividers.
pub fn settings_group<'a, Message: 'a>(rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    let mut list = column![];
    let count = rows.len();
    for (index, item) in rows.into_iter().enumerate() {
        list = list.push(item);
        if index + 1 < count {
            list = list.push(divider());
        }
    }
    container(list).width(Length::Fill).style(shapes::panel).into()
}

/// A section of a settings page: a title above its group.
pub fn settings_section<'a, Message: 'a>(
    title: impl Into<String>,
    rows: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    column![
        text(title.into())
            .size(TEXT_BASE)
            .font(font::MEDIUM)
            .color(color::TEXT),
        settings_group(rows),
    ]
    .spacing(SPACE_XS * 2.0)
    .into()
}

/// The title and description at the top of a page.
pub fn page_title<'a, Message: 'a>(
    title: impl Into<String>,
    description: impl Into<String>,
) -> Element<'a, Message> {
    let description = description.into();
    let mut header = column![
        text(title.into())
            .size(crate::theme::metrics::TEXT_TITLE)
            .font(font::SEMIBOLD)
            .color(color::TEXT)
    ]
    .spacing(4);
    if !description.is_empty() {
        header = header.push(
            text(description)
                .size(TEXT_BASE)
                .color(color::TEXT_2)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    header.into()
}

/// A short status in the secondary color with a colored dot before it.
pub fn status<'a, Message: 'a>(tone: iced::Color, label: impl Into<String>) -> Element<'a, Message> {
    row![
        container(space())
            .width(6)
            .height(6)
            .style(move |_theme| shapes::filled(tone, 3.0)),
        text(label.into())
            .size(TEXT_BASE)
            .color(color::TEXT_2)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(7)
    .align_y(Alignment::Center)
    .into()
}
