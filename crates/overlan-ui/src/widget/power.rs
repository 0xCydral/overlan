//! Power button: a 48px circle with a 2px border and a power glyph.

use std::sync::OnceLock;

use iced::widget::svg::{Handle, Status as SvgStatus, Svg};
use iced::widget::{button, stack};
use iced::{Background, Border, Color, Element, Length};

use crate::anim;
use crate::icon::{self, Icon};
use crate::theme::color;

/// Diameter of the power button, in pixels.
pub const SIZE: f32 = 48.0;
const BORDER: f32 = 2.0;

/// Connection state shown by the power button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Disconnected: muted.
    Off,
    /// Connecting: amber with a rotating arc.
    Connecting,
    /// Connected: green. Hovering turns it red, hinting at "disconnect".
    On,
}

/// Power glyph centered in a 48x48 canvas (the icon is drawn at 24px).
fn glyph() -> Handle {
    static HANDLE: OnceLock<Handle> = OnceLock::new();
    HANDLE
        .get_or_init(|| {
            let source =
                Icon::Power
                    .source()
                    .replacen(r#"viewBox="0 0 24 24""#, r#"viewBox="-12 -12 48 48""#, 1);
            Handle::from_memory(source.into_bytes())
        })
        .clone()
}

/// Quarter arc hugging the inside of the 2px border.
fn arc() -> Handle {
    const SOURCE: &str = concat!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48" fill="none" stroke="#000" "##,
        r#"stroke-width="2" stroke-linecap="round"><path d="M24 1A23 23 0 0 1 47 24"/></svg>"#,
    );
    static HANDLE: OnceLock<Handle> = OnceLock::new();
    HANDLE
        .get_or_init(|| Handle::from_memory(SOURCE.as_bytes()))
        .clone()
}

const fn tone(state: State, hovered: bool) -> Color {
    match state {
        State::Off => color::MUTED,
        State::Connecting => color::WARN,
        State::On if hovered => color::DANGER,
        State::On => color::SUCCESS,
    }
}

/// The power button.
///
/// `seconds` is the animation time (see [`crate::anim`]); it only matters
/// while `state` is [`State::Connecting`], where it rotates the arc once per
/// [`anim::SPIN_PERIOD`]. Pass any value (for example `0.0`) in other states.
pub fn power_button<'a, Message: Clone + 'a>(
    state: State,
    seconds: f32,
    on_press: Message,
) -> Element<'a, Message> {
    let glyph: Svg<'a> = Svg::new(glyph())
        .width(Length::Fixed(SIZE))
        .height(Length::Fixed(SIZE))
        // The glyph fills the whole button, so its hover status matches it.
        .style(move |_theme, status| iced::widget::svg::Style {
            color: Some(tone(state, status == SvgStatus::Hovered)),
        });

    let base = button(glyph)
        .width(SIZE)
        .height(SIZE)
        .padding(0)
        .on_press(on_press)
        .style(move |_theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let border_color = match state {
                State::Connecting => color::with_alpha(color::WARN, 0.25),
                _ => tone(state, hovered),
            };
            button::Style {
                background: Some(Background::Color(if hovered {
                    color::RAISED
                } else {
                    color::SURFACE
                })),
                text_color: color::TEXT,
                border: Border {
                    color: border_color,
                    width: BORDER,
                    radius: (SIZE / 2.0).into(),
                },
                ..button::Style::default()
            }
        });

    if state == State::Connecting {
        let spinning = icon::svg(arc(), SIZE, color::WARN).rotation(anim::spin_angle(seconds));
        stack![base, spinning].width(SIZE).height(SIZE).into()
    } else {
        base.into()
    }
}
