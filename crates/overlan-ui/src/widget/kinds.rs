//! A card that explains kinds of things: an icon, a name and what it means.

use iced::widget::{column, container, row};
use iced::{Alignment, Element, Length, Padding};

use crate::icon::Icon;
use crate::theme::metrics::{Metrics, SPACE_LG, SPACE_MD};
use crate::widget::plane::card;
use crate::widget::route::route_mark;
use crate::widget::say;
use crate::widget::section::divider;

/// Where the texts start: past the icon.
const TEXT_FROM: f32 = 62.0;

/// A card with one line per `(icon, name, meaning)`.
pub fn kinds<'a, Message: 'a>(
    m: &Metrics,
    list: impl IntoIterator<Item = (Icon, String, String)>,
) -> Element<'a, Message> {
    let mut lines = column![];
    for (index, (icon, name, meaning)) in list.into_iter().enumerate() {
        if index > 0 {
            lines = lines.push(container(divider()).padding(Padding::ZERO.left(TEXT_FROM).right(SPACE_LG)));
        }
        lines = lines.push(kind(m, icon, name, meaning));
    }
    card(lines.width(Length::Fill)).into()
}

/// One line of [`kinds`]; an empty `meaning` leaves the name alone.
pub fn kind<'a, Message: 'a>(
    m: &Metrics,
    icon: Icon,
    name: impl Into<String>,
    meaning: impl Into<String>,
) -> Element<'a, Message> {
    let meaning = meaning.into();
    let mut texts = column![say::strong(m, name.into())].width(Length::Fill);
    if !meaning.is_empty() {
        texts = texts.push(say::quiet(m, meaning));
    }
    container(
        row![route_mark(icon, false), texts]
            .spacing(14)
            .align_y(Alignment::Center),
    )
    .padding([SPACE_MD, SPACE_LG])
    .width(Length::Fill)
    .into()
}
