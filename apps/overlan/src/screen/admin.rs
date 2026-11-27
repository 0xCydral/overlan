//! Owner tools: invites, members and server statistics.

use iced::widget::{column, container, row, space};
use iced::{Alignment, Element, Length};
use overlan_ipc::{AdminCommand, InviteInfo, Member, RequestKind, Role, ServerStats, Snapshot};
use overlan_ui::icon::Icon;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::metrics::{SPACE_MD, SPACE_SM, SPACE_XS};
use overlan_ui::widget::button::{Variant, button, icon_button};
use overlan_ui::widget::copy::code_box;
use overlan_ui::widget::input::field;
use overlan_ui::widget::section::{key_value, key_value_mono, section_header};
use overlan_ui::widget::skeleton::skeleton;
use overlan_ui::widget::status::Dot;
use overlan_ui::widget::status::status_dot;
use overlan_ui::widget::text::{caption, muted, strong};
use overlan_ui::widget::tooltip::{Position, tip};

use super::{Ctx, page};
use crate::action::{Action, Dialog, Purpose};
use crate::format;
use crate::i18n::{Key, Lang};
use crate::validate;

/// The invite that was just created, kept so its code can be copied.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Created {
    label: String,
    code: String,
    expires_at: u64,
}

/// Owner tools state: the invite form and the data last fetched.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct State {
    label: String,
    created: Option<Created>,
    invites: Option<Vec<InviteInfo>>,
    stats: Option<ServerStats>,
    move_to: String,
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Label(String),
    Create,
    CopyCode,
    CopyMessage,
    Revoke(u32),
    Remove { node_id: u32, name: String },
    RefreshStats,
    MoveTo(String),
    Move,
}

impl State {
    /// The commands that fill the screen with fresh data.
    pub(crate) fn refresh() -> Vec<Action> {
        vec![
            admin(AdminCommand::ListInvites, Purpose::ListInvites),
            admin(AdminCommand::Stats, Purpose::Stats),
        ]
    }

    pub(crate) fn set_invites(&mut self, invites: Vec<InviteInfo>) {
        self.invites = Some(invites);
    }

    pub(crate) fn set_stats(&mut self, stats: ServerStats) {
        self.stats = Some(stats);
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
        self.created = Some(Created {
            label,
            code,
            expires_at,
        });
    }

    pub(crate) fn update(&mut self, msg: Msg, lang: Lang) -> Option<Action> {
        match msg {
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
            Msg::Remove { node_id, name } => Some(Action::Ask(Dialog::RemoveMember { node_id, name })),
            Msg::RefreshStats => Some(admin(AdminCommand::Stats, Purpose::Stats)),
            Msg::MoveTo(text) => {
                self.move_to = validate::limit(&text, MAX_MOVE_CHARS);
                None
            }
            Msg::Move => {
                let endpoints = parse_endpoints(&self.move_to)?;
                Some(Action::Ask(Dialog::MoveServer { endpoints }))
            }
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

pub(crate) fn view<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    page(vec![
        invite_section(state, ctx),
        pending_section(state, ctx),
        members_section(ctx, snapshot),
        server_section(state, ctx),
        move_section(state, ctx),
    ])
}

fn invite_section<'a>(state: &'a State, ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let creating = ctx.loading(|p| matches!(p, Purpose::CreateInvite(_)));
    let can_create = validate::display_name(&state.label).is_ok() && creating.is_none();

    let form = row![
        field(lang.t(Key::InviteLabelPlaceholder), &state.label)
            .on_input(Msg::Label)
            .on_submit_maybe(can_create.then_some(Msg::Create)),
        button(lang.t(Key::InviteCreate))
            .variant(Variant::Primary)
            .loading_maybe(creating)
            .on_press_maybe(can_create.then_some(Msg::Create)),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);

    let mut section = column![
        section_header(lang.t(Key::InviteSection), None),
        form,
        caption(lang.t(Key::InviteHint)),
    ]
    .spacing(SPACE_SM);

    if let Some(created) = &state.created {
        let actions = row![
            button(lang.t(Key::InviteCopyCode))
                .icon(Icon::Copy)
                .on_press(Msg::CopyCode),
            button(lang.t(Key::InviteCopyMessage))
                .icon(Icon::Chat)
                .on_press(Msg::CopyMessage),
        ]
        .spacing(SPACE_SM);
        section = section.push(
            container(
                column![
                    strong(lang.tf(Key::InviteReady, &[("label", &created.label)])),
                    code_box(created.code.as_str()),
                    caption(expiry_text(lang, created.expires_at, format::unix_now())),
                    actions,
                ]
                .spacing(SPACE_SM),
            )
            .padding(SPACE_MD)
            .width(Length::Fill)
            .style(shapes::panel),
        );
    }
    section.into()
}

fn pending_section<'a>(state: &'a State, ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let now = format::unix_now();
    let mut section = column![section_header(lang.t(Key::PendingSection), None)].spacing(SPACE_SM);

    match &state.invites {
        None if ctx.loading(|p| *p == Purpose::ListInvites).is_some() => {
            section = section.push(skeleton(Length::Fill, 36, ctx.seconds));
        }
        None => section = section.push(muted(lang.t(Key::NoData))),
        Some(invites) if invites.is_empty() => section = section.push(muted(lang.t(Key::PendingEmpty))),
        Some(invites) => {
            section = section
                .push(column(invites.iter().map(|invite| invite_item(invite, lang, now))).spacing(SPACE_XS));
        }
    }
    section.into()
}

fn expiry_text(lang: Lang, expires_at: u64, now: u64) -> String {
    let remaining = expires_at.saturating_sub(now);
    if remaining == 0 {
        lang.t(Key::Expired).to_owned()
    } else {
        lang.tf(Key::ExpiresIn, &[("span", &format::span(remaining))])
    }
}

fn invite_item(invite: &InviteInfo, lang: Lang, now: u64) -> Element<'_, Msg> {
    let expiry = expiry_text(lang, invite.expires_at, now);
    let revoke = tip(
        icon_button(Icon::Close).on_press(Msg::Revoke(invite.id)),
        lang.t(Key::RevokeTip),
        Position::Left,
    );
    row![
        column![strong(invite.label.as_str()), caption(expiry)].spacing(2),
        space::horizontal(),
        revoke,
    ]
    .align_y(Alignment::Center)
    .into()
}

fn members_section<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let others = snapshot
        .members
        .iter()
        .filter(|member| member.role != Role::Owner);
    let items: Vec<Element<'a, Msg>> = others.map(|member| member_item(member, lang)).collect();
    if items.is_empty() {
        return column![].into();
    }
    column![
        section_header(lang.t(Key::MembersSection), None),
        column(items).spacing(SPACE_XS),
    ]
    .spacing(SPACE_SM)
    .into()
}

fn member_item(member: &Member, lang: Lang) -> Element<'_, Msg> {
    let dot = if member.online { Dot::Good } else { Dot::Offline };
    let remove = tip(
        icon_button(Icon::Close).on_press(Msg::Remove {
            node_id: member.node_id,
            name: member.name.clone(),
        }),
        lang.t(Key::RemoveTip),
        Position::Left,
    );
    row![
        status_dot(dot),
        column![
            strong(member.name.as_str()),
            overlan_ui::widget::text::mono(member.address.to_string(), 11.5, overlan_ui::theme::color::MUTED),
        ]
        .spacing(2),
        space::horizontal(),
        remove,
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

fn server_section<'a>(state: &'a State, ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let refreshing = ctx.loading(|p| matches!(p, Purpose::Stats));
    let refresh = tip(
        icon_button(Icon::Refresh).on_press_maybe(refreshing.is_none().then_some(Msg::RefreshStats)),
        lang.t(Key::Refresh),
        Position::Left,
    );

    let body: Element<'a, Msg> = match state.stats {
        None if refreshing.is_some() => skeleton(Length::Fill, 60, ctx.seconds).into(),
        None => muted(lang.t(Key::NoData)).into(),
        Some(figures) => column![
            key_value(lang.t(Key::StatsUptime), &format::uptime(figures.uptime_secs)),
            key_value_mono(lang.t(Key::StatsOnline), &figures.online.to_string()),
            tip(
                key_value(
                    lang.t(Key::StatsRelayed),
                    &format::bytes(lang, figures.relayed_bytes)
                ),
                lang.t(Key::StatsRelayedTip),
                Position::Top,
            ),
        ]
        .spacing(SPACE_SM)
        .into(),
    };

    column![section_header(lang.t(Key::ServerSection), Some(refresh)), body]
        .spacing(SPACE_SM)
        .into()
}

fn move_section<'a>(state: &'a State, ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let busy = ctx.loading(|p| matches!(p, Purpose::PublishMove));
    let parsed = parse_endpoints(&state.move_to);
    let form = row![
        field(lang.t(Key::MovePlaceholder), &state.move_to)
            .on_input(Msg::MoveTo)
            .on_submit(Msg::Move),
        button(lang.t(Key::MoveAction))
            .variant(Variant::Secondary)
            .loading_maybe(busy)
            .on_press_maybe((parsed.is_some() && busy.is_none()).then_some(Msg::Move)),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    let hint = if !state.move_to.trim().is_empty() && parsed.is_none() {
        caption(lang.t(Key::MoveInvalid))
    } else {
        caption(lang.t(Key::MoveHint))
    };
    column![section_header(lang.t(Key::MoveSection), None), form, hint]
        .spacing(SPACE_SM)
        .into()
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
    fn copying_without_an_invite_does_nothing() {
        let mut state = State::default();
        assert_eq!(state.update(Msg::CopyCode, Lang::En), None);
        assert_eq!(state.update(Msg::CopyMessage, Lang::En), None);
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
}
