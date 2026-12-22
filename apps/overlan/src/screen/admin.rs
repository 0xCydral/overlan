//! Owner tools, in three views: invites, members and the server.

use iced::widget::{column, container, row, space, text};
use iced::{Alignment, Element, Length, Rectangle};
use overlan_ipc::{AdminCommand, InviteInfo, Member, ReportInfo, RequestKind, Role, ServerStats, Snapshot};
use overlan_ui::icon::Icon;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM, TEXT_BASE, TEXT_SMALL};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::avatar::avatar;
use overlan_ui::widget::button::{Size, Variant, button as ui_button, icon_button};
use overlan_ui::widget::field::selectable;
use overlan_ui::widget::input::field;
use overlan_ui::widget::kit::{Tab as KitTab, page_header, tab_bar};
use overlan_ui::widget::menu::right_click;
use overlan_ui::widget::property::{help, label, property, setting, settings_group, settings_section, value};
use overlan_ui::widget::skeleton::skeleton;
use overlan_ui::widget::tooltip::{Position, tip};

use super::Ctx;
use super::reports;
use super::shell::centered_page;
use crate::action::{Action, Dialog, MenuTarget, Purpose};
use crate::format;
use crate::i18n::{Key, Lang};
use crate::validate;

/// The views of the owner tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum View {
    #[default]
    Invites,
    Members,
    Server,
    Reports,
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
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Show(View),
    Label(String),
    Create,
    CopyCode,
    CopyMessage,
    Revoke(u32),
    InviteMenu(Rectangle, u32),
    Remove { node_id: u32, name: String },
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
    }

    pub(crate) fn set_invites(&mut self, invites: Vec<InviteInfo>) {
        // The server refuses the code of an invite that was revoked or used.
        self.created
            .take_if(|created| !invites.iter().any(|i| i.id == created.id));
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
                // Only here: a server that takes no reports would answer an error.
                (view == View::Reports && !self.reports.loaded()).then(reports::State::refresh)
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
pub(crate) fn view<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let tabs = tab_bar(vec![
        KitTab {
            label: lang.t(Key::AdminInvites).to_owned(),
            badge: 0,
            selected: state.view == View::Invites,
            on_press: Msg::Show(View::Invites),
        },
        KitTab {
            label: lang.t(Key::NavMembers).to_owned(),
            badge: 0,
            selected: state.view == View::Members,
            on_press: Msg::Show(View::Members),
        },
        KitTab {
            label: lang.t(Key::AdminServer).to_owned(),
            badge: 0,
            selected: state.view == View::Server,
            on_press: Msg::Show(View::Server),
        },
        KitTab {
            label: lang.t(Key::AdminReports).to_owned(),
            badge: 0,
            selected: state.view == View::Reports,
            on_press: Msg::Show(View::Reports),
        },
    ]);
    let page = match state.view {
        View::Invites => invites_view(state, ctx),
        View::Members => members_view(lang, snapshot),
        View::Server => server_view(state, ctx),
        View::Reports => reports::view(&state.reports, ctx).map(Msg::Reports),
    };
    centered_page(vec![
        page_header(lang.t(Key::NavManage), lang.t(Key::AdminLead), Vec::new()),
        column![tabs, overlan_ui::widget::section::divider()].into(),
        page,
    ])
}

/// The blocks of a view, stacked.
fn column_blocks(blocks: Vec<Element<'_, Msg>>) -> Element<'_, Msg> {
    column(blocks).spacing(22).width(Length::Fill).into()
}

/// The line that explains a view.
fn intro<'a>(body: &str) -> Element<'a, Msg> {
    text(body.to_owned())
        .size(TEXT_BASE)
        .color(color::TEXT_2)
        .wrapping(text::Wrapping::WordOrGlyph)
        .into()
}

fn invites_view<'a>(state: &'a State, ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let creating = ctx.loading(|p| matches!(p, Purpose::CreateInvite(_)));
    let can_create = validate::display_name(&state.label).is_ok() && creating.is_none();
    let form = row![
        field(lang.t(Key::InviteLabelPlaceholder), &state.label)
            .on_input(Msg::Label)
            .on_submit_maybe(can_create.then_some(Msg::Create)),
        ui_button(lang.t(Key::InviteCreate))
            .variant(Variant::Primary)
            .icon(Icon::UserPlus)
            .loading_maybe(creating)
            .on_press_maybe(can_create.then_some(Msg::Create)),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    let mut new = column![
        text(lang.t(Key::InviteSection))
            .size(TEXT_BASE)
            .font(font::MEDIUM)
            .color(color::TEXT),
        form,
        text(lang.t(Key::InviteHint)).size(TEXT_SMALL).color(color::MUTED),
    ]
    .spacing(SPACE_SM);

    if let Some(created) = &state.created {
        let card = column![
            text(lang.tf(Key::InviteReady, &[("label", &created.label)]))
                .size(TEXT_BASE)
                .font(font::MEDIUM)
                .color(color::TEXT),
            container(selectable(&created.code, TEXT_SMALL, true, Msg::Noop).width(Length::Fill))
                .padding([8.0, 10.0])
                .width(Length::Fill)
                .style(|_theme| overlan_ui::style::container::filled(color::BG, 6.0)),
            row![
                text(expiry_text(lang, created.expires_at, format::unix_now()))
                    .size(TEXT_SMALL)
                    .color(color::MUTED),
                space::horizontal(),
                ui_button(lang.t(Key::InviteCopyCode))
                    .icon(Icon::Copy)
                    .on_press(Msg::CopyCode),
                ui_button(lang.t(Key::InviteCopyMessage))
                    .icon(Icon::Chat)
                    .variant(Variant::Primary)
                    .on_press(Msg::CopyMessage),
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
        ]
        .spacing(SPACE_MD);
        new = new.push(
            container(card)
                .padding(SPACE_LG)
                .width(Length::Fill)
                .style(overlan_ui::style::container::panel),
        );
    }

    let now = format::unix_now();
    let pending: Element<'a, Msg> = match &state.invites {
        None if ctx.loading(|p| *p == Purpose::ListInvites).is_some() => {
            settings_group(vec![skeleton_row(ctx), skeleton_row(ctx)])
        }
        None => settings_group(vec![setting(
            lang.t(Key::NoData),
            "",
            ui_button(lang.t(Key::FixRetry))
                .icon(Icon::Refresh)
                .on_press(Msg::RefreshInvites),
        )]),
        // A code past its date cannot be used: it is not pending.
        Some(invites) if invites.iter().all(|i| i.expires_at <= now) => settings_group(vec![setting(
            lang.t(Key::PendingEmpty),
            lang.t(Key::PendingEmptyText),
            space(),
        )]),
        Some(invites) => settings_group(
            invites
                .iter()
                .filter(|invite| invite.expires_at > now)
                .map(|invite| invite_row(invite, lang, now))
                .collect(),
        ),
    };
    column_blocks(vec![
        intro(lang.t(Key::AdminInvitesText)),
        overlan_ui::widget::kit::bordered(container(new).padding([16.0, 18.0])).into(),
        column![
            text(lang.t(Key::PendingSection))
                .size(TEXT_BASE)
                .font(font::MEDIUM)
                .color(color::TEXT),
            pending
        ]
        .spacing(SPACE_SM)
        .into(),
    ])
}

fn skeleton_row<'a>(ctx: &Ctx<'_>) -> Element<'a, Msg> {
    container(column![skeleton(140, 12, ctx.seconds), skeleton(90, 10, ctx.seconds)].spacing(6))
        .padding([SPACE_MD, 14.0])
        .into()
}

fn expiry_text(lang: Lang, expires_at: u64, now: u64) -> String {
    let remaining = expires_at.saturating_sub(now);
    if remaining == 0 {
        lang.t(Key::Expired).to_owned()
    } else {
        lang.tf(Key::ExpiresIn, &[("span", &format::span(remaining))])
    }
}

fn invite_row(invite: &InviteInfo, lang: Lang, now: u64) -> Element<'_, Msg> {
    let id = invite.id;
    let revoke = tip(
        icon_button(Icon::Trash).on_press(Msg::Revoke(id)),
        lang.t(Key::RevokeTip),
        Position::Left,
    );
    let line = setting(
        invite.label.as_str(),
        expiry_text(lang, invite.expires_at, now),
        revoke,
    );
    right_click(line, move |at| Msg::InviteMenu(at, id)).into()
}

fn members_view<'a>(lang: Lang, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let now = format::unix_now();
    let others: Vec<&Member> = crate::roster::sorted(&snapshot.members)
        .into_iter()
        .filter(|member| member.role != Role::Owner)
        .collect();
    let list: Element<'a, Msg> = if others.is_empty() {
        settings_group(vec![setting(
            lang.t(Key::AdminNoMembers),
            lang.t(Key::AdminNoMembersText),
            space(),
        )])
    } else {
        settings_group(
            others
                .into_iter()
                .map(|member| member_row(member, lang, now))
                .collect(),
        )
    };
    column_blocks(vec![intro(lang.t(Key::AdminMembersText)), list])
}

fn member_row(member: &Member, lang: Lang, now: u64) -> Element<'_, Msg> {
    let state = if member.online {
        lang.t(Key::StatusOnline).to_owned()
    } else {
        lang.tf(
            Key::LastSeen,
            &[("ago", &format::ago(lang, now, member.last_seen))],
        )
    };
    container(
        row![
            avatar(&member.name, 24.0, Some(member.online), color::SURFACE),
            column![
                row![
                    text(member.name.as_str())
                        .size(TEXT_BASE)
                        .font(font::MEDIUM)
                        .color(color::TEXT),
                    text(member.address.to_string())
                        .size(TEXT_SMALL)
                        .font(font::MONO)
                        .color(color::MUTED),
                ]
                .spacing(SPACE_SM)
                .align_y(Alignment::Center),
                text(state).size(TEXT_SMALL).color(color::MUTED),
            ]
            .spacing(2)
            .width(Length::Fill),
            ui_button(lang.t(Key::MenuRemove))
                .size(Size::Small)
                .variant(Variant::Danger)
                .icon(Icon::UserMinus)
                .on_press(Msg::Remove {
                    node_id: member.node_id,
                    name: member.name.clone(),
                }),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    )
    .padding([10.0, 14.0])
    .into()
}

fn server_view<'a>(state: &'a State, ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let refreshing = ctx.loading(|p| matches!(p, Purpose::Stats));
    let refresh = ui_button(lang.t(Key::Refresh))
        .size(Size::Small)
        .icon(Icon::Refresh)
        .loading_maybe(refreshing)
        .on_press_maybe(refreshing.is_none().then_some(Msg::RefreshStats));
    let figures: Element<'a, Msg> = match state.stats {
        None if refreshing.is_some() => column![
            skeleton(Length::Fill, 14, ctx.seconds),
            skeleton(Length::Fill, 14, ctx.seconds),
            skeleton(Length::Fill, 14, ctx.seconds)
        ]
        .spacing(12)
        .into(),
        None => text(lang.t(Key::NoData))
            .size(TEXT_BASE)
            .color(color::MUTED)
            .into(),
        Some(server) => column![
            property(
                help(lang.t(Key::StatsUptime), lang.t(Key::StatsUptimeHelp)),
                value(format::uptime(server.uptime_secs))
            ),
            property(label(lang.t(Key::StatsOnline)), value(server.online.to_string())),
            property(
                help(lang.t(Key::StatsRelayed), lang.t(Key::StatsRelayedTip)),
                value(format::bytes(lang, server.relayed_bytes))
            ),
        ]
        .into(),
    };
    let usage = column![
        row![
            text(lang.t(Key::ServerSection))
                .size(TEXT_BASE)
                .font(font::MEDIUM)
                .color(color::TEXT),
            space::horizontal(),
            refresh,
        ]
        .align_y(Alignment::Center),
        container(figures)
            .padding([SPACE_SM, 14.0])
            .width(Length::Fill)
            .style(overlan_ui::style::container::panel),
    ]
    .spacing(SPACE_SM);

    let busy = ctx.loading(|p| matches!(p, Purpose::PublishMove));
    let parsed = parse_endpoints(&state.move_to);
    let hint = if !state.move_to.trim().is_empty() && parsed.is_none() {
        text(lang.t(Key::MoveInvalid))
            .size(TEXT_SMALL)
            .color(color::DANGER_TEXT)
    } else {
        text(lang.t(Key::MoveHint)).size(TEXT_SMALL).color(color::MUTED)
    };
    let mover = column![
        row![
            field(lang.t(Key::MovePlaceholder), &state.move_to)
                .on_input(Msg::MoveTo)
                .on_submit(Msg::Move),
            ui_button(lang.t(Key::MoveAction))
                .variant(Variant::Danger)
                .loading_maybe(busy)
                .on_press_maybe((parsed.is_some() && busy.is_none()).then_some(Msg::Move)),
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center),
        hint,
    ]
    .spacing(6);
    column_blocks(vec![
        intro(lang.t(Key::AdminServerText)),
        usage.into(),
        settings_section(
            lang.t(Key::AdvancedZone),
            vec![
                container(
                    column![
                        text(lang.t(Key::MoveSection))
                            .size(TEXT_BASE)
                            .font(font::MEDIUM)
                            .color(color::TEXT),
                        text(lang.t(Key::MoveExplain))
                            .size(TEXT_SMALL)
                            .color(color::MUTED)
                            .wrapping(text::Wrapping::WordOrGlyph),
                        mover,
                    ]
                    .spacing(SPACE_SM),
                )
                .padding([SPACE_MD, 14.0])
                .into(),
            ],
        ),
    ])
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
