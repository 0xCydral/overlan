//! The strips along the top of the sheet: problems, updates and one-time
//! notices.

use iced::widget::text::Wrapping;
use iced::widget::{container, rich_text, row, span};
use iced::{Alignment, Color, Element, Length, Padding, Pixels};
use overlan_ipc::{FailureCode, UpdateInfo};
use overlan_ui::icon::Icon;
use overlan_ui::theme::metrics::{SPACE_MD, SPACE_SM, SPACE_XS};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::plane::{Material, plane};
use overlan_ui::widget::say;
use overlan_ui::widget::spinner::spinner;

use crate::app::Message;
use crate::i18n::Key;
use crate::screen::Ctx;

/// A tinted strip with an icon, a message (what comes first stands out) and
/// its actions.
fn banner<'a>(
    ctx: &Ctx<'_>,
    (tint, tone): (Color, Color),
    icon: Icon,
    (strong, message): (String, String),
    actions: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let words = rich_text![span::<(), _>(strong).font(font::SEMIBOLD), span::<(), _>(message)]
        .size(ctx.frame.m.body)
        .line_height(Pixels(20.0))
        .color(color::TEXT)
        .wrapping(Wrapping::WordOrGlyph)
        .width(Length::Fill);
    let line = row![
        icon.glyph(16.0, tone),
        words,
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
        .metrics(&ctx.frame.m)
        .variant(Variant::Ghost)
        .on_press(Message::DismissProblem);
    banner(
        ctx,
        ATTENTION,
        Icon::Alert,
        (String::new(), lang.failure(code).to_owned()),
        vec![dismiss.into()],
    )
}

/// The banner for a downloaded update. While it installs, the buttons give
/// way to a short status: the app is about to restart.
pub(crate) fn update_ready<'a>(ctx: &Ctx<'_>, update: &UpdateInfo, installing: bool) -> Element<'a, Message> {
    let lang = ctx.lang;
    let m = &ctx.frame.m;
    let words = (
        lang.tf(Key::UpdateReadyTitle, &[("version", &update.version)]),
        format!(" {}", lang.t(Key::UpdateReadyText)),
    );
    let actions: Vec<Element<'a, Message>> = if installing {
        vec![
            container(
                row![
                    spinner(14.0, color::TEXT_SOFT, ctx.seconds),
                    say::plain(m, lang.t(Key::UpdateStarting)),
                ]
                .spacing(SPACE_SM)
                .align_y(Alignment::Center),
            )
            .height(m.control)
            .align_y(Alignment::Center)
            .padding(Padding::ZERO.right(SPACE_SM))
            .into(),
        ]
    } else {
        vec![
            button(lang.t(Key::UpdateLater))
                .metrics(m)
                .variant(Variant::Ghost)
                .on_press(Message::DismissUpdate)
                .into(),
            button(lang.t(Key::UpdateNow))
                .metrics(m)
                .variant(Variant::Primary)
                .on_press(Message::InstallUpdate)
                .into(),
        ]
    };
    banner(ctx, NEWS, Icon::Download, words, actions)
}

/// The one-time notice that diagnostics go to the network's owner.
pub(crate) fn diagnostics_notice<'a>(ctx: &Ctx<'_>) -> Element<'a, Message> {
    let lang = ctx.lang;
    banner(
        ctx,
        NEWS,
        Icon::Stethoscope,
        (String::new(), lang.t(Key::DiagNotice).to_owned()),
        vec![
            button(lang.t(Key::DiagNoticeOff))
                .metrics(&ctx.frame.m)
                .variant(Variant::Ghost)
                .on_press(Message::DiagnosticsNotice(true))
                .into(),
            button(lang.t(Key::DiagNoticeOk))
                .metrics(&ctx.frame.m)
                .variant(Variant::Primary)
                .on_press(Message::DiagnosticsNotice(false))
                .into(),
        ],
    )
}
