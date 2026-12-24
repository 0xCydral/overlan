//! One choice of several, with room to say what each one does.

use iced::widget::{button, column, container, row, space};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::style::container as shapes;
use crate::theme::color;
use crate::theme::metrics::{Metrics, RADIUS_CARD, SPACE_LG};
use crate::widget::plane::card;
use crate::widget::say;
use crate::widget::section::divider;

/// Diameter of the mark.
const MARK: f32 = 18.0;
/// Space between the mark and the text.
const GAP: f32 = 14.0;

/// One of the choices of [`radios`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice<Value> {
    /// Its name.
    pub label: String,
    /// What it does; empty when the name says it all.
    pub note: String,
    /// What choosing it selects.
    pub value: Value,
}

/// A card that lists `choices`, with the `current` one marked. Pressing one
/// emits `on_select` with its value.
pub fn radios<'a, Value, Message>(
    m: &Metrics,
    choices: impl IntoIterator<Item = Choice<Value>>,
    current: &Value,
    on_select: impl Fn(Value) -> Message,
) -> Element<'a, Message>
where
    Value: PartialEq,
    Message: Clone + 'a,
{
    let mut list = column![];
    for (index, choice) in choices.into_iter().enumerate() {
        if index > 0 {
            list = list.push(
                container(divider()).padding(Padding::ZERO.left(SPACE_LG + MARK + GAP).right(SPACE_LG)),
            );
        }
        let mut texts = column![say::strong(m, choice.label)].width(Length::Fill);
        if !choice.note.is_empty() {
            texts = texts.push(say::quiet(m, choice.note));
        }
        let mark = container(mark(choice.value == *current)).padding(Padding::ZERO.top(1.0));
        list = list.push(
            button(row![mark, texts].spacing(GAP).align_y(Alignment::Start))
                .width(Length::Fill)
                .padding([13.0, SPACE_LG])
                .on_press(on_select(choice.value))
                .style(|_theme, status| button::Style {
                    background: matches!(status, button::Status::Hovered | button::Status::Pressed)
                        .then(|| Background::Color(color::white(0.03))),
                    text_color: color::TEXT,
                    border: Border {
                        radius: RADIUS_CARD.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                }),
        );
    }
    card(list.width(Length::Fill)).into()
}

/// The round mark, filled in blue when `on`.
fn mark<'a, Message: 'a>(on: bool) -> Element<'a, Message> {
    let dot = on.then(|| {
        container(space())
            .width(6)
            .height(6)
            .style(|_theme| shapes::filled(color::ON_SOLID, 3.0))
    });
    container(row![].push(dot))
        .center(Length::Fixed(MARK))
        .style(move |_theme| {
            let (fill, ring, width) = if on {
                (color::ACCENT, color::ACCENT, 0.0)
            } else {
                (color::black(0.3), color::white(0.3), 1.5)
            };
            container::Style {
                background: Some(Background::Color(fill)),
                border: Border {
                    color: ring,
                    width,
                    radius: (MARK / 2.0).into(),
                },
                ..container::Style::default()
            }
        })
        .into()
}
