//! Container style functions.
//!
//! All are `fn(&Theme) -> container::Style` and can be passed straight to
//! [`iced::widget::Container::style`].

use iced::widget::container::Style;
use iced::{Background, Border, Color, Shadow, Theme, Vector};

use crate::theme::color;
use crate::theme::metrics::{BORDER_WIDTH, RADIUS, RADIUS_DIALOG, RADIUS_SMALL};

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

/// A group of rows on the main panel: surface fill, 1px border.
#[must_use]
pub fn panel(_theme: &Theme) -> Style {
    bordered(color::SURFACE, color::BORDER, RADIUS_DIALOG)
}

/// The inset main panel that holds the current page.
#[must_use]
pub fn main_panel(_theme: &Theme) -> Style {
    bordered(color::PANEL, color::BORDER, RADIUS_DIALOG)
}

/// A band across the main panel (group headers): band fill, no border.
#[must_use]
pub fn band(_theme: &Theme) -> Style {
    Style {
        background: Some(Background::Color(color::BAND)),
        text_color: Some(color::TEXT_2),
        ..Style::default()
    }
}

/// A floating surface (menus, the command menu): raised fill, strong
/// border and a soft drop shadow, the one place the design uses a shadow.
#[must_use]
pub fn popover(_theme: &Theme) -> Style {
    Style {
        shadow: Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.6),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 28.0,
        },
        ..bordered(color::RAISED, color::BORDER_STRONG, RADIUS_DIALOG)
    }
}

/// A keyboard key: a thin outline around a short label.
#[must_use]
pub fn key(_theme: &Theme) -> Style {
    Style {
        border: Border {
            color: color::BORDER_STRONG,
            width: BORDER_WIDTH,
            radius: RADIUS_SMALL.into(),
        },
        text_color: Some(color::MUTED),
        ..Style::default()
    }
}

/// A raised card: raised fill, 1px border.
#[must_use]
pub fn card(_theme: &Theme) -> Style {
    bordered(color::RAISED, color::BORDER, RADIUS)
}

/// Tooltip bubble.
#[must_use]
pub fn tooltip(_theme: &Theme) -> Style {
    Style {
        shadow: Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.5),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 18.0,
        },
        text_color: Some(color::TEXT_2),
        ..bordered(color::RAISED, color::BORDER_STRONG, RADIUS)
    }
}

/// Dialog surface.
#[must_use]
pub fn dialog(theme: &Theme) -> Style {
    popover(theme)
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
