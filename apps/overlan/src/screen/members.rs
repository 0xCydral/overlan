//! Members: who is in the network and how each one is reached.
//!
//! The list has this device's own connection and everyone in the network,
//! with the chat under them on a tall window. The inspector is about the
//! chosen person (the first one until another is chosen), or about the room
//! while this device hosts one. In a narrow window the inspector is a page
//! of its own.

mod list;
mod person;
mod room;

use iced::widget::container;
use iced::{Element, Length, Rectangle};
use overlan_ipc::{
    DirectState, Hosting, Member, PathInfo, PathKind, PathNote, Quality as LinkQuality, RequestKind, Role,
    RouteInfo, RouteReason, Snapshot, Status,
};
use overlan_ui::icon::Icon;
use overlan_ui::theme::color;
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::plane::card;
use overlan_ui::widget::section::empty;

use super::shell::{self, Room, Subject};
use super::{Ctx, chat, play};
use crate::action::{Action, MenuTarget, Purpose, Tab};
use crate::app::Message;
use crate::i18n::{Key, Lang};
use crate::roster;
use crate::validate;

/// This app's version: a member running another one shows in amber.
const OWN_VERSION: &str = env!("CARGO_PKG_VERSION");

/// What the inspector is about, and the "announce a game" form.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct State {
    /// The chosen person. `None` is the room while this device hosts one,
    /// and the first person of the list otherwise.
    selected: Option<u32>,
    /// The inspector was opened on purpose: the page itself in a narrow
    /// window, the larger part in a wide one.
    open: bool,
    form_open: bool,
    game: String,
    port: String,
    error: Option<Key>,
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    /// Show someone in the inspector beside the list.
    Select(u32),
    /// Open someone's page.
    Open(u32),
    /// Show the room this device hosts.
    Room,
    /// Go back to the list.
    Back,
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
    /// The chosen person.
    pub(crate) fn selected(&self) -> Option<u32> {
        self.selected
    }

    /// Opens the page of `node`.
    pub(crate) fn open(&mut self, node: u32) {
        self.selected = Some(node);
        self.open = true;
    }

    /// Shows the room this device hosts.
    pub(crate) fn show_room(&mut self) {
        self.selected = None;
        self.open = true;
    }

    /// Back to the list; the chosen person stays chosen.
    pub(crate) fn close(&mut self) {
        self.open = false;
    }

    /// The person chosen left the network: the inspector has nobody to show
    /// but the first one, and a page of theirs has nothing to be about.
    pub(crate) fn prune(&mut self, members: &[Member]) {
        if let Some(node) = self.selected
            && !members.iter().any(|member| member.node_id == node)
        {
            self.selected = None;
            self.open = false;
        }
    }

    /// A room opened or closed: the inspector starts over with what matters
    /// now.
    pub(crate) fn room_changed(&mut self) {
        self.selected = None;
        self.open = false;
    }

    pub(crate) fn update(&mut self, msg: Msg) -> Option<Action> {
        match msg {
            Msg::Select(node) => {
                self.selected = Some(node);
                None
            }
            Msg::Open(node) => {
                self.open(node);
                None
            }
            Msg::Room => {
                self.show_room();
                None
            }
            Msg::Back => {
                self.close();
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

/// The address friends type to join what `member` hosts.
fn hosted_address(member: &Member) -> String {
    match member.hosting.as_ref().and_then(|hosting| hosting.port) {
        Some(port) => format!("{}:{port}", member.address),
        None => member.address.to_string(),
    }
}

/// Everything the page draws from.
#[derive(Clone, Copy)]
pub(crate) struct View<'a> {
    pub(crate) ctx: Ctx<'a>,
    pub(crate) snapshot: &'a Snapshot,
    /// The library, for the covers of what people play.
    pub(crate) library: &'a play::State,
    /// The chat under the list.
    pub(crate) chat: &'a chat::State,
    /// The game running from this app.
    pub(crate) room: Option<Room<'a>>,
}

impl<'a> View<'a> {
    fn is_owner(&self) -> bool {
        self.snapshot.me.as_ref().is_some_and(|me| me.role == Role::Owner)
    }

    /// Everyone online.
    fn online(&self) -> impl Iterator<Item = &'a Member> + use<'a> {
        self.snapshot.members.iter().filter(|member| member.online)
    }

    /// They play in the room this device hosts.
    fn in_my_room(&self, member: &Member) -> bool {
        self.room.is_some_and(|room| room.has(member))
    }

    /// The game someone plays, as far as the network knows.
    fn plays(&self, member: &'a Member) -> Option<&'a str> {
        if self.in_my_room(member) {
            return self.room.map(|room| room.title);
        }
        let hosting = member.hosting.as_ref().filter(|_| member.online)?;
        Some(&hosting.game)
    }

    /// The width of the ping meters in the list.
    fn meter(&self) -> f32 {
        match self.ctx.frame.list {
            width if width < 740.0 => 32.0,
            width if width < 960.0 => 44.0,
            _ => 52.0,
        }
    }

    /// The chat shows under the list.
    fn docks_chat(&self) -> bool {
        self.ctx.frame.tall() && self.snapshot.status != Status::Disconnected
    }
}

/// What the inspector is about.
enum Shown<'a> {
    Room(Room<'a>),
    Person(&'a Member),
    /// Nobody else is in the network yet.
    Nobody,
}

fn shown<'a>(state: &State, v: &View<'a>) -> Shown<'a> {
    let members = &v.snapshot.members;
    let chosen = state
        .selected
        .and_then(|node| members.iter().find(|member| member.node_id == node));
    match (chosen, v.room.filter(|room| room.hosting)) {
        (Some(member), _) => Shown::Person(member),
        (None, Some(room)) => Shown::Room(room),
        (None, None) => roster::sorted(members)
            .first()
            .map_or(Shown::Nobody, |member| Shown::Person(member)),
    }
}

/// Whether the page of members in a window divided by `frame` shows the
/// chat, so a message there has been seen.
pub(crate) fn docks_chat(state: &State, frame: &shell::Frame, snapshot: Option<&Snapshot>) -> bool {
    frame.tall()
        && !(frame.narrow && state.open)
        && snapshot.is_some_and(|snapshot| snapshot.status != Status::Disconnected)
}

/// The page: the list, and the inspector about what is chosen in it.
pub(crate) fn view<'a>(state: &'a State, mut v: View<'a>) -> Element<'a, Message> {
    let shown = shown(state, &v);
    if state.open && matches!(shown, Shown::Person(_)) {
        v.ctx.frame = v.ctx.frame.focused();
    }
    let v = v;
    let marked = match &shown {
        // A list alone in the window has nothing to point at.
        Shown::Person(member) if !v.ctx.frame.narrow => Some(member.node_id),
        _ => None,
    };
    let inspector = if v.snapshot.status == Status::Disconnected {
        None
    } else {
        match shown {
            Shown::Person(member) => Some(person::inspector(state, v, member)),
            Shown::Room(room) => Some(room::inspector(state, v, room)),
            Shown::Nobody => nobody(v),
        }
    };
    let open = state.open && !matches!(shown, Shown::Nobody);
    shell::split(
        &v.ctx.frame,
        list::pane(state, v, marked),
        inspector.map(|inspector| inspector.map(Message::Members)),
        open,
    )
}

/// The inspector for the page of the chat, and whom it is about; none where
/// it has no room beside the conversation or nothing to say.
pub(crate) fn beside<'a>(state: &State, v: View<'a>) -> Option<(Option<u32>, Element<'a, Message>)> {
    if v.ctx.frame.narrow {
        return None;
    }
    if v.snapshot.status == Status::Disconnected {
        let subject = Subject {
            mark: None,
            title: v.ctx.lang.t(shell::status_key(v.snapshot.status)).to_owned(),
            line: Vec::new(),
            actions: Vec::new(),
            back: None,
        };
        let body = card(
            container(list::offline(v))
                .padding(v.ctx.frame.m.gap)
                .center_x(Length::Fill),
        );
        let page = shell::inspector(&v.ctx.frame, subject, body);
        return Some((None, page.map(Message::Members)));
    }
    let (chosen, inspector) = match shown(state, &v) {
        Shown::Person(member) => (Some(member.node_id), person::inspector(state, v, member)),
        Shown::Room(room) => (None, room::inspector(state, v, room)),
        Shown::Nobody => (None, nobody(v)?),
    };
    Some((chosen, inspector.map(Message::Members)))
}

/// With nobody to choose, the owner gets help to bring the first friend.
fn nobody(v: View<'_>) -> Option<Element<'_, Msg>> {
    let lang = v.ctx.lang;
    let m = &v.ctx.frame.m;
    if !v.is_owner() || v.snapshot.status != Status::Connected {
        return None;
    }
    let invite = button(lang.t(Key::InviteCreate))
        .icon(Icon::UserPlus)
        .variant(Variant::Primary)
        .metrics(m)
        .on_press(Msg::Invite);
    let subject = Subject {
        mark: None,
        title: lang.t(Key::InviteSection).to_owned(),
        line: vec![(lang.t(Key::MembersSummaryAlone).to_owned(), color::TEXT_2)],
        actions: Vec::new(),
        back: None,
    };
    let body = card(empty(
        m,
        Icon::UserPlus,
        lang.t(Key::AdminNoMembersText),
        lang.t(Key::InviteHint),
        Some(invite.into()),
    ));
    Some(shell::inspector(&v.ctx.frame, subject, body))
}

/// Green for the same version as this app's, amber for any other: games
/// together need the same one.
fn version_tone(version: &str) -> iced::Color {
    if version == OWN_VERSION {
        color::SUCCESS
    } else {
        color::WARN
    }
}

/// The icon and short name of a kind of route.
const fn route_look(kind: PathKind) -> (Icon, Key) {
    match kind {
        PathKind::Direct => (Icon::Route, Key::PathDirect),
        PathKind::Relay => (Icon::Server, Key::RouteServer),
        PathKind::Shortcut => (Icon::Link, Key::PathShortcut),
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
                (Key::StabilityExcellent, color::TEXT)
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
        state.update(Msg::Open(3));
        assert_eq!((state.selected, state.open), (Some(3), true));
        state.update(Msg::Open(4));
        assert_eq!((state.selected, state.open), (Some(4), true));
        // The list comes back with the same person chosen.
        state.update(Msg::Back);
        assert_eq!((state.selected, state.open), (Some(4), false));
    }

    #[test]
    fn someone_who_leaves_takes_their_page_with_them() {
        let (ana, bea) = (member(None), member(None));
        let people = [Member { node_id: 1, ..ana }, Member { node_id: 2, ..bea }];
        let mut state = State::default();
        state.update(Msg::Open(2));
        state.prune(&people);
        assert_eq!((state.selected, state.open), (Some(2), true), "still there");
        state.prune(&people[..1]);
        assert_eq!((state.selected, state.open), (None, false));
        // The room of this device has no person to lose.
        state.update(Msg::Room);
        state.prune(&[]);
        assert_eq!((state.selected, state.open), (None, true));
    }

    #[test]
    fn choosing_someone_beside_the_list_does_not_open_their_page() {
        let mut state = State::default();
        state.update(Msg::Select(3));
        assert_eq!((state.selected, state.open), (Some(3), false));
    }

    #[test]
    fn a_new_room_takes_the_inspector_back() {
        let mut state = State::default();
        state.update(Msg::Open(3));
        state.room_changed();
        assert_eq!((state.selected, state.open), (None, false));
        state.update(Msg::Room);
        assert_eq!((state.selected, state.open), (None, true));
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
