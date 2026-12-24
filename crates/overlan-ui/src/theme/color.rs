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

/// Window ground: the sidebar and the frame around the sheet.
pub const BG: Color = hex(0x08090A);
/// The inset sheet that holds the current page.
pub const PANEL: Color = hex(0x101112);
/// Lists and cards sitting on [`PANEL`].
pub const SURFACE: Color = hex(0x161718);
/// Popovers, dialogs and raised blocks.
pub const RAISED: Color = hex(0x1B1C1D);
/// Hover background for rows and controls.
pub const HOVER: Color = hex(0x1B1C1D);
/// Pressed or active background, and the highlighted menu item.
pub const ACTIVE: Color = hex(0x2B2D31);
/// Selected row or navigation item.
pub const SELECT: Color = hex(0x212224);
/// Default 1px border and dividers.
pub const BORDER: Color = hex(0x23252A);
/// Border for interactive controls and popovers.
pub const BORDER_STRONG: Color = hex(0x34373D);
/// Strongest neutral: hovered fields, scroll thumbs.
pub const BORDER_STRONGER: Color = hex(0x4A4E56);

/// Primary text.
pub const TEXT: Color = hex(0xF7F8F8);
/// Soft text: values in a row, a chat message, inactive tabs.
pub const TEXT_SOFT: Color = hex(0xC5C8CD);
/// Quiet text: descriptions, units, second lines.
pub const TEXT_2: Color = hex(0x979CA5);
/// Muted text: column names, placeholders, disabled labels, idle icons.
pub const MUTED: Color = hex(0x8A8F98);

/// The main action of a view: an off-white fill.
pub const PRIMARY: Color = hex(0xE3E4E6);
/// Text and icons on [`PRIMARY`].
pub const ON_PRIMARY: Color = hex(0x08090A);

/// The one blue: the route in use, focus, the chosen option.
pub const ACCENT: Color = hex(0x3F79F3);
/// [`ACCENT`] when hovered.
pub const ACCENT_HOVER: Color = hex(0x5A8DF6);
/// The blue legible as text and icons on dark planes.
pub const ACCENT_TEXT: Color = hex(0x8DB4FF);
/// The ambient light on the sheet, a cool white.
pub const AMBIENT: Color = hex(0x9EBDFF);
/// [`ACCENT_TEXT`] when hovered.
pub const ACCENT_TEXT_HOVER: Color = hex(0xACC8FF);
/// Text and icons on solid [`ACCENT`] fills.
pub const ON_SOLID: Color = hex(0xFFFFFF);

/// Live: online, an open room.
pub const SUCCESS: Color = hex(0x3ECF8E);
/// Attention: connecting, medium latency.
pub const WARN: Color = hex(0xFFC531);
/// Danger: failures and destructive actions.
pub const DANGER: Color = hex(0xFF9696);
/// Danger color as text.
pub const DANGER_TEXT: Color = DANGER;

/// Modal backdrop.
pub const SCRIM: Color = with_alpha(hex(0x040506), 0.62);

/// White laid over a plane at `alpha`: every light tint of the design is
/// one, so it works on any of the planes.
#[must_use]
pub const fn white(alpha: f32) -> Color {
    with_alpha(hex(0xFFFFFF), alpha)
}

/// Black laid over a plane at `alpha`: wells and shadows.
#[must_use]
pub const fn black(alpha: f32) -> Color {
    with_alpha(hex(0x000000), alpha)
}

/// The thin lines between rows and facts.
pub const LINE: Color = white(0.05);
/// The 1px ring around every plane.
pub const RING: Color = white(0.055);
/// The light on the top edge of a plane, over its [`RING`].
pub const EDGE: Color = white(0.07);

// The materials: see `style::light` for how they are lit.

/// The sheet where the light falls on it.
pub const SHEET_TOP: Color = hex(0x131415);
/// The raised panel at its top.
pub const PANEL_TOP: Color = hex(0x1E1F20);
/// The raised panel further down.
pub const PANEL_LOW: Color = hex(0x17181A);
/// A solid block (a tile, a keycap, a node) at its top.
pub const BLOCK_TOP: Color = hex(0x26282B);
/// A solid block at its foot.
pub const BLOCK_LOW: Color = hex(0x1C1D1F);
/// The bright edge of a solid block or button.
pub const BLOCK_EDGE: Color = hex(0x36383B);
/// The ring of a solid block or button.
pub const BLOCK_RING: Color = hex(0x2E3033);
/// The room bar at its top.
pub const BAR_TOP: Color = hex(0x212223);
/// A popover, and a button, at its top.
pub const POPOVER_TOP: Color = hex(0x27292C);
/// A popover, and a button, at its foot.
pub const POPOVER_LOW: Color = hex(0x1F2123);
/// The ring of a popover.
pub const POPOVER_RING: Color = hex(0x36383C);
/// A tooltip or toast at its top.
pub const BUBBLE_TOP: Color = hex(0x2B2D31);
/// A tooltip or toast at its foot.
pub const BUBBLE_LOW: Color = hex(0x232528);
/// The ring of a tooltip or toast.
pub const BUBBLE_RING: Color = hex(0x3A3C41);
/// The chosen segment at its top.
pub const SEGMENT_TOP: Color = hex(0x313439);
/// The chosen segment at its foot.
pub const SEGMENT_LOW: Color = hex(0x27292D);
/// The bright edge of the chosen segment.
pub const SEGMENT_EDGE: Color = hex(0x43464B);
/// The primary button at its top.
pub const PRIMARY_TOP: Color = hex(0xF4F5F6);
/// The primary button at its foot.
pub const PRIMARY_LOW: Color = hex(0xD6D8DC);
/// The ring of the primary button.
pub const PRIMARY_RING: Color = hex(0xE9EAEC);
/// Behind the quick actions of a row under the pointer.
pub const ROW_BACKING: Color = hex(0x18191A);
/// Behind the quick actions of the chosen row.
pub const CHOSEN_BACKING: Color = hex(0x222324);
/// The quiet end of a meter.
pub const METER_FROM: Color = hex(0x7E848E);
/// A mark on a scale that is not the one meant.
pub const PIN: Color = hex(0x80858F);
/// The ends of the line in use, a shade under [`ACCENT`]; also the fill that
/// white text sits on, which [`ACCENT`] is too light for.
pub const ACCENT_DEEP: Color = hex(0x2F62C8);
/// The gap around the ends of a line.
pub const PORT_RING: Color = hex(0x1B1C1E);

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

    /// The WCAG contrast ratio of `text` over `ground`.
    fn contrast(text: Color, ground: Color) -> f32 {
        let light = |c: Color| {
            let linear = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
        };
        let (a, b) = (light(text), light(ground));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// `tone` laid over `ground` at its alpha.
    fn laid(tone: Color, ground: Color) -> Color {
        let mix = |t: f32, g: f32| t * tone.a + g * (1.0 - tone.a);
        Color::from_rgb(
            mix(tone.r, ground.r),
            mix(tone.g, ground.g),
            mix(tone.b, ground.b),
        )
    }

    #[test]
    fn text_that_carries_information_meets_aa_on_its_planes() {
        let texts = [
            TEXT,
            TEXT_SOFT,
            TEXT_2,
            MUTED,
            ACCENT_TEXT,
            DANGER_TEXT,
            SUCCESS,
            WARN,
        ];
        for ground in [BG, PANEL, SURFACE, RAISED] {
            for text in texts {
                assert!(contrast(text, ground) >= 4.5, "{text:?} on {ground:?}");
            }
        }
        // Raised planes carry the brighter texts only.
        for ground in [POPOVER_TOP, BLOCK_TOP, ACTIVE] {
            for text in [TEXT, TEXT_SOFT, TEXT_2, ACCENT_TEXT, DANGER_TEXT] {
                assert!(contrast(text, ground) >= 4.5, "{text:?} on {ground:?}");
            }
        }
        // The line of a menu under the pointer.
        let hovered = laid(white(0.1), POPOVER_TOP);
        assert!(contrast(TEXT_SOFT, hovered) >= 4.5);
        // The count badge, and the main button.
        assert!(contrast(ON_SOLID, ACCENT_DEEP) >= 4.5);
        assert!(contrast(ON_PRIMARY, PRIMARY) >= 4.5);
    }

    #[test]
    fn light_and_dark_keep_their_alpha() {
        assert_eq!(white(0.5), with_alpha(Color::WHITE, 0.5));
        assert_eq!(black(0.3), with_alpha(Color::BLACK, 0.3));
    }
}
