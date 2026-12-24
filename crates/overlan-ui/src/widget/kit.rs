//! The pieces of a page: tabs, status pills, stat strips, tables, the back
//! button, the view switch and other small visual marks.

use iced::widget::{button, column, container, row, space, text};
use iced::{Alignment, Border, Color, Element, Length, Padding};

use crate::icon::Icon;
use crate::style::button as button_style;
use crate::style::container as shapes;
use crate::theme::metrics::{
    BORDER_WIDTH, Metrics, RADIUS, RADIUS_CARD, TABS_HEIGHT, TEXT_BASE, TEXT_CAPTION, TEXT_LARGE, TEXT_SMALL,
    TEXT_TITLE,
};
use crate::theme::{color, font};
use crate::widget::segmented::{segment, segment_group};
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
            Self::Neutral => color::TEXT_SOFT,
            Self::Success => color::SUCCESS,
            Self::Warn => color::WARN,
            Self::Danger => color::DANGER_TEXT,
            Self::Accent => color::ACCENT_TEXT,
        }
    }

    const fn dot(self) -> Color {
        match self {
            Self::Neutral => color::MUTED,
            Self::Accent => color::ACCENT,
            other => other.color(),
        }
    }
}

/// A small rounded label in the color of `tone`, with a dot before it when
/// `dot` is set: "● Open", "Standby".
pub fn pill<'a, Message: 'a>(tone: Tone, label: impl Into<String>, dot: bool) -> Element<'a, Message> {
    chip(&Metrics::REGULAR, tone, label, dot)
}

/// A [`pill`] that follows the window's [`Metrics`].
pub fn chip<'a, Message: 'a>(
    m: &Metrics,
    tone: Tone,
    label: impl Into<String>,
    dot: bool,
) -> Element<'a, Message> {
    chip_frame(
        row![]
            .push(dot.then(|| dot_of(tone.dot())))
            .push(
                text(label.into())
                    .size(m.small)
                    .line_height(1.0)
                    .font(font::SEMIBOLD)
                    .color(tone.color())
                    .wrapping(text::Wrapping::None),
            )
            .spacing(6)
            .align_y(Alignment::Center),
        9.0,
    )
}

/// The dot of a [`pill`] alone, where there is no room for its label. Name
/// it with a tooltip.
pub fn chip_dot<'a, Message: 'a>(tone: Tone) -> Element<'a, Message> {
    chip_frame(row![dot_of(tone.dot())], 8.0)
}

fn chip_frame<'a, Message: 'a>(
    content: iced::widget::Row<'a, Message>,
    padding: f32,
) -> Element<'a, Message> {
    container(content)
        .height(22)
        .align_y(Alignment::Center)
        .padding([0.0, padding])
        .style(|_theme| shapes::raised(11.0))
        .into()
}

/// A 6px dot of `tone`: the state of something next to its name.
pub fn dot_of<'a, Message: 'a>(tone: Color) -> Element<'a, Message> {
    container(space())
        .width(6)
        .height(6)
        .style(move |_theme| shapes::filled(tone, 3.0))
        .into()
}

/// A 6px hollow dot of `tone`: next to the name of something switched off.
pub fn hollow_dot<'a, Message: 'a>(tone: Color) -> Element<'a, Message> {
    container(space())
        .width(6)
        .height(6)
        .style(move |_theme| shapes::ring(tone, 1.5, 3.0))
        .into()
}

/// A count of new things: unread messages. Nothing for zero.
pub fn count_badge<'a, Message: 'a>(count: u32) -> Option<Element<'a, Message>> {
    let label = match count {
        0 => return None,
        1..=99 => count.to_string(),
        _ => "99+".to_owned(),
    };
    Some(
        container(
            text(label)
                .size(TEXT_CAPTION)
                .line_height(1.0)
                .font(font::BOLD)
                .color(color::ON_SOLID),
        )
        .height(18)
        .padding([0.0, 6.0])
        .align_y(Alignment::Center)
        .style(|_theme| shapes::filled(color::ACCENT, 9.0))
        .into(),
    )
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
        label = label.push(count_badge(tab.badge));
        let line = color::ACCENT;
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
            background: Some(color::white(0.036).into()),
            border: Border {
                color: color::white(0.08),
                width: BORDER_WIDTH,
                radius: RADIUS_CARD.into(),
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
        .style(|_theme| shapes::filled(color::white(0.03), RADIUS))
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

/// Icon buttons in one hollow; the current one stands out of it.
pub fn view_switch<'a, Message: Clone + 'a>(choices: Vec<Choice<Message>>) -> Element<'a, Message> {
    segment_group(choices.into_iter().map(|choice| {
        let tone = if choice.selected {
            color::TEXT
        } else {
            color::MUTED
        };
        let glyph: Element<'a, Message> = choice.icon.view(16.0, tone).into();
        tip(
            segment(glyph, choice.selected, 8.0, choice.on_press),
            choice.label,
            Position::Bottom,
        )
    }))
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
        .style(|_theme| shapes::raised(10.0))
        .into()
}
