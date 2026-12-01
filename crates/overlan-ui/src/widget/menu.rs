//! Context menus.
//!
//! A right click on a row (or a press on its "more" button) opens a short
//! list of actions where the pointer is:
//!
//! - [`right_click`] wraps any element and reports a right click with the
//!   pointer position in window coordinates.
//! - [`more_button`] is the visible "⋯" button that opens the same menu.
//! - [`menu`] draws the list of [`Entry`]s.
//! - [`menu_layer`] places an open menu over the page, kept inside the window,
//!   and closes it on a click outside.
//!
//! The application keeps which menu is open and where.

use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::widget::{button, column, container, mouse_area, opaque, pin, row, space, stack, text};
use iced::{Alignment, Element, Event, Length, Point, Rectangle, Size, Vector};

use crate::icon::Icon;
use crate::style::button as button_style;
use crate::style::container as shapes;
use crate::theme::metrics::{ICON_SMALL, ITEM_HEIGHT, TEXT_BASE, TEXT_CAPTION};
use crate::theme::{color, font};
use crate::widget::button::icon_button;

/// Width of a menu.
pub const MENU_WIDTH: f32 = 224.0;
/// Inner padding of a menu.
const PADDING: f32 = 4.0;
/// Height of a separator, with its margins.
const SEPARATOR: f32 = 9.0;
/// Distance kept from the window edges.
const MARGIN: f32 = 8.0;

/// Which mouse button opens the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trigger {
    Right,
    Left,
}

/// Reports a click with the pointer position, for opening a menu there.
pub struct ClickAt<'a, Message, Theme, Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    on_click: Box<dyn Fn(Point) -> Message + 'a>,
    trigger: Trigger,
}

/// Wraps `content` so that a right click on it emits `on_open` with the
/// pointer position in window coordinates.
pub fn right_click<'a, Message, Theme, Renderer>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
    on_open: impl Fn(Point) -> Message + 'a,
) -> ClickAt<'a, Message, Theme, Renderer> {
    ClickAt {
        content: content.into(),
        on_click: Box::new(on_open),
        trigger: Trigger::Right,
    }
}

/// A "⋯" button that emits `on_open` with the pointer position when pressed.
pub fn more_button<'a, Message: Clone + 'a>(on_open: impl Fn(Point) -> Message + 'a) -> Element<'a, Message> {
    let placeholder = on_open(Point::ORIGIN);
    ClickAt {
        content: icon_button(Icon::More).on_press(placeholder).into(),
        on_click: Box::new(on_open),
        trigger: Trigger::Left,
    }
    .into()
}

impl<Message, Theme, Renderer> std::fmt::Debug for ClickAt<'_, Message, Theme, Renderer> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClickAt")
            .field("trigger", &self.trigger)
            .finish_non_exhaustive()
    }
}

/// The pointer position last seen, in window coordinates.
#[derive(Debug, Clone, Copy, Default)]
struct State {
    pointer: Point,
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer> for ClickAt<'_, Message, Theme, Renderer>
where
    Renderer: renderer::Renderer,
{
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

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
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
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Event::Mouse(mouse::Event::CursorMoved { position }) = event {
            tree.state.downcast_mut::<State>().pointer = *position;
        }
        let pressed = match (self.trigger, event) {
            (Trigger::Right, Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)))
            | (Trigger::Left, Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))) => {
                cursor.is_over(layout.bounds())
            }
            _ => false,
        };
        // A "more" button opens the menu instead of acting as a button.
        if pressed && self.trigger == Trigger::Left {
            let pointer = tree.state.downcast_ref::<State>().pointer;
            shell.publish((self.on_click)(pointer));
            shell.capture_event();
            return;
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
        if pressed && !shell.is_event_captured() {
            let pointer = tree.state.downcast_ref::<State>().pointer;
            shell.publish((self.on_click)(pointer));
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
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
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}

impl<'a, Message, Theme, Renderer> From<ClickAt<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: 'a + renderer::Renderer,
{
    fn from(widget: ClickAt<'a, Message, Theme, Renderer>) -> Self {
        Element::new(widget)
    }
}

/// One line of a menu.
#[derive(Debug, Clone)]
pub enum Entry<Message> {
    /// An action.
    Item {
        /// Icon before the label.
        icon: Icon,
        /// What the action does.
        label: String,
        /// The keyboard shortcut, shown at the right.
        shortcut: Option<String>,
        /// The message; `None` shows the action disabled.
        on_press: Option<Message>,
        /// A destructive action, drawn in red.
        danger: bool,
    },
    /// A line between groups of actions.
    Separator,
}

impl<Message> Entry<Message> {
    /// An action.
    pub fn item(icon: Icon, label: impl Into<String>, on_press: Message) -> Self {
        Self::Item {
            icon,
            label: label.into(),
            shortcut: None,
            on_press: Some(on_press),
            danger: false,
        }
    }

    /// A destructive action.
    pub fn danger(icon: Icon, label: impl Into<String>, on_press: Message) -> Self {
        Self::Item {
            icon,
            label: label.into(),
            shortcut: None,
            on_press: Some(on_press),
            danger: true,
        }
    }

    /// Adds the keyboard shortcut shown at the right of an action.
    #[must_use]
    pub fn shortcut(mut self, keys: impl Into<String>) -> Self {
        if let Self::Item { shortcut, .. } = &mut self {
            *shortcut = Some(keys.into());
        }
        self
    }
}

/// The height of a menu of `entries`.
#[must_use]
pub fn height<Message>(entries: &[Entry<Message>]) -> f32 {
    let lines: f32 = entries
        .iter()
        .map(|entry| match entry {
            Entry::Item { .. } => ITEM_HEIGHT,
            Entry::Separator => SEPARATOR,
        })
        .sum();
    lines + PADDING * 2.0 + 2.0
}

/// Draws a menu of `entries`.
pub fn menu<'a, Message: Clone + 'a>(entries: Vec<Entry<Message>>) -> Element<'a, Message> {
    let mut list = column![];
    for entry in entries {
        let line: Element<'a, Message> = match entry {
            Entry::Separator => container(
                container(space())
                    .width(Length::Fill)
                    .height(1)
                    .style(|_theme| shapes::filled(color::BORDER_STRONG, 0.0)),
            )
            .padding([4.0, 0.0])
            .into(),
            Entry::Item {
                icon,
                label,
                shortcut,
                on_press,
                danger,
            } => {
                let enabled = on_press.is_some();
                let (tone, icon_tone) = match (enabled, danger) {
                    (false, _) => (color::MUTED, color::MUTED),
                    (true, true) => (color::DANGER_TEXT, color::DANGER_TEXT),
                    (true, false) => (color::TEXT, color::TEXT_2),
                };
                let mut line = row![
                    icon.view(ICON_SMALL + 1.0, icon_tone),
                    text(label)
                        .size(TEXT_BASE)
                        .color(tone)
                        .wrapping(text::Wrapping::None),
                    space::horizontal(),
                ]
                .spacing(9)
                .align_y(Alignment::Center);
                if let Some(keys) = shortcut {
                    line = line.push(
                        text(keys)
                            .size(TEXT_CAPTION)
                            .font(font::REGULAR)
                            .color(color::MUTED),
                    );
                }
                button(line.height(Length::Fill))
                    .height(ITEM_HEIGHT)
                    .width(Length::Fill)
                    .padding([0.0, 8.0])
                    .on_press_maybe(on_press)
                    .style(|_theme, status| {
                        let mut style = button_style::row(false, 5.0, status);
                        if status == iced::widget::button::Status::Hovered {
                            style.background = Some(color::ACTIVE.into());
                        }
                        style
                    })
                    .into()
            }
        };
        list = list.push(line);
    }
    container(list)
        .padding(PADDING)
        .width(MENU_WIDTH)
        .style(shapes::popover)
        .into()
}

/// Draws `base` with an open menu over it. `open` is where the menu was
/// asked for (window coordinates), with its entries; the menu is moved to
/// stay inside `window`. A click anywhere outside it, or a right click,
/// emits `on_close`.
pub fn menu_layer<'a, Message: Clone + 'a>(
    base: impl Into<Element<'a, Message>>,
    open: Option<(Point, Vec<Entry<Message>>)>,
    window: Size,
    on_close: Message,
) -> Element<'a, Message> {
    let layer: Element<'a, Message> = match open {
        None => space().into(),
        Some((at, entries)) => {
            let height = height(&entries);
            let x = at.x.min(window.width - MENU_WIDTH - MARGIN).max(MARGIN);
            let y = if at.y + height > window.height - MARGIN {
                (at.y - height).max(MARGIN)
            } else {
                at.y
            };
            let catcher = mouse_area(container(space()).width(Length::Fill).height(Length::Fill))
                .on_press(on_close.clone())
                .on_right_press(on_close);
            stack![catcher, pin(opaque(menu(entries))).x(x).y(y)].into()
        }
    };
    stack![base.into(), layer].into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_height_counts_items_and_separators() {
        let entries = vec![
            Entry::item(Icon::Copy, "Copy", ()),
            Entry::Separator,
            Entry::danger(Icon::Trash, "Remove", ()),
        ];
        assert!(
            (height(&entries) - (ITEM_HEIGHT * 2.0 + SEPARATOR + PADDING * 2.0 + 2.0)).abs() < f32::EPSILON
        );
    }
}
