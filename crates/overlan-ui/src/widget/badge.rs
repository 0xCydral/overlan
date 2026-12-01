//! Unread-count badge.

use iced::widget::container;
use iced::{Alignment, Element, Length, Padding};

use crate::style::container as shapes;
use crate::theme::color;
use crate::theme::font;

/// Largest count shown literally; anything above renders as `99+`.
pub const MAX_COUNT: u32 = 99;

/// Formats an unread count: `7`, `99`, `99+`.
///
/// ```
/// use overlan_ui::widget::badge::label;
///
/// assert_eq!(label(7), "7");
/// assert_eq!(label(99), "99");
/// assert_eq!(label(100), "99+");
/// ```
#[must_use]
pub fn label(count: u32) -> String {
    if count > MAX_COUNT {
        format!("{MAX_COUNT}+")
    } else {
        count.to_string()
    }
}

/// A pill-shaped accent badge showing `count`.
pub fn badge<'a, Message: 'a>(count: u32) -> Element<'a, Message> {
    container(
        iced::widget::text(label(count))
            .size(crate::theme::metrics::TEXT_CAPTION)
            .font(font::SEMIBOLD)
            .color(color::ON_SOLID),
    )
    .height(Length::Fixed(16.0))
    .padding(Padding::from([0.0, 5.0]))
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(|_theme| shapes::filled(color::ACCENT, 8.0))
    .into()
}

#[cfg(test)]
mod tests {
    use super::label;

    #[test]
    fn caps_large_counts() {
        assert_eq!(label(0), "0");
        assert_eq!(label(99), "99");
        assert_eq!(label(100), "99+");
        assert_eq!(label(u32::MAX), "99+");
    }
}
