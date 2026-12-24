//! Container style functions.
//!
//! All are `fn(&Theme) -> container::Style` and can be passed straight to
//! [`iced::widget::Container::style`].

use iced::widget::container::Style;
use iced::{Background, Border, Color, Shadow, Theme, Vector};

use crate::style::light::fall;
use crate::theme::color;
use crate::theme::metrics::{BORDER_WIDTH, RADIUS, RADIUS_CARD, RADIUS_DIALOG};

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

/// A small raised shape that lies on any plane: a chip, an icon box.
#[must_use]
pub fn raised(radius: f32) -> Style {
    bordered(color::white(0.05), color::white(0.09), radius)
}

/// A group of rows on the sheet.
#[must_use]
pub fn panel(_theme: &Theme) -> Style {
    bordered(color::white(0.036), color::white(0.08), RADIUS_CARD)
}

/// A floating surface (menus, dialogs, the command menu): a raised fill
/// that falls from light to dark, and a deep shadow.
#[must_use]
pub fn popover(_theme: &Theme) -> Style {
    Style {
        shadow: Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.6),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 28.0,
        },
        background: Some(fall(color::POPOVER_TOP, color::POPOVER_LOW, None, 1.0)),
        ..bordered(color::RAISED, color::POPOVER_RING, RADIUS_DIALOG)
    }
}

/// A raised card: raised fill, 1px border.
#[must_use]
pub fn card(_theme: &Theme) -> Style {
    bordered(color::RAISED, color::BORDER, RADIUS)
}

/// A tooltip or toast.
#[must_use]
pub fn tooltip(_theme: &Theme) -> Style {
    Style {
        shadow: Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.5),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 18.0,
        },
        text_color: Some(color::TEXT_2),
        background: Some(fall(color::BUBBLE_TOP, color::BUBBLE_LOW, None, 1.0)),
        ..bordered(color::RAISED, color::BUBBLE_RING, RADIUS)
    }
}

/// Dialog surface: a popover as dark as the inspector.
#[must_use]
pub fn dialog(theme: &Theme) -> Style {
    Style {
        background: Some(fall(color::PANEL_TOP, color::PANEL_LOW, None, 1.0)),
        ..popover(theme)
    }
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
