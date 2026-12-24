//! Text helpers with the design-system typography applied.

use iced::advanced::text::{self as advanced, Paragraph as _, Renderer as Shaper};
use iced::widget::text as iced_text;
use iced::widget::text::{IntoFragment, Text};
use iced::{Color, Font, Pixels, Size, alignment};

use crate::theme::metrics::{TEXT_BASE, TEXT_CAPTION, TEXT_SMALL};
use crate::theme::{color, font};

fn styled<'a>(content: impl IntoFragment<'a>, size: f32, tone: Color) -> Text<'a> {
    iced_text(content).size(size).color(tone)
}

/// Body text: 13px, primary color.
pub fn body<'a>(content: impl IntoFragment<'a>) -> Text<'a> {
    styled(content, TEXT_BASE, color::TEXT)
}

/// Emphasized body text: 13px semibold, primary color.
pub fn strong<'a>(content: impl IntoFragment<'a>) -> Text<'a> {
    body(content).font(font::SEMIBOLD)
}

/// Secondary text: 13px, secondary color.
pub fn secondary<'a>(content: impl IntoFragment<'a>) -> Text<'a> {
    styled(content, TEXT_BASE, color::TEXT_2)
}

/// Small muted text: 12px, muted color.
pub fn muted<'a>(content: impl IntoFragment<'a>) -> Text<'a> {
    styled(content, TEXT_SMALL, color::MUTED)
}

/// Small secondary text: 12px, secondary color.
pub fn small<'a>(content: impl IntoFragment<'a>) -> Text<'a> {
    styled(content, TEXT_SMALL, color::TEXT_2)
}

/// Caption: 11.5px, muted color.
pub fn caption<'a>(content: impl IntoFragment<'a>) -> Text<'a> {
    styled(content, TEXT_CAPTION, color::MUTED)
}

/// The width `content` takes on one line, in whole pixels.
#[must_use]
pub fn width(content: &str, size: f32, font: Font) -> f32 {
    <iced::Renderer as Shaper>::Paragraph::with_text(advanced::Text {
        content,
        bounds: Size::INFINITE,
        size: Pixels(size),
        line_height: advanced::LineHeight::default(),
        font,
        align_x: advanced::Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: advanced::Shaping::Advanced,
        wrapping: advanced::Wrapping::None,
    })
    .min_width()
    .ceil()
}

/// Truncates `input` to at most `max_chars` characters, replacing the cut
/// tail with an ellipsis (`U+2026`).
///
/// iced 0.14 has no native text ellipsis, so components that must stay on a
/// single line (for example the game tag of a member row) use this helper.
/// The count is in `char`s, which is a good approximation of width for
/// proportional fonts.
///
/// ```
/// use overlan_ui::widget::text::ellipsize;
///
/// assert_eq!(ellipsize("Counter-Strike 2", 10), "Counter-S\u{2026}");
/// assert_eq!(ellipsize("Quake", 10), "Quake");
/// ```
#[must_use]
pub fn ellipsize(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_owned();
    }
    if max_chars == 0 {
        return String::new();
    }

    let mut out: String = input.chars().take(max_chars - 1).collect();
    out.truncate(out.trim_end().len());
    out.push('\u{2026}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longer_texts_are_wider() {
        let size = TEXT_BASE;
        assert!(width("Most players", size, font::SEMIBOLD) > width("All", size, font::SEMIBOLD) * 2.0);
        assert!(width("", size, font::BODY) < 1.0);
    }

    #[test]
    fn short_text_is_untouched() {
        assert_eq!(ellipsize("abc", 3), "abc");
        assert_eq!(ellipsize("", 3), "");
    }

    #[test]
    fn long_text_is_cut_to_the_limit_including_the_ellipsis() {
        let out = ellipsize("Counter-Strike 2", 8);
        assert_eq!(out.chars().count(), 8);
        assert_eq!(out, "Counter\u{2026}");
    }

    #[test]
    fn trailing_space_before_the_ellipsis_is_dropped() {
        assert_eq!(ellipsize("Age of Empires", 5), "Age\u{2026}");
    }

    #[test]
    fn zero_limit_yields_empty_and_multibyte_is_safe() {
        assert_eq!(ellipsize("hello", 0), "");
        assert_eq!(ellipsize("\u{e9}\u{e9}\u{e9}\u{e9}", 3), "\u{e9}\u{e9}\u{2026}");
    }
}
