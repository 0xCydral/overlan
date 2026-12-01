//! Button style functions.
//!
//! Each function has the `fn(&Theme, Status) -> Style` shape expected by
//! [`iced::widget::Button::style`], so they can also be used directly on stock
//! buttons.

use iced::widget::button::{Status, Style};
use iced::{Background, Border, Color, Theme};

use crate::theme::color;
use crate::theme::metrics::{BORDER_WIDTH, RADIUS};

/// Visual variant of a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Variant {
    /// Light neutral fill: the main action of a view.
    Primary,
    /// Raised neutral fill with a border: the default.
    #[default]
    Secondary,
    /// No fill or border until hovered: toolbars, icon buttons.
    Ghost,
    /// Outlined, red text: a destructive action that is not the main one.
    Danger,
    /// Solid red fill: the confirmed destructive action.
    DangerSolid,
}

/// Returns the style of a button of the given `variant` in `status`.
///
/// A [`Status::Disabled`] button always uses the same neutral grey (raised
/// background, muted text), whatever its variant. It is never a dimmed accent.
#[must_use]
pub fn style(variant: Variant, status: Status) -> Style {
    if status == Status::Disabled {
        return disabled(variant);
    }

    let (hovered, pressed) = (status == Status::Hovered, status == Status::Pressed);

    match variant {
        Variant::Primary => solid(
            pick(
                status,
                color::PRIMARY,
                color::PRIMARY_HOVER,
                color::PRIMARY_PRESSED,
            ),
            color::ON_PRIMARY,
        ),
        Variant::DangerSolid => solid(
            pick(status, color::DANGER, color::DANGER_HOVER, color::DANGER_PRESSED),
            color::ON_SOLID,
        ),
        Variant::Secondary => outlined(
            pick(status, color::SURFACE, color::HOVER, color::ACTIVE),
            color::BORDER_STRONG,
            color::TEXT,
        ),
        Variant::Ghost => Style {
            background: pick(status, None, Some(color::HOVER), Some(color::ACTIVE)).map(Background::Color),
            text_color: if hovered || pressed {
                color::TEXT
            } else {
                color::TEXT_2
            },
            border: Border {
                radius: RADIUS.into(),
                ..Border::default()
            },
            ..Style::default()
        },
        Variant::Danger => Style {
            background: pick(
                status,
                None,
                Some(color::with_alpha(color::DANGER, 0.10)),
                Some(color::with_alpha(color::DANGER, 0.18)),
            )
            .map(Background::Color),
            text_color: color::DANGER_TEXT,
            border: Border {
                color: pick(
                    status,
                    color::with_alpha(color::DANGER, 0.55),
                    color::DANGER,
                    color::DANGER,
                ),
                width: BORDER_WIDTH,
                radius: RADIUS.into(),
            },
            ..Style::default()
        },
    }
}

/// Selects the value matching an interaction state.
fn pick<T>(status: Status, base: T, hover: T, press: T) -> T {
    match status {
        Status::Pressed => press,
        Status::Hovered => hover,
        Status::Active | Status::Disabled => base,
    }
}

/// Style of a disabled button: raised background, muted text, neutral border
/// (none for ghost buttons, which stay transparent).
fn disabled(variant: Variant) -> Style {
    if variant == Variant::Ghost {
        return Style {
            text_color: color::MUTED,
            border: Border {
                radius: RADIUS.into(),
                ..Border::default()
            },
            ..Style::default()
        };
    }
    outlined(color::SURFACE, color::BORDER, color::MUTED)
}

fn solid(background: Color, text: Color) -> Style {
    Style {
        background: Some(Background::Color(background)),
        text_color: text,
        border: Border {
            radius: RADIUS.into(),
            ..Border::default()
        },
        ..Style::default()
    }
}

fn outlined(background: Color, border: Color, text: Color) -> Style {
    Style {
        background: Some(Background::Color(background)),
        text_color: text,
        border: Border {
            color: border,
            width: BORDER_WIDTH,
            radius: RADIUS.into(),
        },
        ..Style::default()
    }
}

/// Style of a button that must not draw any chrome: it only acts as a click
/// target around custom content. Text inherits the primary text color.
#[must_use]
pub fn bare(_theme: &Theme, _status: Status) -> Style {
    Style {
        text_color: color::TEXT,
        ..Style::default()
    }
}

/// Style of a list row, navigation or menu item: transparent, a soft fill
/// when hovered, and the selection fill when `selected`.
#[must_use]
pub fn row(selected: bool, radius: f32, status: Status) -> Style {
    let background = if selected {
        Some(color::SELECT)
    } else {
        match status {
            Status::Hovered => Some(color::HOVER),
            Status::Pressed => Some(color::ACTIVE),
            Status::Active | Status::Disabled => None,
        }
    };
    Style {
        background: background.map(Background::Color),
        text_color: color::TEXT,
        border: Border {
            radius: radius.into(),
            ..Border::default()
        },
        ..Style::default()
    }
}

/// Style of a text-only link button (accent text, underline-free).
#[must_use]
pub fn link(_theme: &Theme, status: Status) -> Style {
    let text_color = match status {
        Status::Hovered | Status::Pressed => color::ACCENT_HOVER,
        Status::Disabled => color::MUTED,
        Status::Active => color::ACCENT,
    };
    Style {
        text_color,
        ..Style::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VARIANTS: [Variant; 5] = [
        Variant::Primary,
        Variant::Secondary,
        Variant::Ghost,
        Variant::Danger,
        Variant::DangerSolid,
    ];

    #[test]
    fn disabled_is_neutral_grey_for_every_variant() {
        for variant in VARIANTS {
            let style = style(variant, Status::Disabled);
            assert_eq!(style.text_color, color::MUTED, "{variant:?}");
            if variant != Variant::Ghost {
                assert_eq!(
                    style.background,
                    Some(Background::Color(color::SURFACE)),
                    "{variant:?}"
                );
            }
        }
    }

    #[test]
    fn primary_uses_the_light_fill() {
        let bg = |status| style(Variant::Primary, status).background;
        assert_eq!(bg(Status::Active), Some(Background::Color(color::PRIMARY)));
        assert_eq!(bg(Status::Hovered), Some(Background::Color(color::PRIMARY_HOVER)));
        assert_eq!(
            bg(Status::Pressed),
            Some(Background::Color(color::PRIMARY_PRESSED))
        );
    }

    #[test]
    fn ghost_is_transparent_until_hovered() {
        assert_eq!(style(Variant::Ghost, Status::Active).background, None);
        assert_eq!(
            style(Variant::Ghost, Status::Hovered).background,
            Some(Background::Color(color::HOVER))
        );
    }

    #[test]
    fn no_variant_draws_a_shadow() {
        for variant in VARIANTS {
            for status in [Status::Active, Status::Hovered, Status::Pressed, Status::Disabled] {
                assert_eq!(style(variant, status).shadow, iced::Shadow::default());
            }
        }
    }
}
