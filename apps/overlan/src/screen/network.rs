//! What the inspectors of Settings and Admin tell about the network around
//! their subject: this PC's connection, the way to each member and what the
//! words mean.

use iced::Element;
use iced::widget::container;
use overlan_ipc::{Member, PathKind, Snapshot, Status, Transport, TransportChoice};
use overlan_ui::icon::Icon;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::SPACE_LG;
use overlan_ui::widget::kinds::kinds;
use overlan_ui::widget::path_map::{Reached, Way, path_map};
use overlan_ui::widget::ping::quantity;
use overlan_ui::widget::plane::card;
use overlan_ui::widget::property::{Fact, fact, facts};
use overlan_ui::widget::say;
use overlan_ui::widget::section::section;

use super::Ctx;
use super::members::nat_key;
use crate::i18n::Key;

/// A ping in a line of facts, level with its label.
pub(super) fn ping_value<'a, M: 'a>(ctx: &Ctx<'_>, ms: u32) -> Element<'a, M> {
    container(quantity(ms.to_string(), "ms", ctx.frame.m.body, color::TEXT))
        .center_y(20)
        .into()
}

/// The ping to the server, the transport, the router and the address of this
/// PC.
pub(super) fn your_connection<'a, M: 'a>(ctx: &Ctx<'_>, snapshot: &Snapshot) -> Element<'a, M> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let connected = snapshot.status == Status::Connected;
    let ping = snapshot.server_quality.rtt_ms.filter(|_| connected);
    let ping: Element<'a, M> = match ping {
        Some(ms) => ping_value(ctx, ms),
        None => say::strong(m, "\u{2014}").into(),
    };
    let (transport, meaning) = match snapshot.transport.filter(|_| connected) {
        Some(Transport::Udp) => (lang.t(Key::TransportUdp), lang.t(Key::UdpNote)),
        Some(Transport::Tcp) => {
            let chosen = snapshot
                .connection
                .is_some_and(|c| c.transport == TransportChoice::Tcp);
            let name = if chosen {
                Key::TransportTcpChosen
            } else {
                Key::TransportTcp
            };
            (lang.t(name), lang.t(Key::TcpNote))
        }
        None => ("\u{2014}", ""),
    };
    let router = match snapshot.nat_strict {
        Some(true) => lang.t(Key::RouterStrictNote),
        Some(false) => lang.t(Key::RouterNormalNote),
        None => "",
    };
    let address = snapshot
        .me
        .as_ref()
        .map_or_else(|| "\u{2014}".to_owned(), |me| me.address.to_string());
    let list = vec![
        Fact {
            label: say::quiet(m, lang.t(Key::ServerPing)).into(),
            value: ping,
            note: lang.t(Key::ServerPingNote).to_owned(),
        },
        fact(m, lang.t(Key::StatTransport), transport, meaning),
        fact(
            m,
            lang.t(Key::YourRouter),
            lang.t(nat_key(snapshot.nat_strict)),
            router,
        ),
        fact(m, lang.t(Key::PropAddress), address, lang.t(Key::AddressNote)),
    ];
    section(m, lang.t(Key::YourConnection), card(facts(m, list, 2, SPACE_LG)))
}

/// The way to every member who is online, or `None` while there is nobody or
/// this PC is not connected.
pub(super) fn ways<'a, M: 'a>(ctx: &Ctx<'_>, snapshot: &Snapshot, title: Key) -> Option<Element<'a, M>> {
    let lang = ctx.lang;
    let me = snapshot
        .me
        .as_ref()
        .filter(|_| snapshot.status == Status::Connected)?;
    let reached = |member: &Member| {
        let (way, name) = way_of(member.path);
        Reached {
            name: member.name.clone(),
            way,
            route: lang.t(name).to_owned(),
            ping: member.quality.rtt_ms,
        }
    };
    let others: Vec<Reached> = snapshot
        .members
        .iter()
        .filter(|member| member.online)
        .map(reached)
        .collect();
    if others.is_empty() {
        return None;
    }
    let map = path_map(
        &ctx.frame.m,
        (&me.name, lang.t(Key::ThisDevice)),
        others,
        ctx.frame.inspector - (ctx.frame.m.pad - 2.0) * 2.0,
    );
    Some(section(&ctx.frame.m, lang.t(title), map))
}

/// What UDP, TCP and the kinds of routers mean.
pub(super) fn good_to_know<'a, M: 'a>(ctx: &Ctx<'_>) -> Element<'a, M> {
    let list = [
        (Icon::Route, Key::TransportUdp, Key::UdpNote),
        (Icon::Globe, Key::TcpName, Key::TcpMeaning),
        (Icon::Wifi, Key::RouterNormal, Key::RouterNormalNote),
        (Icon::Shield, Key::RouterStrict, Key::RouterStrictNote),
    ]
    .map(|(icon, name, meaning)| (icon, ctx.lang.t(name).to_owned(), ctx.lang.t(meaning).to_owned()));
    section(
        &ctx.frame.m,
        ctx.lang.t(Key::GoodToKnow),
        kinds(&ctx.frame.m, list),
    )
}

/// What the owner and the members of a network do.
pub(super) fn roles<'a, M: 'a>(ctx: &Ctx<'_>) -> Element<'a, M> {
    let list = [
        (Icon::Crown, Key::RoleOwner, Key::RoleOwnerHelp),
        (Icon::User, Key::RoleMember, Key::RoleMemberHelp),
    ]
    .map(|(icon, name, meaning)| (icon, ctx.lang.t(name).to_owned(), ctx.lang.t(meaning).to_owned()));
    section(
        &ctx.frame.m,
        ctx.lang.t(Key::SettingsRole),
        kinds(&ctx.frame.m, list),
    )
}

/// How a member is reached, and the name of it. Before a path is known the
/// drawing keeps them at the server, but the words do not claim it.
const fn way_of(path: Option<PathKind>) -> (Way, Key) {
    match path {
        Some(PathKind::Direct) => (Way::Direct, Key::PathDirect),
        Some(PathKind::Shortcut) => (Way::Shortcut, Key::PathShortcut),
        Some(PathKind::Relay) => (Way::Server, Key::RouteServer),
        None => (Way::Server, Key::Measuring),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_member_without_a_path_is_not_said_to_use_the_server() {
        assert_eq!(way_of(None).1, Key::Measuring);
        assert_eq!(way_of(Some(PathKind::Relay)).1, Key::RouteServer);
    }
}
