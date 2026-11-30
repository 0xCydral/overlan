//! The frame around a joined network: header, notice area and toolbar.

use iced::widget::{column, container, row, space};
use iced::{Alignment, Element, Length};
use overlan_ipc::{FailureCode, Snapshot, Status, UpdateInfo};
use overlan_ui::icon::Icon;
use overlan_ui::theme::font;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM};
use overlan_ui::widget::button::link;
use overlan_ui::widget::notice::{Kind, notice};
use overlan_ui::widget::section::divider;
use overlan_ui::widget::status::{Dot, status_dot};
use overlan_ui::widget::text::{secondary, strong};
use overlan_ui::widget::toolbar::toolbar_button;

use super::Ctx;
use super::home::status_key;
use crate::action::Tab;
use crate::i18n::Key;

/// Name of the network and the connection status.
pub(crate) fn header<'a, Message: 'a>(ctx: &Ctx<'_>, snapshot: &Snapshot) -> Element<'a, Message> {
    let lang = ctx.lang;
    let dot = match snapshot.status {
        Status::Connected => Dot::Good,
        Status::Connecting | Status::Joining => Dot::Connecting,
        Status::Disconnected | Status::NotJoined | Status::Removed => Dot::Offline,
    };
    let name = snapshot.network_name.as_deref().unwrap_or("Overlan");

    container(
        row![
            strong(name.to_owned()).size(15).font(font::SEMIBOLD),
            space::horizontal(),
            status_dot(dot),
            secondary(lang.t(status_key(snapshot.status))).size(overlan_ui::theme::metrics::TEXT_SMALL),
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center),
    )
    .padding([SPACE_MD, SPACE_LG])
    .width(Length::Fill)
    .into()
}

/// The non-blocking notice for the last problem the service reported.
pub(crate) fn problem<'a, Message: Clone + 'a>(
    ctx: &Ctx<'_>,
    code: FailureCode,
    on_dismiss: Message,
) -> Element<'a, Message> {
    let lang = ctx.lang;
    container(
        notice(Kind::Warn, lang.t(Key::ProblemTitle), lang.failure(code))
            .action(link(lang.t(Key::Dismiss), on_dismiss)),
    )
    .padding([0.0, SPACE_LG])
    .into()
}

/// The notice for a downloaded update. While it installs, the links give
/// way to a short status: the app is about to restart.
pub(crate) fn update_ready<'a, Message: Clone + 'a>(
    ctx: &Ctx<'_>,
    update: &UpdateInfo,
    installing: bool,
    on_install: Message,
    on_later: Message,
) -> Element<'a, Message> {
    let lang = ctx.lang;
    let title = lang.tf(Key::UpdateReadyTitle, &[("version", &update.version)]);
    let card = notice(Kind::Info, title, lang.t(Key::UpdateReadyText));
    let card = if installing {
        card.action(secondary(lang.t(Key::UpdateStarting)).size(overlan_ui::theme::metrics::TEXT_SMALL))
    } else {
        card.action(
            row![
                link(lang.t(Key::UpdateNow), on_install),
                link(lang.t(Key::UpdateLater), on_later)
            ]
            .spacing(SPACE_LG),
        )
    };
    container(card).padding([0.0, SPACE_LG]).into()
}

/// The bottom navigation. The owner gets the extra "Manage" destination.
pub(crate) fn toolbar<'a, Message: Clone + 'a>(
    ctx: &Ctx<'_>,
    active: Tab,
    is_owner: bool,
    unread_chat: u32,
    on_select: impl Fn(Tab) -> Message,
) -> Element<'a, Message> {
    let lang = ctx.lang;
    let button = |tab: Tab, icon: Icon, key: Key, badge: Option<u32>| -> Element<'a, Message> {
        toolbar_button(icon, lang.t(key), active == tab, badge, on_select(tab))
    };

    let mut items = row![
        button(Tab::Members, Icon::Users, Key::NavMembers, None),
        button(Tab::Play, Icon::Gamepad, Key::NavPlay, None),
        button(Tab::Chat, Icon::Chat, Key::NavChat, Some(unread_chat)),
    ]
    .spacing(4);
    if is_owner {
        items = items.push(button(Tab::Manage, Icon::Shield, Key::NavManage, None));
    }
    items = items.push(button(Tab::Settings, Icon::Gear, Key::NavSettings, None));

    column![divider(), container(items).padding([4, 8])].into()
}

/// Stacks the header, an optional notice, the page and the toolbar.
pub(crate) fn frame<'a, Message: 'a>(
    header: Element<'a, Message>,
    notice: Option<Element<'a, Message>>,
    page: Element<'a, Message>,
    toolbar: Element<'a, Message>,
) -> Element<'a, Message> {
    let mut top = column![header, divider()];
    if let Some(notice) = notice {
        top = top.push(container(notice).padding([SPACE_MD, 0.0]));
    }
    column![top, container(page).height(Length::Fill), toolbar].into()
}
