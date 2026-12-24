//! The sidebar: the network, the search, the sections, the games in
//! progress, who is online and this PC.

use iced::widget::{button, column, container, row, space};
use iced::{Alignment, Color, Element, Length, Padding, Rectangle};
use overlan_ipc::{Role, Snapshot, Status};
use overlan_ui::icon::Icon;
use overlan_ui::style::button as button_style;
use overlan_ui::style::light;
use overlan_ui::theme::metrics::{Metrics, RADIUS, RADIUS_CARD, SPACE_SM, SPACE_XL, TEXT_SMALL};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::avatar::playing;
use overlan_ui::widget::button::icon_button;
use overlan_ui::widget::cover::{cover, letter_tile};
use overlan_ui::widget::keycap::kbd;
use overlan_ui::widget::kit::{count_badge, dot_of, hollow_dot};
use overlan_ui::widget::menu::{anchored, right_click};
use overlan_ui::widget::plane::{card, well};
use overlan_ui::widget::say;
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::tooltip::{Position, explain_with, tip};
use overlan_ui::widget::truncate::truncate;

use super::frame::MARGIN;
use super::room::Room;
use super::{status_key, status_tone};
use crate::action::{MenuTarget, Tab};
use crate::app::Message;
use crate::i18n::Key;
use crate::roster;
use crate::screen::{Ctx, play};

/// Space at both sides of the sidebar.
const SIDE: f32 = 10.0;
/// The shortest window that lists the games in progress.
const GAMES_FROM: f32 = 728.0;

/// What the sidebar shows besides the snapshot.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sidebar<'a> {
    /// The current section.
    pub(crate) tab: Tab,
    /// The owner also gets the administration.
    pub(crate) is_owner: bool,
    /// Messages nobody has seen here yet.
    pub(crate) unread_chat: u32,
    /// The game running from this app.
    pub(crate) room: Option<Room<'a>>,
    /// The library, for the covers of what friends play.
    pub(crate) library: &'a play::State,
}

/// The sidebar.
pub(crate) fn sidebar<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot, bar: Sidebar<'a>) -> Element<'a, Message> {
    let mut now = column![].spacing(SPACE_XL);
    if ctx.window.height >= GAMES_FROM {
        now = now.push(games(ctx, snapshot, bar));
    }
    // Beside the page of members it would only say the same twice.
    if ctx.frame.very_tall() && bar.tab != Tab::Members {
        now = now.push(online(ctx, snapshot, bar.room));
    }
    let content = column![
        network(ctx, snapshot),
        container(search(ctx)).padding(Padding::ZERO.top(SPACE_SM)),
        container(tabs(ctx, bar)).padding(Padding::ZERO.top(20.0)),
        scroll(container(now).padding(Padding::from([SPACE_XL, 0.0]))).height(Length::Fill),
        this_pc(ctx, snapshot, bar.room.is_some()),
    ];
    container(content)
        .padding(Padding::from([MARGIN, SIDE]))
        .width(ctx.frame.sidebar)
        .height(Length::Fill)
        .into()
}

/// The two letters standing for the network.
pub(crate) fn initials(name: &str) -> String {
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

/// The network: initials, name and state. Pressing it opens its menu.
fn network<'a>(ctx: &Ctx<'_>, snapshot: &Snapshot) -> Element<'a, Message> {
    let lang = ctx.lang;
    let m = &ctx.frame.m;
    let name = snapshot
        .network_name
        .clone()
        .unwrap_or_else(|| "Overlan".to_owned());
    let state = match (snapshot.status, snapshot.server_quality.rtt_ms) {
        (Status::Connected, Some(ms)) => format!("{} \u{b7} {ms} ms", lang.t(Key::StatusOnline)),
        (status, _) => lang.t(status_key(status)).to_owned(),
    };
    let tone = status_tone(snapshot.status);
    let mark = if snapshot.status == Status::Disconnected {
        hollow_dot(tone)
    } else {
        dot_of(tone)
    };
    let texts = column![
        truncate(name.clone()).size(m.body).line(18.0).font(font::BOLD),
        row![
            mark,
            truncate(state).size(m.small).line(18.0).color(color::TEXT_2),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    ]
    .width(Length::Fill);
    let content = row![
        letter_tile(initials(&name), 32.0),
        texts,
        Icon::ChevronDown.glyph(16.0, color::TEXT_2),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .height(Length::Fill);
    let open = anchored(
        button(content)
            .height(52)
            .width(Length::Fill)
            .padding([0.0, SPACE_SM])
            .on_press(Message::OpenMenu(Rectangle::default(), MenuTarget::Network))
            .style(|_theme, status| button_style::row(false, RADIUS_CARD, status)),
        |at| Message::OpenMenu(at, MenuTarget::Network),
    );
    explain_with(
        open,
        Some(Icon::Globe),
        lang.t(Key::SidebarNetworkTitle),
        lang.t(Key::SidebarPingTip),
        Position::Right,
    )
}

/// The search box: opens the command menu.
fn search<'a>(ctx: &Ctx<'_>) -> Element<'a, Message> {
    let m = &ctx.frame.m;
    let content = row![
        Icon::Search.glyph(16.0, color::TEXT_2),
        say::quiet(m, ctx.lang.t(Key::SearchPlaceholder)),
        space::horizontal(),
        kbd("Ctrl K"),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    let field = button(content.height(Length::Fill))
        .height(m.control)
        .width(Length::Fill)
        .padding(Padding::ZERO.left(10.0).right(6.0))
        .on_press(Message::OpenPalette)
        .style(|_theme, status| button_style::row(false, RADIUS, status));
    tip(well(field), ctx.lang.t(Key::SearchTip), Position::Right)
}

/// The sections, in the order the app has always had.
fn tabs<'a>(ctx: &Ctx<'_>, bar: Sidebar<'_>) -> Element<'a, Message> {
    let item = |tab: Tab, icon: Icon, key: Key, unread: u32| {
        nav_item(
            &ctx.frame.m,
            icon,
            ctx.lang.t(key),
            bar.tab == tab,
            unread,
            Message::Navigate(tab),
        )
    };
    column![
        item(Tab::Members, Icon::Users, Key::NavMembers, 0),
        item(Tab::Library, Icon::Library, Key::NavLibrary, 0),
        item(Tab::Chat, Icon::Chat, Key::NavChat, bar.unread_chat),
    ]
    .push(
        bar.is_owner
            .then(|| item(Tab::Manage, Icon::Shield, Key::NavManage, 0)),
    )
    .push(item(Tab::Settings, Icon::Gear, Key::NavSettings, 0))
    .spacing(2)
    .into()
}

/// One section: icon, name and a count of new things.
fn nav_item<'a>(
    m: &Metrics,
    icon: Icon,
    label: &str,
    selected: bool,
    unread: u32,
    on_press: Message,
) -> Element<'a, Message> {
    let (tone, icon_tone, weight) = if selected {
        (color::TEXT, color::TEXT, font::SEMIBOLD)
    } else {
        (color::TEXT_SOFT, color::MUTED, font::BODY)
    };
    let height = m.control;
    button(
        row![
            icon.glyph(16.0, icon_tone),
            say::plain(m, label.to_owned()).font(weight).color(tone),
            space::horizontal(),
        ]
        .push(count_badge(unread))
        .spacing(10)
        .align_y(Alignment::Center)
        .height(Length::Fill),
    )
    .height(height)
    .width(Length::Fill)
    .padding([0.0, SPACE_SM])
    .on_press(on_press)
    .style(move |_theme, status| {
        let mut style = button_style::row(selected, RADIUS, status);
        if selected {
            let look = light::chosen(RADIUS);
            style.background = Some(light::lit(look.top, look.bottom, color::white(0.13), 1.0, height));
        }
        style
    })
    .into()
}

/// The name of a group in the sidebar, with a count at its end.
fn label<'a>(name: &str, count: Option<usize>) -> Element<'a, Message> {
    let quiet = |content: String| iced::widget::text(content).size(TEXT_SMALL).color(color::MUTED);
    container(
        row![quiet(name.to_owned()), space::horizontal()].push(count.map(|count| quiet(count.to_string()))),
    )
    .padding(Padding::from([0.0, SPACE_SM]).bottom(6.0))
    .into()
}

/// A game in the sidebar: its cover, its name and whose it is.
fn game<'a>(
    m: &Metrics,
    library: &play::State,
    title: &str,
    owner: &str,
    open: Option<&str>,
    on_press: Message,
) -> Element<'a, Message> {
    let mut whose = row![
        truncate(owner.to_owned())
            .size(TEXT_SMALL)
            .line(16.0)
            .color(color::TEXT_2)
    ];
    if let Some(open) = open {
        let quiet = |content: String, tone: Color| truncate(content).size(TEXT_SMALL).line(16.0).color(tone);
        whose = whose
            .push(quiet(" \u{b7} ".to_owned(), color::TEXT_2))
            .push(quiet(open.to_owned(), color::SUCCESS));
    }
    let texts = column![
        truncate(title.to_owned())
            .size(m.body)
            .line(18.0)
            .font(font::SEMIBOLD),
        whose,
    ]
    .width(Length::Fill);
    mini(
        row![cover(library.art_of(title), 32.0, 32.0), texts],
        44.0,
        on_press,
    )
    .into()
}

/// A small pressable row of the sidebar.
fn mini(
    content: iced::widget::Row<'_, Message>,
    height: f32,
    on_press: Message,
) -> iced::widget::Button<'_, Message> {
    button(
        content
            .spacing(10)
            .align_y(Alignment::Center)
            .height(Length::Fill),
    )
    .height(height)
    .width(Length::Fill)
    .padding([0.0, SPACE_SM])
    .on_press(on_press)
    .style(|_theme, status| button_style::row(false, RADIUS, status))
}

/// What is being played in the network, this PC's first.
fn games<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot, bar: Sidebar<'a>) -> Option<Element<'a, Message>> {
    let lang = ctx.lang;
    let m = &ctx.frame.m;
    if snapshot.status == Status::Disconnected {
        return None;
    }
    let me = snapshot.me.as_ref().map_or("", |me| me.name.as_str());
    let open = lang.t(Key::RoomOpen);
    let mut list: Vec<Element<'a, Message>> = Vec::new();
    if let Some(room) = bar.room.filter(|room| room.hosting) {
        list.push(game(
            m,
            bar.library,
            room.title,
            me,
            Some(open),
            Message::ShowRoom,
        ));
    } else if let Some(hosting) = &snapshot.hosting {
        list.push(game(
            m,
            bar.library,
            &hosting.game,
            me,
            None,
            Message::Navigate(Tab::Members),
        ));
    }
    for member in roster::sorted(&snapshot.members) {
        if let (true, Some(hosting)) = (member.online, &member.hosting) {
            list.push(game(
                m,
                bar.library,
                &hosting.game,
                &member.name,
                play::has_room(member).then_some(open),
                Message::ShowMember(member.node_id),
            ));
        }
    }
    (!list.is_empty()).then(|| {
        column![label(lang.t(Key::PlayRooms), None)]
            .extend(list)
            .spacing(2)
            .into()
    })
}

/// Who is online, with their ping.
fn online<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot, room: Option<Room<'a>>) -> Option<Element<'a, Message>> {
    let m = &ctx.frame.m;
    let people: Vec<_> = roster::sorted(&snapshot.members)
        .into_iter()
        .filter(|member| member.online)
        .collect();
    if people.is_empty() || snapshot.status == Status::Disconnected {
        return None;
    }
    let count = people.len();
    let rows = people.into_iter().map(|member| {
        let node = member.node_id;
        let plays = member.hosting.is_some() || room.is_some_and(|room| room.has(member));
        let ping = member
            .quality
            .rtt_ms
            .map(|ms| say::small(m, format!("{ms} ms")).wrapping(iced::widget::text::Wrapping::None));
        let line = row![
            playing(&member.name, 28.0, true, plays),
            truncate(member.name.clone()).size(m.body).width(Length::Fill),
        ]
        .push(ping);
        right_click(mini(line, 40.0, Message::ShowMember(node)), move |at| {
            Message::OpenMenu(at, MenuTarget::Member(node))
        })
        .into()
    });
    Some(
        column![label(ctx.lang.t(Key::OnlineNow), Some(count))]
            .extend(rows)
            .spacing(2)
            .into(),
    )
}

/// This PC: who it is in the network, and its address to share.
fn this_pc<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot, plays: bool) -> Option<Element<'a, Message>> {
    let me = snapshot.me.as_ref()?;
    let m = &ctx.frame.m;
    let address = me.address.to_string();
    let role = match me.role {
        Role::Owner => Key::RoleOwner,
        Role::Member => Key::RoleMember,
    };
    let texts = column![
        row![
            truncate(me.name.clone()).size(m.body).font(font::SEMIBOLD),
            truncate(ctx.lang.t(role)).size(m.body).color(color::TEXT_2),
        ]
        .spacing(4),
        say::small(m, address.clone()),
    ]
    .width(Length::Fill);
    let copy = tip(
        icon_button(Icon::Copy)
            .metrics(m)
            .on_press(Message::CopyText(address)),
        ctx.lang.t(Key::MenuCopyMyAddress),
        Position::Top,
    );
    let content = row![
        playing(&me.name, 32.0, snapshot.status == Status::Connected, plays),
        texts,
        copy
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    Some(
        card(
            container(content)
                .height(56)
                .padding(Padding::ZERO.left(10.0).right(6.0))
                .align_y(Alignment::Center),
        )
        .into(),
    )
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
