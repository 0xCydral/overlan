//! The strips along the top of the sheet: problems, updates and one-time
//! notices.

use iced::widget::{container, row};
use iced::{Alignment, Color, Element, Length, Padding};
use overlan_ipc::{FailureCode, UpdateInfo};
use overlan_ui::icon::Icon;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{SPACE_MD, SPACE_XS};
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::plane::{Material, plane};
use overlan_ui::widget::say;

use super::frame::wrapped;
use crate::app::Message;
use crate::i18n::Key;
use crate::screen::Ctx;

/// A tinted strip with an icon, a message and its actions.
fn banner<'a>(
    ctx: &Ctx<'_>,
    (tint, tone): (Color, Color),
    icon: Icon,
    message: String,
    actions: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let line = row![
        icon.glyph(16.0, tone),
        wrapped(say::plain(&ctx.frame.m, message).color(color::TEXT)),
        row(actions).spacing(SPACE_XS).align_y(Alignment::Center),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    plane(
        Material::Tinted(tint),
        container(line)
            .padding(Padding::new(7.0).left(14.0))
            .width(Length::Fill),
    )
    .into()
}

/// The colors of a strip that informs.
const NEWS: (Color, Color) = (color::ACCENT, color::ACCENT_TEXT);
/// The colors of a strip that asks for attention.
const ATTENTION: (Color, Color) = (color::WARN, color::WARN);

/// The banner for the last problem the service reported.
pub(crate) fn problem<'a>(ctx: &Ctx<'_>, code: FailureCode) -> Element<'a, Message> {
    let lang = ctx.lang;
    let dismiss = button(lang.t(Key::Dismiss))
        .variant(Variant::Ghost)
        .on_press(Message::DismissProblem);
    banner(
        ctx,
        ATTENTION,
        Icon::Alert,
        lang.failure(code).to_owned(),
        vec![dismiss.into()],
    )
}

/// The banner for a downloaded update. While it installs, the buttons give
/// way to a short status: the app is about to restart.
pub(crate) fn update_ready<'a>(ctx: &Ctx<'_>, update: &UpdateInfo, installing: bool) -> Element<'a, Message> {
    let lang = ctx.lang;
    let title = format!(
        "{} {}",
        lang.tf(Key::UpdateReadyTitle, &[("version", &update.version)]),
        lang.t(Key::UpdateReadyText)
    );
    let actions: Vec<Element<'a, Message>> = if installing {
        vec![
            container(say::small(&ctx.frame.m, lang.t(Key::UpdateStarting)))
                .padding([6.0, 10.0])
                .into(),
        ]
    } else {
        vec![
            button(lang.t(Key::UpdateLater))
                .variant(Variant::Ghost)
                .on_press(Message::DismissUpdate)
                .into(),
            button(lang.t(Key::UpdateNow))
                .variant(Variant::Primary)
                .on_press(Message::InstallUpdate)
                .into(),
        ]
    };
    banner(ctx, NEWS, Icon::Download, title, actions)
}

/// The one-time notice that diagnostics go to the network's owner.
pub(crate) fn diagnostics_notice<'a>(ctx: &Ctx<'_>) -> Element<'a, Message> {
    let lang = ctx.lang;
    banner(
        ctx,
        NEWS,
        Icon::Stethoscope,
        lang.t(Key::DiagNotice).to_owned(),
        vec![
            button(lang.t(Key::DiagNoticeOff))
                .variant(Variant::Ghost)
                .on_press(Message::DiagnosticsNotice(true))
                .into(),
            button(lang.t(Key::DiagNoticeOk))
                .on_press(Message::DiagnosticsNotice(false))
                .into(),
        ],
    )
}
