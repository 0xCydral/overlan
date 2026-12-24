//! Toasts: short-lived feedback messages.
//!
//! Toasts are stateless. The application decides when to show and dismiss
//! them (usually with a timer) and positions them with [`toast_layer`].

use iced::widget::text::Wrapping;
use iced::widget::{container, row, space, stack};
use iced::{Alignment, Color, Element, Length, Padding};

use crate::icon::Icon;
use crate::style::container as shapes;
use crate::theme::metrics::{SPACE_LG, SPACE_SM, TEXT_BASE};
use crate::theme::{color, font};

/// The tone of a toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// An operation succeeded.
    Ok,
    /// An operation failed.
    Err,
    /// Neutral information.
    Info,
}

impl Kind {
    const fn color(self) -> Color {
        match self {
            Self::Ok => color::SUCCESS,
            Self::Err => color::WARN,
            Self::Info => color::ACCENT_TEXT,
        }
    }

    const fn icon(self) -> Icon {
        match self {
            Self::Ok => Icon::Check,
            Self::Err => Icon::Alert,
            Self::Info => Icon::Info,
        }
    }
}

/// Maximum width of a toast, in pixels.
pub const MAX_WIDTH: f32 = 450.0;

/// A toast with an icon and a wrapping message.
pub fn toast<'a, Message: 'a>(kind: Kind, message: impl Into<String>) -> Element<'a, Message> {
    let tone = kind.color();

    container(
        row![
            kind.icon().view(16.0, tone),
            iced::widget::text(message.into())
                .size(TEXT_BASE)
                .font(font::SEMIBOLD)
                .color(color::TEXT)
                .wrapping(Wrapping::WordOrGlyph)
                .width(Length::Shrink),
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([11.0, SPACE_LG]).left(14.0))
    .max_width(MAX_WIDTH)
    .style(shapes::tooltip)
    .into()
}

/// Places `toast` over `base`, centered near the bottom, clear of the bar of a running game.
///
/// The result is always a [`stack!`] whose first child is `base`, even with
/// `None`, so the widget tree of `base` (scroll offsets, focus, ...) is
/// preserved when a toast appears or disappears.
pub fn toast_layer<'a, Message: 'a>(
    base: impl Into<Element<'a, Message>>,
    toast: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let layer: Element<'a, Message> = match toast {
        None => space().into(),
        Some(toast) => container(toast)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding::new(SPACE_LG).bottom(92.0))
            .align_x(Alignment::Center)
            .align_y(Alignment::End)
            .into(),
    };
    stack![base.into(), layer].into()
}
