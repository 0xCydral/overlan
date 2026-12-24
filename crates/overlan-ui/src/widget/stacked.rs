//! Two panels over each other: the first as high as its content, the second
//! with the rest of the room.
//!
//! ```
//! use iced::widget::text;
//! use overlan_ui::widget::stacked::stacked;
//!
//! # fn view<'a, M: 'a>() -> iced::Element<'a, M> {
//! stacked(text("A game"), text("The chat"), 6.0, 220.0)
//! # }
//! ```

use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::{Element, Event, Length, Rectangle, Size, Theme, Vector};

/// See [`stacked`].
struct Stacked<'a, Message> {
    parts: [Element<'a, Message>; 2],
    spacing: f32,
    least: f32,
}

/// Puts `top` over `bottom`, `spacing` apart, in all the room there is.
///
/// `top` gets the height its content needs, even when it is made to fill or
/// scrolls, but always leaves `least` pixels to `bottom`, which takes what
/// is left.
pub fn stacked<'a, Message: 'a>(
    top: impl Into<Element<'a, Message>>,
    bottom: impl Into<Element<'a, Message>>,
    spacing: f32,
    least: f32,
) -> Element<'a, Message> {
    Element::new(Stacked {
        parts: [top.into(), bottom.into()],
        spacing,
        least,
    })
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Stacked<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        self.parts.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.parts);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let room = limits.max();
        let [top, bottom] = &mut self.parts;
        let most = (room.height - self.spacing - self.least).max(0.0);
        // Compressed, what fills shrinks to its content.
        let hug = layout::Limits::with_compression(
            Size::new(room.width, 0.0),
            Size::new(room.width, most),
            Size::new(false, true),
        );
        let first = top.as_widget_mut().layout(&mut tree.children[0], renderer, &hug);
        let from = first.size().height + self.spacing;
        let rest = Size::new(room.width, (room.height - from).max(0.0));
        let second = bottom
            .as_widget_mut()
            .layout(&mut tree.children[1], renderer, &layout::Limits::new(rest, rest))
            .translate(Vector::new(0.0, from));
        layout::Node::with_children(room, vec![first, second])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        for ((part, state), layout) in self
            .parts
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            part.as_widget_mut().operate(state, layout, renderer, operation);
        }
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
        for ((part, state), layout) in self
            .parts
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            part.as_widget_mut()
                .update(state, event, layout, cursor, renderer, clipboard, shell, viewport);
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
            .map(|((part, state), layout)| {
                part.as_widget()
                    .mouse_interaction(state, layout, cursor, viewport, renderer)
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
        for ((part, state), layout) in self.parts.iter().zip(&tree.children).zip(layout.children()) {
            part.as_widget()
                .draw(state, renderer, theme, style, layout, cursor, viewport);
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
