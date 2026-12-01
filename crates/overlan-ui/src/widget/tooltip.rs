//! Tooltips with consistent styling.
//!
//! Short labels name an icon button ([`tip`]). Longer ones explain a term
//! ([`explain`]): a title with an optional icon, then lines written with a
//! tiny markup so texts stay plain strings in the translation catalog:
//!
//! - lines are separated by `\n`;
//! - a line starting with `+ ` is a good point (green check), `! ` a
//!   caution (amber mark), `- ` a plain point (dot), `> ` a tip (blue info);
//! - `**words**` are bold.

use std::time::Duration;

use iced::widget::text::{Rich, Span, Wrapping};
use iced::widget::{column, container, rich_text, row, span, text, tooltip as iced_tooltip};
use iced::{Alignment, Color, Element, Length, Padding};

use crate::icon::Icon;
use crate::style::container as shapes;
use crate::theme::metrics::{TEXT_BASE, TEXT_SMALL};
use crate::theme::{color, font};

pub use iced::widget::tooltip::Position;

/// Delay before a tooltip appears.
pub const DELAY: Duration = Duration::from_millis(300);
/// Widest a tooltip grows before it wraps.
pub const MAX_WIDTH: f32 = 320.0;

/// Wraps `content` with a tooltip showing a short `label`.
///
/// ```
/// use overlan_ui::icon::Icon;
/// use overlan_ui::widget::button::icon_button;
/// use overlan_ui::widget::tooltip::{tip, Position};
///
/// # #[derive(Clone)] enum Message { Copy }
/// # fn view<'a>() -> iced::Element<'a, Message> {
/// tip(
///     icon_button(Icon::Copy).on_press(Message::Copy),
///     "Copy address",
///     Position::Bottom,
/// )
/// # }
/// ```
pub fn tip<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    label: impl Into<String>,
    position: Position,
) -> Element<'a, Message> {
    let bubble = container(
        text(label.into())
            .size(TEXT_SMALL)
            .color(color::TEXT)
            .wrapping(Wrapping::WordOrGlyph),
    )
    .padding(Padding::from([6.0, 10.0]))
    .max_width(MAX_WIDTH)
    .style(shapes::tooltip);
    iced_tooltip(content, bubble, position)
        .gap(8)
        .delay(DELAY)
        .snap_within_viewport(true)
        .into()
}

/// Splits `line` into spans, with `**bold**` parts in bold and bright.
fn spans(line: &str, tone: Color) -> Vec<Span<'static, ()>> {
    let mut out = Vec::new();
    for (index, part) in line.split("**").enumerate() {
        if part.is_empty() {
            continue;
        }
        let piece = span(part.to_owned()).size(TEXT_SMALL).color(tone);
        out.push(if index % 2 == 1 {
            piece.font(font::SEMIBOLD).color(color::TEXT)
        } else {
            piece
        });
    }
    out
}

fn line_text<'a, Message: 'a>(line: &str, tone: Color) -> Rich<'a, (), Message> {
    rich_text(spans(line, tone))
        .line_height(1.5)
        .wrapping(Wrapping::WordOrGlyph)
        .width(Length::Fill)
}

/// The body of an explanation, from its markup.
pub fn rich_body<'a, Message: 'a>(body: &str) -> Element<'a, Message> {
    let mut lines = column![].spacing(6);
    for raw in body.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let marked = [
            ("+ ", Icon::CheckCircle, color::SUCCESS),
            ("! ", Icon::Alert, color::WARN),
            ("> ", Icon::Info, color::ACCENT),
            ("- ", Icon::Dot, color::MUTED),
        ]
        .into_iter()
        .find(|(prefix, _, _)| raw.starts_with(prefix));
        let item: Element<'a, Message> = match marked {
            Some((prefix, icon, tone)) => {
                let mark: Element<'a, Message> = icon.view(14.0, tone).into();
                row![
                    container(mark).padding(Padding::ZERO.top(2.0)),
                    line_text(&raw[prefix.len()..], color::TEXT_2)
                ]
                .spacing(8)
                .align_y(Alignment::Start)
                .into()
            }
            None => line_text(raw, color::TEXT_2).into(),
        };
        lines = lines.push(item);
    }
    lines.into()
}

/// The card of an explanation: a title row, a divider and the body.
pub fn explanation<'a, Message: 'a>(icon: Option<Icon>, title: &str, body: &str) -> Element<'a, Message> {
    let mut head = row![].spacing(8).align_y(Alignment::Center);
    if let Some(icon) = icon {
        let mark: Element<'a, Message> = icon.view(15.0, color::TEXT).into();
        head = head.push(mark);
    }
    head = head.push(
        text(title.to_owned())
            .size(TEXT_BASE)
            .font(font::SEMIBOLD)
            .color(color::TEXT),
    );
    container(
        column![
            container(head).padding([10.0, 14.0]),
            container(iced::widget::space())
                .width(Length::Fill)
                .height(1)
                .style(|_theme| shapes::filled(color::BORDER, 0.0)),
            container(rich_body(body)).padding([10.0, 14.0]),
        ]
        .width(Length::Fill),
    )
    .width(MAX_WIDTH)
    .style(shapes::tooltip)
    .into()
}

/// Wraps `content` with a tooltip that explains a term: `title`, then
/// `explanation` written in the markup described above.
pub fn explain<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    title: impl Into<String>,
    explanation_text: impl Into<String>,
    position: Position,
) -> Element<'a, Message> {
    explain_with(content, None, title, explanation_text, position)
}

/// Like [`explain`], with an icon before the title.
pub fn explain_with<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    icon: Option<Icon>,
    title: impl Into<String>,
    explanation_text: impl Into<String>,
    position: Position,
) -> Element<'a, Message> {
    let card = explanation(icon, &title.into(), &explanation_text.into());
    iced_tooltip(content, card, position)
        .gap(8)
        .delay(DELAY)
        .snap_within_viewport(true)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bold_parts_are_split_out() {
        let parts = spans("a **b** c", color::TEXT_2);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[1].text.as_ref(), "b");
        assert_eq!(parts[1].font, Some(font::SEMIBOLD));
        assert_eq!(parts[0].font, None);
    }
}
