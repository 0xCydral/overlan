//! The Overlan mark.
//!
//! The artwork lives in `assets/icon/` (SVG sources plus the rendered files;
//! `cargo run -p overlan-icon` regenerates them).

use iced::window::icon::{self, Icon};

/// The 64 px app icon, straight RGBA.
const ICON_64: &[u8] = include_bytes!("../../../assets/icon/overlan-64.rgba");

/// The logo as a vector image, for the app's header.
const LOGO_SVG: &[u8] = include_bytes!("../../../assets/icon/overlan-small.svg");

/// The logo at `size` x `size` logical pixels.
#[must_use]
pub fn logo(size: f32) -> iced::widget::Svg<'static> {
    iced::widget::svg(iced::widget::svg::Handle::from_memory(LOGO_SVG))
        .width(size)
        .height(size)
}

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
