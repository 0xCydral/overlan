//! Design tokens and the iced [`Theme`].
//!
//! - [`color`]: color tokens and hex helpers.
//! - [`metrics`]: sizes, radii and spacing.
//! - [`font`]: font tokens.
//! - [`overlan`]: the [`Theme`] to hand to `iced::application(..).theme(..)`.

pub mod color;
pub mod font;
pub mod metrics;

use iced::Theme;
use iced::theme::Palette;
use iced::theme::palette::{Background, Extended, Pair};

/// Builds the Overlan dark [`Theme`].
///
/// The base [`Palette`] is derived from the design tokens and the extended
/// palette is overridden so that stock iced widgets (scrollables, pick lists,
/// checkboxes, ...) already match the design system without custom styling.
#[must_use]
pub fn overlan() -> Theme {
    Theme::custom_with_fn("Overlan", palette(), extended)
}

/// The base iced [`Palette`] of the Overlan theme.
#[must_use]
pub const fn palette() -> Palette {
    Palette {
        background: color::BG,
        text: color::TEXT,
        primary: color::ACCENT_TEXT,
        success: color::SUCCESS,
        warning: color::WARN,
        danger: color::DANGER,
    }
}

fn extended(palette: Palette) -> Extended {
    let mut extended = Extended::generate(palette);
    let pair = |c| Pair::new(c, color::TEXT);

    extended.background = Background {
        base: pair(color::BG),
        weakest: pair(color::SURFACE),
        weaker: pair(color::RAISED),
        weak: pair(color::HOVER),
        neutral: pair(color::ACTIVE),
        strong: pair(color::BORDER_STRONG),
        stronger: pair(color::BORDER_STRONGER),
        strongest: pair(color::MUTED),
    };
    extended.primary.base = Pair::new(color::ACCENT_TEXT, color::ON_SOLID);
    extended.primary.strong = Pair::new(color::ACCENT_TEXT_HOVER, color::ON_SOLID);
    extended.danger.base = Pair::new(color::DANGER, color::ON_SOLID);
    extended
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_uses_design_tokens() {
        let theme = overlan();
        let palette = theme.palette();
        assert_eq!(palette.background, color::BG);
        assert_eq!(palette.primary, color::ACCENT_TEXT);

        let extended = theme.extended_palette();
        assert_eq!(extended.background.base.color, color::BG);
        assert_eq!(extended.background.weaker.color, color::RAISED);
        assert_eq!(extended.primary.strong.color, color::ACCENT_TEXT_HOVER);
    }
}
