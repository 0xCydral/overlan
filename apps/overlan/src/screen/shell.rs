//! The frame around a joined network: the two-row header (the network,
//! search and this device; then the tabs), the banners under it and the
//! centered page.

use iced::widget::{button, column, container, row, space, text};
use iced::{Alignment, Element, Length, Padding};
use overlan_ipc::{FailureCode, Snapshot, Status, UpdateInfo};
use overlan_ui::icon::Icon;
use overlan_ui::style::button as button_style;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::metrics::{CONTENT_WIDTH, GUTTER, RADIUS, SPACE_MD, TEXT_BASE, TEXT_SMALL};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::avatar::avatar;
use overlan_ui::widget::button::{Size, Variant, button as ui_button};
use overlan_ui::widget::keycap::kbd;
use overlan_ui::widget::kit::{Tab as TabItem, Tone, pill, tab_bar};
use overlan_ui::widget::menu::anchored;
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::section::divider;
use overlan_ui::widget::tooltip::{Position, explain_with, tip};

use super::Ctx;
use crate::action::{MenuTarget, Tab};
use crate::app::Message;
use crate::i18n::Key;

/// What the header shows besides the snapshot.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Header<'a> {
    pub(crate) tab: Tab,
    pub(crate) is_owner: bool,
    pub(crate) unread_chat: u32,
    /// The game Overlan Play is running and whether its room is open.
    pub(crate) running: Option<(&'a str, bool)>,
}

/// The text describing a status.
pub(crate) const fn status_key(status: Status) -> Key {
    match status {
        Status::Connected => Key::StatusOnline,
        Status::Connecting | Status::Joining => Key::StatusConnecting,
        Status::Disconnected | Status::NotJoined | Status::Removed => Key::StatusOffline,
    }
}

/// The tone of a status.
pub(crate) const fn status_tone(status: Status) -> Tone {
    match status {
        Status::Connected => Tone::Success,
        Status::Connecting | Status::Joining => Tone::Warn,
        Status::Disconnected | Status::NotJoined | Status::Removed => Tone::Neutral,
    }
}

/// The two letters standing for the network.
fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let letters: String = match words.as_slice() {
        [] => "O".to_owned(),
        [one] => one.chars().filter(|c| c.is_alphanumeric()).take(2).collect(),
        [first, second, ..] => first
            .chars()
            .find(|c| c.is_alphanumeric())
            .into_iter()
            .chain(second.chars().find(|c| c.is_alphanumeric()))
            .collect(),
    };
    letters.to_uppercase()
}

/// Content centered in the window, at most [`CONTENT_WIDTH`] wide.
pub(crate) fn centered<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(
        container(content)
            .max_width(CONTENT_WIDTH + GUTTER * 2.0)
            .padding([0.0, GUTTER])
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .center_x(Length::Fill)
    .into()
}

/// The id of the page's scroll area, to bring it back to the top when the
/// page changes.
pub(crate) const PAGE: &str = "page";

/// Generic over the screen's message, for pages built by screens.
pub(crate) fn centered_page<'a, M: 'a>(blocks: Vec<Element<'a, M>>) -> Element<'a, M> {
    scroll(
        container(
            container(column(blocks).spacing(16))
                .max_width(CONTENT_WIDTH + GUTTER * 2.0)
                .padding(Padding::from([20.0, GUTTER]).bottom(32.0))
                .width(Length::Fill),
        )
        .width(Length::Fill)
        .center_x(Length::Fill),
    )
    .id(PAGE)
    .height(Length::Fill)
    .into()
}

/// Content centered in the window that fills its height (the chat).
pub(crate) fn centered_fill<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    container(
        container(content)
            .max_width(CONTENT_WIDTH + GUTTER * 2.0)
            .padding(Padding::from([20.0, GUTTER]))
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center_x(Length::Fill)
    .into()
}

fn logo<'a>() -> Element<'a, Message> {
    overlan_ui::brand::logo(24.0).into()
}

fn slash<'a>() -> Element<'a, Message> {
    text("/").size(22).color(color::BORDER_STRONGER).into()
}

/// The network: initials, name and state. Pressing it opens its menu.
fn network<'a>(ctx: &Ctx<'_>, snapshot: &Snapshot) -> Element<'a, Message> {
    let lang = ctx.lang;
    let name = snapshot
        .network_name
        .clone()
        .unwrap_or_else(|| "Overlan".to_owned());
    let mark = container(
        text(initials(&name))
            .size(10.5)
            .font(font::BOLD)
            .color(color::TEXT),
    )
    .width(24)
    .height(24)
    .center(24)
    .style(|_theme| shapes::filled(color::ACTIVE, 12.0));
    let state = match (snapshot.status, snapshot.server_quality.rtt_ms) {
        (Status::Connected, Some(ms)) => format!("{} \u{b7} {ms} ms", lang.t(Key::StatusOnline)),
        (status, _) => lang.t(status_key(status)).to_owned(),
    };
    let content = row![
        mark,
        text(name)
            .size(TEXT_BASE)
            .font(font::SEMIBOLD)
            .color(color::TEXT)
            .wrapping(text::Wrapping::None),
        pill(status_tone(snapshot.status), state, true),
        Icon::ChevronDown.view(14.0, color::MUTED),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let open = anchored(
        button(content)
            .padding([6.0, 8.0])
            .on_press(Message::OpenMenu(iced::Rectangle::default(), MenuTarget::Network))
            .style(|_theme, status| button_style::row(false, RADIUS, status)),
        |at| Message::OpenMenu(at, MenuTarget::Network),
    );
    explain_with(
        open,
        Some(Icon::Globe),
        lang.t(Key::SidebarNetworkTitle),
        lang.t(Key::SidebarPingTip),
        Position::Bottom,
    )
}

/// The search box: opens the command menu. Narrow windows get an icon.
fn search<'a>(ctx: &Ctx<'_>) -> Element<'a, Message> {
    let wide = ctx.window.width >= 1080.0;
    let mut content = row![Icon::Search.view(15.0, color::MUTED)]
        .spacing(10)
        .align_y(Alignment::Center);
    if wide {
        content = content
            .push(
                text(ctx.lang.t(Key::SearchPlaceholder))
                    .size(TEXT_BASE)
                    .color(color::MUTED),
            )
            .push(space::horizontal())
            .push(kbd("Ctrl K"));
    }
    let field = button(content.height(Length::Fill))
        .height(36)
        .width(if wide {
            Length::Fixed(260.0)
        } else {
            Length::Fixed(36.0)
        })
        .padding(if wide { [0.0, 12.0] } else { [0.0, 10.0] })
        .on_press(Message::OpenPalette)
        .style(|_theme, status| {
            let mut style = button_style::row(false, RADIUS, status);
            style.border.color = color::BORDER_STRONG;
            style.border.width = 1.0;
            if style.background.is_none() {
                style.background = Some(color::SURFACE.into());
            }
            style
        });
    tip(field, ctx.lang.t(Key::SearchTip), Position::Bottom)
}

/// The game being played: a pill that closes it.
fn now_playing<'a>(ctx: &Ctx<'_>, title: &str) -> Element<'a, Message> {
    let lang = ctx.lang;
    let content = row![
        container(space())
            .width(7)
            .height(7)
            .style(|_theme| shapes::filled(color::SUCCESS, 3.5)),
        text(lang.tf(Key::PlayingNow, &[("game", title)]))
            .size(TEXT_SMALL)
            .font(font::MEDIUM)
            .color(color::TEXT)
            .wrapping(text::Wrapping::None),
        Icon::Close.view(13.0, color::TEXT_2),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    tip(
        button(content)
            .padding([7.0, 12.0])
            .on_press(Message::StopGame)
            .style(|_theme, status| {
                let mut style = button_style::row(false, 999.0, status);
                style.border.color = overlan_ui::theme::color::with_alpha(color::SUCCESS, 0.35);
                style.border.width = 1.0;
                if style.background.is_none() {
                    style.background =
                        Some(overlan_ui::theme::color::with_alpha(color::SUCCESS, 0.08).into());
                }
                style
            }),
        lang.t(Key::PlayClose),
        Position::Bottom,
    )
}

/// This device: its avatar opens the same menu as the network.
fn me(snapshot: &Snapshot) -> Element<'_, Message> {
    let Some(me) = &snapshot.me else {
        return space().into();
    };
    let online = snapshot.status == Status::Connected;
    tip(
        anchored(
            button(avatar(&me.name, 32.0, online))
                .padding(2)
                .on_press(Message::OpenMenu(iced::Rectangle::default(), MenuTarget::Network))
                .style(|_theme, status| button_style::row(false, 999.0, status)),
            |at| Message::OpenMenu(at, MenuTarget::Network),
        ),
        format!("{} \u{b7} {}", me.name, me.address),
        Position::Bottom,
    )
}

/// The header: the network, search and this device; then the tabs.
pub(crate) fn header<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot, bar: Header<'_>) -> Element<'a, Message> {
    let lang = ctx.lang;
    let mut top = row![logo(), slash(), network(ctx, snapshot), space::horizontal()]
        .spacing(10)
        .align_y(Alignment::Center)
        .height(48);
    if let Some((title, _)) = bar.running {
        top = top.push(now_playing(ctx, title));
    }
    top = top.push(search(ctx)).push(me(snapshot));

    let tab = |tab: Tab, key: Key, badge: u32| TabItem {
        label: lang.t(key).to_owned(),
        badge,
        selected: bar.tab == tab,
        on_press: Message::Navigate(tab),
    };
    let mut tabs = vec![
        tab(Tab::Members, Key::NavMembers, 0),
        tab(Tab::Library, Key::NavLibrary, 0),
        tab(Tab::Chat, Key::NavChat, bar.unread_chat),
    ];
    if bar.is_owner {
        tabs.push(tab(Tab::Manage, Key::NavManage, 0));
    }
    tabs.push(tab(Tab::Settings, Key::NavSettings, 0));

    column![centered(column![top, tab_bar(tabs)]), divider(),].into()
}

/// A slim banner across the top of the page.
fn banner(
    tone: iced::Color,
    icon: Icon,
    message: String,
    actions: Vec<Element<'_, Message>>,
) -> Element<'_, Message> {
    let line = row![
        icon.view(16.0, tone),
        text(message)
            .size(TEXT_BASE)
            .color(color::TEXT)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill),
    ]
    .extend(actions)
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    column![
        container(centered(line))
            .padding([10.0, 0.0])
            .width(Length::Fill)
            .style(move |_theme| shapes::filled(overlan_ui::theme::color::with_alpha(tone, 0.07), 0.0)),
        divider(),
    ]
    .into()
}

/// The banner under the header while hosting: who has taken a seat in the
/// room. The host uses the desktop app, so this is where they see their
/// guests (Overlan Play's own player list is not on screen).
pub(crate) fn hosting_players<'a>(
    ctx: &Ctx<'_>,
    players: &'a [overlan_lobby::Member],
) -> Element<'a, Message> {
    let lang = ctx.lang;
    let names: Vec<String> = players
        .iter()
        .map(|member| {
            let name = member.name.trim();
            let name = if name.is_empty() {
                lang.tf(Key::PlayerNumber, &[("n", &member.player.to_string())])
            } else {
                name.to_owned()
            };
            // A friend watching the host's screen: a helper on this PC plays.
            if member.screen {
                lang.tf(Key::PlayerOnScreen, &[("name", &name)])
            } else {
                name
            }
        })
        .collect();
    let list = names.join(", ");
    banner(
        color::SUCCESS,
        Icon::Users,
        lang.tf(Key::HostingPlayers, &[("players", &list)]),
        Vec::new(),
    )
}

/// The banner for the last problem the service reported.
pub(crate) fn problem<'a>(ctx: &Ctx<'_>, code: FailureCode) -> Element<'a, Message> {
    let lang = ctx.lang;
    banner(
        color::WARN,
        Icon::Alert,
        lang.failure(code).to_owned(),
        vec![
            ui_button(lang.t(Key::Dismiss))
                .size(Size::Small)
                .variant(Variant::Ghost)
                .on_press(Message::DismissProblem)
                .into(),
        ],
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
            text(lang.t(Key::UpdateStarting))
                .size(TEXT_SMALL)
                .color(color::TEXT_2)
                .into(),
        ]
    } else {
        vec![
            ui_button(lang.t(Key::UpdateLater))
                .size(Size::Small)
                .variant(Variant::Ghost)
                .on_press(Message::DismissUpdate)
                .into(),
            ui_button(lang.t(Key::UpdateNow))
                .size(Size::Small)
                .variant(Variant::Primary)
                .on_press(Message::InstallUpdate)
                .into(),
        ]
    };
    banner(color::ACCENT_TEXT, Icon::Download, title, actions)
}

/// The one-time notice that diagnostics go to the network's owner.
pub(crate) fn diagnostics_notice<'a>(ctx: &Ctx<'_>) -> Element<'a, Message> {
    let lang = ctx.lang;
    banner(
        color::ACCENT_TEXT,
        Icon::Stethoscope,
        lang.t(Key::DiagNotice).to_owned(),
        vec![
            ui_button(lang.t(Key::DiagNoticeOff))
                .size(Size::Small)
                .variant(Variant::Ghost)
                .on_press(Message::DiagnosticsNotice(true))
                .into(),
            ui_button(lang.t(Key::DiagNoticeOk))
                .size(Size::Small)
                .variant(Variant::Primary)
                .on_press(Message::DiagnosticsNotice(false))
                .into(),
        ],
    )
}

/// Stacks the header, the banners and the page.
pub(crate) fn frame<'a>(
    header: Element<'a, Message>,
    banners: Vec<Element<'a, Message>>,
    page: Element<'a, Message>,
) -> Element<'a, Message> {
    column![header]
        .extend(banners)
        .push(container(page).height(Length::Fill))
        .height(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_initials_take_two_letters() {
        assert_eq!(initials("LAN Amigos"), "LA");
        assert_eq!(initials("friday"), "FR");
        assert_eq!(initials("  "), "O");
        assert_eq!(initials("\u{e9}lite crew"), "\u{c9}C");
    }
}
