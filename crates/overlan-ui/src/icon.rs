//! Icon set.
//!
//! Icons are small inline SVG documents (24x24 viewBox, 1.75 stroke, round
//! caps and joins, Lucide geometry) embedded in the binary as strings. They
//! are turned into widgets with [`svg::Handle::from_memory`] and recolored at
//! draw time through the SVG widget's color filter, so a single black-stroked
//! source serves every state and color:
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
//! Shapes are from the open [Lucide](https://lucide.dev) icon set (ISC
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
    /// Play triangle.
    Play,
    /// Left chevron.
    ChevronLeft,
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
    /// Letter i in a circle.
    Info,
    /// Exclamation mark in a triangle.
    Alert,
    /// Two people.
    Users,
    /// One person.
    User,
    /// A person with a plus sign.
    UserPlus,
    /// A person with a minus sign.
    UserMinus,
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
    /// Books on a shelf: a library of games.
    Library,
    /// Magnifying glass.
    Search,
    /// Three lines of decreasing length.
    Filter,
    /// Arrows up and down.
    Sort,
    /// Three dots in a row.
    More,
    /// A screen on a stand.
    Monitor,
    /// Two arrows in opposite directions: a direct path.
    Route,
    /// Two chain links.
    Link,
    /// A chip.
    Cpu,
    /// A clock face.
    Clock,
    /// A globe.
    Globe,
    /// A speaker with sound waves.
    Volume,
    /// A bin.
    Trash,
    /// A key.
    Key,
    /// A wrench.
    Wrench,
    /// An arrow leaving a door.
    LogOut,
    /// Lines of a list.
    List,
    /// A pulse line.
    Activity,
    /// A plus sign.
    Plus,
    /// A box.
    Archive,
    /// A keyboard.
    Keyboard,
    /// A padlock.
    Lock,
    /// A balance: licenses.
    Scale,
    /// Sliders: general preferences.
    Sliders,
    /// A check in a circle.
    CheckCircle,
    /// A small dot.
    Dot,
    /// Three linked computers.
    Network,
    /// A frame split in rows.
    Rows,
    /// Four tiles.
    Cards,
    /// A cross in a circle.
    XCircle,
    /// A stethoscope: diagnostics.
    Stethoscope,
    /// The at sign: mention someone.
    AtSign,
    /// A megaphone: announce something.
    Megaphone,
    /// A window with a panel at its right.
    PanelRight,
    /// Two plugs joined by a cable.
    Cable,
    /// A crown: the owner of the network.
    Crown,
    /// Radio waves: a router.
    Wifi,
}

impl Icon {
    /// Every icon, in declaration order. Handy for galleries and tests.
    pub const ALL: [Self; 64] = [
        Self::Power,
        Self::Chat,
        Self::Help,
        Self::Shield,
        Self::Gear,
        Self::Copy,
        Self::Back,
        Self::Play,
        Self::ChevronLeft,
        Self::ChevronRight,
        Self::ChevronDown,
        Self::Send,
        Self::Refresh,
        Self::Check,
        Self::Info,
        Self::Alert,
        Self::Users,
        Self::User,
        Self::UserPlus,
        Self::UserMinus,
        Self::Close,
        Self::Server,
        Self::Download,
        Self::File,
        Self::Signal,
        Self::Gamepad,
        Self::Folder,
        Self::Library,
        Self::Search,
        Self::Filter,
        Self::Sort,
        Self::More,
        Self::Monitor,
        Self::Route,
        Self::Link,
        Self::Cpu,
        Self::Clock,
        Self::Globe,
        Self::Volume,
        Self::Trash,
        Self::Key,
        Self::Wrench,
        Self::LogOut,
        Self::List,
        Self::Activity,
        Self::Plus,
        Self::Archive,
        Self::Keyboard,
        Self::Lock,
        Self::Scale,
        Self::Sliders,
        Self::CheckCircle,
        Self::Dot,
        Self::Network,
        Self::Rows,
        Self::Cards,
        Self::XCircle,
        Self::Stethoscope,
        Self::AtSign,
        Self::Megaphone,
        Self::PanelRight,
        Self::Cable,
        Self::Crown,
        Self::Wifi,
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
            Self::ChevronLeft => "chevron-left",
            Self::ChevronRight => "chevron-right",
            Self::ChevronDown => "chevron-down",
            Self::Send => "send",
            Self::Refresh => "refresh",
            Self::Check => "check",
            Self::Info => "info",
            Self::Alert => "alert",
            Self::Users => "users",
            Self::User => "user",
            Self::UserPlus => "user-plus",
            Self::UserMinus => "user-minus",
            Self::Close => "close",
            Self::Server => "server",
            Self::Download => "download",
            Self::File => "file",
            Self::Signal => "signal",
            Self::Gamepad => "gamepad",
            Self::Folder => "folder",
            Self::Library => "library",
            Self::Search => "search",
            Self::Filter => "filter",
            Self::Sort => "sort",
            Self::More => "more",
            Self::Monitor => "monitor",
            Self::Route => "route",
            Self::Link => "link",
            Self::Cpu => "cpu",
            Self::Clock => "clock",
            Self::Globe => "globe",
            Self::Volume => "volume",
            Self::Trash => "trash",
            Self::Key => "key",
            Self::Wrench => "wrench",
            Self::LogOut => "log-out",
            Self::List => "list",
            Self::Activity => "activity",
            Self::Plus => "plus",
            Self::Archive => "archive",
            Self::Keyboard => "keyboard",
            Self::Lock => "lock",
            Self::Scale => "scale",
            Self::Sliders => "sliders",
            Self::CheckCircle => "check-circle",
            Self::Dot => "dot",
            Self::Network => "network",
            Self::Rows => "rows",
            Self::Cards => "cards",
            Self::XCircle => "x-circle",
            Self::Stethoscope => "stethoscope",
            Self::AtSign => "at-sign",
            Self::Megaphone => "megaphone",
            Self::PanelRight => "panel-right",
            Self::Cable => "cable",
            Self::Crown => "crown",
            Self::Wifi => "wifi",
        }
    }

    /// The SVG document of the icon (black strokes on a transparent
    /// background).
    #[must_use]
    #[allow(clippy::too_many_lines)]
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
            Self::Play => stroke_svg!(r#"<polygon points="6 3 20 12 6 21 6 3"/>"#),
            Self::ChevronLeft => stroke_svg!(r#"<path d="m15 18-6-6 6-6"/>"#),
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
            Self::User => stroke_svg!(
                r#"<path d="M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2"/><circle cx="12" cy="7" r="4"/>"#
            ),
            Self::UserPlus => stroke_svg!(
                r#"<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><line x1="19" x2="19" y1="8" y2="14"/><line x1="22" x2="16" y1="11" y2="11"/>"#
            ),
            Self::UserMinus => stroke_svg!(
                r#"<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><line x1="22" x2="16" y1="11" y2="11"/>"#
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
            Self::Library => stroke_svg!(
                r#"<path d="m16 6 4 14"/><path d="M12 6v14"/><path d="M8 8v12"/><path d="M4 4v16"/>"#
            ),
            Self::Search => stroke_svg!(r#"<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>"#),
            Self::Filter => stroke_svg!(r#"<path d="M3 6h18"/><path d="M7 12h10"/><path d="M10 18h4"/>"#),
            Self::Sort => stroke_svg!(
                r#"<path d="m21 16-4 4-4-4"/><path d="M17 20V4"/><path d="m3 8 4-4 4 4"/><path d="M7 4v16"/>"#
            ),
            Self::More => stroke_svg!(
                r#"<circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/>"#
            ),
            Self::Monitor => stroke_svg!(
                r#"<rect width="20" height="14" x="2" y="3" rx="2"/><line x1="8" x2="16" y1="21" y2="21"/><line x1="12" x2="12" y1="17" y2="21"/>"#
            ),
            Self::Route => stroke_svg!(
                r#"<path d="M8 3 4 7l4 4"/><path d="M4 7h16"/><path d="m16 21 4-4-4-4"/><path d="M20 17H4"/>"#
            ),
            Self::Link => stroke_svg!(
                r#"<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>"#
            ),
            Self::Cpu => stroke_svg!(
                r#"<rect width="16" height="16" x="4" y="4" rx="2"/><rect width="6" height="6" x="9" y="9" rx="1"/><path d="M15 2v2"/><path d="M15 20v2"/><path d="M2 15h2"/><path d="M2 9h2"/><path d="M20 15h2"/><path d="M20 9h2"/><path d="M9 2v2"/><path d="M9 20v2"/>"#
            ),
            Self::Clock => {
                stroke_svg!(r#"<circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/>"#)
            }
            Self::Globe => stroke_svg!(
                r#"<circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/>"#
            ),
            Self::Volume => stroke_svg!(
                r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/>"#
            ),
            Self::Trash => stroke_svg!(
                r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#
            ),
            Self::Key => stroke_svg!(
                r#"<path d="m15.5 7.5 2.3 2.3a1 1 0 0 0 1.4 0l2.1-2.1a1 1 0 0 0 0-1.4L19 4"/><path d="m21 2-9.6 9.6"/><circle cx="7.5" cy="15.5" r="5.5"/>"#
            ),
            Self::Wrench => stroke_svg!(
                r#"<path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"/>"#
            ),
            Self::LogOut => stroke_svg!(
                r#"<path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><polyline points="16 17 21 12 16 7"/><line x1="21" x2="9" y1="12" y2="12"/>"#
            ),
            Self::List => stroke_svg!(
                r#"<path d="M3 12h.01"/><path d="M3 18h.01"/><path d="M3 6h.01"/><path d="M8 12h13"/><path d="M8 18h13"/><path d="M8 6h13"/>"#
            ),
            Self::Activity => stroke_svg!(
                r#"<path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"/>"#
            ),
            Self::Plus => stroke_svg!(r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#),
            Self::Archive => stroke_svg!(
                r#"<rect width="20" height="5" x="2" y="3" rx="1"/><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8"/><path d="M10 12h4"/>"#
            ),
            Self::Keyboard => stroke_svg!(
                r#"<path d="M10 8h.01"/><path d="M12 12h.01"/><path d="M14 8h.01"/><path d="M16 12h.01"/><path d="M18 8h.01"/><path d="M6 8h.01"/><path d="M7 16h10"/><path d="M8 12h.01"/><rect width="20" height="16" x="2" y="4" rx="2"/>"#
            ),
            Self::Lock => stroke_svg!(
                r#"<rect width="18" height="11" x="3" y="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>"#
            ),
            Self::Scale => stroke_svg!(
                r#"<path d="m16 16 3-8 3 8c-.87.65-1.92 1-3 1s-2.13-.35-3-1Z"/><path d="m2 16 3-8 3 8c-.87.65-1.92 1-3 1s-2.13-.35-3-1Z"/><path d="M7 21h10"/><path d="M12 3v18"/><path d="M3 7h2c2 0 5-1 7-2 2 1 5 2 7 2h2"/>"#
            ),
            Self::Sliders => stroke_svg!(
                r#"<line x1="21" x2="14" y1="4" y2="4"/><line x1="10" x2="3" y1="4" y2="4"/><line x1="21" x2="12" y1="12" y2="12"/><line x1="8" x2="3" y1="12" y2="12"/><line x1="21" x2="16" y1="20" y2="20"/><line x1="12" x2="3" y1="20" y2="20"/><line x1="14" x2="14" y1="2" y2="6"/><line x1="8" x2="8" y1="10" y2="14"/><line x1="16" x2="16" y1="18" y2="22"/>"#
            ),
            Self::CheckCircle => stroke_svg!(r#"<circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/>"#),
            Self::Dot => stroke_svg!(r#"<circle cx="12" cy="12" r="2.5"/>"#),
            Self::Network => stroke_svg!(
                r#"<rect x="16" y="16" width="6" height="6" rx="1"/><rect x="2" y="16" width="6" height="6" rx="1"/><rect x="9" y="2" width="6" height="6" rx="1"/><path d="M5 16v-3a1 1 0 0 1 1-1h12a1 1 0 0 1 1 1v3"/><path d="M12 12V8"/>"#
            ),
            Self::Rows => stroke_svg!(
                r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M21 9H3"/><path d="M21 15H3"/>"#
            ),
            Self::Cards => stroke_svg!(
                r#"<rect width="7" height="7" x="3" y="3" rx="1"/><rect width="7" height="7" x="14" y="3" rx="1"/><rect width="7" height="7" x="14" y="14" rx="1"/><rect width="7" height="7" x="3" y="14" rx="1"/>"#
            ),
            Self::XCircle => {
                stroke_svg!(r#"<circle cx="12" cy="12" r="10"/><path d="m15 9-6 6"/><path d="m9 9 6 6"/>"#)
            }
            Self::AtSign => stroke_svg!(
                r#"<circle cx="12" cy="12" r="4"/><path d="M16 8v5a3 3 0 0 0 6 0v-1a10 10 0 1 0-4 8"/>"#
            ),
            Self::Megaphone => stroke_svg!(
                r#"<path d="M11 6a13 13 0 0 0 8.4-2.8A1 1 0 0 1 21 4v12a1 1 0 0 1-1.6.8A13 13 0 0 0 11 14H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2z"/><path d="M6 14a12 12 0 0 0 2.4 7.2 2 2 0 0 0 3.2-2.4A8 8 0 0 1 10 14"/><path d="M8 6v8"/>"#
            ),
            Self::PanelRight => {
                stroke_svg!(r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/>"#)
            }
            Self::Crown => stroke_svg!(
                r#"<path d="M11.562 3.266a.5.5 0 0 1 .876 0L15.39 8.87a1 1 0 0 0 1.516.294L21.183 5.5a.5.5 0 0 1 .798.519l-2.834 10.246a1 1 0 0 1-.956.734H5.81a1 1 0 0 1-.957-.734L2.02 6.02a.5.5 0 0 1 .798-.519l4.276 3.664a1 1 0 0 0 1.516-.294z"/> <path d="M5 21h14"/>"#
            ),
            Self::Wifi => stroke_svg!(
                r#"<path d="M12 20h.01"/> <path d="M2 8.82a15 15 0 0 1 20 0"/> <path d="M5 12.859a10 10 0 0 1 14 0"/> <path d="M8.5 16.429a5 5 0 0 1 7 0"/>"#
            ),
            Self::Cable => stroke_svg!(
                r#"<path d="M17 19a1 1 0 0 1-1-1v-2a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v2a1 1 0 0 1-1 1z"/><path d="M17 21v-2"/><path d="M19 14V6.5a1 1 0 0 0-7 0v11a1 1 0 0 1-7 0V10"/><path d="M21 21v-2"/><path d="M3 5V3"/><path d="M4 10a2 2 0 0 1-2-2V6a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2a2 2 0 0 1-2 2z"/><path d="M7 5V3"/>"#
            ),
            Self::Stethoscope => stroke_svg!(
                r#"<path d="M11 2v2"/><path d="M5 2v2"/><path d="M5 3H4a2 2 0 0 0-2 2v4a6 6 0 0 0 12 0V5a2 2 0 0 0-2-2h-1"/><path d="M8 15a6 6 0 0 0 12 0v-3"/><circle cx="20" cy="10" r="2"/>"#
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

    /// Like [`view`](Self::view), as an element that fits any container.
    #[must_use]
    pub fn glyph<'a, Message: 'a>(self, size: f32, color: Color) -> iced::Element<'a, Message> {
        self.view(size, color).into()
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
