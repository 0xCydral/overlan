//! Scrollable container with the design-system scrollbar.

use iced::Element;
use iced::widget::{Scrollable, scrollable};

use crate::style::scrollable as style;

/// A vertical [`Scrollable`] with a thin, flat scrollbar.
pub fn scroll<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Scrollable<'a, Message> {
    scrollable(content)
        .direction(style::direction())
        .style(style::scrollable)
}
