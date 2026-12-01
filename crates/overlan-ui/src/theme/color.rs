//! Color tokens and color helpers.
//!
//! Every color used by the design system is defined here once. Widgets never
//! hard-code colors; they reference these constants (or the [`iced::Theme`]
//! produced by [`crate::theme::overlan`], which is derived from them).

// Hex color literals are conventionally written without digit separators.
#![allow(clippy::unreadable_literal)]

use iced::Color;

/// Builds an opaque [`Color`] from a `0xRRGGBB` literal.
///
/// ```
/// use overlan_ui::theme::color::hex;
///
/// assert_eq!(hex(0xFF0000), iced::Color::from_rgb8(255, 0, 0));
/// ```
#[must_use]
pub const fn hex(rgb: u32) -> Color {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color::from_rgb8(r, g, b)
}

/// Returns `color` with its alpha channel replaced by `alpha` (`0.0..=1.0`).
#[must_use]
pub const fn with_alpha(color: Color, alpha: f32) -> Color {
    Color { a: alpha, ..color }
}

/// Parses a CSS-style hex color: `#rgb`, `#rrggbb` or `#rrggbbaa`.
///
/// The leading `#` is optional. Returns `None` for any malformed input;
/// this function never panics.
///
/// ```
/// use overlan_ui::theme::color::{hex, parse_hex};
///
/// assert_eq!(parse_hex("#3d7eff"), Some(hex(0x3D7EFF)));
/// assert_eq!(parse_hex("nope"), None);
/// ```
#[must_use]
pub fn parse_hex(input: &str) -> Option<Color> {
    let trimmed = input.trim();
    let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);

    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }

    let nibble = |i: usize| u8::from_str_radix(digits.get(i..=i)?, 16).ok();
    let byte = |i: usize| u8::from_str_radix(digits.get(i..i + 2)?, 16).ok();

    match digits.len() {
        3 => Some(Color::from_rgb8(
            nibble(0)? * 17,
            nibble(1)? * 17,
            nibble(2)? * 17,
        )),
        6 => Some(Color::from_rgb8(byte(0)?, byte(2)?, byte(4)?)),
        8 => Some(Color::from_rgba8(
            byte(0)?,
            byte(2)?,
            byte(4)?,
            f32::from(byte(6)?) / 255.0,
        )),
        _ => None,
    }
}

/// Window background: the sidebar and the frame around the main panel.
pub const BG: Color = hex(0x090A0B);
/// The inset main panel that holds the current page.
pub const PANEL: Color = hex(0x0F1012);
/// Group headers and bars sitting on [`PANEL`].
pub const BAND: Color = hex(0x121316);
/// Lists, cards and fields sitting on [`PANEL`].
pub const SURFACE: Color = hex(0x151619);
/// Popovers: menus, tooltips, dialogs and the command menu.
pub const RAISED: Color = hex(0x18191C);
/// Hover background for rows and controls.
pub const HOVER: Color = hex(0x1A1B1E);
/// Pressed / active background, and the highlighted menu item.
pub const ACTIVE: Color = hex(0x24252A);
/// Selected row or navigation item.
pub const SELECT: Color = hex(0x1E1F23);
/// Default 1px border and dividers.
pub const BORDER: Color = hex(0x1F2023);
/// Border for interactive controls and popovers.
pub const BORDER_STRONG: Color = hex(0x2C2D31);
/// Strongest neutral: focused fields, scroll thumbs.
pub const BORDER_STRONGER: Color = hex(0x3D3F45);

/// Primary text.
pub const TEXT: Color = hex(0xEDEEF0);
/// Secondary text: values, descriptions.
pub const TEXT_2: Color = hex(0x9A9DA4);
/// Muted text: labels, captions, placeholders, disabled labels.
pub const MUTED: Color = hex(0x62656C);

/// The main action of a view: the accent fill.
pub const PRIMARY: Color = hex(0x5E6AD2);
/// [`PRIMARY`] when hovered.
pub const PRIMARY_HOVER: Color = hex(0x6F7AE0);
/// [`PRIMARY`] when pressed.
pub const PRIMARY_PRESSED: Color = hex(0x5059C0);
/// Text and icons on [`PRIMARY`].
pub const ON_PRIMARY: Color = hex(0xFFFFFF);

/// The single accent color, legible as text and icons: selection, links,
/// unread marks. Used sparingly.
pub const ACCENT: Color = hex(0x8B93F8);
/// Accent hover shade.
pub const ACCENT_HOVER: Color = hex(0xA3AAFA);
/// Accent pressed shade.
pub const ACCENT_PRESSED: Color = hex(0x7880EE);
/// [`ACCENT`] at 14% alpha, for soft fills.
pub const ACCENT_SOFT: Color = with_alpha(ACCENT, 0.14);
/// Text and icons on solid danger fills.
pub const ON_SOLID: Color = hex(0xFFFFFF);

/// Positive state: connected, good latency.
pub const SUCCESS: Color = hex(0x4CC38A);
/// Intermediate state: connecting, medium latency.
pub const WARN: Color = hex(0xE5A93D);
/// Negative state and destructive actions.
pub const DANGER: Color = hex(0xE5575B);
/// Danger hover shade for solid fills.
pub const DANGER_HOVER: Color = hex(0xEC6C70);
/// Danger pressed shade for solid fills.
pub const DANGER_PRESSED: Color = hex(0xC9474B);
/// Danger color legible as text on dark backgrounds.
pub const DANGER_TEXT: Color = hex(0xEE7B7E);

/// Modal backdrop: flat black at 55% alpha.
pub const SCRIM: Color = with_alpha(hex(0x000000), 0.55);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_matches_rgb8() {
        assert_eq!(hex(0x3D7EFF), Color::from_rgb8(0x3D, 0x7E, 0xFF));
        assert_eq!(hex(0x000000), Color::BLACK);
        assert_eq!(hex(0xFFFFFF), Color::WHITE);
    }

    #[test]
    fn parses_all_supported_forms() {
        assert_eq!(parse_hex("#3d7eff"), Some(hex(0x3D7EFF)));
        assert_eq!(parse_hex("3D7EFF"), Some(hex(0x3D7EFF)));
        assert_eq!(parse_hex("  #3d7eff "), Some(hex(0x3D7EFF)));
        assert_eq!(parse_hex("#fff"), Some(Color::WHITE));
        assert_eq!(parse_hex("#0f0"), Some(Color::from_rgb8(0, 255, 0)));

        let translucent = parse_hex("#3d7eff24").unwrap_or(Color::BLACK);
        assert!((translucent.a - 36.0 / 255.0).abs() < 1e-6);
    }

    #[test]
    fn rejects_malformed_input_without_panicking() {
        for bad in [
            "",
            "#",
            "#12",
            "#12345",
            "#1234567",
            "#ggg",
            "#zzzzzz",
            "\u{e9}12345",
            "#3d7eff2",
            "##fff",
        ] {
            assert_eq!(parse_hex(bad), None, "{bad:?} must be rejected");
        }
    }

    #[test]
    fn accent_soft_is_fourteen_percent_accent() {
        assert_eq!(ACCENT_SOFT.r, ACCENT.r);
        assert_eq!(ACCENT_SOFT.g, ACCENT.g);
        assert_eq!(ACCENT_SOFT.b, ACCENT.b);
        assert!((ACCENT_SOFT.a - 0.14).abs() < f32::EPSILON);
    }
}
