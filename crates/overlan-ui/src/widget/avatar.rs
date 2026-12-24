//! People: a colored face with their initial.
//!
//! The colors come from the name, so a person looks the same on every PC.
//! The mark of someone online is cut into the edge of the face, so it works
//! on any plane. Someone offline is grey. The colors of someone who plays
//! drift slowly, see [`playing`].

use iced::widget::{container, stack, svg, text};
use iced::{Color, Element, Length};

use crate::fx::face::Face;
use crate::theme::color;
use crate::theme::font;

/// How a person is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// Only the face: where being online is clear or does not matter.
    Plain,
    /// With the green mark.
    Online,
    /// Greyed out.
    Offline,
}

impl From<bool> for Presence {
    fn from(online: bool) -> Self {
        if online { Self::Online } else { Self::Offline }
    }
}

/// A color in `OKLCh`: lightness, chroma and hue in degrees.
// The names of the published conversion.
#[allow(clippy::many_single_char_names)]
fn oklch(lightness: f32, chroma: f32, hue: f32) -> Color {
    let (sin, cos) = hue.to_radians().sin_cos();
    let (a, b) = (chroma * cos, chroma * sin);
    let l = (lightness + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (lightness - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (lightness - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let channel = |v: f32| {
        let v = if v <= 0.003_130_8 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        v.clamp(0.0, 1.0)
    };
    Color::from_rgb(
        channel(4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s),
        channel(-1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s),
        channel(-0.004_196_086 * l - 0.703_418_6 * m + 1.707_614_7 * s),
    )
}

/// The three steps of one hue for `name`: the light, the body, the shade.
#[must_use]
pub fn face_colors(name: &str) -> [Color; 3] {
    let hash = name.chars().fold(11_149_u32, |hash, c| {
        (hash ^ u32::from(c)).wrapping_mul(16_777_619)
    });
    #[allow(clippy::cast_precision_loss)]
    let hue = (hash % 360) as f32;
    [
        oklch(0.565, 0.085, hue),
        oklch(0.42, 0.072, hue + 22.0),
        oklch(0.3, 0.06, hue - 26.0),
    ]
}

/// The same color almost without its hue, a step darker.
fn greyed(tone: Color) -> Color {
    let grey = 0.2126 * tone.r + 0.7152 * tone.g + 0.0722 * tone.b;
    let mix = |v: f32| (grey + (v - grey) * 0.12) * 0.72;
    Color::from_rgb(mix(tone.r), mix(tone.g), mix(tone.b))
}

fn css(tone: Color) -> String {
    let [r, g, b, _] = tone.into_rgba8();
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The face as an SVG document of `size` pixels.
fn face(name: &str, size: f32, presence: Presence) -> String {
    let mut colors = face_colors(name);
    if presence == Presence::Offline {
        colors = colors.map(greyed);
    }
    let [light, body, shade] = colors.map(css);
    let half = size / 2.0;
    let (cut, mark) = if presence == Presence::Online {
        let at = size * 0.875;
        (
            format!(
                r#"<mask id="m"><rect width="{size}" height="{size}" fill="white"/><circle cx="{at}" cy="{at}" r="{}" fill="black"/></mask>"#,
                size * 0.2
            ),
            format!(
                r#"<circle cx="{at}" cy="{at}" r="{}" fill="{}"/>"#,
                size * 0.125,
                css(color::SUCCESS)
            ),
        )
    } else {
        (String::new(), String::new())
    };
    let masked = if cut.is_empty() { "" } else { r#" mask="url(#m)""# };
    format!(
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}">"#,
            r#"<defs><radialGradient id="a" cx=".24" cy=".16" r=".7"><stop stop-color="{light}"/>"#,
            r#"<stop offset="1" stop-color="{light}" stop-opacity="0"/></radialGradient>"#,
            r#"<radialGradient id="b" cx=".86" cy=".92" r=".86"><stop stop-color="{shade}"/>"#,
            r#"<stop offset="1" stop-color="{shade}" stop-opacity="0"/></radialGradient>"#,
            r#"<linearGradient id="r" x2="0" y2="1"><stop stop-color="white" stop-opacity=".32"/>"#,
            r#"<stop offset=".3" stop-color="white" stop-opacity=".14"/>"#,
            r#"<stop offset="1" stop-color="white" stop-opacity=".1"/></linearGradient>{cut}</defs>"#,
            r#"<g{masked}><circle cx="{half}" cy="{half}" r="{half}" fill="{body}"/>"#,
            r#"<circle cx="{half}" cy="{half}" r="{half}" fill="url(#b)"/>"#,
            r#"<circle cx="{half}" cy="{half}" r="{half}" fill="url(#a)"/>"#,
            r#"<circle cx="{half}" cy="{half}" r="{ring}" fill="none" stroke="url(#r)"/></g>{mark}</svg>"#,
        ),
        size = size,
        light = light,
        shade = shade,
        cut = cut,
        masked = masked,
        half = half,
        body = body,
        ring = half - 0.5,
        mark = mark,
    )
}

/// The letter that stands for `name`.
fn initial(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect())
}

/// A person: their face, `size` pixels wide.
///
/// `presence` also takes a `bool`: online or not.
pub fn avatar<'a, Message: 'a>(name: &str, size: f32, presence: impl Into<Presence>) -> Element<'a, Message> {
    person(name, size, presence.into(), false)
}

/// Like [`avatar`] for someone who may be playing: `plays` and online, the
/// colors of their face drift slowly while the [effects](crate::fx) are on.
pub fn playing<'a, Message: 'a>(
    name: &str,
    size: f32,
    presence: impl Into<Presence>,
    plays: bool,
) -> Element<'a, Message> {
    let presence = presence.into();
    person(name, size, presence, plays && presence != Presence::Offline)
}

fn person<'a, Message: 'a>(name: &str, size: f32, presence: Presence, drifts: bool) -> Element<'a, Message> {
    let handle = svg::Handle::from_memory(face(name, size, presence).into_bytes());
    let picture: Element<'a, Message> = if drifts {
        Face::new(handle, face_colors(name), size, presence == Presence::Online).into()
    } else {
        svg(handle).width(size).height(size).into()
    };
    let tone = if presence == Presence::Offline {
        color::TEXT_SOFT
    } else {
        color::TEXT
    };
    let letter = container(
        text(initial(name))
            .size((size * 0.4).round())
            .font(font::BOLD)
            .color(tone)
            .line_height(1.0),
    )
    .center(Length::Fill);
    stack![picture, letter].width(size).height(size).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_always_has_the_same_colors_and_names_differ() {
        assert_eq!(face_colors("Ana"), face_colors("Ana"));
        assert_ne!(face_colors("Ana"), face_colors("Bruno"));
    }

    #[test]
    fn initials_skip_emoji_and_cope_with_nothing() {
        assert_eq!(initial("\u{1f3ae} dani"), "D");
        assert_eq!(initial("\u{e9}lite"), "\u{c9}");
        assert_eq!(initial(""), "?");
    }

    #[test]
    fn offline_is_almost_grey() {
        let tone = greyed(face_colors("Ana")[0]);
        assert!((tone.r - tone.b).abs() < 0.05);
    }

    #[test]
    fn only_online_carries_the_mark() {
        assert!(face("Ana", 32.0, Presence::Online).contains("mask"));
        assert!(!face("Ana", 32.0, Presence::Plain).contains("mask"));
    }
}
