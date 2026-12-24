//! The pieces of a page: status pills, the count badge, the view switch and
//! other small visual marks.

use iced::widget::{container, row, space, text};
use iced::{Alignment, Border, Color, Element, Length};

use crate::icon::Icon;
use crate::style::container as shapes;
use crate::theme::metrics::{BORDER_WIDTH, Metrics, RADIUS_CARD, TEXT_CAPTION};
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

/// A count of new things: unread messages. Nothing for zero. White on
/// [`color::ACCENT_DEEP`], as white on [`color::ACCENT`] is too faint at this size.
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
        .style(|_theme| shapes::filled(color::ACCENT_DEEP, 9.0))
        .into(),
    )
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

/// One small mark per player a game takes.
pub fn player_marks<'a, Message: 'a>(count: u8) -> Element<'a, Message> {
    row((0..count).map(|_| {
        container(space())
            .width(4)
            .height(9)
            .style(|_theme| shapes::filled(color::white(0.24), 2.0))
            .into()
    }))
    .spacing(3)
    .into()
}
