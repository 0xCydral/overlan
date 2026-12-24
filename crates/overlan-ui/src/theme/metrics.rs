//! Size, spacing and typography metrics, in logical pixels.
//!
//! The constants are the design at its usual size. [`Metrics`] holds the few
//! values that change with the window (text, rows, gutters): build it once
//! per view with [`Metrics::for_window`] and hand it to the widgets.

use iced::Size;

/// Corner radius for controls, rows and wells.
pub const RADIUS: f32 = 8.0;
/// Corner radius for cards and the inspector panel.
pub const RADIUS_CARD: f32 = 10.0;
/// Corner radius for popovers and dialogs.
pub const RADIUS_DIALOG: f32 = 12.0;
/// Corner radius for the sheet.
pub const RADIUS_SHEET: f32 = 16.0;
/// Corner radius for controls inside another control.
pub const RADIUS_SMALL: f32 = 6.0;
/// Width of every border.
pub const BORDER_WIDTH: f32 = 1.0;

/// Height of a regular control (button, input, select).
pub const CONTROL_HEIGHT: f32 = 32.0;
/// Height of a small control.
pub const CONTROL_HEIGHT_SMALL: f32 = 28.0;
/// Height of a large control (the main action of a page).
pub const CONTROL_HEIGHT_BLOCK: f32 = 40.0;
/// Height of a list row.
pub const ROW_HEIGHT: f32 = 46.0;
/// Height of a navigation or menu item.
pub const ITEM_HEIGHT: f32 = 32.0;

/// Large title size (a game's name).
pub const TEXT_DISPLAY: f32 = 22.0;
/// Page title size.
pub const TEXT_TITLE: f32 = 20.0;
/// Section titles and big values.
pub const TEXT_LARGE: f32 = 15.0;
/// Base font size.
pub const TEXT_BASE: f32 = 13.0;
/// Small font size, for secondary lines.
pub const TEXT_SMALL: f32 = 12.0;
/// Caption font size, for keys and badges.
pub const TEXT_CAPTION: f32 = 11.0;

/// Default icon size.
pub const ICON: f32 = 16.0;
/// Small icon size.
pub const ICON_SMALL: f32 = 14.0;

/// Spacing scale: 4.
pub const SPACE_XS: f32 = 4.0;
/// Spacing scale: 8.
pub const SPACE_SM: f32 = 8.0;
/// Spacing scale: 12.
pub const SPACE_MD: f32 = 12.0;
/// Spacing scale: 16.
pub const SPACE_LG: f32 = 16.0;
/// Spacing scale: 20.
pub const SPACE_XM: f32 = 20.0;
/// Spacing scale: 24.
pub const SPACE_XL: f32 = 24.0;
/// Spacing scale: 32.
pub const SPACE_XXL: f32 = 32.0;

/// Space between the sheet's edge and the panels inside it.
pub const INSET: f32 = 6.0;

/// Widest the content of a page grows, centered in the window.
pub const CONTENT_WIDTH: f32 = 1080.0;
/// Space between the content and the window edges.
pub const GUTTER: f32 = 24.0;
/// Height of a row of tabs.
pub const TABS_HEIGHT: f32 = 38.0;

/// The sizes that follow the window: larger on a big screen, tighter in a
/// short one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    /// Second lines, column names, chips.
    pub small: f32,
    /// Everything without a role of its own.
    pub body: f32,
    /// Section titles and the values of a strip.
    pub lead: f32,
    /// The title of a page or panel.
    pub title: f32,
    /// The one big number of a view.
    pub figure: f32,
    /// Height of a control.
    pub control: f32,
    /// Height of a row of people.
    pub row: f32,
    /// Height of a row of games.
    pub game_row: f32,
    /// Height of the head of a page.
    pub head: f32,
    /// Space between content and the edge of its pane.
    pub pad: f32,
    /// Space between two sections.
    pub gap: f32,
}

impl Metrics {
    /// The design at its usual size.
    pub const REGULAR: Self = Self {
        small: TEXT_SMALL,
        body: TEXT_BASE,
        lead: TEXT_LARGE,
        title: TEXT_TITLE,
        figure: 40.0,
        control: CONTROL_HEIGHT,
        row: ROW_HEIGHT,
        game_row: 56.0,
        head: 64.0,
        pad: 20.0,
        gap: 24.0,
    };

    /// Windows of at least [`Metrics::LARGE_FROM`], such as a 2560x1440 screen.
    pub const LARGE: Self = Self {
        small: 13.0,
        body: 14.0,
        lead: 16.0,
        title: 22.0,
        figure: 44.0,
        control: 34.0,
        row: 56.0,
        game_row: 68.0,
        head: 72.0,
        pad: 28.0,
        gap: 32.0,
    };

    /// The smallest window drawn with [`Metrics::LARGE`].
    pub const LARGE_FROM: Size = Size::new(1900.0, 1268.0);
    /// Windows shorter than this get tighter rows and gutters.
    pub const SHORT_BELOW: f32 = 668.0;

    /// The metrics for a window whose content area is `window`.
    #[must_use]
    pub fn for_window(window: Size) -> Self {
        if window.width >= Self::LARGE_FROM.width && window.height >= Self::LARGE_FROM.height {
            Self::LARGE
        } else if window.height < Self::SHORT_BELOW {
            Self {
                row: 42.0,
                head: 56.0,
                pad: 16.0,
                gap: 18.0,
                ..Self::REGULAR
            }
        } else {
            Self::REGULAR
        }
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self::REGULAR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_follow_the_window() {
        let of = |width, height| Metrics::for_window(Size::new(width, height));
        assert_eq!(of(2560.0, 1440.0), Metrics::LARGE);
        // A maximized window on a 2560x1440 screen: title bar and taskbar off.
        assert_eq!(of(2560.0, 1361.0), Metrics::LARGE);
        assert_eq!(of(1920.0, 1080.0), Metrics::REGULAR);
        assert_eq!(of(1296.0, 859.0), Metrics::REGULAR);
        let short = of(900.0, 620.0);
        assert!(short.row < Metrics::REGULAR.row && short.pad < Metrics::REGULAR.pad);
        assert!((short.body - Metrics::REGULAR.body).abs() < f32::EPSILON);
    }
}
