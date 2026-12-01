//! Font tokens and the bundled font files.
//!
//! The interface uses Inter (text) and `JetBrains Mono` (addresses and other
//! technical values), both under the SIL Open Font License and bundled so the
//! app looks the same on every system. Load [`FILES`] into the application
//! and make [`REGULAR`] its default font.

use iced::Font;
use iced::font::{Family, Weight};

/// The font files to load at start-up.
pub const FILES: [&[u8]; 4] = [
    include_bytes!("../../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf"),
];

const INTER: Family = Family::Name("Inter");

/// Regular UI font.
pub const REGULAR: Font = Font {
    family: INTER,
    ..Font::DEFAULT
};

/// Medium UI font: labels of controls, names, navigation.
pub const MEDIUM: Font = Font {
    family: INTER,
    weight: Weight::Medium,
    ..Font::DEFAULT
};

/// Semibold UI font: titles.
pub const SEMIBOLD: Font = Font {
    family: INTER,
    weight: Weight::Semibold,
    ..Font::DEFAULT
};

/// Monospace font, for IP addresses and technical values.
pub const MONO: Font = Font {
    family: Family::Name("JetBrains Mono"),
    ..Font::MONOSPACE
};
