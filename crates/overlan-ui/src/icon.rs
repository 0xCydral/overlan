//! Icon set.
//!
//! Icons are small inline SVG documents (24x24 viewBox, 1.75 stroke, round
//! caps and joins, Lucide-style geometry) embedded in the binary as strings.
//! They are turned into widgets with [`svg::Handle::from_memory`] and
//! recolored at draw time through the SVG widget's color filter, so a single
//! black-stroked source serves every state and color:
//!
//! ```
//! use overlan_ui::icon::Icon;
//! use overlan_ui::theme::color;
//!
//! # fn view<'a, M: 'a>() -> iced::Element<'a, M> {
//! Icon::Shield.view(16.0, color::SUCCESS).into()
//! # }
//! ```
//!
//! The color filter replaces the RGB of every painted pixel and keeps its
//! alpha, which is also how the translucent track of the
//! [spinner](crate::widget::spinner) is drawn.
//!
//! Shapes follow the open [Lucide](https://lucide.dev) icon style (ISC
//! license).

use iced::widget::svg::{self, Svg};
use iced::{Color, Length};

/// Wraps the shapes of an icon into a complete SVG document.
macro_rules! stroke_svg {
    ($shapes:expr) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" "#,
            r##"stroke="#000" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">"##,
            $shapes,
            "</svg>"
        )
    };
}

/// The icons of the design system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    /// Power symbol.
    Power,
    /// Speech bubble.
    Chat,
    /// Question mark in a circle.
    Help,
    /// Shield.
    Shield,
    /// Cog.
    Gear,
    /// Two overlapping sheets.
    Copy,
    /// Left arrow.
    Back,
    /// Filled play triangle.
    Play,
    /// Right chevron.
    ChevronRight,
    /// Chevron pointing down (an open disclosure).
    ChevronDown,
    /// Paper plane.
    Send,
    /// Circular arrows.
    Refresh,
    /// Check mark.
    Check,
    /// Letter "i" in a circle.
    Info,
    /// Exclamation mark in a triangle.
    Alert,
    /// Two people.
    Users,
    /// Cross.
    Close,
    /// Two stacked server units.
    Server,
    /// Arrow pointing into a tray.
    Download,
    /// Sheet with a folded corner.
    File,
    /// Ascending signal bars.
    Signal,
    /// Game controller.
    Gamepad,
    /// Folder.
    Folder,
}

impl Icon {
    /// Every icon, in declaration order. Handy for galleries and tests.
    pub const ALL: [Self; 23] = [
        Self::Power,
        Self::Chat,
        Self::Help,
        Self::Shield,
        Self::Gear,
        Self::Copy,
        Self::Back,
        Self::Play,
        Self::ChevronRight,
        Self::ChevronDown,
        Self::Send,
        Self::Refresh,
        Self::Check,
        Self::Info,
        Self::Alert,
        Self::Users,
        Self::Close,
        Self::Server,
        Self::Download,
        Self::File,
        Self::Signal,
        Self::Gamepad,
        Self::Folder,
    ];

    /// A short human-readable name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Power => "power",
            Self::Chat => "chat",
            Self::Help => "help",
            Self::Shield => "shield",
            Self::Gear => "gear",
            Self::Copy => "copy",
            Self::Back => "back",
            Self::Play => "play",
            Self::ChevronRight => "chevron-right",
            Self::ChevronDown => "chevron-down",
            Self::Send => "send",
            Self::Refresh => "refresh",
            Self::Check => "check",
            Self::Info => "info",
            Self::Alert => "alert",
            Self::Users => "users",
            Self::Close => "close",
            Self::Server => "server",
            Self::Download => "download",
            Self::File => "file",
            Self::Signal => "signal",
            Self::Gamepad => "gamepad",
            Self::Folder => "folder",
        }
    }

    /// The SVG document of the icon (black strokes on a transparent
    /// background).
    #[must_use]
    pub const fn source(self) -> &'static str {
        match self {
            Self::Power => stroke_svg!(r#"<path d="M12 2v10"/><path d="M18.4 6.6a9 9 0 1 1-12.77.04"/>"#),
            Self::Chat => {
                stroke_svg!(r#"<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>"#)
            }
            Self::Help => stroke_svg!(
                r#"<circle cx="12" cy="12" r="10"/><path d="M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3"/><path d="M12 17h.01"/>"#
            ),
            Self::Shield => stroke_svg!(
                r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>"#
            ),
            Self::Gear => stroke_svg!(
                r#"<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/>"#
            ),
            Self::Copy => stroke_svg!(
                r#"<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#
            ),
            Self::Back => stroke_svg!(r#"<path d="m12 19-7-7 7-7"/><path d="M19 12H5"/>"#),
            Self::Play => stroke_svg!(r##"<polygon points="7 4 20 12 7 20 7 4" fill="#000"/>"##),
            Self::ChevronRight => stroke_svg!(r#"<path d="m9 18 6-6-6-6"/>"#),
            Self::ChevronDown => stroke_svg!(r#"<path d="m6 9 6 6 6-6"/>"#),
            Self::Send => stroke_svg!(
                r#"<path d="M14.536 21.686a.5.5 0 0 0 .937-.024l6.5-19a.496.496 0 0 0-.635-.635l-19 6.5a.5.5 0 0 0-.024.937l7.93 3.18a2 2 0 0 1 1.112 1.11z"/><path d="m21.854 2.147-10.94 10.939"/>"#
            ),
            Self::Refresh => stroke_svg!(
                r#"<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>"#
            ),
            Self::Check => stroke_svg!(r#"<path d="M20 6 9 17l-5-5"/>"#),
            Self::Info => {
                stroke_svg!(r#"<circle cx="12" cy="12" r="10"/><path d="M12 16v-4"/><path d="M12 8h.01"/>"#)
            }
            Self::Alert => stroke_svg!(
                r#"<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"/><path d="M12 9v4"/><path d="M12 17h.01"/>"#
            ),
            Self::Users => stroke_svg!(
                r#"<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M22 21v-2a4 4 0 0 0-3-3.87"/><path d="M16 3.13a4 4 0 0 1 0 7.75"/>"#
            ),
            Self::Close => stroke_svg!(r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#),
            Self::Server => stroke_svg!(
                r#"<rect width="20" height="8" x="2" y="2" rx="2" ry="2"/><rect width="20" height="8" x="2" y="14" rx="2" ry="2"/><path d="M6 6h.01"/><path d="M6 18h.01"/>"#
            ),
            Self::Download => stroke_svg!(
                r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" x2="12" y1="15" y2="3"/>"#
            ),
            Self::File => stroke_svg!(
                r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>"#
            ),
            Self::Signal => stroke_svg!(
                r#"<path d="M2 20h.01"/><path d="M7 20v-4"/><path d="M12 20v-8"/><path d="M17 20V8"/><path d="M22 4v16"/>"#
            ),
            Self::Gamepad => stroke_svg!(
                r#"<line x1="6" x2="10" y1="11" y2="11"/><line x1="8" x2="8" y1="9" y2="13"/><line x1="15" x2="15.01" y1="12" y2="12"/><line x1="18" x2="18.01" y1="10" y2="10"/><path d="M17.32 5H6.68a4 4 0 0 0-3.978 3.59c-.006.052-.01.101-.017.152C2.604 9.416 2 14.456 2 16a3 3 0 0 0 3 3c1 0 1.5-.5 2-1l1.414-1.414A2 2 0 0 1 9.828 16h4.344a2 2 0 0 1 1.414.586L17 18c.5.5 1 1 2 1a3 3 0 0 0 3-3c0-1.545-.604-6.584-.685-7.258-.007-.05-.011-.1-.017-.151A4 4 0 0 0 17.32 5z"/>"#
            ),
            Self::Folder => stroke_svg!(
                r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#
            ),
        }
    }

    /// The SVG [`Handle`](svg::Handle) of the icon.
    #[must_use]
    pub fn handle(self) -> svg::Handle {
        svg::Handle::from_memory(self.source().as_bytes())
    }

    /// Builds an [`Svg`] widget of `size` x `size` logical pixels painted in
    /// `color`.
    #[must_use]
    pub fn view(self, size: f32, color: Color) -> Svg<'static> {
        svg(self.handle(), size, color)
    }
}

/// Builds a square [`Svg`] widget from `handle`, recolored to `color`.
///
/// Used for both the icon set and the bespoke spinner / power-ring graphics.
#[must_use]
pub fn svg(handle: svg::Handle, size: f32, color: Color) -> Svg<'static> {
    Svg::new(handle)
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_theme, _status| svg::Style { color: Some(color) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_icon_is_a_well_formed_svg_document() {
        for icon in Icon::ALL {
            let source = icon.source();
            assert!(source.starts_with("<svg "), "{}", icon.name());
            assert!(source.ends_with("</svg>"), "{}", icon.name());
            assert!(source.contains(r#"viewBox="0 0 24 24""#), "{}", icon.name());
            assert!(source.contains(r#"stroke-width="1.75""#), "{}", icon.name());
        }
    }

    #[test]
    fn icons_have_unique_names_and_sources() {
        let names: HashSet<_> = Icon::ALL.iter().map(|i| i.name()).collect();
        let sources: HashSet<_> = Icon::ALL.iter().map(|i| i.source()).collect();
        assert_eq!(names.len(), Icon::ALL.len());
        assert_eq!(sources.len(), Icon::ALL.len());
    }
}
