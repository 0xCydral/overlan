//! The main view: this device, hosting and the member list.

use iced::widget::{column, container, row, space};
use iced::{Alignment, Element, Length, Padding};
use overlan_ipc::{
    DirectState, Hosting, Member, PathInfo, PathKind, PathRole, Quality as LinkQuality, RequestKind, Role,
    RouteInfo, RouteReason, Snapshot, Status, Transport,
};
use overlan_ui::icon::Icon;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::color;
use overlan_ui::theme::font;
use overlan_ui::theme::metrics::{SPACE_MD, SPACE_SM, SPACE_XS, TEXT_CAPTION, TEXT_SMALL};
use overlan_ui::widget::button::{Size, Variant, button};
use overlan_ui::widget::copy::{CHIP_PADDING_X, copy_chip};
use overlan_ui::widget::input::field;
use overlan_ui::widget::member::member_row;
use overlan_ui::widget::power::{self, power_button};
use overlan_ui::widget::section::{divider, key_value, key_value_mono, key_value_with, list_title};
use overlan_ui::widget::skeleton::skeleton;
use overlan_ui::widget::status::{Dot, Quality};
use overlan_ui::widget::tag::{Tone, tag};
use overlan_ui::widget::text::{caption, muted, secondary, strong};
use overlan_ui::widget::tooltip::{Position, tip};

use super::{Ctx, empty_state, page};
use crate::action::{Action, Purpose};
use crate::format;
use crate::i18n::{Key, Lang};
use crate::roster;
use crate::validate;

/// The hosting form, collapsed until the user opens it, and the member
/// whose connection details are open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct State {
    form_open: bool,
    game: String,
    port: String,
    error: Option<Key>,
    open: Option<u32>,
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Power,
    Copy(String),
    OpenForm,
    CloseForm,
    Game(String),
    Port(String),
    Announce,
    StopHosting,
    Toggle(u32),
    /// Join the member's Overlan Play game.
    Join(std::net::IpAddr),
}

impl State {
    pub(crate) fn update(&mut self, msg: Msg, status: Status) -> Option<Action> {
        match msg {
            Msg::Power => power_action(status),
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
            Msg::Toggle(node) => {
                self.open = (self.open != Some(node)).then_some(node);
                None
            }
        }
    }

    fn reset_form(&mut self) {
        *self = Self {
            open: self.open,
            ..Self::default()
        };
    }
}

fn set_hosting(hosting: Option<Hosting>) -> Action {
    Action::Send(RequestKind::SetHosting { hosting }, Purpose::SetHosting)
}

/// What the power button does in `status`.
fn power_action(status: Status) -> Option<Action> {
    match status {
        Status::Connected | Status::Connecting => {
            Some(Action::Send(RequestKind::Disconnect, Purpose::Disconnect))
        }
        Status::Disconnected => Some(Action::Send(RequestKind::Connect, Purpose::Connect)),
        Status::NotJoined | Status::Joining | Status::Removed => None,
    }
}

/// The page of the members tab.
pub(crate) fn view<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    page(vec![
        self_card(ctx, snapshot),
        hosting_panel(state, ctx, snapshot),
        members_panel(state, ctx, snapshot),
    ])
}

fn self_card<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let (state, label) = match snapshot.status {
        Status::Connected => (power::State::On, Key::PowerDisconnect),
        Status::Connecting => (power::State::Connecting, Key::PowerCancel),
        _ => (power::State::Off, Key::PowerConnect),
    };
    let power = tip(
        power_button(state, ctx.seconds, Msg::Power),
        lang.t(label),
        Position::Bottom,
    );

    let identity: Element<'a, Msg> = match &snapshot.me {
        Some(me) => {
            let mut name = row![strong(me.name.as_str()).size(15)]
                .spacing(SPACE_SM)
                .align_y(Alignment::Center);
            if me.role == Role::Owner {
                name = name.push(tag(lang.t(Key::RoleOwner), Tone::Accent));
            }
            column![
                container(name)
                    .clip(true)
                    .padding(Padding::ZERO.left(CHIP_PADDING_X)),
                copy_chip(
                    me.address.to_string(),
                    lang.t(Key::CopyAddress),
                    Msg::Copy(me.address.to_string())
                ),
            ]
            .spacing(SPACE_XS)
            .into()
        }
        None => strong(lang.t(status_key(snapshot.status))).size(15).into(),
    };

    let mut card = column![row![power, identity].spacing(14).align_y(Alignment::Center)].spacing(SPACE_MD);
    if matches!(snapshot.status, Status::Connected | Status::Connecting) {
        card = card.push(divider()).push(quality_row(ctx, snapshot));
    }

    container(card)
        .padding(14)
        .width(Length::Fill)
        .style(shapes::panel)
        .into()
}

/// The text describing a status.
pub(crate) const fn status_key(status: Status) -> Key {
    match status {
        Status::Connected => Key::StatusOnline,
        Status::Connecting | Status::Joining => Key::StatusConnecting,
        Status::Disconnected | Status::NotJoined | Status::Removed => Key::StatusOffline,
    }
}

/// A labelled figure in the device card.
fn stat<'a>(label: &str, value: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
    column![caption(label.to_owned()), value.into()]
        .spacing(3)
        .width(Length::Fill)
        .into()
}

/// A figure value in the device card's type.
fn figure<'a>(text: impl Into<String>, tone: iced::Color) -> Element<'a, Msg> {
    iced::widget::text(text.into())
        .size(TEXT_SMALL + 0.5)
        .font(font::SEMIBOLD)
        .color(tone)
        .into()
}

/// Latency, loss and transport to the server, as three figures; the
/// advanced view adds jitter, router type and addresses.
fn quality_row<'a>(ctx: &Ctx<'_>, snapshot: &Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let quality = snapshot.server_quality;

    let ping = match quality.rtt_ms {
        Some(ms) => figure(format!("{ms} ms"), Quality::from_ping_ms(ms).color()),
        None => figure(lang.t(Key::Measuring), color::MUTED),
    };
    let loss = match quality.loss_pct {
        Some(pct) => figure(
            format!("{pct}%"),
            if pct == 0 { color::TEXT } else { color::WARN },
        ),
        None => figure("{2014}", color::MUTED),
    };
    let transport: Element<'a, Msg> = match snapshot.transport {
        Some(transport) => {
            let (label, text, tone) = match transport {
                Transport::Udp => (Key::TransportUdp, Key::TransportUdpTip, color::TEXT),
                Transport::Tcp => (Key::TransportTcp, Key::TransportTcpTip, color::WARN),
            };
            tip(figure(lang.t(label), tone), lang.t(text), Position::Bottom)
        }
        None => figure("{2014}", color::MUTED),
    };
    let first = row![
        tip(
            stat(lang.t(Key::ServerLabel), ping),
            lang.t(Key::QualityTip),
            Position::Bottom
        ),
        stat(lang.t(Key::StatLoss), loss),
        stat(lang.t(Key::StatTransport), transport),
    ]
    .spacing(SPACE_MD);
    if !ctx.advanced {
        return first.into();
    }

    let jitter = quality.jitter_ms.map_or_else(
        || figure("{2014}", color::MUTED),
        |ms| figure(format!("{ms} ms"), color::TEXT),
    );
    let router_tone = if snapshot.nat_strict == Some(true) {
        color::WARN
    } else {
        color::TEXT
    };
    let second = row![
        stat(lang.t(Key::StatJitter), jitter),
        stat(
            lang.t(Key::YourRouter),
            figure(lang.t(nat_key(snapshot.nat_strict)), router_tone)
        ),
        space::horizontal().width(Length::Fill),
    ]
    .spacing(SPACE_MD);
    let mut list = column![first, second].spacing(SPACE_MD);
    let mut addresses = column![].spacing(SPACE_XS);
    if let Some(addr) = snapshot.public_address {
        addresses = addresses.push(key_value_mono(lang.t(Key::PublicAddress), &addr.to_string()));
    }
    if let Some(addr) = snapshot.server_address {
        addresses = addresses.push(key_value_mono(lang.t(Key::ServerAddress), &addr.to_string()));
    }
    if snapshot.public_address.is_some() || snapshot.server_address.is_some() {
        list = list.push(addresses);
    }
    list.into()
}

/// The text for a router type, once known.
pub(crate) const fn nat_key(strict: Option<bool>) -> Key {
    match strict {
        Some(true) => Key::NatStrict,
        Some(false) => Key::NatEasy,
        None => Key::NatChecking,
    }
}

fn hosting_panel<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    if let Some(hosting) = &snapshot.hosting {
        return hosting_active(lang, hosting, snapshot);
    }
    if state.form_open {
        return hosting_form(state, ctx);
    }

    let connected = snapshot.status == Status::Connected;
    let open = button(lang.t(Key::HostCta))
        .icon(Icon::Play)
        .size(Size::Block)
        .on_press_maybe(connected.then_some(Msg::OpenForm));
    let hint = if connected {
        Key::HostCtaTip
    } else {
        Key::HostNeedsConnection
    };
    tip(open, lang.t(hint), Position::Bottom)
}

fn hosting_active<'a>(lang: Lang, hosting: &Hosting, snapshot: &Snapshot) -> Element<'a, Msg> {
    let mut texts = column![strong(lang.tf(Key::HostingNow, &[("game", &hosting.game)]))].spacing(2);
    if let Some(me) = &snapshot.me {
        let address = match hosting.port {
            Some(port) => format!("{}:{port}", me.address),
            None => me.address.to_string(),
        };
        texts = texts.push(caption(lang.tf(Key::HostingShare, &[("address", &address)])));
    }

    let stop = tip(
        button(lang.t(Key::HostStop))
            .size(Size::Small)
            .on_press(Msg::StopHosting),
        lang.t(Key::HostStopTip),
        Position::Left,
    );
    container(
        row![
            Icon::Play.view(12.0, color::SUCCESS),
            container(texts).width(Length::Fill),
            stop
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    )
    .padding(SPACE_MD)
    .width(Length::Fill)
    .style(|_theme| shapes::tinted(color::SUCCESS, overlan_ui::theme::metrics::RADIUS))
    .into()
}

fn hosting_form<'a>(state: &'a State, ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let game = column![
        muted(lang.t(Key::HostGame)),
        field(lang.t(Key::HostGamePlaceholder), &state.game)
            .on_input(Msg::Game)
            .on_submit(Msg::Announce),
    ]
    .spacing(SPACE_XS)
    .width(Length::Fill);
    let port = column![
        muted(lang.t(Key::HostPort)),
        field(lang.t(Key::HostPortPlaceholder), &state.port)
            .on_input(Msg::Port)
            .on_submit(Msg::Announce),
    ]
    .spacing(SPACE_XS)
    .width(Length::Fixed(96.0));

    let feedback = match state.error {
        Some(key) => caption(lang.t(key)).color(color::DANGER_TEXT),
        None => caption(lang.t(Key::HostPortHint)),
    };
    let actions = row![
        space::horizontal(),
        button(lang.t(Key::Cancel)).on_press(Msg::CloseForm),
        button(lang.t(Key::HostAnnounce))
            .variant(Variant::Primary)
            .on_press(Msg::Announce),
    ]
    .spacing(SPACE_SM);

    container(column![row![game, port].spacing(SPACE_SM), feedback, actions].spacing(SPACE_MD))
        .padding(SPACE_MD)
        .width(Length::Fill)
        .style(shapes::panel)
        .into()
}

fn members_panel<'a>(state: &State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let now = format::unix_now();
    let members = roster::sorted(&snapshot.members);
    let (online, offline): (Vec<&Member>, Vec<&Member>) = members.into_iter().partition(|m| m.online);

    let mut panel = column![].spacing(SPACE_SM);

    if snapshot.status == Status::Connecting && online.is_empty() && offline.is_empty() {
        let rows = (0..3).map(|_| skeleton(Length::Fill, 40, ctx.seconds).into());
        return panel.push(column(rows).spacing(6)).into();
    }

    if online.is_empty() {
        let (title, text) = if snapshot.status == Status::Connected {
            (Key::EmptyAloneTitle, Key::EmptyAloneText)
        } else {
            (Key::EmptyOfflineTitle, Key::EmptyOfflineText)
        };
        panel = panel.push(empty_state(lang.t(title), lang.t(text)));
    } else {
        panel = panel
            .push(list_title(lang.t(Key::MembersOnline), online.len()))
            .push(member_list(&online, state, ctx, snapshot, now));
    }
    if !offline.is_empty() {
        panel = panel
            .push(list_title(lang.t(Key::MembersOffline), offline.len()))
            .push(member_list(&offline, state, ctx, snapshot, now));
    }
    panel.into()
}

fn member_list<'a>(
    members: &[&'a Member],
    state: &State,
    ctx: &Ctx<'_>,
    snapshot: &'a Snapshot,
    now: u64,
) -> Element<'a, Msg> {
    column(members.iter().map(|member| {
        let open = member.online && state.open == Some(member.node_id);
        let item = member_item(member, open, ctx.lang, now);
        if open {
            column![item, member_detail(member, &snapshot.members, ctx)]
                .spacing(SPACE_XS)
                .into()
        } else {
            item
        }
    }))
    .spacing(2)
    .into()
}

/// The text copied when a member row is pressed: the address, with the port
/// of the game they host when there is one.
fn copy_text(member: &Member) -> String {
    match member.hosting.as_ref().and_then(|hosting| hosting.port) {
        Some(port) => format!("{}:{port}", member.address),
        None => member.address.to_string(),
    }
}

fn member_item(member: &Member, open: bool, lang: Lang, now: u64) -> Element<'_, Msg> {
    let mut row = member_row(member.name.as_str()).ip(member.address.to_string());
    // Online members open their connection details; the address is copied
    // from there. Offline ones copy the address directly.
    row = if member.online {
        row.disclosure(open)
            .selected(open)
            .on_press(Msg::Toggle(member.node_id))
    } else {
        row.on_press(Msg::Copy(copy_text(member)))
    };

    if member.online {
        row = match member.quality.rtt_ms {
            Some(ms) => row.ping(ms),
            None => row.status(Dot::Connecting),
        };
        if let Some(kind) = member.path {
            let (label, text, tone) = match kind {
                PathKind::Direct => (Key::PathDirect, Key::PathDirectTip, Tone::Accent),
                PathKind::Relay => (Key::PathRelay, Key::PathRelayTip, Tone::Neutral),
                PathKind::Shortcut => (Key::PathShortcut, Key::PathShortcutTip, Tone::Accent),
            };
            row = row.path(lang.t(label), lang.t(text), tone);
        }
    } else {
        let ago = format::ago(lang, now, member.last_seen);
        row = row
            .status(Dot::Offline)
            .note(lang.tf(Key::LastSeen, &[("ago", &ago)]));
    }
    if let Some(hosting) = &member.hosting {
        row = row.game(hosting.game.as_str());
        // An Overlan Play room is joined with a button, not an address.
        if let Some(port) = hosting.port.filter(|_| !super::play::has_room(member)) {
            row = row.port(port);
        }
    }
    row.into()
}

/// The short name of a kind of path.
const fn kind_key(kind: PathKind) -> Key {
    match kind {
        PathKind::Direct => Key::PathDirect,
        PathKind::Relay => Key::PathRelay,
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

/// Loss, jitter and score of a path, for the advanced view.
fn figures(lang: Lang, quality: LinkQuality, score: Option<u32>) -> String {
    let mut parts = Vec::with_capacity(3);
    if let Some(loss) = quality.loss_pct {
        parts.push(format!("{} {loss}%", lang.t(Key::StatLoss)));
    }
    if let Some(jitter) = quality.jitter_ms {
        parts.push(format!("{} {jitter} ms", lang.t(Key::StatJitter)));
    }
    if let Some(score) = score {
        parts.push(format!("{} {score}", lang.t(Key::StatScore)));
    }
    parts.join(" \u{b7} ")
}

/// One measured path: name, role and ping (plus loss, jitter and score in
/// the advanced view).
fn path_line<'a>(path: &PathInfo, members: &[Member], ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let (role, tone) = if path.dead {
        (Key::PathDead, Tone::Danger)
    } else {
        match path.role {
            PathRole::Main => (Key::RoleInUse, Tone::Success),
            PathRole::Copies => (Key::RoleCopies, Tone::Accent),
            PathRole::Standby => (Key::RoleStandby, Tone::Neutral),
        }
    };
    let ping: Element<'a, Msg> = match (path.dead, path.quality.rtt_ms) {
        (false, Some(ms)) => caption(format!("{ms} ms"))
            .color(Quality::from_ping_ms(ms).color())
            .font(font::MONO)
            .into(),
        _ => caption("\u{2014}").into(),
    };
    let name_color = if path.role == PathRole::Main {
        color::TEXT
    } else {
        color::TEXT_2
    };
    let mut line = column![
        row![
            iced::widget::text(path_name(lang, path, members))
                .size(TEXT_SMALL)
                .color(name_color),
            tag(lang.t(role), tone),
            space::horizontal(),
            ping,
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center)
    ]
    .spacing(2);
    if ctx.advanced {
        if path.kind == PathKind::Direct
            && let Some(addr) = &path.detail
        {
            line = line.push(
                iced::widget::text(addr.clone())
                    .size(TEXT_CAPTION)
                    .font(font::MONO)
                    .color(color::MUTED),
            );
        }
        let extra = figures(lang, path.quality, path.score_ms);
        if !extra.is_empty() {
            line = line.push(caption(extra));
        }
    }
    line.into()
}

/// The open panel under a member: why their path, every measured path,
/// the direct connection and, in the advanced view, the numbers behind
/// the decision.
fn member_detail<'a>(member: &'a Member, members: &'a [Member], ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let mut body = column![].spacing(SPACE_SM);

    if super::play::has_room(member)
        && let Some(hosting) = &member.hosting
    {
        body = body.push(
            button(lang.tf(Key::PlayJoinGame, &[("game", &hosting.game)]))
                .variant(Variant::Primary)
                .icon(Icon::Gamepad)
                .on_press(Msg::Join(std::net::IpAddr::V4(member.address))),
        );
    }

    if let Some(route) = &member.route {
        body = body.push(
            secondary(reason_text(lang, route))
                .size(TEXT_SMALL)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        );
    }
    if member.racing {
        body = body.push(
            caption(lang.t(Key::RacingNote))
                .width(Length::Fill)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        );
    }

    if !member.paths.is_empty() {
        let mut paths = column![muted(lang.t(Key::DetailPaths)).size(TEXT_CAPTION)].spacing(6);
        for path in &member.paths {
            paths = paths.push(path_line(path, members, ctx));
        }
        body = body.push(divider()).push(paths);
    }

    let mut facts = column![key_value(
        lang.t(Key::DetailDirect),
        &direct_text(lang, member.direct)
    )]
    .spacing(SPACE_XS);
    if ctx.advanced {
        facts = facts.push(key_value(
            lang.t(Key::TheirRouter),
            lang.t(nat_key(member.nat_strict)),
        ));
        if let Some(ms) = member.server_rtt_ms {
            facts = facts.push(key_value(lang.t(Key::TheirServerPing), &format!("{ms} ms")));
        }
        if let Some(route) = &member.route {
            facts = facts.push(key_value(
                lang.t(Key::PathChanges),
                &route.recent_switches.to_string(),
            ));
            if let Some(secs) = route.since_switch_secs {
                facts = facts.push(key_value(lang.t(Key::OnPathFor), &format::span(u64::from(secs))));
            }
            let next = if route.hold_left_secs == 0 {
                lang.t(Key::NextSwitchNow).to_owned()
            } else {
                lang.tf(Key::Seconds, &[("n", &route.hold_left_secs.to_string())])
            };
            facts = facts.push(key_value(lang.t(Key::NextSwitch), &next));
        }
    }
    match member.up_to_date {
        Some(false) => {
            let app = tip(
                tag(lang.t(Key::AppOlder), Tone::Warn),
                lang.t(Key::AppOlderTip),
                Position::Left,
            );
            facts = facts.push(key_value_with(lang.t(Key::TheirApp), app));
        }
        Some(true) if ctx.advanced => {
            facts = facts.push(key_value_with(
                lang.t(Key::TheirApp),
                tag(lang.t(Key::AppCurrent), Tone::Neutral),
            ));
        }
        _ => {}
    }
    if member.route.is_some() || !member.paths.is_empty() {
        body = body.push(divider());
    }
    body = body.push(facts);

    body = body.push(
        row![
            space::horizontal(),
            copy_chip(
                copy_text(member),
                lang.t(Key::CopyAddress),
                Msg::Copy(copy_text(member))
            )
        ]
        .align_y(Alignment::Center),
    );

    container(body)
        .padding([SPACE_MD, SPACE_MD])
        .width(Length::Fill)
        .style(shapes::panel)
        .into()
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
    fn pressing_a_member_opens_and_closes_its_details() {
        let mut state = State::default();
        state.update(Msg::Toggle(3), Status::Connected);
        assert_eq!(state.open, Some(3));
        state.update(Msg::Toggle(4), Status::Connected);
        assert_eq!(state.open, Some(4));
        // Closing the hosting form keeps the open member.
        state.update(Msg::OpenForm, Status::Connected);
        state.update(Msg::CloseForm, Status::Connected);
        assert_eq!(state.open, Some(4));
        state.update(Msg::Toggle(4), Status::Connected);
        assert_eq!(state.open, None);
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
        let confirming = RouteInfo {
            reason: RouteReason::Confirming {
                to: PathKind::Relay,
                count: 2,
                needed: 5,
            },
            ..route
        };
        assert_eq!(
            reason_text(Lang::En, &confirming),
            "Relay looks faster. Confirming: 2 of 5 checks."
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
        assert_eq!(sent(Status::Removed), None);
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
        assert_eq!(state, State::default());
    }

    #[test]
    fn stopping_clears_the_announcement() {
        let mut state = State::default();
        assert_eq!(
            state.update(Msg::StopHosting, Status::Connected),
            Some(set_hosting(None))
        );
    }
}
