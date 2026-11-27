//! Small spinner.

use std::sync::OnceLock;

use iced::Color;
use iced::widget::svg::{Handle, Svg};

use crate::anim;
use crate::icon;

const SOURCE: &str = concat!(
    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" "##,
    r#"stroke-width="2.5" stroke-linecap="round">"#,
    r#"<circle cx="12" cy="12" r="9" stroke-opacity="0.25"/>"#,
    r#"<path d="M12 3a9 9 0 0 1 9 9"/></svg>"#,
);

fn handle() -> Handle {
    static HANDLE: OnceLock<Handle> = OnceLock::new();
    HANDLE
        .get_or_init(|| Handle::from_memory(SOURCE.as_bytes()))
        .clone()
}

/// A flat spinner: a quarter arc over a faint ring, `size` px square, in
/// `color`.
///
/// `seconds` is the animation time (see [`crate::anim`]); the arc makes one
/// turn every [`anim::SPIN_PERIOD`] seconds. The caller must re-render while
/// the spinner is visible, for example by subscribing to [`anim::frames`].
#[must_use]
pub fn spinner(size: f32, color: Color, seconds: f32) -> Svg<'static> {
    icon::svg(handle(), size, color).rotation(anim::spin_angle(seconds))
}
