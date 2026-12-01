//! The pieces of a page: tabs, status pills, stat strips, tables, the back
//! button, the view switch and other small visual marks.

use iced::widget::{button, column, container, row, space, text};
use iced::{Alignment, Border, Color, Element, Length, Padding};

use crate::icon::Icon;
use crate::style::button as button_style;
use crate::style::container as shapes;
use crate::theme::metrics::{
    BORDER_WIDTH, RADIUS, TABS_HEIGHT, TEXT_BASE, TEXT_CAPTION, TEXT_LARGE, TEXT_SMALL, TEXT_TITLE,
};
use crate::theme::{color, font};
use crate::widget::tooltip::{Position, tip};

/// The meaning of a pill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// No particular meaning.
    Neutral,
    /// Good: online, ready, up to date.
    Success,
    /// Needs attention.
    Warn,
    /// Failed or dangerous.
    Danger,
    /// Highlighted: recommended, new.
    Accent,
}

impl Tone {
    /// The color of the tone.
    #[must_use]
    pub const fn color(self) -> Color {
        match self {
            Self::Neutral => color::TEXT_2,
            Self::Success => color::SUCCESS,
            Self::Warn => color::WARN,
            Self::Danger => color::DANGER_TEXT,
            Self::Accent => color::ACCENT,
        }
    }

    const fn dot(self) -> Color {
        match self {
            Self::Neutral => color::MUTED,
            other => other.color(),
        }
    }
}

/// A small rounded label in the color of `tone`, with a dot before it when
/// `dot` is set: "● Online", "Ready".
pub fn pill<'a, Message: 'a>(tone: Tone, label: impl Into<String>, dot: bool) -> Element<'a, Message> {
    let hue = tone.color();
    let mut line = row![].spacing(6).align_y(Alignment::Center);
    if dot {
        let mark = tone.dot();
        line = line.push(
            container(space())
                .width(7)
                .height(7)
                .style(move |_theme| shapes::filled(mark, 3.5)),
        );
    }
    line = line.push(
        text(label.into())
            .size(TEXT_CAPTION)
            .font(font::MEDIUM)
            .color(hue)
            .wrapping(text::Wrapping::None),
    );
    container(line)
        .padding([3.0, 9.0])
        .style(move |_theme| {
            let (fill, edge) = if tone == Tone::Neutral {
                (color::SURFACE, color::BORDER_STRONG)
            } else {
                (color::with_alpha(hue, 0.08), color::with_alpha(hue, 0.28))
            };
            iced::widget::container::Style {
                background: Some(fill.into()),
                border: Border {
                    color: edge,
                    width: BORDER_WIDTH,
                    radius: 999.0.into(),
                },
                ..iced::widget::container::Style::default()
            }
        })
        .into()
}

/// One tab of a [`tab_bar`].
#[derive(Debug, Clone)]
pub struct Tab<Message> {
    /// The label.
    pub label: String,
    /// A count of new things shown next to the label.
    pub badge: u32,
    /// The tab is the current one.
    pub selected: bool,
    /// What pressing it does.
    pub on_press: Message,
}

/// A row of tabs; the current one is bright and underlined.
pub fn tab_bar<'a, Message: Clone + 'a>(tabs: Vec<Tab<Message>>) -> Element<'a, Message> {
    let mut bar = row![].spacing(4).height(TABS_HEIGHT);
    for tab in tabs {
        let selected = tab.selected;
        let mut label = row![
            text(tab.label)
                .size(TEXT_BASE)
                .font(font::MEDIUM)
                .color(if selected { color::TEXT } else { color::TEXT_2 })
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if tab.badge > 0 {
            label = label.push(
                container(
                    text(if tab.badge > 99 {
                        "99+".to_owned()
                    } else {
                        tab.badge.to_string()
                    })
                    .size(11.0)
                    .font(font::SEMIBOLD)
                    .color(color::ON_SOLID),
                )
                .padding([1.0, 6.0])
                .style(|_theme| shapes::filled(color::PRIMARY, 999.0)),
            );
        }
        let line = color::PRIMARY;
        let underline = container(space())
            .width(Length::Fill)
            .height(2)
            .style(move |_theme| shapes::filled(if selected { line } else { Color::TRANSPARENT }, 1.0));
        bar = bar.push(
            column![
                container(
                    button(label)
                        .padding([6.0, 10.0])
                        .on_press(tab.on_press)
                        .style(|_theme, status| button_style::row(false, RADIUS, status))
                )
                .height(Length::Fill)
                .align_y(Alignment::Center),
                underline,
            ]
            .width(Length::Shrink),
        );
    }
    bar.into()
}

/// A labelled value of a [`stat_strip`].
pub struct Stat<'a, Message> {
    /// The label above the value.
    pub label: Element<'a, Message>,
    /// The value.
    pub value: Element<'a, Message>,
}

impl<Message> std::fmt::Debug for Stat<'_, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stat").finish_non_exhaustive()
    }
}

/// A muted label for a [`Stat`].
pub fn stat_label<'a, Message: 'a>(label: impl Into<String>) -> Element<'a, Message> {
    text(label.into())
        .size(TEXT_SMALL)
        .font(font::MEDIUM)
        .color(color::TEXT_2)
        .into()
}

/// A large value for a [`Stat`], in `tone`.
pub fn stat_value<'a, Message: 'a>(value: impl Into<String>, tone: Color) -> Element<'a, Message> {
    text(value.into())
        .size(TEXT_LARGE + 1.0)
        .font(font::SEMIBOLD)
        .color(tone)
        .wrapping(text::Wrapping::None)
        .into()
}

/// Height of a [`stat_strip`]: cells and their dividers share it, so the
/// dividers run from edge to edge.
const STRIP_HEIGHT: f32 = 56.0;

/// A bordered strip of values side by side, split by thin lines.
pub fn stat_strip<'a, Message: 'a>(stats: Vec<Stat<'a, Message>>) -> Element<'a, Message> {
    let count = stats.len();
    let mut strip = row![].height(Length::Shrink);
    for (index, stat) in stats.into_iter().enumerate() {
        strip = strip.push(
            container(column![stat.label, stat.value].spacing(4))
                .padding([0.0, 14.0])
                .height(STRIP_HEIGHT)
                .align_y(Alignment::Center)
                .width(Length::Fill),
        );
        if index + 1 < count {
            strip = strip.push(
                container(space())
                    .width(1)
                    .height(STRIP_HEIGHT)
                    .style(|_theme| shapes::filled(color::BORDER, 0.0)),
            );
        }
    }
    bordered(strip.width(Length::Fill)).into()
}

/// A bordered block on the page (tables, panels, strips).
pub fn bordered<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
) -> iced::widget::Container<'a, Message> {
    container(content)
        .width(Length::Fill)
        .clip(true)
        .style(|_theme| iced::widget::container::Style {
            background: Some(color::SURFACE.into()),
            border: Border {
                color: color::BORDER,
                width: BORDER_WIDTH,
                radius: 12.0.into(),
            },
            ..iced::widget::container::Style::default()
        })
}

/// The header row of a table: muted column names on a band.
pub fn table_header<'a, Message: 'a>(cells: Element<'a, Message>) -> Element<'a, Message> {
    container(cells)
        .height(32)
        .width(Length::Fill)
        .padding([0.0, 12.0])
        .align_y(Alignment::Center)
        .style(|_theme| shapes::filled(color::BAND, RADIUS))
        .into()
}

/// The frame of a table or list: a bordered block with a little room
/// inside, so rows highlight as rounded blocks clear of the border.
pub fn table_frame<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    bordered(container(content).padding(4).width(Length::Fill)).into()
}

/// A column name for [`table_header`].
pub fn column_name<'a, Message: 'a>(name: impl Into<String>) -> Element<'a, Message> {
    text(name.into())
        .size(TEXT_CAPTION)
        .font(font::MEDIUM)
        .color(color::TEXT_2)
        .wrapping(text::Wrapping::None)
        .into()
}

/// A plain link-like button that goes back: "← Library".
pub fn back_button<'a, Message: Clone + 'a>(
    label: impl Into<String>,
    on_press: Message,
) -> Element<'a, Message> {
    let arrow: Element<'a, Message> = Icon::Back.view(16.0, color::TEXT_2).into();
    button(
        row![
            arrow,
            text(label.into())
                .size(TEXT_BASE)
                .font(font::MEDIUM)
                .color(color::TEXT_2),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([6.0, 10.0]).left(6.0))
    .on_press(on_press)
    .style(|_theme, status| button_style::row(false, RADIUS, status))
    .into()
}

/// One choice of a [`view_switch`].
#[derive(Debug, Clone)]
pub struct Choice<Message> {
    /// The icon shown.
    pub icon: Icon,
    /// What it is, in its tooltip.
    pub label: String,
    /// It is the current choice.
    pub selected: bool,
    /// What pressing it does.
    pub on_press: Message,
}

/// Icon buttons joined in one bordered group; the current one is filled.
pub fn view_switch<'a, Message: Clone + 'a>(choices: Vec<Choice<Message>>) -> Element<'a, Message> {
    let mut group = row![].spacing(2);
    for choice in choices {
        let selected = choice.selected;
        let glyph: Element<'a, Message> = choice
            .icon
            .view(16.0, if selected { color::TEXT } else { color::MUTED })
            .into();
        let item = button(
            container(glyph)
                .width(Length::Fill)
                .height(Length::Fill)
                .center(Length::Fill),
        )
        .width(36)
        .height(30)
        .padding(0)
        .on_press(choice.on_press)
        .style(move |_theme, status| button_style::row(selected, 6.0, status));
        group = group.push(tip(item, choice.label, Position::Bottom));
    }
    container(group)
        .padding(2)
        .style(|_theme| iced::widget::container::Style {
            background: Some(color::SURFACE.into()),
            border: Border {
                color: color::BORDER_STRONG,
                width: BORDER_WIDTH,
                radius: RADIUS.into(),
            },
            ..iced::widget::container::Style::default()
        })
        .into()
}

/// Up to `max` dots, the first `count` lit: how many players a game takes.
pub fn player_dots<'a, Message: 'a>(count: u8, max: u8) -> Element<'a, Message> {
    let mut dots = row![].spacing(4).align_y(Alignment::Center);
    for index in 0..max {
        let lit = index < count;
        dots = dots.push(
            container(space())
                .width(8)
                .height(8)
                .style(move |_theme| shapes::filled(if lit { color::TEXT_2 } else { color::ACTIVE }, 4.0)),
        );
    }
    dots.into()
}

/// The title and description at the top of a page, with its actions on
/// the right.
pub fn page_header<'a, Message: 'a>(
    title: impl Into<String>,
    description: impl Into<String>,
    actions: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let description = description.into();
    let mut texts = column![
        text(title.into())
            .size(TEXT_TITLE)
            .font(font::BOLD)
            .color(color::TEXT)
    ]
    .spacing(6)
    .width(Length::Fill);
    if !description.is_empty() {
        texts = texts.push(text(description).size(TEXT_BASE).color(color::TEXT_2));
    }
    row![texts]
        .push(row(actions).spacing(8).align_y(Alignment::Center))
        .spacing(16)
        .align_y(Alignment::Center)
        .into()
}

/// A section title inside a page.
pub fn section_title<'a, Message: 'a>(title: impl Into<String>) -> Element<'a, Message> {
    text(title.into())
        .size(TEXT_LARGE)
        .font(font::SEMIBOLD)
        .color(color::TEXT)
        .into()
}

/// An icon in a bordered square, for rows that describe a choice.
pub fn icon_box<'a, Message: 'a>(icon: Icon, size: f32) -> Element<'a, Message> {
    let glyph: Element<'a, Message> = icon.view(size * 0.42, color::TEXT).into();
    container(glyph)
        .width(size)
        .height(size)
        .center(size)
        .style(|_theme| iced::widget::container::Style {
            background: Some(color::RAISED.into()),
            border: Border {
                color: color::BORDER_STRONG,
                width: BORDER_WIDTH,
                radius: 10.0.into(),
            },
            ..iced::widget::container::Style::default()
        })
        .into()
}
