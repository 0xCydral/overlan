//! The frame around a joined network: the sidebar, the inset main panel and
//! the banners at its top.
//!
//! The sidebar holds what is always useful: the network and its state, the
//! search, the sections, the game being played, who is online and, at the
//! bottom, this device with its connect button and the settings.

use iced::widget::{button, column, container, row, scrollable, space, text};
use iced::{Alignment, Element, Length, Padding};
use overlan_ipc::{FailureCode, Member, Snapshot, Status, UpdateInfo};
use overlan_ui::icon::Icon;
use overlan_ui::style::button as button_style;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::metrics::{
    ITEM_HEIGHT, RADIUS, SIDEBAR_WIDTH, SPACE_MD, SPACE_SM, TEXT_BASE, TEXT_CAPTION, TEXT_SMALL,
};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::avatar::{avatar, kbd};
use overlan_ui::widget::button::{Size, Variant, button as ui_button, icon_button};
use overlan_ui::widget::list::{Trailing, nav_item};
use overlan_ui::widget::menu::right_click;
use overlan_ui::widget::spinner::spinner;
use overlan_ui::widget::tooltip::{Position, explain, tip};

use super::Ctx;
use crate::action::{MenuTarget, Tab};
use crate::app::Message;
use crate::i18n::Key;
use crate::roster;

/// How many online friends the sidebar lists before "and N more".
const FRIENDS_SHOWN: usize = 8;

/// What the sidebar shows besides the snapshot.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sidebar<'a> {
    pub(crate) tab: Tab,
    pub(crate) is_owner: bool,
    pub(crate) unread_chat: u32,
    pub(crate) games: usize,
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

/// The color of a status.
pub(crate) const fn status_color(status: Status) -> iced::Color {
    match status {
        Status::Connected => color::SUCCESS,
        Status::Connecting | Status::Joining => color::WARN,
        Status::Disconnected | Status::NotJoined | Status::Removed => color::MUTED,
    }
}

/// The color of a ping: green when good, amber, then red.
fn ping_tone(ms: u32) -> iced::Color {
    overlan_ui::widget::status::Quality::from_ping_ms(ms).color()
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

fn dot<'a>(tone: iced::Color) -> Element<'a, Message> {
    container(space())
        .width(6)
        .height(6)
        .style(move |_theme| shapes::filled(tone, 3.0))
        .into()
}

/// The network: its initials, name and state. Pressing it opens the
/// network's menu (connect, copy the address, repair).
fn network<'a>(ctx: &Ctx<'_>, snapshot: &Snapshot) -> Element<'a, Message> {
    let lang = ctx.lang;
    let name = snapshot
        .network_name
        .clone()
        .unwrap_or_else(|| "Overlan".to_owned());
    let mark = container(
        text(initials(&name))
            .size(TEXT_CAPTION)
            .font(font::SEMIBOLD)
            .color(color::TEXT),
    )
    .width(20)
    .height(20)
    .center(20)
    .style(|_theme| shapes::filled(color::ACTIVE, 5.0));
    let state: Element<'a, Message> = match (snapshot.status, snapshot.server_quality.rtt_ms) {
        (Status::Connecting | Status::Joining, _) => spinner(11.0, color::MUTED, ctx.seconds).into(),
        (Status::Connected, Some(ms)) => row![
            dot(color::SUCCESS),
            text(format!("{ms} ms")).size(TEXT_SMALL).color(ping_tone(ms))
        ]
        .spacing(5)
        .align_y(Alignment::Center)
        .into(),
        (status, _) => dot(status_color(status)),
    };
    let state = explain(
        state,
        lang.t(status_key(snapshot.status)),
        lang.t(Key::SidebarPingTip),
        Position::Bottom,
    );
    let header = row![
        mark,
        text(name)
            .size(TEXT_BASE)
            .font(font::MEDIUM)
            .color(color::TEXT)
            .wrapping(text::Wrapping::None),
        space::horizontal(),
        state,
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    let open = button(header.height(Length::Fill))
        .height(30)
        .width(Length::Fill)
        .padding([0.0, 6.0])
        .on_press(Message::OpenMenu(
            iced::Point::new(10.0, 44.0),
            MenuTarget::Network,
        ))
        .style(|_theme, status| button_style::row(false, RADIUS, status));
    tip(open, lang.t(Key::SidebarNetworkTip), Position::Bottom)
}

/// The search button: opens the command menu.
fn search<'a>(ctx: &Ctx<'_>) -> Element<'a, Message> {
    let content = row![
        Icon::Search.view(13.0, color::MUTED),
        text(ctx.lang.t(Key::SearchPlaceholder))
            .size(TEXT_BASE)
            .color(color::MUTED),
        space::horizontal(),
        kbd("Ctrl K"),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    button(content.height(Length::Fill))
        .height(ITEM_HEIGHT)
        .width(Length::Fill)
        .padding([0.0, SPACE_SM])
        .on_press(Message::OpenPalette)
        .style(|_theme, status| {
            let mut style = button_style::row(false, RADIUS, status);
            style.border.color = color::BORDER;
            style.border.width = 1.0;
            if style.background.is_none() {
                style.background = Some(color::PANEL.into());
            }
            style
        })
        .into()
}

/// A muted heading in the sidebar.
fn heading<'a>(label: String, count: Option<usize>) -> Element<'a, Message> {
    let mut line = row![
        text(label)
            .size(TEXT_SMALL)
            .font(font::MEDIUM)
            .color(color::MUTED)
    ]
    .spacing(6);
    if let Some(count) = count {
        line = line.push(text(count.to_string()).size(TEXT_SMALL).color(color::MUTED));
    }
    container(line)
        .padding(Padding::from([0.0, SPACE_SM]).top(18.0).bottom(4.0))
        .into()
}

/// The game being played, with a button that closes it.
fn now_playing<'a>(ctx: &Ctx<'_>, title: &str, hosting: bool) -> Element<'a, Message> {
    let lang = ctx.lang;
    let note = if hosting {
        Key::PlayRunningHost
    } else {
        Key::PlayRunningSolo
    };
    let close = tip(
        icon_button(Icon::Close)
            .size(Size::Small)
            .on_press(Message::StopGame),
        lang.t(Key::PlayClose),
        Position::Right,
    );
    column![
        heading(lang.t(Key::SidebarNowPlaying).to_owned(), None),
        container(
            row![
                Icon::Gamepad.view(14.0, color::SUCCESS),
                column![
                    text(title.to_owned())
                        .size(TEXT_BASE)
                        .font(font::MEDIUM)
                        .color(color::TEXT)
                        .wrapping(text::Wrapping::None),
                    text(lang.t(note))
                        .size(TEXT_CAPTION)
                        .color(color::MUTED)
                        .wrapping(text::Wrapping::WordOrGlyph),
                ]
                .spacing(1)
                .width(Length::Fill),
                close,
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
        )
        .padding([6.0, SPACE_SM])
        .width(Length::Fill)
        .clip(true)
        .style(shapes::panel),
    ]
    .into()
}

/// One online friend: avatar, name and what they play. Pressing it opens
/// their details in Members; a right click opens their menu.
fn friend(member: &Member) -> Element<'_, Message> {
    let playing = member.hosting.as_ref().map(|h| h.game.clone());
    let mut texts = column![
        text(member.name.as_str())
            .size(TEXT_BASE)
            .color(color::TEXT_2)
            .wrapping(text::Wrapping::None)
    ];
    if let Some(game) = playing {
        texts = texts.push(
            row![
                Icon::Gamepad.view(11.0, color::MUTED),
                text(game)
                    .size(TEXT_CAPTION)
                    .color(color::MUTED)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        );
    }
    let node = member.node_id;
    let item = button(
        row![
            avatar(&member.name, 18.0, Some(true), color::BG),
            texts.width(Length::Fill)
        ]
        .spacing(9)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([4.0, SPACE_SM])
    .on_press(Message::ShowMember(node))
    .style(|_theme, status| button_style::row(false, RADIUS, status));
    right_click(item, move |at| Message::OpenMenu(at, MenuTarget::Member(node))).into()
}

/// This device: name, address, the connect button and the settings.
fn me<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot, settings_open: bool) -> Element<'a, Message> {
    let lang = ctx.lang;
    let Some(me) = &snapshot.me else {
        return space().into();
    };
    let online = snapshot.status == Status::Connected;
    let (power_label, power_tone) = match snapshot.status {
        Status::Connected => (Key::PowerDisconnect, color::SUCCESS),
        Status::Connecting => (Key::PowerCancel, color::WARN),
        _ => (Key::PowerConnect, color::MUTED),
    };
    let power = tip(
        button(Icon::Power.view(14.0, power_tone))
            .width(26)
            .height(26)
            .padding(6)
            .on_press(Message::TogglePower)
            .style(|_theme, status| button_style::row(false, RADIUS, status)),
        lang.t(power_label),
        Position::Top,
    );
    let address = me.address.to_string();
    let identity = button(
        row![
            avatar(&me.name, 24.0, Some(online), color::BG),
            column![
                text(me.name.as_str())
                    .size(TEXT_BASE)
                    .font(font::MEDIUM)
                    .color(color::TEXT)
                    .wrapping(text::Wrapping::None),
                text(address.clone())
                    .size(TEXT_CAPTION)
                    .font(font::MONO)
                    .color(color::MUTED),
            ]
            .width(Length::Fill),
        ]
        .spacing(9)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([4.0, 6.0])
    .on_press(Message::CopyText(address))
    .style(|_theme, status| button_style::row(false, RADIUS, status));
    let gear = tip(
        button(Icon::Gear.view(14.0, if settings_open { color::TEXT } else { color::TEXT_2 }))
            .width(26)
            .height(26)
            .padding(6)
            .on_press(Message::Navigate(Tab::Settings))
            .style(move |_theme, status| button_style::row(settings_open, RADIUS, status)),
        lang.t(Key::NavSettings),
        Position::Top,
    );
    column![
        container(space())
            .width(Length::Fill)
            .height(1)
            .style(|_theme| shapes::filled(color::BORDER, 0.0)),
        container(
            row![
                tip(identity, lang.t(Key::CopyAddress), Position::Top),
                power,
                gear
            ]
            .spacing(2)
            .align_y(Alignment::Center)
        )
        .padding([SPACE_SM, 0.0]),
    ]
    .into()
}

/// The sidebar.
pub(crate) fn sidebar<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot, bar: Sidebar<'_>) -> Element<'a, Message> {
    let lang = ctx.lang;
    let online: Vec<&Member> = roster::sorted(&snapshot.members)
        .into_iter()
        .filter(|m| m.online)
        .collect();
    let item = |icon, key, tab: Tab, trailing| {
        nav_item(
            icon,
            lang.t(key),
            bar.tab == tab,
            trailing,
            Message::Navigate(tab),
        )
    };
    let mut nav = column![
        item(
            Icon::Library,
            Key::NavLibrary,
            Tab::Library,
            if bar.games > 0 {
                Trailing::Count(bar.games.to_string())
            } else {
                Trailing::None
            }
        ),
        item(
            Icon::Users,
            Key::NavMembers,
            Tab::Members,
            Trailing::Count(format!("{}/{}", online.len(), snapshot.members.len()))
        ),
        item(
            Icon::Chat,
            Key::NavChat,
            Tab::Chat,
            Trailing::Badge(bar.unread_chat)
        ),
    ]
    .spacing(1);
    if bar.is_owner {
        nav = nav.push(item(Icon::Shield, Key::NavManage, Tab::Manage, Trailing::None));
    }

    let mut body = column![
        network(ctx, snapshot),
        container(search(ctx)).padding([6.0, 0.0]),
        nav
    ];
    if let Some((title, hosting)) = bar.running {
        body = body.push(now_playing(ctx, title, hosting));
    }
    if !online.is_empty() {
        body = body.push(heading(lang.t(Key::SidebarOnline).to_owned(), Some(online.len())));
        let mut friends = column![].spacing(1);
        for member in online.iter().take(FRIENDS_SHOWN) {
            friends = friends.push(friend(member));
        }
        if online.len() > FRIENDS_SHOWN {
            friends = friends.push(
                button(
                    text(lang.tf(
                        Key::SidebarMore,
                        &[("n", &(online.len() - FRIENDS_SHOWN).to_string())],
                    ))
                    .size(TEXT_SMALL)
                    .color(color::MUTED),
                )
                .padding([4.0, SPACE_SM])
                .on_press(Message::Navigate(Tab::Members))
                .style(|_theme, status| button_style::row(false, RADIUS, status)),
            );
        }
        body = body.push(friends);
    }

    column![
        scrollable(body.spacing(0))
            .direction(overlan_ui::style::scrollable::direction())
            .style(overlan_ui::style::scrollable::scrollable)
            .height(Length::Fill),
        me(ctx, snapshot, bar.tab == Tab::Settings),
    ]
    .width(SIDEBAR_WIDTH)
    .height(Length::Fill)
    .padding(Padding::from([10.0, SPACE_SM]).bottom(0.0))
    .into()
}

/// A slim banner across the top of the main panel.
fn banner(
    tone: iced::Color,
    icon: Icon,
    message: String,
    actions: Vec<Element<'_, Message>>,
) -> Element<'_, Message> {
    let line = row![
        icon.view(14.0, tone),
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
        container(line)
            .padding([7.0, SPACE_MD + 4.0])
            .width(Length::Fill)
            .style(move |_theme| shapes::filled(color::with_alpha(tone, 0.08), 0.0)),
        container(space())
            .width(Length::Fill)
            .height(1)
            .style(|_theme| shapes::filled(color::BORDER, 0.0)),
    ]
    .into()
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
    banner(color::ACCENT, Icon::Download, title, actions)
}

/// Places the sidebar next to the inset main panel, with the banners at the
/// top of the panel.
pub(crate) fn frame<'a>(
    sidebar: Element<'a, Message>,
    banners: Vec<Element<'a, Message>>,
    page: Element<'a, Message>,
) -> Element<'a, Message> {
    let panel = column(banners).push(container(page).height(Length::Fill));
    row![
        sidebar,
        container(
            container(panel)
                .width(Length::Fill)
                .height(Length::Fill)
                .clip(true)
                .style(shapes::main_panel)
        )
        .padding(Padding::from(SPACE_SM).left(0.0)),
    ]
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
