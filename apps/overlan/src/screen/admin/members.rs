//! Everyone in the network, to remove someone.

use iced::widget::{column, row};
use iced::{Alignment, Element, Length};
use overlan_ipc::{Member, PathRole, Role, Snapshot};
use overlan_ui::icon::Icon;
use overlan_ui::theme::color;
use overlan_ui::theme::font;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD};
use overlan_ui::widget::avatar::avatar;
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::cover::icon_tile;
use overlan_ui::widget::list::{list_row, rows};
use overlan_ui::widget::plane::card;
use overlan_ui::widget::property::{Fact, fact, facts};
use overlan_ui::widget::say;
use overlan_ui::widget::section::{empty, section};
use overlan_ui::widget::tooltip::{Position, tip};
use overlan_ui::widget::truncate::truncate;

use super::{Msg, State, back, inset, invites, lead};
use crate::format;
use crate::i18n::{Key, Lang};
use crate::screen::members::{nat_key, note_text, path_name};
use crate::screen::shell::{Subject, inspector};
use crate::screen::{Ctx, network};

/// Lists narrower than this leave only the icon of the button in a row.
const WORDS_FROM: f32 = 620.0;

/// Inspectors narrower than this list the facts in one column.
const TWO_COLUMNS_FROM: f32 = 600.0;

/// Everyone but the owner, who cannot be removed.
fn others(snapshot: &Snapshot) -> Vec<&Member> {
    crate::roster::sorted(&snapshot.members)
        .into_iter()
        .filter(|member| member.role != Role::Owner)
        .collect()
}

/// "Online", or when they were last seen.
fn presence(lang: Lang, member: &Member) -> (String, iced::Color) {
    if member.online {
        (lang.t(Key::StatusOnline).to_owned(), color::SUCCESS)
    } else {
        let ago = format::ago(lang, format::unix_now(), member.last_seen);
        (lang.tf(Key::LastSeen, &[("ago", &ago)]), color::TEXT_2)
    }
}

/// The button that removes `member`, after asking.
fn remove<'a>(ctx: &Ctx<'_>, member: &Member, label: Key, folded: bool) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let button = button(lang.t(label))
        .metrics(&ctx.frame.m)
        .variant(Variant::Danger)
        .icon(Icon::Close)
        .folded(folded)
        .on_press(Msg::Remove {
            node_id: member.node_id,
            name: member.name.clone(),
        });
    if folded {
        tip(button, lang.t(Key::MenuRemove), Position::Bottom)
    } else {
        button.view()
    }
}

fn chosen(state: &State, snapshot: &Snapshot) -> Option<u32> {
    let list = others(snapshot);
    list.iter()
        .find(|member| Some(member.node_id) == state.member)
        .or_else(|| list.first())
        .map(|member| member.node_id)
}

pub(super) fn list<'a>(state: &State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let folded = ctx.frame.list < WORDS_FROM;
    let chosen = chosen(state, snapshot);
    let list: Vec<_> = others(snapshot)
        .into_iter()
        .map(|member| {
            let (seen, tone) = presence(lang, member);
            let second = row![
                truncate(seen).size(m.small).line(18.0).color(tone),
                say::small(m, format!(" \u{b7} {}", member.address))
                    .wrapping(iced::widget::text::Wrapping::None),
            ];
            let texts = column![
                truncate(member.name.as_str()).size(m.body).font(font::SEMIBOLD),
                second
            ]
            .width(Length::Fill);
            let cells = row![
                avatar(&member.name, 32.0, member.online),
                texts,
                remove(ctx, member, Key::MenuRemove, folded),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center);
            list_row(cells)
                .height(m.row + 6.0)
                .selected(chosen == Some(member.node_id))
                .on_press(Msg::ChooseMember(member.node_id))
        })
        .collect();
    let list = if list.is_empty() {
        inset(invites::nobody(ctx))
    } else {
        rows(list)
    };
    column![inset(lead(m, lang.t(Key::AdminMembersText))), list]
        .spacing(SPACE_LG)
        .into()
}

pub(super) fn detail<'a>(state: &State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let member =
        chosen(state, snapshot).and_then(|id| snapshot.members.iter().find(|member| member.node_id == id));
    let words = ctx.frame.large().then(|| network::good_to_know(ctx));
    let Some(member) = member else {
        return inspector(
            &ctx.frame,
            Subject {
                mark: Some(icon_tile(Icon::Users, 44.0)),
                title: lang.t(Key::AdminNoMembers).to_owned(),
                line: vec![(lang.t(Key::AdminNoMembersText).to_owned(), color::TEXT_2)],
                actions: Vec::new(),
                back: back(ctx),
            },
            column![network::roles(ctx), network::your_connection(ctx, snapshot)]
                .push(words)
                .spacing(m.gap),
        );
    };
    let body = column![connection(ctx, snapshot, member)]
        .push(network::your_connection(ctx, snapshot))
        .push(words)
        .spacing(m.gap);
    inspector(
        &ctx.frame,
        Subject {
            mark: Some(avatar(&member.name, 52.0, member.online)),
            title: member.name.clone(),
            line: vec![
                presence(lang, member),
                (lang.t(Key::RoleMember).to_owned(), color::TEXT_2),
                (member.address.to_string(), color::TEXT_2),
            ],
            actions: vec![remove(
                ctx,
                member,
                Key::RemoveConfirm,
                ctx.frame.folds_inspector(),
            )],
            back: back(ctx),
        },
        body,
    )
}

/// How this PC and `member` are connected, in short; the whole story is in
/// the Members section.
fn connection<'a>(ctx: &Ctx<'_>, snapshot: &Snapshot, member: &Member) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    if !member.online {
        return card(empty(
            m,
            Icon::Power,
            lang.t(Key::MemberOfflineTitle),
            lang.t(Key::MemberOfflineText),
            None,
        ))
        .into();
    }
    let ping: Element<'a, Msg> = match member.quality.rtt_ms {
        Some(ms) => network::ping_value(ctx, ms),
        None => say::strong(m, lang.t(Key::Measuring)).into(),
    };
    let route = member
        .paths
        .iter()
        .find(|path| path.role == PathRole::Main)
        .map_or_else(
            || lang.t(Key::Measuring).to_owned(),
            |path| path_name(lang, path, &snapshot.members),
        );
    let router = match member.nat_strict {
        Some(true) => lang.t(Key::RouterStrictNote),
        Some(false) => lang.t(Key::RouterNormalNote),
        None => "",
    };
    let version = member
        .version
        .clone()
        .unwrap_or_else(|| lang.t(Key::AppUnknown).to_owned());
    let list = vec![
        Fact {
            label: say::quiet(m, lang.t(Key::ColumnPing)).into(),
            value: ping,
            note: lang.t(Key::ServerPingNote).to_owned(),
        },
        fact(m, lang.t(Key::ColumnRoute), route, ""),
        fact(
            m,
            lang.t(Key::TheirRouter),
            lang.t(nat_key(member.nat_strict)),
            router,
        ),
        fact(m, lang.t(Key::TheirApp), version, ""),
    ];
    let note = member.note.map(|note| {
        say::small(m, note_text(lang, member, note))
            .color(color::WARN)
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
    });
    let columns = if ctx.frame.inspector < TWO_COLUMNS_FROM {
        1
    } else {
        2
    };
    section(
        m,
        lang.t(Key::HowYouConnect),
        column![card(facts(m, list, columns, SPACE_LG))]
            .push(note)
            .spacing(SPACE_MD),
    )
}
