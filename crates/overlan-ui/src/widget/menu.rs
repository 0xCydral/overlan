//! Context menus.
//!
//! A right click on a row opens a short list of actions at the pointer; a
//! press on a menu button opens it under the button:
//!
//! - [`right_click`] wraps any element and reports a right click with the
//!   pointer position, as an empty [`Rectangle`] in window coordinates.
//! - [`anchored`] wraps a button and reports a press with the button's
//!   bounds in window coordinates; [`more_button`] is the "⋯" one.
//! - [`menu`] draws the list of [`Entry`]s.
//! - [`menu_layer`] places an open menu next to what opened it, kept inside
//!   the window (see [`crate::widget::anchor`]), and closes it on a click
//!   outside or a scroll.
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
use crate::widget::anchor::{self, Align, Side};
use crate::widget::button::icon_button;
use crate::widget::toggle::toggle;
use crate::widget::tooltip::{Position, tip};

/// Width of a menu.
pub const MENU_WIDTH: f32 = 224.0;
/// Inner padding of a menu.
const PADDING: f32 = 5.0;
/// Height of a separator, with its margins.
const SEPARATOR: f32 = 9.0;
/// Space between a menu and the button that opened it.
const GAP: f32 = 4.0;

/// Which mouse button opens the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trigger {
    Right,
    Left,
}

/// Reports a click with where to open a menu: the pointer (right click) or
/// the bounds of the wrapped button (left click), in window coordinates.
pub struct ClickAt<'a, Message, Theme, Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    on_click: Box<dyn Fn(Rectangle) -> Message + 'a>,
    trigger: Trigger,
}

/// Wraps `content` so that a right click on it emits `on_open` with the
/// pointer position (an empty rectangle) in window coordinates.
pub fn right_click<'a, Message, Theme, Renderer>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
    on_open: impl Fn(Rectangle) -> Message + 'a,
) -> ClickAt<'a, Message, Theme, Renderer> {
    ClickAt {
        content: content.into(),
        on_click: Box::new(on_open),
        trigger: Trigger::Right,
    }
}

/// Wraps a button so that pressing it emits `on_open` with the button's
/// bounds in window coordinates, for a menu that opens under it. Give the
/// button an `on_press` so it looks enabled; the press is taken here.
pub fn anchored<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    on_open: impl Fn(Rectangle) -> Message + 'a,
) -> Element<'a, Message> {
    ClickAt {
        content: content.into(),
        on_click: Box::new(on_open),
        trigger: Trigger::Left,
    }
    .into()
}

/// A "⋯" button, named by a `label` tooltip, that opens a menu under
/// itself, see [`anchored`].
pub fn more_button<'a, Message: Clone + 'a>(
    label: impl Into<String>,
    on_open: impl Fn(Rectangle) -> Message + 'a,
) -> Element<'a, Message> {
    let placeholder = on_open(Rectangle::default());
    tip(
        anchored(icon_button(Icon::More).on_press(placeholder), on_open),
        label,
        Position::Top,
    )
}

impl<Message, Theme, Renderer> std::fmt::Debug for ClickAt<'_, Message, Theme, Renderer> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClickAt")
            .field("trigger", &self.trigger)
            .finish_non_exhaustive()
    }
}

/// How far the widget is drawn from where it is laid out (scrolling), so
/// its bounds and the pointer can be told in window coordinates.
#[derive(Debug, Clone, Copy, Default)]
struct State {
    translation: Vector,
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
        let translation = tree.state.downcast_ref::<State>().translation;
        let pressed = match (self.trigger, event) {
            (Trigger::Right, Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)))
            | (Trigger::Left, Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))) => {
                cursor.is_over(layout.bounds())
            }
            _ => false,
        };
        // A "more" button opens the menu instead of acting as a button.
        if pressed && self.trigger == Trigger::Left {
            shell.publish((self.on_click)(layout.bounds() + translation));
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
        if pressed
            && !shell.is_event_captured()
            && let Some(pointer) = cursor.position()
        {
            shell.publish((self.on_click)(Rectangle::new(pointer + translation, Size::ZERO)));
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
        // Asked before every event, with the current scroll translation.
        tree.state.downcast_mut::<State>().translation = translation;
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
        /// The action turns something on and off: whether it is on.
        switch: Option<bool>,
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
            switch: None,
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
            switch: None,
        }
    }

    /// Something to turn on and off, now `on`, with a switch at the right.
    pub fn switch(icon: Icon, label: impl Into<String>, on: bool, on_press: Message) -> Self {
        Self::Item {
            icon,
            label: label.into(),
            shortcut: None,
            on_press: Some(on_press),
            danger: false,
            switch: Some(on),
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
                    .style(|_theme| shapes::filled(color::white(0.07), 0.0)),
            )
            .padding([4.0, 0.0])
            .into(),
            Entry::Item {
                icon,
                label,
                shortcut,
                on_press,
                danger,
                switch,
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
                            .font(font::BODY)
                            .color(color::TEXT_SOFT),
                    );
                }
                if let Some((on, message)) = switch.zip(on_press.clone()) {
                    // The whole line does the same as the switch in it.
                    line = line.push(toggle(on, move |_| message.clone()));
                }
                button(line.height(Length::Fill))
                    .height(ITEM_HEIGHT)
                    .width(Length::Fill)
                    .padding([0.0, 8.0])
                    .on_press_maybe(on_press)
                    .style(|_theme, status| {
                        let mut style = button_style::row(false, 7.0, status);
                        if status == iced::widget::button::Status::Hovered {
                            style.background = Some(color::white(0.1).into());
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

/// Where a menu of `size` opens for `anchor` (window coordinates) in a
/// window of `window`: at the pointer for a right click (an empty anchor),
/// under the button otherwise, flipped and shifted to stay inside.
#[must_use]
pub fn position(anchor: Rectangle, size: Size, window: Size) -> Point {
    if anchor.width <= 0.0 && anchor.height <= 0.0 {
        // At the pointer: down and right of it, or flipped where it fits.
        let x = if anchor.x + size.width > window.width - anchor::MARGIN {
            anchor.x - size.width
        } else {
            anchor.x
        };
        let at = Rectangle::new(Point::new(x, anchor.y), Size::ZERO);
        anchor::place(at, size, window, Side::Bottom, Align::Start, 0.0)
    } else {
        // Under a button: lined up with the edge nearer the window's middle.
        let align = if anchor.center_x() > window.width / 2.0 {
            Align::End
        } else {
            Align::Start
        };
        anchor::place(anchor, size, window, Side::Bottom, align, GAP)
    }
}

/// Draws `base` with an open menu over it. `open` is what opened the menu
/// (see [`position`]), with its entries. While it is open the page under it
/// does not react to the pointer; a click anywhere outside it, a right
/// click or a scroll emits `on_close`.
pub fn menu_layer<'a, Message: Clone + 'a>(
    base: impl Into<Element<'a, Message>>,
    open: Option<(Rectangle, Vec<Entry<Message>>)>,
    window: Size,
    on_close: Message,
) -> Element<'a, Message> {
    let layer: Element<'a, Message> = match open {
        None => space().into(),
        Some((anchor, entries)) => {
            let at = position(anchor, Size::new(MENU_WIDTH, height(&entries)), window);
            let on_scroll = on_close.clone();
            let catcher = mouse_area(container(space()).width(Length::Fill).height(Length::Fill))
                .on_press(on_close.clone())
                .on_right_press(on_close.clone())
                .on_middle_press(on_close)
                .on_scroll(move |_| on_scroll.clone());
            stack![opaque(catcher), pin(opaque(menu(entries))).x(at.x).y(at.y)].into()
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

    const WINDOW: Size = Size::new(1000.0, 700.0);
    const MENU: Size = Size::new(MENU_WIDTH, 200.0);

    #[test]
    fn a_right_click_opens_at_the_pointer() {
        let pointer = Rectangle::new(Point::new(300.0, 200.0), Size::ZERO);
        assert_eq!(position(pointer, MENU, WINDOW), Point::new(300.0, 200.0));
    }

    #[test]
    fn a_right_click_near_the_corner_opens_up_and_left() {
        let pointer = Rectangle::new(Point::new(950.0, 650.0), Size::ZERO);
        assert_eq!(
            position(pointer, MENU, WINDOW),
            Point::new(950.0 - MENU_WIDTH, 450.0)
        );
    }

    #[test]
    fn a_button_menu_opens_under_the_button() {
        let button = Rectangle::new(Point::new(100.0, 40.0), Size::new(200.0, 36.0));
        assert_eq!(position(button, MENU, WINDOW), Point::new(100.0, 80.0));
        // On the right half it lines up with the button's right edge.
        let button = Rectangle::new(Point::new(940.0, 40.0), Size::new(36.0, 36.0));
        assert_eq!(
            position(button, MENU, WINDOW),
            Point::new(976.0 - MENU_WIDTH, 80.0)
        );
        // Near the bottom it opens above, never over the button.
        let button = Rectangle::new(Point::new(400.0, 640.0), Size::new(36.0, 36.0));
        assert!((position(button, MENU, WINDOW).y - (640.0 - GAP - 200.0)).abs() < f32::EPSILON);
    }
}
