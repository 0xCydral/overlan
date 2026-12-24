//! The inspector about a person: what they play, how this PC reaches them
//! and the numbers behind it.

use iced::widget::{column, container, row, space, text};
use iced::{Alignment, Color, Element, Length};
use overlan_ipc::{Member, PathChoice, PathInfo, PathKind, PathRole, Status};
use overlan_ui::icon::Icon;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XM};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::avatar::playing;
use overlan_ui::widget::button::{button, icon_button};
use overlan_ui::widget::kit::{Tone, chip};
use overlan_ui::widget::menu::more_button;
use overlan_ui::widget::ping::quantity;
use overlan_ui::widget::plane::card;
use overlan_ui::widget::property::{Fact, fact, facts, help, help_fact};
use overlan_ui::widget::route::{End, Middle, RouteMap, Standby, ping_scale, route_map, route_mark};
use overlan_ui::widget::say;
use overlan_ui::widget::section::{divider, empty, heading, section};
use overlan_ui::widget::tooltip::{Position, explain_with, tip};
use overlan_ui::widget::truncate::truncate;

use super::list::{band, game_card, role_key, router_note};
use super::{
    Msg, OWN_VERSION, State, View, copy_text, direct_text, nat_key, note_text, path_name, reason_text,
    route_look, stability, version_tone,
};
use crate::format;
use crate::i18n::Key;
use crate::screen::shell::{self, Subject, wrapped};

/// The inspector about `member`.
pub(super) fn inspector<'a>(state: &State, v: View<'a>, member: &'a Member) -> Element<'a, Msg> {
    let lang = v.ctx.lang;
    let frame = &v.ctx.frame;
    let m = &frame.m;
    let node = member.node_id;
    let state_line = if member.online {
        (lang.t(Key::StatusOnline).to_owned(), color::SUCCESS)
    } else {
        (last_seen(v, member), color::TEXT_2)
    };
    let named = |icon: Icon, key: Key, tip_key: Key, message: Option<Msg>| -> Element<'a, Msg> {
        let folded = frame.inspector < 740.0;
        let item = button(lang.t(key))
            .icon(icon)
            .metrics(m)
            .folded(folded)
            .on_press_maybe(message);
        tip(item, lang.t(tip_key), Position::Bottom)
    };
    let mut actions: Vec<Element<'a, Msg>> = Vec::new();
    if !frame.narrow && !state.open {
        actions.push(tip(
            icon_button(Icon::PanelRight).metrics(m).on_press(Msg::Open(node)),
            lang.t(Key::MenuDetails),
            Position::Bottom,
        ));
    }
    let connected = v.snapshot.status == Status::Connected;
    actions.push(named(
        Icon::AtSign,
        Key::Mention,
        Key::MenuMention,
        connected.then(|| Msg::Mention(member.name.clone())),
    ));
    actions.push(named(
        Icon::Copy,
        Key::CopyAddress,
        Key::CopyAddress,
        Some(Msg::Copy(copy_text(member))),
    ));
    actions.push(more_button(lang.t(Key::MenuMore), move |at| Msg::Menu(at, node)));

    let subject = Subject {
        mark: Some(playing(
            &member.name,
            52.0,
            member.online,
            v.plays(member).is_some(),
        )),
        title: member.name.clone(),
        line: vec![
            state_line,
            (lang.t(role_key(member.role)).to_owned(), color::TEXT_2),
            (member.address.to_string(), color::TEXT_2),
        ],
        actions,
        back: state
            .open
            .then(|| (lang.t(Key::NavMembers).to_owned(), Msg::Back)),
    };
    let body = if member.online {
        column![]
            .push(game_card(v, member))
            .push(
                column![
                    heading(m, lang.t(Key::HowYouConnect), None, Some(about_routes(v))),
                    connection(v, member)
                ]
                .spacing(SPACE_MD),
            )
            .push((!member.paths.is_empty()).then(|| technical(v, member)))
            .push(card(details(v, member)))
            .push(frame.large().then(|| kinds(v, member)))
    } else {
        column![
            card(empty(
                m,
                Icon::Clock,
                lang.t(Key::MemberOfflineTitle),
                lang.t(Key::MemberOfflineText),
                None,
            )),
            section(m, lang.t(Key::InThisNetwork), card(away(v, member))),
        ]
    };
    shell::inspector(frame, subject, body.spacing(m.gap))
}

fn last_seen(v: View<'_>, member: &Member) -> String {
    let lang = v.ctx.lang;
    if v.snapshot.status == Status::Connecting {
        return lang.t(Key::StatusConnecting).to_owned();
    }
    let ago = format::ago(lang, format::unix_now(), member.last_seen);
    lang.tf(Key::LastSeen, &[("ago", &ago)])
}

// ----- how you connect -----------------------------------------------------

/// A mark that explains the kinds of route.
fn about_routes<'a>(v: View<'_>) -> Element<'a, Msg> {
    explain_with(
        Icon::Help.glyph(16.0, color::MUTED),
        Some(Icon::Route),
        v.ctx.lang.t(Key::ColumnRoute),
        v.ctx.lang.t(Key::RouteHelp),
        Position::Left,
    )
}

/// The ping, the route in use and why, the drawing and the scale.
fn connection<'a>(v: View<'a>, member: &'a Member) -> Element<'a, Msg> {
    let lang = v.ctx.lang;
    let m = &v.ctx.frame.m;
    let compact = v.ctx.frame.inspector < 600.0;
    let figure: Element<'a, Msg> = match member.quality.rtt_ms {
        Some(ms) => quantity(ms.to_string(), "ms", m.figure, color::TEXT),
        None => say::title(m, "\u{2014}").color(color::MUTED).into(),
    };
    let route = match member.paths.iter().find(|p| p.role == PathRole::Main && !p.dead) {
        Some(path) => path_name(lang, path, &v.snapshot.members),
        None => lang
            .t(member.path.map_or(Key::Measuring, |kind| route_look(kind).1))
            .to_owned(),
    };
    let (why, tone) = why(v, member);
    let mut reason =
        column![say::strong(m, route), wrapped(say::quiet(m, why).color(tone))].width(Length::Fill);
    if member.racing {
        reason = reason.push(wrapped(say::small(m, lang.t(Key::RacingNote))));
    }
    let mut lead = row![figure, reason].spacing(SPACE_LG).align_y(Alignment::Center);
    let mut card_body = column![].spacing(SPACE_XM);
    if compact {
        card_body = card_body.push(column![lead, figures(v, member, true)].spacing(SPACE_MD));
    } else {
        lead = lead.push(figures(v, member, false));
        card_body = card_body.push(lead);
    }
    card_body = card_body.push(route_map(m, map(v, member), compact));
    if let Some(ms) = member.quality.rtt_ms {
        let others = v
            .online()
            .filter(|other| other.node_id != member.node_id)
            .filter_map(|other| other.quality.rtt_ms)
            .collect();
        let bands = [
            (Key::BandGood, Key::BandGoodRange),
            (Key::BandMid, Key::BandMidRange),
            (Key::BandBad, Key::BandBadRange),
        ]
        .map(|(name, range)| (lang.t(name).to_owned(), lang.t(range).to_owned()));
        card_body = card_body.push(ping_scale(m, ms, others, bands, compact));
    }
    card(container(card_body).padding(if compact { SPACE_LG } else { SPACE_XM })).into()
}

/// Why this route, and in amber when it is not the one asked for.
fn why(v: View<'_>, member: &Member) -> (String, Color) {
    let lang = v.ctx.lang;
    let chosen = v.snapshot.connection.unwrap_or_default().path;
    if let Some(note) = member.note {
        (note_text(lang, member, note), color::WARN)
    } else if chosen != PathChoice::Auto && member.path.is_some() {
        (lang.t(Key::PathChosenByYou).to_owned(), color::TEXT_2)
    } else if let Some(route) = &member.route {
        (reason_text(lang, route), color::TEXT_2)
    } else {
        (lang.t(Key::ReasonMeasuring).to_owned(), color::TEXT_2)
    }
}

/// Stability, ping variation and loss.
fn figures<'a>(v: View<'_>, member: &Member, compact: bool) -> Element<'a, Msg> {
    let lang = v.ctx.lang;
    let m = &v.ctx.frame.m;
    let strong = |content: String, tone: Color| -> Element<'a, Msg> {
        say::strong(m, content)
            .color(tone)
            .wrapping(text::Wrapping::None)
            .into()
    };
    let dash = || strong("\u{2014}".to_owned(), color::MUTED);
    let steady = stability(member.quality).map_or_else(
        || strong(lang.t(Key::Measuring).to_owned(), color::TEXT_2),
        |(key, tone)| strong(lang.t(key).to_owned(), tone),
    );
    let jitter = member
        .quality
        .jitter_ms
        .map_or_else(dash, |ms| quantity(ms.to_string(), "ms", m.body, color::TEXT));
    let loss = member.quality.loss_pct.map_or_else(dash, |loss| {
        strong(
            format!("{loss}%"),
            if loss > 0 { color::WARN } else { color::TEXT },
        )
    });
    let values = [
        (
            help(lang.t(Key::PropStability), lang.t(Key::PropStabilityHelp)),
            steady,
        ),
        (help(lang.t(Key::StatJitter), lang.t(Key::JitterHelp)), jitter),
        (say::small(m, lang.t(Key::StatLoss)).into(), loss),
    ];
    if compact {
        let mut line = row![].align_y(Alignment::Center);
        for (index, (label, value)) in values.into_iter().enumerate() {
            if index > 0 {
                line = line.push(space::horizontal());
            }
            line = line.push(row![label, value].spacing(SPACE_SM).align_y(Alignment::Center));
        }
        line.into()
    } else {
        row(values.map(|(label, value)| column![label, value].align_x(Alignment::End).into()))
            .spacing(SPACE_XL)
            .into()
    }
}

/// What the drawing shows: the route in use, and the one that waits.
fn map(v: View<'_>, member: &Member) -> RouteMap {
    let lang = v.ctx.lang;
    let members = &v.snapshot.members;
    let main = member.paths.iter().find(|p| p.role == PathRole::Main && !p.dead);
    let middle = match member.path {
        None => Middle::Waiting(lang.t(Key::Measuring).to_owned()),
        Some(kind) => {
            let (icon, key) = route_look(kind);
            match kind {
                PathKind::Direct => Middle::Tag(icon, lang.t(key).to_owned()),
                PathKind::Relay => Middle::Stop(icon, lang.t(key).to_owned()),
                PathKind::Shortcut => Middle::Stop(
                    icon,
                    main.map_or_else(|| lang.t(key).to_owned(), |path| path_name(lang, path, members)),
                ),
            }
        }
    };
    let waiting = |role: PathRole| {
        member
            .paths
            .iter()
            .find(|p| p.role == role && !p.dead && Some(p.kind) != member.path)
    };
    // The route that already gets a copy is the first to take over.
    let standby = waiting(PathRole::Copies)
        .or_else(|| waiting(PathRole::Standby))
        .map(|path| {
            let role = lang.t(path_role(path).0);
            let leg = |ms: Option<u32>| ms.map(|ms| format!("{ms} ms"));
            Standby {
                icon: route_look(path.kind).0,
                title: path_name(lang, path, members),
                caption: match path.quality.rtt_ms {
                    Some(ms) => format!("{role}, {ms} ms"),
                    None => role.to_owned(),
                },
                legs: if path.kind == PathKind::Relay {
                    [leg(v.snapshot.server_quality.rtt_ms), leg(member.server_rtt_ms)]
                } else {
                    [None, None]
                },
            }
        });
    RouteMap {
        me: End {
            name: v
                .snapshot
                .me
                .as_ref()
                .map_or_else(|| "?".to_owned(), |me| me.name.clone()),
            caption: lang.t(Key::ThisDevice).to_owned(),
        },
        them: End {
            name: member.name.clone(),
            caption: member.address.to_string(),
        },
        middle,
        standby,
        ping: member.quality.rtt_ms,
    }
}

// ----- technical details ---------------------------------------------------

/// What a measured path does, and its tone.
const fn path_role(path: &PathInfo) -> (Key, Tone) {
    if path.dead {
        return (Key::PathDead, Tone::Danger);
    }
    match path.role {
        PathRole::Main => (Key::RoleInUse, Tone::Accent),
        PathRole::Copies => (Key::RoleCopies, Tone::Neutral),
        PathRole::Standby => (Key::RoleStandby, Tone::Neutral),
    }
}

/// Widths of the number columns of the table of routes.
const NUMBERS: [f32; 3] = [50.0, 44.0, 48.0];
/// Height of a line of the table of routes.
const LINE: f32 = 46.0;

/// The measured routes, with their numbers.
fn technical<'a>(v: View<'a>, member: &'a Member) -> Element<'a, Msg> {
    let lang = v.ctx.lang;
    let m = &v.ctx.frame.m;
    let since = member
        .route
        .as_ref()
        .and_then(|route| route.since_switch_secs)
        .map(|secs| {
            say::small(
                m,
                format!("{} {}", lang.t(Key::OnPathFor), format::span(u64::from(secs))),
            )
            .into()
        });
    let compact = v.ctx.frame.inspector < 600.0;
    let status = if compact {
        // As wide as the longest state needs, so the names keep the rest.
        let longest = member
            .paths
            .iter()
            .map(|path| lang.t(path_role(path).0).chars().count())
            .max()
            .unwrap_or(0);
        #[allow(clippy::cast_precision_loss)]
        let width = longest as f32 * 6.4 + 34.0;
        Length::Fixed(width)
    } else {
        Length::FillPortion(6)
    };
    let name = |key: Key| {
        say::small(m, lang.t(key))
            .color(color::MUTED)
            .wrapping(text::Wrapping::None)
    };
    let mut head = row![
        name(Key::ColumnRoute).width(Length::FillPortion(12)),
        name(Key::PropStatus).width(status),
    ]
    .spacing(SPACE_SM);
    for (key, width) in [Key::ColumnPing, Key::StatLoss, Key::StatScore]
        .into_iter()
        .zip(NUMBERS)
    {
        head = head.push(name(key).width(width).align_x(Alignment::End));
    }
    let mut table = column![
        container(head)
            .padding([0.0, SPACE_LG])
            .height(34)
            .align_y(Alignment::Center)
    ];
    for path in &member.paths {
        table = table.push(divider()).push(path_line(v, path, status));
    }
    column![
        heading(m, lang.t(Key::DetailsTechnical), None, since),
        card(table)
    ]
    .spacing(SPACE_MD)
    .into()
}

/// One measured route: its name, what it does and its numbers.
fn path_line<'a>(v: View<'_>, path: &PathInfo, status: Length) -> Element<'a, Msg> {
    let lang = v.ctx.lang;
    let m = &v.ctx.frame.m;
    let used = path.role == PathRole::Main && !path.dead;
    let (tone, mark, font) = if used {
        (color::TEXT, color::ACCENT_TEXT, font::SEMIBOLD)
    } else {
        (color::TEXT_SOFT, color::MUTED, font::BODY)
    };
    let (icon, _) = route_look(path.kind);
    let name = truncate(path_name(lang, path, &v.snapshot.members))
        .size(m.body)
        .font(font)
        .color(tone)
        .width(Length::Fill);
    let (role, role_tone) = path_role(path);
    let number = |value: Option<String>| -> Element<'a, Msg> {
        say::strong(m, value.unwrap_or_else(|| "\u{2014}".to_owned()))
            .color(tone)
            .into()
    };
    let numbers = [
        match path.quality.rtt_ms.filter(|_| !path.dead) {
            Some(ms) => quantity(ms.to_string(), "ms", m.body, tone),
            None => number(None),
        },
        number(path.quality.loss_pct.map(|loss| format!("{loss}%"))),
        number(path.score_ms.map(|score| score.to_string())),
    ];
    let mut line = row![
        row![icon.glyph(16.0, mark), name]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center)
            .width(Length::FillPortion(12)),
        container(chip(m, role_tone, lang.t(role), used)).width(status),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    for (value, width) in numbers.into_iter().zip(NUMBERS) {
        line = line.push(container(value).align_right(width));
    }
    container(line)
        .padding([0.0, SPACE_LG])
        .height(LINE)
        .align_y(Alignment::Center)
        .into()
}

/// The facts behind the route, and about the person.
fn details<'a>(v: View<'_>, member: &Member) -> Element<'a, Msg> {
    let lang = v.ctx.lang;
    let m = &v.ctx.frame.m;
    let mut list = vec![
        fact(
            m,
            lang.t(Key::DetailDirect),
            direct_text(lang, member.direct),
            lang.t(Key::KindDirectText),
        ),
        Fact {
            label: help_fact(m, lang.t(Key::TheirRouter), lang.t(Key::RouterHelp)),
            value: say::strong(m, lang.t(nat_key(member.nat_strict))).into(),
            note: lang.t(router_note(member.nat_strict)).to_owned(),
        },
    ];
    if let Some(ms) = member.server_rtt_ms {
        list.push(Fact {
            label: say::quiet(m, lang.t(Key::TheirServerPing)).into(),
            value: quantity(ms.to_string(), "ms", m.body, color::TEXT),
            note: lang.t(band(ms)).to_owned(),
        });
    }
    if let Some(route) = &member.route {
        list.push(fact(
            m,
            lang.t(Key::PathChanges),
            route.recent_switches.to_string(),
            "",
        ));
        let next = if route.hold_left_secs == 0 {
            lang.t(Key::NextSwitchNow).to_owned()
        } else {
            lang.tf(Key::Seconds, &[("n", &route.hold_left_secs.to_string())])
        };
        list.push(Fact {
            label: help_fact(m, lang.t(Key::NextSwitch), lang.t(Key::NextSwitchHelp)),
            value: say::strong(m, next).into(),
            note: String::new(),
        });
    }
    list.push(version(v, member));
    list.push(role(v, member));
    // Side by side only where the longest label and its value both fit.
    let columns = if v.ctx.frame.inspector < 640.0 { 1 } else { 2 };
    facts(m, list, columns, SPACE_LG)
}

/// The version they run: games together need the same one.
fn version<'a>(v: View<'_>, member: &Member) -> Fact<'a, Msg> {
    let lang = v.ctx.lang;
    let m = &v.ctx.frame.m;
    let (value, tone, note) = match member.version.as_deref() {
        Some(version) if version == OWN_VERSION => (version, version_tone(version), Key::VersionSame),
        Some(version) => (version, version_tone(version), Key::VersionOther),
        None => (lang.t(Key::AppUnknown), color::TEXT_2, Key::VersionOther),
    };
    Fact {
        label: help_fact(m, lang.t(Key::TheirApp), lang.t(Key::AppOlderTip)),
        value: say::strong(m, value.to_owned()).color(tone).into(),
        note: if member.version.is_some() {
            lang.t(note).to_owned()
        } else {
            String::new()
        },
    }
}

fn role<'a>(v: View<'_>, member: &Member) -> Fact<'a, Msg> {
    let lang = v.ctx.lang;
    fact(
        &v.ctx.frame.m,
        lang.t(Key::Role),
        lang.t(role_key(member.role)),
        lang.t(Key::NoteRole),
    )
}

/// What is known about someone who is away.
fn away<'a>(v: View<'_>, member: &Member) -> Element<'a, Msg> {
    let lang = v.ctx.lang;
    let m = &v.ctx.frame.m;
    let ago = format::ago(lang, format::unix_now(), member.last_seen);
    let list = vec![
        fact(m, lang.t(Key::LastOnline), ago, ""),
        role(v, member),
        fact(m, lang.t(Key::PropAddress), member.address.to_string(), ""),
        version(v, member),
    ];
    let columns = if v.ctx.frame.inspector < 640.0 { 1 } else { 2 };
    facts(m, list, columns, SPACE_LG)
}

/// The three kinds of route in plain words, on a large window.
fn kinds<'a>(v: View<'_>, member: &Member) -> Element<'a, Msg> {
    let lang = v.ctx.lang;
    let m = &v.ctx.frame.m;
    let list = [
        (PathKind::Direct, Key::KindDirectText),
        (PathKind::Relay, Key::KindServerText),
        (PathKind::Shortcut, Key::KindShortcutText),
    ];
    let mut body = column![];
    for (index, (kind, what)) in list.into_iter().enumerate() {
        let (icon, name) = route_look(kind);
        let used = member.path == Some(kind);
        if index > 0 {
            body = body.push(divider());
        }
        body = body.push(
            container(
                row![
                    route_mark(icon, used),
                    column![say::strong(m, lang.t(name)), wrapped(say::quiet(m, lang.t(what)))]
                        .width(Length::Fill),
                ]
                .push(used.then(|| chip(m, Tone::Accent, lang.t(Key::RoleInUse), true)))
                .spacing(14)
                .align_y(Alignment::Center),
            )
            .padding([SPACE_MD, SPACE_LG]),
        );
    }
    section(
        m,
        lang.tf(Key::HowDataReaches, &[("name", &member.name)]),
        card(body),
    )
}
