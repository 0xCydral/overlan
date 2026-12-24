//! Rows that can be chosen, and the names of their columns.
//!
//! A [`list_row`] lights up under the pointer, keeps a raised fill while it
//! is the chosen one and can carry quick actions that show over its right
//! end without moving anything. Lay out the cells with the same widths as
//! the [`columns`] above them. [`rows`] stacks rows with a thin line between
//! those at rest.
//!
//! ```
//! use overlan_ui::widget::list::{list_row, rows};
//!
//! # #[derive(Clone)] enum Message { Choose(u32) }
//! # fn view<'a>() -> iced::Element<'a, Message> {
//! rows(
//!     (0..3)
//!         .map(|n| {
//!             list_row(iced::widget::text(n.to_string()))
//!                 .selected(n == 0)
//!                 .on_press(Message::Choose(n))
//!         })
//!         .collect(),
//! )
//! # }
//! ```

use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::widget::{Row as Cells, column, container, space};
use iced::{
    Alignment, Element, Event, Length, Padding, Point, Rectangle, Size, Theme, Vector, touch, window,
};

use crate::style::light::{across, chosen, fill, hairline, paint};
use crate::theme::color;
use crate::theme::metrics::{Metrics, RADIUS, RADIUS_CARD, ROW_HEIGHT, SPACE_LG, SPACE_MD};
use crate::widget::say;

/// Space around the content of a row, left and right.
pub const ROW_PADDING: f32 = SPACE_MD;
/// Where the line between two rows starts: past a face or a cover.
const LINE_FROM: f32 = 56.0;
/// The room over which quick actions fade in from the cells under them.
const FADE: f32 = 32.0;
/// Space between quick actions and the right end of the row.
const ACTIONS_RIGHT: f32 = 8.0;

/// A row of cells around `content`, see the [module](self).
#[allow(clippy::struct_excessive_bools)]
pub struct Row<'a, Message> {
    content: Element<'a, Message>,
    actions: Option<Element<'a, Message>>,
    /// The table keeps free room for the actions.
    room: bool,
    selected: bool,
    on_press: Option<Message>,
    height: f32,
    divider: bool,
    line_from: f32,
    /// The row grows with its content; `height` is the least it has.
    fits: bool,
}

/// A row around `content`, as wide as its list.
pub fn list_row<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Row<'a, Message> {
    Row {
        content: container(content)
            .height(Length::Fill)
            .width(Length::Fill)
            .padding(Padding::from([0.0, ROW_PADDING]))
            .align_y(Alignment::Center)
            .into(),
        actions: None,
        room: false,
        selected: false,
        on_press: None,
        height: ROW_HEIGHT,
        divider: true,
        line_from: LINE_FROM,
        fits: false,
    }
}

/// A row of a card that is as high as its content needs, at least `least`:
/// for texts that wrap, such as the explanation of a setting.
pub fn fitted_row<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    padding: impl Into<Padding>,
    least: f32,
) -> Row<'a, Message> {
    Row {
        content: container(content).width(Length::Fill).padding(padding).into(),
        height: least,
        fits: true,
        ..list_row(space())
    }
}

impl<'a, Message: Clone + 'a> Row<'a, Message> {
    /// Draws the row as the chosen one.
    #[must_use]
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Makes the row pressable.
    #[must_use]
    pub fn on_press(mut self, message: Message) -> Self {
        self.on_press = Some(message);
        self
    }

    /// Sets the height of the row.
    #[must_use]
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    /// Quick actions shown over the right end while the pointer is on the
    /// row. They take no room of their own.
    #[must_use]
    pub fn actions(mut self, actions: impl Into<Element<'a, Message>>) -> Self {
        self.actions = Some(actions.into());
        self
    }

    /// The table has free room at its right end for the quick actions: they
    /// need no backing, and stay visible on the chosen row.
    #[must_use]
    pub fn room_for_actions(mut self, room: bool) -> Self {
        self.room = room;
        self
    }

    /// Draws the line below the row or not.
    #[must_use]
    pub fn divider(mut self, divider: bool) -> Self {
        self.divider = divider;
        self
    }

    /// Where the line below the row starts, for a row whose first cell is
    /// wider than a face.
    #[must_use]
    pub fn line_from(mut self, x: f32) -> Self {
        self.line_from = x;
        self
    }

    /// Builds the widget.
    #[must_use]
    pub fn view(self) -> Element<'a, Message> {
        Element::new(self)
    }
}

impl<Message> std::fmt::Debug for Row<'_, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Row")
            .field("selected", &self.selected)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl<'a, Message: Clone + 'a> From<Row<'a, Message>> for Element<'a, Message> {
    fn from(row: Row<'a, Message>) -> Self {
        row.view()
    }
}

/// Stacks `list`, leaving out the lines that would touch the chosen row or
/// close the list.
pub fn rows<'a, Message: Clone + 'a>(list: Vec<Row<'a, Message>>) -> Element<'a, Message> {
    let mut before_chosen: Vec<bool> = list.iter().skip(1).map(|row| row.selected).collect();
    before_chosen.push(true);
    let items = list.into_iter().zip(before_chosen).map(|(row, last)| {
        let line = row.divider && !row.selected && !last;
        row.divider(line).view()
    });
    column(items).into()
}

/// The names of the columns of a table, 30px high. Each cell comes with its
/// width; `spacing` is the one the rows use.
pub fn columns<'a, Message: 'a>(
    m: &Metrics,
    spacing: f32,
    names: Vec<(String, Length, Alignment)>,
) -> Element<'a, Message> {
    let cells = names.into_iter().map(|(name, width, align)| {
        container(
            say::small(m, name)
                .color(color::MUTED)
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .width(width)
        .align_x(align)
        .clip(true)
        .into()
    });
    container(Cells::with_children(cells).spacing(spacing))
        .padding(Padding::from([0.0, ROW_PADDING]))
        .height(30)
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .into()
}

/// An empty cell as wide as `width`.
pub fn blank<'a, Message: 'a>(width: impl Into<Length>) -> Element<'a, Message> {
    space().width(width).into()
}

/// How the pointer stands on a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Pointer {
    #[default]
    Away,
    Over,
    Pressing,
}

#[derive(Debug, Default)]
struct State {
    pressed: bool,
    /// What was drawn last, to redraw when it changes.
    drawn: Pointer,
}

impl<Message> Row<'_, Message> {
    fn pointer(&self, state: &State, layout: Layout<'_>, cursor: mouse::Cursor) -> Pointer {
        if !cursor.is_over(layout.bounds()) {
            Pointer::Away
        } else if state.pressed && self.on_press.is_some() {
            Pointer::Pressing
        } else {
            Pointer::Over
        }
    }

    fn shows_actions(&self, pointer: Pointer) -> bool {
        self.actions.is_some() && (pointer != Pointer::Away || (self.room && self.selected))
    }
}

impl<Message: Clone> Widget<Message, Theme, iced::Renderer> for Row<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        let mut children = vec![Tree::new(&self.content)];
        children.extend(self.actions.as_ref().map(Tree::new));
        children
    }

    fn diff(&self, tree: &mut Tree) {
        let mut children = vec![self.content.as_widget()];
        children.extend(self.actions.as_ref().map(Element::as_widget));
        tree.diff_children(&children);
    }

    fn size(&self) -> Size<Length> {
        let height = if self.fits {
            Length::Shrink
        } else {
            Length::Fixed(self.height)
        };
        Size::new(Length::Fill, height)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        if self.fits {
            let width = limits.max().width;
            let room = layout::Limits::with_compression(
                Size::ZERO,
                Size::new(width, f32::INFINITY),
                Size::new(false, true),
            );
            let content = self
                .content
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, &room);
            let own = content.size().height;
            let height = own.max(self.height);
            return layout::Node::with_children(
                Size::new(width, height),
                vec![content.move_to(Point::new(0.0, (height - own) / 2.0))],
            );
        }
        let size =
            limits
                .width(Length::Fill)
                .height(self.height)
                .resolve(Length::Fill, self.height, Size::ZERO);
        let inside = layout::Limits::new(Size::ZERO, size);
        let mut nodes = vec![
            self.content
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, &inside),
        ];
        if let Some(actions) = &mut self.actions {
            let node = actions
                .as_widget_mut()
                .layout(&mut tree.children[1], renderer, &inside);
            let own = node.size();
            nodes.push(node.move_to(Point::new(
                size.width - own.width - ACTIONS_RIGHT,
                (size.height - own.height) / 2.0,
            )));
        }
        layout::Node::with_children(size, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        for ((child, state), layout) in std::iter::once(&mut self.content)
            .chain(self.actions.as_mut())
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child.as_widget_mut().operate(state, layout, renderer, operation);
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
        let (cells, quick) = tree.children.split_at_mut(1);
        let mut parts = layout.children();
        let (cells_at, quick_at) = (parts.next(), parts.next());
        // The quick actions lie on top: they take the pointer first.
        for (child, state, at) in [
            (self.actions.as_mut(), quick.first_mut(), quick_at),
            (Some(&mut self.content), cells.first_mut(), cells_at),
        ] {
            if let (Some(child), Some(state), Some(at)) = (child, state, at) {
                child
                    .as_widget_mut()
                    .update(state, event, at, cursor, renderer, clipboard, shell, viewport);
                if shell.is_event_captured() {
                    return;
                }
            }
        }
        let over = cursor.is_over(layout.bounds());
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. })
                if over && self.on_press.is_some() =>
            {
                state.pressed = true;
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. })
                if std::mem::take(&mut state.pressed) =>
            {
                if over && let Some(message) = &self.on_press {
                    shell.publish(message.clone());
                }
                shell.capture_event();
            }
            Event::Touch(touch::Event::FingerLost { .. }) => state.pressed = false,
            _ => {}
        }
        let pointer = self.pointer(tree.state.downcast_ref(), layout, cursor);
        let state = tree.state.downcast_mut::<State>();
        if let Event::Window(window::Event::RedrawRequested(_)) = event {
            state.drawn = pointer;
        } else if state.drawn != pointer {
            shell.request_redraw();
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
        let inner = std::iter::once(&self.content)
            .chain(self.actions.as_ref())
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((child, state), layout)| {
                child
                    .as_widget()
                    .mouse_interaction(state, layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default();
        if inner == mouse::Interaction::default()
            && self.on_press.is_some()
            && cursor.is_over(layout.bounds())
        {
            mouse::Interaction::Pointer
        } else {
            inner
        }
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
        let bounds = layout.bounds();
        if !bounds.intersects(viewport) {
            return;
        }
        let pointer = self.pointer(tree.state.downcast_ref(), layout, cursor);
        let lit = self.on_press.is_some() && pointer != Pointer::Away;
        let radius = if self.fits { RADIUS_CARD } else { RADIUS };
        if self.selected {
            paint(renderer, bounds, &chosen(radius));
        } else if lit {
            let tint = if pointer == Pointer::Pressing { 0.05 } else { 0.03 };
            fill(renderer, bounds, radius, color::white(tint));
        } else if self.divider && self.fits {
            let line = Rectangle {
                x: bounds.x + SPACE_LG,
                y: bounds.y + bounds.height - 1.0,
                width: bounds.width - SPACE_LG * 2.0,
                height: 1.0,
            };
            fill(renderer, line, 0.0, color::LINE);
        } else if self.divider {
            let line = Rectangle {
                x: bounds.x + self.line_from,
                y: bounds.y + bounds.height - 1.0,
                width: bounds.width - self.line_from - ROW_PADDING,
                height: 1.0,
            };
            fill(renderer, line, 0.0, hairline(color::LINE, 24.0, line.width));
        }

        let mut parts = layout.children();
        if let Some(cells) = parts.next() {
            self.content
                .as_widget()
                .draw(&tree.children[0], renderer, theme, style, cells, cursor, viewport);
        }
        if let (Some(actions), Some(at), true) = (&self.actions, parts.next(), self.shows_actions(pointer))
            && let Some(clip) = bounds.intersection(viewport)
        {
            // A layer of its own, over the text of the cells.
            renderer.with_layer(clip, |renderer| {
                if !self.room {
                    let backing = if self.selected {
                        color::CHOSEN_BACKING
                    } else {
                        color::ROW_BACKING
                    };
                    let from = at.bounds().x - FADE;
                    let strip = Rectangle {
                        x: from,
                        y: bounds.y + 1.0,
                        width: FADE,
                        height: bounds.height - 2.0,
                    };
                    fill(
                        renderer,
                        strip,
                        0.0,
                        across(color::with_alpha(backing, 0.0), backing),
                    );
                    let rest = Rectangle {
                        x: from + FADE,
                        width: bounds.x + bounds.width - from - FADE - 1.0,
                        ..strip
                    };
                    fill(renderer, rest, RADIUS - 1.0, backing);
                }
                actions
                    .as_widget()
                    .draw(&tree.children[1], renderer, theme, style, at, cursor, viewport);
            });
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
        let open: Vec<_> = std::iter::once(&mut self.content)
            .chain(self.actions.as_mut())
            .zip(&mut tree.children)
            .zip(layout.children())
            .filter_map(|((child, state), layout)| {
                child
                    .as_widget_mut()
                    .overlay(state, layout, renderer, viewport, translation)
            })
            .collect();
        (!open.is_empty()).then(|| overlay::Group::with_children(open).overlay())
    }
}
