//! Members: who is in the network and how each one is reached.
//!
//! The page starts with this device's own connection, then a table of
//! everyone. Pressing a member opens their own page (with a back button)
//! where the connection is drawn rather than described, and the numbers
//! behind it sit under "Technical details". Every term that is not obvious
//! explains itself on hover.

use iced::widget::{column, container, row, space, stack, text};
use iced::{Alignment, Element, Length, Rectangle};
use overlan_ipc::{
    DirectState, Hosting, Member, PathChoice, PathInfo, PathKind, PathNote, PathRole, Quality as LinkQuality,
    RequestKind, Role, RouteInfo, RouteReason, Snapshot, Status, Transport, TransportChoice,
};
use overlan_ui::icon::Icon;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM, TEXT_BASE, TEXT_SMALL, TEXT_TITLE};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::avatar::{Presence, avatar};
use overlan_ui::widget::button::{Variant, button as ui_button};
use overlan_ui::widget::field::selectable;
use overlan_ui::widget::input::field;
use overlan_ui::widget::kit::{
    Stat, Tone, back_button, bordered, column_name, page_header, pill, section_title, stat_label, stat_strip,
    stat_value, table_frame, table_header,
};
use overlan_ui::widget::list::list_row;
use overlan_ui::widget::menu::{more_button, right_click};
use overlan_ui::widget::property::{help, label, property, value};
use overlan_ui::widget::section::divider;
use overlan_ui::widget::skeleton::skeleton;
use overlan_ui::widget::status::Quality;
use overlan_ui::widget::text::ellipsize;
use overlan_ui::widget::tooltip::{Position, explain_with};

use super::shell::{centered_page, status_key};
use super::{Ctx, empty_state};
use crate::action::{Action, MenuTarget, Purpose, Tab};
use crate::format;
use crate::i18n::{Key, Lang};
use crate::roster;
use crate::validate;

/// The open member and the "announce a game" form.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct State {
    /// The member whose page is open; `None` shows the list.
    selected: Option<u32>,
    form_open: bool,
    game: String,
    port: String,
    error: Option<Key>,
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    /// Open a member's page, or go back to the list.
    Select(Option<u32>),
    Menu(Rectangle, u32),
    Copy(String),
    OpenForm,
    CloseForm,
    Game(String),
    Port(String),
    Announce,
    StopHosting,
    /// Join the member's Overlan Play game.
    Join(std::net::IpAddr),
    /// Start a chat message to them.
    Mention(String),
    Invite,
    /// Connect this device to the network.
    Connect,
    Noop,
}

impl State {
    /// The member whose page is open.
    pub(crate) fn selected(&self) -> Option<u32> {
        self.selected
    }

    /// Opens `node`'s page, or the list with `None`.
    pub(crate) fn select(&mut self, node: Option<u32>) {
        self.selected = node;
    }

    pub(crate) fn update(&mut self, msg: Msg) -> Option<Action> {
        match msg {
            Msg::Select(node) => {
                self.selected = node;
                None
            }
            Msg::Menu(at, node) => Some(Action::OpenMenu(at, MenuTarget::Member(node))),
            Msg::Copy(text) => Some(Action::Copy(text)),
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
            Msg::Mention(name) => Some(Action::Mention(name)),
            Msg::Invite => Some(Action::Navigate(Tab::Manage)),
            Msg::Connect => Some(Action::Send(RequestKind::Connect, Purpose::Connect)),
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

/// The text copied for a member: the address, with the port of the game
/// they host when there is one.
pub(crate) fn copy_text(member: &Member) -> String {
    match member.hosting.as_ref().and_then(|hosting| hosting.port) {
        Some(port) if !super::play::has_room(member) => format!("{}:{port}", member.address),
        _ => member.address.to_string(),
    }
}

/// The page: a member's page when one is open, otherwise the list.
pub(crate) fn view<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    match state
        .selected
        .and_then(|node| snapshot.members.iter().find(|m| m.node_id == node))
    {
        Some(member) => member_page(
            ctx,
            snapshot.me.as_ref().map_or("?", |me| me.name.as_str()),
            member,
            &snapshot.members,
            snapshot.connection.unwrap_or_default().path,
        ),
        None => list_page(state, ctx, snapshot),
    }
}

// ----- the list ------------------------------------------------------------

fn list_page<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let owner = snapshot.me.as_ref().is_some_and(|me| me.role == Role::Owner);
    let connected = snapshot.status == Status::Connected;
    let online = snapshot.members.iter().filter(|m| m.online).count();

    let mut actions: Vec<Element<'a, Msg>> = Vec::new();
    if snapshot.hosting.is_none() && !state.form_open {
        actions.push(explain_with(
            ui_button(lang.t(Key::HostCta))
                .icon(Icon::Play)
                .on_press_maybe(connected.then_some(Msg::OpenForm)),
            Some(Icon::Play),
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
                .variant(Variant::Primary)
                .on_press(Msg::Invite)
                .into(),
        );
    }

    let summary = if snapshot.members.is_empty() {
        lang.t(Key::MembersSummaryAlone).to_owned()
    } else {
        lang.tf(
            Key::MembersSummary,
            &[
                ("online", &online.to_string()),
                ("total", &snapshot.members.len().to_string()),
            ],
        )
    };
    let mut blocks = vec![page_header(lang.t(Key::NavMembers), summary, actions)];
    if let Some(hosting) = &snapshot.hosting {
        blocks.push(hosting_card(lang, hosting, snapshot));
    } else if state.form_open {
        blocks.push(hosting_form(state, lang));
    }
    blocks.push(
        column![
            section_title(lang.t(Key::YourConnection)),
            self_strip(ctx, snapshot)
        ]
        .spacing(12)
        .into(),
    );
    blocks.push(
        column![
            section_title(lang.t(Key::MembersTitle)),
            member_table(ctx, snapshot)
        ]
        .spacing(12)
        .into(),
    );
    centered_page(blocks)
}

/// A label with its help mark, for a stat.
fn stat_help<'a>(label: &str, explanation: &str) -> Element<'a, Msg> {
    help(label.to_owned(), explanation.to_owned())
}

/// This device's connection, as a strip of big values.
fn self_strip<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let Some(me) = &snapshot.me else {
        return space().into();
    };
    let quality = snapshot.server_quality;
    let mut stats = vec![
        Stat {
            label: stat_label(lang.t(Key::ColumnStatus)),
            value: container(pill(
                match snapshot.status {
                    Status::Connected => Tone::Success,
                    Status::Connecting | Status::Joining => Tone::Warn,
                    _ => Tone::Neutral,
                },
                lang.t(status_key(snapshot.status)),
                true,
            ))
            .padding([2.0, 0.0])
            .into(),
        },
        Stat {
            label: stat_help(lang.t(Key::PropAddress), lang.t(Key::PropAddressHelp)),
            value: selectable(&me.address.to_string(), 17.0, true, Msg::Noop).into(),
        },
    ];
    if matches!(snapshot.status, Status::Connected | Status::Connecting) {
        // While reconnecting the last ping is stale: the server is not
        // answering, so no number is shown.
        let ping = if snapshot.status == Status::Connected {
            ping_big(lang, quality.rtt_ms)
        } else {
            stat_value("\u{2014}", color::MUTED)
        };
        stats.push(Stat {
            label: stat_help(lang.t(Key::ServerLabel), lang.t(Key::QualityTip)),
            value: ping,
        });
        if let Some(transport) = snapshot.transport {
            let tcp_chosen = snapshot
                .connection
                .is_some_and(|c| c.transport == TransportChoice::Tcp);
            let (key, explanation, tone) = match transport {
                Transport::Udp => (Key::TransportUdp, Key::TransportUdpTip, color::TEXT),
                Transport::Tcp if tcp_chosen => {
                    (Key::TransportTcpChosen, Key::TransportTcpChosenTip, color::TEXT)
                }
                Transport::Tcp => (Key::TransportTcp, Key::TransportTcpTip, color::WARN),
            };
            stats.push(Stat {
                label: stat_help(lang.t(Key::StatTransport), lang.t(explanation)),
                value: stat_value(lang.t(key), tone),
            });
        }
        let strict = snapshot.nat_strict == Some(true);
        stats.push(Stat {
            label: stat_help(lang.t(Key::YourRouter), lang.t(Key::RouterHelp)),
            value: stat_value(
                lang.t(nat_key(snapshot.nat_strict)),
                if strict { color::WARN } else { color::TEXT },
            ),
        });
    }
    stat_strip(stats)
}

/// A ping as a big colored value with its bars.
fn ping_big<'a>(lang: Lang, ms: Option<u32>) -> Element<'a, Msg> {
    match ms {
        Some(ms) => row![
            stat_value(format!("{ms} ms"), Quality::from_ping_ms(ms).color()),
            overlan_ui::widget::ping::meter(ms, 44.0)
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into(),
        None => stat_value(lang.t(Key::Measuring), color::TEXT_2),
    }
}

/// The game this device announces, with the address friends use.
fn hosting_card<'a>(lang: Lang, hosting: &Hosting, snapshot: &Snapshot) -> Element<'a, Msg> {
    let address = snapshot.me.as_ref().map(|me| match hosting.port {
        Some(port) => format!("{}:{port}", me.address),
        None => me.address.to_string(),
    });
    // The address right after "friends connect to", as one sentence.
    let mut share = row![
        text(lang.t(Key::HostingShareShort))
            .size(TEXT_SMALL)
            .color(color::TEXT_2)
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    if let Some(address) = address {
        share = share.push(selectable(&address, TEXT_SMALL, true, Msg::Noop));
    }
    let line = row![
        overlan_ui::widget::kit::icon_box(Icon::Play, 40.0),
        column![
            text(lang.tf(Key::HostingNow, &[("game", &hosting.game)]))
                .size(TEXT_BASE)
                .font(font::SEMIBOLD)
                .color(color::TEXT),
            share,
        ]
        .spacing(4)
        .width(Length::Fill),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center)
    .push(ui_button(lang.t(Key::HostStop)).on_press(Msg::StopHosting));
    bordered(container(line).padding([14.0, 16.0])).into()
}

/// The form that announces a game played over the network.
fn hosting_form(state: &State, lang: Lang) -> Element<'_, Msg> {
    let feedback = match state.error {
        Some(key) => text(lang.t(key)).size(TEXT_SMALL).color(color::DANGER_TEXT),
        None => text(lang.t(Key::HostPortHint))
            .size(TEXT_SMALL)
            .color(color::TEXT_2),
    };
    let fields = row![
        field(lang.t(Key::HostGamePlaceholder), &state.game)
            .on_input(Msg::Game)
            .on_submit(Msg::Announce)
            .width(Length::FillPortion(3)),
        field(lang.t(Key::HostPortPlaceholder), &state.port)
            .on_input(Msg::Port)
            .on_submit(Msg::Announce)
            .width(Length::Fixed(130.0)),
        ui_button(lang.t(Key::Cancel))
            .variant(Variant::Ghost)
            .on_press(Msg::CloseForm),
        ui_button(lang.t(Key::HostAnnounce))
            .variant(Variant::Primary)
            .on_press(Msg::Announce),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    bordered(
        container(
            column![
                text(lang.t(Key::HostCta))
                    .size(TEXT_BASE)
                    .font(font::SEMIBOLD)
                    .color(color::TEXT),
                fields,
                feedback
            ]
            .spacing(10),
        )
        .padding([16.0, 16.0]),
    )
    .into()
}

/// Widths of the fixed columns of the member table.
const STATUS_WIDTH: f32 = 170.0;
const PING_WIDTH: f32 = 110.0;
const ROUTE_WIDTH: f32 = 130.0;
const ADDRESS_WIDTH: f32 = 120.0;
const END_WIDTH: f32 = 20.0;
/// The most characters of a name or game shown in a cell of the table:
/// wide enough for most, cut with an ellipsis rather than clipped.
const CELL_CHARS: usize = 22;

/// Which optional columns fit the window. What friends play stays at every
/// size; the technical route goes first.
#[derive(Debug, Clone, Copy)]
struct Columns {
    route: bool,
    address: bool,
}

impl Columns {
    fn for_width(width: f32) -> Self {
        Self {
            route: width >= 1000.0,
            address: width >= 1150.0,
        }
    }
}

/// The table of members: online first.
fn member_table<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let cols = Columns::for_width(ctx.window.width);
    if snapshot.status == Status::Connecting && snapshot.members.is_empty() {
        let mut rows = column![];
        for _ in 0..4 {
            rows = rows.push(
                list_row(
                    row![
                        skeleton(32, 32, ctx.seconds),
                        skeleton(160, 14, ctx.seconds),
                        space::horizontal(),
                        skeleton(80, 14, ctx.seconds)
                    ]
                    .spacing(SPACE_MD)
                    .align_y(Alignment::Center),
                )
                .view(),
            );
        }
        return table_frame(rows);
    }
    let members = roster::sorted(&snapshot.members);
    if members.is_empty() {
        let (title, body, action) = if snapshot.status == Status::Connected {
            (Key::EmptyAloneTitle, Key::EmptyAloneText, None)
        } else {
            let connecting = ctx.loading(|p| *p == Purpose::Connect);
            let connect = ui_button(lang.t(Key::PowerConnect))
                .icon(Icon::Power)
                .variant(Variant::Primary)
                .loading_maybe(connecting)
                .on_press_maybe(connecting.is_none().then_some(Msg::Connect));
            (
                Key::EmptyOfflineTitle,
                Key::EmptyOfflineText,
                Some(connect.into()),
            )
        };
        return bordered(empty_state(Icon::Users, lang.t(title), lang.t(body), action)).into();
    }

    let mut head = row![
        container(column_name(lang.t(Key::ColumnName))).width(Length::FillPortion(3)),
        container(column_name(lang.t(Key::ColumnStatus))).width(STATUS_WIDTH),
    ]
    .spacing(SPACE_LG)
    .align_y(Alignment::Center);
    head = head.push(container(column_name(lang.t(Key::ColumnActivity))).width(Length::FillPortion(2)));
    let route_head: Element<'a, Msg> = explain_with(
        row![
            column_name(lang.t(Key::ColumnRoute)),
            Icon::Help.view(13.0, color::MUTED)
        ]
        .spacing(5)
        .align_y(Alignment::Center),
        Some(Icon::Route),
        lang.t(Key::ColumnRoute),
        lang.t(Key::RouteHelp),
        Position::Bottom,
    );
    head = head.push(container(column_name(lang.t(Key::ColumnPing))).width(PING_WIDTH));
    if cols.route {
        head = head.push(container(route_head).width(ROUTE_WIDTH));
    }
    if cols.address {
        head = head.push(container(column_name(lang.t(Key::PropAddress))).width(ADDRESS_WIDTH));
    }
    head = head.push(space().width(END_WIDTH));

    let now = format::unix_now();
    let connecting = snapshot.status == Status::Connecting;
    let mut table = column![table_header(head.into())].spacing(2);
    let count = members.len();
    for (position, member) in members.into_iter().enumerate() {
        table = table.push(member_row(
            lang,
            cols,
            member,
            now,
            position + 1 == count,
            connecting,
        ));
    }
    table_frame(table)
}

/// One member: avatar and name, status, activity, ping, route, address.
/// While this device is still connecting, nobody's state is known yet:
/// `connecting` shows that instead of a stale "seen" time.
fn member_row<'a>(
    lang: Lang,
    cols: Columns,
    member: &'a Member,
    now: u64,
    last: bool,
    connecting: bool,
) -> Element<'a, Msg> {
    let node = member.node_id;
    let mut name = row![
        avatar(&member.name, 24.0, member.online),
        text(ellipsize(&member.name, CELL_CHARS))
            .size(TEXT_BASE)
            .font(font::SEMIBOLD)
            .color(if member.online { color::TEXT } else { color::TEXT_2 })
            .wrapping(text::Wrapping::None),
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    if member.role == Role::Owner {
        name = name.push(pill(Tone::Accent, lang.t(Key::RoleOwner), false));
    }

    let status: Element<'a, Msg> = if connecting && !member.online {
        pill(Tone::Neutral, lang.t(Key::StatusConnecting), true)
    } else if member.online {
        pill(Tone::Success, lang.t(Key::StatusOnline), true)
    } else {
        let ago = format::ago(lang, now, member.last_seen);
        pill(Tone::Neutral, lang.tf(Key::LastSeen, &[("ago", &ago)]), true)
    };

    let dash = || -> Element<'a, Msg> { text("\u{2014}").size(TEXT_BASE).color(color::MUTED).into() };
    let ping: Element<'a, Msg> = match (member.online, member.quality.rtt_ms) {
        (true, Some(ms)) => row![
            overlan_ui::widget::ping::meter(ms, 44.0),
            text(format!("{ms} ms"))
                .size(TEXT_BASE)
                .font(font::MEDIUM)
                .color(Quality::from_ping_ms(ms).color()),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into(),
        (true, None) => text(lang.t(Key::Measuring))
            .size(TEXT_SMALL)
            .color(color::TEXT_2)
            .into(),
        _ => dash(),
    };
    let route: Element<'a, Msg> = match (member.online, member.path) {
        (true, Some(kind)) => {
            let (icon, key) = route_look(kind);
            row![
                icon.view(15.0, route_tone(kind)),
                text(lang.t(key)).size(TEXT_BASE).color(color::TEXT_2)
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
        }
        _ => dash(),
    };

    let activity: Element<'a, Msg> = match (&member.hosting, member.online) {
        (Some(hosting), true) => row![
            Icon::Gamepad.view(15.0, color::SUCCESS),
            text(ellipsize(&hosting.game, CELL_CHARS))
                .size(TEXT_BASE)
                .color(color::TEXT)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into(),
        _ => dash(),
    };

    let mut line = row![
        container(name).width(Length::FillPortion(3)).clip(true),
        container(status).width(STATUS_WIDTH),
        container(activity).width(Length::FillPortion(2)).clip(true),
        container(ping).width(PING_WIDTH),
    ]
    .spacing(SPACE_LG)
    .align_y(Alignment::Center);
    if cols.route {
        line = line.push(container(route).width(ROUTE_WIDTH));
    }
    if cols.address {
        line = line.push(
            container(
                text(member.address.to_string())
                    .size(TEXT_SMALL)
                    .font(font::MONO)
                    .color(color::TEXT_2),
            )
            .width(ADDRESS_WIDTH),
        );
    }
    let chevron: Element<'a, Msg> = Icon::ChevronRight.view(16.0, color::MUTED).into();
    line = line.push(container(chevron).width(END_WIDTH));
    let item = list_row(line)
        .divider(!last)
        .height(44.0)
        .on_press(Msg::Select(Some(node)))
        .view();
    right_click(item, move |at| Msg::Menu(at, node)).into()
}

// ----- a member's page ----------------------------------------------------

#[allow(clippy::too_many_lines)]
fn member_page<'a>(
    ctx: &Ctx<'_>,
    me: &str,
    member: &'a Member,
    members: &'a [Member],
    chosen: PathChoice,
) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let node = member.node_id;
    let now = format::unix_now();

    let mut pills = row![].spacing(8).align_y(Alignment::Center);
    pills = pills.push(if member.online {
        pill(Tone::Success, lang.t(Key::StatusOnline), true)
    } else {
        let ago = format::ago(lang, now, member.last_seen);
        pill(Tone::Neutral, lang.tf(Key::LastSeen, &[("ago", &ago)]), true)
    });
    pills = pills.push(pill(
        if member.role == Role::Owner {
            Tone::Accent
        } else {
            Tone::Neutral
        },
        lang.t(match member.role {
            Role::Owner => Key::RoleOwner,
            Role::Member => Key::RoleMember,
        }),
        false,
    ));
    pills = pills.push(selectable(
        &member.address.to_string(),
        TEXT_SMALL,
        true,
        Msg::Noop,
    ));

    let mut actions = row![].spacing(8).align_y(Alignment::Center);
    actions = actions.push(
        ui_button(lang.t(Key::MenuMention))
            .icon(Icon::Chat)
            .on_press(Msg::Mention(member.name.clone())),
    );
    actions = actions.push(
        ui_button(lang.t(Key::CopyAddress))
            .icon(Icon::Copy)
            .on_press(Msg::Copy(copy_text(member))),
    );
    if super::play::has_room(member)
        && let Some(hosting) = &member.hosting
    {
        actions = actions.push(
            ui_button(lang.tf(Key::PlayJoinGame, &[("game", &hosting.game)]))
                .variant(Variant::Primary)
                .icon(Icon::Gamepad)
                .on_press(Msg::Join(std::net::IpAddr::V4(member.address))),
        );
    }
    actions = actions.push(more_button(lang.t(Key::MenuMore), move |at| Msg::Menu(at, node)));

    let head = row![
        avatar(&member.name, 42.0, member.online),
        column![
            text(member.name.as_str())
                .size(TEXT_TITLE)
                .font(font::BOLD)
                .color(color::TEXT),
            pills
        ]
        .spacing(8)
        .width(Length::Fill),
        actions,
    ]
    .spacing(SPACE_LG)
    .align_y(Alignment::Center);

    let mut blocks: Vec<Element<'a, Msg>> = vec![
        back_button(lang.t(Key::NavMembers), Msg::Select(None)),
        head.into(),
    ];

    let version: Element<'a, Msg> = match member.version.as_deref() {
        Some(version) => stat_value(version.to_owned(), version_tone(version)),
        None => stat_value(lang.t(Key::AppUnknown), color::TEXT_2),
    };
    let mut stats = Vec::new();
    if member.online {
        stats.push(Stat {
            label: stat_label(lang.t(Key::ColumnPing)),
            value: ping_big(lang, member.quality.rtt_ms),
        });
        let (stability_text, stability_tone) = stability(member.quality)
            .map_or((lang.t(Key::Measuring), color::TEXT_2), |(key, tone)| {
                (lang.t(key), tone)
            });
        stats.push(Stat {
            label: stat_help(lang.t(Key::PropStability), lang.t(Key::PropStabilityHelp)),
            value: stat_value(stability_text, stability_tone),
        });
        stats.push(Stat {
            label: stat_label(lang.t(Key::StatLoss)),
            value: stat_value(
                member
                    .quality
                    .loss_pct
                    .map_or_else(|| "\u{2014}".to_owned(), |loss| format!("{loss}%")),
                if member.quality.loss_pct.unwrap_or(0) > 0 {
                    color::WARN
                } else {
                    color::TEXT
                },
            ),
        });
    }
    stats.push(Stat {
        label: stat_help(lang.t(Key::TheirApp), lang.t(Key::AppOlderTip)),
        value: version,
    });
    blocks.push(stat_strip(stats));

    if member.online {
        blocks.push(
            column![
                section_title(lang.t(Key::HowYouConnect)),
                route_card(lang, me, member, members, chosen),
            ]
            .spacing(12)
            .into(),
        );
        blocks.push(
            column![
                section_title(lang.t(Key::DetailsTechnical)),
                technical(lang, member, members),
            ]
            .spacing(12)
            .into(),
        );
    } else {
        blocks.push(
            bordered(empty_state(
                Icon::Clock,
                lang.t(Key::MemberOfflineTitle),
                lang.t(Key::MemberOfflineText),
                None,
            ))
            .into(),
        );
    }
    centered_page(blocks)
}

/// A box standing for one end of a connection.
/// This app's version: a member running another one shows in amber.
const OWN_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Green for the same version as this app's, amber for any other: games
/// together need the same one.
fn version_tone(version: &str) -> iced::Color {
    if version == OWN_VERSION {
        color::SUCCESS
    } else {
        color::WARN
    }
}

fn node_box<'a>(name: &str, caption: String) -> Element<'a, Msg> {
    container(
        row![
            avatar(name, 30.0, Presence::Plain),
            column![
                text(name.to_owned())
                    .size(TEXT_BASE)
                    .font(font::SEMIBOLD)
                    .color(color::TEXT)
                    .wrapping(text::Wrapping::None),
                text(caption).size(TEXT_SMALL).color(color::TEXT_2),
            ]
            .spacing(2),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([10.0, 14.0])
    .width(Length::Fixed(190.0))
    .style(|_theme| iced::widget::container::Style {
        background: Some(color::RAISED.into()),
        border: iced::Border {
            color: color::BORDER_STRONG,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..iced::widget::container::Style::default()
    })
    .into()
}

/// A line between the two ends, solid or dashed, with a label in the middle.
fn link_line<'a>(tone: iced::Color, label: String, dashed: bool, icon: Icon) -> Element<'a, Msg> {
    // A backup route is a thinner, fainter line.
    let (thickness, line_tone) = if dashed {
        (1.0, color::with_alpha(tone, 0.45))
    } else {
        (2.0, tone)
    };
    let line: Element<'a, Msg> = container(space())
        .width(Length::Fill)
        .height(thickness)
        .style(move |_theme| shapes::filled(line_tone, 1.0))
        .into();
    let tag = container(
        row![
            icon.view(14.0, tone),
            text(label).size(TEXT_SMALL).font(font::SEMIBOLD).color(tone)
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([4.0, 12.0])
    .style(move |_theme| iced::widget::container::Style {
        background: Some(color::SURFACE.into()),
        border: iced::Border {
            color: color::with_alpha(tone, 0.4),
            width: 1.0,
            radius: 999.0.into(),
        },
        ..iced::widget::container::Style::default()
    });
    stack![
        container(line).height(30).width(Length::Fill).center_y(30),
        container(tag).height(30).width(Length::Fill).center(Length::Fill),
    ]
    .height(30)
    .width(Length::Fill)
    .into()
}

/// How this device reaches the member: the route in use, and the backup
/// that receives a copy, drawn between the two ends.
fn route_card<'a>(
    lang: Lang,
    me: &str,
    member: &'a Member,
    members: &'a [Member],
    chosen: PathChoice,
) -> Element<'a, Msg> {
    let main = member.paths.iter().find(|p| p.role == PathRole::Main && !p.dead);
    let backup = member
        .paths
        .iter()
        .find(|p| p.role == PathRole::Copies && !p.dead);
    let mut lines = column![].spacing(10).width(Length::Fill);
    match (member.path, main) {
        (Some(kind), main) => {
            let (icon, key) = route_look(kind);
            let ping = main
                .and_then(|p| p.quality.rtt_ms)
                .or(member.quality.rtt_ms)
                .map(|ms| format!(" \u{b7} {ms} ms"))
                .unwrap_or_default();
            lines = lines.push(link_line(
                color::SUCCESS,
                format!("{}{ping}", lang.t(key)),
                false,
                icon,
            ));
        }
        (None, _) => {
            lines = lines.push(link_line(
                color::MUTED,
                lang.t(Key::Measuring).to_owned(),
                true,
                Icon::Clock,
            ));
        }
    }
    if let Some(backup) = backup {
        let ping = backup
            .quality
            .rtt_ms
            .map(|ms| format!(" \u{b7} {ms} ms"))
            .unwrap_or_default();
        lines = lines.push(link_line(
            color::TEXT_2,
            format!(
                "{} \u{b7} {}{ping}",
                lang.t(Key::PropBackup),
                path_name(lang, backup, members)
            ),
            true,
            Icon::Server,
        ));
    }
    let diagram = row![
        node_box(me, lang.t(Key::ThisDevice).to_owned()),
        container(lines).width(Length::Fill).padding([0.0, 4.0]),
        node_box(&member.name, member.address.to_string()),
    ]
    .spacing(0)
    .align_y(Alignment::Center);

    let mut why = column![].spacing(6);
    if let Some(note) = member.note {
        why = why.push(reason_line(Icon::Alert, note_text(lang, member, note)));
    } else if chosen != PathChoice::Auto && member.path.is_some() {
        why = why.push(reason_line(Icon::Info, lang.t(Key::PathChosenByYou).to_owned()));
    } else if let Some(route) = &member.route {
        why = why.push(reason_line(Icon::Info, reason_text(lang, route)));
    }
    if member.racing {
        why = why.push(reason_line(Icon::Server, lang.t(Key::RacingNote).to_owned()));
    }
    bordered(container(column![diagram, why].spacing(18)).padding([22.0, 22.0])).into()
}

fn reason_line<'a>(icon: Icon, body: String) -> Element<'a, Msg> {
    row![
        icon.view(15.0, color::TEXT_2),
        text(body)
            .size(TEXT_BASE)
            .color(color::TEXT_2)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill)
    ]
    .spacing(10)
    .align_y(Alignment::Start)
    .into()
}

/// The numbers behind the route, in two bordered columns.
fn technical<'a>(lang: Lang, member: &'a Member, members: &'a [Member]) -> Element<'a, Msg> {
    let mut paths = column![];
    let count = member.paths.len();
    for (index, path) in member.paths.iter().enumerate() {
        paths = paths.push(path_line(path, members, lang));
        if index + 1 < count {
            paths = paths.push(divider());
        }
    }
    let mut facts: Vec<Element<'a, Msg>> = vec![
        property(
            label(lang.t(Key::DetailDirect)),
            value(direct_text(lang, member.direct)),
        ),
        property(
            help(lang.t(Key::TheirRouter), lang.t(Key::RouterHelp)),
            value(lang.t(nat_key(member.nat_strict))),
        ),
    ];
    if let Some(ms) = member.server_rtt_ms {
        facts.push(property(
            label(lang.t(Key::TheirServerPing)),
            value(format!("{ms} ms")),
        ));
    }
    if let Some(jitter) = member.quality.jitter_ms {
        facts.push(property(
            help(lang.t(Key::StatJitter), lang.t(Key::JitterHelp)),
            value(format!("{jitter} ms")),
        ));
    }
    if let Some(route) = &member.route {
        facts.push(property(
            label(lang.t(Key::PathChanges)),
            value(route.recent_switches.to_string()),
        ));
        if let Some(secs) = route.since_switch_secs {
            facts.push(property(
                label(lang.t(Key::OnPathFor)),
                value(format::span(u64::from(secs))),
            ));
        }
        let next = if route.hold_left_secs == 0 {
            lang.t(Key::NextSwitchNow).to_owned()
        } else {
            lang.tf(Key::Seconds, &[("n", &route.hold_left_secs.to_string())])
        };
        facts.push(property(
            help(lang.t(Key::NextSwitch), lang.t(Key::NextSwitchHelp)),
            value(next),
        ));
    }
    // Two columns, filled top to bottom.
    let half = facts.len().div_ceil(2);
    let right_half = facts.split_off(half);
    let facts = row![
        column(facts).width(Length::Fill),
        column(right_half).width(Length::Fill)
    ]
    .spacing(32);
    column![
        bordered(container(paths).padding([2.0, 18.0])),
        bordered(container(facts).padding([6.0, 18.0])),
    ]
    .spacing(12)
    .into()
}

/// One measured path: its name, what it does and its ping.
fn path_line<'a>(path: &PathInfo, members: &[Member], lang: Lang) -> Element<'a, Msg> {
    let (role, tone) = if path.dead {
        (Key::PathDead, Tone::Danger)
    } else {
        match path.role {
            PathRole::Main => (Key::RoleInUse, Tone::Success),
            PathRole::Copies => (Key::RoleCopies, Tone::Accent),
            PathRole::Standby => (Key::RoleStandby, Tone::Neutral),
        }
    };
    let ping = match (path.dead, path.quality.rtt_ms) {
        (false, Some(ms)) => format!("{ms} ms"),
        _ => "\u{2014}".to_owned(),
    };
    let mut detail = Vec::new();
    if let Some(loss) = path.quality.loss_pct {
        detail.push(format!("{} {loss}%", lang.t(Key::StatLoss)));
    }
    if let Some(score) = path.score_ms {
        detail.push(format!("{} {score}", lang.t(Key::StatScore)));
    }
    let (icon, _) = route_look(path.kind);
    let mut name = column![
        text(path_name(lang, path, members))
            .size(TEXT_BASE)
            .font(font::MEDIUM)
            .color(color::TEXT)
    ]
    .spacing(2);
    if !detail.is_empty() {
        name = name.push(
            text(detail.join(" \u{b7} "))
                .size(TEXT_SMALL)
                .color(color::TEXT_2),
        );
    }
    container(
        row![
            icon.view(16.0, color::TEXT_2),
            name.width(Length::Fill),
            pill(tone, lang.t(role), true),
            text(ping)
                .size(TEXT_BASE)
                .font(font::MEDIUM)
                .color(color::TEXT)
                .width(64)
                .align_x(Alignment::End),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .padding([12.0, 0.0])
    .into()
}

/// The icon and short name of a kind of route.
const fn route_look(kind: PathKind) -> (Icon, Key) {
    match kind {
        PathKind::Direct => (Icon::Route, Key::PathDirect),
        PathKind::Relay => (Icon::Server, Key::RouteServer),
        PathKind::Shortcut => (Icon::Link, Key::PathShortcut),
    }
}

/// The color of a route's icon: the direct ones stand out.
const fn route_tone(kind: PathKind) -> iced::Color {
    match kind {
        PathKind::Direct | PathKind::Shortcut => color::ACCENT_TEXT,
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
/// Why the path chosen in the settings is not the one in use with
/// `member`, and what is used instead.
pub(crate) fn note_text(lang: Lang, member: &Member, note: PathNote) -> String {
    let key = match note {
        PathNote::DirectBothStrict => Key::NoteDirectBothStrict,
        PathNote::DirectServerTcp => Key::NoteDirectServerTcp,
        PathNote::DirectNotOpen => Key::NoteDirectNotOpen,
        PathNote::ShortcutUnsupported => Key::NoteShortcutUnsupported,
        PathNote::ShortcutNoMember => Key::NoteShortcutNoMember,
        PathNote::RelayServerDown => Key::NoteRelayServerDown,
    };
    let reason = lang.tf(key, &[("name", &member.name)]);
    let using = member.path.map(|kind| match kind {
        PathKind::Direct => Key::UsingDirect,
        PathKind::Relay => Key::UsingRelay,
        PathKind::Shortcut => Key::UsingShortcut,
    });
    match using {
        Some(using) => format!("{reason} {}", lang.t(using)),
        None => reason,
    }
}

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

    #[test]
    fn another_version_than_this_apps_shows_in_amber() {
        assert_eq!(version_tone(OWN_VERSION), color::SUCCESS);
        assert_eq!(version_tone("0.0.1"), color::WARN);
    }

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
            version: Some("0.14.0".into()),
            note: None,
        }
    }

    #[test]
    fn a_path_that_cannot_be_honoured_says_why_and_what_is_used() {
        let mut akira = member(None);
        akira.name = "Akira".into();
        akira.path = Some(PathKind::Relay);
        assert_eq!(
            note_text(Lang::Es, &akira, PathNote::DirectBothStrict),
            "No se puede conectar directo con Akira: ambos routers son estrictos. Usando el servidor."
        );
        assert_eq!(
            note_text(Lang::En, &akira, PathNote::DirectBothStrict),
            "Can't connect directly with Akira: both routers are strict. Using the server."
        );
        akira.path = None;
        assert!(note_text(Lang::En, &akira, PathNote::ShortcutNoMember).ends_with("directly."));
    }

    #[test]
    fn pressing_a_member_opens_their_page_and_back_closes_it() {
        let mut state = State::default();
        state.update(Msg::Select(Some(3)));
        assert_eq!(state.selected, Some(3));
        state.update(Msg::Select(Some(4)));
        assert_eq!(state.selected, Some(4));
        state.update(Msg::Select(None));
        assert_eq!(state.selected, None);
    }

    #[test]
    fn a_right_click_opens_the_members_menu() {
        let mut state = State::default();
        let at = Rectangle::new(iced::Point::new(5.0, 6.0), iced::Size::ZERO);
        assert_eq!(
            state.update(Msg::Menu(at, 9)),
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
    fn announcing_validates_and_resets_the_form() {
        let mut state = State::default();
        state.update(Msg::OpenForm);
        assert_eq!(state.update(Msg::Announce), None);
        assert_eq!(state.error, Some(Key::ErrGameEmpty));

        state.update(Msg::Game("Hytale".into()));
        state.update(Msg::Port("55x20".into()));
        let action = state.update(Msg::Announce);
        assert_eq!(
            action,
            Some(set_hosting(Some(Hosting {
                game: "Hytale".into(),
                port: Some(5520)
            })))
        );
        assert!(!state.form_open);
    }

    #[test]
    fn the_empty_list_offers_to_connect() {
        assert_eq!(
            State::default().update(Msg::Connect),
            Some(Action::Send(RequestKind::Connect, Purpose::Connect))
        );
    }
}
