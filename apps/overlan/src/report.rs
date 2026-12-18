//! A plain-text diagnostics report of the current state: this device, the
//! server and every path to every member. It is copied to the clipboard
//! from Settings and is meant to be pasted when asking for help, so it is
//! always in English and stable to read.

use std::fmt::Write as _;

use overlan_ipc::{
    DirectState, Member, PathKind, PathRole, Quality, Role, RouteReason, Snapshot, Status, Transport,
};

/// Builds the report for `snapshot`; `app_version` is the GUI's version.
pub(crate) fn build(snapshot: &Snapshot, app_version: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Overlan diagnostics");
    let _ = writeln!(out, "app {app_version}, service {}", snapshot.service_version);
    let _ = writeln!(out, "status: {}", status(snapshot.status));
    if let Some(name) = &snapshot.network_name {
        let _ = writeln!(out, "network: {name}");
    }
    if let Some(me) = &snapshot.me {
        let role = match me.role {
            Role::Owner => "owner",
            Role::Member => "member",
        };
        let _ = writeln!(
            out,
            "this device: {} ({}), {role}, node {}",
            me.name, me.address, me.node_id
        );
    }

    let mut server = String::from("server:");
    if let Some(addr) = snapshot.server_address {
        let _ = write!(server, " {addr}");
    }
    if let Some(transport) = snapshot.transport {
        let _ = write!(
            server,
            " over {}",
            match transport {
                Transport::Udp => "UDP",
                Transport::Tcp => "TCP",
            }
        );
    }
    let _ = writeln!(out, "{server}, {}", quality(snapshot.server_quality));
    let _ = writeln!(
        out,
        "public address: {}, router: {}",
        snapshot
            .public_address
            .map_or_else(|| "unknown".to_owned(), |a| a.to_string()),
        nat(snapshot.nat_strict)
    );
    if let Some(connection) = snapshot.connection {
        let retry = snapshot
            .udp_retry_in_secs
            .map(|s| format!(", UDP retry in {s} s"))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "chosen: transport {:?}, path {:?}{retry}",
            connection.transport, connection.path
        );
    }

    let _ = writeln!(out, "\nmembers ({}):", snapshot.members.len());
    for member in &snapshot.members {
        member_lines(&mut out, member, &snapshot.members);
    }
    out
}

fn member_lines(out: &mut String, member: &Member, all: &[Member]) {
    if !member.online {
        let _ = writeln!(
            out,
            "- {} ({}) offline, last seen at unix {}",
            member.name, member.address, member.last_seen
        );
        return;
    }
    let path = member.path.map_or("none", kind);
    let _ = writeln!(
        out,
        "- {} ({}) online via {path}, {}{}",
        member.name,
        member.address,
        quality(member.quality),
        if member.racing { ", racing" } else { "" }
    );
    if let Some(route) = &member.route {
        let reason = match route.reason {
            RouteReason::Measuring => "measuring".to_owned(),
            RouteReason::Only => "only working path".to_owned(),
            RouteReason::Fastest => "fastest".to_owned(),
            RouteReason::Switched => "switched (clearly faster)".to_owned(),
            RouteReason::Replaced => "replaced a dead path".to_owned(),
            RouteReason::Confirming { to, count, needed } => {
                format!("{} faster, confirming {count}/{needed}", kind(to))
            }
            RouteReason::Holding { to } => format!("{} faster, holding", kind(to)),
        };
        let _ = writeln!(
            out,
            "    route: {reason}; switches in 5 min: {}; hold left: {} s; on this path: {}",
            route.recent_switches,
            route.hold_left_secs,
            route
                .since_switch_secs
                .map_or_else(|| "since connect".to_owned(), |s| format!("{s} s"))
        );
    }
    let direct = match member.direct {
        DirectState::Open => "open".to_owned(),
        DirectState::Punching => "punching".to_owned(),
        DirectState::ManyDoors { attempt } => format!("many doors, attempt {attempt}"),
        DirectState::Retrying {
            attempts,
            retry_in_secs,
        } => format!("closed, {attempts} attempts, next in {retry_in_secs} s"),
        DirectState::BothStrict => "impossible (both routers strict)".to_owned(),
        DirectState::Unavailable => "unavailable".to_owned(),
    };
    let _ = writeln!(
        out,
        "    direct: {direct}; their router: {}; their server ping: {}; app: {}",
        nat(member.nat_strict),
        member
            .server_rtt_ms
            .map_or_else(|| "?".to_owned(), |ms| format!("{ms} ms")),
        member.version.as_deref().unwrap_or("unknown")
    );
    if let Some(note) = member.note {
        let _ = writeln!(out, "    chosen path not in use: {note:?}");
    }
    for path in &member.paths {
        let role = if path.dead {
            "dead"
        } else {
            match path.role {
                PathRole::Main => "main",
                PathRole::Copies => "copies",
                PathRole::Standby => "standby",
            }
        };
        let name = match path.kind {
            PathKind::Shortcut => {
                let via = path
                    .detail
                    .as_deref()
                    .and_then(|id| id.parse::<u32>().ok())
                    .and_then(|id| all.iter().find(|m| m.node_id == id))
                    .map_or("?", |m| m.name.as_str());
                format!("shortcut via {via}")
            }
            PathKind::Direct => format!("direct {}", path.detail.as_deref().unwrap_or("")),
            PathKind::Relay => "relay".to_owned(),
        };
        let _ = writeln!(
            out,
            "      {name}: {role}, {}, score {}",
            quality(path.quality),
            path.score_ms.map_or_else(|| "-".to_owned(), |s| s.to_string())
        );
    }
}

const fn status(status: Status) -> &'static str {
    match status {
        Status::NotJoined => "not joined",
        Status::Joining => "joining",
        Status::Disconnected => "disconnected",
        Status::Connecting => "connecting",
        Status::Connected => "connected",
        Status::Removed => "removed",
    }
}

const fn kind(kind: PathKind) -> &'static str {
    match kind {
        PathKind::Direct => "direct",
        PathKind::Relay => "relay",
        PathKind::Shortcut => "shortcut",
    }
}

const fn nat(strict: Option<bool>) -> &'static str {
    match strict {
        Some(true) => "strict",
        Some(false) => "normal",
        None => "unknown",
    }
}

fn quality(q: Quality) -> String {
    let opt = |v: Option<u32>, unit: &str| v.map_or_else(|| "?".to_owned(), |v| format!("{v}{unit}"));
    format!(
        "ping {}, loss {}, jitter {}",
        opt(q.rtt_ms, " ms"),
        opt(q.loss_pct.map(u32::from), "%"),
        opt(q.jitter_ms, " ms")
    )
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use overlan_ipc::{PathInfo, RouteInfo, SelfInfo};

    use super::*;

    #[test]
    fn the_report_names_every_path_and_decision() {
        let member = Member {
            node_id: 3,
            name: "Akira".into(),
            address: Ipv4Addr::new(10, 88, 0, 3),
            role: Role::Member,
            online: true,
            last_seen: 0,
            hosting: None,
            path: Some(PathKind::Relay),
            quality: Quality {
                rtt_ms: Some(43),
                loss_pct: Some(0),
                jitter_ms: Some(2),
            },
            server_rtt_ms: Some(40),
            paths: vec![
                PathInfo {
                    kind: PathKind::Relay,
                    detail: None,
                    role: PathRole::Main,
                    score_ms: Some(44),
                    quality: Quality {
                        rtt_ms: Some(43),
                        loss_pct: Some(0),
                        jitter_ms: Some(2),
                    },
                    dead: false,
                },
                PathInfo {
                    kind: PathKind::Direct,
                    detail: Some("38.250.148.170:1198".into()),
                    role: PathRole::Standby,
                    score_ms: Some(70),
                    quality: Quality::default(),
                    dead: false,
                },
            ],
            route: Some(RouteInfo {
                reason: RouteReason::Fastest,
                hold_left_secs: 0,
                recent_switches: 1,
                since_switch_secs: Some(90),
            }),
            direct: DirectState::Open,
            nat_strict: Some(true),
            racing: false,
            up_to_date: Some(true),
            version: Some("0.14.0".into()),
            note: None,
        };
        let snapshot = Snapshot {
            service_version: "0.3.2".into(),
            status: Status::Connected,
            network_name: Some("LAN".into()),
            me: Some(SelfInfo {
                node_id: 1,
                name: "Jean".into(),
                address: Ipv4Addr::new(10, 88, 0, 2),
                role: Role::Owner,
            }),
            transport: Some(Transport::Udp),
            reports: false,
            server_quality: Quality::default(),
            server_address: Some("130.94.105.228:443".parse().unwrap_or_else(|_| unreachable!())),
            public_address: None,
            nat_strict: Some(false),
            members: vec![member],
            hosting: None,
            chat: Vec::new(),
            problem: None,
            update: None,
            update_channel: None,
            connection: Some(overlan_ipc::ConnectionPrefs::default()),
            udp_retry_in_secs: None,
        };
        let report = build(&snapshot, "0.3.2");
        assert!(report.contains("server: 130.94.105.228:443 over UDP"), "{report}");
        assert!(
            report.contains("- Akira (10.88.0.3) online via relay, ping 43 ms"),
            "{report}"
        );
        assert!(
            report.contains("route: fastest; switches in 5 min: 1"),
            "{report}"
        );
        assert!(report.contains("direct 38.250.148.170:1198: standby"), "{report}");
        assert!(report.contains("their router: strict"), "{report}");
    }
}
