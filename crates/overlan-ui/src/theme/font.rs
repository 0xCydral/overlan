//! Font tokens and the bundled font files.
//!
//! The interface uses Manrope, whose digits all share one width, and Geist
//! Mono where codes and logs need columns of characters. Both are under the
//! SIL Open Font License and bundled so the app looks the same on every
//! system. Load [`FILES`] into the application and make [`BODY`] its default
//! font.

use iced::Font;
use iced::font::{Family, Weight};

/// The font files to load at start-up.
pub const FILES: [&[u8]; 5] = [
    include_bytes!("../../assets/fonts/Manrope-Regular.ttf"),
    include_bytes!("../../assets/fonts/Manrope-Medium.ttf"),
    include_bytes!("../../assets/fonts/Manrope-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/Manrope-Bold.ttf"),
    include_bytes!("../../assets/fonts/GeistMono-Regular.ttf"),
];

const SANS: Family = Family::Name("Manrope");

/// The font of text that asks for no other: the design is set in medium.
pub const BODY: Font = MEDIUM;

/// Regular UI font: long reading, such as release notes.
pub const REGULAR: Font = Font {
    family: SANS,
    ..Font::DEFAULT
};

/// Medium UI font: everything without emphasis.
pub const MEDIUM: Font = Font {
    family: SANS,
    weight: Weight::Medium,
    ..Font::DEFAULT
};

/// Semibold UI font: names, buttons, values.
pub const SEMIBOLD: Font = Font {
    family: SANS,
    weight: Weight::Semibold,
    ..Font::DEFAULT
};

/// Bold UI font: titles and big figures.
pub const BOLD: Font = Font {
    family: SANS,
    weight: Weight::Bold,
    ..Font::DEFAULT
};

/// Monospace font, for codes and logs.
pub const MONO: Font = Font {
    family: Family::Name("Geist Mono"),
    ..Font::MONOSPACE
};
