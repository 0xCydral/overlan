//! Button style functions.
//!
//! [`style()`] draws a button of a [`Variant`]; [`row()`], [`bare()`] and
//! [`link()`] fit the `.style(..)` of a stock [`iced::widget::Button`].

use iced::widget::button::{Status, Style};
use iced::{Background, Border, Color, Shadow, Theme, Vector};

use crate::style::light::{self, lit};
use crate::theme::color;
use crate::theme::metrics::{BORDER_WIDTH, RADIUS};

/// Visual variant of a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Variant {
    /// Off-white fill: the main action of a view.
    Primary,
    /// Raised neutral fill, lit from above: the default.
    #[default]
    Secondary,
    /// No fill until hovered: quiet and icon buttons.
    Ghost,
    /// The secondary button with red text: a destructive action.
    Danger,
}

fn tone(base: Color, brightness: f32) -> Color {
    Color {
        r: (base.r * brightness).min(1.0),
        g: (base.g * brightness).min(1.0),
        b: (base.b * brightness).min(1.0),
        a: 1.0,
    }
}

/// Returns the style of a button of the given `variant`, `height` pixels
/// high, in `status`.
///
/// A [`Status::Disabled`] button is a faint outline with muted text,
/// whatever its variant.
#[must_use]
pub fn style(variant: Variant, height: f32, status: Status) -> Style {
    if status == Status::Disabled {
        return disabled(variant);
    }
    let pressed = status == Status::Pressed;
    let brightness = match (variant, status) {
        (Variant::Primary, Status::Hovered) => 1.06,
        (Variant::Primary, Status::Pressed) => 0.93,
        (_, Status::Hovered) => 1.18,
        (_, Status::Pressed) => 0.88,
        _ => 1.0,
    };
    let solid = |top: Color, bottom: Color, edge: Color, ring: Color, text_color: Color| Style {
        background: Some(lit(
            tone(top, brightness),
            tone(bottom, brightness),
            // A pressed button sinks: the light leaves its edge.
            if pressed {
                tone(bottom, brightness)
            } else {
                tone(edge, brightness)
            },
            2.0,
            height,
        )),
        text_color,
        border: Border {
            color: tone(ring, brightness),
            width: BORDER_WIDTH,
            radius: RADIUS.into(),
        },
        shadow: if pressed {
            Shadow::default()
        } else {
            light::CONTACT
        },
        ..Style::default()
    };
    match variant {
        Variant::Primary => Style {
            shadow: Shadow {
                color: color::black(0.5),
                offset: Vector::new(0.0, 2.0),
                blur_radius: 6.0,
            },
            ..solid(
                color::PRIMARY_TOP,
                color::PRIMARY_LOW,
                color::ON_SOLID,
                color::PRIMARY_RING,
                color::ON_PRIMARY,
            )
        },
        Variant::Secondary => solid(
            color::POPOVER_TOP,
            color::POPOVER_LOW,
            color::BLOCK_EDGE,
            color::BLOCK_RING,
            color::TEXT,
        ),
        Variant::Danger => solid(
            color::POPOVER_TOP,
            color::POPOVER_LOW,
            color::BLOCK_EDGE,
            color::BLOCK_RING,
            color::DANGER_TEXT,
        ),
        Variant::Ghost => Style {
            background: match status {
                Status::Hovered => Some(Background::Color(color::white(0.07))),
                Status::Pressed => Some(Background::Color(color::white(0.03))),
                Status::Active | Status::Disabled => None,
            },
            text_color: if status == Status::Active {
                color::TEXT_SOFT
            } else {
                color::TEXT
            },
            border: Border {
                radius: RADIUS.into(),
                ..Border::default()
            },
            ..Style::default()
        },
    }
}

/// Style of a disabled button: a faint outline and muted text (only the
/// text for ghost buttons, which stay transparent).
fn disabled(variant: Variant) -> Style {
    let ghost = variant == Variant::Ghost;
    Style {
        background: (!ghost).then_some(Background::Color(color::white(0.03))),
        text_color: color::MUTED,
        border: Border {
            color: color::white(0.05),
            width: if ghost { 0.0 } else { BORDER_WIDTH },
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

/// Style of a pressable item: transparent, a soft fill when hovered, and
/// the selection fill when `selected`.
#[must_use]
pub fn row(selected: bool, radius: f32, status: Status) -> Style {
    let background = if selected {
        Some(color::white(0.07))
    } else {
        match status {
            Status::Hovered => Some(color::white(0.05)),
            Status::Pressed => Some(color::white(0.03)),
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

/// Style of a text-only link button (blue text, underline-free).
#[must_use]
pub fn link(_theme: &Theme, status: Status) -> Style {
    let text_color = match status {
        Status::Hovered | Status::Pressed => color::ACCENT_TEXT_HOVER,
        Status::Disabled => color::MUTED,
        Status::Active => color::ACCENT_TEXT,
    };
    Style {
        text_color,
        ..Style::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VARIANTS: [Variant; 4] = [
        Variant::Primary,
        Variant::Secondary,
        Variant::Ghost,
        Variant::Danger,
    ];

    #[test]
    fn disabled_is_muted_for_every_variant() {
        for variant in VARIANTS {
            let style = style(variant, 32.0, Status::Disabled);
            assert_eq!(style.text_color, color::MUTED, "{variant:?}");
            assert_eq!(style.shadow, Shadow::default(), "{variant:?}");
            assert_eq!(
                style.background.is_none(),
                variant == Variant::Ghost,
                "{variant:?}"
            );
        }
    }

    #[test]
    fn primary_puts_dark_text_on_the_light_fill() {
        let style = style(Variant::Primary, 32.0, Status::Active);
        assert_eq!(style.text_color, color::ON_PRIMARY);
        assert!(matches!(style.background, Some(Background::Gradient(_))));
    }

    #[test]
    fn ghost_is_transparent_until_hovered() {
        assert_eq!(style(Variant::Ghost, 32.0, Status::Active).background, None);
        assert!(style(Variant::Ghost, 32.0, Status::Hovered).background.is_some());
    }

    #[test]
    fn a_pressed_button_rests_on_the_plane() {
        for variant in [Variant::Secondary, Variant::Danger] {
            assert_eq!(style(variant, 32.0, Status::Pressed).shadow, Shadow::default());
            assert_eq!(style(variant, 32.0, Status::Active).shadow, light::CONTACT);
        }
    }
}
