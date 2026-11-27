//! Font tokens.
//!
//! The UI uses the platform sans-serif font for text and the platform
//! monospace font for IP addresses. No font files are bundled.

use iced::Font;
use iced::font::Weight;

/// Regular UI font.
pub const REGULAR: Font = Font::DEFAULT;

/// Semibold UI font, for titles and emphasis.
pub const SEMIBOLD: Font = Font {
    weight: Weight::Semibold,
    ..Font::DEFAULT
};

/// Monospace font, for IP addresses and technical values.
pub const MONO: Font = Font::MONOSPACE;
