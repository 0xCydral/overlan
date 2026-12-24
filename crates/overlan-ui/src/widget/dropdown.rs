//! A drop-down that looks like a button: a quiet label, the choice and an
//! arrow ("Order  Most players").
//!
//! iced's own is as wide as its longest option. This one is as wide as the
//! choice, and only its menu takes the room the options need.

use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::widget::{button, container, pick_list, row, space};
use iced::{
    Alignment, Background, Border, Color, Element, Event, Length, Padding, Point, Rectangle, Size, Theme,
    Vector,
};

use super::field::menu_style;
use super::say;
use super::text::width;
use crate::icon::Icon;
use crate::style::button::{Variant, style};
use crate::theme::metrics::{ICON, Metrics, SPACE_MD, SPACE_SM};
use crate::theme::{color, font};

/// Space between the label, the choice and the arrow.
const GAP: f32 = 7.0;
/// The height of a line, relative to its size.
const LINE: f32 = 1.3;

struct Dropdown<'a, Message> {
    /// The list and what it shows, as wide as its longest option.
    list: Element<'a, Message>,
    /// The label and the arrow, over the whole button.
    front: Element<'a, Message>,
    /// Where the list starts, after the label.
    from: f32,
    width: f32,
    height: f32,
}

/// A drop-down of `options` showing `selected`, after a `label` when there
/// is room for one.
pub fn dropdown<'a, T, Message>(
    m: &Metrics,
    label: Option<&str>,
    options: Vec<T>,
    selected: Option<T>,
    on_select: impl Fn(T) -> Message + 'a,
) -> Element<'a, Message>
where
    T: ToString + PartialEq + Clone + 'a,
    Message: Clone + 'a,
{
    let shown = selected.as_ref().map(ToString::to_string).unwrap_or_default();
    let from = label.map_or(0.0, |label| width(label, m.body, font::BODY) + GAP);
    // A pixel to spare, so rounding never wraps the choice.
    let choice = width(&shown, m.body, font::SEMIBOLD) + 1.0;
    let list = pick_list(options, selected, on_select)
        .handle(pick_list::Handle::None)
        .text_size(m.body)
        .text_line_height(LINE)
        .font(font::SEMIBOLD)
        .padding(Padding::from([(m.control - m.body * LINE) / 2.0, SPACE_MD]))
        .style(|_theme, _status| pick_list::Style {
            text_color: color::TEXT,
            placeholder_color: color::MUTED,
            handle_color: Color::TRANSPARENT,
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
        })
        .menu_style(menu_style);
    let front =
        container(
            row![]
                .push(label.map(|label| {
                    say::quiet(m, label.to_owned()).wrapping(iced::widget::text::Wrapping::None)
                }))
                .push(space::horizontal())
                .push(Icon::ChevronDown.glyph::<Message>(ICON, color::TEXT_SOFT))
                .align_y(Alignment::Center),
        )
        .padding(Padding::ZERO.left(SPACE_MD).right(SPACE_SM))
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .height(Length::Fill);
    Element::new(Dropdown {
        list: list.into(),
        front: front.into(),
        from,
        width: SPACE_MD + from + choice + GAP + ICON + SPACE_SM,
        height: m.control,
    })
}

/// The pointer as the list sees it: anywhere on the button is on the list.
fn onto_list(layout: Layout<'_>, cursor: mouse::Cursor) -> mouse::Cursor {
    match layout.children().next() {
        Some(list) if cursor.is_over(layout.bounds()) => mouse::Cursor::Available(list.bounds().center()),
        _ => cursor,
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Dropdown<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.list), Tree::new(&self.front)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[&self.list, &self.front]);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.width), Length::Fixed(self.height))
    }

    /// Three children: the list as drawn, the front, and the room its menu
    /// takes.
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        _limits: &layout::Limits,
    ) -> layout::Node {
        let size = Size::new(self.width, self.height);
        let open = layout::Limits::new(Size::ZERO, Size::new(f32::INFINITY, self.height));
        let widest = self
            .list
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, &open)
            .size()
            .width;
        let front = self.front.as_widget_mut().layout(
            &mut tree.children[1],
            renderer,
            &layout::Limits::new(Size::ZERO, size),
        );
        layout::Node::with_children(
            size,
            vec![
                layout::Node::new(Size::new(self.width - self.from, self.height))
                    .move_to(Point::new(self.from, 0.0)),
                front,
                layout::Node::new(Size::new(widest.max(self.width), self.height)),
            ],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        if let Some(front) = layout.children().nth(1) {
            self.front
                .as_widget_mut()
                .operate(&mut tree.children[1], front, renderer, operation);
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
        if let Some(list) = layout.children().next() {
            self.list.as_widget_mut().update(
                &mut tree.children[0],
                event,
                list,
                onto_list(layout, cursor),
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        inherited: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let status = if cursor.is_over(layout.bounds()) {
            button::Status::Hovered
        } else {
            button::Status::Active
        };
        let look = style(Variant::Secondary, self.height, status);
        renderer.fill_quad(
            Quad {
                bounds: layout.bounds(),
                border: look.border,
                shadow: look.shadow,
                ..Quad::default()
            },
            look.background.unwrap_or(Background::Color(Color::TRANSPARENT)),
        );
        for ((part, state), layout) in [&self.list, &self.front]
            .into_iter()
            .zip(&tree.children)
            .zip(layout.children())
        {
            part.as_widget()
                .draw(state, renderer, theme, inherited, layout, cursor, viewport);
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
        let menu = layout.children().nth(2)?;
        self.list
            .as_widget_mut()
            .overlay(&mut tree.children[0], menu, renderer, viewport, translation)
    }
}
