//! Container style functions.
//!
//! All are `fn(&Theme) -> container::Style` and can be passed straight to
//! [`iced::widget::Container::style`].

use iced::widget::container::Style;
use iced::{Background, Border, Color, Theme};

use crate::theme::color;
use crate::theme::metrics::{BORDER_WIDTH, RADIUS, RADIUS_DIALOG};

fn bordered(background: Color, border_color: Color, radius: f32) -> Style {
    Style {
        background: Some(Background::Color(background)),
        border: Border {
            color: border_color,
            width: BORDER_WIDTH,
            radius: radius.into(),
        },
        text_color: Some(color::TEXT),
        ..Style::default()
    }
}

/// Window background.
#[must_use]
pub fn window(_theme: &Theme) -> Style {
    Style {
        background: Some(Background::Color(color::BG)),
        text_color: Some(color::TEXT),
        ..Style::default()
    }
}

/// A panel on the window background: surface fill, 1px border.
#[must_use]
pub fn panel(_theme: &Theme) -> Style {
    bordered(color::SURFACE, color::BORDER, RADIUS)
}

/// A raised card: raised fill, 1px border.
#[must_use]
pub fn card(_theme: &Theme) -> Style {
    bordered(color::RAISED, color::BORDER, RADIUS)
}

/// Tooltip bubble.
#[must_use]
pub fn tooltip(_theme: &Theme) -> Style {
    bordered(color::RAISED, color::BORDER_STRONG, RADIUS)
}

/// Dialog surface.
#[must_use]
pub fn dialog(_theme: &Theme) -> Style {
    bordered(color::SURFACE, color::BORDER_STRONG, RADIUS_DIALOG)
}

/// Full-window modal backdrop: flat translucent black.
#[must_use]
pub fn scrim(_theme: &Theme) -> Style {
    Style {
        background: Some(Background::Color(color::SCRIM)),
        ..Style::default()
    }
}

/// Fixed-color pill: a translucent tint of `tone` with a matching 1px border.
#[must_use]
pub fn tinted(tone: Color, radius: f32) -> Style {
    Style {
        background: Some(Background::Color(color::with_alpha(tone, 0.12))),
        border: Border {
            color: color::with_alpha(tone, 0.35),
            width: BORDER_WIDTH,
            radius: radius.into(),
        },
        text_color: Some(tone),
        ..Style::default()
    }
}

/// Flat filled shape of `fill` with a corner `radius`.
#[must_use]
pub fn filled(fill: Color, radius: f32) -> Style {
    Style {
        background: Some(Background::Color(fill)),
        border: Border {
            radius: radius.into(),
            ..Border::default()
        },
        ..Style::default()
    }
}

/// Ring (outline only) of `tone`, `width` px thick, with a corner `radius`.
#[must_use]
pub fn ring(tone: Color, width: f32, radius: f32) -> Style {
    Style {
        border: Border {
            color: tone,
            width,
            radius: radius.into(),
        },
        ..Style::default()
    }
}
