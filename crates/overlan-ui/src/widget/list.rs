//! Lists: navigation items, rows, group headers and the top bar of a page.
//!
//! Rows are dense (40px), separated by 1px dividers and highlighted on
//! hover; a selected row keeps the selection fill. Group headers are bands
//! with a label and a muted count, optionally collapsible.

use iced::widget::{button, column, container, row, space, text};
use iced::{Alignment, Element, Length, Padding};

use crate::icon::Icon;
use crate::style::button as button_style;
use crate::style::container as shapes;
use crate::theme::metrics::{
    GROUP_HEIGHT, ICON, ICON_SMALL, ITEM_HEIGHT, RADIUS, ROW_HEIGHT, SPACE_LG, SPACE_MD, SPACE_SM, TEXT_BASE,
    TEXT_CAPTION, TEXT_SMALL, TOP_BAR_HEIGHT,
};
use crate::theme::{color, font};
use crate::widget::section::divider;

/// What a navigation item shows at its right edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trailing {
    /// Nothing.
    None,
    /// A quiet count, such as the number of games.
    Count(String),
    /// A filled mark for something new, such as unread messages.
    Badge(u32),
}

/// A sidebar item: icon, label and an optional count or badge.
pub fn nav_item<'a, Message: Clone + 'a>(
    icon: Icon,
    label: impl Into<String>,
    selected: bool,
    trailing: Trailing,
    on_press: Message,
) -> Element<'a, Message> {
    let tone = if selected { color::TEXT } else { color::TEXT_2 };
    let icon_tone = if selected { color::ACCENT } else { color::MUTED };
    let mut content = row![
        icon.view(ICON, icon_tone),
        text(label.into())
            .size(TEXT_BASE)
            .font(font::MEDIUM)
            .color(tone)
            .wrapping(text::Wrapping::None),
        space::horizontal(),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    match trailing {
        Trailing::None | Trailing::Badge(0) => {}
        Trailing::Count(count) => {
            content = content.push(text(count).size(TEXT_SMALL).color(color::MUTED));
        }
        Trailing::Badge(n) => content = content.push(badge(n)),
    }
    button(content.height(Length::Fill))
        .height(ITEM_HEIGHT)
        .width(Length::Fill)
        .padding([0.0, SPACE_SM])
        .on_press(on_press)
        .style(move |_theme, status| button_style::row(selected, RADIUS, status))
        .into()
}

/// A small count of new things (unread messages).
pub fn badge<'a, Message: 'a>(n: u32) -> Element<'a, Message> {
    let label = if n > 99 { "99+".to_owned() } else { n.to_string() };
    container(
        text(label)
            .size(TEXT_CAPTION)
            .font(font::MEDIUM)
            .color(color::ON_PRIMARY),
    )
    .padding([0.0, 6.0])
    .style(|_theme| shapes::filled(color::PRIMARY, 8.0))
    .into()
}

/// Builder for a list row. Convert it with `.into()` or [`Row::view`].
pub struct Row<'a, Message> {
    content: Element<'a, Message>,
    selected: bool,
    on_press: Option<Message>,
    height: f32,
    divider: bool,
}

/// A full-width row around `content`, 40px high, with a divider below.
pub fn list_row<'a, Message>(content: impl Into<Element<'a, Message>>) -> Row<'a, Message> {
    Row {
        content: content.into(),
        selected: false,
        on_press: None,
        height: ROW_HEIGHT,
        divider: true,
    }
}

impl<'a, Message: Clone + 'a> Row<'a, Message> {
    /// Draws the row as selected.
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

    /// Draws the divider below the row or not (the last row of a bordered
    /// table has none: the border closes it).
    #[must_use]
    pub fn divider(mut self, divider: bool) -> Self {
        self.divider = divider;
        self
    }

    /// Leaves out the divider below the row.
    #[must_use]
    pub fn no_divider(mut self) -> Self {
        self.divider = false;
        self
    }

    /// Builds the widget.
    #[must_use]
    pub fn view(self) -> Element<'a, Message> {
        let selected = self.selected;
        let body = container(self.content)
            .height(Length::Fill)
            .width(Length::Fill)
            .padding([0.0, SPACE_MD])
            .align_y(Alignment::Center);
        let item: Element<'a, Message> = match self.on_press {
            Some(message) => button(body)
                .height(self.height)
                .width(Length::Fill)
                .padding(0)
                .on_press(message)
                .style(move |_theme, status| button_style::row(selected, RADIUS, status))
                .into(),
            None => container(body)
                .height(self.height)
                .width(Length::Fill)
                .style(move |_theme| {
                    if selected {
                        shapes::filled(color::SELECT, RADIUS)
                    } else {
                        iced::widget::container::Style::default()
                    }
                })
                .into(),
        };
        if self.divider {
            // Inset, so a highlighted row's rounded corners stay clear of it.
            column![item, container(divider()).padding([0.0, SPACE_MD])].into()
        } else {
            item
        }
    }
}

impl<'a, Message: Clone + 'a> From<Row<'a, Message>> for Element<'a, Message> {
    fn from(row: Row<'a, Message>) -> Self {
        row.view()
    }
}

/// A group header: a band with a label and a muted count. With `on_toggle`
/// it shows a chevron and opens or closes the group.
pub fn group_header<'a, Message: Clone + 'a>(
    label: impl Into<String>,
    count: Option<usize>,
    open: bool,
    on_toggle: Option<Message>,
) -> Element<'a, Message> {
    let mut content = row![].spacing(SPACE_SM).align_y(Alignment::Center);
    if on_toggle.is_some() {
        let chevron = if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        let mark: Element<'a, Message> = chevron.view(12.0, color::MUTED).into();
        content = content.push(mark);
    }
    content = content.push(
        text(label.into())
            .size(TEXT_SMALL)
            .font(font::MEDIUM)
            .color(color::TEXT_2),
    );
    if let Some(count) = count {
        content = content.push(text(count.to_string()).size(TEXT_SMALL).color(color::MUTED));
    }
    let band = container(content)
        .height(GROUP_HEIGHT)
        .width(Length::Fill)
        .padding([0.0, SPACE_LG])
        .align_y(Alignment::Center)
        .style(shapes::band);
    let header: Element<'a, Message> = match on_toggle {
        Some(message) => button(band)
            .padding(0)
            .width(Length::Fill)
            .on_press(message)
            .style(button_style::bare)
            .into(),
        None => band.into(),
    };
    column![header, divider()].into()
}

/// One step of a breadcrumb: a label, pressable to go back to it.
#[derive(Debug, Clone)]
pub struct Crumb<Message> {
    /// The label.
    pub label: String,
    /// Where pressing it goes; `None` for the current page.
    pub on_press: Option<Message>,
}

/// The bar at the top of the main panel: the breadcrumb on the left and the
/// page's actions on the right.
pub fn top_bar<'a, Message: Clone + 'a>(
    crumbs: Vec<Crumb<Message>>,
    actions: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let last = crumbs.len().saturating_sub(1);
    let mut trail = row![].spacing(6).align_y(Alignment::Center);
    for (index, crumb) in crumbs.into_iter().enumerate() {
        if index > 0 {
            let mark: Element<'a, Message> = Icon::ChevronRight.view(12.0, color::MUTED).into();
            trail = trail.push(mark);
        }
        let current = index == last;
        let label = text(crumb.label)
            .size(TEXT_BASE)
            .font(if current { font::MEDIUM } else { font::REGULAR })
            .color(if current { color::TEXT } else { color::TEXT_2 })
            .wrapping(text::Wrapping::None);
        let step: Element<'a, Message> = match crumb.on_press {
            Some(message) if !current => button(label)
                .padding([2.0, 4.0])
                .on_press(message)
                .style(|_theme, status| button_style::row(false, 4.0, status))
                .into(),
            _ => container(label).padding([2.0, 4.0]).into(),
        };
        trail = trail.push(step);
    }
    let bar = row![trail, space::horizontal()]
        .extend(actions)
        .spacing(6)
        .align_y(Alignment::Center)
        .height(Length::Fill);
    column![
        container(bar)
            .height(TOP_BAR_HEIGHT)
            .width(Length::Fill)
            .padding(Padding::from([0.0, 12.0])),
        divider(),
    ]
    .into()
}

/// A quiet line of text at the right of a bar or header ("12 games").
pub fn meta<'a, Message: 'a>(label: impl Into<String>) -> Element<'a, Message> {
    text(label.into())
        .size(TEXT_SMALL)
        .color(color::MUTED)
        .wrapping(text::Wrapping::None)
        .into()
}

/// An icon followed by a label, in the secondary color: a property inside
/// a row ("Direct", "Super Bomberman 3").
pub fn icon_label<'a, Message: 'a>(icon: Icon, label: impl Into<String>) -> Element<'a, Message> {
    row![
        icon.view(ICON_SMALL, color::MUTED),
        text(label.into())
            .size(TEXT_BASE)
            .color(color::TEXT_2)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

impl<Message> std::fmt::Debug for Row<'_, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Row")
            .field("selected", &self.selected)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}
