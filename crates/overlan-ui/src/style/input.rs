//! Text input and text editor style functions.

use iced::widget::{text_editor, text_input};
use iced::{Background, Border, Theme};

use crate::theme::color;
use crate::theme::metrics::{BORDER_WIDTH, RADIUS};

/// The ring of a field at rest.
const IDLE: iced::Color = color::white(0.09);

fn border(border_color: iced::Color) -> Border {
    Border {
        color: border_color,
        width: BORDER_WIDTH,
        radius: RADIUS.into(),
    }
}

/// Style of a single-line [`text_input()`]: a hollow with a faint
/// ring, blue while focused.
#[must_use]
pub fn input(_theme: &Theme, status: text_input::Status) -> text_input::Style {
    let (background, border_color, value) = match status {
        text_input::Status::Active => (color::black(0.3), IDLE, color::TEXT),
        text_input::Status::Hovered => (color::black(0.3), color::white(0.16), color::TEXT),
        text_input::Status::Focused { .. } => (color::black(0.3), color::ACCENT, color::TEXT),
        text_input::Status::Disabled => (color::black(0.15), IDLE, color::MUTED),
    };

    text_input::Style {
        background: Background::Color(background),
        border: border(border_color),
        icon: color::TEXT_2,
        placeholder: color::MUTED,
        value,
        selection: color::with_alpha(color::ACCENT_TEXT, 0.35),
    }
}

/// Style of a single-line field whose value is not valid: a red ring.
#[must_use]
pub fn invalid(theme: &Theme, status: text_input::Status) -> text_input::Style {
    text_input::Style {
        border: border(color::DANGER),
        ..input(theme, status)
    }
}

/// Style of a multiline [`text_editor()`], identical to [`input`].
#[must_use]
pub fn editor(theme: &Theme, status: text_editor::Status) -> text_editor::Style {
    let mapped = match status {
        text_editor::Status::Active => text_input::Status::Active,
        text_editor::Status::Hovered => text_input::Status::Hovered,
        text_editor::Status::Focused { is_hovered } => text_input::Status::Focused { is_hovered },
        text_editor::Status::Disabled => text_input::Status::Disabled,
    };
    let style = input(theme, mapped);

    text_editor::Style {
        background: style.background,
        border: style.border,
        placeholder: style.placeholder,
        value: style.value,
        selection: style.selection,
    }
}

/// A read-only field drawn as plain text: no fill and no border, so a value
/// looks like a label yet can be selected and copied.
#[must_use]
pub fn plain(_theme: &Theme, _status: text_input::Status) -> text_input::Style {
    text_input::Style {
        background: Background::Color(iced::Color::TRANSPARENT),
        border: Border::default(),
        icon: color::TEXT_2,
        placeholder: color::MUTED,
        value: color::TEXT,
        selection: color::with_alpha(color::ACCENT_TEXT, 0.35),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_uses_the_accent_border() {
        let style = input(
            &crate::theme::overlan(),
            text_input::Status::Focused { is_hovered: false },
        );
        assert_eq!(style.border.color, color::ACCENT);
        assert!((style.border.width - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn idle_uses_the_faint_ring() {
        let style = input(&crate::theme::overlan(), text_input::Status::Active);
        assert_eq!(style.border.color, IDLE);
    }
}
