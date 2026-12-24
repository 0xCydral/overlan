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
//!
//! A tooltip opens after [`DELAY`] on its preferred side, flips to the
//! other side when it would leave the window and never covers its trigger
//! (see [`crate::widget::anchor`]). It closes when the pointer leaves, on
//! any click, key or scroll, and stays closed until the pointer leaves and
//! comes back. When tooltips are nested, only the innermost one shows.

use std::time::{Duration, Instant};

use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::widget::text::{Rich, Span, Wrapping};
use iced::widget::{column, container, rich_text, row, span, text};
use iced::{Alignment, Color, Element, Event, Length, Padding, Rectangle, Size, Theme, Vector, window};

use crate::icon::Icon;
use crate::style::container as shapes;
use crate::theme::metrics::{TEXT_BASE, TEXT_SMALL};
use crate::theme::{color, font};
use crate::widget::anchor::{self, Align, Side};

/// Delay before a tooltip appears.
pub const DELAY: Duration = Duration::from_millis(400);
/// Widest a tooltip grows before it wraps.
pub const MAX_WIDTH: f32 = 320.0;
/// Space between a tooltip and its trigger.
const GAP: f32 = 6.0;

/// The side of its trigger a tooltip prefers; it flips when there is no
/// room there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    /// Above the trigger.
    Top,
    /// Below the trigger.
    Bottom,
    /// Left of the trigger.
    Left,
    /// Right of the trigger.
    Right,
}

impl From<Position> for Side {
    fn from(position: Position) -> Self {
        match position {
            Position::Top => Side::Top,
            Position::Bottom => Side::Bottom,
            Position::Left => Side::Left,
            Position::Right => Side::Right,
        }
    }
}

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
    Tooltip::new(content, bubble, position).into()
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
            ("> ", Icon::Info, color::ACCENT_TEXT),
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
                .style(|_theme| shapes::filled(color::LINE, 0.0)),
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
    Tooltip::new(content, card, position).into()
}

/// Shows `bubble` next to `content` while the pointer rests on it.
struct Tooltip<'a, Message> {
    content: Element<'a, Message>,
    bubble: Element<'a, Message>,
    position: Position,
}

impl<'a, Message> Tooltip<'a, Message> {
    fn new(
        content: impl Into<Element<'a, Message>>,
        bubble: impl Into<Element<'a, Message>>,
        position: Position,
    ) -> Self {
        Self {
            content: content.into(),
            bubble: bubble.into(),
            position,
        }
    }
}

/// Where a tooltip is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum State {
    /// The pointer is elsewhere.
    #[default]
    Idle,
    /// The pointer arrived at this moment; the tooltip waits for [`DELAY`].
    Hovered(Instant),
    /// The tooltip shows.
    Open,
    /// A click, key or scroll sent it away until the pointer leaves.
    Dismissed,
}

impl State {
    /// The state after `event`, with the pointer over the trigger or not.
    fn next(self, event: &Event, over: bool, now: Instant) -> Self {
        if !over {
            return Self::Idle;
        }
        if matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(_) | mouse::Event::WheelScrolled { .. })
                | Event::Keyboard(_)
        ) {
            return Self::Dismissed;
        }
        match self {
            Self::Idle => Self::Hovered(now),
            Self::Hovered(at) if now.duration_since(at) >= DELAY => Self::Open,
            other => other,
        }
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Tooltip<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content), Tree::new(&self.bubble)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[self.content.as_widget(), self.bubble.as_widget()]);
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if matches!(
            event,
            Event::Mouse(_) | Event::Keyboard(_) | Event::Window(window::Event::RedrawRequested(_))
        ) {
            let state = tree.state.downcast_mut::<State>();
            let now = Instant::now();
            let over = cursor.is_over(layout.bounds());
            let next = state.next(event, over, now);
            if let State::Hovered(at) = next {
                shell.request_redraw_at(at + DELAY);
            }
            if (next == State::Open) != (*state == State::Open) {
                shell.invalidate_layout();
                shell.request_redraw();
            }
            *state = next;
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        let open = *tree.state.downcast_ref::<State>() == State::Open;
        let (content_tree, bubble_tree) = tree.children.split_at_mut(1);
        let inner = self.content.as_widget_mut().overlay(
            &mut content_tree[0],
            layout,
            renderer,
            viewport,
            translation,
        );
        // An inner tooltip wins: never two bubbles at once.
        if inner.is_some() || !open {
            return inner;
        }
        Some(overlay::Element::new(Box::new(Bubble {
            content: &mut self.bubble,
            tree: &mut bubble_tree[0],
            trigger: layout.bounds() + translation,
            side: self.position.into(),
        })))
    }
}

impl<'a, Message: 'a> From<Tooltip<'a, Message>> for Element<'a, Message> {
    fn from(tooltip: Tooltip<'a, Message>) -> Self {
        Element::new(tooltip)
    }
}

/// The open bubble, drawn over everything.
struct Bubble<'a, 'b, Message> {
    content: &'b mut Element<'a, Message>,
    tree: &'b mut Tree,
    trigger: Rectangle,
    side: Side,
}

impl<Message> overlay::Overlay<Message, Theme, iced::Renderer> for Bubble<'_, '_, Message> {
    fn layout(&mut self, renderer: &iced::Renderer, bounds: Size) -> layout::Node {
        let room = Size::new(
            (bounds.width - anchor::MARGIN * 2.0).max(0.0),
            (bounds.height - anchor::MARGIN * 2.0).max(0.0),
        );
        let node =
            self.content
                .as_widget_mut()
                .layout(self.tree, renderer, &layout::Limits::new(Size::ZERO, room));
        let at = anchor::place(self.trigger, node.size(), bounds, self.side, Align::Center, GAP);
        node.move_to(at)
    }

    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        self.content.as_widget().draw(
            self.tree,
            renderer,
            theme,
            style,
            layout,
            cursor,
            &Rectangle::with_size(Size::INFINITE),
        );
    }

    // A tooltip only shows: it never takes the pointer from its trigger.
    fn mouse_interaction(
        &self,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        mouse::Interaction::None
    }

    // Above any other floating surface.
    fn index(&self) -> f32 {
        2.0
    }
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

    #[test]
    fn it_opens_after_the_delay_and_a_click_sends_it_away() {
        let start = Instant::now();
        let moved = Event::Mouse(mouse::Event::CursorMoved {
            position: iced::Point::ORIGIN,
        });
        let hovered = State::Idle.next(&moved, true, start);
        assert_eq!(hovered, State::Hovered(start));
        assert_eq!(hovered.next(&moved, true, start + DELAY / 2), hovered);
        let open = hovered.next(&moved, true, start + DELAY);
        assert_eq!(open, State::Open);
        let click = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let dismissed = open.next(&click, true, start + DELAY);
        assert_eq!(dismissed, State::Dismissed);
        assert_eq!(dismissed.next(&moved, true, start + DELAY * 4), State::Dismissed);
        assert_eq!(dismissed.next(&moved, false, start + DELAY * 4), State::Idle);
    }
}
