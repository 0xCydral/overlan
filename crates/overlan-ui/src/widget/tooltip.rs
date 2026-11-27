//! Tooltip helper with consistent styling.

use std::time::Duration;

use iced::widget::{container, tooltip as iced_tooltip};
use iced::{Element, Padding};

use crate::style::container as shapes;
use crate::theme::color;
use crate::theme::metrics::TEXT_CAPTION;

pub use iced::widget::tooltip::Position;

/// Delay before a tooltip appears.
pub const DELAY: Duration = Duration::from_millis(400);

/// Wraps `content` with a styled tooltip showing `label`.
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
    let bubble = container(
        iced::widget::text(label.into())
            .size(TEXT_CAPTION)
            .color(color::TEXT),
    )
    .padding(Padding::from([4.0, 8.0]))
    .style(shapes::tooltip);

    iced_tooltip(content, bubble, position)
        .gap(6)
        .delay(DELAY)
        .snap_within_viewport(true)
        .into()
}
