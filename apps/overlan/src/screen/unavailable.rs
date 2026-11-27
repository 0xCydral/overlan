//! Shown while the background service cannot be reached.

use iced::widget::{column, row};
use iced::{Alignment, Element, Length};
use overlan_ui::icon::Icon;
use overlan_ui::theme::{color, font};
use overlan_ui::widget::spinner::spinner;
use overlan_ui::widget::text::{body, muted, secondary};

use super::{Ctx, centered};
use crate::i18n::Key;
use crate::ipc::LinkIssue;

/// Explains why the service is unavailable and shows that Overlan keeps
/// trying.
pub(crate) fn view<'a, Message: 'a>(ctx: &Ctx<'_>, issue: LinkIssue) -> Element<'a, Message> {
    let lang = ctx.lang;
    let (title, text) = match issue {
        LinkIssue::Incompatible => (Key::IncompatibleTitle, Key::IncompatibleBody),
        LinkIssue::Failed => (Key::LinkFailedTitle, Key::LinkFailedBody),
        LinkIssue::NotRunning => (Key::UnavailableTitle, Key::UnavailableBody),
    };

    centered(
        column![
            Icon::Server.view(28.0, color::MUTED),
            body(lang.t(title))
                .size(16)
                .font(font::SEMIBOLD)
                .width(Length::Fill)
                .align_x(iced::alignment::Horizontal::Center),
            secondary(lang.t(text))
                .width(Length::Fill)
                .align_x(iced::alignment::Horizontal::Center),
            row![
                spinner(14.0, color::MUTED, ctx.seconds),
                muted(lang.t(Key::Reconnecting)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(14)
        .align_x(Alignment::Center),
    )
}
