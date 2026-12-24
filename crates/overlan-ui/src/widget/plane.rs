//! Planes: the sheet, the raised panel, cards and wells.
//!
//! A [`plane`] draws a [`Material`] behind any content, lit along its top
//! edge. Cards and the panel also light up a little along their edge around
//! the pointer, when the [effects](crate::fx) are on. It takes the size of the content, so give a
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
use iced::advanced::{Clipboard, Layout, Renderer as _, Shell, Widget};
use iced::{Color, Element, Event, Length, Rectangle, Size, Theme, Vector};

use crate::fx;
use crate::style::light::{Look, paint};
use crate::theme::color;

pub use crate::style::light::Material;

/// Strength of the light under the pointer on the edge of a card.
const CARD_EDGE: f32 = 0.2;
/// The same on a panel, which holds cards and stays quieter.
const PANEL_EDGE: f32 = 0.12;

/// Content on a lit plane, see [`plane`].
pub struct Plane<'a, Message> {
    content: Element<'a, Message>,
    look: Look,
    /// Strength of the light on its edge under the pointer.
    edge: f32,
    /// The color of the ambient light on it.
    ambient: Option<Color>,
}

/// What a plane remembers of its effects.
#[derive(Debug, Default)]
struct State {
    edge: fx::Edge,
    ambient: fx::Ambient,
}

/// Draws `content` on a plane of `material`, as large as the content.
pub fn plane<'a, Message>(
    material: Material,
    content: impl Into<Element<'a, Message>>,
) -> Plane<'a, Message> {
    Plane {
        content: content.into(),
        look: material.look(),
        edge: match material {
            Material::Card => CARD_EDGE,
            Material::Panel => PANEL_EDGE,
            _ => 0.0,
        },
        ambient: None,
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
    vacant.edge = 0.0;
    vacant
}

impl<Message> Plane<'_, Message> {
    /// Changes the corner radius.
    #[must_use]
    pub fn radius(mut self, radius: f32) -> Self {
        self.look.radius = radius;
        self
    }

    /// Tints the plane faintly from its left with the color of a cover;
    /// `None` leaves it as it is. The tint does not move and does not
    /// depend on the effects.
    #[must_use]
    pub fn tint(mut self, tint: impl Into<Option<Color>>) -> Self {
        self.look.tint = tint.into();
        self
    }

    /// Puts a faint light of `tone` on the top of the plane, one of the
    /// [effects](crate::fx). It turns slowly when `tone` changes.
    #[must_use]
    pub fn ambient(mut self, tone: Color) -> Self {
        self.ambient = Some(tone);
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
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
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
        if self.edge <= 0.0 && self.ambient.is_none() {
            return;
        }
        let state = tree.state.downcast_mut::<State>();
        if !fx::moving(renderer) {
            state.edge.put_out();
            return;
        }
        let bounds = layout.bounds();
        if self.edge > 0.0
            && let Some(next) = state
                .edge
                .follow(event, cursor, bounds, bounds.intersection(viewport))
        {
            shell.request_redraw_at(next);
        }
        if let Some(tone) = self.ambient
            && let Some(now) = fx::frame(event)
            && let Some(next) = state.ambient.turn(tone, now)
        {
            shell.request_redraw_at(next);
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
        if !layout.bounds().intersects(viewport) {
            return;
        }
        let bounds = layout.bounds();
        paint(renderer, bounds, &self.look);
        let draw = |renderer: &mut iced::Renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
        };
        if !fx::shown(renderer) {
            draw(renderer);
            return;
        }
        let state = tree.state.downcast_ref::<State>();
        state.edge.draw(renderer, bounds, self.look.radius, self.edge);
        if let Some(tone) = self.ambient {
            state.ambient.draw(renderer, bounds, self.look.radius, tone);
            // An effect is drawn after the planes of its layer: the content
            // gets one of its own, to lie on the light.
            renderer.with_layer(bounds, draw);
        } else {
            draw(renderer);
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
        self.content
            .as_widget_mut()
            .overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}

impl<'a, Message: 'a> From<Plane<'a, Message>> for Element<'a, Message> {
    fn from(plane: Plane<'a, Message>) -> Self {
        Element::new(plane)
    }
}
