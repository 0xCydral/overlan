//! This device was removed from the network by its owner.

use iced::Element;
use iced::widget::column;
use overlan_ui::icon::Icon;
use overlan_ui::widget::button::{Size, Variant, button};

use super::{Ctx, centered, empty_state};
use crate::i18n::Key;

pub(crate) fn view<'a, Message: Clone + 'a>(
    ctx: &Ctx<'_>,
    leaving: Option<f32>,
    on_leave: Message,
) -> Element<'a, Message> {
    let lang = ctx.lang;
    centered(column![empty_state(
        Icon::UserMinus,
        lang.t(Key::RemovedTitle),
        lang.t(Key::RemovedBody),
        Some(
            button(lang.t(Key::RemovedAction))
                .variant(Variant::Primary)
                .size(Size::Large)
                .loading_maybe(leaving)
                .on_press(on_leave)
                .into()
        ),
    )])
}
