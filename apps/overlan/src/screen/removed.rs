//! Shown when the owner removed this device from the network.

use iced::Element;
use iced::widget::column;
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::notice::{Kind, notice};

use super::{Ctx, centered};
use crate::i18n::Key;

/// Explains the removal and offers to start over with another network.
/// `on_leave` forgets the removed membership so the user can join again.
pub(crate) fn view<'a, Message: Clone + 'a>(
    ctx: &Ctx<'_>,
    leaving: Option<f32>,
    on_leave: Message,
) -> Element<'a, Message> {
    let lang = ctx.lang;
    centered(
        column![
            notice(Kind::Warn, lang.t(Key::RemovedTitle), lang.t(Key::RemovedBody)),
            button(lang.t(Key::RemovedAction))
                .variant(Variant::Primary)
                .loading_maybe(leaving)
                .on_press(on_leave)
                .size(overlan_ui::widget::button::Size::Block),
        ]
        .spacing(16),
    )
}
