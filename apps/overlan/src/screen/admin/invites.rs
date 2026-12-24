//! Inviting someone, and the invites nobody has used yet.

use iced::widget::{column, container, row};
use iced::{Alignment, Element, Length, Pixels};
use overlan_ipc::{InviteInfo, Snapshot};
use overlan_ui::icon::Icon;
use overlan_ui::theme::color;
use overlan_ui::theme::font;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XM};
use overlan_ui::widget::avatar::{Presence, avatar};
use overlan_ui::widget::button::{Size, Variant, button, icon_button};
use overlan_ui::widget::cover::icon_tile;
use overlan_ui::widget::field::selectable;
use overlan_ui::widget::input::field_for;
use overlan_ui::widget::kinds::kinds;
use overlan_ui::widget::kit::{Tone, chip};
use overlan_ui::widget::list::{list_row, rows};
use overlan_ui::widget::menu::right_click;
use overlan_ui::widget::plane::{card, well};
use overlan_ui::widget::property::{fact, facts};
use overlan_ui::widget::say;
use overlan_ui::widget::section::{empty, heading, section};
use overlan_ui::widget::skeleton::skeleton;
use overlan_ui::widget::tooltip::{Position, tip};
use overlan_ui::widget::truncate::truncate;

use super::{Msg, State, back, inset, invite_message, lead};
use crate::action::Purpose;
use crate::format;
use crate::i18n::{Key, Lang};
use crate::screen::shell::{Subject, inspector};
use crate::screen::{Ctx, network};
use crate::validate;

/// Inspectors narrower than this give each button of the code half the width.
const CODE_BESIDE_FROM: f32 = 520.0;

/// An invite that can still be used.
struct Pending<'a> {
    id: u32,
    label: &'a str,
    expires_at: u64,
    /// Known only for the one just created: the server keeps no codes.
    code: Option<&'a str>,
}

/// The invites that can still be used, the one just created first.
fn pending(state: &State, now: u64) -> Vec<Pending<'_>> {
    let created = state.created.iter().map(|created| Pending {
        id: created.id,
        label: &created.label,
        expires_at: created.expires_at,
        code: Some(&created.code),
    });
    let is_new = |info: &InviteInfo| state.created.as_ref().is_some_and(|c| c.id == info.id);
    let others = state
        .invites
        .iter()
        .flatten()
        .filter(|info| !is_new(info))
        .map(|info| Pending {
            id: info.id,
            label: &info.label,
            expires_at: info.expires_at,
            code: None,
        });
    // A code past its date cannot be used: it is not pending.
    created
        .chain(others)
        .filter(|invite| invite.expires_at > now)
        .collect()
}

/// The chosen invite, or the first one.
fn chosen<'a>(state: &State, list: &'a [Pending<'a>]) -> Option<&'a Pending<'a>> {
    list.iter()
        .find(|invite| Some(invite.id) == state.invite)
        .or_else(|| list.first())
}

fn expiry_text(lang: Lang, expires_at: u64, now: u64) -> String {
    let left = format::span(expires_at.saturating_sub(now));
    lang.tf(Key::ExpiresIn, &[("span", &left)])
}

pub(super) fn list<'a>(state: &'a State, ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let now = format::unix_now();
    let pending = pending(state, now);
    let count = (!pending.is_empty()).then(|| pending.len().to_string());
    let body: Element<'a, Msg> = if !pending.is_empty() {
        let chosen = chosen(state, &pending).map(|invite| invite.id);
        rows_of(ctx, pending, chosen, now)
    } else if state.invites.is_some() {
        let texts = column![
            say::lead(m, lang.t(Key::PendingEmpty)),
            say::quiet(m, lang.t(Key::PendingEmptyText)),
        ]
        .spacing(4);
        inset(card(container(texts).padding(SPACE_XM).width(Length::Fill)))
    } else if ctx.loading(|p| *p == Purpose::ListInvites).is_some() {
        inset(card(column![waiting(ctx), waiting(ctx)].width(Length::Fill)))
    } else {
        let retry = button(lang.t(Key::FixRetry))
            .metrics(m)
            .icon(Icon::Refresh)
            .on_press(Msg::RefreshInvites);
        let line =
            row![say::strong(m, lang.t(Key::NoData)).width(Length::Fill), retry].align_y(Alignment::Center);
        inset(card(container(line).padding([SPACE_MD, SPACE_LG])))
    };
    column![
        inset(form(state, ctx)),
        column![inset(heading(m, lang.t(Key::PendingSection), count, None)), body].spacing(SPACE_MD),
    ]
    .spacing(m.gap)
    .into()
}

/// The form to create an invite.
fn form<'a>(state: &'a State, ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let creating = ctx.loading(|p| matches!(p, Purpose::CreateInvite(_)));
    let can_create = validate::display_name(&state.label).is_ok() && creating.is_none();
    let create = button(lang.t(Key::InviteCreate))
        .metrics(m)
        .variant(if can_create {
            Variant::Primary
        } else {
            Variant::Secondary
        })
        .icon(Icon::UserPlus)
        .loading_maybe(creating)
        .on_press_maybe(can_create.then_some(Msg::Create));
    let line = row![
        field_for(m, lang.t(Key::InviteLabelPlaceholder), &state.label)
            .on_input(Msg::Label)
            .on_submit_maybe(can_create.then_some(Msg::Create)),
        create,
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    let form = column![line, say::small(m, lang.t(Key::InviteHint))].spacing(10);
    column![
        column![
            say::lead(m, lang.t(Key::InviteSection)),
            lead(m, lang.t(Key::AdminInvitesText)),
        ]
        .spacing(SPACE_MD),
        card(container(form).padding(SPACE_LG).width(Length::Fill)),
    ]
    .spacing(SPACE_LG)
    .into()
}

fn rows_of<'a>(ctx: &Ctx<'_>, list: Vec<Pending<'a>>, chosen: Option<u32>, now: u64) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let small = |icon: Icon, name: Key, message: Msg| {
        tip(
            icon_button(icon).size(Size::Small).on_press(message),
            lang.t(name),
            Position::Top,
        )
    };
    let list = list
        .into_iter()
        .map(|invite| {
            let id = invite.id;
            let texts = column![
                truncate(invite.label).size(m.body).font(font::SEMIBOLD),
                say::small(m, expiry_text(lang, invite.expires_at, now)),
            ]
            .width(Length::Fill);
            let new = invite.code.map(|_| {
                row![
                    chip(m, Tone::Accent, lang.t(Key::InviteJustCreated), false),
                    small(Icon::Copy, Key::InviteCopyCode, Msg::CopyCode),
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center)
            });
            let cells = row![avatar(invite.label, 32.0, Presence::Plain), texts]
                .push(new)
                .push(small(Icon::Close, Key::RevokeTip, Msg::Revoke(id)))
                .spacing(SPACE_MD)
                .align_y(Alignment::Center);
            let cells = container(cells).height(Length::Fill).align_y(Alignment::Center);
            list_row(right_click(cells, move |at| Msg::InviteMenu(at, id)))
                .height(m.row + 6.0)
                .selected(chosen == Some(id))
                .on_press(Msg::ChooseInvite(id))
        })
        .collect();
    rows(list)
}

/// A line whose texts have not arrived.
fn waiting<'a, M: 'a>(ctx: &Ctx<'_>) -> Element<'a, M> {
    let texts = column![skeleton(140, 12, ctx.seconds), skeleton(90, 10, ctx.seconds)].spacing(7);
    container(
        row![skeleton(32, 32, ctx.seconds), texts]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
    )
    .padding([10.0, SPACE_LG])
    .into()
}

pub(super) fn detail<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &Snapshot) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let now = format::unix_now();
    let list = pending(state, now);
    let people = ctx
        .frame
        .large()
        .then(|| network::ways(ctx, snapshot, Key::MembersTitle))
        .flatten();
    let Some(invite) = chosen(state, &list) else {
        return nothing_pending(ctx, people);
    };

    let span = format::span(invite.expires_at.saturating_sub(now));
    let details = facts(
        m,
        vec![
            fact(
                m,
                lang.t(Key::PropStatus),
                lang.t(Key::InvitePending),
                lang.t(Key::InvitePendingNote),
            ),
            fact(
                m,
                lang.t(Key::InviteExpires),
                span,
                lang.t(Key::InviteExpiresNote),
            ),
            fact(
                m,
                lang.t(Key::InviteWorks),
                lang.t(Key::InviteOnce),
                lang.t(Key::InviteOnceNote),
            ),
            fact(
                m,
                lang.t(Key::InviteJoinsAs),
                lang.t(Key::RoleMember),
                lang.t(Key::InviteJoinsAsNote),
            ),
        ],
        2,
        SPACE_LG,
    );
    let body = column![]
        .push(invite.code.map(|code| code_section(ctx, code)))
        .push(invite.code.map(|code| {
            let message = say::plain(m, invite_message(lang, code))
                .line_height(Pixels(22.0))
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph);
            section(
                m,
                lang.t(Key::InviteTheMessage),
                well(
                    container(message)
                        .padding([SPACE_LG, SPACE_XM])
                        .width(Length::Fill),
                ),
            )
        }))
        .push(section(m, lang.t(Key::InviteDetails), card(details)))
        .push(people)
        .spacing(m.gap);
    let folded = ctx.frame.folds_inspector();
    let revoke = button(lang.t(Key::RevokeTip))
        .metrics(m)
        .variant(Variant::Danger)
        .icon(Icon::Close)
        .folded(folded)
        .on_press(Msg::Revoke(invite.id));
    let revoke = if folded {
        tip(revoke, lang.t(Key::RevokeTip), Position::Bottom)
    } else {
        revoke.view()
    };
    inspector(
        &ctx.frame,
        Subject {
            mark: Some(avatar(invite.label, 52.0, Presence::Plain)),
            title: lang.tf(Key::InviteReady, &[("label", invite.label)]),
            line: vec![
                (lang.t(Key::InvitePending).to_owned(), color::TEXT_2),
                (expiry_text(lang, invite.expires_at, now), color::TEXT_2),
            ],
            actions: vec![revoke],
            back: back(ctx),
        },
        body,
    )
}

/// The inspector while there is no invite: how inviting works.
fn nothing_pending<'a>(ctx: &Ctx<'_>, people: Option<Element<'a, Msg>>) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let how = kinds(
        m,
        [
            (Icon::UserPlus, Key::InviteCreate, Key::AdminInvitesText),
            (Icon::Chat, Key::InviteCopyMessage, Key::InviteHint),
        ]
        .map(|(icon, name, text)| (icon, lang.t(name).to_owned(), lang.t(text).to_owned())),
    );
    inspector(
        &ctx.frame,
        Subject {
            mark: Some(icon_tile(Icon::UserPlus, 44.0)),
            title: lang.t(Key::InviteSection).to_owned(),
            line: vec![(lang.t(Key::AdminNoMembersText).to_owned(), color::TEXT_2)],
            actions: Vec::new(),
            back: back(ctx),
        },
        column![how, network::roles(ctx)].push(people).spacing(m.gap),
    )
}

/// The code, to read and to copy. It is long: the field scrolls.
fn code_section<'a>(ctx: &Ctx<'_>, code: &str) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let beside = ctx.frame.inspector >= CODE_BESIDE_FROM;
    let shown = selectable(code, m.lead, false, Msg::Noop)
        .font(font::BOLD)
        .width(Length::Fill);
    let copy = button(lang.t(Key::InviteCopyCode))
        .metrics(m)
        .icon(Icon::Copy)
        .stretched(!beside)
        .on_press(Msg::CopyCode);
    let message = button(lang.t(Key::InviteCopyMessage))
        .metrics(m)
        .variant(Variant::Primary)
        .icon(Icon::Chat)
        .stretched(!beside)
        .on_press(Msg::CopyMessage);
    let once = beside.then(|| say::quiet(m, lang.t(Key::InviteCodeOnce)).width(Length::Fill));
    let actions = row![]
        .push(once)
        .push(copy.view())
        .push(message.view())
        .spacing(SPACE_SM)
        .align_y(Alignment::Center);
    let shown = well(
        container(shown)
            .padding([0.0, SPACE_LG])
            .height(60)
            .align_y(Alignment::Center),
    );
    section(
        m,
        lang.t(Key::OnboardCodeLabel),
        card(
            container(column![shown, actions].spacing(SPACE_LG))
                .padding(SPACE_XM)
                .width(Length::Fill),
        ),
    )
}

/// What the inspector says when the network has nobody else.
pub(super) fn nobody<'a>(ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let create = button(lang.t(Key::InviteCreate))
        .metrics(m)
        .icon(Icon::UserPlus)
        .on_press(Msg::Show(super::View::Invites));
    card(empty(
        m,
        Icon::Users,
        lang.t(Key::AdminNoMembers),
        lang.t(Key::AdminNoMembersText),
        Some(create.view()),
    ))
    .into()
}
