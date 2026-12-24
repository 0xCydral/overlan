//! Two parts that share a room, where one gives way to the other.
//!
//! [`hug`] puts one over the other in a pane. The upper one is as high as its content and scrolls once there is no more
//! room; the lower one takes what is left, never less than its minimum. The
//! chat sits this way under a list or under the inspector.
//!
//! [`beside`] puts a small mark after a text. The mark always keeps its size:
//! a name that is too long is cut, never the mark.

use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::{Element, Event, Length, Point, Rectangle, Size, Theme, Vector};

/// Puts `upper` over `lower`, `spacing` apart. `upper` hugs its content, even
/// if it asks to fill the height, as long as `lower` keeps `least` pixels.
pub fn hug<'a, Message: 'a>(
    upper: impl Into<Element<'a, Message>>,
    lower: impl Into<Element<'a, Message>>,
    spacing: f32,
    least: f32,
) -> Element<'a, Message> {
    Element::new(Hug {
        parts: [upper.into(), lower.into()],
        spacing,
        way: Way::Over { least },
    })
}

/// Puts `mark` right after `text`, `spacing` apart, both centered on the line.
/// `text` gets the room `mark` leaves.
pub fn beside<'a, Message: 'a>(
    text: impl Into<Element<'a, Message>>,
    mark: impl Into<Element<'a, Message>>,
    spacing: f32,
) -> Element<'a, Message> {
    Element::new(Hug {
        parts: [text.into(), mark.into()],
        spacing,
        way: Way::Beside,
    })
}

struct Hug<'a, Message> {
    parts: [Element<'a, Message>; 2],
    spacing: f32,
    way: Way,
}

/// How the two parts lie.
enum Way {
    /// The second under the first, never less than `least` high.
    Over { least: f32 },
    /// The second after the first.
    Beside,
}

/// The most height the upper part may take of `room`.
fn upper_room(room: f32, spacing: f32, least: f32) -> f32 {
    // In a room too short for both, each one gets a half.
    let below = (least + spacing).min(room / 2.0);
    (room - below).max(0.0)
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Hug<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        self.parts.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.parts);
    }

    fn size(&self) -> Size<Length> {
        match self.way {
            Way::Over { .. } => Size::new(Length::Fill, Length::Fill),
            Way::Beside => Size::new(Length::Shrink, Length::Shrink),
        }
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let room = limits.max();
        let [upper, lower] = &mut self.parts;
        let Way::Over { least } = self.way else {
            let mark = lower.as_widget_mut().layout(
                &mut tree.children[1],
                renderer,
                &layout::Limits::new(Size::ZERO, room),
            );
            let left = (room.width - mark.size().width - self.spacing).max(0.0);
            let text = upper.as_widget_mut().layout(
                &mut tree.children[0],
                renderer,
                &layout::Limits::new(Size::ZERO, Size::new(left, room.height)),
            );
            let (text_size, mark_size) = (text.size(), mark.size());
            let height = text_size.height.max(mark_size.height);
            let after = text_size.width + self.spacing;
            return layout::Node::with_children(
                Size::new(after + mark_size.width, height),
                vec![
                    text.move_to(Point::new(0.0, (height - text_size.height) / 2.0)),
                    mark.move_to(Point::new(after, (height - mark_size.height) / 2.0)),
                ],
            );
        };
        let upper = upper.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &layout::Limits::with_compression(
                Size::ZERO,
                Size::new(room.width, upper_room(room.height, self.spacing, least)),
                Size::new(false, true),
            ),
        );
        let top = upper.size().height + self.spacing;
        let lower = lower
            .as_widget_mut()
            .layout(
                &mut tree.children[1],
                renderer,
                &layout::Limits::new(Size::ZERO, Size::new(room.width, (room.height - top).max(0.0))),
            )
            .move_to(Point::new(0.0, top));
        layout::Node::with_children(room, vec![upper, lower])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for ((part, state), at) in self
                .parts
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                part.as_widget_mut().operate(state, at, renderer, operation);
            }
        });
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
        for ((part, state), at) in self
            .parts
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            part.as_widget_mut()
                .update(state, event, at, cursor, renderer, clipboard, shell, viewport);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.parts
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((part, state), at)| {
                part.as_widget()
                    .mouse_interaction(state, at, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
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
        for ((part, state), at) in self.parts.iter().zip(&tree.children).zip(layout.children()) {
            part.as_widget()
                .draw(state, renderer, theme, style, at, cursor, viewport);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        overlay::from_children(&mut self.parts, tree, layout, renderer, viewport, translation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lower_part_keeps_its_least_room() {
        assert!((upper_room(1000.0, 6.0, 300.0) - 694.0).abs() < f32::EPSILON);
        assert!((upper_room(400.0, 0.0, 300.0) - 200.0).abs() < f32::EPSILON);
        assert!(upper_room(0.0, 6.0, 300.0).abs() < f32::EPSILON);
    }
}
