//! Planes: the sheet, the raised panel, cards and wells.
//!
//! A [`plane`] draws a [`Material`] behind any content, lit along its top
//! edge. It takes the size of the content, so give a
//! [`container`](iced::widget::container) with the padding you need:
//!
//! ```
//! use iced::widget::container;
//! use overlan_ui::widget::plane::card;
//!
//! # fn view<'a, M: 'a>() -> iced::Element<'a, M> {
//! card(container("Hello").padding(16)).into()
//! # }
//! ```

use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::{Element, Event, Length, Rectangle, Size, Theme, Vector};

use crate::style::light::{Look, paint};
use crate::theme::color;

pub use crate::style::light::Material;

/// Content on a lit plane, see [`plane`].
pub struct Plane<'a, Message> {
    content: Element<'a, Message>,
    look: Look,
}

/// Draws `content` on a plane of `material`, as large as the content.
pub fn plane<'a, Message>(
    material: Material,
    content: impl Into<Element<'a, Message>>,
) -> Plane<'a, Message> {
    Plane {
        content: content.into(),
        look: material.look(),
    }
}

/// A group of things on the sheet or on a panel.
pub fn card<'a, Message>(content: impl Into<Element<'a, Message>>) -> Plane<'a, Message> {
    plane(Material::Card, content)
}

/// A hollow in a card or panel, for drawings and long texts.
pub fn well<'a, Message>(content: impl Into<Element<'a, Message>>) -> Plane<'a, Message> {
    plane(Material::Well, content)
}

/// A place for something that is not there yet (a free seat, where to drop
/// files): a faint outline without a fill.
pub fn vacant<'a, Message>(content: impl Into<Element<'a, Message>>) -> Plane<'a, Message> {
    let mut vacant = plane(Material::Card, content);
    vacant.look = Look {
        top: color::white(0.0),
        bottom: color::white(0.0),
        ring: color::white(0.09),
        edge: color::white(0.0),
        ..vacant.look
    };
    vacant
}

impl<Message> Plane<'_, Message> {
    /// Changes the corner radius.
    #[must_use]
    pub fn radius(mut self, radius: f32) -> Self {
        self.look.radius = radius;
        self
    }
}

impl<Message> std::fmt::Debug for Plane<'_, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plane")
            .field("look", &self.look)
            .finish_non_exhaustive()
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Plane<'_, Message> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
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
        self.content.as_widget_mut().layout(tree, renderer, limits)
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
            .operate(tree, layout, renderer, operation);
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
        self.content
            .as_widget_mut()
            .update(tree, event, layout, cursor, renderer, clipboard, shell, viewport);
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
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        if !layout.bounds().intersects(viewport) {
            return;
        }
        paint(renderer, layout.bounds(), &self.look);
        self.content
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}

impl<'a, Message: 'a> From<Plane<'a, Message>> for Element<'a, Message> {
    fn from(plane: Plane<'a, Message>) -> Self {
        Element::new(plane)
    }
}
