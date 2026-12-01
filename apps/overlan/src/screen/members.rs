//! Members: who is in the network, how each one is reached, and this
//! device's own connection.
//!
//! The list shows everyone grouped by online and offline. Pressing a row
//! opens that member in the properties panel on the right; with no member
//! picked, the panel shows this device. Every term that is not obvious
//! ("route", "stability", "router") explains itself on hover, and the
//! numbers behind the decisions sit in a collapsed "Technical details".

use iced::widget::{button, column, container, row, space, text};
use iced::{Alignment, Element, Length, Point};
use overlan_ipc::{
    DirectState, Hosting, Member, PathInfo, PathKind, PathRole, Quality as LinkQuality, RequestKind, Role,
    RouteInfo, RouteReason, Snapshot, Status, Transport,
};
use overlan_ui::icon::Icon;
use overlan_ui::style::button as button_style;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::metrics::{
    SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, TEXT_BASE, TEXT_CAPTION, TEXT_LARGE, TEXT_SMALL,
};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::avatar::avatar;
use overlan_ui::widget::button::{Size, Variant, button as ui_button};
use overlan_ui::widget::field::selectable;
use overlan_ui::widget::input::field;
use overlan_ui::widget::list::{Crumb, group_header, list_row, top_bar};
use overlan_ui::widget::menu::{more_button, right_click};
use overlan_ui::widget::property::{help, label, property, stacked, value};
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::section::divider;
use overlan_ui::widget::skeleton::skeleton;
use overlan_ui::widget::status::{Quality, signal_bars};
use overlan_ui::widget::tooltip::{Position, explain};

use super::{Ctx, empty_state, properties};
use crate::action::{Action, MenuTarget, Purpose, Tab};
use crate::format;
use crate::i18n::{Key, Lang};
use crate::roster;
use crate::validate;

/// The picked member, the open groups and the "announce a game" form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct State {
    /// The member in the properties panel; `None` shows this device.
    selected: Option<u32>,
    offline_open: bool,
    details_open: bool,
    form_open: bool,
    game: String,
    port: String,
    error: Option<Key>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            selected: None,
            offline_open: true,
            details_open: false,
            form_open: false,
            game: String::new(),
            port: String::new(),
            error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Select(Option<u32>),
    Menu(Point, u32),
    ToggleOffline,
    ToggleDetails,
    Copy(String),
    Power,
    OpenForm,
    CloseForm,
    Game(String),
    Port(String),
    Announce,
    StopHosting,
    /// Join the member's Overlan Play game.
    Join(std::net::IpAddr),
    Invite,
    Noop,
}

impl State {
    /// Shows `node` (or this device) in the properties panel.
    pub(crate) fn select(&mut self, node: Option<u32>) {
        self.selected = node;
    }

    pub(crate) fn update(&mut self, msg: Msg, status: Status) -> Option<Action> {
        match msg {
            Msg::Select(node) => {
                self.selected = if self.selected == node { None } else { node };
                None
            }
            Msg::Menu(at, node) => Some(Action::OpenMenu(at, MenuTarget::Member(node))),
            Msg::ToggleOffline => {
                self.offline_open = !self.offline_open;
                None
            }
            Msg::ToggleDetails => {
                self.details_open = !self.details_open;
                None
            }
            Msg::Copy(text) => Some(Action::Copy(text)),
            Msg::Power => power_action(status),
            Msg::OpenForm => {
                self.form_open = true;
                None
            }
            Msg::CloseForm => {
                self.reset_form();
                None
            }
            Msg::Game(game) => {
                self.game = validate::limit(&game, validate::MAX_GAME_CHARS);
                self.error = None;
                None
            }
            Msg::Port(port) => {
                self.port = validate::port_digits(&port);
                self.error = None;
                None
            }
            Msg::Announce => match validate::hosting(&self.game, &self.port) {
                Ok(hosting) => {
                    self.reset_form();
                    Some(set_hosting(Some(hosting)))
                }
                Err(key) => {
                    self.error = Some(key);
                    None
                }
            },
            Msg::StopHosting => Some(set_hosting(None)),
            Msg::Join(address) => Some(Action::Play(vec![super::play::Request::Join { address }])),
            Msg::Invite => Some(Action::Navigate(Tab::Manage)),
            Msg::Noop => None,
        }
    }

    fn reset_form(&mut self) {
        self.form_open = false;
        self.game.clear();
        self.port.clear();
        self.error = None;
    }
}

fn set_hosting(hosting: Option<Hosting>) -> Action {
    Action::Send(RequestKind::SetHosting { hosting }, Purpose::SetHosting)
}

/// What the connect button does in `status`.
fn power_action(status: Status) -> Option<Action> {
    match status {
        Status::Connected | Status::Connecting => {
            Some(Action::Send(RequestKind::Disconnect, Purpose::Disconnect))
        }
        Status::Disconnected => Some(Action::Send(RequestKind::Connect, Purpose::Connect)),
        Status::NotJoined | Status::Joining | Status::Removed => None,
    }
}

/// The text copied for a member: the address, with the port of the game
/// they host when there is one.
pub(crate) fn copy_text(member: &Member) -> String {
    match member.hosting.as_ref().and_then(|hosting| hosting.port) {
        Some(port) if !super::play::has_room(member) => format!("{}:{port}", member.address),
        _ => member.address.to_string(),
    }
}

/// The page.
pub(crate) fn view<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let owner = snapshot.me.as_ref().is_some_and(|me| me.role == Role::Owner);
    let connected = snapshot.status == Status::Connected;
    let mut actions: Vec<Element<'a, Msg>> = Vec::new();
    if snapshot.hosting.is_none() && !state.form_open {
        actions.push(explain(
            ui_button(lang.t(Key::HostCta))
                .icon(Icon::Play)
                .on_press_maybe(connected.then_some(Msg::OpenForm)),
            lang.t(Key::HostCta),
            lang.t(if connected {
                Key::HostCtaTip
            } else {
                Key::HostNeedsConnection
            }),
            Position::Bottom,
        ));
    }
    if owner {
        actions.push(
            ui_button(lang.t(Key::InviteAction))
                .icon(Icon::UserPlus)
                .on_press(Msg::Invite)
                .into(),
        );
    }
    let mut list = column![top_bar(
        vec![Crumb {
            label: lang.t(Key::NavMembers).to_owned(),
            on_press: None,
        }],
        actions,
    )];
    if let Some(hosting) = &snapshot.hosting {
        list = list.push(hosting_band(lang, hosting, snapshot));
    } else if state.form_open {
        list = list.push(hosting_form(state, lang));
    }
    list = list.push(member_list(state, ctx, snapshot));

    let panel = match state
        .selected
        .and_then(|node| snapshot.members.iter().find(|m| m.node_id == node))
    {
        Some(member) => member_panel(state, ctx, member, &snapshot.members),
        None => self_panel(state, ctx, snapshot),
    };
    if ctx.wide() {
        row![container(list).width(Length::Fill), properties(panel)].into()
    } else {
        list.into()
    }
}

/// The game this device announces, with the address friends use.
fn hosting_band<'a>(lang: Lang, hosting: &Hosting, snapshot: &Snapshot) -> Element<'a, Msg> {
    let address = snapshot.me.as_ref().map(|me| match hosting.port {
        Some(port) => format!("{}:{port}", me.address),
        None => me.address.to_string(),
    });
    let mut line = row![
        Icon::Play.view(13.0, color::SUCCESS),
        text(lang.tf(Key::HostingNow, &[("game", &hosting.game)]))
            .size(TEXT_BASE)
            .font(font::MEDIUM)
            .color(color::TEXT),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    if let Some(address) = address {
        line = line.push(
            text(lang.t(Key::HostingShareShort))
                .size(TEXT_SMALL)
                .color(color::MUTED),
        );
        line = line.push(selectable(&address, TEXT_SMALL, true, Msg::Noop));
    }
    line = line.push(space::horizontal()).push(
        ui_button(lang.t(Key::HostStop))
            .size(Size::Small)
            .on_press(Msg::StopHosting),
    );
    column![
        container(line)
            .padding([SPACE_SM, SPACE_LG])
            .width(Length::Fill)
            .style(|_theme| shapes::filled(color::with_alpha(color::SUCCESS, 0.06), 0.0)),
        divider(),
    ]
    .into()
}

/// The form that announces a game played over the network.
fn hosting_form(state: &State, lang: Lang) -> Element<'_, Msg> {
    let feedback = match state.error {
        Some(key) => text(lang.t(key)).size(TEXT_SMALL).color(color::DANGER_TEXT),
        None => text(lang.t(Key::HostPortHint))
            .size(TEXT_SMALL)
            .color(color::MUTED),
    };
    let fields = row![
        field(lang.t(Key::HostGamePlaceholder), &state.game)
            .on_input(Msg::Game)
            .on_submit(Msg::Announce)
            .width(Length::FillPortion(3)),
        field(lang.t(Key::HostPortPlaceholder), &state.port)
            .on_input(Msg::Port)
            .on_submit(Msg::Announce)
            .width(Length::Fixed(110.0)),
        ui_button(lang.t(Key::Cancel))
            .variant(Variant::Ghost)
            .on_press(Msg::CloseForm),
        ui_button(lang.t(Key::HostAnnounce))
            .variant(Variant::Primary)
            .on_press(Msg::Announce),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    column![
        container(column![fields, feedback].spacing(6))
            .padding([SPACE_MD, SPACE_LG])
            .width(Length::Fill)
            .style(shapes::band),
        divider(),
    ]
    .into()
}

/// The list of members, grouped.
fn member_list<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let now = format::unix_now();
    let members = roster::sorted(&snapshot.members);
    let (online, offline): (Vec<&Member>, Vec<&Member>) = members.into_iter().partition(|m| m.online);

    let mut list = column![columns_header(lang)];
    if snapshot.status == Status::Connecting && online.is_empty() && offline.is_empty() {
        for _ in 0..4 {
            list = list.push(
                list_row(
                    row![
                        skeleton(20, 20, ctx.seconds),
                        skeleton(140, 12, ctx.seconds),
                        space::horizontal(),
                        skeleton(60, 12, ctx.seconds)
                    ]
                    .spacing(SPACE_MD)
                    .align_y(Alignment::Center),
                )
                .view(),
            );
        }
        return scroll(list).height(Length::Fill).into();
    }

    list = list.push(group_header(
        lang.t(Key::MembersOnline),
        Some(online.len()),
        true,
        None,
    ));
    if online.is_empty() {
        let (title, body) = if snapshot.status == Status::Connected {
            (Key::EmptyAloneTitle, Key::EmptyAloneText)
        } else {
            (Key::EmptyOfflineTitle, Key::EmptyOfflineText)
        };
        list = list.push(empty_state(Icon::Users, lang.t(title), lang.t(body), None));
    }
    for member in &online {
        list = list.push(member_row(state, lang, member, now));
    }
    if !offline.is_empty() {
        list = list.push(group_header(
            lang.t(Key::MembersOffline),
            Some(offline.len()),
            state.offline_open,
            Some(Msg::ToggleOffline),
        ));
        if state.offline_open {
            for member in &offline {
                list = list.push(member_row(state, lang, member, now));
            }
        }
    }
    scroll(list).height(Length::Fill).into()
}

/// Widths of the columns of a member row.
const PING_WIDTH: f32 = 84.0;
const ROUTE_WIDTH: f32 = 118.0;
const MORE_WIDTH: f32 = 28.0;

/// The names of the columns, with the route explained.
fn columns_header<'a>(lang: Lang) -> Element<'a, Msg> {
    let heading = |key: Key| text(lang.t(key)).size(TEXT_CAPTION).color(color::MUTED);
    column![
        container(
            row![
                container(heading(Key::ColumnName)).width(Length::FillPortion(5)),
                container(heading(Key::ColumnActivity)).width(Length::FillPortion(4)),
                container(heading(Key::ColumnPing))
                    .width(PING_WIDTH)
                    .align_x(Alignment::End),
                container(explain(
                    row![heading(Key::ColumnRoute), Icon::Help.view(11.0, color::MUTED)]
                        .spacing(4)
                        .align_y(Alignment::Center),
                    lang.t(Key::ColumnRoute),
                    lang.t(Key::RouteHelp),
                    Position::Bottom,
                ))
                .width(ROUTE_WIDTH)
                .padding(iced::Padding::ZERO.left(SPACE_LG)),
                space().width(MORE_WIDTH),
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
        )
        .height(30)
        .padding([0.0, SPACE_LG])
        .align_y(Alignment::Center),
        divider(),
    ]
    .into()
}

/// One member: avatar, name and address, activity, ping, route and menu.
#[allow(clippy::too_many_lines)]
fn member_row<'a>(state: &State, lang: Lang, member: &'a Member, now: u64) -> Element<'a, Msg> {
    let node = member.node_id;
    let selected = state.selected == Some(node);
    let name_tone = if member.online { color::TEXT } else { color::TEXT_2 };
    let mut name = row![
        text(member.name.as_str())
            .size(TEXT_BASE)
            .font(font::MEDIUM)
            .color(name_tone)
            .wrapping(text::Wrapping::None),
        text(member.address.to_string())
            .size(TEXT_SMALL)
            .font(font::MONO)
            .color(color::MUTED)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    if member.role == Role::Owner {
        name = name.push(
            text(lang.t(Key::RoleOwner))
                .size(TEXT_CAPTION)
                .color(color::MUTED),
        );
    }

    let activity: Element<'a, Msg> = if !member.online {
        let ago = format::ago(lang, now, member.last_seen);
        text(lang.tf(Key::LastSeen, &[("ago", &ago)]))
            .size(TEXT_BASE)
            .color(color::MUTED)
            .wrapping(text::Wrapping::None)
            .into()
    } else if let Some(hosting) = &member.hosting {
        let icon = if super::play::has_room(member) {
            Icon::Gamepad
        } else {
            Icon::Play
        };
        row![
            icon.view(13.0, color::SUCCESS),
            text(hosting.game.as_str())
                .size(TEXT_BASE)
                .color(color::TEXT_2)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    } else {
        text("\u{2014}").size(TEXT_BASE).color(color::MUTED).into()
    };

    let ping: Element<'a, Msg> = if member.online {
        let ms = member.quality.rtt_ms;
        let tone = match ms.map(Quality::from_ping_ms) {
            Some(Quality::Good) => color::SUCCESS,
            None => color::TEXT_2,
            Some(Quality::Mid) => color::WARN,
            Some(Quality::Bad) => color::DANGER_TEXT,
        };
        row![
            signal_bars(ms),
            text(ms.map_or_else(|| "\u{2026}".to_owned(), |ms| format!("{ms} ms")))
                .size(TEXT_BASE)
                .color(tone),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    } else {
        text("\u{2014}").size(TEXT_BASE).color(color::MUTED).into()
    };

    let route: Element<'a, Msg> = match (member.online, member.path) {
        (true, Some(kind)) => {
            let (icon, key) = route_look(kind);
            row![
                icon.view(14.0, route_tone(kind)),
                text(lang.t(key))
                    .size(TEXT_BASE)
                    .color(color::TEXT_2)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
        }
        _ => text("\u{2014}").size(TEXT_BASE).color(color::MUTED).into(),
    };

    let line = row![
        avatar(
            &member.name,
            20.0,
            Some(member.online),
            if selected { color::SELECT } else { color::PANEL }
        ),
        container(name).width(Length::FillPortion(5)).clip(true),
        container(activity).width(Length::FillPortion(4)).clip(true),
        container(ping).width(PING_WIDTH).align_x(Alignment::End),
        container(route)
            .width(ROUTE_WIDTH)
            .padding(iced::Padding::ZERO.left(SPACE_LG)),
        container(more_button(move |at| Msg::Menu(at, node))).width(MORE_WIDTH),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    let item = list_row(line)
        .selected(selected)
        .on_press(Msg::Select(Some(node)))
        .view();
    right_click(item, move |at| Msg::Menu(at, node)).into()
}

/// The icon and short name of a kind of route.
const fn route_look(kind: PathKind) -> (Icon, Key) {
    match kind {
        PathKind::Direct => (Icon::Route, Key::PathDirect),
        PathKind::Relay => (Icon::Server, Key::RouteServer),
        PathKind::Shortcut => (Icon::Link, Key::PathShortcut),
    }
}

/// A ping in the color of its quality.
fn ping_value<'a>(lang: Lang, ms: Option<u32>) -> Element<'a, Msg> {
    match ms {
        Some(ms) => text(format!("{ms} ms"))
            .size(TEXT_BASE)
            .color(Quality::from_ping_ms(ms).color())
            .into(),
        None => value(lang.t(Key::Measuring)),
    }
}

/// The color of a route's icon: the direct ones stand out.
const fn route_tone(kind: PathKind) -> iced::Color {
    match kind {
        PathKind::Direct | PathKind::Shortcut => color::ACCENT,
        PathKind::Relay => color::TEXT_2,
    }
}

/// How steady a connection is, from its loss and jitter.
fn stability(quality: LinkQuality) -> Option<(Key, iced::Color)> {
    match (quality.loss_pct, quality.jitter_ms) {
        (None, None) => None,
        (loss, jitter) => {
            let loss = loss.unwrap_or(0);
            let jitter = jitter.unwrap_or(0);
            Some(if loss >= 5 || jitter >= 30 {
                (Key::StabilityPoor, color::WARN)
            } else if loss > 0 || jitter >= 10 {
                (Key::StabilityGood, color::TEXT)
            } else {
                (Key::StabilityExcellent, color::SUCCESS)
            })
        }
    }
}

/// The header of the properties panel: avatar, name and a line below.
fn panel_header<'a>(name: &str, online: bool, line: String) -> Element<'a, Msg> {
    row![
        avatar(name, 34.0, Some(online), color::PANEL),
        column![
            text(name.to_owned())
                .size(TEXT_LARGE)
                .font(font::SEMIBOLD)
                .color(color::TEXT)
                .wrapping(text::Wrapping::None),
            text(line).size(TEXT_SMALL).color(color::MUTED),
        ]
        .spacing(2),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center)
    .into()
}

fn paragraph<'a>(body: String) -> Element<'a, Msg> {
    text(body)
        .size(TEXT_SMALL)
        .color(color::TEXT_2)
        .line_height(1.5)
        .wrapping(text::Wrapping::WordOrGlyph)
        .width(Length::Fill)
        .into()
}

/// The "Technical details" disclosure.
fn details_toggle<'a>(lang: Lang, open: bool) -> Element<'a, Msg> {
    let chevron = if open {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    button(
        row![
            chevron.view(12.0, color::MUTED),
            text(lang.t(Key::DetailsTechnical))
                .size(TEXT_BASE)
                .color(color::TEXT_2),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([4.0, 0.0])
    .on_press(Msg::ToggleDetails)
    .style(button_style::bare)
    .into()
}

/// A plain technical value.
fn tech<'a>(name: &str, shown: String) -> Element<'a, Msg> {
    property(label(name.to_owned()), value(shown))
}

/// The panel of a member.
#[allow(clippy::too_many_lines)]
fn member_panel<'a>(
    state: &State,
    ctx: &Ctx<'_>,
    member: &'a Member,
    members: &'a [Member],
) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let role = match member.role {
        Role::Owner => lang.t(Key::RoleOwner),
        Role::Member => lang.t(Key::RoleMember),
    };
    let line = if member.online {
        format!("{} \u{b7} {role}", lang.t(Key::StatusOnline))
    } else {
        let ago = format::ago(lang, format::unix_now(), member.last_seen);
        format!("{} \u{b7} {role}", lang.tf(Key::LastSeen, &[("ago", &ago)]))
    };
    let mut body = column![panel_header(&member.name, member.online, line)].spacing(SPACE_LG);

    let node = member.node_id;
    let mut buttons = row![].spacing(6).align_y(Alignment::Center);
    if super::play::has_room(member)
        && let Some(hosting) = &member.hosting
    {
        buttons = buttons.push(
            ui_button(lang.tf(Key::PlayJoinGame, &[("game", &hosting.game)]))
                .variant(Variant::Primary)
                .icon(Icon::Gamepad)
                .on_press(Msg::Join(std::net::IpAddr::V4(member.address))),
        );
    } else {
        buttons = buttons.push(
            ui_button(lang.t(Key::CopyAddress))
                .icon(Icon::Copy)
                .on_press(Msg::Copy(copy_text(member))),
        );
    }
    buttons = buttons.push(more_button(move |at| Msg::Menu(at, node)));
    body = body.push(buttons);

    let mut props = column![property(
        help(lang.t(Key::PropAddress), lang.t(Key::PropAddressHelp)),
        selectable(&member.address.to_string(), TEXT_BASE, true, Msg::Noop),
    )];
    if member.online {
        props = props.push(property(
            label(lang.t(Key::ColumnPing)),
            ping_value(lang, member.quality.rtt_ms),
        ));
        if let Some((key, tone)) = stability(member.quality) {
            props = props.push(property(
                help(lang.t(Key::PropStability), lang.t(Key::PropStabilityHelp)),
                text(lang.t(key)).size(TEXT_BASE).color(tone),
            ));
        }
        if let Some(kind) = member.path {
            let (icon, key) = route_look(kind);
            props = props.push(property(
                help(lang.t(Key::ColumnRoute), lang.t(Key::RouteHelp)),
                row![icon.view(14.0, route_tone(kind)), value(lang.t(key))]
                    .spacing(6)
                    .align_y(Alignment::Center),
            ));
        }
        if member.racing
            && let Some(backup) = member
                .paths
                .iter()
                .find(|p| p.role == PathRole::Copies && !p.dead)
        {
            let ping = backup
                .quality
                .rtt_ms
                .map(|ms| format!(" \u{b7} {ms} ms"))
                .unwrap_or_default();
            props = props.push(property(
                help(lang.t(Key::PropBackup), lang.t(Key::PropBackupHelp)),
                value(format!("{}{ping}", lang.t(kind_key(backup.kind)))),
            ));
        }
    }
    if let Some(up_to_date) = member.up_to_date {
        let shown = if up_to_date {
            text(lang.t(Key::AppCurrent))
                .size(TEXT_BASE)
                .color(color::SUCCESS)
        } else {
            text(lang.t(Key::AppOlder)).size(TEXT_BASE).color(color::WARN)
        };
        props = props.push(property(
            help(lang.t(Key::TheirApp), lang.t(Key::AppOlderTip)),
            shown,
        ));
    }
    body = body.push(props);

    if member.online {
        let mut why = column![].spacing(SPACE_XS);
        if let Some(route) = &member.route {
            why = why.push(paragraph(reason_text(lang, route)));
        }
        if member.racing {
            why = why.push(paragraph(lang.t(Key::RacingNote).to_owned()));
        }
        body = body.push(why);

        let open = state.details_open || ctx.advanced;
        let mut details = column![details_toggle(lang, open)].spacing(SPACE_XS);
        if open {
            details = details.push(member_details(ctx, member, members));
        }
        body = body.push(column![divider(), details].spacing(SPACE_MD));
    }
    body.into()
}

/// The numbers behind a member's route.
fn member_details<'a>(ctx: &Ctx<'_>, member: &'a Member, members: &'a [Member]) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let mut list = column![].spacing(0);
    for path in &member.paths {
        list = list.push(path_line(path, members, lang));
    }
    list = list.push(space().height(SPACE_SM));
    list = list.push(tech(lang.t(Key::DetailDirect), direct_text(lang, member.direct)));
    list = list.push(property(
        help(lang.t(Key::TheirRouter), lang.t(Key::RouterHelp)),
        value(lang.t(nat_key(member.nat_strict))),
    ));
    if let Some(ms) = member.server_rtt_ms {
        list = list.push(tech(lang.t(Key::TheirServerPing), format!("{ms} ms")));
    }
    if let Some(loss) = member.quality.loss_pct {
        list = list.push(tech(lang.t(Key::StatLoss), format!("{loss}%")));
    }
    if let Some(jitter) = member.quality.jitter_ms {
        list = list.push(property(
            help(lang.t(Key::StatJitter), lang.t(Key::JitterHelp)),
            value(format!("{jitter} ms")),
        ));
    }
    if let Some(route) = &member.route {
        list = list.push(tech(lang.t(Key::PathChanges), route.recent_switches.to_string()));
        if let Some(secs) = route.since_switch_secs {
            list = list.push(tech(lang.t(Key::OnPathFor), format::span(u64::from(secs))));
        }
        let next = if route.hold_left_secs == 0 {
            lang.t(Key::NextSwitchNow).to_owned()
        } else {
            lang.tf(Key::Seconds, &[("n", &route.hold_left_secs.to_string())])
        };
        list = list.push(property(
            help(lang.t(Key::NextSwitch), lang.t(Key::NextSwitchHelp)),
            value(next),
        ));
    }
    list.into()
}

/// One measured path: its name, its role and its ping, with the score in
/// a tooltip.
fn path_line<'a>(path: &PathInfo, members: &[Member], lang: Lang) -> Element<'a, Msg> {
    let (role, tone) = if path.dead {
        (Key::PathDead, color::DANGER_TEXT)
    } else {
        match path.role {
            PathRole::Main => (Key::RoleInUse, color::SUCCESS),
            PathRole::Copies => (Key::RoleCopies, color::TEXT_2),
            PathRole::Standby => (Key::RoleStandby, color::MUTED),
        }
    };
    let ping = match (path.dead, path.quality.rtt_ms) {
        (false, Some(ms)) => format!("{ms} ms"),
        _ => "\u{2014}".to_owned(),
    };
    let mut figures = Vec::new();
    if let Some(loss) = path.quality.loss_pct {
        figures.push(format!("{} {loss}%", lang.t(Key::StatLoss)));
    }
    if let Some(jitter) = path.quality.jitter_ms {
        figures.push(format!("{} {jitter} ms", lang.t(Key::StatJitter)));
    }
    if let Some(score) = path.score_ms {
        figures.push(format!("{} {score}", lang.t(Key::StatScore)));
    }
    if path.kind == PathKind::Direct
        && let Some(addr) = &path.detail
    {
        figures.push(addr.clone());
    }
    let line = row![
        column![
            text(path_name(lang, path, members))
                .size(TEXT_BASE)
                .color(color::TEXT)
                .wrapping(text::Wrapping::None),
            text(lang.t(role)).size(TEXT_CAPTION).color(tone),
        ]
        .spacing(1)
        .width(Length::Fill),
        text(ping).size(TEXT_BASE).color(color::TEXT_2),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    let item = container(line).padding([5.0, 0.0]).width(Length::Fill);
    if figures.is_empty() {
        item.into()
    } else {
        explain(
            item,
            lang.t(Key::StatScore),
            format!("{}\n{}", figures.join(" \u{b7} "), lang.t(Key::ScoreHelp)),
            Position::Left,
        )
    }
}

/// The panel of this device: its address and its connection to the server.
#[allow(clippy::too_many_lines)]
fn self_panel<'a>(state: &State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let Some(me) = &snapshot.me else {
        return space().into();
    };
    let online = snapshot.status == Status::Connected;
    let line = format!(
        "{} \u{b7} {}",
        lang.t(Key::ThisDevice),
        lang.t(super::shell::status_key(snapshot.status))
    );
    let mut body = column![panel_header(&me.name, online, line)].spacing(SPACE_LG);

    let (power_label, power_variant) = match snapshot.status {
        Status::Connected => (Key::PowerDisconnect, Variant::Secondary),
        Status::Connecting => (Key::PowerCancel, Variant::Secondary),
        _ => (Key::PowerConnect, Variant::Primary),
    };
    let busy = ctx.loading(|p| matches!(p, Purpose::Connect | Purpose::Disconnect));
    body = body.push(
        row![
            ui_button(lang.t(power_label))
                .icon(Icon::Power)
                .variant(power_variant)
                .loading_maybe(busy)
                .on_press(Msg::Power),
            ui_button(lang.t(Key::CopyAddress))
                .icon(Icon::Copy)
                .on_press(Msg::Copy(me.address.to_string())),
        ]
        .spacing(6),
    );

    let quality = snapshot.server_quality;
    let mut props = column![property(
        help(lang.t(Key::PropAddress), lang.t(Key::PropAddressHelp)),
        selectable(&me.address.to_string(), TEXT_BASE, true, Msg::Noop),
    )];
    if matches!(snapshot.status, Status::Connected | Status::Connecting) {
        props = props.push(property(
            help(lang.t(Key::ServerLabel), lang.t(Key::QualityTip)),
            ping_value(lang, quality.rtt_ms),
        ));
        if let Some((key, tone)) = stability(quality) {
            props = props.push(property(
                help(lang.t(Key::PropStability), lang.t(Key::PropStabilityHelp)),
                text(lang.t(key)).size(TEXT_BASE).color(tone),
            ));
        }
        if let Some(transport) = snapshot.transport {
            let (key, explanation, tone) = match transport {
                Transport::Udp => (Key::TransportUdp, Key::TransportUdpTip, color::TEXT),
                Transport::Tcp => (Key::TransportTcp, Key::TransportTcpTip, color::WARN),
            };
            props = props.push(property(
                help(lang.t(Key::StatTransport), lang.t(explanation)),
                text(lang.t(key)).size(TEXT_BASE).color(tone),
            ));
        }
        props = props.push(property(
            help(lang.t(Key::YourRouter), lang.t(Key::RouterHelp)),
            text(lang.t(nat_key(snapshot.nat_strict))).size(TEXT_BASE).color(
                if snapshot.nat_strict == Some(true) {
                    color::WARN
                } else {
                    color::TEXT
                },
            ),
        ));
    }
    body = body.push(props);
    body = body.push(paragraph(lang.t(Key::SelfPanelNote).to_owned()));

    let open = state.details_open || ctx.advanced;
    let mut details = column![details_toggle(lang, open)].spacing(SPACE_XS);
    if open {
        let mut list = column![];
        if let Some(loss) = quality.loss_pct {
            list = list.push(tech(lang.t(Key::StatLoss), format!("{loss}%")));
        }
        if let Some(jitter) = quality.jitter_ms {
            list = list.push(property(
                help(lang.t(Key::StatJitter), lang.t(Key::JitterHelp)),
                value(format!("{jitter} ms")),
            ));
        }
        if let Some(addr) = snapshot.public_address {
            list = list.push(stacked(
                help(lang.t(Key::PublicAddress), lang.t(Key::PublicAddressHelp)),
                selectable(&addr.to_string(), TEXT_SMALL, true, Msg::Noop),
            ));
        }
        if let Some(addr) = snapshot.server_address {
            list = list.push(stacked(
                label(lang.t(Key::ServerAddress)),
                selectable(&addr.to_string(), TEXT_SMALL, true, Msg::Noop),
            ));
        }
        details = details.push(list);
    }
    body = body.push(column![divider(), details].spacing(SPACE_MD));
    body.into()
}

/// The text for a router type, once known.
pub(crate) const fn nat_key(strict: Option<bool>) -> Key {
    match strict {
        Some(true) => Key::NatStrict,
        Some(false) => Key::NatEasy,
        None => Key::NatChecking,
    }
}

/// The short name of a kind of path.
const fn kind_key(kind: PathKind) -> Key {
    match kind {
        PathKind::Direct => Key::PathDirect,
        PathKind::Relay => Key::RouteServer,
        PathKind::Shortcut => Key::PathShortcut,
    }
}

/// Why traffic to a member uses its current path, in plain words.
pub(crate) fn reason_text(lang: Lang, route: &RouteInfo) -> String {
    match route.reason {
        RouteReason::Measuring => lang.t(Key::ReasonMeasuring).to_owned(),
        RouteReason::Only => lang.t(Key::ReasonOnly).to_owned(),
        RouteReason::Fastest => lang.t(Key::ReasonFastest).to_owned(),
        RouteReason::Switched => lang.t(Key::ReasonSwitched).to_owned(),
        RouteReason::Replaced => lang.t(Key::ReasonReplaced).to_owned(),
        RouteReason::Confirming { to, count, needed } => lang.tf(
            Key::ReasonConfirming,
            &[
                ("path", lang.t(kind_key(to))),
                ("count", &count.to_string()),
                ("needed", &needed.to_string()),
            ],
        ),
        RouteReason::Holding { to } => lang.tf(
            Key::ReasonHolding,
            &[
                ("path", lang.t(kind_key(to))),
                ("secs", &route.hold_left_secs.to_string()),
            ],
        ),
    }
}

/// The state of the direct connection, in plain words.
pub(crate) fn direct_text(lang: Lang, state: DirectState) -> String {
    match state {
        DirectState::Open => lang.t(Key::DirectOpen).to_owned(),
        DirectState::Punching => lang.t(Key::DirectPunching).to_owned(),
        DirectState::ManyDoors { attempt } => lang.tf(Key::DirectManyDoors, &[("n", &attempt.to_string())]),
        DirectState::Retrying { retry_in_secs, .. } => {
            lang.tf(Key::DirectRetrying, &[("secs", &retry_in_secs.to_string())])
        }
        DirectState::BothStrict => lang.t(Key::DirectBothStrict).to_owned(),
        DirectState::Unavailable => lang.t(Key::DirectUnavailable).to_owned(),
    }
}

/// The name of a path, with the member in the middle for a shortcut.
pub(crate) fn path_name(lang: Lang, path: &PathInfo, members: &[Member]) -> String {
    match path.kind {
        PathKind::Direct => lang.t(Key::PathDirect).to_owned(),
        PathKind::Relay => lang.t(Key::PathRelayLong).to_owned(),
        PathKind::Shortcut => {
            let name = path
                .detail
                .as_deref()
                .and_then(|id| id.parse::<u32>().ok())
                .and_then(|id| members.iter().find(|m| m.node_id == id))
                .map_or("?", |m| m.name.as_str());
            lang.tf(Key::PathVia, &[("name", name)])
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    fn member(port: Option<u16>) -> Member {
        Member {
            node_id: 1,
            name: "Ana".into(),
            address: Ipv4Addr::new(10, 88, 0, 7),
            role: Role::Member,
            online: true,
            last_seen: 0,
            hosting: Some(Hosting {
                game: "Hytale".into(),
                port,
            }),
            path: None,
            quality: LinkQuality::default(),
            server_rtt_ms: None,
            paths: Vec::new(),
            route: None,
            direct: DirectState::default(),
            nat_strict: None,
            racing: false,
            up_to_date: Some(true),
        }
    }

    #[test]
    fn pressing_a_member_selects_it_and_again_shows_this_device() {
        let mut state = State::default();
        state.update(Msg::Select(Some(3)), Status::Connected);
        assert_eq!(state.selected, Some(3));
        state.update(Msg::Select(Some(4)), Status::Connected);
        assert_eq!(state.selected, Some(4));
        state.update(Msg::Select(Some(4)), Status::Connected);
        assert_eq!(state.selected, None);
    }

    #[test]
    fn a_right_click_opens_the_members_menu() {
        let mut state = State::default();
        let at = Point::new(5.0, 6.0);
        assert_eq!(
            state.update(Msg::Menu(at, 9), Status::Connected),
            Some(Action::OpenMenu(at, MenuTarget::Member(9)))
        );
    }

    #[test]
    fn route_reasons_are_spelled_out() {
        let route = RouteInfo {
            reason: RouteReason::Holding { to: PathKind::Direct },
            hold_left_secs: 18,
            recent_switches: 1,
            since_switch_secs: Some(12),
        };
        assert_eq!(
            reason_text(Lang::En, &route),
            "Direct is faster. Switching in 18 s, so the connection does not jump back and forth."
        );
        assert_eq!(
            direct_text(
                Lang::En,
                DirectState::Retrying {
                    attempts: 2,
                    retry_in_secs: 25
                }
            ),
            "Not open. Next try in 25 s"
        );
    }

    #[test]
    fn stability_follows_loss_and_jitter() {
        let quality = |loss, jitter| LinkQuality {
            rtt_ms: Some(20),
            loss_pct: loss,
            jitter_ms: jitter,
        };
        assert_eq!(stability(quality(None, None)), None);
        assert_eq!(
            stability(quality(Some(0), Some(2))).map(|s| s.0),
            Some(Key::StabilityExcellent)
        );
        assert_eq!(
            stability(quality(Some(1), Some(2))).map(|s| s.0),
            Some(Key::StabilityGood)
        );
        assert_eq!(
            stability(quality(Some(0), Some(40))).map(|s| s.0),
            Some(Key::StabilityPoor)
        );
    }

    #[test]
    fn copy_text_includes_the_hosted_port() {
        assert_eq!(copy_text(&member(Some(5520))), "10.88.0.7:5520");
        assert_eq!(copy_text(&member(None)), "10.88.0.7");
    }

    #[test]
    fn power_button_toggles_by_status() {
        let sent = |status| match power_action(status) {
            Some(Action::Send(command, _)) => Some(command),
            _ => None,
        };
        assert_eq!(sent(Status::Disconnected), Some(RequestKind::Connect));
        assert_eq!(sent(Status::Connected), Some(RequestKind::Disconnect));
        assert_eq!(sent(Status::Connecting), Some(RequestKind::Disconnect));
        assert_eq!(sent(Status::NotJoined), None);
    }

    #[test]
    fn announcing_validates_and_resets_the_form() {
        let mut state = State::default();
        state.update(Msg::OpenForm, Status::Connected);
        assert_eq!(state.update(Msg::Announce, Status::Connected), None);
        assert_eq!(state.error, Some(Key::ErrGameEmpty));

        state.update(Msg::Game("Hytale".into()), Status::Connected);
        state.update(Msg::Port("55x20".into()), Status::Connected);
        let action = state.update(Msg::Announce, Status::Connected);
        assert_eq!(
            action,
            Some(set_hosting(Some(Hosting {
                game: "Hytale".into(),
                port: Some(5520)
            })))
        );
        assert!(!state.form_open);
    }
}
