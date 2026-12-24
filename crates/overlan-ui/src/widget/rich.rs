//! Explanations to read in a card, from the markup of the translation
//! catalog (see [`tooltip`](crate::widget::tooltip)).
//!
//! In a tooltip the marks of the lines are icons. Here they are dots: green
//! for a good point (`+ `), amber for a caution (`! `), grey for a plain one
//! (`- `); a tip (`> `) has none.

use iced::widget::text::{Span, Wrapping};
use iced::widget::{column, container, rich_text, row, span};
use iced::{Alignment, Color, Element, Length, Padding, Pixels};

use crate::theme::metrics::{Metrics, SPACE_LG};
use crate::theme::{color, font};
use crate::widget::kit::dot_of;
use crate::widget::plane::card;

/// The widest line that is comfortable to read, in font sizes.
const MEASURE: f32 = 47.5;

/// What a line of the markup is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Line {
    /// Text to read.
    Plain,
    /// A point with a dot of this color.
    Point(Color),
    /// A quieter remark.
    Aside,
}

/// Splits the mark of a line from its text.
fn parse(line: &str) -> (Line, &str) {
    let marks = [
        ("+ ", Line::Point(color::SUCCESS)),
        ("! ", Line::Point(color::WARN)),
        ("- ", Line::Point(color::MUTED)),
        ("> ", Line::Aside),
    ];
    marks
        .into_iter()
        .find_map(|(mark, kind)| line.strip_prefix(mark).map(|rest| (kind, rest)))
        .unwrap_or((Line::Plain, line))
}

fn spans(line: &str, tone: Color) -> Vec<Span<'static, ()>> {
    line.split("**")
        .enumerate()
        .filter(|(_, part)| !part.is_empty())
        .map(|(index, part)| {
            let piece = span(part.to_owned()).color(tone);
            if index % 2 == 1 {
                piece.font(font::SEMIBOLD).color(color::TEXT)
            } else {
                piece
            }
        })
        .collect()
}

/// The explanation in `body`, at the size of the text of a card.
pub fn rich<'a, Message: 'a>(m: &Metrics, body: &str) -> Element<'a, Message> {
    let mut lines = column![].spacing(7);
    for raw in body.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let (kind, content) = parse(raw);
        let tone = if kind == Line::Plain {
            color::TEXT_SOFT
        } else {
            color::TEXT_2
        };
        let words = rich_text(spans(content, tone))
            .size(m.body)
            .line_height(Pixels(20.0))
            .wrapping(Wrapping::WordOrGlyph)
            .width(Length::Fill);
        lines = lines.push(match kind {
            Line::Point(dot) => Element::from(
                row![
                    container(dot_of(dot)).padding(Padding::ZERO.left(2.0).top(7.0)),
                    words
                ]
                .spacing(10)
                .align_y(Alignment::Start),
            ),
            Line::Plain | Line::Aside => words.into(),
        });
    }
    container(lines)
        .max_width(m.body * MEASURE)
        .width(Length::Fill)
        .into()
}

/// A card with an explanation.
pub fn rich_card<'a, Message: 'a>(m: &Metrics, body: &str) -> Element<'a, Message> {
    card(container(rich(m, body)).padding(SPACE_LG).width(Length::Fill)).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_taken_off_their_lines() {
        assert_eq!(parse("+ Fast"), (Line::Point(color::SUCCESS), "Fast"));
        assert_eq!(parse("> A tip"), (Line::Aside, "A tip"));
        assert_eq!(parse("Just text"), (Line::Plain, "Just text"));
        assert_eq!(parse("-5 degrees"), (Line::Plain, "-5 degrees"));
    }

    #[test]
    fn only_the_words_between_stars_are_bold() {
        let parts = spans("a **b** c", color::TEXT_2);
        let bold: Vec<bool> = parts.iter().map(|p| p.font == Some(font::SEMIBOLD)).collect();
        assert_eq!(bold, [false, true, false]);
    }
}
