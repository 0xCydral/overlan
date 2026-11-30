//! The main view: this device, hosting and the member list.

use iced::widget::{column, container, row, space};
use iced::{Alignment, Element, Length, Padding};
use overlan_ipc::{Hosting, Member, PathKind, RequestKind, Role, Snapshot, Status, Transport};
use overlan_ui::icon::Icon;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{SPACE_MD, SPACE_SM, SPACE_XS};
use overlan_ui::widget::button::{Size, Variant, button};
use overlan_ui::widget::copy::{CHIP_PADDING_X, copy_chip};
use overlan_ui::widget::input::field;
use overlan_ui::widget::member::member_row;
use overlan_ui::widget::power::{self, power_button};
use overlan_ui::widget::section::{divider, list_title};
use overlan_ui::widget::skeleton::skeleton;
use overlan_ui::widget::status::{Dot, Quality};
use overlan_ui::widget::tag::{Tone, tag};
use overlan_ui::widget::text::{caption, muted, strong};
use overlan_ui::widget::tooltip::{Position, tip};

use super::{Ctx, empty_state, page};
use crate::action::{Action, Purpose};
use crate::format;
use crate::i18n::{Key, Lang};
use crate::roster;
use crate::validate;

/// The hosting form, collapsed until the user opens it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct State {
    form_open: bool,
    game: String,
    port: String,
    error: Option<Key>,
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
                *self = Self::default();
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
                    *self = Self::default();
                    Some(set_hosting(Some(hosting)))
                }
                Err(key) => {
                    self.error = Some(key);
                    None
                }
            },
            Msg::StopHosting => Some(set_hosting(None)),
        }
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
        members_panel(ctx, snapshot),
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

/// Latency, loss and transport to the server.
fn quality_row<'a>(ctx: &Ctx<'_>, snapshot: &Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let quality = snapshot.server_quality;

    let ping: Element<'a, Msg> = match quality.rtt_ms {
        Some(ms) => caption(format!("{ms} ms"))
            .color(Quality::from_ping_ms(ms).color())
            .into(),
        None => caption(lang.t(Key::Measuring)).into(),
    };
    let mut figures = row![caption(lang.t(Key::ServerLabel)), ping]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center);
    if let Some(loss) = quality.loss_pct {
        let tone = if loss == 0 { color::MUTED } else { color::WARN };
        figures = figures.push(caption(lang.tf(Key::LossValue, &[("pct", &loss.to_string())])).color(tone));
    }

    let mut line = row![
        tip(figures, lang.t(Key::QualityTip), Position::Bottom),
        space::horizontal()
    ]
    .align_y(Alignment::Center);
    if let Some(transport) = snapshot.transport {
        let (label, text, tone) = match transport {
            Transport::Udp => (Key::TransportUdp, Key::TransportUdpTip, Tone::Neutral),
            Transport::Tcp => (Key::TransportTcp, Key::TransportTcpTip, Tone::Warn),
        };
        line = line.push(tip(tag(lang.t(label), tone), lang.t(text), Position::Left));
    }
    line.into()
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

fn members_panel<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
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
            .push(member_list(&online, lang, now));
    }
    if !offline.is_empty() {
        panel = panel
            .push(list_title(lang.t(Key::MembersOffline), offline.len()))
            .push(member_list(&offline, lang, now));
    }
    panel.into()
}

fn member_list<'a>(members: &[&'a Member], lang: Lang, now: u64) -> Element<'a, Msg> {
    column(members.iter().map(|member| member_item(member, lang, now)))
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

fn member_item(member: &Member, lang: Lang, now: u64) -> Element<'_, Msg> {
    let mut row = member_row(member.name.as_str())
        .ip(member.address.to_string())
        .on_press(Msg::Copy(copy_text(member)));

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
        if let Some(port) = hosting.port {
            row = row.port(port);
        }
    }
    row.into()
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use overlan_ipc::Quality as LinkQuality;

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
        }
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
