//! Mapping between engine/protocol types and IPC types.

use overlan_core::{
    DirectStatus, Path, PathNote, PathPreference, PathRole, PeerView, Preferences, RouteReason,
    ServerTransport, TransportPreference, stats::LinkQuality,
};
use overlan_ipc as ipc;
use overlan_proto::NodeId;
use overlan_proto::control::{AdminError, AdminResponse, ChatEntry, ServerMessage};
use overlan_proto::limits::MAX_CONTROL_LEN;
use overlan_proto::types::{Hosting, Role};

pub(crate) fn role(role: Role) -> ipc::Role {
    match role {
        Role::Member => ipc::Role::Member,
        Role::Owner => ipc::Role::Owner,
    }
}

pub(crate) fn quality(q: LinkQuality) -> ipc::Quality {
    ipc::Quality {
        rtt_ms: q.rtt_ms,
        loss_pct: q.loss_pct,
        jitter_ms: q.jitter_ms,
    }
}

pub(crate) fn transport(t: ServerTransport) -> ipc::Transport {
    match t {
        ServerTransport::Udp(_) => ipc::Transport::Udp,
        ServerTransport::Tcp(_) => ipc::Transport::Tcp,
    }
}

pub(crate) fn hosting_to_ipc(h: &Hosting) -> ipc::Hosting {
    ipc::Hosting {
        game: h.game.clone(),
        port: h.port,
    }
}

pub(crate) fn hosting_from_ipc(h: ipc::Hosting) -> Hosting {
    Hosting {
        game: h.game,
        port: h.port,
    }
}

pub(crate) fn member(peer: &PeerView) -> ipc::Member {
    let info = &peer.info;
    ipc::Member {
        node_id: info.node_id.0,
        name: info.name.clone(),
        address: info.address,
        role: role(info.role),
        online: info.online,
        last_seen: info.last_seen,
        hosting: info.hosting.as_ref().map(hosting_to_ipc),
        path: peer.path.map(path_kind),
        quality: quality(peer.quality),
        server_rtt_ms: info.server_rtt_ms,
        paths: peer
            .paths
            .iter()
            .map(|p| ipc::PathInfo {
                kind: path_kind(p.path),
                detail: match p.path {
                    Path::Direct(addr) => Some(addr.to_string()),
                    Path::Relay => None,
                    Path::Shortcut(node) => Some(node.0.to_string()),
                },
                role: match p.role {
                    PathRole::Main => ipc::PathRole::Main,
                    PathRole::Copies => ipc::PathRole::Copies,
                    PathRole::Standby => ipc::PathRole::Standby,
                },
                score_ms: p.score_ms,
                quality: quality(p.quality),
                dead: p.dead,
            })
            .collect(),
        route: peer.route.map(|r| ipc::RouteInfo {
            reason: match r.reason {
                RouteReason::Measuring => ipc::RouteReason::Measuring,
                RouteReason::Only => ipc::RouteReason::Only,
                RouteReason::Fastest => ipc::RouteReason::Fastest,
                RouteReason::Switched => ipc::RouteReason::Switched,
                RouteReason::Replaced => ipc::RouteReason::Replaced,
                RouteReason::Confirming { to, count, needed } => ipc::RouteReason::Confirming {
                    to: path_kind(to),
                    count,
                    needed,
                },
                RouteReason::Holding { to } => ipc::RouteReason::Holding { to: path_kind(to) },
            },
            hold_left_secs: secs(r.hold_left),
            recent_switches: r.recent_switches,
            since_switch_secs: r.since_switch.map(secs),
        }),
        direct: match peer.direct {
            DirectStatus::Open => ipc::DirectState::Open,
            DirectStatus::Punching => ipc::DirectState::Punching,
            DirectStatus::ManyDoors { attempt } => ipc::DirectState::ManyDoors { attempt },
            DirectStatus::Retrying { attempts, retry_in } => ipc::DirectState::Retrying {
                attempts,
                retry_in_secs: secs(retry_in),
            },
            DirectStatus::BothStrict => ipc::DirectState::BothStrict,
            DirectStatus::Unavailable => ipc::DirectState::Unavailable,
        },
        nat_strict: peer.nat_hard,
        racing: peer.racing,
        up_to_date: Some(peer.modern),
        version: peer.version.clone(),
        note: peer.note.map(path_note),
    }
}

fn path_note(note: PathNote) -> ipc::PathNote {
    match note {
        PathNote::DirectBothStrict => ipc::PathNote::DirectBothStrict,
        PathNote::DirectServerTcp => ipc::PathNote::DirectServerTcp,
        PathNote::DirectNotOpen => ipc::PathNote::DirectNotOpen,
        PathNote::ShortcutUnsupported => ipc::PathNote::ShortcutUnsupported,
        PathNote::ShortcutNoMember => ipc::PathNote::ShortcutNoMember,
        PathNote::RelayServerDown => ipc::PathNote::RelayServerDown,
    }
}

pub(crate) fn preferences(prefs: ipc::ConnectionPrefs) -> Preferences {
    Preferences {
        transport: match prefs.transport {
            ipc::TransportChoice::Auto => TransportPreference::Auto,
            ipc::TransportChoice::Udp => TransportPreference::Udp,
            ipc::TransportChoice::Tcp => TransportPreference::Tcp,
        },
        path: match prefs.path {
            ipc::PathChoice::Auto => PathPreference::Auto,
            ipc::PathChoice::Direct => PathPreference::Direct,
            ipc::PathChoice::Shortcut => PathPreference::Shortcut,
            ipc::PathChoice::Relay => PathPreference::Relay,
        },
    }
}

fn path_kind(path: Path) -> ipc::PathKind {
    match path {
        Path::Direct(_) => ipc::PathKind::Direct,
        Path::Relay => ipc::PathKind::Relay,
        Path::Shortcut(_) => ipc::PathKind::Shortcut,
    }
}

fn secs(d: std::time::Duration) -> u32 {
    u32::try_from(d.as_secs()).unwrap_or(u32::MAX)
}

pub(crate) fn chat(entry: &ChatEntry, name_of: impl Fn(NodeId) -> Option<String>) -> ipc::ChatMessage {
    ipc::ChatMessage {
        id: entry.id,
        from: entry.from.0,
        from_name: name_of(entry.from).unwrap_or_else(|| format!("#{}", entry.from.0)),
        text: entry.text.clone(),
        at: entry.at,
    }
}

/// Whether the server can pass the chat message `text` on: members drop what
/// is over [`MAX_CONTROL_LEN`] bytes, unseen, however few characters it has.
pub(crate) fn fits_a_message(text: &str) -> bool {
    // The numbers the server adds, at their longest.
    let sent = ServerMessage::Chat(ChatEntry {
        id: u64::MAX,
        from: NodeId(u32::MAX),
        text: text.to_owned(),
        at: u64::MAX,
    });
    sent.encode().len() <= MAX_CONTROL_LEN
}

pub(crate) fn failure(code: ipc::FailureCode, detail: impl Into<String>) -> ipc::Response {
    ipc::Response::Error(ipc::Failure {
        code,
        detail: detail.into(),
    })
}

pub(crate) fn admin_response(response: AdminResponse) -> ipc::Response {
    match response {
        AdminResponse::Done => ipc::Response::Ok,
        AdminResponse::Invite { id, code, expires_at } => ipc::Response::Invite { id, code, expires_at },
        AdminResponse::Invites(list) => ipc::Response::Invites {
            invites: list
                .into_iter()
                .map(|i| ipc::InviteInfo {
                    id: i.id,
                    label: i.label,
                    expires_at: i.expires_at,
                })
                .collect(),
        },
        AdminResponse::Stats(s) => ipc::Response::Stats(ipc::ServerStats {
            uptime_secs: s.uptime_secs,
            online: s.online,
            relayed_bytes: s.relayed_bytes,
        }),
        AdminResponse::Error(e) => match e {
            AdminError::Forbidden => failure(ipc::FailureCode::Forbidden, "the server refused the request"),
            AdminError::NotFound => failure(ipc::FailureCode::NotFound, "no such member or invite"),
            AdminError::Invalid => failure(ipc::FailureCode::InvalidInput, "the server rejected the request"),
            AdminError::Full => failure(ipc::FailureCode::InvalidInput, "the network is full"),
        },
    }
}

#[cfg(test)]
mod tests {
    use overlan_proto::control::{InviteSummary, ServerStats};

    use super::*;

    #[test]
    fn admin_responses_map_to_ipc() {
        assert_eq!(admin_response(AdminResponse::Done), ipc::Response::Ok);
        let invites = admin_response(AdminResponse::Invites(vec![InviteSummary {
            id: 4,
            label: "luis".into(),
            expires_at: 99,
        }]));
        assert_eq!(
            invites,
            ipc::Response::Invites {
                invites: vec![ipc::InviteInfo {
                    id: 4,
                    label: "luis".into(),
                    expires_at: 99
                }]
            }
        );
        let stats = admin_response(AdminResponse::Stats(ServerStats {
            uptime_secs: 1,
            online: 2,
            relayed_bytes: 3,
            relayed_packets: 4,
        }));
        assert!(matches!(stats, ipc::Response::Stats(s) if s.online == 2));
        let error = admin_response(AdminResponse::Error(AdminError::Forbidden));
        assert!(matches!(error, ipc::Response::Error(f) if f.code == ipc::FailureCode::Forbidden));
    }

    #[test]
    fn unknown_chat_authors_get_a_placeholder_name() {
        let entry = ChatEntry {
            id: 1,
            from: NodeId(9),
            text: "hi".into(),
            at: 5,
        };
        assert_eq!(chat(&entry, |_| None).from_name, "#9");
        assert_eq!(chat(&entry, |_| Some("Ana".into())).from_name, "Ana");
    }
}
