//! The network this PC is in and how it connects.

use iced::widget::{container, row};
use iced::{Alignment, Color, Element, Length, Padding};
use overlan_ipc::{ConnectionPrefs, PathChoice, Role, Snapshot, Status, Transport, TransportChoice};
use overlan_ui::icon::Icon;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{Metrics, SPACE_SM};
use overlan_ui::widget::button::{Button, Variant};
use overlan_ui::widget::input::field_for;
use overlan_ui::widget::kit::dot_of;
use overlan_ui::widget::radio::{Choice, radios};
use overlan_ui::widget::say;

use super::parts::{Detail, Line, Page, action_card, group, segments, with_button};
use super::profile::primary_when;
use super::{Item, Msg};
use crate::action::Purpose;
use crate::i18n::{Key, Lang};
use crate::screen::{members, network};
use crate::validate;

const TRANSPORTS: [(TransportChoice, Key, Key); 3] = [
    (TransportChoice::Auto, Key::ChoiceAuto, Key::TransportAutoHelp),
    (TransportChoice::Udp, Key::ChoiceForceUdp, Key::TransportUdpHelp),
    (TransportChoice::Tcp, Key::ChoiceForceTcp, Key::TransportTcpHelp),
];

const PATHS: [(PathChoice, Key, Key); 4] = [
    (PathChoice::Auto, Key::ChoiceAuto, Key::PathAutoHelp),
    (PathChoice::Direct, Key::ChoiceDirect, Key::PathDirectHelp),
    (PathChoice::Shortcut, Key::ChoiceShortcut, Key::PathShortcutHelp),
    (PathChoice::Relay, Key::ChoiceRelay, Key::PathRelayHelp),
];

/// The names of `list`, to choose one.
fn names<T: Copy, const N: usize>(lang: Lang, list: [(T, Key, Key); N]) -> [(String, T); N] {
    list.map(|(value, name, _)| (lang.t(name).to_owned(), value))
}

/// The names of `list` with what each one does.
fn explained<T: Copy, const N: usize>(lang: Lang, list: [(T, Key, Key); N]) -> [Choice<T>; N] {
    list.map(|(value, name, help)| Choice {
        label: lang.t(name).to_owned(),
        note: lang.t(help).to_owned(),
        value,
    })
}

/// The name and the explanation of `value` in `list`.
fn keys<T: PartialEq, const N: usize>(list: &[(T, Key, Key); N], value: &T) -> (Key, Key) {
    list.iter()
        .find(|(other, ..)| other == value)
        .map_or((list[0].1, list[0].2), |(_, name, help)| (*name, *help))
}

/// The choices in force: the ones just asked for while the service applies
/// them.
fn shown(page: &Page<'_, '_>) -> Option<ConnectionPrefs> {
    let asking = page.ctx.loading(|p| *p == Purpose::SetConnection).is_some();
    let current = page.snapshot.connection?;
    Some(page.state.asked.filter(|_| asking).unwrap_or(current))
}

/// The button that repairs the network.
pub(super) fn repair(page: &Page<'_, '_>) -> Button<Msg> {
    let repairing = page.ctx.loading(|p| *p == Purpose::Repair);
    page.button(Key::RepairButton)
        .icon(Icon::Wrench)
        .loading_maybe(repairing)
        .on_press_maybe(repairing.is_none().then_some(Msg::Repair))
}

fn leave(page: &Page<'_, '_>) -> Button<Msg> {
    let leaving = page.ctx.loading(|p| *p == Purpose::Leave);
    page.button(Key::LeaveButton)
        .variant(Variant::Danger)
        .icon(Icon::LogOut)
        .loading_maybe(leaving)
        .on_press_maybe(leaving.is_none().then_some(Msg::Leave))
}

/// The name of the network: the owner can change it.
fn name_line<'a>(page: &Page<'a, '_>) -> Option<Line<'a>> {
    let (lang, m, state) = (page.lang(), page.m(), page.state);
    let current = page.snapshot.network_name.as_deref();
    let line = Line::new(Item::NetworkName, lang.t(Key::SettingsNetworkName));
    let owner = page.snapshot.me.as_ref().is_some_and(|me| me.role == Role::Owner);
    if !owner {
        return current.map(|name| {
            line.note(m, lang.t(Key::SettingsNetworkNameOwnerOnly))
                .control(say::plain(m, name))
        });
    }
    let saving = page.ctx.loading(|p| *p == Purpose::RenameNetwork);
    let can_save = state.pending_network(current).is_some() && saving.is_none();
    let help = validate::network_name(&state.network)
        .err()
        .unwrap_or(Key::SettingsNetworkNameHint);
    let input = field_for(m, lang.t(Key::SettingsNetworkName), &state.network)
        .on_input(Msg::Network)
        .on_submit_maybe(can_save.then_some(Msg::SaveNetwork));
    let save = page
        .button(Key::Save)
        .variant(primary_when(can_save))
        .loading_maybe(saving)
        .on_press_maybe(can_save.then_some(Msg::SaveNetwork));
    Some(line.note(m, lang.t(help)).control(with_button(page, input, save)))
}

pub(super) fn groups<'a>(page: &Page<'a, '_>) -> Vec<Element<'a, Msg>> {
    let (lang, m) = (page.lang(), page.m());
    let mut first: Vec<Line<'a>> = name_line(page).into_iter().collect();
    first.push(
        Line::new(Item::Repair, lang.t(Key::RepairTitle))
            .note(m, lang.t(Key::RepairShort))
            .control(repair(page)),
    );
    let mut groups = vec![group(page, None, None, first)];
    if let Some(prefs) = shown(page) {
        let (now, tone) = transport_now(lang, page.snapshot, prefs);
        let transport = Line::new(Item::Transport, lang.t(Key::ServerTransportTitle))
            .detail(live_line(m, tone, now))
            .control(segments(
                page,
                names(lang, TRANSPORTS),
                &prefs.transport,
                Msg::Transport,
            ));
        let path = Line::new(Item::Path, lang.t(Key::PathChoiceTitle));
        let path = match path_now(lang, page.snapshot, prefs) {
            Some((now, tone)) => path.detail(live_line(m, tone, now)),
            None => path.note(m, lang.t(keys(&PATHS, &prefs.path).1)),
        };
        let path = path.control(segments(page, names(lang, PATHS), &prefs.path, Msg::Path));
        groups.push(group(
            page,
            Some(Key::ConnectionSection),
            Some(Key::ConnectionSectionText),
            vec![transport, path],
        ));
    }
    groups.push(group(
        page,
        Some(Key::DangerZone),
        None,
        vec![
            Line::new(Item::Leave, lang.t(Key::LeaveTitle))
                .note(m, lang.t(Key::LeaveShort))
                .control(leave(page)),
        ],
    ));
    groups
}

pub(super) fn detail<'a>(page: &Page<'a, '_>, item: Item) -> Detail<'a> {
    let lang = page.lang();
    let name = page.snapshot.network_name.as_deref().unwrap_or("Overlan");
    match (item, shown(page)) {
        (Item::Repair, _) => repair_detail(page),
        (Item::Leave, _) => Detail::new(
            Icon::LogOut,
            lang.t(Key::LeaveTitle),
            lang.t(Key::DangerZone),
            vec![action_card(
                page,
                lang.t(Key::LeaveBefore),
                lang.tf(Key::LeaveConfirmText, &[("network", name)]),
                Some(leave(page)),
            )],
        ),
        (Item::Transport, Some(prefs)) => Detail::new(
            Icon::Globe,
            lang.t(Key::ServerTransportTitle),
            transport_now(lang, page.snapshot, prefs).0,
            vec![radios(
                page.m(),
                explained(lang, TRANSPORTS),
                &prefs.transport,
                Msg::Transport,
            )],
        ),
        (Item::Path, Some(prefs)) => {
            let choice = lang.t(keys(&PATHS, &prefs.path).0);
            let mut body = vec![radios(page.m(), explained(lang, PATHS), &prefs.path, Msg::Path)];
            body.extend(network::ways(page.ctx, page.snapshot, Key::InUseWithEach));
            Detail::new(
                Icon::Route,
                lang.t(Key::PathChoiceTitle),
                lang.tf(Key::NowChosen, &[("choice", choice)]),
                body,
            )
        }
        _ => Detail::new(
            Icon::Network,
            lang.t(Key::SettingsNetworkName),
            name,
            vec![action_card(
                page,
                name,
                format!(
                    "{} {}",
                    lang.t(Key::SettingsNetworkNameHint),
                    lang.t(Key::NetworkNameRule)
                ),
                None,
            )],
        ),
    }
}

/// What repairing the network does.
pub(super) fn repair_detail<'a>(page: &Page<'a, '_>) -> Detail<'a> {
    let lang = page.lang();
    Detail::new(
        Icon::Wrench,
        lang.t(Key::RepairTitle),
        lang.t(Key::RepairWhen),
        vec![action_card(
            page,
            lang.t(Key::WhatItDoes),
            lang.t(Key::RepairWhat),
            Some(repair(page)),
        )],
    )
}

/// What the server connection is doing now, against what was chosen.
pub(super) fn transport_now(lang: Lang, snapshot: &Snapshot, prefs: ConnectionPrefs) -> (String, Color) {
    let retry = || snapshot.udp_retry_in_secs.unwrap_or(0).to_string();
    match (snapshot.status, snapshot.transport) {
        (Status::Connected, Some(Transport::Udp)) if prefs.transport == TransportChoice::Tcp => {
            (lang.t(Key::TransportNowUdpForcedTcp).to_owned(), color::WARN)
        }
        (Status::Connected, Some(Transport::Udp)) => {
            (lang.t(Key::TransportNowUdp).to_owned(), color::SUCCESS)
        }
        (Status::Connected, Some(Transport::Tcp)) => match prefs.transport {
            TransportChoice::Tcp => (lang.t(Key::TransportNowTcpChosen).to_owned(), color::SUCCESS),
            TransportChoice::Udp => (
                lang.tf(Key::TransportNowTcpForcedUdp, &[("secs", &retry())]),
                color::WARN,
            ),
            TransportChoice::Auto => (
                lang.tf(Key::TransportNowTcpBlocked, &[("secs", &retry())]),
                color::WARN,
            ),
        },
        _ => (lang.t(Key::TransportNowOffline).to_owned(), color::MUTED),
    }
}

/// Whether the chosen path is in use with every online member, when one
/// was chosen.
fn path_now(lang: Lang, snapshot: &Snapshot, prefs: ConnectionPrefs) -> Option<(String, Color)> {
    if prefs.path == PathChoice::Auto || snapshot.status != Status::Connected {
        return None;
    }
    let apart: Vec<_> = snapshot
        .members
        .iter()
        .filter_map(|m| m.note.filter(|_| m.online).map(|note| (m, note)))
        .collect();
    let names: Vec<&str> = apart.iter().map(|(m, _)| m.name.as_str()).collect();
    Some(if names.is_empty() {
        (lang.t(Key::PathNowAll).to_owned(), color::SUCCESS)
    } else if let [(member, note)] = apart.as_slice() {
        // One member: the reason itself, not a pointer to it.
        (members::note_text(lang, member, *note), color::WARN)
    } else {
        (
            lang.tf(Key::PathNowSome, &[("names", &names.join(", "))]),
            color::WARN,
        )
    })
}

/// A colored dot and a sentence that may wrap.
fn live_line<'a>(m: &Metrics, tone: Color, body: String) -> Element<'a, Msg> {
    row![
        container(dot_of(tone)).padding(Padding::ZERO.top(6.0)),
        say::small(m, body)
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
            .width(Length::Fill),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Start)
    .into()
}
