//! Size, spacing and typography metrics, in logical pixels.

/// Corner radius for controls, rows and cards.
pub const RADIUS: f32 = 8.0;
/// Corner radius for the main panel, popovers and dialogs.
pub const RADIUS_DIALOG: f32 = 12.0;
/// Corner radius for small marks (badges, keys).
pub const RADIUS_SMALL: f32 = 6.0;
/// Width of every border.
pub const BORDER_WIDTH: f32 = 1.0;

/// Height of a regular control (button, input, select).
pub const CONTROL_HEIGHT: f32 = 34.0;
/// Height of a small control.
pub const CONTROL_HEIGHT_SMALL: f32 = 28.0;
/// Height of a large control (the main action of a page).
pub const CONTROL_HEIGHT_BLOCK: f32 = 38.0;
/// Height of a list row.
pub const ROW_HEIGHT: f32 = 52.0;
/// Height of a navigation or menu item.
pub const ITEM_HEIGHT: f32 = 32.0;
/// Height of a group header in a list.
pub const GROUP_HEIGHT: f32 = 40.0;
/// Height of the bar at the top of the main panel.
pub const TOP_BAR_HEIGHT: f32 = 56.0;
/// Width of the sidebar.
pub const SIDEBAR_WIDTH: f32 = 240.0;
/// Width of the properties panel at the right of a page.
pub const PROPERTIES_WIDTH: f32 = 320.0;

/// Page title size.
pub const TEXT_TITLE: f32 = 24.0;
/// Large title size (a game's name).
pub const TEXT_DISPLAY: f32 = 26.0;
/// Emphasized size (dialog titles, panel names).
pub const TEXT_LARGE: f32 = 15.0;
/// Base font size.
pub const TEXT_BASE: f32 = 14.0;
/// Small font size, for secondary lines.
pub const TEXT_SMALL: f32 = 13.0;
/// Caption font size, for keys and tags.
pub const TEXT_CAPTION: f32 = 12.0;

/// Default icon size.
pub const ICON: f32 = 16.0;
/// Small icon size.
pub const ICON_SMALL: f32 = 15.0;

/// Spacing scale: 4.
pub const SPACE_XS: f32 = 4.0;
/// Spacing scale: 8.
pub const SPACE_SM: f32 = 8.0;
/// Spacing scale: 12.
pub const SPACE_MD: f32 = 12.0;
/// Spacing scale: 16.
pub const SPACE_LG: f32 = 16.0;
/// Spacing scale: 24.
pub const SPACE_XL: f32 = 24.0;
/// Spacing scale: 32.
pub const SPACE_XXL: f32 = 32.0;

/// Widest the content of a page grows, centered in the window.
pub const CONTENT_WIDTH: f32 = 1080.0;
/// Space between the content and the window edges.
pub const GUTTER: f32 = 28.0;
/// Height of the tab row under the header.
pub const TABS_HEIGHT: f32 = 42.0;
/// Widest a form or a list of settings grows.
pub const FORM_WIDTH: f32 = 760.0;
