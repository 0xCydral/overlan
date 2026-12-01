//! Font tokens and the bundled font files.
//!
//! The interface uses Geist (text) and Geist Mono (addresses and other
//! technical values), both under the SIL Open Font License and bundled so
//! the app looks the same on every system. Load [`FILES`] into the
//! application and make [`REGULAR`] its default font.

use iced::Font;
use iced::font::{Family, Weight};

/// The font files to load at start-up.
pub const FILES: [&[u8]; 5] = [
    include_bytes!("../../assets/fonts/Geist-Regular.ttf"),
    include_bytes!("../../assets/fonts/Geist-Medium.ttf"),
    include_bytes!("../../assets/fonts/Geist-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/Geist-Bold.ttf"),
    include_bytes!("../../assets/fonts/GeistMono-Regular.ttf"),
];

const SANS: Family = Family::Name("Geist");

/// Regular UI font.
pub const REGULAR: Font = Font {
    family: SANS,
    ..Font::DEFAULT
};

/// Medium UI font: labels of controls, names, navigation.
pub const MEDIUM: Font = Font {
    family: SANS,
    weight: Weight::Medium,
    ..Font::DEFAULT
};

/// Semibold UI font: section titles, emphasis.
pub const SEMIBOLD: Font = Font {
    family: SANS,
    weight: Weight::Semibold,
    ..Font::DEFAULT
};

/// Bold UI font: page titles.
pub const BOLD: Font = Font {
    family: SANS,
    weight: Weight::Bold,
    ..Font::DEFAULT
};

/// Monospace font, for IP addresses and technical values.
pub const MONO: Font = Font {
    family: Family::Name("Geist Mono"),
    ..Font::MONOSPACE
};
