//! Tooltips with consistent styling.
//!
//! Short labels name an icon button; longer ones explain a term. Both wrap
//! at [`MAX_WIDTH`].

use std::time::Duration;

use iced::widget::text::Wrapping;
use iced::widget::{column, container, text, tooltip as iced_tooltip};
use iced::{Element, Padding};

use crate::style::container as shapes;
use crate::theme::metrics::TEXT_SMALL;
use crate::theme::{color, font};

pub use iced::widget::tooltip::Position;

/// Delay before a tooltip appears.
pub const DELAY: Duration = Duration::from_millis(350);
/// Widest a tooltip grows before it wraps.
pub const MAX_WIDTH: f32 = 290.0;

fn bubble<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .padding(Padding::from([6.0, 9.0]))
        .max_width(MAX_WIDTH)
        .style(shapes::tooltip)
        .into()
}

fn line<'a>(label: String, tone: iced::Color) -> iced::widget::Text<'a> {
    text(label)
        .size(TEXT_SMALL)
        .color(tone)
        .line_height(1.45)
        .wrapping(Wrapping::WordOrGlyph)
}

/// Wraps `content` with a tooltip showing `label`.
///
/// ```
/// use overlan_ui::icon::Icon;
/// use overlan_ui::widget::button::icon_button;
/// use overlan_ui::widget::tooltip::{tip, Position};
///
/// # #[derive(Clone)] enum Message { Copy }
/// # fn view<'a>() -> iced::Element<'a, Message> {
/// tip(
///     icon_button(Icon::Copy).on_press(Message::Copy),
///     "Copy address",
///     Position::Bottom,
/// )
/// # }
/// ```
pub fn tip<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    label: impl Into<String>,
    position: Position,
) -> Element<'a, Message> {
    iced_tooltip(content, bubble(line(label.into(), color::TEXT)), position)
        .gap(6)
        .delay(DELAY)
        .snap_within_viewport(true)
        .into()
}

/// Wraps `content` with a tooltip that explains a term: `title` in bold,
/// then `explanation`.
pub fn explain<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    title: impl Into<String>,
    explanation: impl Into<String>,
    position: Position,
) -> Element<'a, Message> {
    let body = column![
        line(title.into(), color::TEXT).font(font::MEDIUM),
        line(explanation.into(), color::TEXT_2),
    ]
    .spacing(2);
    iced_tooltip(content, bubble(body), position)
        .gap(6)
        .delay(DELAY)
        .snap_within_viewport(true)
        .into()
}
