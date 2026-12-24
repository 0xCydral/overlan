//! This device was removed from the network by its owner.

use iced::Element;
use overlan_ui::icon::Icon;
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::section::calm;

use super::Ctx;
use super::shell::{SOLO_WIDTH, solo};
use crate::i18n::Key;

pub(crate) fn view<'a, Message: Clone + 'a>(
    ctx: &Ctx<'_>,
    leaving: Option<f32>,
    on_leave: Message,
) -> Element<'a, Message> {
    let lang = ctx.lang;
    let m = &ctx.frame.m;
    let again = button(lang.t(Key::RemovedAction))
        .variant(Variant::Primary)
        .metrics(m)
        .loading_maybe(leaving)
        .on_press(on_leave);
    solo(
        ctx,
        SOLO_WIDTH,
        calm(
            m,
            Icon::User,
            lang.t(Key::RemovedTitle),
            lang.t(Key::RemovedBody),
            Some(again.into()),
        ),
    )
}
