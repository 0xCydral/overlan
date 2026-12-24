//! Shown while the background service cannot be reached.

use iced::widget::{column, row};
use iced::{Alignment, Element};
use overlan_ui::icon::Icon;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::SPACE_SM;
use overlan_ui::widget::say;
use overlan_ui::widget::section::calm;
use overlan_ui::widget::spinner::spinner;

use super::Ctx;
use super::shell::{SOLO_WIDTH, solo};
use crate::i18n::Key;
use crate::ipc::LinkIssue;

/// Explains why the service is unavailable and shows that Overlan keeps
/// trying.
pub(crate) fn view<'a, Message: 'a>(ctx: &Ctx<'_>, issue: LinkIssue) -> Element<'a, Message> {
    let lang = ctx.lang;
    let m = &ctx.frame.m;
    let (title, text) = match issue {
        LinkIssue::Incompatible => (Key::IncompatibleTitle, Key::IncompatibleBody),
        LinkIssue::Failed => (Key::LinkFailedTitle, Key::LinkFailedBody),
        LinkIssue::NotRunning => (Key::UnavailableTitle, Key::UnavailableBody),
    };
    let trying = row![
        spinner(14.0, color::TEXT_2, ctx.seconds),
        say::quiet(m, lang.t(Key::Reconnecting)),
    ]
    .spacing(SPACE_SM + 2.0)
    .align_y(Alignment::Center);
    solo(
        ctx,
        SOLO_WIDTH,
        column![calm(m, Icon::Server, lang.t(title), lang.t(text), None), trying].align_x(Alignment::Center),
    )
}
