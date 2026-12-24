//! Owner tools, in four views: invites, members, the server and the reports
//! of the members. Each is a list with an inspector about what is chosen in
//! it.

mod invites;
mod members;
mod server;

use iced::widget::{column, container};
use iced::{Element, Length, Padding, Rectangle};
use overlan_ipc::{AdminCommand, InviteInfo, ReportInfo, RequestKind, ServerStats, Snapshot};
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{Metrics, SPACE_SM};
use overlan_ui::widget::hug::hug;
use overlan_ui::widget::list::ROW_PADDING;
use overlan_ui::widget::say;
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::section::rule;
use overlan_ui::widget::segmented::choices;

use super::shell::{Frame, PAGE, head, split};
use super::{Ctx, chat, reports};
use crate::action::{Action, Dialog, MenuTarget, Purpose};
use crate::app::Message;
use crate::i18n::{Key, Lang};
use crate::validate;

/// The least height of the chat under the list.
const CHAT_UNDER_LIST: f32 = 300.0;

/// The views of the owner tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub(crate) enum View {
    #[default]
    Invites,
    Members,
    Server,
    Reports,
}

/// A figure of the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum Figure {
    #[default]
    Uptime,
    Online,
    Relayed,
}

/// The invite that was just created, kept so its code can be copied.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Created {
    id: u32,
    label: String,
    code: String,
    expires_at: u64,
}

/// Owner tools state: the open view, the invite form and the data last
/// fetched.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct State {
    view: View,
    label: String,
    created: Option<Created>,
    invites: Option<Vec<InviteInfo>>,
    stats: Option<ServerStats>,
    move_to: String,
    reports: reports::State,
    /// What is chosen in each list; the first one until something is.
    invite: Option<u32>,
    member: Option<u32>,
    figure: Figure,
    /// Where only one part fits, the inspector is the one that shows.
    detail: bool,
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Show(View),
    /// Show an invite, a member or a figure in the inspector.
    ChooseInvite(u32),
    ChooseMember(u32),
    ChooseFigure(Figure),
    /// Back from the inspector to the list, where only one of them fits.
    Back,
    Label(String),
    Create,
    CopyCode,
    CopyMessage,
    Revoke(u32),
    InviteMenu(Rectangle, u32),
    Remove {
        node_id: u32,
        name: String,
    },
    RefreshStats,
    RefreshInvites,
    MoveTo(String),
    Move,
    Reports(reports::Msg),
    Noop,
}

impl State {
    /// The commands that fill the screen with fresh data.
    pub(crate) fn refresh() -> Vec<Action> {
        vec![
            admin(AdminCommand::ListInvites, Purpose::ListInvites),
            admin(AdminCommand::Stats, Purpose::Stats),
        ]
    }

    /// Opens the invites view.
    pub(crate) fn focus_invite(&mut self) {
        self.view = View::Invites;
        self.detail = false;
    }

    /// The open view.
    pub(crate) fn view(&self) -> View {
        self.view
    }

    /// What the inspector is about, to notice when it changes.
    pub(crate) fn subject(&self) -> (Option<u32>, Option<u32>, Figure, Option<&str>) {
        (self.invite, self.member, self.figure, self.reports.open_id())
    }

    /// The inspector of a member is open and the member is still in the
    /// network (`nodes`): one who was removed leaves the list, not the page of
    /// a neighbour.
    fn member_open(&self, nodes: impl IntoIterator<Item = u32>) -> bool {
        self.detail
            && self
                .member
                .is_some_and(|id| nodes.into_iter().any(|node| node == id))
    }

    /// Leaves the inspector for the list, where only one of them fits.
    pub(crate) fn close_detail(&mut self) {
        self.detail = false;
        if self.view == View::Reports {
            self.reports.close();
        }
    }

    #[cfg(test)]
    pub(crate) fn reports(&self) -> &reports::State {
        &self.reports
    }

    pub(crate) fn set_invites(&mut self, invites: Vec<InviteInfo>) {
        // The server refuses the code of an invite that was revoked or used.
        self.created
            .take_if(|created| !invites.iter().any(|i| i.id == created.id));
        if self.invite.is_some_and(|id| !invites.iter().any(|i| i.id == id)) {
            self.invite = None;
            if self.view == View::Invites {
                self.detail = false;
            }
        }
        self.invites = Some(invites);
    }

    pub(crate) fn set_stats(&mut self, stats: ServerStats) {
        self.stats = Some(stats);
    }

    /// A page of the reports on the server arrived.
    pub(crate) fn set_reports(&mut self, skip: u32, total: u32, entries: Vec<ReportInfo>) {
        self.reports.set_listing(skip, total, entries);
    }

    /// A report to read arrived.
    pub(crate) fn report_opened(&mut self, id: String, json: String, dump: Vec<u8>) {
        self.reports.opened(id, json, dump);
    }

    /// Clears the move form after the notice went out.
    pub(crate) fn move_published(&mut self) {
        self.move_to.clear();
    }

    /// Remembers a freshly created invite and clears the form.
    pub(crate) fn invite_created(&mut self, id: u32, label: String, code: String, expires_at: u64) {
        self.label.clear();
        if let Some(invites) = self.invites.as_mut() {
            invites.retain(|i| i.id != id);
            invites.push(InviteInfo {
                id,
                label: label.clone(),
                expires_at,
            });
        }
        self.invite = Some(id);
        // Its code is what comes next: it shows even where only one part fits.
        self.detail = self.detail || self.view == View::Invites;
        self.created = Some(Created {
            id,
            label,
            code,
            expires_at,
        });
    }

    pub(crate) fn update(&mut self, msg: Msg, lang: Lang) -> Option<Action> {
        match msg {
            Msg::Show(view) => {
                self.view = view;
                self.detail = false;
                // Only here: a server that takes no reports would answer an error.
                (view == View::Reports && !self.reports.loaded()).then(reports::State::refresh)
            }
            Msg::ChooseInvite(id) => {
                self.invite = Some(id);
                self.detail = true;
                None
            }
            Msg::ChooseMember(id) => {
                self.member = Some(id);
                self.detail = true;
                None
            }
            Msg::ChooseFigure(figure) => {
                self.figure = figure;
                self.detail = true;
                None
            }
            Msg::Back => {
                self.close_detail();
                None
            }
            Msg::Label(label) => {
                self.label = validate::limit(&label, validate::MAX_NAME_CHARS);
                None
            }
            Msg::Create => {
                let label = validate::display_name(&self.label).ok()?;
                Some(admin(
                    AdminCommand::CreateInvite { label: label.clone() },
                    Purpose::CreateInvite(label),
                ))
            }
            Msg::CopyCode => self
                .created
                .as_ref()
                .map(|created| Action::Copy(created.code.clone())),
            Msg::CopyMessage => self
                .created
                .as_ref()
                .map(|created| Action::Copy(invite_message(lang, &created.code))),
            Msg::Revoke(id) => Some(admin(AdminCommand::RevokeInvite { id }, Purpose::RevokeInvite)),
            Msg::InviteMenu(at, id) => Some(Action::OpenMenu(at, MenuTarget::Invite(id))),
            Msg::Remove { node_id, name } => Some(Action::Ask(Dialog::RemoveMember { node_id, name })),
            Msg::RefreshStats => Some(admin(AdminCommand::Stats, Purpose::Stats)),
            Msg::RefreshInvites => Some(admin(AdminCommand::ListInvites, Purpose::ListInvites)),
            Msg::MoveTo(text) => {
                self.move_to = validate::limit(&text, MAX_MOVE_CHARS);
                None
            }
            Msg::Move => {
                let endpoints = parse_endpoints(&self.move_to)?;
                Some(Action::Ask(Dialog::MoveServer { endpoints }))
            }
            Msg::Reports(msg) => self.reports.update(msg),
            Msg::Noop => None,
        }
    }
}

/// Longest text accepted in the move field (four IPv6 endpoints).
const MAX_MOVE_CHARS: usize = 200;
/// Most server endpoints a move notice may carry.
const MAX_MOVE_ENDPOINTS: usize = 4;

/// Parses `IP:port` endpoints separated by commas, semicolons or spaces.
fn parse_endpoints(text: &str) -> Option<Vec<std::net::SocketAddr>> {
    let endpoints: Vec<std::net::SocketAddr> = text
        .split([',', ' ', ';'])
        .filter(|part| !part.trim().is_empty())
        .map(|part| part.trim().parse())
        .collect::<Result<_, _>>()
        .ok()?;
    let valid = !endpoints.is_empty()
        && endpoints.len() <= MAX_MOVE_ENDPOINTS
        && endpoints
            .iter()
            .all(|e| e.port() != 0 && !e.ip().is_unspecified());
    valid.then_some(endpoints)
}

fn admin(request: AdminCommand, purpose: Purpose) -> Action {
    Action::Send(RequestKind::Admin { request }, purpose)
}

/// The ready-to-paste message that accompanies an invite code.
fn invite_message(lang: Lang, code: &str) -> String {
    lang.tf(Key::InviteMessage, &[("code", code)])
}

/// The page.
pub(crate) fn view<'a>(
    state: &'a State,
    ctx: &Ctx<'_>,
    snapshot: &'a Snapshot,
    chat: &'a chat::State,
) -> Element<'a, Message> {
    let lang = ctx.lang;
    let frame = &ctx.frame;
    let m = &frame.m;
    let views = [
        (Key::AdminInvites, View::Invites),
        (Key::NavMembers, View::Members),
        (Key::AdminServer, View::Server),
        (Key::AdminReports, View::Reports),
    ]
    .map(|(name, view)| (lang.t(name).to_owned(), view));
    let views: Element<'a, Msg> = choices(m, views, &state.view, false, Msg::Show);
    let (list, detail) = match state.view {
        View::Invites => (invites::list(state, ctx), invites::detail(state, ctx, snapshot)),
        View::Members => (
            members::list(state, ctx, snapshot),
            members::detail(state, ctx, snapshot),
        ),
        View::Server => (server::list(state, ctx), server::detail(state, ctx, snapshot)),
        View::Reports => (
            reports::list(&state.reports, ctx).map(Msg::Reports),
            reports::detail(&state.reports, ctx, snapshot).map(Msg::Reports),
        ),
    };
    let list: Element<'a, Msg> = scroll(
        container(list)
            .padding(Padding::from([2.0, m.pad - ROW_PADDING]).bottom(m.pad))
            .width(Length::Fill),
    )
    .id(PAGE)
    .height(Length::Fill)
    .into();
    let list = list.map(Message::Admin);
    let list = if frame.very_tall() {
        let talk = chat::dock(chat, ctx, snapshot, color::PANEL).map(Message::Chat);
        let under = column![container(rule()).padding([0.0, SPACE_SM]), talk];
        hug(list, under, 0.0, CHAT_UNDER_LIST)
    } else {
        list
    };
    let head = head(frame, lang.t(Key::NavManage), String::new(), vec![views]).map(Message::Admin);
    let open = opened(state, snapshot);
    split(frame, column![head, list], Some(detail.map(Message::Admin)), open)
}

/// In a narrow window the page shows what was chosen, not the list.
fn opened(state: &State, snapshot: &Snapshot) -> bool {
    match state.view {
        View::Reports => state.reports.open_id().is_some(),
        View::Members => state.member_open(snapshot.members.iter().map(|member| member.node_id)),
        View::Invites | View::Server => state.detail,
    }
}

/// Whether the page shows the chat, under its list. As [`view`] puts it.
pub(crate) fn docks_chat(state: &State, frame: &Frame, snapshot: &Snapshot) -> bool {
    frame.very_tall() && !(frame.narrow && opened(state, snapshot))
}

/// What a view is about, over its list.
pub(super) fn lead<'a, M: 'a>(m: &Metrics, text: &str) -> Element<'a, M> {
    /// The widest line that is comfortable to read, in font sizes.
    const MEASURE: f32 = 46.0;
    container(say::quiet(m, text.to_owned()).wrapping(iced::widget::text::Wrapping::WordOrGlyph))
        .max_width(m.body * MEASURE)
        .into()
}

/// Lines `content` up with the titles. Lists of people do without it: their
/// rows reach out by the same distance, so what is in them lines up.
pub(super) fn inset<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    container(content)
        .padding([0.0, ROW_PADDING])
        .width(Length::Fill)
        .into()
}

/// The way back from the inspector to the list, in a narrow window.
fn back(ctx: &Ctx<'_>) -> Option<(String, Msg)> {
    ctx.frame
        .narrow
        .then(|| (ctx.lang.t(Key::NavManage).to_owned(), Msg::Back))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_endpoints_are_validated() {
        assert_eq!(
            parse_endpoints(" 203.0.113.10:443, [2001:db8::1]:7443 "),
            Some(vec![
                "203.0.113.10:443".parse().unwrap_or_else(|_| unreachable!()),
                "[2001:db8::1]:7443".parse().unwrap_or_else(|_| unreachable!()),
            ])
        );
        assert_eq!(parse_endpoints(""), None);
        assert_eq!(parse_endpoints("203.0.113.10"), None);
        assert_eq!(parse_endpoints("0.0.0.0:443"), None);
        assert_eq!(
            parse_endpoints("1.1.1.1:1,1.1.1.1:2,1.1.1.1:3,1.1.1.1:4,1.1.1.1:5"),
            None
        );
    }

    #[test]
    fn moving_asks_for_confirmation() {
        let mut state = State::default();
        state.update(Msg::MoveTo("203.0.113.10:443".into()), Lang::En);
        assert!(matches!(
            state.update(Msg::Move, Lang::En),
            Some(Action::Ask(Dialog::MoveServer { .. }))
        ));
    }

    #[test]
    fn creating_an_invite_needs_a_label() {
        let mut state = State::default();
        assert_eq!(state.update(Msg::Create, Lang::En), None);

        state.update(Msg::Label("  Luis ".into()), Lang::En);
        assert_eq!(
            state.update(Msg::Create, Lang::En),
            Some(admin(
                AdminCommand::CreateInvite { label: "Luis".into() },
                Purpose::CreateInvite("Luis".into())
            ))
        );
    }

    #[test]
    fn a_created_invite_clears_the_form_and_can_be_copied() {
        let mut state = State::default();
        state.update(Msg::Label("Luis".into()), Lang::En);
        state.invite_created(1, "Luis".into(), "OVL1-ABC".into(), 9);
        assert_eq!(state.label, "");
        assert_eq!(
            state.update(Msg::CopyCode, Lang::En),
            Some(Action::Copy("OVL1-ABC".into()))
        );
        let Some(Action::Copy(message)) = state.update(Msg::CopyMessage, Lang::Es) else {
            panic!("expected a copy action");
        };
        assert!(message.contains("OVL1-ABC"));
        assert!(message.starts_with("Te invito"));
    }

    #[test]
    fn a_new_invite_is_the_chosen_one_until_it_is_gone() {
        let mut state = State::default();
        state.set_invites(Vec::new());
        state.invite_created(4, "Luis".into(), "OVL1-ABC".into(), 9);
        assert!(state.detail && state.invite == Some(4));
        state.update(Msg::Back, Lang::En);
        assert!(!state.detail);
        state.update(Msg::ChooseInvite(4), Lang::En);
        state.set_invites(Vec::new());
        assert!(!state.detail && state.invite.is_none());
    }

    #[test]
    fn the_inspector_of_a_removed_member_gives_way_to_the_list() {
        let mut state = State::default();
        state.update(Msg::ChooseMember(7), Lang::En);
        assert!(state.member_open([3, 7]));
        assert!(
            !state.member_open([3]),
            "gone: the list shows, not another member"
        );
        state.update(Msg::Back, Lang::En);
        assert!(!state.member_open([3, 7]));
    }

    #[test]
    fn removing_a_member_asks_for_confirmation_first() {
        let mut state = State::default();
        let action = state.update(
            Msg::Remove {
                node_id: 7,
                name: "Bea".into(),
            },
            Lang::En,
        );
        assert_eq!(
            action,
            Some(Action::Ask(Dialog::RemoveMember {
                node_id: 7,
                name: "Bea".into()
            }))
        );
    }

    #[test]
    fn opening_the_screen_loads_invites_and_stats() {
        let actions = State::refresh();
        assert_eq!(actions.len(), 2);
        assert!(matches!(
            &actions[0],
            Action::Send(
                RequestKind::Admin {
                    request: AdminCommand::ListInvites
                },
                Purpose::ListInvites
            )
        ));
    }

    #[test]
    fn a_revoked_or_used_invite_can_no_longer_be_copied() {
        let info = |id| InviteInfo {
            id,
            label: "Luis".into(),
            expires_at: 9,
        };
        let mut state = State::default();
        state.invite_created(2, "Luis".into(), "OVL1-ABC".into(), 9);
        state.set_invites(vec![info(1), info(2)]);
        assert!(state.update(Msg::CopyCode, Lang::En).is_some(), "still pending");
        state.set_invites(vec![info(1)]);
        assert_eq!(state.update(Msg::CopyCode, Lang::En), None);
        assert_eq!(state.update(Msg::CopyMessage, Lang::En), None);
    }
}
