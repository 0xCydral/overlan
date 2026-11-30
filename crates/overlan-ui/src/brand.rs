//! The Overlan mark.
//!
//! The artwork lives in `assets/icon/` (SVG sources plus the rendered files;
//! `cargo run -p overlan-icon` regenerates them).

use iced::window::icon::{self, Icon};

/// The 64 px app icon, straight RGBA.
const ICON_64: &[u8] = include_bytes!("../../../assets/icon/overlan-64.rgba");

/// The window icon (title bar, taskbar, Alt+Tab, Linux docks).
#[must_use]
pub fn window_icon() -> Option<Icon> {
    icon::from_rgba(ICON_64.to_vec(), 64, 64).ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_window_icon_decodes() {
        assert!(super::window_icon().is_some());
    }
}
