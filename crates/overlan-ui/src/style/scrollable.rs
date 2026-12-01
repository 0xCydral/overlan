//! Scrollable style: a thin flat scrollbar with no track background.

use iced::widget::container;
use iced::widget::scrollable::{AutoScroll, Rail, Scroller, Status, Style};
use iced::{Background, Border, Shadow, Theme};

use crate::theme::color;

/// Thin, flat scrollbar. The thumb brightens on hover and while dragged.
#[must_use]
pub fn scrollable(_theme: &Theme, status: Status) -> Style {
    let thumb_for = |active: bool, hovered: bool| {
        if active {
            color::MUTED
        } else if hovered {
            color::BORDER_STRONGER
        } else {
            color::BORDER_STRONG
        }
    };

    let (vertical, horizontal) = match status {
        Status::Active { .. } => (thumb_for(false, false), thumb_for(false, false)),
        Status::Hovered {
            is_vertical_scrollbar_hovered,
            is_horizontal_scrollbar_hovered,
            ..
        } => (
            thumb_for(is_vertical_scrollbar_hovered, true),
            thumb_for(is_horizontal_scrollbar_hovered, true),
        ),
        Status::Dragged {
            is_vertical_scrollbar_dragged,
            is_horizontal_scrollbar_dragged,
            ..
        } => (
            thumb_for(is_vertical_scrollbar_dragged, true),
            thumb_for(is_horizontal_scrollbar_dragged, true),
        ),
    };

    let rail = |thumb| Rail {
        background: None,
        border: Border::default(),
        scroller: Scroller {
            background: Background::Color(thumb),
            border: Border {
                radius: 3.0.into(),
                ..Border::default()
            },
        },
    };

    Style {
        container: container::Style::default(),
        vertical_rail: rail(vertical),
        horizontal_rail: rail(horizontal),
        gap: None,
        auto_scroll: AutoScroll {
            background: Background::Color(color::RAISED),
            border: Border {
                color: color::BORDER_STRONG,
                width: 1.0,
                radius: 999.0.into(),
            },
            shadow: Shadow::default(),
            icon: color::TEXT_2,
        },
    }
}

/// Default scrollbar geometry: 6px wide, 2px margin, no gap.
#[must_use]
pub fn direction() -> iced::widget::scrollable::Direction {
    use iced::widget::scrollable::{Direction, Scrollbar};
    Direction::Vertical(Scrollbar::new().width(5).scroller_width(5).margin(2))
}
