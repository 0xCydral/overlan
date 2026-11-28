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

/// Points the generic sans-serif family at the desktop's UI font.
///
/// The text engine assumes "Open Sans", which most Linux desktops lack; text
/// then falls back to whichever installed font has the closest weight, so
/// titles can come out in a serif face. This asks fontconfig for the
/// configured sans-serif family and otherwise takes the first common one that
/// is installed. Call it once, before the first frame.
#[cfg(target_os = "linux")]
pub fn use_system_sans_serif() {
    use iced::advanced::graphics::text::font_system;

    const COMMON: [&str; 7] = [
        "Noto Sans",
        "Adwaita Sans",
        "Cantarell",
        "Ubuntu",
        "DejaVu Sans",
        "Liberation Sans",
        "Open Sans",
    ];

    let configured = std::process::Command::new("fc-match")
        .args(["--format=%{family[0]}", "sans-serif"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|family| family.trim().to_owned())
        .filter(|family| !family.is_empty());

    let Ok(mut system) = font_system().write() else {
        return;
    };
    let db = system.raw().db_mut();
    let installed = |family: &str| {
        db.faces()
            .any(|face| face.families.iter().any(|(name, _)| name == family))
    };
    let choice = configured.filter(|family| installed(family)).or_else(|| {
        COMMON
            .into_iter()
            .find(|family| installed(family))
            .map(str::to_owned)
    });
    if let Some(family) = choice {
        db.set_sans_serif_family(family);
    }
}
